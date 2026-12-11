//! The `value` member of `applyOneShotLaptopControl`: managed
//! `ApplyOneShotLaptopControl`, and the laptop-control members of managed
//! `ServiceStatus` that a request's readback publishes.
use openblade_protocol::laptop_control::{FunctionKeyMode, Setting};
use serde::{Deserialize, Serialize};

/// Managed `OneShotLaptopControl.MicrophoneMuteIndicator`'s wire value.
pub(crate) const MICROPHONE_MUTE_INDICATOR: i32 = 3;

/// Managed `ApplyOneShotLaptopControl(Control, Enabled = null,
/// FunctionKeyMode = null)`: numeric `OneShotLaptopControl` and
/// `FunctionKeyPrimaryMode` wire values. `control` is required, the others
/// may be absent, as managed's constructor defaults them.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OneShotLaptopControl {
    pub(crate) control: i32,
    #[serde(default)]
    pub(crate) enabled: Option<bool>,
    #[serde(default)]
    pub(crate) function_key_mode: Option<i32>,
}

impl OneShotLaptopControl {
    /// Managed `IsWellFormed`: the startup animation, Gaming Mode and the
    /// microphone indicator need `enabled` and no mode; the function-key
    /// primary needs a defined mode and no `enabled`. `None` otherwise.
    pub(crate) fn setting(&self) -> Option<Setting> {
        match (self.control, self.enabled, self.function_key_mode) {
            (0, Some(enabled), None) => Some(Setting::StartupAnimation(enabled)),
            (1, None, Some(0)) => Some(Setting::FunctionKeyPrimary(FunctionKeyMode::FunctionKeys)),
            (1, None, Some(1)) => {
                Some(Setting::FunctionKeyPrimary(FunctionKeyMode::MultimediaKeys))
            }
            (2, Some(enabled), None) => Some(Setting::GamingMode(enabled)),
            (MICROPHONE_MUTE_INDICATOR, Some(enabled), None) => {
                Some(Setting::MicrophoneMuteIndicator(enabled))
            }
            _ => None,
        }
    }

    /// The wire value of a well-formed `setting`.
    #[cfg(any(test, feature = "service-one-shot-laptop-controls-v1"))]
    pub(crate) fn of(setting: Setting) -> Self {
        let (control, enabled, function_key_mode) = match setting {
            Setting::StartupAnimation(enabled) => (0, Some(enabled), None),
            Setting::FunctionKeyPrimary(mode) => (1, None, Some(function_key_wire(mode))),
            Setting::GamingMode(enabled) => (2, Some(enabled), None),
            Setting::MicrophoneMuteIndicator(enabled) => {
                (MICROPHONE_MUTE_INDICATOR, Some(enabled), None)
            }
        };
        Self {
            control,
            enabled,
            function_key_mode,
        }
    }
}

/// Managed `FunctionKeyPrimaryMode`'s wire value.
#[cfg(any(test, feature = "service-one-shot-laptop-controls-v1"))]
pub(crate) fn function_key_wire(mode: FunctionKeyMode) -> i32 {
    match mode {
        FunctionKeyMode::FunctionKeys => 0,
        FunctionKeyMode::MultimediaKeys => 1,
    }
}

/// What this process has confirmed of the three readable controls (managed
/// `LaptopControlReadback`, retained as managed's status retains it).
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OneShotStatus {
    pub(crate) startup_animation: Option<bool>,
    pub(crate) function_key_primary: Option<FunctionKeyMode>,
    pub(crate) gaming_mode: Option<bool>,
}

#[cfg(feature = "service-one-shot-laptop-controls-v1")]
impl OneShotStatus {
    /// Retains a confirmed reading of `setting`'s control.
    pub(crate) fn confirm(&mut self, setting: Setting) {
        match setting {
            Setting::StartupAnimation(enabled) => self.startup_animation = Some(enabled),
            Setting::FunctionKeyPrimary(mode) => self.function_key_primary = Some(mode),
            Setting::GamingMode(enabled) => self.gaming_mode = Some(enabled),
            Setting::MicrophoneMuteIndicator(_) => {}
        }
    }
}

#[cfg(feature = "service-one-shot-laptop-controls-v1")]
impl super::Snapshot {
    /// Managed's `StartupAnimationEnabled`, `FunctionKeyPrimary` and
    /// `GamingModeEnabled` members once a readback confirmed them, and
    /// `WritesBlocked` while the pending record requires reconciliation
    /// (`paused`; managed `GetStatus`, ServiceControlRuntime.cs 1252-1272).
    /// An unread member stays absent, which managed decodes as null.
    pub(crate) fn with_one_shot(mut self, status: &OneShotStatus, paused: bool) -> Self {
        use serde_json::Value;
        if let Some(enabled) = status.startup_animation {
            self.feature_fields
                .insert("startupAnimationEnabled".into(), Value::Bool(enabled));
        }
        if let Some(mode) = status.function_key_primary {
            self.feature_fields.insert(
                "functionKeyPrimary".into(),
                Value::from(function_key_wire(mode)),
            );
        }
        if let Some(enabled) = status.gaming_mode {
            self.feature_fields
                .insert("gamingModeEnabled".into(), Value::Bool(enabled));
        }
        if paused {
            self.writes_blocked = true;
        }
        self
    }

    /// Managed `PublishIfChanged(GetStatus() with { Message = result.Message })`
    /// after a one-shot request.
    pub(crate) fn with_one_shot_message(mut self, message: &str) -> Self {
        self.set_public_message(message);
        self
    }

    /// Managed `ApplyVerifiedOneShotLaptopControlAsync`'s status gate,
    /// reduced to the control in the published `oneShotLaptopControls`: the
    /// identified record only an exact confirmed read publishes. Native's
    /// `deviceVerified` holds only while a read is fresh, and its
    /// `writesBlocked` on every status but the one an applied thermal
    /// mutation returns (`thermal_write_admission`), so neither is this
    /// gate's. The fresh exact-device write capture and admission that
    /// follow, and the checkpoint before the setter, stand for managed's
    /// verified device, unblocked writes and fresh direct-control power
    /// context.
    pub(crate) fn one_shot_admitted(&self, setting: Setting) -> bool {
        let control = OneShotLaptopControl::of(setting).control;
        self.capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.get("oneShotLaptopControls"))
            .and_then(serde_json::Value::as_array)
            .is_some_and(|controls| controls.contains(&serde_json::Value::from(control)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Managed `IsWellFormed` over every combination of the three members.
    #[test]
    fn only_managed_well_formed_values_have_a_setting() {
        for control in -1..=4 {
            for enabled in [None, Some(false), Some(true)] {
                for mode in [None, Some(-1), Some(0), Some(1), Some(2)] {
                    let value = OneShotLaptopControl {
                        control,
                        enabled,
                        function_key_mode: mode,
                    };
                    let expected = match control {
                        0 | 2 | 3 => enabled.is_some() && mode.is_none(),
                        1 => enabled.is_none() && matches!(mode, Some(0 | 1)),
                        _ => false,
                    };
                    assert_eq!(value.setting().is_some(), expected, "{value:?}");
                    if let Some(setting) = value.setting() {
                        assert_eq!(OneShotLaptopControl::of(setting), value);
                    }
                }
            }
        }
    }
}
