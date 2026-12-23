//! Selected installed Windows Dynamic Lighting observation role: managed
//! `ServiceLampArrayObservationLoop`. The signed-in user's session owns the
//! user's Dynamic Lighting switch, so this Agent role reads it, looks for the
//! exact laptop's LampArray among the interfaces Windows has present, and
//! sends the Service only the typed `reportWindowsDynamicLightingAdvisory`
//! request. It opens no device, takes no LampArray priority and changes no
//! setting (AGENTS.md architecture rules 1 and 2).
//!
//! The advisory says whether Windows can override OpenBlade's keyboard
//! lighting. It is no ownership signal: the Service publishes it, and nothing
//! reads it to gate or restore lighting.
//!
//! The status watcher hands every verified, fresh status to the `Feed`
//! (`publish_status`): the listed model, while this session controls its
//! verified laptop, and the advisory the Service publishes. The loop observes
//! at once when the model becomes eligible and every
//! `OBSERVATION_INTERVAL` after, and reports only an advisory that differs
//! from the published one, so a restarted Service or a user change, which
//! publishes none, is told again. A failed observation reports nothing and is
//! retried after `FAILURE_RETRY_INTERVAL`; a report the Service did not record
//! waits for the next observation, as in managed.
//!
//! Its Service transport runs on its own thread, as the other reporting
//! roles', and that thread makes the two short Windows queries too.
use std::{io, sync::Arc, time::Duration};

use openblade_domain::dynamic_lighting::{
    Advisory, Endpoint, LampArray, UserSetting, classify, exact_arrays,
};
use openblade_platform_windows::{
    agent_diagnostics::{DynamicLightingNotice as Notice, Event, record},
    dynamic_lighting::{lamp_arrays, user_setting},
};
use tokio::{
    sync::watch,
    time::{Instant, timeout},
};

use super::{decode_reply, verified};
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

mod feed;
mod status;
#[cfg(test)]
mod tests;
mod wire;

pub(crate) use feed::Feed;

/// Managed `ObservationInterval`.
const OBSERVATION_INTERVAL: Duration = Duration::from_secs(30);
/// Managed `FailureRetryInterval`.
const FAILURE_RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// Hand a verified, fresh status to the feed, as managed hands every
/// connected status to its loop and every reconnect to `Reconnecting`. A
/// status whose advisory managed's codec would refuse, and a status that
/// fails verification, mark the feed unavailable; the latter then ends the
/// watcher with its error.
pub(crate) fn publish_status(
    feed: &Feed,
    update: &StatusUpdate,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let snapshot = verified(update, verify);
    publish(feed, snapshot.as_ref().ok().copied().flatten());
    snapshot.map(drop)
}

fn publish(feed: &Feed, snapshot: Option<&Snapshot>) {
    match snapshot.and_then(|snapshot| status::decode(&snapshot.dynamic_lighting())) {
        Some(status) => feed.connected(status.eligible, status.published),
        None => feed.unavailable(),
    }
}

/// The installed role.
pub(in crate::session_native) async fn run(
    origin: Arc<crate::loaded_origin::Origin>,
    stop: watch::Receiver<bool>,
    feed: Arc<Feed>,
) -> io::Result<()> {
    verify_origin(&origin)?;
    transport_thread::host("OpenBlade Dynamic Lighting observation", move || {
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
    let work = poll(
        &feed,
        &Sources {
            arrays: lamp_arrays,
            setting: user_setting,
        },
        async |array, advisory| send(&mut channel, array, advisory).await,
        || verify_origin(&origin),
        |notice| record(Event::DynamicLighting(notice)),
    );
    tokio::select! {
        biased;
        () = stopped(&mut stop) => Ok(()),
        result = work => result,
    }
}

/// One `reportWindowsDynamicLightingAdvisory` over the held generation: the
/// Service's status for the request; a refusal is an error.
async fn send(
    channel: &mut ReportChannel<'_>,
    array: &'static LampArray,
    advisory: Advisory,
) -> io::Result<u8> {
    let request = wire::Request {
        request_id: random_guid()?,
        model_number: array.model_number,
        advisory,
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
    decode_reply(&reply, &request.request_id_text())
}

/// The two read-only Windows queries of one observation.
struct Sources<A, S> {
    /// Every present LampArray interface.
    arrays: A,
    /// The user's Dynamic Lighting switch.
    setting: S,
}

impl<A, S> Sources<A, S>
where
    A: Fn() -> io::Result<Vec<Endpoint>>,
    S: Fn() -> io::Result<UserSetting>,
{
    /// How many exact arrays are present. An array Windows does not identify
    /// may be the missing one, so it fails an observation that found none.
    fn exact(&self, product_id: u16) -> Result<usize, Notice> {
        let endpoints = (self.arrays)().map_err(|error| failed(&error))?;
        exact_arrays(&endpoints, product_id).ok_or(Notice::UnidentifiedArray)
    }

    fn setting(&self) -> Result<UserSetting, Notice> {
        (self.setting)().map_err(|error| Notice::SettingUnreadable(error.raw_os_error()))
    }
}

fn failed(error: &io::Error) -> Notice {
    Notice::ObservationFailed(error.raw_os_error())
}

/// Managed `ObserveAsync`: observe, report a changed advisory, then sleep
/// until the next observation or a change of the feed. Origin loss (`verify`)
/// ends the role; every other failure is reported and retried.
///
/// `send` makes one report, answering with the Service's status; a refusal is
/// an error.
async fn poll<A, S>(
    feed: &Feed,
    sources: &Sources<A, S>,
    mut send: impl AsyncFnMut(&'static LampArray, Advisory) -> io::Result<u8>,
    verify: impl Fn() -> io::Result<()>,
    mut report: impl FnMut(Notice),
) -> io::Result<()>
where
    A: Fn() -> io::Result<Vec<Endpoint>>,
    S: Fn() -> io::Result<UserSetting>,
{
    let mut changes = feed.subscribe();
    // The failure last reported, so one that repeats every interval is one
    // line. An observation that ends without a failure clears it.
    let mut last_failure = None;
    // Managed `lastObservation`: an observation is reported when it changed
    // since the model became eligible.
    let mut last_seen = None;
    loop {
        // Everything the loop is about to read is at least as new as this.
        changes.borrow_and_update();
        let Some(eligible) = feed.observe() else {
            if changes.changed().await.is_err() {
                return Ok(());
            }
            continue;
        };
        verify()?;
        let seen = |exact| (eligible.generation, exact);
        let step = async {
            let exact = sources.exact(eligible.array.product_id)?;
            if !feed.current(eligible.generation) {
                return Ok(());
            }
            if last_seen.replace(seen(exact)) != Some(seen(exact)) {
                report(Notice::Observed {
                    exact: u32::try_from(exact).unwrap_or(u32::MAX),
                });
            }
            let Some(advisory) = classify(exact, sources.setting()?) else {
                return Ok(());
            };
            if !feed.wants(eligible.generation, advisory) {
                return Ok(());
            }
            match send(eligible.array, advisory).await {
                Ok(wire::STORED) => Ok(()),
                Ok(status) => Err(Notice::NotRecorded(status)),
                Err(error) => Err(Notice::RequestFailed(error.kind())),
            }
        };
        let failure = step.await.err();
        if last_failure != failure
            && let Some(notice) = failure
        {
            report(notice);
        }
        last_failure = failure;
        let interval = match failure {
            // The Service answered, so asking again soon changes nothing.
            None | Some(Notice::NotRecorded(_)) => OBSERVATION_INTERVAL,
            Some(_) => FAILURE_RETRY_INTERVAL,
        };
        // `Err` is the interval's end; a feed that is gone ends the role.
        if let Ok(Err(_)) = timeout(interval, changes.changed()).await {
            return Ok(());
        }
    }
}
