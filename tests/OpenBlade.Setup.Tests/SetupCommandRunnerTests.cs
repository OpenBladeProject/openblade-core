using System.Diagnostics;
using OpenBlade.NativeCustody;
using OpenBlade.Setup;

namespace OpenBlade.Setup.Tests;

public sealed class SetupCommandRunnerTests
{
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Install_ScmStoppedBeforeProcessExit_DelaysPayloadActivation(bool bundleManaged)
    {
        const string install = @"C:\Fake\OpenBlade";
        ServiceExitProcess process = new(Path.Combine(install, "OpenBlade.Service.exe"));
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
            PrepareService = token => SetupServiceQuiescence.StopAsync(
                new ServiceExitControl(SetupServiceState.Running), new ServiceExitProcesses(process),
                install, TimeSpan.FromSeconds(5), token),
        };
        Task<int> installTask = new SetupCommandRunner(platform).RunAsync(
            bundleManaged ? BundleManaged("install") : ["install"], CancellationToken.None);
        await process.WaitStarted.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.DoesNotContain("payload-activate", platform.Operations);
        process.Exit.SetResult();
        Assert.Equal(0, await installTask);
        Assert.Contains("payload-activate", platform.Operations);
        Assert.True(process.Disposed);
    }

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    [InlineData(true, true)]
    public async Task Install_ServiceExitFailure_NeverActivatesPayload(bool bundleManaged, bool timeout)
    {
        const string install = @"C:\Fake\OpenBlade";
        ServiceExitProcess process = new(Path.Combine(install, "OpenBlade.Service.exe"));
        using CancellationTokenSource cancellation = new();
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
            PrepareService = token => SetupServiceQuiescence.StopAsync(
                new ServiceExitControl(SetupServiceState.Running), new ServiceExitProcesses(process),
                install, timeout ? TimeSpan.FromMilliseconds(50) : TimeSpan.FromSeconds(5), token),
        };
        Task<int> installTask = new SetupCommandRunner(platform).RunAsync(
            bundleManaged ? BundleManaged("install") : ["install"], cancellation.Token);
        await process.WaitStarted.Task.WaitAsync(TimeSpan.FromSeconds(5));
        if (timeout)
        {
            await Assert.ThrowsAsync<TimeoutException>(() => installTask);
        }
        else
        {
            cancellation.Cancel();
            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => installTask);
        }
        process.Exit.SetResult();
        Assert.DoesNotContain("payload-activate", platform.Operations);
        Assert.True(process.Disposed);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Install_RecoveryShutdownFailure_RetainsActivatedPayloadAndOriginalFailure(bool bundleManaged)
    {
        InvalidOperationException shutdownFailure = new("service process still alive");
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
            FailurePoint = "service-health",
            RecoveryShutdownFailure = shutdownFailure,
            UninstallRegistrationExisted = true,
            UninstallShortcutExisted = true,
        };
        AggregateException failure = await Assert.ThrowsAsync<AggregateException>(() =>
            new SetupCommandRunner(platform).RunAsync(
                bundleManaged ? BundleManaged("install") : ["install"], CancellationToken.None));
        Assert.Equal("service-health failed", failure.InnerExceptions[0].Message);
        Assert.Contains(shutdownFailure, failure.InnerExceptions);
        Assert.Contains(failure.InnerExceptions, item => item.Message.Contains("Its files were kept"));
        string details = Assert.Single(failure.InnerExceptions,
            item => item.Message.Contains("Recovery details:")).Message;
        SetupPayloadRecoveryDetails recovery = platform.Transaction.RecoveryDetails;
        Assert.Contains(recovery.ActiveDirectory, details);
        Assert.Contains(recovery.StagingDirectory, details);
        Assert.Contains(recovery.BackupDirectory, details);
        Assert.Contains(recovery.FailedDirectory, details);
        Assert.Contains("state=Active", details);
        Assert.Contains("Restart the computer, then run this installer again.", details);
        Assert.DoesNotContain("uninstall-registration-install", platform.Operations);
        Assert.DoesNotContain("uninstall-shortcut-install", platform.Operations);
        Assert.Equal(bundleManaged, platform.Operations.Contains("bundle-ownership-remove"));
        Assert.DoesNotContain("payload-rollback", platform.Operations);
        Assert.DoesNotContain("service-restore", platform.Operations);
        Assert.True(platform.Transaction.IsActivated);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Install_FreshRecoveryDeletionFailure_DoesNotPreventPayloadRollback(bool bundleManaged)
    {
        InvalidOperationException deletionFailure = new("service registration remains marked for deletion");
        RecordingSetupPlatform platform = new()
        {
            FailurePoint = "service-health",
            RecoveryRemovalFailure = deletionFailure,
        };

        SetupRestoreIncompleteException failure = await Assert.ThrowsAsync<SetupRestoreIncompleteException>(() =>
            new SetupCommandRunner(platform).RunAsync(
                bundleManaged ? BundleManaged("install") : ["install"], CancellationToken.None));

        Assert.Equal("service-health failed", failure.InnerExceptions[0].Message);
        Assert.Contains(deletionFailure, failure.InnerExceptions);
        Assert.Equal(2, platform.Operations.Count(operation => operation == "service-prepare"));
        Assert.True(platform.Operations.IndexOf("payload-rollback")
            < platform.Operations.IndexOf("service-remove"));
        Assert.False(platform.Transaction.IsActivated);
        Assert.DoesNotContain("payload-commit", platform.Operations);
        Assert.DoesNotContain("service-restore", platform.Operations);
    }

    [Theory]
    [InlineData(false, "Active")]
    [InlineData(true, "Active")]
    [InlineData(false, "RestoreFailed")]
    [InlineData(true, "RestoreFailed")]
    public async Task Install_UnresolvedPayloadRollback_DoesNotRestoreOldLifecycle(
        bool bundleManaged, string recoveryState)
    {
        IOException rollbackFailure = new("previous payload could not be restored");
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            UninstallRegistrationExisted = true,
            UninstallShortcutExisted = true,
            FailurePoint = "service-health",
            Transaction = new RecordingPayloadTransaction(
                hadExistingInstall: true, rollbackFailure: rollbackFailure,
                retainedRecoveryState: recoveryState),
        };
        AggregateException failure = await Assert.ThrowsAsync<AggregateException>(() =>
            new SetupCommandRunner(platform).RunAsync(
                bundleManaged ? BundleManaged("install") : ["install"], CancellationToken.None));
        Assert.Equal("service-health failed", failure.InnerExceptions[0].Message);
        Assert.Contains(rollbackFailure, failure.InnerExceptions);
        Assert.Contains(failure.InnerExceptions, item => item.Message.Contains($"state={recoveryState}"));
        Assert.True(platform.Transaction.IsActivated);
        Assert.DoesNotContain("service-restore", platform.Operations);
        Assert.DoesNotContain("agent-startup-restore:Shortcut", platform.Operations);
        Assert.DoesNotContain("tray-startup-restore:Shortcut", platform.Operations);
        Assert.DoesNotContain("uninstall-registration-install", platform.Operations);
        Assert.DoesNotContain("uninstall-shortcut-install", platform.Operations);
        Assert.Equal(bundleManaged, platform.Operations.Contains("bundle-ownership-remove"));
    }

    // Burn answers a failed install with the uninstall of the same bundle. The
    // marker is written one step before the commit, and must not name a bundle
    // whose Setup could not put the previous version back.
    [Theory]
    [InlineData("shutdown", true)]
    [InlineData("shutdown", false)]
    [InlineData("rollback", true)]
    [InlineData("rollback", false)]
    public async Task Install_FailsAfterItsMarkerAndCannotReturnTheFiles_BurnRollbackRemovesNothing(string failing, bool hadMarker)
    {
        var earlier = hadMarker ? new BundleOwnershipIdentity("WiX Burn", "0.1.0", "0.1.0+oldbuild") : null;
        using CancellationTokenSource cancellation = new();
        RecordingSetupPlatform platform = new()
        {
            CurrentBuildIdentity = "0.2.0+newbuild",
            InitialBundleOwnership = earlier,
            ServiceExists = true,
            ReplacedVersionHeld = true,
            RecoveryShutdownFailure = failing == "shutdown" ? new InvalidOperationException("service process still alive") : null,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true, cancelOnCommit: cancellation,
                rollbackFailure: failing == "rollback" ? new IOException("in use") : null, retainedRecoveryState: "RestoreFailed"),
        };

        await Assert.ThrowsAsync<AggregateException>(() => new SetupCommandRunner(platform).RunAsync(BundleManaged("install"), cancellation.Token));

        Assert.Contains("bundle-ownership-install", platform.Operations);
        Assert.True(platform.Transaction.IsActivated);
        Assert.Equal(earlier, platform.CurrentBundleOwnership);
        platform.Operations.Clear();
        Assert.Equal(0, await new SetupCommandRunner(platform).RunAsync(BundleManaged("uninstall"), CancellationToken.None));
        Assert.Equal(["lifecycle-capture"], platform.Operations);
    }

    // Only Burn's rollback of an install that never finished keeps a version of
    // the command-line Setup, which has an uninstall entry, and one that an
    // interrupted run moved away. What a user asks for is done.
    [Theory]
    [InlineData("bundle", false, false, true, true)]
    [InlineData("bundle", false, true, false, true)]
    [InlineData("bundle", false, false, false, false)]
    [InlineData("bundle", true, true, true, false)]
    [InlineData("bundle and data", false, true, true, false)]
    [InlineData("console", false, true, true, false)]
    [InlineData("console and data", false, true, true, false)]
    [InlineData("orphaned bundle", true, true, true, false)]
    public async Task Uninstall_KeepsAnotherVersionOnlyForARollbackByBurn(string request, bool marker, bool entry, bool held, bool keeps)
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            BundleOwnershipExisted = marker,
            UninstallRegistrationExisted = entry,
            ReplacedVersionHeld = held,
        };

        Assert.Equal(0, await new SetupCommandRunner(platform).RunAsync(request switch
        {
            "bundle" => BundleManaged("uninstall"),
            "bundle and data" => BundleManaged("uninstall", "--purge"),
            "console" => ["uninstall"],
            "console and data" => ["uninstall", "--purge"],
            _ => ["uninstall", "--recover-orphaned-bundle"],
        }, CancellationToken.None));

        if (keeps) { Assert.Equal(["lifecycle-capture"], platform.Operations); return; }
        Assert.Contains("service-remove", platform.Operations);
        Assert.Contains("binaries-remove", platform.Operations);
        Assert.Equal(request.EndsWith("data", StringComparison.Ordinal), platform.Operations.Contains("data-remove"));
    }

    // A later installation must not find a request to move damaged records. An
    // install that was refused left it on purpose, and Burn then rolls back.
    [Theory]
    [InlineData("bundle", true, true)]
    [InlineData("bundle", false, false)]
    [InlineData("bundle and data", false, true)]
    [InlineData("console", false, true)]
    public async Task Uninstall_TakesARecordsRequestBackExceptForARollbackByBurn(string request, bool marker, bool takesBack)
    {
        RecordingSetupPlatform platform = new() { ServiceExists = true, BundleOwnershipExisted = marker, RecordsRequested = true };
        Assert.Equal(0, await new SetupCommandRunner(platform).RunAsync(request switch
        {
            "bundle" => BundleManaged("uninstall"),
            "bundle and data" => BundleManaged("uninstall", "--purge"),
            _ => ["uninstall"],
        }, CancellationToken.None));
        Assert.Equal(takesBack, platform.Operations.Contains("records-request-back"));
        if (!takesBack) { return; }
        // While the bundle can still repeat the uninstall.
        int back = platform.Operations.IndexOf("records-request-back");
        Assert.True(platform.Operations.IndexOf("service-remove") < back && back < platform.Operations.IndexOf("binaries-remove"));
    }

    // Burn shows no console output, so the reason is in the package log.
    [Theory]
    [InlineData(false, "This installation did not finish, and the OpenBlade files on this computer were kept. If OpenBlade does not start, run an OpenBlade installer again.")]
    [InlineData(true, "Another version of OpenBlade is installed, so this installer removed nothing.")]
    public async Task Uninstall_ThatRemovesNothingSaysSoInTheLog(bool marker, string expected)
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            BundleOwnershipExisted = marker,
            BundleOwnershipMatchesCurrentBuild = false,
            ReplacedVersionHeld = true,
        };
        using var log = new TraceOfThisTest();
        Trace.Listeners.Add(log);
        try { Assert.Equal(0, await new SetupCommandRunner(platform).RunAsync(BundleManaged("uninstall"), CancellationToken.None)); }
        finally { Trace.Listeners.Remove(log); }

        Assert.Equal(["lifecycle-capture"], platform.Operations);
        Assert.Equal([expected], log.Lines);
    }

    // Other tests run at the same time and write to the same trace.
    internal sealed class TraceOfThisTest : TraceListener
    {
        private readonly AsyncLocal<bool> here = new() { Value = true };
        internal List<string> Lines { get; } = [];
        public override void Write(string? message) { }
        public override void WriteLine(string? message) { if (here.Value) { Lines.Add(message ?? ""); } }
        public override void TraceEvent(TraceEventCache? eventCache, string source, TraceEventType eventType, int id, string? message) => WriteLine(message);
    }

    // The Service still runs when an install refuses. An uninstall goes on.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Install_StopsBeforeAnyChangeWhenItsServiceCouldNotStart(bool nativeSwitch)
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            ManagedStartRefusal = nativeSwitch ? null : "the reason",
            NativeSwitchRefusal = nativeSwitch ? "the reason" : null,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        Assert.Equal("the reason", (await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None))).Message);

        Assert.Equal(["payload-stage", "lifecycle-capture", "payload-rollback"], platform.Operations);
        Assert.True(platform.ServiceRunning);
        Assert.Equal(0, await new SetupCommandRunner(platform).RunAsync(["uninstall"], CancellationToken.None));
        Assert.Contains("binaries-remove", platform.Operations);
    }

    [Fact]
    public async Task Install_RestoredPayloadCleanupFailure_StillRestoresPriorLifecycle()
    {
        IOException cleanupFailure = new("obsolete failed payload could not be deleted");
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            FailurePoint = "service-health",
            Transaction = new RecordingPayloadTransaction(
                hadExistingInstall: true, rollbackFailure: cleanupFailure),
        };
        SetupRestoreIncompleteException failure = await Assert.ThrowsAsync<SetupRestoreIncompleteException>(() =>
            new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));
        Assert.Contains(cleanupFailure, failure.InnerExceptions);
        Assert.False(platform.Transaction.IsActivated);
        Assert.Contains("service-restore", platform.Operations);
        Assert.DoesNotContain(failure.InnerExceptions,
            item => item.Message.Contains("run this installer again"));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task PawnIoRebootRequiredCommitsAndReturns3010ThroughBothFullInstallRoutes(bool bundleManaged)
    {
        RecordingSetupPlatform platform = new() { PrerequisiteRebootRequired = true };
        int result = await new SetupCommandRunner(platform).RunAsync(
            bundleManaged ? BundleManaged("install") : ["install"], CancellationToken.None);
        Assert.Equal(3010, result);
        Assert.Equal(["payload-stage", "lifecycle-capture"], platform.OperationsAtPrerequisite);
        Assert.Equal("payload-commit", platform.Operations[^1]);
    }

    [Fact]
    public async Task PawnIoFailurePreservesRunningInstallationBeforeAnyProductMutation()
    {
        RecordingSetupPlatform platform = new()
        {
            PrerequisiteFails = true,
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(true)
        };
        await Assert.ThrowsAsync<InvalidOperationException>(() => new SetupCommandRunner(platform)
            .RunAsync(["install"], CancellationToken.None));
        Assert.Equal(["payload-stage", "lifecycle-capture", "payload-rollback"], platform.Operations);
        Assert.DoesNotContain("service-prepare", platform.Operations);
        Assert.DoesNotContain("payload-activate", platform.Operations);
    }
    private const string BundleOwnerId = "01234567-89ab-cdef-0123-456789abcdef";

    private static string[] BundleManaged(string command, params string[] options) =>
        [command, "--bundle-managed", "--bundle-owner-id", BundleOwnerId, .. options];

    [Theory]
    [InlineData("install")]
    [InlineData("uninstall")]
    public async Task BundleManagedCommandWithoutOwnerIdStopsBeforeMutation(string command)
    {
        RecordingSetupPlatform platform = new();

        int exitCode = await new SetupCommandRunner(platform)
            .RunAsync([command, "--bundle-managed"], CancellationToken.None);

        Assert.Equal(2, exitCode);
        Assert.Empty(platform.Operations);
    }

    [Fact]
    public async Task Install_PayloadStagingFailure_HappensBeforeAnyInstalledStateMutation()
    {
        RecordingSetupPlatform platform = new() { FailPayloadStage = true };
        SetupCommandRunner runner = new(platform);

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => runner.RunAsync(["install"], CancellationToken.None));

        Assert.Equal(["payload-stage"], platform.Operations);
        Assert.DoesNotContain("data-remove", platform.Operations);
    }

    [Fact]
    public async Task Install_Update_StagesActivatesVerifiesThenCommitsInExactOrder()
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        int exitCode = await new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None);

        Assert.Equal(0, exitCode);
        Assert.Equal(
            [
                "payload-stage", "lifecycle-capture", "tray-startup-remove", "agent-startup-remove", "start-menu-remove",
                "uninstall-shortcut-remove", "uninstall-registration-remove",
                "service-prepare", "tray-stop", "session-agent-stop",
                "dynamic-lighting-remove", "payload-activate",
                "uninstaller-install", "service-install",
                "service-health", "agent-startup-install", "start-menu-install",
                "uninstall-shortcut-install", "uninstall-registration-install", "tray-startup-install", "payload-commit",
            ],
            platform.Operations);
    }

    [Fact]
    public async Task Install_BundleManaged_LeavesUninstallOwnershipToBurn()
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            UninstallShortcutExisted = true,
            UninstallRegistrationExisted = true,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        int exitCode = await new SetupCommandRunner(platform)
            .RunAsync(BundleManaged("install"), CancellationToken.None);

        Assert.Equal(0, exitCode);
        Assert.Contains("uninstall-shortcut-remove", platform.Operations);
        Assert.Contains("uninstall-registration-remove", platform.Operations);
        Assert.DoesNotContain("uninstaller-install", platform.Operations);
        Assert.DoesNotContain("uninstall-shortcut-install", platform.Operations);
        Assert.DoesNotContain("uninstall-registration-install", platform.Operations);
        Assert.Contains("bundle-ownership-install", platform.Operations);
        Assert.Equal("payload-commit", platform.Operations[^1]);
    }

    [Theory]
    [InlineData("0.1.0+oldbuild")]
    [InlineData("0.1.0+oldbuild|bundle:01234567-89ab-cdef-0123-456789abcdef")]
    public async Task Install_BundleManagedCancellationAfterOwnershipRegistration_RestoresExactOwnership(
        string oldBuild)
    {
        const string newBuild = "0.2.0+newbuild";
        var oldOwnership = new BundleOwnershipIdentity(
            "WiX Burn",
            "0.1.0",
            oldBuild);
        using CancellationTokenSource cancellation = new();
        RecordingSetupPlatform platform = new()
        {
            CurrentBuildIdentity = newBuild,
            InitialBundleOwnership = oldOwnership,
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(
                hadExistingInstall: true,
                cancelOnCommit: cancellation),
        };

        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => new SetupCommandRunner(platform).RunAsync(
                BundleManaged("install"),
                cancellation.Token));

        Assert.Contains("bundle-ownership-install", platform.Operations);
        Assert.Contains("payload-rollback", platform.Operations);
        Assert.Equal(oldOwnership, platform.CurrentBundleOwnership);
        Assert.True(platform.Operations.IndexOf("bundle-ownership-restore")
            < platform.Operations.IndexOf("payload-rollback"));

        platform.CurrentBuildIdentity = oldBuild;
        int uninstallExitCode = await new SetupCommandRunner(platform).RunAsync(
            BundleManaged("uninstall"),
            CancellationToken.None);

        Assert.Equal(0, uninstallExitCode);
        Assert.Contains("binaries-remove", platform.Operations);
        Assert.Null(platform.CurrentBundleOwnership);
    }

    [Fact]
    public async Task Install_BundleManagedOwnershipWithoutRestorableSnapshot_FailsBeforeMutation()
    {
        RecordingSetupPlatform platform = new()
        {
            BundleOwnershipExisted = true,
            OmitBundleOwnershipSnapshot = true,
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        InvalidOperationException failure =
            await Assert.ThrowsAsync<InvalidOperationException>(
                () => new SetupCommandRunner(platform).RunAsync(
                    BundleManaged("install"),
                    CancellationToken.None));

        Assert.Contains(
            "could not be captured safely",
            failure.Message,
            StringComparison.Ordinal);
        Assert.Equal(
            ["payload-stage", "lifecycle-capture", "payload-rollback"],
            platform.Operations);
    }

    [Fact]
    public async Task Install_StandaloneCommandRejectsBundleManagedInstallationBeforeMutation()
    {
        RecordingSetupPlatform platform = new()
        {
            BundleOwnershipExisted = true,
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        InvalidOperationException failure = await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        Assert.Contains("graphical installer", failure.Message, StringComparison.OrdinalIgnoreCase);
        Assert.Equal(
            ["payload-stage", "lifecycle-capture", "payload-rollback"],
            platform.Operations);
    }

    [Fact]
    public async Task Install_BundleManagedFailure_RestoresPriorStandaloneUninstallOwnership()
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            UninstallShortcutExisted = true,
            UninstallRegistrationExisted = true,
            FailurePoint = "service-health",
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform)
                .RunAsync(BundleManaged("install"), CancellationToken.None));

        Assert.Contains("payload-rollback", platform.Operations);
        AssertEndsWith(
            platform.Operations,
            [
                "agent-startup-restore:Shortcut", "tray-startup-restore:Shortcut", "start-menu-install",
                "uninstall-shortcut-install", "uninstall-registration-install", "service-restore",
            ]);
        Assert.Contains("bundle-ownership-remove", platform.Operations);
    }

    [Fact]
    public async Task Install_BundleManagedUpdateWithMissingLegacyTrayShortcut_RepairsAllUsersStartupShortcuts()
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            TrayStartup = SetupStartupRegistration.None,
            SessionAgentStartup = SetupStartupRegistration.None,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        int exitCode = await new SetupCommandRunner(platform).RunAsync(
            BundleManaged("install"),
            CancellationToken.None);

        Assert.Equal(0, exitCode);
        Assert.True(platform.TrayStartupPresent);
        Assert.True(platform.SessionAgentStartupPresent);
        Assert.True(platform.StartMenuShortcutPresent);
        Assert.Contains("tray-startup-install", platform.Operations);
        Assert.Contains("agent-startup-install", platform.Operations);
        Assert.Contains("bundle-ownership-install", platform.Operations);
        Assert.Equal("payload-commit", platform.Operations[^1]);
    }

    [Fact]
    public async Task Install_FreshInstallWithNoPriorShortcut_DefaultsStartupOn()
    {
        RecordingSetupPlatform platform = new()
        {
            TrayStartup = SetupStartupRegistration.None,
            SessionAgentStartup = SetupStartupRegistration.None,
            StartMenuShortcutExisted = false,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: false),
        };

        int exitCode = await new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None);

        Assert.Equal(0, exitCode);
        Assert.True(platform.TrayStartupPresent);
        Assert.True(platform.SessionAgentStartupPresent);
        Assert.True(platform.StartMenuShortcutPresent);
        Assert.Contains("tray-startup-install", platform.Operations);
        Assert.Equal("payload-commit", platform.Operations[^1]);
    }

    [Fact]
    public async Task Install_LifecycleCaptureFailure_RollsBackStagingWithoutMutatingInstalledLifecycle()
    {
        RecordingSetupPlatform platform = new()
        {
            FailurePoint = "lifecycle-capture",
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        Assert.Equal(["payload-stage", "lifecycle-capture", "payload-rollback"], platform.Operations);
    }

    [Theory]
    [InlineData("service-install")]
    [InlineData("service-health")]
    [InlineData("agent-startup-install")]
    [InlineData("tray-startup-install")]
    [InlineData("start-menu-install")]
    [InlineData("uninstall-shortcut-install")]
    [InlineData("uninstall-registration-install")]
    public async Task Install_UpdatePostActivationFailure_RestoresOldTreeServiceAndShortcut(string failurePoint)
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            FailurePoint = failurePoint,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        InvalidOperationException failure = await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        Assert.Equal($"{failurePoint} failed", failure.Message);
        Assert.Equal(1, platform.Operations.Count(operation => operation == "payload-rollback"));
        Assert.DoesNotContain("payload-commit", platform.Operations);
        Assert.DoesNotContain("data-remove", platform.Operations);
        AssertEndsWith(
            platform.Operations,
            [
                "tray-startup-remove", "agent-startup-remove", "start-menu-remove",
                "uninstall-shortcut-remove", "uninstall-registration-remove",
                "dynamic-lighting-remove", "service-prepare", "tray-stop",
                "session-agent-stop", "payload-rollback",
                "agent-startup-restore:Shortcut", "tray-startup-restore:Shortcut", "start-menu-install", "service-restore",
            ]);
        Assert.All(platform.CleanupTokens, token => Assert.False(token.IsCancellationRequested));
    }

    [Theory]
    [InlineData("tray-startup-remove")]
    [InlineData("agent-startup-remove")]
    [InlineData("start-menu-remove")]
    [InlineData("uninstall-shortcut-remove")]
    [InlineData("uninstall-registration-remove")]
    [InlineData("service-prepare")]
    [InlineData("tray-stop")]
    [InlineData("session-agent-stop")]
    [InlineData("dynamic-lighting-remove")]
    public async Task Install_UpdatePreActivationFailureRestoresCapturedLifecycle(
        string failurePoint)
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            UninstallShortcutExisted = true,
            UninstallRegistrationExisted = true,
            FailurePoint = failurePoint,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        InvalidOperationException failure = await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        Assert.Equal($"{failurePoint} failed", failure.Message);
        Assert.DoesNotContain("payload-activate", platform.Operations);
        Assert.Contains("payload-rollback", platform.Operations);
        Assert.Contains("service-restore", platform.Operations);
        Assert.True(platform.ServiceRegistered);
        Assert.True(platform.ServiceRunning);
        Assert.True(platform.TrayStartupPresent);
        Assert.True(platform.SessionAgentStartupPresent);
        Assert.True(platform.StartMenuShortcutPresent);
    }

    [Fact]
    public async Task Install_FreshInstallFailure_RemovesNewServiceShortcutAndActivatedTree()
    {
        RecordingSetupPlatform platform = new()
        {
            FailurePoint = "service-health",
            TrayStartup = SetupStartupRegistration.None,
            SessionAgentStartup = SetupStartupRegistration.None,
            StartMenuShortcutExisted = false,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: false),
        };

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        AssertEndsWith(
            platform.Operations,
            [
                "tray-startup-remove", "agent-startup-remove", "start-menu-remove",
                "uninstall-shortcut-remove", "uninstall-registration-remove",
                "dynamic-lighting-remove", "service-prepare", "tray-stop",
                "session-agent-stop", "payload-rollback", "agent-startup-restore:None",
                "tray-startup-restore:None", "service-remove",
            ]);
        Assert.DoesNotContain("tray-startup-install", platform.Operations);
        Assert.DoesNotContain("data-remove", platform.Operations);
    }

    [Theory]
    [InlineData(false, "copy failed")]
    [InlineData(true, "SHA-256 verification failed")]
    public async Task Install_UninstallerCopyOrVerificationFailure_RollsBackActivatedPayload(
        bool existingInstall,
        string failureMessage)
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = existingInstall,
            UninstallerFailure = failureMessage.Contains("SHA-256", StringComparison.Ordinal)
                ? new InvalidDataException(failureMessage)
                : new IOException(failureMessage),
            Transaction = new RecordingPayloadTransaction(existingInstall),
        };

        Exception failure = await Assert.ThrowsAnyAsync<Exception>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        Assert.Equal(failureMessage, failure.Message);
        Assert.Contains("payload-activate", platform.Operations);
        Assert.Contains("uninstaller-install", platform.Operations);
        Assert.Contains("payload-rollback", platform.Operations);
        Assert.DoesNotContain("payload-commit", platform.Operations);
        Assert.Equal(existingInstall, platform.Operations.Contains("service-restore"));
    }

    [Fact]
    public async Task Install_UpdateFailure_PreservesStoppedServiceAndMissingStartupShortcut()
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            ServiceWasRunning = false,
            TrayStartup = SetupStartupRegistration.None,
            SessionAgentStartup = SetupStartupRegistration.None,
            FailurePoint = "service-health",
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        Assert.Equal(1, platform.Operations.Count(operation => operation == "service-install"));
        Assert.Equal(1, platform.Operations.Count(operation => operation == "service-health"));
        Assert.DoesNotContain("tray-startup-install", platform.Operations);
        AssertEndsWith(
            platform.Operations,
            ["payload-rollback", "agent-startup-restore:None", "tray-startup-restore:None", "start-menu-install", "service-restore"]);
    }

    [Fact]
    public async Task Install_UpdateFailure_ReregistersPriorDynamicLightingIdentityAfterPayloadRollback()
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            DynamicLightingIdentityRegistered = true,
            FailurePoint = "service-health",
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        int rollbackIndex = platform.Operations.IndexOf("payload-rollback");
        int restoreIdentityIndex = platform.Operations.LastIndexOf("dynamic-lighting-install");
        int restoreServiceIndex = platform.Operations.IndexOf("service-restore");
        Assert.True(rollbackIndex >= 0);
        Assert.True(restoreIdentityIndex > rollbackIndex);
        Assert.True(restoreServiceIndex > restoreIdentityIndex);
        Assert.Equal(1, platform.Operations.Count(
            operation => operation == "dynamic-lighting-install"));
    }

    [Fact]
    public async Task Install_ServicePrepareFailureAfterCapture_RestoresPriorRunningServiceAndShortcut()
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            TrayStartup = SetupStartupRegistration.Shortcut,
            FailurePoint = "service-prepare",
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        AssertEndsWith(
            platform.Operations,
            [
                "tray-startup-remove", "agent-startup-remove", "start-menu-remove",
                "uninstall-shortcut-remove", "uninstall-registration-remove",
                "dynamic-lighting-remove", "payload-rollback",
                "agent-startup-restore:Shortcut", "tray-startup-restore:Shortcut", "start-menu-install", "service-restore",
            ]);
        Assert.DoesNotContain("service-remove", platform.Operations);
    }

    [Theory]
    [InlineData(SetupStartupRegistration.None, SetupStartupRegistration.Shortcut)]
    [InlineData(SetupStartupRegistration.Shortcut, SetupStartupRegistration.SignInTask)]
    [InlineData(SetupStartupRegistration.SignInTask, SetupStartupRegistration.None)]
    [InlineData(SetupStartupRegistration.None, SetupStartupRegistration.None)]
    [InlineData(SetupStartupRegistration.Shortcut, SetupStartupRegistration.Shortcut)]
    [InlineData(SetupStartupRegistration.SignInTask, SetupStartupRegistration.SignInTask)]
    public async Task Install_UpdateFailure_RestoresEachPriorStartupKindAgentThenTray(
        SetupStartupRegistration tray,
        SetupStartupRegistration agent)
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            TrayStartup = tray,
            SessionAgentStartup = agent,
            FailurePoint = "service-health",
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        string agentRestore = $"agent-startup-restore:{agent}";
        string trayRestore = $"tray-startup-restore:{tray}";
        Assert.Single(platform.Operations, agentRestore);
        Assert.Single(platform.Operations, trayRestore);
        Assert.True(platform.Operations.IndexOf(agentRestore) < platform.Operations.IndexOf(trayRestore));
        Assert.Equal(tray, platform.TrayStartupKind);
        Assert.Equal(agent, platform.SessionAgentStartupKind);
    }

    [Fact]
    public async Task Install_RegistersAgentThenStartMenuThenTray()
    {
        RecordingSetupPlatform platform = new()
        {
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: false),
        };

        int exitCode = await new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None);

        Assert.Equal(0, exitCode);
        int agentIndex = platform.Operations.IndexOf("agent-startup-install");
        int menuIndex = platform.Operations.IndexOf("start-menu-install");
        int trayIndex = platform.Operations.IndexOf("tray-startup-install");
        Assert.True(agentIndex >= 0 && agentIndex < menuIndex && menuIndex < trayIndex);
        Assert.Equal(SetupStartupRegistration.SignInTask, platform.TrayStartupKind);
        Assert.Equal(SetupStartupRegistration.SignInTask, platform.SessionAgentStartupKind);
    }

    [Fact]
    public async Task Install_NoOldBinaryTreeButRunningService_FailsClosedBeforeAnyLifecycleMutation()
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: false),
        };

        InvalidOperationException failure = await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        Assert.Equal("The OpenBlade service is registered, but its files are missing. Uninstall OpenBlade, then run Setup again.", failure.Message);
        Assert.Equal(["payload-stage", "lifecycle-capture", "payload-rollback"], platform.Operations);
        Assert.True(platform.ServiceRegistered);
        Assert.True(platform.ServiceRunning);
        Assert.True(platform.TrayStartupPresent);
    }

    [Fact]
    public async Task Install_NoOldBinaryTreeButStoppedService_FailsClosedBeforeAnyLifecycleMutation()
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            ServiceWasRunning = false,
            TrayStartup = SetupStartupRegistration.Shortcut,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: false),
        };

        InvalidOperationException failure = await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        Assert.Equal("The OpenBlade service is registered, but its files are missing. Uninstall OpenBlade, then run Setup again.", failure.Message);
        Assert.Equal(["payload-stage", "lifecycle-capture", "payload-rollback"], platform.Operations);
        Assert.True(platform.ServiceRegistered);
        Assert.False(platform.ServiceRunning);
        Assert.True(platform.TrayStartupPresent);
    }

    [Fact]
    public async Task Install_RecoveryFailure_PreservesOriginalThenRecoveryFailure()
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            FailurePoint = "service-health",
            Transaction = new RecordingPayloadTransaction(
                hadExistingInstall: true,
                rollbackFailure: new IOException("rollback failed")),
        };

        SetupRestoreIncompleteException failure = await Assert.ThrowsAsync<SetupRestoreIncompleteException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        Assert.Equal("service-health failed", failure.InnerExceptions[0].Message);
        Assert.Contains(failure.InnerExceptions, exception => exception.Message == "rollback failed");
        Assert.DoesNotContain("data-remove", platform.Operations);
    }

    // The Service gets its own time, however long the steps before it took, and
    // a step that runs out of time says so.
    [Theory]
    [InlineData("install", false)]
    [InlineData("install", true)]
    [InlineData("uninstall", false)]
    [InlineData("uninstall", true)]
    public async Task ARestoredServiceDoesNotDependOnTheTimeOfEarlierSteps(string command, bool startHangs)
    {
        var clock = new ManualClock();
        CancellationToken service = default;
        RecordingSetupPlatform platform = null!;
        platform = new()
        {
            ServiceExists = true,
            FailurePoint = command == "install" ? "service-health" : "service-remove",
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
            ObserveOperation = operation =>
            {
                if (operation == "start-menu-install") { clock.Advance(TimeSpan.FromSeconds(60)); }
                if (operation != "service-restore") { return; }
                service = platform.ServiceRestoreToken;
                Assert.False(service.IsCancellationRequested);
                // Four waits of 30 seconds each fit.
                clock.Advance(TimeSpan.FromSeconds(121));
                Assert.False(service.IsCancellationRequested);
                if (!startHangs) { return; }
                clock.Advance(TimeSpan.FromSeconds(60));
                service.ThrowIfCancellationRequested();
            },
        };

        var reported = await Record.ExceptionAsync(() => new SetupCommandRunner(platform, clock: clock).RunAsync([command], CancellationToken.None));

        Assert.True(platform.ServiceRestoreToken.CanBeCanceled);
        if (startHangs)
        {
            Assert.Equal("Setup ran out of time while it put OpenBlade back.",
                Assert.IsType<SetupRestoreIncompleteException>(reported).InnerExceptions[^1].Message);
        }
        else { Assert.IsType(command == "install" ? typeof(InvalidOperationException) : typeof(SetupUninstallRefusedException), reported); }
    }

    private sealed class ManualClock : TimeProvider
    {
        private readonly List<Timer> timers = [];
        private TimeSpan now;
        public override ITimer CreateTimer(TimerCallback callback, object? state, TimeSpan dueTime, TimeSpan period)
        {
            var timer = new Timer(() => callback(state)) { Due = now + dueTime };
            timers.Add(timer);
            return timer;
        }
        internal void Advance(TimeSpan time)
        {
            now += time;
            foreach (var timer in timers.Where(timer => timer.Due <= now).ToArray()) { timers.Remove(timer); timer.Fire(); }
        }
        private sealed class Timer(Action fire) : ITimer
        {
            private bool disposed;
            internal TimeSpan Due { get; init; }
            internal void Fire() { if (!disposed) { fire(); } }
            public bool Change(TimeSpan dueTime, TimeSpan period) => throw new NotSupportedException();
            public void Dispose() => disposed = true;
            public ValueTask DisposeAsync() { Dispose(); return ValueTask.CompletedTask; }
        }
    }

    [Fact]
    public async Task Install_RollbackAndDisposeCleanupFailures_DoNotMaskOriginalFailure()
    {
        RecordingPayloadTransaction transaction = new(
            hadExistingInstall: true,
            rollbackFailure: new IOException("rollback cleanup failed"),
            disposeCleanupFailure: new IOException("dispose cleanup failed"));
        RecordingSetupPlatform platform = new()
        {
            FailurePoint = "lifecycle-capture",
            Transaction = transaction,
        };

        SetupRestoreIncompleteException failure = await Assert.ThrowsAsync<SetupRestoreIncompleteException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        Assert.Equal("lifecycle-capture failed", failure.InnerExceptions[0].Message);
        Assert.Contains(failure.InnerExceptions, exception => exception.Message == "rollback cleanup failed");
        Assert.True(transaction.DisposeCleanupFailureObserved);
        Assert.DoesNotContain(failure.InnerExceptions, exception => exception.Message == "dispose cleanup failed");
    }

    [Fact]
    public async Task Install_CommittedCleanupWarning_IsOperatorVisibleWithoutRollback()
    {
        const string warning = "OpenBlade updated; guarded rollback directory retained.";
        RecordingSetupPlatform platform = new()
        {
            Transaction = new RecordingPayloadTransaction(false, commitWarning: warning),
        };
        StringWriter errors = new();
        TextWriter original = Console.Error;
        Console.SetError(errors);
        try
        {
            int exitCode = await new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None);

            Assert.Equal(0, exitCode);
            Assert.Contains(warning, errors.ToString(), StringComparison.Ordinal);
            Assert.DoesNotContain("payload-rollback", platform.Operations);
        }
        finally
        {
            Console.SetError(original);
        }
    }

    [Fact]
    public async Task Install_CommittedCleanupWarningWriterFailure_CannotEnterRecoveryOrFailInstall()
    {
        RecordingSetupPlatform platform = new()
        {
            TrayStartup = SetupStartupRegistration.None,
            Transaction = new RecordingPayloadTransaction(
                false,
                commitWarning: "guarded rollback directory retained"),
        };
        TextWriter original = Console.Error;
        Console.SetError(new ThrowingTextWriter());
        int exitCode;
        try
        {
            exitCode = await new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None);
        }
        finally
        {
            Console.SetError(original);
        }

        Assert.Equal(0, exitCode);
        int commitIndex = platform.Operations.IndexOf("payload-commit");
        Assert.True(commitIndex >= 0);
        Assert.DoesNotContain("payload-rollback", platform.Operations.Skip(commitIndex + 1));
        Assert.DoesNotContain("tray-startup-remove", platform.Operations.Skip(commitIndex + 1));
        Assert.DoesNotContain("service-remove", platform.Operations.Skip(commitIndex + 1));
        Assert.DoesNotContain("service-prepare", platform.Operations.Skip(commitIndex + 1));
        Assert.DoesNotContain("tray-stop", platform.Operations.Skip(commitIndex + 1));
    }

    [Fact]
    public async Task Install_CancellationAfterActivation_UsesNonCancelledRecoveryToken()
    {
        using CancellationTokenSource cancellation = new();
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            FailurePoint = "service-install-cancel",
            Cancellation = cancellation,
            Transaction = new RecordingPayloadTransaction(hadExistingInstall: true),
        };

        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], cancellation.Token));

        Assert.Contains("payload-rollback", platform.Operations);
        Assert.All(platform.CleanupTokens, token => Assert.False(token.IsCancellationRequested));
        Assert.DoesNotContain("data-remove", platform.Operations);
    }

    [Fact]
    public async Task Uninstall_PreservesProfilesUnlessPurgeIsExplicit()
    {
        RecordingSetupPlatform platform = new();

        int exitCode = await new SetupCommandRunner(platform).RunAsync(["uninstall"], CancellationToken.None);

        Assert.Equal(0, exitCode);
        Assert.Equal(
            ["lifecycle-capture", "tray-startup-remove", "agent-startup-remove", "start-menu-remove", "service-remove", "tray-stop", "session-agent-stop", "dynamic-lighting-remove", "uninstall-shortcut-remove", "uninstall-registration-remove", "binaries-remove"],
            platform.Operations);
        Assert.DoesNotContain("data-remove", platform.Operations);
    }

    [Fact]
    public async Task UninstallPurge_RemovesMachineAndUserData()
    {
        RecordingSetupPlatform platform = new();

        int exitCode = await new SetupCommandRunner(platform).RunAsync(["uninstall", "--purge"], CancellationToken.None);

        Assert.Equal(0, exitCode);
        Assert.Equal(
            ["lifecycle-capture", "tray-startup-remove", "agent-startup-remove", "start-menu-remove", "service-remove", "tray-stop", "session-agent-stop", "dynamic-lighting-remove", "uninstall-shortcut-remove", "uninstall-registration-remove", "binaries-remove", "data-remove"],
            platform.Operations);
    }

    [Fact]
    public async Task Uninstall_BinaryRemovalFailure_RestoresExistingRetryEntries()
    {
        RecordingSetupPlatform platform = new()
        {
            UninstallShortcutExisted = true,
            UninstallRegistrationExisted = true,
            FailurePoint = "binaries-remove",
        };

        InvalidOperationException failure = await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["uninstall"], CancellationToken.None));

        Assert.Equal("binaries-remove failed", failure.Message);
        AssertEndsWith(
            platform.Operations,
            ["uninstall-shortcut-remove", "uninstall-registration-remove", "binaries-remove",
             "uninstall-shortcut-install", "uninstall-registration-install"]);
    }

    [Fact]
    public async Task Uninstall_BinaryRemovalFailure_ReregistersPriorDynamicLightingIdentity()
    {
        RecordingSetupPlatform platform = new()
        {
            DynamicLightingIdentityRegistered = true,
            FailurePoint = "binaries-remove",
        };

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["uninstall"], CancellationToken.None));

        int binaryFailureIndex = platform.Operations.IndexOf("binaries-remove");
        int identityRecoveryIndex = platform.Operations.LastIndexOf("dynamic-lighting-install");
        Assert.True(identityRecoveryIndex > binaryFailureIndex);
    }

    [Fact]
    public async Task Uninstall_BundleManaged_RemovesOwnershipBeforeBinaries()
    {
        RecordingSetupPlatform platform = new() { BundleOwnershipExisted = true };

        int exitCode = await new SetupCommandRunner(platform)
            .RunAsync(BundleManaged("uninstall"), CancellationToken.None);

        Assert.Equal(0, exitCode);
        AssertEndsWith(
            platform.Operations,
            [
                "uninstall-shortcut-remove", "uninstall-registration-remove",
                "bundle-ownership-remove", "binaries-remove",
            ]);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Uninstall_SupersededBundleManagedCommandLeavesDifferentPayloadUntouched(
        bool purge)
    {
        RecordingSetupPlatform platform = new()
        {
            BundleOwnershipExisted = true,
            BundleOwnershipMatchesCurrentBuild = false,
        };

        string[] options = purge ? ["--purge"] : [];
        int exitCode = await new SetupCommandRunner(platform)
            .RunAsync(BundleManaged("uninstall", options), CancellationToken.None);

        Assert.Equal(0, exitCode);
        Assert.Equal(["lifecycle-capture"], platform.Operations);
    }

    // A newer native bundle runs the uninstall of the managed bundle that it
    // replaced, so that case is still ignored first.
    [Fact]
    public async Task Uninstall_SupersededByANativeBundleIsStillIgnored()
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            PredecessorKind = SetupServicePredecessorKind.UnopenedNative,
            BundleOwnershipExisted = true,
            BundleOwnershipMatchesCurrentBuild = false,
        };

        Assert.Equal(0, await new SetupCommandRunner(platform).RunAsync(BundleManaged("uninstall"), CancellationToken.None));

        Assert.Equal(["lifecycle-capture"], platform.Operations);
    }

    // A Fan Stop guardian that nothing in the run can end is refused before the
    // first change. The superseded bundle changes nothing, so it does not ask.
    [Theory]
    [InlineData("install", false)]
    [InlineData("uninstall", false, "lifecycle-capture")]
    [InlineData("uninstall", true, "lifecycle-capture")]
    public async Task StrandedGuardian_StopsEveryCommandBeforeAnyChange(string command, bool superseded, params string[] operations)
    {
        InvalidOperationException stranded = new("guardian");
        RecordingSetupPlatform platform = new() { StrandedGuardian = stranded, BundleOwnershipExisted = superseded, BundleOwnershipMatchesCurrentBuild = !superseded };
        Task<int> run = new SetupCommandRunner(platform).RunAsync(superseded ? BundleManaged(command) : [command], CancellationToken.None);

        if (superseded) { Assert.Equal(0, await run); }
        else { Assert.Same(stranded, await Assert.ThrowsAsync<InvalidOperationException>(() => run)); }

        Assert.Equal(operations, platform.Operations);
    }

    // The bundle case is what Burn runs to undo its own refused install.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Uninstall_NativeServiceItDidNotOpen_StopsBeforeAnyChange(bool bundleManaged)
    {
        RecordingSetupPlatform platform = new() { ServiceExists = true, PredecessorKind = SetupServicePredecessorKind.UnopenedNative };

        InvalidOperationException failure = await Assert.ThrowsAsync<InvalidOperationException>(() => new SetupCommandRunner(platform)
            .RunAsync(bundleManaged ? BundleManaged("uninstall") : ["uninstall", "--purge"], CancellationToken.None));

        Assert.Equal("This installer cannot remove the installed version of OpenBlade. Nothing was changed. "
            + "To remove OpenBlade, use the installer of the installed version.", failure.Message);
        RequireWholeInFailureSummary(failure);
        Assert.Equal(["lifecycle-capture"], platform.Operations);
    }

    // The staged copy is the only thing to clean up, whether or not the
    // program folder is still there.
    [Theory]
    [InlineData(false, true)]
    [InlineData(true, true)]
    [InlineData(false, false)]
    public async Task Install_NativeServiceItDidNotOpen_StopsBeforeAnyChange(bool bundleManaged, bool programFolder)
    {
        RecordingSetupPlatform platform = new()
        {
            ServiceExists = true,
            PredecessorKind = SetupServicePredecessorKind.UnopenedNative,
            Transaction = new(hadExistingInstall: programFolder),
        };

        InvalidOperationException failure = await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(() => new SetupCommandRunner(platform)
            .RunAsync(bundleManaged ? BundleManaged("install") : ["install"], CancellationToken.None));

        Assert.Equal("This installer cannot replace the installed version of OpenBlade, and did not change it. "
            + "To update it, use its own installer. To use this version instead, remove the installed one in Windows Installed apps, then run this installer.", failure.Message);
        RequireWholeInFailureSummary(failure);
        Assert.Equal(["payload-stage", "lifecycle-capture", "payload-rollback"], platform.Operations);
        Assert.Empty(platform.OperationsAtPrerequisite);
    }

    // The graphical installer shows the summary, which cuts long messages.
    private static void RequireWholeInFailureSummary(Exception failure) => Assert.Contains(failure.Message,
        SetupFailureDetails.Create(SetupProgressEvent.Create(SetupProgressCode.ReadInstallState), failure).Arguments);

    [Fact]
    public async Task Uninstall_BundleManagedBinaryFailure_RestoresOwnership()
    {
        RecordingSetupPlatform platform = new()
        {
            BundleOwnershipExisted = true,
            FailurePoint = "binaries-remove",
        };

        InvalidOperationException failure = await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform)
                .RunAsync(BundleManaged("uninstall"), CancellationToken.None));

        Assert.Equal("binaries-remove failed", failure.Message);
        AssertEndsWith(
            platform.Operations,
            ["bundle-ownership-remove", "binaries-remove", "bundle-ownership-restore"]);
    }

    [Fact]
    public async Task Uninstall_OrphanedBundleRecovery_RemovesOwnershipBeforeBinaries()
    {
        RecordingSetupPlatform platform = new() { BundleOwnershipExisted = true };

        int exitCode = await new SetupCommandRunner(platform)
            .RunAsync(["uninstall", "--recover-orphaned-bundle"], CancellationToken.None);

        Assert.Equal(0, exitCode);
        AssertEndsWith(
            platform.Operations,
            [
                "uninstall-shortcut-remove", "uninstall-registration-remove",
                "bundle-ownership-remove", "binaries-remove",
            ]);
    }

    [Fact]
    public async Task Uninstall_OrphanedBundleRecoveryRequiresOwnershipMarker()
    {
        RecordingSetupPlatform platform = new();

        InvalidOperationException failure = await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform)
                .RunAsync(["uninstall", "--recover-orphaned-bundle"], CancellationToken.None));

        Assert.Contains("No orphaned", failure.Message, StringComparison.Ordinal);
        Assert.Equal(["lifecycle-capture"], platform.Operations);
    }

    [Fact]
    public async Task Uninstall_OrphanedBundleRecoveryFailure_RestoresOwnership()
    {
        RecordingSetupPlatform platform = new()
        {
            BundleOwnershipExisted = true,
            FailurePoint = "binaries-remove",
        };

        await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform)
                .RunAsync(["uninstall", "--recover-orphaned-bundle"], CancellationToken.None));

        AssertEndsWith(
            platform.Operations,
            ["bundle-ownership-remove", "binaries-remove", "bundle-ownership-restore"]);
    }

    [Fact]
    public async Task Uninstall_StandaloneCommandRejectsBundleManagedInstallationBeforeMutation()
    {
        RecordingSetupPlatform platform = new() { BundleOwnershipExisted = true };

        InvalidOperationException failure = await Assert.ThrowsAsync<InvalidOperationException>(
            () => new SetupCommandRunner(platform).RunAsync(["uninstall"], CancellationToken.None));

        Assert.Contains("graphical installer", failure.Message, StringComparison.OrdinalIgnoreCase);
        Assert.Equal(["lifecycle-capture"], platform.Operations);
    }

    [Fact]
    public async Task InvalidCommand_PrintsShippedExecutableSyntax()
    {
        RecordingSetupPlatform platform = new();
        StringWriter errors = new();
        TextWriter original = Console.Error;
        Console.SetError(errors);
        try
        {
            int exitCode = await new SetupCommandRunner(platform).RunAsync([], CancellationToken.None);

            Assert.Equal(2, exitCode);
            Assert.Contains("OpenBlade.Setup.exe install", errors.ToString(), StringComparison.Ordinal);
            Assert.Contains("--recover-orphaned-bundle", errors.ToString(), StringComparison.Ordinal);
        }
        finally
        {
            Console.SetError(original);
        }
    }

    [Fact]
    public async Task Install_ReportsConcreteTransactionalWorkInExecutionOrder()
    {
        RecordingSetupPlatform platform = new();
        RecordingSetupProgressReporter progress = new();

        int exitCode = await new SetupCommandRunner(platform, progress)
            .RunAsync(BundleManaged("install"), CancellationToken.None);

        Assert.Equal(0, exitCode);
        Assert.Equal(SetupProgressCode.InspectPayload, progress.Events[0].Code);
        Assert.Contains(
            progress.Events,
            item => item.Code == SetupProgressCode.StopServiceForReplacement);
        Assert.Contains(progress.Events, item => item.Code == SetupProgressCode.InstallService);
        Assert.Contains(progress.Events, item => item.Code == SetupProgressCode.WriteBundleOwnership);
        Assert.True(
            progress.Events.FindIndex(item => item.Code == SetupProgressCode.StopServiceForReplacement)
            < progress.Events.FindIndex(item => item.Code == SetupProgressCode.InstallService));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ManagedIncomingTransactionAlsoPreservesNativePredecessorRecoveryFence(bool bundleManaged)
    {
        var platform = new RecordingSetupPlatform
        {
            ServiceExists = true,
            PredecessorKind = SetupServicePredecessorKind.Native,
            PreparedTransition = SetupServiceTransition.NativeRetired,
            Transaction = new RecordingPayloadTransaction(true),
            FailurePoint = "tray-stop",
        };
        await Assert.ThrowsAsync<OpenBlade.NativeCustody.NativeRecoveryException>(() => new SetupCommandRunner(platform).RunAsync(
            bundleManaged ? BundleManaged("install") : ["install"], CancellationToken.None));
        Assert.Equal(bundleManaged, platform.Operations.Contains("bundle-ownership-remove"));
        Assert.DoesNotContain("service-restore", platform.Operations);
        Assert.DoesNotContain("tray-startup-restore:Shortcut", platform.Operations);
        Assert.DoesNotContain("service-install", platform.Operations);
    }

    [Fact]
    public async Task Install_NativeRecoveryAlsoReportsAMarkerItCouldNotReturn()
    {
        var marker = new IOException("the registry is not available");
        var platform = new RecordingSetupPlatform
        {
            ServiceExists = true,
            PredecessorKind = SetupServicePredecessorKind.Native,
            PreparedTransition = SetupServiceTransition.NativeRetired,
            Transaction = new RecordingPayloadTransaction(true),
            FailurePoint = "tray-stop",
            ObserveOperation = operation => { if (operation == "bundle-ownership-remove") { throw marker; } },
        };
        var reported = await Assert.ThrowsAsync<NativeRecoveryException>(
            () => new SetupCommandRunner(platform).RunAsync(BundleManaged("install"), CancellationToken.None));
        var causes = Assert.IsType<AggregateException>(reported.InnerException).InnerExceptions;
        Assert.Equal("tray-stop failed", causes[0].Message);
        Assert.Same(marker, causes[1]);
    }

    private static void AssertEndsWith(IReadOnlyList<string> actual, IReadOnlyList<string> expected)
    {
        Assert.True(actual.Count >= expected.Count);
        Assert.Equal(expected, actual.Skip(actual.Count - expected.Count));
    }

    internal sealed class RecordingSetupPlatform : ISetupPlatform
    {
        public bool PrerequisiteFails { get; init; }
        public Exception? PrerequisiteFailure { get; init; }
        public Exception? CaptureFailure { get; init; }
        public bool PrerequisiteRebootRequired { get; init; }
        public string[] OperationsAtPrerequisite { get; private set; } = [];
        public Task<bool> EnsureCpuTemperaturePrerequisiteAsync(string stagedPayloadDirectory, CancellationToken cancellationToken)
        {
            OperationsAtPrerequisite = Operations.ToArray();
            if (PrerequisiteFailure is { } failure) { return Task.FromException<bool>(failure); }
            return PrerequisiteFails ? Task.FromException<bool>(new InvalidOperationException("PawnIO failed"))
                : Task.FromResult(PrerequisiteRebootRequired);
        }
        public List<string> Operations { get; } = [];
        public List<CancellationToken> CleanupTokens { get; } = [];
        public bool FailPayloadStage { get; init; }
        public bool ServiceExists { get; init; }
        public SetupServicePredecessorKind? PredecessorKind { get; init; }
        public SetupServiceTransition ServiceTransition { get => ReadTransition?.Invoke() ?? field; set; }
        public Func<SetupServiceTransition>? ReadTransition { get; init; }
        public SetupServiceTransition PreparedTransition { get; init; } = SetupServiceTransition.ManagedPrepared;
        public Action? PrepareNativeTransition { get; init; }
        public Action<string>? ObserveOperation { get; init; }
        public bool ServiceWasRunning { get; init; } = true;
        public SetupStartupRegistration TrayStartup { get; init; } = SetupStartupRegistration.Shortcut;
        public SetupStartupRegistration SessionAgentStartup { get; init; } = SetupStartupRegistration.Shortcut;
        public bool StartMenuShortcutExisted { get; init; } = true;
        public bool UninstallShortcutExisted { get; init; }
        public bool UninstallRegistrationExisted { get; init; }
        public bool BundleOwnershipExisted { get; init; }
        public bool ReplacedVersionHeld { get; init; }
        public bool HoldsReplacedVersion() => ReplacedVersionHeld;
        public string? ManagedStartRefusal { get; init; }
        public Task RequireManagedServiceCanStartAsync(CancellationToken cancellationToken) =>
            ManagedStartRefusal is { } refusal ? Task.FromException(new InvalidOperationException(refusal)) : Task.CompletedTask;
        public bool RecordsRequested { get; init; }
        public Task TakeBackRecordsRequestAsync(CancellationToken cancellationToken) =>
            RecordsRequested ? AddAsync("records-request-back", cancellationToken) : Task.CompletedTask;
        public string? NativeSwitchRefusal { get; init; }
        public bool BundleOwnershipMatchesCurrentBuild { get; init; } = true;
        public BundleOwnershipIdentity? InitialBundleOwnership { get; init; }
        public bool OmitBundleOwnershipSnapshot { get; init; }
        public bool DynamicLightingIdentityRegistered { get; init; }
        public string CurrentBuildIdentity { get; set; } = "0.1.0+current";
        public string? FailurePoint { get; set; }
        public Func<CancellationToken, Task>? PrepareService { get; init; }
        public Func<CancellationToken, Task>? RestoreService { get; init; }
        public Exception? RecoveryShutdownFailure { get; init; }
        public Exception? RecoveryRemovalFailure { get; init; }
        public CancellationTokenSource? Cancellation { get; init; }
        public Exception? UninstallerFailure { get; init; }
        public ISetupPayloadTransaction? PayloadOverride { get; init; }
        public RecordingPayloadTransaction Transaction { get; init; } = new(hadExistingInstall: false);
        private bool lifecycleInitialized;
        private bool serviceRegistered;
        private bool serviceRunning;
        private SetupStartupRegistration trayStartup;
        private SetupStartupRegistration sessionAgentStartup;
        private bool startMenuShortcutPresent;
        private BundleOwnershipIdentity? bundleOwnership;

        public bool ServiceRegistered => serviceRegistered;
        public bool ServiceRunning => serviceRunning;
        public CancellationToken ServiceRestoreToken { get; private set; }
        public bool TrayStartupPresent => trayStartup != SetupStartupRegistration.None;
        public SetupStartupRegistration TrayStartupKind => trayStartup;
        public bool SessionAgentStartupPresent => sessionAgentStartup != SetupStartupRegistration.None;
        public SetupStartupRegistration SessionAgentStartupKind => sessionAgentStartup;
        public bool StartMenuShortcutPresent => startMenuShortcutPresent;
        public BundleOwnershipIdentity? CurrentBundleOwnership => bundleOwnership;

        public string CurrentUserSid => "S-1-5-21-test";

        public Exception? StrandedGuardian { get; init; }
        public Task RequireNoStrandedGuardianAsync(CancellationToken cancellationToken) =>
            StrandedGuardian is { } failure ? Task.FromException(failure) : Task.CompletedTask;

        public Task<ISetupPayloadTransaction> StagePayloadAsync(CancellationToken cancellationToken)
        {
            Operations.Add("payload-stage");
            Transaction.Operations = Operations;
            return FailPayloadStage
                ? Task.FromException<ISetupPayloadTransaction>(new InvalidOperationException("payload staging failed"))
                : Task.FromResult(PayloadOverride ?? Transaction);
        }

        public Task<SetupInstallLifecycleState> CaptureInstallLifecycleStateAsync(
            CancellationToken cancellationToken)
        {
            Operations.Add("lifecycle-capture");
            if (CaptureFailure is { } failure) { return Task.FromException<SetupInstallLifecycleState>(failure); }
            if (FailurePoint == "lifecycle-capture")
            {
                FailurePoint = null;
                return Task.FromException<SetupInstallLifecycleState>(
                    new InvalidOperationException("lifecycle-capture failed"));
            }

            if (!lifecycleInitialized)
            {
                serviceRegistered = ServiceExists;
                serviceRunning = ServiceExists && ServiceWasRunning;
                trayStartup = TrayStartup;
                sessionAgentStartup = SessionAgentStartup;
                startMenuShortcutPresent = StartMenuShortcutExisted;
                bundleOwnership = InitialBundleOwnership
                    ?? (BundleOwnershipExisted
                        ? new BundleOwnershipIdentity(
                            "WiX Burn",
                            "0.1.0",
                            BundleOwnershipMatchesCurrentBuild
                                ? CurrentBuildIdentity
                                : "0.1.0+different")
                        : null);
                lifecycleInitialized = true;
            }

            BundleOwnershipIdentity? capturedOwnership =
                OmitBundleOwnershipSnapshot ? null : bundleOwnership;
            return Task.FromResult(new SetupInstallLifecycleState(
                new(serviceRegistered, serviceRunning) { Kind = PredecessorKind ?? (serviceRegistered ? SetupServicePredecessorKind.Managed : SetupServicePredecessorKind.Absent), NativeSwitchRefusal = NativeSwitchRefusal },
                new(
                    trayStartup,
                    sessionAgentStartup,
                    startMenuShortcutPresent,
                    UninstallShortcutExisted,
                    UninstallRegistrationExisted),
                bundleOwnership is not null,
                DynamicLightingIdentityRegistered,
                bundleOwnership is null
                    || string.Equals(
                        bundleOwnership.InstalledBuild,
                        CurrentBuildIdentity,
                        StringComparison.Ordinal))
            {
                BundleOwnership = capturedOwnership,
            });
        }

        public Task PrepareServiceForInstallAsync(CancellationToken cancellationToken)
        {
            ServiceTransition = PreparedTransition;
            PrepareNativeTransition?.Invoke();
            serviceRunning = false;
            if (Operations.Contains("payload-activate"))
            {
                CleanupTokens.Add(cancellationToken);
            }
            if (Operations.Contains("payload-activate") && RecoveryShutdownFailure is not null)
            {
                return Task.FromException(RecoveryShutdownFailure);
            }
            return PrepareService is null
                ? AddAsync("service-prepare", cancellationToken)
                : PrepareService(cancellationToken);
        }

        public Task RestoreServiceInstallStateAsync(
            SetupServiceInstallState priorState,
            CancellationToken cancellationToken)
        {
            serviceRegistered = priorState.Existed;
            serviceRunning = priorState.Existed && priorState.WasRunning;
            ServiceRestoreToken = cancellationToken;
            Task restored = AddAsync("service-restore", cancellationToken);
            return RestoreService is null ? restored : RestoreService(cancellationToken);
        }

        public Task WriteAuthorizedUserSidAsync(string sid, CancellationToken cancellationToken)
        {
            Operations.Add($"sid:{sid}");
            if (FailurePoint == "sid")
            {
                FailurePoint = null;
                return Task.FromException(new InvalidOperationException("sid failed"));
            }

            return Task.CompletedTask;
        }

        public Task InstallUninstallerAsync(CancellationToken cancellationToken)
        {
            Operations.Add("uninstaller-install");
            return UninstallerFailure is null
                ? Task.CompletedTask
                : Task.FromException(UninstallerFailure);
        }

        public Task InstallServiceAsync(CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (PayloadOverride is SetupNativePackageTransaction native) { native.MarkNativeStartupPossible(); }
            serviceRegistered = true;
            serviceRunning = true;
            return AddAsync("service-install", cancellationToken);
        }
        public Task VerifyServiceHealthAsync(CancellationToken cancellationToken) => AddAsync("service-health", cancellationToken);
        public Task InstallTrayStartupAsync(CancellationToken cancellationToken)
        {
            trayStartup = SetupStartupRegistration.SignInTask;
            return AddAsync("tray-startup-install", cancellationToken);
        }
        public Task RemoveTrayStartupAsync(CancellationToken cancellationToken)
        {
            trayStartup = SetupStartupRegistration.None;
            return AddAsync("tray-startup-remove", cancellationToken);
        }
        public Task InstallSessionAgentStartupAsync(CancellationToken cancellationToken)
        {
            sessionAgentStartup = SetupStartupRegistration.SignInTask;
            return AddAsync("agent-startup-install", cancellationToken);
        }
        public Task RemoveSessionAgentStartupAsync(CancellationToken cancellationToken)
        {
            sessionAgentStartup = SetupStartupRegistration.None;
            return AddAsync("agent-startup-remove", cancellationToken);
        }
        public Task RestoreTrayStartupAsync(
            SetupStartupRegistration prior,
            CancellationToken cancellationToken)
        {
            trayStartup = prior;
            return AddAsync($"tray-startup-restore:{prior}", cancellationToken);
        }
        public Task RestoreSessionAgentStartupAsync(
            SetupStartupRegistration prior,
            CancellationToken cancellationToken)
        {
            sessionAgentStartup = prior;
            return AddAsync($"agent-startup-restore:{prior}", cancellationToken);
        }
        public Task InstallStartMenuShortcutAsync(CancellationToken cancellationToken)
        {
            startMenuShortcutPresent = true;
            return AddAsync("start-menu-install", cancellationToken);
        }
        public Task RemoveStartMenuShortcutAsync(CancellationToken cancellationToken)
        {
            startMenuShortcutPresent = false;
            return AddAsync("start-menu-remove", cancellationToken);
        }
        public Task InstallUninstallShortcutAsync(CancellationToken cancellationToken) =>
            AddAsync("uninstall-shortcut-install", cancellationToken);
        public Task RemoveUninstallShortcutAsync(CancellationToken cancellationToken) =>
            AddAsync("uninstall-shortcut-remove", cancellationToken);
        public Task InstallUninstallRegistrationAsync(CancellationToken cancellationToken) =>
            AddAsync("uninstall-registration-install", cancellationToken);
        public Task RemoveUninstallRegistrationAsync(CancellationToken cancellationToken) =>
            AddAsync("uninstall-registration-remove", cancellationToken);
        public async Task InstallBundleOwnershipAsync(CancellationToken cancellationToken)
        {
            await AddAsync("bundle-ownership-install", cancellationToken);
            bundleOwnership = new BundleOwnershipIdentity(
                "WiX Burn",
                "0.1.0",
                CurrentBuildIdentity);
        }
        public async Task RestoreBundleOwnershipAsync(
            BundleOwnershipIdentity ownership,
            CancellationToken cancellationToken)
        {
            await AddAsync("bundle-ownership-restore", cancellationToken);
            bundleOwnership = ownership;
        }
        public async Task RemoveBundleOwnershipAsync(CancellationToken cancellationToken)
        {
            await AddAsync("bundle-ownership-remove", cancellationToken);
            bundleOwnership = null;
        }
        public Task RestoreDynamicLightingIdentityAsync(CancellationToken cancellationToken) =>
            AddAsync("dynamic-lighting-install", cancellationToken);
        public Task RemoveDynamicLightingIdentityAsync(CancellationToken cancellationToken) =>
            AddAsync("dynamic-lighting-remove", cancellationToken);
        public Task RemoveServiceAsync(CancellationToken cancellationToken)
        {
            if (RecoveryRemovalFailure is not null)
            {
                Operations.Add("service-remove");
                CleanupTokens.Add(cancellationToken);
                return Task.FromException(RecoveryRemovalFailure);
            }
            serviceRegistered = false;
            serviceRunning = false;
            return AddAsync("service-remove", cancellationToken);
        }
        public Task StopTrayAsync(CancellationToken cancellationToken) => AddAsync("tray-stop", cancellationToken);
        public Task StopSessionAgentAsync(CancellationToken cancellationToken) =>
            AddAsync("session-agent-stop", cancellationToken);
        public Task RemoveBinariesAsync(CancellationToken cancellationToken) => AddAsync("binaries-remove", cancellationToken);
        public Task RemoveDataAsync(CancellationToken cancellationToken) => AddAsync("data-remove", cancellationToken);

        private Task AddAsync(string operation, CancellationToken token)
        {
            Operations.Add(operation);
            ObserveOperation?.Invoke(operation);
            if (Operations.Contains("payload-activate")
                && operation is "tray-startup-remove" or "agent-startup-remove" or "start-menu-remove"
                    or "uninstall-shortcut-remove" or "uninstall-registration-remove"
                    or "dynamic-lighting-remove" or "service-remove" or "tray-stop"
                    or "session-agent-stop")
            {
                CleanupTokens.Add(token);
            }

            if (FailurePoint == operation)
            {
                FailurePoint = null;
                return Task.FromException(new InvalidOperationException($"{operation} failed"));
            }

            if (FailurePoint == $"{operation}-cancel")
            {
                FailurePoint = null;
                Cancellation!.Cancel();
                return Task.FromCanceled(Cancellation.Token);
            }

            return Task.CompletedTask;
        }
    }

    internal sealed class RecordingPayloadTransaction(
        bool hadExistingInstall,
        Exception? rollbackFailure = null,
        string? commitWarning = null,
        Exception? disposeCleanupFailure = null,
        CancellationTokenSource? cancelOnCommit = null,
        string? retainedRecoveryState = null) : ISetupPayloadTransaction
    {
        public List<string> Operations { private get; set; } = [];
        public bool HadExistingInstall => hadExistingInstall;
        public string StagedPayloadDirectory => @"C:\Fake\OpenBlade.installing.00000000000000000000000000000000";
        public bool IsActivated { get; private set; }
        public SetupPayloadRecoveryDetails RecoveryDetails => new(
            @"C:\Fake\OpenBlade", StagedPayloadDirectory,
            @"C:\Fake\OpenBlade.rollback.00000000000000000000000000000000",
            @"C:\Fake\OpenBlade.failed.00000000000000000000000000000000",
            IsActivated ? retainedRecoveryState ?? "Active" : "Staged");
        public string? CommitWarning => commitWarning;
        public bool DisposeCleanupFailureObserved { get; private set; }

        public Task ActivateAsync(CancellationToken cancellationToken)
        {
            Operations.Add("payload-activate");
            IsActivated = true;
            return Task.CompletedTask;
        }

        public Task CommitAsync(CancellationToken cancellationToken)
        {
            Operations.Add("payload-commit");
            if (cancelOnCommit is not null)
            {
                cancelOnCommit.Cancel();
                return Task.FromCanceled(cancelOnCommit.Token);
            }

            IsActivated = false;
            return Task.CompletedTask;
        }

        public Task RollbackAsync(CancellationToken cancellationToken)
        {
            Operations.Add("payload-rollback");
            IsActivated = rollbackFailure is not null && retainedRecoveryState is not null;
            return rollbackFailure is null ? Task.CompletedTask : Task.FromException(rollbackFailure);
        }

        public ValueTask DisposeAsync()
        {
            if (disposeCleanupFailure is not null)
            {
                DisposeCleanupFailureObserved = true;
                System.Diagnostics.Trace.TraceWarning(
                    "Best-effort fake cleanup retained staging: {0}",
                    disposeCleanupFailure.Message);
            }

            return ValueTask.CompletedTask;
        }
    }

    private sealed class ThrowingTextWriter : TextWriter
    {
        public override System.Text.Encoding Encoding => System.Text.Encoding.UTF8;

        public override void WriteLine(string? value) =>
            throw new IOException("stderr is unavailable");
    }
}
