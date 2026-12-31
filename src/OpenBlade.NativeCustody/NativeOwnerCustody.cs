using System.Collections.Immutable;

namespace OpenBlade.NativeCustody;

// Native firmware-owner history: who owned the firmware and whether that
// owner retired. Production custody; no enrollment or package trust.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal static class NativeOwnerCustody
{
    internal static void RequireOwnerRetired(WindowsNativeEpochFiles files)
    {
        using var lease = AcquireRetiredOwner(files);
    }
    // Global order: epoch writer -> original service custody -> owner writer.
    // Native Origin retains custody before Store::open and never takes epoch writer.
    // exitedUnderCustody names the epoch whose exact service custody the caller
    // holds. Only that caller may receive the terminal owner process's exit,
    // and it publishes the exit only after its own admission has completed.
    internal static OwnerLease AcquireRetiredOwner(WindowsNativeEpochFiles files, string? exitedUnderCustody = null)
    {
        WindowsNativeEpochFiles.DirectoryLease? directory = null;
        FileStream? writer = null;
        try
        {
            directory = files.RetainDirectory(Path.Combine(files.Root, "owner"));
            writer = files.AcquireOwnerWriter();
            var references = new List<OwnerReference>();
            var runs = new HashSet<(string Epoch, string Process)>();
            (string ownerCommitment, OwnerReference? exited, NativeProcessExit? pending) = RequireOwnerRetiredCore(files, references, runs, exitedUnderCustody);
            // Before thermal: a record that cannot be read refuses even an exited owner.
            var driverMode = WindowsNativeDriverModeHistory.Read(files, references);
            driverMode.RequireReadable();
            var oneShot = WindowsNativeOneShotHistory.Read(files, references);
            oneShot.RequireReadable();
            var thermal = WindowsNativeThermalHistory.Read(files, references, exited);
            string commitment = thermal.Present ? NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.NativeOwnerHistory.v2", ownerCommitment, thermal.Commitment)) : ownerCommitment;
            // The last owner hands back what stands, whichever run left it standing,
            // unless managed took it over from an earlier generation.
            var handback = thermal.Handback ?? (references.Count == 0 ? null : new(references[^1].Epoch, null, null, null, null, null));
            if (handback is not null)
            {
                var earlier = new NativeHandbackTakeovers(files, references, throughLast: false);
                bool Left(string key, string? run) => run is not null && !earlier.Covers(key, run);
                handback = handback with
                {
                    Standing = new(oneShot.Unmet(run => !Left(NativeHandbackResolution.OneShotKey, run)),
                        Left(NativeHandbackResolution.DriverModeKey, driverMode.Owner) ? driverMode.Standing : null,
                        Left(NativeHandbackResolution.OwnedHyperBoostKey, thermal.OwnedHyperBoostOwner) ? thermal.OwnedHyperBoost : null)
                };
            }
            return new OwnerLease(directory, writer, oneShot.Commit(driverMode.Commit(commitment)), references.ToImmutableArray(), [.. runs.Select(run => run.Epoch)], thermal, driverMode, oneShot, handback, pending);
        }
        catch (NativeRecoveryException) { writer?.Dispose(); directory?.Dispose(); throw; }
        catch (Exception error) when (error is IOException or InvalidDataException or UnauthorizedAccessException or System.Text.Json.JsonException or InvalidOperationException or KeyNotFoundException or FormatException or OverflowException)
        { writer?.Dispose(); directory?.Dispose(); throw new NativeRecoveryException(NativeRecoveryReason.FirmwareOwnerUnresolved, "Native firmware ownership history is active, partial or unknown; no drain was inferred.", error); }
    }
    // Whether an incoming native build can open the owner directory that it inherits.
    // Setup asks before it stops anything, while the installed Service may still write
    // there, so this looks at names alone. RequireInheritable asks the rest. A build
    // without a mailbox role never opens the directory, whatever is in it: it is what
    // repairs a crashed native version.
    internal static void RequireOpenableForIncoming(WindowsNativeEpochFiles files, NativeArtifact incoming)
    {
        if (!incoming.RequiresMailboxHandoff) { return; }
        WindowsNativeDriverModeHistory.Record.RequireOpenableBy(files, incoming);
        WindowsNativeOneShotHistory.Record.RequireOpenableBy(files, incoming);
        // An observation Service opens an empty owner history only, and to it every
        // other name is an owner record (owner_history.rs load_history, durable_owner.rs
        // acquire_empty_read_history).
        string owner = Path.Combine(files.Root, "owner");
        if (incoming.ReadOnlyMailbox && Directory.Exists(owner) && Directory.EnumerateFileSystemEntries(owner)
            .Any(path => Path.GetFileName(path) is not ("writer.lock" or RecordStageName or NativeSealedOwnerRuns.StageName)))
        { throw NotOpenable("control record"); }
    }
    // Whether an incoming native build may take over what the lease holds: it reads
    // every record, and none is in doubt. A change nobody confirmed is in doubt until
    // managed took it over, and then managed answers for it (SetupSwitchFromManaged).
    // The caller has changed nothing yet, so a refusal keeps the installed version.
    // A build without a mailbox role settles nothing and loses nothing: what is in
    // doubt stays in the handback of the version that left it, for managed to answer.
    internal static void RequireInheritable(WindowsNativeEpochFiles files, OwnerLease owner, NativeArtifact incoming)
    {
        if (!incoming.RequiresMailboxHandoff) { return; }
        RequireOpenableForIncoming(files, incoming);
        if (owner.Thermal.NotReadBy(incoming) is { } unread) { throw NotOpenable(unread); }
        var managed = new NativeHandbackTakeovers(files, owner.References, throughLast: true);
        bool driverMode, oneShot;
        try
        {
            driverMode = owner.DriverMode is { Unsettled: true, Owner: { } writer } && !managed.Covers(NativeHandbackResolution.DriverModeKey, writer);
            oneShot = owner.OneShot.Entries.Any(entry => entry.Unread && !managed.Covers(NativeHandbackResolution.OneShotKey, entry.Owner));
        }
        catch (Exception error) when (error is IOException or InvalidDataException or UnauthorizedAccessException)
        { throw new NativeRecoveryException(NativeRecoveryReason.FirmwareOwnerUnresolved, "OpenBlade could not read what the managed version took over from an earlier native one. This version was not installed and nothing was changed. Report this message to the OpenBlade project.", error); }
        if (driverMode) { throw WindowsNativeDriverModeHistory.Record.Unsettled(); }
        if (oneShot) { throw WindowsNativeOneShotHistory.Record.Unsettled(); }
    }
    internal static NativeRecoveryException NotOpenable(string what) => new(NativeRecoveryReason.FirmwareOwnerUnresolved,
        $"An earlier native version of OpenBlade left a {what}, which this native version cannot open. It was not installed and nothing was changed. Keep using the installed version. To use the managed version instead, remove OpenBlade in Windows Installed apps, then run the managed version's installer.");
    internal sealed record OwnerReference(string Installation, string Epoch, string Service, string Process, string Nonce, string Active);
    internal sealed class OwnerLease(IDisposable directory, IDisposable writer, string commitment, ImmutableArray<OwnerReference> references, ImmutableHashSet<string> epochs, WindowsNativeThermalHistory thermal,
        WindowsNativeDriverModeHistory driverMode, WindowsNativeOneShotHistory oneShot, WindowsNativeHandback? handback, NativeProcessExit? pendingExit = null) : IDisposable
    {
        internal string Commitment { get; } = commitment;
        internal WindowsNativeThermalHistory Thermal { get; } = thermal;
        internal WindowsNativeDriverModeHistory DriverMode { get; } = driverMode;
        internal WindowsNativeOneShotHistory OneShot { get; } = oneShot;
        // What the last owner leaves for managed, or null when it leaves nothing.
        internal WindowsNativeHandback? Handback { get; } = handback is { IsEmpty: false } ? handback : null;
        // The runs that became Active. Epochs also names the runs that never did.
        internal ImmutableArray<OwnerReference> References { get; } = references;
        internal ImmutableHashSet<string> Epochs { get; } = epochs;
        // The exit of the process whose run is still open, proven under custody
        // but not yet durable.
        internal NativeProcessExit? PendingExit { get; } = pendingExit;
        internal bool IsKnownEmpty => Epochs.IsEmpty;
        public void Dispose() { try { writer.Dispose(); } finally { directory.Dispose(); } }
    }
    // The most owner records a history holds as files, beside its sealed runs,
    // as the native reader bounds it (native_owner_record.rs MAXIMUM_RECORDS).
    // The native Service reserves a run only while all four of its records
    // still fit.
    internal const int MaximumRecords = 4096;
    // Where the Service writes a record before it renames it. Never evidence.
    internal const string RecordStageName = "owner-record.pending";
    private static bool ValidArtifact(string value) => value.Length == 72 && value.EndsWith("-service", StringComparison.Ordinal) && NativeCanonical.IsHex(value[..64], 64);
    private static bool ValidProcess(string value)
    {
        var parts = value.Split(':');
        return parts.Length == 2 && uint.TryParse(parts[0], out uint pid) && pid > 0
            && ulong.TryParse(parts[1], out ulong created) && created > 0
            && value == pid.ToString(System.Globalization.CultureInfo.InvariantCulture) + ":" + created.ToString(System.Globalization.CultureInfo.InvariantCulture);
    }
    private static (string Commitment, OwnerReference? Exited, NativeProcessExit? Pending) RequireOwnerRetiredCore(WindowsNativeEpochFiles files, List<OwnerReference> references,
        HashSet<(string Epoch, string Process)> runs, string? exitedUnderCustody)
    {
        string owner = Path.Combine(files.Root, "owner");
        using var directory = files.RetainDirectory(owner);
        byte[]? previous = null;
        string[]? priorFields = null;
        int count = 0;
        var nonces = new HashSet<string>(StringComparer.Ordinal);
        var records = new SortedSet<string>(StringComparer.Ordinal);
        var sealedFiles = new SortedSet<int>();
        foreach (string path in Directory.EnumerateFileSystemEntries(owner))
        {
            string name = Path.GetFileName(path);
            if (name is "writer.lock" or RecordStageName or NativeSealedOwnerRuns.StageName || WindowsNativeThermalHistory.IsNamespace(name) || WindowsNativeDriverModeHistory.Record.Owns(name) || WindowsNativeOneShotHistory.Record.Owns(name)) { continue; }
            if (NativeSealedOwnerRuns.Number(name) is { } number) { sealedFiles.Add(number); } else { records.Add(name); }
            if (records.Count > MaximumRecords || sealedFiles.Count > NativeSealedOwnerRuns.MaximumFiles) { throw new IOException("Native owner history exceeds its bound."); }
        }
        byte[] Read(string name, int maximum)
        { using var held = files.OpenFile(Path.Combine(owner, name)); return WindowsNativeEpochFiles.ReadBounded(held, maximum); }
        // The sealed runs come first. The records they stand for are admitted
        // like record files. A record file that one covers is what an
        // interrupted deletion left: it must equal the derived record.
        int sealedCount = 0;
        foreach (int number in sealedFiles)
        {
            if (number != ++sealedCount) { throw new IOException("Native owner history lacks a sealed file."); }
            foreach (byte[] record in NativeSealedOwnerRuns.Records(Read(NativeSealedOwnerRuns.Name(number), 16384), number))
            {
                Admit(record);
                string name = $"owner-{count:D20}.bin";
                if (records.Remove(name) && !Read(name, 4096).AsSpan().SequenceEqual(record)) { throw new IOException("A native owner record differs from its sealed run."); }
            }
        }
        // The Service always leaves the last run in record files.
        if (sealedFiles.Count != 0 && records.Count == 0) { throw new IOException("Native owner history ends in a sealed file."); }
        int sealedRecords = count;
        foreach (string name in records)
        {
            Admit(Read(name, 4096));
            // A sealed file ends in a whole run, so a run starts after it.
            if (name != $"owner-{count:D20}.bin" || count == sealedRecords + 1 && priorFields![0] != "Reserved") { throw new IOException("Native owner history is incomplete or changed."); }
        }
        // Admits the next record of the history.
        void Admit(byte[] bytes)
        {
            count = checked(count + 1);
            string[] f = NativeCanonical.ParseLines(bytes, "OpenBlade.NativeOwner.v1", 9);
            if (!long.TryParse(f[1], System.Globalization.NumberStyles.None, System.Globalization.CultureInfo.InvariantCulture, out long sequence)
                || sequence != count || f[1] != sequence.ToString(System.Globalization.CultureInfo.InvariantCulture)
                || f[2] != (previous is null ? new string('0', 64) : NativeCanonical.Digest(previous))
                || !ValidArtifact(f[5]) || !ValidProcess(f[6])
                || !NativeCanonical.IsHex(f[3], 32) || !NativeCanonical.IsHex(f[4], 32) || !NativeCanonical.IsHex(f[7], 64))
            { throw new IOException("Native owner history is incomplete or changed."); }
            if (priorFields is null)
            { if (f[0] != "Reserved") { throw new IOException("Native owner history lacks its reservation."); } }
            else
            {
                bool same = priorFields[3..].SequenceEqual(f[3..]);
                bool transition = (priorFields[0], f[0]) is ("Reserved", "Active") or ("Active", "Retiring") or ("Retiring", "Retired");
                // A new run follows Retired in the same installation, or a run
                // that was only reserved: Active is published before the first
                // write, so that run never started. Another generation names
                // another epoch. A later process of the same generation, a
                // restarted Service, keeps the epoch and artifact and is
                // another process with another nonce.
                bool restarted = priorFields[4] == f[4] && priorFields[5] == f[5] && priorFields[6] != f[6] && priorFields[7] != f[7];
                bool run = priorFields[0] is "Retired" or "Reserved" && f[0] == "Reserved" && priorFields[3] == f[3] && (priorFields[4] != f[4] || restarted);
                if (!(same && transition || run)) { throw new IOException("Native owner transition differs."); }
            }
            // A process opens one run of a generation, wherever in the history.
            if (f[0] == "Reserved" && !runs.Add((f[4], f[6]))) { throw new IOException("Native owner run was reused."); }
            if (f[0] == "Active")
            {
                if (!nonces.Add(f[7])) { throw new IOException("Native owner nonce was reused."); }
                references.Add(new(f[3], f[4], f[5], f[6], f[7], NativeCanonical.Digest(bytes)));
            }
            previous = bytes; priorFields = f;
        }
        // A process that crashed, or that stopped with its journal in doubt, does
        // not retire its own run. Its later-acquired exact custody proves exit;
        // managed then inherits the unsettled history. A last run that was only
        // reserved left nothing to retire.
        OwnerReference? exited = null;
        NativeProcessExit? pending = null;
        if (priorFields is not null && priorFields[0] is "Active" or "Retiring")
        {
            exited = references.LastOrDefault(r => r.Nonce == priorFields[7]);
            if (exited is null || !RequireExited(files, exited, underCustody: exited.Epoch == exitedUnderCustody, out pending))
            { throw new IOException("Native ownership drain remains unresolved; enrollment was preserved."); }
        }
        return (NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.NativeOwnerHistory.v1",
            count.ToString(System.Globalization.CultureInfo.InvariantCulture), previous is null ? "known-empty" : NativeCanonical.Digest(previous))), exited, pending);

    }
    // Writes nothing. Without a durable marker, only the caller holding this
    // epoch's exact custody receives the exit, as a pending publication.
    private static bool RequireExited(WindowsNativeEpochFiles files, OwnerReference owner, bool underCustody, out NativeProcessExit? pending)
    {
        pending = null;
        string attempts = Path.Combine(files.Root, owner.Epoch, "attempts");
        string key = owner.Process.Replace(':', '-') + ".bin";
        byte[]? launch = ManagedMailboxRecovery.ReadOptional(files, Path.Combine(attempts, "launch-" + key));
        // A drained process retires its own owner; drain plus Active is unknown.
        if (launch is null || ManagedMailboxRecovery.ReadOptional(files, Path.Combine(attempts, "drain-" + key)) is not null) { return false; }
        string[] process = owner.Process.Split(':');
        byte[] expected = WindowsNativeAttemptHistory.Exited(owner.Epoch, launch, process[0], process[1]);
        string marker = Path.Combine(attempts, "exited-" + key);
        byte[]? existing = ManagedMailboxRecovery.ReadOptional(files, marker);
        if (existing is null)
        {
            if (!underCustody) { return false; }
            pending = new(owner.Epoch, marker, expected);
            return true;
        }
        return existing.AsSpan().SequenceEqual(expected);
    }
}
