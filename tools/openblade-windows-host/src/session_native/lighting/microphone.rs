//! Selected installed microphone mute indicator role: managed
//! `ServiceMicrophoneMuteIndicatorLoop`. The signed-in user's session owns the
//! default capture endpoints and their mute state, so this Agent role reads
//! them and sends the Service only the typed `applyOneShotLaptopControl`
//! request it already serves, with the microphone mute indicator as its
//! control; the Service owns the keyboard controller and applies it (AGENTS.md
//! architecture rules 1 and 2). It touches no hardware.
//!
//! The indicator is on only when at least one default capture endpoint exists
//! and every distinct one, over every role, is muted
//! (`WindowsMicrophoneMuteStateSource`). The role is the playback mute role's
//! sibling: both run the shared mute loops of `mute_indicator` and differ in
//! the endpoints they watch, the capability they need and the request they
//! send. A reconnect or an unreadable status forgets what was sent, so the
//! current state goes out again after every reconnect.
use std::{io, sync::Arc};

use openblade_platform_windows::{
    agent_diagnostics::LightingInputRole, lighting_input::mute::Source,
};
use tokio::sync::watch;

use super::{
    mute_indicator::{
        opens_subscription,
        transport::{self, Spec},
    },
    verified,
};
use crate::session_native::service_client::StatusUpdate;

mod feed;
mod status;
#[cfg(test)]
mod tests;
mod wire;

pub(crate) use feed::Feed;

/// Hand a verified, fresh status to the feed, as managed hands every
/// connected status to its loop and every reconnect to `Reconnecting`. A
/// status that fails verification marks the feed unavailable and then ends
/// the watcher with its error.
pub(crate) fn publish_status(
    feed: &Feed,
    update: &StatusUpdate,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let snapshot = verified(update, verify);
    match snapshot.as_ref().ok().copied().flatten() {
        Some(snapshot) => feed.connected(
            status::delivery(&snapshot.microphone_mute()),
            opens_subscription(update),
        ),
        None => feed.unavailable(),
    }
    snapshot.map(drop)
}

/// The installed microphone mute role.
pub(in crate::session_native) async fn run(
    origin: Arc<crate::loaded_origin::Origin>,
    stop: watch::Receiver<bool>,
    feed: Arc<Feed>,
) -> io::Result<()> {
    transport::run(SPEC, origin, stop, feed).await
}

/// What makes this role the microphone's: its notices, request and the capture
/// endpoints it watches.
const SPEC: Spec = Spec {
    name: "OpenBlade microphone mute indicator",
    role: LightingInputRole::MicrophoneMute,
    request: wire::microphone_indicator,
    source: Source::Microphone,
};
