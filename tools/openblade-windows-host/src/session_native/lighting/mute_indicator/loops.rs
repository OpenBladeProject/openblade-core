//! Managed `ServiceMuteIndicatorLoop`: the watched endpoints' mute state, sent
//! to the Service whenever it changes and again after every reconnect, while
//! the status says the model can show it.
//!
//! Two tasks run side by side, as managed's. `supervise` owns the Core Audio
//! watch and keeps the feed's latest mute state current, starting the watch
//! again after it fails or ends. `poll` sends: it asks the feed's machine
//! what is pending and records the Service's answer (see `machine`). Both
//! take the role their notices belong to.
use std::{io, sync::Arc, time::Duration};

use openblade_platform_windows::{
    agent_diagnostics::{LightingInputNotice as Notice, LightingInputRole},
    lighting_input::mute::Event,
};
use tokio::{
    sync::{Notify, mpsc, oneshot, watch},
    time::sleep,
};

use super::{
    BLOCKED, FAILED, MuteFeed,
    machine::{FAILURE_RETRY_INTERVAL, Failure, Pending},
};
use crate::session_native::feature_lifetime::stopped;

/// Managed `FailureRetryInterval` of `WatchMuteStateAsync`.
const WATCH_RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// Wait for the next change of the feed. `false` when the feed is gone.
async fn changed(changes: &mut watch::Receiver<u64>) -> bool {
    changes.changed().await.is_ok()
}

/// Managed `SendChangesAsync`: send each pending state until it is recorded,
/// blocked or given up on. Origin loss (`verify`) ends the role; every other
/// failure is reported and retried as the machine decides.
pub(in super::super) async fn poll(
    feed: &impl MuteFeed,
    role: LightingInputRole,
    mut send: impl AsyncFnMut(bool) -> io::Result<u8>,
    verify: impl Fn() -> io::Result<()>,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    let mut changes = feed.subscribe();
    // The notice last reported, so a failure that repeats every retry is one
    // line. A request the Service accepts clears it.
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
        let Some(pending) = feed.pending() else {
            if !changed(&mut changes).await {
                return Ok(());
            }
            continue;
        };
        match send(pending.muted).await {
            Ok(BLOCKED) => {
                feed.blocked(pending);
                note(Notice::NotAccepted(role, BLOCKED), &mut last);
            }
            Ok(FAILED) => {
                note(Notice::NotAccepted(role, FAILED), &mut last);
                if retry(feed, pending).await {
                    continue;
                }
            }
            Ok(_) => {
                feed.sent(pending);
                last = None;
            }
            Err(error) => {
                note(Notice::RequestFailed(role, error.kind()), &mut last);
                if retry(feed, pending).await {
                    continue;
                }
            }
        }
    }
}

/// After a failed send: wait the interval and evaluate again, or give up on
/// the state. `true` when the interval was waited.
async fn retry(feed: &impl MuteFeed, pending: Pending) -> bool {
    match feed.failed(pending) {
        Failure::Retry => {
            sleep(FAILURE_RETRY_INTERVAL).await;
            true
        }
        Failure::Exhausted | Failure::Stale => false,
    }
}

/// What a running watch tells its supervisor besides the mute state.
struct Signals {
    /// A failed bind of the default endpoint, which the watch retries itself.
    bind_failures: mpsc::Sender<u32>,
    ended: Notify,
}

/// The `HRESULT` of a watch whose setup ended without reporting (`E_FAIL`).
const SETUP_LOST: u32 = 0x8000_4005;

/// Managed `WatchMuteStateAsync`: keep one Core Audio watch running. A watch
/// that cannot start, or that ends before stop, is reported and started again
/// after the retry interval. `start` takes the sink the watch publishes into
/// and the callback that reports its setup, and returns the watch to hold at
/// once: the setup is waited for here, beside the stop, so a Core Audio that
/// never answers cannot hold up the stop.
pub(in super::super) async fn supervise<F: MuteFeed, W>(
    feed: &Arc<F>,
    role: LightingInputRole,
    mut start: impl FnMut(
        Box<dyn Fn(Event) + Send>,
        Box<dyn FnOnce(Result<(), u32>) + Send>,
    ) -> Result<W, u32>,
    stop: &mut watch::Receiver<bool>,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    let mut last = None;
    let mut note = |notice: Notice, last: &mut Option<Notice>| {
        if last.replace(notice) != Some(notice) {
            report(notice);
        }
    };
    loop {
        let (bind_failures, mut failures) = mpsc::channel(4);
        let signals = Arc::new(Signals {
            bind_failures,
            ended: Notify::new(),
        });
        let sink = {
            let (feed, signals) = (Arc::clone(feed), Arc::clone(&signals));
            Box::new(move |event: Event| match event {
                Event::State(state) => feed.muted(state),
                // Diagnostic only: a full queue drops it.
                Event::BindFailed(code) => {
                    let _ = signals.bind_failures.try_send(code);
                }
                Event::Ended => signals.ended.notify_one(),
            })
        };
        let (opened_tx, opened) = oneshot::channel();
        let opened_tx = Box::new(move |result| {
            let _ = opened_tx.send(result);
        });
        match start(sink, opened_tx) {
            Ok(watch) => {
                // A watch that is dropped before its setup finished is left to
                // finish alone, as one that is stopped later.
                let setup = tokio::select! {
                    biased;
                    () = stopped(stop) => return Ok(()),
                    setup = opened => setup.unwrap_or(Err(SETUP_LOST)),
                };
                match setup {
                    Ok(()) => {
                        // A running watch: the notices it left before are over.
                        last = None;
                        loop {
                            tokio::select! {
                                biased;
                                () = stopped(stop) => return Ok(()),
                                Some(code) = failures.recv() => {
                                    note(Notice::MuteBindFailed(role, code), &mut last);
                                }
                                () = signals.ended.notified() => break,
                            }
                        }
                        drop(watch);
                        note(Notice::MuteWatchEnded(role), &mut last);
                    }
                    Err(code) => note(Notice::MuteWatchFailed(role, code), &mut last),
                }
            }
            Err(code) => note(Notice::MuteWatchFailed(role, code), &mut last),
        }
        tokio::select! {
            () = stopped(stop) => return Ok(()),
            () = sleep(WATCH_RETRY_INTERVAL) => (),
        }
    }
}
