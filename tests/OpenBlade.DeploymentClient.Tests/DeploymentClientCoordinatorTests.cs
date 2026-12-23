using System.Diagnostics;
using System.Security.AccessControl;
using System.Security.Principal;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.DeploymentClient.Tests;

public sealed class DeploymentClientCoordinatorTests
{
    private static readonly Guid RequestId = Guid.Parse(
        "22222222-2222-2222-2222-222222222222");
    private static readonly InstalledPayloadPaths Paths = new(
        @"C:\Program Files\OpenBlade",
        @"C:\Program Files\OpenBlade\OpenBlade.SessionAgent.exe",
        @"C:\Program Files\OpenBlade\OpenBlade.Tray.exe");

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task CpuVoltage_ExactSuccessRequiresStatusAndNeverRelaunches(bool statusReady)
    {
        List<string> events = [];
        FixedBrokerChannel broker = new(new(1, RequestId, DeploymentBrokerResponseStatus.Succeeded,
            DeploymentBrokerProtocol.CpuVoltageSuccessCode), () => events.Add("broker"));
        RecordingCpuVoltageHost host = new(events) { Ready = statusReady };
        RecordingProcessLauncher processes = new(true);
        RecordingLegacyStartupCleanup cleanup = new();
        var coordinator = new DeploymentClientCoordinator(broker, new FixedIntegritySource(false),
            new FixedSessionSource(true), cleanup, new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(new(true, 1, 1), new(true, 0, 0), new(true, 0, 0), new(true, 0, 0)),
            new RecordingProcessShutdown(true, _ => events.Add("shutdown")), processes, new FixedRequestIdSource(),
            cpuVoltageHost: host);

        Assert.Equal(statusReady, await coordinator.ApplyCpuVoltageInboxAsync(CancellationToken.None));
        Assert.Equal(["prepare-host", "shutdown", "broker", "host-status"], events);
        Assert.Equal(1, broker.Calls);
        Assert.Equal(1, broker.CpuVoltageCalls);
        Assert.Empty(processes.Plans);
        Assert.Equal(0, cleanup.Calls);
    }

    [Theory]
    [InlineData("install-succeeded", (int)DeploymentBrokerResponseStatus.Succeeded, false, false)]
    [InlineData("install-rolled-back", (int)DeploymentBrokerResponseStatus.RolledBack, false, false)]
    [InlineData("cpu-voltage-host-started", (int)DeploymentBrokerResponseStatus.Indeterminate, false, false)]
    [InlineData("cpu-voltage-host-started", (int)DeploymentBrokerResponseStatus.Succeeded, true, false)]
    [InlineData("cpu-voltage-host-started", (int)DeploymentBrokerResponseStatus.Succeeded, false, true)]
    public async Task CpuVoltage_NonExactReplyNeverChecksStatusOrRestoresApps(string code, int state, bool wrongId, bool wrongProtocol)
    {
        List<string> events = [];
        FixedBrokerChannel broker = new(new(wrongProtocol ? 2 : 1, wrongId ? Guid.NewGuid() : RequestId,
            (DeploymentBrokerResponseStatus)state, code));
        RecordingCpuVoltageHost host = new(events);
        RecordingProcessLauncher processes = new(true);
        var coordinator = new DeploymentClientCoordinator(broker, new FixedIntegritySource(false),
            new FixedSessionSource(true), new RecordingLegacyStartupCleanup(), new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(new(true, 1, 1), new(true, 0, 0)), new RecordingProcessShutdown(true),
            processes, new FixedRequestIdSource(), cpuVoltageHost: host);

        Assert.False(await coordinator.ApplyCpuVoltageInboxAsync(CancellationToken.None));
        Assert.Equal(["prepare-host"], events);
        Assert.Equal(1, broker.CpuVoltageCalls);
        Assert.Empty(processes.Plans);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task CpuVoltage_UnresolvedPreviousHostPreventsAppShutdownAndBroker(bool throwing)
    {
        List<string> events = [];
        FixedBrokerChannel broker = new(BrokerProtocolTests.Success());
        RecordingProcessShutdown shutdown = new(true);
        RecordingCpuVoltageHost host = new(events) { Prepared = false, ThrowPreparing = throwing };
        var coordinator = new DeploymentClientCoordinator(broker, new FixedIntegritySource(false),
            new FixedSessionSource(true), new RecordingLegacyStartupCleanup(), new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(new InstalledProcessInventory(true, 1, 1)), shutdown, new RecordingProcessLauncher(true),
            new FixedRequestIdSource(), cpuVoltageHost: host);

        Assert.False(await coordinator.ApplyCpuVoltageInboxAsync(CancellationToken.None));
        Assert.Equal(["prepare-host"], events);
        Assert.Empty(shutdown.Shapes);
        Assert.Equal(0, broker.Calls);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task CpuVoltage_ContextLossOrCancellationDuringStatusCannotSucceed(bool cancel)
    {
        using var cancellation = new CancellationTokenSource();
        MutableClientContext context = new();
        RecordingCpuVoltageHost host = new([])
        {
            AfterStatus = () =>
            {
                if (cancel) { cancellation.Cancel(); } else { context.Active = false; }
            },
        };
        FixedBrokerChannel broker = new(new(1, RequestId, DeploymentBrokerResponseStatus.Succeeded,
            DeploymentBrokerProtocol.CpuVoltageSuccessCode));
        RecordingProcessLauncher processes = new(true);
        var coordinator = new DeploymentClientCoordinator(broker, context, context,
            new RecordingLegacyStartupCleanup(), new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(new(true, 0, 0), new(true, 0, 0), new(true, 0, 0)),
            new RecordingProcessShutdown(true), processes, new FixedRequestIdSource(), cpuVoltageHost: host);

        Assert.False(await coordinator.ApplyCpuVoltageInboxAsync(cancellation.Token));
        Assert.Equal(1, broker.CpuVoltageCalls);
        Assert.Empty(processes.Plans);
    }

    private sealed class RecordingCpuVoltageHost(List<string> events) : ICpuVoltageHostStatusVerifier
    {
        internal bool Prepared { get; init; } = true;
        internal bool Ready { get; init; } = true;
        internal bool ThrowPreparing { get; init; }
        internal Action? AfterStatus { get; init; }
        public Task<bool> PrepareAsync(CancellationToken cancellationToken)
        {
            events.Add("prepare-host");
            if (ThrowPreparing) { throw new IOException("Uncertain prior host."); }
            return Task.FromResult(Prepared);
        }
        public Task<bool> VerifyAsync(Guid deploymentRequestId, CancellationToken cancellationToken)
        {
            Assert.Equal(RequestId, deploymentRequestId);
            events.Add("host-status");
            AfterStatus?.Invoke();
            return Task.FromResult(Ready);
        }
    }

    [Fact]
    public async Task ExactSuccess_NormalIntegrityAndVerifiedPaths_LaunchesOnlyTheTray()
    {
        List<string> events = [];
        RecordingLegacyStartupCleanup cleanup = new(() => events.Add("cleanup"));
        RecordingProcessLauncher processes = new(
            sessionRemainsAlive: true,
            onLaunch: _ => events.Add("launch"));
        DeploymentClientCoordinator coordinator = CreateCoordinator(
            BrokerProtocolTests.Success(),
            elevated: false,
            Paths,
            processes,
            legacyStartup: cleanup);

        bool result = await coordinator.ApplyFixedInboxAsync(CancellationToken.None);

        Assert.True(result);
        InstalledProcessLaunchPlan tray = Assert.Single(processes.Plans);
        Assert.Equal(Paths.TrayExecutable, tray.FileName);
        Assert.Equal(Paths.InstallDirectory, tray.WorkingDirectory);
        Assert.False(tray.CreateNoWindow);
        Assert.Equal(ProcessWindowStyle.Normal, tray.WindowStyle);
        Assert.Equal(0, processes.SessionAliveChecks);
        Assert.Equal(1, processes.TrayAliveChecks);
        Assert.Equal(1, cleanup.Calls);
        Assert.Equal(["cleanup", "launch"], events);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task DesktopContext_RejectedOrChangedBeforeShutdown_NeverStopsOrCallsBroker(bool rejectPreparation)
    {
        FixedBrokerChannel broker = new(BrokerProtocolTests.Success());
        RecordingProcessShutdown shutdown = new(succeeds: true);
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true)
        {
            RejectPreparation = rejectPreparation,
            RejectValidation = !rejectPreparation,
        };
        List<string> diagnostics = [];
        DeploymentClientCoordinator coordinator = new(broker, new FixedIntegritySource(false),
            new FixedSessionSource(true), new RecordingLegacyStartupCleanup(), new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(new InstalledProcessInventory(true, 1, 1)), shutdown, processes, new FixedRequestIdSource(), diagnostics.Add);

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Empty(shutdown.Shapes);
        Assert.Equal(0, broker.Calls);
        Assert.Empty(processes.Plans);
        Assert.Equal([rejectPreparation ? "desktop-launch-context-rejected" : "desktop-launch-context-changed"], diagnostics);
    }

    [Fact]
    public async Task DesktopContext_ChangesAfterShutdown_NeverCallsBrokerAndDisposesContext()
    {
        FixedBrokerChannel broker = new(BrokerProtocolTests.Success());
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        RecordingProcessShutdown shutdown = new(true, _ => processes.RejectValidation = true);
        DeploymentClientCoordinator coordinator = new(broker, new FixedIntegritySource(false),
            new FixedSessionSource(true), new RecordingLegacyStartupCleanup(), new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(new(true, 1, 1), new(true, 0, 0)), shutdown, processes, new FixedRequestIdSource());

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Single(shutdown.Shapes);
        Assert.Equal(0, broker.Calls);
        Assert.Empty(processes.Plans);
        Assert.True(processes.ContextDisposed);
    }

    [Theory]
    [InlineData(0, 0, (int)InstalledProcessShape.None)]
    [InlineData(1, 0, (int)InstalledProcessShape.SessionAgentOnly)]
    [InlineData(1, 1, (int)InstalledProcessShape.SessionAgentAndTray)]
    public async Task AllowedInitialProcessShapes_ShutdownBeforeBrokerAndInstallSucceeds(
        int sessionAgents,
        int trays,
        int expectedShape)
    {
        List<string> events = [];
        FixedBrokerChannel broker = new(
            BrokerProtocolTests.Success(),
            () => events.Add("broker"));
        RecordingProcessShutdown shutdown = new(
            succeeds: true,
            onShutdown: _ => events.Add("shutdown"));
        RecordingProcessLauncher processes = new(
            sessionRemainsAlive: true,
            onLaunch: plan => events.Add(
                string.Equals(
                    plan.FileName,
                    Paths.SessionAgentExecutable,
                    StringComparison.OrdinalIgnoreCase)
                    ? "agent"
                    : "tray"));
        SequenceProcessInventory inventory = new(
            new InstalledProcessInventory(true, sessionAgents, trays),
            new InstalledProcessInventory(true, 0, 0),
            new InstalledProcessInventory(true, 0, 0),
            new InstalledProcessInventory(true, 0, 1),
            new InstalledProcessInventory(true, 1, 1));
        SettlingClock clock = new();
        DeploymentClientCoordinator coordinator = new(
            broker,
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: true),
            new RecordingLegacyStartupCleanup(() => events.Add("cleanup")),
            new FixedInstalledPayloadVerifier(Paths),
            inventory,
            shutdown,
            processes,
            new FixedRequestIdSource(),
            timeProvider: clock,
            delay: clock.DelayAsync);

        Assert.True(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(1, broker.Calls);
        // Three checks, one without the Agent, then one second of the exact family.
        Assert.Equal(15, inventory.Calls);
        Assert.Equal(
            sessionAgents == 0
                ? []
                : [(InstalledProcessShape)expectedShape],
            shutdown.Shapes);
        Assert.Equal(
            sessionAgents == 0
                ? ["broker", "cleanup", "tray"]
                : ["shutdown", "broker", "cleanup", "tray"],
            events);
    }

    [Fact]
    public async Task ShutdownFailure_EmitsStableDiagnosticAndNeverCallsBroker()
    {
        FixedBrokerChannel broker = new(BrokerProtocolTests.Success());
        RecordingProcessShutdown shutdown = new(succeeds: false);
        List<string> diagnostics = [];
        DeploymentClientCoordinator coordinator = new(
            broker,
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: true),
            new RecordingLegacyStartupCleanup(),
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(
                new InstalledProcessInventory(true, 1, 1)),
            shutdown,
            new RecordingProcessLauncher(sessionRemainsAlive: true),
            new FixedRequestIdSource(),
            diagnostics.Add);

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(0, broker.Calls);
        Assert.Equal([InstalledProcessShape.SessionAgentAndTray], shutdown.Shapes);
        Assert.Equal(["installed-process-shutdown-failed"], diagnostics);
    }

    [Fact]
    public async Task ShutdownException_EmitsStableDiagnosticAndNeverCallsBroker()
    {
        FixedBrokerChannel broker = new(BrokerProtocolTests.Success());
        List<string> diagnostics = [];
        DeploymentClientCoordinator coordinator = new(
            broker,
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: true),
            new RecordingLegacyStartupCleanup(),
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(
                new InstalledProcessInventory(true, 1, 0)),
            new ThrowingProcessShutdown(new UnauthorizedAccessException()),
            new RecordingProcessLauncher(sessionRemainsAlive: true),
            new FixedRequestIdSource(),
            diagnostics.Add);

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(0, broker.Calls);
        Assert.Equal(["installed-process-shutdown-failed"], diagnostics);
    }

    [Fact]
    public async Task PresentProcessWithUnverifiedPayload_NeverShutsDownOrCallsBroker()
    {
        FixedBrokerChannel broker = new(BrokerProtocolTests.Success());
        RecordingProcessShutdown shutdown = new(succeeds: true);
        DeploymentClientCoordinator coordinator = new(
            broker,
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: true),
            new RecordingLegacyStartupCleanup(),
            new FixedInstalledPayloadVerifier(paths: null),
            new SequenceProcessInventory(
                new InstalledProcessInventory(true, 1, 0)),
            shutdown,
            new RecordingProcessLauncher(sessionRemainsAlive: true),
            new FixedRequestIdSource());

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Empty(shutdown.Shapes);
        Assert.Equal(0, broker.Calls);
    }

    [Fact]
    public async Task NonemptyInventoryAfterShutdown_NeverCallsBroker()
    {
        FixedBrokerChannel broker = new(BrokerProtocolTests.Success());
        DeploymentClientCoordinator coordinator = new(
            broker,
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: true),
            new RecordingLegacyStartupCleanup(),
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(
                new InstalledProcessInventory(true, 1, 0),
                new InstalledProcessInventory(true, 1, 0)),
            new RecordingProcessShutdown(succeeds: true),
            new RecordingProcessLauncher(sessionRemainsAlive: true),
            new FixedRequestIdSource());

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(0, broker.Calls);
    }

    [Fact]
    public async Task ContextDriftBeforeBroker_NeverCallsBroker()
    {
        FixedBrokerChannel broker = new(BrokerProtocolTests.Success());
        SequenceIntegritySource integrity = new(false, true);
        DeploymentClientCoordinator coordinator = new(
            broker,
            integrity,
            new FixedSessionSource(active: true),
            new RecordingLegacyStartupCleanup(),
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(
                new InstalledProcessInventory(true, 0, 0)),
            new RecordingProcessShutdown(succeeds: true),
            new RecordingProcessLauncher(sessionRemainsAlive: true),
            new FixedRequestIdSource());

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(0, broker.Calls);
        Assert.Equal(2, integrity.Calls);
    }

    [Theory]
    [InlineData((int)DeploymentBrokerResponseStatus.Rejected, "rejected")]
    [InlineData((int)DeploymentBrokerResponseStatus.RolledBack, "rollback-complete")]
    [InlineData((int)DeploymentBrokerResponseStatus.Indeterminate, "installer-indeterminate")]
    [InlineData((int)DeploymentBrokerResponseStatus.Succeeded, "wrong-success-code")]
    public async Task AnyNonExactBrokerSuccess_LaunchesNothing(
        int status,
        string code)
    {
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        RecordingLegacyStartupCleanup cleanup = new();
        List<string> diagnostics = [];
        DeploymentBrokerResponse response = BrokerProtocolTests.Success() with
        {
            Status = (DeploymentBrokerResponseStatus)status,
            Code = code,
        };
        DeploymentClientCoordinator coordinator = CreateCoordinator(
            response,
            elevated: false,
            Paths,
            processes,
            diagnostics.Add,
            cleanup);

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Empty(processes.Plans);
        Assert.Equal(
            [$"broker-response:{(DeploymentBrokerResponseStatus)status}:{code}"],
            diagnostics);
        Assert.Equal(0, cleanup.Calls);
    }

    [Fact]
    public async Task ElevatedCallerOrUnverifiedInstalledPaths_LaunchNothing()
    {
        RecordingProcessLauncher elevatedProcesses = new(sessionRemainsAlive: true);
        FixedBrokerChannel elevatedBroker = new(BrokerProtocolTests.Success());
        FixedIntegritySource elevatedIntegrity = new(elevated: true);
        RecordingLegacyStartupCleanup elevatedCleanup = new();
        DeploymentClientCoordinator elevated = new(
            elevatedBroker,
            elevatedIntegrity,
            new FixedSessionSource(active: true),
            elevatedCleanup,
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(),
            new RecordingProcessShutdown(succeeds: true),
            elevatedProcesses,
            new FixedRequestIdSource());
        Assert.False(await elevated.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(0, elevatedBroker.Calls);
        Assert.Equal(1, elevatedIntegrity.Calls);
        Assert.Equal(0, elevatedCleanup.Calls);
        Assert.Empty(elevatedProcesses.Plans);

        RecordingProcessLauncher missingProcesses = new(sessionRemainsAlive: true);
        DeploymentClientCoordinator missing = CreateCoordinator(
            BrokerProtocolTests.Success(),
            elevated: false,
            paths: null,
            missingProcesses);
        Assert.False(await missing.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Empty(missingProcesses.Plans);
    }

    [Fact]
    public async Task RestoredSessionAgentThatDoesNotRemainAlive_Fails()
    {
        var context = FinalInventoryContext.ForAgentRestore(new InstalledProcessInventory(true, 1, 0));
        context.Processes.SessionRemainsAlive = false;

        Assert.False(await context.RunAsync());
        Assert.Equal(Paths.SessionAgentExecutable, Assert.Single(context.Processes.Plans).FileName);
        Assert.Equal(1, context.Processes.SessionAliveChecks);
        Assert.Equal("session-agent-relaunch-failed", context.Diagnostics[^1]);
    }

    [Fact]
    public async Task MismatchedResponseRequestId_LaunchesNothing()
    {
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        DeploymentClientCoordinator coordinator = CreateCoordinator(
            BrokerProtocolTests.Success() with { RequestId = Guid.NewGuid() },
            elevated: false,
            Paths,
            processes);

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Empty(processes.Plans);
    }

    [Theory]
    [InlineData(0, 0, 0)]
    [InlineData(1, 0, 1)]
    [InlineData(1, 1, 1)]
    public async Task ExactRollback_RestoresOnlyOriginalShapeWithoutCleanup(
        int sessionAgents,
        int trays,
        int expectedLaunches)
    {
        SettlingClock clock = new();
        DeploymentBrokerResponse rollback = BrokerProtocolTests.Success() with
        {
            Status = DeploymentBrokerResponseStatus.RolledBack,
            Code = "install-rolled-back",
        };
        List<InstalledProcessInventory> states =
        [
            new InstalledProcessInventory(true, sessionAgents, trays),
            new InstalledProcessInventory(true, 0, 0),
            new InstalledProcessInventory(true, 0, 0),
        ];
        if (expectedLaunches == 1)
        {
            states.Add(new InstalledProcessInventory(true, sessionAgents, trays));
        }

        RecordingLegacyStartupCleanup cleanup = new();
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        List<string> diagnostics = [];
        DeploymentClientCoordinator coordinator = new(
            new FixedBrokerChannel(rollback),
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: true),
            cleanup,
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(states.ToArray()),
            new RecordingProcessShutdown(succeeds: true),
            processes,
            new FixedRequestIdSource(),
            diagnostics.Add,
            clock,
            clock.DelayAsync);

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(expectedLaunches, processes.Plans.Count);
        Assert.All(processes.Plans, plan => Assert.Equal(
            trays == 0 ? Paths.SessionAgentExecutable : Paths.TrayExecutable, plan.FileName));
        Assert.Equal(0, cleanup.Calls);
        Assert.Equal(["broker-response:RolledBack:install-rolled-back"], diagnostics);
    }

    [Theory]
    [InlineData((int)DeploymentBrokerResponseStatus.Rejected, "deployment-in-progress")]
    [InlineData((int)DeploymentBrokerResponseStatus.Indeterminate, "installer-indeterminate")]
    public async Task RejectedOrIndeterminateAfterShutdown_DoesNotRestore(
        int status,
        string code)
    {
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        DeploymentClientCoordinator coordinator = new(
            new FixedBrokerChannel(BrokerProtocolTests.Success() with
            {
                Status = (DeploymentBrokerResponseStatus)status,
                Code = code,
            }),
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: true),
            new RecordingLegacyStartupCleanup(),
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(
                new InstalledProcessInventory(true, 1, 1),
                new InstalledProcessInventory(true, 0, 0)),
            new RecordingProcessShutdown(succeeds: true),
            processes,
            new FixedRequestIdSource());

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Empty(processes.Plans);
    }

    [Fact]
    public async Task MismatchedRollbackAfterShutdown_DoesNotRestore()
    {
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        DeploymentClientCoordinator coordinator = new(
            new FixedBrokerChannel(BrokerProtocolTests.Success() with
            {
                RequestId = Guid.NewGuid(),
                Status = DeploymentBrokerResponseStatus.RolledBack,
                Code = "install-rolled-back",
            }),
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: true),
            new RecordingLegacyStartupCleanup(),
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(
                new InstalledProcessInventory(true, 1, 1),
                new InstalledProcessInventory(true, 0, 0)),
            new RecordingProcessShutdown(succeeds: true),
            processes,
            new FixedRequestIdSource());

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Empty(processes.Plans);
    }

    [Fact]
    public async Task ContextDriftAfterExactRollback_DoesNotRestore()
    {
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        SequenceIntegritySource integrity = new(false, false, true);
        DeploymentClientCoordinator coordinator = new(
            new FixedBrokerChannel(BrokerProtocolTests.Success() with
            {
                Status = DeploymentBrokerResponseStatus.RolledBack,
                Code = "install-rolled-back",
            }),
            integrity,
            new FixedSessionSource(active: true),
            new RecordingLegacyStartupCleanup(),
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(
                new InstalledProcessInventory(true, 1, 1),
                new InstalledProcessInventory(true, 0, 0)),
            new RecordingProcessShutdown(succeeds: true),
            processes,
            new FixedRequestIdSource());

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(3, integrity.Calls);
        Assert.Empty(processes.Plans);
    }

    [Fact]
    public async Task IntegrityDriftAfterBrokerSuccess_BlocksAllRelaunches()
    {
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        SequenceIntegritySource integrity = new(false, false, true);
        RecordingLegacyStartupCleanup cleanup = new();
        DeploymentClientCoordinator coordinator = new(
            new FixedBrokerChannel(BrokerProtocolTests.Success()),
            integrity,
            new FixedSessionSource(active: true),
            cleanup,
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(),
            new RecordingProcessShutdown(succeeds: true),
            processes,
            new FixedRequestIdSource());

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(3, integrity.Calls);
        Assert.Equal(0, cleanup.Calls);
        Assert.Empty(processes.Plans);
    }

    [Fact]
    public async Task ActiveConsoleSessionDriftAfterBrokerSuccess_BlocksAllRelaunches()
    {
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        SequenceSessionSource session = new(true, true, false);
        RecordingLegacyStartupCleanup cleanup = new();
        DeploymentClientCoordinator coordinator = new(
            new FixedBrokerChannel(BrokerProtocolTests.Success()),
            new FixedIntegritySource(elevated: false),
            session,
            cleanup,
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(),
            new RecordingProcessShutdown(succeeds: true),
            processes,
            new FixedRequestIdSource());

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(3, session.Calls);
        Assert.Equal(0, cleanup.Calls);
        Assert.Empty(processes.Plans);
    }

    [Fact]
    public async Task InitialInactiveConsoleSession_DoesNotCallBrokerOrCleanup()
    {
        FixedBrokerChannel broker = new(BrokerProtocolTests.Success());
        RecordingLegacyStartupCleanup cleanup = new();
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        DeploymentClientCoordinator coordinator = new(
            broker,
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: false),
            cleanup,
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(),
            new RecordingProcessShutdown(succeeds: true),
            processes,
            new FixedRequestIdSource());

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(0, broker.Calls);
        Assert.Equal(0, cleanup.Calls);
        Assert.Empty(processes.Plans);
    }

    [Fact]
    public async Task LegacyStartupCleanupFailure_EmitsStableDiagnosticAndLaunchesNothing()
    {
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        List<string> diagnostics = [];
        DeploymentClientCoordinator coordinator = new(
            new FixedBrokerChannel(BrokerProtocolTests.Success()),
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: true),
            new FailingLegacyStartupCleanup(),
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(),
            new RecordingProcessShutdown(succeeds: true),
            processes,
            new FixedRequestIdSource(),
            diagnostics.Add);

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(["legacy-startup-cleanup-failed"], diagnostics);
        Assert.Empty(processes.Plans);
    }

    [Fact]
    public void ConcreteLaunchPolicy_AllowsOnlyTwoFixedInstalledPlans()
    {
        Assert.True(InstalledProcessLaunchPolicy.IsAllowed(
            InstalledProcessLaunchPlan.SessionAgent(Paths),
            Paths));
        Assert.True(InstalledProcessLaunchPolicy.IsAllowed(
            InstalledProcessLaunchPlan.Tray(Paths),
            Paths));
        Assert.False(InstalledProcessLaunchPolicy.IsAllowed(
            InstalledProcessLaunchPlan.Tray(Paths) with
            {
                FileName = @"C:\Users\Public\OpenBlade.Tray.exe",
            },
            Paths));
        Assert.False(InstalledProcessLaunchPolicy.IsAllowed(
            InstalledProcessLaunchPlan.SessionAgent(Paths) with
            {
                WorkingDirectory = @"C:\Users\Public",
            },
            Paths));
        Assert.False(InstalledProcessLaunchPolicy.IsAllowed(
            InstalledProcessLaunchPlan.SessionAgent(Paths) with
            {
                WindowStyle = ProcessWindowStyle.Normal,
            },
            Paths));
    }

    [Fact]
    public void InstalledPayloadPolicy_RejectsAnyCallerWritableOrReparsePath()
    {
        InstalledPayloadSecurityEvidence secure = new(
            InstallDirectoryExists: true,
            SessionAgentExists: true,
            TrayExists: true,
            InstallDirectoryIsReparsePoint: false,
            SessionAgentIsReparsePoint: false,
            TrayIsReparsePoint: false,
            InstallDirectoryCallerWritable: false,
            SessionAgentCallerWritable: false,
            TrayCallerWritable: false);

        Assert.True(InstalledPayloadVerificationPolicy.IsTrusted(Paths, Paths, secure));
        Assert.False(InstalledPayloadVerificationPolicy.IsTrusted(
            Paths,
            Paths,
            secure with { InstallDirectoryCallerWritable = true }));
        Assert.False(InstalledPayloadVerificationPolicy.IsTrusted(
            Paths,
            Paths,
            secure with { SessionAgentCallerWritable = true }));
        Assert.False(InstalledPayloadVerificationPolicy.IsTrusted(
            Paths,
            Paths,
            secure with { TrayCallerWritable = true }));
        Assert.False(InstalledPayloadVerificationPolicy.IsTrusted(
            Paths,
            Paths,
            secure with { SessionAgentIsReparsePoint = true }));
        Assert.False(InstalledPayloadVerificationPolicy.IsTrusted(
            Paths with { TrayExecutable = @"C:\Users\Public\OpenBlade.Tray.exe" },
            Paths,
            secure));
    }

    [Fact]
    public void EffectiveCallerIdentities_QueryFilteredTokenWithoutAccessDenied()
    {
        using WindowsIdentity identity = WindowsIdentity.GetCurrent();
        SecurityIdentifier user = Assert.IsType<SecurityIdentifier>(identity.User);

        HashSet<SecurityIdentifier> effective =
            WindowsInstalledPayloadVerifier.GetEffectiveCallerIdentities();

        Assert.Contains(user, effective);
    }

    [Fact]
    public void InstalledPayloadAcl_ReadExecuteIsNotTreatedAsWriteAccess()
    {
        FileSystemRights readOnly = FileSystemRights.ReadAndExecute
            | FileSystemRights.Synchronize;

        Assert.False(WindowsInstalledPayloadVerifier.HasDangerousWriteAccess(
            readOnly,
            denied: 0));
        Assert.True(WindowsInstalledPayloadVerifier.HasDangerousWriteAccess(
            FileSystemRights.WriteData,
            denied: 0));
        Assert.True(WindowsInstalledPayloadVerifier.HasDangerousWriteAccess(
            FileSystemRights.Delete,
            denied: 0));
        Assert.False(WindowsInstalledPayloadVerifier.HasDangerousWriteAccess(
            FileSystemRights.WriteData,
            FileSystemRights.WriteData));
    }

    [Fact]
    public void ExactInstalledProcessInAnotherSession_IsAmbiguous()
    {
        Assert.False(WindowsInstalledProcessInventory.ShouldInspectIntegrity(
            Paths.TrayExecutable,
            Paths.TrayExecutable,
            currentSession: 1,
            processSession: 2,
            out bool ambiguous));
        Assert.True(ambiguous);

        Assert.False(WindowsInstalledProcessInventory.ShouldInspectIntegrity(
            Paths.TrayExecutable,
            @"C:\Users\Public\OpenBlade.Tray.exe",
            currentSession: 1,
            processSession: 2,
            out bool unrelatedAmbiguous));
        Assert.False(unrelatedAmbiguous);
    }

    [Theory]
    [InlineData(false, 0, 0)]
    [InlineData(true, 0, 1)]
    [InlineData(true, 2, 0)]
    [InlineData(true, 1, 2)]
    [InlineData(true, 2, 1)]
    public async Task ForbiddenInitialInventory_NeverCallsBrokerOrShutdown(
        bool unambiguous,
        int sessionAgents,
        int trays)
    {
        FixedBrokerChannel broker = new(BrokerProtocolTests.Success());
        RecordingProcessShutdown shutdown = new(succeeds: true);
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        DeploymentClientCoordinator coordinator = new(
            broker,
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: true),
            new RecordingLegacyStartupCleanup(),
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(
                new InstalledProcessInventory(unambiguous, sessionAgents, trays)),
            shutdown,
            processes,
            new FixedRequestIdSource());

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Equal(0, broker.Calls);
        Assert.Empty(shutdown.Shapes);
        Assert.Empty(processes.Plans);
    }

    [Fact]
    public async Task ConcreteShutdown_OpensAllFixedHandlesBeforeTrayThenAgentSignals()
    {
        InstalledPayloadPaths expected = Assert.IsType<InstalledPayloadPaths>(
            InstalledPayloadPathPolicy.GetExpectedPaths());
        List<string> events = [];
        RecordingShutdownEventSource eventSource = new(events);
        WindowsInstalledProcessShutdown shutdown = new(
            eventSource,
            new SequenceProcessInventory(
                new InstalledProcessInventory(true, 0, 0)));

        Assert.True(await shutdown.ShutdownAsync(
            expected,
            InstalledProcessShape.SessionAgentAndTray,
            CancellationToken.None));

        string trayEndpoint = TrayShutdownEndpoint.ForExecutablePath(expected.TrayExecutable);
        string agentEndpoint = SessionAgentShutdownEndpoint.ForExecutablePath(
            expected.SessionAgentExecutable);
        Assert.Equal(
            [
                $"open:{trayEndpoint}",
                $"open:{agentEndpoint}",
                $"signal:{trayEndpoint}",
                $"signal:{agentEndpoint}",
                $"dispose:{trayEndpoint}",
                $"dispose:{agentEndpoint}",
            ],
            events);
    }

    [Fact]
    public async Task ConcreteShutdown_MissingSecondHandleSignalsNeitherProcess()
    {
        InstalledPayloadPaths expected = Assert.IsType<InstalledPayloadPaths>(
            InstalledPayloadPathPolicy.GetExpectedPaths());
        string agentEndpoint = SessionAgentShutdownEndpoint.ForExecutablePath(
            expected.SessionAgentExecutable);
        List<string> events = [];
        WindowsInstalledProcessShutdown shutdown = new(
            new RecordingShutdownEventSource(events, missingEndpoint: agentEndpoint),
            new SequenceProcessInventory());

        Assert.False(await shutdown.ShutdownAsync(
            expected,
            InstalledProcessShape.SessionAgentAndTray,
            CancellationToken.None));
        Assert.DoesNotContain(events, item => item.StartsWith("signal:", StringComparison.Ordinal));
    }

    [Fact]
    public void ShutdownEndpointPolicy_UsesOnlySharedFixedInstalledEndpoints()
    {
        InstalledPayloadPaths expected = Assert.IsType<InstalledPayloadPaths>(
            InstalledPayloadPathPolicy.GetExpectedPaths());
        InstalledShutdownEndpoints both = Assert.IsType<InstalledShutdownEndpoints>(
            InstalledShutdownEndpointPolicy.Create(
                expected,
                InstalledProcessShape.SessionAgentAndTray));

        Assert.Equal(
            SessionAgentShutdownEndpoint.ForExecutablePath(expected.SessionAgentExecutable),
            both.SessionAgent);
        Assert.Equal(
            TrayShutdownEndpoint.ForExecutablePath(expected.TrayExecutable),
            both.Tray);
        Assert.Null(InstalledShutdownEndpointPolicy.Create(
            expected with
            {
                TrayExecutable = @"C:\Users\Public\OpenBlade.Tray.exe",
            },
            InstalledProcessShape.SessionAgentAndTray));
    }

    [Fact]
    public async Task BrokerChannelExceptionAfterShutdown_DoesNotRestoreOrCleanup()
    {
        RecordingProcessLauncher processes = new(sessionRemainsAlive: true);
        RecordingLegacyStartupCleanup cleanup = new();
        List<string> diagnostics = [];
        DeploymentClientCoordinator coordinator = new(
            new ThrowingBrokerChannel(new TimeoutException("Synthetic broker timeout.")),
            new FixedIntegritySource(elevated: false),
            new FixedSessionSource(active: true),
            cleanup,
            new FixedInstalledPayloadVerifier(Paths),
            new SequenceProcessInventory(
                new InstalledProcessInventory(true, 1, 1),
                new InstalledProcessInventory(true, 0, 0)),
            new RecordingProcessShutdown(succeeds: true),
            processes,
            new FixedRequestIdSource(),
            diagnostics.Add);

        Assert.False(await coordinator.ApplyFixedInboxAsync(CancellationToken.None));
        Assert.Empty(processes.Plans);
        Assert.Equal(0, cleanup.Calls);
        Assert.Equal(["client-exception:TimeoutException"], diagnostics);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task FinalInventory_TransientDuplicateOrAmbiguitySettlesWithoutReplay(bool unambiguous)
    {
        var context = new FinalInventoryContext(
            new(unambiguous, unambiguous ? 2 : 1, 1), new(true, 1, 1));

        Assert.True(await context.RunAsync());
        Assert.Equal(15, context.Inventory.Calls);
        Assert.Equal(TimeSpan.FromMilliseconds(1100), context.Clock.Elapsed);
        Assert.Empty(context.Diagnostics);
        context.AssertNoReplay();
    }

    [Fact]
    public async Task FinalInventory_AnAmbiguousObservationRestartsTheExactWindow()
    {
        var context = new FinalInventoryContext(
            new(true, 1, 1), new(false, 1, 1), new(true, 1, 1));

        Assert.True(await context.RunAsync());
        Assert.Equal(16, context.Inventory.Calls);
        Assert.Equal(TimeSpan.FromMilliseconds(1200), context.Clock.Elapsed);
        Assert.Empty(context.Diagnostics);
        context.AssertNoReplay();
    }

    [Theory]
    [InlineData(true, 2, 1)]
    [InlineData(true, 1, 2)]
    [InlineData(true, 0, 1)]
    [InlineData(true, 1, 0)]
    [InlineData(false, 1, 1)]
    public async Task FinalInventory_PersistentMismatchOrAmbiguityFailsAtDeadline(
        bool unambiguous, int agents, int trays)
    {
        var context = new FinalInventoryContext(new InstalledProcessInventory(unambiguous, agents, trays));

        Assert.False(await context.RunAsync());
        Assert.Equal(TimeSpan.FromSeconds(20), context.Clock.Elapsed);
        Assert.Equal(203, context.Inventory.Calls);
        Assert.Equal(["final-inventory-timeout"], context.Diagnostics);
        context.AssertNoReplay();
    }

    [Fact]
    public async Task FinalInventory_AlternatingHealthyAndAmbiguousObservationsDoNotExtendDeadline()
    {
        InstalledProcessInventory[] observations = Enumerable.Range(0, 200)
            .Select(index => new InstalledProcessInventory(index % 2 == 0, 1, 1))
            .Append(new InstalledProcessInventory(true, 1, 1)).ToArray();
        var context = new FinalInventoryContext(observations);

        Assert.False(await context.RunAsync());
        Assert.Equal(TimeSpan.FromSeconds(20), context.Clock.Elapsed);
        Assert.Equal(203, context.Inventory.Calls);
        Assert.Equal(["final-inventory-timeout"], context.Diagnostics);
        context.AssertNoReplay();
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task FinalInventory_OriginalChildExitCannotBeSatisfiedByAReplacement(bool duringObservation)
    {
        var context = new FinalInventoryContext(new InstalledProcessInventory(true, 1, 1));
        void ExitOriginalChild() => context.Processes.StartedProcesses[0].HasExited = true;
        if (duringObservation)
        {
            context.Inventory.BeforeInspect = call =>
            {
                if (call == 5)
                {
                    ExitOriginalChild();
                }
            };
        }
        else
        {
            context.Clock.AfterDelay = ExitOriginalChild;
        }

        Assert.False(await context.RunAsync());
        Assert.Equal(duringObservation ? 5 : 4, context.Inventory.Calls);
        Assert.Equal(["tray-relaunch-failed"], context.Diagnostics);
        context.AssertNoReplay();
    }

    [Theory]
    [InlineData(true, true)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    [InlineData(false, false)]
    public async Task FinalInventory_ContextLossBeforeOrDuringAcceptanceFailsClosed(
        bool elevation, bool duringObservation)
    {
        var context = new FinalInventoryContext(new InstalledProcessInventory(true, 1, 1));
        void ChangeContext()
        {
            context.Caller.Elevated = elevation;
            context.Caller.Active = elevation;
        }
        if (duringObservation)
        {
            context.Inventory.BeforeInspect = call =>
            {
                if (call == 5)
                {
                    ChangeContext();
                }
            };
        }
        else
        {
            context.Clock.AfterDelay = ChangeContext;
        }

        Assert.False(await context.RunAsync());
        Assert.Equal(duringObservation ? 5 : 4, context.Inventory.Calls);
        Assert.Equal(["client-context-changed"], context.Diagnostics);
        context.AssertNoReplay();
    }

    [Fact]
    public async Task FinalInventory_CancellationDuringSettlingDoesNotReplay()
    {
        using var cancellation = new CancellationTokenSource();
        var context = new FinalInventoryContext(new InstalledProcessInventory(true, 1, 1));
        context.Clock.AfterDelay = cancellation.Cancel;

        Assert.False(await context.RunAsync(cancellation.Token));
        Assert.Equal(4, context.Inventory.Calls);
        Assert.Equal(["client-operation-canceled"], context.Diagnostics);
        context.AssertNoReplay();
    }

    [Fact]
    public async Task FinalInventory_DeadlineReachedDuringHealthyReadCannotSucceed()
    {
        var context = new FinalInventoryContext(new InstalledProcessInventory(true, 1, 1));
        context.Inventory.BeforeInspect = call =>
        {
            if (call == 5)
            {
                context.Clock.Advance(TimeSpan.FromSeconds(20));
            }
        };

        Assert.False(await context.RunAsync());
        Assert.Equal(["final-inventory-timeout"], context.Diagnostics);
        context.AssertNoReplay();
    }

    [Fact]
    public async Task FinalInventory_CancellationDuringHealthyReadCannotSucceed()
    {
        using var cancellation = new CancellationTokenSource();
        var context = new FinalInventoryContext(new InstalledProcessInventory(true, 1, 1));
        context.Inventory.BeforeInspect = call =>
        {
            if (call == 5)
            {
                cancellation.Cancel();
            }
        };

        Assert.False(await context.RunAsync(cancellation.Token));
        Assert.Equal(["client-operation-canceled"], context.Diagnostics);
        context.AssertNoReplay();
    }

    [Fact]
    public async Task AgentInventory_TransientStartupCensusSettles()
    {
        var context = FinalInventoryContext.ForAgentRestore(new(false, 1, 0), new(true, 1, 0, 2));

        Assert.False(await context.RunAsync());
        Assert.Equal(TimeSpan.FromMilliseconds(100), context.Clock.Elapsed);
        Assert.Equal(["broker-response:RolledBack:install-rolled-back"], context.Diagnostics);
        context.AssertRestoredOnce();
    }

    [Theory]
    [InlineData(false, 1, 0)]
    [InlineData(true, 2, 0)]
    [InlineData(true, 1, 1)]
    [InlineData(true, 0, 0)]
    public async Task AgentInventory_PersistentMismatchTimesOutWithoutReplay(bool complete, int agents, int trays)
    {
        var context = FinalInventoryContext.ForAgentRestore(new InstalledProcessInventory(complete, agents, trays));

        Assert.False(await context.RunAsync());
        Assert.Equal(TimeSpan.FromSeconds(10), context.Clock.Elapsed);
        Assert.Equal("session-agent-inventory-timeout", context.Diagnostics[^1]);
        context.AssertRestoredOnce();
    }

    [Fact]
    public async Task AgentInventory_ExitedOriginalCannotBeReplacedDuringSettling()
    {
        var context = FinalInventoryContext.ForAgentRestore(new(false, 1, 0), new(true, 1, 0));
        context.Clock.AfterDelay = () => context.Processes.StartedProcesses[0].HasExited = true;

        Assert.False(await context.RunAsync());
        Assert.Equal("session-agent-relaunch-failed", context.Diagnostics[^1]);
        context.AssertRestoredOnce();
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task AgentInventory_CancellationOrContextLossDuringHealthyReadFails(bool canceled)
    {
        using var cancellation = new CancellationTokenSource();
        var context = FinalInventoryContext.ForAgentRestore(new InstalledProcessInventory(true, 1, 0));
        context.Inventory.BeforeInspect = _ =>
        {
            if (context.Processes.Plans.Count == 1)
            {
                if (canceled) { cancellation.Cancel(); }
                else { context.Caller.Active = false; }
            }
        };

        Assert.False(await context.RunAsync(cancellation.Token));
        Assert.Equal(canceled ? "client-operation-canceled" : "client-context-changed", context.Diagnostics[^1]);
        context.AssertRestoredOnce();
    }

    [Fact]
    public async Task AgentInventory_DeadlineReachedDuringHealthyReadFails()
    {
        var context = FinalInventoryContext.ForAgentRestore(new InstalledProcessInventory(true, 1, 0));
        context.Inventory.BeforeInspect = _ =>
        {
            if (context.Processes.Plans.Count == 1) { context.Clock.Advance(TimeSpan.FromSeconds(10)); }
        };

        Assert.False(await context.RunAsync());
        Assert.Equal("session-agent-inventory-timeout", context.Diagnostics[^1]);
        context.AssertRestoredOnce();
    }

    [Fact]
    public async Task NativeSelection_LaunchesTheTrayAndExpectsTheSelectedAgent()
    {
        var context = new FinalInventoryContext(new InstalledProcessInventory(true, 1, 1))
        {
            Selection = new(null, NativeAgent),
        };

        Assert.True(await context.RunAsync());
        context.AssertNoReplay();
        // Nothing was native before the install; the Tray's choice is read again after it.
        Assert.Equal([null, null, NativeAgent, NativeAgent],
            context.Inventory.Seen.Take(4).Select(paths => paths.NativeSessionAgentExecutable));
        Assert.Equal(2, context.Selection.Calls);
    }

    [Fact]
    public async Task NativeSelectionRefusedBeforeShutdown_StopsNothingAndNeverCallsBroker()
    {
        var context = new FinalInventoryContext(new InstalledProcessInventory(true, 1, 1))
        {
            Selection = new(Refused),
        };

        Assert.False(await context.RunAsync());
        Assert.Equal(["session-agent-selection-unavailable"], context.Diagnostics);
        Assert.Equal(0, context.Inventory.Calls);
        context.AssertNothingStoppedOrStarted();
    }

    [Fact]
    public async Task NativeSelectionRefusedAfterInstall_StartsNothing()
    {
        var context = new FinalInventoryContext(new InstalledProcessInventory(true, 1, 1))
        {
            Selection = new(null, Refused),
        };

        Assert.False(await context.RunAsync());
        Assert.Equal(["session-agent-selection-unavailable"], context.Diagnostics);
        Assert.Empty(context.Processes.Plans);
    }

    [Fact]
    public async Task NativeSelection_RollbackDoesNotStartTheManagedAgentAlone()
    {
        var context = FinalInventoryContext.ForAgentRestore();
        context.Selection = new(NativeAgent);

        Assert.False(await context.RunAsync());
        Assert.Empty(context.Processes.Plans);
        Assert.Equal("session-agent-restore-unsupported", context.Diagnostics[^1]);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task ConcreteShutdown_SignalsTheAgentThatIsRunning(bool native)
    {
        InstalledPayloadPaths expected = Assert.IsType<InstalledPayloadPaths>(
            InstalledPayloadPathPolicy.GetExpectedPaths()) with
        { NativeSessionAgentExecutable = NativeAgent };
        string running = native ? NativeAgent : expected.SessionAgentExecutable;
        List<string> events = [];
        WindowsInstalledProcessShutdown shutdown = new(
            new RecordingShutdownEventSource(events),
            new SequenceProcessInventory(
                new InstalledProcessInventory(true, 1, 1, SessionAgentExecutable: running),
                new InstalledProcessInventory(true, 0, 0)));

        Assert.True(await shutdown.ShutdownAsync(
            expected, InstalledProcessShape.SessionAgentAndTray, CancellationToken.None));
        Assert.Equal(
            [
                $"signal:{TrayShutdownEndpoint.ForExecutablePath(expected.TrayExecutable)}",
                $"signal:{SessionAgentShutdownEndpoint.ForExecutablePath(running)}",
            ],
            events.Where(value => value.StartsWith("signal:", StringComparison.Ordinal)));
        Assert.Null(InstalledShutdownEndpointPolicy.Create(
            expected, InstalledProcessShape.SessionAgentAndTray, @"C:\Users\Public\OpenBlade.SessionAgent.exe"));
    }

    [Fact]
    public void SelectedSessionAgentFailure_IsNotTheManagedInstallation()
    {
        SequenceSelectedSessionAgent selection = new(Refused);

        Assert.Throws<SessionAgentUnavailableException>(() => selection.ReadNativePath(Paths));
    }

    private const string NativeAgent = @"C:\ProgramData\OpenBlade.NativeEpochs\epoch\app\OpenBlade.SessionAgent.exe";
    private const string Refused = "refused";

    // The last answer repeats.
    private sealed class SequenceSelectedSessionAgent(params string?[] answers) : ISelectedSessionAgentSource
    {
        internal int Calls { get; private set; }

        public string? ReadNativePath(InstalledPayloadPaths paths)
        {
            string? answer = answers[Math.Min(Calls++, answers.Length - 1)];
            return answer == Refused
                ? throw new SessionAgentUnavailableException(new IOException("Synthetic refusal."))
                : answer;
        }
    }

    private sealed class FinalInventoryContext
    {
        internal FinalInventoryContext(params InstalledProcessInventory[] finalObservations)
            : this(BrokerProtocolTests.Success(), new(true, 1, 1), finalObservations) { }

        private FinalInventoryContext(DeploymentBrokerResponse response,
            InstalledProcessInventory original, InstalledProcessInventory[] observations)
        {
            broker = new(response);
            Inventory = new([original, new(true, 0, 0), new(true, 0, 0), .. observations]);
        }

        // A rolled-back install that found a Session Agent without a Tray.
        internal static FinalInventoryContext ForAgentRestore(params InstalledProcessInventory[] observations) => new(
            BrokerProtocolTests.Success() with
            {
                Status = DeploymentBrokerResponseStatus.RolledBack,
                Code = "install-rolled-back",
            },
            new(true, 1, 0),
            observations);

        internal SequenceProcessInventory Inventory { get; }
        internal SettlingClock Clock { get; } = new();
        internal MutableClientContext Caller { get; } = new();
        internal RecordingProcessLauncher Processes { get; } = new(sessionRemainsAlive: true);
        internal List<string> Diagnostics { get; } = [];
        internal SequenceSelectedSessionAgent Selection { get; set; } = new([null]);
        private readonly FixedBrokerChannel broker;
        private readonly RecordingProcessShutdown shutdown = new(succeeds: true);
        private readonly RecordingLegacyStartupCleanup cleanup = new();

        internal Task<bool> RunAsync(CancellationToken cancellationToken = default) =>
            new DeploymentClientCoordinator(
                broker, Caller, Caller, cleanup, new FixedInstalledPayloadVerifier(Paths),
                Inventory, shutdown, Processes, new FixedRequestIdSource(), Diagnostics.Add,
                Clock, Clock.DelayAsync, selectedAgent: Selection).ApplyFixedInboxAsync(cancellationToken);

        internal void AssertNoReplay()
        {
            Assert.Equal(1, broker.Calls);
            Assert.Equal(1, cleanup.Calls);
            Assert.Equal([InstalledProcessShape.SessionAgentAndTray], shutdown.Shapes);
            Assert.Equal([Paths.TrayExecutable], Processes.Plans.Select(plan => plan.FileName));
            Assert.Equal(0, Processes.SessionAliveChecks);
            Assert.Equal(1, Processes.TrayAliveChecks);
        }

        internal void AssertRestoredOnce()
        {
            Assert.Equal(1, broker.Calls);
            Assert.Equal(0, cleanup.Calls);
            Assert.Equal([Paths.SessionAgentExecutable], Processes.Plans.Select(plan => plan.FileName));
            Assert.Equal(1, Processes.SessionAliveChecks);
        }

        internal void AssertNothingStoppedOrStarted()
        {
            Assert.Equal(0, broker.Calls);
            Assert.Empty(shutdown.Shapes);
            Assert.Empty(Processes.Plans);
        }
    }

    private sealed class MutableClientContext : IClientIntegritySource, IClientSessionSource
    {
        internal bool Elevated { get; set; }
        internal bool Active { get; set; } = true;
        public bool IsElevated() => Elevated;
        public bool IsActiveLocalConsoleSession() => Active;
    }

    private sealed class SettlingClock : TimeProvider
    {
        private long timestamp;
        internal TimeSpan Elapsed => TimeSpan.FromTicks(timestamp);
        internal Action? AfterDelay { get; set; }
        public override long TimestampFrequency => TimeSpan.TicksPerSecond;
        public override long GetTimestamp() => timestamp;
        internal void Advance(TimeSpan elapsed) => timestamp += elapsed.Ticks;
        internal Task DelayAsync(TimeSpan duration, CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Assert.InRange(duration, TimeSpan.FromTicks(1), TimeSpan.FromMilliseconds(100));
            Advance(duration);
            AfterDelay?.Invoke();
            cancellationToken.ThrowIfCancellationRequested();
            return Task.CompletedTask;
        }
    }

    private static DeploymentClientCoordinator CreateCoordinator(
        DeploymentBrokerResponse response,
        bool elevated,
        InstalledPayloadPaths? paths,
        RecordingProcessLauncher processes,
        Action<string>? diagnostic = null,
        ILegacyStartupCleanup? legacyStartup = null) => new(
            new FixedBrokerChannel(response),
            new FixedIntegritySource(elevated),
            new FixedSessionSource(active: true),
            legacyStartup ?? new RecordingLegacyStartupCleanup(),
            new FixedInstalledPayloadVerifier(paths),
            new SequenceProcessInventory(),
            new RecordingProcessShutdown(succeeds: true),
            processes,
            new FixedRequestIdSource(),
            diagnostic);

    private sealed class FixedBrokerChannel(
        DeploymentBrokerResponse response,
        Action? onCall = null) : IBrokerChannel
    {
        internal int Calls { get; private set; }
        internal int CpuVoltageCalls { get; private set; }

        public Task<DeploymentBrokerResponse> ApplyCpuVoltageInboxAsync(Guid requestId, CancellationToken cancellationToken)
        {
            CpuVoltageCalls++;
            return ApplyFixedInboxAsync(requestId, cancellationToken);
        }

        public Task<DeploymentBrokerResponse> ApplyFixedInboxAsync(
            Guid requestId,
            CancellationToken cancellationToken)
        {
            Calls++;
            Assert.Equal(RequestId, requestId);
            onCall?.Invoke();
            return Task.FromResult(response);
        }
    }

    private sealed class ThrowingBrokerChannel(Exception exception) : IBrokerChannel
    {
        public Task<DeploymentBrokerResponse> ApplyCpuVoltageInboxAsync(Guid requestId, CancellationToken cancellationToken) =>
            Task.FromException<DeploymentBrokerResponse>(exception);
        public Task<DeploymentBrokerResponse> ApplyFixedInboxAsync(
            Guid requestId,
            CancellationToken cancellationToken) => Task.FromException<DeploymentBrokerResponse>(
                exception);
    }

    private sealed class FixedIntegritySource(bool elevated) : IClientIntegritySource
    {
        internal int Calls { get; private set; }

        public bool IsElevated()
        {
            Calls++;
            return elevated;
        }
    }

    private sealed class SequenceIntegritySource(params bool[] values) : IClientIntegritySource
    {
        private int next;

        internal int Calls => next;

        public bool IsElevated()
        {
            if (next >= values.Length)
            {
                throw new InvalidOperationException("No synthetic integrity result remains.");
            }

            return values[next++];
        }
    }

    private sealed class FixedSessionSource(bool active) : IClientSessionSource
    {
        public bool IsActiveLocalConsoleSession() => active;
    }

    private sealed class SequenceSessionSource(params bool[] values) : IClientSessionSource
    {
        private int next;

        internal int Calls => next;

        public bool IsActiveLocalConsoleSession()
        {
            if (next >= values.Length)
            {
                throw new InvalidOperationException("No synthetic session result remains.");
            }

            return values[next++];
        }
    }

    private sealed class FixedInstalledPayloadVerifier(InstalledPayloadPaths? paths)
        : IInstalledPayloadVerifier
    {
        public InstalledPayloadPaths? GetExpectedPaths() => Paths;

        public InstalledPayloadPaths? GetVerifiedPaths() => paths;
    }

    private sealed class FixedRequestIdSource : IRequestIdSource
    {
        public Guid Create() => RequestId;
    }

    private sealed class SequenceProcessInventory(params InstalledProcessInventory[] values)
        : IInstalledProcessInventory
    {
        private readonly InstalledProcessInventory[] sequence = values.Length == 0
            ?
            [
                new InstalledProcessInventory(true, 0, 0),
                new InstalledProcessInventory(true, 0, 0),
                new InstalledProcessInventory(true, 0, 0),
                new InstalledProcessInventory(true, 0, 1),
                new InstalledProcessInventory(true, 1, 1),
            ]
            : values;
        private int next;

        internal int Calls => next;

        internal Action<int>? BeforeInspect { get; set; }

        internal List<InstalledPayloadPaths> Seen { get; } = [];

        public InstalledProcessInventory Inspect(InstalledPayloadPaths paths)
        {
            Seen.Add(paths);
            Assert.Equal(Paths, paths with { NativeSessionAgentExecutable = null });
            BeforeInspect?.Invoke(next + 1);
            return sequence[Math.Min(next++, sequence.Length - 1)];
        }
    }

    private sealed class RecordingProcessShutdown(
        bool succeeds,
        Action<InstalledProcessShape>? onShutdown = null) : IInstalledProcessShutdown
    {
        internal List<InstalledProcessShape> Shapes { get; } = [];

        public Task<bool> ShutdownAsync(
            InstalledPayloadPaths paths,
            InstalledProcessShape shape,
            CancellationToken cancellationToken)
        {
            Assert.Equal(Paths, paths with { NativeSessionAgentExecutable = null });
            Shapes.Add(shape);
            onShutdown?.Invoke(shape);
            return Task.FromResult(succeeds);
        }
    }

    private sealed class ThrowingProcessShutdown(Exception exception)
        : IInstalledProcessShutdown
    {
        public Task<bool> ShutdownAsync(
            InstalledPayloadPaths paths,
            InstalledProcessShape shape,
            CancellationToken cancellationToken) => Task.FromException<bool>(exception);
    }

    private sealed class RecordingShutdownEventSource(
        List<string> events,
        string? missingEndpoint = null) : IInstalledShutdownEventSource
    {
        public IInstalledShutdownEvent? TryOpen(string eventName)
        {
            events.Add($"open:{eventName}");
            return string.Equals(eventName, missingEndpoint, StringComparison.Ordinal)
                ? null
                : new RecordingShutdownEvent(eventName, events);
        }
    }

    private sealed class RecordingShutdownEvent(string eventName, List<string> events)
        : IInstalledShutdownEvent
    {
        public bool Signal()
        {
            events.Add($"signal:{eventName}");
            return true;
        }

        public void Dispose() => events.Add($"dispose:{eventName}");
    }

    private sealed class RecordingLegacyStartupCleanup(Action? onCleanup = null)
        : ILegacyStartupCleanup
    {
        internal int Calls { get; private set; }

        public void RemoveCurrentUserEntries()
        {
            Calls++;
            onCleanup?.Invoke();
        }
    }

    private sealed class FailingLegacyStartupCleanup : ILegacyStartupCleanup
    {
        public void RemoveCurrentUserEntries() =>
            throw new IOException("Synthetic cleanup failure.");
    }

    private sealed class RecordingProcessLauncher(
        bool sessionRemainsAlive,
        Action<InstalledProcessLaunchPlan>? onLaunch = null)
        : IDeploymentProcessLauncher, IDeploymentLaunchContext
    {
        internal List<InstalledProcessLaunchPlan> Plans { get; } = [];

        internal List<RecordingProcess> StartedProcesses { get; } = [];

        internal bool SessionRemainsAlive { get; set; } = sessionRemainsAlive;

        internal int SessionAliveChecks { get; private set; }

        internal int TrayAliveChecks { get; private set; }

        internal bool RejectPreparation { get; set; }
        internal bool RejectValidation { get; set; }
        internal bool ContextDisposed { get; private set; }

        public IDeploymentLaunchContext Prepare() => RejectPreparation
            ? throw new UnauthorizedAccessException("Synthetic desktop admission rejection.")
            : this;

        public void Validate()
        {
            if (RejectValidation)
            {
                throw new UnauthorizedAccessException("Synthetic desktop identity change.");
            }
        }

        public void Dispose()
        {
            ContextDisposed = true;
        }

        public ILaunchedDeploymentProcess Launch(InstalledProcessLaunchPlan plan)
        {
            onLaunch?.Invoke(plan);
            Plans.Add(plan);
            bool isSession = string.Equals(
                plan.FileName,
                Paths.SessionAgentExecutable,
                StringComparison.OrdinalIgnoreCase);
            var process = new RecordingProcess(
                isSession ? SessionRemainsAlive : true,
                isSession ? () => SessionAliveChecks++ : () => TrayAliveChecks++);
            StartedProcesses.Add(process);
            return process;
        }
    }

    private sealed class RecordingProcess(bool remainsAlive, Action? onCheck)
        : ILaunchedDeploymentProcess
    {
        public bool HasExited { get; set; } = !remainsAlive;

        public Task<bool> RemainsAliveAsync(TimeSpan duration)
        {
            Assert.Equal(TimeSpan.FromSeconds(1), duration);
            onCheck?.Invoke();
            return Task.FromResult(remainsAlive);
        }

        public void Dispose()
        {
        }
    }
}
