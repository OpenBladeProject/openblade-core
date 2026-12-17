//! The status members the Agent's performance-shortcut role reads (managed
//! `ServiceReactiveLightingLoop`'s `BeginPerformanceShortcut`,
//! `CreatePerformanceShortcutOverride`, `PerformanceShortcutReadbackMatches`
//! and its input admission), borrowed as the Service published them. The
//! role decodes them; nothing else reads them through this view.
use super::Snapshot;
use serde_json::{Map, Value};

/// `Snapshot::performance_shortcut`: borrowed raw status members.
pub(crate) struct PerformanceShortcutFields<'a> {
    pub(crate) device_verified: bool,
    pub(crate) writes_blocked: bool,
    pub(crate) active_power_source: i32,
    pub(crate) control_access: i32,
    pub(crate) external_changes: &'a [i32],
    /// `desiredState.performance.value`.
    pub(crate) desired_performance: i32,
    pub(crate) confirmed_state: Option<&'a Map<String, Value>>,
    pub(crate) capabilities: Option<&'a Map<String, Value>>,
    pub(crate) performance_override: Option<&'a Map<String, Value>>,
    /// Every other top-level member: `observationReason`,
    /// `externalPowerPresent`, `hyperBoostRestorePending` and
    /// `unconfirmedWrites` among them.
    pub(crate) members: &'a Map<String, Value>,
    /// `customPerformance` of the PluggedIn, Battery and UsbC profiles, in
    /// managed `PowerSource` order.
    pub(crate) profile_custom: [Option<&'a Value>; 3],
    /// The verified laptop's `firmware.modelNumber`.
    pub(crate) model_number: Option<&'a str>,
    /// Managed `KeyboardDriverModeActive` of a verified status.
    pub(crate) keyboard_driver_mode_active: Option<bool>,
}

impl Snapshot {
    pub(crate) fn performance_shortcut(&self) -> PerformanceShortcutFields<'_> {
        let profiles = &self.profiles;
        PerformanceShortcutFields {
            device_verified: self.device_verified,
            writes_blocked: self.writes_blocked,
            active_power_source: self.active_power_source,
            control_access: self.control_access,
            external_changes: &self.external_changes,
            desired_performance: self.desired_state.performance.value,
            confirmed_state: self.confirmed_state.as_deref(),
            capabilities: self.capabilities.as_deref(),
            performance_override: self.performance_override.as_deref(),
            members: &self.feature_fields,
            profile_custom: [&profiles.plugged_in, &profiles.battery, &profiles.usb_c]
                .map(|profile| profile.feature_fields.get("customPerformance")),
            model_number: self.verified_model_number(),
            keyboard_driver_mode_active: self.keyboard_driver_mode_active(),
        }
    }
}
