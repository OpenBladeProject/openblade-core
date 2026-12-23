using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

public readonly record struct ProductionPerformanceFanState(
    PerformancePreset? Performance,
    FanMode? Fans)
{
    public bool HyperBoostActive { get; init; }

    public CustomPerformanceSettings? CustomPerformance { get; init; }

    /// <summary>The active Custom levels when this model does not offer them.</summary>
    public UnofferedCustomPerformance? UnofferedCustomPerformance { get; init; }
}

public interface IProductionBatteryPort : IAsyncDisposable
{
    DeviceCapabilities Capabilities { get; }

    bool SupportsProtectionQuery => true;

    bool SupportsTemporaryFullChargeQuery { get; }

    bool SupportsMcuVersionQuery => false;

    bool SupportsStartupAnimationQuery => false;

    bool SupportsFunctionKeyPrimaryQuery => false;

    bool SupportsGamingModeQuery => false;

    bool SupportsRz090581CapabilityDiagnosticsQuery => false;

    /// <summary>The exact backend reads the local dimming bit for a confirmed mini-LED panel.</summary>
    bool SupportsLocalDimmingQuery => false;

    Task<ConfirmedBatteryState> QueryProtectionAsync(CancellationToken cancellationToken);

    Task<bool?> QueryTemporaryFullChargeAsync(CancellationToken cancellationToken);

    /// <summary>Returns the local dimming bit, or null when it could not be read.</summary>
    Task<bool?> QueryLocalDimmingAsync(CancellationToken cancellationToken) =>
        Task.FromResult<bool?>(null);

    /// <summary>Turns local dimming off once through the exact backend's guarded path.</summary>
    Task ClearLocalDimmingAsync(CancellationToken cancellationToken) =>
        Task.FromException(new CapabilityUnavailableException("Local dimming has no admitted Clear."));

    Task<ProductionPerformanceFanState> QueryPerformanceFanStateAsync(
        CancellationToken cancellationToken);

    Task<ProductionPerformanceFanState> QueryBatterySaverFanStopStateAsync(
        CancellationToken cancellationToken) => QueryPerformanceFanStateAsync(cancellationToken);

    void SetBatterySaverFanStopWriteAdmission(Func<bool>? admission) { }

    void RequireBatterySaverFanStopRestorationAdmission() { }

    Task ReleaseOwnedBatterySaverFanStopAsync(
        Func<bool> priorAuthorityAdmission, CancellationToken cancellationToken) =>
        Task.FromException(new NotSupportedException("Owned fan-stop release is not admitted by this backend."));

    Task<AdapterPowerState> QueryAdapterPowerStateAsync(
        CancellationToken cancellationToken);

    Task<string?> QueryMcuVersionAsync(CancellationToken cancellationToken) =>
        Task.FromResult<string?>(null);

    Task<bool?> QueryStartupAnimationAsync(CancellationToken cancellationToken) =>
        Task.FromResult<bool?>(null);

    Task<FunctionKeyPrimaryMode?> QueryFunctionKeyPrimaryAsync(
        CancellationToken cancellationToken) =>
        Task.FromResult<FunctionKeyPrimaryMode?>(null);

    Task<bool?> QueryGamingModeAsync(CancellationToken cancellationToken) =>
        Task.FromResult<bool?>(null);

    Task<Rz090581CapabilityDiagnostics?> QueryRz090581CapabilityDiagnosticsAsync(
        CancellationToken cancellationToken) =>
        Task.FromResult<Rz090581CapabilityDiagnostics?>(null);

    Task SetPerformanceAsync(
        PerformancePreset value,
        CancellationToken cancellationToken);

    Task SetHyperBoostAsync(bool enabled, CancellationToken cancellationToken) =>
        Task.FromException(new CapabilityUnavailableException(
            "HyperBoost control is unavailable."));

    Task SetHyperBoostAsync(
        bool enabled,
        PerformancePreset baseMode,
        CancellationToken cancellationToken) =>
        SetHyperBoostAsync(enabled, cancellationToken);

    // Submits only under the journaled cooling-pad path; an entry never selects the other path.
    Task SetHyperBoostAsync(
        bool enabled,
        PerformancePreset baseMode,
        bool requiresCoolingPad,
        CancellationToken cancellationToken) =>
        SetHyperBoostAsync(enabled, baseMode, cancellationToken);

    Task SetCustomPerformanceAsync(
        CustomPerformanceSettings value,
        CancellationToken cancellationToken);

    Task SetFanModeAsync(
        FanMode value,
        CancellationToken cancellationToken);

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

    Task SetChargeLimitAsync(int percent, CancellationToken cancellationToken);

    Task SetProtectionOffAsync(CancellationToken cancellationToken);

    Task SetTemporaryFullChargeAsync(bool enabled, CancellationToken cancellationToken);

    Task ApplyOneShotLaptopControlAsync(
        ApplyOneShotLaptopControl value,
        CancellationToken cancellationToken);
}

internal interface IPadlessHyperBoostLifecycleValidationPort
{
    Task EnablePadlessHyperBoostLifecycleValidationAsync(
        CancellationToken cancellationToken);
}

public interface IProductionBatteryPortFactory
{
    DeviceCapabilities Capabilities { get; }

    Task<HidSessionResult<IProductionBatteryPort>> OpenAsync(
        CancellationToken cancellationToken);
}
