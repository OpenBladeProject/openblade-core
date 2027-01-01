using System.ComponentModel;
using System.Security.Cryptography;
using OpenBlade.Tray;

namespace OpenBlade.DeploymentClient;

internal interface IRequestIdSource
{
    Guid Create();
}

internal sealed class CryptographicRequestIdSource : IRequestIdSource
{
    public Guid Create()
    {
        Span<byte> bytes = stackalloc byte[16];
        RandomNumberGenerator.Fill(bytes);
        return new Guid(bytes);
    }
}

internal sealed class DeploymentClientCoordinator(
    IBrokerChannel broker,
    IClientIntegritySource integrity,
    IClientSessionSource session,
    ILegacyStartupCleanup legacyStartup,
    IInstalledPayloadVerifier installedPayload,
    IInstalledProcessInventory inventory,
    IInstalledProcessShutdown shutdown,
    IDeploymentProcessLauncher processes,
    IRequestIdSource requestIds,
    Action<string>? diagnostic = null,
    TimeProvider? timeProvider = null,
    Func<TimeSpan, CancellationToken, Task>? delay = null,
    ICpuVoltageHostStatusVerifier? cpuVoltageHost = null,
    ISelectedSessionAgentSource? selectedAgent = null)
{
    private static readonly TimeSpan StartupSurvivalWindow = TimeSpan.FromSeconds(1);
    private static readonly TimeSpan StartupInventoryTimeout = TimeSpan.FromSeconds(10);
    // Starting the Tray covers two process starts: the Tray, then its Agent.
    private static readonly TimeSpan TrayStartupInventoryTimeout = 2 * StartupInventoryTimeout;
    private static readonly TimeSpan StartupInventoryPollInterval = TimeSpan.FromMilliseconds(100);
    private const string ExactRollbackCode = "install-rolled-back";
    private readonly TimeProvider timeProvider = timeProvider ?? TimeProvider.System;
    private readonly Func<TimeSpan, CancellationToken, Task> delay = delay ?? Task.Delay;

    internal Task<bool> ApplyFixedInboxAsync(CancellationToken cancellationToken) =>
        ApplyAsync(cpuVoltage: false, cancellationToken);

    internal Task<bool> ApplyCpuVoltageInboxAsync(CancellationToken cancellationToken) =>
        ApplyAsync(cpuVoltage: true, cancellationToken);

    private async Task<bool> ApplyAsync(bool cpuVoltage, CancellationToken cancellationToken)
    {
        try
        {
            if (!HasRequiredContext())
            {
                return Fail("client-context-rejected");
            }
            if (cpuVoltage && cpuVoltageHost is null)
            {
                return Fail("cpu-voltage-status-verifier-unavailable");
            }
            if (cpuVoltage && (!await cpuVoltageHost!.PrepareAsync(cancellationToken).ConfigureAwait(false)
                || !HasRequiredContext()))
            {
                return Fail("cpu-voltage-previous-host-unresolved");
            }

            // Retain a verified desktop lifetime parent before stopping installed
            // processes or asking the broker to change their payload.
            using IDeploymentLaunchContext? launchContext = TryPrepareLaunchContext();
            if (launchContext is null)
            {
                return false;
            }

            InstalledPayloadPaths? expectedPaths = installedPayload.GetExpectedPaths();
            if (expectedPaths is null)
            {
                return Fail("installed-paths-unavailable");
            }

            if (!TrySelectAgent(ref expectedPaths))
            {
                return false;
            }

            InstalledProcessInventory initialInventory = inventory.Inspect(expectedPaths);
            if (!initialInventory.TryGetRestorableShape(out InstalledProcessShape originalShape))
            {
                return Fail("installed-process-state-rejected");
            }

            if (originalShape != InstalledProcessShape.None)
            {
                InstalledPayloadPaths? verifiedBeforeShutdown =
                    installedPayload.GetVerifiedPaths();
                if (verifiedBeforeShutdown is null
                    || !InstalledPayloadPathPolicy.IsExact(
                        verifiedBeforeShutdown,
                        expectedPaths))
                {
                    return Fail("installed-payload-unverified-before-shutdown");
                }

                verifiedBeforeShutdown = verifiedBeforeShutdown with
                {
                    NativeSessionAgentExecutable = expectedPaths.NativeSessionAgentExecutable,
                };

                if (!ValidateLaunchContext(launchContext))
                {
                    return false;
                }

                bool stopped;
                try
                {
                    stopped = await shutdown.ShutdownAsync(
                        verifiedBeforeShutdown,
                        originalShape,
                        cancellationToken).ConfigureAwait(false);
                }
                catch (OperationCanceledException)
                {
                    throw;
                }
                catch (Exception exception) when (exception is
                    IOException or UnauthorizedAccessException or InvalidDataException
                    or TimeoutException or Win32Exception or InvalidOperationException)
                {
                    return Fail("installed-process-shutdown-failed");
                }

                if (!stopped)
                {
                    return Fail("installed-process-shutdown-failed");
                }
            }

            if (!HasRequiredContext())
            {
                return Fail("client-context-changed-before-broker");
            }

            if (!inventory.Inspect(expectedPaths).IsEmpty)
            {
                return Fail("installed-process-shutdown-incomplete");
            }

            if (!ValidateLaunchContext(launchContext))
            {
                return false;
            }

            cancellationToken.ThrowIfCancellationRequested();
            Guid requestId = requestIds.Create();
            if (requestId == Guid.Empty)
            {
                throw new InvalidOperationException("The deployment client request ID is unavailable.");
            }

            DeploymentBrokerResponse response = cpuVoltage
                ? await broker.ApplyCpuVoltageInboxAsync(requestId, cancellationToken).ConfigureAwait(false)
                : await broker.ApplyFixedInboxAsync(requestId, cancellationToken).ConfigureAwait(false);
            if (cpuVoltage)
            {
                if (!DeploymentBrokerProtocol.IsExactCpuVoltageSuccess(response, requestId))
                {
                    return Fail($"broker-response:{response.Status}:{response.Code}");
                }
                cancellationToken.ThrowIfCancellationRequested();
                if (!HasRequiredContext() || !inventory.Inspect(expectedPaths).IsEmpty)
                {
                    return Fail("cpu-voltage-client-context-changed");
                }
                bool ready = await cpuVoltageHost!.VerifyAsync(requestId, cancellationToken).ConfigureAwait(false);
                cancellationToken.ThrowIfCancellationRequested();
                return ready && HasRequiredContext() && inventory.Inspect(expectedPaths).IsEmpty
                    || Fail("cpu-voltage-host-status-unverified");
            }
            if (DeploymentBrokerProtocol.IsExactSuccess(response, requestId))
            {
                return await CompleteSuccessfulInstallAsync(
                    expectedPaths,
                    launchContext,
                    cancellationToken).ConfigureAwait(false);
            }

            if (IsExactRollback(response, requestId))
            {
                diagnostic?.Invoke($"broker-response:{response.Status}:{response.Code}");
                await RestoreAfterRollbackAsync(
                    expectedPaths,
                    originalShape,
                    launchContext,
                    cancellationToken).ConfigureAwait(false);
                return false;
            }

            return Fail($"broker-response:{response.Status}:{response.Code}");
        }
        catch (OperationCanceledException)
        {
            return Fail("client-operation-canceled");
        }
        catch (Exception exception) when (exception is
            IOException or UnauthorizedAccessException or InvalidDataException
            or TimeoutException or Win32Exception or InvalidOperationException)
        {
            return Fail($"client-exception:{exception.GetType().Name}");
        }
    }

    private IDeploymentLaunchContext? TryPrepareLaunchContext()
    {
        try
        {
            return processes.Prepare();
        }
        catch (Exception exception) when (exception is
            IOException or UnauthorizedAccessException or Win32Exception or InvalidOperationException)
        {
            Fail("desktop-launch-context-rejected");
            return null;
        }
    }

    private bool ValidateLaunchContext(IDeploymentLaunchContext context)
    {
        try
        {
            context.Validate();
            return true;
        }
        catch (Exception exception) when (exception is
            IOException or UnauthorizedAccessException or Win32Exception or InvalidOperationException)
        {
            return Fail("desktop-launch-context-changed");
        }
    }

    private async Task<bool> CompleteSuccessfulInstallAsync(
        InstalledPayloadPaths expectedPaths,
        IDeploymentLaunchContext launchContext,
        CancellationToken cancellationToken)
    {
        if (!HasRequiredContext())
        {
            return Fail("client-context-changed");
        }

        InstalledPayloadPaths? paths = installedPayload.GetVerifiedPaths();
        if (paths is null || !InstalledPayloadPathPolicy.IsExact(paths, expectedPaths))
        {
            return Fail("installed-payload-unverified");
        }

        // The install may have changed the backend, so read the selection again.
        if (!TrySelectAgent(ref paths))
        {
            return false;
        }

        if (!inventory.Inspect(paths).IsEmpty)
        {
            return Fail("installed-processes-already-running");
        }

        cancellationToken.ThrowIfCancellationRequested();
        try
        {
            legacyStartup.RemoveCurrentUserEntries();
        }
        catch (Exception)
        {
            return Fail("legacy-startup-cleanup-failed");
        }

        return await LaunchShapeAsync(
            paths,
            InstalledProcessShape.SessionAgentAndTray,
            launchContext,
            cancellationToken).ConfigureAwait(false);
    }

    private async Task RestoreAfterRollbackAsync(
        InstalledPayloadPaths expectedPaths,
        InstalledProcessShape originalShape,
        IDeploymentLaunchContext launchContext,
        CancellationToken cancellationToken)
    {
        if (!HasRequiredContext())
        {
            return;
        }

        InstalledPayloadPaths? paths = installedPayload.GetVerifiedPaths();
        if (paths is null
            || !InstalledPayloadPathPolicy.IsExact(paths, expectedPaths)
            || !TrySelectAgent(ref paths)
            || !inventory.Inspect(paths).IsEmpty)
        {
            return;
        }

        cancellationToken.ThrowIfCancellationRequested();
        await LaunchShapeAsync(paths, originalShape, launchContext, cancellationToken)
            .ConfigureAwait(false);
    }

    private async Task<bool> LaunchShapeAsync(
        InstalledPayloadPaths paths,
        InstalledProcessShape shape,
        IDeploymentLaunchContext launchContext,
        CancellationToken cancellationToken)
    {
        if (shape == InstalledProcessShape.None)
        {
            return true;
        }

        // The Tray chooses and starts the Agent of the active backend. The Agent
        // is started here only to restore one that was running without a Tray.
        bool agentOnly = shape == InstalledProcessShape.SessionAgentOnly;
        if (agentOnly && paths.NativeSessionAgentExecutable is not null)
        {
            return Fail("session-agent-restore-unsupported");
        }

        cancellationToken.ThrowIfCancellationRequested();
        if (!ValidateLaunchContext(launchContext))
        {
            return false;
        }

        string launchFailure = agentOnly ? "session-agent-relaunch-failed" : "tray-relaunch-failed";
        using ILaunchedDeploymentProcess? launched = launchContext.Launch(agentOnly
            ? InstalledProcessLaunchPlan.SessionAgent(paths)
            : InstalledProcessLaunchPlan.Tray(paths));
        if (launched is null
            || !await launched.RemainsAliveAsync(StartupSurvivalWindow).ConfigureAwait(false))
        {
            return Fail(launchFailure);
        }

        string? failure = await WaitForStartupInventoryAsync(
            paths, launched, agentOnly, cancellationToken).ConfigureAwait(false);
        return failure is null || Fail(failure);
    }

    private async Task<string?> WaitForStartupInventoryAsync(
        InstalledPayloadPaths paths,
        ILaunchedDeploymentProcess launched,
        bool agentOnly,
        CancellationToken cancellationToken)
    {
        long started = timeProvider.GetTimestamp();
        TimeSpan deadline = agentOnly ? StartupInventoryTimeout : TrayStartupInventoryTimeout;
        // An Agent the Tray starts has no handle here, so the whole family must
        // stay exact for the window that a launched process must survive.
        TimeSpan settle = agentOnly ? TimeSpan.Zero : StartupSurvivalWindow;
        string timeout = agentOnly ? "session-agent-inventory-timeout" : "final-inventory-timeout";
        long? exactSince = null;
        while (timeProvider.GetElapsedTime(started) < deadline)
        {
            cancellationToken.ThrowIfCancellationRequested();
            string? failure = GetRelaunchAdmissionFailure(launched, agentOnly);
            if (failure is not null)
            {
                return failure;
            }

            // Startup and helper launches can change the census. Retry
            // observations only, retaining the original child and one deadline.
            InstalledProcessInventory observed = inventory.Inspect(paths);
            bool inventoryExact = agentOnly ? observed.HasOnlySessionAgent : observed.HasExactFinalState;
            cancellationToken.ThrowIfCancellationRequested();
            failure = GetRelaunchAdmissionFailure(launched, agentOnly);
            if (failure is not null)
            {
                return failure;
            }
            if (timeProvider.GetElapsedTime(started) >= deadline)
            {
                return timeout;
            }

            exactSince = inventoryExact ? exactSince ?? timeProvider.GetTimestamp() : null;
            if (exactSince is long since && timeProvider.GetElapsedTime(since) >= settle)
            {
                return null;
            }

            TimeSpan remaining = deadline - timeProvider.GetElapsedTime(started);
            if (remaining <= TimeSpan.Zero)
            {
                return timeout;
            }
            await delay(
                remaining < StartupInventoryPollInterval ? remaining : StartupInventoryPollInterval,
                cancellationToken).ConfigureAwait(false);
        }
        return timeout;
    }

    private string? GetRelaunchAdmissionFailure(ILaunchedDeploymentProcess launched, bool agentOnly)
    {
        if (!HasRequiredContext())
        {
            return "client-context-changed";
        }
        return launched.HasExited
            ? agentOnly ? "session-agent-relaunch-failed" : "tray-relaunch-failed"
            : null;
    }

    // Reads which Agent the Tray would start. A selection that cannot be verified
    // is never treated as the managed installation.
    private bool TrySelectAgent(ref InstalledPayloadPaths paths)
    {
        try
        {
            paths = paths with { NativeSessionAgentExecutable = selectedAgent?.ReadNativePath(paths) };
            return true;
        }
        catch (SessionAgentUnavailableException)
        {
            return Fail("session-agent-selection-unavailable");
        }
    }

    private bool HasRequiredContext() =>
        !integrity.IsElevated() && session.IsActiveLocalConsoleSession();

    private static bool IsExactRollback(
        DeploymentBrokerResponse response,
        Guid requestId) =>
        response.ProtocolVersion == DeploymentBrokerProtocol.ProtocolVersion
        && response.RequestId == requestId
        && response.Status == DeploymentBrokerResponseStatus.RolledBack
        && string.Equals(response.Code, ExactRollbackCode, StringComparison.Ordinal);

    private bool Fail(string code)
    {
        diagnostic?.Invoke(code);
        return false;
    }
}
