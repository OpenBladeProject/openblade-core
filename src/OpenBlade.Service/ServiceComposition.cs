using System.Text.Json;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using OpenBlade.Protocol;

namespace OpenBlade.Service;

internal static class ServiceComposition
{
    // Everything the Service consists of. Nothing here is constructed until the
    // host starts, and a test starts exactly these registrations.
    internal static IServiceCollection AddOpenBladeService(this IServiceCollection services, ServiceStartupTiming startupTiming)
    {
        string machineDataDirectory = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
            "OpenBlade");
        services.AddSingleton(provider => new BatteryConfigurationStore(
            Path.Combine(machineDataDirectory, "profiles.json"),
            Path.Combine(machineDataDirectory, "battery-preferences.json"),
            Path.Combine(machineDataDirectory, "battery-configuration.commit.json"),
            provider.GetRequiredService<ProfileSetValidator>()));
        services.AddSingleton(new PersistentOverrideStore(
            Path.Combine(machineDataDirectory, "manual-overrides.json")));
        services.AddSingleton(new ServiceRunMarkerStore(
            Path.Combine(machineDataDirectory, "service-running.json")));
        services.AddSingleton<IUserConfigurationRepository>(provider =>
            new UserConfigurationRepository(
                machineDataDirectory,
                provider.GetRequiredService<ProfileSetValidator>()));
        services.AddSingleton<MachineProfileBootstrapper>();
        services.AddSingleton<IRunningProcessSource, RunningProcessSource>();
        services.AddSingleton<IWindowsServiceSource, WindowsServiceSource>();
        services.AddSingleton<IControllerPresenceMonitor, WindowsControllerPresenceMonitor>();
        services.AddSingleton<IHardwareAccessGuard>(provider =>
            new WindowsHardwareAccessGuard(
                provider.GetRequiredService<IControllerPresenceMonitor>()));
        services.AddWindowsPowerState();
        services.AddMultiUserSessionSupport();
        services.AddVerifiedBladeDeviceProvider();
        services.AddDiagnostics();
        services.AddSingleton<IStatusSubscriptionHub>(
            _ => new StatusSubscriptionHub(TimeProvider.System));
        services.AddSingleton<LowPowerGate>();
        services.AddSingleton<IServiceLifecycleEventSource, WindowsServiceLifecycleEventSource>();
        services.AddSingleton<IDisplayBrightnessHidController, DisplayBrightnessHidController>();
        services.AddServiceControlRuntime(machineDataDirectory);
        services.AddSingleton<IServiceShutdownSignal, HostServiceShutdownSignal>();
        services.AddSingleton<ControlRequestHandler>();
        services.AddSingleton(startupTiming);
        // Registered first: the host constructs it before Worker and so before the production factories.
        services.AddHostedService<ServiceMailboxCustodyStartup>();
        services.AddHostedService<Worker>();
        return services;
    }

    internal static IServiceCollection AddServiceControlRuntime(
        this IServiceCollection services,
        string machineDataDirectory)
    {
        ArgumentNullException.ThrowIfNull(services);
        string journalPath = Path.Combine(
            string.IsNullOrWhiteSpace(machineDataDirectory)
                ? throw new ArgumentException(
                    "A machine-data directory is required.",
                    nameof(machineDataDirectory))
                : Path.GetFullPath(machineDataDirectory),
            "hyperboost-ownership.json");

        services.AddSingleton<IHyperBoostOwnershipJournalStore>(
            _ => new HyperBoostOwnershipJournalStore(journalPath));
        services.AddSingleton<ICpuTuningOwnershipJournalStore>(_ => new CpuTuningOwnershipJournalStore(
            Path.Combine(Path.GetDirectoryName(journalPath)!, "cpu-tuning-ownership.json")));
        services.AddSingleton<ICpuLiveCurveOwnershipJournalStore>(_ => new CpuLiveCurveOwnershipJournalStore(
            Path.Combine(Path.GetDirectoryName(journalPath)!, "cpu-live-curve-ownership.json")));
        services.AddSingleton<ICpuLivePowerOwnershipJournalStore>(_ => new CpuLivePowerOwnershipJournalStore(
            Path.Combine(Path.GetDirectoryName(journalPath)!, "cpu-live-power-ownership.json")));
        services.AddSingleton(provider => new WindowsCpuLiveTuningTrustedNativeProvider(
            WindowsRz090528CpuQueryAdapter.GetInstalledNativeSession(),
            () => provider.GetRequiredService<CpuTuningController>(), new WindowsCpuTuningObservationSource()));
        services.AddSingleton(provider => new CpuTuningController(new WindowsCpuTuningObservationSource(),
            provider.GetRequiredService<ICpuTuningOwnershipJournalStore>(),
            curveBackend: new CpuLiveCurveNativeBackend(WindowsRz090528CpuQueryAdapter.GetInstalledNativeSession(),
                provider.GetRequiredService<WindowsCpuLiveTuningTrustedNativeProvider>()),
            curveStore: provider.GetRequiredService<ICpuLiveCurveOwnershipJournalStore>(),
            powerBackend: new CpuLivePowerNativeBackend(WindowsRz090528CpuQueryAdapter.GetInstalledNativeSession(),
                provider.GetRequiredService<WindowsCpuLiveTuningTrustedNativeProvider>()),
            powerStore: provider.GetRequiredService<ICpuLivePowerOwnershipJournalStore>(),
            readRecoveryBoot: new WindowsCpuBootSequenceReader().Read,
            recoveryWorkerIdle: () => CpuNativeWorkerCoordinator.ForSession(WindowsRz090528CpuQueryAdapter.GetInstalledNativeSession()).Status
                is { WorkerOutstanding: false, Invalid: false }));
        // Its own registration, so composition tests resolve the production store
        // without constructing the runtime and its hardware backends. The store
        // reads the handoff binding lazily, never at construction.
        services.AddSingleton(CreateNativeHandbackStore);
        services.AddSingleton<IServiceControlRuntime>(provider =>
        {
            // The runtime requires this registered store. Requesting it first lets
            // a composition test observe that request and stop before the rest
            // of this factory runs.
            NativeHandbackStore nativeHandbackStore = provider.GetRequiredService<NativeHandbackStore>();
            ServiceControlRuntime? runtime = null;
            var guardian = new GuardianFanStopBackend(new WindowsFanStopGuardianClient(
                machineDataDirectory, token => runtime!.ReadFanStopServiceAdmissionAsync(token),
                () => runtime!.ReadFanStopContinuationAdmission()));
            runtime = new ServiceControlRuntime(
                provider.GetRequiredService<BatteryConfigurationStore>(),
                provider.GetRequiredService<PersistentOverrideStore>(),
                provider.GetRequiredService<IPowerStateProvider>(),
                provider.GetRequiredService<IStatusSubscriptionHub>(),
                provider.GetRequiredService<IVerifiedBladeDeviceProvider>(),
                provider.GetRequiredService<DiagnosticHistory>(),
                provider.GetRequiredService<LowPowerGate>(),
                provider.GetRequiredService<IControllerPresenceMonitor>(),
                provider.GetRequiredService<IFirmwareVersionSource>(),
                static (delay, token) => Task.Delay(delay, token),
                provider.GetRequiredService<ProfileSetValidator>(),
                userConfigurationRepository:
                    provider.GetRequiredService<IUserConfigurationRepository>(),
                displayBrightnessHidController:
                    provider.GetRequiredService<IDisplayBrightnessHidController>(),
                hyperBoostOwnershipJournalStore:
                    provider.GetRequiredService<IHyperBoostOwnershipJournalStore>(),
                laptopControlPendingStore: new LaptopControlPendingStore(
                    Path.Combine(machineDataDirectory, "laptop-control-pending.json")),
                fanStopBackend: guardian,
                cpuTuningController: provider.GetRequiredService<CpuTuningController>(),
                coolingPadDeviceProvider: new WindowsCoolingPadDeviceProvider(),
                coolingPadStateDirectory: Path.Combine(machineDataDirectory, "cooling-pad"),
                setAsideReleasePath: Path.Combine(machineDataDirectory, SetAsideHold.FileName),
                nativeHandbackStore: nativeHandbackStore);
            return runtime;
        });
        services.AddSingleton<ServiceSessionPowerTransitionCoordinator>();
        return services;
    }

    // The store reads this start's native custody binding through the same
    // handoff that owns startup admission.
    internal static NativeHandbackStore CreateNativeHandbackStore(IServiceProvider provider) =>
        new(() => provider.GetRequiredService<ServiceMailboxHandoff>().NativeHandbacks);

    internal static IServiceCollection AddDiagnostics(this IServiceCollection services)
    {
        ArgumentNullException.ThrowIfNull(services);

        services.AddSingleton<DiagnosticHistory>();
        services.AddSingleton<ILoggerProvider>(provider =>
            provider.GetRequiredService<DiagnosticHistory>());
        services.AddSingleton<IFirmwareVersionSource, WindowsFirmwareVersionSource>();
        services.AddSingleton<IAuthorizedUserTokenSource, WindowsAuthorizedUserTokenSource>();
        services.AddSingleton<IDiagnosticMetadataSource, WindowsDiagnosticMetadataSource>();
        services.AddSingleton<IDiagnosticArchiveProvider, DiagnosticArchiveProvider>();
        return services;
    }

    internal static IServiceCollection AddWindowsPowerState(this IServiceCollection services)
    {
        ArgumentNullException.ThrowIfNull(services);
        services.AddSingleton<IPowerStateProvider>(provider =>
            provider.GetService<ILogger<WindowsPowerStateProvider>>() is { } logger
                ? new WindowsPowerStateProvider(logger)
                : new WindowsPowerStateProvider());
        return services;
    }

    internal static IServiceCollection AddMultiUserSessionSupport(
        this IServiceCollection services)
    {
        ArgumentNullException.ThrowIfNull(services);
        services.AddSingleton<IInteractiveSessionAuthority, WindowsInteractiveSessionAuthority>();
        services.AddSingleton<IServiceClientContextResolver, WindowsServiceClientContextResolver>();
        return services;
    }

    internal static IServiceCollection AddVerifiedBladeDeviceProvider(
        this IServiceCollection services)
    {
        ArgumentNullException.ThrowIfNull(services);

        services.AddSingleton<ServiceMailboxHandoff>();
        services.AddSingleton<FirmwareCompatibilityPolicy>();
        services.AddSingleton<IProductionBatteryPortFactory>(provider =>
            ExperimentalBladeFactory.CreateForCurrentHost(
                () => provider.GetRequiredService<IPowerStateProvider>().CapturePowerSource(),
                provider.GetRequiredService<ServiceMailboxHandoff>().Lifetime) ?? CreateProductionBatteryFactory(
                PadlessHyperBoostLifecycleValidationBuildIdentity.ReadCurrent().Enabled,
                () => BatteryValidationFactory.CreateWindowsProductionBatteryForPadlessHyperBoostLifecycleValidation(
                    () => provider.GetRequiredService<IPowerStateProvider>().CapturePowerSource(),
                    provider.GetRequiredService<ServiceMailboxHandoff>().Lifetime),
                () => BatteryValidationFactory.CreateWindowsProductionBatteryForService(
                    provider.GetRequiredService<FirmwareCompatibilityPolicy>(),
                    () => provider.GetRequiredService<IPowerStateProvider>().CapturePowerSource(),
                    provider.GetRequiredService<ServiceMailboxHandoff>().Lifetime),
                () => ProductionBatteryFactory.CreateWindowsReadOnly(
                    provider.GetRequiredService<FirmwareCompatibilityPolicy>(),
                    provider.GetRequiredService<ServiceMailboxHandoff>().Lifetime)));
        services.AddSingleton<IProductionLightingPortFactory>(provider =>
            provider.GetRequiredService<IProductionBatteryPortFactory>() is ExperimentalBladeFactory experimental
                ? experimental.CreateLightingFactory()
                : CreateProductionLightingFactory(
                    provider.GetRequiredService<FirmwareCompatibilityPolicy>(),
                    provider.GetRequiredService<ServiceMailboxHandoff>().Lifetime));
        services.AddSingleton(provider =>
            CreateProfileSetValidator(
                provider.GetRequiredService<IProductionBatteryPortFactory>(),
                provider.GetRequiredService<IProductionLightingPortFactory>()));
        services.AddSingleton<IFanRpmQueryRunFactory>(provider =>
            provider.GetRequiredService<IProductionBatteryPortFactory>() is ExperimentalBladeFactory
                ? UnavailableExperimentalFanRpmFactory.Instance
                : BatteryValidationFactory.CreateWindowsFanRpmForService(
                    provider.GetRequiredService<FirmwareCompatibilityPolicy>(),
                    provider.GetRequiredService<ServiceMailboxHandoff>().Lifetime));
        services.AddSingleton<IGpuClockOffsetController>(_ =>
            new NvidiaGpuClockOffsetController(NvidiaNvmlClockOffsetApi.Instance));
        services.AddSingleton<IVerifiedBladeDeviceProvider>(provider =>
        {
            FirmwareCompatibilityPolicy compatibilityPolicy =
                provider.GetRequiredService<FirmwareCompatibilityPolicy>();
            IProductionBatteryPortFactory batteryFactory =
                provider.GetRequiredService<IProductionBatteryPortFactory>();
            return new WindowsVerifiedBladeDeviceProvider(
                batteryFactory is ExperimentalBladeFactory experimental
                    ? experimental.Probe
                    : () => BatteryValidationFactory.ProbeWindowsForService(compatibilityPolicy,
                        provider.GetRequiredService<ServiceMailboxHandoff>().Lifetime),
                batteryFactory,
                provider.GetRequiredService<IFanRpmQueryRunFactory>(),
                provider.GetRequiredService<IProductionLightingPortFactory>(),
                provider.GetRequiredService<IGpuClockOffsetController>(),
                provider.GetService<ILogger<WindowsVerifiedBladeDeviceProvider>>(),
                compatibilityPolicy: compatibilityPolicy,
                gpuActivitySource: new WindowsGpuActivitySource(),
                lowPowerGate: provider.GetRequiredService<LowPowerGate>(),
                mailboxLifetime: provider.GetRequiredService<ServiceMailboxHandoff>().Lifetime);
        });
        return services;
    }

    internal static IProductionBatteryPortFactory CreateProductionBatteryFactory() =>
        CreateProductionBatteryFactory(
            PadlessHyperBoostLifecycleValidationBuildIdentity.ReadCurrent().Enabled
                ? () => BatteryValidationFactory.CreateWindowsProductionBatteryForPadlessHyperBoostLifecycleValidation(
                    WindowsPowerStateProvider.CaptureWindowsPowerSource)
                : () => BatteryValidationFactory.CreateWindowsProductionBatteryForService(
                    WindowsPowerStateProvider.CaptureWindowsPowerSource),
            ProductionBatteryFactory.CreateWindowsReadOnly);

    internal static IProductionBatteryPortFactory CreateProductionBatteryFactory(
        FirmwareCompatibilityPolicy compatibilityPolicy)
    {
        ArgumentNullException.ThrowIfNull(compatibilityPolicy);
        return CreateProductionBatteryFactory(
            () => BatteryValidationFactory.CreateWindowsProductionBatteryForService(
                compatibilityPolicy, WindowsPowerStateProvider.CaptureWindowsPowerSource),
            () => ProductionBatteryFactory.CreateWindowsReadOnly(
                compatibilityPolicy));
    }

    internal static IProductionBatteryPortFactory CreateProductionBatteryFactory(
        Func<IProductionBatteryPortFactory> createAdmitted,
        Func<IProductionBatteryPortFactory> createReadOnly)
    {
        ArgumentNullException.ThrowIfNull(createAdmitted);
        ArgumentNullException.ThrowIfNull(createReadOnly);
        try
        {
            return createAdmitted();
        }
        catch (UnvalidatedCommandException)
        {
            return createReadOnly();
        }
        catch (JsonException)
        {
            return createReadOnly();
        }
    }

    internal static IProductionBatteryPortFactory CreateProductionBatteryFactory(
        bool validationBuildEnabled,
        Func<IProductionBatteryPortFactory> createValidation,
        Func<IProductionBatteryPortFactory> createAdmitted,
        Func<IProductionBatteryPortFactory> createReadOnly)
    {
        ArgumentNullException.ThrowIfNull(createValidation);
        ArgumentNullException.ThrowIfNull(createAdmitted);
        if (!validationBuildEnabled)
        {
            return CreateProductionBatteryFactory(createAdmitted, createReadOnly);
        }

        try
        {
            return createValidation();
        }
        catch (Exception exception) when (exception is
            UnvalidatedCommandException or JsonException)
        {
            return CreateProductionBatteryFactory(createAdmitted, createReadOnly);
        }
    }

    internal static IProductionLightingPortFactory CreateProductionLightingFactory() =>
        CreateProductionLightingFactory(
            BatteryValidationFactory.CreateWindowsProductionLightingForService,
            ProductionLightingFactory.CreateWindowsReadOnly);

    internal static IProductionLightingPortFactory CreateProductionLightingFactory(
        FirmwareCompatibilityPolicy compatibilityPolicy, MailboxLifetime? lifetime = null)
    {
        ArgumentNullException.ThrowIfNull(compatibilityPolicy);
        return CreateProductionLightingFactory(
            () => BatteryValidationFactory.CreateWindowsProductionLightingForService(
                compatibilityPolicy, lifetime),
            () => ProductionLightingFactory.CreateWindowsReadOnly(
                compatibilityPolicy, lifetime));
    }

    internal static IProductionLightingPortFactory CreateProductionLightingFactory(
        Func<IProductionLightingPortFactory> createAdmitted,
        Func<IProductionLightingPortFactory> createReadOnly)
    {
        ArgumentNullException.ThrowIfNull(createAdmitted);
        ArgumentNullException.ThrowIfNull(createReadOnly);
        try
        {
            return createAdmitted();
        }
        catch (UnvalidatedCommandException)
        {
            return createReadOnly();
        }
        catch (JsonException)
        {
            return createReadOnly();
        }
    }

    internal static ProfileSetValidator CreateProfileSetValidator(
        IProductionBatteryPortFactory batteryFactory,
        IProductionLightingPortFactory lightingFactory)
    {
        ArgumentNullException.ThrowIfNull(batteryFactory);
        ArgumentNullException.ThrowIfNull(lightingFactory);
        return batteryFactory switch
        {
            ExperimentalBladeFactory { IsModelSelected: true } experimental =>
                ProfileSetValidator.CreateForDeviceCapabilities(experimental.PotentialCapabilities),
            ExperimentalBladeFactory unselected =>
                ProfileSetValidator.CreateForAnyDeviceCapabilities(() => unselected.PossibleCapabilities),
            _ => ProfileSetValidator.CreateForDeviceCapabilities(
                batteryFactory.Capabilities, lightingFactory.Capabilities),
        };
    }

    private sealed class UnavailableExperimentalFanRpmFactory : IFanRpmQueryRunFactory
    {
        internal static readonly UnavailableExperimentalFanRpmFactory Instance = new();
        public Task<HidSessionResult<IFanRpmQueryPort>> OpenAsync(CancellationToken cancellationToken) =>
            Task.FromResult(new HidSessionResult<IFanRpmQueryPort>(null, HidSessionFailureKind.IdentityBlocked));
    }
}
