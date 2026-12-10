//! Selected installed lighting input roles: managed
//! `ServicePlaybackMuteIndicatorLoop`, `ServiceAmbientLightingLoop` and
//! `ServiceAudioMeterLightingLoop`. The signed-in user's session owns the
//! default playback endpoint, its peak level and the screen, so these Agent
//! roles read them and send the Service only typed requests it already
//! serves: `setPlaybackMuteIndicator` and `pushAmbientLightingFrame`. The
//! Service owns the keyboard and renders them (AGENTS.md architecture rules 1
//! and 2). They touch no hardware.
//!
//! The status watcher hands every verified, fresh status to the `Feed`
//! (`publish_status`). The mute role reads the machine of `machine`; the
//! frame role renders the configuration the status asks for and nothing while
//! the ownership is not the screen's or the meter's. A reconnect or an
//! unreadable status stops the frames and makes the next mute state go out
//! again.
//!
//! Each role runs on its own Service transport thread, because the Service
//! generation it holds blocks to acquire and verify and the COM interfaces of
//! the playback endpoint belong to the thread that bound them. The microphone
//! mute indicator has no native Agent role yet
//! (docs/windows-native-agent-lighting-input.md).
use std::{io, sync::Arc};

use openblade_platform_windows::{
    agent_diagnostics::{Event, record},
    lighting_input::mute::watch_default_render,
};
use tokio::{net::windows::named_pipe::NamedPipeClient, sync::watch, time::Instant};

use super::{status_of, verified};
use crate::{
    service_status::random_guid,
    session_native::{
        feature_lifetime::stopped,
        origin_error,
        scm_peer::WindowsInstalledServiceAuthority,
        service_client::{
            self, REPORT_REPLY_BUDGET, ReportChannel, StatusUpdate, stream::StreamChannel,
        },
        transport_thread, verify_origin,
    },
};
use render::Frame;
use status::Frames;

mod cadence;
mod feed;
mod frames;
mod machine;
mod mute;
mod render;
mod status;
#[cfg(test)]
mod tests;
mod windows;
mod wire;

pub(crate) use feed::Feed;

/// Hand a verified, fresh status to the feed, as managed hands every
/// connected status to its loops and every reconnect to `Reconnecting`. A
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
            status::decode(&snapshot.lighting_input()),
            matches!(update, StatusUpdate::Opened(_)),
        ),
        None => feed.unavailable(),
    }
    snapshot.map(drop)
}

/// The installed playback mute role.
pub(in crate::session_native) async fn run_mute(
    origin: Arc<crate::loaded_origin::Origin>,
    stop: watch::Receiver<bool>,
    feed: Arc<Feed>,
) -> io::Result<()> {
    verify_origin(&origin)?;
    transport_thread::host("OpenBlade playback mute indicator", move || {
        mute_transport(origin, stop, feed)
    })
    .await
}

/// The installed ambient and audio meter role.
pub(in crate::session_native) async fn run_frames(
    origin: Arc<crate::loaded_origin::Origin>,
    stop: watch::Receiver<bool>,
    feed: Arc<Feed>,
) -> io::Result<()> {
    verify_origin(&origin)?;
    transport_thread::host("OpenBlade lighting frames", move || {
        frames_transport(origin, stop, feed)
    })
    .await
}

async fn mute_transport(
    origin: Arc<crate::loaded_origin::Origin>,
    mut stop: watch::Receiver<bool>,
    feed: Arc<Feed>,
) -> io::Result<()> {
    let authority =
        WindowsInstalledServiceAuthority::from_agent(Arc::clone(&origin)).map_err(origin_error)?;
    let mut channel = ReportChannel::new(Some(&authority));
    // A Service that is not running yet is acquired again by the first request.
    let _ = channel.prime();
    let verify = || verify_origin(&origin);
    let mut watch_stop = stop.clone();
    let work = async {
        tokio::try_join!(
            mute::poll(
                &feed,
                async |muted| send_mute(&mut channel, muted).await,
                &verify,
                |notice| record(Event::LightingInput(notice)),
            ),
            mute::supervise(&feed, watch_default_render, &mut watch_stop, |notice| {
                record(Event::LightingInput(notice))
            },),
        )
        .map(drop)
    };
    tokio::select! {
        biased;
        () = stopped(&mut stop) => Ok(()),
        result = work => result,
    }
}

async fn frames_transport(
    origin: Arc<crate::loaded_origin::Origin>,
    mut stop: watch::Receiver<bool>,
    feed: Arc<Feed>,
) -> io::Result<()> {
    let authority =
        WindowsInstalledServiceAuthority::from_agent(Arc::clone(&origin)).map_err(origin_error)?;
    let mut channel = StreamChannel::new(Some(&authority));
    let verify = || verify_origin(&origin);
    let work = frames::run(
        &feed,
        async |configuration| {
            let send = async |frame| send_frame(&mut channel, frame).await;
            let report = |notice| record(Event::LightingInput(notice));
            match configuration {
                Frames::Ambient { region, .. } => {
                    frames::render(
                        configuration,
                        || windows::Screen::open(region),
                        send,
                        &verify,
                        report,
                    )
                    .await
                }
                Frames::Meter {
                    color_boost,
                    decay_milliseconds,
                    ..
                } => {
                    frames::render(
                        configuration,
                        || windows::AudioMeter::open(color_boost, decay_milliseconds),
                        send,
                        &verify,
                        report,
                    )
                    .await
                }
            }
        },
        |notice| record(Event::LightingInput(notice)),
    );
    tokio::select! {
        biased;
        () = stopped(&mut stop) => Ok(()),
        result = work => result,
    }
}

/// One `setPlaybackMuteIndicator` over the held generation: the Service's
/// status for the request; a refusal is an error.
async fn send_mute(channel: &mut ReportChannel<'_>, muted: bool) -> io::Result<u8> {
    let (request_id, payload) = wire::mute_indicator(random_guid()?, muted)?;
    let reply = channel
        .exchange_on(
            &payload,
            || Ok(Instant::now() + REPORT_REPLY_BUDGET),
            service_client::connect_installed,
            service_client::installed_peer,
        )
        .await?;
    super::decode_reply(&reply, &request_id)
}

/// One `pushAmbientLightingFrame` on the frame class's own pipe: the
/// Service's status for the request; a refusal is an error.
async fn send_frame(
    channel: &mut StreamChannel<'_, NamedPipeClient>,
    frame: Frame,
) -> io::Result<u8> {
    let (request_id, payload) = wire::ambient_frame(random_guid()?, frame)?;
    let response = channel
        .exchange_on(
            &payload,
            &request_id,
            service_client::connect_installed,
            service_client::installed_peer,
        )
        .await?;
    status_of(response)
}
