using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service;

// The only provider the runtime has while a set-aside hold stands. It forwards
// reads and settings kept in memory. Everything else ends here and never
// reaches the laptop, so a path that asks no other gate still cannot write.
// It deliberately implements none of the optional write interfaces.
internal sealed class SetAsideHeldDeviceProvider(IVerifiedBladeDeviceProvider inner) : IVerifiedBladeDeviceProvider
{
    private static readonly LightingRendererInvalidationResult NothingOwned =
        new(LightingRendererOwnershipState.None, DriverModeRestoreOutcome.NotOwned);
    private HeldDevice? held;

    public FirmwareCompatibilityStatus FirmwareCompatibility => inner.FirmwareCompatibility;
    public bool RequiresUntestedFirmwareOverride => inner.RequiresUntestedFirmwareOverride;
    public bool IsExperimentalDevice => inner.IsExperimentalDevice;
    public string? ExperimentalSupportSource => inner.ExperimentalSupportSource;
    public bool IsExperimentalWritesPaused => inner.IsExperimentalWritesPaused;
    public DeviceCapabilities? ExperimentalCapabilities => inner.ExperimentalCapabilities;
    public string? LaptopControlRecoveryIdentity => inner.LaptopControlRecoveryIdentity;
    public void SetAllowUntestedFirmware(bool enabled) => inner.SetAllowUntestedFirmware(enabled);
    public void SetLightingRefreshRate(LightingRefreshRate refreshRate) => inner.SetLightingRefreshRate(refreshRate);
    public void SetRecoveryWriteAdmission(Func<bool> admission) => inner.SetRecoveryWriteAdmission(admission);
    public void SetBatterySaverFanStopContext(bool readbackRequested, Func<bool>? writeAdmission) =>
        inner.SetBatterySaverFanStopContext(readbackRequested, writeAdmission);
    public DiagnosticExperimentalSupport GetExperimentalSupportDiagnostics() => inner.GetExperimentalSupportDiagnostics();
    public DiagnosticDeviceVerification GetCachedDeviceVerificationDiagnostics() => inner.GetCachedDeviceVerificationDiagnostics();
    // The user's own request, and it only reads. A doubtful Set fans to
    // Automatic pauses these models, so refusing it would leave no way on.
    public Task<ConfirmedDeviceState> ResumeExperimentalWritesAsync(Func<ConfirmedDeviceState, bool> acceptObservedState,
        Func<bool> stillAuthorized, CancellationToken cancellationToken) =>
        inner.ResumeExperimentalWritesAsync(acceptObservedState, stillAuthorized, cancellationToken);

    public bool TryGetVerifiedDevice(out IBladeDevice device) => Hold(inner.TryGetVerifiedDevice(out device), ref device);
    public bool TryGetRecentlyVerifiedReadOnlyDevice(out IBladeDevice device) =>
        Hold(inner.TryGetRecentlyVerifiedReadOnlyDevice(out device), ref device);

    // Nothing is owned while the hold stands, so these have nothing to do.
    public bool TryGetOwnedKeyTriggeredLightingDevice(out IBladeDevice device) { device = null!; return false; }
    public bool TryGetOwnedAmbientLightingDevice(out IBladeDevice device) { device = null!; return false; }
    public Task<LightingRendererOwnershipState> RelinquishLightingRendererAsync(CancellationToken cancellationToken) =>
        Task.FromResult(LightingRendererOwnershipState.None);
    public Task<LightingLowPowerOffResult?> TurnOffRetainedLightingForLowPowerAsync(Func<bool> stillSuspending, CancellationToken cancellationToken) =>
        Task.FromResult<LightingLowPowerOffResult?>(null);
    public Task<bool?> ReleaseRetainedDriverModeForLowPowerAsync(Func<bool> stillSuspending, CancellationToken cancellationToken) =>
        Task.FromResult<bool?>(null);
    public Task<LightingRendererInvalidationResult> InvalidateLightingRendererAsync(CancellationToken cancellationToken) =>
        Task.FromResult(NothingOwned);
    public Task<LightingRendererInvalidationResult> InvalidateLightingRendererForLowPowerAsync(CancellationToken cancellationToken) =>
        Task.FromResult(NothingOwned);
    public Task<LightingRendererInvalidationResult> InvalidateLightingRendererForLowPowerAsync(Func<bool> stillRetiring, CancellationToken cancellationToken) =>
        Task.FromResult(NothingOwned);
    public Task<IDisposable> AcquireFanStopHardwareLeaseAsync(CancellationToken cancellationToken) =>
        Task.FromException<IDisposable>(new CapabilityUnavailableException(SetAsideHold.Message));

    // One wrapper for one device, so callers may compare devices as before.
    private bool Hold(bool available, ref IBladeDevice device)
    {
        if (!available) { return false; }
        HeldDevice? current = Volatile.Read(ref held);
        if (current is null || !ReferenceEquals(current.Inner, device))
        {
            current = new(device);
            Volatile.Write(ref held, current);
        }
        device = current;
        return true;
    }

    private sealed class HeldDevice(IBladeDevice inner) : IBladeDevice, IDeviceStateReadDiagnostics
    {
        internal IBladeDevice Inner => inner;
        public IReadOnlyList<string> StateReadRejections => (inner as IDeviceStateReadDiagnostics)?.StateReadRejections ?? [];

        public Task<DeviceCapabilities> ReadCapabilitiesAsync(CancellationToken cancellationToken) => inner.ReadCapabilitiesAsync(cancellationToken);
        public Task<ConfirmedDeviceState> ReadStateAsync(CancellationToken cancellationToken) => inner.ReadStateAsync(cancellationToken);
        public Task<ConfirmedDeviceState> ReadPerformanceFanStateAsync(CancellationToken cancellationToken) => inner.ReadPerformanceFanStateAsync(cancellationToken);
        public Task<ConfirmedDeviceState> ReadLightingStateAsync(CancellationToken cancellationToken) => inner.ReadLightingStateAsync(cancellationToken);
        public Task<PowerTransitionDeviceStateReadResult> ReadStateForPowerTransitionAsync(CancellationToken cancellationToken) => inner.ReadStateForPowerTransitionAsync(cancellationToken);
        public Task<FanRpmReadings?> ReadFanRpmAsync(CancellationToken cancellationToken) => inner.ReadFanRpmAsync(cancellationToken);
        public Task<AdapterPowerState> ReadAdapterPowerStateAsync(CancellationToken cancellationToken) => inner.ReadAdapterPowerStateAsync(cancellationToken);
        public Task<string?> ReadMcuVersionAsync(CancellationToken cancellationToken) => inner.ReadMcuVersionAsync(cancellationToken);
        public Task<Rz090581CapabilityDiagnostics?> ReadRz090581CapabilityDiagnosticsAsync(CancellationToken cancellationToken) => inner.ReadRz090581CapabilityDiagnosticsAsync(cancellationToken);
        public Task<DisplayModeReadout> ReadDisplayModesAsync(Func<bool> mayContinue, CancellationToken cancellationToken) => inner.ReadDisplayModesAsync(mayContinue, cancellationToken);
        public Task<bool?> ReadStartupAnimationAsync(CancellationToken cancellationToken) => inner.ReadStartupAnimationAsync(cancellationToken);
        public Task<FunctionKeyPrimaryMode?> ReadFunctionKeyPrimaryAsync(CancellationToken cancellationToken) => inner.ReadFunctionKeyPrimaryAsync(cancellationToken);
        public Task<bool?> ReadGamingModeAsync(CancellationToken cancellationToken) => inner.ReadGamingModeAsync(cancellationToken);
        public Task<bool?> ReadDriverModeAsync(CancellationToken cancellationToken) => inner.ReadDriverModeAsync(cancellationToken);
        public bool RequiresLightingRendererOwnership(LightingSettings settings) => inner.RequiresLightingRendererOwnership(settings);
        public Task<ConfirmedDeviceState> ReadIndependentLightingStateAsync(IndependentLightingSettings fields, CancellationToken cancellationToken) => inner.ReadIndependentLightingStateAsync(fields, cancellationToken);
        public Task<LightingRendererOwnershipState> ReadLightingRendererOwnershipAsync(CancellationToken cancellationToken) => inner.ReadLightingRendererOwnershipAsync(cancellationToken);

        public Task EnsureDriverModeAsync(CancellationToken cancellationToken) => Refuse();
        public Task<bool?> MaintainDriverModeAsync(CancellationToken cancellationToken) => Refuse<bool?>();
        public Task<bool?> ReleaseDriverModeAsync(CancellationToken cancellationToken) => Refuse<bool?>();
        public Task SetPerformanceAsync(PerformancePreset value, CancellationToken cancellationToken) => Refuse();
        public Task SetPerformanceAsync(PerformancePreset value, CustomPerformanceSettings? customPerformance, CancellationToken cancellationToken) => Refuse();
        public Task SetPerformanceAsync(PerformancePreset value, CustomPerformanceSettings? customPerformance, GpuClockOffsetSettings? gpuClockOffsets, CancellationToken cancellationToken) => Refuse();
        public Task SetHyperBoostAsync(bool enabled, PerformancePreset baseMode, CancellationToken cancellationToken) => Refuse();
        public Task SetGpuClockOffsetsAsync(GpuClockOffsetSettings value, CancellationToken cancellationToken) => Refuse();
        public Task SetFanModeAsync(FanMode value, CancellationToken cancellationToken) => Refuse();
        public Task SetFanControlAsync(FanControlSettings value, CancellationToken cancellationToken) => Refuse();
        public Task SetFanTargetsAsync(int fan1Rpm, int fan2Rpm, CancellationToken cancellationToken) => Refuse();
        public Task<(int Fan1Rpm, int Fan2Rpm)> SetCurveFanTargetsAsync(PerformancePreset expectedPerformance, int fan1Rpm, int fan2Rpm, CancellationToken cancellationToken) => Refuse<(int Fan1Rpm, int Fan2Rpm)>();
        public Task SetChargeLimitAsync(BatteryPolicy value, CancellationToken cancellationToken) => Refuse();
        public Task SetBatteryProtectionOffAsync(CancellationToken cancellationToken) => Refuse();
        public Task SetTemporaryFullChargeAsync(bool enabled, CancellationToken cancellationToken) => Refuse();
        public Task ClearLocalDimmingAsync(CancellationToken cancellationToken) => Refuse();
        public Task SetLightingAsync(LightingSettings value, CancellationToken cancellationToken) => Refuse();
        public Task SetIndependentLightingAsync(IndependentLightingSettings value, CancellationToken cancellationToken) => Refuse();
        public Task SetLightingRefreshRateAsync(LightingRefreshRate refreshRate, CancellationToken cancellationToken) => Refuse();
        public Task<byte> StepKeyboardBrightnessAsync(KeyboardBrightnessDirection direction, CancellationToken cancellationToken) => Refuse<byte>();
        public Task ApplyOneShotLaptopControlAsync(ApplyOneShotLaptopControl value, CancellationToken cancellationToken) => Refuse();
        public Task PulseReactiveKeyAsync(ReactiveKeyPulse pulse, CancellationToken cancellationToken) => Refuse();
        public Task PushAmbientLightingFrameAsync(AmbientLightingFrame frame, CancellationToken cancellationToken) => Refuse();
        public Task PushUniformLightingFrameAsync(UniformLightingFrame frame, CancellationToken cancellationToken) => Refuse();
        public Task SetPlaybackMuteIndicatorAsync(bool muted, CancellationToken cancellationToken) => Refuse();

        private static Task Refuse() => Refuse<bool>();
        private static Task<T> Refuse<T>() =>
            Task.FromException<T>(new BladeWriteException(WriteSubmissionState.KnownNotApplied, SetAsideHold.Message));
    }
}
