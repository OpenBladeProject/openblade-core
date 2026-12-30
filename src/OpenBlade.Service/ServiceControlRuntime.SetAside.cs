using OpenBlade.Contracts;
using OpenBlade.Core.Native;
using OpenBlade.Protocol;

namespace OpenBlade.Service;

// The set-aside hold in the runtime. The gates that block writes while a
// laptop-control request or a confirmation is unread block them here too, and
// SetAsideHeldDeviceProvider is all the other paths can reach. Only the two
// user actions in this file use the real provider.
public sealed partial class ServiceControlRuntime
{
    private const string SetAsideEnded = "OpenBlade has applied your settings in the meantime. Try again.";
    private const string SetAsideFansUnread =
        "OpenBlade cannot read the fans. Save your work and shut down if the laptop gets hot.";
    private readonly string? setAsideReleasePath;
    private volatile SetAsideHold? setAsideHold;
    // The real provider while the hold stands.
    private IVerifiedBladeDeviceProvider? heldProvider;
    // Set fans to Automatic may have reached the laptop and was not confirmed.
    private bool setAsideFansUncertain;

    private bool SetAsideStands => setAsideHold?.Stands == true;

    // Runs once, before anything else uses the provider.
    private bool AdoptSetAsideHold()
    {
        if (NativeHandbackState.SetAside is not { } note) { return false; }
        if (SetAsideHold.Open(note, setAsideReleasePath
            ?? throw new InvalidOperationException("The set-aside hold has no place to record its end.")) is not { } hold)
        { return false; }
        setAsideHold = hold;
        laptopControlExecutor.Hold = hold;
        pendingWriteConfirmations.Hold = hold;
        heldProvider = deviceProvider;
        deviceProvider = new SetAsideHeldDeviceProvider(heldProvider);
        history.RecordSummary(ControlOperationStatus.Blocked, SetAsideHold.Message);
        return true;
    }

    // The user's "Set fans to Automatic": the existing command after a fresh
    // read, and nothing else. It is not stored as a setting and the hold stays.
    private async Task<ControlOperationResult> SetHeldFansToAutomaticAsync(Func<bool>? stillControlsSession, CancellationToken token)
    {
        EnsureInitialized();
        await operationGate.WaitAsync(token).ConfigureAwait(false);
        try
        {
            (ControlOperationResult? refused, IBladeDevice? device, PowerSource powerSource) =
                await AdmitSetAsideActionAsync(DeviceSubsystem.Fans, stillControlsSession, token).ConfigureAwait(false);
            if (refused is not null) { return RecordSetAsideResult(refused); }
            async Task<ConfirmedDeviceState> ReadFansAsync(CancellationToken readToken)
            {
                ConfirmedDeviceState state = await device!.ReadStateAsync(readToken).ConfigureAwait(false);
                return state.Fans is null ? throw new InvalidDataException(SetAsideFansUnread) : state;
            }
            var coordinator = new ControlCoordinator(device!, ReadFansAsync, singleAttemptFanWrites: true,
                fanWriteBlockReason: () => SetAsideActionBlockReason(stillControlsSession));
            ScopedApplyOutcome outcome;
            try
            {
                outcome = await coordinator.ApplyRecoveryFanControlOutcomeAsync(FanControlSettings.Default, token).ConfigureAwait(false);
            }
            catch (WriteAuthorityLostException lost)
            {
                return RecordSetAsideResult(new(ControlOperationStatus.Blocked, lost.Message));
            }
            catch (IntentionalWriteCanceledException)
            {
                setAsideFansUncertain = true;
                throw;
            }
            // A click after a doubtful one reads first, like this one did.
            setAsideFansUncertain = outcome.WriteAttempted
                ? !outcome.ReadbackMatched
                : setAsideFansUncertain && !outcome.ReadbackMatched;
            ControlOperationResult result = outcome switch
            {
                { ReadbackMatched: true } => new(ControlOperationStatus.Applied, "The fans are set to Automatic."),
                { WriteAttempted: true } => new(ControlOperationStatus.Failed,
                    $"OpenBlade could not confirm that the fans are set to Automatic. {outcome.Result.Message}"),
                { DeviceAccessFailed: true } => new(ControlOperationStatus.Failed, SetAsideFansUnread),
                _ => new(ControlOperationStatus.Blocked, outcome.Result.Message),
            };
            // Reads only: the hold still stands.
            await ObserveCoreAsync(PowerSourceForStatus(powerSource), powerSource != PowerSource.ExternalUnknown,
                LiveReadingSensors.None, batteryPowerFlowMilliwatts: null, token).ConfigureAwait(false);
            return RecordSetAsideResult(result);
        }
        finally
        {
            operationGate.Release();
        }
    }

    // The user's "Apply my settings". It ends the hold for good and applies the
    // saved settings once, as any other transition the user starts.
    //
    // The end is stored before the first change is sent. If OpenBlade stops
    // after that, the next start is what it is after any interrupted change: it
    // reads first and sends nothing again. If a change is doubtful, the ordinary
    // confirmation rules hold it. Storing the end afterwards would hide changes
    // that were sent behind a hold, and the next click would send them again.
    internal async Task<ControlOperationResult> ApplySettingsAfterSetAsideAsync(Func<bool> stillControlsSession, CancellationToken token)
    {
        EnsureInitialized();
        ArgumentNullException.ThrowIfNull(stillControlsSession);
        await operationGate.WaitAsync(token).ConfigureAwait(false);
        try
        {
            (ControlOperationResult? refused, IBladeDevice? device, PowerSource powerSource) =
                await AdmitSetAsideActionAsync(subsystem: null, stillControlsSession, token).ConfigureAwait(false);
            if (refused is not null) { return RecordSetAsideResult(refused); }
            if (!ConfigurationIsAdmitted || userConfigurationRepository is not null
                && (Volatile.Read(ref activeUserSid) is null || Volatile.Read(ref activeUserActivationIncomplete)))
            { return RecordSetAsideResult(new(ControlOperationStatus.Blocked, "OpenBlade has not loaded your settings yet.")); }
            await ReconcilePendingLaptopControlsAsync(token, device).ConfigureAwait(false);
            if (laptopControlExecutor.HasUnreadRequests)
            {
                return RecordSetAsideResult(new(ControlOperationStatus.Blocked,
                    "OpenBlade must read an earlier laptop-control change first. Nothing was changed."));
            }
            ConfirmedDeviceState observed;
            try { observed = await ReadObservedStateAsync(device!, token).ConfigureAwait(false); }
            catch (OperationCanceledException) when (token.IsCancellationRequested) { throw; }
            catch (Exception error) when (error is not NativeComponentException)
            {
                return RecordSetAsideResult(new(ControlOperationStatus.Failed,
                    $"OpenBlade cannot read the laptop, so nothing was changed. {error.Message}"));
            }
            if (setAsideFansUncertain && observed.Fans is null)
            { return RecordSetAsideResult(new(ControlOperationStatus.Failed, SetAsideFansUnread)); }
            if (SetAsideActionBlockReason(stillControlsSession) is { } changed)
            { return RecordSetAsideResult(new(ControlOperationStatus.Blocked, changed)); }

            try { await setAsideHold!.ReleaseAsync().ConfigureAwait(false); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                return RecordSetAsideResult(new(ControlOperationStatus.Failed,
                    $"OpenBlade could not save that you applied your settings, so nothing was changed. {error.Message}"));
            }
            deviceProvider = heldProvider!;
            heldProvider = null;
            setAsideFansUncertain = false;
            experimentalLightingResumeAwaitingRequest = false;

            await ObserveCoreAsync(powerSource, powerSourceConfirmed: true, LiveReadingSensors.None,
                batteryPowerFlowMilliwatts: null, token).ConfigureAwait(false);
            _ = ChangePowerSourceCore(powerSource);
            ServiceTransitionApplicationOutcome applied = await ApplyFullTransitionAsync(powerSource, token,
                preserveObservedExternalChanges: false, stillControlsSession: stillControlsSession).ConfigureAwait(false);
            CompleteStartupProfileReconciliation();
            return RecordSetAsideResult(applied.ToOperationResult());
        }
        finally
        {
            operationGate.Release();
        }
    }

    // The ordinary admission of a user's change, against the real provider. A
    // null subsystem needs a known power source, because a whole profile follows.
    private async Task<(ControlOperationResult? Refused, IBladeDevice? Device, PowerSource PowerSource)> AdmitSetAsideActionAsync(
        DeviceSubsystem? subsystem, Func<bool>? stillControlsSession, CancellationToken token)
    {
        static (ControlOperationResult?, IBladeDevice?, PowerSource) Refuse(string message) =>
            (new(ControlOperationStatus.Blocked, message), null, PowerSource.ExternalUnknown);
        if (!SetAsideStands) { return Refuse(SetAsideEnded); }
        PowerSource powerSource = await ResolveCurrentPowerSourceAsync(token).ConfigureAwait(false);
        RefreshControllerPresenceCore(token);
        if (SetAsideActionBlockReason(stillControlsSession) is { } reason) { return Refuse(reason); }
        if (powerSource == PowerSource.ExternalUnknown
            && (subsystem is not { } only || !FreshUnclassifiedExternalControlIsAdmitted(only)))
        { return Refuse("OpenBlade could not verify the power source. Nothing was changed."); }
        return heldProvider!.TryGetVerifiedDevice(out IBladeDevice device)
            ? (null, device, powerSource)
            : Refuse("OpenBlade could not verify the laptop. Nothing was changed.");
    }

    private string? SetAsideActionBlockReason(Func<bool>? stillControlsSession) =>
        stillControlsSession?.Invoke() == false ? "The active Windows session changed. Nothing was changed."
        : lowPowerGate.IsActive || thermalConvergenceShutdown ? "The laptop is going to sleep or shutting down. Nothing was changed."
        : FanControllerAdmissionUnsafe(GetStatus()) ? "Another Razer controller is running or could not be checked. Nothing was changed."
        : fanStopController.BlocksOrdinaryThermalWrites ? "Fan Stop has not finished. Nothing was changed."
        : heldProvider?.IsExperimentalWritesPaused == true ? "Controls are paused. Resume them first."
        : null;

    private ControlOperationResult RecordSetAsideResult(ControlOperationResult result)
    {
        history.RecordSummary(result.Status, result.Message);
        PublishIfChanged(GetStatus() with { Message = result.Message });
        return result;
    }
}
