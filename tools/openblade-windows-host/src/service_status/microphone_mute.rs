//! The status members the Agent's microphone mute indicator role reads
//! (managed `ServiceMicrophoneMuteIndicatorLoop`), as the Service published
//! them. The role decodes them; nothing else reads them through this view.
use super::{Snapshot, one_shot::MICROPHONE_MUTE_INDICATOR};
use serde_json::Value;

/// `Snapshot::microphone_mute`.
pub(crate) struct MicrophoneMuteFields {
    pub(crate) device_verified: bool,
    pub(crate) writes_blocked: bool,
    /// Managed `Capabilities.OneShotLaptopControls` contains
    /// `MicrophoneMuteIndicator`: the published list of one-shot controls
    /// holds its wire value.
    pub(crate) supports_microphone_mute_indicator: bool,
}

impl Snapshot {
    pub(crate) fn microphone_mute(&self) -> MicrophoneMuteFields {
        let controls = self
            .capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.get("oneShotLaptopControls"))
            .and_then(Value::as_array);
        MicrophoneMuteFields {
            device_verified: self.device_verified,
            writes_blocked: self.writes_blocked,
            supports_microphone_mute_indicator: controls
                .is_some_and(|controls| controls.contains(&Value::from(MICROPHONE_MUTE_INDICATOR))),
        }
    }
}
