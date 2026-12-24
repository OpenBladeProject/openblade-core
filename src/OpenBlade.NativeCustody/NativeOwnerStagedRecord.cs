namespace OpenBlade.NativeCustody;

internal enum NativeOwnerRecordPresence { Absent, Present, Unreadable, LeftoverStage }

// One owner-directory record that the native Service replaces through a stage of
// its own: the keyboard Driver-mode record and the one-shot laptop-control one.
// Only the native Service writes either name. Setup reads them and never repairs,
// renames or removes one: any refusal keeps the bytes for whoever can resolve them.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed record NativeOwnerStagedRecord(string Name, string Subject, int MaximumBytes)
{
    internal string StageName => Name + ".pending";
    internal bool Owns(string name) => name == Name || name == StageName;

    // Caller holds the owner writer, so no native Service is replacing the record.
    internal (NativeOwnerRecordPresence Presence, byte[] Bytes) Read(WindowsNativeEpochFiles files)
    {
        // A stage, or a directory of that name, may hold a replace that never
        // finished. It is evidence of doubt whatever the record holds.
        if (Attributes(files, StageName) is not null) { return (NativeOwnerRecordPresence.LeftoverStage, []); }
        if (Attributes(files, Name) is not { } attributes) { return (NativeOwnerRecordPresence.Absent, []); }
        if ((attributes & (FileAttributes.Directory | FileAttributes.ReparsePoint)) != 0) { return (NativeOwnerRecordPresence.Unreadable, []); }
        using var held = files.OpenFile(PathOf(files, Name));
        if (held.Length > MaximumBytes) { return (NativeOwnerRecordPresence.Unreadable, []); }
        byte[] bytes = new byte[held.Length];
        held.ReadExactly(bytes);
        return (NativeOwnerRecordPresence.Present, bytes);
    }

    // A native build without the record's feature refuses to open owner custody
    // that holds either name (durable_owner.rs load_history). WindowsNativePackage
    // refuses both features for packaging, so no incoming build can open it: refuse
    // before anything is stopped or installed. Presence only, so a running native
    // Service's replace is never disturbed. That is sound only while the packaging
    // refusal stands; a test fails if packaging admits a feature while this gate is
    // presence-only (NativeHandbackTests.TheIncomingGateIsPresenceOnlyOnlyWhilePackagingRefusesTheOwner).
    internal void RequireAbsentForIncoming(WindowsNativeEpochFiles files)
    {
        string? found = Attributes(files, StageName) is not null ? "record stage" : Attributes(files, Name) is not null ? "record" : null;
        if (found is not null)
        { throw new NativeRecoveryException(NativeRecoveryReason.FirmwareOwnerUnresolved, $"Native owner custody holds a {Subject} {found}, which the incoming native build cannot open; it was not installed and the {found} was preserved."); }
    }

    internal NativeRecoveryException Refused(string doubt) => new(NativeRecoveryReason.FirmwareOwnerUnresolved,
        $"The native {Subject} record {doubt}; retirement and handback were refused and the record was preserved.");

    private static string PathOf(WindowsNativeEpochFiles files, string name) => Path.Combine(files.Root, "owner", name);
    private static FileAttributes? Attributes(WindowsNativeEpochFiles files, string name)
    {
        try { return File.GetAttributes(PathOf(files, name)); }
        catch (FileNotFoundException) { return null; }
        catch (DirectoryNotFoundException) { return null; }
    }
}
