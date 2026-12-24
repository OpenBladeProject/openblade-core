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
pub(super) mod legacy;
mod system_effects;
mod vendor_json;
#[cfg(not(test))]
pub(crate) mod windows;

use super::{
    admission, profiles,
    wire::{
        self, ApplicationMode, Availability, Endpoint, EnhancementKind, Mutation, PRESET_IDS,
        State, Status,
    },
};
use openblade_windows_host::json_object;
use serde::{Deserialize, Serialize, Serializer};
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

/// The `version` member of a request: managed's version.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct V2;

impl Serialize for V2 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i32(VERSION)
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

/// The exceptions managed's reader throws for a line it refuses.
const INVALID_DATA: &str = "InvalidDataException";
const JSON_EXCEPTION: &str = "JsonException";
const NOT_SUPPORTED: &str = "NotSupportedException";

/// Every member a helper line may carry. Managed requires each member its
/// request type declares, a nullable one included, and refuses any other
/// (`RespectRequiredConstructorParameters`, unmapped members disallowed). A
/// flat struct, because serde's internally tagged enum buffers a fractional
/// number in serde_json's private map form (see `json_object`). Managed reads
/// the version and every enum as any `int` and refuses an undefined one only
/// in `Validate`, so they are read as `i32` here too.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Line {
    operation: String,
    version: i32,
    endpoint: i32,
    #[serde(default, deserialize_with = "wire::present")]
    property_id: Option<String>,
    #[serde(default, deserialize_with = "wire::present")]
    value: Option<bool>,
    #[serde(default, deserialize_with = "wire::present")]
    preset_id: Option<String>,
    #[serde(default, deserialize_with = "wire::present")]
    gains_db: Option<Vec<f64>>,
    #[serde(default, deserialize_with = "wire::present")]
    kind: Option<i32>,
    #[serde(default, deserialize_with = "wire::present")]
    enabled: Option<bool>,
    #[serde(default, deserialize_with = "wire::present")]
    level_percent: Option<Option<i32>>,
    #[serde(default, deserialize_with = "wire::present")]
    executable_name: Option<String>,
    #[serde(default, deserialize_with = "wire::present")]
    mode: Option<i32>,
}

impl Line {
    /// The request whose members are exactly the ones present. A missing or
    /// foreign member fails as managed's deserialization does, before an
    /// undefined version or enum fails as its `Validate` does.
    fn request(self) -> Result<HelperRequest, &'static str> {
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
        // Each optional member, in declaration order, and whether it is present.
        let present = [
            ("propertyId", property_id.is_some()),
            ("value", value.is_some()),
            ("presetId", preset_id.is_some()),
            ("gainsDb", gains_db.is_some()),
            ("kind", kind.is_some()),
            ("enabled", enabled.is_some()),
            ("levelPercent", level_percent.is_some()),
            ("executableName", executable_name.is_some()),
            ("mode", mode.is_some()),
        ];
        let declared: &[&str] = match operation.as_str() {
            "read" => &[],
            "setProperty" => &["propertyId", "value"],
            "selectPreset" => &["presetId", "gainsDb"],
            "setEnhancement" => &["kind", "enabled", "levelPercent"],
            "applyApplicationProfile" => &["executableName", "mode"],
            _ => return Err(JSON_EXCEPTION),
        };
        let named = present
            .iter()
            .filter(|(_, present)| *present)
            .map(|(name, _)| name);
        if !named.eq(declared) {
            return Err(JSON_EXCEPTION);
        }
        let version = (version == VERSION).then_some(V2).ok_or(INVALID_DATA)?;
        let endpoint = defined(endpoint)?;
        Ok(match operation.as_str() {
            "setProperty" => HelperRequest::SetProperty {
                property_id: member(property_id)?,
                value: member(value)?,
                version,
                endpoint,
            },
            "selectPreset" => HelperRequest::SelectPreset {
                preset_id: member(preset_id)?,
                gains_db: member(gains_db)?,
                version,
                endpoint,
            },
            "setEnhancement" => HelperRequest::SetEnhancement {
                kind: defined(member(kind)?)?,
                enabled: member(enabled)?,
                level_percent: member(level_percent)?,
                version,
                endpoint,
            },
            "applyApplicationProfile" => HelperRequest::ApplyApplicationProfile {
                executable_name: member(executable_name)?,
                mode: defined(member(mode)?)?,
                version,
                endpoint,
            },
            _ => HelperRequest::Read { version, endpoint },
        })
    }
}

/// A member [`Line::request`] found present.
fn member<T>(value: Option<T>) -> Result<T, &'static str> {
    value.ok_or(JSON_EXCEPTION)
}

/// Managed `Enum.IsDefined`.
fn defined<T: TryFrom<u8>>(value: i32) -> Result<T, &'static str> {
    u8::try_from(value)
        .ok()
        .and_then(|value| T::try_from(value).ok())
        .ok_or(INVALID_DATA)
}

impl HelperRequest {
    /// Managed `RunAsync`'s reading of one line: the request, or the name of
    /// the exception managed's reader, deserializer or `Validate` throws for
    /// it. An empty line and the JSON `null` are `InvalidDataException`; an
    /// object whose first member is not the discriminator is
    /// `NotSupportedException` (managed cannot create the abstract request);
    /// any other unreadable line is `JsonException`.
    pub(super) fn parse(line: &[u8]) -> Result<Self, &'static str> {
        if line.is_empty() || line.trim_ascii() == b"null" {
            return Err(INVALID_DATA);
        }
        if line.trim_ascii_start().starts_with(b"{") && !wire::operation_first(line) {
            return Err(NOT_SUPPORTED);
        }
        let request = json_object::from_slice::<Line>(line)
            .map_err(|_| JSON_EXCEPTION)?
            .request()?;
        if request.is_valid() {
            Ok(request)
        } else {
            Err(INVALID_DATA)
        }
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

/// Managed writes each gain as .NET writes a double, and so does this. The
/// line is managed's line byte for byte whenever each gain reached the Agent
/// with at most 15 significant digits, which serde_json reads exactly; a
/// longer gain can read one unit in the last place away (the crate does not
/// enable `float_roundtrip`), and its text then differs by that unit.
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
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ResponseLine {
    pub(super) version: i32,
    pub(super) status: Status,
    pub(super) availability: Availability,
    pub(super) error: Option<String>,
    pub(super) state: Option<State>,
}

/// A reply line as managed deserializes it: every member required, a
/// nullable one included, no other member, and the enums as any `int`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reply {
    version: i32,
    status: i32,
    availability: i32,
    #[serde(deserialize_with = "wire::present")]
    error: Option<Option<String>>,
    #[serde(deserialize_with = "wire::present")]
    state: Option<Option<State>>,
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

    /// Managed `ExchangeAsync`'s reading of a reply line. An empty line or
    /// JSON `null` fails as `InvalidDataException`; an unreadable line
    /// carries serde_json's error, which the client names as managed's
    /// `JsonException`. An undefined status or availability fails as
    /// `ValidateResponse` does.
    pub(super) fn read(line: &[u8]) -> io::Result<Self> {
        let invalid = || wire::invalid("The THX helper response is invalid.");
        if line.is_empty() || line.trim_ascii() == b"null" {
            return Err(invalid());
        }
        let reply: Reply = serde_json::from_slice(line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        Ok(Self {
            version: reply.version,
            status: defined(reply.status).map_err(|_| invalid())?,
            availability: defined(reply.availability).map_err(|_| invalid())?,
            error: reply.error.flatten(),
            state: reply.state.flatten(),
        })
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

/// The image check of managed `WindowsThxAudioHelperParentVerifier`: both
/// readable and equal as `OrdinalIgnoreCase` compares their full paths. The
/// install folder may hold letters outside ASCII.
fn same_image(parent: Option<&str>, own: Option<&str>) -> bool {
    parent
        .zip(own)
        .is_some_and(|(parent, own)| admission::windows::runs_from(parent, own))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn the_parent_image_compares_as_managed_ordinal_ignore_case() {
        let own = Some("C:\\Apps\\\u{dc}bung\\OpenBlade.exe");
        assert!(same_image(own, own));
        assert!(same_image(Some("c:\\apps\\\u{fc}bung\\openblade.EXE"), own));
        assert!(!same_image(Some("C:\\Apps\\Ubung\\OpenBlade.exe"), own));
        // A dotless i is no ASCII letter.
        assert!(!same_image(
            Some("C:\\B\u{131}n\\a.exe"),
            Some("C:\\Bin\\a.exe")
        ));
        assert!(!same_image(None, own));
        assert!(!same_image(own, None));
    }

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
