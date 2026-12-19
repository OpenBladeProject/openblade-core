//! When managed `ServiceReactiveLightingLoop` runs `ResetFunctionPInput`,
//! which among other work assumes the shared Fn observation released. Each
//! Agent role that shares the Fn observer keeps one [`Resets`] and releases
//! Fn whenever it says managed would, so the releases do not depend on which
//! roles run.
//!
//! Managed `ApplyAuthoritativeStatus` resets for one status when:
//! - its control access or power source differs from the previous status's;
//! - the default Fn layer's input admission (`IsBlade18FnInputAdmitted`) or
//!   the verified model's Fn-layer profile changed;
//! - it is unverified (`SetDriverModeUnknown`);
//! - it is verified, its model's keyboard Driver mode owns the function row,
//!   Driver mode was confirmed active before it, and it does not confirm
//!   Driver mode active now (`SetDriverModeConfirmed(false)` or
//!   `SetDriverModeUnknown` with `resetInput`). The layer reads the keyboard
//!   through its own hook, so later statuses without Driver mode, and Driver
//!   mode changes on any other model, do not reset.
//!
//! A Driver-mode reset withdraws the layer's admission after the status
//! granted it, so the next admitted status resets once more. A reconnect, a
//! failed status read and a stop always reset (`InvalidateBlade18FnInput`)
//! and forget Driver mode.
//!
//! Every admitted model has a Fn-layer profile and the Service verifies only
//! admitted models, so every verified status names a profile here. Profiles
//! are told apart only for the two Driver-mode models (RZ09-0581 and
//! RZ09-0528); the Agent's Fn readers serve no other model.

use crate::function_row::Device;

/// Managed `SessionControlAccess.Active`.
const CONTROL_ACTIVE: i32 = 0;
/// Managed `PowerSource` wire values.
const PLUGGED_IN: i32 = 0;
const USB_C: i32 = 2;
const EXTERNAL_UNKNOWN: i32 = 3;
/// Managed `DeviceObservationReason.RetainedPowerSource`.
const RETAINED_POWER_SOURCE: i64 = 3;

/// The models whose keyboard Driver mode owns the function row (managed
/// `SynapseDefaultFnLayerProfile.DriverModeOwnsFunctionRow`).
const DRIVER_MODE_MODELS: [(&str, Device); 2] = [
    ("RZ09-0581", Device::Rz09_0581),
    ("RZ09-0528", Device::Rz09_0528),
];

/// Managed `SynapseDefaultFnLayerCatalog.Find` of a verified model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Profile {
    /// Keyboard Driver mode owns this model's function row.
    DriverMode(Device),
    /// Any other admitted model's profile.
    Layer,
}

impl Profile {
    /// The profile of a verified model number, matched as managed
    /// `RazerBladeModelCatalog.Find` matches it: trimmed, ASCII
    /// case-insensitive, by prefix.
    #[must_use]
    pub fn of(model_number: Option<&str>) -> Self {
        let model = model_number.map_or("", str::trim).as_bytes();
        DRIVER_MODE_MODELS
            .iter()
            .find(|(name, _)| {
                model
                    .get(..name.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(name.as_bytes()))
            })
            .map_or(Self::Layer, |(_, device)| Self::DriverMode(*device))
    }
}

/// The status members the resets read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status {
    /// The verified model's profile; none for an unverified status.
    pub profile: Option<Profile>,
    pub writes_blocked: bool,
    pub control_access: i32,
    pub active_power_source: i32,
    pub observation_reason: Option<i64>,
    pub external_power_present: bool,
    /// `keyboardDriverModeActive`, only a JSON boolean.
    pub driver_mode_active: Option<bool>,
}

impl Status {
    /// Managed `IsBlade18FnInputAdmitted(status)`.
    fn admits_layer_input(&self) -> bool {
        let classified = self.active_power_source != EXTERNAL_UNKNOWN
            && self.observation_reason != Some(RETAINED_POWER_SOURCE)
            && (PLUGGED_IN..=USB_C).contains(&self.active_power_source);
        self.profile.is_some()
            && !self.writes_blocked
            && self.control_access == CONTROL_ACTIVE
            && (classified || self.external_power_present)
    }
}

/// Managed `KeyboardDriverModeKnowledge`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Knowledge {
    #[default]
    Unknown,
    Inactive,
    Active,
}

/// The loop's state that decides its resets. A fresh one is the loop before
/// its first status.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Resets {
    /// The previous status's control access and power source.
    previous: Option<(i32, i32)>,
    /// Managed `blade18FnInputAdmitted`.
    admitted: bool,
    /// Managed `defaultFnLayerProfile`.
    profile: Option<Profile>,
    /// Managed `driverModeKnowledge`.
    knowledge: Knowledge,
}

impl Resets {
    /// One authoritative status: whether managed resets at least once.
    pub fn status(&mut self, status: &Status) -> bool {
        let admitted = status.admits_layer_input();
        let key = (status.control_access, status.active_power_source);
        let changed = self.previous != Some(key)
            || admitted != self.admitted
            || status.profile != self.profile;
        let driver_mode_reset = match status.profile {
            None => true,
            Some(Profile::DriverMode(_)) => {
                self.knowledge == Knowledge::Active && status.driver_mode_active != Some(true)
            }
            Some(Profile::Layer) => false,
        };
        self.previous = Some(key);
        self.profile = status.profile;
        self.knowledge = match (status.profile, status.driver_mode_active) {
            (Some(_), Some(true)) => Knowledge::Active,
            (Some(_), Some(false)) => Knowledge::Inactive,
            _ => Knowledge::Unknown,
        };
        self.admitted = admitted && !driver_mode_reset;
        changed || driver_mode_reset
    }

    /// Managed `blade18FnInputAdmitted` after the last status: the layer's
    /// input admission, withdrawn by a Driver-mode reset and an interruption
    /// until the next status grants it.
    #[must_use]
    pub const fn admitted(&self) -> bool {
        self.admitted
    }

    /// A reconnect, a failed status read or a stop, after which managed has
    /// reset: it withdraws the admission and forgets Driver mode.
    pub fn interrupt(&mut self) {
        self.admitted = false;
        self.knowledge = Knowledge::Unknown;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(driver_mode_active: Option<bool>) -> Status {
        Status {
            profile: Some(Profile::DriverMode(Device::Rz09_0581)),
            writes_blocked: false,
            control_access: CONTROL_ACTIVE,
            active_power_source: PLUGGED_IN,
            observation_reason: None,
            external_power_present: false,
            driver_mode_active,
        }
    }

    #[test]
    fn profiles_match_as_the_managed_catalog_does() {
        assert_eq!(
            Profile::of(Some(" rz09-0528 ")),
            Profile::DriverMode(Device::Rz09_0528)
        );
        assert_eq!(
            Profile::of(Some("RZ09-0581X")),
            Profile::DriverMode(Device::Rz09_0581)
        );
        assert_eq!(Profile::of(Some("RZ09-058")), Profile::Layer);
        assert_eq!(Profile::of(Some("RZ09-0484")), Profile::Layer);
        assert_eq!(Profile::of(None), Profile::Layer);
    }

    #[test]
    fn only_leaving_confirmed_driver_mode_resets_a_driver_mode_model() {
        let mut resets = Resets::default();
        assert!(resets.status(&status(Some(true))));
        assert!(!resets.status(&status(Some(true))));
        assert!(resets.admitted());
        // Leaving Driver mode resets and withdraws the admission once.
        assert!(resets.status(&status(Some(false))));
        assert!(!resets.admitted());
        assert!(resets.status(&status(Some(false))));
        assert!(resets.admitted());
        assert!(!resets.status(&status(None)));
        assert!(!resets.status(&status(Some(true))));
        assert!(resets.status(&status(None)));
    }

    #[test]
    fn an_interruption_forgets_driver_mode() {
        let mut resets = Resets::default();
        assert!(resets.status(&status(Some(true))));
        resets.interrupt();
        assert!(!resets.admitted());
        // The admission it withdrew returns with a reset; Driver mode was
        // unknown, so its absence resets nothing more.
        assert!(resets.status(&status(Some(false))));
        assert!(!resets.status(&status(Some(false))));
    }
}
