//! Managed Session Audio v2 wire (`SessionAudioMessages.cs`,
//! `SessionAudioIpcCodec.cs`): every request the Tray can send, validated as
//! `ValidateRequest` validates it, and the full response shape, validated as
//! `ValidateResponse` validates it before a write.
//!
//! Requests are read in the encoding the managed codec writes: camelCase
//! member names, JSON numbers for enums and integers, `operation` first and
//! no duplicate members. Managed also reads other casing and quoted numbers;
//! native refuses those, as the Session GPU endpoint does.
use super::base_audio::{MAXIMUM_DETAIL as MAXIMUM_BASE_AUDIO_DETAIL, Proof};
use openblade_windows_host::json_object;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::io;

pub(super) const VERSION: i32 = 2;
/// `SessionAudioIpc.MaximumMessageBytes`.
pub(super) const MAX_FRAME: usize = 64 * 1024;
/// `SessionAudioIpc.MaximumPresets` and `MaximumApplicationProfiles`.
pub(super) const MAXIMUM_PRESETS: usize = 256;
pub(super) const MAXIMUM_APPLICATION_PROFILES: usize = 256;
const MAXIMUM_TEXT: usize = 4096;
const MAXIMUM_ID: usize = 256;
const MAXIMUM_EXECUTABLE_NAME: usize = 260;
/// `SessionAudioIpcCodec.EqualizerPresetIds`.
pub(super) const PRESET_IDS: [&str; 6] = ["game", "movie", "music", "voice", "custom", "default"];
const FACTORY_CURVE_IDS: [&str; 5] = ["game", "movie", "music", "voice", "custom"];
const SPEAKER_BANDS: [i32; 7] = [250, 500, 1000, 2000, 4000, 8000, 16000];
pub(super) const NATIVE_BANDS: [i32; 10] = [31, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];

macro_rules! wire_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $value:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub(super) enum $name { $($variant = $value),+ }

        impl TryFrom<u8> for $name {
            type Error = &'static str;
            fn try_from(value: u8) -> Result<Self, Self::Error> {
                match value {
                    $($value => Ok(Self::$variant),)+
                    _ => Err(concat!("undefined ", stringify!($name))),
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_u8(*self as u8)
            }
        }

        // `Enum.IsDefined`: a number outside the declared values is refused.
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Self::try_from(u8::deserialize(deserializer)?).map_err(de::Error::custom)
            }
        }
    };
}

wire_enum!(
    /// `ThxAudioEndpoint`.
    Endpoint { Speakers = 0, Headphones = 1 }
);
wire_enum!(
    /// `ThxAudioAvailability`.
    Availability {
        Disabled = 0,
        UnsupportedModel = 1,
        ComponentsUnavailable = 2,
        ControllerActive = 3,
        Available = 4,
        AvailableReadOnly = 5,
        LegacyComponentsUnavailable = 6,
    }
);
wire_enum!(
    /// `ThxAudioOperationStatus`.
    Status { Succeeded = 0, Unavailable = 1, Failed = 2, Indeterminate = 3 }
);
wire_enum!(
    /// `ThxAudioFeatureAccess`.
    FeatureAccess { Available = 0, ObservedOnly = 1, Unavailable = 2 }
);
wire_enum!(
    /// `ThxAudioEnhancementKind`.
    EnhancementKind { SoundNormalization = 0, VoiceClarity = 1 }
);
wire_enum!(
    /// `ThxAudioApplicationMode`.
    ApplicationMode { Immersive = 0, Competitive = 1 }
);

impl Endpoint {
    pub(super) const ALL: [Self; 2] = [Self::Speakers, Self::Headphones];

    pub(super) fn index(self) -> usize {
        self as usize
    }

    /// The vendor endpoint ID the helper registers.
    pub(super) fn vendor_id(self) -> &'static str {
        match self {
            Self::Speakers => "speakers",
            Self::Headphones => "headphones",
        }
    }
}

impl Availability {
    pub(super) fn is_available(self) -> bool {
        matches!(self, Self::Available | Self::AvailableReadOnly)
    }
}

/// One managed request after `ValidateRequest`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Request {
    /// Lower case, as managed writes the parsed `Guid` back.
    pub(super) request_id: String,
    pub(super) operation: Operation,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Operation {
    Discover,
    Read(Endpoint),
    Connect(Endpoint),
    Mutation(Mutation),
}

/// The five explicit typed write requests.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Mutation {
    SetSpatial {
        endpoint: Endpoint,
        enabled: bool,
    },
    SetEqualizer {
        endpoint: Endpoint,
        enabled: bool,
    },
    SelectPreset {
        endpoint: Endpoint,
        preset_id: String,
        gains_db: Vec<f64>,
    },
    SetEnhancement {
        endpoint: Endpoint,
        kind: EnhancementKind,
        enabled: bool,
        level_percent: Option<i32>,
    },
    ApplyApplicationProfile {
        endpoint: Endpoint,
        executable_name: String,
        mode: ApplicationMode,
    },
}

impl Mutation {
    pub(super) fn endpoint(&self) -> Endpoint {
        match self {
            Self::SetSpatial { endpoint, .. }
            | Self::SetEqualizer { endpoint, .. }
            | Self::SelectPreset { endpoint, .. }
            | Self::SetEnhancement { endpoint, .. }
            | Self::ApplyApplicationProfile { endpoint, .. } => *endpoint,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Name {
    Discover,
    Read,
    Connect,
    SetSpatial,
    SetEqualizer,
    SelectPreset,
    SetEnhancement,
    ApplyApplicationProfile,
}

/// Every member any request carries. Managed requires every constructor
/// parameter (`RespectRequiredConstructorParameters`), so a member a type
/// declares must be present, and one it does not declare is unmapped.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    #[serde(deserialize_with = "operation_name")]
    operation: Name,
    version: i32,
    request_id: String,
    #[serde(default, deserialize_with = "present")]
    endpoint: Option<Endpoint>,
    #[serde(default, deserialize_with = "present")]
    enabled: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    preset_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    gains_db: Option<Option<Vec<f64>>>,
    #[serde(default, deserialize_with = "present")]
    kind: Option<EnhancementKind>,
    #[serde(default, deserialize_with = "present")]
    level_percent: Option<Option<i32>>,
    #[serde(default, deserialize_with = "present")]
    executable_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    mode: Option<ApplicationMode>,
}

/// The managed discriminator is a JSON string.
fn operation_name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Name, D::Error> {
    let name = String::deserialize(deserializer)?;
    Name::deserialize(de::value::StrDeserializer::<D::Error>::new(&name))
}

/// Absent stays `None`; a present member is `Some`, its JSON null included
/// where the member's own type admits null.
pub(super) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

impl Request {
    /// Managed `ReadRequestAsync` after the frame: deserialization, then
    /// `ValidateRequest`. Any failure closes the connection without a reply.
    pub(super) fn parse(body: &[u8]) -> io::Result<Self> {
        if !operation_first(body) {
            return Err(invalid("Session Audio request operation must be first"));
        }
        let envelope: Envelope = json_object::from_slice(body).map_err(invalid)?;
        if envelope.version != VERSION || !valid_request_id(&envelope.request_id) {
            return Err(invalid("invalid Session Audio envelope"));
        }
        let request_id = envelope.request_id.to_ascii_lowercase();
        let operation = envelope
            .operation()
            .ok_or_else(|| invalid("invalid Session Audio request"))?;
        Ok(Self {
            request_id,
            operation,
        })
    }
}

impl Envelope {
    fn operation(self) -> Option<Operation> {
        let Self {
            operation,
            endpoint,
            enabled,
            preset_id,
            gains_db,
            kind,
            level_percent,
            executable_name,
            mode,
            ..
        } = self;
        // The members each managed record declares; any other is unmapped.
        let declared = |members: [bool; 7]| {
            members
                == [
                    endpoint.is_some(),
                    enabled.is_some(),
                    preset_id.is_some(),
                    gains_db.is_some(),
                    kind.is_some(),
                    level_percent.is_some(),
                    executable_name.is_some() || mode.is_some(),
                ]
                && (executable_name.is_some() == mode.is_some())
        };
        let operation = match operation {
            Name::Discover => declared([false; 7]).then_some(Operation::Discover)?,
            Name::Read => Operation::Read(endpoint.filter(|_| declared(ENDPOINT))?),
            Name::Connect => Operation::Connect(endpoint.filter(|_| declared(ENDPOINT))?),
            Name::SetSpatial | Name::SetEqualizer => {
                if !declared(SWITCH) {
                    return None;
                }
                let (endpoint, enabled) = (endpoint?, enabled?);
                Operation::Mutation(if matches!(operation, Name::SetSpatial) {
                    Mutation::SetSpatial { endpoint, enabled }
                } else {
                    Mutation::SetEqualizer { endpoint, enabled }
                })
            }
            Name::SelectPreset => {
                if !declared(PRESET) {
                    return None;
                }
                let (endpoint, preset_id, gains_db) = (endpoint?, preset_id??, gains_db??);
                (PRESET_IDS.contains(&preset_id.as_str()) && valid_gains(endpoint, &gains_db))
                    .then_some(Operation::Mutation(Mutation::SelectPreset {
                        endpoint,
                        preset_id,
                        gains_db,
                    }))?
            }
            Name::SetEnhancement => {
                if !declared(ENHANCEMENT) {
                    return None;
                }
                let (endpoint, kind, enabled, level_percent) =
                    (endpoint?, kind?, enabled?, level_percent?);
                let valid = level_percent.is_none_or(|level| (0..=100).contains(&level))
                    && (enabled || level_percent.is_none())
                    && (kind != EnhancementKind::SoundNormalization
                        || endpoint == Endpoint::Speakers);
                valid.then_some(Operation::Mutation(Mutation::SetEnhancement {
                    endpoint,
                    kind,
                    enabled,
                    level_percent,
                }))?
            }
            Name::ApplyApplicationProfile => {
                if !declared(APPLICATION) {
                    return None;
                }
                let (endpoint, executable_name, mode) = (endpoint?, executable_name??, mode?);
                valid_executable_name(&executable_name).then_some(Operation::Mutation(
                    Mutation::ApplyApplicationProfile {
                        endpoint,
                        executable_name,
                        mode,
                    },
                ))?
            }
        };
        Some(operation)
    }
}

// Declared members per record: endpoint, enabled, presetId, gainsDb, kind,
// levelPercent, executableName with mode.
const ENDPOINT: [bool; 7] = [true, false, false, false, false, false, false];
const SWITCH: [bool; 7] = [true, true, false, false, false, false, false];
const PRESET: [bool; 7] = [true, false, true, true, false, false, false];
const ENHANCEMENT: [bool; 7] = [true, true, false, false, true, true, false];
const APPLICATION: [bool; 7] = [true, false, false, false, false, false, true];

/// System.Text.Json polymorphism reads the discriminator only as the first
/// member. An escaped spelling is refused (managed never writes one).
pub(super) fn operation_first(body: &[u8]) -> bool {
    let rest = body.trim_ascii_start();
    rest.strip_prefix(b"{")
        .is_some_and(|rest| rest.trim_ascii_start().starts_with(b"\"operation\""))
}

/// The System.Text.Json `Guid` reader's "D" format, not the empty GUID.
fn valid_request_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(position, byte)| {
            if matches!(position, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
        && id.bytes().any(|byte| !matches!(byte, b'0' | b'-'))
}

pub(super) fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

/// Managed `ValidText` and `ValidId`: not blank, trimmed, bounded in UTF-16
/// units and free of control characters. .NET `Char.IsWhiteSpace` and
/// Rust's `char::is_whitespace` select the same code points.
fn valid_text_bounded(value: &str, maximum: usize) -> bool {
    !value.trim().is_empty()
        && utf16_len(value) <= maximum
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

pub(super) fn valid_text(value: &str) -> bool {
    valid_text_bounded(value, MAXIMUM_TEXT)
}

pub(super) fn valid_id(value: &str) -> bool {
    valid_text_bounded(value, MAXIMUM_ID)
}

/// Managed `ValidExecutableName`. A name equals its invariant lower case
/// exactly when no character has a lower-case mapping other than itself.
pub(super) fn valid_executable_name(value: &str) -> bool {
    !value.trim().is_empty()
        && utf16_len(value) <= MAXIMUM_EXECUTABLE_NAME
        && value.ends_with(".exe")
        && value.trim() == value
        && value.chars().all(|character| {
            let mut lower = character.to_lowercase();
            lower.next() == Some(character) && lower.next().is_none()
        })
        && !value.contains(['/', '\\'])
        && !value.chars().any(char::is_control)
}

fn valid_gain(value: f64) -> bool {
    value.is_finite() && (-12.0..=12.0).contains(&value)
}

/// Managed `ValidEqualizerGains`: ten gains, or seven for the speakers.
pub(super) fn valid_gains(endpoint: Endpoint, gains: &[f64]) -> bool {
    (gains.len() == 10 || (endpoint == Endpoint::Speakers && gains.len() == 7))
        && gains.iter().copied().all(valid_gain)
}

// ---- Responses -------------------------------------------------------------

/// `ThxAudioPreset`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Preset {
    pub(super) id: String,
    pub(super) name: String,
}

/// `ThxAudioPresetCurve`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PresetCurve {
    pub(super) preset_id: String,
    pub(super) gains_db: Vec<f64>,
}

/// `ThxAudioEqualizerBand`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct EqualizerBand {
    pub(super) frequency_hz: i32,
    pub(super) gain_db: f64,
}

/// `ThxAudioEnhancement`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Enhancement {
    pub(super) enabled: bool,
    pub(super) level_percent: i32,
}

/// `ThxAudioApplicationProfile`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ApplicationProfile {
    pub(super) executable_name: String,
    pub(super) supports_immersive: bool,
    pub(super) supports_competitive: bool,
}

/// `ThxAudioState`, members in the managed declaration order. The helper
/// pipe carries the same object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct State {
    pub(super) endpoint: Endpoint,
    pub(super) spatial_enabled: bool,
    pub(super) equalizer_enabled: bool,
    pub(super) selected_preset_id: Option<String>,
    pub(super) presets: Vec<Preset>,
    pub(super) equalizer: FeatureAccess,
    pub(super) selected_native_profile_id: Option<String>,
    pub(super) equalizer_bands: Vec<EqualizerBand>,
    pub(super) factory_preset_curves: Vec<PresetCurve>,
    pub(super) sound_normalization: Option<Enhancement>,
    pub(super) voice_clarity: Option<Enhancement>,
    pub(super) application_profiles: FeatureAccess,
    pub(super) application_profile_catalog: Vec<ApplicationProfile>,
    pub(super) application_automation_paused: bool,
    pub(super) system_effects_disabled: Option<bool>,
}

/// `SessionAudioResponse`. The optional `baseAudio` diagnostic proof is
/// omitted when absent, as managed omits a null one; only an explicit
/// discovery carries it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Response {
    pub(super) version: i32,
    pub(super) request_id: String,
    pub(super) status: Status,
    pub(super) availability: Availability,
    pub(super) error: Option<String>,
    pub(super) state: Option<State>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) base_audio: Option<Proof>,
}

impl Response {
    pub(super) fn new(
        request_id: &str,
        status: Status,
        availability: Availability,
        error: Option<String>,
        state: Option<State>,
    ) -> Self {
        Self {
            version: VERSION,
            request_id: request_id.to_owned(),
            status,
            availability,
            error,
            state,
            base_audio: None,
        }
    }

    /// Managed `ValidateResponse`.
    pub(super) fn validate(&self) -> io::Result<()> {
        let valid_error = if self.status == Status::Succeeded {
            self.error.is_none()
        } else {
            self.error.as_deref().is_some_and(valid_text)
        };
        let valid = valid_error
            && self.state.as_ref().is_none_or(valid_state)
            && self
                .base_audio
                .as_ref()
                .is_none_or(|proof| self.state.is_none() && valid_base_audio(proof))
            && if self.status == Status::Succeeded {
                self.availability.is_available()
                    || (self.state.is_none() && self.availability != Availability::Available)
            } else {
                self.state.is_none()
            };
        if valid {
            Ok(())
        } else {
            Err(invalid("invalid Session Audio response"))
        }
    }

    /// The validated length-prefixed frame.
    pub(super) fn frame(&self) -> io::Result<Vec<u8>> {
        self.validate()?;
        let body = serde_json::to_vec(self).map_err(invalid)?;
        if body.is_empty() || body.len() > MAX_FRAME {
            return Err(invalid("Session Audio response exceeds the 64 KiB limit"));
        }
        let mut frame = Vec::with_capacity(4 + body.len());
        frame.extend((body.len() as i32).to_le_bytes());
        frame.extend(body);
        Ok(frame)
    }
}

/// Managed `ValidBaseAudio`: the flags are consistent and the detail is
/// bounded valid text.
pub(super) fn valid_base_audio(proof: &Proof) -> bool {
    (!(proof.ready || proof.can_install) || proof.exact_root)
        && !(proof.ready && proof.can_install)
        && valid_text(&proof.detail)
        && utf16_len(&proof.detail) <= MAXIMUM_BASE_AUDIO_DETAIL
}

/// Managed `ValidState`.
pub(super) fn valid_state(state: &State) -> bool {
    let preset_ids: Vec<_> = state
        .presets
        .iter()
        .map(|preset| preset.id.as_str())
        .collect();
    let distinct = |values: &[&str]| {
        values
            .iter()
            .enumerate()
            .all(|(index, value)| !values[..index].contains(value))
    };
    let executables: Vec<_> = state
        .application_profile_catalog
        .iter()
        .map(|profile| profile.executable_name.as_str())
        .collect();
    state.presets.len() <= MAXIMUM_PRESETS
        && state
            .selected_preset_id
            .as_deref()
            .is_none_or(|id| PRESET_IDS.contains(&id) && preset_ids.contains(&id))
        && state
            .selected_native_profile_id
            .as_deref()
            .is_none_or(valid_id)
        && state
            .presets
            .iter()
            .all(|preset| PRESET_IDS.contains(&preset.id.as_str()) && valid_text(&preset.name))
        && distinct(&preset_ids)
        && (state.equalizer_bands.is_empty() || valid_bands(state.endpoint, &state.equalizer_bands))
        && (state.factory_preset_curves.is_empty()
            || valid_factory_curves(state.endpoint, &state.factory_preset_curves))
        && valid_enhancement(state.sound_normalization)
        && valid_enhancement(state.voice_clarity)
        && (state.endpoint == Endpoint::Speakers || state.sound_normalization.is_none())
        && state.application_profile_catalog.len() <= MAXIMUM_APPLICATION_PROFILES
        && state.application_profile_catalog.iter().all(|profile| {
            valid_executable_name(&profile.executable_name)
                && (profile.supports_immersive || profile.supports_competitive)
        })
        && distinct(&executables)
}

fn valid_bands(endpoint: Endpoint, bands: &[EqualizerBand]) -> bool {
    let expected: &[i32] = if endpoint == Endpoint::Speakers && bands.len() == 7 {
        &SPEAKER_BANDS
    } else {
        &NATIVE_BANDS
    };
    bands.len() == expected.len()
        && bands
            .iter()
            .zip(expected)
            .all(|(band, frequency)| band.frequency_hz == *frequency && valid_gain(band.gain_db))
}

fn valid_factory_curves(endpoint: Endpoint, curves: &[PresetCurve]) -> bool {
    curves.len() == FACTORY_CURVE_IDS.len()
        && curves
            .iter()
            .zip(FACTORY_CURVE_IDS)
            .all(|(curve, id)| curve.preset_id == id && valid_gains(endpoint, &curve.gains_db))
}

fn valid_enhancement(value: Option<Enhancement>) -> bool {
    value.is_none_or(|value| (0..=100).contains(&value.level_percent))
}

#[cfg(test)]
mod tests;
