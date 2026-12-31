using OpenBlade.Contracts;
using OpenBlade.Core.Native;
using OpenBlade.Protocol;

namespace OpenBlade.Service;

// The set-aside hold in the runtime. It closes writes for now; it does not say
// that a write is in doubt. A gate that asks "may I write?" asks the Closed
// members below. A gate that asks "is a write unresolved?", like the one that
// fences Fan Stop, asks the owners of such writes and does not see the hold.
// SetAsideHeldDeviceProvider is all the other paths can reach. Only the two
// user actions in this file use the real provider.
public sealed partial class ServiceControlRuntime
{
    private const string SetAsideEnded = "OpenBlade can control this laptop again. Use the controls as usual.";
    private const string SetAsideEndedUnapplied =
        "OpenBlade can control this laptop again, but not all of your settings were applied. Check your settings and choose again any that did not apply.";
    private const string SetAsideFansUnread =
        "OpenBlade cannot read the fans. Save your work and shut down if the laptop gets hot.";
    private readonly string? setAsideReleasePath;
    private volatile SetAsideHold? setAsideHold;
    // The real provider while the hold stands.
    private IVerifiedBladeDeviceProvider? heldProvider;
    // Set fans to Automatic may have reached the laptop and was not confirmed.
    private bool setAsideFansUncertain;

    private bool SetAsideStands => setAsideHold?.Stands == true;

    // Every published status carries it, so the app shows it for as long as the hold
    // stands and not longer. It takes no part in any admission.
    private ControlsOffReason SetAsideControlsOffReason => SetAsideStands ? ControlsOffReason.RecordsSetAside : ControlsOffReason.None;

    private bool LaptopWritesClosed => SetAsideStands || laptopControlExecutor.RequiresReconciliation;
    // An unread request refuses the two actions as well, so it comes first: the
    // hold's own text names them.
    private string LaptopWritesClosedMessage => SetAsideStands && !laptopControlExecutor.RequiresReconciliation
        ? SetAsideHold.Message : laptopControlExecutor.PendingMessage;
    private bool WritesClosed(DeviceSubsystem subsystem, bool throughHold = false) =>
        SetAsideStands && !throughHold || pendingWriteConfirmations.Blocks(subsystem);
    // The status blocks every write while the hold stands. For an action that
    // passes through it, only a write in doubt counts.
    private bool WritesBlockedFor(ServiceStatusSnapshot current, bool throughHold) =>
        throughHold ? HasWriteUncertaintyOwner(current) : current.WritesBlocked;

    // Runs once, before anything else uses the provider.
    private bool AdoptSetAsideHold()
    {
        if (NativeHandbackState.SetAside is not { } note) { return false; }
        if (SetAsideHold.Open(note, setAsideReleasePath
            ?? throw new InvalidOperationException("The set-aside hold has no place to record its end.")) is not { } hold)
        { return false; }
        setAsideHold = hold;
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
            if (refused is not null) { return refused; }
            async Task<ConfirmedDeviceState> ReadFansAsync(CancellationToken readToken)
            {
                ConfirmedDeviceState state = await device!.ReadStateAsync(readToken).ConfigureAwait(false);
                return state.Fans is null ? throw new InvalidDataException(SetAsideFansUnread) : state;
            }
            static DesiredDeviceState Automatic(DesiredDeviceState desired) => desired with
            {
                Fans = new(FanMode.Automatic, SettingValueSource.TemporaryOverride),
                FanControl = FanControlSettings.Default,
            };
            DesiredDeviceState expected = Automatic(ResolveHardwareDesired(GetStatus().ConfirmedState ?? UnknownConfirmedState));
            var coordinator = new ControlCoordinator(device!, ReadFansAsync, singleAttemptFanWrites: true,
                fanWriteBlockReason: () => ScopedThermalWriteBlockReason(
                    expected, Automatic, stillControlsSession, [DeviceSubsystem.Fans], throughHold: true));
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
    // reads first and never repeats that change. If a change is doubtful, the ordinary
    // confirmation rules hold it. Storing the end afterwards would hide changes
    // that were sent behind a hold, and the next click would send them again.
    //
    // Once the end is stored, a cancelled request no longer stops the settings, only
    // the Service's own stop does. Over the pipe the two are the same: a client that
    // goes away cancels nothing. Settings that then fail wait for the user while this
    // Service runs. The stored end stands, so after a clean stop the next start applies the saved
    // settings as every start does.
    public async Task<ControlOperationResult> ApplySettingsAfterSetAsideAsync(
        Func<bool> stillControlsSession, CancellationToken token, CancellationToken serviceStop)
    {
        EnsureInitialized();
        ArgumentNullException.ThrowIfNull(stillControlsSession);
        await operationGate.WaitAsync(token).ConfigureAwait(false);
        try
        {
            (ControlOperationResult? refused, IBladeDevice? device, PowerSource powerSource) =
                await AdmitSetAsideActionAsync(DeviceSubsystem.Performance, stillControlsSession, token).ConfigureAwait(false);
            if (refused is not null) { return refused; }
            // A whole profile follows, so it needs a known power source and the user's own settings.
            if (powerSource == PowerSource.ExternalUnknown)
            {
                return RecordSetAsideResult(new(ControlOperationStatus.Blocked,
                    "OpenBlade could not verify the power source. Nothing was changed."));
            }
            if (userConfigurationRepository is not null
                && (Volatile.Read(ref activeUserSid) is null || Volatile.Read(ref activeUserActivationIncomplete)))
            { return RecordSetAsideResult(new(ControlOperationStatus.Blocked, "OpenBlade has not loaded your settings yet.")); }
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

            return RecordSetAsideResult(await ApplyReleasedSettingsAsync(powerSource, stillControlsSession, serviceStop).ConfigureAwait(false));
        }
        finally
        {
            operationGate.Release();
        }
    }

    // The transition of an Apply whose end is stored. Whatever happens here, the
    // hold is over. The startup reconciliation, the continuation and the lighting
    // restore of this run, which would apply the rest a moment later, end with it.
    private async Task<ControlOperationResult> ApplyReleasedSettingsAsync(
        PowerSource powerSource, Func<bool> stillControlsSession, CancellationToken serviceStop)
    {
        ServiceTransitionApplicationOutcome applied;
        try
        {
            // First, so that a failed read does not leave the power source for a later observation to act on.
            _ = ChangePowerSourceCore(powerSource);
            await ObserveCoreAsync(powerSource, powerSourceConfirmed: true, LiveReadingSensors.None,
                batteryPowerFlowMilliwatts: null, serviceStop).ConfigureAwait(false);
            applied = await ApplyFullTransitionAsync(powerSource, serviceStop,
                preserveObservedExternalChanges: false, stillControlsSession: stillControlsSession).ConfigureAwait(false);
        }
        catch (Exception error) when (error is not NativeComponentException && !serviceStop.IsCancellationRequested)
        {
            applied = ServiceTransitionApplicationOutcome.Interrupted(error.Message);
        }
        finally
        {
            startupProfileReconciliationPending = false;
        }
        // A control this laptop does not offer owes nothing, and neither does lighting that
        // the user gave to Windows. One that is offered and could not be read stays a failure.
        DeviceCapabilities? capabilities = applied.Subsystems?.Capabilities;
        applied = applied.OwedOnly(subsystem => SavedSettingsScope.Offers(capabilities, subsystem) != false
            && !(subsystem == DeviceSubsystem.Lighting && IsKeyboardLightingDelegated));
        pendingTransitionContinuation = null;
        if (applied.Subsystems?.Results.Lighting.Status is not (ControlResultStatus.Applied or ControlResultStatus.Unchanged))
        {
            pendingLightingRestore = null;
            pendingLightingRestoreFromLifecycle = false;
        }
        if (applied.FullyApplied) { return applied.ToOperationResult(); }
        return new(ControlOperationStatus.Failed, $"{SetAsideEndedUnapplied} {WithoutPromises(applied)}");
    }

    // The ordinary answers for low power and for HyperBoost promise the rest for
    // later. After a failed Apply nothing follows, so they only say what happened.
    private string WithoutPromises(ServiceTransitionApplicationOutcome applied)
    {
        if (lowPowerGate.IsActive) { return "The laptop is going to sleep or shutting down."; }
        bool? hyperBoost = GetStatus().ConfirmedState?.HyperBoostActive;
        if (hyperBoost == false || applied.Subsystems?.Results is not
            { Performance: { Status: ControlResultStatus.Blocked } performance, Fans: { Status: ControlResultStatus.Blocked } fans })
        { return applied.Message; }
        return applied.Message.Replace(performance.Message, hyperBoost == true
                ? "HyperBoost is on, so the performance mode and the fans were not changed."
                : "OpenBlade could not check whether HyperBoost is on, so the performance mode and the fans were not changed.", StringComparison.Ordinal)
            .Replace($" {fans.Message}", "", StringComparison.Ordinal);
    }

    // The admission of any change the user asks for, against the real provider,
    // plus what both actions add to it.
    private async Task<(ControlOperationResult? Refused, IBladeDevice? Device, PowerSource PowerSource)> AdmitSetAsideActionAsync(
        DeviceSubsystem subsystem, Func<bool>? stillControlsSession, CancellationToken token)
    {
        (ControlOperationResult?, IBladeDevice?, PowerSource) Refuse(string message) =>
            (RecordSetAsideResult(new(ControlOperationStatus.Blocked, message)), null, PowerSource.ExternalUnknown);
        if (!SetAsideStands) { return Refuse(SetAsideEnded); }
        if (RefuseUserRequest(subsystem, stillControlsSession) is { } request) { return (request, null, PowerSource.ExternalUnknown); }
        (ControlOperationResult? refused, PowerSource powerSource) =
            await AdmitUserChangeAsync(subsystem, stillControlsSession, token, throughHold: true).ConfigureAwait(false);
        if (refused is not null) { return (refused, null, powerSource); }
        if (SetAsideActionBlockReason(stillControlsSession) is { } reason) { return Refuse(reason); }
        await ReconcilePendingLaptopControlsAsync(token).ConfigureAwait(false);
        if (RefuseApply(subsystem, powerSource, ScopedThermalAuthorityPurpose.OrdinaryConfigurationIntent,
            stillControlsSession, throughHold: true) is { } apply)
        { return (RecordSetAsideResult(apply), null, powerSource); }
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
