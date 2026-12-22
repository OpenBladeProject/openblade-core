using System.Diagnostics;
using System.Runtime.Versioning;

namespace OpenBlade.NativeCustody;

// Clears the epoch folders of native installs that stopped before they selected
// anything: after a crash or a power loss, or when Setup could not finish what
// it had begun. Nothing native can have started from such a folder, but it makes
// every managed Service stop. Setup moves it out of the store, so that the store
// is the verified bootstrap again that every released version accepts, and
// keeps it for a later diagnosis.
//
// The proof is read from disk under the store's writer. The store has no
// selection and no owner history, and the folder holds only what Begin writes
// before its frontier. A record cut off by a power loss is still one of those.
// Anything else leaves the whole store as it is. The managed Service never runs
// this.
[SupportedOSPlatform("windows")]
internal static class WindowsNativeAbandonedPreparation
{
    private const string Reserved = ".reserved";
    // A scanner may hold a file that was just written.
    private const int MoveAttempts = 25;
    private static readonly TimeSpan MoveRetryDelay = TimeSpan.FromMilliseconds(100);

    // Returns the epochs it moved. A run that stops anywhere leaves a folder in
    // place or its reservation alone, and the next one continues from there.
    internal static IReadOnlyCollection<string> MoveAside(WindowsNativeEpochFiles files)
    {
        using var writer = files.AcquireWriter();
        if (files.ReadCurrent() is not null || WindowsNativeEpochTransaction.ReadFrontier(files) is not null) { return []; }
        var abandoned = Find(files);
        if (abandoned.Count == 0) { return []; }
        using (var marker = files.OpenFile(Path.Combine(files.Root, "root.bin")))
        { WindowsNativeEpochFiles.RequireExact(marker, NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent")); }
        using var owner = NativeOwnerCustody.AcquireRetiredOwner(files);
        if (Directory.EnumerateFileSystemEntries(Path.Combine(files.Root, "owner")).Any(entry => Path.GetFileName(entry) != "writer.lock"))
        { throw Unverified(Path.Combine(files.Root, "owner")); }
        using var root = files.RetainDirectory(files.Root);
        using var destination = files.RetainAbandoned(root);
        foreach (string epoch in abandoned)
        {
            // The reservation goes last: alone, it still names an epoch that
            // never held anything.
            Move(files, epoch, Directory.Move);
            Move(files, epoch + Reserved, File.Move);
            Trace.TraceWarning("OpenBlade Setup moved the records of an unfinished native install to {0}.", Path.Combine(files.Abandoned, epoch));
        }
        return abandoned;
    }

    // Every abandoned preparation, or a refusal that names the first entry that
    // is not one. A preparation with a mailbox handoff is not listed: the
    // managed Service cancels it through the transfer it records.
    private static List<string> Find(WindowsNativeEpochFiles files)
    {
        var abandoned = new List<string>();
        foreach (string entry in Directory.EnumerateFileSystemEntries(files.Root))
        {
            string name = Path.GetFileName(entry);
            if (name is "owner" or "root.bin" or "writer.lock") { continue; }
            bool reservation = name.EndsWith(Reserved, StringComparison.Ordinal);
            string epoch = reservation ? name[..^Reserved.Length] : name;
            if (!NativeCanonical.IsHex(epoch, 32)) { throw Unverified(entry); }
            string directory = Path.Combine(files.Root, epoch);
            if (reservation)
            {
                RequireEmpty(files, entry);
                if (!WindowsNativeEpochFiles.Present(directory)) { abandoned.Add(epoch); }
                continue;
            }
            if (HoldsHandoff(directory)) { continue; }
            RequireNeverSelected(files, directory);
            abandoned.Add(epoch);
        }
        return abandoned;
    }

    private static bool HoldsHandoff(string directory) =>
        WindowsNativeEpochFiles.Present(Path.Combine(directory, "preparation.bin")) || WindowsNativeEpochFiles.Present(Path.Combine(directory, "managed-handoff.bin"));

    private static void RequireNeverSelected(WindowsNativeEpochFiles files, string directory)
    {
        if (!IsPlainDirectory(directory) || !WindowsNativeEpochFiles.Present(directory + Reserved)) { throw Unverified(directory); }
        using var pin = files.RetainDirectory(directory);
        foreach (string entry in Directory.EnumerateFileSystemEntries(directory))
        {
            string name = Path.GetFileName(entry);
            RequirePreparationEntry(name);
            if (name.EndsWith(Reserved, StringComparison.Ordinal)) { RequireEmpty(files, entry); }
            if (name is not ("app" or "attempts")) { continue; }
            if (!IsPlainDirectory(entry)) { throw Unverified(directory); }
            foreach (string child in Directory.EnumerateFileSystemEntries(entry)) { RequirePreparationEntry(name + @"\" + Path.GetFileName(child)); }
        }
        // A native Service holds this lock for as long as it runs.
        string custody = Path.Combine(directory, "attempts", "custody.lock");
        if (WindowsNativeEpochFiles.Present(custody))
        {
            try { files.AcquireServiceCustody(custody).Dispose(); }
            catch (Exception failure) when (failure is IOException or UnauthorizedAccessException) { throw InUse(custody, failure); }
        }

        void RequirePreparationEntry(string name)
        { if (!WindowsNativeRecoveryState.PreparationOrder.Contains(name, StringComparer.Ordinal)) { throw Unverified(directory); } }
    }

    private static bool IsPlainDirectory(string path) => (File.GetAttributes(path) & (FileAttributes.Directory | FileAttributes.ReparsePoint)) == FileAttributes.Directory;

    private static void RequireEmpty(WindowsNativeEpochFiles files, string reservation)
    {
        using var held = files.OpenFile(reservation);
        if (held.Length != 0) { throw Unverified(reservation); }
    }

    private static NativeRecoveryException Unverified(string path) => new(NativeRecoveryReason.UnknownBootstrapHistory,
        $"Setup cannot verify these records of a native installation: '{path}'. "
        + "Keep them, and report this at https://github.com/OpenBladeProject/openblade-core/issues.");

    private static NativeRecoveryException InUse(string path, Exception failure) => new(NativeRecoveryReason.ActiveOrUnknownCustody,
        $"Setup could not move an unfinished installation: '{path}'. Another program may be using it. "
        + "Restart the computer, then run Setup again.", failure);

    private static void Move(WindowsNativeEpochFiles files, string name, Action<string, string> move)
    {
        string source = Path.Combine(files.Root, name);
        if (!WindowsNativeEpochFiles.Present(source)) { return; }
        for (int attempt = 1; ; attempt++)
        {
            try { move(source, Path.Combine(files.Abandoned, name)); break; }
            catch (Exception failure) when (failure is IOException or UnauthorizedAccessException)
            {
                if (attempt < MoveAttempts) { Thread.Sleep(MoveRetryDelay); continue; }
                throw InUse(source, failure);
            }
        }
        files.AtMovedAside(name);
    }
}
