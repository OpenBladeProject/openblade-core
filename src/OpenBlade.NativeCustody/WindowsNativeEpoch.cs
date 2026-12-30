using System.Globalization;
using System.Security.Cryptography;

namespace OpenBlade.NativeCustody;

internal enum NativeEpochPhase { Provisional, Committed, Unresolved, Retired }
internal enum NativeEpochBoundary { Reserved, PackageWritten, OriginWritten, PhaseWritten, FrontierWritten, SelectionPublished, EvidenceRetaining, EvidenceRetained, AdmissionRequested, HandoffAcquired }

internal sealed record NativeEpochRecord(NativeEpochPhase Phase, string Epoch, string Predecessor,
    long Ordinal, string Installation, string Package, string Request, string ServiceId, string AgentId,
    string Readiness, string Owner, string? GuardianId = null)
{
    // The package version this record names: only a package with the Fan Stop guardian has its id.
    internal NativePackageRecipe Recipe => NativePackageRecipe.For(GuardianId is not null);

    internal byte[] Encode()
    {
        string[] fields = [Phase.ToString(), Epoch,
            Predecessor, Ordinal.ToString(CultureInfo.InvariantCulture), Installation, Package, Request,
            ServiceId, AgentId, Readiness, Owner];
        return NativeCanonical.Lines(Recipe.EpochHeader, GuardianId is null ? fields : [.. fields, GuardianId]);
    }

    internal static NativeEpochRecord Parse(byte[] bytes)
    {
        var recipe = NativePackageRecipe.OfEpochRecord(bytes);
        string[] f = NativeCanonical.ParseLines(bytes, recipe.EpochHeader, recipe.EpochLines);
        string? guardian = recipe.HasGuardian ? f[11] : null;
        if (!Enum.TryParse<NativeEpochPhase>(f[0], out var phase) || !Enum.IsDefined(phase) || phase.ToString() != f[0]
            || !NativeCanonical.IsHex(f[1], 32) || f[1].All(c => c == '0') || !NativeCanonical.IsHex(f[2], 64)
            || !long.TryParse(f[3], NumberStyles.None, CultureInfo.InvariantCulture, out long ordinal) || ordinal < 1
            || ordinal.ToString(CultureInfo.InvariantCulture) != f[3]
            || !NativeCanonical.IsHex(f[4], 32) || !NativeCanonical.IsHex(f[5], 64) || !NativeCanonical.IsHex(f[6], 32)
            || !NativeCanonical.IsHex(f[9], 64) || !NativeCanonical.IsHex(f[10], 64)
            || f[7].Length != 72 || !f[7].EndsWith("-service", StringComparison.Ordinal) || !NativeCanonical.IsHex(f[7][..64], 64)
            || f[8].Length != 70 || !f[8].EndsWith("-agent", StringComparison.Ordinal) || !NativeCanonical.IsHex(f[8][..64], 64)
            || guardian is not null && (guardian.Length != 73 || !guardian.EndsWith("-guardian", StringComparison.Ordinal) || !NativeCanonical.IsHex(guardian[..64], 64))
            || (phase == NativeEpochPhase.Committed) == (f[9] == new string('0', 64)))
        { throw new InvalidDataException("Native epoch record fields are invalid."); }
        NativePackageRecipe.RequireOneBuild(f[7], f[8], guardian);
        return new(phase, f[1], f[2], ordinal, f[4], f[5], f[6], f[7], f[8], f[9], f[10], guardian);
    }

    // Whether a store that selects this record stops this build's managed
    // Service. A record of a version that this build does not admit does so in
    // every phase, because the Service cannot read that it is retired.
    internal static bool FencesManagedService(byte[] selected) =>
        !NativePackageRecipe.AdmitsEpochRecord(selected) || Parse(selected).Phase != NativeEpochPhase.Retired;
}

// Exclusive writer ownership lasts through Setup's transaction. A lock is never
// interpreted as proof that an old native worker drained or that HID is available.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class WindowsNativeEpochTransaction : IDisposable
{
    private readonly WindowsNativeEpochFiles files;
    private readonly FileStream writer;
    private readonly WindowsNativeEpochFiles.DirectoryLease generation;
    private readonly List<IDisposable> evidence = [];
    private readonly Dictionary<string, FileStream> heldEvidence;
    private WindowsNativeEpochFiles.DirectoryLease? heldApp;
    private byte[] selected;
    private NativeEpochRecord current;
    private bool denied;
    internal string GenerationDirectory { get; }
    internal string ServicePath => Path.Combine(GenerationDirectory, "app", "OpenBlade.Service.exe");
    internal string AgentPath => Path.Combine(GenerationDirectory, "app", "OpenBlade.SessionAgent.exe");
    internal NativeEpochRecord Record => current;
    internal byte[] ProvisionalCommitment => SHA256.HashData(selected);

    private WindowsNativeEpochTransaction(WindowsNativeEpochFiles files, FileStream writer,
        WindowsNativeEpochFiles.DirectoryLease generation, string directory, NativeEpochRecord current,
        Dictionary<string, FileStream> heldEvidence, WindowsNativeEpochFiles.DirectoryLease heldApp)
    {
        this.files = files;
        this.writer = writer;
        this.generation = generation;
        this.heldEvidence = heldEvidence;
        this.heldApp = heldApp;
        GenerationDirectory = directory;
        this.current = current;
        selected = current.Encode();
    }

    internal static WindowsNativeEpochTransaction Begin(WindowsNativeEpochFiles files, IAuthenticatedNativePackage package,
        Guid request, string? explicitlyRecoverCurrent = null,
        Action<NativeEpochBoundary>? testCrashBoundary = null, WindowsManagedMailboxTransfer? managedTransfer = null,
        ManagedMailboxStorage? storage = null, NativeEpochReservation? reservation = null)
    {
        if (request == Guid.Empty) { throw new InvalidDataException("Native epoch requires a fresh Setup request."); }
        // A package version that is not admitted is refused here, before anything is reserved.
        var candidates = package.Roles();
        testCrashBoundary?.Invoke(NativeEpochBoundary.AdmissionRequested);
        var writer = files.AcquireWriter();
        WindowsNativeEpochFiles.DirectoryLease? generation = null;
        WindowsNativeEpochPreparation? preparation = null;
        try
        {
            byte[]? previous = files.ReadCurrent();
            RequireFrontier(files, previous);
            // Authenticate retained canceled preparations under this SAME writer.
            // Acquire original custody/owner before handoff exclusion, matching
            // startup/maintenance lock order. Never reacquire our own writer.
            // An abandoned preparation of this identical package that stopped
            // after package.bin and before its frontier write is superseded and
            // kept (#1062); one that stopped before package.bin still fences.
            if (!package.Service.RequiresMailboxHandoff && previous is null && WindowsNativeRecoveryState.Inspect(files, package).State != NativeInstallationState.VerifiedBootstrap)
            { throw new NativeRecoveryException(NativeRecoveryReason.UnknownBootstrapHistory, "Native bootstrap admission changed; preserved mappings/reservations/ownership were not reset."); }
            using var prefix = package.Service.RequiresMailboxHandoff ? ManagedMailboxNativeCustody.AcquireUnderWriter(files.RetainView(), package.Authenticator) : null;
            // After the owner admission above has named any record it cannot read. A
            // build without a prefix opens none of them, so their names are enough.
            if (prefix is null) { NativeOwnerCustody.RequireOpenableForIncoming(files, package.Service); } else { prefix.RequireInheritableBy(package.Service); }
            using var legacyAdmission = prefix is null ? null : WindowsManagedMailboxRun.AcquireLegacyExclusion(prefix, storage);
            using var handoff = package.Service.RequiresMailboxHandoff
                ? (managedTransfer ?? throw new IOException("A real managed transport handoff is required for native observation.")).AcquireForBegin(package, request) : null;
            if (prefix is not null)
            {
                handoff!.AuthenticatePrefix(prefix);
            }
            testCrashBoundary?.Invoke(NativeEpochBoundary.HandoffAcquired);
            var predecessor = previous is null ? null : NativeEpochRecord.Parse(previous);
            if (predecessor is { Phase: NativeEpochPhase.Provisional or NativeEpochPhase.Unresolved }
                && (explicitlyRecoverCurrent is null || NativeCanonical.Digest(previous!) != explicitlyRecoverCurrent))
            { throw new InvalidDataException("Unresolved native publication requires explicit recovery; no fallback or replay."); }
            if (explicitlyRecoverCurrent is not null && (previous is null || NativeCanonical.Digest(previous) != explicitlyRecoverCurrent))
            { throw new InvalidDataException("Recovery selection changed."); }
            if (predecessor is not null && predecessor.Installation != package.Installation)
            { throw new InvalidDataException("Native epoch installation substitution."); }
            // Refuse conflicting mappings across every retained epoch, including
            // abandoned preparations. An artifact ID never acquires a new digest.
            foreach (string other in Directory.EnumerateDirectories(files.Root))
            {
                string record = Path.Combine(other, "package.bin");
                if (!File.Exists(record)) { continue; }
                using var priorDirectory = files.RetainDirectory(other);
                using var held = files.OpenFile(record);
                byte[] priorBytes = WindowsNativeEpochFiles.ReadBounded(held, 16384);
                bool legacy = System.Text.Encoding.ASCII.GetString(priorBytes).StartsWith("OpenBlade.NativePackage.v1\n", StringComparison.Ordinal);
                string[] prior;
                if (legacy) { prior = NativeCanonical.ParseLines(priorBytes, "OpenBlade.NativePackage.v1", 12)[8..10]; }
                else
                {
                    var (recipe, fields) = NativePackageRecipe.ReadPackageRecord(priorBytes);
                    prior = [.. recipe.Images.Select(image => fields[image.RecordField])];
                }
                foreach (string encoded in prior)
                {
                    byte[] priorArtifact = NativeCanonical.Base64(encoded, "OpenBlade.NativePackage");
                    string[] artifact = NativeArtifact.RecordFields(priorArtifact);
                    foreach (var candidate in candidates.Select(role => role.Artifact))
                    {
                        if (artifact[0] == candidate.Id && !priorArtifact.AsSpan().SequenceEqual(candidate.Encode()))
                        { throw new InvalidDataException("Native artifact ID already maps to different bytes or provenance."); }
                    }
                }
            }
            if (!package.Service.HasStartupCustody)
            { throw new InvalidDataException("Native startup requires a custody-capable signed service artifact."); }
            string epoch = Guid.NewGuid().ToString("N");
            string directory = Path.Combine(files.Root, epoch);
            reservation?.Bind(epoch, previous);
            files.CreateDirectoryOnce(directory);
            generation = files.RetainDirectory(directory);
            testCrashBoundary?.Invoke(NativeEpochBoundary.Reserved);
            preparation = new(files, package, directory, resume: false);
            var (value, selection) = preparation.Write(epoch, previous, request, CaptureStartupOwner(epoch, request), handoff, testCrashBoundary);
            RequireUnchanged(files, previous);
            PublishFrontier(files, value, selection);
            testCrashBoundary?.Invoke(NativeEpochBoundary.FrontierWritten);
            files.PublishCurrent(selection);
            testCrashBoundary?.Invoke(NativeEpochBoundary.SelectionPublished);
            if (!(files.ReadCurrent() ?? []).AsSpan().SequenceEqual(selection))
            { throw new IOException("Native provisional publication readback is unresolved."); }
            var (written, app) = preparation.TakeHeld();
            var transaction = new WindowsNativeEpochTransaction(files, writer, generation, directory, value, written, app);
            generation = null;
            try { transaction.RetainEvidence(testCrashBoundary); testCrashBoundary?.Invoke(NativeEpochBoundary.EvidenceRetained); return transaction; }
            catch { transaction.Dispose(); throw; }
        }
        catch
        {
            preparation?.Dispose();
            generation?.Dispose(); writer.Dispose(); throw;
        }
    }

    // Finishes, after Begin failed, the preparation it reserved, so that the
    // one existing retirement can close it. Returns whether the epoch now has a
    // selection to retire. Nothing is ever started from it.
    //
    // The managed Service refuses a preparation nothing accounts for. One that
    // recorded its managed transfer is accounted for: the Service cancels it
    // through that transfer, so it stays as it is once custody confirms that.
    // Any other is completed with the bytes Begin was writing and published as
    // Begin publishes it, so each interruption in between is one that Begin
    // itself can leave and Setup already recovers or keeps fenced.
    internal static bool FinishPreparation(WindowsNativeEpochFiles files, IAuthenticatedNativePackage package, Guid request,
        NativeEpochReservation reservation, WindowsManagedMailboxTransfer? managedTransfer = null, Action<NativeEpochBoundary>? testCrashBoundary = null)
    {
        string epoch = reservation.Epoch ?? throw new InvalidOperationException("Begin reserved no native epoch.");
        string directory = Path.Combine(files.Root, epoch);
        using var writer = files.AcquireWriter();
        byte[]? frontier = ReadFrontier(files);
        if (frontier is not null && NativeEpochRecord.Parse(frontier).Epoch == epoch) { return true; }
        if (!WindowsNativeEpochFiles.Present(directory + ".reserved") && !WindowsNativeEpochFiles.Present(directory)) { return false; }
        RequireFrontier(files, reservation.Previous);
        RequireUnchanged(files, reservation.Previous);
        if (managedTransfer is not null && WindowsNativeEpochFiles.Present(Path.Combine(directory, "preparation.bin")))
        {
            using var native = ManagedMailboxNativeCustody.AcquireUnderWriter(files.RetainView(), package.Authenticator);
            if (!managedTransfer.Cancels(native, epoch)) { throw new IOException("Native preparation belongs to another managed transfer."); }
            return false;
        }
        using var handoff = package.Service.RequiresMailboxHandoff
            ? (managedTransfer ?? throw new IOException("A real managed transport handoff is required for native observation.")).AcquireForBegin(package, request) : null;
        files.CompleteDirectoryOnce(directory);
        using var generation = files.RetainDirectory(directory);
        using var preparation = new WindowsNativeEpochPreparation(files, package, directory, resume: true);
        var (value, selection) = preparation.Write(epoch, reservation.Previous, request, CaptureStartupOwner(epoch, request), handoff, testCrashBoundary);
        RequireUnchanged(files, reservation.Previous);
        PublishFrontier(files, value, selection);
        testCrashBoundary?.Invoke(NativeEpochBoundary.FrontierWritten);
        files.PublishCurrent(selection);
        testCrashBoundary?.Invoke(NativeEpochBoundary.SelectionPublished);
        return true;
    }

    private static void RequireUnchanged(WindowsNativeEpochFiles files, byte[]? previous)
    {
        if (!(files.ReadCurrent() ?? []).AsSpan().SequenceEqual(previous ?? []))
        { throw new InvalidDataException("Native predecessor selection changed while preparing publication."); }
    }

    private static byte[] CaptureStartupOwner(string epoch, Guid request)
    {
#if OPENBLADE_NATIVE_PACKAGE_TESTS
        // Inert private-filesystem test data; never present in product builds.
        return new NativeStartupOwner(epoch, request.ToString("N"), 17, 1, 0, @"C:\offline\Setup.exe").Encode();
#else
        using var process = System.Diagnostics.Process.GetCurrentProcess();
        return new NativeStartupOwner(epoch, request.ToString("N"), checked((uint)process.Id), process.StartTime.ToUniversalTime().ToFileTimeUtc(),
            checked((uint)process.SessionId), process.MainModule?.FileName ?? throw new IOException("Setup main module is unavailable.")).Encode();
#endif
    }

    private void RetainEvidence(Action<NativeEpochBoundary>? testCrashBoundary)
    {
        // This runs after the frontier write, where a failure needs explicit
        // recovery, so it opens nothing by name. Begin took each handle before
        // the frontier: the app pin and each published record right after its
        // creation, the written evidence from its creation. They are checked
        // again here (#1062).
        var app = heldApp ?? throw new InvalidOperationException("Native app directory was not retained.");
        heldApp = null;
        evidence.Add(app);
        files.VerifyHeldDirectory(app, Path.Combine(GenerationDirectory, "app"));
        foreach (string name in (string[])["startup-owner.bin", "verification.bin", "release.json", "release.sig", "package.bin", "roles.bin", "package.exe", "origin.bin",
            .. current.Recipe.Images.Select(image => image.Entry)])
        {
            if (!heldEvidence.Remove(name, out var stream))
            { throw new InvalidOperationException("Native evidence was not retained from its creation: " + name); }
            evidence.Add(stream);
            files.VerifyHeldFile(stream, Path.Combine(GenerationDirectory, name));
            testCrashBoundary?.Invoke(NativeEpochBoundary.EvidenceRetaining);
        }
        if (heldEvidence.Count != 0) { throw new InvalidOperationException("Native evidence was written but not retained."); }
    }

    internal void MarkStartupSubmitted()
    {
        RequireProvisional();
        byte[] bytes = NativeCanonical.Lines("OpenBlade.NativeStartupSubmission.v1", current.Epoch, current.Request,
            NativeCanonical.Digest(selected), current.Package, current.ServiceId);
        files.Publish(Path.Combine(GenerationDirectory, "submission.bin"), bytes);
        using var readback = files.OpenFile(Path.Combine(GenerationDirectory, "submission.bin"));
        WindowsNativeEpochFiles.RequireExact(readback, bytes);
    }

    internal void RequireProvisional()
    {
        RequireCurrent();
        if (current.Phase != NativeEpochPhase.Provisional) { throw new InvalidOperationException("Native startup is not provisional."); }
    }

    internal void CommitAfterBoundReadiness(string readinessDigest, Action<NativeEpochBoundary>? testCrashBoundary = null)
    {
        RequireProvisional();
        if (!NativeCanonical.IsHex(readinessDigest, 64) || readinessDigest.All(c => c == '0'))
        { throw new InvalidDataException("Native commit lacks correctly bound readiness."); }
        Transition(current with { Phase = NativeEpochPhase.Committed, Readiness = readinessDigest }, testCrashBoundary);
    }

    internal void MarkUnresolved()
    {
        RequireCurrent();
        if (current.Phase != NativeEpochPhase.Provisional) { throw new InvalidOperationException("Only a provisional epoch may become unresolved."); }
        Transition(current with { Phase = NativeEpochPhase.Unresolved });
    }

    // Retires package selection only, never an ownership/drain certificate.
    internal void RetirePackageSelection(Action<NativeEpochBoundary>? testCrashBoundary = null)
    {
        RequireCurrent();
        if (current.Phase != NativeEpochPhase.Committed) { throw new InvalidOperationException("Package selection is not committed."); }
        Transition(current with { Phase = NativeEpochPhase.Retired, Readiness = new string('0', 64) }, testCrashBoundary);
    }

    private void Transition(NativeEpochRecord next, Action<NativeEpochBoundary>? testCrashBoundary = null)
    {
        try
        {
            byte[] bytes = next.Encode();
            files.Publish(Path.Combine(GenerationDirectory, next.Phase + ".bin"), bytes);
            testCrashBoundary?.Invoke(NativeEpochBoundary.PhaseWritten);
            RequireCurrent();
            PublishFrontier(files, next, bytes);
            testCrashBoundary?.Invoke(NativeEpochBoundary.FrontierWritten);
            files.PublishCurrent(bytes);
            testCrashBoundary?.Invoke(NativeEpochBoundary.SelectionPublished);
            if (!(files.ReadCurrent() ?? []).AsSpan().SequenceEqual(bytes)) { throw new IOException("Native phase publication readback differs."); }
            selected = bytes;
            current = next;
        }
        catch { denied = true; throw; }
    }

    internal static string FrontierName(NativeEpochRecord record) => $"selection-{record.Ordinal:D20}-{(int)record.Phase}.bin";

    private static void PublishFrontier(WindowsNativeEpochFiles files, NativeEpochRecord record, byte[] bytes)
        => files.Publish(Path.Combine(files.Root, FrontierName(record)), bytes);

    internal static byte[]? ReadFrontier(WindowsNativeEpochFiles files)
    {
        string? latest = Directory.EnumerateFiles(files.Root, "selection-*.bin").Order(StringComparer.Ordinal).LastOrDefault();
        if (latest is null) { return null; }
        using var held = files.OpenFile(latest);
        byte[] bytes = WindowsNativeEpochFiles.ReadBounded(held, 16384);
        var record = NativeEpochRecord.Parse(bytes);
        if (Path.GetFileName(latest) != FrontierName(record)) { throw new InvalidDataException("Native publication frontier name differs."); }
        return bytes;
    }

    internal static void RequireFrontier(WindowsNativeEpochFiles files, byte[]? expected)
    {
        if (!(ReadFrontier(files) ?? []).AsSpan().SequenceEqual(expected ?? []))
        { throw new IOException("Native publication is interrupted or selection was replayed; explicit recovery is required."); }
    }

    internal static void RecoverUnresolvedPublication(WindowsNativeEpochFiles files, string expectedFrontier,
        Action<NativeEpochBoundary>? testCrashBoundary = null)
    {
        using var owner = files.AcquireWriter();
        RecoverUnresolvedPublicationUnderWriter(files, expectedFrontier, testCrashBoundary);
    }

    internal static void RecoverUnresolvedPublicationUnderWriter(WindowsNativeEpochFiles files, string expectedFrontier,
        Action<NativeEpochBoundary>? testCrashBoundary = null, Func<NativeEpochRecord, IDisposable>? retirementAdmission = null)
    {
        byte[] prior = ReadFrontier(files) ?? throw new InvalidDataException("No native publication to recover.");
        if (NativeCanonical.Digest(prior) != expectedFrontier) { throw new InvalidDataException("Native recovery frontier changed."); }
        var record = NativeEpochRecord.Parse(prior);
        string retiredPath = Path.Combine(files.Root, record.Epoch, "Retired.bin");
        // A durable retirement intent may precede its frontier. Finish only that
        // exact attempt; an ordinary committed epoch is never retired by recovery.
        bool retirement = record.Phase == NativeEpochPhase.Retired
            || PresentRecoveryFile(retiredPath);
        var unresolved = record with
        {
            Phase = retirement ? NativeEpochPhase.Retired : NativeEpochPhase.Unresolved,
            Readiness = new string('0', 64)
        };
        byte[] bytes = unresolved.Encode();
        string directory = Path.Combine(files.Root, record.Epoch);
        using var pin = files.RetainDirectory(directory);
        using (var originFile = files.OpenFile(Path.Combine(directory, "origin.bin")))
        {
            var origin = NativeEpochRecord.Parse(WindowsNativeEpochFiles.ReadBounded(originFile, 16384));
            if (origin with { Phase = unresolved.Phase, Readiness = new string('0', 64) } != unresolved)
            { throw new InvalidDataException("Native recovery origin differs from its publication frontier."); }
        }
        if (retirement)
        {
            using var retiredFile = files.OpenFile(retiredPath);
            WindowsNativeEpochFiles.RequireExact(retiredFile, bytes);
            byte[] selected = files.ReadCurrent() ?? throw new InvalidDataException("Native retirement selection is absent.");
            var previous = NativeEpochRecord.Parse(selected);
            if (previous with { Phase = NativeEpochPhase.Retired, Readiness = new string('0', 64) } != unresolved)
            { throw new InvalidDataException("Native retirement selection differs from its exact attempt."); }
            using var previousFile = files.OpenFile(Path.Combine(directory, previous.Phase + ".bin"));
            WindowsNativeEpochFiles.RequireExact(previousFile, selected);
        }
        // Even metadata reconciliation must freshly authenticate the current
        // attempt set under custody before finishing retirement publication.
        using var retirementProof = retirement
            ? (retirementAdmission ?? throw new NativeRecoveryException(NativeRecoveryReason.RetirementPublicationFailed,
                "Retirement reconciliation requires fresh authenticated attempt custody."))(NativeEpochRecord.Parse(files.ReadCurrent()!))
            : null;
        // Explicit recovery reconciles an already-created exact phase/frontier;
        // it never repeats native startup, readiness, retirement or a hardware write.
        EnsureExactOrPublish(files, Path.Combine(directory, unresolved.Phase + ".bin"), bytes);
        testCrashBoundary?.Invoke(NativeEpochBoundary.PhaseWritten);
        EnsureExactOrPublish(files, Path.Combine(files.Root, FrontierName(unresolved)), bytes);
        testCrashBoundary?.Invoke(NativeEpochBoundary.FrontierWritten);
        if (!(files.ReadCurrent() ?? []).AsSpan().SequenceEqual(bytes)) { files.PublishCurrent(bytes); }
        testCrashBoundary?.Invoke(NativeEpochBoundary.SelectionPublished);
        RequireFrontier(files, files.ReadCurrent());
    }

    private static bool PresentRecoveryFile(string path)
    {
        try { _ = File.GetAttributes(path); return true; }
        catch (FileNotFoundException) { return false; }
    }

    private static void EnsureExactOrPublish(WindowsNativeEpochFiles files, string path, byte[] bytes)
    {
        if (File.Exists(path))
        {
            using var existing = files.OpenFile(path);
            WindowsNativeEpochFiles.RequireExact(existing, bytes);
        }
        else { files.Publish(path, bytes); }
    }

    private void RequireCurrent()
    {
        if (denied) { throw new IOException("Native transaction lost evidence; denial is sticky."); }
        try
        {
            RequireFrontier(files, selected);
            if (!(files.ReadCurrent() ?? []).AsSpan().SequenceEqual(selected)) { throw new IOException("Native selection is no longer this epoch."); }
        }
        catch { denied = true; throw; }
    }

    public void Dispose()
    {
        denied = true;
        for (int i = evidence.Count - 1; i >= 0; i--) { evidence[i].Dispose(); }
        evidence.Clear();
        foreach (var stream in heldEvidence.Values) { stream.Dispose(); }
        heldEvidence.Clear();
        heldApp?.Dispose(); heldApp = null;
        generation.Dispose();
        writer.Dispose();
        // A provisional owner disappearing leaves the durable phase provisional.
        // Reboot readers refuse it; disposal does not fabricate a successful rollback.
    }
}
