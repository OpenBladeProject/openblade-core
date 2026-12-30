//! The power source whose saved preferences the Agent and the Service's
//! cooling pad follow (managed `PowerSourcePolicy.ProfileSource`).
use super::Snapshot;
use serde_json::Value;

/// Managed `PowerSource` wire values.
const PLUGGED_IN: i32 = 0;
const EXTERNAL_UNKNOWN: i32 = 3;
/// Managed `DeviceObservationReason` wire values.
const NONE: i64 = 0;
const RETAINED_POWER_SOURCE: i64 = 3;
/// Managed `SessionControlAccess.Active`.
const ACTIVE: i32 = 0;

impl Snapshot {
    /// The classified source as it is. An unknown source, or one the Service
    /// only retained, cannot name a charger: it selects the plugged-in
    /// preferences only while Windows confirms external power on a verified,
    /// writable device under active control, and `ExternalUnknown` otherwise.
    /// It selects saved preferences, never a firmware power class.
    // The Service's cooling pad passes its own blocks.
    #[cfg_attr(feature = "service-cooling-pad-v1", allow(dead_code))]
    pub(crate) fn profile_power_source(&self) -> i32 {
        self.profile_power_source_unless(self.writes_blocked)
    }

    /// `profile_power_source` with `blocked` as managed's `WritesBlocked`.
    pub(super) fn profile_power_source_unless(&self, blocked: bool) -> i32 {
        let member = |name: &str| self.feature_fields.get(name);
        // Managed's default for an absent reason. A value of another kind
        // confirms no external power. A classified source is returned all the
        // same, and refusing such a status is each reader's own.
        let reason = member("observationReason").map_or(Some(NONE), Value::as_i64);
        if self.active_power_source != EXTERNAL_UNKNOWN && reason != Some(RETAINED_POWER_SOURCE) {
            return self.active_power_source;
        }
        let confirmed = member("externalPowerPresent") == Some(&Value::Bool(true))
            && self.device_verified
            && !blocked
            && self.control_access == ACTIVE
            && matches!(reason, Some(NONE | RETAINED_POWER_SOURCE));
        if confirmed {
            PLUGGED_IN
        } else {
            EXTERNAL_UNKNOWN
        }
    }
}
