namespace OpenBlade.Contracts;

// What applying the saved settings changes on this laptop. The service writes by
// this rule and the app names by it, so the two cannot differ.
public static class SavedSettingsScope
{
    // Null: not known. Every supported laptop has performance modes and lighting, so
    // capabilities without them were not read and rule nothing out. Fans and charge
    // limits come from the same read as the performance modes.
    public static bool? Offers(DeviceCapabilities? capabilities, DeviceSubsystem subsystem) =>
        capabilities is not { PerformancePresets.Count: > 0 } ? null : subsystem switch
        {
            DeviceSubsystem.Performance => true,
            DeviceSubsystem.Fans => capabilities.FanModes.Count > 0,
            DeviceSubsystem.Battery => capabilities.ChargeLimits.Count > 0,
            DeviceSubsystem.Lighting => capabilities.LightingEffects.Count > 0
                || capabilities.SupportsIndependentLightingControls ? true : null,
            _ => throw new ArgumentOutOfRangeException(nameof(subsystem)),
        };

    // HyperBoost keeps the performance mode and the fans. Unknown activity counts as
    // active. Windows keeps the keyboard lighting that the user gave to it.
    public static bool KeepsCurrent(
        DeviceSubsystem subsystem, bool? hyperBoostActive, KeyboardLightingControlMode lightingControl) => subsystem switch
        {
            DeviceSubsystem.Performance or DeviceSubsystem.Fans => hyperBoostActive != false,
            DeviceSubsystem.Lighting => lightingControl == KeyboardLightingControlMode.WindowsDynamicLighting,
            _ => false,
        };

    public static bool Changes(ServiceStatusSnapshot status, DeviceSubsystem subsystem)
    {
        ArgumentNullException.ThrowIfNull(status);
        return Offers(status.Capabilities, subsystem) == true
            && !KeepsCurrent(subsystem, status.ConfirmedState?.HyperBoostActive, status.KeyboardLightingControlMode);
    }
}
