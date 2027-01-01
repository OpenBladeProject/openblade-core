using System.Diagnostics;
using System.Runtime.CompilerServices;
using Microsoft.Extensions.Logging;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

[assembly: InternalsVisibleTo("OpenBlade.Service.Tests")]

namespace OpenBlade.Service;

public sealed class WindowsVerifiedBladeDeviceProvider :
    IVerifiedBladeDeviceProvider,
    IGpuClockOffsetConfirmationInvalidator,
    IDisposable
{
    private static readonly TimeSpan RecentReadyProbeGracePeriod =
        TimeSpan.FromSeconds(15);
    private static readonly TimeSpan DefaultShutdownBudget = TimeSpan.FromSeconds(5);

    internal static Func<BatteryValidationProbeResult> ProductionProbeFactory { get; } =
        BatteryValidationFactory.ProbeWindowsForService;

    internal static Func<IProductionBatteryPortFactory> ProductionPortFactory { get; } =
        ServiceComposition.CreateProductionBatteryFactory;

    internal static Func<IFanRpmQueryRunFactory> ProductionFanRpmFactory { get; } =
        BatteryValidationFactory.CreateWindowsFanRpmForService;

    internal static Func<IProductionLightingPortFactory> ProductionLightingPortFactory { get; } =
        ServiceComposition.CreateProductionLightingFactory;

    private readonly Func<BatteryValidationProbeResult> probe;
    private readonly IProductionBatteryPortFactory batteryFactory;
    private readonly FirmwareCompatibilityPolicy compatibilityPolicy;
    private readonly SerializedBladeDevice device;
    private readonly object providerLifecycleSync = new();
    private DiagnosticDeviceVerification verificationDiagnostics =
        DiagnosticDeviceVerification.NotObserved;
    private long lastReadyProbeTimestamp;
    private int firmwareCompatibility;
    private int requiresUntestedFirmwareOverride;
    private int disposed;
    internal MailboxLifetime? MailboxLifetime { get; }

    public WindowsVerifiedBladeDeviceProvider()
        : this(
            ProductionProbeFactory,
            ProductionPortFactory(),
            ProductionFanRpmFactory(),
            ProductionLightingPortFactory(),
            new NvidiaGpuClockOffsetController(),
            gpuActivitySource: new WindowsGpuActivitySource())
    {
    }

    internal WindowsVerifiedBladeDeviceProvider(
        Func<BatteryValidationProbeResult> probe,
        IProductionBatteryPortFactory batteryFactory,
        IFanRpmQueryRunFactory fanRpmFactory,
        IProductionLightingPortFactory? lightingFactory = null,
        IGpuClockOffsetController? gpuClockOffsets = null,
        ILogger<WindowsVerifiedBladeDeviceProvider>? logger = null,
        TimeSpan? shutdownBudget = null,
        Action? onClosing = null,
        FirmwareCompatibilityPolicy? compatibilityPolicy = null,
        IGpuActivitySource? gpuActivitySource = null,
        Func<TimeSpan, CancellationToken, Task>? preWriteRetryDelay = null,
        LowPowerGate? lowPowerGate = null,
        MailboxLifetime? mailboxLifetime = null)
    {
        TimeSpan effectiveShutdownBudget = shutdownBudget ?? DefaultShutdownBudget;
        if (effectiveShutdownBudget <= TimeSpan.Zero ||
            effectiveShutdownBudget.TotalMilliseconds > int.MaxValue)
        {
            throw new ArgumentOutOfRangeException(nameof(shutdownBudget));
        }

        this.probe = probe ?? throw new ArgumentNullException(nameof(probe));
        MailboxLifetime = mailboxLifetime;
        this.batteryFactory = batteryFactory ?? throw new ArgumentNullException(nameof(batteryFactory));
        this.compatibilityPolicy = compatibilityPolicy
            ?? new FirmwareCompatibilityPolicy();
        device = new SerializedBladeDevice(
            batteryFactory,
            fanRpmFactory ?? throw new ArgumentNullException(nameof(fanRpmFactory)),
            lightingFactory ?? UnavailableProductionLightingFactory.Instance,
            gpuClockOffsets ?? UnavailableGpuClockOffsetController.Instance,
            gpuActivitySource ?? InactiveGpuActivitySource.Instance,
            logger,
            effectiveShutdownBudget,
            onClosing,
            preWriteRetryDelay ?? Task.Delay,
            lowPowerGate);
    }

    public void SetBatterySaverFanStopContext(bool readbackRequested, Func<bool>? writeAdmission) =>
        device.SetBatterySaverFanStopContext(readbackRequested, writeAdmission);

    public void SetAllowUntestedFirmware(bool enabled)
    {
        compatibilityPolicy.AllowUntestedFirmware = enabled;
        if (!enabled && RequiresUntestedFirmwareOverride)
        {
            Volatile.Write(
                ref firmwareCompatibility,
                (int)FirmwareCompatibilityStatus.UntestedBlocked);
        }
    }

    // Models sharing a Windows product name have no experimental device until a
    // probe selects the exact USB product, possibly after the service started.
    private ExperimentalBladeFactory? ExperimentalFactory =>
        batteryFactory is ExperimentalBladeFactory { IsModelSelected: true } factory ? factory : null;

    public bool IsExperimentalDevice => ExperimentalFactory is not null;

    public string? LaptopControlRecoveryIdentity => batteryFactory is ProductionBatteryFactory production
        ? production.LaptopControlRecoveryIdentity : ExperimentalFactory?.LaptopControlRecoveryIdentity;

    public void SetRecoveryWriteAdmission(Func<bool> admission) =>
        device.SetRecoveryWriteAdmission(admission);

    public Task<IDisposable> AcquireFanStopHardwareLeaseAsync(CancellationToken cancellationToken) =>
        device.AcquireFanStopHardwareLeaseAsync(cancellationToken);

    public string? ExperimentalSupportSource => ExperimentalFactory?.EvidenceSource;

    public bool IsExperimentalWritesPaused => ExperimentalFactory?.IsWritesPaused == true;

    public DeviceCapabilities? ExperimentalCapabilities => ExperimentalFactory?.Capabilities;

    public Task<ConfirmedDeviceState> ResumeExperimentalWritesAsync(
        Func<ConfirmedDeviceState, bool> acceptObservedState,
        Func<bool> stillAuthorized,
        CancellationToken cancellationToken) =>
        device.ResumeExperimentalWritesAsync(acceptObservedState, stillAuthorized, cancellationToken);

    public DiagnosticExperimentalSupport GetExperimentalSupportDiagnostics() =>
        ExperimentalFactory?.GetDiagnostics() ?? DiagnosticExperimentalSupport.NotDetected;

    public void SetLightingRefreshRate(LightingRefreshRate refreshRate) =>
        device.SetDesiredLightingRefreshRate(refreshRate);

    public FirmwareCompatibilityStatus FirmwareCompatibility =>
        (FirmwareCompatibilityStatus)Volatile.Read(ref firmwareCompatibility);

    public bool RequiresUntestedFirmwareOverride =>
        Volatile.Read(ref requiresUntestedFirmwareOverride) != 0;

    public DiagnosticDeviceVerification GetCachedDeviceVerificationDiagnostics() =>
        Volatile.Read(ref verificationDiagnostics);

    // Only a bounded CPU getter that has already obtained a fresh exact device
    // may use this lifetime check; USB devnode continuity is independently held
    // by its native provider. This does not authorize device commands.
    internal bool IsCpuGetterDeviceCurrent(IBladeDevice retained)
    {
        lock (providerLifecycleSync) { return disposed == 0 && ReferenceEquals(retained, device); }
    }

    public bool TryGetVerifiedDevice(out IBladeDevice verifiedDevice)
    {
        verifiedDevice = null!;
        if (Volatile.Read(ref disposed) != 0)
        {
            return false;
        }

        try
        {
            BatteryValidationProbeResult result = probe();
            UpdateFirmwareCompatibility(
                MapFirmwareCompatibility(result.FirmwareCompatibility));
            BatteryValidationProbeClassification classification = result.Classification;
            if (!IsReadyClassification(classification))
            {
                bool usedRecentlyVerifiedDevice =
                    IsTransientProbeClassification(classification)
                    && TryGetRecentlyVerifiedDevice(out verifiedDevice);
                RecordVerificationAttempt(DiagnosticDeviceVerificationAttempt.FromProbe(
                    result,
                    usedRecentlyVerifiedDevice));
                if (usedRecentlyVerifiedDevice)
                {
                    return true;
                }

                Volatile.Write(ref lastReadyProbeTimestamp, 0);
                return false;
            }

            lock (providerLifecycleSync)
            {
                RecordVerificationAttempt(DiagnosticDeviceVerificationAttempt.FromProbe(
                    result,
                    usedRecentlyVerifiedDevice: false));
                if (disposed != 0)
                {
                    return false;
                }

                Volatile.Write(
                    ref lastReadyProbeTimestamp,
                    Stopwatch.GetTimestamp());
                verifiedDevice = device;
                return true;
            }
        }
        catch (Exception exception)
        {
            bool usedRecentlyVerifiedDevice = TryGetRecentlyVerifiedDevice(out verifiedDevice);
            RecordVerificationAttempt(new DiagnosticDeviceVerificationAttempt(
                DateTimeOffset.UtcNow,
                "Probe",
                "ProbeException",
                "The device verification probe threw an exception before returning a result.",
                ProbeResult: null,
                usedRecentlyVerifiedDevice,
                exception.GetType().Name,
                exception.HResult));
            return usedRecentlyVerifiedDevice;
        }
    }

    private void RecordVerificationAttempt(DiagnosticDeviceVerificationAttempt attempt)
    {
        lock (providerLifecycleSync)
        {
            DiagnosticDeviceVerification previous = verificationDiagnostics;
            bool ready = attempt.ProbeResult is { } result
                && IsReadyClassification(result.Classification);
            Volatile.Write(ref verificationDiagnostics, new DiagnosticDeviceVerification(
                attempt,
                ready ? previous.LastFailure : attempt));
        }
    }

    public bool TryGetRecentlyVerifiedReadOnlyDevice(out IBladeDevice verifiedDevice) =>
        TryGetRecentlyVerifiedDevice(out verifiedDevice)
            || TryGetVerifiedDevice(out verifiedDevice);

    private bool TryGetRecentlyVerifiedDevice(out IBladeDevice verifiedDevice)
    {
        verifiedDevice = null!;
        long timestamp = Volatile.Read(ref lastReadyProbeTimestamp);
        if (timestamp == 0
            || Stopwatch.GetElapsedTime(timestamp) > RecentReadyProbeGracePeriod)
        {
            return false;
        }

        lock (providerLifecycleSync)
        {
            if (disposed != 0
                || Volatile.Read(ref lastReadyProbeTimestamp) != timestamp)
            {
                return false;
            }

            verifiedDevice = device;
            return true;
        }
    }

    private static bool IsReadyClassification(
        BatteryValidationProbeClassification classification) =>
        classification is
            BatteryValidationProbeClassification.Ready
            or BatteryValidationProbeClassification.ReadyWithAccessFallback;

    private static bool IsTransientProbeClassification(
        BatteryValidationProbeClassification classification) =>
        classification is
            BatteryValidationProbeClassification.EnumerationFailed
            or BatteryValidationProbeClassification.CandidateOpenFailed;

    private static FirmwareCompatibilityStatus MapFirmwareCompatibility(
        BatteryValidationFirmwareCompatibility compatibility) => compatibility switch
        {
            BatteryValidationFirmwareCompatibility.Tested =>
                FirmwareCompatibilityStatus.Tested,
            BatteryValidationFirmwareCompatibility.UntestedBlocked =>
                FirmwareCompatibilityStatus.UntestedBlocked,
            BatteryValidationFirmwareCompatibility.UntestedAllowed =>
                FirmwareCompatibilityStatus.UntestedAllowed,
            BatteryValidationFirmwareCompatibility.ModelScoped =>
                FirmwareCompatibilityStatus.ModelScoped,
            _ => FirmwareCompatibilityStatus.Unknown,
        };

    private void UpdateFirmwareCompatibility(FirmwareCompatibilityStatus compatibility)
    {
        // Unknown fails closed for renderer reuse, but it must not erase a
        // previously confirmed override dependency. Otherwise a transient
        // probe failure immediately before disabling could skip renderer cleanup.
        if (compatibility is FirmwareCompatibilityStatus.Tested
            or FirmwareCompatibilityStatus.ModelScoped)
        {
            Volatile.Write(ref requiresUntestedFirmwareOverride, 0);
        }
        else if (compatibility is FirmwareCompatibilityStatus.UntestedBlocked
            or FirmwareCompatibilityStatus.UntestedAllowed)
        {
            Volatile.Write(ref requiresUntestedFirmwareOverride, 1);
        }

        Volatile.Write(ref firmwareCompatibility, (int)compatibility);
    }

    private bool IsOwnedRendererFirmwareAccessAllowed()
    {
        FirmwareCompatibilityStatus compatibility = FirmwareCompatibility;
        return compatibility is FirmwareCompatibilityStatus.Tested
            or FirmwareCompatibilityStatus.ModelScoped
            || compatibility == FirmwareCompatibilityStatus.UntestedAllowed
                && compatibilityPolicy.AllowUntestedFirmware;
    }

    public bool TryGetOwnedKeyTriggeredLightingDevice(out IBladeDevice verifiedDevice)
    {
        verifiedDevice = null!;
        if (Volatile.Read(ref disposed) != 0
            || !IsOwnedRendererFirmwareAccessAllowed()
            || !device.HasOwnedKeyTriggeredRenderer)
        {
            return false;
        }

        lock (providerLifecycleSync)
        {
            if (disposed != 0
                || !IsOwnedRendererFirmwareAccessAllowed()
                || !device.HasOwnedKeyTriggeredRenderer)
            {
                return false;
            }

            // The renderer already owns an exact-device session admitted by the
            // normal verified lighting path. A pulse opens no handle and submits
            // no command, so re-enumerating HID for every key only adds latency.
            verifiedDevice = device;
            return true;
        }
    }

    public bool TryGetOwnedAmbientLightingDevice(out IBladeDevice verifiedDevice)
    {
        verifiedDevice = null!;
        if (Volatile.Read(ref disposed) != 0
            || !IsOwnedRendererFirmwareAccessAllowed()
            || !device.HasOwnedAmbientRenderer)
        {
            return false;
        }

        lock (providerLifecycleSync)
        {
            if (disposed != 0
                || !IsOwnedRendererFirmwareAccessAllowed()
                || !device.HasOwnedAmbientRenderer)
            {
                return false;
            }

            // Ambient Awareness already owns an exact-device lighting port.
            // Reusing it avoids a full HID discovery pass for every video frame.
            verifiedDevice = device;
            return true;
        }
    }

    public Task<LightingRendererInvalidationResult> InvalidateLightingRendererAsync(
        CancellationToken cancellationToken) =>
        Volatile.Read(ref disposed) != 0
            ? Task.FromResult(new LightingRendererInvalidationResult(
                LightingRendererOwnershipState.None,
                DriverModeRestoreOutcome.NotOwned))
            : device.InvalidateLightingRendererAsync(cancellationToken);

    public Task<LightingRendererInvalidationResult> InvalidateLightingRendererForLowPowerAsync(
        CancellationToken cancellationToken) =>
        device.InvalidateLightingRendererAsync(cancellationToken, lowPower: true);

    public Task<LightingRendererInvalidationResult> InvalidateLightingRendererForLowPowerAsync(
        Func<bool> stillRetiring,
        CancellationToken cancellationToken) =>
        device.InvalidateLightingRendererAsync(cancellationToken, lowPower: true, stillRetiring);

    public Task<LightingLowPowerOffResult?> TurnOffRetainedLightingForLowPowerAsync(
        Func<bool> stillSuspending,
        CancellationToken cancellationToken) =>
        device.TurnOffRetainedLightingForLowPowerAsync(
            () => Volatile.Read(ref disposed) == 0 && stillSuspending()
                && FreshLightingCleanupAdmission(),
            stillSuspending,
            cancellationToken);

    public Task<bool?> ReleaseRetainedDriverModeForLowPowerAsync(
        Func<bool> stillSuspending,
        CancellationToken cancellationToken) =>
        device.ReleaseRetainedDriverModeForLowPowerAsync(
            () => Volatile.Read(ref disposed) == 0 && stillSuspending()
                && FreshLightingCleanupAdmission(),
            stillSuspending,
            cancellationToken);

    private bool FreshLightingCleanupAdmission()
    {
        try
        {
            BatteryValidationProbeResult result = probe();
            UpdateFirmwareCompatibility(MapFirmwareCompatibility(result.FirmwareCompatibility));
            // Presentation grace does not authorize a new lifecycle write.
            return IsReadyClassification(result.Classification)
                && IsOwnedRendererFirmwareAccessAllowed();
        }
        catch
        {
            return false;
        }
    }

    public Task<LightingRendererOwnershipState> RelinquishLightingRendererAsync(
        CancellationToken cancellationToken) =>
        Volatile.Read(ref disposed) != 0
            ? Task.FromResult(LightingRendererOwnershipState.None)
            : device.RelinquishLightingRendererAsync(cancellationToken);

    Task<bool> IGpuClockOffsetConfirmationInvalidator.InvalidateGpuClockOffsetConfirmationAsync(
        CancellationToken cancellationToken) =>
        device.InvalidateGpuClockOffsetConfirmationAsync(cancellationToken);

    internal void RequireTransportDelegationClear() => device.RequireTransportDelegationClear();

    internal Task RetireMailboxOwnersAsync()
    {
        Dispose();
        return device.WaitForOwnerRetirementAsync();
    }

    public void Dispose()
    {
        lock (providerLifecycleSync)
        {
            if (disposed != 0)
            {
                return;
            }

            Volatile.Write(ref disposed, 1);
            device.Dispose();
        }
    }

    private sealed class SerializedBladeDevice :
        IBladeDevice,
        IDeviceStateReadDiagnostics,
        IGpuClockOffsetManagementDevice,
        ISingleAttemptThermalDevice,
        IOwnedBatterySaverFanStopReleaseDevice,
        IPadlessHyperBoostLifecycleValidationDevice,
        IThermalExternalDriftValidationDevice,
        IDisposable
    {
        private int batterySaverFanStopReadbackRequested;
        private Func<bool>? batterySaverFanStopWriteAdmission;

        internal void SetBatterySaverFanStopContext(bool requested, Func<bool>? admission)
        {
            Volatile.Write(ref batterySaverFanStopWriteAdmission, admission);
            Volatile.Write(ref batterySaverFanStopReadbackRequested, requested ? 1 : 0);
        }

        private Task<ProductionPerformanceFanState> ReadThermalStateAsync(
            IProductionBatteryPort port, CancellationToken cancellationToken) =>
            Volatile.Read(ref batterySaverFanStopReadbackRequested) != 0
                && port.Capabilities.SupportsBatterySaverFanStop
                ? port.QueryBatterySaverFanStopStateAsync(cancellationToken)
                : port.QueryPerformanceFanStateAsync(cancellationToken);

        private const int MaximumStateReadAttempts = 3;
        // A failed thermal pre-write exchange can leave the EC busy through the
        // full protocol timeout. Wait that window plus a bounded settling margin
        // before the only fresh-session retry.
        private static readonly TimeSpan PreWriteRetryDelay =
            TimeSpan.FromSeconds(5);

        private readonly IProductionBatteryPortFactory batteryFactory;
        private readonly IFanRpmQueryRunFactory fanRpmFactory;
        private readonly ProductionLightingSession lightingSession;
        private readonly IGpuClockOffsetController gpuClockOffsets;
        private readonly IGpuActivitySource gpuActivitySource;
        private readonly ILogger<WindowsVerifiedBladeDeviceProvider>? logger;
        private readonly TimeSpan shutdownBudget;
        private readonly Action? onClosing;
        private readonly Func<TimeSpan, CancellationToken, Task> preWriteRetryDelay;
        private readonly object lifecycleSync = new();
        private readonly object gpuClockOffsetManagementSync = new();
        private readonly SemaphoreSlim hardwareOperationGate = new(1, 1);
        private bool fanStopDelegated;
        private Task? deferredDisposal;
        internal async Task WaitForOwnerRetirementAsync()
        {
            Task? deferred;
            lock (lifecycleSync) { deferred = deferredDisposal; }
            if (deferred is not null) { await deferred.ConfigureAwait(false); }
            await lightingSession.OwnerRetirement.ConfigureAwait(false);
        }
        private bool closing;
        private bool disposed;
        // Querying NVML can wake an otherwise idle discrete GPU. Management
        // intent survives lifecycle invalidation, but a confirmation does not.
        // Refresh an invalidated confirmation only while Windows already
        // reports NVIDIA GPU activity.
        private GpuClockOffsetManagementState gpuClockOffsetManagementState;
        private GpuClockOffsetCapabilities? confirmedManagedGpuClockOffsets;
        // An uncertain NVML submission records what it tried and the state it
        // replaced, so the resolving driver read can restore exact reset evidence.
        // The first resolving query ignores the activity gate; a failed one is
        // retried only while Windows reports NVIDIA GPU activity.
        private bool uncertainGpuClockOffsetReset;
        private GpuClockOffsetManagementState uncertainGpuClockOffsetPriorState;
        private bool uncertainGpuClockOffsetUngatedQueryAttempted;
        internal bool HasOwnedKeyTriggeredRenderer
        {
            get
            {
                lock (lifecycleSync)
                {
                    if (closing || disposed)
                    {
                        return false;
                    }
                }

                return lightingSession.HasOwnedKeyTriggeredRenderer;
            }
        }

        internal bool HasOwnedAmbientRenderer
        {
            get
            {
                lock (lifecycleSync)
                {
                    if (closing || disposed)
                    {
                        return false;
                    }
                }

                return lightingSession.HasOwnedAmbientRenderer;
            }
        }

        public GpuClockOffsetManagementState GpuClockOffsetManagementState
        {
            get
            {
                lock (gpuClockOffsetManagementSync)
                {
                    return gpuClockOffsetManagementState;
                }
            }
        }

        internal SerializedBladeDevice(
            IProductionBatteryPortFactory batteryFactory,
            IFanRpmQueryRunFactory fanRpmFactory,
            IProductionLightingPortFactory lightingFactory,
            IGpuClockOffsetController gpuClockOffsets,
            IGpuActivitySource gpuActivitySource,
            ILogger<WindowsVerifiedBladeDeviceProvider>? logger,
            TimeSpan shutdownBudget,
            Action? onClosing,
            Func<TimeSpan, CancellationToken, Task> preWriteRetryDelay,
            LowPowerGate? lowPowerGate)
        {
            this.batteryFactory = batteryFactory;
            this.fanRpmFactory = fanRpmFactory;
            this.gpuClockOffsets = gpuClockOffsets;
            this.gpuActivitySource = gpuActivitySource;
            this.logger = logger;
            this.shutdownBudget = shutdownBudget;
            this.onClosing = onClosing;
            this.preWriteRetryDelay = preWriteRetryDelay;
            lightingSession = new ProductionLightingSession(
                lightingFactory,
                logger,
                lowPowerGate,
                EnterHardwareOperationAsync,
                () => hardwareOperationGate.Release());
        }

        internal async Task<ConfirmedDeviceState> ResumeExperimentalWritesAsync(
            Func<ConfirmedDeviceState, bool> acceptObservedState,
            Func<bool> stillAuthorized,
            CancellationToken cancellationToken)
        {
            ArgumentNullException.ThrowIfNull(acceptObservedState);
            ArgumentNullException.ThrowIfNull(stillAuthorized);
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                if (batteryFactory is not ExperimentalBladeFactory factory)
                {
                    throw new CapabilityUnavailableException("This provider has no experimental controls.");
                }
                // Experimental lighting owns no Driver-mode writes. Drop any retained
                // failed session before fresh recovery admission and later manual work.
                if (lightingSession.RetainedPort is { } retained)
                {
                    if (retained is not ExperimentalBladePort experimentalPort)
                    {
                        throw new CapabilityUnavailableException("Experimental recovery cannot retire an unrelated lighting port.");
                    }
                    await experimentalPort.DisposeAsync().ConfigureAwait(false);
                    if (!experimentalPort.IsRecoverySessionDrained)
                    {
                        throw new IOException("Experimental session cleanup has not confirmed native operation drain.");
                    }
                    await lightingSession.DisposeLightingPortWithinDeadlineAsync().ConfigureAwait(false);
                }
                // HID recovery reads no GPU offsets. Take the same read-only managed
                // offset observation as an ordinary state read, under this hardware
                // operation and before the synchronous acceptance callback, so the
                // runtime judges a pending GPU half from real knowledge (or retires
                // it when there is none) instead of an always-missing field.
                GpuClockOffsetCapabilities? gpuClockOffsets =
                    await ReadManagedGpuClockOffsetsAsync(cancellationToken).ConfigureAwait(false);
                ConfirmedDeviceState recovered = await factory.ResumeWritesAsync(
                    observed => acceptObservedState(observed with { GpuClockOffsets = gpuClockOffsets }),
                    () =>
                    {
                        ThrowIfClosingOrDisposed();
                        return stillAuthorized();
                    },
                    cancellationToken).ConfigureAwait(false);
                return recovered with { GpuClockOffsets = gpuClockOffsets };
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<DeviceCapabilities> ReadCapabilitiesAsync(
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                DeviceCapabilities batteryCapabilities =
                    await ReadBatteryCapabilitiesCoreAsync(cancellationToken)
                        .ConfigureAwait(false);

                IProductionLightingPort? lighting =
                    await lightingSession.GetLightingPortCoreAsync(
                        ProductionLightingSession.LightingPortOperation.CapabilityObservation,
                        cancellationToken).ConfigureAwait(false);
                return lighting is null
                    ? batteryCapabilities
                    : batteryCapabilities with
                    {
                        LightingEffects = lighting.Capabilities.LightingEffects,
                        ObservedLightingEffects =
                            lighting.Capabilities.ObservedLightingEffects,
                        ObservedLightingZones =
                            lighting.Capabilities.ObservedLightingZones,
                        SpecialKeyBindingsAccess =
                            lighting.Capabilities.SpecialKeyBindingsAccess,
                        WritableSpecialKeySlots =
                            lighting.Capabilities.WritableSpecialKeySlots,
                        LampArrayLightingAccess =
                            lighting.Capabilities.LampArrayLightingAccess,
                        LogoLightingModes = lighting.Capabilities.LogoLightingModes,
                        SupportsIndependentLightingControls = lighting.Capabilities.SupportsIndependentLightingControls,
                        SupportsVaporChamberLighting = lighting.Capabilities.SupportsVaporChamberLighting,
                        SupportsTouchpadStatusIndicator = lighting.Capabilities.SupportsTouchpadStatusIndicator,
                        SupportsKeyboardBrightness =
                            lighting.Capabilities.SupportsKeyboardBrightness,
                        SupportsBreathingColorSelection = lighting.Capabilities.SupportsBreathingColorSelection,
                        SupportedBreathingColorModes =
                            lighting.Capabilities.SupportedBreathingColorModes,
                        SupportsUniformLightingFrames =
                            lighting.Capabilities.SupportsUniformLightingFrames,
                        SupportsWaveDirectionSelection = lighting.Capabilities.SupportsWaveDirectionSelection,
                        SupportsPlaybackMuteIndicator =
                            lighting.Capabilities.SupportsPlaybackMuteIndicator,
                        KeyboardLightingLayoutId =
                            lighting.Capabilities.KeyboardLightingLayoutId,
                        Blade18KeyboardLayoutId = lighting.Capabilities.Blade18KeyboardLayoutId,
                        Blade14KeyboardEdition = lighting.Capabilities.Blade14KeyboardEdition,
                        SupportedLightingRefreshRates =
                            lighting.Capabilities.SupportedLightingRefreshRates,
                    };
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        private async Task<DeviceCapabilities> ReadBatteryCapabilitiesCoreAsync(
            CancellationToken cancellationToken)
        {
            HidSessionResult<IProductionBatteryPort> opened;
            try
            {
                opened = await batteryFactory.OpenAsync(cancellationToken)
                    .ConfigureAwait(false);
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw new OperationCanceledException(cancellationToken);
            }
            catch
            {
                return DeviceCapabilities.Unavailable();
            }

            if (opened.Value is not { } port)
            {
                if (opened.Failure is (
                        HidSessionFailureKind.Canceled
                        or HidSessionFailureKind.QueuedCanceled)
                    && cancellationToken.IsCancellationRequested)
                {
                    throw new OperationCanceledException(cancellationToken);
                }

                return DeviceCapabilities.Unavailable();
            }

            await using (port.ConfigureAwait(false))
            {
                return opened.Failure is null
                    ? WithInstalledGpuClockOffsetSupport(port.Capabilities with
                    {
                        HasFanStopTrialEvidence = batteryFactory.Capabilities.HasFanStopTrialEvidence,
                        HasFanStopSourceEvidence = batteryFactory.Capabilities.HasFanStopSourceEvidence,
                    })
                    : DeviceCapabilities.Unavailable();
            }
        }

        // The model policy admits GPU tuning for the whole product, but the
        // installed GPU's driver decides whether offsets exist (issue #1069).
        // Publishing ReadWrite on a GPU that refuses them made every performance
        // write that carried a saved GPU tuning, including a HyperBoost restore,
        // fail on its NVML half. A refusing GPU keeps the model's tuning visible
        // as ObservedOnly, which the shared filters already treat as an optional
        // part to skip. Unknown support keeps the policy; writes still read the
        // driver's ranges first.
        private DeviceCapabilities WithInstalledGpuClockOffsetSupport(
            DeviceCapabilities capabilities)
        {
            if (capabilities.GpuOverclock is not
                { Access: DeviceFeatureAccess.ReadWrite } policy)
            {
                return capabilities;
            }

            bool? supported;
            lock (gpuClockOffsetManagementSync)
            {
                supported = gpuClockOffsets.ReadInstalledGpuClockOffsetSupport();
            }

            return supported == false
                ? capabilities with
                {
                    GpuOverclock = policy with
                    {
                        Access = DeviceFeatureAccess.ObservedOnly,
                    },
                }
                : capabilities;
        }

        public async Task<ConfirmedDeviceState> ReadStateAsync(
            CancellationToken cancellationToken)
        {
            PowerTransitionDeviceStateReadResult result =
                await ReadStateCoreAsync(
                    confirmTransientLightingOff: false,
                    cancellationToken).ConfigureAwait(false);
            return result.State;
        }

        public Task<PowerTransitionDeviceStateReadResult>
            ReadStateForPowerTransitionAsync(CancellationToken cancellationToken) =>
            ReadStateCoreAsync(
                confirmTransientLightingOff: true,
                cancellationToken);

        public async Task<ConfirmedDeviceState> ReadPerformanceFanStateAsync(
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                bool observedTimeout = false;
                for (int attempt = 0; ; attempt++)
                {
                    try
                    {
                        return await ReadPerformanceFanStateOnceAsync(cancellationToken)
                            .ConfigureAwait(false);
                    }
                    catch (RazerProtocolException exception) when (
                        attempt < MaximumStateReadAttempts - 1 &&
                        exception.PartialState is null &&
                        exception.ValidationFailure is
                            HidProtocolValidationFailure.TransactionMismatch or
                            HidProtocolValidationFailure.CommandClassMismatch or
                            HidProtocolValidationFailure.CommandIdMismatch)
                    {
                        cancellationToken.ThrowIfCancellationRequested();
                        await Task.Delay(
                            TimeSpan.FromMilliseconds(25 * (attempt + 1)),
                            cancellationToken).ConfigureAwait(false);
                    }
                    catch (Exception exception) when (
                        exception is IOException or TimeoutException
                        && DeviceStateReadIsolation.PartialRead(exception) is null)
                    {
                        observedTimeout |= exception is TimeoutException;
                        if (attempt >= MaximumStateReadAttempts - 1)
                        {
                            if (observedTimeout && exception is IOException)
                            {
                                throw new TimeoutException(
                                    "Performance and fan state query timed out.");
                            }

                            throw;
                        }

                        cancellationToken.ThrowIfCancellationRequested();
                        await Task.Delay(
                            TimeSpan.FromMilliseconds(25 * (attempt + 1)),
                            cancellationToken).ConfigureAwait(false);
                    }
                }
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw new OperationCanceledException(cancellationToken);
            }
            catch (TimeoutException)
            {
                throw new TimeoutException("Performance and fan state query timed out.");
            }
            catch (RazerProtocolException exception)
            {
                throw new RazerProtocolException(
                    DescribeStateQueryFailure(exception, "Performance and fan state query"),
                    exception.ValidationFailure)
                {
                    StateQuery = exception.StateQuery,
                    RejectedPayloadHex = exception.RejectedPayloadHex,
                };
            }
            catch (NativeDeviceReadException exception) when (exception.Diagnostic is not null || exception.StateQuery is not null)
            {
                throw new IOException(NativeFailureDescription.Describe(exception), exception);
            }
            catch (ObjectDisposedException)
            {
                throw;
            }
            catch (FailClosedDeviceException exception)
            {
                throw new IOException(exception.Message);
            }
            catch
            {
                throw new IOException("Performance and fan state query failed.");
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public IReadOnlyList<string> StateReadRejections =>
            lightingSession.StateReadRejections;

        private async Task<PowerTransitionDeviceStateReadResult> ReadStateCoreAsync(
            bool confirmTransientLightingOff,
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                ProductionLightingSession.TransitionLightingReadResult? transitionLightingRead =
                    confirmTransientLightingOff
                        ? await lightingSession.ReadPowerTransitionLightingStateCoreAsync(cancellationToken)
                            .ConfigureAwait(false)
                        : null;
                bool observedTimeout = false;
                for (int attempt = 0; ; attempt++)
                {
                    try
                    {
                        return await ReadBatteryStateOnceAsync(
                            transitionLightingRead,
                            cancellationToken)
                            .ConfigureAwait(false);
                    }
                    catch (RazerProtocolException exception) when (
                        attempt < MaximumStateReadAttempts - 1 &&
                        exception.PartialState is null &&
                        exception.ValidationFailure is
                            HidProtocolValidationFailure.TransactionMismatch or
                            HidProtocolValidationFailure.CommandClassMismatch or
                            HidProtocolValidationFailure.CommandIdMismatch)
                    {
                        cancellationToken.ThrowIfCancellationRequested();
                        await Task.Delay(
                            TimeSpan.FromMilliseconds(25 * (attempt + 1)),
                            cancellationToken).ConfigureAwait(false);
                    }
                    catch (Exception exception) when (
                        exception is IOException or TimeoutException
                        && DeviceStateReadIsolation.PartialRead(exception) is null)
                    {
                        observedTimeout |= exception is TimeoutException;
                        if (attempt >= MaximumStateReadAttempts - 1)
                        {
                            if (observedTimeout && exception is IOException)
                            {
                                throw new TimeoutException(
                                    "Battery state query timed out.");
                            }

                            throw;
                        }

                        cancellationToken.ThrowIfCancellationRequested();
                        await Task.Delay(
                            TimeSpan.FromMilliseconds(25 * (attempt + 1)),
                            cancellationToken).ConfigureAwait(false);
                    }
                }
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw new OperationCanceledException(cancellationToken);
            }
            catch (PartialDeviceStateReadException)
            {
                throw;
            }
            catch (TimeoutException)
            {
                throw new TimeoutException("Battery state query timed out.");
            }
            catch (RazerProtocolException exception)
            {
                throw new RazerProtocolException(
                    DescribeStateQueryFailure(exception, "Device state query"),
                    exception.ValidationFailure)
                {
                    StateQuery = exception.StateQuery,
                    RejectedPayloadHex = exception.RejectedPayloadHex,
                    PartialState = exception.PartialState,
                    Diagnostic = exception.Diagnostic,
                    NativeRetirement = exception.NativeRetirement,
                };
            }
            catch (NativeDeviceReadException exception) when (exception.Diagnostic is not null || exception.StateQuery is not null)
            {
                throw new IOException(NativeFailureDescription.Describe(exception), exception);
            }
            catch (ObjectDisposedException)
            {
                throw;
            }
            catch (FailClosedDeviceException exception)
            {
                throw new IOException(exception.Message);
            }
            catch
            {
                throw new IOException("Battery state query failed.");
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<ConfirmedDeviceState> ReadIndependentLightingStateAsync(
            IndependentLightingSettings fields, CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                IndependentLightingSettings? observed = await lightingSession
                    .ReadIndependentLightingStateCoreAsync(cancellationToken, fields).ConfigureAwait(false);
                return new ConfirmedDeviceState(null, null, null, null)
                {
                    IndependentLighting = observed,
                    LogoLighting = observed?.LogoMode,
                };
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<ConfirmedDeviceState> ReadLightingStateAsync(
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                LightingSettings? lighting =
                    await lightingSession.ReadLightingStateCoreAsync(cancellationToken).ConfigureAwait(false);
                LogoLightingMode? logo =
                    await lightingSession.ReadLogoLightingStateCoreAsync(cancellationToken)
                        .ConfigureAwait(false);
                return new ConfirmedDeviceState(
                    Performance: null,
                    Fans: null,
                    Battery: null,
                    Lighting: lighting)
                {
                    LogoLighting = logo,
                    IndependentLighting = await lightingSession.ReadIndependentLightingStateCoreAsync(cancellationToken)
                        .ConfigureAwait(false),
                };
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        private static readonly IReadOnlySet<DeviceSubsystem> BatteryStateSubsystems =
            new HashSet<DeviceSubsystem> { DeviceSubsystem.Battery };

        // Local dimming is not a confirmed subsystem; its failure is not reported
        // as partial state.
        private static readonly IReadOnlySet<DeviceSubsystem> LocalDimmingStateSubsystems =
            new HashSet<DeviceSubsystem>();

        // One closed thermal query reports the firmware preset, fan mode and
        // HyperBoost activity, so its rejection leaves all three unknown.
        private static readonly IReadOnlySet<DeviceSubsystem> ThermalStateSubsystems =
            new HashSet<DeviceSubsystem>
            {
                DeviceSubsystem.Performance,
                DeviceSubsystem.Fans,
            };

        private async Task<PowerTransitionDeviceStateReadResult>
            ReadBatteryStateOnceAsync(
            ProductionLightingSession.TransitionLightingReadResult? transitionLightingRead,
            CancellationToken cancellationToken)
        {
            var failures = new List<DeviceStateReadFailure>();
            var lease = new StatePortLease(this, cancellationToken);
            await using (lease.ConfigureAwait(false))
            {
                IProductionBatteryPort initialPort = await lease.GetAsync().ConfigureAwait(false);
                (bool protectionRead, ConfirmedBatteryState protection) = initialPort.SupportsProtectionQuery
                    ? await ReadIsolatedStateQueryAsync(
                        lease,
                        DeviceStateQuery.BatteryProtection,
                        BatteryStateSubsystems,
                        port => port.QueryProtectionAsync(cancellationToken),
                        failures).ConfigureAwait(false)
                    : (false, null!);
                ConfirmedBatteryState? battery = null;
                if (protectionRead)
                {
                    // Without the protection baseline the battery subsystem is
                    // already unknown, so the dependent override is not queried.
                    IProductionBatteryPort port = await lease.GetAsync().ConfigureAwait(false);
                    // The protection register does not report the override. Keep
                    // that field unknown unless its own admitted query succeeds.
                    bool? temporary = null;
                    if (port.SupportsTemporaryFullChargeQuery)
                    {
                        // A backend whose limiter never depended on the override
                        // keeps confirmed limiter fields and an unknown flag; the
                        // failed query still retires the port before reuse.
                        bool independent = port.Capabilities.ChargePolicyIndependentOfTemporaryFullCharge;
                        (_, temporary) = await ReadIsolatedStateQueryAsync(
                            lease,
                            DeviceStateQuery.TemporaryFullCharge,
                            BatteryStateSubsystems,
                            current => current.QueryTemporaryFullChargeAsync(cancellationToken),
                            independent ? [] : failures).ConfigureAwait(false);
                        // Synapse clears the override whenever it turns protection
                        // off, so this pair has no confirmed representation. Keep
                        // it out of every other subsystem: the flag becomes unknown,
                        // and where the limiter depends on it the battery read is an
                        // isolated failure with its own diagnostic.
                        if (!protection.ProtectionEnabled && temporary == true)
                        {
                            temporary = null;
                            if (!independent)
                            {
                                failures.Add(new DeviceStateReadFailure(
                                    DeviceStateQuery.TemporaryFullCharge,
                                    BatteryStateSubsystems,
                                    "Temporary full charge query (07/8F) reported the override while battery protection is off."));
                            }
                        }
                    }

                    // Otherwise the temporary override changes how the protection
                    // fields must be interpreted, so a rejected override leaves the
                    // whole battery state unknown rather than half confirmed.
                    battery = failures.Count == 0
                        ? new(
                            protection.ProtectionEnabled,
                            protection.ChargeLimitPercent,
                            temporary)
                        : null;
                }

                (bool performanceFanRead, ProductionPerformanceFanState performanceFanState) =
                    await ReadIsolatedStateQueryAsync(
                        lease,
                        DeviceStateQuery.PerformanceAndFans,
                        ThermalStateSubsystems,
                        port => ReadThermalStateAsync(port, cancellationToken),
                        failures).ConfigureAwait(false);
                ProductionPerformanceFanState? performanceFan =
                    performanceFanRead ? performanceFanState : null;
                GpuClockOffsetCapabilities? gpuOffsets =
                    await ReadManagedGpuClockOffsetsAsync(cancellationToken)
                        .ConfigureAwait(false);
                ProductionLightingSession.TransitionLightingReadResult lightingRead =
                    transitionLightingRead
                        ?? new(
                            await lightingSession.ReadLightingStateCoreAsync(cancellationToken)
                                .ConfigureAwait(false),
                            OffConfirmationUnavailable: false);
                LogoLightingMode? logo =
                    await lightingSession.ReadLogoLightingStateCoreAsync(cancellationToken)
                        .ConfigureAwait(false);
                // Only a model whose open admitted a readable mini-LED panel is
                // queried. The bit is optional display metadata: a failed read
                // retires the session and leaves only this field unknown, never
                // the confirmed thermal, battery or lighting state. The port
                // remembers the failure, including one from the temporary full
                // charge query above, and skips this one until 07/8F reads again.
                bool? localDimming = null;
                if (batteryFactory.Capabilities.LocalDimming is { Access: DeviceFeatureAccess.ReadOnly })
                {
                    IProductionBatteryPort dimmingPort = await lease.GetAsync().ConfigureAwait(false);
                    if (dimmingPort.SupportsLocalDimmingQuery)
                    {
                        (_, localDimming) = await ReadIsolatedStateQueryAsync(
                            lease,
                            DeviceStateQuery.LocalDimming,
                            LocalDimmingStateSubsystems,
                            current => current.QueryLocalDimmingAsync(cancellationToken),
                            []).ConfigureAwait(false);
                    }
                }
                var state = new ConfirmedDeviceState(
                    performanceFan?.Performance,
                    performanceFan?.Fans,
                    battery,
                    lightingRead.State)
                {
                    // Null marks HyperBoost activity unknown, never off.
                    HyperBoostActive = performanceFan?.HyperBoostActive,
                    CustomPerformance = performanceFan?.CustomPerformance,
                    UnofferedCustomPerformance = performanceFan?.UnofferedCustomPerformance,
                    GpuClockOffsets = gpuOffsets,
                    LogoLighting = logo,
                    LocalDimmingActive = localDimming,
                    IndependentLighting = await lightingSession.ReadIndependentLightingStateCoreAsync(cancellationToken)
                        .ConfigureAwait(false),
                };
                if (failures.Count == 0)
                {
                    return new(state, lightingRead.OffConfirmationUnavailable);
                }

                var partial = new PartialDeviceStateRead(
                    state,
                    lightingRead.OffConfirmationUnavailable,
                    failures.ToArray());
                throw partial.CreateException();
            }
        }

        // A typed getter failure leaves only its dependent fields unknown.
        // Admission, cancellation and unsafe native retirement still fail closed.
        private static async Task<(bool Read, T Value)> ReadIsolatedStateQueryAsync<T>(
            StatePortLease lease,
            DeviceStateQuery query,
            IReadOnlySet<DeviceSubsystem> subsystems,
            Func<IProductionBatteryPort, Task<T>> readAsync,
            List<DeviceStateReadFailure> failures)
        {
            IProductionBatteryPort port = await lease.GetAsync().ConfigureAwait(false);
            try
            {
                return (true, await ReadStateQueryAsync(query, () => readAsync(port))
                    .ConfigureAwait(false));
            }
            catch (Exception exception) when (DeviceStateReadIsolation.CanIsolate(exception))
            {
                // Disposing the managed session alone does not prove a timed-out
                // native call retired. Do not reopen or publish partial state
                // while native ownership is pending, canceled or faulted.
                await lease.RetireFailedQueryAsync(
                    DeviceStateReadIsolation.NativeRetirement(exception)).ConfigureAwait(false);
                failures.Add(DeviceStateReadIsolation.DescribeFailure(exception, query, subsystems));
                return (false, default!);
            }
        }

        private async Task<IProductionBatteryPort> OpenStatePortAsync(
            CancellationToken cancellationToken)
        {
            HidSessionResult<IProductionBatteryPort> opened =
                await batteryFactory.OpenAsync(cancellationToken).ConfigureAwait(false);
            if (opened.Value is not { } port)
            {
                ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                throw new IOException("Battery state query did not provide a verified session.");
            }

            if (opened.Failure is not null)
            {
                await using (port.ConfigureAwait(false))
                {
                    ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                }
            }

            return port;
        }

        private sealed class StatePortLease(
            SerializedBladeDevice owner,
            CancellationToken cancellationToken) : IAsyncDisposable
        {
            private IProductionBatteryPort? current;

            internal async Task<IProductionBatteryPort> GetAsync() =>
                current ??= await owner.OpenStatePortAsync(cancellationToken)
                    .ConfigureAwait(false);

            internal async Task RetireAsync()
            {
                IProductionBatteryPort? retired = current;
                current = null;
                if (retired is not null)
                {
                    await retired.DisposeAsync().ConfigureAwait(false);
                }
            }

            internal async Task RetireFailedQueryAsync(Task? nativeRetirement)
            {
                try
                {
                    await RetireAsync().ConfigureAwait(false);
                }
                catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
                {
                    throw;
                }
                catch
                {
                    throw new FailClosedDeviceException("The failed query session could not be safely disposed.");
                }

                if (nativeRetirement is not null && !nativeRetirement.IsCompletedSuccessfully)
                {
                    // Observe a fault without exposing native exception details.
                    _ = nativeRetirement.Exception;
                    throw new FailClosedDeviceException("The failed query's native operation has not safely retired.");
                }

                cancellationToken.ThrowIfCancellationRequested();
            }

            public async ValueTask DisposeAsync() =>
                await RetireAsync().ConfigureAwait(false);
        }

        private static async Task<T> ReadStateQueryAsync<T>(
            DeviceStateQuery query,
            Func<Task<T>> readAsync)
        {
            try
            {
                return await readAsync().ConfigureAwait(false);
            }
            catch (NativeDeviceReadException exception) when (exception.StateQuery is null)
            {
                throw new NativeDeviceReadException(exception.Failure, exception.Diagnostic, query, exception.NativeRetirement);
            }
            catch (NativeDeviceReadTimeoutException exception) when (exception.StateQuery is null)
            {
                throw new NativeDeviceReadTimeoutException(exception.Diagnostic, query, exception.NativeRetirement);
            }
            catch (RazerProtocolException exception)
            {
                throw new RazerProtocolException(
                    "Device state query failed protocol validation.",
                    exception.ValidationFailure)
                {
                    StateQuery = exception.StateQuery ?? query,
                    RejectedPayloadHex = exception.RejectedPayloadHex,
                    Diagnostic = exception.Diagnostic,
                    NativeRetirement = exception.NativeRetirement,
                };
            }
        }

        private static string DescribeStateQueryFailure(
            RazerProtocolException exception,
            string fallback) =>
            exception.PartialState?.Message
                ?? DeviceStateContentRejection.Describe(exception, fallback);

        private async Task<ConfirmedDeviceState> ReadPerformanceFanStateOnceAsync(
            CancellationToken cancellationToken)
        {
            HidSessionResult<IProductionBatteryPort> opened =
                await batteryFactory.OpenAsync(cancellationToken).ConfigureAwait(false);
            if (opened.Value is not { } port)
            {
                ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                throw new IOException(
                    "Performance and fan state query did not provide a verified session.");
            }

            await using (port.ConfigureAwait(false))
            {
                if (opened.Failure is not null)
                {
                    ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                }

                ProductionPerformanceFanState performanceFan =
                    await ReadThermalStateAsync(port, cancellationToken)
                        .ConfigureAwait(false);
                GpuClockOffsetCapabilities? managedGpuClockOffsets =
                    await ReadManagedGpuClockOffsetsAsync(cancellationToken)
                        .ConfigureAwait(false);
                return new ConfirmedDeviceState(
                    performanceFan.Performance,
                    performanceFan.Fans,
                    Battery: null,
                    Lighting: null)
                {
                    HyperBoostActive = performanceFan.HyperBoostActive,
                    CustomPerformance = performanceFan.CustomPerformance,
                    UnofferedCustomPerformance = performanceFan.UnofferedCustomPerformance,
                    GpuClockOffsets = managedGpuClockOffsets,
                };
            }
        }

        public async Task<FanRpmReadings?> ReadFanRpmAsync(
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                HidSessionResult<IFanRpmQueryPort> opened;
                try
                {
                    opened = await fanRpmFactory.OpenAsync(cancellationToken)
                        .ConfigureAwait(false);
                }
                catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
                {
                    throw new OperationCanceledException(cancellationToken);
                }
                catch
                {
                    return null;
                }

                if (opened.Value is not { } port)
                {
                    if (opened.Failure is (
                            HidSessionFailureKind.Canceled
                            or HidSessionFailureKind.QueuedCanceled)
                        && cancellationToken.IsCancellationRequested)
                    {
                        throw new OperationCanceledException(cancellationToken);
                    }

                    return null;
                }

                await using (port.ConfigureAwait(false))
                {
                    if (opened.Failure is not null)
                    {
                        return null;
                    }

                    HidSessionResult<FanRpmReadings> query;
                    try
                    {
                        query = await port.QueryAsync(cancellationToken).ConfigureAwait(false);
                    }
                    catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
                    {
                        throw new OperationCanceledException(cancellationToken);
                    }
                    catch
                    {
                        return null;
                    }

                    cancellationToken.ThrowIfCancellationRequested();
                    return query.Failure is null ? query.Value : null;
                }
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw new OperationCanceledException(cancellationToken);
            }
            catch (ObjectDisposedException)
            {
                throw;
            }
            catch
            {
                return null;
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<AdapterPowerState> ReadAdapterPowerStateAsync(
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                HidSessionResult<IProductionBatteryPort> opened =
                    await batteryFactory.OpenAsync(cancellationToken).ConfigureAwait(false);
                if (opened.Value is not { } port)
                {
                    ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    return AdapterPowerState.Unknown;
                }

                await using (port.ConfigureAwait(false))
                {
                    if (opened.Failure is not null)
                    {
                        ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    }

                    return await port.QueryAdapterPowerStateAsync(cancellationToken)
                        .ConfigureAwait(false);
                }
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw new OperationCanceledException(cancellationToken);
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<string?> ReadMcuVersionAsync(
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                // These queries have no implementation in the experimental port.
                // Returning unavailable avoids opening and probing HID for a known no-op.
                if (batteryFactory is ExperimentalBladeFactory)
                {
                    return null;
                }

                HidSessionResult<IProductionBatteryPort> opened =
                    await batteryFactory.OpenAsync(cancellationToken).ConfigureAwait(false);
                if (opened.Value is not { } port)
                {
                    ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    return null;
                }

                await using (port.ConfigureAwait(false))
                {
                    if (opened.Failure is not null)
                    {
                        ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    }

                    return port.SupportsMcuVersionQuery
                        ? await port.QueryMcuVersionAsync(cancellationToken)
                            .ConfigureAwait(false)
                        : null;
                }
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw new OperationCanceledException(cancellationToken);
            }
            catch (ObjectDisposedException)
            {
                throw;
            }
            catch
            {
                return null;
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<Rz090581CapabilityDiagnostics?>
            ReadRz090581CapabilityDiagnosticsAsync(
                CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                if (batteryFactory is ExperimentalBladeFactory)
                {
                    return null;
                }
                HidSessionResult<IProductionBatteryPort> opened =
                    await batteryFactory.OpenAsync(cancellationToken).ConfigureAwait(false);
                if (opened.Value is not { } port)
                {
                    ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    return null;
                }

                await using (port.ConfigureAwait(false))
                {
                    if (opened.Failure is not null)
                    {
                        ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    }

                    return port.SupportsRz090581CapabilityDiagnosticsQuery
                        ? await port.QueryRz090581CapabilityDiagnosticsAsync(
                            cancellationToken).ConfigureAwait(false)
                        : null;
                }
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw new OperationCanceledException(cancellationToken);
            }
            catch (ObjectDisposedException)
            {
                throw;
            }
            catch
            {
                return null;
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<DisplayModeReadout> ReadDisplayModesAsync(
            Func<bool> mayContinue, CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                return batteryFactory is ExperimentalBladeFactory experimental
                    ? await experimental.ReadDisplayModesAsync(mayContinue, cancellationToken).ConfigureAwait(false)
                    : default;
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<bool?> ReadStartupAnimationAsync(
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                // Probe only exact experimental models with a reviewed source query.
                // Actual mutation capability still requires a valid getter.
                if (batteryFactory is ExperimentalBladeFactory experimental
                    && !experimental.PotentialCapabilities.OneShotLaptopControls.Contains(
                        OneShotLaptopControl.StartupAnimation))
                {
                    return null;
                }

                HidSessionResult<IProductionBatteryPort> opened =
                    await batteryFactory.OpenAsync(cancellationToken).ConfigureAwait(false);
                if (opened.Value is not { } port)
                {
                    ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    return null;
                }

                await using (port.ConfigureAwait(false))
                {
                    if (opened.Failure is not null)
                    {
                        ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    }

                    return port.SupportsStartupAnimationQuery
                        ? await port.QueryStartupAnimationAsync(cancellationToken)
                            .ConfigureAwait(false)
                        : null;
                }
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw new OperationCanceledException(cancellationToken);
            }
            catch (ObjectDisposedException)
            {
                throw;
            }
            catch
            {
                return null;
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<FunctionKeyPrimaryMode?> ReadFunctionKeyPrimaryAsync(
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                // These queries have no implementation in the experimental port.
                // Returning unavailable avoids opening and probing HID for a known no-op.
                if (batteryFactory is ExperimentalBladeFactory)
                {
                    return null;
                }

                HidSessionResult<IProductionBatteryPort> opened =
                    await batteryFactory.OpenAsync(cancellationToken).ConfigureAwait(false);
                if (opened.Value is not { } port)
                {
                    ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    return null;
                }

                await using (port.ConfigureAwait(false))
                {
                    if (opened.Failure is not null)
                    {
                        ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    }

                    return port.SupportsFunctionKeyPrimaryQuery
                        ? await port.QueryFunctionKeyPrimaryAsync(cancellationToken)
                            .ConfigureAwait(false)
                        : null;
                }
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw new OperationCanceledException(cancellationToken);
            }
            catch (ObjectDisposedException)
            {
                throw;
            }
            catch
            {
                return null;
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<bool?> ReadGamingModeAsync(CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                // These queries have no implementation in the experimental port.
                // Returning unavailable avoids opening and probing HID for a known no-op.
                if (batteryFactory is ExperimentalBladeFactory)
                {
                    return null;
                }

                HidSessionResult<IProductionBatteryPort> opened =
                    await batteryFactory.OpenAsync(cancellationToken).ConfigureAwait(false);
                if (opened.Value is not { } port)
                {
                    ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    return null;
                }

                await using (port.ConfigureAwait(false))
                {
                    if (opened.Failure is not null)
                    {
                        ThrowReadOpenFailure(opened.Failure, cancellationToken, opened.Diagnostic);
                    }

                    return port.SupportsGamingModeQuery
                        ? await port.QueryGamingModeAsync(cancellationToken)
                            .ConfigureAwait(false)
                        : null;
                }
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw new OperationCanceledException(cancellationToken);
            }
            catch (ObjectDisposedException)
            {
                throw;
            }
            catch
            {
                return null;
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public Task SetPerformanceAsync(
            PerformancePreset value,
            CancellationToken cancellationToken) => SetPerformanceAsync(
                value,
                customPerformance: null,
                gpuClockOffsets: null,
                cancellationToken);

        public Task SetPerformanceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            CancellationToken cancellationToken) => SetPerformanceAsync(
                value,
                customPerformance,
                gpuClockOffsets: null,
                cancellationToken);

        public async Task SetPerformanceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            GpuClockOffsetSettings? gpuClockOffsets,
            CancellationToken cancellationToken) => await SetPerformanceAsync(
                value,
                customPerformance,
                gpuClockOffsets,
                retainGpuClockOffsetManagement: true,
                cancellationToken).ConfigureAwait(false);

        public async Task SetPerformanceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            GpuClockOffsetSettings? gpuClockOffsets,
            bool retainGpuClockOffsetManagement,
            CancellationToken cancellationToken) => await SetPerformanceCoreAsync(
            value,
            customPerformance,
            gpuClockOffsets,
            retainGpuClockOffsetManagement,
            allowFreshSessionRetry: true,
            cancellationToken).ConfigureAwait(false);

        Task ISingleAttemptThermalDevice.SetPerformanceOnceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            GpuClockOffsetSettings? gpuClockOffsets,
            bool retainGpuClockOffsetManagement,
            CancellationToken cancellationToken) => SetPerformanceCoreAsync(
            value,
            customPerformance,
            gpuClockOffsets,
            retainGpuClockOffsetManagement,
            allowFreshSessionRetry: false,
            cancellationToken);

        Task IThermalExternalDriftValidationDevice.InjectPerformanceDriftOnceAsync(
            PerformancePreset candidate,
            CancellationToken cancellationToken)
        {
            if (!ThermalExternalDriftValidationBuildIdentity.ReadCurrent().Enabled
                || !WindowsHostIdentitySource.IsExactRz090581WindowsHost())
            {
                return RejectProductionWrite(
                    "Thermal external-drift injection requires an exact RZ09-0581 validation build.");
            }

            return SetPerformanceCoreAsync(
                candidate,
                customPerformance: null,
                gpuClockOffsets: null,
                retainGpuClockOffsetManagement: true,
                allowFreshSessionRetry: false,
                cancellationToken);
        }

        private async Task SetPerformanceCoreAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            GpuClockOffsetSettings? gpuClockOffsets,
            bool retainGpuClockOffsetManagement,
            bool allowFreshSessionRetry,
            CancellationToken cancellationToken)
        {
            if (customPerformance?.GpuClockOffsets is { } legacyOffsets)
            {
                if (gpuClockOffsets is not null && gpuClockOffsets != legacyOffsets)
                {
                    await RejectProductionWrite(
                        "The GPU clock tuning request is inconsistent.")
                        .ConfigureAwait(false);
                    return;
                }

                customPerformance = customPerformance with { GpuClockOffsets = null };
                gpuClockOffsets = legacyOffsets;
            }

            if (!retainGpuClockOffsetManagement
                && gpuClockOffsets is not null
                && gpuClockOffsets != GpuClockOffsetSettings.Default)
            {
                await RejectProductionWrite(
                    "Relinquishing GPU clock tuning requires a default-offset reset.")
                    .ConfigureAwait(false);
                return;
            }

            if (!batteryFactory.Capabilities.PerformancePresets.Contains(value)
                || (value == PerformancePreset.Custom
                    ? !CustomPerformanceSettings.IsWellFormed(customPerformance)
                        || batteryFactory.Capabilities.CustomPerformance?.Supports(
                            customPerformance) != true
                    : customPerformance is not null))
            {
                await RejectProductionWrite(
                    "The requested performance preset is not admitted.")
                    .ConfigureAwait(false);
                return;
            }

            GpuClockOffsetSettings? offsetsToApply = gpuClockOffsets;
            bool reuseConfirmedDefaultReset = false;
            void PreflightGpuClockOffsets()
            {
                reuseConfirmedDefaultReset = !retainGpuClockOffsetManagement
                    && offsetsToApply == GpuClockOffsetSettings.Default
                    && HasConfirmedDefaultReset();
                if (reuseConfirmedDefaultReset)
                {
                    offsetsToApply = null;
                    return;
                }

                if (offsetsToApply is not { } preflightOffsets)
                {
                    return;
                }

                GpuClockOffsetCapabilities? driver = batteryFactory.Capabilities.GpuOverclock
                    is { Access: DeviceFeatureAccess.ReadWrite }
                    ? QueryGpuClockOffsets()
                    : null;
                if (!GpuClockOffsetsSupported(driver, preflightOffsets))
                {
                    throw new CapabilityUnavailableException(
                        driver is null
                            ? "GPU clock tuning is unavailable."
                            : "The requested GPU clock offsets are outside the ranges reported by the NVIDIA driver.");
                }
            }

            void CompleteGpuClockOffsets()
            {
                if (offsetsToApply is { } appliedOffsets)
                {
                    try
                    {
                        // The firmware power mode has already been committed.
                        // Complete the paired NVML operation under the same
                        // provider operation gate.
                        SetGpuClockOffsetsAndUpdateManagement(
                            appliedOffsets,
                            retainGpuClockOffsetManagement);
                    }
                    catch (BladeWriteException exception)
                    {
                        throw new BladeWriteException(
                            WriteSubmissionState.Indeterminate,
                            $"The power mode was applied, but GPU clock tuning failed. {exception.Message}",
                            exception);
                    }
                }
                else if (reuseConfirmedDefaultReset)
                {
                    SetGpuClockOffsetManagementState(
                        GpuClockOffsetManagementState.ResetConfirmed);
                }
            }

            await ExecuteProductionWriteAsync(
                port => value == PerformancePreset.Custom
                    ? port.SetCustomPerformanceAsync(customPerformance!, cancellationToken)
                    : port.SetPerformanceAsync(value, cancellationToken),
                cancellationToken,
                PreflightGpuClockOffsets,
                CompleteGpuClockOffsets,
                allowFreshSessionRetry: allowFreshSessionRetry).ConfigureAwait(false);
        }

        public Task SetHyperBoostAsync(
            bool enabled,
            PerformancePreset baseMode,
            CancellationToken cancellationToken) => SetHyperBoostCoreAsync(
                enabled,
                baseMode,
                allowFreshSessionRetry: true,
                cancellationToken);

        Task ISingleAttemptThermalDevice.SetHyperBoostOnceAsync(
            bool enabled,
            PerformancePreset baseMode,
            CancellationToken cancellationToken) => SetHyperBoostCoreAsync(
                enabled,
                baseMode,
                allowFreshSessionRetry: false,
                cancellationToken);

        Task ISingleAttemptThermalDevice.SetHyperBoostOnceAsync(
            bool enabled,
            PerformancePreset baseMode,
            bool requiresCoolingPad,
            CancellationToken cancellationToken) => SetHyperBoostCoreAsync(
                enabled,
                baseMode,
                allowFreshSessionRetry: false,
                cancellationToken,
                requiresCoolingPad);

        private Task SetHyperBoostCoreAsync(
            bool enabled,
            PerformancePreset baseMode,
            bool allowFreshSessionRetry,
            CancellationToken cancellationToken,
            bool? requiresCoolingPad = null) =>
            ExecuteProductionWriteAsync(
                port => requiresCoolingPad is { } journaledPath
                    ? port.SetHyperBoostAsync(
                        enabled,
                        baseMode,
                        journaledPath,
                        cancellationToken)
                    : port.SetHyperBoostAsync(
                        enabled,
                        baseMode,
                        cancellationToken),
                cancellationToken,
                retryHyperBoostAdapterPreflight: true,
                allowFreshSessionRetry: allowFreshSessionRetry);

        public Task EnablePadlessHyperBoostLifecycleValidationAsync(
            CancellationToken cancellationToken) =>
            EnablePadlessHyperBoostLifecycleValidationCoreAsync(
                allowFreshSessionRetry: true,
                cancellationToken);

        Task IPadlessHyperBoostLifecycleValidationDevice
            .EnablePadlessHyperBoostLifecycleValidationOnceAsync(
                CancellationToken cancellationToken) =>
            EnablePadlessHyperBoostLifecycleValidationCoreAsync(
                allowFreshSessionRetry: false,
                cancellationToken);

        private Task EnablePadlessHyperBoostLifecycleValidationCoreAsync(
            bool allowFreshSessionRetry,
            CancellationToken cancellationToken)
        {
            if (!PadlessHyperBoostLifecycleValidationBuildIdentity.ReadCurrent().Enabled)
            {
                return RejectProductionWrite(
                    "Pad-less HyperBoost lifecycle validation requires a validation-marked service build.");
            }

            return ExecuteProductionWriteAsync(
                port => port is IPadlessHyperBoostLifecycleValidationPort validationPort
                    ? validationPort.EnablePadlessHyperBoostLifecycleValidationAsync(
                        cancellationToken)
                    : Task.FromException(new CapabilityUnavailableException(
                        "The exact validation-only pad-less HyperBoost port is unavailable.")),
                cancellationToken,
                retryHyperBoostAdapterPreflight: true,
                allowFreshSessionRetry: allowFreshSessionRetry);
        }

        public async Task SetGpuClockOffsetsAsync(
            GpuClockOffsetSettings value,
            CancellationToken cancellationToken) => await SetGpuClockOffsetsAsync(
                value,
                retainManagement: true,
                cancellationToken).ConfigureAwait(false);

        public async Task SetGpuClockOffsetsAsync(
            GpuClockOffsetSettings value,
            bool retainManagement,
            CancellationToken cancellationToken)
        {
            ArgumentNullException.ThrowIfNull(value);
            if (!GpuClockOffsetSettings.IsWellFormed(value))
            {
                throw new BladeWriteException(
                    WriteSubmissionState.KnownNotApplied,
                    "GPU clock offsets are invalid.");
            }
            if (!retainManagement && value != GpuClockOffsetSettings.Default)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.KnownNotApplied,
                    "Relinquishing GPU clock tuning requires a default-offset reset.");
            }

            try
            {
                await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            }
            catch (OperationCanceledException)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.KnownNotApplied,
                    "GPU clock tuning was canceled before the operation started.");
            }
            catch (ObjectDisposedException exception)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.KnownNotApplied,
                    "GPU clock tuning was blocked because the device provider is closing.",
                    exception);
            }

            try
            {
                cancellationToken.ThrowIfCancellationRequested();
                GpuClockOffsetCapabilities? driver = batteryFactory.Capabilities.GpuOverclock
                    is { Access: DeviceFeatureAccess.ReadWrite }
                    ? QueryGpuClockOffsets()
                    : null;
                if (!GpuClockOffsetsSupported(driver, value))
                {
                    throw new CapabilityUnavailableException(
                        driver is null
                            ? "GPU clock tuning is unavailable."
                            : "The requested GPU clock offsets are outside the ranges reported by the NVIDIA driver.");
                }

                cancellationToken.ThrowIfCancellationRequested();
                SetGpuClockOffsetsAndUpdateManagement(value, retainManagement);
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.KnownNotApplied,
                    "GPU clock tuning was canceled before the NVIDIA write started.");
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task RelinquishGpuClockOffsetManagementAsync(
            CancellationToken cancellationToken)
        {
            // An already-relinquished snapshot must still pass through this
            // gate: a paired firmware/NVML write may be in flight and publish
            // managed state afterward. The gate also preserves closing checks.
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                cancellationToken.ThrowIfCancellationRequested();
                bool? gpuActive = null;
                bool uncertainNeedsActivity;
                lock (gpuClockOffsetManagementSync)
                {
                    uncertainNeedsActivity = gpuClockOffsetManagementState ==
                            GpuClockOffsetManagementState.SubmissionUncertain
                        && uncertainGpuClockOffsetUngatedQueryAttempted;
                }
                if (uncertainNeedsActivity)
                {
                    try
                    {
                        gpuActive = await gpuActivitySource.IsActiveAsync(cancellationToken)
                            .ConfigureAwait(false);
                    }
                    catch (Exception exception) when (exception is not OperationCanceledException)
                    {
                        gpuActive = null;
                    }
                    cancellationToken.ThrowIfCancellationRequested();
                }
                lock (gpuClockOffsetManagementSync)
                {
                    if (gpuClockOffsetManagementState ==
                        GpuClockOffsetManagementState.SubmissionUncertain)
                    {
                        // Read-only reconciliation comes first after a possibly
                        // submitted write: the same one ungated query the read path
                        // uses, then only while the dGPU is active.
                        if (!uncertainGpuClockOffsetUngatedQueryAttempted || gpuActive is true)
                        {
                            uncertainGpuClockOffsetUngatedQueryAttempted = true;
                            ResolveUncertainGpuClockOffsetSubmissionCore();
                        }
                        if (gpuClockOffsetManagementState ==
                            GpuClockOffsetManagementState.SubmissionUncertain)
                        {
                            // The driver could not be read. Never release offsets
                            // nothing confirmed as if they were known.
                            return;
                        }
                    }
                    bool defaultConfirmed = gpuClockOffsetManagementState is
                        GpuClockOffsetManagementState.ResetConfirmed
                        or GpuClockOffsetManagementState.RelinquishedDefaultConfirmed
                        || gpuClockOffsetManagementState ==
                            GpuClockOffsetManagementState.Managed
                            && confirmedManagedGpuClockOffsets?.Current ==
                                GpuClockOffsetSettings.Default;
                    gpuClockOffsetManagementState = defaultConfirmed
                        ? GpuClockOffsetManagementState.RelinquishedDefaultConfirmed
                        : GpuClockOffsetManagementState.Relinquished;
                    confirmedManagedGpuClockOffsets = null;
                }
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public void RearmUncertainGpuClockOffsetResolution()
        {
            lock (gpuClockOffsetManagementSync)
            {
                if (gpuClockOffsetManagementState ==
                    GpuClockOffsetManagementState.SubmissionUncertain)
                {
                    uncertainGpuClockOffsetUngatedQueryAttempted = false;
                }
            }
        }

        public async Task<bool> InvalidateGpuClockOffsetConfirmationAsync(
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                cancellationToken.ThrowIfCancellationRequested();
                lock (gpuClockOffsetManagementSync)
                {
                    return InvalidateGpuClockOffsetConfirmationCore();
                }
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        // Caller holds gpuClockOffsetManagementSync.
        private bool InvalidateGpuClockOffsetConfirmationCore()
        {
            bool requiresRevalidation = gpuClockOffsetManagementState is
                GpuClockOffsetManagementState.Managed
                or GpuClockOffsetManagementState.ResetConfirmed;
            if (gpuClockOffsetManagementState ==
                GpuClockOffsetManagementState.Managed)
            {
                confirmedManagedGpuClockOffsets = null;
            }
            else if (gpuClockOffsetManagementState ==
                GpuClockOffsetManagementState.ResetConfirmed)
            {
                gpuClockOffsetManagementState =
                    GpuClockOffsetManagementState.Unknown;
            }
            else if (gpuClockOffsetManagementState ==
                GpuClockOffsetManagementState.RelinquishedDefaultConfirmed)
            {
                gpuClockOffsetManagementState =
                    GpuClockOffsetManagementState.Relinquished;
            }
            return requiresRevalidation;
        }

        public Task SetFanModeAsync(
            FanMode value,
            CancellationToken cancellationToken) =>
            batteryFactory.Capabilities.FanModes.Contains(value)
                ? ExecuteProductionWriteAsync(
                    port => port.SetFanModeAsync(value, cancellationToken),
                    cancellationToken)
                : RejectProductionWrite("The requested fan mode is not admitted.");

        private GpuClockOffsetCapabilities? ApplyGpuPolicy(
            GpuClockOffsetCapabilities? driver) =>
            ApplyGpuPolicy(driver, batteryFactory.Capabilities.GpuOverclock);

        // Clipping envelope for a read-only observation. Paused experimental writes
        // withdraw the published policy; an observation may still be clipped to the
        // exact model's admitted envelope. This never admits a write.
        private GpuOverclockCapabilities? ObservationGpuPolicy() =>
            batteryFactory.Capabilities.GpuOverclock is { IsWellFormed: true } current
                ? current
                : batteryFactory is ExperimentalBladeFactory { IsWritesPaused: true } experimental
                    ? experimental.PotentialCapabilities.GpuOverclock
                    : null;

        private static GpuClockOffsetCapabilities? ApplyGpuPolicy(
            GpuClockOffsetCapabilities? driver,
            GpuOverclockCapabilities? policy)
        {
            // Without an admitted policy envelope there is no capability to publish;
            // the raw driver range (for example +1000 MHz core) is never offered.
            if (driver is null || policy?.IsWellFormed != true)
            {
                return null;
            }

            int coreMinimum = Math.Max(
                driver.Core.MinimumMegahertz,
                policy.CoreOffsetMegahertz.Minimum);
            int coreMaximum = Math.Min(
                driver.Core.MaximumMegahertz,
                policy.CoreOffsetMegahertz.Maximum);
            int memoryMinimum = Math.Max(
                driver.Memory.MinimumMegahertz,
                policy.MemoryOffsetMegahertz.Minimum);
            int memoryMaximum = Math.Min(
                driver.Memory.MaximumMegahertz,
                policy.MemoryOffsetMegahertz.Maximum);
            if (coreMinimum > coreMaximum
                || memoryMinimum > memoryMaximum
                || driver.Core.CurrentMegahertz < coreMinimum
                || driver.Core.CurrentMegahertz > coreMaximum
                || driver.Memory.CurrentMegahertz < memoryMinimum
                || driver.Memory.CurrentMegahertz > memoryMaximum)
            {
                return null;
            }

            return driver with
            {
                Core = driver.Core with
                {
                    MinimumMegahertz = coreMinimum,
                    MaximumMegahertz = coreMaximum,
                },
                Memory = driver.Memory with
                {
                    MinimumMegahertz = memoryMinimum,
                    MaximumMegahertz = memoryMaximum,
                },
            };
        }

        private async ValueTask<GpuClockOffsetCapabilities?> ReadManagedGpuClockOffsetsAsync(
            CancellationToken cancellationToken)
        {
            GpuClockOffsetCapabilities? initialConfirmed;
            lock (gpuClockOffsetManagementSync)
            {
                if (gpuClockOffsetManagementState ==
                    GpuClockOffsetManagementState.SubmissionUncertain
                    && !uncertainGpuClockOffsetUngatedQueryAttempted)
                {
                    uncertainGpuClockOffsetUngatedQueryAttempted = true;
                    return ResolveUncertainGpuClockOffsetSubmissionCore();
                }
                if (gpuClockOffsetManagementState is not
                    (GpuClockOffsetManagementState.Managed
                        or GpuClockOffsetManagementState.SubmissionUncertain))
                {
                    return null;
                }

                initialConfirmed = confirmedManagedGpuClockOffsets;
            }

            try
            {
                bool? gpuActive = await gpuActivitySource.IsActiveAsync(cancellationToken)
                    .ConfigureAwait(false);
                cancellationToken.ThrowIfCancellationRequested();
                // Paused experimental writes withdraw the policy envelope. A paused
                // refresh keeps the ranges confirmed under the policy and only
                // compares the current offsets, never publishing the raw driver range.
                bool policyAdmitted = batteryFactory.Capabilities.GpuOverclock?.IsWellFormed == true;

                lock (gpuClockOffsetManagementSync)
                {
                    if (gpuClockOffsetManagementState ==
                        GpuClockOffsetManagementState.SubmissionUncertain)
                    {
                        return gpuActive is true
                            ? ResolveUncertainGpuClockOffsetSubmissionCore()
                            : null;
                    }
                    if (gpuClockOffsetManagementState !=
                        GpuClockOffsetManagementState.Managed)
                    {
                        return null;
                    }

                    GpuClockOffsetCapabilities? confirmed =
                        confirmedManagedGpuClockOffsets;
                    if (confirmed != initialConfirmed || gpuActive is not true)
                    {
                        return confirmed;
                    }

                    GpuClockOffsetCapabilities? observed = gpuClockOffsets.Query();
                    if (observed is null)
                    {
                        return confirmed;
                    }

                    if (!policyAdmitted)
                    {
                        // A changed driver value invalidates the cached confirmation.
                        if (confirmed is not null && observed.Current != confirmed.Current)
                        {
                            confirmedManagedGpuClockOffsets = null;
                            return null;
                        }
                        return confirmed;
                    }

                    GpuClockOffsetCapabilities? refreshed = ApplyGpuPolicy(observed);
                    confirmedManagedGpuClockOffsets = refreshed;
                    return refreshed;
                }
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                throw;
            }
            catch
            {
                // An optional NVIDIA observation cannot invalidate confirmed
                // thermal state. Recheck ownership after the failed await so
                // concurrent relinquishment cannot resurrect stale offsets.
                lock (gpuClockOffsetManagementSync)
                {
                    return gpuClockOffsetManagementState == GpuClockOffsetManagementState.Managed
                        ? confirmedManagedGpuClockOffsets : null;
                }
            }
        }
        // The write path's range query also reconciles an uncertain submission
        // read-only before anything is written, so the prior state of a failed
        // write is what the driver showed, not a guess.
        private GpuClockOffsetCapabilities? QueryGpuClockOffsets()
        {
            lock (gpuClockOffsetManagementSync)
            {
                GpuClockOffsetCapabilities? observed = gpuClockOffsets.Query();
                if (observed is not null
                    && gpuClockOffsetManagementState ==
                        GpuClockOffsetManagementState.SubmissionUncertain)
                {
                    uncertainGpuClockOffsetUngatedQueryAttempted = true;
                    ResolveUncertainGpuClockOffsetObservationCore(observed);
                }
                return observed;
            }
        }

        private void SetGpuClockOffsetsAndUpdateManagement(
            GpuClockOffsetSettings value,
            bool retainManagement)
        {
            lock (gpuClockOffsetManagementSync)
            {
                GpuClockOffsetCapabilities confirmed;
                try
                {
                    confirmed = gpuClockOffsets.Set(value);
                }
                catch (Exception exception) when (exception is not BladeWriteException
                {
                    SubmissionState: WriteSubmissionState.KnownNotApplied,
                })
                {
                    // The driver may hold offsets that nothing confirmed, for example a
                    // core write followed by a failed restore. No earlier managed or
                    // default-reset confirmation survives that: a later disable cannot
                    // reuse a stale reset and a later read cannot report stale offsets.
                    // The submission stays uncertain until a driver read resolves it.
                    if (gpuClockOffsetManagementState !=
                        GpuClockOffsetManagementState.SubmissionUncertain)
                    {
                        uncertainGpuClockOffsetPriorState = gpuClockOffsetManagementState;
                    }
                    uncertainGpuClockOffsetReset = !retainManagement;
                    uncertainGpuClockOffsetUngatedQueryAttempted = false;
                    gpuClockOffsetManagementState =
                        GpuClockOffsetManagementState.SubmissionUncertain;
                    confirmedManagedGpuClockOffsets = null;
                    throw;
                }
                gpuClockOffsetManagementState = retainManagement
                    ? GpuClockOffsetManagementState.Managed
                    : GpuClockOffsetManagementState.ResetConfirmed;
                confirmedManagedGpuClockOffsets = retainManagement
                    ? ApplyGpuPolicy(confirmed)
                    : null;
            }
        }

        // Caller holds gpuClockOffsetManagementSync. One read-only driver query
        // resolves an uncertain NVML submission into the state the driver shows.
        // Returns the managed observation, or null when the query fails, the reading
        // is outside the admitted envelope, or a default reset is confirmed.
        private GpuClockOffsetCapabilities? ResolveUncertainGpuClockOffsetSubmissionCore()
        {
            GpuClockOffsetCapabilities? observed;
            try
            {
                observed = gpuClockOffsets.Query();
            }
            catch (Exception exception) when (exception is not OperationCanceledException)
            {
                return null;
            }
            if (observed is null)
            {
                return null;
            }

            return ResolveUncertainGpuClockOffsetObservationCore(observed);
        }

        // Caller holds gpuClockOffsetManagementSync.
        private GpuClockOffsetCapabilities? ResolveUncertainGpuClockOffsetObservationCore(
            GpuClockOffsetCapabilities observed)
        {
            if (observed.Current == GpuClockOffsetSettings.Default
                && (uncertainGpuClockOffsetReset
                    || uncertainGpuClockOffsetPriorState is
                        GpuClockOffsetManagementState.ResetConfirmed
                        or GpuClockOffsetManagementState.RelinquishedDefaultConfirmed))
            {
                // The driver is at its defaults: the reset landed, or an uncertain
                // write left the confirmed default in place.
                gpuClockOffsetManagementState = uncertainGpuClockOffsetReset
                    ? GpuClockOffsetManagementState.ResetConfirmed
                    : uncertainGpuClockOffsetPriorState;
                confirmedManagedGpuClockOffsets = null;
                return null;
            }

            // OpenBlade submitted these offsets, so it owns what the driver now holds:
            // a disable resets them and relinquishment releases them.
            gpuClockOffsetManagementState = GpuClockOffsetManagementState.Managed;
            confirmedManagedGpuClockOffsets = ApplyGpuPolicy(observed, ObservationGpuPolicy());
            return confirmedManagedGpuClockOffsets;
        }

        private bool HasConfirmedDefaultReset()
        {
            lock (gpuClockOffsetManagementSync)
            {
                return gpuClockOffsetManagementState is
                    GpuClockOffsetManagementState.ResetConfirmed
                    or GpuClockOffsetManagementState.RelinquishedDefaultConfirmed;
            }
        }

        private void SetGpuClockOffsetManagementState(
            GpuClockOffsetManagementState state)
        {
            lock (gpuClockOffsetManagementSync)
            {
                gpuClockOffsetManagementState = state;
                confirmedManagedGpuClockOffsets = null;
            }
        }

        private bool GpuClockOffsetsSupported(
            GpuClockOffsetCapabilities? driver,
            GpuClockOffsetSettings requested)
        {
            if (driver?.Supports(requested) != true)
            {
                return false;
            }

            GpuOverclockCapabilities? policy = batteryFactory.Capabilities.GpuOverclock;
            return policy?.IsWellFormed == true
                && policy.Access == DeviceFeatureAccess.ReadWrite
                && requested.CoreMegahertz >= policy.CoreOffsetMegahertz.Minimum
                && requested.CoreMegahertz <= policy.CoreOffsetMegahertz.Maximum
                && requested.MemoryMegahertz >= policy.MemoryOffsetMegahertz.Minimum
                && requested.MemoryMegahertz <= policy.MemoryOffsetMegahertz.Maximum;
        }

        public Task SetFanControlAsync(
            FanControlSettings value,
            CancellationToken cancellationToken) => SetFanControlCoreAsync(
                value,
                allowFreshSessionRetry: true,
                allowSecondManualEntryContinuation: true,
                cancellationToken);

        Task ISingleAttemptThermalDevice.SetFanControlOnceAsync(
            FanControlSettings value,
            CancellationToken cancellationToken) => SetFanControlCoreAsync(
                value,
                allowFreshSessionRetry: false,
                allowSecondManualEntryContinuation: false,
                cancellationToken);

        Task IOwnedBatterySaverFanStopReleaseDevice.ReleaseOwnedBatterySaverFanStopOnceAsync(
            Func<bool> priorAuthorityAdmission,
            CancellationToken cancellationToken)
        {
            ArgumentNullException.ThrowIfNull(priorAuthorityAdmission);
            return batteryFactory.Capabilities.SupportsBatterySaverFanStop
                ? ExecuteProductionWriteAsync(
                    port => port.ReleaseOwnedBatterySaverFanStopAsync(priorAuthorityAdmission, cancellationToken),
                    cancellationToken, allowFreshSessionRetry: false)
                : RejectProductionWrite("Owned Battery Saver fan-stop release is not admitted.");
        }

        private Task SetFanControlCoreAsync(
            FanControlSettings value,
            bool allowFreshSessionRetry,
            bool allowSecondManualEntryContinuation,
            CancellationToken cancellationToken)
        {
            ArgumentNullException.ThrowIfNull(value);
            DeviceCapabilities capabilities = batteryFactory.Capabilities;
            Func<IProductionBatteryPort, Task>? continueAfterSecondFanManualEntry = null;
            if (allowSecondManualEntryContinuation
                && value.Mode != FanMode.Stop
                && DeviceSubsystemOrder.IsManualFanMode(value.Mode)
                && capabilities.FanSpeedRange is { } fanSpeedRange)
            {
                int targetRpm = value.Mode == FanMode.Fixed
                    ? value.FixedSpeedRpm
                    : fanSpeedRange.MaximumRpm;
                continueAfterSecondFanManualEntry = port => port.SetFanTargetsAsync(
                    targetRpm,
                    targetRpm,
                    cancellationToken);
            }

            return (capabilities.FanModes.Contains(value.Mode)
                    || value.Mode == FanMode.Stop && capabilities.SupportsBatterySaverFanStop)
                && (value.Mode != FanMode.Fixed
                    || capabilities.SupportsFanSpeedInAnyPerformancePreset(
                        value.FixedSpeedRpm))
                ? ExecuteProductionWriteAsync(
                    port =>
                    {
                        port.SetBatterySaverFanStopWriteAdmission(
                            () => Volatile.Read(ref batterySaverFanStopWriteAdmission)?.Invoke() == true);
                        return port.SetFanControlAsync(value, cancellationToken);
                    },
                    cancellationToken,
                    continueAfterSecondFanManualEntry:
                        continueAfterSecondFanManualEntry,
                    allowFreshSessionRetry: allowFreshSessionRetry && value.Mode != FanMode.Stop)
                : RejectProductionWrite("The requested fan control is not admitted.");
        }

        public Task SetFanTargetsAsync(
            int fan1Rpm,
            int fan2Rpm,
            CancellationToken cancellationToken) => SetFanTargetsCoreAsync(
                fan1Rpm,
                fan2Rpm,
                allowFreshSessionRetry: true,
                isManualEntryContinuation: false,
                cancellationToken);

        public async Task<(int Fan1Rpm, int Fan2Rpm)> SetCurveFanTargetsAsync(
            PerformancePreset expectedPerformance,
            int fan1Rpm,
            int fan2Rpm,
            CancellationToken cancellationToken)
        {
            DeviceCapabilities capabilities = batteryFactory.Capabilities;
            if (!capabilities.FanModes.Contains(FanMode.ManualCurve)
                || capabilities.GetFanIntentSpeedRange(expectedPerformance) is not { } range
                || !range.Supports(fan1Rpm) || !range.Supports(fan2Rpm))
            {
                await RejectProductionWrite("Manual curve targets are not admitted.").ConfigureAwait(false);
            }
            (int Fan1Rpm, int Fan2Rpm) applied = default;
            await ExecuteProductionWriteAsync(async port =>
            {
                applied = await port.SetCurveFanTargetsAsync(
                    expectedPerformance, fan1Rpm, fan2Rpm, cancellationToken).ConfigureAwait(false);
            }, cancellationToken, allowFreshSessionRetry: false).ConfigureAwait(false);
            return applied;
        }

        Task ISingleAttemptThermalDevice.SetFanTargetsOnceAsync(
            int fan1Rpm,
            int fan2Rpm,
            CancellationToken cancellationToken) => SetFanTargetsCoreAsync(
                fan1Rpm,
                fan2Rpm,
                allowFreshSessionRetry: false,
                isManualEntryContinuation: false,
                cancellationToken);

        Task ISingleAttemptThermalDevice.ContinueFanTargetsAfterManualEntryOnceAsync(
            int fan1Rpm,
            int fan2Rpm,
            CancellationToken cancellationToken) => SetFanTargetsCoreAsync(
                fan1Rpm,
                fan2Rpm,
                allowFreshSessionRetry: false,
                isManualEntryContinuation: true,
                cancellationToken);

        private Task SetFanTargetsCoreAsync(
            int fan1Rpm,
            int fan2Rpm,
            bool allowFreshSessionRetry,
            bool isManualEntryContinuation,
            CancellationToken cancellationToken)
        {
            DeviceCapabilities capabilities = batteryFactory.Capabilities;
            bool targetsAdmitted = isManualEntryContinuation
                ? capabilities.FanModes.Any(
                    mode => DeviceSubsystemOrder.IsManualFanMode(mode))
                    && capabilities.SupportsFanSpeedInAnyPerformancePreset(fan1Rpm)
                    && capabilities.SupportsFanSpeedInAnyPerformancePreset(fan2Rpm)
                : capabilities.FanModes.Contains(FanMode.ManualCurve);
            return targetsAdmitted
                ? ExecuteProductionWriteAsync(
                    port => port.SetFanTargetsAsync(
                        fan1Rpm,
                        fan2Rpm,
                        cancellationToken),
                    cancellationToken,
                    allowFreshSessionRetry: allowFreshSessionRetry,
                    isManualEntryContinuation: isManualEntryContinuation)
                : RejectProductionWrite("Manual fan targets are not admitted.");
        }

        public Task SetChargeLimitAsync(
            BatteryPolicy value,
            CancellationToken cancellationToken)
        {
            ArgumentNullException.ThrowIfNull(value);
            if (!batteryFactory.Capabilities.ChargeLimits.Contains(value.ChargeLimitPercent))
            {
                return RejectProductionWrite("The requested charge limit is not admitted.");
            }

            return ExecuteProductionWriteAsync(
                port => port.SetChargeLimitAsync(value.ChargeLimitPercent, cancellationToken),
                cancellationToken);
        }

        public Task SetBatteryProtectionOffAsync(CancellationToken cancellationToken) =>
            batteryFactory.Capabilities.SupportsBatteryProtectionOff
                ? ExecuteProductionWriteAsync(
                    port => port.SetProtectionOffAsync(cancellationToken),
                    cancellationToken)
                : RejectProductionWrite("Battery protection-off is not admitted.");

        public Task SetTemporaryFullChargeAsync(
            bool enabled,
            CancellationToken cancellationToken) =>
            batteryFactory.Capabilities.SupportsTemporaryFullCharge
                ? ExecuteProductionWriteAsync(
                    port => port.SetTemporaryFullChargeAsync(enabled, cancellationToken),
                    cancellationToken)
                : RejectProductionWrite("Temporary full charge is not admitted.");

        public Task ClearLocalDimmingAsync(CancellationToken cancellationToken) =>
            batteryFactory.Capabilities.LocalDimming is { SupportsClear: true }
                ? ExecuteProductionWriteAsync(
                    port => port.ClearLocalDimmingAsync(cancellationToken),
                    cancellationToken)
                : RejectProductionWrite("Local dimming Clear is not admitted.");

        public Task ApplyOneShotLaptopControlAsync(
            ApplyOneShotLaptopControl value,
            CancellationToken cancellationToken)
        {
            ArgumentNullException.ThrowIfNull(value);
            if (!value.IsWellFormed()
                || !batteryFactory.Capabilities.OneShotLaptopControls.Contains(value.Control))
            {
                return RejectProductionWrite(
                    "The requested one-shot laptop control is not admitted.");
            }

            return ExecuteProductionWriteAsync(
                port => port.ApplyOneShotLaptopControlAsync(value, cancellationToken),
                cancellationToken);
        }

        public Task SetLightingAsync(
            LightingSettings value,
            CancellationToken cancellationToken) =>
            lightingSession.SetLightingAsync(value, cancellationToken);

        public Task SetIndependentLightingAsync(IndependentLightingSettings value, CancellationToken token) =>
            lightingSession.SetIndependentLightingAsync(value, token);

        internal void SetRecoveryWriteAdmission(Func<bool> admission) =>
            lightingSession.SetRecoveryWriteAdmission(admission);

        internal void SetDesiredLightingRefreshRate(LightingRefreshRate refreshRate) =>
            lightingSession.SetDesiredLightingRefreshRate(refreshRate);

        public Task SetLightingRefreshRateAsync(
            LightingRefreshRate refreshRate,
            CancellationToken cancellationToken) =>
            lightingSession.SetLightingRefreshRateAsync(refreshRate, cancellationToken);

        public Task<byte> StepKeyboardBrightnessAsync(
            KeyboardBrightnessDirection direction,
            CancellationToken cancellationToken) =>
            lightingSession.StepKeyboardBrightnessAsync(direction, cancellationToken);

        public Task PulseReactiveKeyAsync(
            ReactiveKeyPulse pulse,
            CancellationToken cancellationToken) =>
            lightingSession.PulseReactiveKeyAsync(pulse, cancellationToken);

        public Task PushAmbientLightingFrameAsync(
            AmbientLightingFrame frame,
            CancellationToken cancellationToken) =>
            lightingSession.PushAmbientLightingFrameAsync(frame, cancellationToken);

        public Task PushUniformLightingFrameAsync(
            UniformLightingFrame frame,
            CancellationToken cancellationToken) =>
            lightingSession.PushUniformLightingFrameAsync(frame, cancellationToken);

        public Task SetPlaybackMuteIndicatorAsync(
            bool muted,
            CancellationToken cancellationToken) =>
            lightingSession.SetPlaybackMuteIndicatorAsync(muted, cancellationToken);

        public bool RequiresLightingRendererOwnership(LightingSettings settings) =>
            lightingSession.RequiresLightingRendererOwnership(settings);

        public Task<LightingRendererOwnershipState> ReadLightingRendererOwnershipAsync(
            CancellationToken cancellationToken) =>
            lightingSession.ReadLightingRendererOwnershipAsync(cancellationToken);

        internal Task<LightingLowPowerOffResult?> TurnOffRetainedLightingForLowPowerAsync(
            Func<bool> freshAdmission,
            Func<bool> stillSuspending,
            CancellationToken cancellationToken) =>
            lightingSession.TurnOffRetainedLightingForLowPowerAsync(
                freshAdmission, stillSuspending, cancellationToken);

        internal Task<LightingRendererInvalidationResult> InvalidateLightingRendererAsync(
            CancellationToken cancellationToken,
            bool lowPower = false,
            Func<bool>? stillRetiring = null) =>
            lightingSession.InvalidateLightingRendererAsync(
                cancellationToken, lowPower, stillRetiring);

        internal Task<LightingRendererOwnershipState> RelinquishLightingRendererAsync(
            CancellationToken cancellationToken) =>
            lightingSession.RelinquishLightingRendererAsync(cancellationToken);

        // The service retains responsibility for Driver-mode acquisition,
        // maintenance and release; the lighting session only supplies its port.
        public async Task EnsureDriverModeAsync(CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                IProductionLightingPort? port =
                    await lightingSession.GetLightingPortCoreAsync(
                        ProductionLightingSession.LightingPortOperation.KeyboardDriverModeAcquisition,
                        cancellationToken).ConfigureAwait(false);
                if (port is not null)
                {
                    lightingSession.ThrowIfOrdinaryLightingWriteBlocked();
                    await port.EnsureDriverModeAsync(cancellationToken).ConfigureAwait(false);
                }
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<bool?> ReadDriverModeAsync(CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                IProductionLightingPort? port =
                    await lightingSession.GetLightingPortCoreAsync(
                        ProductionLightingSession.LightingPortOperation.KeyboardDriverModeRead,
                        cancellationToken).ConfigureAwait(false);
                return port is null
                    ? null
                    : await port.ReadDriverModeAsync(cancellationToken).ConfigureAwait(false);
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<bool?> MaintainDriverModeAsync(
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                IProductionLightingPort? port =
                    await lightingSession.GetLightingPortCoreAsync(
                        ProductionLightingSession.LightingPortOperation.KeyboardDriverModeMaintenance,
                        cancellationToken).ConfigureAwait(false);
                lightingSession.ThrowIfOrdinaryLightingWriteBlocked();
                return port is null
                    ? null
                    : await port.MaintainDriverModeAsync(cancellationToken)
                        .ConfigureAwait(false);
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        internal async Task<bool?> ReleaseRetainedDriverModeForLowPowerAsync(
            Func<bool> freshAdmission,
            Func<bool> stillSuspending,
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                IProductionLightingPort? port = lightingSession.RetainedPort;
                if (port is null || !freshAdmission() || !stillSuspending())
                {
                    return null;
                }
                cancellationToken.ThrowIfCancellationRequested();
                return await port.ReleaseDriverModeForLowPowerAsync(stillSuspending, cancellationToken)
                    .ConfigureAwait(false);
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public async Task<bool?> ReleaseDriverModeAsync(
            CancellationToken cancellationToken)
        {
            await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                IProductionLightingPort? port =
                    await lightingSession.GetLightingPortCoreAsync(
                        ProductionLightingSession.LightingPortOperation.KeyboardDriverModeRelease,
                        cancellationToken).ConfigureAwait(false);
                return port is null
                    ? null
                    : await port.ReleaseDriverModeAsync(cancellationToken)
                        .ConfigureAwait(false);
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        public void Dispose()
        {
            lock (lifecycleSync)
            {
                if (closing)
                {
                    return;
                }

                closing = true;
            }

            onClosing?.Invoke();
            if (!hardwareOperationGate.Wait(shutdownBudget))
            {
                lock (lifecycleSync)
                {
                    disposed = true;
                    deferredDisposal = DisposeAfterHardwareOperationAsync();
                }
                logger?.LogError(
                    "Device-provider shutdown abandoned synchronous cleanup after waiting {ShutdownBudgetMilliseconds} ms for an active hardware operation. The handle was not force-closed; cleanup will continue if the operation drains.",
                    shutdownBudget.TotalMilliseconds);
                return;
            }

            try
            {
                lightingSession.DisposeLightingPortWithinDeadlineAsync().GetAwaiter().GetResult();
                DisposeGpuActivitySource();

                lock (lifecycleSync)
                {
                    disposed = true;
                }
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        private async Task ExecuteProductionWriteAsync(
            Func<IProductionBatteryPort, Task> write,
            CancellationToken cancellationToken,
            Action? beforeWrite = null,
            Action? afterWrite = null,
            bool retryHyperBoostAdapterPreflight = false,
            Func<IProductionBatteryPort, Task>? continueAfterSecondFanManualEntry = null,
            bool allowFreshSessionRetry = true,
            bool isManualEntryContinuation = false)
        {
            ArgumentNullException.ThrowIfNull(write);
            // Capture before queueing. Scope exit may clear read interest while this
            // restoration waits, but must not remove its per-native hardware gate.
            bool requireStopRestorationAdmission =
                Volatile.Read(ref batterySaverFanStopReadbackRequested) != 0;
            BladeWriteException? afterWriteFailure = null;
            BladeWriteException? exhaustedRetriablePreWrite = null;
            BladeWriteException? canceledRetriablePreWrite = null;
            BladeWriteException? manualEntryContinuationFailure = null;
            BladeWriteFailurePhase retryFailurePhase = BladeWriteFailurePhase.Unspecified;
            bool retryPreWriteOpen = false;
            bool writeDelegateEntered = false;
            bool continuingAfterManualEntry = isManualEntryContinuation;
            Func<IProductionBatteryPort, Task> attemptWrite = write;
            try
            {
                await EnterHardwareOperationAsync(cancellationToken).ConfigureAwait(false);
            }
            catch (OperationCanceledException)
            {
                if (isManualEntryContinuation)
                {
                    throw new BladeWriteException(
                        WriteSubmissionState.Indeterminate,
                        BladeWriteFailurePhase.AdjustableFanSecondManualEntrySubmission,
                        "Adjustable fan manual entry may have applied, but the fresh target-only continuation was canceled before a verified session opened.");
                }

                throw new BladeWriteException(
                    WriteSubmissionState.KnownNotApplied,
                    "The hardware write was canceled before a verified session opened.");
            }
            catch (ObjectDisposedException exception)
            {
                if (isManualEntryContinuation)
                {
                    throw new BladeWriteException(
                        WriteSubmissionState.Indeterminate,
                        BladeWriteFailurePhase.AdjustableFanSecondManualEntrySubmission,
                        "Adjustable fan manual entry may have applied, but the fresh target-only continuation was blocked because the device provider is closing.",
                        exception);
                }

                throw new BladeWriteException(
                    WriteSubmissionState.KnownNotApplied,
                    "The hardware write was blocked because the device provider is closing.",
                    exception);
            }

            try
            {
                int attemptCount = allowFreshSessionRetry ? 2 : 1;
                for (int attempt = 0; attempt < attemptCount; attempt++)
                {
                    bool isFreshPreWriteRetry = attempt > 0;
                    retryPreWriteOpen = isFreshPreWriteRetry;
                    writeDelegateEntered = false;
                    try
                    {
                        if (isFreshPreWriteRetry)
                        {
                            await preWriteRetryDelay(
                                    PreWriteRetryDelay,
                                    cancellationToken)
                                .ConfigureAwait(false);
                        }

                        beforeWrite?.Invoke();
                        cancellationToken.ThrowIfCancellationRequested();
                        HidSessionResult<IProductionBatteryPort> opened =
                            await batteryFactory.OpenAsync(cancellationToken)
                                .ConfigureAwait(false);
                        if (opened.Value is not { } port)
                        {
                            throw MapWriteOpenFailure(opened.Failure, opened.Diagnostic);
                        }

                        await using (port.ConfigureAwait(false))
                        {
                            if (opened.Failure is not null)
                            {
                                throw MapWriteOpenFailure(opened.Failure, opened.Diagnostic);
                            }

                            cancellationToken.ThrowIfCancellationRequested();
                            retryPreWriteOpen = false;
                            if (requireStopRestorationAdmission)
                            {
                                port.RequireBatterySaverFanStopRestorationAdmission();
                            }
                            writeDelegateEntered = true;
                            await attemptWrite(port).ConfigureAwait(false);
                            try
                            {
                                afterWrite?.Invoke();
                            }
                            catch (BladeWriteException exception)
                            {
                                // Preserve only the paired post-write failure.
                                // Other port failures retain the provider's
                                // conservative indeterminate mapping unless an
                                // exact pre-submission phase is handled below.
                                afterWriteFailure = exception;
                                throw;
                            }
                        }

                        return;
                    }
                    catch (BladeWriteException exception) when (
                        continuingAfterManualEntry
                        && exception.SubmissionState == WriteSubmissionState.KnownNotApplied)
                    {
                        throw new BladeWriteException(
                            WriteSubmissionState.Indeterminate,
                            BladeWriteFailurePhase.AdjustableFanSecondManualEntrySubmission,
                            "Adjustable fan manual entry may have applied, but the fresh target-only continuation stopped before any fan target was submitted. "
                            + exception.Message,
                            exception);
                    }
                    catch (BladeWriteException exception) when (
                        exception.SubmissionState == WriteSubmissionState.KnownNotApplied
                        && (exception.FailurePhase
                                == BladeWriteFailurePhase.ThermalPreWriteRead
                            || retryHyperBoostAdapterPreflight
                                && exception.FailurePhase
                                    == BladeWriteFailurePhase.HyperBoostAdapterEligibilityRead))
                    {
                        if (attempt + 1 < attemptCount)
                        {
                            retryFailurePhase = exception.FailurePhase;
                            logger?.LogInformation(
                                "{PreWritePhase} failed before submission; retrying once on a fresh verified session.",
                                exception.FailurePhase);
                            continue;
                        }

                        exhaustedRetriablePreWrite = exception;
                        throw;
                    }
                    catch (BladeWriteException exception) when (
                        exception.SubmissionState == WriteSubmissionState.Indeterminate
                        && exception.FailurePhase
                            == BladeWriteFailurePhase.AdjustableFanSecondManualEntrySubmission
                        && continueAfterSecondFanManualEntry is not null
                        && attempt + 1 < attemptCount)
                    {
                        retryFailurePhase = exception.FailurePhase;
                        manualEntryContinuationFailure = exception;
                        continuingAfterManualEntry = true;
                        // The fresh port's target-only setter first proves that
                        // both channel reads agree on manual mode. It cannot
                        // replay either possibly submitted entry command.
                        attemptWrite = continueAfterSecondFanManualEntry;
                        logger?.LogInformation(
                            "The second adjustable-fan manual-entry submission was indeterminate; opening one fresh verified session to reconfirm both manual channels before continuing with fan targets only.");
                        continue;
                    }
                    catch (BladeWriteException exception) when (
                        isFreshPreWriteRetry
                        && retryPreWriteOpen
                        && cancellationToken.IsCancellationRequested
                        && exception.SubmissionState
                            == WriteSubmissionState.KnownNotApplied)
                    {
                        canceledRetriablePreWrite = new BladeWriteException(
                            WriteSubmissionState.KnownNotApplied,
                            retryFailurePhase,
                            "The fresh pre-write read retry was canceled before any hardware command was submitted.",
                            exception);
                        throw canceledRetriablePreWrite;
                    }
                }
            }
            catch (CapabilityUnavailableException exception) when (
                continuingAfterManualEntry)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    BladeWriteFailurePhase.AdjustableFanSecondManualEntrySubmission,
                    "Adjustable fan manual entry may have applied, but the fresh target-only continuation was refused before any fan target was submitted.",
                    exception);
            }
            catch (CapabilityUnavailableException)
            {
                throw;
            }
            catch (BladeWriteException exception)
                when (ReferenceEquals(exception, afterWriteFailure)
                    || ReferenceEquals(
                        exception,
                        exhaustedRetriablePreWrite)
                    || ReferenceEquals(exception, canceledRetriablePreWrite))
            {
                throw;
            }
            catch (BladeWriteException exception)
                when (exception.SubmissionState
                    == WriteSubmissionState.KnownNotApplied)
            {
                // The port owns the exact submission boundary. Preserve its
                // definitive pre-submission classification instead of making a
                // failed open, query, or precondition look like an uncertain write.
                throw;
            }
            catch (BladeWriteException)
            {
                // The production port owns the exact submission boundary and
                // emits sanitized failure details. Preserve its indeterminate
                // result without retrying or replacing the diagnostic.
                throw;
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                if (continuingAfterManualEntry)
                {
                    throw new BladeWriteException(
                        WriteSubmissionState.Indeterminate,
                        BladeWriteFailurePhase.AdjustableFanSecondManualEntrySubmission,
                        "Adjustable fan manual entry may have applied, but the fresh target-only continuation was canceled before a fan target submission was confirmed.",
                        manualEntryContinuationFailure);
                }

                if (!writeDelegateEntered)
                {
                    throw new BladeWriteException(
                        WriteSubmissionState.KnownNotApplied,
                        retryFailurePhase,
                        retryPreWriteOpen
                            ? "The fresh pre-write read retry was canceled before any hardware command was submitted."
                            : "The hardware write was canceled before the setter was entered.");
                }

                throw new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "The hardware write was canceled after a verified session opened.");
            }
            catch (Exception exception)
            {
                throw new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "The hardware write outcome is indeterminate.",
                    exception);
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        private async Task DisposeAfterHardwareOperationAsync()
        {
            await hardwareOperationGate.WaitAsync().ConfigureAwait(false);
            try
            {
                await lightingSession.DisposeLightingPortWithinDeadlineAsync().ConfigureAwait(false);
                DisposeGpuActivitySource();
            }
            finally
            {
                hardwareOperationGate.Release();
            }
        }

        private void DisposeGpuActivitySource()
        {
            if (gpuActivitySource is IDisposable disposable)
            {
                disposable.Dispose();
            }
        }

        internal void RequireTransportDelegationClear()
        {
            lock (lifecycleSync)
            {
                if (fanStopDelegated) { throw new IOException("Fan guardian transport custody is unresolved."); }
            }
        }

        internal async Task<IDisposable> AcquireFanStopHardwareLeaseAsync(CancellationToken cancellationToken)
        {
            lock (lifecycleSync)
            {
                ObjectDisposedException.ThrowIf(closing || disposed, this);
                if (fanStopDelegated) { throw new InvalidOperationException("Fan guardian hardware is already delegated."); }
                fanStopDelegated = true;
            }
            bool acquired = false;
            try
            {
                await hardwareOperationGate.WaitAsync(cancellationToken).ConfigureAwait(false);
                acquired = true;
                ThrowIfClosingOrDisposed();
                return new FanStopHardwareLease(this);
            }
            catch
            {
                lock (lifecycleSync) { fanStopDelegated = false; }
                if (acquired) { hardwareOperationGate.Release(); }
                throw;
            }
        }

        private sealed class FanStopHardwareLease(SerializedBladeDevice owner) : IDisposable
        {
            private SerializedBladeDevice? retained = owner;
            public void Dispose()
            {
                SerializedBladeDevice? current = Interlocked.Exchange(ref retained, null);
                if (current is null) { return; }
                lock (current.lifecycleSync) { current.fanStopDelegated = false; }
                current.hardwareOperationGate.Release();
            }
        }

        private async Task EnterHardwareOperationAsync(CancellationToken cancellationToken)
        {
            Task waitForHardware;
            lock (lifecycleSync)
            {
                ObjectDisposedException.ThrowIf(closing || disposed, this);
                if (fanStopDelegated) { throw new CapabilityUnavailableException("Ordinary hardware access is blocked by the fan guardian delegation."); }
                waitForHardware = hardwareOperationGate.WaitAsync(cancellationToken);
            }

            await waitForHardware.ConfigureAwait(false);
            try
            {
                ThrowIfClosingOrDisposed();
                lock (lifecycleSync)
                {
                    if (fanStopDelegated) { throw new CapabilityUnavailableException("Ordinary hardware access is blocked by the fan guardian delegation."); }
                }
            }
            catch
            {
                hardwareOperationGate.Release();
                throw;
            }
        }

        private void ThrowIfClosingOrDisposed()
        {
            lock (lifecycleSync)
            {
                ObjectDisposedException.ThrowIf(closing || disposed, this);
            }
        }

        private static void ThrowReadOpenFailure(
            HidSessionFailureKind? failure,
            CancellationToken cancellationToken,
            HidSessionFailureDiagnostic? diagnostic = null)
        {
            switch (failure)
            {
                case HidSessionFailureKind.Canceled when cancellationToken.IsCancellationRequested:
                case HidSessionFailureKind.QueuedCanceled when cancellationToken.IsCancellationRequested:
                    throw new OperationCanceledException(cancellationToken);
                case HidSessionFailureKind.Timeout:
                    throw new TimeoutException("Battery state query timed out.");
                case HidSessionFailureKind.IdentityBlocked:
                    throw new FailClosedDeviceException(
                        "Battery state query was blocked by exact device identity verification.");
                default:
                    throw new NativeDeviceReadException(
                        failure ?? HidSessionFailureKind.NativeIoFailure, diagnostic, null);
            }
        }

        private static BladeWriteException MapWriteOpenFailure(
            HidSessionFailureKind? failure,
            HidSessionFailureDiagnostic? diagnostic = null)
        {
            WriteSubmissionState submissionState = failure is
                HidSessionFailureKind.Timeout
                or HidSessionFailureKind.Poisoned
                or HidSessionFailureKind.Disposed
                ? WriteSubmissionState.Indeterminate
                : WriteSubmissionState.KnownNotApplied;
            return new BladeWriteException(
                submissionState,
                submissionState == WriteSubmissionState.KnownNotApplied
                    ? "The hardware write was blocked before submission."
                    : "The hardware write could not establish an unambiguous verified session.")
            {
                Diagnostic = diagnostic,
            };
        }

        private static Task RejectProductionWrite(string message) => Task.FromException(
            new CapabilityUnavailableException(message));

        private sealed class FailClosedDeviceException(string message) : Exception(message);
    }

    private sealed class UnavailableProductionLightingFactory : IProductionLightingPortFactory
    {
        internal static UnavailableProductionLightingFactory Instance { get; } = new();

        public DeviceCapabilities Capabilities => DeviceCapabilities.Unavailable();

        public Task<HidSessionResult<IProductionLightingPort>> OpenAsync(
            CancellationToken cancellationToken) => Task.FromResult(
                new HidSessionResult<IProductionLightingPort>(
                    null,
                    cancellationToken.IsCancellationRequested
                        ? HidSessionFailureKind.Canceled
                        : HidSessionFailureKind.IdentityBlocked));
    }
}
