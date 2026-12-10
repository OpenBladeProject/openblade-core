//! Selected installed lighting suppression role: managed
//! `ServiceLightingIdlePolicyLoop`. The signed-in user's session owns the two
//! inputs, the time since the last input and the display state, so this
//! Agent role reads them and sends only typed `setLightingSuppression`
//! requests; the Service owns the keyboard and applies them (AGENTS.md
//! architecture rules 1 and 2). It touches no hardware.
//!
//! The status watcher hands every verified, fresh status to the `Feed`
//! (`publish_status`), which keeps the lighting power policy of the active
//! power source. A reconnect or an unreadable status marks the feed
//! unavailable: nothing is sent, the policy is disabled and the sent edges
//! are discarded. The loop evaluates the policy against the idle time and
//! the display state whenever the feed changes or its timer ends, and
//! sends an edge (one reason's new value) only when it differs from what
//! the Service last accepted: an idle boundary crossed once is one request,
//! not one per second. A request the Service did not accept, or that failed,
//! is not recorded and the evaluation is retried after
//! `policy::RETRY_INTERVAL`.
//!
//! Unlike managed, which hands each request its own cancellation, an
//! acceptance that arrives after a reconnect is dropped by its epoch, so an
//! edge accepted by a previous Service is never taken for the new one's.
//! Each request first proves the installed Service generation and pipe peer,
//! as every native Agent request does, and its Service transport runs on its
//! own thread, as the other reporting roles'.
use std::{io, sync::Arc, time::Duration};

use openblade_platform_windows::agent_diagnostics::{
    Event, LightingSuppressionNotice as Notice, record,
};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};

use crate::{
    service_status::{Snapshot, random_guid},
    session_native::{
        feature_lifetime::stopped,
        origin_error,
        scm_peer::WindowsInstalledServiceAuthority,
        service_client::{self, REPORT_REPLY_BUDGET, ReportChannel, StatusUpdate},
        transport_thread, verify_origin,
    },
};
use policy::{RETRY_INTERVAL, Reason, next_evaluation, wanted};

mod feed;
mod policy;
mod status;
#[cfg(test)]
mod tests;
mod windows;
mod wire;

pub(crate) use feed::Feed;

/// Hand a verified, fresh status to the feed, as managed hands every
/// connected status to its loop and every reconnect to `Reconnecting`. A
/// status whose policy cannot be read, and a status that fails verification,
/// mark the feed unavailable; the latter then ends the watcher with its error.
pub(crate) fn publish_status(
    feed: &Feed,
    update: &StatusUpdate,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let snapshot = verified(update, verify);
    match snapshot
        .as_ref()
        .ok()
        .copied()
        .flatten()
        .and_then(|snapshot| status::decode(snapshot.lighting_idle()))
    {
        Some(policy) => feed.connected(policy),
        None => feed.unavailable(),
    }
    snapshot.map(drop)
}

/// The status of an update that may be acted on: its Origin verified and it
/// fresh. `None` for a reconnect, which carries no status.
fn verified(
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

/// The installed role. Its Service transport runs on its own thread and
/// runtime, because the Service generation it holds blocks to acquire and
/// verify.
pub(in crate::session_native) async fn run(
    origin: Arc<crate::loaded_origin::Origin>,
    stop: watch::Receiver<bool>,
    feed: Arc<Feed>,
) -> io::Result<()> {
    verify_origin(&origin)?;
    transport_thread::host("OpenBlade lighting suppression", move || {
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
    let mut channel = ReportChannel::new(Some(&authority));
    // A Service that is not running yet is acquired again by the first request.
    let _ = channel.prime();
    let verify = || verify_origin(&origin);
    let mut display_stop = stop.clone();
    let work = async {
        tokio::try_join!(
            poll(
                &feed,
                windows::idle_time,
                async |reason, suppressed| { send(&mut channel, reason, suppressed).await },
                &verify,
                |notice| record(Event::LightingSuppression(notice)),
            ),
            watch_display(
                &feed,
                windows::Registration::register,
                &mut display_stop,
                |notice| record(Event::LightingSuppression(notice)),
            ),
        )
        .map(drop)
    };
    tokio::select! {
        biased;
        () = stopped(&mut stop) => Ok(()),
        result = work => result,
    }
}

/// One `setLightingSuppression` over the held generation: the Service's
/// status for the request; a refusal is an error.
async fn send(channel: &mut ReportChannel<'_>, reason: Reason, suppressed: bool) -> io::Result<u8> {
    let request = wire::Request {
        request_id: random_guid()?,
        reason,
        suppressed,
    };
    let payload = request.encode()?;
    let reply = channel
        .exchange_on(
            &payload,
            || Ok(Instant::now() + REPORT_REPLY_BUDGET),
            service_client::connect_installed,
            service_client::installed_peer,
        )
        .await?;
    wire::decode_reply(&reply, &request.request_id_text())
}

/// Wait for `interval` or the next change of the feed. `false` when the feed
/// is gone, which ends the loop.
async fn wait(changes: &mut watch::Receiver<u64>, interval: Option<Duration>) -> bool {
    tokio::select! {
        changed = changes.changed() => changed.is_ok(),
        () = async {
            match interval {
                Some(interval) => sleep(interval).await,
                None => std::future::pending().await,
            }
        } => true,
    }
}

/// Managed `PollAsync`: evaluate, send each reason's edge, then sleep until
/// the next evaluation or a change of the feed. Origin loss (`verify`) ends
/// the role; every other failure is reported and retried.
///
/// `idle` reads the user's idle time and `send` makes one request, answering
/// with the Service's status; a refusal is an error.
async fn poll(
    feed: &Feed,
    mut idle: impl FnMut() -> io::Result<Duration>,
    mut send: impl AsyncFnMut(Reason, bool) -> io::Result<u8>,
    verify: impl Fn() -> io::Result<()>,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    let mut changes = feed.subscribe();
    // The notice last reported, so a failure that repeats every retry is one
    // line, not one per retry. A request the Service accepts clears it.
    let mut last = None;
    let mut note = |notice: Notice, last: &mut Option<Notice>| {
        if last.replace(notice) != Some(notice) {
            report(notice);
        }
    };
    loop {
        // Everything the loop is about to read is at least as new as this.
        changes.borrow_and_update();
        let Some(observed) = feed.observe() else {
            if !wait(&mut changes, None).await {
                return Ok(());
            }
            continue;
        };
        verify()?;
        let policy = observed.policy;
        let idle = if policy.reads_idle() {
            match idle() {
                Ok(idle) => Some(idle),
                Err(error) => {
                    note(Notice::IdleUnavailable(error.raw_os_error()), &mut last);
                    if !wait(&mut changes, Some(RETRY_INTERVAL)).await {
                        return Ok(());
                    }
                    continue;
                }
            }
        } else {
            None
        };
        let wanted = wanted(policy, idle, observed.display_on);
        let mut failed = false;
        let mut thrown = false;
        for (reason, requested) in [
            (Reason::UserIdle, Some(wanted.idle)),
            (Reason::DisplayOff, wanted.display),
        ] {
            let Some(requested) = requested else {
                continue;
            };
            if observed.sent.get(reason) == Some(requested) {
                continue;
            }
            match send(reason, requested).await {
                Ok(status) if wire::accepted(status) => {
                    feed.accepted(observed.epoch, reason, requested);
                    last = None;
                }
                Ok(status) => {
                    failed = true;
                    note(Notice::NotAccepted(status), &mut last);
                }
                Err(error) => {
                    // Managed's exception ends the evaluation: the display
                    // reason waits for the retry too.
                    note(Notice::RequestFailed(error.kind()), &mut last);
                    thrown = true;
                    break;
                }
            }
        }
        let next = if thrown || failed {
            Some(RETRY_INTERVAL)
        } else {
            next_evaluation(policy, idle, wanted.idle)
        };
        if !wait(&mut changes, next).await {
            return Ok(());
        }
    }
}

/// Managed `WatchDisplayStateAsync`: subscribe to the session display state
/// and keep the subscription until stop; a subscription that fails is
/// reported and tried again after `RETRY_INTERVAL`. `register` takes the feed
/// the notification publishes into and returns the registration to hold.
async fn watch_display<R>(
    feed: &Arc<Feed>,
    mut register: impl FnMut(Arc<Feed>) -> Result<R, u32>,
    stop: &mut watch::Receiver<bool>,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    // As `poll` does, a failure that repeats every retry is one notice.
    let mut last = None;
    loop {
        match register(Arc::clone(feed)) {
            Ok(_registration) => {
                stopped(stop).await;
                return Ok(());
            }
            Err(code) => {
                let notice = Notice::DisplayRegistrationFailed(code);
                if last.replace(notice) != Some(notice) {
                    report(notice);
                }
            }
        }
        tokio::select! {
            () = stopped(stop) => return Ok(()),
            () = sleep(RETRY_INTERVAL) => (),
        }
    }
}
