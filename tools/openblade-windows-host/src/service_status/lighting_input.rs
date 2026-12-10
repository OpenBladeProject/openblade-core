//! The status members the Agent's lighting input roles read (managed
//! `ServicePlaybackMuteIndicatorLoop`, `ServiceAmbientLightingLoop` and
//! `ServiceAudioMeterLightingLoop`), borrowed as the Service published them.
//! The roles decode them; nothing else reads them through this view.
use super::{Snapshot, record::FeatureRecord};
use serde_json::Value;

const OWNERSHIP: &str = "lightingRendererOwnership";
const REFRESH_RATE: &str = "lightingRefreshRate";

/// `Snapshot::lighting_input`: borrowed raw status members.
pub(crate) struct LightingInputFields<'a> {
    pub(crate) device_verified: bool,
    pub(crate) writes_blocked: bool,
    pub(crate) supports_playback_mute_indicator: bool,
    pub(crate) supports_uniform_frames: bool,
    /// Managed `LightingRendererOwnership`, as published.
    pub(crate) ownership: Option<&'a Value>,
    /// Managed `LightingRefreshRate`, as published.
    pub(crate) refresh_rate: Option<&'a Value>,
    /// The desired state's lighting settings, whose parameters carry the
    /// region or the meter's color boost and decay.
    pub(crate) lighting: &'a FeatureRecord,
}

impl Snapshot {
    pub(crate) fn lighting_input(&self) -> LightingInputFields<'_> {
        let flag = |member: &str| {
            self.capabilities
                .as_ref()
                .and_then(|capabilities| capabilities.get(member))
                .and_then(Value::as_bool)
                == Some(true)
        };
        LightingInputFields {
            device_verified: self.device_verified,
            writes_blocked: self.writes_blocked,
            supports_playback_mute_indicator: flag("supportsPlaybackMuteIndicator"),
            supports_uniform_frames: flag("supportsUniformLightingFrames"),
            ownership: self.feature_fields.get(OWNERSHIP),
            refresh_rate: self.feature_fields.get(REFRESH_RATE),
            lighting: &self.desired_state.lighting.value,
        }
    }
}
