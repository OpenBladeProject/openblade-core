//! The status members managed `ThxAudioAutomationCoordinator.Observe` reads,
//! borrowed as the Service published them. The Agent's THX audio automation
//! decodes them; nothing else reads them through this view.
use super::Snapshot;
use serde_json::Value;

/// `Snapshot::thx_audio_automation`: borrowed raw status members.
pub(crate) struct ThxAudioAutomationFields<'a> {
    pub(crate) device_verified: bool,
    pub(crate) writes_blocked: bool,
    /// Managed `SessionControlAccess`, already bounded to 0..=2 by `verify`.
    pub(crate) control_access: i32,
    pub(crate) potential_controllers: bool,
    pub(crate) controller_detection_warning: Option<&'a str>,
    /// `capabilities.thxAudio`.
    pub(crate) capability: Option<&'a Value>,
    /// `firmware.modelNumber`.
    pub(crate) model_number: Option<&'a Value>,
    pub(crate) observation_reason: Option<&'a Value>,
    /// Managed `PowerSource`, already bounded to 0..=3 by `verify`.
    pub(crate) active_power_source: i32,
    /// The `thxAudio` of the PluggedIn, Battery and UsbC profiles, indexed by
    /// their `PowerSource` wire values 0, 1 and 2.
    pub(crate) profiles: [Option<&'a Value>; 3],
}

impl Snapshot {
    pub(crate) fn thx_audio_automation(&self) -> ThxAudioAutomationFields<'_> {
        fn settings(profile: &super::PowerProfile) -> Option<&Value> {
            profile.feature_fields.get("thxAudio")
        }
        ThxAudioAutomationFields {
            device_verified: self.device_verified,
            writes_blocked: self.writes_blocked,
            control_access: self.control_access,
            potential_controllers: !self.potential_controllers.is_empty(),
            controller_detection_warning: self.controller_detection_warning.as_deref(),
            capability: self
                .capabilities
                .as_ref()
                .and_then(|capabilities| capabilities.get("thxAudio")),
            model_number: self
                .feature_fields
                .get("firmware")
                .and_then(|firmware| firmware.get("modelNumber")),
            observation_reason: self.feature_fields.get("observationReason"),
            active_power_source: self.profile_power_source(),
            profiles: [
                settings(&self.profiles.plugged_in),
                settings(&self.profiles.battery),
                settings(&self.profiles.usb_c),
            ],
        }
    }
}
