namespace OpenBlade.NativeCustody;

internal enum NativeOwnerRecordPresence { Absent, Present, Unreadable, UnknownStage }

// One owner-directory record that the native Service replaces through a stage of
// its own: the keyboard Driver-mode record and the one-shot laptop-control one.
// Only the native Service writes either name. Setup reads them and never repairs,
// renames or removes one: any refusal keeps the bytes for whoever can resolve them.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed record NativeOwnerStagedRecord(string Name, string Subject, int MaximumBytes, string Feature, string Format)
{
    internal string StageName => Name + ".pending";
    internal bool Owns(string name) => name == Name || name == StageName;

    // Caller holds the owner writer, so no native Service is replacing the record.
    internal (NativeOwnerRecordPresence Presence, byte[] Bytes) Read(WindowsNativeEpochFiles files)
    {
        if (!StageSaysNothing(files)) { return (NativeOwnerRecordPresence.UnknownStage, []); }
        if (Attributes(files, Name) is not { } attributes) { return (NativeOwnerRecordPresence.Absent, []); }
        if ((attributes & (FileAttributes.Directory | FileAttributes.ReparsePoint)) != 0) { return (NativeOwnerRecordPresence.Unreadable, []); }
        using var held = files.OpenFile(PathOf(files, Name));
        if (held.Length > MaximumBytes) { return (NativeOwnerRecordPresence.Unreadable, []); }
        byte[] bytes = new byte[held.Length];
        held.ReadExactly(bytes);
        return (NativeOwnerRecordPresence.Present, bytes);
    }

    // The Service writes the stage, flushes it and renames it over the record
    // (durable_owner.rs replace_staged), and only then sends the setter that the
    // record announces (one_shot.rs run_one_shot_write, device_mode.rs run_device_mode). A
    // stage that is still there was never renamed, so nothing was sent on it and
    // the record, or its absence, says everything. Its bytes may be torn and are
    // not read. The Service removes it at a later start (remove_leftover). Whatever
    // else has the stage's name is unknown.
    private bool StageSaysNothing(WindowsNativeEpochFiles files)
    {
        if (Attributes(files, StageName) is not { } attributes) { return true; }
        if ((attributes & (FileAttributes.Directory | FileAttributes.ReparsePoint)) != 0) { return false; }
        using var held = files.OpenFile(PathOf(files, StageName));
        return held.Length <= MaximumBytes;
    }

    // A native build without the record's feature refuses to open owner custody that
    // holds either name (durable_owner.rs load_history), and one with it reads only the
    // format that it was built for. The build says both in its identity, which its
    // package authenticates: build.rs adds the feature's marker to the capabilities,
    // and the feature itself brings the format's name into the features (Cargo.toml).
    private bool OpenedBy(NativeArtifact build) => build.Capabilities.Split(',').Contains(Feature, StringComparer.Ordinal)
        && build.Features.Split(',').Contains(Format, StringComparer.Ordinal);

    // Presence only, so a running native Service's replace is never disturbed.
    internal void RequireOpenableBy(WindowsNativeEpochFiles files, NativeArtifact incoming)
    {
        string? found = Attributes(files, StageName) is not null ? "record stage" : Attributes(files, Name) is not null ? "record" : null;
        if (found is not null && !OpenedBy(incoming)) { throw NativeOwnerCustody.NotOpenable($"{Subject} {found}"); }
    }

    // The record names a change that nobody has confirmed yet. The version that is
    // installed confirms it by reading: the native Service at a start after a clean
    // end, or managed once it took the change over.
    internal NativeRecoveryException Unsettled() => new(NativeRecoveryReason.FirmwareOwnerUnresolved,
        $"OpenBlade has not confirmed an earlier {Subject} change, so this version was not installed. The installed version was kept. Open OpenBlade, wait until its controls are available, then run this installer again. If this message comes back, remove OpenBlade in Windows Installed apps, then run the managed version's installer.");

    internal NativeRecoveryException Refused(string doubt) => new(NativeRecoveryReason.FirmwareOwnerUnresolved,
        $"The native service's {Subject} record {doubt}, so OpenBlade cannot tell what that service left. Nothing was changed and the record was kept. Report this message to the OpenBlade project.");

    private static string PathOf(WindowsNativeEpochFiles files, string name) => Path.Combine(files.Root, "owner", name);
    private static FileAttributes? Attributes(WindowsNativeEpochFiles files, string name)
    {
        try { return File.GetAttributes(PathOf(files, name)); }
        catch (FileNotFoundException) { return null; }
        catch (DirectoryNotFoundException) { return null; }
    }
}
