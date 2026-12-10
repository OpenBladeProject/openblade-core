//! What the Agent's two mute indicator roles share: managed
//! `ServiceMuteIndicatorLoop`, which `ServicePlaybackMuteIndicatorLoop` and
//! `ServiceMicrophoneMuteIndicatorLoop` configure with their own eligibility,
//! request and error texts.
//!
//! A role owns a feed that holds the loop's [`machine::Machine`] and
//! implements [`MuteFeed`], and hands it every verified, fresh status. The
//! loops of [`loops`] send from the feed and keep the role's Core Audio watch
//! running beside it. Only the role's feed, eligibility, request and watch
//! differ.
use std::io;

use openblade_application_reporter::Guid;
use openblade_windows_host::reporter_pipe::guid_text;
use tokio::sync::watch;

use crate::session_native::service_client::StatusUpdate;

use machine::{Failure, Pending};

pub(super) mod loops;
pub(super) mod machine;
#[cfg(test)]
mod tests;
pub(super) mod transport;

/// Managed `ControlOperationStatus`.
/// Used by the playback role's frame loop and by the tests; the microphone role
/// only reads the other two.
#[cfg(any(test, feature = "agent-lighting-input-v1"))]
pub(super) const APPLIED: u8 = 1;
pub(super) const BLOCKED: u8 = 2;
pub(super) const FAILED: u8 = 3;

/// The hyphenated text of a request id. Managed `IpcMessageCodec` refuses an
/// empty one.
pub(super) fn request_id(id: [u8; 16]) -> io::Result<String> {
    if id == [0; 16] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid lighting input request",
        ));
    }
    Ok(guid_text(Guid(id)))
}

/// Whether a status update is the first of a new subscription, which the mute
/// machine takes as a reason to send the current state again.
pub(super) fn opens_subscription(update: &StatusUpdate) -> bool {
    matches!(update, StatusUpdate::Opened(_))
}

/// The part of a role's feed the mute loops read and record into: the mute
/// state the Core Audio watch publishes, and what the machine says is pending.
pub(super) trait MuteFeed: Send + Sync + 'static {
    /// A counter that advances with every change, for the loop to wait on.
    fn subscribe(&self) -> watch::Receiver<u64>;
    /// The watched endpoints' mute state, or `None` when it is unknown.
    fn muted(&self, state: Option<bool>);
    fn pending(&self) -> Option<Pending>;
    fn sent(&self, pending: Pending);
    fn blocked(&self, pending: Pending);
    fn failed(&self, pending: Pending) -> Failure;
}
