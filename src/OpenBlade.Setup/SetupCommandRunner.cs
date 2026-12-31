using System.Diagnostics;
using System.Runtime.ExceptionServices;
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup;

public interface ISetupPayloadTransaction : IAsyncDisposable
{
    string StagedPayloadDirectory { get; }
    bool HadExistingInstall { get; }
    bool IsActivated { get; }
    // Whether the previous installation is confirmed to be back. False while
    // the outcome of an activation or rollback is unknown.
    bool IsRolledBack => false;
    string? CommitWarning { get; }
    SetupPayloadRecoveryDetails? RecoveryDetails => null;
    Task ActivateAsync(CancellationToken cancellationToken);
    Task CommitAsync(CancellationToken cancellationToken);
    Task RollbackAsync(CancellationToken cancellationToken);
}

// Native is the selection this Setup opened. UnopenedNative is a native Service
// that it did not open: its epoch stays committed, so no other Service may take
// control, and only a Setup that opens the native store can replace it.
public enum SetupServicePredecessorKind { Absent, Managed, Native, UnopenedNative }
// How far this run came with the installed Service. The first two leave a
// version that can run again, stopped or not. From NativeRetirementPossible on
// that is not proven any more: the epoch or the Service registration may have
// changed. NativeRetired is certain: nothing can run from that epoch again.
public enum SetupServiceTransition { Unchanged, ManagedPrepared, NativeRetirementPossible, NativeRetired, RemovalPossible }

public sealed record SetupPayloadRecoveryDetails(
    string ActiveDirectory,
    string StagingDirectory,
    string BackupDirectory,
    string FailedDirectory,
    string State)
{
    public override string ToString() =>
        $"state={State}; active='{ActiveDirectory}'; staging='{StagingDirectory}'; " +
        $"backup='{BackupDirectory}'; failed='{FailedDirectory}'";
}

public sealed record SetupServiceInstallState(bool Existed, bool WasRunning)
{
    public SetupServicePredecessorKind Kind { get; init; } = Existed ? SetupServicePredecessorKind.Managed : SetupServicePredecessorKind.Absent;
    public string? ExecutablePath { get; init; }
    // It ran, but only to say that it did not take over the laptop.
    public bool WasBlocked { get; init; }
    // What the managed Service has to finish before a native one may replace it.
    public string? NativeSwitchRefusal { get; init; }
}

public enum SetupStartupRegistration
{
    None,
    Shortcut,
    SignInTask,
}

public sealed record SetupStartupInstallState(
    SetupStartupRegistration Tray,
    SetupStartupRegistration SessionAgent,
    bool StartMenuShortcutExisted,
    bool UninstallShortcutExisted = false,
    bool UninstallRegistrationExisted = false);

public sealed record SetupInstallLifecycleState(
    SetupServiceInstallState Service,
    SetupStartupInstallState Startup,
    bool BundleOwnershipExisted = false,
    bool DynamicLightingIdentityRegistered = false,
    bool BundleOwnershipMatchesCurrentBuild = true)
{
    public BundleOwnershipIdentity? BundleOwnership { get; init; }
}

public interface ISetupPlatform
{
    string CurrentUserSid { get; }
    SetupServiceTransition ServiceTransition => SetupServiceTransition.Unchanged;
    // Until this is disposed, no other Setup runs. Refuses while one does.
    IDisposable? EnterRun() => null;
    // The first step of an install. It finishes a move of damaged records that
    // was begun, or refuses while it cannot.
    Task PrepareRecordsAsideAsync(CancellationToken cancellationToken) => Task.CompletedTask;
    // The same for an uninstall. True when what Setup read of the installation
    // before may have changed.
    Task<bool> FinishRecordsAsideAsync(CancellationToken cancellationToken) => Task.FromResult(false);
    // Takes back a move that was only requested. OpenBlade is on again.
    Task TakeBackRecordsRequestAsync(CancellationToken cancellationToken) => Task.CompletedTask;
    // The failure to report for an install or uninstall that failed. It says why
    // OpenBlade is off or cannot start when damaged records are the reason.
    Task<Exception> ExplainRecordsAsync(Exception failure, bool refusedRecords, CancellationToken cancellationToken) => Task.FromResult(failure);
    // Asks the user and sets damaged records aside. Returns the exit code.
    Task<int> SetRecordsAsideAsync(CancellationToken cancellationToken) => throw new NotSupportedException();
    // Runs before the first change. Refuses a Fan Stop guardian or reservation
    // that nothing in this run can end, so the computer stays as it was.
    Task RequireNoStrandedGuardianAsync(CancellationToken cancellationToken) => Task.CompletedTask;
    Task<ISetupPayloadTransaction> StagePayloadAsync(CancellationToken cancellationToken);
    Task<bool> EnsureCpuTemperaturePrerequisiteAsync(string stagedPayloadDirectory, CancellationToken cancellationToken);
    Task<SetupInstallLifecycleState> CaptureInstallLifecycleStateAsync(CancellationToken cancellationToken);
    // After the capture and before the first change of an install. Refuses when
    // the native records on this computer would keep this installer's managed
    // Service from starting. An uninstall starts none and does not ask.
    Task RequireManagedServiceCanStartAsync(CancellationToken cancellationToken);
    Task PrepareServiceForInstallAsync(CancellationToken cancellationToken);
    Task RestoreServiceInstallStateAsync(
        SetupServiceInstallState priorState,
        CancellationToken cancellationToken);
    Task InstallUninstallerAsync(CancellationToken cancellationToken);
    Task WriteAuthorizedUserSidAsync(string sid, CancellationToken cancellationToken);
    Task InstallServiceAsync(CancellationToken cancellationToken);
    Task VerifyServiceHealthAsync(CancellationToken cancellationToken);
    Task InstallTrayStartupAsync(CancellationToken cancellationToken);
    Task RemoveTrayStartupAsync(CancellationToken cancellationToken);
    Task InstallSessionAgentStartupAsync(CancellationToken cancellationToken);
    Task RemoveSessionAgentStartupAsync(CancellationToken cancellationToken);
    Task RestoreTrayStartupAsync(SetupStartupRegistration prior, CancellationToken cancellationToken);
    Task RestoreSessionAgentStartupAsync(SetupStartupRegistration prior, CancellationToken cancellationToken);
    Task InstallStartMenuShortcutAsync(CancellationToken cancellationToken);
    Task RemoveStartMenuShortcutAsync(CancellationToken cancellationToken);
    Task InstallUninstallShortcutAsync(CancellationToken cancellationToken);
    Task RemoveUninstallShortcutAsync(CancellationToken cancellationToken);
    Task InstallUninstallRegistrationAsync(CancellationToken cancellationToken);
    Task RemoveUninstallRegistrationAsync(CancellationToken cancellationToken);
    Task InstallBundleOwnershipAsync(CancellationToken cancellationToken);
    Task RestoreBundleOwnershipAsync(
        BundleOwnershipIdentity ownership,
        CancellationToken cancellationToken);
    Task RemoveBundleOwnershipAsync(CancellationToken cancellationToken);
    Task RestoreDynamicLightingIdentityAsync(CancellationToken cancellationToken);
    Task RemoveDynamicLightingIdentityAsync(CancellationToken cancellationToken);
    Task RemoveServiceAsync(CancellationToken cancellationToken);
    Task StopTrayAsync(CancellationToken cancellationToken);
    Task StopSessionAgentAsync(CancellationToken cancellationToken);
    // Whether an interrupted Setup run still holds the version it replaced.
    bool HoldsReplacedVersion();
    Task RemoveBinariesAsync(CancellationToken cancellationToken);
    Task RemoveDataAsync(CancellationToken cancellationToken);
}

// An install that failed on the way to or from a native version and left the
// installed one as it was before. Setup starts and checks its Service only when
// it ran before.
public sealed class SetupPreviousVersionRestoredException(Exception failure, bool running)
    : InvalidOperationException($"Setup did not finish. The previous version of OpenBlade was restored"
        + (running ? "" : " and left stopped, as it was before") + $". Reason: {failure.Message}", failure);

// An uninstall that was refused before it removed anything for good.
public sealed class SetupUninstallRefusedException(Exception failure, bool running)
    : InvalidOperationException("Setup did not remove OpenBlade. OpenBlade "
        + (running ? "is running again" : "is still stopped, as it was before") + $". Reason: {failure.Message}", failure);

// The restoration itself failed. The recovery failures follow the first one,
// and SetupFailureDetails shows the next step in front of all of them.
public sealed class SetupRestoreIncompleteException(Exception failure, IEnumerable<Exception> recovery)
    : AggregateException(NextStep, [failure, .. recovery])
{
    // The restart also starts a Service that Setup could not start again.
    internal const string NextStep =
        "Setup did not finish and could not put everything back. Restart the computer, then run Setup again.";
}

// This run closed the native epoch an earlier one left open. Nothing runs yet:
// a mailbox package takes over only from a running managed Service.
public sealed class SetupNativeRecordsClosedException(string? nextStep = null, Exception? cause = null)
    : InvalidOperationException(nextStep ?? "OpenBlade is stopped. Setup closed the records of an install that did not finish, so the previous version can run again. "
        + "Run the previous version's installer, then run this installer again.", cause);

// Setup stopped before its first change, because its managed Service would not
// start beside the native records. Its message is a complete next step.
internal sealed class SetupNativeRecordsRefusedException(string message, Exception? cause = null) : InvalidOperationException(message, cause)
{
    // Set when this Setup can move damaged records, for the page that offers it.
    internal SetupRecordsState? Records { get; init; }
}

public sealed class SetupCommandRunner(
    ISetupPlatform platform,
    ISetupProgressReporter? progressReporter = null,
    TimeProvider? clock = null)
{
    private static readonly TimeSpan RecoveryTimeout = TimeSpan.FromSeconds(60);
    // Longer than every wait of a Service restoration together, so that each
    // ends with its own message: 30 seconds for a state that still changes, for
    // the old process, for the start and for the health check. The deployment
    // broker ends Setup after 30 minutes (InstallerTimeout). Nothing else that
    // runs it, Burn and the console included, sets a limit.
    private static readonly TimeSpan ServiceRestorationTimeout = TimeSpan.FromSeconds(150);
    private readonly TimeProvider clock = clock ?? TimeProvider.System;
    private readonly ISetupProgressReporter progress =
        progressReporter ?? NullSetupProgressReporter.Instance;

    // Whether the installed version is still there as Setup found it.
    private bool MayRestoreInstalledService =>
        platform.ServiceTransition is SetupServiceTransition.Unchanged or SetupServiceTransition.ManagedPrepared;

    public async Task<int> RunAsync(IReadOnlyList<string> arguments, CancellationToken cancellationToken)
    {
        if (!SetupCommandParser.TryParseInvocation(arguments, out SetupInvocation invocation))
        {
            Console.Error.WriteLine(
                "Usage: OpenBlade.Setup.exe install | OpenBlade.Setup.exe uninstall "
                + "[--purge | --recover-orphaned-bundle] | OpenBlade.Setup.exe " + SetupCommandParser.SetRecordsAsideCommand);
            return 2;
        }

        using var run = platform.EnterRun();
        if (invocation.Command == SetupCommand.SetRecordsAside) { return await platform.SetRecordsAsideAsync(cancellationToken); }
        try { return await RunAsync(invocation, cancellationToken); }
        catch (Exception failure) when (failure is not OperationCanceledException)
        {
            Exception explained = await platform.ExplainRecordsAsync(failure, failure is SetupNativeRecordsRefusedException, cancellationToken);
            if (explained != failure) { throw explained; }
            throw;
        }
    }

    private async Task<int> RunAsync(SetupInvocation invocation, CancellationToken cancellationToken)
    {
        SetupCommand command = invocation.Command;
        if (command == SetupCommand.Install)
        {
            progress.Report(SetupProgressCode.InspectPayload);
            await platform.PrepareRecordsAsideAsync(cancellationToken);
            await platform.RequireNoStrandedGuardianAsync(cancellationToken);
            await using ISetupPayloadTransaction transaction =
                await platform.StagePayloadAsync(cancellationToken);
            SetupInstallLifecycleState? priorLifecycle = null;
            bool mutationStarted = false;
            try
            {
                progress.Report(SetupProgressCode.ReadInstallState);
                priorLifecycle = await platform.CaptureInstallLifecycleStateAsync(cancellationToken);
                ValidateBundleOwnershipSnapshot(priorLifecycle);
                if (priorLifecycle.BundleOwnershipExisted && !invocation.BundleManaged)
                {
                    throw new InvalidOperationException(
                        "This OpenBlade installation is managed by the graphical installer. "
                        + "Use Windows Installed apps or OpenBlade-Setup.exe to repair or remove it.");
                }
                if (priorLifecycle.Service.Kind == SetupServicePredecessorKind.UnopenedNative)
                {
                    throw new SetupNativeRecordsRefusedException(
                        "This installer cannot replace the installed version of OpenBlade, and did not change it. "
                        + "To update it, use its own installer. To use this version instead, remove the installed one in Windows Installed apps, then run this installer.");
                }
                await platform.RequireManagedServiceCanStartAsync(cancellationToken);
                if (priorLifecycle.Service.NativeSwitchRefusal is { } unfinished) { throw new InvalidOperationException(unfinished); }
                if (priorLifecycle.Service.Existed && !transaction.HadExistingInstall)
                {
                    throw new InvalidOperationException(
                        "The OpenBlade service is registered, but its files are missing. Uninstall OpenBlade, then run Setup again.");
                }

                // From here on this install changes the computer.
                await platform.TakeBackRecordsRequestAsync(cancellationToken);
                progress.Report(SetupProgressCode.EnsureCpuTemperaturePrerequisite);
                bool rebootRequired = await platform.EnsureCpuTemperaturePrerequisiteAsync(
                    transaction.StagedPayloadDirectory, cancellationToken);
                mutationStarted = true;
                progress.Report(SetupProgressCode.RemoveLegacyRegistration);
                await platform.RemoveTrayStartupAsync(cancellationToken);
                await platform.RemoveSessionAgentStartupAsync(cancellationToken);
                await platform.RemoveStartMenuShortcutAsync(cancellationToken);
                await platform.RemoveUninstallShortcutAsync(cancellationToken);
                await platform.RemoveUninstallRegistrationAsync(cancellationToken);
                progress.Report(SetupProgressCode.StopServiceForReplacement);
                await platform.PrepareServiceForInstallAsync(cancellationToken);
                if (transaction is SetupNativePackageTransaction preparedNative) { preparedNative.ObservePredecessorTransition(platform.ServiceTransition); }
                progress.Report(SetupProgressCode.StopTrayAndSessionAgent);
                await platform.StopTrayAsync(cancellationToken);
                await platform.StopSessionAgentAsync(cancellationToken);
                progress.Report(SetupProgressCode.RemoveDynamicLighting);
                await platform.RemoveDynamicLightingIdentityAsync(cancellationToken);
                await transaction.ActivateAsync(cancellationToken);
                if (!invocation.BundleManaged)
                {
                    progress.Report(SetupProgressCode.WriteStandaloneUninstaller);
                    await platform.InstallUninstallerAsync(cancellationToken);
                }
                progress.Report(SetupProgressCode.InstallService);
                await platform.InstallServiceAsync(cancellationToken);
                progress.Report(SetupProgressCode.VerifyServiceHealth);
                if (transaction is SetupNativePackageTransaction native)
                {
                    await native.VerifyReadinessAsync(cancellationToken);
                }
                else
                {
                    await platform.VerifyServiceHealthAsync(cancellationToken);
                }
                progress.Report(SetupProgressCode.CreateShortcuts);
                await platform.InstallSessionAgentStartupAsync(cancellationToken);
                await platform.InstallStartMenuShortcutAsync(cancellationToken);
                if (!invocation.BundleManaged)
                {
                    await platform.InstallUninstallShortcutAsync(cancellationToken);
                    await platform.InstallUninstallRegistrationAsync(cancellationToken);
                }
                await platform.InstallTrayStartupAsync(cancellationToken);
                if (invocation.BundleManaged)
                {
                    progress.Report(SetupProgressCode.WriteBundleOwnership);
                    await platform.InstallBundleOwnershipAsync(cancellationToken);
                }
                await transaction.CommitAsync(cancellationToken);
                WriteCommitWarningNoThrow(transaction.CommitWarning);
                return rebootRequired ? 3010 : 0;
            }
            // That failure is a finished step that names the next one, so it is
            // reported as it is. There is no working version to restore.
            catch (Exception failure) when (failure is not SetupNativeRecordsClosedException)
            {
                List<Exception> recoveryFailures = [];
                using CancellationTokenSource recoveryTimeout = new(RecoveryTimeout, clock);
                CancellationToken recoveryToken = recoveryTimeout.Token;
                if (mutationStarted && transaction is SetupNativePackageTransaction observedNative) { observedNative.ObservePredecessorTransition(platform.ServiceTransition); }
                // First, and also when the files cannot be brought back: Burn
                // rolls a failed bundle back with that bundle's uninstall, which
                // removes everything while the marker names this bundle.
                if (mutationStarted && invocation.BundleManaged)
                {
                    await RecoverAsync(
                        () => priorLifecycle?.BundleOwnership is { } prior
                            ? platform.RestoreBundleOwnershipAsync(prior, recoveryToken)
                            : platform.RemoveBundleOwnershipAsync(recoveryToken),
                        recoveryFailures);
                }
                if (transaction is SetupNativePackageTransaction { RequiresExplicitNativeRecovery: true }
                    || mutationStarted && !MayRestoreInstalledService)
                {
                    try { (transaction as SetupNativePackageTransaction)?.RecordUnresolvedFailure(); }
                    catch (Exception publicationFailure) { throw new AggregateException(failure, publicationFailure); }
                    // Until the new files go in, nothing but the retired version is installed.
                    bool nothingCanStart = platform.ServiceTransition == SetupServiceTransition.NativeRetired
                        && !transaction.IsActivated && priorLifecycle?.Service.Existed == true;
                    throw new NativeRecoveryException(NativeRecoveryReason.PreStartTransitionInterrupted,
                        (nothingCanStart ? "Setup did not finish, and the installed version of OpenBlade can no longer start. "
                            : "Setup did not finish, and OpenBlade may be stopped. Setup kept its files and records, because it could not confirm that the installed version can run again. ")
                        + $"Restart the computer, then run this installer again. Reason: {failure.Message}",
                        recoveryFailures.Count == 0 ? failure : new AggregateException([failure, .. recoveryFailures]));
                }
                progress.Report(SetupProgressCode.RestorePreviousState);
                if (mutationStarted)
                {
                    await RecoverAsync(
                        () => platform.RemoveTrayStartupAsync(recoveryToken),
                        recoveryFailures);
                    await RecoverAsync(
                        () => platform.RemoveSessionAgentStartupAsync(recoveryToken),
                        recoveryFailures);
                    await RecoverAsync(
                        () => platform.RemoveStartMenuShortcutAsync(recoveryToken),
                        recoveryFailures);
                    await RecoverAsync(
                        () => platform.RemoveUninstallShortcutAsync(recoveryToken),
                        recoveryFailures);
                    await RecoverAsync(
                        () => platform.RemoveUninstallRegistrationAsync(recoveryToken),
                        recoveryFailures);
                    await RecoverAsync(
                        () => platform.RemoveDynamicLightingIdentityAsync(recoveryToken),
                        recoveryFailures);
                }

                bool wasActivated = transaction.IsActivated;
                if (wasActivated)
                {
                    int failuresBeforeShutdown = recoveryFailures.Count;
                    // Establish process quiescence independently of registration
                    // deletion, which can fail even after the service has exited.
                    await RecoverAsync(() => platform.PrepareServiceForInstallAsync(recoveryToken), recoveryFailures);

                    await RecoverAsync(() => platform.StopTrayAsync(recoveryToken), recoveryFailures);
                    await RecoverAsync(() => platform.StopSessionAgentAsync(recoveryToken), recoveryFailures);
                    if (recoveryFailures.Count != failuresBeforeShutdown)
                    {
                        // A failed stop does not establish that the active tree can
                        // be renamed. Keep both payloads for explicit recovery and
                        // do not restart or restore registrations against either tree.
                        recoveryFailures.Add(CreateRepairRequiredFailure(transaction,
                            "Setup could not confirm that OpenBlade has stopped"));
                        throw new AggregateException([failure, .. recoveryFailures]);
                    }
                }

                List<Exception> rollbackFailures = [];
                await RecoverAsync(() => transaction.RollbackAsync(recoveryToken), rollbackFailures);
                // Then every file is back, and only a folder that nothing needs
                // is left, for example one that a guardian still protects. It
                // is reported, but the next run removes it.
                List<Exception> leftovers = transaction.IsRolledBack ? rollbackFailures : [];
                if (!transaction.IsRolledBack) { recoveryFailures.AddRange(rollbackFailures); }
                if (transaction.IsActivated)
                {
                    // Failed restoration may leave the failed new payload active
                    // or no active tree at all. Old lifecycle metadata is not valid
                    // until the transaction confirms that its old tree is restored.
                    recoveryFailures.Add(CreateRepairRequiredFailure(transaction,
                        "Setup could not put the previous version of OpenBlade back"));
                    throw new AggregateException([failure, .. recoveryFailures]);
                }
                if (transaction is SetupNativePackageTransaction { FencesManagedService: true } fenced && priorLifecycle?.Service is { Existed: true } stopped)
                {
                    // The managed Service refuses to start while this run's
                    // native epoch is open, so nothing that starts it is
                    // registered again. The previous installer knows nothing of
                    // the epoch; only this package's Setup closes it.
                    // First, because the graphical installer cuts the joined
                    // recovery failures and must not lose the next step.
                    recoveryFailures.Insert(0, new InvalidOperationException(
                        "Repair is needed. The previous OpenBlade files are back, but OpenBlade is stopped and its startup entries and shortcuts were not restored. "
                        + "Installing the previous version again does not fix this by itself. Run this installer again first."));
                    // Windows may already name the native image, which an
                    // ordinary Setup refuses. The managed Service gets its
                    // path back, without a start, when nothing used the image.
                    if (fenced.ProvedNeverStarted)
                    {
                        await RecoverAsync(
                            () => platform.RestoreServiceInstallStateAsync(stopped with { WasRunning = false }, recoveryToken),
                            recoveryFailures);
                    }
                    throw new AggregateException([failure, .. recoveryFailures]);
                }

                if (mutationStarted)
                {
                    if (priorLifecycle?.DynamicLightingIdentityRegistered == true)
                    {
                        await RecoverAsync(
                            () => platform.RestoreDynamicLightingIdentityAsync(recoveryToken),
                            recoveryFailures);
                    }

                    if (priorLifecycle is not null)
                    {
                        await RestoreStartupAsync(priorLifecycle.Startup, recoveryFailures, recoveryToken);
                    }

                    if (priorLifecycle?.Startup is { UninstallShortcutExisted: true })
                    {
                        await RecoverAsync(
                            () => platform.InstallUninstallShortcutAsync(recoveryToken),
                            recoveryFailures);
                    }

                    if (priorLifecycle?.Startup is { UninstallRegistrationExisted: true })
                    {
                        await RecoverAsync(
                            () => platform.InstallUninstallRegistrationAsync(recoveryToken),
                            recoveryFailures);
                    }

                    if (priorLifecycle?.Service is { Existed: true } priorService)
                    {
                        await RestoreServiceAsync(priorService, recoveryFailures);
                    }
                    else
                    {
                        await RecoverAsync(() => platform.RemoveServiceAsync(recoveryToken), recoveryFailures);
                    }
                }

                if (recoveryFailures.Count > 0)
                {
                    throw new SetupRestoreIncompleteException(failure, [.. recoveryFailures, .. leftovers]);
                }

                Exception? restoredVersion = null;
                if (mutationStarted && priorLifecycle?.Service is { Existed: true } restored
                    && (transaction is SetupNativePackageTransaction || restored.Kind == SetupServicePredecessorKind.Native))
                { restoredVersion = new SetupPreviousVersionRestoredException(failure, restored.WasRunning); }
                if (leftovers.Count > 0) { throw new AggregateException([restoredVersion ?? failure, .. leftovers]); }
                if (restoredVersion is not null) { throw restoredVersion; }
                ExceptionDispatchInfo.Capture(failure).Throw();
                throw new InvalidOperationException("Unreachable setup recovery path.");
            }
        }

        progress.Report(SetupProgressCode.ReadUninstallState);
        SetupInstallLifecycleState uninstallLifecycle =
            await platform.CaptureInstallLifecycleStateAsync(cancellationToken);
        ValidateBundleOwnershipSnapshot(uninstallLifecycle);
        if (invocation.RecoverOrphanedBundle && !uninstallLifecycle.BundleOwnershipExisted)
        {
            throw new InvalidOperationException(
                "No orphaned graphical-installer ownership marker was found.");
        }
        if (invocation.BundleManaged
            && uninstallLifecycle.BundleOwnershipExisted
            && !uninstallLifecycle.BundleOwnershipMatchesCurrentBuild)
        {
            ReportNothingRemoved("Another version of OpenBlade is installed, so this installer removed nothing.");
            return 0;
        }
        // Without a marker the bundle never finished an install, and Burn is
        // rolling it back. Only the command-line Setup writes the uninstall
        // entry, and a bundle removes it before it replaces any file, so with
        // that entry the installed version is not the bundle's. The folder an
        // interrupted run kept may be the only copy of the previous version;
        // then the next Setup run decides. In both cases nothing is removed. A
        // request to remove the saved data comes from a user.
        if (command == SetupCommand.Uninstall
            && invocation.BundleManaged
            && !uninstallLifecycle.BundleOwnershipExisted
            && (uninstallLifecycle.Startup.UninstallRegistrationExisted || platform.HoldsReplacedVersion()))
        {
            ReportNothingRemoved("This installation did not finish, and the OpenBlade files on this computer were kept. "
                + "If OpenBlade does not start, run an OpenBlade installer again.");
            return 0;
        }
        if (uninstallLifecycle.BundleOwnershipExisted
            && !invocation.BundleManaged
            && !invocation.RecoverOrphanedBundle)
        {
            throw new InvalidOperationException(
                "This OpenBlade installation is managed by the graphical installer. "
                + "Use Windows Installed apps or OpenBlade-Setup.exe to remove it.");
        }
        // The user agreed to this move, and the removal would take away what it
        // still needs. It also removes a native Service.
        if (await platform.FinishRecordsAsideAsync(cancellationToken))
        { uninstallLifecycle = await platform.CaptureInstallLifecycleStateAsync(cancellationToken); }
        // After the superseded bundle above, which a newer native bundle runs
        // to remove the managed one it replaced.
        if (uninstallLifecycle.Service.Kind == SetupServicePredecessorKind.UnopenedNative)
        {
            throw new InvalidOperationException(
                "This installer cannot remove the installed version of OpenBlade. Nothing was changed. "
                + "To remove OpenBlade, use the installer of the installed version.");
        }
        await platform.RequireNoStrandedGuardianAsync(cancellationToken);
        try
        {
            progress.Report(SetupProgressCode.RemoveShortcuts);
            await platform.RemoveTrayStartupAsync(cancellationToken);
            await platform.RemoveSessionAgentStartupAsync(cancellationToken);
            await platform.RemoveStartMenuShortcutAsync(cancellationToken);
            progress.Report(SetupProgressCode.RemoveService);
            await platform.RemoveServiceAsync(cancellationToken);
        }
        catch (Exception failure) when (MayRestoreInstalledService)
        {
            progress.Report(SetupProgressCode.RestoreRegistrationState);
            List<Exception> recoveryFailures = [];
            using CancellationTokenSource recoveryTimeout = new(RecoveryTimeout, clock);
            await RestoreStartupAsync(uninstallLifecycle.Startup, recoveryFailures, recoveryTimeout.Token);
            if (!uninstallLifecycle.Service.Existed && recoveryFailures.Count == 0) { throw; }
            if (uninstallLifecycle.Service.Existed)
            {
                await RestoreServiceAsync(uninstallLifecycle.Service, recoveryFailures);
            }

            if (recoveryFailures.Count > 0)
            {
                throw new SetupRestoreIncompleteException(failure, recoveryFailures);
            }

            throw new SetupUninstallRefusedException(failure, uninstallLifecycle.Service.WasRunning);
        }
        catch (Exception failure)
        {
            throw new InvalidOperationException("Setup did not finish removing OpenBlade, and OpenBlade "
                + (platform.ServiceTransition == SetupServiceTransition.NativeRetired ? "can no longer start" : "may be stopped")
                + $". Restart the computer, then remove OpenBlade again. Reason: {failure.Message}", failure);
        }
        progress.Report(SetupProgressCode.StopTrayAndSessionAgent);
        await platform.StopTrayAsync(cancellationToken);
        await platform.StopSessionAgentAsync(cancellationToken);
        try
        {
            // A later installation must not find the request. Burn also runs this
            // for an install that was refused, and that one leaves it open.
            if (command != SetupCommand.Uninstall || !invocation.BundleManaged || uninstallLifecycle.BundleOwnershipExisted)
            { await platform.TakeBackRecordsRequestAsync(cancellationToken); }
            progress.Report(SetupProgressCode.RemoveDynamicLightingAndOwnership);
            await platform.RemoveDynamicLightingIdentityAsync(cancellationToken);
            await platform.RemoveUninstallShortcutAsync(cancellationToken);
            await platform.RemoveUninstallRegistrationAsync(cancellationToken);
            if (invocation.BundleManaged || invocation.RecoverOrphanedBundle)
            {
                await platform.RemoveBundleOwnershipAsync(cancellationToken);
            }
            progress.Report(SetupProgressCode.RemoveProgramFiles);
            await platform.RemoveBinariesAsync(cancellationToken);
        }
        catch (Exception failure)
        {
            progress.Report(SetupProgressCode.RestoreRegistrationState);
            List<Exception> recoveryFailures = [];
            using CancellationTokenSource recoveryTimeout = new(TimeSpan.FromSeconds(30));
            if (uninstallLifecycle.DynamicLightingIdentityRegistered)
            {
                await RecoverAsync(
                    () => platform.RestoreDynamicLightingIdentityAsync(recoveryTimeout.Token),
                    recoveryFailures);
            }

            if (uninstallLifecycle.Startup.UninstallShortcutExisted)
            {
                await RecoverAsync(
                    () => platform.InstallUninstallShortcutAsync(recoveryTimeout.Token),
                    recoveryFailures);
            }

            if (uninstallLifecycle.Startup.UninstallRegistrationExisted)
            {
                await RecoverAsync(
                    () => platform.InstallUninstallRegistrationAsync(recoveryTimeout.Token),
                    recoveryFailures);
            }

            if ((invocation.BundleManaged || invocation.RecoverOrphanedBundle)
                && uninstallLifecycle.BundleOwnershipExisted)
            {
                await RecoverAsync(
                    () => platform.RestoreBundleOwnershipAsync(
                        uninstallLifecycle.BundleOwnership!,
                        recoveryTimeout.Token),
                    recoveryFailures);
            }

            if (recoveryFailures.Count > 0)
            {
                throw new AggregateException([failure, .. recoveryFailures]);
            }

            ExceptionDispatchInfo.Capture(failure).Throw();
            throw new InvalidOperationException("Unreachable uninstall recovery path.");
        }

        if (command == SetupCommand.UninstallAndPurge)
        {
            progress.Report(SetupProgressCode.RemoveSavedData);
            await platform.RemoveDataAsync(cancellationToken);
        }

        return 0;
    }

    // Callers do this before they start the Service again, which can take long
    // and fail. Windows starts the Service with the next restart in any case,
    // but only Setup puts these back.
    private async Task RestoreStartupAsync(SetupStartupInstallState prior, List<Exception> failures, CancellationToken cancellationToken)
    {
        await RecoverAsync(() => platform.RestoreSessionAgentStartupAsync(prior.SessionAgent, cancellationToken), failures);
        await RecoverAsync(() => platform.RestoreTrayStartupAsync(prior.Tray, cancellationToken), failures);
        if (prior.StartMenuShortcutExisted)
        {
            await RecoverAsync(() => platform.InstallStartMenuShortcutAsync(cancellationToken), failures);
        }
    }

    // The last step. Its time does not depend on what the others left over.
    private async Task RestoreServiceAsync(SetupServiceInstallState prior, List<Exception> failures)
    {
        using CancellationTokenSource timeout = new(ServiceRestorationTimeout, clock);
        await RecoverAsync(() => platform.RestoreServiceInstallStateAsync(prior, timeout.Token), failures);
    }

    private static InvalidOperationException CreateRepairRequiredFailure(
        ISetupPayloadTransaction transaction,
        string reason) =>
        new($"{reason}. Its files were kept, but its service and startup entries were not restored. "
            + "Restart the computer, then run this installer again. "
            + $"Recovery details: {transaction.RecoveryDetails?.ToString() ?? "unavailable"}.");

    private static async Task RecoverAsync(Func<Task> recovery, List<Exception> failures)
    {
        try
        {
            await recovery();
        }
        // Only the time limits above cancel a recovery.
        catch (OperationCanceledException exception)
        {
            failures.Add(new TimeoutException("Setup ran out of time while it put OpenBlade back.", exception));
        }
        catch (Exception exception)
        {
            failures.Add(exception);
        }
    }

    private static void ValidateBundleOwnershipSnapshot(
        SetupInstallLifecycleState lifecycle)
    {
        bool hasSnapshot = lifecycle.BundleOwnership is not null;
        if (lifecycle.BundleOwnershipExisted != hasSnapshot
            || lifecycle.BundleOwnership is { IsWellFormed: false })
        {
            throw new InvalidOperationException(
                "The graphical-installer ownership marker could not be captured safely.");
        }
    }

    // Burn discards the console output of a package and keeps its log.
    private static void ReportNothingRemoved(string message)
    {
        Trace.TraceInformation(message);
        Console.WriteLine(message);
    }

    private static void WriteCommitWarningNoThrow(string? warning)
    {
        if (string.IsNullOrWhiteSpace(warning))
        {
            return;
        }

        try
        {
            Console.Error.WriteLine(warning);
        }
        catch
        {
            // Reporting after the commit point must never enter payload or lifecycle recovery.
        }
    }
}
