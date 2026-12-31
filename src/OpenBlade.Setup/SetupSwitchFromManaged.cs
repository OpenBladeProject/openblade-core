using System.Security.Principal;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;
using OpenBlade.Service;

namespace OpenBlade.Setup;

internal enum UnfinishedManagedWork { None, HyperBoostRestore, HyperBoostNotOff, LaptopControl, EarlierSettings, UnreadableRecord, UnreadableFolder }

// Some work only the managed Service can finish: restore the settings from
// before HyperBoost, confirm a laptop control it wrote, and move the settings
// of a release that knew one user only. The native Service does none of it. So
// Setup switches from managed to native only when nothing of it is left. It
// asks the managed Service's own readers and never writes these files.
internal sealed class SetupSwitchFromManaged(
    string machineDataDirectory, Func<string, WindowsNativeEpochFiles> openFolder, SetupOwnerAccount accounts)
{
    internal const string HyperBoostFile = "hyperboost-ownership.json";
    internal const string LaptopControlFile = "laptop-control-pending.json";

    private readonly record struct Finding(UnfinishedManagedWork Work, string? File = null, Exception? Failure = null);

    // Before the first change. HyperBoost may still be on: the managed Service
    // turns it off when Setup stops it.
    internal string? DescribeRefusalBeforeStop()
    {
        var finding = Find(stopped: false);
        if (finding.Failure is { } failure) { DiagnosticTrace.TraceException(nameof(SetupSwitchFromManaged), nameof(DescribeRefusalBeforeStop), failure, finding.File); }
        return finding.Work == UnfinishedManagedWork.None ? null : SetupStrings.Format("{0} Nothing was changed.", Describe(finding));
    }

    // The managed Service has exited, and its stop may have left work of its
    // own. The caller's rollback starts it again and says so.
    internal void RequireFinishedAfterStop()
    {
        var finding = Find(stopped: true);
        if (finding.Work != UnfinishedManagedWork.None) { throw new InvalidOperationException(Describe(finding), finding.Failure); }
    }

    private static string Describe(Finding finding) => finding.Work switch
    {
        UnfinishedManagedWork.HyperBoostRestore => SetupStrings.Get(
            "HyperBoost has a saved setting that was not restored. Connect the charger, open OpenBlade, choose Retry saved setting, then run this installer again. If Retry saved setting doesn't work, restart the computer, turn HyperBoost off, and try again."),
        // The managed Service drops these records once it reads HyperBoost off.
        // After a crash it may refuse to turn it off until it was started again.
        UnfinishedManagedWork.HyperBoostNotOff => SetupStrings.Get(
            "OpenBlade could not confirm that HyperBoost is off. Close Razer Synapse and other fan or performance software, turn HyperBoost off in OpenBlade, then run this installer again. If HyperBoost can't be turned off, restart the computer and try again."),
        UnfinishedManagedWork.LaptopControl => SetupStrings.Get(
            "OpenBlade has not confirmed an earlier change to a laptop control. Open OpenBlade, wait until its controls are available, then run this installer again."),
        UnfinishedManagedWork.EarlierSettings => SetupStrings.Get(
            "OpenBlade has not moved the settings of an earlier version yet. Sign in to the account that installed OpenBlade, start OpenBlade once, then run this installer again."),
        UnfinishedManagedWork.UnreadableFolder => SetupStrings.Format(
            "OpenBlade could not open its data folder ({0}). Run this installer again. If this happens again, open OpenBlade, select Export diagnostics in About, then Report a problem and attach the file.", finding.File!),
        _ => SetupStrings.Format(
            "OpenBlade could not read its saved data ({0}). Run this installer again. If this happens again, open OpenBlade, select Export diagnostics in About, then Report a problem and attach the file.", finding.File!),
    };

    private Finding Find(bool stopped)
    {
        string? file = null;
        try
        {
            if (!WindowsNativeEpochFiles.Present(machineDataDirectory)) { return default; }
            using var folder = openFolder(machineDataDirectory);
            var hyperBoost = JudgeHyperBoost(Read(folder, file = HyperBoostFile), stopped);
            if (hyperBoost != UnfinishedManagedWork.None) { return new(hyperBoost, file); }
            var laptopControl = JudgeLaptopControl(Read(folder, file = LaptopControlFile));
            if (laptopControl != UnfinishedManagedWork.None) { return new(laptopControl, file); }
            // Only a start moves these, so the stop leaves them as they were.
            file = SingleUserSettings.OwnerFile;
            return !stopped && MoveIsPending(folder) ? new(UnfinishedManagedWork.EarlierSettings, file) : default;
        }
        catch (Exception failure) when (failure is IOException or InvalidDataException or UnauthorizedAccessException)
        {
            return file is null ? new(UnfinishedManagedWork.UnreadableFolder, machineDataDirectory, failure)
                : new(UnfinishedManagedWork.UnreadableRecord, file, failure);
        }
    }

    private static UnfinishedManagedWork JudgeHyperBoost(byte[]? record, bool stopped)
    {
        // After the stop only what the native Service admits too may pass.
        if (record is null || HyperBoostOwnershipJournalReader.IsRelinquishedForNative(record)) { return UnfinishedManagedWork.None; }
        return HyperBoostOwnershipJournalReader.Read(record).Journal?.State switch
        {
            null => UnfinishedManagedWork.UnreadableRecord,
            HyperBoostOwnershipJournalState.Relinquished => stopped ? UnfinishedManagedWork.UnreadableRecord : UnfinishedManagedWork.None,
            HyperBoostOwnershipJournalState.OwnedConfirmed when !stopped => UnfinishedManagedWork.None,
            HyperBoostOwnershipJournalState.RestorePending => UnfinishedManagedWork.HyperBoostRestore,
            _ => UnfinishedManagedWork.HyperBoostNotOff,
        };
    }

    private static UnfinishedManagedWork JudgeLaptopControl(byte[]? record)
    {
        if (record is null) { return UnfinishedManagedWork.None; }
        var load = LaptopControlPendingReader.Read(record);
        return load.Failure is not null ? UnfinishedManagedWork.UnreadableRecord
            : load.RequiresReconciliation ? UnfinishedManagedWork.LaptopControl : UnfinishedManagedWork.None;
    }

    private bool MoveIsPending(WindowsNativeEpochFiles folder)
    {
        if (!SingleUserSettings.Documents.Any(name => WindowsNativeEpochFiles.Present(Path.Combine(folder.Root, name)))
            || Read(folder, SingleUserSettings.OwnerFile) is not { } bytes)
        { return false; }
        using var text = new StreamReader(new MemoryStream(bytes));
        string owner = text.ReadToEnd();
        // Then no start can move them: nobody signs in to that account.
        if (Account(owner) is not { } account || accounts.WasDeleted(account)) { return false; }
        // The move leaves the old files in place and a marker in the owner's
        // folder. Without the marker, settings there still say that a start
        // has looked at the old ones: it never replaces the owner's own.
        // Overrides alone don't: the native Service asks for the same files
        // before it writes this account's defaults (user_folder.rs).
        string users = Path.Combine(folder.Root, SingleUserSettings.UsersFolder);
        return !WindowsNativeEpochFiles.Present(users)
            || !Directory.GetDirectories(users).Any(user => SingleUserSettings.BelongTo(owner, Path.GetFileName(user))
                && SingleUserSettings.Documents.Except([SingleUserSettings.Overrides]).Append(SingleUserSettings.MovedMarker).Any(name => WindowsNativeEpochFiles.Present(Path.Combine(user, name))));
    }

    private static SecurityIdentifier? Account(string owner)
    {
        try { return new SecurityIdentifier(owner.Trim()) is var account && account.IsAccountSid() ? account : null; }
        catch (ArgumentException) { return null; }
    }

    // Null when there is no such file. It may not be a link.
    private static byte[]? Read(WindowsNativeEpochFiles folder, string name)
    {
        string path = Path.Combine(folder.Root, name);
        if (!WindowsNativeEpochFiles.Present(path)) { return null; }
        using var file = folder.OpenFile(path);
        return WindowsNativeEpochFiles.ReadBounded(file);
    }
}
