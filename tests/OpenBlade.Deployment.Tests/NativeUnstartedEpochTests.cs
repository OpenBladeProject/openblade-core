using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// A Setup run that failed before any native start closes its own epoch, and
// the managed Service's custody then admits it. Private filesystem only.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeUnstartedEpochTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();

    // These cases count the files a publication leaves, not its oplock wait.
    public NativeUnstartedEpochTests() =>
        WindowsNativeEpochFiles.PublicationOplockWaitForTests.Value = TimeSpan.FromSeconds(30);
    public void Dispose()
    {
        WindowsNativeEpochFiles.PublicationOplockWaitForTests.Value = null;
        fixtures.Dispose();
    }

    private static readonly LocalDevNativePackageTrust Trust = LocalDevNativePackageTrust.Default;
    private static readonly string[] Entries =
    [
        "app.reserved", "app", "verification.bin", "release.json", "release.sig", "package.bin", "roles.bin",
        @"app\OpenBlade.Service.exe", @"app\OpenBlade.SessionAgent.exe", "package.exe", "startup-owner.bin",
        "attempts.reserved", "attempts", @"attempts\custody.lock", "startup-policy.bin", "origin.bin", "Provisional.bin",
    ];

    // The managed Service's own admission without a mailbox transfer.
    private static void Admit(WindowsNativeEpochFiles files) => NativeCustodyAdmission.Admit(() =>
    {
        var custody = ManagedMailboxNativeCustody.AcquireForTests(Trust, files.RetainFixtureView());
        try { custody.RequireSafe(); return custody; }
        catch { custody.Dispose(); throw; }
    }, Trust).Dispose();

    private static void Fenced(WindowsNativeEpochFiles files) => Assert.Throws<NativeCustodyFenceException>(() => Admit(files));

    private static NativeEpochReservation Fail(WindowsNativeEpochFiles files, WindowsNativePackage package, Guid request, NativeEpochBoundary boundary)
    {
        var reservation = new NativeEpochReservation();
        // Only the injected stop counts: a publication that ran out of time on a
        // busy computer also throws an IOException, and leaves fewer files.
        Assert.Equal("prepare failed", Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, request, testCrashBoundary: reached =>
        { if (reached == boundary) { throw new IOException("prepare failed"); } }, reservation: reservation)).Message);
        return reservation;
    }

    private static NativeEpochRecord Current(WindowsNativeEpochFiles files) => NativeEpochRecord.Parse(files.ReadCurrent()!);

    [Theory]
    [InlineData((int)NativeEpochBoundary.HandoffAcquired)]
    [InlineData((int)NativeEpochBoundary.Reserved)]
    [InlineData((int)NativeEpochBoundary.PackageWritten)]
    [InlineData((int)NativeEpochBoundary.OriginWritten)]
    [InlineData((int)NativeEpochBoundary.PhaseWritten)]
    [InlineData((int)NativeEpochBoundary.FrontierWritten)]
    [InlineData((int)NativeEpochBoundary.SelectionPublished)]
    [InlineData((int)NativeEpochBoundary.EvidenceRetaining)]
    [InlineData((int)NativeEpochBoundary.EvidenceRetained)]
    public async Task EveryFailedBeginIsClosedAndTheManagedServiceIsAdmitted(int boundary)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var request = Guid.NewGuid();
        var reservation = Fail(files, package, request, (NativeEpochBoundary)boundary);
        bool reserved = boundary != (int)NativeEpochBoundary.HandoffAcquired;
        Assert.Equal(reserved, reservation.Epoch is not null);
        if (reserved) { Fenced(files); }

        // Another run's request closes nothing.
        if (files.ReadCurrent() is { } selected)
        {
            await Assert.ThrowsAsync<NativeRecoveryException>(() => WindowsNativeUnstartedEpoch.RetireAsync(files, package, Guid.NewGuid(), reservation, null, default));
            Assert.Equal(selected, files.ReadCurrent());
        }
        await WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default);
        Admit(files);
        if (!reserved) { Assert.Null(files.ReadCurrent()); return; }
        Assert.Equal((NativeEpochPhase.Retired, reservation.Epoch), (Current(files).Phase, Current(files).Epoch));
        // Closing it again changes nothing, and a new native install continues.
        byte[] retired = files.ReadCurrent()!;
        await WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default);
        Assert.Equal(retired, files.ReadCurrent());
        using var next = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        Assert.Equal((2, NativeCanonical.Digest(retired)), (next.Record.Ordinal, next.Record.Predecessor));
    }

    // Begin can stop after any single entry, including a reserved name without
    // its folder. The first count entries are what is left. An attempts folder
    // that an earlier build left listable is kept; a missing one is made private.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task EveryPrefixOfAPreparationIsFinishedByteForByte(bool listable)
    {
        for (int count = -1; count <= Entries.Length; count++)
        {
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
            var request = Guid.NewGuid();
            var reservation = Fail(files, package, request, NativeEpochBoundary.PhaseWritten);
            string directory = Path.Combine(files.Root, reservation.Epoch!);
            var complete = Directory.EnumerateFiles(directory, "*", SearchOption.AllDirectories).ToDictionary(p => p, File.ReadAllBytes);
            foreach (string name in Entries.Skip(Math.Max(count, 0)).Reverse())
            {
                string path = Path.Combine(directory, name);
                if (Directory.Exists(path)) { Directory.Delete(path); } else { File.Delete(path); }
            }
            if (count < 0) { Directory.Delete(directory); }
            string attempts = Path.Combine(directory, "attempts");
            bool kept = Directory.Exists(attempts);
            if (listable && kept) { ManagedMailboxCorrectionTests.MakeListable(attempts); }

            await WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default);
            Assert.Equal((reservation.Epoch, NativeEpochPhase.Retired), (Current(files).Epoch, Current(files).Phase));
            foreach (var (path, bytes) in complete) { Assert.Equal(bytes, File.ReadAllBytes(path)); }
            Assert.Equal(!(listable && kept), ManagedMailboxCorrectionTests.IsPrivate(attempts));
            Admit(files);
        }
    }

    [Theory]
    [InlineData("verification.bin")]
    [InlineData("package.bin")]
    [InlineData(@"app\OpenBlade.Service.exe")]
    [InlineData("package.exe")]
    [InlineData("startup-owner.bin")]
    [InlineData(@"attempts\custody.lock")]
    [InlineData("startup-policy.bin")]
    [InlineData("origin.bin")]
    [InlineData("app.reserved")]
    public async Task APreparationThatCannotBeFinishedIsMovedAsideOnlyWhenItIsSetupsOwn(string entry)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var request = Guid.NewGuid();
        var reservation = Fail(files, package, request, NativeEpochBoundary.OriginWritten);
        string path = Path.Combine(files.Root, reservation.Epoch!, entry);
        byte[] torn = entry == "app.reserved" ? [1] : File.ReadAllBytes(path)[..^1];
        using (var stream = new FileStream(path, FileMode.Open, FileAccess.Write)) { stream.SetLength(0); stream.Write(torn); }
        var refusal = await Record.ExceptionAsync(() => WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default));
        Assert.Null(files.ReadCurrent());
        Assert.Empty(Directory.EnumerateFiles(files.Root, "selection-*.bin"));
        if (entry != "app.reserved")
        {
            // Torn by a power loss: the managed Service runs again at once.
            Assert.Null(refusal);
            Assert.Equal(torn, File.ReadAllBytes(Path.Combine(files.Abandoned, reservation.Epoch!, entry)));
            Admit(files);
            return;
        }
        // Setup never writes into a reservation. Both failures are reported.
        var both = Assert.IsType<AggregateException>(refusal).InnerExceptions;
        Assert.True(both[0] is IOException or InvalidDataException);
        Assert.Equal(NativeRecoveryReason.UnknownBootstrapHistory, Assert.IsType<NativeRecoveryException>(both[1]).Reason);
        Assert.Equal(torn, File.ReadAllBytes(path));
        Fenced(files);
    }

    // A full disk fails the write. The file it created is gone, so finishing
    // the preparation once there is space again succeeds.
    [Fact]
    public async Task AFailedEvidenceWriteLeavesNoTornFile()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        string path = Path.Combine(files.Root, "evidence.bin");
        Assert.Equal("disk full", Assert.Throws<IOException>(() => files.WriteHeldEvidence(path, output =>
        { output.Write(new byte[200_000]); throw new IOException("disk full"); })).Message);
        Assert.False(File.Exists(path));
        using (files.WriteHeldEvidence(path, output => output.Write([1, 2]))) { }
        // An existing file is never the failed call's own.
        Assert.Throws<IOException>(() => files.WriteHeldEvidence(path, output => output.Write([3])));
        Assert.Equal([1, 2], File.ReadAllBytes(path));
        await Task.CompletedTask;
    }

    [Theory]
    [InlineData("submission")]
    [InlineData("torn-submission")]
    [InlineData("launch")]
    [InlineData("drained-attempt")]
    [InlineData("unknown-attempt")]
    [InlineData("committed")]
    [InlineData("committed-only")]
    [InlineData("attempt-stage")]
    [InlineData("owner-only")]
    [InlineData("reservation-only")]
    [InlineData("custody-held")]
    public async Task AnySignOfANativeStartKeepsTheFence(string evidence)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var request = Guid.NewGuid();
        var reservation = new NativeEpochReservation();
        string directory;
        using (var epoch = WindowsNativeEpochTransaction.Begin(files, package, request, reservation: reservation))
        {
            directory = epoch.GenerationDirectory;
            if (evidence is "submission" or "drained-attempt" or "committed" or "committed-only") { epoch.MarkStartupSubmitted(); }
            if (evidence is "drained-attempt" or "launch" or "committed" or "committed-only") { NativeRecoveryTests.AddAttempt(files, epoch.Record, 17, 1, evidence != "launch"); }
            if (evidence == "torn-submission") { files.Publish(Path.Combine(directory, "submission.bin"), [1]); }
            if (evidence == "unknown-attempt") { files.Publish(Path.Combine(directory, "attempts", "unknown.bin"), [1]); }
            if (evidence == "owner-only") { ManagedMailboxCorrectionTests.RetiredOwner(files, epoch.Record.Epoch, package.Installation, package.Service.Id); }
            if (evidence == "attempt-stage") { files.Publish(Path.Combine(directory, "attempts", WindowsNativeAttemptHistory.StageName), [1]); }
            if (evidence == "reservation-only")
            {
                files.Publish(Path.Combine(files.Root, "owner", "owner-00000000000000000001.bin"), NativeCanonical.Lines("OpenBlade.NativeOwner.v1", "Reserved", "1",
                    new string('0', 64), package.Installation, epoch.Record.Epoch, package.Service.Id, "17:1", new string('d', 64)));
            }
            if (evidence is "committed" or "committed-only") { epoch.CommitAfterBoundReadiness(new string('e', 64)); }
            else { epoch.MarkUnresolved(); }
        }
        // Each record alone is enough, whatever was lost beside it.
        if (evidence == "committed-only")
        {
            File.Delete(Path.Combine(directory, "submission.bin"));
            foreach (string attempt in Directory.EnumerateFiles(Path.Combine(directory, "attempts"), "*.bin")) { File.Delete(attempt); }
        }
        byte[] selected = files.ReadCurrent()!;
        using (var held = evidence == "custody-held" ? files.AcquireServiceCustody(Path.Combine(directory, "attempts", "custody.lock")) : null)
        {
            var refusal = await Assert.ThrowsAsync<NativeRecoveryException>(() =>
                WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default));
            Assert.Equal(evidence == "custody-held" ? NativeRecoveryReason.ActiveOrUnknownCustody : NativeRecoveryReason.UnknownAttemptHistory, refusal.Reason);
        }
        Assert.Equal(selected, files.ReadCurrent());
        Assert.False(File.Exists(Path.Combine(directory, "Retired.bin")));
        Fenced(files);
    }

    // The start may have been recorded and even drained and retired by another
    // recovery. This run still may not claim that nothing started.
    [Fact]
    public async Task AnEpochRetiredAfterAStartIsNotReportedAsNeverStarted()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var request = Guid.NewGuid();
        var reservation = new NativeEpochReservation();
        using (var epoch = WindowsNativeEpochTransaction.Begin(files, package, request, reservation: reservation))
        { epoch.MarkStartupSubmitted(); NativeRecoveryTests.AddAttempt(files, epoch.Record, 17, 1, true); }
        using (var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(Trust, files.RetainFixtureView(), default))
        { selection!.RetireRecoverableSelection(); }
        await Assert.ThrowsAsync<NativeRecoveryException>(() => WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default));
    }

    // A thermal row names its generation only through that generation's owner
    // record. Without one the whole history refuses, before any retirement.
    [Fact]
    public async Task AThermalRowWithoutItsOwnerKeepsTheFence()
    {
        using var vectors = System.Text.Json.JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "thermal-history-v1.json")));
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var request = Guid.NewGuid();
        var reservation = Fail(files, package, request, NativeEpochBoundary.EvidenceRetained);
        // The whole segment is one settled change, so that only its unknown
        // owner is wrong.
        File.WriteAllText(Path.Combine(files.Root, "owner", "thermal-mutation.journal"), vectors.RootElement.GetProperty("segment").GetString());
        byte[] selected = files.ReadCurrent()!;
        var refusal = await Assert.ThrowsAsync<NativeRecoveryException>(() => WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default));
        Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, refusal.Reason);
        Assert.Equal(selected, files.ReadCurrent());
        Fenced(files);
    }

    // The disk is still full while Setup closes the preparation. Until the
    // frontier exists it is moved aside, and the managed Service runs again.
    [Theory]
    [InlineData("origin.bin", true)]
    [InlineData("Provisional.bin", true)]
    [InlineData("selection-00000000000000000001-0.bin", false)]
    [InlineData("current.bin", false)]
    public async Task AClosingThatFailsBeforeTheFrontierMovesThePreparationAside(string record, bool moved)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var request = Guid.NewGuid();
        var reservation = Fail(files, package, request, NativeEpochBoundary.PackageWritten);
        files.PublishedForTests = path => { if (Path.GetFileName(path) == record) { throw new IOException("disk full"); } };
        var failure = await Record.ExceptionAsync(() => WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default));
        files.PublishedForTests = null;
        Assert.Equal(moved ? null : "disk full", failure?.Message);
        Assert.Equal(moved, Directory.Exists(Path.Combine(files.Abandoned, reservation.Epoch!)));
        if (moved) { Admit(files); } else { Fenced(files); }
    }

    // Two Setup runs of one commitment share its request. Between this run's
    // own check and its retirement the other one can close this epoch and
    // publish its own, which this run must not retire.
    [Fact]
    public async Task AnotherRunsEpochOfTheSameRequestIsLeftAlone()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var request = Guid.NewGuid();
        var reservation = Fail(files, package, request, NativeEpochBoundary.EvidenceRetained);
        using var raced = new RacedPackage(package, () =>
        {
            using (var selection = WindowsNativeInstalledSelection.OpenForSetupAsync(Trust, files.RetainFixtureView(), default).GetAwaiter().GetResult())
            { selection!.RetireNeverStarted(); }
            using (WindowsNativeEpochTransaction.Begin(files, package, request)) { }
        });
        var refusal = await Assert.ThrowsAsync<NativeRecoveryException>(() => WindowsNativeUnstartedEpoch.RetireAsync(files, raced, request, reservation, null, default));
        Assert.Equal(NativeRecoveryReason.UnknownAttemptHistory, refusal.Reason);
        Assert.NotEqual(reservation.Epoch, Current(files).Epoch);
        Assert.Equal((NativeEpochPhase.Provisional, request.ToString("N")), (Current(files).Phase, Current(files).Request));
    }

    // Runs once when the caller first asks which domain authenticates it.
    private sealed class RacedPackage(IAuthenticatedNativePackage package, Action race) : IAuthenticatedNativePackage
    {
        private Action? pending = race;
        public INativePackageAuthenticator Authenticator { get { var once = pending; pending = null; once?.Invoke(); return package.Authenticator; } }
        public string Installation => package.Installation;
        public string SourceRevision => package.SourceRevision;
        public long Sequence => package.Sequence;
        public byte[] Manifest => package.Manifest;
        public byte[] Signature => package.Signature;
        public byte[] Record => package.Record;
        public byte[] Inventory => package.Inventory;
        public byte[] VerificationProjection => package.VerificationProjection;
        public System.Collections.Immutable.ImmutableArray<byte> ServiceImage => package.ServiceImage;
        public System.Collections.Immutable.ImmutableArray<byte> AgentImage => package.AgentImage;
        public System.Collections.Immutable.ImmutableArray<byte> GuardianImage => package.GuardianImage;
        public NativeArtifact Service => package.Service;
        public NativeArtifact Agent => package.Agent;
        public NativeArtifact? Guardian => package.Guardian;
        public void CopyPackageTo(Stream destination) => package.CopyPackageTo(destination);
        public void Dispose() { }
    }

    [Fact]
    public async Task ASelectionThatChangedSinceTheFailureIsLeftAlone()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var request = Guid.NewGuid();
        var reservation = Fail(files, package, request, NativeEpochBoundary.PackageWritten);
        using (WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())) { }
        byte[] selected = files.ReadCurrent()!;
        await Assert.ThrowsAsync<IOException>(() => WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default));
        Assert.Equal(selected, files.ReadCurrent());
        Assert.False(File.Exists(Path.Combine(files.Root, reservation.Epoch!, "origin.bin")));
        Fenced(files);
    }

    // Nothing in the product catches this, as nothing runs after a crash.
    private sealed class CrashException : Exception;

    // A crash after each record the closing publishes, for a failure before
    // the frontier and one after it. The managed Service is fenced or admitted,
    // and both the same run and the next Setup run finish it.
    [Theory]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public async Task ACrashAfterAnyRecordIsFinishedByThisRunOrTheNext(bool selected, bool nextRun)
    {
        int records = 0;
        for (int crash = 0; crash <= records; crash++)
        {
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
            var request = Guid.NewGuid();
            var reservation = Fail(files, package, request, selected ? NativeEpochBoundary.EvidenceRetained : NativeEpochBoundary.Reserved);
            var published = new List<string>();
            files.PublishedForTests = path =>
            {
                published.Add(Path.GetFileName(path));
                if (published.Count == crash) { throw new CrashException(); }
            };
            var failure = await Record.ExceptionAsync(() => WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default));
            files.PublishedForTests = null;
            if (crash == 0)
            {
                Assert.Null(failure);
                records = published.Count;
                Assert.Equal(selected ? 4 : 12, records);
                Assert.Equal(["Retired.bin", "selection-00000000000000000001-3.bin", "current.bin"], published[^3..]);
                Admit(files);
                continue;
            }
            Assert.NotNull(failure);
            Assert.Equal(crash, published.Count);
            if (crash < records) { Fenced(files); } else { Admit(files); }
            bool hasSelection = WindowsNativeEpochTransaction.ReadFrontier(files) is not null;
            if (!nextRun) { await WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default); }
            else if (hasSelection)
            {
                using var recovery = await WindowsNativeInstalledSelection.OpenForSetupAsync(Trust, files.RetainFixtureView(), default, package);
                recovery!.RetireRecoverableSelection();
            }
            else
            {
                // Before the frontier the next run is the same as after a
                // crashed Begin: Setup moves the preparation out of the store.
                Fenced(files);
                Assert.Equal([reservation.Epoch!], WindowsNativeAbandonedPreparation.MoveAside(files));
                Admit(files);
                continue;
            }
            Assert.Equal(NativeEpochPhase.Retired, Current(files).Phase);
            Admit(files);
        }
    }

    [Theory]
    [InlineData((int)NativeEpochBoundary.Reserved)]
    [InlineData((int)NativeEpochBoundary.PhaseWritten)]
    [InlineData((int)NativeEpochBoundary.SelectionPublished)]
    public async Task ALaterFailedInstallKeepsItsPlaceInTheHistory(int boundary)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        for (int ordinal = 1; ordinal <= 3; ordinal++)
        {
            byte[]? previous = files.ReadCurrent();
            var request = Guid.NewGuid();
            var reservation = Fail(files, package, request, (NativeEpochBoundary)boundary);
            await WindowsNativeUnstartedEpoch.RetireAsync(files, package, request, reservation, null, default);
            Assert.Equal((NativeEpochPhase.Retired, (long)ordinal, previous is null ? new string('0', 64) : NativeCanonical.Digest(previous)),
                (Current(files).Phase, Current(files).Ordinal, Current(files).Predecessor));
            Admit(files);
        }
    }

    // The managed side already handed its mailbox over. Its next start resolves
    // that transfer from either outcome, and a later install can follow.
    [Theory]
    [InlineData("reserved", "consumed-and-retired")]
    [InlineData("startup-policy.bin", "consumed-and-retired")]
    [InlineData("preparation.bin", "canceled-before-native-use")]
    [InlineData("origin.bin", "canceled-before-native-use")]
    [InlineData("managed-handoff.bin", "canceled-before-native-use")]
    [InlineData("Provisional.bin", "canceled-before-native-use")]
    [InlineData("selection-00000000000000000001-0.bin", "consumed-and-retired")]
    [InlineData("current.bin", "consumed-and-retired")]
    public async Task ATransferredMailboxIsResolvedAtTheNextManagedStart(string cut, string disposition)
    {
        using var handoff = ManagedMailboxCorrectionTests.Handoff(); using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("no legacy root"), handoff.RetainFixtureView);
        ManagedMailboxRun Run(char value, string process) => new(new string(value, 32), process, new string('2', 64), new string('3', 64), new string('4', 32));
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, Run('1', "17:100"), '6');
        var request = Guid.ParseExact(new string('6', 32), "N");
        var reservation = new NativeEpochReservation();
        epochs.PublishedForTests = path => { if (Path.GetFileName(path) == cut) { throw new IOException("prepare failed"); } };
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(epochs, packages.Native, request, managedTransfer: transfer, storage: storage,
            testCrashBoundary: reached => { if (cut == "reserved" && reached == NativeEpochBoundary.Reserved) { throw new IOException("prepare failed"); } }, reservation: reservation));
        epochs.PublishedForTests = null;

        ManagedMailboxStartup.Admission Start() => ManagedMailboxStartup.Open(() => ManagedMailboxNativeCustody.AcquireForTests(Trust, epochs.RetainFixtureView()),
            _ => null, _ => null, fresh => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(handoff.RetainFixtureView(), fresh));
        bool canceled = disposition == "canceled-before-native-use";
        var before = Directory.EnumerateFiles(epochs.Root, "*", SearchOption.AllDirectories).Where(p => !p.EndsWith(".lock", StringComparison.Ordinal)).ToDictionary(p => p, File.ReadAllBytes);
        await WindowsNativeUnstartedEpoch.RetireAsync(epochs, packages.Native, request, reservation, transfer, default);
        if (canceled)
        {
            Assert.Equal(before.Keys.Order(), Directory.EnumerateFiles(epochs.Root, "*", SearchOption.AllDirectories).Where(p => !p.EndsWith(".lock", StringComparison.Ordinal)).Order());
            Assert.Null(epochs.ReadCurrent());
        }
        else { Assert.Equal(NativeEpochPhase.Retired, Current(epochs).Phase); }

        for (int start = 0; start < 2; start++) { Start().Dispose(); }
        var selected = ManagedMailboxRecovery.Selected(handoff)!;
        Assert.Contains(disposition, System.Text.Encoding.ASCII.GetString(File.ReadAllBytes(ManagedMailboxRecovery.PathFor(handoff, selected, "terminal"))), StringComparison.Ordinal);

        using var second = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, Run('9', "18:101"), 'a');
        using var next = WindowsNativeEpochTransaction.Begin(epochs, packages.Native, Guid.ParseExact(new string('a', 32), "N"), managedTransfer: second, storage: storage);
        Assert.Equal(canceled ? 1 : 2, next.Record.Ordinal);
    }

    [Fact]
    public async Task APreparationOfAnotherTransferIsNotCanceled()
    {
        using var handoff = ManagedMailboxCorrectionTests.Handoff(); using var other = ManagedMailboxCorrectionTests.Handoff();
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("no legacy root"), handoff.RetainFixtureView);
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, run, '6');
        using var unrelated = ManagedMailboxCorrectionTests.SignedTransfer(other, packages, run with { Run = new string('9', 32) }, 'a');
        var request = Guid.ParseExact(new string('6', 32), "N");
        var reservation = new NativeEpochReservation();
        epochs.PublishedForTests = path => { if (Path.GetFileName(path) == "preparation.bin") { throw new IOException("prepare failed"); } };
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(epochs, packages.Native, request, managedTransfer: transfer, storage: storage, reservation: reservation));
        epochs.PublishedForTests = null;
        await Assert.ThrowsAsync<IOException>(() => WindowsNativeUnstartedEpoch.RetireAsync(epochs, packages.Native, request, reservation, unrelated, default));
        Assert.Null(epochs.ReadCurrent());
    }
}
