//! The status members managed `ServiceLightingIdlePolicyLoop` reads, borrowed
//! as the Service published them: the active power source, why it was last
//! observed and each profile's `lightingPowerPolicy`. The Agent's lighting
//! suppression role decodes them; nothing else reads them through this view.
use super::Snapshot;
use serde_json::Value;

/// `Snapshot::lighting_idle`: borrowed raw status members.
pub(crate) struct LightingIdleFields<'a> {
    /// Managed `PowerSource`, already bounded to 0..=3 by `verify`.
    pub(crate) active_power_source: i32,
    pub(crate) observation_reason: Option<&'a Value>,
    /// The `lightingPowerPolicy` of the PluggedIn, Battery and UsbC profiles,
    /// indexed by their `PowerSource` wire values 0, 1 and 2.
    pub(crate) policies: [Option<&'a Value>; 3],
}

impl Snapshot {
    pub(crate) fn lighting_idle(&self) -> LightingIdleFields<'_> {
        LightingIdleFields {
            active_power_source: self.profile_power_source(),
            observation_reason: self.feature_fields.get("observationReason"),
            policies: [
                policy(&self.profiles.plugged_in),
                policy(&self.profiles.battery),
                policy(&self.profiles.usb_c),
            ],
        }
    }
}

fn policy(profile: &super::PowerProfile) -> Option<&Value> {
    profile.feature_fields.get("lightingPowerPolicy")
}
