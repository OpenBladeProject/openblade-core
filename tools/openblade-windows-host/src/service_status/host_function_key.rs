//! Whether the Service leaves `FunctionKeyPrimary` to the host, and the mode
//! the host then applies: the RZ09-0484, whose firmware has no such setting,
//! so its status never carries one.
use openblade_domain::function_row::PrimaryMode;
use serde_json::{Map, Value};

use super::Snapshot;

/// Managed `OneShotLaptopControl.FunctionKeyPrimary`.
const FUNCTION_KEY_PRIMARY: i64 = 1;
/// Managed `PowerSource` wire values.
const PLUGGED_IN: i32 = 0;
const BATTERY: i32 = 1;
const USB_C: i32 = 2;
/// Managed `DeviceObservationReason.RetainedPowerSource`.
const RETAINED_POWER_SOURCE: i64 = 3;

/// Managed `FunctionKeyPrimaryMode`.
fn mode(value: Option<&Value>) -> Option<PrimaryMode> {
    match value?.as_i64()? {
        0 => Some(PrimaryMode::FunctionKeys),
        1 => Some(PrimaryMode::MultimediaKeys),
        _ => None,
    }
}

/// Managed `LaptopBehaviorProfileSettings.IsConfigured`.
fn configured(behavior: &Map<String, Value>) -> bool {
    [
        "startupAnimationEnabled",
        "functionKeyPrimary",
        "gamingModeEnabled",
        "gamingModeKeyPolicy",
    ]
    .iter()
    .any(|member| behavior.get(*member).is_some_and(|value| !value.is_null()))
}

impl Snapshot {
    /// The effective primary mode where the capabilities' host-managed
    /// controls name `FunctionKeyPrimary`, in managed's order
    /// (`ServiceReactiveLightingLoop.ApplyAuthoritativeStatus`): the
    /// status's, the active profile's, then function keys. None where the
    /// Service does not leave the control to the host, and in an unverified
    /// status.
    pub(crate) fn host_function_key_primary(&self) -> Option<PrimaryMode> {
        let hosted = self
            .capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.get("hostManagedLaptopControls"))
            .and_then(Value::as_array)
            .is_some_and(|controls| {
                controls
                    .iter()
                    .any(|control| control.as_i64() == Some(FUNCTION_KEY_PRIMARY))
            });
        (self.device_verified && hosted).then(|| {
            self.function_key_primary()
                .or_else(|| self.profile_function_key_primary())
                .unwrap_or(PrimaryMode::FunctionKeys)
        })
    }

    /// Managed `PowerSourcePolicy.ProfileLaptopBehavior`'s primary mode: the
    /// effective laptop behavior, which carries an application profile's
    /// override, or the profile of the source whose preferences apply when
    /// that is not configured or the source is not classified. No override
    /// changes this member there. None where no profile applies.
    fn profile_function_key_primary(&self) -> Option<PrimaryMode> {
        let source = self.profile_power_source();
        let profile = match source {
            PLUGGED_IN => &self.profiles.plugged_in,
            BATTERY => &self.profiles.battery,
            USB_C => &self.profiles.usb_c,
            _ => return None,
        };
        // The Service's effective behavior may still be the last classified
        // source's while Windows only reports external power.
        let classified = self.active_power_source == source
            && self
                .feature_fields
                .get("observationReason")
                .and_then(Value::as_i64)
                != Some(RETAINED_POWER_SOURCE);
        let behavior = self
            .feature_fields
            .get("effectiveLaptopBehavior")
            .and_then(Value::as_object)
            .filter(|behavior| classified && configured(behavior))
            .or_else(|| {
                profile
                    .feature_fields
                    .get("laptopBehavior")
                    .and_then(Value::as_object)
            })?;
        mode(behavior.get("functionKeyPrimary"))
    }
}
