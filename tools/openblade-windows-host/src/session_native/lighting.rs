//! Current-user keyboard lighting roles of the native Session Agent. The
//! Service owns the keyboard; these roles observe what only the signed-in
//! user's session can, and send the Service typed requests it already serves
//! (AGENTS.md architecture rules 1 and 2).
use std::io;

use crate::service_status::Snapshot;
use crate::session_native::service_client::StatusUpdate;

#[cfg(feature = "agent-dynamic-lighting-v1")]
pub(super) mod dynamic_lighting;
#[cfg(feature = "agent-lighting-input-v1")]
pub(super) mod input;
#[cfg(feature = "agent-microphone-mute-v1")]
pub(super) mod microphone;
#[cfg(any(
    feature = "agent-lighting-input-v1",
    feature = "agent-microphone-mute-v1"
))]
mod mute_indicator;
#[cfg(feature = "agent-lighting-reactive-v1")]
pub(super) mod reactive;
#[cfg(feature = "agent-lighting-policy-v1")]
pub(super) mod suppression;

/// The status of an update that may be acted on: its Origin verified and it
/// fresh. `None` for a reconnect, which carries no status.
pub(super) fn verified(
    update: &StatusUpdate,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<Option<&Snapshot>> {
    Ok(match update {
        StatusUpdate::Opened(initial) => {
            verify()?;
            initial.require_fresh()?;
            Some(initial.snapshot())
        }
        StatusUpdate::Event(observation) => {
            verify()?;
            observation.require_fresh()?;
            Some(&observation.snapshot)
        }
        StatusUpdate::Reconnecting => None,
    })
}

/// The Service's answer to one mutation request: its `ControlOperationStatus`.
/// A refusal (`success` false) is an error, as managed's `ValidateResponse`
/// throws `InvalidDataException` for it, so it ends the evaluation like any
/// other failed request.
#[cfg(any(
    feature = "agent-dynamic-lighting-v1",
    feature = "agent-lighting-policy-v1",
    feature = "agent-lighting-input-v1",
    feature = "agent-microphone-mute-v1"
))]
pub(super) fn decode_reply(reply: &[u8], request_id: &str) -> io::Result<u8> {
    status_of(openblade_windows_host::reporter_pipe::Response::decode(
        reply, request_id,
    )?)
}

/// The `ControlOperationStatus` of a decoded mutation reply; a refusal is an
/// error. The performance shortcuts read the message too
/// (`Response::control_result`).
#[cfg(any(
    feature = "agent-dynamic-lighting-v1",
    feature = "agent-lighting-policy-v1",
    feature = "agent-lighting-input-v1",
    feature = "agent-lighting-reactive-v1",
    feature = "agent-microphone-mute-v1",
    feature = "agent-special-keys-v1"
))]
pub(super) fn status_of(
    response: openblade_windows_host::reporter_pipe::Response,
) -> io::Result<u8> {
    response.mutation_status()?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "the Service refused the request",
        )
    })
}
