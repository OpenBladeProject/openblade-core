//! Selected installed performance-shortcut role: the physical performance
//! shortcuts of managed `WindowsReactiveKeyboardSource` and
//! `ServiceReactiveLightingLoop`. The RZ09-0581 (`02E0`) performance button
//! selects the next performance preset from the latest verified status and
//! stages it as the typed requests the Service already serves (AGENTS.md
//! architecture rules 1 and 2). It touches no hardware. Fn+P on every model
//! is the shared default Fn layer's (managed `Blade18DefaultFnInputState`),
//! which the function-row role's hook runs and which queues it here when
//! both roles are built.
//!
//! The parts:
//! - `input`: the Raw Input sink and the performance-button decoder, routed
//!   by the exact keyboard the sink classified. The RZ09-0581 Fn is the
//!   decoders' own state, as managed's; the shared observer (`function_key`)
//!   is only released at managed's reset points.
//! - `status`: what a verified status says, decoded once per status.
//! - `composition`: managed's chain, coalescing, previews, sends, refresh
//!   and notifications, over a Service port.
//! - `wire` and `notify`: the requests and the Tray notification.
//! - this module: the role. Its Service transport runs on its own thread with
//!   one report channel for the sends and one for the previews, so a preview
//!   never waits behind an override.
use std::{future::pending, io, sync::Arc, time::Duration};

use openblade_domain::performance_shortcut::{input::Source, pump::QUIET_PERIOD_MS};
use openblade_platform_windows::agent_diagnostics::{Event, record};
use openblade_windows_host::reporter_pipe::Response;
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, timeout},
};

use super::{
    feature_lifetime::stopped,
    function_key::{self, FunctionKey},
    lighting::verified,
    origin_error,
    scm_peer::WindowsInstalledServiceAuthority,
    service_client::{
        self, PerformanceObservation, REPORT_REPLY_BUDGET, ReportChannel, StatusUpdate,
    },
    transport_thread, verify_origin,
};
use crate::service_status::random_guid;
use composition::{Answer, Preview, Service};

mod composition;
mod input;
mod notify;
mod status;
#[cfg(test)]
mod tests;
mod wire;

pub(crate) use composition::Shortcuts;
pub(crate) use input::M4Override;
pub(crate) use notify::Notifier;
pub(crate) use status::Status;

/// How long a stop waits for the previews it cleared, as managed's last
/// clears run while its client closes.
const STOP_DRAIN: Duration = Duration::from_secs(2);

/// The composition and its preview queue, for the installed monitor.
pub(crate) fn create(function_key: Arc<FunctionKey>) -> (Arc<Shortcuts>, mpsc::Receiver<Preview>) {
    Shortcuts::new(
        QUIET_PERIOD_MS,
        Notifier::current_user(record),
        function_key,
        Box::new(|notice| record(Event::PerformanceShortcut(notice))),
    )
}

/// Fn+P from the default Fn layer in the function-row hook, which managed's
/// layer publishes to this same queue as `FunctionP`.
#[cfg(feature = "agent-function-row-v1")]
pub(crate) fn function_p(shortcuts: Arc<Shortcuts>) -> super::function_row::PerformancePort {
    Arc::new(move || shortcuts.queue(Source::FunctionP))
}

/// Hand a verified, fresh status to the composition. A reconnect resets the
/// Fn input, and so does a status that fails verification, whose error then
/// ends the watcher. The special keys, which this feature builds, read each
/// status first and return that error before this runs; the role then ends
/// with the watcher.
pub(crate) fn publish_status(
    shortcuts: &Shortcuts,
    update: &StatusUpdate,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let snapshot = verified(update, verify);
    shortcuts.observe(match &snapshot {
        Ok(Some(snapshot)) => Some(Status::decode(&snapshot.performance_shortcut())),
        Ok(None) | Err(_) => None,
    });
    snapshot.map(drop)
}

/// The installed role.
pub(in crate::session_native) async fn run(
    origin: Arc<crate::loaded_origin::Origin>,
    stop: watch::Receiver<bool>,
    shortcuts: Arc<Shortcuts>,
    queued: mpsc::Receiver<Preview>,
    m4_override: M4Override,
) -> io::Result<()> {
    verify_origin(&origin)?;
    let session = service_client::request_id_text(random_guid()?)?;
    let input = {
        let (shortcuts, mut stop) = (Arc::clone(&shortcuts), stop.clone());
        async move {
            let publish = {
                let shortcuts = Arc::clone(&shortcuts);
                Arc::new(move |source: Source| shortcuts.queue(source))
            };
            input::supervise(
                function_key::Windows,
                &m4_override,
                publish,
                &mut stop,
                |notice| record(Event::PerformanceShortcut(notice)),
            )
            .await
        }
    };
    let transport = transport_thread::host("OpenBlade performance shortcuts", move || {
        transport(origin, stop, shortcuts, queued, session)
    });
    with_transport(input, transport).await
}

/// Run the input only while the transport runs. A transport that ends,
/// cleanly or not (its thread or runtime did not start, it panicked, the
/// Service authority was refused, the origin changed), ends the input with
/// it, so no press is queued, previewed or shown that nothing will send; its
/// error is the role's.
async fn with_transport(
    input: impl Future<Output = io::Result<()>>,
    transport: impl Future<Output = io::Result<()>>,
) -> io::Result<()> {
    let (retire, mut retired) = watch::channel(false);
    let transport = async {
        let result = transport.await;
        let _ = retire.send(true);
        result
    };
    let input = async {
        tokio::select! {
            result = input => result,
            () = stopped(&mut retired) => Ok(()),
        }
    };
    let (transport, input) = tokio::join!(transport, input);
    transport.and(input)
}

async fn transport(
    origin: Arc<crate::loaded_origin::Origin>,
    mut stop: watch::Receiver<bool>,
    shortcuts: Arc<Shortcuts>,
    mut queued: mpsc::Receiver<Preview>,
    session: String,
) -> io::Result<()> {
    let authority =
        WindowsInstalledServiceAuthority::from_agent(Arc::clone(&origin)).map_err(origin_error)?;
    let mut sends_channel = ReportChannel::new(Some(&authority));
    let mut previews_channel = ReportChannel::new(Some(&authority));
    // A Service that is not running yet is acquired again by the first request.
    let _ = sends_channel.prime();
    let _ = previews_channel.prime();
    let observe = async || service_client::observe_state(Some(&authority), pending()).await;
    let mut sends = Installed {
        channel: &mut sends_channel,
        session: &session,
        observe: &observe,
    };
    let mut previews = Installed {
        channel: &mut previews_channel,
        session: &session,
        observe: &observe,
    };
    serve(
        &shortcuts,
        &mut queued,
        &mut sends,
        &mut previews,
        &|| verify_origin(&origin),
        &mut stop,
    )
    .await
}

/// Send presses and previews until `stop` or a failed `verify`, then cancel
/// the pending press and send the clears that leaves, for at most
/// [`STOP_DRAIN`]. A send the stop interrupts is dropped, never resent.
async fn serve(
    shortcuts: &Shortcuts,
    queued: &mut mpsc::Receiver<Preview>,
    sends: &mut impl Service,
    previews: &mut impl Service,
    verify: &impl Fn() -> io::Result<()>,
    stop: &mut watch::Receiver<bool>,
) -> io::Result<()> {
    let result = tokio::select! {
        biased;
        () = stopped(stop) => Ok(()),
        result = shortcuts.sends(sends, verify) => result,
        () = shortcuts.previews(queued, previews, false) => Ok(()),
    };
    shortcuts.stop();
    let _ = timeout(STOP_DRAIN, shortcuts.previews(queued, previews, true)).await;
    result
}

struct Installed<'a, 'b, O> {
    channel: &'a mut ReportChannel<'b>,
    session: &'a str,
    /// One read-only `observeState`, which the Service answers only with a
    /// readback made for it.
    observe: O,
}

impl<O> Installed<'_, '_, O> {
    /// One request over the held generation, which verifies again for it.
    async fn send(&mut self, (request_id, payload): wire::Request) -> io::Result<Answer> {
        let reply = self
            .channel
            .exchange_on(
                &payload,
                || Ok(Instant::now() + REPORT_REPLY_BUDGET),
                service_client::connect_installed,
                service_client::installed_peer,
            )
            .await?;
        Ok(
            match Response::decode(&reply, &request_id)?.control_result()? {
                Ok((status, message)) => Answer::Result(status, message),
                Err(error) => Answer::Refused(error),
            },
        )
    }
}

impl<O: AsyncFn() -> io::Result<PerformanceObservation>> Service for Installed<'_, '_, O> {
    async fn set_override(&mut self, value: &wire::Override) -> io::Result<Answer> {
        self.send(wire::set_override(random_guid()?, value)?).await
    }

    async fn cycle(&mut self, source: Source) -> io::Result<Answer> {
        self.send(wire::cycle(random_guid()?, source)?).await
    }

    /// Managed `RefreshConfirmedPerformanceAfterFailureAsync`. It only reads;
    /// a Service that has no fresh readback refuses, and nothing confirms the
    /// unconfirmed reply.
    async fn refresh(&mut self) -> io::Result<Status> {
        let observation = (self.observe)().await?;
        Ok(Status::decode(&observation.fresh()?.performance_shortcut()))
    }

    async fn preview(&mut self, generation: i64, preset: Option<i32>) -> io::Result<Answer> {
        let session = self.session;
        self.send(wire::preview(random_guid()?, session, generation, preset)?)
            .await
    }
}
