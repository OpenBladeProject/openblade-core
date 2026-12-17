//! The isolated THX helper: a child process of this image that alone loads
//! the vendor client (managed `ThxAudioHelperHost` and
//! `ThxAudioHelperCommand`), and the Agent-side client that starts, bounds
//! and retires it (managed `ThxAudioHelperProcessClient`).
//!
//! The helper pipe is private to this image, so it carries only what stage 1
//! needs: one typed read request per line and one response per line, both
//! bounded at 64 KiB. Mutations never cross it.
pub(super) mod client;
pub(super) mod command;
mod system_effects;
mod vendor_json;
#[cfg(not(test))]
pub(crate) mod windows;

use super::wire::{self, Availability, Endpoint, Mutation, State, Status};
use serde::{Deserialize, Serialize};
use std::io;

/// Managed `ThxAudioHelperProtocol.Version`.
pub(super) const VERSION: i32 = 2;
/// Managed `ThxAudioHelperProtocol.CommandSwitch`.
pub(crate) const COMMAND_SWITCH: &str = "--thx-audio-helper";
/// Managed `ThxAudioHelperProtocol.MaximumLineCharacters`, as bytes.
pub(super) const MAXIMUM_LINE: usize = 64 * 1024;
const PIPE_PREFIX: &str = "OpenBlade.Thx.Helper.v2";

/// What the dispatcher asks the helper client to do.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum HelperRequest {
    Read(Endpoint),
    Mutation(Mutation),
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

/// The one request line.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReadLine {
    pub(super) version: i32,
    pub(super) endpoint: Endpoint,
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
