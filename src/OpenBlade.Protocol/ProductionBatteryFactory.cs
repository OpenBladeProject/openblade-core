using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

public sealed class ProductionBatteryFactory : IProductionBatteryPortFactory
{
    private static readonly DeviceIdentity HyperBoostTarget = new(
        TargetBladeDevice.Model,
        TargetBladeDevice.VendorId,
        TargetBladeDevice.ProductId,
        "4.00");
    private static readonly TimeSpan DefaultExchangeTimeout = TimeSpan.FromSeconds(3);
    private static readonly TimeSpan DefaultCleanupDrainTimeout = TimeSpan.FromSeconds(5);
    private static readonly TimeSpan BatteryFeatureReportSettleDelay =
        TimeSpan.FromMilliseconds(30);

    private readonly DeviceCommandCatalog catalog;
    private readonly DeviceCommandCatalog hyperBoostCatalog;
    private readonly ProductionBatteryReadEvidence readEvidence;
    private readonly Func<ValidationRunContext> createContext;
    private readonly Func<TimeSpan, IValidationActorFactory> createActorFactory;
    private readonly TimeProvider timeProvider;
    private readonly TimeSpan exchangeTimeout;
    private readonly TimeSpan cleanupDrainTimeout;
    private readonly PendingDisposalRegistry pendingDisposals;
    private readonly FanSpeedRange fanSpeedRange;
    private readonly IReadOnlySet<FanMode>? admittedFanModes;
    private readonly CustomPerformanceCapabilities? customPerformanceCapabilities;
    private readonly CpuPowerLimitCapabilities? cpuPowerLimitCapabilities;
    private readonly CpuVoltageOptimizerCapabilities? cpuVoltageOptimizerCapabilities;
    private readonly GpuOverclockCapabilities? gpuOverclockCapabilities;
    private readonly IReadOnlyList<PowerSourceBehaviorObservation> observedPowerSourceBehaviors;
    private readonly IReadOnlySet<AdapterPowerState>? admittedAdapterPowerStates;
    private readonly SemaphoreSlim? sharedCommandGate;
    private readonly DeviceFeatureAccess? hyperBoostAccess;
    private readonly DeviceFeatureAccess? hyperBoostWithoutCoolingPadAccess;
    private readonly HyperBoostBaseModeCapabilities? hyperBoostBaseModes;
    private readonly IHyperBoostEligibilitySource? hyperBoostEligibility;
    private readonly bool allowPadlessHyperBoostLifecycleValidation;
    private readonly PerformancePreset padlessHyperBoostLifecycleBaseMode;
    private readonly bool supportsDirectManualFanTransitions;
    private readonly bool supportsBatterySaverFanStop;
    private readonly Func<bool>? stopHardwareAdmission;
    private readonly ThxAudioCapabilities? thxAudioCapabilities;

    internal ProductionBatteryFactory(
        DeviceCommandCatalog catalog,
        ProductionBatteryReadEvidence readEvidence,
        Func<ValidationRunContext> createContext,
        Func<TimeSpan, IValidationActorFactory> createActorFactory,
        TimeProvider timeProvider,
        TimeSpan exchangeTimeout,
        TimeSpan cleanupDrainTimeout,
        PendingDisposalRegistry pendingDisposals,
        FanSpeedRange? fanSpeedRange = null,
        IReadOnlySet<FanMode>? admittedFanModes = null,
        CustomPerformanceCapabilities? customPerformanceCapabilities = null,
        CpuPowerLimitCapabilities? cpuPowerLimitCapabilities = null,
        CpuVoltageOptimizerCapabilities? cpuVoltageOptimizerCapabilities = null,
        GpuOverclockCapabilities? gpuOverclockCapabilities = null,
        IReadOnlyList<PowerSourceBehaviorObservation>? observedPowerSourceBehaviors = null,
        IReadOnlySet<AdapterPowerState>? admittedAdapterPowerStates = null,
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
        string? laptopControlRecoveryIdentity = null,
        bool supportsBatterySaverFanStop = false,
        Func<bool>? stopHardwareAdmission = null,
        bool hasFanStopTrialEvidence = false,
        bool hasFanStopSourceEvidence = false,
        Func<PowerSource>? capturePowerSource = null,
        bool supportsOrdinaryThermalControlOnUnclassifiedExternalPower = false,
        LocalDimmingCapabilities? localDimmingCapabilities = null)
    {
        this.localDimmingCapabilities = localDimmingCapabilities;
        this.catalog = catalog ?? throw new ArgumentNullException(nameof(catalog));
        this.capturePowerSource = capturePowerSource;
        this.supportsOrdinaryThermalControlOnUnclassifiedExternalPower =
            supportsOrdinaryThermalControlOnUnclassifiedExternalPower && capturePowerSource is not null;
        LaptopControlRecoveryIdentity = laptopControlRecoveryIdentity;
        this.hyperBoostCatalog = hyperBoostCatalog ?? DeviceCommandCatalog.Empty;
        this.readEvidence = readEvidence ?? throw new ArgumentNullException(nameof(readEvidence));
        this.createContext = createContext ?? throw new ArgumentNullException(nameof(createContext));
        this.createActorFactory = createActorFactory
            ?? throw new ArgumentNullException(nameof(createActorFactory));
        this.timeProvider = timeProvider ?? throw new ArgumentNullException(nameof(timeProvider));
        this.pendingDisposals = pendingDisposals
            ?? throw new ArgumentNullException(nameof(pendingDisposals));
        RazerCommandSessionTimeout.Validate(exchangeTimeout);
        RazerCommandSessionTimeout.Validate(cleanupDrainTimeout);
        this.exchangeTimeout = exchangeTimeout;
        this.cleanupDrainTimeout = cleanupDrainTimeout;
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
        this.customPerformanceCapabilities = customPerformanceCapabilities;
        this.cpuPowerLimitCapabilities = cpuPowerLimitCapabilities;
        this.cpuVoltageOptimizerCapabilities = cpuVoltageOptimizerCapabilities;
        this.gpuOverclockCapabilities = gpuOverclockCapabilities;
        this.observedPowerSourceBehaviors = observedPowerSourceBehaviors is null
            ? []
            : [.. observedPowerSourceBehaviors];
        this.admittedAdapterPowerStates = admittedAdapterPowerStates is null
            ? null
            : new HashSet<AdapterPowerState>(admittedAdapterPowerStates);
        this.sharedCommandGate = sharedCommandGate;
        this.hyperBoostAccess = hyperBoostAccess;
        this.hyperBoostWithoutCoolingPadAccess = hyperBoostWithoutCoolingPadAccess;
        this.hyperBoostBaseModes = hyperBoostBaseModes;
        this.hyperBoostEligibility = hyperBoostEligibility;
        this.allowPadlessHyperBoostLifecycleValidation =
            allowPadlessHyperBoostLifecycleValidation;
        this.padlessHyperBoostLifecycleBaseMode = padlessHyperBoostLifecycleBaseMode;
        this.supportsDirectManualFanTransitions = supportsDirectManualFanTransitions;
        this.supportsBatterySaverFanStop = supportsBatterySaverFanStop;
        this.stopHardwareAdmission = stopHardwareAdmission;
        this.thxAudioCapabilities = thxAudioCapabilities;
        ValidateHyperBoostBaseModes(
            this.hyperBoostAccess,
            this.hyperBoostBaseModes,
            nameof(hyperBoostBaseModes));
        if (this.hyperBoostWithoutCoolingPadAccess is not null
            && (this.hyperBoostAccess is null
                || this.hyperBoostWithoutCoolingPadAccess > this.hyperBoostAccess
                || this.hyperBoostWithoutCoolingPadAccess is not
                    (DeviceFeatureAccess.ObservedOnly or DeviceFeatureAccess.ReadWrite)
                || this.hyperBoostWithoutCoolingPadAccess == DeviceFeatureAccess.ReadWrite
                    && this.hyperBoostBaseModes?.Balanced != DeviceFeatureAccess.ReadWrite
                    && this.hyperBoostBaseModes?.Performance != DeviceFeatureAccess.ReadWrite))
        {
            throw new UnvalidatedCommandException(
                "HyperBoost without the cooling pad requires exact bounded evidence, a writable direct base mode, and access no broader than overall HyperBoost.");
        }
        if (this.hyperBoostAccess == DeviceFeatureAccess.ReadWrite
            && (!ProductionBatteryPort.HasHyperBoostCommandSet(
                    this.hyperBoostCatalog, catalog, this.hyperBoostBaseModes)
                || this.hyperBoostEligibility is null))
        {
            throw new UnvalidatedCommandException(
                "Writable HyperBoost requires reviewed exact-model fixtures and a cooling-pad eligibility gate.");
        }
        if (this.allowPadlessHyperBoostLifecycleValidation
            && (this.hyperBoostAccess != DeviceFeatureAccess.ReadWrite
                || this.hyperBoostWithoutCoolingPadAccess is not
                    (DeviceFeatureAccess.ObservedOnly or DeviceFeatureAccess.ReadWrite)
                || padlessHyperBoostLifecycleBaseMode is not (PerformancePreset.Balanced or PerformancePreset.Performance)
                || this.hyperBoostBaseModes?.AccessFor(padlessHyperBoostLifecycleBaseMode)
                    != DeviceFeatureAccess.ReadWrite
                || !ProductionBatteryPort.HasHyperBoostCommandSet(
                    this.hyperBoostCatalog, catalog, this.hyperBoostBaseModes)
                || this.hyperBoostEligibility is null))
        {
            throw new UnvalidatedCommandException(
                "Developer pad-less lifecycle validation requires exact pad-less evidence and the admitted HyperBoost command set.");
        }
        if (this.hyperBoostBaseModes?.Silent == DeviceFeatureAccess.ReadWrite
            && !ProductionBatteryPort.HasPerformancePair(
                catalog,
                PerformancePreset.Silent)
            || this.hyperBoostBaseModes?.Performance == DeviceFeatureAccess.ReadWrite
                && !ProductionBatteryPort.HasPerformancePair(
                    catalog,
                    PerformancePreset.Performance))
        {
            throw new UnvalidatedCommandException(
                "A writable direct HyperBoost base mode requires its exact restoration pair.");
        }
        Capabilities = ProductionBatteryPort.CreateCapabilities(
            catalog,
            readEvidence,
            this.fanSpeedRange,
            this.admittedFanModes,
            this.customPerformanceCapabilities,
            this.cpuPowerLimitCapabilities,
            this.cpuVoltageOptimizerCapabilities,
            this.gpuOverclockCapabilities,
            this.observedPowerSourceBehaviors,
            this.hyperBoostAccess,
            this.hyperBoostWithoutCoolingPadAccess,
            this.hyperBoostBaseModes,
            this.supportsDirectManualFanTransitions,
            this.thxAudioCapabilities,
            this.supportsBatterySaverFanStop,
            this.supportsOrdinaryThermalControlOnUnclassifiedExternalPower,
            this.localDimmingCapabilities) with
        {
            HasFanStopTrialEvidence = hasFanStopTrialEvidence,
            HasFanStopSourceEvidence = hasFanStopSourceEvidence,
        };
    }

    private readonly Func<PowerSource>? capturePowerSource;
    private readonly bool supportsOrdinaryThermalControlOnUnclassifiedExternalPower;
    private readonly LocalDimmingCapabilities? localDimmingCapabilities;

    public DeviceCapabilities Capabilities { get; }

    internal string? LaptopControlRecoveryIdentity { get; }

    private static void ValidateHyperBoostBaseModes(
        DeviceFeatureAccess? overallAccess,
        HyperBoostBaseModeCapabilities? baseModes,
        string parameterName)
    {
        if (baseModes is null)
        {
            return;
        }

        if (overallAccess is null
            || !Enum.IsDefined(baseModes.Silent)
            || !Enum.IsDefined(baseModes.Balanced)
            || !Enum.IsDefined(baseModes.Performance)
            || baseModes.Silent > overallAccess
            || baseModes.Balanced > overallAccess
            || baseModes.Performance > overallAccess
            || baseModes.Custom is { } custom
                && (!Enum.IsDefined(custom) || custom > overallAccess))
        {
            throw new ArgumentException(
                "HyperBoost base-mode access must be defined and no broader than overall HyperBoost access.",
                parameterName);
        }
    }

    internal IReadOnlySet<AdapterPowerState>? AdmittedAdapterPowerStates =>
        admittedAdapterPowerStates;

    internal SemaphoreSlim? SharedCommandGate => sharedCommandGate;

    public static IProductionBatteryPortFactory CreateWindows()
        => CreateWindowsCore(
            compatibilityPolicy: null,
            allowPadlessHyperBoostLifecycleValidation: false);

    internal static IProductionBatteryPortFactory CreateWindows(Func<PowerSource>? capturePowerSource) =>
        CreateWindowsCore(null, false, capturePowerSource: capturePowerSource);

    // Shared-vector tests pin the exact RZ09-0581 composition on any host. The
    // supplied identity selects only construction-time capability composition;
    // every session open and Fan Stop submission still admits the live host.
    internal static IProductionBatteryPortFactory CreateWindowsComposedFor(
        HostIdentityReadResult exactIdentity, Func<PowerSource>? capturePowerSource = null) =>
        CreateWindowsCore(
            compatibilityPolicy: null,
            allowPadlessHyperBoostLifecycleValidation: false,
            capturePowerSource: capturePowerSource,
            composedIdentity: exactIdentity);

    internal static IProductionBatteryPortFactory
        CreateWindowsForPadlessHyperBoostLifecycleValidation(
            Func<PowerSource>? capturePowerSource = null, MailboxLifetime? lifetime = null) =>
        CreateWindowsCore(
            compatibilityPolicy: null,
            allowPadlessHyperBoostLifecycleValidation: true, capturePowerSource: capturePowerSource,
            lifetime: lifetime);

    internal static IProductionBatteryPortFactory CreateWindows(
        FirmwareCompatibilityPolicy compatibilityPolicy, Func<PowerSource>? capturePowerSource = null,
        MailboxLifetime? lifetime = null)
    {
        ArgumentNullException.ThrowIfNull(compatibilityPolicy);
        return CreateWindowsCore(
            compatibilityPolicy,
            allowPadlessHyperBoostLifecycleValidation: false, capturePowerSource: capturePowerSource,
            lifetime: lifetime);
    }

    private static IProductionBatteryPortFactory CreateWindowsCore(
        FirmwareCompatibilityPolicy? compatibilityPolicy,
        bool allowPadlessHyperBoostLifecycleValidation,
        ControllerExclusivityPolicy exclusivityPolicy =
            ControllerExclusivityPolicy.Advisory, Func<PowerSource>? capturePowerSource = null,
        MailboxLifetime? lifetime = null, HostIdentityReadResult? composedIdentity = null)
    {
        ReadOnlyMemory<byte>? fixtureBytes = ProductionFixtureSource.Read();
        if (fixtureBytes is null)
        {
            throw new UnvalidatedCommandException(
                "The embedded production battery fixture is absent.");
        }

        DeviceCommandCatalog catalog = CapturedFixtureFile.LoadCatalog(
            fixtureBytes.Value,
            TrustedFixtureHashRegistry.Production);
        ReadOnlyMemory<byte>? hyperBoostFixtureBytes = HyperBoostFixtureSource.Read();
        if (hyperBoostFixtureBytes is null)
        {
            throw new UnvalidatedCommandException(
                "The embedded HyperBoost production fixture is absent.");
        }

        DeviceCommandCatalog hyperBoostCatalog = CapturedFixtureFile.LoadCatalog(
            hyperBoostFixtureBytes.Value,
            TrustedFixtureHashRegistry.HyperBoostProduction,
            HyperBoostTarget);
        return CreateWindows(
            catalog,
            hyperBoostCatalog,
            ProductionBatteryReadEvidence.Production,
            compatibilityPolicy,
            admitGpuOverclock: true,
            allowPadlessHyperBoostLifecycleValidation,
            directManualFanTransitionEvidenceAdmitted: true,
            exclusivityPolicy: exclusivityPolicy, capturePowerSource: capturePowerSource, lifetime: lifetime,
            composedIdentity: composedIdentity);
    }

    public static IProductionBatteryPortFactory CreateWindowsReadOnly() =>
        CreateWindows(
            DeviceCommandCatalog.Empty,
            DeviceCommandCatalog.Empty,
            ProductionBatteryReadEvidence.Production,
            compatibilityPolicy: null,
            admitGpuOverclock: false,
            allowPadlessHyperBoostLifecycleValidation: false);

    internal static IProductionBatteryPortFactory CreateWindowsReadOnly(
        FirmwareCompatibilityPolicy compatibilityPolicy, MailboxLifetime? lifetime = null)
    {
        ArgumentNullException.ThrowIfNull(compatibilityPolicy);
        return CreateWindows(
            DeviceCommandCatalog.Empty,
            DeviceCommandCatalog.Empty,
            ProductionBatteryReadEvidence.Production,
            compatibilityPolicy,
            admitGpuOverclock: false,
            allowPadlessHyperBoostLifecycleValidation: false, lifetime: lifetime);
    }

    public async Task<HidSessionResult<IProductionBatteryPort>> OpenAsync(
        CancellationToken cancellationToken)
    {
        if (cancellationToken.IsCancellationRequested)
        {
            return Failure(HidSessionFailureKind.Canceled);
        }

        ValidationRunContext context;
        try
        {
            context = createContext() ?? throw new InvalidOperationException();
        }
        catch
        {
            return Failure(HidSessionFailureKind.NativeIoFailure);
        }

        HidSessionResult<ValidationActor> opened;
        try
        {
            IValidationActorFactory actorFactory =
                createActorFactory(BatteryFeatureReportSettleDelay)
                ?? throw new InvalidOperationException();
            opened = await actorFactory.OpenAsync(context).ConfigureAwait(false);
        }
        catch
        {
            return Failure(HidSessionFailureKind.NativeIoFailure);
        }

        if (opened.Failure is not null || opened.Value is null)
        {
            if (opened.Value is not null)
            {
                await BoundedValidationActorDisposal.DisposeAsync(
                    opened.Value,
                    timeProvider,
                    cleanupDrainTimeout,
                    pendingDisposals).ConfigureAwait(false);
            }

            return Failure(
                opened.Failure ?? HidSessionFailureKind.NativeIoFailure,
                opened.Diagnostic);
        }

        if (cancellationToken.IsCancellationRequested)
        {
            await BoundedValidationActorDisposal.DisposeAsync(
                opened.Value,
                timeProvider,
                cleanupDrainTimeout,
                pendingDisposals).ConfigureAwait(false);
            return Failure(HidSessionFailureKind.Canceled);
        }

        return new(
            new ProductionBatteryPort(
                opened.Value,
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
                sharedCommandGate,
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
                stopHardwareAdmission, capturePowerSource,
                supportsOrdinaryThermalControlOnUnclassifiedExternalPower,
                localDimmingCapabilities),
            null);
    }

    private static IProductionBatteryPortFactory CreateWindows(
        DeviceCommandCatalog catalog,
        DeviceCommandCatalog hyperBoostCatalog,
        ProductionBatteryReadEvidence readEvidence,
        FirmwareCompatibilityPolicy? compatibilityPolicy,
        bool admitGpuOverclock,
        bool allowPadlessHyperBoostLifecycleValidation,
        bool directManualFanTransitionEvidenceAdmitted = false,
        ControllerExclusivityPolicy exclusivityPolicy =
            ControllerExclusivityPolicy.Advisory, Func<PowerSource>? capturePowerSource = null,
        MailboxLifetime? lifetime = null, HostIdentityReadResult? composedIdentity = null)
    {
        var native = new WindowsHidNative(lifetime);
        var registry = new WindowsRegistryValueSource();
        var processSource = new RunningProcessSource();
        var serviceSource = new WindowsServiceSource();
        var hardwareAccessGuard = new WindowsHardwareAccessGuard(processSource, serviceSource);
        var hostIdentity = compatibilityPolicy is null
            ? new WindowsHostIdentitySource(
                registry,
                new RuntimeWindowsPlatformEvidenceSource(registry))
            : new WindowsHostIdentitySource(
                registry,
                new RuntimeWindowsPlatformEvidenceSource(registry),
                compatibilityPolicy);
        var opener = new WindowsRazerHidSessionOpener(
            hostIdentity,
            hardwareAccessGuard,
            native,
            exclusivityPolicy);
        HostIdentityReadResult exactIdentity = composedIdentity ?? hostIdentity.ReadExactIdentity();
        ProductionBatteryReadEvidence admittedReadEvidence =
            readEvidence == ProductionBatteryReadEvidence.Production
                ? GetRz090581ProductionBatteryReadEvidence(exactIdentity)
                : readEvidence;
        GpuOverclockCapabilities? gpuOverclockCapabilities = admitGpuOverclock
            ? GetRz090581GpuOverclockCapabilities(exactIdentity)
            : null;
        (
            DeviceFeatureAccess? hyperBoostAccess,
            DeviceFeatureAccess? hyperBoostWithoutCoolingPadAccess,
            HyperBoostBaseModeCapabilities? hyperBoostBaseModes,
            DeviceCommandCatalog admittedHyperBoostCatalog) =
            GetRz090581HyperBoostFactoryComposition(
                exactIdentity,
                hyperBoostCatalog,
                HyperBoostWithoutCoolingPadEvidenceGates.Current.WriteAdmitted);
        if (allowPadlessHyperBoostLifecycleValidation
            && !HyperBoostWithoutCoolingPadEvidenceGates.Current
                .LifecycleValidationReady)
        {
            throw new UnvalidatedCommandException(
                "Developer pad-less lifecycle validation remains blocked until every non-lifecycle evidence gate is reviewed.");
        }
        IHyperBoostEligibilitySource? hyperBoostEligibility =
            hyperBoostAccess == DeviceFeatureAccess.ReadWrite
                ? new WindowsHyperBoostEligibilitySource(native)
                : null;
        IReadOnlySet<AdapterPowerState> admittedAdapterPowerStates =
            GetRz090581AdmittedAdapterPowerStates(exactIdentity);
        (bool supportsDirectManualFanTransitions, bool supportsBatterySaverFanStop) =
            GetRz090581FanCapabilityAdmission(
                exactIdentity,
                catalog,
                directManualFanTransitionEvidenceAdmitted);
        ThxAudioCapabilities? thxAudioCapabilities =
            GetRz090581ThxAudioCapabilities(exactIdentity);
        return new ProductionBatteryFactory(
            catalog,
            admittedReadEvidence,
            static () => new ValidationRunContext(),
            settleDelay => new ValidationActorFactory(
                opener,
                new OverlappedFeatureOperation(native),
                hardwareAccessGuard,
                TimeProvider.System,
                DefaultExchangeTimeout,
                exclusivityPolicy,
                settleDelay),
            TimeProvider.System,
            DefaultExchangeTimeout,
            DefaultCleanupDrainTimeout,
            PendingDisposalRegistry.Shared,
            admittedAdapterPowerStates: admittedAdapterPowerStates,
            gpuOverclockCapabilities: gpuOverclockCapabilities,
            sharedCommandGate: Rz090581FeatureCommandGate.Shared,
            hyperBoostAccess: hyperBoostAccess,
            hyperBoostWithoutCoolingPadAccess: hyperBoostWithoutCoolingPadAccess,
            hyperBoostBaseModes: hyperBoostBaseModes,
            hyperBoostCatalog: admittedHyperBoostCatalog,
            hyperBoostEligibility: hyperBoostEligibility,
            allowPadlessHyperBoostLifecycleValidation:
                allowPadlessHyperBoostLifecycleValidation,
            supportsDirectManualFanTransitions: supportsDirectManualFanTransitions,
            supportsBatterySaverFanStop: supportsBatterySaverFanStop,
            // Source and physical evidence are separate metadata. The guardian
            // independently admits the live device, EC and owned mailbox session.
            hasFanStopTrialEvidence: IsExactModelScopedRz090581Identity(exactIdentity),
            hasFanStopSourceEvidence: FanStopModelContract.ForProfile(TargetBladeDevice.Model,
                TargetBladeDevice.ProductId, WindowsHostIdentitySource.ProductionIdentity.ProductName).Count != 0,
            // Ordinary controls remain advisory. Stopping cooling requires a fresh
            // competing-controller and exact-host check at each native submission.
            stopHardwareAdmission: () => hardwareAccessGuard.Check().Safe
                && IsExactModelScopedRz090581Identity(hostIdentity.ReadExactIdentity()),
            thxAudioCapabilities: thxAudioCapabilities,
            laptopControlRecoveryIdentity: $"{TargetBladeDevice.Model}|{TargetBladeDevice.VendorId:X4}:{TargetBladeDevice.ProductId:X4}",
            capturePowerSource: capturePowerSource,
            supportsOrdinaryThermalControlOnUnclassifiedExternalPower: IsExactModelScopedRz090581Identity(exactIdentity),
            // Synapse product 736 sets hasLocalDimming and couples local dimming to
            // Windows HDR, like RZ09-0530 (mw main.b2e1b23c byte 163692, 6737.45e4affd
            // bytes 1201990 and 1202173). Shown only; no local dimming command is admitted.
            localDimmingCapabilities: new LocalDimmingCapabilities(DeviceFeatureAccess.ObservedOnly, SupportsClear: false));
    }

    internal static (bool DirectManualTransitions, bool BatterySaverFanStop)
        GetRz090581FanCapabilityAdmission(
            HostIdentityReadResult exactIdentity,
            DeviceCommandCatalog catalog,
            bool trustedExactFixture) =>
        (
            GetRz090581SupportsDirectManualFanTransitions(exactIdentity, catalog, trustedExactFixture),
            // Fans stopped after the developer 1500 RPM request, but the brief
            // 2000 RPM preparation had no held control or reversal. This does not
            // establish causal or reliable fan stop. Keep that separate capability
            // unadmitted without changing ordinary manual controls or saved intent.
            false
        );

    internal static bool GetRz090581SupportsDirectManualFanTransitions(
        HostIdentityReadResult exactIdentity,
        DeviceCommandCatalog catalog,
        bool trustedExactFixture)
    {
        ArgumentNullException.ThrowIfNull(catalog);
        // The production caller sets this only after loading the embedded RZ09-0581
        // fixture through its code-controlled hash registry and exact target identity.
        return trustedExactFixture
            && IsExactModelScopedRz090581Identity(exactIdentity)
            && ProductionBatteryPort.HasDirectManualFanCommandSet(catalog);
    }

    internal static ProductionBatteryReadEvidence
        GetRz090581ProductionBatteryReadEvidence(
            HostIdentityReadResult exactIdentity) =>
        IsExactModelScopedRz090581Identity(exactIdentity)
            ? ProductionBatteryReadEvidence.Rz090581ModelScoped
            : ProductionBatteryReadEvidence.Production;

    internal static ThxAudioCapabilities? GetRz090581ThxAudioCapabilities(
        HostIdentityReadResult exactIdentity) =>
        IsExactModelScopedRz090581Identity(exactIdentity)
            ? new ThxAudioCapabilities(
                DeviceFeatureAccess.ReadWrite,
                ThxAudioProductIds.Rznb12)
            : null;

    internal static GpuOverclockCapabilities? GetRz090581GpuOverclockCapabilities(
        HostIdentityReadResult exactIdentity) => exactIdentity is
        {
            Evidence: not null,
            Failure: null,
            FirmwareCompatibility: HostFirmwareCompatibility.Tested
                or HostFirmwareCompatibility.UntestedAllowed
                or HostFirmwareCompatibility.ModelScoped,
        }
            // These are the Synapse-visible policy-envelope bounds observed on
            // the exact RZ09-0581. GPU tuning is performed through NVIDIA's API,
            // so admission is independent of BIOS version after exact-device
            // identity succeeds. The independently queried driver range remains
            // a second per-write gate; bounded reversible validation establishes
            // the 5 MHz UI step inside this envelope, but not every endpoint.
            ? new GpuOverclockCapabilities(
                new DeviceNumericRange(-1000, 400, null),
                new DeviceNumericRange(-1000, 3000, null),
                DeviceFeatureAccess.ReadWrite)
            {
                SupportsEnableDisable = true,
            }
            : null;

    internal static DeviceFeatureAccess? GetRz090581HyperBoostAccess(
        HostIdentityReadResult exactIdentity,
        bool reversibleWritesAdmitted = false) => exactIdentity is
        {
            Evidence:
            {
                Manufacturer: "Razer",
                ProductName: "Blade 16 - RZ09-0581",
            } evidence,
            Failure: null,
        }
            ? exactIdentity.FirmwareCompatibility is
                HostFirmwareCompatibility.Tested
                or HostFirmwareCompatibility.UntestedAllowed
                or HostFirmwareCompatibility.ModelScoped
                    ? reversibleWritesAdmitted
                        ? DeviceFeatureAccess.ReadWrite
                        : DeviceFeatureAccess.ReadOnly
                    : DeviceFeatureAccess.ObservedOnly
            : null;

    internal static (
        DeviceFeatureAccess? Access,
        DeviceFeatureAccess? WithoutCoolingPadAccess,
        HyperBoostBaseModeCapabilities? BaseModes)
        GetRz090581HyperBoostCapabilities(
            HostIdentityReadResult exactIdentity,
            bool reversibleWritesAdmitted,
            bool padlessWritesAdmitted)
    {
        DeviceFeatureAccess? access = GetRz090581HyperBoostAccess(
            exactIdentity,
            reversibleWritesAdmitted);
        DeviceFeatureAccess? withoutCoolingPadAccess =
            GetRz090581HyperBoostWithoutCoolingPadAccess(
                exactIdentity,
                reversibleWritesAdmitted && padlessWritesAdmitted);
        HyperBoostBaseModeCapabilities? baseModes =
            GetRz090581HyperBoostBaseModeCapabilities(exactIdentity);
        if (access is not { } maximumAccess || baseModes is null)
        {
            return (access, withoutCoolingPadAccess, null);
        }

        return (
            access,
            withoutCoolingPadAccess,
            new HyperBoostBaseModeCapabilities(
                BoundAccess(baseModes.Silent, maximumAccess),
                BoundAccess(baseModes.Balanced, maximumAccess),
                BoundAccess(baseModes.Performance, maximumAccess))
            {
                Custom = baseModes.Custom is { } custom
                    ? BoundAccess(custom, maximumAccess)
                    : null,
            });

        static DeviceFeatureAccess BoundAccess(
            DeviceFeatureAccess candidate,
            DeviceFeatureAccess maximum) => candidate > maximum
                ? maximum
                : candidate;
    }

    internal static (
        DeviceFeatureAccess? Access,
        DeviceFeatureAccess? WithoutCoolingPadAccess,
        HyperBoostBaseModeCapabilities? BaseModes,
        DeviceCommandCatalog AdmittedCatalog)
        GetRz090581HyperBoostFactoryComposition(
            HostIdentityReadResult exactIdentity,
            DeviceCommandCatalog hyperBoostCatalog,
            bool padlessWritesAdmitted)
    {
        ArgumentNullException.ThrowIfNull(hyperBoostCatalog);
        bool reversibleWritesAdmitted =
            ProductionBatteryPort.HasHyperBoostCommandSet(hyperBoostCatalog);
        (
            DeviceFeatureAccess? access,
            DeviceFeatureAccess? withoutCoolingPadAccess,
            HyperBoostBaseModeCapabilities? baseModes) =
            GetRz090581HyperBoostCapabilities(
                exactIdentity,
                reversibleWritesAdmitted,
                reversibleWritesAdmitted && padlessWritesAdmitted);
        return (
            access,
            withoutCoolingPadAccess,
            baseModes,
            access == DeviceFeatureAccess.ReadWrite
                ? hyperBoostCatalog
                : DeviceCommandCatalog.Empty);
    }

    internal static DeviceFeatureAccess? GetRz090581HyperBoostWithoutCoolingPadAccess(
        HostIdentityReadResult exactIdentity,
        bool writesAdmitted = false) => IsExactModelScopedRz090581Identity(exactIdentity)
            ? writesAdmitted
                ? DeviceFeatureAccess.ReadWrite
                : DeviceFeatureAccess.ObservedOnly
            : null;

    internal static HyperBoostBaseModeCapabilities?
        GetRz090581HyperBoostBaseModeCapabilities(
            HostIdentityReadResult exactIdentity) => exactIdentity is
            {
                Evidence:
                {
                    Manufacturer: "Razer",
                    ProductName: "Blade 16 - RZ09-0581",
                },
                Failure: null,
                FirmwareCompatibility: HostFirmwareCompatibility.Tested
                    or HostFirmwareCompatibility.UntestedAllowed
                    or HostFirmwareCompatibility.ModelScoped,
            }
            ? HyperBoostBaseModeAdmissionSource.ReadCapabilities()
            : null;

    internal static IReadOnlySet<AdapterPowerState>
        GetRz090581AdmittedAdapterPowerStates(HostIdentityReadResult exactIdentity) =>
        IsExactModelScopedRz090581Identity(exactIdentity)
            ? AdapterPowerProtocol.SynapseAdapterStates
            : new HashSet<AdapterPowerState>();

    internal static bool IsExactModelScopedRz090581Identity(
        HostIdentityReadResult exactIdentity) => exactIdentity is
        {
            Evidence:
            {
                Manufacturer: "Razer",
                ProductName: "Blade 16 - RZ09-0581",
            },
            Failure: null,
            FirmwareCompatibility: HostFirmwareCompatibility.Tested
                or HostFirmwareCompatibility.ModelScoped
                or HostFirmwareCompatibility.UntestedAllowed,
        };

    private static HidSessionResult<IProductionBatteryPort> Failure(
        HidSessionFailureKind failure,
        HidSessionFailureDiagnostic? diagnostic = null) => new(null, failure)
        {
            Diagnostic = diagnostic,
        };
}
