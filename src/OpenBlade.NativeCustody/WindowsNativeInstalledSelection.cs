using System.Diagnostics;

namespace OpenBlade.NativeCustody;

// Cleanup keeps immutable package guards separate from replaceable selection.
// This is not firmware ownership or a drain certificate by itself.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class WindowsNativeInstalledSelection : IDisposable
{
    private readonly WindowsNativeEpochFiles files;
    private readonly List<IDisposable> held = [];
    private byte[] selected;
    private IAuthenticatedNativePackage? package;
    // The native Service that Setup installs in place of this one, if any.
    private NativeArtifact? incoming;
    internal NativeEpochRecord Record { get; private set; }
    internal NativeArtifact ServiceArtifact => package?.Service ?? throw new ObjectDisposedException(nameof(WindowsNativeInstalledSelection));
    internal byte[] ManagedVerificationProjection => package?.VerificationProjection ?? throw new ObjectDisposedException(nameof(WindowsNativeInstalledSelection));
    internal string SourceRevision => package?.SourceRevision ?? throw new ObjectDisposedException(nameof(WindowsNativeInstalledSelection));
    internal string StoreRoot => files.Root;
    internal string ServicePath => Path.Combine(files.Root, Record.Epoch, "app", "OpenBlade.Service.exe");
    internal string AgentPath => Path.Combine(files.Root, Record.Epoch, "app", "OpenBlade.SessionAgent.exe");
    internal string ServiceSha256 => package?.Service.Sha256 ?? throw new ObjectDisposedException(nameof(WindowsNativeInstalledSelection));
    // Original generations authenticate in the domain that authenticated this selection.
    private INativePackageAuthenticator Trust => package?.Authenticator ?? throw new ObjectDisposedException(nameof(WindowsNativeInstalledSelection));
    private WindowsNativeInstalledSelection(WindowsNativeEpochFiles files, byte[] selected)
    { this.files = files; this.selected = selected; Record = NativeEpochRecord.Parse(selected); }
    internal static Task<WindowsNativeInstalledSelection?> OpenProductAsync(INativePackageAuthenticator trust, CancellationToken token, IAuthenticatedNativePackage? incoming = null) =>
        OpenProductAsync(trust, WindowsNativeEpochFiles.ProductRoot, token, incoming);
    // An entry Setup did not create selects nothing. A native install still
    // refuses it when it opens the store, before Setup changes anything.
    internal static async Task<WindowsNativeInstalledSelection?> OpenProductAsync(INativePackageAuthenticator trust, string productRoot, CancellationToken token, IAuthenticatedNativePackage? incoming = null)
    {
        switch (WindowsNativeEpochFiles.ObserveStore(productRoot))
        {
            case NativeStorePresence.Absent or NativeStorePresence.Foreign: return null;
            case NativeStorePresence.DeletePending: throw WindowsNativeEpochFiles.StoreIsBeingDeleted(productRoot);
            case NativeStorePresence.Present or NativeStorePresence.Unreadable: break;
            default: throw new UnreachableException();
        }
        // Opening the store for Setup would put its lock back beside the notes,
        // and then they are not alone. A native version that starts with the
        // hold does not exist yet.
        if (WindowsNativeEpochFiles.Present(Path.Combine(productRoot, NativeSetAsideNote.FileName)))
        {
            return incoming is null ? null : throw new InvalidOperationException("This version of OpenBlade cannot be installed on this computer, because damaged records were set aside here. Nothing was changed.");
        }
        var files = WindowsNativeEpochFiles.OpenProductForSetup(productRoot);
        try { return await RecoverAndOpenForSetupAsync(trust, files, token, incoming); }
        catch { files.Dispose(); throw; }
    }
    // Setup's own first step on a store: what earlier runs left unfinished
    // before they selected anything is out of the way before it is judged.
    internal static Task<WindowsNativeInstalledSelection?> RecoverAndOpenForSetupAsync(INativePackageAuthenticator trust, WindowsNativeEpochFiles files, CancellationToken token, IAuthenticatedNativePackage? incoming = null, ManagedMailboxStorage? storage = null)
    {
        files.CompleteInterruptedBootstrap();
        _ = WindowsNativeAbandonedPreparation.MoveAside(files);
        return OpenForSetupAsync(trust, files, token, incoming, storage);
    }
    internal static async Task<WindowsNativeInstalledSelection?> OpenForSetupAsync(INativePackageAuthenticator trust, WindowsNativeEpochFiles files, CancellationToken token, IAuthenticatedNativePackage? incoming = null, ManagedMailboxStorage? storage = null)
    {
        var writer = files.AcquireWriter();
        try
        {
            if (incoming is not null) { NativeOwnerCustody.RequireOpenableForIncoming(files, incoming.Service); }
            var inspection = WindowsNativeRecoveryState.Inspect(files, incoming);
            if (inspection.State == NativeInstallationState.VerifiedBootstrap)
            {
                if (incoming?.Service.RequiresMailboxHandoff == true) { AuthenticateMailboxHistory(); }
                writer.Dispose(); files.Dispose(); return null;
            }
            if (inspection.State == NativeInstallationState.UnresolvedHistory)
            {
                if (inspection.Selection is not null || WindowsNativeEpochTransaction.ReadFrontier(files) is not null)
                { throw new NativeRecoveryException(NativeRecoveryReason.UnknownBootstrapHistory, "Native selection is inconsistent with preserved history; no reset was performed."); }
                // Begin preserves a fresh refusal too. Reject incompatible
                // verified incoming composition before the runner stops anything.
                if (incoming is not null && !incoming.Service.RequiresMailboxHandoff)
                { throw new NativeRecoveryException(NativeRecoveryReason.UnknownBootstrapHistory, "Incoming package cannot renew retained mailbox preparation history."); }
                AuthenticateMailboxHistory();
                writer.Dispose(); files.Dispose(); return null;
            }
            // Before the predecessor below is recovered or Setup stops anything.
            if (incoming is not null) { NativePackageOrder.RequireNotOlder(files, trust, incoming); }
            var value = await OpenWithWriterAsync(trust, files, inspection.Selection!, writer, token,
                inspection.State == NativeInstallationState.InterruptedPublication);
            value.incoming = incoming?.Service;
            // No native Service runs from a retired generation, so its records can
            // be read before anything stops. Those of another one wait for Retire.
            if (value.incoming is not null && value.Record.Phase == NativeEpochPhase.Retired)
            {
                try
                {
                    using var owner = NativeOwnerCustody.AcquireRetiredOwner(files);
                    NativeOwnerCustody.RequireInheritable(files, owner, value.incoming);
                }
                catch { value.Dispose(); throw; }
            }
            return value;
        }
        catch { writer.Dispose(); throw; }
        void AuthenticateMailboxHistory()
        {
            using var native = ManagedMailboxNativeCustody.AcquireUnderWriter(files.RetainView(), trust);
            var resolvedStorage = ManagedMailboxStorage.Resolve(native, storage);
            WindowsManagedMailboxRun.AuthenticateLegacyTerminal(native, resolvedStorage);
            using var managed = resolvedStorage.OpenManaged();
            ManagedMailboxRecovery.AuthenticateRetainedTerminals(managed, native);
        }
    }
    internal static async Task<WindowsNativeInstalledSelection> OpenAsync(INativePackageAuthenticator trust, WindowsNativeEpochFiles files, CancellationToken token)
    {
        var writer = files.AcquireWriter();
        try { return await OpenWithWriterAsync(trust, files, files.ReadCurrent() ?? throw new IOException("Native selection is unavailable."), writer, token, false); }
        catch { writer.Dispose(); throw; }
    }
    private static async Task<WindowsNativeInstalledSelection> OpenWithWriterAsync(INativePackageAuthenticator trust, WindowsNativeEpochFiles files, byte[] selected,
        IDisposable writer, CancellationToken token, bool interrupted, bool historical = false, bool preparation = false, byte[]? preparationOrigin = null)
    {
        var value = new WindowsNativeInstalledSelection(files, selected);
        try
        {
            value.held.Add(writer);
            if (!interrupted && !historical) { value.RequireCurrent(); }
            string directory = Path.Combine(files.Root, value.Record.Epoch);
            value.held.Add(files.RetainDirectory(directory));
            value.held.Add(files.RetainDirectory(Path.Combine(directory, "app")));
            byte[] Read(string name, int max = 16384)
            {
                string path = Path.Combine(directory, name);
                if (preparation && name == "origin.bin" && preparationOrigin is not null && ManagedMailboxRecovery.ReadOptional(files, path) is null)
                { return preparationOrigin; }
                var stream = files.OpenFile(path); value.held.Add(stream);
                return WindowsNativeEpochFiles.ReadBounded(stream, max);
            }
            byte[] phase = preparation ? Read("origin.bin") : Read(value.Record.Phase + ".bin");
            if (!phase.AsSpan().SequenceEqual(selected)) { throw new InvalidDataException("Native phase differs."); }
            byte[] projection = Read("verification.bin", 2048);
            byte[] record = Read("package.bin");
            var (_, fields) = NativePackageRecipe.ReadPackageRecord(record);
            if (NativeCanonical.Digest(record) != value.Record.Package || fields[11] != NativeCanonical.Digest(projection))
            { throw new InvalidDataException("Native cleanup package commitment differs."); }
            var original = files.OpenFile(Path.Combine(directory, "package.exe"));
            value.package = await trust.OpenRetainedNativeAsync(original, Read("release.json", 4096), Read("release.sig", 64), projection, token);
            byte[] roles = Read("roles.bin", 4096);
            var origin = NativeEpochRecord.Parse(Read("origin.bin"));
            if (origin.Phase != NativeEpochPhase.Provisional || origin with { Phase = value.Record.Phase, Readiness = value.Record.Readiness } != value.Record
                || value.Record.ServiceId != value.package.Service.Id || value.Record.AgentId != value.package.Agent.Id
                || value.Record.GuardianId != value.package.Guardian?.Id
                || !roles.AsSpan().SequenceEqual(value.package.Inventory) || !value.package.Record.AsSpan().SequenceEqual(record)) { throw new InvalidDataException("Native cleanup original signed package differs."); }
            foreach (var role in value.package.Roles())
            {
                var stream = files.OpenFile(Path.Combine(directory, role.Entry)); value.held.Add(stream);
                if (stream.Length != role.Artifact.Size || Convert.ToHexStringLower(System.Security.Cryptography.SHA256.HashData(stream)) != role.Artifact.Sha256)
                { throw new InvalidDataException("Native cleanup executable differs."); }
            }
            if (interrupted)
            {
                // Authenticate the exact signed package and phase above before
                // finishing metadata publication. This grants no drain authority.
                Recover(value.Record.Phase == NativeEpochPhase.Retired ? NativeRecoveryReason.RetirementPublicationFailed : NativeRecoveryReason.InterruptedPublication,
                    () =>
                    {
                        WindowsNativeEpochTransaction.RecoverUnresolvedPublicationUnderWriter(files, NativeCanonical.Digest(selected),
                            retirementAdmission: value.AcquireRetirementProof);
                        return true;
                    });
                value.selected = files.ReadCurrent()!;
                value.Record = NativeEpochRecord.Parse(value.selected);
            }
            if (!historical) { value.RequireCurrent(); }
            return value;
        }
        catch { value.Dispose(); throw; }
    }
    // Caller retains the epoch writer, original attempt custody and owner lock.
    // Historical authentication grants no selection or startup authority.
    internal static Task<WindowsNativeInstalledSelection> AuthenticateManagedHistoryAsync(INativePackageAuthenticator trust,
        WindowsNativeEpochFiles files, NativeEpochRecord record, bool preparation, CancellationToken token, byte[]? preparationOrigin = null) =>
        OpenWithWriterAsync(trust, files, record.Encode(), new NoLease(), token, false, historical: true, preparation: preparation, preparationOrigin: preparationOrigin);

    internal void RequireCurrent()
    {
        string? frontier = Directory.EnumerateFiles(files.Root, "selection-*.bin").Order(StringComparer.Ordinal).LastOrDefault();
        if (frontier is null || !(files.ReadCurrent() ?? []).AsSpan().SequenceEqual(selected)) { throw new IOException("Native cleanup selection changed."); }
        using var held = files.OpenFile(frontier);
        WindowsNativeEpochFiles.RequireExact(held, selected);
        if (Path.GetFileName(frontier) != $"selection-{Record.Ordinal:D20}-{(int)Record.Phase}.bin") { throw new IOException("Native cleanup frontier differs."); }
    }
    // handback receives a crashed generation's unsettled obligations before its
    // retirement proof commits to them. Without it such history stays fenced.
    internal void RetireRecoverableSelection(uint? expectedPid = null, long? expectedCreated = null, WindowsNativeHandbackWriter? handback = null) =>
        Retire(neverStarted: false, expectedPid, expectedCreated, handback);
    // The same retirement for an epoch no native process can have started
    // from. That is read again from disk under the held writer and attempt
    // custody, so no caller's own flag can stand in for it.
    internal void RetireNeverStarted() => Retire(neverStarted: true, null, null, null);
    internal bool ProvedNeverStarted { get; private set; }
    // False while a retirement refused or was never asked for: the epoch, its
    // history and what the managed Service inherits are as this found them.
    internal bool RetirementMayHaveBegun { get; private set; }
    // Whether an earlier run ended inside the retirement. The epoch is still
    // selected then, but the native launcher refuses it over either record.
    internal bool CanNoLongerStart
    {
        get
        {
            string directory = Path.Combine(files.Root, Record.Epoch);
            return WindowsNativeEpochFiles.Present(Path.Combine(directory, "Retired.bin"))
                || package!.Service.HasStartupCustody && Directory.EnumerateFileSystemEntries(Path.Combine(directory, "attempts"), "exited-*").Any();
        }
    }
    private void Retire(bool neverStarted, uint? expectedPid, long? expectedCreated, WindowsNativeHandbackWriter? handback)
    {
        RequireCurrent();
        if (Record.Phase == NativeEpochPhase.Retired)
        {
            if (neverStarted) { RequireNeverStarted(); }
            if (HasThermalNamespace()) { using var fresh = AcquireRetirementProof(Record); }
            return;
        }
        string directory = Path.Combine(files.Root, Record.Epoch);
        if (!package!.Service.HasStartupCustody)
        { throw new NativeRecoveryException(NativeRecoveryReason.LegacyLaunchEvidenceUnavailable, "Legacy native stopped state lacks original launch/drain evidence; history was preserved."); }
        using var attempts = Recover(NativeRecoveryReason.UnknownAttemptHistory,
            () => files.RetainDirectory(Path.Combine(directory, "attempts")));
        // Sharing/ACL/content failures all mean active or unknown custody.
        using var custody = AcquireRecoveryCustody(Path.Combine(directory, "attempts", "custody.lock"));
        Recover(NativeRecoveryReason.ActiveOrUnknownCustody, () =>
        {
            WindowsNativeEpochFiles.RequireExact(custody, NativeCanonical.Lines("OpenBlade.NativeServiceCustody.v1", Record.Epoch));
            return true;
        });
        RequireCurrent();
        if (neverStarted) { RequireNeverStarted(); }
        using var originals = AcquireThermalPredecessors();
        // Only a thermal producer journals every firmware write it may have
        // submitted, so only its exit can hand an open owner run to managed.
        using var owner = NativeOwnerCustody.AcquireRetiredOwner(files, exitedUnderCustody: package.Service.ThermalMutation && !neverStarted ? Record.Epoch : null);
        // The Service has stopped, so what it left is final and can be read. A refusal
        // here leaves the generation as it was, and Setup starts it again.
        if (incoming is not null) { NativeOwnerCustody.RequireInheritable(files, owner, incoming); }
        // Thermal and Driver-mode rows name an epoch only through a reference;
        // the lease above refuses a row that has none.
        if (neverStarted && (owner.Epochs.Contains(Record.Epoch) || owner.References.Any(reference => reference.Epoch == Record.Epoch)))
        { throw StartedOrUnknown(); }
        originals.RequireDrained(files, owner, Record.Epoch);
        // The attempt custody above is the proof that every process of this
        // generation has ended, drained or not.
        var ended = Recover(NativeRecoveryReason.UnknownAttemptHistory,
            () => WindowsNativeAttemptHistory.RequireEnded(files, Record, directory, package.Service, owner, expectedPid, expectedCreated));
        if (owner.Handback is { } inherited && inherited.Epoch == Record.Epoch)
        {
            if (handback is null)
            { throw new NativeRecoveryException(NativeRecoveryReason.FirmwareOwnerUnresolved, "Native history has unsettled obligations and no managed handback destination; history was preserved."); }
            RetirementMayHaveBegun = true;
            Recover(NativeRecoveryReason.RetirementPublicationFailed, () => { handback.Persist(files, inherited); return true; });
        }
        // Every refusal check has passed. The native launcher refuses an epoch
        // with an exit marker, so the markers are published only here, directly
        // before retirement. A rerun after a crash reuses each identical record.
        ProvedNeverStarted = neverStarted;
        RetirementMayHaveBegun = true;
        Recover(NativeRecoveryReason.RetirementPublicationFailed, () =>
        {
            PublishProofSnapshot(directory, ended.Proof);
            owner.PendingExit?.Publish(files);
            foreach (var exit in ended.Exits) { exit.Publish(files); }
            PublishRetirement(directory, owner);
            return true;
        });
    }
    // Setup records a submission before it asks Windows to start the epoch, and
    // the native launcher records its launch before it runs. Committed readiness
    // follows both.
    private void RequireNeverStarted()
    {
        string directory = Path.Combine(files.Root, Record.Epoch);
        if (WindowsNativeEpochFiles.Present(Path.Combine(directory, "submission.bin")) || WindowsNativeEpochFiles.Present(Path.Combine(directory, "Committed.bin"))
            || Directory.EnumerateFileSystemEntries(Path.Combine(directory, "attempts")).Any(entry => Path.GetFileName(entry) != "custody.lock"))
        { throw StartedOrUnknown(); }
    }
    private static NativeRecoveryException StartedOrUnknown() => new(NativeRecoveryReason.UnknownAttemptHistory,
        "Native startup may have been submitted for this epoch; it was not retired as never started.");
    private IDisposable AcquireRetirementProof(NativeEpochRecord proofRecord)
    {
        string directory = Path.Combine(files.Root, Record.Epoch);
        var attempts = Recover(NativeRecoveryReason.UnknownAttemptHistory,
            () => files.RetainDirectory(Path.Combine(directory, "attempts")));
        FileStream? custody = null;
        NativeOwnerCustody.OwnerLease? owner = null;
        ThermalPredecessors? originals = null;
        try
        {
            custody = AcquireRecoveryCustody(Path.Combine(directory, "attempts", "custody.lock"));
            Recover(NativeRecoveryReason.ActiveOrUnknownCustody, () =>
            {
                WindowsNativeEpochFiles.RequireExact(custody, NativeCanonical.Lines("OpenBlade.NativeServiceCustody.v1", Record.Epoch));
                return true;
            });
            originals = AcquireThermalPredecessors();
            owner = NativeOwnerCustody.AcquireRetiredOwner(files);
            originals.RequireDrained(files, owner, Record.Epoch);
            byte[] proof = Recover(NativeRecoveryReason.UnknownAttemptHistory,
                () => WindowsNativeAttemptHistory.RequireDrained(files, proofRecord, directory, package!.Service, owner));
            Recover(NativeRecoveryReason.RetirementPublicationFailed, () => { PublishProofSnapshot(directory, proof); return true; });
            return new RecoveryCustody(attempts, custody, owner, originals);
        }
        catch { owner?.Dispose(); originals?.Dispose(); custody?.Dispose(); attempts.Dispose(); throw; }
    }
    private sealed class RecoveryCustody(IDisposable attempts, IDisposable custody, IDisposable owner, IDisposable originals) : IDisposable
    {
        public void Dispose() { try { owner.Dispose(); } finally { try { originals.Dispose(); } finally { try { custody.Dispose(); } finally { attempts.Dispose(); } } } }
    }
    private bool HasThermalNamespace() => Directory.EnumerateFileSystemEntries(Path.Combine(files.Root, "owner"))
        .Any(p => WindowsNativeThermalHistory.IsNamespace(Path.GetFileName(p)));
    private ThermalPredecessors AcquireThermalPredecessors()
    {
        var result = new ThermalPredecessors();
        if (!HasThermalNamespace()) { return result; }
        try
        {
            int count = 0;
            foreach (string directory in Directory.EnumerateDirectories(files.Root))
            {
                string epoch = Path.GetFileName(directory);
                if (epoch == "owner" || epoch == Record.Epoch) { continue; }
                if (++count > 4096 || !NativeCanonical.IsHex(epoch, 32)) { throw new IOException("Unknown original thermal generation."); }
                byte[]? retired = ManagedMailboxRecovery.ReadOptional(files, Path.Combine(directory, "Retired.bin"));
                if (retired is null) { continue; }
                var record = NativeEpochRecord.Parse(retired);
                if (record.Phase != NativeEpochPhase.Retired || record.Epoch != epoch) { throw new IOException("Original thermal generation is unretired or differs."); }
                var original = AuthenticateManagedHistoryAsync(Trust, files.RetainView(), record, false, CancellationToken.None).GetAwaiter().GetResult();
                result.Held.Add(original);
                if (!original.ServiceArtifact.HasStartupCustody) { continue; }
                result.Held.Add(files.RetainDirectory(Path.Combine(directory, "attempts")));
                var custody = files.AcquireServiceCustody(Path.Combine(directory, "attempts", "custody.lock"), authenticatedLegacyCleanup: original.ServiceArtifact.Schema == 1);
                result.Held.Add(custody);
                WindowsNativeEpochFiles.RequireExact(custody, NativeCanonical.Lines("OpenBlade.NativeServiceCustody.v1", record.Epoch));
                result.Generations.Add(epoch, original);
            }
            return result;
        }
        catch { result.Dispose(); throw; }
    }
    private sealed class ThermalPredecessors : IDisposable
    {
        internal List<IDisposable> Held { get; } = [];
        internal Dictionary<string, WindowsNativeInstalledSelection> Generations { get; } = new(StringComparer.Ordinal);
        internal void RequireDrained(WindowsNativeEpochFiles files, NativeOwnerCustody.OwnerLease owner, string current)
        {
            foreach (string epoch in owner.Thermal.Epochs.Where(e => e != current))
            {
                if (!Generations.TryGetValue(epoch, out var original)) { throw new IOException("Thermal history lacks its original signed generation and custody."); }
                _ = WindowsNativeAttemptHistory.RequireDrained(files, original.Record, Path.Combine(files.Root, epoch), original.ServiceArtifact, owner);
            }
        }
        public void Dispose() { for (int i = Held.Count - 1; i >= 0; i--) { Held[i].Dispose(); } Held.Clear(); }
    }
    private static T Recover<T>(NativeRecoveryReason reason, Func<T> operation)
    {
        try { return operation(); }
        catch (NativeRecoveryException) { throw; }
        catch (Exception error) when (error is InvalidDataException or IOException or UnauthorizedAccessException)
        { throw new NativeRecoveryException(reason, "Native recovery refused uncertain evidence or publication; original history was retained.", error); }
    }
    private void PublishProofSnapshot(string directory, byte[] proof)
    {
        // Snapshot history has a separate bound from attempts. Old snapshots are
        // immutable audit evidence, never admission for a later phase/attempt set.
        const int maximumSnapshots = 16384;
        string snapshots = Path.Combine(directory, "retirement-proofs");
        if (!WindowsNativeEpochFiles.IsPresentDirectory(snapshots)) { files.CreateDirectoryOnce(snapshots); }
        using var pinned = files.RetainDirectory(snapshots);
        string path = Path.Combine(snapshots, NativeCanonical.Digest(proof) + ".bin");
        bool found = false;
        int count = 0;
        foreach (string existing in Directory.EnumerateFileSystemEntries(snapshots))
        {
            if (++count > maximumSnapshots) { throw new InvalidDataException("Native retirement snapshot history exceeds its bound."); }
            using var held = files.OpenFile(existing);
            string name = Path.GetFileName(existing);
            // A power loss before rename may leave an unpublished partial file.
            // Preserve bounded canonical staging files; they prove no drain.
            if (name.Length == 44 && name.StartsWith("receipt-", StringComparison.Ordinal) && name.EndsWith(".tmp", StringComparison.Ordinal)
                && NativeCanonical.IsHex(name[8..40], 32))
            {
                if (held.Length > 2048) { throw new InvalidDataException("Unpublished retirement snapshot exceeds its bound."); }
                continue;
            }
            byte[] bytes = WindowsNativeEpochFiles.ReadBounded(held, 2048);
            bool v4 = bytes.AsSpan().StartsWith("OpenBlade.NativeRetirementProof.v4\n"u8);
            bool v3 = v4 || bytes.AsSpan().StartsWith("OpenBlade.NativeRetirementProof.v3\n"u8);
            bool v2 = v3 || bytes.AsSpan().StartsWith("OpenBlade.NativeRetirementProof.v2\n"u8);
            string[] fields = NativeCanonical.ParseLines(bytes, v4 ? "OpenBlade.NativeRetirementProof.v4" : v3 ? "OpenBlade.NativeRetirementProof.v3" : v2 ? "OpenBlade.NativeRetirementProof.v2" : "OpenBlade.NativeRetirementProof.v1", v4 ? 10 : v3 ? 9 : v2 ? 8 : 7);
            if (Path.GetFileName(existing) != NativeCanonical.Digest(bytes) + ".bin" || fields[0] != Record.Epoch
                || !IsDigest(fields[1]) || !IsDigest(fields[2]) || !IsDigest(fields[5]) || v2 && !IsDigest(fields[6]) || v3 && !IsDigest(fields[7]) || v4 && !IsDigest(fields[8])
                || fields[3] is not ("submission-retained" or "never-submitted")
                || fields[4] is not ("no-admitted-metadata-attempt" or "all-metadata-attempts-drained") && !(v2 && fields[4] == "metadata-attempts-classified"))
            { throw new InvalidDataException("Native retirement snapshot is malformed or differs from its content address."); }
            if (existing == path)
            {
                if (!bytes.AsSpan().SequenceEqual(proof)) { throw new InvalidDataException("Fresh retirement snapshot differs."); }
                found = true;
            }
        }
        if (!found)
        {
            if (count == maximumSnapshots) { throw new InvalidDataException("Native retirement snapshot budget is exhausted."); }
            files.Publish(path, proof);
        }
        using var current = files.OpenFile(path);
        WindowsNativeEpochFiles.RequireExact(current, proof);
    }
    private static bool IsDigest(string value) => value.Length == 64 && value.All(c => c is >= '0' and <= '9' or >= 'a' and <= 'f');
    private FileStream AcquireRecoveryCustody(string path)
    {
        try { return files.AcquireServiceCustody(path, authenticatedLegacyCleanup: package!.Service.Schema == 1 && package.Service.HasStartupCustody); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        { throw new NativeRecoveryException(NativeRecoveryReason.ActiveOrUnknownCustody, "Native service custody is active or unavailable; recovery did not infer process exit or drain.", error); }
    }
    private void PublishRetirement(string directory, NativeOwnerCustody.OwnerLease owner)
    {
        // Caller holds this independent lease through final publication/readback.
        ArgumentNullException.ThrowIfNull(owner);
        RequireCurrent();
        var retired = Record with { Phase = NativeEpochPhase.Retired, Readiness = new string('0', 64) };
        byte[] bytes = retired.Encode();
        string intent = Path.Combine(directory, "Retired.bin");
        if (PresentFile(intent)) { using var existing = files.OpenFile(intent); WindowsNativeEpochFiles.RequireExact(existing, bytes); }
        else { files.Publish(intent, bytes); }
        string frontier = Path.Combine(files.Root, $"selection-{Record.Ordinal:D20}-3.bin");
        if (PresentFile(frontier)) { using var existing = files.OpenFile(frontier); WindowsNativeEpochFiles.RequireExact(existing, bytes); }
        else { files.Publish(frontier, bytes); }
        files.PublishCurrent(bytes);
        if (!(files.ReadCurrent() ?? []).AsSpan().SequenceEqual(bytes)) { throw new IOException("Native retirement publication is unresolved."); }
        selected = bytes; Record = retired;
    }
    private static bool PresentFile(string path)
    {
        try { _ = File.GetAttributes(path); return true; }
        catch (FileNotFoundException) { return false; }
    }
    public void Dispose()
    {
        package?.Dispose(); package = null;
        for (int i = held.Count - 1; i >= 0; i--) { held[i].Dispose(); }
        held.Clear(); files.Dispose();
    }
    private sealed class NoLease : IDisposable { public void Dispose() { } }
}
