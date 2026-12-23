using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal sealed record BrightnessRoundTripResult(
    byte BaselineRaw,
    byte TargetRaw,
    byte AppliedRaw,
    byte RestoredRaw);

internal sealed class Rz090528BrightnessLightingFactory : IProductionLightingPortFactory
{
    private static readonly TimeSpan ExchangeTimeout = TimeSpan.FromSeconds(3);
    private static readonly TimeSpan DefaultCleanupDrainTimeout =
        TimeSpan.FromSeconds(5);

    private readonly Func<ValidationRunContext> createContext;
    private readonly IValidationActorFactory actorFactory;
    private readonly TimeProvider timeProvider;
    private readonly TimeSpan cleanupDrainTimeout;
    private readonly PendingDisposalRegistry pendingDisposals;
    private readonly bool staticEffectAdmitted;
    private readonly bool spectrumEffectAdmitted;
    private readonly bool allSynapseEffectsAdmitted;

    internal Rz090528BrightnessLightingFactory(
        Func<ValidationRunContext> createContext,
        IValidationActorFactory actorFactory,
        bool staticEffectAdmitted = false,
        bool spectrumEffectAdmitted = false,
        bool allSynapseEffectsAdmitted = false,
        TimeProvider? timeProvider = null,
        TimeSpan? cleanupDrainTimeout = null,
        PendingDisposalRegistry? pendingDisposals = null)
    {
        this.createContext = createContext;
        this.actorFactory = actorFactory;
        this.staticEffectAdmitted = staticEffectAdmitted;
        this.spectrumEffectAdmitted = spectrumEffectAdmitted;
        this.allSynapseEffectsAdmitted = allSynapseEffectsAdmitted;
        this.timeProvider = timeProvider ?? TimeProvider.System;
        this.cleanupDrainTimeout =
            cleanupDrainTimeout ?? DefaultCleanupDrainTimeout;
        RazerCommandSessionTimeout.Validate(this.cleanupDrainTimeout);
        this.pendingDisposals = pendingDisposals ?? PendingDisposalRegistry.Shared;
        Capabilities = Rz090528BrightnessLightingPort.CreateCapabilities(
            staticEffectAdmitted,
            spectrumEffectAdmitted,
            allSynapseEffectsAdmitted);
    }

    public DeviceCapabilities Capabilities { get; }

    public Task<HidSessionResult<IProductionLightingPort>> OpenAsync(
        CancellationToken cancellationToken) => OpenCoreAsync(null, cancellationToken);

    public Task<HidSessionResult<IProductionLightingPort>> OpenAsync(
        Func<bool> driverModeWriteAllowed,
        CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(driverModeWriteAllowed);
        return OpenCoreAsync(driverModeWriteAllowed, cancellationToken);
    }

    private async Task<HidSessionResult<IProductionLightingPort>> OpenCoreAsync(
        Func<bool>? driverModeWriteAllowed,
        CancellationToken cancellationToken)
    {
        if (driverModeWriteAllowed?.Invoke() == false)
        {
            return new(null, HidSessionFailureKind.ConflictBlocked);
        }
        if (cancellationToken.IsCancellationRequested)
        {
            return new(null, HidSessionFailureKind.Canceled);
        }

        ValidationRunContext context;
        try
        {
            context = createContext();
        }
        catch
        {
            return new(null, HidSessionFailureKind.NativeIoFailure);
        }

        HidSessionResult<ValidationActor> opened;
        try
        {
            opened = await actorFactory.OpenAsync(context).ConfigureAwait(false);
        }
        catch
        {
            return new(null, HidSessionFailureKind.NativeIoFailure);
        }

        if (opened.Value is not { } actor || opened.Failure is not null)
        {
            if (opened.Value is { } unexpected)
            {
                await unexpected.DisposeAsync().ConfigureAwait(false);
            }

            return new(null, opened.Failure ?? HidSessionFailureKind.NativeIoFailure)
            {
                Diagnostic = opened.Diagnostic,
            };
        }

        if (cancellationToken.IsCancellationRequested)
        {
            await actor.DisposeAsync().ConfigureAwait(false);
            return new(null, HidSessionFailureKind.Canceled);
        }

        return new(
            new Rz090528BrightnessLightingPort(
                actor,
                ExchangeTimeout,
                staticEffectAdmitted,
                spectrumEffectAdmitted,
                allSynapseEffectsAdmitted,
                timeProvider,
                cleanupDrainTimeout,
                pendingDisposals,
                driverModeWriteAllowed),
            null);
    }
}

internal sealed class Rz090528BrightnessLightingPort : IProductionLightingPort, ILightingRecoveryWriteAdmission
{
    private readonly LightingRecoveryWriteGate recoveryWriteGate = new();
    private byte? keyboardLayoutId;

    public void SetRecoveryWriteAdmission(Func<bool> admission) => recoveryWriteGate.Set(admission);

    private const byte StepPercent = 10;
    internal const byte LogoStorageSelector = 0x00;
    private readonly ValidationActor actor;
    private readonly IRazerCommandSession session;
    private readonly TimeSpan exchangeTimeout;
    private readonly SemaphoreSlim operationGate = new(1, 1);
    private readonly SemaphoreSlim featureIoGate = new(1, 1);
    private readonly SemaphoreSlim streamWake = new(0, 1);
    private readonly object effectSync = new();
    private RgbColor[]? keyboardMirrorFrame;
    private bool keyboardMirrorTransitionPending;
    private readonly object lifecycleSync = new();
    private readonly TimeProvider timeProvider;
    private readonly TimeSpan cleanupDrainTimeout;
    private readonly PendingDisposalRegistry pendingDisposals;
    private readonly Func<bool>? driverModeWriteAllowed;
    private IRz090528LightingEffect? activeEffect;
    private LightingSettings? lastDeliveredState;
    private CancellationTokenSource? streamCancellation;
    private Task? streamTask;
    private long effectStartedTimestamp;
    private LightingRendererOwnershipState ownershipState;
    private int nextTransaction = 1;
    private int driverModeRestoreOutcome;
    private bool ownsDriverMode;
    private bool driverModeReleaseUncertain;
    private bool closing;
    private Task<LightingRendererOwnershipState>? closeTask;
    private int disposed;

    internal Rz090528BrightnessLightingPort(
        ValidationActor actor,
        TimeSpan exchangeTimeout,
        bool staticEffectAdmitted = false,
        bool spectrumEffectAdmitted = false,
        bool allSynapseEffectsAdmitted = false,
        TimeProvider? timeProvider = null,
        TimeSpan? cleanupDrainTimeout = null,
        PendingDisposalRegistry? pendingDisposals = null,
        Func<bool>? driverModeWriteAllowed = null)
    {
        this.actor = actor;
        session = new RazerCommandSessionGate(
            actor.Session,
            Rz090528FeatureCommandGate.Shared);
        this.exchangeTimeout = exchangeTimeout;
        this.timeProvider = timeProvider ?? TimeProvider.System;
        this.cleanupDrainTimeout =
            cleanupDrainTimeout ?? TimeSpan.FromSeconds(5);
        RazerCommandSessionTimeout.Validate(this.cleanupDrainTimeout);
        this.pendingDisposals = pendingDisposals ?? PendingDisposalRegistry.Shared;
        this.driverModeWriteAllowed = driverModeWriteAllowed;
        Capabilities = CreateCapabilities(
            staticEffectAdmitted,
            spectrumEffectAdmitted,
            allSynapseEffectsAdmitted);
    }

    public DeviceCapabilities Capabilities { get; }

    public LightingRendererOwnershipState OwnershipState
    {
        get
        {
            lock (effectSync)
            {
                return ownershipState;
            }
        }
    }

    public DriverModeRestoreOutcome DriverModeRestoreOutcome =>
        (DriverModeRestoreOutcome)Volatile.Read(ref driverModeRestoreOutcome);

    internal static DeviceCapabilities CreateCapabilities(
        bool staticEffectAdmitted = false,
        bool spectrumEffectAdmitted = false,
        bool allSynapseEffectsAdmitted = false) => new(
        new HashSet<PerformancePreset>(),
        new HashSet<FanMode>(),
        CreateAdmittedEffects(
            staticEffectAdmitted,
            spectrumEffectAdmitted,
            allSynapseEffectsAdmitted),
        new HashSet<int>(),
        SupportsBatteryProtectionOff: false,
        SupportsTemporaryFullCharge: false)
        {
            SupportsKeyboardBrightness = true,
            SpecialKeyBindingsAccess = DeviceFeatureAccess.ReadWrite,
            WritableSpecialKeySlots =
            SpecialKeySlotSet.M1
            | SpecialKeySlotSet.M2
            | SpecialKeySlotSet.M3
            | SpecialKeySlotSet.M4
            | SpecialKeySlotSet.M5,
            LampArrayLightingAccess = DeviceFeatureAccess.ObservedOnly,
            ObservedLightingEffects = CreateObservedEffects(
                staticEffectAdmitted,
                spectrumEffectAdmitted,
                allSynapseEffectsAdmitted),
            LogoLightingModes = new HashSet<LogoLightingMode>(
            Enum.GetValues<LogoLightingMode>()),
            KeyboardLightingLayoutId = allSynapseEffectsAdmitted
                ? KeyboardLightingLayoutIds.Rz09_0528
                : null,
            SupportedLightingRefreshRates = new HashSet<LightingRefreshRate>
            {
                LightingRefreshRate.ThirtyHz,
            },
        };

    private static IReadOnlySet<LightingEffect> CreateAdmittedEffects(
        bool staticEffectAdmitted,
        bool spectrumEffectAdmitted,
        bool allSynapseEffectsAdmitted)
    {
        var effects = new HashSet<LightingEffect> { LightingEffect.Off };
        if (allSynapseEffectsAdmitted)
        {
            effects.UnionWith(
            [
                LightingEffect.Static,
                LightingEffect.Spectrum,
                LightingEffect.Breathing,
                LightingEffect.Reactive,
                LightingEffect.Tidal,
                LightingEffect.Starlight,
                LightingEffect.Wave,
                LightingEffect.Wheel,
                LightingEffect.Ripple,
                LightingEffect.AmbientAwareness,
                LightingEffect.AudioMeter,
                LightingEffect.Fire,
                LightingEffect.Sequence,
            ]);
            return effects;
        }

        if (staticEffectAdmitted)
        {
            effects.Add(LightingEffect.Static);
        }
        if (spectrumEffectAdmitted)
        {
            effects.Add(LightingEffect.Spectrum);
        }
        return effects;
    }

    private static IReadOnlySet<LightingEffect> CreateObservedEffects(
        bool staticEffectAdmitted,
        bool spectrumEffectAdmitted,
        bool allSynapseEffectsAdmitted)
    {
        var effects = new HashSet<LightingEffect>
        {
            LightingEffect.Starlight,
            LightingEffect.Ripple,
            LightingEffect.Tidal,
            LightingEffect.Wave,
            LightingEffect.Wheel,
        };
        if (allSynapseEffectsAdmitted)
        {
            effects.Clear();
            return effects;
        }
        if (!staticEffectAdmitted)
        {
            effects.Add(LightingEffect.Static);
        }
        if (!spectrumEffectAdmitted)
        {
            effects.Add(LightingEffect.Spectrum);
        }
        return effects;
    }

    public async Task EnsureDriverModeAsync(CancellationToken cancellationToken) =>
        _ = await MaintainDriverModeAsync(cancellationToken).ConfigureAwait(false);

    public async Task<bool?> MaintainDriverModeAsync(
        CancellationToken cancellationToken)
    {
        recoveryWriteGate.ThrowIfBlocked();
        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            RazerDeviceMode current = await QueryDeviceModeCoreAsync(cancellationToken)
                .ConfigureAwait(false);
            if (current == RazerDeviceMode.Driver)
            {
                return true;
            }

            // Normal mode breaks the claim that a one-shot matrix frame is still
            // displayed. Reacquiring Driver mode cannot verify or restore it;
            // leave restoration to the user's lighting ownership policy.
            if (CaptureOwnedEffectCore().Effect is { RequiresContinuousRendering: false })
            {
                ClearOwnedEffectCore(settings: null);
            }

            // Mark the transition as ours before submission so an indeterminate
            // reply still receives a conservative cleanup attempt.
            ownsDriverMode = true;
            try
            {
                await SetDeviceModeCoreAsync(
                    RazerDeviceMode.Driver,
                    cancellationToken).ConfigureAwait(false);
            }
            catch (BladeWriteException exception)
                when (exception.SubmissionState == WriteSubmissionState.KnownNotApplied)
            {
                ownsDriverMode = false;
                throw;
            }

            RazerDeviceMode confirmed = await QueryDeviceModeCoreAsync(cancellationToken)
                .ConfigureAwait(false);
            if (confirmed != RazerDeviceMode.Driver)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "PID 02C6 Driver mode did not match independent readback.");
            }

            return true;
        }
        finally
        {
            operationGate.Release();
        }
    }

    public Task<bool?> ReleaseDriverModeAsync(CancellationToken cancellationToken) =>
        ReleaseDriverModeCoreAsync(null, cancellationToken);

    public Task<bool?> ReleaseDriverModeForLowPowerAsync(
        Func<bool> stillSuspending,
        CancellationToken cancellationToken) =>
        ReleaseDriverModeCoreAsync(stillSuspending, cancellationToken);

    private async Task<bool?> ReleaseDriverModeCoreAsync(
        Func<bool>? stillSuspending,
        CancellationToken cancellationToken)
    {
        recoveryWriteGate.ThrowIfBlocked();
        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            if (stillSuspending is not null)
            {
                if (!stillSuspending())
                {
                    return null;
                }
                await StopStreamCoreAsync().ConfigureAwait(false);
                KeyboardLightingFrameStream.Clear(this);
            }
            RazerDeviceMode current = await QueryDeviceModeCoreAsync(cancellationToken)
                .ConfigureAwait(false);
            if (stillSuspending?.Invoke() == false)
            {
                return null;
            }
            if (current == RazerDeviceMode.Driver)
            {
                driverModeReleaseUncertain = true;
                try
                {
                    await SetDeviceModeCoreAsync(
                        RazerDeviceMode.Normal,
                        cancellationToken,
                        stillSuspending).ConfigureAwait(false);
                }
                catch (BladeWriteException error) when (error.SubmissionState == WriteSubmissionState.KnownNotApplied)
                {
                    driverModeReleaseUncertain = false;
                    throw;
                }
            }

            RazerDeviceMode confirmed = await QueryDeviceModeCoreAsync(cancellationToken)
                .ConfigureAwait(false);
            if (confirmed != RazerDeviceMode.Normal)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "PID 02C6 Normal mode did not match independent readback.");
            }

            ownsDriverMode = false;
            driverModeReleaseUncertain = false;
            return false;
        }
        finally
        {
            operationGate.Release();
        }
    }

    public async Task<bool?> ReadDriverModeAsync(
        CancellationToken cancellationToken)
    {
        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            return await QueryDeviceModeCoreAsync(cancellationToken).ConfigureAwait(false)
                == RazerDeviceMode.Driver;
        }
        finally
        {
            operationGate.Release();
        }
    }

    public async Task<LightingSettings?> ReadStateAsync(
        CancellationToken cancellationToken)
    {
        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            return await ReadStateCoreAsync(cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            operationGate.Release();
        }
    }

    private async Task<LightingSettings?> ReadStateCoreAsync(
        CancellationToken cancellationToken)
    {
        byte raw = await QueryRawCoreAsync(cancellationToken).ConfigureAwait(false);
        if (raw != 0)
        {
            return null;
        }

        if (OwnedRendererOffObservation.RequiresOffConfirmation(OwnershipState))
        {
            await Task.Delay(
                OwnedRendererOffObservation.OffConfirmationDelay,
                timeProvider,
                cancellationToken).ConfigureAwait(false);
            raw = await QueryRawCoreAsync(cancellationToken).ConfigureAwait(false);
            if (raw != 0)
            {
                return null;
            }
        }

        // While OpenBlade owns the renderer, only the second zero sample reaches
        // this destructive decision. Keeping the confirmation at the port
        // boundary also protects ordinary observations that overlap a power
        // transition before its lifecycle event is processed.
        await StopStreamCoreAsync().ConfigureAwait(false);
        ClearOwnedEffectCore(LightingSettingsFactory.Off());
        return LightingSettingsFactory.Off();
    }

    public async Task<LogoLightingMode?> ReadLogoStateAsync(
        CancellationToken cancellationToken) =>
        await ReadLogoCandidateStateAsync(cancellationToken).ConfigureAwait(false);

    internal async Task<LogoLightingMode> ReadLogoCandidateStateAsync(
        CancellationToken cancellationToken)
    {
        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            return await QueryLogoCoreAsync(cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            operationGate.Release();
        }
    }

    internal async Task SetLogoCandidateStateAsync(
        LogoLightingMode mode,
        CancellationToken cancellationToken)
    {
        if (!Enum.IsDefined(mode))
        {
            throw new ArgumentOutOfRangeException(nameof(mode));
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            await SetLogoCoreAsync(mode, cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            operationGate.Release();
        }
    }

    public async Task<LightingLowPowerOffResult> TurnOffForLowPowerAsync(
        Func<bool> stillSuspending,
        CancellationToken cancellationToken)
    {
        recoveryWriteGate.ThrowIfBlocked();
        ArgumentNullException.ThrowIfNull(stillSuspending);
        LightingRendererOwnershipState before = OwnershipState;
        if (!stillSuspending() || cancellationToken.IsCancellationRequested
            || !Capabilities.LightingEffects.Contains(LightingEffect.Off))
        {
            return new(before, LightingLowPowerOffOutcome.KnownNotApplied,
                "The suspend boundary or admitted Off operation is unavailable.");
        }
        try
        {
            await EnterAsync(cancellationToken).ConfigureAwait(false);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(nameof(Rz090528BrightnessLightingPort), nameof(TurnOffForLowPowerAsync), exception,
                "Lighting write admission failed before submission.");
            return new(before, LightingLowPowerOffOutcome.KnownNotApplied, exception.Message);
        }
        bool retired = false;
        bool submissionStarted = false;
        bool confirmedOff = false;
        try
        {
            if (!stillSuspending())
            {
                return new(before, LightingLowPowerOffOutcome.KnownNotApplied,
                    "The suspend boundary ended before renderer retirement.");
            }
            // Drain before querying: an old frame must never overtake Off.
            await StopStreamCoreAsync().ConfigureAwait(false);
            before = OwnershipState;
            retired = true;
            cancellationToken.ThrowIfCancellationRequested();
            if (!stillSuspending())
            {
                return new(before, LightingLowPowerOffOutcome.KnownNotApplied,
                    "The suspend boundary ended while the renderer drained.");
            }
            byte baselineRaw = await QueryRawCoreAsync(cancellationToken).ConfigureAwait(false);
            cancellationToken.ThrowIfCancellationRequested();
            if (!stillSuspending())
            {
                return new(before, LightingLowPowerOffOutcome.KnownNotApplied,
                    "The suspend boundary ended before keyboard Off was submitted.");
            }
            if (baselineRaw != 0)
            {
                submissionStarted = true;
                await SetAndConfirmRawCoreAsync(0, cancellationToken).ConfigureAwait(false);
            }
            confirmedOff = true;
            return new(before, LightingLowPowerOffOutcome.ConfirmedOff);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(nameof(Rz090528BrightnessLightingPort), nameof(TurnOffForLowPowerAsync), exception);
            LightingLowPowerOffOutcome outcome = submissionStarted
                && exception is not BladeWriteException
                { SubmissionState: WriteSubmissionState.KnownNotApplied }
                ? LightingLowPowerOffOutcome.Indeterminate
                : LightingLowPowerOffOutcome.KnownNotApplied;
            return new(before, outcome, exception.Message);
        }
        finally
        {
            if (retired)
            {
                ClearOwnedEffectCore(confirmedOff ? LightingSettingsFactory.Off() : null);
            }
            operationGate.Release();
        }
    }

    public async Task SetLightingAsync(
        LightingSettings settings,
        CancellationToken cancellationToken)
    {
        recoveryWriteGate.ThrowIfBlocked();
        ArgumentNullException.ThrowIfNull(settings);
        settings = LightingSettingsFactory.NormalizeLegacyOff(settings);
        if (!LightingSettingsValidation.IsWellFormed(settings)
            || !Capabilities.LightingEffects.Contains(settings.Effect)
            || settings.LogoMode is { } logoMode
                && !Capabilities.LogoLightingModes.Contains(logoMode))
        {
            throw new CapabilityUnavailableException(
                "The requested PID 02C6 lighting setting is not admitted.");
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        bool mirrorCommitted = false;
        lock (effectSync) { keyboardMirrorTransitionPending = true; }
        try
        {
            byte baselineRaw = await QueryRawCoreAsync(cancellationToken)
                .ConfigureAwait(false);
            LogoLightingMode? baselineLogo = settings.LogoMode is null
                ? null
                : await QueryLogoCoreAsync(cancellationToken).ConfigureAwait(false);
            byte requestedRaw = LightingBrightnessProtocol.PercentToRaw(
                settings.Brightness);
            if (settings.Effect != LightingEffect.Off && keyboardLayoutId is null)
            {
                ReadOnlyMemory<byte> layout = await ExecuteCoreAsync(
                    KeyboardLayoutProtocol.CreateQuery(), write: false,
                    cancellationToken).ConfigureAwait(false);
                cancellationToken.ThrowIfCancellationRequested();
                keyboardLayoutId = layout.Span[0];
            }
            (IRz090528LightingEffect? Effect, LightingSettings? Settings,
                long StartedTimestamp, LightingRendererOwnershipState Ownership) previous =
                CaptureOwnedEffectCore();
            bool wakingFromDark = baselineRaw == 0 && requestedRaw != 0;

            if (!wakingFromDark && CanRetainRenderer(previous.Settings, settings))
            {
                bool brightnessSubmitted = false;
                try
                {
                    if (baselineRaw != requestedRaw)
                    {
                        await SetAndConfirmRawCoreAsync(
                            requestedRaw,
                            cancellationToken).ConfigureAwait(false);
                        brightnessSubmitted = true;
                    }

                    if (settings.LogoMode is { } retainedLogo
                        && retainedLogo != baselineLogo)
                    {
                        await SetLogoCoreAsync(retainedLogo, cancellationToken)
                            .ConfigureAwait(false);
                    }

                    lock (effectSync)
                    {
                        lastDeliveredState = settings;
                    }

                    mirrorCommitted = true;
                    return;
                }
                catch (BladeWriteException exception) when (brightnessSubmitted && LightingRecoveryWriteGate.IsDeferral(exception))
                {
                    throw new BladeWriteException(WriteSubmissionState.Indeterminate,
                        BladeWriteFailurePhase.ControlRecoveryAdmission,
                        "Brightness was applied before recovery admission closed.", exception);
                }
                catch (Exception exception) when (!LightingRecoveryWriteGate.IsRejection(exception))
                {
                    DiagnosticTrace.TraceException(nameof(Rz090528BrightnessLightingPort), nameof(SetLightingAsync), exception,
                        "Brightness-only lighting transition failed.");
                    bool brightnessRestored = baselineRaw == requestedRaw
                        || await TryRestoreCoreAsync(baselineRaw).ConfigureAwait(false);
                    bool logoRestored = baselineLogo is null
                        || settings.LogoMode == baselineLogo
                        || await TryRestoreLogoCoreAsync(baselineLogo.Value)
                            .ConfigureAwait(false);
                    if (!brightnessRestored || !logoRestored)
                    {
                        throw new BladeWriteException(
                            WriteSubmissionState.Indeterminate,
                            "PID 02C6 lighting update failed and restoration was not confirmed.",
                            exception);
                    }

                    throw;
                }
            }

            // On wake, keep the keyboard dark until the selected frame is ready.
            // Raising brightness first exposes stale firmware/transition colors.
            bool brightnessAttempted = false;
            bool transitionSubmitted = false;
            await StopStreamCoreAsync().ConfigureAwait(false);
            try
            {
                if (!wakingFromDark && baselineRaw != requestedRaw)
                {
                    brightnessAttempted = true;
                    await SetAndConfirmRawCoreAsync(
                        requestedRaw,
                        cancellationToken).ConfigureAwait(false);
                    transitionSubmitted = true;
                }

                if (settings.Effect == LightingEffect.Off)
                {
                    ClearOwnedEffectCore(settings);
                }
                else
                {
                    IRz090528LightingEffect effect = CreateEffect(settings);
                    effectStartedTimestamp = timeProvider.GetTimestamp();
                    await WriteMatrixFrameCoreAsync(
                        effect.RenderFrame(TimeSpan.Zero),
                        cancellationToken).ConfigureAwait(false);
                    transitionSubmitted = true;

                    if (wakingFromDark)
                    {
                        brightnessAttempted = true;
                        await SetAndConfirmRawCoreAsync(requestedRaw, cancellationToken)
                            .ConfigureAwait(false);
                    }
                    lock (effectSync)
                    {
                        activeEffect = effect;
                        lastDeliveredState = settings;
                    }

                    SetOwnership(OwnershipFor(settings.Effect));
                    if (effect.RequiresContinuousRendering)
                    {
                        StartStreamCore(effect);
                    }
                }

                if (settings.LogoMode is { } requestedLogo
                    && requestedLogo != baselineLogo)
                {
                    await SetLogoCoreAsync(requestedLogo, cancellationToken)
                        .ConfigureAwait(false);
                }
            }
            catch (BladeWriteException exception) when (LightingRecoveryWriteGate.IsRejection(exception))
            {
                if (exception.SubmissionState == WriteSubmissionState.Indeterminate || transitionSubmitted)
                {
                    ClearOwnedEffectCore(settings: null);
                    SetOwnership(LightingRendererOwnershipState.Faulted);
                    throw new BladeWriteException(WriteSubmissionState.Indeterminate,
                        BladeWriteFailurePhase.ControlRecoveryAdmission,
                        "The lighting transition stopped after partial submission.", exception);
                }
                if (previous.Effect is { RequiresContinuousRendering: true } retainedEffect)
                {
                    effectStartedTimestamp = previous.StartedTimestamp;
                    StartStreamCore(retainedEffect);
                }
                throw;
            }
            catch (Exception exception) when (!LightingRecoveryWriteGate.IsRejection(exception))
            {
                DiagnosticTrace.TraceException(nameof(Rz090528BrightnessLightingPort), nameof(SetLightingAsync), exception,
                    "Lighting transition failed.");
                bool brightnessRestored = !brightnessAttempted || baselineRaw == requestedRaw
                    || await TryRestoreCoreAsync(baselineRaw).ConfigureAwait(false);
                bool rendererRestored = previous.Effect is not null
                    && await TryRestoreOwnedEffectCoreAsync(previous)
                        .ConfigureAwait(false);
                bool logoRestored = baselineLogo is null
                    || settings.LogoMode == baselineLogo
                    || await TryRestoreLogoCoreAsync(baselineLogo.Value)
                        .ConfigureAwait(false);
                if (previous.Effect is null || !rendererRestored)
                {
                    ClearOwnedEffectCore(settings: null);
                }

                if (!brightnessRestored
                    || !logoRestored
                    || previous.Effect is not null && !rendererRestored)
                {
                    throw new BladeWriteException(
                        WriteSubmissionState.Indeterminate,
                        "PID 02C6 lighting update failed and the previous state was not fully restored.",
                        exception);
                }

                throw;
            }
            mirrorCommitted = true;
        }
        finally
        {
            lock (effectSync)
            {
                keyboardMirrorTransitionPending = false;
                if (mirrorCommitted) { PublishKeyboardMirrorCore(); }
                else { KeyboardLightingFrameStream.Clear(this); }
            }
            operationGate.Release();
        }
    }

    public Task SetLightingRefreshRateAsync(
        LightingRefreshRate value,
        CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        if (value != LightingRefreshRate.ThirtyHz)
        {
            throw new CapabilityUnavailableException(
                "PID 02C6 admits only the fixed 30 Hz lighting cadence.");
        }

        return Task.CompletedTask;
    }

    public async Task<byte> StepBrightnessAsync(
        KeyboardBrightnessDirection direction,
        CancellationToken cancellationToken)
    {
        if (!Enum.IsDefined(direction))
        {
            throw new ArgumentOutOfRangeException(nameof(direction));
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            byte baselineRaw = await QueryRawCoreAsync(cancellationToken).ConfigureAwait(false);
            byte requestedRaw = StepTargetRaw(baselineRaw, direction);
            if (requestedRaw == baselineRaw)
            {
                return checked((byte)LightingBrightnessProtocol.RawToPercent(requestedRaw));
            }

            await SetAndVerifyCoreAsync(
                requestedRaw,
                baselineRaw,
                cancellationToken).ConfigureAwait(false);
            return checked((byte)LightingBrightnessProtocol.RawToPercent(requestedRaw));
        }
        finally
        {
            operationGate.Release();
        }
    }

    internal async Task<BrightnessRoundTripResult> ValidateRoundTripAsync(
        byte targetPercent,
        CancellationToken cancellationToken)
    {
        if (targetPercent > 100)
        {
            throw new ArgumentOutOfRangeException(nameof(targetPercent));
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            byte baselineRaw = await QueryRawCoreAsync(cancellationToken).ConfigureAwait(false);
            byte targetRaw = LightingBrightnessProtocol.PercentToRaw(targetPercent);
            return await ValidateRawRoundTripCoreAsync(
                baselineRaw,
                targetRaw,
                cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            operationGate.Release();
        }
    }

    internal async Task<BrightnessRoundTripResult> ValidateStepRoundTripAsync(
        KeyboardBrightnessDirection direction,
        CancellationToken cancellationToken)
    {
        if (!Enum.IsDefined(direction))
        {
            throw new ArgumentOutOfRangeException(nameof(direction));
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            byte baselineRaw = await QueryRawCoreAsync(cancellationToken).ConfigureAwait(false);
            byte targetRaw = StepTargetRaw(baselineRaw, direction);
            return await ValidateRawRoundTripCoreAsync(
                baselineRaw,
                targetRaw,
                cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            operationGate.Release();
        }
    }

    public Task PulseReactiveKeyAsync(
        ReactiveKeyPulse pulse,
        CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        lock (lifecycleSync)
        {
            ObjectDisposedException.ThrowIf(
                closing || Volatile.Read(ref disposed) != 0,
                this);
            if (pulse.MatrixSlot >= Rz090528MatrixFrame.SlotCount)
            {
                return Task.FromException(new CapabilityUnavailableException(
                    "The key is outside the reviewed PID 02C6 keyboard map."));
            }
            lock (effectSync)
            {
                if (activeEffect is not IRz090528KeyTriggeredLightingEffect triggered)
                {
                    return Task.FromException(new CapabilityUnavailableException(
                        "PID 02C6 key-triggered lighting is not currently active."));
                }

                // Older clients could submit this unowned canvas cell. Keep it
                // a harmless no-op; Right Alt remains the legacy identity at 91.
                if (pulse.MatrixSlot == 94)
                {
                    return Task.CompletedTask;
                }

                TimeSpan elapsed = timeProvider.GetElapsedTime(
                    effectStartedTimestamp);
                triggered.Pulse(pulse.MatrixSlot, elapsed);

                if (streamWake.CurrentCount == 0)
                {
                    streamWake.Release();
                }
            }
        }
        return Task.CompletedTask;
    }

    public async Task PushAmbientLightingFrameAsync(
        AmbientLightingFrame frame,
        CancellationToken cancellationToken)
    {
        recoveryWriteGate.ThrowIfBlocked();
        ArgumentNullException.ThrowIfNull(frame);
        if (!frame.IsWellFormed())
        {
            throw new CapabilityUnavailableException(
                "The PID 02C6 session-rendered lighting frame is invalid.");
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            Rz090528MatrixFrame matrix;
            lock (effectSync)
            {
                switch (activeEffect)
                {
                    case Rz090528AmbientAwarenessEffect ambient:
                        ambient.Update(frame);
                        matrix = ambient.RenderFrame(timeProvider.GetElapsedTime(
                            effectStartedTimestamp));
                        break;
                    case Rz090528AudioMeterEffect audio:
                        audio.Update(frame);
                        matrix = audio.RenderFrame(timeProvider.GetElapsedTime(
                            effectStartedTimestamp));
                        break;
                    default:
                        throw new CapabilityUnavailableException(
                            "PID 02C6 session-rendered lighting is not active.");
                }
            }

            await WriteMatrixFrameCoreAsync(
                matrix,
                cancellationToken,
                expectResponse: false).ConfigureAwait(false);
        }
        finally
        {
            operationGate.Release();
        }
    }

    public Task SetPlaybackMuteIndicatorAsync(
        bool muted,
        CancellationToken cancellationToken) =>
        Reject(cancellationToken);

    public async Task<LightingRendererOwnershipState> RelinquishRendererAsync(
        CancellationToken cancellationToken)
    {
        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            await StopStreamCoreAsync().ConfigureAwait(false);
            lock (effectSync)
            {
                LightingRendererOwnershipState observed = ownershipState;
                activeEffect = null;
                lastDeliveredState = null;
                ownershipState = LightingRendererOwnershipState.None;
                keyboardMirrorFrame = null;
                KeyboardLightingFrameStream.Clear(this);
                return observed;
            }
        }
        finally
        {
            operationGate.Release();
        }
    }

    public Task<LightingRendererOwnershipState> InvalidateAsync() => CloseAsync();

    public ValueTask DisposeAsync() => new(CloseAsync());

    public async Task<bool> DisposeWithinCleanupDeadlineAsync()
    {
        Task<LightingRendererOwnershipState> closingTask = CloseAsync();
        await BoundedValidationActorDisposal.DisposeAsync(
            this,
            timeProvider,
            cleanupDrainTimeout,
            pendingDisposals).ConfigureAwait(false);
        return closingTask.IsCompletedSuccessfully;
    }

    public Task<LightingRendererOwnershipState> InvalidateForLowPowerAsync() =>
        CloseAsync(restoreDriverMode: false);

    private Task<LightingRendererOwnershipState> CloseAsync(bool restoreDriverMode = true)
    {
        lock (lifecycleSync)
        {
            closing = true;
            KeyboardLightingFrameStream.Clear(this);
            return closeTask ??= CloseCoreAsync(restoreDriverMode);
        }
    }

    private async Task<LightingRendererOwnershipState> CloseCoreAsync(bool restoreDriverMode)
    {
        await operationGate.WaitAsync().ConfigureAwait(false);
        try
        {
            await StopStreamCoreAsync().ConfigureAwait(false);
            LightingRendererOwnershipState observed = OwnershipState;
            lock (effectSync)
            {
                activeEffect = null;
                lastDeliveredState = null;
                ownershipState = LightingRendererOwnershipState.None;
                keyboardMirrorFrame = null;
                KeyboardLightingFrameStream.Clear(this);
            }
            if (restoreDriverMode)
            {
                await TryRestoreOwnedDeviceModeCoreAsync().ConfigureAwait(false);
            }
            else
            {
                // Only this retiring port relinquishes mode ownership. The shared
                // close task keeps subsequent disposal write-free as well.
                ownsDriverMode = false;
            }
            await actor.DisposeAsync().ConfigureAwait(false);
            featureIoGate.Dispose();
            streamWake.Dispose();
            lock (lifecycleSync)
            {
                Volatile.Write(ref disposed, 1);
            }

            return observed;
        }
        finally
        {
            operationGate.Release();
        }
    }

    private static Task Reject(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        return Task.FromException(new CapabilityUnavailableException(
            "PID 02C6 matrix lighting is not admitted."));
    }

    private static IRz090528LightingEffect CreateEffect(LightingSettings settings)
    {
        return settings.Parameters switch
        {
            StaticLightingParameters staticParameters
                when settings.Effect == LightingEffect.Static =>
                new Rz090528StaticEffect(staticParameters.Color),
            SpectrumCyclingLightingParameters
                when settings.Effect == LightingEffect.Spectrum =>
                new Rz090528SpectrumEffect(),
            BreathingLightingParameters
            {
                ColorMode: BreathingColorMode.Single,
                PrimaryColor: { } primary,
            } when settings.Effect == LightingEffect.Breathing =>
                new Rz090528BreathingEffect(
                    BreathingColorMode.Single,
                    primary,
                    default),
            BreathingLightingParameters
            {
                ColorMode: BreathingColorMode.Dual,
                PrimaryColor: { } primary,
                SecondaryColor: { } secondary,
            } when settings.Effect == LightingEffect.Breathing =>
                new Rz090528BreathingEffect(
                    BreathingColorMode.Dual,
                    primary,
                    secondary),
            BreathingLightingParameters
            {
                ColorMode: BreathingColorMode.Random,
            } when settings.Effect == LightingEffect.Breathing =>
                new Rz090528BreathingEffect(
                    BreathingColorMode.Random,
                    default,
                    default),
            ReactiveLightingParameters value
                when settings.Effect == LightingEffect.Reactive =>
                new Rz090528ReactiveEffect(
                    value.Color,
                    ReactiveDuration(value.Duration)),
            AmbientAwarenessLightingParameters
                when settings.Effect == LightingEffect.AmbientAwareness =>
                new Rz090528AmbientAwarenessEffect(),
            AudioMeterLightingParameters value
                when settings.Effect == LightingEffect.AudioMeter =>
                new Rz090528AudioMeterEffect(value.ColorBoost),
            FireLightingParameters
                when settings.Effect == LightingEffect.Fire =>
                new Rz090528FireEffect(),
            SequenceLightingParameters value
                when settings.Effect == LightingEffect.Sequence =>
                new Rz090528ImportedSequenceEffect(value),
            RippleLightingParameters value
                when settings.Effect == LightingEffect.Ripple =>
                new Rz090528RippleEffect(value.Color),
            TidalLightingParameters value
                when settings.Effect == LightingEffect.Tidal =>
                new Rz090528TidalEffect(
                    value.PrimaryColor,
                    value.SecondaryColor,
                    value.RandomColors,
                    value.Direction),
            WaveLightingParameters value
                when settings.Effect == LightingEffect.Wave =>
                new Rz090528WaveEffect(value.Direction),
            WheelLightingParameters value
                when settings.Effect == LightingEffect.Wheel =>
                new Rz090528WheelEffect(value.Direction),
            StarlightLightingParameters
            {
                ColorMode: StarlightColorMode.Single,
                PrimaryColor: { } primary,
            } value when settings.Effect == LightingEffect.Starlight =>
                new Rz090528StarlightEffect(
                    value.ColorMode,
                    primary,
                    default,
                    StarlightDuration(value.Duration)),
            StarlightLightingParameters
            {
                ColorMode: StarlightColorMode.Dual,
                PrimaryColor: { } primary,
                SecondaryColor: { } secondary,
            } value when settings.Effect == LightingEffect.Starlight =>
                new Rz090528StarlightEffect(
                    value.ColorMode,
                    primary,
                    secondary,
                    StarlightDuration(value.Duration)),
            StarlightLightingParameters
            {
                ColorMode: StarlightColorMode.Random,
            } value when settings.Effect == LightingEffect.Starlight =>
                new Rz090528StarlightEffect(
                    value.ColorMode,
                    default,
                    default,
                    StarlightDuration(value.Duration)),
            null when settings.Effect == LightingEffect.Static =>
                new Rz090528StaticEffect(settings.Color),
            null when settings.Effect == LightingEffect.Spectrum =>
                new Rz090528SpectrumEffect(),
            null when settings.Effect == LightingEffect.Ripple =>
                new Rz090528RippleEffect(settings.Color),
            _ => throw new CapabilityUnavailableException(
                "The requested PID 02C6 host-rendered effect is not admitted."),
        };
    }

    internal static TimeSpan StarlightDuration(StarlightLightingDuration duration) =>
        duration switch
        {
            StarlightLightingDuration.Short => TimeSpan.FromMilliseconds(500),
            StarlightLightingDuration.Medium => TimeSpan.FromMilliseconds(1500),
            StarlightLightingDuration.Long => TimeSpan.FromMilliseconds(2000),
            _ => throw new ArgumentOutOfRangeException(nameof(duration)),
        };

    internal static TimeSpan ReactiveDuration(ReactiveLightingDuration duration) =>
        duration switch
        {
            ReactiveLightingDuration.Short => TimeSpan.FromMilliseconds(500),
            ReactiveLightingDuration.Medium => TimeSpan.FromMilliseconds(1500),
            ReactiveLightingDuration.Long => TimeSpan.FromMilliseconds(2000),
            _ => throw new ArgumentOutOfRangeException(nameof(duration)),
        };

    private async Task WriteMatrixFrameCoreAsync(
        Rz090528MatrixFrame frame,
        CancellationToken cancellationToken,
        bool expectResponse = true)
    {
        frame = Rz090528RegionalFrameProjection.Project(frame, keyboardLayoutId
            ?? throw new BladeWriteException(WriteSubmissionState.KnownNotApplied,
                "The keyboard layout has not been read."));
        if (!expectResponse)
        {
            await SubmitMatrixFrameCoreAsync(frame, cancellationToken)
                .ConfigureAwait(false);
            return;
        }

        bool rowSubmitted = false;
        try
        {
            for (int row = 0; row < Rz090528MatrixFrame.RowCount; row++)
            {
                byte[] arguments = Rz090528MatrixRowProtocol.EncodeRow(row, frame);
                var command = new RazerCommandSpec(
                    Rz090528MatrixRowProtocol.CommandClass,
                    Rz090528MatrixRowProtocol.RowCommandId,
                    arguments,
                    arguments.Length,
                    payload => payload.Span.SequenceEqual(arguments));
                _ = await ExecuteCoreAsync(
                    command,
                    write: true,
                    cancellationToken).ConfigureAwait(false);
                rowSubmitted = true;
            }

            byte[] latch = Rz090528MatrixRowProtocol.LatchArguments.ToArray();
            var latchCommand = new RazerCommandSpec(
                Rz090528MatrixRowProtocol.CommandClass,
                Rz090528MatrixRowProtocol.LatchCommandId,
                latch,
                latch.Length,
                payload => payload.Span.SequenceEqual(latch));
            _ = await ExecuteCoreAsync(
                latchCommand,
                write: true,
                cancellationToken).ConfigureAwait(false);
            RecordKeyboardMirrorFrame(frame);
        }
        catch (BladeWriteException exception) when (rowSubmitted && LightingRecoveryWriteGate.IsDeferral(exception))
        {
            throw new BladeWriteException(WriteSubmissionState.Indeterminate,
                BladeWriteFailurePhase.ControlRecoveryAdmission,
                "The lighting frame was partially submitted before recovery admission closed.", exception);
        }
    }

    private async Task SubmitMatrixFrameCoreAsync(
        Rz090528MatrixFrame frame,
        CancellationToken cancellationToken)
    {
        const int commandCount = Rz090528MatrixFrame.RowCount + 1;
        int rowBytes =
            Rz090528MatrixFrame.RowCount
            * Rz090528MatrixRowProtocol.RowPayloadLength;
        int latchBytes = Rz090528MatrixRowProtocol.LatchArguments.Length;
        byte[] arguments = GC.AllocateUninitializedArray<byte>(
            rowBytes + latchBytes);
        var commands = new RazerCommandSpec[commandCount];
        for (int row = 0; row < Rz090528MatrixFrame.RowCount; row++)
        {
            int offset = row * Rz090528MatrixRowProtocol.RowPayloadLength;
            Memory<byte> payload = arguments.AsMemory(
                offset,
                Rz090528MatrixRowProtocol.RowPayloadLength);
            Rz090528MatrixRowProtocol.EncodeRow(row, frame, payload.Span);
            commands[row] = new(
                Rz090528MatrixRowProtocol.CommandClass,
                Rz090528MatrixRowProtocol.RowCommandId,
                payload,
                payload.Length);
        }

        Memory<byte> latch = arguments.AsMemory(rowBytes, latchBytes);
        Rz090528MatrixRowProtocol.LatchArguments.Span.CopyTo(latch.Span);
        commands[^1] = new(
            Rz090528MatrixRowProtocol.CommandClass,
            Rz090528MatrixRowProtocol.LatchCommandId,
            latch,
            latch.Length);
        try
        {
            await SubmitStreamBatchCoreAsync(commands, cancellationToken)
                .ConfigureAwait(false);
            RecordKeyboardMirrorFrame(frame);
        }
        catch (Exception exception) when (!LightingRecoveryWriteGate.IsDeferral(exception))
        {
            lock (effectSync)
            {
                keyboardMirrorFrame = null;
                KeyboardLightingFrameStream.Clear(this);
            }
            throw;
        }
    }

    private void StartStreamCore(IRz090528LightingEffect effect)
    {
        while (streamWake.Wait(0))
        {
        }
        var cancellation = new CancellationTokenSource();
        streamCancellation = cancellation;
        streamTask = RunStreamAsync(effect, cancellation.Token);
    }

    private async Task RunStreamAsync(
        IRz090528LightingEffect effect,
        CancellationToken cancellationToken)
    {
        try
        {
            TimeSpan elapsed = timeProvider.GetElapsedTime(effectStartedTimestamp);
            TimeSpan? firstDelay = effect.GetNextFrameDelay(elapsed);
            if (firstDelay is null)
            {
                return;
            }

            TimeSpan nextFrameAt = elapsed + firstDelay.Value;
            while (true)
            {
                elapsed = timeProvider.GetElapsedTime(effectStartedTimestamp);
                TimeSpan remaining = nextFrameAt - elapsed;
                bool woke = remaining > TimeSpan.Zero
                    && await WaitForStreamWakeOrDelayAsync(
                        remaining,
                        cancellationToken).ConfigureAwait(false);
                if (woke)
                {
                    // Key-triggered effects wake this single writer. Present the
                    // pulse immediately, then resume the 30 Hz deadline sequence.
                    nextFrameAt = timeProvider.GetElapsedTime(effectStartedTimestamp);
                }

                elapsed = timeProvider.GetElapsedTime(effectStartedTimestamp);
                Rz090528MatrixFrame frame;
                lock (effectSync)
                {
                    if (!ReferenceEquals(activeEffect, effect))
                    {
                        return;
                    }

                    frame = effect.RenderFrame(elapsed);
                }

                cancellationToken.ThrowIfCancellationRequested();
                try
                {
                    recoveryWriteGate.ThrowIfBlocked();
                    await WriteMatrixFrameCoreAsync(
                    frame,
                    CancellationToken.None,
                    expectResponse: false)
                    .ConfigureAwait(false);
                }
                catch (BladeWriteException exception) when (LightingRecoveryWriteGate.IsDeferral(exception))
                {
                    // Skip the unsent frame without resetting or replaying it.
                }

                TimeSpan observedAfterWrite = timeProvider.GetElapsedTime(
                    effectStartedTimestamp);
                TimeSpan? advanced = AdvanceFrameDeadline(
                    effect,
                    nextFrameAt,
                    observedAfterWrite);
                if (advanced is null)
                {
                    return;
                }

                nextFrameAt = advanced.Value;
            }
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
        }
        catch
        {
            lock (effectSync)
            {
                if (ReferenceEquals(activeEffect, effect))
                {
                    activeEffect = null;
                    lastDeliveredState = null;
                    ownershipState = LightingRendererOwnershipState.Faulted;
                    keyboardMirrorFrame = null;
                    KeyboardLightingFrameStream.Clear(this);
                }
            }
        }
    }

    internal static TimeSpan? AdvanceFrameDeadline(
        IRz090528LightingEffect effect,
        TimeSpan currentDeadline,
        TimeSpan observedAfterWrite)
    {
        ArgumentNullException.ThrowIfNull(effect);
        if (currentDeadline < TimeSpan.Zero)
        {
            throw new ArgumentOutOfRangeException(nameof(currentDeadline));
        }
        if (observedAfterWrite < TimeSpan.Zero)
        {
            throw new ArgumentOutOfRangeException(nameof(observedAfterWrite));
        }

        TimeSpan cursor = currentDeadline;
        while (cursor <= observedAfterWrite)
        {
            TimeSpan? delay = effect.GetNextFrameDelay(cursor);
            if (delay is null)
            {
                return null;
            }
            if (delay <= TimeSpan.Zero)
            {
                throw new InvalidOperationException(
                    "A continuously rendered PID 02C6 lighting effect returned a non-positive frame delay.");
            }
            cursor += delay.Value;
        }

        return cursor;
    }

    private async Task<bool> WaitForStreamWakeOrDelayAsync(
        TimeSpan delay,
        CancellationToken cancellationToken)
    {
        using var iterationCancellation =
            CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        Task timer = Task.Delay(delay, timeProvider, iterationCancellation.Token);
        Task wake = streamWake.WaitAsync(iterationCancellation.Token);
        Task completed = await Task.WhenAny(timer, wake).ConfigureAwait(false);
        iterationCancellation.Cancel();
        await completed.ConfigureAwait(false);
        return ReferenceEquals(completed, wake);
    }

    private async Task StopStreamCoreAsync()
    {
        CancellationTokenSource? cancellation = streamCancellation;
        Task? running = streamTask;
        streamCancellation = null;
        streamTask = null;
        if (cancellation is null)
        {
            return;
        }

        cancellation.Cancel();
        try
        {
            if (running is not null)
            {
                await running.ConfigureAwait(false);
            }
        }
        finally
        {
            cancellation.Dispose();
        }
    }

    private (
        IRz090528LightingEffect? Effect,
        LightingSettings? Settings,
        long StartedTimestamp,
        LightingRendererOwnershipState Ownership) CaptureOwnedEffectCore()
    {
        lock (effectSync)
        {
            return (
                activeEffect,
                lastDeliveredState,
                effectStartedTimestamp,
                ownershipState);
        }
    }

    private static bool CanRetainRenderer(
        LightingSettings? previous,
        LightingSettings requested) =>
        previous is not null
        && previous.Effect != LightingEffect.Off
        && previous.Effect == requested.Effect
        && previous.Color == requested.Color
        && Equals(previous.Parameters, requested.Parameters);

    private async Task<bool> TryRestoreOwnedEffectCoreAsync(
        (
            IRz090528LightingEffect? Effect,
            LightingSettings? Settings,
            long StartedTimestamp,
            LightingRendererOwnershipState Ownership) previous)
    {
        if (previous.Effect is null || previous.Settings is null)
        {
            return false;
        }

        try
        {
            TimeSpan elapsed = timeProvider.GetElapsedTime(
                previous.StartedTimestamp);
            await WriteMatrixFrameCoreAsync(
                previous.Effect.RenderFrame(elapsed),
                CancellationToken.None).ConfigureAwait(false);
            lock (effectSync)
            {
                activeEffect = previous.Effect;
                lastDeliveredState = previous.Settings;
                effectStartedTimestamp = previous.StartedTimestamp;
                ownershipState = previous.Ownership;
            }

            if (previous.Effect.RequiresContinuousRendering)
            {
                StartStreamCore(previous.Effect);
            }
            return true;
        }
        catch
        {
            return false;
        }
    }

    private void ClearOwnedEffectCore(LightingSettings? settings)
    {
        lock (effectSync)
        {
            activeEffect = null;
            lastDeliveredState = settings;
            ownershipState = LightingRendererOwnershipState.None;
            keyboardMirrorFrame = null;
            KeyboardLightingFrameStream.Clear(this);
        }
    }

    private void SetOwnership(LightingRendererOwnershipState ownership)
    {
        lock (effectSync)
        {
            ownershipState = ownership;
            if (ownership is LightingRendererOwnershipState.None or LightingRendererOwnershipState.Faulted)
            {
                keyboardMirrorFrame = null;
                KeyboardLightingFrameStream.Clear(this);
            }
        }
    }

    // Observe only complete successful keyboard submissions; this never performs I/O.
    private void RecordKeyboardMirrorFrame(Rz090528MatrixFrame frame)
    {
        var colors = new RgbColor[Rz090528MatrixFrame.SlotCount];
        for (int slot = 0; slot < colors.Length; slot++) { colors[slot] = frame[slot]; }
        lock (effectSync)
        {
            keyboardMirrorFrame = colors;
            PublishKeyboardMirrorCore();
        }
    }

    // Called with effectSync held. Initial frames wait for their full transition.
    private void PublishKeyboardMirrorCore()
    {
        if (!keyboardMirrorTransitionPending && !closing
            && OwnershipState is not (LightingRendererOwnershipState.None or LightingRendererOwnershipState.Faulted)
            && keyboardMirrorFrame is { } colors)
        {
            KeyboardLightingFrameStream.Publish(colors, Rz090528MatrixFrame.ColumnCount, Rz090528MatrixFrame.RowCount, this);
        }
    }

    private static LightingRendererOwnershipState OwnershipFor(
        LightingEffect effect) => effect switch
        {
            LightingEffect.Static => LightingRendererOwnershipState.Static,
            LightingEffect.Spectrum => LightingRendererOwnershipState.Spectrum,
            LightingEffect.Starlight => LightingRendererOwnershipState.Starlight,
            LightingEffect.Ripple => LightingRendererOwnershipState.Ripple,
            LightingEffect.Tidal => LightingRendererOwnershipState.Tidal,
            LightingEffect.Wave => LightingRendererOwnershipState.Wave,
            LightingEffect.Wheel => LightingRendererOwnershipState.Wheel,
            LightingEffect.Breathing => LightingRendererOwnershipState.Breathing,
            LightingEffect.Reactive => LightingRendererOwnershipState.Reactive,
            LightingEffect.AmbientAwareness =>
                LightingRendererOwnershipState.AmbientAwareness,
            LightingEffect.AudioMeter => LightingRendererOwnershipState.AudioMeter,
            LightingEffect.Fire => LightingRendererOwnershipState.Fire,
            LightingEffect.Sequence => LightingRendererOwnershipState.Sequence,
            _ => LightingRendererOwnershipState.None,
        };

    private async Task SetAndConfirmRawCoreAsync(
        byte raw,
        CancellationToken cancellationToken)
    {
        await SetRawCoreAsync(raw, cancellationToken).ConfigureAwait(false);
        if (await QueryRawCoreAsync(cancellationToken).ConfigureAwait(false) != raw)
        {
            throw new BladeWriteException(
                WriteSubmissionState.Indeterminate,
                "PID 02C6 brightness did not match independent readback.");
        }
    }

    private async Task SetAndVerifyCoreAsync(
        byte requestedRaw,
        byte baselineRaw,
        CancellationToken cancellationToken)
    {
        try
        {
            await SetRawCoreAsync(requestedRaw, cancellationToken).ConfigureAwait(false);
            byte confirmed = await QueryRawCoreAsync(cancellationToken).ConfigureAwait(false);
            if (confirmed != requestedRaw)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "PID 02C6 brightness did not match independent readback.");
            }
        }
        catch (Exception exception) when (!LightingRecoveryWriteGate.IsRejection(exception))
        {
            bool restored = await TryRestoreCoreAsync(baselineRaw).ConfigureAwait(false);
            if (!restored)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "PID 02C6 brightness failed and the saved value could not be restored.",
                    exception);
            }

            throw;
        }
    }

    private async Task<RazerDeviceMode> QueryDeviceModeCoreAsync(
        CancellationToken cancellationToken)
    {
        ReadOnlyMemory<byte> response = await ExecuteCoreAsync(
            new RazerCommandSpec(
                DeviceModeProtocol.OperationClass,
                DeviceModeProtocol.QueryOperationId,
                DeviceModeProtocol.QueryArguments.ToArray(),
                expectedPayloadLength: 2,
                payload => DeviceModeProtocol.TryDecodeQuery(
                    payload.Span,
                    out _)),
            write: false,
            cancellationToken).ConfigureAwait(false);
        if (!DeviceModeProtocol.TryDecodeQuery(
                response.Span,
                out RazerDeviceMode mode))
        {
            throw new IOException("PID 02C6 device-mode response was malformed.");
        }

        return mode;
    }

    private async Task SetDeviceModeCoreAsync(
        RazerDeviceMode mode,
        CancellationToken cancellationToken,
        Func<bool>? writeAllowed = null)
    {
        byte[] arguments = DeviceModeProtocol.CreateSetArguments(mode);
        _ = await ExecuteCoreAsync(
            new RazerCommandSpec(
                DeviceModeProtocol.OperationClass,
                DeviceModeProtocol.SetOperationId,
                arguments,
                expectedPayloadLength: arguments.Length,
                payload => DeviceModeProtocol.TryDecodeSet(payload.Span, mode))
            {
                SubmissionAllowed = writeAllowed ?? driverModeWriteAllowed,
            },
            write: true,
            cancellationToken).ConfigureAwait(false);
    }

    private async Task TryRestoreOwnedDeviceModeCoreAsync()
    {
        if (driverModeReleaseUncertain)
        {
            SetDriverModeRestoreOutcome(DriverModeRestoreOutcome.Indeterminate);
            return;
        }
        if (!ownsDriverMode)
        {
            SetDriverModeRestoreOutcome(DriverModeRestoreOutcome.NotOwned);
            return;
        }

        try
        {
            // Never overwrite a mode another controller already changed.
            if (await QueryDeviceModeCoreAsync(CancellationToken.None).ConfigureAwait(false)
                != RazerDeviceMode.Driver)
            {
                ownsDriverMode = false;
                SetDriverModeRestoreOutcome(DriverModeRestoreOutcome.ForeignChange);
                return;
            }

            await SetDeviceModeCoreAsync(
                RazerDeviceMode.Normal,
                CancellationToken.None).ConfigureAwait(false);
            RazerDeviceMode confirmed = await QueryDeviceModeCoreAsync(
                CancellationToken.None).ConfigureAwait(false);
            if (confirmed != RazerDeviceMode.Normal)
            {
                SetDriverModeRestoreOutcome(DriverModeRestoreOutcome.Indeterminate);
                return;
            }

            ownsDriverMode = false;
            SetDriverModeRestoreOutcome(DriverModeRestoreOutcome.Released);
        }
        catch
        {
            // Closing must still release the HID handle. This bounded cleanup is
            // not retried in a background fight with another controller.
            SetDriverModeRestoreOutcome(DriverModeRestoreOutcome.Failed);
        }
    }

    private void SetDriverModeRestoreOutcome(DriverModeRestoreOutcome outcome) =>
        Volatile.Write(ref driverModeRestoreOutcome, (int)outcome);

    private async Task<BrightnessRoundTripResult> ValidateRawRoundTripCoreAsync(
        byte baselineRaw,
        byte targetRaw,
        CancellationToken cancellationToken)
    {
        byte appliedRaw = baselineRaw;
        Exception? applyFailure = null;
        try
        {
            await SetRawCoreAsync(targetRaw, cancellationToken).ConfigureAwait(false);
            appliedRaw = await QueryRawCoreAsync(cancellationToken).ConfigureAwait(false);
            if (appliedRaw != targetRaw)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "PID 02C6 brightness did not match the target readback.");
            }
        }
        catch (Exception exception) when (!LightingRecoveryWriteGate.IsRejection(exception))
        {
            applyFailure = exception;
        }

        byte restoredRaw;
        try
        {
            if (appliedRaw != baselineRaw)
            {
                await SetRawCoreAsync(baselineRaw, CancellationToken.None)
                    .ConfigureAwait(false);
            }

            restoredRaw = await QueryRawCoreAsync(CancellationToken.None)
                .ConfigureAwait(false);
        }
        catch (Exception restoreFailure)
        {
            throw new BladeWriteException(
                WriteSubmissionState.Indeterminate,
                "PID 02C6 validation could not restore and confirm the saved brightness.",
                restoreFailure);
        }

        if (restoredRaw != baselineRaw)
        {
            throw new BladeWriteException(
                WriteSubmissionState.Indeterminate,
                "PID 02C6 validation restoration readback did not match the saved brightness.");
        }

        if (applyFailure is not null)
        {
            System.Runtime.ExceptionServices.ExceptionDispatchInfo
                .Capture(applyFailure)
                .Throw();
        }

        return new(baselineRaw, targetRaw, appliedRaw, restoredRaw);
    }

    private static byte StepTargetRaw(
        byte baselineRaw,
        KeyboardBrightnessDirection direction)
    {
        int baselinePercent = LightingBrightnessProtocol.RawToPercent(baselineRaw);
        byte requestedPercent = checked((byte)(direction
            == KeyboardBrightnessDirection.Increase
                ? Math.Min(100, baselinePercent + StepPercent)
                : Math.Max(0, baselinePercent - StepPercent)));
        return LightingBrightnessProtocol.PercentToRaw(requestedPercent);
    }

    private async Task<bool> TryRestoreCoreAsync(byte baselineRaw)
    {
        try
        {
            await SetRawCoreAsync(baselineRaw, CancellationToken.None).ConfigureAwait(false);
            return await QueryRawCoreAsync(CancellationToken.None).ConfigureAwait(false)
                == baselineRaw;
        }
        catch
        {
            return false;
        }
    }

    private async Task<LogoLightingMode> QueryLogoCoreAsync(
        CancellationToken cancellationToken)
    {
        ReadOnlyMemory<byte> state = await ExecuteCoreAsync(
            new RazerCommandSpec(
                LogoLightingProtocol.CommandClass,
                LogoLightingProtocol.QueryStateCommandId,
                LogoLightingProtocol.QueryArguments(LogoStorageSelector),
                expectedPayloadLength: 3,
                payload => LogoLightingProtocol.TryDecodeState(
                    payload.Span,
                    LogoStorageSelector,
                    out _)),
            write: false,
            cancellationToken).ConfigureAwait(false);
        ReadOnlyMemory<byte> effect = await ExecuteCoreAsync(
            new RazerCommandSpec(
                LogoLightingProtocol.CommandClass,
                LogoLightingProtocol.QueryEffectCommandId,
                LogoLightingProtocol.QueryArguments(LogoStorageSelector),
                expectedPayloadLength: 3,
                payload => LogoLightingProtocol.TryDecodeEffect(
                    payload.Span,
                    LogoStorageSelector,
                    out _)),
            write: false,
            cancellationToken).ConfigureAwait(false);
        if (!LogoLightingProtocol.TryDecodeMode(
                state.Span,
                effect.Span,
                LogoStorageSelector,
                out LogoLightingMode mode))
        {
            session.RetainQueryFailure(0x03, 0x80, FirmwareQueryOutcome.ContentRejected);
            session.RetainQueryFailure(0x03, 0x82, FirmwareQueryOutcome.ContentRejected);
            throw new DeviceStateContentRejectedException(
                "PID 02C6 logo response was malformed or unsupported.",
                DeviceStateQuery.LogoLightingCombination,
                DeviceStateContentRejection.FormatPayloads(state.Span, effect.Span));
        }

        return mode;
    }

    private async Task SetLogoCoreAsync(
        LogoLightingMode mode,
        CancellationToken cancellationToken)
    {
        bool effectSubmitted = false;
        try
        {
            if (mode != LogoLightingMode.Off)
            {
                byte[] effect = LogoLightingProtocol.SetEffectArguments(
                    mode,
                    LogoStorageSelector);
                _ = await ExecuteCoreAsync(
                    new RazerCommandSpec(
                        LogoLightingProtocol.CommandClass,
                        LogoLightingProtocol.SetEffectCommandId,
                        effect,
                        expectedPayloadLength: effect.Length,
                        payload => payload.Span.SequenceEqual(effect)),
                    write: true,
                    cancellationToken).ConfigureAwait(false);
                effectSubmitted = true;
            }

            byte[] state = LogoLightingProtocol.SetStateArguments(
                mode,
                LogoStorageSelector);
            _ = await ExecuteCoreAsync(
                new RazerCommandSpec(
                    LogoLightingProtocol.CommandClass,
                    LogoLightingProtocol.SetStateCommandId,
                    state,
                    expectedPayloadLength: state.Length,
                    payload => payload.Span.SequenceEqual(state)),
                write: true,
                cancellationToken).ConfigureAwait(false);

            if (await QueryLogoCoreAsync(cancellationToken).ConfigureAwait(false) != mode)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "PID 02C6 logo mode did not match independent readback.");
            }
        }
        catch (BladeWriteException exception) when (effectSubmitted && LightingRecoveryWriteGate.IsDeferral(exception))
        {
            throw new BladeWriteException(WriteSubmissionState.Indeterminate,
                BladeWriteFailurePhase.ControlRecoveryAdmission,
                "The logo effect was submitted before recovery admission closed.", exception);
        }
    }

    private async Task<bool> TryRestoreLogoCoreAsync(LogoLightingMode mode)
    {
        try
        {
            await SetLogoCoreAsync(mode, CancellationToken.None).ConfigureAwait(false);
            return true;
        }
        catch
        {
            return false;
        }
    }

    private async Task<byte> QueryRawCoreAsync(CancellationToken cancellationToken)
    {
        ReadOnlyMemory<byte> response = await ExecuteCoreAsync(
            new RazerCommandSpec(
                LightingBrightnessProtocol.OperationClass,
                LightingBrightnessProtocol.QueryOperationId,
                LightingBrightnessProtocol.QueryArguments.ToArray(),
                3,
                payload => LightingBrightnessProtocol.TryDecodeQuery(
                    payload.Span,
                    out _)),
            write: false,
            cancellationToken).ConfigureAwait(false);
        if (!LightingBrightnessProtocol.TryDecodeQuery(response.Span, out byte raw))
        {
            throw new DeviceStateContentRejectedException(
                "PID 02C6 brightness response was malformed.",
                DeviceStateQuery.KeyboardBrightness,
                DeviceStateContentRejection.FormatPayload(response.Span));
        }

        return raw;
    }

    private async Task SetRawCoreAsync(
        byte raw,
        CancellationToken cancellationToken)
    {
        byte[] arguments = LightingBrightnessProtocol.CreateSetArguments(raw);
        _ = await ExecuteCoreAsync(
            new RazerCommandSpec(
                LightingBrightnessProtocol.OperationClass,
                LightingBrightnessProtocol.SetOperationId,
                arguments,
                3,
                payload => LightingBrightnessProtocol.TryDecodeSet(
                    payload.Span,
                    raw)),
            write: true,
            cancellationToken).ConfigureAwait(false);
    }

    private async Task<ReadOnlyMemory<byte>> ExecuteCoreAsync(
        RazerCommandSpec command,
        bool write,
        CancellationToken cancellationToken)
    {
        LightingRecoveryWriteGate.SubmissionGuard? recoveryGuard = write ? recoveryWriteGate.CreateSubmissionGuard(command.SubmissionAllowed) : null;
        if (recoveryGuard is not null)
        {
            command = command with { SubmissionAllowed = recoveryGuard.Allow };
        }
        await featureIoGate.WaitAsync(cancellationToken).ConfigureAwait(false);
        HidSessionResult<ReadOnlyMemory<byte>> result;
        try
        {
            if (command.SubmissionAllowed?.Invoke() == false)
            {
                recoveryGuard?.ThrowIfRefused();
                throw new BladeWriteException(WriteSubmissionState.KnownNotApplied,
                    "The device-mode write was blocked by a changed power boundary.");
            }
            result = await session.ExecuteAsync(
                command,
                () => TransactionIdAssignment.Valid(AllocateTransaction()),
                exchangeTimeout,
                cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            featureIoGate.Release();
        }

        recoveryGuard?.ThrowIfRefused(result.Diagnostic);
        if (result.Failure is null)
        {
            return result.Value;
        }

        if (write
            && (result.Failure is
                    HidSessionFailureKind.QueuedCanceled or
                    HidSessionFailureKind.Exhausted
                || result.Diagnostic?.Phase == HidSessionFailurePhase.SharedGateAdmission))
        {
            string phase = result.Diagnostic?.Phase.ToString() ?? "None";
            throw new BladeWriteException(
                WriteSubmissionState.KnownNotApplied,
                $"PID 02C6 lighting command {command.ClassId:X2}/{command.CommandId:X2} was not submitted " +
                $"({result.Failure}, {phase}).")
            {
                Diagnostic = result.Diagnostic,
                CommandClass = command.ClassId,
                CommandId = command.CommandId,
            };
        }

        if (cancellationToken.IsCancellationRequested)
        {
            if (write)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "PID 02C6 lighting write was canceled after its session opened.");
            }

            throw new OperationCanceledException(cancellationToken);
        }

        if (!write)
        {
            throw result.Failure == HidSessionFailureKind.Timeout
                ? new TimeoutException(
                    $"PID 02C6 lighting query {command.ClassId:X2}/{command.CommandId:X2} timed out.")
                : DeviceStateContentRejection.LightingReadFailure(
                    $"PID 02C6 lighting query {command.ClassId:X2}/{command.CommandId:X2} failed ({result.Failure}).",
                    command,
                    result.Diagnostic);
        }

        WriteSubmissionState state = result.Failure is
            HidSessionFailureKind.QueuedCanceled or
            HidSessionFailureKind.Exhausted or
            HidSessionFailureKind.ConflictBlocked or
            HidSessionFailureKind.ConflictDetectionFailed
                ? WriteSubmissionState.KnownNotApplied
                : WriteSubmissionState.Indeterminate;
        throw new BladeWriteException(
            state,
            $"PID 02C6 lighting command {command.ClassId:X2}/{command.CommandId:X2} " +
            $"failed ({result.Failure}).");
    }

    private async Task SubmitStreamBatchCoreAsync(
        IReadOnlyList<RazerCommandSpec> commands,
        CancellationToken cancellationToken)
    {
        if (session is not IRazerSetFeatureCommandSession submitter)
        {
            throw new CapabilityUnavailableException(
                "PID 02C6 SET-only matrix streaming is unavailable.");
        }

        LightingRecoveryWriteGate.SubmissionGuard recoveryGuard = recoveryWriteGate.CreateSubmissionGuard();
        commands = commands.Select(command => command with { SubmissionAllowed = recoveryGuard.Allow }).ToArray();
        await featureIoGate.WaitAsync(cancellationToken).ConfigureAwait(false);
        HidSessionResult<ReadOnlyMemory<byte>> result;
        try
        {
            if (!recoveryGuard.Allow())
            {
                recoveryGuard.ThrowIfRefused();
            }
            result = await submitter.SubmitBatchAsync(
                commands,
                () => TransactionIdAssignment.Valid(AllocateTransaction()),
                exchangeTimeout,
                cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            featureIoGate.Release();
        }

        recoveryGuard.ThrowIfRefused(result.Diagnostic);
        if (result.Failure is null)
        {
            return;
        }

        WriteSubmissionState state = result.Failure is
            HidSessionFailureKind.QueuedCanceled or
            HidSessionFailureKind.Exhausted or
            HidSessionFailureKind.ConflictBlocked or
            HidSessionFailureKind.ConflictDetectionFailed
                ? WriteSubmissionState.KnownNotApplied
                : WriteSubmissionState.Indeterminate;
        throw new BladeWriteException(
            state,
            $"PID 02C6 SET-only matrix frame failed ({result.Failure}).");
    }

    private async Task EnterAsync(CancellationToken cancellationToken)
    {
        lock (lifecycleSync)
        {
            ObjectDisposedException.ThrowIf(
                closing || Volatile.Read(ref disposed) != 0,
                this);
        }

        await operationGate.WaitAsync(cancellationToken).ConfigureAwait(false);
        lock (lifecycleSync)
        {
            if (closing || Volatile.Read(ref disposed) != 0)
            {
                operationGate.Release();
                throw new ObjectDisposedException(GetType().Name);
            }
        }
    }

    private byte AllocateTransaction()
    {
        int value = nextTransaction;
        nextTransaction = value == byte.MaxValue ? 1 : value + 1;
        return checked((byte)value);
    }
}
