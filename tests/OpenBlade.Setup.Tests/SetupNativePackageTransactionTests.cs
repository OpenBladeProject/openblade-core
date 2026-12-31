using OpenBlade.NativeCustody;

#if OPENBLADE_NATIVE_PACKAGE_TESTS
using OpenBlade.Deployment;
using OpenBlade.Deployment.Tests;
using OpenBlade.Testing;
using static OpenBlade.Setup.Tests.SetupCommandRunnerTests;

namespace OpenBlade.Setup.Tests;

public sealed partial class SetupNativePackageTransactionTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task IncomingNonMailboxPreflightRefusesBeforeRunnerMutationsAndFreshBeginKeepsManagedRollback(bool preflight)
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var handoff = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, run, '6');
        epochs.PublishedForTests = path => { if (Path.GetFileName(path) == "preparation.bin") { throw new IOException("positive preparation cut"); } };
        var storage = new ManagedMailboxStorage(() => false, () => throw new Exception("no legacy root"), () => handoff.RetainFixtureView());
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(epochs, packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: storage));
        epochs.PublishedForTests = null;
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView()))
        using (var exclusion = handoff.AcquireServiceCustody(Path.Combine(handoff.Root, "exclusion.lock")))
        { ManagedMailboxRecovery.Resolve(handoff, native); }
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var incoming = await WindowsNativeEpochTests.Package(source, nonce: 'c', schema: 2);
        var payload = new NativePayload();
        var transaction = new SetupNativePackageTransaction(payload, epochs.RetainFixtureView(), incoming, Guid.NewGuid());
        var platform = new RecordingSetupPlatform { PayloadOverride = transaction, ServiceExists = true };
        var before = Directory.EnumerateFiles(epochs.Root, "*", SearchOption.AllDirectories).ToDictionary(path => path, File.ReadAllBytes);
        async Task ProgramComposition()
        {
            // Same package-aware selection call and ordering as Setup Program.
            using var selected = preflight ? await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView(), default, incoming: incoming, storage: storage) : null;
            await new SetupCommandRunner(platform).RunAsync(["install"], default);
        }
        var outcome = await Record.ExceptionAsync(ProgramComposition);
        var failure = Assert.IsType<NativeRecoveryException>(preflight ? outcome : Assert.IsType<SetupPreviousVersionRestoredException>(outcome).InnerException);
        Assert.Equal(NativeRecoveryReason.UnknownBootstrapHistory, failure.Reason);
        Assert.False(transaction.RequiresExplicitNativeRecovery); Assert.Equal(0, payload.Activations);
        if (preflight)
        { Assert.Empty(platform.Operations); Assert.Equal(0, payload.Rollbacks); }
        else
        { Assert.Contains("service-restore", platform.Operations); Assert.Equal(1, payload.Rollbacks); Assert.DoesNotContain("service-install", platform.Operations); }
        foreach (var (path, bytes) in before) { Assert.Equal(bytes, File.ReadAllBytes(path)); }
        await transaction.DisposeAsync();
    }

    [Theory]
    [InlineData("capture")]
    [InlineData("prerequisite")]
    [InlineData("cancel")]
    public async Task AlreadyRetiredPredecessorDoesNotRetypePreMutationFailureOrCreateEpoch(string stage)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        using (var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())) { }
        using (var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None))
        { selection!.RetireRecoverableSelection(); }
        var baseline = Directory.GetFiles(files.Root, "*", SearchOption.AllDirectories).ToDictionary(path => path, File.ReadAllBytes);
        var inventory = Directory.GetFileSystemEntries(files.Root, "*", SearchOption.AllDirectories).Order().ToArray();
        Exception expected = stage == "cancel" ? new OperationCanceledException("injected pre-mutation cancellation") : new InvalidOperationException(stage);
        var payload = new NativePayload();
        var native = new SetupNativePackageTransaction(payload, files, package, Guid.NewGuid());
        var platform = new RecordingSetupPlatform
        {
            PayloadOverride = native,
            CaptureFailure = stage == "capture" ? expected : null,
            PrerequisiteFailure = stage != "capture" ? expected : null,
            PredecessorKind = SetupServicePredecessorKind.Native
        };
        platform.ServiceTransition = SetupServiceTransition.NativeRetired;
        var actual = await Record.ExceptionAsync(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.Same(expected, actual);
        Assert.False(native.RequiresExplicitNativeRecovery);
        Assert.Equal(0, payload.Activations);
        Assert.Equal(1, payload.Disposals);
        Assert.DoesNotContain(platform.Operations, op => op.StartsWith("service-"));
        Assert.Equal(inventory, Directory.GetFileSystemEntries(files.Root, "*", SearchOption.AllDirectories).Order().ToArray());
        foreach (var (path, bytes) in baseline) { Assert.Equal(bytes, File.ReadAllBytes(path)); }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task PostRenameOrReadbackSubmissionFailureFencesRollbackBeforeExplicitStart(bool readback)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var payload = new NativePayload();
        var native = new SetupNativePackageTransaction(payload, files, package, Guid.NewGuid());
        files.PublishedForTests = path =>
        {
            if (Path.GetFileName(path) != "submission.bin") { return; }
            if (readback) { File.WriteAllBytes(path, "torn submission readback"u8.ToArray()); }
            else { throw new IOException("submission renamed before failure"); }
        };
        var platform = new RecordingSetupPlatform { PayloadOverride = native };
        var failure = await Assert.ThrowsAsync<NativeRecoveryException>(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.Equal(NativeRecoveryReason.PreStartTransitionInterrupted, failure.Reason);
        Assert.True(native.RequiresExplicitNativeRecovery);
        Assert.Equal(0, payload.Rollbacks);
        Assert.Equal(1, payload.Disposals);
        Assert.DoesNotContain("service-install", platform.Operations);
        var record = NativeEpochRecord.Parse(files.ReadCurrent()!);
        Assert.Equal(NativeEpochPhase.Unresolved, record.Phase);
        Assert.True(File.Exists(Path.Combine(files.Root, record.Epoch, "submission.bin")));
        Assert.DoesNotContain("service-restore", platform.Operations);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ActualRunnerCleanupAwaitCancellationRefusesBeginWithoutOrphanOrPayloadActivation(bool retainStartup)
    {
        using var epochs = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var handoff = WindowsNativeEpochFiles.CreatePrivateFixture();
        handoff.PublishCustody(Path.Combine(handoff.Root, "exclusion.lock"), NativeCanonical.Lines("OpenBlade.MailboxExclusion.v1"));
        using var package = await WindowsNativeEpochTests.Package(epochs, schema: 2, mailbox: true);
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        using var owner = WindowsManagedMailboxRun.StartForTests(handoff.RetainFixtureView(), run, package.Release.Manifest.InstallationId.ToString("N"));
        using var transfer = new WindowsManagedMailboxTransfer(handoff.RetainFixtureView(), run.Encode(),
            new(NativeCanonical.Digest(run.Encode()), package.Release.Manifest.InstallationId.ToString("N"), new string('6', 32), NativeCanonical.Digest(package.Record)));
        owner.PublishQuiescent(); owner.Dispose(); transfer.ConfirmOriginalExited();
        var selected = ManagedMailboxRecovery.Selected(handoff)!;
        byte[] originalExit = File.ReadAllBytes(ManagedMailboxRecovery.PathFor(handoff, selected, "original-exit"));
        byte[] receipt = File.ReadAllBytes(ManagedMailboxRecovery.PathFor(handoff, selected, "receipt"));
        var payload = new NativePayload();
        var native = new SetupNativePackageTransaction(payload, epochs.RetainFixtureView(), package, Guid.ParseExact(selected.Value.Request, "N"), managedTransfer: transfer, mailboxStorage: new(() => false, () => throw new Exception("no legacy root"), () => handoff.RetainFixtureView()));
        ManagedMailboxStartup.Admission? startup = null;
        bool scheduled = false;
        var platform = new RecordingSetupPlatform
        {
            PayloadOverride = native,
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(true),
            ObserveOperation = operation =>
            {
                if (operation != "tray-stop" || scheduled) { return; }
                scheduled = true;
                startup = ManagedMailboxStartup.Open(() => ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView()), _ => null, _ => null,
                    fresh => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(handoff.RetainFixtureView(), fresh, _ => { }));
                if (!retainStartup) { startup.Dispose(); startup = null; }
            }
        };
        try
        {
            var restored = await Assert.ThrowsAsync<SetupPreviousVersionRestoredException>(() => new SetupCommandRunner(platform).RunAsync(["install"], default));
            Assert.IsType<IOException>(restored.InnerException);
            Assert.True(scheduled);
            Assert.Equal(0, payload.Activations); Assert.Equal(1, payload.Rollbacks); Assert.Equal(1, payload.Disposals);
            Assert.False(native.RequiresExplicitNativeRecovery);
            Assert.DoesNotContain("service-install", platform.Operations);
            Assert.Contains("service-restore", platform.Operations);
            Assert.Equal(new[] { "owner" }, Directory.EnumerateDirectories(epochs.Root).Select(Path.GetFileName));
            Assert.Null(epochs.ReadCurrent());
            Assert.Equal(originalExit, File.ReadAllBytes(ManagedMailboxRecovery.PathFor(handoff, selected, "original-exit")));
            Assert.Equal(receipt, File.ReadAllBytes(ManagedMailboxRecovery.PathFor(handoff, selected, "receipt")));
            Assert.Null(ManagedMailboxRecovery.ReadOptional(handoff, ManagedMailboxRecovery.PathFor(handoff, selected, "epoch-intent")));
        }
        finally { startup?.Dispose(); await native.DisposeAsync(); }
    }

    [Theory]
    [InlineData((int)NativeEpochBoundary.Reserved)]
    [InlineData((int)NativeEpochBoundary.FrontierWritten)]
    [InlineData((int)NativeEpochBoundary.SelectionPublished)]
    [InlineData((int)NativeEpochBoundary.EvidenceRetaining)]
    [InlineData((int)NativeEpochBoundary.EvidenceRetained)]
    public async Task NativePreparationFailureRestoresSafeManagedPredecessorWithoutNativeReplay(int boundary)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        var payload = new NativePayload();
        var native = new SetupNativePackageTransaction(payload, files, package, Guid.NewGuid(), reached =>
        { if ((int)reached == boundary) { throw new IOException("prepare failed"); } });
        var platform = new RecordingSetupPlatform
        {
            PayloadOverride = native,
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(true)
        };
        var restored = await Assert.ThrowsAsync<SetupPreviousVersionRestoredException>(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.Equal("prepare failed", restored.InnerException!.Message);
        Assert.False(native.IsActivated);
        Assert.False(native.RequiresExplicitNativeRecovery);
        Assert.Equal(0, payload.Activations);
        Assert.Equal(1, payload.Rollbacks);
        Assert.Equal(1, payload.Disposals);
        Assert.Contains("service-restore", platform.Operations);
        Assert.DoesNotContain("service-install", platform.Operations);
        await Assert.ThrowsAsync<InvalidOperationException>(() => native.ActivateAsync(CancellationToken.None));
        await native.DisposeAsync();
        Assert.Equal(1, payload.Disposals);
        Assert.Equal(NativeEpochPhase.Retired, NativeEpochRecord.Parse(files.ReadCurrent()!).Phase);
    }

    // No native code ran in any of these cases, so Setup retires the epoch
    // before it restores the managed Service, and that Service is admitted.
    [Theory]
    [InlineData("reserved")]
    [InlineData("frontier-written")]
    [InlineData("evidence-retained")]
    [InlineData("canceled-after-preparation")]
    [InlineData("payload-activation")]
    [InlineData("payload-cleanup")]
    public async Task FailureBeforeNativeStartupRestoresAnAdmittedManagedService(string failure)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        using var cancel = new CancellationTokenSource();
        AdmitManagedService(files);
        int fenced = 0, admitted = 0;
        var payload = new NativePayload
        {
            FailActivation = failure is "payload-activation" or "payload-cleanup",
            CleanupFailure = failure == "payload-cleanup" ? new IOException("leftover folder") : null,
            // Until the previous files are back, the epoch stays closed to the
            // managed Service.
            ObserveRollback = () => { RequireFenced(files); fenced++; },
        };
        var native = new SetupNativePackageTransaction(payload, files.RetainFixtureView(), package, Guid.NewGuid(), reached =>
            {
                if (failure == "reserved" && reached == NativeEpochBoundary.Reserved
                    || failure == "frontier-written" && reached == NativeEpochBoundary.FrontierWritten
                    || failure == "evidence-retained" && reached == NativeEpochBoundary.EvidenceRetained)
                { throw new IOException("prepare failed"); }
                if (failure == "canceled-after-preparation" && reached == NativeEpochBoundary.EvidenceRetained) { cancel.Cancel(); }
            });
        var platform = new RecordingSetupPlatform
        {
            PayloadOverride = native,
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(true),
            // The Service starts inside its restoration.
            ObserveOperation = operation => { if (operation == "service-restore") { AdmitManagedService(files); admitted++; } },
        };
        var reported = await Record.ExceptionAsync(() => new SetupCommandRunner(platform).RunAsync(["install"], cancel.Token));
        Assert.Equal((1, 1), (fenced, admitted));
        Assert.False(native.IsActivated);
        Assert.False(native.RequiresExplicitNativeRecovery);
        Assert.False(native.FencesManagedService);
        Assert.DoesNotContain("service-install", platform.Operations);
        Assert.Contains("agent-startup-restore:Shortcut", platform.Operations);
        Assert.Empty(Directory.EnumerateFiles(files.Root, "submission.bin", SearchOption.AllDirectories));
        Assert.Equal(NativeEpochPhase.Retired, NativeEpochRecord.Parse(files.ReadCurrent()!).Phase);
        if (failure == "payload-cleanup")
        { Assert.Contains("leftover folder", Assert.IsType<AggregateException>(reported).Message, StringComparison.Ordinal); }
        else
        {
            var restored = Assert.IsType<SetupPreviousVersionRestoredException>(reported);
            Assert.Equal($"Setup did not finish. The previous version of OpenBlade was restored. Reason: {restored.InnerException!.Message}", restored.Message);
            Assert.Equal(failure == "canceled-after-preparation", restored.InnerException is OperationCanceledException);
        }
        await native.DisposeAsync();

        // The user can try again: the native history continues.
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var retry = await WindowsNativeEpochTests.Package(source, nonce: 'c', schema: 2);
        await using var second = new SetupNativePackageTransaction(new NativePayload(), files.RetainFixtureView(), retry, Guid.NewGuid());
        await second.ActivateAsync(CancellationToken.None);
        Assert.Equal(2, NativeEpochRecord.Parse(files.ReadCurrent()!).Ordinal);
    }

    private static void AdmitManagedService(WindowsNativeEpochFiles files) => NativeCustodyAdmission.Admit(() =>
    {
        var custody = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, files.RetainFixtureView());
        try { custody.RequireSafe(); return custody; }
        catch { custody.Dispose(); throw; }
    }, LocalDevNativePackageTrust.Default).Dispose();
    // The transaction may still hold the writer, which the Service reports as
    // contention and retries; either way it is not admitted.
    private static void RequireFenced(WindowsNativeEpochFiles files)
    {
        var refusal = Record.Exception(() => AdmitManagedService(files));
        Assert.True(refusal is NativeCustodyFenceException || refusal is not null && NativeCustodyAdmission.IsContention(refusal), refusal?.ToString() ?? "admitted");
    }

    private const string RepairNeeded = "Repair is needed. The previous OpenBlade files are back, but OpenBlade is stopped and its startup entries and shortcuts were not restored. "
        + "Installing the previous version again does not fix this by itself. Run this installer again first.";

    // Anything uncertain keeps today's fence, and Setup restores nothing that
    // would start the managed Service.
    [Theory]
    [InlineData("payload-unknown")]
    [InlineData("payload-reports-nothing")]
    [InlineData("submission-on-disk")]
    [InlineData("launch-on-disk")]
    [InlineData("custody-held")]
    [InlineData("retired-not-published")]
    [InlineData("unresolved-not-published")]
    public async Task UncertainRollbackKeepsTheFenceAndAsksForRepair(string failure)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var transactionFiles = files.RetainFixtureView();
        string? directory = null;
        FileStream? custody = null;
        var payload = new NativePayload
        {
            FailActivation = true,
            RollbackFailure = failure == "payload-unknown" ? new IOException("restore failed") : null,
            Unconfirmed = failure == "payload-reports-nothing",
        };
        var native = new SetupNativePackageTransaction(payload, transactionFiles, package, Guid.NewGuid());
        // Another process left evidence of a start that this run knows nothing
        // of; only a check from disk sees it.
        payload.ObserveRollback = () =>
        {
            var record = NativeEpochRecord.Parse(files.ReadCurrent()!);
            directory = Path.Combine(files.Root, record.Epoch);
            if (failure == "submission-on-disk") { files.Publish(Path.Combine(directory, "submission.bin"), [1]); }
            if (failure == "launch-on-disk") { NativeRecoveryTests.AddAttempt(files, record, 17, 1, false); }
            if (failure == "custody-held") { custody = files.AcquireServiceCustody(Path.Combine(directory, "attempts", "custody.lock")); }
        };
        transactionFiles.PublishedForTests = path =>
        {
            if (failure == "retired-not-published" && Path.GetFileName(path) == "Retired.bin"
                || failure == "unresolved-not-published" && Path.GetFileName(path) == "Unresolved.bin")
            { throw new IOException("not published"); }
        };
        var platform = new RecordingSetupPlatform { PayloadOverride = native, ServiceExists = true, Transaction = new RecordingPayloadTransaction(true) };
        var reported = Assert.IsType<AggregateException>(await Record.ExceptionAsync(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None)));
        bool unknownPayload = failure is "payload-unknown" or "payload-reports-nothing" or "unresolved-not-published";
        Assert.Equal(unknownPayload, native.IsActivated);
        Assert.True(native.FencesManagedService);
        Assert.Contains(unknownPayload ? "Setup could not put the previous version of OpenBlade back" : RepairNeeded, reported.Message, StringComparison.Ordinal);
        // The graphical installer cuts each message at 240 characters and all of
        // them together at 512. The next step comes first and survives both.
        if (!unknownPayload)
        {
            string shown = SetupFailureDetails.Create(SetupProgressEvent.Create(SetupProgressCode.ActivateFiles), reported).Arguments[3];
            Assert.StartsWith(RepairNeeded, shown, StringComparison.Ordinal);
            if (failure == "custody-held") { Assert.Equal(SetupFailureDetails.MaximumArgumentLength, shown.Length); }
        }
        // The service path goes back only when nothing can have used the image.
        Assert.Equal(failure == "retired-not-published", platform.Operations.Contains("service-restore"));
        Assert.False(platform.ServiceRunning);
        Assert.DoesNotContain(platform.Operations, operation => operation.Contains("startup-restore", StringComparison.Ordinal));
        Assert.Equal(failure == "unresolved-not-published" ? 0 : 1, payload.Rollbacks);
        await native.DisposeAsync();
        RequireFenced(files);
        custody?.Dispose();

        // The next Setup run settles what it can prove, and nothing else.
        transactionFiles.PublishedForTests = null;
        using var next = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files.RetainFixtureView(), CancellationToken.None);
        var recovery = Record.Exception(() => next!.RetireRecoverableSelection());
        next!.Dispose();
        if (failure is "submission-on-disk" or "launch-on-disk") { Assert.NotNull(recovery); RequireFenced(files); }
        else { Assert.Null(recovery); AdmitManagedService(files); }
    }

    // A first install has no managed Service to keep stopped, so its cleanup
    // still runs when the epoch could not be closed.
    [Fact]
    public async Task FirstInstallStillRemovesItsServiceWhenTheEpochStaysOpen()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var transactionFiles = files.RetainFixtureView();
        var native = new SetupNativePackageTransaction(new NativePayload { ExistingInstall = false, FailActivation = true }, transactionFiles, package, Guid.NewGuid());
        transactionFiles.PublishedForTests = path => { if (Path.GetFileName(path) == "Retired.bin") { throw new IOException("not published"); } };
        var platform = new RecordingSetupPlatform { PayloadOverride = native, Transaction = new RecordingPayloadTransaction(false) };
        var reported = await Assert.ThrowsAsync<SetupRestoreIncompleteException>(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.DoesNotContain("Repair is needed.", reported.Message, StringComparison.Ordinal);
        Assert.Contains("service-remove", platform.Operations);
    }

    // The previous files were never replaced; only the staging folder is in
    // use. That is no doubt about the payload, so the epoch closes and the
    // managed Service comes back, and the leftover is still reported.
    [Fact]
    public async Task AStagingFolderThatCannotBeDeletedDoesNotKeepTheFence()
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        tree.CreateCompletePayload();
        tree.WriteInstall("old.bin", [1, 2, 3]);
        var before = SetupPayloadTransactionTests.ReadManifest(tree.Install);
        var payload = await tree.CreatePlatform(new SetupPayloadTransactionTests.DelegatingPayloadFileSystem
        {
            MoveFailure = (_, _) => new InvalidOperationException("install tree in use"),
            DeleteFailure = _ => new IOException("staging folder in use"),
        }).StagePayloadAsync(CancellationToken.None);
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var native = new SetupNativePackageTransaction(payload, files.RetainFixtureView(), package, Guid.NewGuid());
        var platform = new RecordingSetupPlatform { PayloadOverride = native, ServiceExists = true, Transaction = new RecordingPayloadTransaction(true) };
        var reported = await Assert.ThrowsAsync<AggregateException>(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.Equal(["Setup did not finish. The previous version of OpenBlade was restored. Reason: install tree in use", "staging folder in use"],
            reported.InnerExceptions.Select(failure => failure.Message));
        Assert.False(native.IsActivated);
        Assert.False(native.FencesManagedService);
        Assert.Contains("service-restore", platform.Operations);
        Assert.Contains("agent-startup-restore:Shortcut", platform.Operations);
        Assert.Equal(before, SetupPayloadTransactionTests.ReadManifest(tree.Install));
        await native.DisposeAsync();
        AdmitManagedService(files);
    }

    // Only a Service that ran before is started and checked again.
    [Theory]
    [InlineData(true, "The previous version of OpenBlade was restored. Reason: ")]
    [InlineData(false, "The previous version of OpenBlade was restored and left stopped, as it was before. Reason: ")]
    public async Task ARestoredVersionIsReportedWithTheStateSetupLeftItIn(bool wasRunning, string outcome)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var native = new SetupNativePackageTransaction(new NativePayload { FailActivation = true }, files.RetainFixtureView(), package, Guid.NewGuid());
        var platform = new RecordingSetupPlatform { PayloadOverride = native, ServiceExists = true, ServiceWasRunning = wasRunning, Transaction = new RecordingPayloadTransaction(true) };
        var restored = await Assert.ThrowsAsync<SetupPreviousVersionRestoredException>(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.Contains(outcome, restored.Message, StringComparison.Ordinal);
        Assert.Equal(wasRunning, platform.ServiceRunning);
    }

    // Nothing was changed yet, so nothing was restored either.
    [Fact]
    public async Task AFailureBeforeAnyChangeIsNotReportedAsRestored()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        var expected = new InvalidOperationException("prerequisite failed");
        var payload = new NativePayload();
        var platform = new RecordingSetupPlatform
        {
            PayloadOverride = new SetupNativePackageTransaction(payload, files.RetainFixtureView(), package, Guid.NewGuid()),
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(true),
            PrerequisiteFailure = expected,
        };
        Assert.Same(expected, await Record.ExceptionAsync(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None)));
        Assert.Equal(0, payload.Activations);
        Assert.DoesNotContain("service-restore", platform.Operations);
    }

    private static ManagedMailboxRun MailboxRun(char id, string process) =>
        new(new string(id, 32), process, new string('2', 64), new string('3', 64), new string('4', 32));
    private static ManagedMailboxStorage Storage(WindowsNativeEpochFiles handoff) =>
        new(() => false, () => throw new InvalidOperationException("no legacy root"), handoff.RetainFixtureView);
    private static ManagedMailboxStartup.Admission StartManagedService(WindowsNativeEpochFiles epochs, WindowsNativeEpochFiles handoff) =>
        ManagedMailboxStartup.Open(() => ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView()), _ => null, _ => null,
            fresh => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(handoff.RetainFixtureView(), fresh));

    // Each Setup run opens the package itself, and its transaction disposes it.
    internal static async Task<IAuthenticatedNativePackage> OpenPackage(WindowsNativePackage package, WindowsNativeEpochFiles source)
    {
        string path = Path.Combine(source.Root, "package.exe");
        using (var output = File.Create(path)) { package.CopyPackageTo(output); }
        return await LocalDevNativePackageTrust.Default.OpenRetainedNativeAsync(source.OpenFile(path), package.Manifest, package.Signature,
            package.VerificationProjection, CancellationToken.None);
    }

    // Setup Program's composition of a later run of the same mailbox package:
    // the prior selection, the actual platform's stop and handoff, the runner.
    // A store no run used yet has no selection, as on a first run. A null
    // service is not registered.
    // Windows names serviceImage, or the managed Service without one.
    private static async Task<(Exception? Reported, SetupServiceTransition Transition, List<string> Operations)> RunMailboxInstallerAgain(
        WindowsNativeEpochFiles epochs, WindowsNativeEpochFiles handoff, WindowsNativePackage package, SetupServiceState? service = SetupServiceState.Stopped,
        string? serviceImage = null, bool returnsService = false, bool managedImage = true)
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        tree.CreateCompletePayload();
        tree.WriteInstall("old.bin", [1]);
        if (managedImage) { tree.WriteInstall("OpenBlade.Service.exe", [1]); }
        string managed = Path.Combine(tree.Paths.InstallDirectory, "OpenBlade.Service.exe");
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        var incoming = await OpenPackage(package, source);
        var scm = new InertNativeScm { Exists = service is not null, State = service ?? SetupServiceState.Stopped };
        var actual = WindowsSetupPlatformTestFactory.Create(serviceControl: scm, paths: tree.Paths, payloadDirectory: tree.Payload,
            nativePackage: incoming, nativeRequest: Guid.NewGuid());
        actual.OpenNativeProductStore = epochs.RetainFixtureView;
        actual.OpenManagedHandoffStore = handoff.RetainFixtureView;
        if (service is not null)
        { actual.ReadPredecessorService = _ => Task.FromResult(new SetupCandidateServiceObservation(0, false, 0x10, 2, "LocalSystem", $"\"{serviceImage ?? managed}\"")); }
        using var prior = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView(),
            CancellationToken.None, incoming, Storage(handoff));
        actual.BindExistingNativeSelection(prior);
        var platform = new RecordingSetupPlatform
        {
            PayloadOverride = await actual.StagePayloadAsync(CancellationToken.None),
            ServiceExists = service is not null,
            ServiceWasRunning = false,
            PredecessorKind = prior is null ? null : SetupServicePredecessorKind.Native,
            Transaction = new RecordingPayloadTransaction(true),
            PrepareService = actual.PrepareServiceForInstallAsync,
            ReadTransition = () => actual.ServiceTransition,
        };
        var reported = await Record.ExceptionAsync(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.Equal(returnsService ? ["config", "description", "failure", "failureflag"] : [], scm.Commands.Select(command => command[0]));
        if (returnsService) { Assert.Equal($"\"{managed}\"", scm.Commands[0][3]); }
        Assert.Empty(Directory.GetDirectories(tree.ProgramFiles, "OpenBlade.installing.*"));
        return (reported, actual.ServiceTransition, platform.Operations);
    }

    // What "Repair is needed" tells the user to do, to its end: this installer
    // closes the epoch, the previous version's Service is admitted again, and
    // this installer can then take over from it.
    [Fact]
    public async Task RunningAMailboxInstallerAgainClosesTheEpochItsFirstRunCouldNot()
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var handoff = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, MailboxRun('1', "17:100"), '6');
        var transactionFiles = epochs.RetainFixtureView();
        transactionFiles.PublishedForTests = path => { if (Path.GetFileName(path) == "Retired.bin") { File.Delete(path); throw new IOException("not published"); } };
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        var native = new SetupNativePackageTransaction(new NativePayload { FailActivation = true }, transactionFiles, await OpenPackage(packages.Native, source),
            Guid.ParseExact(new string('6', 32), "N"), mailboxStorage: Storage(handoff));
        native.BindManagedHandoff(transfer);
        var platform = new RecordingSetupPlatform { PayloadOverride = native, ServiceExists = true, Transaction = new RecordingPayloadTransaction(true) };
        var first = await Assert.ThrowsAsync<AggregateException>(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.Contains(RepairNeeded, first.Message, StringComparison.Ordinal);
        await native.DisposeAsync();
        Assert.Equal(NativeEpochPhase.Unresolved, NativeEpochRecord.Parse(epochs.ReadCurrent()!).Phase);
        RequireFenced(epochs);

        // Again after that it changes nothing and gives the same answer.
        for (int run = 0; run < 2; run++)
        {
            byte[] selected = epochs.ReadCurrent()!;
            var (reported, transition, operations) = await RunMailboxInstallerAgain(epochs, handoff, packages.Native);
            Assert.Equal("OpenBlade is stopped. Setup closed the records of an install that did not finish, so the previous version can run again. "
                + "Run the previous version's installer, then run this installer again.", Assert.IsType<SetupNativeRecordsClosedException>(reported).Message);
            Assert.Equal(SetupServiceTransition.NativeRetired, transition);
            Assert.DoesNotContain(operations, operation => operation.StartsWith("service-", StringComparison.Ordinal) && operation != "service-stop"
                || operation.Contains("startup-restore", StringComparison.Ordinal));
            Assert.Equal(NativeEpochPhase.Retired, NativeEpochRecord.Parse(epochs.ReadCurrent()!).Phase);
            if (run == 1) { Assert.Equal(selected, epochs.ReadCurrent()); }
        }

        AdmitManagedService(epochs);
        for (int start = 0; start < 2; start++) { StartManagedService(epochs, handoff).Dispose(); }
        Assert.Contains("consumed-and-retired", System.Text.Encoding.ASCII.GetString(File.ReadAllBytes(
            ManagedMailboxRecovery.PathFor(handoff, ManagedMailboxRecovery.Selected(handoff)!, "terminal"))), StringComparison.Ordinal);
        using var second = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, MailboxRun('9', "18:101"), 'a');
        using var next = WindowsNativeEpochTransaction.Begin(epochs, packages.Native, Guid.ParseExact(new string('a', 32), "N"), managedTransfer: second, storage: Storage(handoff));
        Assert.Equal(2, next.Record.Ordinal);
    }

    // The managed path goes back also when that file is gone, because the
    // previous version's installer brings only the file back. The Service is
    // left as it is when Windows names another native image than the one whose
    // records were closed.
    [Theory]
    [InlineData(false, "OpenBlade is stopped. Setup closed the records of an install that did not finish, so the previous version can run again. "
        + "Run the previous version's installer, then run this installer again.")]
    [InlineData(true, "Setup does not expect this file of the OpenBlade service: '{0}'. "
        + "Report this at https://github.com/OpenBladeProject/openblade-core/issues.")]
    public async Task ALaterMailboxInstallReturnsAServiceOnlyFromTheEpochItClosed(bool otherImage, string message)
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var handoff = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        using (var transfer = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, MailboxRun('1', "17:100"), '6'))
        { WindowsNativeEpochTransaction.Begin(epochs, packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: Storage(handoff)).Dispose(); }
        string epoch = otherImage ? new string('f', 32) : NativeEpochRecord.Parse(epochs.ReadCurrent()!).Epoch;
        string image = Path.Combine(epochs.Root, epoch, "app", "OpenBlade.Service.exe");

        var (reported, _, _) = await RunMailboxInstallerAgain(epochs, handoff, packages.Native, serviceImage: image, returnsService: !otherImage, managedImage: otherImage);

        Assert.Equal(string.Format(System.Globalization.CultureInfo.InvariantCulture, message, image), Assert.IsType<SetupNativeRecordsClosedException>(reported).Message);
        Assert.Equal(NativeEpochPhase.Retired, NativeEpochRecord.Parse(epochs.ReadCurrent()!).Phase);
    }

    // A later run closes only what nothing native started from. Everything else
    // keeps the refusal and the bytes it had.
    [Theory]
    [InlineData("nothing", true)]
    [InlineData("crashed-before-start", true)]
    [InlineData("submission", false)]
    [InlineData("launch", false)]
    [InlineData("owner", false)]
    [InlineData("committed", false)]
    [InlineData("custody-held", false)]
    [InlineData("retired-after-start", false)]
    public async Task ALaterMailboxInstallClosesOnlyAnEpochNothingStartedFrom(string evidence, bool closes)
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var handoff = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        using (var transfer = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, MailboxRun('1', "17:100"), '6'))
        using (var epoch = WindowsNativeEpochTransaction.Begin(epochs, packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: Storage(handoff)))
        {
            if (evidence is "submission" or "committed" or "retired-after-start") { epoch.MarkStartupSubmitted(); }
            if (evidence is "launch" or "committed" or "retired-after-start")
            {
                NativeRecoveryTests.AddAttempt(epochs, epoch.Record, 17, 1, false);
                string attempts = Path.Combine(epoch.GenerationDirectory, "attempts");
                if (evidence != "launch")
                {
                    epochs.Publish(Path.Combine(attempts, "drain-17-1.bin"), NativeCanonical.Lines("OpenBlade.NativeTransportDrain.v1", epoch.Record.Epoch,
                        NativeCanonical.Digest(File.ReadAllBytes(Path.Combine(attempts, "launch-17-1.bin"))), "17", "1"));
                }
            }
            if (evidence == "owner") { ManagedMailboxCorrectionTests.RetiredOwner(epochs, epoch.Record.Epoch, epoch.Record.Installation, epoch.Record.ServiceId); }
            if (evidence == "committed") { epoch.CommitAfterBoundReadiness(new string('e', 64)); }
            else if (evidence != "crashed-before-start") { epoch.MarkUnresolved(); }
        }
        if (evidence == "retired-after-start")
        {
            using var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView(), CancellationToken.None);
            selection!.RetireRecoverableSelection();
        }
        var before = Directory.EnumerateFiles(epochs.Root, "*", SearchOption.AllDirectories).ToDictionary(path => path, File.ReadAllBytes);
        string selected = Path.Combine(epochs.Root, NativeEpochRecord.Parse(epochs.ReadCurrent()!).Epoch);
        // An observation build cannot open an owner history, so its installer stops
        // before anything else.
        if (evidence == "owner")
        {
            var refused = await Assert.ThrowsAsync<NativeRecoveryException>(() => RunMailboxInstallerAgain(epochs, handoff, packages.Native,
                serviceImage: Path.Combine(selected, "app", "OpenBlade.Service.exe")));
            Assert.Contains("left a control record, which this native version cannot open", refused.Message, StringComparison.Ordinal);
            foreach (var (path, bytes) in before) { Assert.Equal(bytes, File.ReadAllBytes(path)); }
            return;
        }
        Exception? reported;
        // Windows names the native image, and gets the managed one back only
        // together with the closed records.
        using (evidence == "custody-held" ? epochs.AcquireServiceCustody(Path.Combine(selected, "attempts", "custody.lock")) : null)
        {
            reported = (await RunMailboxInstallerAgain(epochs, handoff, packages.Native,
                serviceImage: Path.Combine(selected, "app", "OpenBlade.Service.exe"), returnsService: closes)).Reported;
        }
        if (closes) { Assert.IsType<SetupNativeRecordsClosedException>(reported); AdmitManagedService(epochs); return; }
        // The native version of a finished install is untouched and can still run.
        if (evidence == "committed")
        {
            Assert.Equal("Setup did not finish. The previous version of OpenBlade was restored and left stopped, as it was before. "
                + "Reason: Native mailbox observation requires a running handoff-capable managed upgrade first.", Assert.IsType<SetupPreviousVersionRestoredException>(reported).Message);
            foreach (var (path, bytes) in before) { Assert.Equal(bytes, File.ReadAllBytes(path)); }
            return;
        }

        var wrapper = Assert.IsType<NativeRecoveryException>(reported);
        string outcome = evidence == "retired-after-start" ? "the installed version of OpenBlade can no longer start. "
            : "OpenBlade may be stopped. Setup kept its files and records, because it could not confirm that the installed version can run again. ";
        Assert.Equal((NativeRecoveryReason.PreStartTransitionInterrupted, "Setup did not finish, and " + outcome
            + "Restart the computer, then run this installer again. Reason: " + wrapper.InnerException!.Message), (wrapper.Reason, wrapper.Message));
        // Once the epoch is retired, only the stopped predecessor is in the way.
        if (evidence == "retired-after-start")
        {
            Assert.Equal("This installer takes over from a running version of OpenBlade, and OpenBlade is not running. "
                + "Run the previous version's installer, then run this installer again.", Assert.IsType<InvalidOperationException>(wrapper.InnerException).Message);
        }
        else { Assert.Equal("Native mailbox observation requires a running handoff-capable managed upgrade first.", Assert.IsType<IOException>(wrapper.InnerException).Message); }
        Assert.Null(wrapper.InnerException.InnerException);
        Assert.Equal(before.Keys.Order(), Directory.EnumerateFiles(epochs.Root, "*", SearchOption.AllDirectories).Order());
        foreach (var (path, bytes) in before) { Assert.Equal(bytes, File.ReadAllBytes(path)); }
    }

    // The previous version's uninstaller removes the Service and leaves the
    // epoch, which still closes.
    [Fact]
    public async Task ALaterMailboxInstallClosesTheEpochWithoutARegisteredService()
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var handoff = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        using (var transfer = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, MailboxRun('1', "17:100"), '6'))
        using (var epoch = WindowsNativeEpochTransaction.Begin(epochs, packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: Storage(handoff)))
        { epoch.MarkUnresolved(); }
        Assert.IsType<SetupNativeRecordsClosedException>((await RunMailboxInstallerAgain(epochs, handoff, packages.Native, service: null)).Reported);
        AdmitManagedService(epochs);
    }

    // Without an earlier native run there is nothing to close, only the
    // missing predecessor to name.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task AFirstMailboxInstallNeedsARunningManagedService(bool registered)
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var handoff = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        var (reported, transition, _) = await RunMailboxInstallerAgain(epochs, handoff, packages.Native, registered ? SetupServiceState.Stopped : null);
        var refusal = Assert.IsType<InvalidOperationException>(registered ? Assert.IsType<SetupPreviousVersionRestoredException>(reported).InnerException : reported);
        Assert.Equal("This installer takes over from a running version of OpenBlade, and OpenBlade is not running. "
            + "Run the previous version's installer, then run this installer again.", refusal.Message);
        Assert.Equal(SetupServiceTransition.Unchanged, transition);
        Assert.Null(epochs.ReadCurrent());
    }

    // A package without a mailbox handoff needs no running predecessor, so its
    // later run closes the epoch and goes on installing.
    [Fact]
    public async Task ALaterInstallWithoutAMailboxClosesTheEpochAndContinues()
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        tree.CreateCompletePayload();
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(epochs, schema: 2);
        using (var epoch = WindowsNativeEpochTransaction.Begin(epochs, package, Guid.NewGuid())) { epoch.MarkUnresolved(); }
        using var prior = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView(), CancellationToken.None, package);
        var platform = WindowsSetupPlatformTestFactory.Create(serviceControl: new InertNativeScm { Exists = true }, paths: tree.Paths, payloadDirectory: tree.Payload,
            nativePackage: package, nativeRequest: Guid.NewGuid());
        platform.OpenNativeProductStore = epochs.RetainFixtureView;
        platform.BindExistingNativeSelection(prior);
        await using var staged = await platform.StagePayloadAsync(CancellationToken.None);
        await platform.PrepareServiceForInstallAsync(CancellationToken.None);
        Assert.Equal(SetupServiceTransition.NativeRetired, platform.ServiceTransition);
        Assert.Equal(NativeEpochPhase.Retired, NativeEpochRecord.Parse(epochs.ReadCurrent()!).Phase);
    }

    // "OpenBlade is stopped" is never said while Windows runs its Service.
    [Fact]
    public async Task ARunningServiceIsNeverReportedAsStoppedByAClosedEpoch()
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var handoff = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        using (var transfer = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, MailboxRun('1', "17:100"), '6'))
        using (WindowsNativeEpochTransaction.Begin(epochs, packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: Storage(handoff))) { }
        Assert.IsType<SetupNativeRecordsClosedException>((await RunMailboxInstallerAgain(epochs, handoff, packages.Native)).Reported);
        var (reported, _, _) = await RunMailboxInstallerAgain(epochs, handoff, packages.Native, SetupServiceState.Running);
        Assert.IsType<NativeRecoveryException>(reported);
    }

    // The managed Service had handed its mailbox over before Setup failed. The
    // Service that Setup restores resolves the transfer while it starts.
    [Theory]
    [InlineData("origin.bin", "canceled-before-native-use")]
    [InlineData("startup-policy.bin", "consumed-and-retired")]
    [InlineData("payload-activation", "consumed-and-retired")]
    public async Task ATransferredMailboxReturnsToTheRestoredManagedService(string failure, string disposition)
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var handoff = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, run, '6');
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("no legacy root"), handoff.RetainFixtureView);
        var transactionFiles = epochs.RetainFixtureView();
        bool cut = false;
        transactionFiles.PublishedForTests = path => { if (!cut && Path.GetFileName(path) == failure) { cut = true; throw new IOException("prepare failed"); } };
        var native = new SetupNativePackageTransaction(new NativePayload { FailActivation = failure == "payload-activation" }, transactionFiles, packages.Native,
            Guid.ParseExact(new string('6', 32), "N"), mailboxStorage: storage);
        native.BindManagedHandoff(transfer);
        Assert.True(native.HasManagedHandoff);
        int starts = 0;
        var platform = new RecordingSetupPlatform
        {
            PayloadOverride = native,
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(true),
            ObserveOperation = operation =>
            {
                if (operation != "service-restore") { return; }
                ManagedMailboxStartup.Open(() => ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView()), _ => null, _ => null,
                    fresh => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(handoff.RetainFixtureView(), fresh)).Dispose();
                starts++;
            }
        };
        await Assert.ThrowsAsync<SetupPreviousVersionRestoredException>(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.Equal(1, starts);
        var selected = ManagedMailboxRecovery.Selected(handoff)!;
        Assert.Contains(disposition, System.Text.Encoding.ASCII.GetString(File.ReadAllBytes(ManagedMailboxRecovery.PathFor(handoff, selected, "terminal"))), StringComparison.Ordinal);
        await native.DisposeAsync();
    }

    // Setup run again after a failed native install: the managed Service is
    // back and the last native epoch is retired history.
    [Theory]
    [InlineData("managed", true)]
    [InlineData("native-path", false)]
    [InlineData("other-account", false)]
    [InlineData("manual-start", false)]
    [InlineData("shared-process", false)]
    [InlineData("absent", false)]
    [InlineData("unretired", false)]
    public async Task ARetiredNativeSelectionIsThePredecessorOnlyWithoutTheManagedService(string service, bool managed)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string nativeService;
        using (var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())) { nativeService = Path.Combine(epoch.GenerationDirectory, "app", "OpenBlade.Service.exe"); }
        var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None);
        if (service != "unretired") { selection!.RetireRecoverableSelection(); }
        var paths = SetupPaths.Create(@"C:\Offline\Programs", @"C:\Offline\Data", @"C:\Offline\User", @"C:\Offline\Menu\Startup");
        string fixedPath = Path.Combine(paths.InstallDirectory, "OpenBlade.Service.exe");
        var platform = WindowsSetupPlatformTestFactory.Create(serviceControl: new InertNativeScm { Exists = service != "absent" }, paths: paths, fileOperations: new InertNativeFiles());
        platform.BindExistingNativeSelection(selection);
        platform.ReadPredecessorService = _ => Task.FromResult(new SetupCandidateServiceObservation(0, false, service == "shared-process" ? 0x20u : 0x10u,
            service == "manual-start" ? 3u : 2u, service == "other-account" ? "NT AUTHORITY\\LocalService" : "LocalSystem", $"\"{(service == "native-path" ? nativeService : fixedPath)}\""));
        if (service != "unretired") { Assert.Equal(SetupServiceTransition.NativeRetired, platform.ServiceTransition); }
        var lifecycle = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);
        Assert.Equal(managed ? SetupServicePredecessorKind.Managed : SetupServicePredecessorKind.Native, lifecycle.Service.Kind);
        if (managed)
        {
            Assert.Equal(SetupServiceTransition.Unchanged, platform.ServiceTransition);
            await platform.PrepareServiceForInstallAsync(CancellationToken.None);
            Assert.Equal(SetupServiceTransition.ManagedPrepared, platform.ServiceTransition);
        }
        else { selection!.Dispose(); }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task NativePreparationCancellationNeverActivatesOrReplaysAndAlwaysDisposes(bool afterPublication)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        using var cancel = new CancellationTokenSource();
        var payload = new NativePayload();
        var native = new SetupNativePackageTransaction(payload, files, package, Guid.NewGuid(), reached =>
        { if (afterPublication && reached == NativeEpochBoundary.EvidenceRetained) { cancel.Cancel(); } });
        if (!afterPublication) { cancel.Cancel(); }
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => native.ActivateAsync(cancel.Token));
        Assert.False(native.RequiresExplicitNativeRecovery);
        await native.RollbackAsync(CancellationToken.None);
        await native.DisposeAsync();
        Assert.Equal(0, payload.Activations);
        Assert.Equal(1, payload.Disposals);
        await Assert.ThrowsAsync<InvalidOperationException>(() => native.ActivateAsync(CancellationToken.None));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task NativeFailureAfterRetirementNeverRestoresRetiredOrUnpreparedService(bool possibleStartup)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        var payload = new NativePayload { FailActivation = !possibleStartup };
        var native = new SetupNativePackageTransaction(payload, files, package, Guid.NewGuid());
        var platform = new RecordingSetupPlatform
        {
            PayloadOverride = native,
            FailurePoint = possibleStartup ? "service-install" : null,
            PredecessorKind = SetupServicePredecessorKind.Native,
            PreparedTransition = SetupServiceTransition.NativeRetirementPossible
        };
        await Assert.ThrowsAsync<NativeRecoveryException>(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.True(native.RequiresExplicitNativeRecovery);
        Assert.Equal(0, payload.Rollbacks);
        Assert.Equal(1, payload.Disposals);
        Assert.Equal(NativeEpochPhase.Unresolved, NativeEpochRecord.Parse(files.ReadCurrent()!).Phase);
        if (possibleStartup) { Assert.DoesNotContain("tray-startup-restore:Shortcut", platform.Operations); }
    }

    [Fact]
    public async Task ActualRunnerPublishesProvisionalBeforeStartAndCommitsOnlyAfterBoundReadinessAndRegistration()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        var operations = new List<string>();
        var payload = new NativePayload { AllowCommit = true };
        payload.ObserveCommit = () =>
        {
            Assert.Equal(NativeEpochPhase.Provisional, NativeEpochRecord.Parse(files.ReadCurrent()!).Phase);
            operations.Add("commit");
        };
        SetupNativePackageTransaction? native = null;
        var adapters = new SetupNativeReadinessAdapters(
            _ => Task.FromResult(new SetupCandidateServiceObservation(17, true, 0x10, 2, "LocalSystem", $"\"{native!.ServicePath}\"")),
            (_, path, digest) => { var launch = new SetupCandidateLaunch(17, 1, path, digest); return (launch, new InertNativeLaunch(launch)); },
            async (candidate, token) =>
            {
                Assert.Equal(NativeEpochPhase.Provisional, NativeEpochRecord.Parse(files.ReadCurrent()!).Phase);
                await candidate.VerifyLaunchAsync(token);
                operations.Add("ready");
                await candidate.VerifyLaunchAsync(token);
            });
        native = new SetupNativePackageTransaction(payload, files, package, Guid.NewGuid(), readiness: adapters);
        var platform = new RecordingSetupPlatform { PayloadOverride = native };
        Assert.Equal(0, await new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.Equal(["ready", "commit"], operations);
        Assert.Contains("service-install", platform.Operations);
        Assert.Contains("agent-startup-install", platform.Operations);
        Assert.Equal(NativeEpochPhase.Committed, NativeEpochRecord.Parse(files.ReadCurrent()!).Phase);
        Assert.Equal(1, payload.Activations);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ActualWindowsRegistrationSeamsSelectOnlyTheVerifiedGenerationAndKeepManagedDefault(bool selected)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        await using var native = new SetupNativePackageTransaction(new NativePayload(), files, package, Guid.NewGuid());
        var scm = new InertNativeScm();
        SignInTaskDefinition? action = null;
        var tasks = new InMemorySignInTaskScheduler { BeforeRegister = value => action = value };
        var paths = SetupPaths.Create(@"C:\Offline\Programs", @"C:\Offline\Data", @"C:\Offline\User", @"C:\Offline\Menu\Startup");
        var platform = WindowsSetupPlatformTestFactory.Create(serviceControl: scm, signInTaskScheduler: tasks,
            paths: paths, fileOperations: new InertNativeFiles(), currentUserSid: "S-1-5-21-1-2-3-1001");
        if (selected) { await native.ActivateAsync(CancellationToken.None); platform.BindSelectedNativeTransaction(native); }
        await platform.InstallServiceAsync(CancellationToken.None);
        await platform.InstallSessionAgentStartupAsync(CancellationToken.None);
        string service = selected ? native.ServicePath : Path.Combine(paths.InstallDirectory, "OpenBlade.Service.exe");
        string agent = selected ? native.AgentPath : Path.Combine(paths.InstallDirectory, "OpenBlade.SessionAgent.exe");
        Assert.Contains(scm.Commands, c => c.Contains($"\"{service}\""));
        Assert.Equal(agent, action!.ExecutablePath);
        Assert.Equal(Path.GetDirectoryName(agent), action.WorkingDirectory);
        Assert.Null(action.Arguments);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ActualPlatformStoppedOrAbsentServiceRetiresBeforeAgentDisposalAndFreshWriter(bool absent)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        string prior;
        using (var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        {
            prior = epoch.Record.Epoch; epoch.MarkStartupSubmitted();
            NativeRecoveryTests.AddAttempt(files, epoch.Record, 17, 1, true);
            epoch.CommitAfterBoundReadiness(new string('e', 64));
        }
        var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None);
        var operations = new List<string>();
        var scm = new InertNativeScm { Exists = !absent };
        var paths = SetupPaths.Create(@"C:\Offline\Programs", @"C:\Offline\Data", @"C:\Offline\User", @"C:\Offline\Menu\Startup");
        var platform = WindowsSetupPlatformTestFactory.Create(serviceControl: scm, paths: paths,
            processOperations: new InertNativeProcesses(operations), fileOperations: new InertNativeFiles());
        platform.BindExistingNativeSelection(selection);
        if (absent) { await platform.RemoveServiceAsync(CancellationToken.None); }
        else { await platform.PrepareServiceForInstallAsync(CancellationToken.None); }
        Assert.Equal(NativeEpochPhase.Retired, selection!.Record.Phase);
        Assert.Throws<IOException>(() => files.AcquireWriter());
        // Service quiescence looks up the Service process by name before its
        // stop; retirement precedes the Session Agent's own process lookup.
        Assert.Equal(new[] { "OpenBlade.Service" }, operations);
        await platform.StopSessionAgentAsync(CancellationToken.None);
        Assert.Equal(new[] { "OpenBlade.Service", "OpenBlade.SessionAgent" }, operations);
        using var incoming = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        Assert.NotEqual(prior, incoming.Record.Epoch);
        Assert.Equal(2, incoming.Record.Ordinal);
    }

    [Fact]
    public async Task ActualPlatformNativePreStartFailureRefusesGenericRestoreWithoutAnyScmMutation()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        await using var native = new SetupNativePackageTransaction(new NativePayload(), files, package, Guid.NewGuid());
        native.ObservePredecessorTransition(SetupServiceTransition.NativeRetirementPossible);
        var scm = new InertNativeScm();
        var paths = SetupPaths.Create(@"C:\Offline\Programs", @"C:\Offline\Data", @"C:\Offline\User", @"C:\Offline\Menu\Startup");
        var platform = WindowsSetupPlatformTestFactory.Create(serviceControl: scm, paths: paths,
            fileOperations: new InertNativeFiles(), currentUserSid: "S-1-5-21-1-2-3-1001");
        platform.BindSelectedNativeTransaction(native);
        await Assert.ThrowsAsync<NativeRecoveryException>(() => platform.RestoreServiceInstallStateAsync(new SetupServiceInstallState(true, true), CancellationToken.None));
        Assert.Empty(scm.Commands);
    }
    [Theory]
    [InlineData(true, false)]
    [InlineData(false, false)]
    [InlineData(true, true)]
    [InlineData(false, true)]
    public async Task ActualRunnerManagedOrFirstInstallTrayFailureRestoresOnlySafeState(bool managed, bool canceled)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        var payload = new NativePayload { ExistingInstall = managed };
        var native = new SetupNativePackageTransaction(payload, files, package, Guid.NewGuid());
        using var cancel = new CancellationTokenSource();
        var platform = new RecordingSetupPlatform
        {
            PayloadOverride = native,
            ServiceExists = managed,
            FailurePoint = canceled ? "tray-stop-cancel" : "tray-stop",
            Cancellation = cancel,
            Transaction = new RecordingPayloadTransaction(managed),
        };
        var reported = await Record.ExceptionAsync(() => new SetupCommandRunner(platform).RunAsync(["install"], canceled ? cancel.Token : CancellationToken.None));
        // Only an existing managed version can be reported as restored.
        Assert.Equal(managed, reported is SetupPreviousVersionRestoredException);
        Assert.Equal(canceled, (managed ? reported!.InnerException : reported) is OperationCanceledException);
        Assert.False(native.RequiresExplicitNativeRecovery);
        Assert.Equal(1, payload.Rollbacks);
        Assert.Equal(managed, platform.ServiceRunning);
        Assert.Equal(managed, platform.Operations.Contains("service-restore"));
        Assert.Contains("tray-startup-restore:Shortcut", platform.Operations);
        Assert.DoesNotContain("service-install", platform.Operations);
        Assert.Null(files.ReadCurrent());
    }

    [Theory]
    [InlineData("retired")]
    [InlineData("missing-drain")]
    [InlineData("ambiguous-publication")]
    public async Task ActualRunnerNativeRetirementRefusalOrAmbiguityNeverRestartsPredecessor(string outcome)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        NativeEpochRecord original;
        using (var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        {
            tx.MarkStartupSubmitted(); NativeRecoveryTests.AddAttempt(files, tx.Record, 17, 1, outcome != "missing-drain");
            tx.CommitAfterBoundReadiness(new string('e', 64)); original = tx.Record;
        }
        using var prior = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None);
        if (outcome == "ambiguous-publication")
        { files.PublishedForTests = path => { if (Path.GetFileName(path) == "Retired.bin") { throw new IOException("retirement publication uncertain"); } }; }
        var payload = new NativePayload();
        var native = new SetupNativePackageTransaction(payload, files, package, Guid.NewGuid());
        var platform = new RecordingSetupPlatform
        {
            PayloadOverride = native,
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(true),
            PredecessorKind = SetupServicePredecessorKind.Native,
            PreparedTransition = SetupServiceTransition.NativeRetirementPossible,
            PrepareNativeTransition = () => prior!.RetireRecoverableSelection(),
            FailurePoint = "tray-stop",
        };
        var refusal = await Assert.ThrowsAsync<NativeRecoveryException>(() => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.Equal(NativeRecoveryReason.PreStartTransitionInterrupted, refusal.Reason);
        if (outcome != "retired")
        {
            var cause = Assert.IsType<NativeRecoveryException>(refusal.InnerException);
            Assert.Equal(outcome == "missing-drain" ? NativeRecoveryReason.MissingAttemptDrain : NativeRecoveryReason.RetirementPublicationFailed, cause.Reason);
        }
        Assert.Equal(outcome == "retired" ? NativeEpochPhase.Retired : NativeEpochPhase.Committed, NativeEpochRecord.Parse(files.ReadCurrent()!).Phase);
        Assert.True(native.RequiresExplicitNativeRecovery);
        Assert.DoesNotContain("service-restore", platform.Operations);
        Assert.DoesNotContain("service-install", platform.Operations);
        Assert.Equal(0, payload.Rollbacks);
        Assert.Equal(0, payload.Activations);
        Assert.True(File.Exists(Path.Combine(files.Root, original.Epoch, "attempts", "launch-17-1.bin")));
    }

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    [InlineData(true, true)]
    public async Task ActualWindowsManagedRestoreUsesCapturedPathDespiteIncomingNativeSelection(bool wasRunning, bool registered)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        await using var native = new SetupNativePackageTransaction(new NativePayload(), files, package, Guid.NewGuid());
        var scm = new InertNativeScm { Exists = registered };
        var paths = SetupPaths.Create(@"C:\Offline\Programs", @"C:\Offline\Data", @"C:\Offline\User", @"C:\Offline\Menu\Startup");
        SignInTaskDefinition? action = null;
        var tasks = new InMemorySignInTaskScheduler { BeforeRegister = value => action = value };
        var platform = WindowsSetupPlatformTestFactory.Create(serviceControl: scm, paths: paths, fileOperations: new InertNativeFiles(), healthProbe: new InertNativeHealth(), signInTaskScheduler: tasks);
        platform.BindSelectedNativeTransaction(native);
        string managed = Path.Combine(paths.InstallDirectory, "OpenBlade.Service.exe");
        await platform.RestoreServiceInstallStateAsync(new SetupServiceInstallState(true, wasRunning)
        { ExecutablePath = managed }, CancellationToken.None);
        Assert.Contains(scm.Commands, c => c.Contains($"\"{managed}\""));
        Assert.Equal(wasRunning, scm.Commands.Any(c => c[0] == "start"));
        Assert.DoesNotContain(scm.Commands, c => c.Any(a => a.Contains(files.Root, StringComparison.Ordinal)));
        await platform.RestoreSessionAgentStartupAsync(SetupStartupRegistration.SignInTask, CancellationToken.None);
        Assert.Equal(Path.Combine(paths.InstallDirectory, "OpenBlade.SessionAgent.exe"), action!.ExecutablePath);
        Assert.Equal(paths.InstallDirectory, action.WorkingDirectory);
    }

    [Fact]
    public async Task ActualWindowsCancellationAfterConfigurationRestoresStoppedManagedPathBeforeNativeSubmission()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        await using var native = new SetupNativePackageTransaction(new NativePayload(), files, package, Guid.NewGuid());
        await native.ActivateAsync(CancellationToken.None);
        using var cancel = new CancellationTokenSource();
        var scm = new InertNativeScm { Exists = true, BeforeRun = args => { if (args[0] == "failureflag") { cancel.Cancel(); } } };
        var paths = SetupPaths.Create(@"C:\Offline\Programs", @"C:\Offline\Data", @"C:\Offline\User", @"C:\Offline\Menu\Startup");
        var platform = WindowsSetupPlatformTestFactory.Create(serviceControl: scm, paths: paths,
            fileOperations: new InertNativeFiles(), healthProbe: new InertNativeHealth());
        platform.BindSelectedNativeTransaction(native);
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => platform.InstallServiceAsync(cancel.Token));
        Assert.False(native.RequiresExplicitNativeRecovery);
        Assert.DoesNotContain(scm.Commands, args => args[0] == "start");
        Assert.False(File.Exists(Path.Combine(Path.GetDirectoryName(Path.GetDirectoryName(native.ServicePath))!, "submission.bin")));
        await native.RollbackAsync(CancellationToken.None);
        scm.BeforeRun = null;
        string managed = Path.Combine(paths.InstallDirectory, "OpenBlade.Service.exe");
        await platform.RestoreServiceInstallStateAsync(new SetupServiceInstallState(true, false) { ExecutablePath = managed }, CancellationToken.None);
        Assert.Equal($"\"{managed}\"", scm.Commands.Last(args => args[0] == "config")[3]);
        Assert.DoesNotContain(scm.Commands, args => args[0] == "start");
    }

    // SetupCommandRunner stages the payload, which consumes the selected native
    // package, before PrepareServiceForInstallAsync captures the running managed
    // predecessor. The capture must still authenticate that predecessor with the
    // incoming package's own trust domain instead of finding no package.
    [Fact]
    public async Task ManagedHandoffAfterStagingAuthenticatesThePredecessorWithTheIncomingTrust()
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        tree.CreateCompletePayload();
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var handoff = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        packages.Managed.Preserve(handoff);
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        var binding = new ManagedMailboxBuildBinding(NativeCanonical.Digest(run.Encode()), packages.Managed.Installation,
            packages.Managed.PackageDigest, packages.Managed.EnrollmentDigest);
        using var owner = WindowsManagedMailboxRun.StartForTests(handoff.RetainFixtureView(), run, binding: binding,
            projection: packages.Managed.VerificationProjection);
        int enrollments = 0;
        var trust = new LocalDevNativePackageTrust(() =>
        { enrollments++; return NativeLocalDevEnrollment.FromProtectedProjection(packages.Native.VerificationProjection); });
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        string path = Path.Combine(source.Root, "package.exe");
        using (var output = File.Create(path)) { packages.Native.CopyPackageTo(output); }
        using var incoming = await trust.OpenRetainedNativeAsync(source.OpenFile(path), packages.Native.Manifest,
            packages.Native.Signature, packages.Native.VerificationProjection, CancellationToken.None);
        Assert.Same(trust, incoming.Authenticator);
        Assert.True(incoming.Service.RequiresMailboxHandoff);
        var scm = new InertNativeScm { Exists = true, State = SetupServiceState.Running };
        var platform = WindowsSetupPlatformTestFactory.Create(serviceControl: scm,
            paths: tree.Paths, payloadDirectory: tree.Payload, nativePackage: incoming, nativeRequest: Guid.NewGuid());
        platform.OpenNativeProductStore = epochs.RetainFixtureView;
        platform.OpenManagedHandoffStore = handoff.RetainFixtureView;
        await using var staged = await platform.StagePayloadAsync(CancellationToken.None);
        var before = Directory.EnumerateFiles(handoff.Root, "*", SearchOption.AllDirectories)
            .Where(p => !p.EndsWith(".lock", StringComparison.Ordinal)).ToDictionary(p => p, File.ReadAllBytes);

        // The predecessor authenticates; this fixture has no installed managed
        // build, so the capture then stops at the installed-build check.
        var failure = await Assert.ThrowsAnyAsync<Exception>(() => platform.PrepareServiceForInstallAsync(CancellationToken.None));
        Assert.Equal(1, enrollments);
        Assert.DoesNotContain("Incoming native package", failure.Message, StringComparison.Ordinal);
        foreach (var (file, bytes) in before) { Assert.Equal(bytes, File.ReadAllBytes(file)); }

        // Once the handoff is bound its Service has stopped. Rollback prepares
        // the Service a second time and must not ask for a running one again.
        using var original = ManagedMailboxCorrectionTests.Handoff();
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(original, packages, run, '6');
        Assert.IsType<SetupNativePackageTransaction>(staged).BindManagedHandoff(transfer);
        scm.State = SetupServiceState.Stopped;
        await platform.PrepareServiceForInstallAsync(CancellationToken.None);
    }

    internal sealed class InertNativeHealth : ISetupServiceHealthProbe
    {
        internal Action? Verified { get; init; }
        public Task VerifyAsync(CancellationToken token) { Verified?.Invoke(); return Task.CompletedTask; }
    }
    private sealed class InertNativeProcesses(List<string> operations) : ISetupProcessOperations
    {
        public IReadOnlyList<ISetupProcess> GetProcessesByName(string processName) { operations.Add(processName); return []; }
        public ISetupProcess GetProcessById(int processId) => throw new InvalidOperationException("no actual processes");
        public bool TrySignalEvent(string name) => throw new InvalidOperationException("no actual processes");
    }

    private sealed class InertNativeFiles : ISetupFileOperations
    {
        public bool FileExists(string path) => false;
        public void DeleteFile(string path) { }
    }
    internal sealed class InertNativeScm : ISetupServiceControl
    {
        internal List<string[]> Commands { get; } = [];
        internal bool Exists;
        internal SetupServiceState State = SetupServiceState.Stopped;
        internal Action<IReadOnlyList<string>>? BeforeRun;
        public Task<bool> ExistsAsync(string name, CancellationToken token) => Task.FromResult(Exists);
        public Task<SetupServiceState?> GetStateAsync(string name, CancellationToken token) => Task.FromResult<SetupServiceState?>(Exists ? State : null);
        // Inert: no service process identity is ever reported.
        public Task<SetupServiceStatus?> GetStatusAsync(string name, CancellationToken token) =>
            Task.FromResult<SetupServiceStatus?>(Exists ? new(State, null) : null);
        public Task RunAsync(IReadOnlyList<string> arguments, IReadOnlyCollection<int> codes, CancellationToken token) { Commands.Add(arguments.ToArray()); BeforeRun?.Invoke(arguments); return Task.CompletedTask; }
        public Task WaitForStateAsync(string name, SetupServiceState state, TimeSpan timeout, CancellationToken token) => Task.CompletedTask;
        public Task WaitForDeletionAsync(string name, TimeSpan timeout, CancellationToken token) => Task.CompletedTask;
    }

    internal sealed class InertNativeLaunch(SetupCandidateLaunch launch) : ISetupRetainedCandidateLaunch
    {
        public ValueTask<SetupCandidateLaunch?> ReadLiveAsync(CancellationToken token) => ValueTask.FromResult<SetupCandidateLaunch?>(launch);
    }

    private sealed class NativePayload : ISetupPayloadTransaction
    {
        internal int Activations, Rollbacks, Disposals;
        internal bool ExistingInstall = true;
        internal bool FailActivation;
        internal bool AllowCommit;
        internal Action? ObserveCommit;
        public string StagedPayloadDirectory => "inert";
        public bool HadExistingInstall => ExistingInstall;
        // A rollback that throws first leaves the outcome unknown; one that
        // throws after the previous files are back only failed its cleanup.
        internal Exception? RollbackFailure, CleanupFailure;
        internal bool Unconfirmed;
        internal Action? ObserveRollback;
        public bool IsActivated { get; private set; }
        public bool IsRolledBack { get; private set; }
        public string? CommitWarning => null;
        public Task ActivateAsync(CancellationToken cancellationToken)
        {
            Activations++; IsActivated = true;
            if (FailActivation) { throw new InvalidOperationException("payload activation ambiguous"); }
            return Task.CompletedTask;
        }
        public Task CommitAsync(CancellationToken cancellationToken) { if (!AllowCommit) { throw new InvalidOperationException("no readiness fixture"); } ObserveCommit?.Invoke(); return Task.CompletedTask; }
        public Task RollbackAsync(CancellationToken cancellationToken)
        {
            Rollbacks++;
            ObserveRollback?.Invoke();
            IsActivated = false;
            if (RollbackFailure is not null) { throw RollbackFailure; }
            IsRolledBack = !Unconfirmed;
            return CleanupFailure is null ? Task.CompletedTask : Task.FromException(CleanupFailure);
        }
        public ValueTask DisposeAsync() { Disposals++; return ValueTask.CompletedTask; }
    }
}
#endif
