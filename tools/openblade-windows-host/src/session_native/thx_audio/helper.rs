//! The isolated THX helper: a child process of this image that alone loads
//! the vendor client (managed `ThxAudioHelperHost` and
//! `ThxAudioHelperCommand`), and the Agent-side client that starts, bounds
//! and retires it (managed `ThxAudioHelperProcessClient`).
//!
//! The helper pipe carries managed's line protocol: one typed
//! `ThxAudioHelperRequest` per line and one `ThxAudioHelperResponse` back,
//! both bounded at 64 KiB.
pub(super) mod client;
pub(super) mod command;
mod curves;
mod system_effects;
mod vendor_json;
#[cfg(not(test))]
pub(crate) mod windows;

use super::{
    profiles,
    wire::{
        self, ApplicationMode, Availability, Endpoint, EnhancementKind, Mutation, PRESET_IDS,
        State, Status,
    },
};
use openblade_windows_host::json_object;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::io;

/// Managed `ThxAudioHelperProtocol.Version`.
pub(super) const VERSION: i32 = 2;
/// Managed `ThxAudioHelperProtocol.CommandSwitch`.
pub(crate) const COMMAND_SWITCH: &str = "--thx-audio-helper";
/// Managed `ThxAudioHelperProtocol.MaximumLineCharacters`, as bytes.
pub(super) const MAXIMUM_LINE: usize = 64 * 1024;
const PIPE_PREFIX: &str = "OpenBlade.Thx.Helper.v2";

/// The two vendor switches a `setProperty` request may name.
pub(super) const SPATIAL: &str = "spatial_enabled";
pub(super) const EQUALIZER: &str = "eq_enabled";

/// The `version` member: it reads and writes managed's version only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct V2;

impl Serialize for V2 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i32(VERSION)
    }
}

impl<'de> Deserialize<'de> for V2 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match i32::deserialize(deserializer)? {
            VERSION => Ok(Self),
            _ => Err(de::Error::custom("foreign THX helper protocol version")),
        }
    }
}

/// Managed `ThxAudioHelperRequest`, the typed request one line carries,
/// written in managed's member order: the discriminator, the request's own
/// members, then `version` and `endpoint`. [`HelperRequest::parse`] reads
/// it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(super) enum HelperRequest {
    Read {
        version: V2,
        endpoint: Endpoint,
    },
    SetProperty {
        property_id: String,
        value: bool,
        version: V2,
        endpoint: Endpoint,
    },
    SelectPreset {
        preset_id: String,
        #[serde(serialize_with = "dotnet_doubles")]
        gains_db: Vec<f64>,
        version: V2,
        endpoint: Endpoint,
    },
    SetEnhancement {
        kind: EnhancementKind,
        enabled: bool,
        level_percent: Option<i32>,
        version: V2,
        endpoint: Endpoint,
    },
    ApplyApplicationProfile {
        executable_name: String,
        mode: ApplicationMode,
        version: V2,
        endpoint: Endpoint,
    },
}

/// Every member a helper line may carry. Managed requires each member its
/// request type declares, a nullable one included, and refuses any other
/// (`RespectRequiredConstructorParameters`, unmapped members disallowed). A
/// flat struct, because serde's internally tagged enum buffers a fractional
/// number in serde_json's private map form (see `json_object`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Line {
    operation: String,
    version: V2,
    endpoint: Endpoint,
    #[serde(default, deserialize_with = "wire::present")]
    property_id: Option<String>,
    #[serde(default, deserialize_with = "wire::present")]
    value: Option<bool>,
    #[serde(default, deserialize_with = "wire::present")]
    preset_id: Option<String>,
    #[serde(default, deserialize_with = "wire::present")]
    gains_db: Option<Vec<f64>>,
    #[serde(default, deserialize_with = "wire::present")]
    kind: Option<EnhancementKind>,
    #[serde(default, deserialize_with = "wire::present")]
    enabled: Option<bool>,
    #[serde(default, deserialize_with = "wire::present")]
    level_percent: Option<Option<i32>>,
    #[serde(default, deserialize_with = "wire::present")]
    executable_name: Option<String>,
    #[serde(default, deserialize_with = "wire::present")]
    mode: Option<ApplicationMode>,
}

impl Line {
    /// The request whose members are exactly the ones present.
    fn request(self) -> Option<HelperRequest> {
        let Self {
            operation,
            version,
            endpoint,
            property_id,
            value,
            preset_id,
            gains_db,
            kind,
            enabled,
            level_percent,
            executable_name,
            mode,
        } = self;
        let switch = property_id.is_some() || value.is_some();
        let preset = preset_id.is_some() || gains_db.is_some();
        let enhancement = kind.is_some() || enabled.is_some() || level_percent.is_some();
        let application = executable_name.is_some() || mode.is_some();
        let only = |declared: [bool; 4]| declared == [switch, preset, enhancement, application];
        Some(match operation.as_str() {
            "read" if only([false; 4]) => HelperRequest::Read { version, endpoint },
            "setProperty" if only([true, false, false, false]) => HelperRequest::SetProperty {
                property_id: property_id?,
                value: value?,
                version,
                endpoint,
            },
            "selectPreset" if only([false, true, false, false]) => HelperRequest::SelectPreset {
                preset_id: preset_id?,
                gains_db: gains_db?,
                version,
                endpoint,
            },
            "setEnhancement" if only([false, false, true, false]) => {
                HelperRequest::SetEnhancement {
                    kind: kind?,
                    enabled: enabled?,
                    level_percent: level_percent?,
                    version,
                    endpoint,
                }
            }
            "applyApplicationProfile" if only([false, false, false, true]) => {
                HelperRequest::ApplyApplicationProfile {
                    executable_name: executable_name?,
                    mode: mode?,
                    version,
                    endpoint,
                }
            }
            _ => return None,
        })
    }
}

impl HelperRequest {
    /// Managed `ReadBoundedLineAsync`'s deserialization, discriminator
    /// first, then `Validate`. `None` is managed's `InvalidDataException`.
    pub(super) fn parse(line: &[u8]) -> Option<Self> {
        if !wire::operation_first(line) {
            return None;
        }
        json_object::from_slice::<Line>(line)
            .ok()?
            .request()
            .filter(Self::is_valid)
    }

    pub(super) fn read(endpoint: Endpoint) -> Self {
        Self::Read {
            version: V2,
            endpoint,
        }
    }

    pub(super) fn endpoint(&self) -> Endpoint {
        match self {
            Self::Read { endpoint, .. }
            | Self::SetProperty { endpoint, .. }
            | Self::SelectPreset { endpoint, .. }
            | Self::SetEnhancement { endpoint, .. }
            | Self::ApplyApplicationProfile { endpoint, .. } => *endpoint,
        }
    }

    /// Every request other than a read may submit a write.
    pub(super) fn is_mutation(&self) -> bool {
        !matches!(self, Self::Read { .. })
    }

    /// Managed `ThxAudioHelperCommand.Validate` after deserialization.
    pub(super) fn is_valid(&self) -> bool {
        match self {
            Self::Read { .. } => true,
            Self::SetProperty { property_id, .. } => [SPATIAL, EQUALIZER].contains(&&**property_id),
            Self::SelectPreset {
                preset_id,
                gains_db,
                endpoint,
                ..
            } => PRESET_IDS.contains(&preset_id.as_str()) && wire::valid_gains(*endpoint, gains_db),
            Self::SetEnhancement {
                kind,
                enabled,
                level_percent,
                endpoint,
                ..
            } => {
                level_percent.is_none_or(|level| (0..=100).contains(&level))
                    && (*enabled || level_percent.is_none())
                    && (*kind != EnhancementKind::SoundNormalization
                        || *endpoint == Endpoint::Speakers)
            }
            Self::ApplyApplicationProfile {
                executable_name, ..
            } => wire::valid_executable_name(executable_name),
        }
    }

    /// Managed `MatchesRequestedMutation`, which the dispatcher's `Matches`
    /// repeats for the Tray request: the readback shows what was requested.
    pub(super) fn matches(&self, state: &State) -> bool {
        match self {
            Self::Read { .. } => true,
            Self::SetProperty {
                property_id, value, ..
            } => match property_id.as_str() {
                SPATIAL => state.spatial_enabled == *value,
                EQUALIZER => state.equalizer_enabled == *value,
                _ => false,
            },
            Self::SelectPreset {
                preset_id,
                gains_db,
                ..
            } => {
                state.selected_preset_id.as_deref() == Some(preset_id.as_str())
                    && state.equalizer_bands.len() == gains_db.len()
                    && state
                        .equalizer_bands
                        .iter()
                        .zip(gains_db)
                        .all(|(band, gain)| (band.gain_db - gain).abs() <= 0.0001)
            }
            Self::SetEnhancement {
                kind,
                enabled,
                level_percent,
                ..
            } => match kind {
                EnhancementKind::SoundNormalization => state.sound_normalization,
                EnhancementKind::VoiceClarity => state.voice_clarity,
            }
            .is_some_and(|actual| {
                actual.enabled == *enabled
                    && (!*enabled
                        || level_percent.is_none_or(|level| actual.level_percent == level))
            }),
            Self::ApplyApplicationProfile {
                executable_name,
                mode,
                ..
            } => {
                state.spatial_enabled
                    && profiles::resolve(executable_name, *mode).is_some_and(|preset| {
                        state.selected_native_profile_id.as_deref() == Some(preset)
                    })
            }
        }
    }
}

/// Managed writes each gain as .NET writes a double, so a native line is
/// managed's line byte for byte.
fn dotnet_doubles<S: Serializer>(gains: &[f64], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(gains.iter().map(|gain| {
        serde_json::value::RawValue::from_string(vendor_json::number(*gain))
            .expect(".NET writes a JSON number")
    }))
}

/// The helper request managed's dispatcher builds for a Tray mutation: the
/// two switches become `setProperty` requests for their vendor properties.
impl From<&Mutation> for HelperRequest {
    fn from(mutation: &Mutation) -> Self {
        let version = V2;
        match mutation.clone() {
            Mutation::SetSpatial { endpoint, enabled } => Self::SetProperty {
                property_id: SPATIAL.into(),
                value: enabled,
                version,
                endpoint,
            },
            Mutation::SetEqualizer { endpoint, enabled } => Self::SetProperty {
                property_id: EQUALIZER.into(),
                value: enabled,
                version,
                endpoint,
            },
            Mutation::SelectPreset {
                endpoint,
                preset_id,
                gains_db,
            } => Self::SelectPreset {
                preset_id,
                gains_db,
                version,
                endpoint,
            },
            Mutation::SetEnhancement {
                endpoint,
                kind,
                enabled,
                level_percent,
            } => Self::SetEnhancement {
                kind,
                enabled,
                level_percent,
                version,
                endpoint,
            },
            Mutation::ApplyApplicationProfile {
                endpoint,
                executable_name,
                mode,
            } => Self::ApplyApplicationProfile {
                executable_name,
                mode,
                version,
                endpoint,
            },
        }
    }
}

/// Managed `ThxAudioWorkerResult`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct WorkerResult {
    pub(super) status: Status,
    pub(super) availability: Availability,
    pub(super) error: Option<String>,
    pub(super) state: Option<State>,
}

impl WorkerResult {
    pub(super) fn refused(status: Status, availability: Availability, error: &str) -> Self {
        Self {
            status,
            availability,
            error: Some(error.to_owned()),
            state: None,
        }
    }
}

/// Managed `ThxAudioHelperResponse`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ResponseLine {
    pub(super) version: i32,
    pub(super) status: Status,
    pub(super) availability: Availability,
    pub(super) error: Option<String>,
    pub(super) state: Option<State>,
}

impl ResponseLine {
    pub(super) fn new(status: Status, availability: Availability, error: Option<String>) -> Self {
        Self {
            version: VERSION,
            status,
            availability,
            error,
            state: None,
        }
    }

    /// Managed `ThxAudioHelperProcessClient.ValidateResponse`, plus the
    /// state rules the Tray-facing codec applies before a reply.
    pub(super) fn validate(&self) -> io::Result<()> {
        let valid = self.version == VERSION
            && if self.status == Status::Succeeded {
                self.availability.is_available()
                    && self.error.is_none()
                    && self.state.as_ref().is_some_and(wire::valid_state)
            } else {
                self.error.as_deref().is_some_and(wire::valid_text) && self.state.is_none()
            };
        if valid {
            Ok(())
        } else {
            Err(wire::invalid("The THX helper response is invalid."))
        }
    }
}

/// Managed `CreatePipeName`: the prefix, the parent ID and a 32-digit nonce.
pub(crate) fn pipe_name(parent: u32, nonce: u128) -> String {
    format!("{PIPE_PREFIX}.{parent}.{nonce:032x}")
}

/// Managed `IsExpectedPipeName` and the helper's argument check: exactly
/// `--thx-audio-helper <pipe> <parent>` with a pipe of that parent.
pub(crate) fn arguments(arguments: &[std::ffi::OsString]) -> Option<(String, u32)> {
    let [_, switch, pipe, parent] = arguments else {
        return None;
    };
    if switch.to_str()? != COMMAND_SWITCH {
        return None;
    }
    let (pipe, parent_text) = (pipe.to_str()?, parent.to_str()?);
    let parent: u32 = parent_text
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| parent_text.parse().ok())??;
    let prefix = format!("{PIPE_PREFIX}.{parent}.");
    let nonce = pipe.strip_prefix(&prefix)?;
    (parent != 0 && nonce.len() == 32 && nonce.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| (pipe.to_owned(), parent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_exact_helper_arguments_select_helper_mode() {
        let pipe = pipe_name(4321, 0x0123_4567_89ab_cdef_0123_4567_89ab_cdef);
        assert_eq!(
            pipe,
            "OpenBlade.Thx.Helper.v2.4321.0123456789abcdef0123456789abcdef"
        );
        assert_eq!(
            arguments(&args(&["agent.exe", COMMAND_SWITCH, &pipe, "4321"])),
            Some((pipe.clone(), 4321))
        );
        for refused in [
            args(&["agent.exe"]),
            args(&["agent.exe", COMMAND_SWITCH, &pipe]),
            args(&["agent.exe", COMMAND_SWITCH, &pipe, "4321", "x"]),
            args(&["agent.exe", "--thx-audio-helpers", &pipe, "4321"]),
            args(&["agent.exe", COMMAND_SWITCH, &pipe, "4322"]),
            args(&["agent.exe", COMMAND_SWITCH, &pipe, "+4321"]),
            args(&["agent.exe", COMMAND_SWITCH, &pipe[..pipe.len() - 1], "4321"]),
            args(&["agent.exe", COMMAND_SWITCH, &format!("{pipe}0"), "4321"]),
            args(&[
                "agent.exe",
                COMMAND_SWITCH,
                "OpenBlade.Thx.Helper.v2.0.0123456789abcdef0123456789abcdef",
                "0",
            ]),
        ] {
            assert_eq!(arguments(&refused), None, "{refused:?}");
        }
    }
}
