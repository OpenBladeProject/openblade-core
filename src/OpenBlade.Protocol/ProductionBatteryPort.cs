using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal sealed partial class ProductionBatteryPort :
    IProductionBatteryPort,
    IPadlessHyperBoostLifecycleValidationPort
{
    internal const string Limit50Action = "battery-limit-50";
    internal const string Limit55Action = "battery-limit-55";
    internal const string Limit60Action = "battery-limit-60";
    internal const string Limit65Action = "battery-limit-65";
    internal const string Limit70Action = "battery-limit-70";
    internal const string Limit75Action = "battery-limit-75";
    internal const string Limit80Action = "battery-limit-80";
    internal const string ProtectionOffAction = "battery-protection-off";
    internal const string TemporaryEnableAction = "charge-to-100-enable";
    internal const string TemporaryCancelAction = "charge-to-100-cancel";
    internal const string PerformanceBalancedFirstAction =
        "performance-balanced-channel-1";
    internal const string PerformanceBalancedSecondAction =
        "performance-balanced-channel-2";
    internal const string PerformanceSilentFirstAction =
        "performance-silent-channel-1";
    internal const string PerformanceSilentSecondAction =
        "performance-silent-channel-2";
    internal const string PerformanceBoostFirstAction =
        "performance-performance-channel-1";
    internal const string PerformanceBoostSecondAction =
        "performance-performance-channel-2";
    internal const string PerformanceBatterySaverFirstAction =
        "performance-battery-saver-channel-1";
    internal const string PerformanceBatterySaverSecondAction =
        "performance-battery-saver-channel-2";
    internal const string PerformanceBatteryBalancedFirstAction =
        "performance-battery-balanced-channel-1";
    internal const string PerformanceBatteryBalancedSecondAction =
        "performance-battery-balanced-channel-2";
    internal const string HyperBoostEnableFirstAction =
        "hyperboost-enable-channel-1";
    internal const string HyperBoostEnableSecondAction =
        "hyperboost-enable-channel-2";
    internal const string HyperBoostRestoreFirstAction =
        "hyperboost-restore-balanced-channel-1";
    internal const string HyperBoostRestoreSecondAction =
        "hyperboost-restore-balanced-channel-2";
    internal const string PerformanceCustomFirstAction =
        "performance-custom-channel-1";
    internal const string PerformanceCustomSecondAction =
        "performance-custom-channel-2";
    internal const string CustomCpuLowAction = "custom-performance-cpu-low";
    internal const string CustomCpuMediumAction = "custom-performance-cpu-medium";
    internal const string CustomCpuHighAction = "custom-performance-cpu-high";
    internal const string CustomGpuLowAction = "custom-performance-gpu-low";
    internal const string CustomGpuMediumAction = "custom-performance-gpu-medium";
    internal const string CustomGpuHighAction = "custom-performance-gpu-high";
    internal const string FanMaximumStateFirstAction =
        "fan-maximum-5400-state-channel-1";
    internal const string FanMaximumStateSecondAction =
        "fan-maximum-5400-state-channel-2";
    internal const string FanMaximumSpeedFirstAction =
        "fan-maximum-5400-speed-channel-1";
    internal const string FanMaximumSpeedSecondAction =
        "fan-maximum-5400-speed-channel-2";
    internal const string StartupAnimationOnAction = "startup-animation-on";
    internal const string StartupAnimationOffAction = "startup-animation-off";
    internal const string FunctionKeysPrimaryAction = "function-key-primary-function";
    internal const string MultimediaKeysPrimaryAction = "function-key-primary-multimedia";
    internal const string GamingModeOnAction = "gaming-mode-on";
    internal const string GamingModeOffAction = "gaming-mode-off";
    internal const string MicrophoneMuteIndicatorOnAction =
        "microphone-mute-indicator-on";
    internal const string MicrophoneMuteIndicatorOffAction =
        "microphone-mute-indicator-off";

    private readonly IRazerCommandSession session;
    private readonly DeviceCommandCatalog catalog;
    private readonly DeviceCommandCatalog hyperBoostCatalog;
    private readonly ProductionBatteryReadEvidence readEvidence;
    private readonly ValidationRunContext context;
    private readonly TimeSpan exchangeTimeout;
    private readonly BatteryCommandClient batteryCommands;
    private readonly TemporaryFullChargeCommandClient temporaryCommands;
    private readonly AdapterPowerCommandClient adapterPowerCommands;
    private readonly McuVersionCommandClient mcuVersionCommands;
    private readonly Rz090581CapabilityDiagnosticsCommandClient
        rz090581CapabilityDiagnosticsCommands;
    private readonly StartupAnimationCommandClient startupAnimationCommands;
    private readonly FunctionKeyPrimaryCommandClient functionKeyPrimaryCommands;
    private readonly GamingModeCommandClient gamingModeCommands;
    private readonly FanSpeedRange fanSpeedRange;
    private readonly IReadOnlySet<FanMode>? admittedFanModes;
    private readonly IReadOnlySet<AdapterPowerState>? admittedAdapterPowerStates;
    private readonly IHyperBoostEligibilitySource? hyperBoostEligibility;
    private readonly bool allowPadlessHyperBoostLifecycleValidation;
    private readonly bool decodePresetManualStates;
    private readonly PerformancePreset padlessHyperBoostLifecycleBaseMode;
    private readonly SemaphoreSlim operationGate = new(1, 1);
    private readonly object lifecycleSync = new();
    private readonly IAsyncDisposable ownedSession;
    private bool closing;
    private bool disposed;
    private bool poisoned;
    private Task? disposalTask;

    internal ProductionBatteryPort(
        IRazerCommandSession session,
        DeviceCommandCatalog catalog,
        ProductionBatteryReadEvidence readEvidence,
        ValidationRunContext context,
        TimeSpan exchangeTimeout,
        FanSpeedRange? fanSpeedRange = null,
        IReadOnlySet<FanMode>? admittedFanModes = null,
        IReadOnlySet<AdapterPowerState>? admittedAdapterPowerStates = null,
        CustomPerformanceCapabilities? customPerformanceCapabilities = null,
        CpuPowerLimitCapabilities? cpuPowerLimitCapabilities = null,
        CpuVoltageOptimizerCapabilities? cpuVoltageOptimizerCapabilities = null,
        GpuOverclockCapabilities? gpuOverclockCapabilities = null,
        IReadOnlyList<PowerSourceBehaviorObservation>? observedPowerSourceBehaviors = null,
        DeviceFeatureAccess? hyperBoostAccess = null,
        DeviceFeatureAccess? hyperBoostWithoutCoolingPadAccess = null,
        HyperBoostBaseModeCapabilities? hyperBoostBaseModes = null,
        DeviceCommandCatalog? hyperBoostCatalog = null,
        IHyperBoostEligibilitySource? hyperBoostEligibility = null,
        bool allowPadlessHyperBoostLifecycleValidation = false,
        PerformancePreset padlessHyperBoostLifecycleBaseMode = PerformancePreset.Balanced,
        bool supportsDirectManualFanTransitions = false,
        ThxAudioCapabilities? thxAudioCapabilities = null,
        bool supportsBatterySaverFanStop = false,
        Func<bool>? stopHardwareAdmission = null,
        Func<PowerSource>? capturePowerSource = null,
        bool supportsOrdinaryThermalControlOnUnclassifiedExternalPower = false,
        LocalDimmingCapabilities? localDimmingCapabilities = null)
        : this(
            session,
            session,
            catalog,
            readEvidence,
            context,
            exchangeTimeout,
            fanSpeedRange,
            admittedFanModes,
            admittedAdapterPowerStates,
            customPerformanceCapabilities,
            cpuPowerLimitCapabilities,
            cpuVoltageOptimizerCapabilities,
            gpuOverclockCapabilities,
            observedPowerSourceBehaviors,
            hyperBoostAccess,
            hyperBoostWithoutCoolingPadAccess,
            hyperBoostBaseModes,
            hyperBoostCatalog,
            hyperBoostEligibility,
            allowPadlessHyperBoostLifecycleValidation,
            padlessHyperBoostLifecycleBaseMode,
            supportsDirectManualFanTransitions,
            thxAudioCapabilities,
            supportsBatterySaverFanStop,
            stopHardwareAdmission,
            capturePowerSource,
            supportsOrdinaryThermalControlOnUnclassifiedExternalPower,
            localDimmingCapabilities)
    {
    }

    internal ProductionBatteryPort(
        ValidationActor actor,
        DeviceCommandCatalog catalog,
        ProductionBatteryReadEvidence readEvidence,
        ValidationRunContext context,
        TimeSpan exchangeTimeout,
        FanSpeedRange? fanSpeedRange = null,
        IReadOnlySet<FanMode>? admittedFanModes = null,
        IReadOnlySet<AdapterPowerState>? admittedAdapterPowerStates = null,
        CustomPerformanceCapabilities? customPerformanceCapabilities = null,
        CpuPowerLimitCapabilities? cpuPowerLimitCapabilities = null,
        CpuVoltageOptimizerCapabilities? cpuVoltageOptimizerCapabilities = null,
        GpuOverclockCapabilities? gpuOverclockCapabilities = null,
        IReadOnlyList<PowerSourceBehaviorObservation>? observedPowerSourceBehaviors = null,
        SemaphoreSlim? sharedCommandGate = null,
        DeviceFeatureAccess? hyperBoostAccess = null,
        DeviceFeatureAccess? hyperBoostWithoutCoolingPadAccess = null,
        HyperBoostBaseModeCapabilities? hyperBoostBaseModes = null,
        DeviceCommandCatalog? hyperBoostCatalog = null,
        IHyperBoostEligibilitySource? hyperBoostEligibility = null,
        bool allowPadlessHyperBoostLifecycleValidation = false,
        PerformancePreset padlessHyperBoostLifecycleBaseMode = PerformancePreset.Balanced,
        bool supportsDirectManualFanTransitions = false,
        ThxAudioCapabilities? thxAudioCapabilities = null,
        bool supportsBatterySaverFanStop = false,
        Func<bool>? stopHardwareAdmission = null,
        Func<PowerSource>? capturePowerSource = null,
        bool supportsOrdinaryThermalControlOnUnclassifiedExternalPower = false,
        LocalDimmingCapabilities? localDimmingCapabilities = null)
        : this(
            sharedCommandGate is null
                ? actor.Session
                : new RazerCommandSessionGate(actor.Session, sharedCommandGate),
            actor,
            catalog,
            readEvidence,
            context,
            exchangeTimeout,
            fanSpeedRange,
            admittedFanModes,
            admittedAdapterPowerStates,
            customPerformanceCapabilities,
            cpuPowerLimitCapabilities,
            cpuVoltageOptimizerCapabilities,
            gpuOverclockCapabilities,
            observedPowerSourceBehaviors,
            hyperBoostAccess,
            hyperBoostWithoutCoolingPadAccess,
            hyperBoostBaseModes,
            hyperBoostCatalog,
            hyperBoostEligibility,
            allowPadlessHyperBoostLifecycleValidation,
            padlessHyperBoostLifecycleBaseMode,
            supportsDirectManualFanTransitions,
            thxAudioCapabilities,
            supportsBatterySaverFanStop,
            stopHardwareAdmission,
            capturePowerSource,
            supportsOrdinaryThermalControlOnUnclassifiedExternalPower,
            localDimmingCapabilities)
    {
    }

    private ProductionBatteryPort(
        IRazerCommandSession session,
        IAsyncDisposable ownedSession,
        DeviceCommandCatalog catalog,
        ProductionBatteryReadEvidence readEvidence,
        ValidationRunContext context,
        TimeSpan exchangeTimeout,
        FanSpeedRange? fanSpeedRange,
        IReadOnlySet<FanMode>? admittedFanModes,
        IReadOnlySet<AdapterPowerState>? admittedAdapterPowerStates,
        CustomPerformanceCapabilities? customPerformanceCapabilities,
        CpuPowerLimitCapabilities? cpuPowerLimitCapabilities,
        CpuVoltageOptimizerCapabilities? cpuVoltageOptimizerCapabilities,
        GpuOverclockCapabilities? gpuOverclockCapabilities,
        IReadOnlyList<PowerSourceBehaviorObservation>? observedPowerSourceBehaviors,
        DeviceFeatureAccess? hyperBoostAccess,
        DeviceFeatureAccess? hyperBoostWithoutCoolingPadAccess,
        HyperBoostBaseModeCapabilities? hyperBoostBaseModes,
        DeviceCommandCatalog? hyperBoostCatalog,
        IHyperBoostEligibilitySource? hyperBoostEligibility,
        bool allowPadlessHyperBoostLifecycleValidation,
        PerformancePreset padlessHyperBoostLifecycleBaseMode,
        bool supportsDirectManualFanTransitions,
        ThxAudioCapabilities? thxAudioCapabilities,
        bool supportsBatterySaverFanStop,
        Func<bool>? stopHardwareAdmission,
        Func<PowerSource>? capturePowerSource,
        bool supportsOrdinaryThermalControlOnUnclassifiedExternalPower,
        LocalDimmingCapabilities? localDimmingCapabilities)
    {
        this.stopHardwareAdmission = stopHardwareAdmission;
        this.capturePowerSource = capturePowerSource;
        this.supportsOrdinaryThermalControlOnUnclassifiedExternalPower =
            supportsOrdinaryThermalControlOnUnclassifiedExternalPower && capturePowerSource is not null;
        this.session = session ?? throw new ArgumentNullException(nameof(session));
        this.ownedSession = ownedSession ?? throw new ArgumentNullException(nameof(ownedSession));
        this.catalog = catalog ?? throw new ArgumentNullException(nameof(catalog));
        this.hyperBoostCatalog = hyperBoostAccess == DeviceFeatureAccess.ReadWrite
            ? hyperBoostCatalog ?? DeviceCommandCatalog.Empty
            : DeviceCommandCatalog.Empty;
        this.readEvidence = readEvidence ?? throw new ArgumentNullException(nameof(readEvidence));
        // Exact-model source evidence is supplied by the existing production
        // factories. Empty write catalogs must not erase the getter vocabulary.
        decodePresetManualStates = supportsDirectManualFanTransitions;
        this.context = context ?? throw new ArgumentNullException(nameof(context));
        RazerCommandSessionTimeout.Validate(exchangeTimeout);
        this.exchangeTimeout = exchangeTimeout;
        this.fanSpeedRange = fanSpeedRange ?? FanSpeedRange.Standard;
        if (!this.fanSpeedRange.IsWellFormed)
        {
            throw new ArgumentException(
                "The production fan-speed range is malformed.",
                nameof(fanSpeedRange));
        }

        this.admittedFanModes = admittedFanModes is null
            ? null
            : new HashSet<FanMode>(admittedFanModes);
        this.admittedAdapterPowerStates = admittedAdapterPowerStates is null
            ? null
            : new HashSet<AdapterPowerState>(admittedAdapterPowerStates);
        this.hyperBoostEligibility = hyperBoostEligibility;
        this.allowPadlessHyperBoostLifecycleValidation =
            allowPadlessHyperBoostLifecycleValidation;
        this.padlessHyperBoostLifecycleBaseMode = padlessHyperBoostLifecycleBaseMode;
        if (hyperBoostBaseModes is not null
            && (hyperBoostAccess is null
                || !Enum.IsDefined(hyperBoostBaseModes.Silent)
                || !Enum.IsDefined(hyperBoostBaseModes.Balanced)
                || !Enum.IsDefined(hyperBoostBaseModes.Performance)
                || hyperBoostBaseModes.Silent > hyperBoostAccess
                || hyperBoostBaseModes.Balanced > hyperBoostAccess
                || hyperBoostBaseModes.Performance > hyperBoostAccess
                || hyperBoostBaseModes.Custom is { } custom
                    && (!Enum.IsDefined(custom) || custom > hyperBoostAccess)))
        {
            throw new ArgumentException(
                "HyperBoost base-mode access must be defined and no broader than overall HyperBoost access.",
                nameof(hyperBoostBaseModes));
        }
        if (hyperBoostWithoutCoolingPadAccess is not null
            && (hyperBoostAccess is null
                || hyperBoostWithoutCoolingPadAccess > hyperBoostAccess
                || hyperBoostWithoutCoolingPadAccess is not
                    (DeviceFeatureAccess.ObservedOnly or DeviceFeatureAccess.ReadWrite)
                || hyperBoostWithoutCoolingPadAccess == DeviceFeatureAccess.ReadWrite
                    && hyperBoostBaseModes?.Balanced != DeviceFeatureAccess.ReadWrite
                    && hyperBoostBaseModes?.Performance != DeviceFeatureAccess.ReadWrite))
        {
            throw new UnvalidatedCommandException(
                "HyperBoost without the cooling pad requires exact bounded evidence, a writable direct base mode, and access no broader than overall HyperBoost.");
        }
        if (allowPadlessHyperBoostLifecycleValidation
            && (hyperBoostAccess != DeviceFeatureAccess.ReadWrite
                || hyperBoostWithoutCoolingPadAccess is not
                    (DeviceFeatureAccess.ObservedOnly or DeviceFeatureAccess.ReadWrite)
                || padlessHyperBoostLifecycleBaseMode is not (PerformancePreset.Balanced or PerformancePreset.Performance)
                || hyperBoostBaseModes?.AccessFor(padlessHyperBoostLifecycleBaseMode)
                    != DeviceFeatureAccess.ReadWrite
                || this.hyperBoostEligibility is null
                || !HasHyperBoostCommandSet(this.hyperBoostCatalog, catalog, hyperBoostBaseModes)))
        {
            throw new UnvalidatedCommandException(
                "Developer pad-less lifecycle validation requires the exact admitted HyperBoost pair, selected baseline restoration, pad-less evidence, and an independent eligibility gate.");
        }
        if (hyperBoostAccess == DeviceFeatureAccess.ReadWrite
            && (!HasHyperBoostCommandSet(this.hyperBoostCatalog, catalog, hyperBoostBaseModes)
                || this.hyperBoostEligibility is null))
        {
            throw new UnvalidatedCommandException(
                "Writable HyperBoost requires the exact reversible command set and cooling-pad eligibility gate.");
        }
        if (hyperBoostBaseModes?.Silent == DeviceFeatureAccess.ReadWrite
            && !HasPair(catalog, PerformanceSilentFirstAction, PerformanceSilentSecondAction)
            || hyperBoostBaseModes?.Performance == DeviceFeatureAccess.ReadWrite
                && !HasPair(catalog, PerformanceBoostFirstAction, PerformanceBoostSecondAction))
        {
            throw new UnvalidatedCommandException(
                "A writable direct HyperBoost base mode requires its exact restoration pair.");
        }

        batteryCommands = new BatteryCommandClient(session, exchangeTimeout);
        temporaryCommands = new TemporaryFullChargeCommandClient(session, exchangeTimeout);
        adapterPowerCommands = new AdapterPowerCommandClient(session, exchangeTimeout);
        mcuVersionCommands = new McuVersionCommandClient(session, exchangeTimeout);
        rz090581CapabilityDiagnosticsCommands =
            new Rz090581CapabilityDiagnosticsCommandClient(session, exchangeTimeout);
        startupAnimationCommands = new StartupAnimationCommandClient(
            session,
            exchangeTimeout);
        functionKeyPrimaryCommands = new FunctionKeyPrimaryCommandClient(
            session,
            exchangeTimeout);
        gamingModeCommands = new GamingModeCommandClient(session, exchangeTimeout);
        Capabilities = CreateCapabilities(
            catalog,
            readEvidence,
            this.fanSpeedRange,
            this.admittedFanModes,
            customPerformanceCapabilities,
            cpuPowerLimitCapabilities,
            cpuVoltageOptimizerCapabilities,
            gpuOverclockCapabilities,
            observedPowerSourceBehaviors,
            hyperBoostAccess,
            hyperBoostWithoutCoolingPadAccess,
            hyperBoostBaseModes,
            supportsDirectManualFanTransitions,
            thxAudioCapabilities,
            supportsBatterySaverFanStop, this.supportsOrdinaryThermalControlOnUnclassifiedExternalPower,
            localDimmingCapabilities);
    }

    private readonly Func<bool>? stopHardwareAdmission;
    private int stopRestorationAdmissionRequired;

    // Monotonic for this port: clearing runtime read interest cannot weaken queued writes.
    public void RequireBatterySaverFanStopRestorationAdmission() =>
        Interlocked.Exchange(ref stopRestorationAdmissionRequired, 1);

    private Func<bool>? WithStopRestorationAdmission(Func<bool>? priorAdmission) =>
        Volatile.Read(ref stopRestorationAdmissionRequired) == 0
            ? priorAdmission
            : () => stopHardwareAdmission?.Invoke() == true
                && (priorAdmission?.Invoke() ?? true);
    private Func<bool>? batterySaverFanStopWriteAdmission;

    private bool BatterySaverStopSubmissionAllowed() =>
        stopHardwareAdmission?.Invoke() == true
        && batterySaverFanStopWriteAdmission?.Invoke() == true;

    public void SetBatterySaverFanStopWriteAdmission(Func<bool>? admission) =>
        batterySaverFanStopWriteAdmission = admission;

    public async Task<ProductionPerformanceFanState> QueryBatterySaverFanStopStateAsync(
        CancellationToken cancellationToken)
    {
        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            EnsureUsable();
            ProductionPerformanceFanState state = await QueryPerformanceFanStateCoreAsync(cancellationToken)
                .ConfigureAwait(false);
            return await ClassifyBatterySaverFanStopAsync(state, cancellationToken).ConfigureAwait(false);
        }
        finally { operationGate.Release(); }
    }

    private async Task<ProductionPerformanceFanState> ClassifyBatterySaverFanStopAsync(
        ProductionPerformanceFanState state, CancellationToken cancellationToken,
        bool allowBatteryBalanced = false)
    {
        if (!Capabilities.SupportsBatterySaverFanStop
            || (state.Performance != PerformancePreset.BatterySaver
                && !(allowBatteryBalanced && state.Performance == PerformancePreset.BatteryBalanced))
            || state.Fans != FanMode.Maximum || state.HyperBoostActive)
        {
            return state;
        }
        bool stopped = true;
        foreach (byte channel in new byte[] { 1, 2 })
        {
            HidSessionResult<ReadOnlyMemory<byte>> result = await session.ExecuteAsync(
                new RazerCommandSpec(0x0D, 0x81, [1, channel, 0], 3,
                    payload => payload.Length == 3 && payload.Span[0] == 1
                        && payload.Span[1] == channel),
                AllocateTransaction, exchangeTimeout, cancellationToken).ConfigureAwait(false);
            if (result.Failure is { } failure)
            {
                ThrowReadFailure(failure, result.Diagnostic, cancellationToken,
                    DeviceStateQuery.PerformanceAndFans, result.NativeRetirement);
            }
            if (result.Value.Length != 3 || result.Value.Span[0] != 1 || result.Value.Span[1] != channel)
            {
                poisoned = true;
                throw new RazerProtocolException("Battery Saver stored fan targets could not be confirmed.",
                    HidProtocolValidationFailure.PayloadValidator)
                {
                    StateQuery = DeviceStateQuery.PerformanceAndFans,
                };
            }
            stopped &= result.Value.Span[2] == 15;
        }
        return stopped ? state with { Fans = FanMode.Stop } : state;
    }

    public DeviceCapabilities Capabilities { get; }

    public bool SupportsTemporaryFullChargeQuery =>
        readEvidence.SupportsTemporaryFullChargeQuery;

    public bool SupportsMcuVersionQuery => readEvidence.SupportsMcuVersionQuery;

    public bool SupportsStartupAnimationQuery =>
        readEvidence.SupportsStartupAnimationQuery;

    public bool SupportsFunctionKeyPrimaryQuery =>
        readEvidence.SupportsFunctionKeyPrimaryQuery;

    public bool SupportsGamingModeQuery => readEvidence.SupportsGamingModeQuery;

    public bool SupportsRz090581CapabilityDiagnosticsQuery =>
        readEvidence.SupportsRz090581CapabilityDiagnosticsQuery;

    public async Task<ConfirmedBatteryState> QueryProtectionAsync(
        CancellationToken cancellationToken)
    {
        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            EnsureUsable();
            byte transactionId = AllocateTransactionForRead();
            HidSessionResult<BatteryValidationSetting> result =
                await batteryCommands.QueryAsync(transactionId, cancellationToken)
                    .ConfigureAwait(false);
            if (result.Failure is not null)
            {
                ThrowReadFailure(
                    result.Failure.Value,
                    result.Diagnostic,
                    cancellationToken,
                    DeviceStateQuery.BatteryProtection,
                    result.NativeRetirement);
            }

            return MapProtectionState(result.Value);
        }
        finally
        {
            operationGate.Release();
        }
    }

    public async Task<bool?> QueryTemporaryFullChargeAsync(
        CancellationToken cancellationToken)
    {
        if (!readEvidence.SupportsTemporaryFullChargeQuery)
        {
            ThrowIfClosingOrDisposed();
            cancellationToken.ThrowIfCancellationRequested();
            return null;
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            EnsureUsable();
            byte transactionId = AllocateTransactionForRead();
            HidSessionResult<bool> result = await temporaryCommands.QueryAsync(
                transactionId,
                cancellationToken).ConfigureAwait(false);
            if (result.Failure is not null)
            {
                ThrowReadFailure(
                    result.Failure.Value,
                    result.Diagnostic,
                    cancellationToken,
                    DeviceStateQuery.TemporaryFullCharge,
                    result.NativeRetirement);
            }

            return result.Value;
        }
        finally
        {
            operationGate.Release();
        }
    }

    public async Task<ProductionPerformanceFanState> QueryPerformanceFanStateAsync(
        CancellationToken cancellationToken)
    {
        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            EnsureUsable();
            return await QueryPerformanceFanStateCoreAsync(cancellationToken)
                .ConfigureAwait(false);
        }
        finally
        {
            operationGate.Release();
        }
    }

    public async Task<AdapterPowerState> QueryAdapterPowerStateAsync(
        CancellationToken cancellationToken)
    {
        if (!readEvidence.SupportsAdapterPowerQuery)
        {
            ThrowIfClosingOrDisposed();
            cancellationToken.ThrowIfCancellationRequested();
            return AdapterPowerState.Unknown;
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            EnsureUsable();
            byte transactionId = AllocateTransactionForRead();
            HidSessionResult<AdapterPowerState> result =
                await adapterPowerCommands.QueryAsync(transactionId, cancellationToken)
                    .ConfigureAwait(false);
            cancellationToken.ThrowIfCancellationRequested();
            if (result.Failure is not null && CanUseUnclassifiedAdapterResponse(result))
            {
                // Raw query failure/status remains in FirmwareQueryDiagnostics.
                // Unknown is truthful classification, never positive FullPower.
                return AdapterPowerState.Unknown;
            }
            if (result.Failure is not null)
            {
                ThrowReadFailure(result.Failure.Value, result.Diagnostic, cancellationToken,
                    nativeRetirement: result.NativeRetirement);
            }

            if (result.Value != AdapterPowerState.Unknown
                && admittedAdapterPowerStates is not null
                && !admittedAdapterPowerStates.Contains(result.Value))
            {
                session.RetainQueryFailure(0x07, 0x8C, FirmwareQueryOutcome.ModelAdmissionRejected);
                return AdapterPowerState.Unknown;
            }

            return result.Value;
        }
        finally
        {
            operationGate.Release();
        }
    }

    public async Task<string?> QueryMcuVersionAsync(
        CancellationToken cancellationToken)
    {
        if (!readEvidence.SupportsMcuVersionQuery)
        {
            ThrowIfClosingOrDisposed();
            cancellationToken.ThrowIfCancellationRequested();
            return null;
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            EnsureUsable();
            byte transactionId = AllocateTransactionForRead();
            HidSessionResult<string?> result = await mcuVersionCommands.QueryAsync(
                transactionId,
                cancellationToken).ConfigureAwait(false);
            if (result.Failure is not null)
            {
                ThrowReadFailure(result.Failure.Value, result.Diagnostic, cancellationToken,
                    nativeRetirement: result.NativeRetirement);
            }

            return result.Value;
        }
        finally
        {
            operationGate.Release();
        }
    }

    public async Task<Rz090581CapabilityDiagnostics?>
        QueryRz090581CapabilityDiagnosticsAsync(
            CancellationToken cancellationToken)
    {
        if (!readEvidence.SupportsRz090581CapabilityDiagnosticsQuery)
        {
            ThrowIfClosingOrDisposed();
            cancellationToken.ThrowIfCancellationRequested();
            return null;
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            EnsureUsable();
            HidSessionResult<Rz090581CapabilityDiagnostics?> result =
                await rz090581CapabilityDiagnosticsCommands.QueryAsync(
                    () => TransactionIdAssignment.Valid(AllocateTransactionForRead()),
                    cancellationToken).ConfigureAwait(false);
            if (result.Failure is not null)
            {
                ThrowReadFailure(result.Failure.Value, result.Diagnostic, cancellationToken,
                    nativeRetirement: result.NativeRetirement);
            }

            return result.Value;
        }
        finally
        {
            operationGate.Release();
        }
    }

    public async Task<bool?> QueryStartupAnimationAsync(
        CancellationToken cancellationToken)
    {
        if (!readEvidence.SupportsStartupAnimationQuery)
        {
            ThrowIfClosingOrDisposed();
            cancellationToken.ThrowIfCancellationRequested();
            return null;
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            EnsureUsable();
            byte transactionId = AllocateTransactionForRead();
            HidSessionResult<bool> result = await startupAnimationCommands.QueryAsync(
                transactionId,
                cancellationToken).ConfigureAwait(false);
            if (result.Failure is not null)
            {
                ThrowReadFailure(result.Failure.Value, result.Diagnostic, cancellationToken,
                    nativeRetirement: result.NativeRetirement);
            }

            return result.Value;
        }
        finally
        {
            operationGate.Release();
        }
    }

    public async Task<FunctionKeyPrimaryMode?> QueryFunctionKeyPrimaryAsync(
        CancellationToken cancellationToken)
    {
        if (!readEvidence.SupportsFunctionKeyPrimaryQuery)
        {
            ThrowIfClosingOrDisposed();
            cancellationToken.ThrowIfCancellationRequested();
            return null;
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            EnsureUsable();
            byte transactionId = AllocateTransactionForRead();
            HidSessionResult<FunctionKeyPrimaryMode> result =
                await functionKeyPrimaryCommands.QueryAsync(
                    transactionId,
                    cancellationToken).ConfigureAwait(false);
            if (result.Failure is not null)
            {
                ThrowReadFailure(result.Failure.Value, result.Diagnostic, cancellationToken,
                    nativeRetirement: result.NativeRetirement);
            }

            return result.Value;
        }
        finally
        {
            operationGate.Release();
        }
    }

    public async Task<bool?> QueryGamingModeAsync(CancellationToken cancellationToken)
    {
        if (!readEvidence.SupportsGamingModeQuery)
        {
            ThrowIfClosingOrDisposed();
            cancellationToken.ThrowIfCancellationRequested();
            return null;
        }

        await EnterAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            EnsureUsable();
            byte transactionId = AllocateTransactionForRead();
            HidSessionResult<bool> result = await gamingModeCommands.QueryAsync(
                transactionId,
                cancellationToken).ConfigureAwait(false);
            if (result.Failure is not null)
            {
                ThrowReadFailure(result.Failure.Value, result.Diagnostic, cancellationToken,
                    nativeRetirement: result.NativeRetirement);
            }

            return result.Value;
        }
        finally
        {
            operationGate.Release();
        }
    }

    public Task SetChargeLimitAsync(int percent, CancellationToken cancellationToken)
    {
        string? action = ChargeLimitAction(percent);
        if (action is null)
        {
            return Task.FromException(Unavailable(
                $"Charge limit {percent}% is not admitted for production use."));
        }

        return ExecuteSetterAsync(action, cancellationToken);
    }

    public Task SetPerformanceAsync(
        PerformancePreset value,
        CancellationToken cancellationToken)
    {
        IReadOnlyList<string>? actions = value switch
        {
            PerformancePreset.Balanced =>
                [PerformanceBalancedFirstAction, PerformanceBalancedSecondAction],
            PerformancePreset.Silent =>
                [PerformanceSilentFirstAction, PerformanceSilentSecondAction],
            PerformancePreset.Performance =>
                [PerformanceBoostFirstAction, PerformanceBoostSecondAction],
            PerformancePreset.BatterySaver =>
                [PerformanceBatterySaverFirstAction, PerformanceBatterySaverSecondAction],
            PerformancePreset.BatteryBalanced =>
                [PerformanceBatteryBalancedFirstAction, PerformanceBatteryBalancedSecondAction],
            _ => null,
        };
        bool directHyperBoostExit = CanExitHyperBoostDirectlyTo(value);
        return actions is null
            ? Task.FromException(Unavailable(
                $"Performance preset '{value}' is not admitted for production use."))
            : ExecuteThermalSettersAsync(
                actions,
                state => state.Performance == value && state.Fans == FanMode.Automatic,
                state => CanApplyAutomaticPerformanceFrom(state, value)
                    || (directHyperBoostExit && state.HyperBoostActive && state.Fans == FanMode.Automatic),
                "Performance changes require a confirmed Automatic thermal state or an admitted direct manual transition.",
                applyMaximumTiming: false,
                verifyFinalState: value is PerformancePreset.BatterySaver
                    or PerformancePreset.BatteryBalanced,
                cancellationToken,
                hyperBoostExitActions: directHyperBoostExit ? null :
                [
                    HyperBoostRestoreFirstAction,
                    HyperBoostRestoreSecondAction,
                ],
                hyperBoostExitCatalog: hyperBoostCatalog,
                requireExternalPowerOnDirectHyperBoostExit: directHyperBoostExit && value != PerformancePreset.Balanced,
                ordinaryControl: true);
    }

    private bool CanApplyAutomaticPerformanceFrom(
        ProductionPerformanceFanState state,
        PerformancePreset target) =>
        !state.HyperBoostActive
        && (state.Performance is not null && state.Fans == FanMode.Automatic
            || Capabilities.SupportsDirectManualFanTransitions
                && state.Fans == FanMode.Maximum
                && target is PerformancePreset.Silent
                    or PerformancePreset.Balanced
                    or PerformancePreset.Performance
                    or PerformancePreset.Custom
                    or PerformancePreset.BatterySaver
                    or PerformancePreset.BatteryBalanced);

    // Both exact models have an admitted direct mode-7 exit to these named
    // AC destinations. The captured Balanced exit is not a prerequisite.
    private bool CanExitHyperBoostDirectlyTo(PerformancePreset target) =>
        Capabilities.SupportsDirectManualFanTransitions
        && Capabilities.HyperBoostBaseModes?.AccessFor(target) == DeviceFeatureAccess.ReadWrite;

    public Task SetHyperBoostAsync(bool enabled, CancellationToken cancellationToken) =>
        SetHyperBoostAsync(enabled, PerformancePreset.Balanced, cancellationToken);

    public Task SetHyperBoostAsync(
        bool enabled,
        PerformancePreset baseMode,
        CancellationToken cancellationToken) => SetHyperBoostCoreAsync(
            enabled,
            baseMode,
            allowPadlessLifecycleValidation: false,
            cancellationToken);

    public Task SetHyperBoostAsync(
        bool enabled,
        PerformancePreset baseMode,
        bool requiresCoolingPad,
        CancellationToken cancellationToken) => SetHyperBoostCoreAsync(
            enabled,
            baseMode,
            allowPadlessLifecycleValidation: false,
            cancellationToken,
            requiresCoolingPad
                ? CoolingPadConnectionState.PresentExact
                : CoolingPadConnectionState.Absent);

    Task IPadlessHyperBoostLifecycleValidationPort
        .EnablePadlessHyperBoostLifecycleValidationAsync(
            CancellationToken cancellationToken) => SetHyperBoostCoreAsync(
                enabled: true,
                padlessHyperBoostLifecycleBaseMode,
                allowPadlessLifecycleValidation: true,
                cancellationToken);

    private Task SetHyperBoostCoreAsync(
        bool enabled,
        PerformancePreset baseMode,
        bool allowPadlessLifecycleValidation,
        CancellationToken cancellationToken,
        CoolingPadConnectionState? journaledPadState = null)
    {
        bool lifecycleValidation = enabled
            && allowPadlessLifecycleValidation
            && this.allowPadlessHyperBoostLifecycleValidation;
        if (Capabilities.HyperBoostAccess != DeviceFeatureAccess.ReadWrite
            || allowPadlessLifecycleValidation && !lifecycleValidation)
        {
            return Task.FromException(Unavailable(
                "HyperBoost control is not admitted for this exact device and firmware."));
        }

        DeviceFeatureAccess? baseAccess = Capabilities.HyperBoostBaseModes
            ?.AccessFor(baseMode)
            ?? (baseMode == PerformancePreset.Balanced
                ? Capabilities.HyperBoostAccess
                : null);
        if (baseAccess != DeviceFeatureAccess.ReadWrite)
        {
            return Task.FromException(Unavailable(
                $"Direct HyperBoost from '{baseMode}' is not admitted for this exact device and firmware."));
        }

        (IReadOnlyList<string> actions, DeviceCommandCatalog commandCatalog) = enabled
            ? ([HyperBoostEnableFirstAction, HyperBoostEnableSecondAction], hyperBoostCatalog)
            : RestoreHyperBoostTarget(baseMode);
        // The journaled pad path, or else the first eligibility observation, locks the pad
        // state for the whole transition. Where both a pad-present and a pad-less path are
        // admitted, no command may proceed under the other path.
        CoolingPadConnectionState? entryPadState = enabled ? journaledPadState : null;
        // Both admitted pad paths use the model's same mode-7 command pair.
        // Manual readback hides performance; retain the requested base as intent,
        // while fresh eligibility below locks and checks the selected pad path.
        bool directManualEntry = enabled
            && Capabilities.SupportsDirectManualFanTransitions;
        return ExecuteThermalSettersAsync(
            actions,
            state => state.HyperBoostActive == enabled
                && state.Fans == FanMode.Automatic
                && (enabled || state.Performance == baseMode),
            enabled
                ? state => !state.HyperBoostActive
                    && (state.Performance == baseMode
                            && state.Fans == FanMode.Automatic
                        || directManualEntry
                            && state.Fans == FanMode.Maximum)
                : state => state.HyperBoostActive && state.Fans == FanMode.Automatic,
            enabled
                ? $"HyperBoost requires confirmed {baseMode} performance with Automatic fans, or admitted direct entry from manual fan control."
                : $"Only a confirmed HyperBoost state can be restored directly to {baseMode}.",
            applyMaximumTiming: false,
            verifyFinalState: true,
            cancellationToken,
            commandCatalog: commandCatalog,
            validateEligibility: enabled
                ? async token => entryPadState = await ValidateHyperBoostEligibilityAsync(
                    baseMode,
                    lifecycleValidation,
                    entryPadState,
                    token).ConfigureAwait(false)
                : null,
            // Wherever a pad-present path exists, the pad state can change which path applies.
            revalidateEligibilityPerCommand: enabled
                && HyperBoostCapabilityPolicy.PadPresentEntryBaseMode(Capabilities) is not null,
            requiredPadStatePerCommand: () => entryPadState
                ?? (lifecycleValidation
                    ? CoolingPadConnectionState.Absent : CoolingPadConnectionState.PresentExact));
    }

    private (IReadOnlyList<string> Actions, DeviceCommandCatalog Catalog)
        RestoreHyperBoostTarget(PerformancePreset baseMode) => baseMode switch
        {
            PerformancePreset.Silent =>
                ([PerformanceSilentFirstAction, PerformanceSilentSecondAction], catalog),
            PerformancePreset.Performance =>
                ([PerformanceBoostFirstAction, PerformanceBoostSecondAction], catalog),
            // The Custom mode pair; the service then re-applies the saved CPU/GPU levels.
            PerformancePreset.Custom =>
                ([PerformanceCustomFirstAction, PerformanceCustomSecondAction], catalog),
            // Models without a dedicated HyperBoost restore pair restore Balanced directly.
            _ when !HasPair(hyperBoostCatalog, HyperBoostRestoreFirstAction, HyperBoostRestoreSecondAction) =>
                ([PerformanceBalancedFirstAction, PerformanceBalancedSecondAction], catalog),
            _ =>
                ([HyperBoostRestoreFirstAction, HyperBoostRestoreSecondAction], hyperBoostCatalog),
        };

    public Task SetCustomPerformanceAsync(
        CustomPerformanceSettings value,
        CancellationToken cancellationToken)
    {
        if (!CustomPerformanceSettings.IsWellFormed(value)
            || Capabilities.CustomPerformance?.Supports(value) != true)
        {
            return Task.FromException(KnownNotApplied(
                "The custom performance CPU/GPU combination is invalid."));
        }

        string? cpuAction = CustomPerformanceAction(
            CustomPerformanceDomain.Cpu,
            value.Cpu);
        string? gpuAction = CustomPerformanceAction(
            CustomPerformanceDomain.Gpu,
            value.Gpu);
        if (cpuAction is null || gpuAction is null)
        {
            return Task.FromException(Unavailable(
                "The custom performance CPU/GPU combination is not admitted."));
        }

        bool directHyperBoostExit = CanExitHyperBoostDirectlyTo(PerformancePreset.Custom);
        return ExecuteThermalSettersAsync(
            [
                PerformanceCustomFirstAction,
                PerformanceCustomSecondAction,
                cpuAction,
                gpuAction,
            ],
            state => state.Performance == PerformancePreset.Custom
                && state.Fans == FanMode.Automatic
                && state.CustomPerformance == value,
            state => state.HyperBoostActive
                ? directHyperBoostExit && state.Fans == FanMode.Automatic
                : state.Fans == FanMode.Automatic
                    || Capabilities.SupportsDirectManualFanTransitions && state.Fans == FanMode.Maximum,
            "Custom performance requires confirmed Automatic fans or an admitted direct manual transition.",
            applyMaximumTiming: false,
            verifyFinalState: true,
            cancellationToken,
            hyperBoostExitActions: directHyperBoostExit ? null :
            [
                HyperBoostRestoreFirstAction,
                HyperBoostRestoreSecondAction,
            ],
            hyperBoostExitCatalog: hyperBoostCatalog,
            requireExternalPowerOnDirectHyperBoostExit: directHyperBoostExit, ordinaryControl: true);
    }

    public Task SetFanModeAsync(
        FanMode value,
        CancellationToken cancellationToken)
    {
        if (admittedFanModes is not null && !admittedFanModes.Contains(value))
        {
            return Task.FromException(Unavailable(
                $"Fan mode '{value}' is not admitted for production use."));
        }

        if (value == FanMode.Maximum
            && Capabilities.SupportsDirectManualFanTransitions)
        {
            return SetFanTargetsWithStateAsync(
                fanSpeedRange.MaximumRpm,
                fanSpeedRange.MaximumRpm,
                cancellationToken);
        }

        if (value == FanMode.Automatic
            && Capabilities.SupportsDirectManualFanTransitions)
        {
            if (!Capabilities.FanModes.Contains(FanMode.Automatic))
            {
                return Task.FromException(Unavailable("Automatic fan control is not admitted."));
            }

            return ExecuteDynamicFanCommandsAsync(
                [
                    CreateFanStateCommand(ThermalChannel.First, 0x00, 0x00),
                    CreateFanStateCommand(ThermalChannel.Second, 0x00, 0x00),
                ],
                requireAutomaticEntry: false,
                cancellationToken);
        }

        IReadOnlyList<string>? actions = value switch
        {
            // The verified command that exits fixed maximum on this device is
            // the balanced automatic thermal state.
            FanMode.Automatic =>
                [PerformanceBalancedFirstAction, PerformanceBalancedSecondAction],
            FanMode.Maximum =>
                [
                    FanMaximumStateFirstAction,
                    FanMaximumStateSecondAction,
                    FanMaximumSpeedFirstAction,
                    FanMaximumSpeedSecondAction,
                ],
            _ => null,
        };
        return actions is null
            ? Task.FromException(Unavailable(
                $"Fan mode '{value}' is not admitted for production use."))
            : ExecuteThermalSettersAsync(
                actions,
                state => state.Fans == value && !state.HyperBoostActive,
                value == FanMode.Maximum
                    ? state => state.Performance == PerformancePreset.Balanced
                        && state.Fans == FanMode.Automatic
                    : state => !state.HyperBoostActive,
                value == FanMode.Maximum
                    ? "Maximum fan mode requires confirmed Balanced performance and Automatic fans."
                    : "Automatic fan mode could not be safely applied.",
                applyMaximumTiming: value == FanMode.Maximum,
                verifyFinalState: false,
                cancellationToken, ordinaryControl: true);
    }

    public Task SetFanControlAsync(
        FanControlSettings value,
        CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(value);
        if (value.Mode == FanMode.Stop)
        {
            if (!Capabilities.SupportsBatterySaverFanStop)
            {
                return Task.FromException(Unavailable("Battery Saver fan stop is not admitted."));
            }
            return ExecuteDynamicFanCommandsAsync(
                [
                    RequiredCommand(FanMaximumStateFirstAction),
                    RequiredCommand(FanMaximumStateSecondAction),
                    CreateFanSpeedCommand(ThermalChannel.First, 1500),
                    CreateFanSpeedCommand(ThermalChannel.Second, 1500),
                ], true, cancellationToken, batterySaverStop: true);
        }
        if (admittedFanModes is not null && !admittedFanModes.Contains(value.Mode))
        {
            return Task.FromException(Unavailable(
                $"Fan mode '{value.Mode}' is not admitted for production use."));
        }

        return value.Mode switch
        {
            FanMode.Automatic => SetFanModeAsync(FanMode.Automatic, cancellationToken),
            FanMode.Maximum => SetFanTargetsWithStateAsync(
                fanSpeedRange.MaximumRpm,
                fanSpeedRange.MaximumRpm,
                cancellationToken),
            FanMode.Fixed => SetFanTargetsWithStateAsync(
                value.FixedSpeedRpm,
                value.FixedSpeedRpm,
                cancellationToken),
            // Enter manual mode at maximum. The service-owned curve loop lowers
            // the targets only after obtaining fresh temperature readings.
            FanMode.ManualCurve => SetFanTargetsWithStateAsync(
                fanSpeedRange.MaximumRpm,
                fanSpeedRange.MaximumRpm,
                cancellationToken),
            _ => Task.FromException(Unavailable(
                $"Fan mode '{value.Mode}' is not admitted for production use.")),
        };
    }

    public Task SetFanTargetsAsync(
        int fan1Rpm,
        int fan2Rpm,
        CancellationToken cancellationToken)
    {
        ValidateFanSpeed(fan1Rpm, nameof(fan1Rpm));
        ValidateFanSpeed(fan2Rpm, nameof(fan2Rpm));
        return ExecuteDynamicFanCommandsAsync(
            [
                CreateFanSpeedCommand(ThermalChannel.First, fan1Rpm),
                CreateFanSpeedCommand(ThermalChannel.Second, fan2Rpm),
            ],
            requireAutomaticEntry: false,
            cancellationToken);
    }

    private Task SetFanTargetsWithStateAsync(
        int fan1Rpm,
        int fan2Rpm,
        CancellationToken cancellationToken)
    {
        ValidateFanSpeed(fan1Rpm, nameof(fan1Rpm));
        ValidateFanSpeed(fan2Rpm, nameof(fan2Rpm));
        return ExecuteDynamicFanCommandsAsync(
            [
                Capabilities.SupportsDirectManualFanTransitions
                    ? CreateFanStateCommand(ThermalChannel.First, 0x00, 0x01)
                    : RequiredCommand(FanMaximumStateFirstAction),
                Capabilities.SupportsDirectManualFanTransitions
                    ? CreateFanStateCommand(ThermalChannel.Second, 0x00, 0x01)
                    : RequiredCommand(FanMaximumStateSecondAction),
                CreateFanSpeedCommand(ThermalChannel.First, fan1Rpm),
                CreateFanSpeedCommand(ThermalChannel.Second, fan2Rpm),
            ],
            requireAutomaticEntry: true,
            cancellationToken);
    }

    private RazerCommandDefinition RequiredCommand(string action)
    {
        if (!catalog.TryGet(action, out RazerCommandDefinition? command) || command is null)
        {
            throw Unavailable(
                $"Thermal action '{action}' is not admitted for production use.");
        }

        return command;
    }

    private RazerCommandDefinition CreateFanSpeedCommand(
        ThermalChannel channel,
        int speedRpm)
    {
        string templateAction = channel == ThermalChannel.First
            ? FanMaximumSpeedFirstAction
            : FanMaximumSpeedSecondAction;
        byte[] payload = [0x01, (byte)channel, checked((byte)(speedRpm / 100))];
        if (Capabilities.SupportsDirectManualFanTransitions)
        {
            // Both exact MCU workers accept ordinary RPM requests in 100 RPM units.
            return new RazerCommandDefinition(ThermalModeProtocol.CommandClass, 0x01, payload, payload);
        }

        RazerCommandDefinition template = RequiredCommand(templateAction);
        return new RazerCommandDefinition(template.CommandClass, template.CommandId, payload, payload);
    }

    private void ValidateFanSpeed(int speedRpm, string parameterName)
    {
        if (!fanSpeedRange.Supports(speedRpm))
        {
            throw new ArgumentOutOfRangeException(
                parameterName,
                speedRpm,
                $"Fan speed is outside the admitted {fanSpeedRange.MinimumRpm:N0}-"
                + $"{fanSpeedRange.MaximumRpm:N0} RPM range or is not a "
                + $"{fanSpeedRange.StepRpm:N0} RPM step.");
        }
    }

    public Task ReleaseOwnedBatterySaverFanStopAsync(
        Func<bool> priorAuthorityAdmission, CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(priorAuthorityAdmission);
        return ExecuteDynamicFanCommandsAsync(
            [CreateFanStateCommand(ThermalChannel.First, 0x03, 0),
                CreateFanStateCommand(ThermalChannel.Second, 0x03, 0)],
            requireAutomaticEntry: false, cancellationToken,
            priorOwnedStopReleaseAdmission: priorAuthorityAdmission);
    }

    private async Task ExecuteDynamicFanCommandsAsync(
        IReadOnlyList<RazerCommandDefinition> commands,
        bool requireAutomaticEntry,
        CancellationToken cancellationToken,
        bool batterySaverStop = false,
        Func<bool>? priorOwnedStopReleaseAdmission = null)
    {
        if (cancellationToken.IsCancellationRequested)
        {
            throw KnownNotApplied("The fan write was canceled before submission.");
        }

        await EnterForWriteAsync(cancellationToken).ConfigureAwait(false);
        bool submitted = false;
        try
        {
            EnsureUsableForWrite();
            ProductionPerformanceFanState current;
            try
            {
                current = await QueryPerformanceFanStateCoreAsync(cancellationToken)
                    .ConfigureAwait(false);
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw;
            }
            catch (Exception exception)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.KnownNotApplied,
                    BladeWriteFailurePhase.ThermalPreWriteRead,
                    "The adjustable fan pre-write read failed before submission.",
                    exception);
            }
            if (batterySaverStop && (current.Performance != PerformancePreset.BatterySaver
                || current.HyperBoostActive || !BatterySaverStopSubmissionAllowed()))
            {
                throw KnownNotApplied("Battery Saver fan stop requires fresh cool, inactive-GPU battery admission.");
            }
            bool ownedStopRelease = priorOwnedStopReleaseAdmission is not null;
            if (ownedStopRelease && (!Capabilities.SupportsBatterySaverFanStop
                || priorOwnedStopReleaseAdmission!() != true || stopHardwareAdmission?.Invoke() != true
                || (await ClassifyBatterySaverFanStopAsync(current, cancellationToken, allowBatteryBalanced: true)
                    .ConfigureAwait(false)).Fans != FanMode.Stop))
            {
                throw KnownNotApplied("Owned fan-stop release requires fresh prior authority and the confirmed stopped tuple.");
            }
            bool manual = current.Fans == FanMode.Maximum;
            // A battery selector can persist after power changes. Classify the
            // fresh physical source before choosing the selector to write.
            bool batterySelectorState = !current.HyperBoostActive
                && current.Performance is PerformancePreset.BatterySaver
                    or PerformancePreset.BatteryBalanced;
            bool stateCommands = commands.Count >= 2
                && commands[0].CommandId == ThermalModeProtocol.SetCommandId
                && commands[0].Payload.Length == 4
                && commands[1].CommandId == ThermalModeProtocol.SetCommandId
                && commands[1].Payload.Length == 4;
            IReadOnlyList<RazerCommandDefinition> effectiveCommands = commands;
            ThermalWritePowerRequirement? powerRequirement = null;
            bool initialPowerAdmissionAvailable = false;
            bool unclassifiedBatteryHandback = false;
            ThermalModeState? preservedManualState = null;
            // Both exact MCU/EC paths write the selector separately from manual
            // flags. Preserve the selected mode on every confirmed external
            // source; the EC continues to manage the available input power.
            (byte Selector, ThermalModeState ManualState)? acPreset = Capabilities.SupportsDirectManualFanTransitions
                && stateCommands && (requireAutomaticEntry ? !manual : manual)
                ? current.Performance switch
                {
                    PerformancePreset.Performance => ((byte)0x02, ThermalModeState.PerformanceManual),
                    PerformancePreset.Custom => ((byte)0x04, ThermalModeState.CustomManual),
                    PerformancePreset.Silent => ((byte)0x05, ThermalModeState.SilentManual),
                    _ => null,
                }
                : null;
            if (batterySelectorState || acPreset is not null)
            {
                AdapterPowerState adapter = await QueryThermalWritePowerAsync(
                    submitted: false,
                    cancellationToken, allowUnclassifiedExternal: !batterySaverStop).ConfigureAwait(false);
                powerRequirement = ClassifyThermalWritePower(adapter)
                    ?? throw ThermalWritePowerFailure(
                        submitted: false,
                        "Direct manual fan entry requires a confirmed admitted battery or external power state.");
                // Handing manual fans back to Automatic keeps the battery preset the
                // firmware already reports. Entering manual fans in it stays refused.
                unclassifiedBatteryHandback = powerRequirement == ThermalWritePowerRequirement.UnclassifiedExternal
                    && batterySelectorState && !ownedStopRelease;
                if (unclassifiedBatteryHandback && (requireAutomaticEntry || !stateCommands))
                {
                    throw KnownNotApplied("Unclassified external power does not admit manual fans in a battery performance preset.");
                }
                initialPowerAdmissionAvailable = true;
                byte? selector = powerRequirement switch
                {
                    _ when batterySelectorState =>
                        current.Performance == PerformancePreset.BatterySaver ? (byte)0x03 : (byte)0x06,
                    ThermalWritePowerRequirement.FullPower or ThermalWritePowerRequirement.LimitedExternal or ThermalWritePowerRequirement.UnclassifiedExternal => acPreset?.Selector,
                    _ => null,
                };
                if (requireAutomaticEntry && acPreset is not null
                    && powerRequirement == ThermalWritePowerRequirement.Battery)
                {
                    throw KnownNotApplied("An AC performance selector cannot enter manual fans on battery.");
                }
                if (selector is { } mode && stateCommands)
                {
                    byte fanValue = requireAutomaticEntry ? (byte)0x01 : (byte)0x00;
                    effectiveCommands =
                    [
                        CreateFanStateCommand(ThermalChannel.First, mode, fanValue),
                        CreateFanStateCommand(ThermalChannel.Second, mode, fanValue),
                        .. commands.Skip(2),
                    ];
                    if (ownedStopRelease || powerRequirement is ThermalWritePowerRequirement.FullPower
                        or ThermalWritePowerRequirement.LimitedExternal or ThermalWritePowerRequirement.UnclassifiedExternal)
                    {
                        // The owned-stop release and the unclassified handback only change
                        // the captured Auto bit on the freshly confirmed selector3/6. They
                        // never select Balanced0.
                        preservedManualState = ownedStopRelease || unclassifiedBatteryHandback
                            ? current.Performance == PerformancePreset.BatterySaver
                                ? ThermalModeState.BatterySaverManual : ThermalModeState.BatteryBalancedManual
                            : acPreset?.ManualState;
                    }
                }
            }
            if (batterySaverStop && powerRequirement != ThermalWritePowerRequirement.Battery)
            {
                throw KnownNotApplied("Battery Saver fan stop requires confirmed battery power.");
            }
            if (requireAutomaticEntry)
            {
                if (!manual
                    && (!Capabilities.SupportsDirectManualFanTransitions
                        ? current.Fans != FanMode.Automatic
                            || current.HyperBoostActive
                            || current.Performance != PerformancePreset.Balanced
                        : !IsDirectManualFanAutomaticEntryState(current)))
                {
                    throw KnownNotApplied(
                        Capabilities.SupportsDirectManualFanTransitions
                            ? "Fixed and manual fan control require a confirmed admitted non-HyperBoost Automatic state."
                            : "Fixed and manual fan control require confirmed Balanced performance and Automatic fans.");
                }
            }
            else if (!manual)
            {
                if (stateCommands)
                {
                    return;
                }

                throw KnownNotApplied(
                    "Manual fan targets were not written because firmware is no longer in manual fan mode.");
            }

            if (preservedManualState == ThermalModeState.CustomManual)
            {
                // Synapse reapplies Custom CPU/GPU levels after selecting fan mode.
                // Use the freshly read levels and the existing exact-model setters.
                if (current.CustomPerformance is not { } custom
                    || Capabilities.CustomPerformance?.Supports(custom) != true
                    || CustomPerformanceAction(CustomPerformanceDomain.Cpu, custom.Cpu) is not { } cpuAction
                    || CustomPerformanceAction(CustomPerformanceDomain.Gpu, custom.Gpu) is not { } gpuAction
                    || !catalog.TryGet(cpuAction, out RazerCommandDefinition? cpuCommand) || cpuCommand is null
                    || !catalog.TryGet(gpuAction, out RazerCommandDefinition? gpuCommand) || gpuCommand is null)
                {
                    if (requireAutomaticEntry)
                    {
                        throw KnownNotApplied("Custom manual fans require restorable CPU and GPU levels.");
                    }

                    // This handback cannot safely reapply the observed levels.
                    // Release manual ownership through the admitted Balanced pair.
                    effectiveCommands = commands;
                    preservedManualState = null;
                }
                else
                {
                    effectiveCommands = [.. effectiveCommands, cpuCommand, gpuCommand];
                }
            }

            int firstCommand = manual && requireAutomaticEntry ? 2 : 0;
            for (int index = firstCommand; index < effectiveCommands.Count; index++)
            {
                RazerCommandDefinition command = effectiveCommands[index];
                cancellationToken.ThrowIfCancellationRequested();
                if (requireAutomaticEntry && preservedManualState is { } expected && index == 2)
                {
                    if (await QueryThermalModeStateCoreAsync(cancellationToken).ConfigureAwait(false) != expected)
                    {
                        throw Indeterminate("The manual fan selector did not retain the active performance preset.");
                    }
                }
                if (powerRequirement is { } requiredPower)
                {
                    if (initialPowerAdmissionAvailable)
                    {
                        initialPowerAdmissionAvailable = false;
                    }
                    else
                    {
                        await EnsureThermalWritePowerAsync(
                            requiredPower,
                            submitted,
                            cancellationToken).ConfigureAwait(false);
                    }
                }
                if (batterySaverStop && !BatterySaverStopSubmissionAllowed())
                {
                    if (submitted)
                    {
                        throw Indeterminate("Battery Saver fan-stop cooling admission changed after submission.");
                    }
                    throw KnownNotApplied("Battery Saver fan-stop cooling admission is unavailable.");
                }
                PowerSource? ordinarySource = !batterySaverStop && !current.HyperBoostActive
                    ? await AdmitOrdinaryThermalCommandAsync(command, submitted, allowBattery: true,
                        cancellationToken, allowPreservedBatteryAuto: ownedStopRelease || unclassifiedBatteryHandback).ConfigureAwait(false) : null;
                if (ownedStopRelease || unclassifiedBatteryHandback)
                {
                    // Preserve the current selector even if another controller changes
                    // it between channels. The first accepted Auto bit is staged proof,
                    // not a reason to reset a later observed preset back to the baseline.
                    await RequireOwnedStopReleaseStageAsync(command.Payload[2], index, submitted,
                        cancellationToken).ConfigureAwait(false);
                }
                bool hadPriorSubmission = submitted;
                submitted = true;
                HidSessionResult<ReadOnlyMemory<byte>> result = await session.ExecuteAsync(
                    new RazerCommandSpec(
                        command.CommandClass,
                        command.CommandId,
                        command.Payload.ToArray(),
                        command.Payload.Length,
                        payload => payload.Span.SequenceEqual(command.Payload.AsSpan()))
                    {
                        SubmissionAllowed = WithStopRestorationAdmission(batterySaverStop
                            ? BatterySaverStopSubmissionAllowed
                            : ownedStopRelease ? () => priorOwnedStopReleaseAdmission!()
                                && stopHardwareAdmission?.Invoke() == true
                                && OrdinarySourceUnchanged(ordinarySource)
                            : ordinarySource.HasValue ? () => OrdinarySourceUnchanged(ordinarySource) : null),
                    },
                    AllocateTransaction,
                    exchangeTimeout,
                    cancellationToken).ConfigureAwait(false);
                if (result.Failure is not null
                    || !result.Value.Span.SequenceEqual(command.Payload.AsSpan()))
                {
                    bool manualEntryCommand = requireAutomaticEntry && index < 2;
                    bool customLevelCommand = command.CommandId == 0x07;
                    string stage = manualEntryCommand ? "manual entry"
                        : customLevelCommand ? "Custom level"
                        : stateCommands && index < 2 ? "Automatic handback" : "fan target";
                    int stageIndex = manualEntryCommand
                        ? index + 1
                        : customLevelCommand
                            ? index - commands.Count + 1
                            : requireAutomaticEntry ? index - 1 : index + 1;
                    string failure = result.Failure?.ToString()
                        ?? "UnexpectedAcknowledgement";
                    // The legacy target-only continuation cannot verify the
                    // retained preset or restore Custom levels after uncertainty.
                    BladeWriteFailurePhase failurePhase = manualEntryCommand && preservedManualState is null
                        ? index == 0
                            ? BladeWriteFailurePhase
                                .AdjustableFanFirstManualEntrySubmission
                            : BladeWriteFailurePhase
                                .AdjustableFanSecondManualEntrySubmission
                        : BladeWriteFailurePhase.Unspecified;

                    if (result.Failure is { } knownFailure
                        && !hadPriorSubmission
                        && IsKnownNotAppliedWriteFailure(knownFailure, result.Diagnostic))
                    {
                        submitted = false;
                        throw new BladeWriteException(
                            WriteSubmissionState.KnownNotApplied,
                            failurePhase,
                            "The adjustable fan command was definitively not applied.")
                        {
                            Diagnostic = result.Diagnostic,
                            CommandClass = command.CommandClass,
                            CommandId = command.CommandId,
                        };
                    }

                    poisoned = true;
                    throw new BladeWriteException(
                        WriteSubmissionState.Indeterminate,
                        failurePhase,
                        "The adjustable fan write outcome is indeterminate after "
                        + $"{stage} channel {stageIndex} of 2 ({failure}).")
                    {
                        Diagnostic = result.Diagnostic,
                        CommandClass = command.CommandClass,
                        CommandId = command.CommandId,
                    };
                }

                if (index < effectiveCommands.Count - 1)
                {
                    await Task.Delay(
                        ThermalWriteTiming.MaximumInterCommandDelay(index),
                        cancellationToken).ConfigureAwait(false);
                }
            }
            if (preservedManualState is not null)
            {
                ProductionPerformanceFanState confirmed = await QueryPerformanceFanStateCoreAsync(cancellationToken)
                    .ConfigureAwait(false);
                FanMode expectedFans = requireAutomaticEntry ? FanMode.Maximum : FanMode.Automatic;
                if (confirmed.Fans != expectedFans || confirmed.Performance != current.Performance
                    || confirmed.CustomPerformance != current.CustomPerformance)
                {
                    throw Indeterminate("The fan transition did not retain the confirmed performance settings.");
                }
            }
            if (batterySaverStop)
            {
                ProductionPerformanceFanState readback = await QueryPerformanceFanStateCoreAsync(cancellationToken)
                    .ConfigureAwait(false);
                readback = await ClassifyBatterySaverFanStopAsync(readback, cancellationToken)
                    .ConfigureAwait(false);
                if (readback.Fans != FanMode.Stop)
                {
                    poisoned = true;
                    throw Indeterminate("Battery Saver fan-stop target readback did not match.");
                }
            }
        }
        catch (BladeWriteException)
        {
            if (submitted)
            {
                poisoned = true;
            }
            throw;
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            if (submitted)
            {
                poisoned = true;
                throw Indeterminate(
                    "The adjustable fan write was canceled after submission became possible.");
            }

            throw KnownNotApplied("The fan write was canceled before submission.");
        }
        catch (Exception exception)
        {
            if (submitted)
            {
                poisoned = true;
            }

            throw new BladeWriteException(
                submitted
                    ? WriteSubmissionState.Indeterminate
                    : WriteSubmissionState.KnownNotApplied,
                submitted
                    ? "The adjustable fan write outcome is indeterminate."
                    : "The adjustable fan write was not applied.",
                exception);
        }
        finally
        {
            operationGate.Release();
        }
    }

    private async Task RequireOwnedStopReleaseStageAsync(
        byte selector, int completedChannels, bool submitted, CancellationToken cancellationToken)
    {
        foreach (ThermalChannel channel in new[] { ThermalChannel.First, ThermalChannel.Second })
        {
            ReadOnlyMemory<byte> state = await QueryThermalChannelAsync(channel, cancellationToken)
                .ConfigureAwait(false);
            byte expectedManual = (byte)((byte)channel <= completedChannels ? 0 : 1);
            // The controller can keep one manual flag for both channels, so the
            // first accepted Auto write may already read back on the second.
            bool propagatedAutomatic = completedChannels > 0 && state.Span[3] == 0;
            if (state.Span[2] != selector || state.Span[3] != expectedManual && !propagatedAutomatic)
            {
                const string message =
                    "The current preset or staged manual flags changed during the Automatic fan handback.";
                throw submitted ? Indeterminate(message) : ThermalWritePowerFailure(submitted, message);
            }
        }
    }

    internal static bool IsDirectManualFanAutomaticEntryState(
        ProductionPerformanceFanState state) =>
        state.Fans == FanMode.Automatic
        && !state.HyperBoostActive
        && state.Performance is PerformancePreset.Silent
            or PerformancePreset.Balanced
            or PerformancePreset.Performance
            or PerformancePreset.Custom
            or PerformancePreset.BatterySaver
            or PerformancePreset.BatteryBalanced;

    private static RazerCommandDefinition CreateFanStateCommand(
        ThermalChannel channel,
        byte mode,
        byte fanValue)
    {
        byte[] payload = [0x01, (byte)channel, mode, fanValue];
        return new RazerCommandDefinition(
            ThermalModeProtocol.CommandClass,
            ThermalModeProtocol.SetCommandId,
            payload,
            payload);
    }

    private enum ThermalWritePowerRequirement
    {
        Battery,
        LimitedExternal,
        FullPower,
        UnclassifiedExternal,
    }

    private static bool IsLimitedExternalAdapter(AdapterPowerState adapter) =>
        HyperBoostValidationPower.IsAdmittedLimitedExternalPower(adapter);

    private ThermalWritePowerRequirement? ClassifyThermalWritePower(
        AdapterPowerState adapter)
    {
        if (adapter == AdapterPowerState.Unknown && supportsOrdinaryThermalControlOnUnclassifiedExternalPower
            && capturePowerSource is not null && OrdinaryThermalPowerAdmission.ExternalPresence(capturePowerSource()))
        {
            return ThermalWritePowerRequirement.UnclassifiedExternal;
        }
        if (admittedAdapterPowerStates?.Contains(adapter) != true)
        {
            return null;
        }

        if (adapter == AdapterPowerState.Battery)
        {
            return ThermalWritePowerRequirement.Battery;
        }

        if (HyperBoostValidationPower.IsAdmittedFullPower(adapter))
        {
            return ThermalWritePowerRequirement.FullPower;
        }

        return IsLimitedExternalAdapter(adapter)
            ? ThermalWritePowerRequirement.LimitedExternal
            : null;
    }

    private async Task EnsureThermalWritePowerAsync(
        ThermalWritePowerRequirement requiredPower,
        bool submitted,
        CancellationToken cancellationToken)
    {
        AdapterPowerState adapter = await QueryThermalWritePowerAsync(
            submitted,
            cancellationToken, allowUnclassifiedExternal: requiredPower == ThermalWritePowerRequirement.UnclassifiedExternal)
            .ConfigureAwait(false);
        if (ClassifyThermalWritePower(adapter) != requiredPower)
        {
            throw ThermalWritePowerFailure(
                submitted,
                "The required adapter power was not confirmed for the thermal write.");
        }
    }

    private async Task<AdapterPowerState> QueryThermalWritePowerAsync(
        bool submitted,
        CancellationToken cancellationToken, bool allowUnclassifiedExternal = false)
    {
        if (!readEvidence.SupportsAdapterPowerQuery
            || admittedAdapterPowerStates is null)
        {
            throw ThermalWritePowerFailure(
                submitted,
                "The thermal write requires fresh adapter-power evidence.");
        }

        HidSessionResult<AdapterPowerState> result;
        try
        {
            result = await adapterPowerCommands.QueryAsync(
                AllocateTransactionForRead(),
                cancellationToken).ConfigureAwait(false);
            cancellationToken.ThrowIfCancellationRequested();
            if (allowUnclassifiedExternal && CanUseUnclassifiedAdapterResponse(result))
            {
                if (result.Failure is not null || result.Value == AdapterPowerState.Unknown)
                {
                    return AdapterPowerState.Unknown;
                }
            }
            if (result.Failure is not null)
            {
                ThrowReadFailure(
                    result.Failure.Value,
                    result.Diagnostic,
                    cancellationToken,
                    nativeRetirement: result.NativeRetirement);
            }
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            throw;
        }
        catch (Exception exception)
        {
            throw ThermalWritePowerFailure(
                submitted,
                "The thermal adapter-power admission read failed.",
                exception);
        }

        if (allowUnclassifiedExternal && result.Value == AdapterPowerState.Unknown)
        {
            throw ThermalWritePowerFailure(submitted,
                "Unavailable adapter classification lacks a completed correlated response.");
        }
        return result.Value;
    }

    private BladeWriteException ThermalWritePowerFailure(
        bool submitted,
        string message,
        Exception? innerException = null)
    {
        if (submitted)
        {
            poisoned = true;
        }

        return new BladeWriteException(
            submitted
                ? WriteSubmissionState.Indeterminate
                : WriteSubmissionState.KnownNotApplied,
            submitted
                ? BladeWriteFailurePhase.Unspecified
                : BladeWriteFailurePhase.ThermalPreWriteRead,
            submitted
                ? "The thermal write outcome is indeterminate because power admission was lost after a prior command."
                : message,
            innerException);
    }

    public Task SetProtectionOffAsync(CancellationToken cancellationToken)
    {
        if (!readEvidence.SupportsTemporaryFullChargeQuery)
        {
            return Task.FromException(Unavailable(
                "Battery protection-off is unavailable without admitted temporary-state readback."));
        }

        return ExecuteSetterAsync(ProtectionOffAction, cancellationToken);
    }

    public Task SetTemporaryFullChargeAsync(
        bool enabled,
        CancellationToken cancellationToken)
    {
        if (!Capabilities.SupportsTemporaryFullCharge)
        {
            return Task.FromException(Unavailable(
                "Temporary full charge requires admitted enable, cancel, and readback commands."));
        }

        return ExecuteSetterAsync(
            enabled ? TemporaryEnableAction : TemporaryCancelAction,
            cancellationToken,
            RequireNoOtherPowerModeSettingsAsync);
    }

    /// <summary>
    /// On every model that uses it, 07/0F replaces the whole Power Mode Control
    /// byte. The admitted payloads are only 0x00 and 0x04, so a write is sent only
    /// when a fresh read in the same write session shows the other bits clear.
    /// Combined payloads are uncaptured and are never written.
    /// </summary>
    private async Task RequireNoOtherPowerModeSettingsAsync(
        CancellationToken cancellationToken)
    {
        HidSessionResult<TemporaryFullChargeReading> reading;
        try
        {
            reading = await temporaryCommands.QueryReadingAsync(
                AllocateTransactionForRead(),
                cancellationToken).ConfigureAwait(false);
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            throw KnownNotApplied("The battery write was canceled before submission.");
        }
        catch (Exception exception)
        {
            throw new BladeWriteException(
                WriteSubmissionState.KnownNotApplied,
                "The temporary full charge pre-write read failed before submission.",
                exception);
        }

        if (reading.Failure is not null)
        {
            if (cancellationToken.IsCancellationRequested)
            {
                throw KnownNotApplied("The battery write was canceled before submission.");
            }

            throw KnownNotApplied(
                "The temporary full charge pre-write read failed before submission.");
        }

        if (reading.Value.OtherSettings != 0)
        {
            throw KnownNotApplied(TemporaryFullChargeProtocol.OtherSettingsBlockMessage(
                reading.Value.OtherSettings));
        }
    }

    public Task ApplyOneShotLaptopControlAsync(
        ApplyOneShotLaptopControl value,
        CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(value);
        if (!value.IsWellFormed())
        {
            return Task.FromException(KnownNotApplied(
                "The one-shot laptop control request is invalid."));
        }

        string? action = value.Control switch
        {
            OneShotLaptopControl.StartupAnimation => value.Enabled is true
                ? StartupAnimationOnAction
                : StartupAnimationOffAction,
            OneShotLaptopControl.FunctionKeyPrimary => value.FunctionKeyMode switch
            {
                FunctionKeyPrimaryMode.FunctionKeys => FunctionKeysPrimaryAction,
                FunctionKeyPrimaryMode.MultimediaKeys => MultimediaKeysPrimaryAction,
                _ => null,
            },
            OneShotLaptopControl.GamingMode => value.Enabled is true
                ? GamingModeOnAction
                : GamingModeOffAction,
            OneShotLaptopControl.MicrophoneMuteIndicator => value.Enabled is true
                ? MicrophoneMuteIndicatorOnAction
                : MicrophoneMuteIndicatorOffAction,
            _ => null,
        };
        if (action is null
            || !catalog.TryGet(action, out RazerCommandDefinition? command)
            || command is null
            || !command.OneShotOnly)
        {
            return Task.FromException(Unavailable(
                $"One-shot laptop control '{value.Control}' is not admitted for production use."));
        }

        return ExecuteSetterAsync(action, cancellationToken);
    }

    public ValueTask DisposeAsync()
    {
        lock (lifecycleSync)
        {
            if (disposalTask is null)
            {
                closing = true;
                disposalTask = DisposeCoreAsync();
            }

            return new ValueTask(disposalTask);
        }
    }

    private async Task DisposeCoreAsync()
    {
        await operationGate.WaitAsync().ConfigureAwait(false);
        try
        {
            await ownedSession.DisposeAsync().ConfigureAwait(false);
        }
        finally
        {
            lock (lifecycleSync)
            {
                disposed = true;
            }

            operationGate.Release();
        }
    }

    internal static DeviceCapabilities CreateCapabilities(
        DeviceCommandCatalog catalog,
        ProductionBatteryReadEvidence readEvidence,
        FanSpeedRange? fanSpeedRange = null,
        IReadOnlySet<FanMode>? admittedFanModes = null,
        CustomPerformanceCapabilities? customPerformanceCapabilities = null,
        CpuPowerLimitCapabilities? cpuPowerLimitCapabilities = null,
        CpuVoltageOptimizerCapabilities? cpuVoltageOptimizerCapabilities = null,
        GpuOverclockCapabilities? gpuOverclockCapabilities = null,
        IReadOnlyList<PowerSourceBehaviorObservation>? observedPowerSourceBehaviors = null,
        DeviceFeatureAccess? hyperBoostAccess = null,
        DeviceFeatureAccess? hyperBoostWithoutCoolingPadAccess = null,
        HyperBoostBaseModeCapabilities? hyperBoostBaseModes = null,
        bool supportsDirectManualFanTransitions = false,
        ThxAudioCapabilities? thxAudioCapabilities = null,
        bool supportsBatterySaverFanStop = false,
        bool supportsOrdinaryThermalControlOnUnclassifiedExternalPower = false,
        LocalDimmingCapabilities? localDimmingCapabilities = null)
    {
        var limits = new HashSet<int>();
        foreach ((int percent, string action) in ChargeLimitActions)
        {
            if (catalog.TryGet(action, out _))
            {
                limits.Add(percent);
            }
        }

        bool protectionOff = readEvidence.SupportsTemporaryFullChargeQuery
            && catalog.TryGet(ProtectionOffAction, out _);
        bool temporaryFullCharge = readEvidence.SupportsTemporaryFullChargeQuery
            && catalog.TryGet(TemporaryEnableAction, out _)
            && catalog.TryGet(TemporaryCancelAction, out _);

        var performance = new HashSet<PerformancePreset>();
        if (HasPair(catalog, PerformanceBalancedFirstAction, PerformanceBalancedSecondAction))
        {
            performance.Add(PerformancePreset.Balanced);
        }

        if (HasPair(catalog, PerformanceSilentFirstAction, PerformanceSilentSecondAction))
        {
            performance.Add(PerformancePreset.Silent);
        }

        if (HasPair(catalog, PerformanceBoostFirstAction, PerformanceBoostSecondAction))
        {
            performance.Add(PerformancePreset.Performance);
        }

        if (HasPair(
                catalog,
                PerformanceBatterySaverFirstAction,
                PerformanceBatterySaverSecondAction))
        {
            performance.Add(PerformancePreset.BatterySaver);
        }

        if (HasPair(
                catalog,
                PerformanceBatteryBalancedFirstAction,
                PerformanceBatteryBalancedSecondAction))
        {
            performance.Add(PerformancePreset.BatteryBalanced);
        }

        if (HasPair(catalog, PerformanceCustomFirstAction, PerformanceCustomSecondAction)
            && HasAll(
                catalog,
                CustomCpuLowAction,
                CustomCpuMediumAction,
                CustomCpuHighAction,
                CustomGpuLowAction,
                CustomGpuMediumAction,
                CustomGpuHighAction))
        {
            performance.Add(PerformancePreset.Custom);
        }

        var fans = new HashSet<FanMode>();
        if (performance.Contains(PerformancePreset.Balanced))
        {
            fans.Add(FanMode.Automatic);
            if (HasAll(
                    catalog,
                    FanMaximumStateFirstAction,
                    FanMaximumStateSecondAction,
                    FanMaximumSpeedFirstAction,
                    FanMaximumSpeedSecondAction))
            {
                fans.Add(FanMode.Maximum);
                // Multiple captured fixed targets (2,000, 2,100, 3,700 and
                // 5,400 RPM) establish the target-byte formula and bounds.
                // Synapse uses the same admitted state/speed commands for its
                // host-rendered manual curves.
                fans.Add(FanMode.Fixed);
                fans.Add(FanMode.ManualCurve);
            }
        }

        if (admittedFanModes is not null)
        {
            fans.IntersectWith(admittedFanModes);
        }

        FanSpeedRange? admittedFanSpeedRange =
            fans.Any(mode => mode is FanMode.Fixed or FanMode.ManualCurve or FanMode.Maximum)
                ? fanSpeedRange ?? FanSpeedRange.Standard
                : null;

        var oneShotControls = new HashSet<OneShotLaptopControl>();
        if (HasOneShotPair(catalog, StartupAnimationOnAction, StartupAnimationOffAction))
        {
            oneShotControls.Add(OneShotLaptopControl.StartupAnimation);
        }
        if (HasOneShotPair(catalog, FunctionKeysPrimaryAction, MultimediaKeysPrimaryAction))
        {
            oneShotControls.Add(OneShotLaptopControl.FunctionKeyPrimary);
        }
        if (HasOneShotPair(catalog, GamingModeOnAction, GamingModeOffAction))
        {
            oneShotControls.Add(OneShotLaptopControl.GamingMode);
        }
        if (HasOneShotPair(
                catalog,
                MicrophoneMuteIndicatorOnAction,
                MicrophoneMuteIndicatorOffAction))
        {
            oneShotControls.Add(OneShotLaptopControl.MicrophoneMuteIndicator);
        }

        return new DeviceCapabilities(
            performance,
            fans,
            new HashSet<LightingEffect>(),
            limits,
            protectionOff,
            SupportsTemporaryFullCharge: temporaryFullCharge)
        {
            OneShotLaptopControls = oneShotControls,
            FanSpeedRange = admittedFanSpeedRange,
            CustomPerformance = performance.Contains(PerformancePreset.Custom)
                ? customPerformanceCapabilities ?? new CustomPerformanceCapabilities(
                    (from cpu in new[] { CustomPerformanceLevel.Low, CustomPerformanceLevel.Medium, CustomPerformanceLevel.High }
                     from gpu in new[] { CustomPerformanceLevel.Low, CustomPerformanceLevel.Medium, CustomPerformanceLevel.High }
                     where (cpu, gpu) is not (CustomPerformanceLevel.High, CustomPerformanceLevel.High)
                     select new CustomPerformanceCombination(cpu, gpu)).ToHashSet())
                : null,
            CpuPowerLimit = cpuPowerLimitCapabilities,
            CpuVoltageOptimizer = cpuVoltageOptimizerCapabilities,
            GpuOverclock = gpuOverclockCapabilities,
            HyperBoostAccess = hyperBoostAccess,
            HyperBoostWithoutCoolingPadAccess = hyperBoostWithoutCoolingPadAccess,
            HyperBoostBaseModes = hyperBoostBaseModes,
            SupportsOrdinaryThermalControlOnUnclassifiedExternalPower = supportsOrdinaryThermalControlOnUnclassifiedExternalPower,
            SupportsDirectManualFanTransitions = supportsDirectManualFanTransitions
                && HasDirectManualFanCommandSet(catalog),
            SupportsManualFansOnLimitedPower = supportsDirectManualFanTransitions
                && HasDirectManualFanCommandSet(catalog),
            ObservedPowerSourceBehaviors = observedPowerSourceBehaviors is null
                ? []
                : [.. observedPowerSourceBehaviors],
            ThxAudio = thxAudioCapabilities,
            LocalDimming = localDimmingCapabilities,
            SupportsBatterySaverFanStop = supportsBatterySaverFanStop
                && supportsDirectManualFanTransitions && HasDirectManualFanCommandSet(catalog),
        };
    }

    private static bool HasPair(
        DeviceCommandCatalog catalog,
        string firstAction,
        string secondAction) =>
        catalog.TryGet(firstAction, out _)
        && catalog.TryGet(secondAction, out _);

    internal static bool HasDirectManualFanCommandSet(DeviceCommandCatalog catalog) =>
        HasAll(
            catalog,
            FanMaximumStateFirstAction,
            FanMaximumStateSecondAction,
            FanMaximumSpeedFirstAction,
            FanMaximumSpeedSecondAction);

    internal static bool HasHyperBoostCommandSet(DeviceCommandCatalog catalog) =>
        HasPair(catalog, HyperBoostEnableFirstAction, HyperBoostEnableSecondAction)
        && HasPair(catalog, HyperBoostRestoreFirstAction, HyperBoostRestoreSecondAction);

    internal static bool HasHyperBoostCommandSet(
        DeviceCommandCatalog hyperBoostCatalog,
        DeviceCommandCatalog restorationCatalog,
        HyperBoostBaseModeCapabilities? baseModes)
    {
        if (baseModes is null)
        {
            return HasHyperBoostCommandSet(hyperBoostCatalog);
        }
        PerformancePreset[] writable = new[]
        {
            PerformancePreset.Silent, PerformancePreset.Balanced, PerformancePreset.Performance,
            PerformancePreset.Custom,
        }.Where(mode => baseModes.AccessFor(mode) == DeviceFeatureAccess.ReadWrite).ToArray();
        return HasPair(hyperBoostCatalog, HyperBoostEnableFirstAction, HyperBoostEnableSecondAction)
            && writable.Length > 0
            && writable.All(mode => mode == PerformancePreset.Balanced
                ? HasPair(hyperBoostCatalog, HyperBoostRestoreFirstAction, HyperBoostRestoreSecondAction)
                    || HasPerformancePair(restorationCatalog, mode)
                : HasPerformancePair(restorationCatalog, mode));
    }

    internal static bool HasPerformancePair(
        DeviceCommandCatalog catalog,
        PerformancePreset preset) => preset switch
        {
            PerformancePreset.Silent =>
                HasPair(catalog, PerformanceSilentFirstAction, PerformanceSilentSecondAction),
            PerformancePreset.Balanced =>
                HasPair(catalog, PerformanceBalancedFirstAction, PerformanceBalancedSecondAction),
            PerformancePreset.Performance =>
                HasPair(catalog, PerformanceBoostFirstAction, PerformanceBoostSecondAction),
            PerformancePreset.Custom =>
                HasPair(catalog, PerformanceCustomFirstAction, PerformanceCustomSecondAction),
            _ => false,
        };

    private static bool HasOneShotPair(
        DeviceCommandCatalog catalog,
        string firstAction,
        string secondAction) =>
        catalog.TryGet(firstAction, out RazerCommandDefinition? first)
        && first is { OneShotOnly: true }
        && catalog.TryGet(secondAction, out RazerCommandDefinition? second)
        && second is { OneShotOnly: true };

    private static bool HasAll(
        DeviceCommandCatalog catalog,
        params string[] actions) =>
        actions.All(action => catalog.TryGet(action, out _));

    private static readonly (int Percent, string Action)[] ChargeLimitActions =
    [
        (50, Limit50Action),
        (55, Limit55Action),
        (60, Limit60Action),
        (65, Limit65Action),
        (70, Limit70Action),
        (75, Limit75Action),
        (80, Limit80Action),
    ];

    private static string? ChargeLimitAction(int percent)
    {
        foreach ((int admittedPercent, string action) in ChargeLimitActions)
        {
            if (admittedPercent == percent)
            {
                return action;
            }
        }

        return null;
    }

    private static string? CustomPerformanceAction(
        CustomPerformanceDomain domain,
        CustomPerformanceLevel level) => (domain, level) switch
        {
            (CustomPerformanceDomain.Cpu, CustomPerformanceLevel.Low) =>
                CustomCpuLowAction,
            (CustomPerformanceDomain.Cpu, CustomPerformanceLevel.Medium) =>
                CustomCpuMediumAction,
            (CustomPerformanceDomain.Cpu, CustomPerformanceLevel.High) =>
                CustomCpuHighAction,
            (CustomPerformanceDomain.Gpu, CustomPerformanceLevel.Low) =>
                CustomGpuLowAction,
            (CustomPerformanceDomain.Gpu, CustomPerformanceLevel.Medium) =>
                CustomGpuMediumAction,
            (CustomPerformanceDomain.Gpu, CustomPerformanceLevel.High) =>
                CustomGpuHighAction,
            _ => null,
        };

    private async Task ExecuteSetterAsync(
        string action,
        CancellationToken cancellationToken,
        Func<CancellationToken, Task>? preWriteCheck = null)
    {
        if (cancellationToken.IsCancellationRequested)
        {
            throw KnownNotApplied("The battery write was canceled before submission.");
        }

        if (!catalog.TryGet(action, out RazerCommandDefinition? command) || command is null)
        {
            throw Unavailable($"Battery action '{action}' is not admitted for production use.");
        }

        await EnterForWriteAsync(cancellationToken).ConfigureAwait(false);

        try
        {
            EnsureUsableForWrite();
            if (preWriteCheck is not null)
            {
                // Runs under the same operation gate; it throws KnownNotApplied
                // without submitting anything when the write is not admitted.
                await preWriteCheck(cancellationToken).ConfigureAwait(false);
                EnsureUsableForWrite();
            }

            HidSessionResult<ReadOnlyMemory<byte>> result = await session.ExecuteAsync(
                new RazerCommandSpec(
                    command.CommandClass,
                    command.CommandId,
                    command.Payload.ToArray(),
                    command.ExpectedResponsePayload.Length,
                    payload => payload.Span.SequenceEqual(
                        command.ExpectedResponsePayload.AsSpan())),
                AllocateTransaction,
                exchangeTimeout,
                cancellationToken).ConfigureAwait(false);

            if (result.Failure is not null)
            {
                BladeWriteException failure = MapWriteFailure(
                    result.Failure.Value,
                    result.Diagnostic,
                    command);
                if (failure.SubmissionState == WriteSubmissionState.Indeterminate)
                {
                    poisoned = true;
                }

                throw failure;
            }

            if (!result.Value.Span.SequenceEqual(command.ExpectedResponsePayload.AsSpan()))
            {
                poisoned = true;
                throw Indeterminate(
                    "The acknowledged payload did not match the admitted command response.");
            }
        }
        catch (BladeWriteException)
        {
            throw;
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            poisoned = true;
            throw Indeterminate("The battery write was canceled after submission became possible.");
        }
        catch (Exception exception)
        {
            poisoned = true;
            throw new BladeWriteException(
                WriteSubmissionState.Indeterminate,
                "The battery write outcome is indeterminate.",
                exception);
        }
        finally
        {
            operationGate.Release();
        }
    }

    private async Task ExecuteThermalSettersAsync(
        IReadOnlyList<string> actions,
        Func<ProductionPerformanceFanState, bool> alreadyMatches,
        Func<ProductionPerformanceFanState, bool> precondition,
        string preconditionFailure,
        bool applyMaximumTiming,
        bool verifyFinalState,
        CancellationToken cancellationToken,
        DeviceCommandCatalog? commandCatalog = null,
        Func<CancellationToken, Task>? validateEligibility = null,
        IReadOnlyList<string>? hyperBoostExitActions = null,
        DeviceCommandCatalog? hyperBoostExitCatalog = null,
        bool revalidateEligibilityPerCommand = false,
        Func<CoolingPadConnectionState>? requiredPadStatePerCommand = null,
        bool requireExternalPowerOnDirectHyperBoostExit = false,
        bool ordinaryControl = false)
    {
        if (cancellationToken.IsCancellationRequested)
        {
            throw KnownNotApplied("The thermal write was canceled before submission.");
        }

        DeviceCommandCatalog admittedCatalog = commandCatalog ?? catalog;
        var commands = new RazerCommandDefinition[actions.Count];
        for (int index = 0; index < actions.Count; index++)
        {
            string action = actions[index];
            if (!admittedCatalog.TryGet(action, out RazerCommandDefinition? command)
                || command is null)
            {
                throw Unavailable(
                    $"Thermal action '{action}' is not admitted for production use.");
            }

            commands[index] = command;
        }

        await EnterForWriteAsync(cancellationToken).ConfigureAwait(false);
        bool submitted = false;
        try
        {
            EnsureUsableForWrite();
            ThermalModeState currentMode =
                await QueryThermalModeStateCoreAsync(cancellationToken).ConfigureAwait(false);
            ProductionPerformanceFanState current = await MapThermalStateAsync(
                currentMode,
                cancellationToken).ConfigureAwait(false);
            bool exitedHyperBoost = current.HyperBoostActive;
            if (ordinaryControl && exitedHyperBoost && supportsOrdinaryThermalControlOnUnclassifiedExternalPower)
            {
                // Ordinary admission must not unlock an indirect HyperBoost exit.
                // Resolve this before any restoration or destination SET.
                AdapterPowerState exitAdapter = await QueryThermalWritePowerAsync(false, cancellationToken)
                    .ConfigureAwait(false);
                if (ClassifyThermalWritePower(exitAdapter) is not (ThermalWritePowerRequirement.FullPower
                    or ThermalWritePowerRequirement.LimitedExternal or ThermalWritePowerRequirement.Battery))
                {
                    throw ThermalWritePowerFailure(false, "HyperBoost restoration requires classified adapter power.");
                }
            }
            if (current.HyperBoostActive && hyperBoostExitActions is not null)
            {
                if (hyperBoostExitCatalog is null)
                {
                    throw KnownNotApplied(
                        "HyperBoost cannot be exited without the exact admitted restoration pair.");
                }

                var exitCommands = new RazerCommandDefinition[hyperBoostExitActions.Count];
                for (int index = 0; index < hyperBoostExitActions.Count; index++)
                {
                    string action = hyperBoostExitActions[index];
                    if (!hyperBoostExitCatalog.TryGet(
                            action,
                            out RazerCommandDefinition? command)
                        || command is null)
                    {
                        throw KnownNotApplied(
                            "HyperBoost cannot be exited without the exact admitted restoration pair.");
                    }

                    exitCommands[index] = command;
                }

                foreach (RazerCommandDefinition command in exitCommands)
                {
                    cancellationToken.ThrowIfCancellationRequested();
                    bool hadPriorSubmission = submitted;
                    submitted = true;
                    HidSessionResult<ReadOnlyMemory<byte>> result =
                        await ExecuteThermalCommandAsync(command, cancellationToken)
                            .ConfigureAwait(false);
                    if (result.Failure is not null
                        || !result.Value.Span.SequenceEqual(command.Payload.AsSpan()))
                    {
                        if (result.Failure is { } knownFailure
                            && !hadPriorSubmission
                            && IsKnownNotAppliedWriteFailure(knownFailure, result.Diagnostic))
                        {
                            submitted = false;
                            throw new BladeWriteException(
                                WriteSubmissionState.KnownNotApplied,
                                "The HyperBoost restoration command was definitively not applied.")
                            {
                                Diagnostic = result.Diagnostic,
                                CommandClass = command.CommandClass,
                                CommandId = command.CommandId,
                            };
                        }

                        poisoned = true;
                        throw new BladeWriteException(
                            WriteSubmissionState.Indeterminate,
                            "The HyperBoost restoration outcome is indeterminate.")
                        {
                            Diagnostic = result.Diagnostic,
                            CommandClass = command.CommandClass,
                            CommandId = command.CommandId,
                        };
                    }
                }

                current = await QueryPerformanceFanStateCoreAsync(cancellationToken)
                    .ConfigureAwait(false);
                if (current.HyperBoostActive
                    || current.Performance != PerformancePreset.Balanced
                    || current.Fans != FanMode.Automatic)
                {
                    poisoned = true;
                    throw Indeterminate(
                        "HyperBoost restoration did not confirm Balanced performance and Automatic fans.");
                }

            }

            if (alreadyMatches(current))
            {
                return;
            }

            if (!precondition(current))
            {
                throw KnownNotApplied(preconditionFailure);
            }

            if (validateEligibility is not null && !revalidateEligibilityPerCommand)
            {
                await validateEligibility(cancellationToken).ConfigureAwait(false);
            }

            ThermalWritePowerRequirement? directExitPowerClass = null;
            for (int index = 0; index < commands.Length; index++)
            {
                RazerCommandDefinition command = commands[index];
                cancellationToken.ThrowIfCancellationRequested();
                if (exitedHyperBoost && requireExternalPowerOnDirectHyperBoostExit)
                {
                    ThermalWritePowerRequirement? freshClass = ClassifyThermalWritePower(
                        await QueryThermalWritePowerAsync(submitted, cancellationToken).ConfigureAwait(false));
                    if (freshClass is not (ThermalWritePowerRequirement.FullPower or ThermalWritePowerRequirement.LimitedExternal)
                        || directExitPowerClass is { } admittedClass && freshClass != admittedClass)
                    {
                        throw ThermalWritePowerFailure(submitted,
                            "The adapter power class changed or was not confirmed during the direct HyperBoost exit.");
                    }
                    // Either external class is an admitted starting point, but a
                    // class change after submission must stop without replay.
                    directExitPowerClass = freshClass;
                }
                if (revalidateEligibilityPerCommand && validateEligibility is not null)
                {
                    await validateEligibility(cancellationToken).ConfigureAwait(false);
                }
                PowerSource? ordinarySource = ordinaryControl && !exitedHyperBoost
                    ? await AdmitOrdinaryThermalCommandAsync(command, submitted,
                        allowBattery: IsBatterySelectorCommand(command), cancellationToken).ConfigureAwait(false) : null;
                bool hadPriorSubmission = submitted;
                submitted = true;
                HidSessionResult<ReadOnlyMemory<byte>> result =
                    await ExecuteThermalCommandAsync(command, cancellationToken,
                        () => OrdinarySourceUnchanged(ordinarySource)
                            && (!revalidateEligibilityPerCommand
                                || hyperBoostEligibility?.ObserveCoolingPad()
                                    == (requiredPadStatePerCommand?.Invoke()
                                        ?? CoolingPadConnectionState.PresentExact)))
                        .ConfigureAwait(false);

                if (result.Failure is not null
                    || !result.Value.Span.SequenceEqual(command.Payload.AsSpan()))
                {
                    if (result.Failure is { } knownFailure
                        && !hadPriorSubmission
                        && IsKnownNotAppliedWriteFailure(knownFailure, result.Diagnostic))
                    {
                        submitted = false;
                        throw new BladeWriteException(
                            WriteSubmissionState.KnownNotApplied,
                            "The thermal command was definitively not applied.")
                        {
                            Diagnostic = result.Diagnostic,
                            CommandClass = command.CommandClass,
                            CommandId = command.CommandId,
                        };
                    }

                    poisoned = true;
                    throw new BladeWriteException(
                        WriteSubmissionState.Indeterminate,
                        "The multi-command thermal write outcome is indeterminate.")
                    {
                        Diagnostic = result.Diagnostic,
                        CommandClass = command.CommandClass,
                        CommandId = command.CommandId,
                    };
                }

                if (applyMaximumTiming && index < commands.Length - 1)
                {
                    await Task.Delay(
                        ThermalWriteTiming.MaximumInterCommandDelay(index),
                        cancellationToken).ConfigureAwait(false);
                }
            }

            if (verifyFinalState || exitedHyperBoost)
            {
                ProductionPerformanceFanState final;
                try
                {
                    final = await QueryPerformanceFanStateCoreAsync(cancellationToken)
                        .ConfigureAwait(false);
                }
                catch (Exception exception)
                {
                    poisoned = true;
                    throw new BladeWriteException(
                        WriteSubmissionState.Indeterminate,
                        BladeWriteFailurePhase.ThermalFinalConfirmationRead,
                        "The thermal commands were acknowledged, but final state readback failed.",
                        exception);
                }

                if (!alreadyMatches(final))
                {
                    poisoned = true;
                    throw new BladeWriteException(
                        WriteSubmissionState.Indeterminate,
                        BladeWriteFailurePhase.ThermalFinalConfirmationRead,
                        "The acknowledged thermal commands did not match the final state readback.");
                }
            }
        }
        catch (BladeWriteException exception)
        {
            if (!submitted || exception.SubmissionState == WriteSubmissionState.Indeterminate)
            {
                throw;
            }

            poisoned = true;
            throw new BladeWriteException(
                WriteSubmissionState.Indeterminate,
                "The multi-command thermal write outcome is indeterminate.",
                exception);
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            if (submitted)
            {
                poisoned = true;
                throw Indeterminate(
                    "The thermal write was canceled after submission became possible.");
            }

            throw KnownNotApplied("The thermal write was canceled before submission.");
        }
        catch (Exception exception)
        {
            if (submitted)
            {
                poisoned = true;
                throw new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "The multi-command thermal write outcome is indeterminate.",
                    exception);
            }

            throw new BladeWriteException(
                WriteSubmissionState.KnownNotApplied,
                BladeWriteFailurePhase.ThermalPreWriteRead,
                "The thermal pre-write read failed before submission.",
                exception);
        }
        finally
        {
            operationGate.Release();
        }
    }

    private Task<HidSessionResult<ReadOnlyMemory<byte>>> ExecuteThermalCommandAsync(
        RazerCommandDefinition command,
        CancellationToken cancellationToken,
        Func<bool>? submissionAllowed = null) => session.ExecuteAsync(
            new RazerCommandSpec(
                command.CommandClass,
                command.CommandId,
                command.Payload.ToArray(),
                command.Payload.Length,
                payload => payload.Span.SequenceEqual(command.Payload.AsSpan()))
            {
                SubmissionAllowed = WithStopRestorationAdmission(submissionAllowed),
            },
            AllocateTransaction,
            exchangeTimeout,
            cancellationToken);

    private async Task<CoolingPadConnectionState> ValidateHyperBoostEligibilityAsync(
        PerformancePreset baseMode,
        bool allowPadlessLifecycleValidation,
        CoolingPadConnectionState? lockedPadState,
        CancellationToken cancellationToken)
    {
        CoolingPadConnectionState padState;
        try
        {
            padState = hyperBoostEligibility?.ObserveCoolingPad()
                ?? CoolingPadConnectionState.ObservationFailed;
        }
        catch
        {
            padState = CoolingPadConnectionState.ObservationFailed;
        }

        bool exactPerformanceLifecycle = allowPadlessLifecycleValidation
            && this.allowPadlessHyperBoostLifecycleValidation
            && padlessHyperBoostLifecycleBaseMode == PerformancePreset.Performance;
        bool padPresentEligibility = !exactPerformanceLifecycle && padState == CoolingPadConnectionState.PresentExact;
        if (lockedPadState is { } locked && padState != locked)
        {
            throw KnownNotApplied(
                "The cooling-pad state changed during the HyperBoost transition.");
        }
        bool padAbsentEligibility = padState == CoolingPadConnectionState.Absent
            && (HyperBoostCapabilityPolicy.IsDirectEntryBase(Capabilities, coolingPadPresent: false, baseMode)
                || allowPadlessLifecycleValidation
                    && this.allowPadlessHyperBoostLifecycleValidation
                    && baseMode == padlessHyperBoostLifecycleBaseMode
                    && Capabilities.HyperBoostWithoutCoolingPadAccess
                        == DeviceFeatureAccess.ObservedOnly);
        if (!padPresentEligibility && !padAbsentEligibility)
        {
            throw KnownNotApplied(
                "HyperBoost requires either the exact Razer Laptop Cooling Pad or separately admitted pad-absent evidence.");
        }

        byte transactionId = AllocateTransactionForRead();
        HidSessionResult<AdapterPowerState> adapter =
            await adapterPowerCommands.QueryAsync(transactionId, cancellationToken)
                .ConfigureAwait(false);
        if (adapter.Failure is not null)
        {
            HidSessionFailureKind failure = adapter.Failure.Value;
            try
            {
                ThrowReadFailure(failure, adapter.Diagnostic, cancellationToken,
                    nativeRetirement: adapter.NativeRetirement);
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw;
            }
            catch (Exception exception) when (
                IsTransientHyperBoostAdapterReadFailure(failure))
            {
                throw new BladeWriteException(
                    WriteSubmissionState.KnownNotApplied,
                    BladeWriteFailurePhase.HyperBoostAdapterEligibilityRead,
                    "The HyperBoost adapter preflight read failed before any HyperBoost command was submitted.",
                    exception);
            }
        }

        bool adapterEligible = (HyperBoostValidationPower.IsAdmittedFullPower(adapter.Value)
                || IsLimitedExternalAdapter(adapter.Value))
            && (admittedAdapterPowerStates?.Contains(adapter.Value) ?? padPresentEligibility);
        if (!adapterEligible)
        {
            throw KnownNotApplied(
                "HyperBoost requires a confirmed admitted external adapter.");
        }
        return padState;
    }

    private static bool IsTransientHyperBoostAdapterReadFailure(
        HidSessionFailureKind failure) => failure is
        HidSessionFailureKind.Timeout or
        HidSessionFailureKind.NativeIoFailure;

    private async Task<ProductionPerformanceFanState> QueryPerformanceFanStateCoreAsync(
        CancellationToken cancellationToken)
    {
        ThermalModeState state = await QueryThermalModeStateCoreAsync(cancellationToken)
            .ConfigureAwait(false);
        return await MapThermalStateAsync(state, cancellationToken).ConfigureAwait(false);
    }

    private async Task<ThermalModeState> QueryThermalModeStateCoreAsync(
        CancellationToken cancellationToken)
    {
        ReadOnlyMemory<byte> first = await QueryThermalChannelAsync(
            ThermalChannel.First,
            cancellationToken).ConfigureAwait(false);
        ReadOnlyMemory<byte> second = await QueryThermalChannelAsync(
            ThermalChannel.Second,
            cancellationToken).ConfigureAwait(false);

        if (!ThermalModeProtocol.TryDecodeMatchingPair(
                first.Span,
                second.Span,
                out ThermalModeState state,
                decodePresetManualStates))
        {
            session.RetainQueryFailure(0x0D, 0x82, FirmwareQueryOutcome.ContentRejected);
            poisoned = true;
            throw new RazerProtocolException(
                "Thermal channels did not report one recognized matching state.",
                HidProtocolValidationFailure.PayloadValidator)
            {
                StateQuery = DeviceStateQuery.ThermalChannelAgreement,
                RejectedPayloadHex = DeviceStateContentRejection.FormatPayloads(
                    first.Span,
                    second.Span),
            };
        }

        return state;
    }

    private static ProductionPerformanceFanState MapThermalState(
        ThermalModeState state) => state switch
        {
            ThermalModeState.BalancedAutomatic => new(
                PerformancePreset.Balanced,
                FanMode.Automatic),
            ThermalModeState.SilentAutomatic => new(
                PerformancePreset.Silent,
                FanMode.Automatic),
            ThermalModeState.SilentManual => new(
                PerformancePreset.Silent,
                FanMode.Maximum),
            ThermalModeState.PerformanceAutomatic => new(
                PerformancePreset.Performance,
                FanMode.Automatic),
            ThermalModeState.PerformanceManual => new(
                PerformancePreset.Performance,
                FanMode.Maximum),
            ThermalModeState.BatterySaverAutomatic => new(
                PerformancePreset.BatterySaver,
                FanMode.Automatic),
            ThermalModeState.BatteryBalancedAutomatic => new(
                PerformancePreset.BatteryBalanced,
                FanMode.Automatic),
            ThermalModeState.BatterySaverManual => new(
                PerformancePreset.BatterySaver,
                FanMode.Maximum),
            ThermalModeState.BatteryBalancedManual => new(
                PerformancePreset.BatteryBalanced,
                FanMode.Maximum),
            ThermalModeState.FixedMaximum => new(null, FanMode.Maximum),
            ThermalModeState.HyperBoostObserved => new(null, FanMode.Automatic)
            {
                HyperBoostActive = true,
            },
            _ => throw new RazerProtocolException(
                "Thermal query returned an undefined state.",
                HidProtocolValidationFailure.PayloadValidator),
        };

    private async Task<ProductionPerformanceFanState> MapThermalStateAsync(
        ThermalModeState state,
        CancellationToken cancellationToken)
    {
        if (state is not (ThermalModeState.CustomAutomatic or ThermalModeState.CustomManual))
        {
            return MapThermalState(state);
        }

        CustomPerformanceLevel cpu =
            await QueryCustomPerformanceLevelAsync(
                CustomPerformanceDomain.Cpu,
                cancellationToken).ConfigureAwait(false);
        CustomPerformanceLevel gpu =
            await QueryCustomPerformanceLevelAsync(
                CustomPerformanceDomain.Gpu,
                cancellationToken).ConfigureAwait(false);
        // Captured getters are independently admitted even when this port has
        // no Custom setters, or its writable combination list is narrower.
        // Keep the validated read vocabulary (Low..High, excluding High/High)
        // separate from experimental Boost and per-model write admission.
        if (cpu > CustomPerformanceLevel.High
            || cpu == CustomPerformanceLevel.High && gpu == CustomPerformanceLevel.High)
        {
            // Synapse can leave Custom active at a pair outside that vocabulary. The paired
            // selector and fan flag are still confirmed, so report the levels apart from the ones OpenBlade offers.
            // Failing the read would block every control, including leaving Custom.
            session.RetainQueryFailure(0x0D, 0x87, FirmwareQueryOutcome.ModelAdmissionRejected);
            return new(PerformancePreset.Custom,
                state == ThermalModeState.CustomManual ? FanMode.Maximum : FanMode.Automatic)
            {
                UnofferedCustomPerformance = new(cpu, gpu),
            };
        }

        return new ProductionPerformanceFanState(
            PerformancePreset.Custom,
            state == ThermalModeState.CustomManual ? FanMode.Maximum : FanMode.Automatic)
        {
            CustomPerformance = new CustomPerformanceSettings(cpu, gpu),
        };
    }

    private async Task<CustomPerformanceLevel> QueryCustomPerformanceLevelAsync(
        CustomPerformanceDomain domain,
        CancellationToken cancellationToken)
    {
        DeviceStateQuery query = domain == CustomPerformanceDomain.Cpu
            ? DeviceStateQuery.CustomCpuPerformance
            : DeviceStateQuery.CustomGpuPerformance;
        var command = new RazerCommandSpec(
            CustomPerformanceProtocol.CommandClass,
            CustomPerformanceProtocol.QueryCommandId,
            CustomPerformanceProtocol.CreateQueryPayload(domain),
            3,
            payload => CustomPerformanceProtocol.TryDecodeQuery(
                payload.Span,
                domain,
                out _));
        HidSessionResult<ReadOnlyMemory<byte>> result = await session.ExecuteAsync(
            command,
            AllocateTransaction,
            exchangeTimeout,
            cancellationToken).ConfigureAwait(false);
        if (result.Failure is not null)
        {
            ThrowReadFailure(result.Failure.Value, result.Diagnostic, cancellationToken, query,
                result.NativeRetirement);
        }

        if (!CustomPerformanceProtocol.TryDecodeQuery(
                result.Value.Span,
                domain,
                out CustomPerformanceLevel level))
        {
            poisoned = true;
            throw new RazerProtocolException(
                "Custom performance query failed payload validation.",
                HidProtocolValidationFailure.PayloadValidator)
            {
                StateQuery = query,
                RejectedPayloadHex =
                    DeviceStateContentRejection.FormatPayload(result.Value.Span),
            };
        }

        return level;
    }

    private async Task<ReadOnlyMemory<byte>> QueryThermalChannelAsync(
        ThermalChannel channel,
        CancellationToken cancellationToken)
    {
        DeviceStateQuery query = channel == ThermalChannel.First
            ? DeviceStateQuery.ThermalChannelOne
            : DeviceStateQuery.ThermalChannelTwo;
        var command = new RazerCommandSpec(
            ThermalModeProtocol.CommandClass,
            ThermalModeProtocol.QueryCommandId,
            ThermalModeProtocol.CreateQueryPayload(channel),
            4,
            payload => ThermalModeProtocol.TryDecodeQuery(
                payload.Span,
                channel,
                out _,
                decodePresetManualStates));
        HidSessionResult<ReadOnlyMemory<byte>> result = await session.ExecuteAsync(
            command,
            AllocateTransaction,
            exchangeTimeout,
            cancellationToken).ConfigureAwait(false);
        if (result.Failure is not null)
        {
            ThrowReadFailure(result.Failure.Value, result.Diagnostic, cancellationToken, query,
                result.NativeRetirement);
        }

        if (!ThermalModeProtocol.TryDecodeQuery(result.Value.Span, channel, out _,
                decodePresetManualStates))
        {
            poisoned = true;
            throw new RazerProtocolException(
                "Thermal query failed payload validation.",
                HidProtocolValidationFailure.PayloadValidator)
            {
                StateQuery = query,
                RejectedPayloadHex =
                    DeviceStateContentRejection.FormatPayload(result.Value.Span),
            };
        }

        return result.Value;
    }

    private TransactionIdAssignment AllocateTransaction() =>
        context.TryAllocateTransaction(out byte transactionId)
            ? TransactionIdAssignment.Valid(transactionId)
            : TransactionIdAssignment.Exhausted();

    private byte AllocateTransactionForRead()
    {
        if (!context.TryAllocateTransaction(out byte transactionId))
        {
            throw new IOException("Battery query transaction identifiers are exhausted.");
        }

        return transactionId;
    }

    private async Task EnterAsync(CancellationToken cancellationToken)
    {
        Task waitForOperation;
        lock (lifecycleSync)
        {
            ObjectDisposedException.ThrowIf(closing || disposed, this);
            waitForOperation = operationGate.WaitAsync(cancellationToken);
        }

        await waitForOperation.ConfigureAwait(false);
        try
        {
            ThrowIfClosingOrDisposed();
        }
        catch
        {
            operationGate.Release();
            throw;
        }
    }

    private async Task EnterForWriteAsync(CancellationToken cancellationToken)
    {
        try
        {
            await EnterAsync(cancellationToken).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            throw KnownNotApplied("The battery write was canceled before submission.");
        }
        catch (ObjectDisposedException)
        {
            throw KnownNotApplied("The battery write was blocked because the session is closing.");
        }
    }

    private void EnsureUsable()
    {
        ThrowIfClosingOrDisposed();
        if (poisoned || session.Disposition == RazerCommandSessionDisposition.RecoveryRequired)
        {
            throw new IOException("The battery control session requires a fresh verified reopen.");
        }
    }

    private void EnsureUsableForWrite()
    {
        try
        {
            EnsureUsable();
        }
        catch (ObjectDisposedException)
        {
            throw Indeterminate("The battery control session was disposed during the operation.");
        }
        catch (IOException)
        {
            throw Indeterminate("The battery control session is poisoned and must be reopened.");
        }
    }

    private void ThrowIfClosingOrDisposed()
    {
        lock (lifecycleSync)
        {
            ObjectDisposedException.ThrowIf(closing || disposed, this);
        }
    }

    private void ThrowReadFailure(
        HidSessionFailureKind failure,
        HidSessionFailureDiagnostic? diagnostic,
        CancellationToken cancellationToken,
        DeviceStateQuery? query = null,
        Task? nativeRetirement = null)
    {
        if (failure is not (
            HidSessionFailureKind.ConflictBlocked
            or HidSessionFailureKind.ConflictDetectionFailed
            or HidSessionFailureKind.QueuedCanceled))
        {
            poisoned = true;
        }

        switch (failure)
        {
            case HidSessionFailureKind.Canceled when cancellationToken.IsCancellationRequested:
            case HidSessionFailureKind.QueuedCanceled when cancellationToken.IsCancellationRequested:
                throw new OperationCanceledException(cancellationToken);
            case HidSessionFailureKind.Timeout:
                throw new NativeDeviceReadTimeoutException(diagnostic, query, nativeRetirement);
            case HidSessionFailureKind.ProtocolFailure:
                throw new RazerProtocolException(
                    "Battery state query failed protocol validation.",
                    diagnostic?.ProtocolValidationFailure
                        ?? HidProtocolValidationFailure.PayloadValidator)
                {
                    StateQuery = query,
                    RejectedPayloadHex = diagnostic?.RejectedPayloadHex,
                    Diagnostic = diagnostic,
                    NativeRetirement = nativeRetirement,
                };
            default:
                throw new NativeDeviceReadException(failure, diagnostic, query, nativeRetirement);
        }
    }

    private BladeWriteException MapWriteFailure(
        HidSessionFailureKind failure,
        HidSessionFailureDiagnostic? diagnostic,
        RazerCommandDefinition command)
    {
        bool knownNotApplied = IsKnownNotAppliedWriteFailure(failure, diagnostic);

        return new BladeWriteException(
            knownNotApplied
                ? WriteSubmissionState.KnownNotApplied
                : WriteSubmissionState.Indeterminate,
            knownNotApplied
                ? "The battery write was definitively not applied."
                : "The battery write outcome is indeterminate.")
        {
            Diagnostic = diagnostic,
            CommandClass = command.CommandClass,
            CommandId = command.CommandId,
        };
    }

    private bool IsKnownNotAppliedWriteFailure(
        HidSessionFailureKind failure,
        HidSessionFailureDiagnostic? diagnostic) =>
        failure is
            HidSessionFailureKind.ConflictBlocked
            or HidSessionFailureKind.ConflictDetectionFailed
            or HidSessionFailureKind.QueuedCanceled
            or HidSessionFailureKind.Exhausted
            || diagnostic?.Phase == HidSessionFailurePhase.SharedGateAdmission
            || (failure == HidSessionFailureKind.Canceled
                && diagnostic is null
                && session.Disposition == RazerCommandSessionDisposition.Healthy)
            || (failure == HidSessionFailureKind.ProtocolFailure
                && diagnostic?.ProtocolValidationFailure == HidProtocolValidationFailure.Status);

    private static BladeWriteException KnownNotApplied(string message) => new(
        WriteSubmissionState.KnownNotApplied,
        message);

    private static CapabilityUnavailableException Unavailable(string message) => new(message);

    private static BladeWriteException Indeterminate(string message) => new(
        WriteSubmissionState.Indeterminate,
        message);

    private static ConfirmedBatteryState MapProtectionState(
        BatteryValidationSetting setting) => setting switch
        {
            BatteryValidationSetting.ProtectionOff => new(false, null, null),
            BatteryValidationSetting.Limit50 => new(true, 50, null),
            BatteryValidationSetting.Limit55 => new(true, 55, null),
            BatteryValidationSetting.Limit60 => new(true, 60, null),
            BatteryValidationSetting.Limit65 => new(true, 65, null),
            BatteryValidationSetting.Limit70 => new(true, 70, null),
            BatteryValidationSetting.Limit75 => new(true, 75, null),
            BatteryValidationSetting.Limit80 => new(true, 80, null),
            _ => throw new RazerProtocolException(
                "Battery protection query returned an undefined setting.",
                HidProtocolValidationFailure.PayloadValidator),
        };
}
