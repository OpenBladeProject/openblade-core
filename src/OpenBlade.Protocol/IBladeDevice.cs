using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

public readonly record struct PowerTransitionDeviceStateReadResult(
    ConfirmedDeviceState State,
    bool LightingOffConfirmationUnavailable);

/// <summary>Optional read-only display modes. Null means unknown, never a default.</summary>
/// <param name="GpuMode">Firmware GPU mode.</param>
/// <param name="NativePanelMode">Firmware native panel mode.</param>
/// <param name="Complete">Every query of this model was answered, so a null value is not a failed read.</param>
public readonly record struct DisplayModeReadout(
    GpuModeReadout? GpuMode,
    NativePanelModeReadout? NativePanelMode,
    bool Complete);

public interface IBladeDevice
{
    Task<DeviceCapabilities> ReadCapabilitiesAsync(CancellationToken cancellationToken);

    Task<ConfirmedDeviceState> ReadStateAsync(CancellationToken cancellationToken);

    Task<ConfirmedDeviceState> ReadPerformanceFanStateAsync(
        CancellationToken cancellationToken) =>
        ReadStateAsync(cancellationToken);

    Task<ConfirmedDeviceState> ReadLightingStateAsync(
        CancellationToken cancellationToken) =>
        ReadStateAsync(cancellationToken);

    Task<PowerTransitionDeviceStateReadResult> ReadStateForPowerTransitionAsync(
        CancellationToken cancellationToken);

    Task<FanRpmReadings?> ReadFanRpmAsync(CancellationToken cancellationToken);

    Task<AdapterPowerState> ReadAdapterPowerStateAsync(
        CancellationToken cancellationToken);

    Task<string?> ReadMcuVersionAsync(CancellationToken cancellationToken) =>
        Task.FromResult<string?>(null);

    Task<Rz090581CapabilityDiagnostics?> ReadRz090581CapabilityDiagnosticsAsync(
        CancellationToken cancellationToken) =>
        Task.FromResult<Rz090581CapabilityDiagnostics?>(null);

    /// <summary>
    /// Reads the firmware GPU mode and native panel mode. There is no setter. No query
    /// starts once <paramref name="mayContinue"/> is false. A canceled read may return
    /// the values it already has.
    /// </summary>
    Task<DisplayModeReadout> ReadDisplayModesAsync(Func<bool> mayContinue, CancellationToken cancellationToken) =>
        Task.FromResult(default(DisplayModeReadout));

    Task<bool?> ReadStartupAnimationAsync(CancellationToken cancellationToken) =>
        Task.FromResult<bool?>(null);

    Task<FunctionKeyPrimaryMode?> ReadFunctionKeyPrimaryAsync(
        CancellationToken cancellationToken) =>
        Task.FromResult<FunctionKeyPrimaryMode?>(null);

    Task<bool?> ReadGamingModeAsync(CancellationToken cancellationToken) =>
        Task.FromResult<bool?>(null);

    Task EnsureDriverModeAsync(CancellationToken cancellationToken) =>
        Task.CompletedTask;

    Task<bool?> ReadDriverModeAsync(CancellationToken cancellationToken) =>
        Task.FromResult<bool?>(null);

    async Task<bool?> MaintainDriverModeAsync(CancellationToken cancellationToken)
    {
        await EnsureDriverModeAsync(cancellationToken).ConfigureAwait(false);
        return await ReadDriverModeAsync(cancellationToken).ConfigureAwait(false);
    }

    Task<bool?> ReleaseDriverModeAsync(CancellationToken cancellationToken) =>
        Task.FromResult<bool?>(null);

    Task SetPerformanceAsync(PerformancePreset value, CancellationToken cancellationToken);

    Task SetPerformanceAsync(
        PerformancePreset value,
        CustomPerformanceSettings? customPerformance,
        CancellationToken cancellationToken);

    Task SetPerformanceAsync(
        PerformancePreset value,
        CustomPerformanceSettings? customPerformance,
        GpuClockOffsetSettings? gpuClockOffsets,
        CancellationToken cancellationToken);

    Task SetHyperBoostAsync(
        bool enabled,
        PerformancePreset baseMode,
        CancellationToken cancellationToken) =>
        Task.FromException(new CapabilityUnavailableException(
            "HyperBoost is unavailable."));

    Task SetGpuClockOffsetsAsync(
        GpuClockOffsetSettings value,
        CancellationToken cancellationToken);

    Task SetFanModeAsync(FanMode value, CancellationToken cancellationToken);

    Task SetFanControlAsync(
        FanControlSettings value,
        CancellationToken cancellationToken);

    Task SetFanTargetsAsync(
        int fan1Rpm,
        int fan2Rpm,
        CancellationToken cancellationToken);

    /// <summary>Applies a curve sample once and returns the independently confirmed targets.</summary>
    async Task<(int Fan1Rpm, int Fan2Rpm)> SetCurveFanTargetsAsync(
        PerformancePreset expectedPerformance,
        int fan1Rpm,
        int fan2Rpm,
        CancellationToken cancellationToken)
    {
        await SetFanTargetsAsync(fan1Rpm, fan2Rpm, cancellationToken).ConfigureAwait(false);
        return (fan1Rpm, fan2Rpm);
    }

    Task SetChargeLimitAsync(BatteryPolicy value, CancellationToken cancellationToken);

    Task SetBatteryProtectionOffAsync(CancellationToken cancellationToken);

    Task SetTemporaryFullChargeAsync(bool enabled, CancellationToken cancellationToken);

    /// <summary>Turns display local dimming off once; there is no matching enable.</summary>
    Task ClearLocalDimmingAsync(CancellationToken cancellationToken) =>
        Task.FromException(new CapabilityUnavailableException("Local dimming has no admitted Clear."));

    /// <summary>Whether this backend needs a live host renderer for the selected setting.
    /// This describes implementation, not firmware readback or write admission.</summary>
    bool RequiresLightingRendererOwnership(LightingSettings settings) =>
        settings.Effect != LightingEffect.Off;

    Task SetLightingAsync(LightingSettings value, CancellationToken cancellationToken);

    Task<ConfirmedDeviceState> ReadIndependentLightingStateAsync(
        IndependentLightingSettings fields, CancellationToken cancellationToken) =>
        ReadLightingStateAsync(cancellationToken);

    Task SetIndependentLightingAsync(IndependentLightingSettings value, CancellationToken cancellationToken) =>
        Task.FromException(new CapabilityUnavailableException("Independent lighting controls are unavailable."));

    Task SetLightingRefreshRateAsync(
        LightingRefreshRate refreshRate,
        CancellationToken cancellationToken) =>
        Task.FromException(new NotSupportedException(
            "Selectable lighting refresh rates are unavailable."));

    Task<byte> StepKeyboardBrightnessAsync(
        KeyboardBrightnessDirection direction,
        CancellationToken cancellationToken);

    Task ApplyOneShotLaptopControlAsync(
        ApplyOneShotLaptopControl value,
        CancellationToken cancellationToken);

    Task<LightingRendererOwnershipState> ReadLightingRendererOwnershipAsync(
        CancellationToken cancellationToken) =>
        Task.FromResult(LightingRendererOwnershipState.None);

    Task PulseReactiveKeyAsync(
        ReactiveKeyPulse pulse,
        CancellationToken cancellationToken);

    Task PushAmbientLightingFrameAsync(
        AmbientLightingFrame frame,
        CancellationToken cancellationToken);

    Task PushUniformLightingFrameAsync(
        UniformLightingFrame frame,
        CancellationToken cancellationToken) =>
        Task.FromException(new CapabilityUnavailableException(
            "Uniform host-rendered lighting is unavailable."));

    Task SetPlaybackMuteIndicatorAsync(
        bool muted,
        CancellationToken cancellationToken);
}
