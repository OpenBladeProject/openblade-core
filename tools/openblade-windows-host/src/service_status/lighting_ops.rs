//! The bodies of the nine lighting policy and host-input requests, as
//! managed's codec admits them (`IpcMessageCodec.IsWellFormed`,
//! `ServiceMessages.cs`): `setExternalLightingOverridePolicy`,
//! `setIndependentLightingOverride`, `setKeyboardLightingControlMode`,
//! `setLightingSuppression`, `pulseReactiveKey`, `pushAmbientLightingFrame`,
//! `pushUniformLightingFrame`, `setPlaybackMuteIndicator` and
//! `reportWindowsDynamicLightingAdvisory`.
//!
//! Each body is typed here whatever this composition serves.
//! `service-lighting-policy-v1` serves four of them: managed's typed refusal
//! ladders and the OpenBlade control mode (`StatusRequest::serves`). The
//! other five are refused by `validate` in every composition, so they keep
//! managed's unsupported reply (`unserved`) until their slices land.
use openblade_domain::lighting_policy::{ControlMode, SuppressionReason, reportable_advisory};
use openblade_windows_host::json_object::object;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
use std::io;

use super::StatusRequest;
use crate::service_frame::invalid;

/// Managed `ManualOverride<IndependentLightingSettings>`: both members are
/// required constructor parameters.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IndependentOverride {
    #[serde(deserialize_with = "object")]
    pub(crate) value: IndependentSettings,
    pub(crate) lifetime: i32,
}

/// Managed `IndependentLightingSettings`: every member defaults to null.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IndependentSettings {
    #[serde(default)]
    pub(crate) brightness: Option<u8>,
    #[serde(default)]
    pub(crate) logo_mode: Option<i32>,
    #[serde(default)]
    pub(crate) vapor_chamber_lighting_enabled: Option<bool>,
    #[serde(default)]
    pub(crate) touchpad_status_indicator_enabled: Option<bool>,
}

impl IndependentOverride {
    /// Managed's codec: a defined lifetime and settings `IsWellFormed`
    /// admits (at least one member, brightness at most 100, a defined logo
    /// mode).
    fn well_formed(&self) -> bool {
        let value = &self.value;
        matches!(self.lifetime, 0 | 1)
            && (value.brightness.is_some()
                || value.logo_mode.is_some()
                || value.vapor_chamber_lighting_enabled.is_some()
                || value.touchpad_status_indicator_enabled.is_some())
            && value.brightness.is_none_or(|brightness| brightness <= 100)
            && value.logo_mode.is_none_or(|mode| matches!(mode, 0..=2))
    }
}

/// Managed `ReactiveKeyPulse`: the slot is required, the timestamp may be
/// absent or null.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReactiveKeyPulse {
    pub(crate) matrix_slot: u8,
    #[serde(default)]
    pub(crate) observed_timestamp: Option<i64>,
}

/// Managed `ReactiveKeyPulse.MaximumMatrixSlot`.
const MAXIMUM_MATRIX_SLOT: u8 = 113;

/// Managed `UniformLightingFrame(RgbColor Color)`.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UniformFrame {
    #[serde(deserialize_with = "object")]
    pub(crate) color: Rgb,
}

/// Managed `RgbColor`, a positional record struct: the codec reads a missing
/// channel as 0 (`uniform/no-blue` and `uniform/empty-color` in
/// lighting-policy-vectors.json).
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Rgb {
    #[serde(default)]
    pub(crate) red: u8,
    #[serde(default)]
    pub(crate) green: u8,
    #[serde(default)]
    pub(crate) blue: u8,
}

/// Managed `AmbientLightingFrame.RgbByteCount`: 6 rows of 17 RGB slots.
pub(crate) const AMBIENT_BYTES: usize = 6 * 17 * 3;
/// The status members of the lighting renderer's ownership and effective
/// refresh rate, read by the lighting policy and the Agent's input roles.
#[cfg(any(
    feature = "service-lighting-policy-v1",
    feature = "agent-lighting-input-v1",
    feature = "agent-lighting-reactive-v1"
))]
pub(super) const OWNERSHIP_MEMBER: &str = "lightingRendererOwnership";
#[cfg(any(
    feature = "service-lighting-policy-v1",
    feature = "agent-lighting-input-v1"
))]
pub(super) const REFRESH_RATE_MEMBER: &str = "lightingRefreshRate";

/// Managed `AmbientLightingFrame.LayoutHoleSlots`, which must stay black.
pub(crate) const AMBIENT_HOLES: [usize; 16] = [
    0, 17, 31, 34, 48, 51, 64, 65, 68, 70, 81, 82, 85, 89, 92, 93,
];

/// Managed `PushAmbientLightingFrameRequest.RgbBytes`: the base64 JSON form
/// of a well-formed frame (`AmbientLightingFrame.IsWellFormedRgbBytes`).
/// 306 bytes encode as exactly 408 base64 characters with no padding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AmbientFrame(Box<[u8; AMBIENT_BYTES]>);

impl AmbientFrame {
    /// A frame whose layout holes are black, as the codec admits it.
    pub(crate) fn new(bytes: [u8; AMBIENT_BYTES]) -> Option<Self> {
        AMBIENT_HOLES
            .iter()
            .all(|slot| bytes[slot * 3..slot * 3 + 3] == [0; 3])
            .then(|| Self(Box::new(bytes)))
    }

    #[cfg(any(test, feature = "service-lighting-input-v1"))]
    pub(crate) fn bytes(&self) -> &[u8; AMBIENT_BYTES] {
        &self.0
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn sextet(symbol: u8) -> Option<u8> {
    BASE64
        .iter()
        .position(|&candidate| candidate == symbol)
        .map(|at| at as u8)
}

impl<'de> Deserialize<'de> for AmbientFrame {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let refused = || D::Error::custom("invalid ambient lighting frame");
        if text.len() != AMBIENT_BYTES / 3 * 4 {
            return Err(refused());
        }
        let mut bytes = [0; AMBIENT_BYTES];
        for (group, out) in text.as_bytes().chunks(4).zip(bytes.chunks_mut(3)) {
            let mut word = 0_u32;
            for &symbol in group {
                word = word << 6 | u32::from(sextet(symbol).ok_or_else(refused)?);
            }
            out.copy_from_slice(&word.to_be_bytes()[1..]);
        }
        Self::new(bytes).ok_or_else(refused)
    }
}

impl Serialize for AmbientFrame {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut text = String::with_capacity(AMBIENT_BYTES / 3 * 4);
        for group in self.0.chunks(3) {
            let word = u32::from_be_bytes([0, group[0], group[1], group[2]]);
            for shift in [18, 12, 6, 0] {
                text.push(char::from(BASE64[(word >> shift & 0x3F) as usize]));
            }
        }
        serializer.serialize_str(&text)
    }
}

impl StatusRequest {
    /// Managed `IpcMessageCodec.IsWellFormed` for each lighting policy body,
    /// then whether this composition serves the operation. A body the codec
    /// refuses closes the connection as every malformed served request does.
    pub(super) fn validate_lighting_policy(&self) -> io::Result<()> {
        // Whether the host lighting input (slice L4d) is composed: it serves the
        // pulse, the ambient frame and the mute indicator.
        const INPUT: bool = cfg!(feature = "service-lighting-input-v1");
        let (well_formed, served) = match self {
            Self::SetExternalLightingOverridePolicy { .. } => (true, true),
            Self::SetPlaybackMuteIndicator { .. } => (true, INPUT),
            Self::SetIndependentLightingOverride { value, .. } => (
                value.as_ref().is_none_or(IndependentOverride::well_formed),
                true,
            ),
            Self::SetKeyboardLightingControlMode { mode, .. } => {
                (ControlMode::from_wire(*mode).is_some(), true)
            }
            Self::SetLightingSuppression { reason, .. } => {
                (SuppressionReason::from_wire(*reason).is_some(), true)
            }
            Self::PulseReactiveKey { pulse, .. } => {
                (pulse.matrix_slot <= MAXIMUM_MATRIX_SLOT, INPUT)
            }
            // Bound well-formed by its deserializer (`AmbientFrame`).
            Self::PushAmbientLightingFrame { .. } => (true, INPUT),
            Self::PushUniformLightingFrame { .. } => (true, true),
            // Managed's report must name a listed model exactly.
            Self::ReportWindowsDynamicLightingAdvisory {
                model_number,
                advisory,
                ..
            } => (
                reportable_advisory(*advisory)
                    && openblade_domain::lighting_policy::lamp_array_model(model_number),
                true,
            ),
            _ => return Ok(()),
        };
        if !well_formed {
            return Err(invalid("the lighting request is invalid"));
        }
        if !served || !cfg!(feature = "service-lighting-policy-v1") {
            return Err(invalid("signed lighting policy composition is unavailable"));
        }
        Ok(())
    }

    /// The reason and direction of a decoded `setLightingSuppression`.
    #[cfg_attr(not(feature = "service-lighting-policy-v1"), allow(dead_code))]
    pub(crate) fn lighting_suppression(&self) -> Option<(SuppressionReason, bool)> {
        match self {
            Self::SetLightingSuppression {
                reason, suppressed, ..
            } => SuppressionReason::from_wire(*reason).map(|reason| (reason, *suppressed)),
            _ => None,
        }
    }

    /// The requested control mode of a decoded `setKeyboardLightingControlMode`.
    #[cfg_attr(not(feature = "service-lighting-policy-v1"), allow(dead_code))]
    pub(crate) fn lighting_control_mode(&self) -> Option<ControlMode> {
        match self {
            Self::SetKeyboardLightingControlMode { mode, .. } => ControlMode::from_wire(*mode),
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "lighting_ops_tests.rs"]
mod tests;
