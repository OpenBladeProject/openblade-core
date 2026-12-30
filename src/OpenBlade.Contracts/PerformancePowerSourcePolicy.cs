namespace OpenBlade.Contracts;

/// <summary>Distinguishes confirmed external power from battery and unknown observations.</summary>
public static class PowerSourcePolicy
{
    // Selects saved preferences, not a firmware power classification. A retained
    // label cannot identify a charger; only current Windows presence can select AC.
    public static PowerSource ProfileSource(ServiceStatusSnapshot status)
    {
        if (status.ActivePowerSource != PowerSource.ExternalUnknown
            && status.ObservationReason != DeviceObservationReason.RetainedPowerSource)
        {
            return status.ActivePowerSource;
        }

        return status is
        {
            ExternalPowerPresent: true, DeviceVerified: true, WritesBlocked: false,
            ControlAccess: SessionControlAccess.Active,
            ObservationReason: DeviceObservationReason.None or DeviceObservationReason.RetainedPowerSource,
        } ? PowerSource.PluggedIn : PowerSource.ExternalUnknown;
    }

    // Host input preferences only. The service's effective behavior can still
    // belong to the last classified source when Windows has just reported AC.
    public static LaptopBehaviorProfileSettings ProfileLaptopBehavior(ServiceStatusSnapshot status)
    {
        PowerSource source = ProfileSource(status);
        if (source is not (PowerSource.PluggedIn or PowerSource.Battery or PowerSource.UsbC))
        {
            return LaptopBehaviorProfileSettings.Unconfigured();
        }

        LaptopBehaviorProfileSettings baseline = status.Profiles.ForPowerSource(source).EffectiveLaptopBehavior;
        if (status.ActivePowerSource != PowerSource.ExternalUnknown
            && status.ObservationReason != DeviceObservationReason.RetainedPowerSource)
        {
            return status.EffectiveLaptopBehavior is { IsConfigured: true } effective ? effective : baseline;
        }

        ApplicationPowerProfileOverride? application = status.ActiveApplicationProfileId is { } id
            ? status.Profiles.ApplicationProfiles.FirstOrDefault(profile => profile.Enabled && profile.Id == id)
                ?.Overrides.ForPowerSource(source)
            : null;
        return application is null ? baseline : baseline with
        {
            GamingModeEnabled = application.GamingModeEnabled ?? baseline.GamingModeEnabled,
            GamingModeKeyPolicy = application.GamingModeKeyPolicy ?? baseline.GamingModeKeyPolicy,
        };
    }

    public static bool IsExternal(PowerSource source) =>
        source is PowerSource.PluggedIn or PowerSource.UsbC;
}

/// <summary>Power-source eligibility; model capability admission remains independent.</summary>
public static class PerformancePowerSourcePolicy
{
    public static bool IsAllowed(PowerSource source, PerformancePreset preset) =>
        Enum.IsDefined(preset) && (PowerSourcePolicy.IsExternal(source)
            || source == PowerSource.Battery
                && preset is PerformancePreset.BatterySaver or PerformancePreset.BatteryBalanced);
}
