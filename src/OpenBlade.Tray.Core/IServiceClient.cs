using OpenBlade.Contracts;

namespace OpenBlade.Tray;

public abstract record ServiceWatchUpdate
{
    private ServiceWatchUpdate()
    {
    }

    public sealed record Connected(ServiceStatusSnapshot Status) : ServiceWatchUpdate
    {
        public bool SubscriptionOpened { get; init; }
    }

    public sealed record Reconnecting : ServiceWatchUpdate;
}

public interface IServiceStatusWatcher
{
    IAsyncEnumerable<ServiceWatchUpdate> WatchStatusAsync(CancellationToken token);
}

public interface IServiceClient : IServiceStatusWatcher
{
    Task<ControlOperationResult> ReportSessionPowerTransitionAsync(
        ReportSessionPowerTransitionRequest request,
        CancellationToken token) => Task.FromResult(
            new ControlOperationResult(
                ControlOperationStatus.Blocked,
                "Session power transition reporting is unavailable."));

    Task<ControlOperationResult> ReportApplicationContextAsync(
        ReportApplicationContextRequest request,
        CancellationToken token) => Task.FromResult(
            new ControlOperationResult(
                ControlOperationStatus.Blocked,
                "Application profile reporting is unavailable."));

    Task<ControlOperationResult> ReportWindowsDynamicLightingAdvisoryAsync(
        ReportWindowsDynamicLightingAdvisoryRequest request,
        CancellationToken token) => Task.FromResult(
            new ControlOperationResult(
                ControlOperationStatus.Blocked,
                "Windows Dynamic Lighting reporting is unavailable."));

    Task<ServiceStatusSnapshot> GetStatusAsync(CancellationToken token);

    Task<ServiceStatusSnapshot> ReadCoolingPadStatusAsync(CancellationToken token) => GetStatusAsync(token);
    Task<ControlOperationResult> SetCoolingPadSettingsAsync(CoolingPadSettings settings, CancellationToken token) =>
        Task.FromResult(new ControlOperationResult(ControlOperationStatus.Blocked, "Cooling-pad control is unavailable."));
    Task<ControlOperationResult> ReleaseCoolingPadControlAsync(CancellationToken token) =>
        Task.FromResult(new ControlOperationResult(ControlOperationStatus.Blocked, "Cooling-pad control is unavailable."));

    Task<ControlOperationResult> ReadDiscreteGpuBlockAsync(CancellationToken token) =>
        Task.FromResult(new ControlOperationResult(ControlOperationStatus.Blocked, "The GPU block is unavailable."));
    Task<ControlOperationResult> SetDiscreteGpuBlockAsync(DiscreteGpuBlockSettings settings, CancellationToken token) =>
        Task.FromResult(new ControlOperationResult(ControlOperationStatus.Blocked, "The GPU block is unavailable."));

    Task<ServiceStatusSnapshot> ObserveStateAsync(
        bool includeLiveReadings,
        CancellationToken cancellationToken);

    Task<ServiceStatusSnapshot> ObserveStateAsync(
        LiveReadingSensors requestedLiveReadings,
        CancellationToken cancellationToken);

    Task<DiagnosticArchive> ExportDiagnosticsAsync(
        bool liveReadingsEnabled,
        CancellationToken token);

    Task<ControlOperationResult> UpdateProfilesAsync(
        ProfileSet profiles,
        CancellationToken token);

    Task<ControlOperationResult> SetPerformanceOverrideAsync(
        ManualOverride<PerformancePreset>? value,
        CancellationToken token);

    Task<ControlOperationResult> SetPerformanceConfigurationOverrideAsync(
        PerformanceOverride? value,
        CancellationToken token);

    Task<ControlOperationResult> SetCpuTuningAsync(CpuTuningTarget target,
        CpuTuningSettings settings, CancellationToken token) => Task.FromResult(
            new ControlOperationResult(ControlOperationStatus.Blocked, "CPU tuning is unavailable."));

    Task<ControlOperationResult> ObserveCpuTuningAsync(bool useInstalledBackend,
        CancellationToken token) => Task.FromResult(
            new ControlOperationResult(ControlOperationStatus.Blocked, "CPU tuning inspection is unavailable."));

    Task<ControlOperationResult> RestoreCpuTuningAsync(CpuTuningTarget target,
        CancellationToken token) => Task.FromResult(
            new ControlOperationResult(ControlOperationStatus.Blocked, "CPU tuning restoration is unavailable."));
    Task<ControlOperationResult> SetGpuClockTuningAsync(
        GpuClockTuningSettings value,
        OverrideLifetime lifetime,
        CancellationToken token) => Task.FromResult(
            new ControlOperationResult(
                ControlOperationStatus.Blocked,
                "GPU clock tuning control is unavailable."));

    Task<ControlOperationResult> SetHyperBoostAsync(
        bool enabled,
        CancellationToken token) => Task.FromResult(
            new ControlOperationResult(
                ControlOperationStatus.Blocked,
                "HyperBoost control is unavailable."));

    Task<ControlOperationResult> CyclePerformanceShortcutAsync(
        PerformanceShortcutSource source,
        CancellationToken token);

    Task<ControlOperationResult> SetPerformanceShortcutPreviewAsync(
        Guid sessionId,
        long generation,
        PerformancePreset? preset,
        CancellationToken token);

    Task<ControlOperationResult> SetFanOverrideAsync(
        ManualOverride<FanMode>? value,
        CancellationToken token);

    Task<ControlOperationResult> SetFanControlOverrideAsync(
        ManualOverride<FanMode>? value,
        FanControlSettings? settings,
        CancellationToken token);

    Task<ControlOperationResult> SetBatterySaverFanStopAsync(bool enabled, CancellationToken token) =>
        throw new NotSupportedException();

    Task<ControlOperationResult> SetFanStopSettingsAsync(FanStopSettings settings, CancellationToken token) =>
        throw new NotSupportedException();

    Task<ControlOperationResult> ResumeAutomaticFanStopAsync(CancellationToken token) =>
        throw new NotSupportedException();

    Task<ControlOperationResult> SetFanStopModeAsync(FanStopMode mode, CancellationToken token) =>
        throw new NotSupportedException();

    Task<ControlOperationResult> SetLightingOverrideAsync(
        ManualOverride<LightingSettings>? value,
        CancellationToken token);

    Task<ControlOperationResult> SetIndependentLightingOverrideAsync(
        ManualOverride<IndependentLightingSettings>? value,
        CancellationToken token) => Task.FromResult(new ControlOperationResult(
            ControlOperationStatus.Blocked, "Independent lighting controls are unavailable."));

    Task<ControlOperationResult> StepKeyboardBrightnessAsync(
        KeyboardBrightnessDirection direction,
        OverrideLifetime lifetime,
        CancellationToken token);

    Task<ControlOperationResult> SetDisplayBrightnessHidUsageAsync(
        DisplayBrightnessHidUsage usage,
        CancellationToken token);

    Task<ControlOperationResult> SetKeyboardLightingControlModeAsync(
        KeyboardLightingControlMode mode,
        CancellationToken token);

    Task<ControlOperationResult> SetExternalLightingOverridePolicyAsync(
        bool enabled,
        CancellationToken token);

    Task<ControlOperationResult> SetThermalControlPolicyAsync(
        ThermalControlPolicy policy,
        CancellationToken token) => Task.FromResult(
            new ControlOperationResult(
                ControlOperationStatus.Blocked,
                "Thermal control policy is unavailable."));

    Task<ControlOperationResult> AcknowledgeThermalPolicyUpgradeDisclosureAsync(
        CancellationToken token) => Task.FromResult(
            new ControlOperationResult(
                ControlOperationStatus.Blocked,
                "Thermal control policy disclosure is unavailable."));

    Task<ControlOperationResult> SetLightingRefreshRateAsync(
        LightingRefreshRate refreshRate,
        CancellationToken token);

    Task<ControlOperationResult> SetFirmwareCompatibilityOverrideAsync(
        bool enabled,
        CancellationToken token);

    Task<ControlOperationResult> ResumeExperimentalWritesAsync(
        CancellationToken token) => Task.FromResult(
            new ControlOperationResult(
                ControlOperationStatus.Blocked,
                "Experimental writes cannot be resumed."));

    Task<ControlOperationResult> ReapplyChangedSettingsAsync(CancellationToken token);

    Task<ControlOperationResult> RecoverHyperBoostRestoreAsync(CancellationToken token);

    Task<ControlOperationResult> SetLightingSuppressionAsync(
        LightingSuppressionReason reason,
        bool suppressed,
        CancellationToken token);

    Task<ControlOperationResult> PulseReactiveKeyAsync(
        ReactiveKeyPulse pulse,
        CancellationToken token);

    Task<ControlOperationResult> PushAmbientLightingFrameAsync(
        AmbientLightingFrame frame,
        CancellationToken token);

    Task<ControlOperationResult> PushUniformLightingFrameAsync(
        UniformLightingFrame frame,
        CancellationToken token) => Task.FromResult(new ControlOperationResult(
            ControlOperationStatus.Blocked,
            "Uniform host-rendered lighting is unavailable."));

    Task<ControlOperationResult> SetPlaybackMuteIndicatorAsync(
        bool muted,
        CancellationToken token);

    Task<ControlOperationResult> SetBatteryPolicyAsync(
        BatteryPolicy value,
        CancellationToken token);

    Task<ControlOperationResult> SetBatteryProtectionAsync(
        bool enabled,
        CancellationToken token);

    Task<ControlOperationResult> SetFullChargeOverrideAsync(
        bool enabled,
        CancellationToken token);

    Task<ControlOperationResult> ApplyOneShotLaptopControlAsync(
        ApplyOneShotLaptopControl value,
        CancellationToken token);

    Task<ControlOperationResult> ClearLocalDimmingAsync(CancellationToken token) =>
        Task.FromResult(new ControlOperationResult(
            ControlOperationStatus.Blocked,
            "Local dimming can't be turned off right now."));

    Task<ControlOperationResult> ShutdownOpenBladeAsync(CancellationToken token);

}
