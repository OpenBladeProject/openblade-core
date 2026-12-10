//! What the lighting input roles read from a connected status.
//!
//! Managed's playback mute loop sends while the device is verified, writes
//! are not blocked and the model has a mute indicator. Its ambient and audio
//! meter loops render only while the Service publishes their renderer
//! ownership with matching parameters in the desired lighting, at the status's
//! effective refresh rate. One ownership value is published at a time, so the
//! two renderers are never eligible together.
//!
//! A model with uniform lighting frames takes managed's uniform branch, which
//! this role does not implement: it stays ineligible there instead of sending
//! frames the model does not use (docs/windows-native-agent-lighting-input.md).
use openblade_domain::profile_set::{LightingParameters, decode, json, lighting::is_well_formed};
use openblade_platform_windows::lighting_input::screen::Region;
use serde_json::Value;

use super::cadence::Rate;
use crate::service_status::LightingInputFields;

/// Managed `LightingRendererOwnershipState.AmbientAwareness` and `AudioMeter`.
const AMBIENT_AWARENESS: i64 = 11;
const AUDIO_METER: i64 = 12;

/// What the frame roles render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Frames {
    /// Managed `AmbientRenderingConfiguration`.
    Ambient { region: Region, rate: Rate },
    /// Managed `AudioMeterRenderingConfiguration`.
    Meter {
        color_boost: f64,
        decay_milliseconds: i32,
        rate: Rate,
    },
}

/// Managed's loop inputs from one connected status.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Status {
    /// Managed `canSend` of the mute loop.
    pub(super) mute_delivery: bool,
    pub(super) frames: Option<Frames>,
}

pub(super) fn decode(fields: &LightingInputFields<'_>) -> Status {
    Status {
        mute_delivery: fields.device_verified
            && !fields.writes_blocked
            && fields.supports_playback_mute_indicator,
        frames: frames(fields),
    }
}

fn frames(fields: &LightingInputFields<'_>) -> Option<Frames> {
    let ownership = fields.ownership.and_then(Value::as_i64)?;
    if fields.supports_uniform_frames {
        return None;
    }
    // An undefined rate cannot start managed's cadence, so no frame is sent.
    let rate = Rate::from_wire(fields.refresh_rate.and_then(Value::as_i64)?)?;
    let bytes = serde_json::to_vec(fields.lighting).ok()?;
    let settings = decode::lighting(&json::parse(&bytes).ok()?).ok()?;
    if !is_well_formed(&settings) {
        return None;
    }
    match (ownership, settings.parameters?) {
        (AMBIENT_AWARENESS, LightingParameters::AmbientAwareness { region }) => {
            Some(Frames::Ambient {
                region: Region::from_wire(region.0)?,
                rate,
            })
        }
        (
            AUDIO_METER,
            LightingParameters::AudioMeter {
                color_boost,
                decay_milliseconds,
            },
        ) => Some(Frames::Meter {
            color_boost,
            decay_milliseconds,
            rate,
        }),
        _ => None,
    }
}
