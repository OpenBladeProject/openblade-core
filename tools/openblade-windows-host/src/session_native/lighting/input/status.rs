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
use openblade_domain::{
    lighting_policy::Ownership,
    profile_set::{LightingParameters, decode, json, lighting::is_well_formed},
};
use openblade_platform_windows::{
    agent_diagnostics::{FramesIneligibility, LightingInputRole},
    lighting_input::screen::Region,
};
use serde_json::Value;

use super::cadence::Rate;
use crate::service_status::LightingInputFields;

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
    /// A frame role's ownership is published but the role cannot render it.
    pub(super) ineligible: Option<(LightingInputRole, FramesIneligibility)>,
}

pub(super) fn decode(fields: &LightingInputFields<'_>) -> Status {
    let (frames, ineligible) = match frames(fields) {
        Ok(frames) => (frames, None),
        Err(reason) => (None, Some(reason)),
    };
    Status {
        mute_delivery: fields.device_verified
            && !fields.writes_blocked
            && fields.supports_playback_mute_indicator,
        frames,
        ineligible,
    }
}

/// The configuration the status asks the frame roles to render, none while
/// another renderer owns the keyboard, or why a frame role's ownership
/// cannot be rendered.
fn frames(
    fields: &LightingInputFields<'_>,
) -> Result<Option<Frames>, (LightingInputRole, FramesIneligibility)> {
    let ownership = fields
        .ownership
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .and_then(Ownership::from_wire);
    let Some(ownership) = ownership.filter(|ownership| ownership.host_rendered()) else {
        return Ok(None);
    };
    let role = match ownership {
        Ownership::AmbientAwareness => LightingInputRole::AmbientAwareness,
        _ => LightingInputRole::AudioMeter,
    };
    let ineligible = |reason| (role, reason);
    if fields.supports_uniform_frames {
        return Err(ineligible(FramesIneligibility::UniformFrames));
    }
    let malformed = || ineligible(FramesIneligibility::Malformed);
    // An undefined rate cannot start managed's cadence, so no frame is sent.
    let rate = fields
        .refresh_rate
        .and_then(Value::as_i64)
        .and_then(Rate::from_wire)
        .ok_or_else(malformed)?;
    let settings = serde_json::to_vec(fields.lighting)
        .ok()
        .and_then(|bytes| decode::lighting(&json::parse(&bytes).ok()?).ok())
        .filter(is_well_formed)
        .ok_or_else(malformed)?;
    match (ownership, settings.parameters) {
        (Ownership::AmbientAwareness, Some(LightingParameters::AmbientAwareness { region })) => {
            Ok(Some(Frames::Ambient {
                region: Region::from_wire(region.0).ok_or_else(malformed)?,
                rate,
            }))
        }
        (
            Ownership::AudioMeter,
            Some(LightingParameters::AudioMeter {
                color_boost,
                decay_milliseconds,
            }),
        ) => Ok(Some(Frames::Meter {
            color_boost,
            decay_milliseconds,
            rate,
        })),
        _ => Err(malformed()),
    }
}
