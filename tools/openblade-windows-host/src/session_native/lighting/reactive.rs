//! Selected installed key-triggered lighting role: managed
//! `ServiceReactiveLightingLoop` with `WindowsReactiveKeyboardSource`. The
//! signed-in user's session sees which key is pressed; this Agent role observes
//! the internal keyboard's keys and sends the Service typed `pulseReactiveKey`
//! requests it already serves. The Service owns the keyboard and renders the
//! effect (AGENTS.md architecture rules 1 and 2). The role touches no
//! hardware.
//!
//! Input is enabled only while the verified status publishes Reactive or
//! Ripple ownership (`status`). Then the sink of the platform crate observes
//! keyboard Raw Input, observe-only: no key is delayed, changed or consumed,
//! and it shares nothing with the function-row hook. Every other time nothing
//! is registered and nothing is queued. A pulse can only be queued while the
//! selection that admits it stands (`feed`), so none outlives the ownership
//! and none is sent after a reconnect.
//!
//! One Service transport thread runs the two tasks: the sender, which drains
//! the bounded queue, and the supervisor, which keeps the sink registered
//! while the selection stands. A hung Win32 setup cannot hold up a stop: the
//! setup is waited for beside the stop, as the playback mute watch does.
use std::{io, sync::Arc, time::Duration};

use openblade_domain::reactive_key_map::KeyboardModel;
use openblade_platform_windows::{
    agent_diagnostics::{Event as Diagnostic, LightingReactiveNotice as Notice, record},
    reactive_input::Event,
};
use tokio::{
    net::windows::named_pipe::NamedPipeClient,
    sync::{Notify, oneshot, watch},
    time::sleep,
};

use super::{status_of, verified};
use crate::{
    service_status::random_guid,
    session_native::{
        feature_lifetime::stopped,
        origin_error,
        scm_peer::WindowsInstalledServiceAuthority,
        service_client::{self, StatusUpdate, stream::StreamChannel},
        transport_thread, verify_origin,
    },
};
use queue::Pulse;

mod feed;
mod queue;
mod status;
#[cfg(test)]
mod tests;
mod windows;
mod wire;

pub(crate) use feed::Feed;

/// Managed `FailureRetryDelay` of `ServiceReactiveLightingLoop`: how long a
/// sink that failed or ended waits before it is started again.
const WATCH_RETRY_INTERVAL: Duration = Duration::from_secs(1);
/// The `HRESULT` of a sink whose setup ended without reporting (`E_FAIL`).
const SETUP_LOST: u32 = 0x8000_4005;

/// Hand a verified, fresh status to the feed, as managed hands every
/// connected status to its loop and every reconnect to `Reconnecting`. A
/// reconnect keeps the selection and forgets the queued pulses, as managed's
/// loop keeps its Raw Input window across short pipe reconnects. A status that
/// fails verification withdraws the selection and then ends the watcher with
/// its error.
pub(crate) fn publish_status(
    feed: &Feed,
    update: &StatusUpdate,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let snapshot = verified(update, verify);
    match &snapshot {
        Ok(Some(snapshot)) => feed.connected(status::decode(&snapshot.lighting_reactive())),
        Ok(None) => feed.reconnecting(),
        Err(_) => feed.withdrawn(),
    }
    snapshot.map(drop)
}

/// The installed key-triggered lighting role.
pub(in crate::session_native) async fn run(
    origin: Arc<crate::loaded_origin::Origin>,
    stop: watch::Receiver<bool>,
    feed: Arc<Feed>,
) -> io::Result<()> {
    verify_origin(&origin)?;
    transport_thread::host("OpenBlade reactive lighting", move || {
        transport(origin, stop, feed)
    })
    .await
}

async fn transport(
    origin: Arc<crate::loaded_origin::Origin>,
    mut stop: watch::Receiver<bool>,
    feed: Arc<Feed>,
) -> io::Result<()> {
    let authority =
        WindowsInstalledServiceAuthority::from_agent(Arc::clone(&origin)).map_err(origin_error)?;
    let mut channel = StreamChannel::new(Some(&authority));
    let verify = || verify_origin(&origin);
    let mut watch_stop = stop.clone();
    let work = async {
        tokio::try_join!(
            send_pulses(
                &feed,
                async |pulse| send(&mut channel, pulse).await,
                &verify,
                |notice| record(Diagnostic::LightingReactive(notice)),
            ),
            supervise(&feed, windows::start, &mut watch_stop, |notice| {
                record(Diagnostic::LightingReactive(notice))
            }),
        )
        .map(drop)
    };
    tokio::select! {
        biased;
        () = stopped(&mut stop) => Ok(()),
        result = work => result,
    }
}

/// One `pulseReactiveKey` on the role's own pipe: the Service's status for
/// the request; a refusal is an error.
async fn send(channel: &mut StreamChannel<'_, NamedPipeClient>, pulse: Pulse) -> io::Result<u8> {
    let (request_id, payload) = wire::pulse(random_guid()?, pulse)?;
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

/// Send each queued pulse in order. A pulse the Service does not apply, or a
/// request that fails, drops the pulses waiting behind it, because they are
/// keys pressed before a failure whose cause is unknown: lighting them late
/// would show old keys. The next press sends again, so a transient failure
/// costs only the pulses it hit. Origin loss (`verify`) ends the role; every
/// other failure is reported once while it repeats.
async fn send_pulses(
    feed: &Feed,
    mut send: impl AsyncFnMut(Pulse) -> io::Result<u8>,
    verify: impl Fn() -> io::Result<()>,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    let mut changes = feed.subscribe();
    let mut last = None;
    let mut note = |notice: Notice, last: &mut Option<Notice>| {
        if last.replace(notice) != Some(notice) {
            report(notice);
        }
    };
    loop {
        // Everything the loop is about to read is at least as new as this.
        changes.borrow_and_update();
        verify()?;
        if feed.take_dropped() {
            note(Notice::Overflowed, &mut last);
        }
        let Some(pulse) = feed.next() else {
            if changes.changed().await.is_err() {
                return Ok(());
            }
            continue;
        };
        match send(pulse).await {
            Ok(wire::APPLIED) => last = None,
            Ok(status) => {
                feed.discard();
                note(Notice::NotAccepted(status), &mut last);
            }
            Err(error) => {
                feed.discard();
                note(Notice::RequestFailed(error.kind()), &mut last);
            }
        }
    }
}

/// What a running sink tells its supervisor.
struct Signals {
    ended: Notify,
}

/// Keep the keyboard input sink registered exactly while the feed selects a
/// keyboard. `start` takes the callback the sink publishes into and the
/// callback that reports its setup, and returns the sink to hold at once: the
/// setup is waited for here, beside the stop, so a Win32 that never answers
/// cannot hold up the stop. Dropping the sink unregisters it. A sink that
/// cannot start, or that ends before it is stopped, is reported and started
/// again after the retry interval, while the selection stands.
async fn supervise<W>(
    feed: &Arc<Feed>,
    mut start: impl FnMut(
        Box<dyn Fn(Event<KeyboardModel>) + Send>,
        Box<dyn FnOnce(Result<(), u32>) + Send>,
    ) -> Result<W, u32>,
    stop: &mut watch::Receiver<bool>,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    let mut changes = feed.subscribe();
    let mut last = None;
    let mut note = |notice: Notice, last: &mut Option<Notice>| {
        if last.replace(notice) != Some(notice) {
            report(notice);
        }
    };
    loop {
        // Nothing is registered while no keyboard is selected.
        changes.borrow_and_update();
        if feed.selected().is_none() {
            last = None;
            tokio::select! {
                biased;
                () = stopped(stop) => return Ok(()),
                changed = changes.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                }
            }
            continue;
        }
        let signals = Arc::new(Signals {
            ended: Notify::new(),
        });
        // The presses of this sink only count while it is the current one.
        let epoch = feed.next_epoch();
        let sink = {
            let (feed, signals) = (Arc::clone(feed), Arc::clone(&signals));
            Box::new(move |event: Event<KeyboardModel>| match event {
                Event::Key(key) => {
                    feed.press(epoch, key.device, key.make_code, key.flags, key.observed);
                }
                // A subscriber of keys alone is told nothing else.
                Event::Hid(_) | Event::Reset(_) => (),
                Event::Ended => signals.ended.notify_one(),
            })
        };
        let (opened_tx, opened) = oneshot::channel();
        let opened_tx = Box::new(move |result| {
            let _ = opened_tx.send(result);
        });
        match start(sink, opened_tx) {
            Ok(watch) => {
                // A sink that is dropped before its setup finished is left to
                // finish alone, as one that is stopped later.
                let setup = tokio::select! {
                    biased;
                    () = stopped(stop) => return Ok(()),
                    setup = opened => setup.unwrap_or(Err(SETUP_LOST)),
                };
                match setup {
                    Ok(()) => {
                        last = None;
                        let withdrawn = loop {
                            tokio::select! {
                                biased;
                                () = stopped(stop) => return Ok(()),
                                () = signals.ended.notified() => break false,
                                changed = changes.changed() => {
                                    if changed.is_err() || feed.selected().is_none() {
                                        break true;
                                    }
                                }
                            }
                        };
                        // Unregister the input before anything else happens, and
                        // stop counting whatever a worker that is still busy
                        // delivers.
                        drop(watch);
                        feed.next_epoch();
                        if withdrawn {
                            continue;
                        }
                        note(Notice::WatchEnded, &mut last);
                    }
                    Err(code) => note(Notice::WatchFailed(code), &mut last),
                }
            }
            Err(code) => note(Notice::WatchFailed(code), &mut last),
        }
        tokio::select! {
            () = stopped(stop) => return Ok(()),
            () = sleep(WATCH_RETRY_INTERVAL) => (),
        }
    }
}
