//! Selected installed special-keys role: managed `SpecialKeyBindingSource`
//! and `SpecialKeyActionExecutor`. The signed-in user's session owns the
//! current-user preference file and the keyboard input that names a pressed
//! key; this Agent role keeps the bindings current and runs
//! the bound action of a press: an effect on the user's own desktop, or the
//! typed Service requests the Service already serves (AGENTS.md architecture
//! rules 1 and 2). It touches no hardware.
//!
//! The parts of managed's special keys:
//! - `bindings` and `source`: the per-user binding file and its reader.
//! - `status`: which keys the Service lets the Agent bind (managed
//!   `IsSpecialKeyInputAdmitted`). The native Service publishes a slot only
//!   when built with `service-special-key-bindings-v1` and while its Driver
//!   mode is confirmed; otherwise every key is passed through.
//! - `feed`: the press queue the input stage fills, bounded and cleared on a
//!   reconnect.
//! - `plan`: the effect a press selects.
//! - `effects`: the effects on the user's desktop: injected keys, text and
//!   mouse input, the microphone, and opening an application or website.
//! - `lighting`: the settings the next keyboard lighting effect has.
//! - this module: the role. Its Service transport runs on its own thread, as
//!   the other reporting roles', and the binding file is read on a thread of
//!   its own, so neither a slow Service nor a slow disk holds up the other, and
//!   neither holds up a press.
//! - `input`: the input stage that names a press: the keyboard hook, Raw Input
//!   and the Fn-layer reports, over the platform crate's shared sink. Fn is
//!   the Agent's one observer (`function_key`), shared with the function row.
use std::{io, sync::Arc, time::Duration};

use openblade_domain::profile_set::LightingSettings;
use openblade_platform_windows::{
    agent_diagnostics::{ActionFailure, Event, SpecialKeysNotice as Notice, record},
    key_input::Sequence,
};
use openblade_windows_host::reporter_pipe::Response;
use tokio::{
    sync::{oneshot, watch},
    time::{Instant, timeout},
};

use super::{
    feature_lifetime::stopped,
    lighting::{status_of, verified},
    origin_error,
    scm_peer::WindowsInstalledServiceAuthority,
    service_client::{self, REPORT_REPLY_BUDGET, ReportChannel, StatusUpdate},
    transport_thread, verify_origin,
};
use crate::service_status::random_guid;
use effects::{Desktop, Input};
use feed::Press;
use lighting::Lighting;
use plan::{Plan, default_plan, plan};
use source::{DiskFile, File, Outcome, Poller};

mod bindings;
mod effects;
mod feed;
mod input;
mod lighting;
mod plan;
mod source;
mod status;
#[cfg(test)]
mod tests;
mod wire;

pub(crate) use feed::Feed;
pub(crate) use source::Bound;

/// Whether the special keys publish an M4 press of `device` now: the status
/// admits M4 for that model and a binding or the model overrides it. Managed
/// `ProcessHid` ends such a packet before the RZ09-0581 performance decoder.
#[cfg(feature = "agent-performance-shortcut-v1")]
pub(crate) fn overrides_m4(
    feed: Arc<Feed>,
    bound: Arc<Bound>,
) -> impl Fn(openblade_domain::function_row::Device) -> bool + Send + Sync {
    use openblade_domain::special_keys::Slot;
    move |device| {
        feed.device() == Some(device)
            && feed.admits(Slot::M4)
            && input::overrides(Some(device), Slot::M4, &bound)
    }
}

/// Managed `UiPreferenceStore.DefaultPath`.
const DIRECTORY: &str = "OpenBlade";
const PREFERENCES: &str = "preferences.json";

/// How long a stop waits for the binding reader, which may be inside a read
/// that the disk has not answered: it releases itself when it returns.
const RETIRE: Duration = Duration::from_secs(2);

/// Hand a verified, fresh status to the feed. A reconnect keeps the admission
/// and forgets the queued presses (managed keeps them; see the deviation list
/// in docs/windows-native-agent-special-keys.md). A status that
/// fails verification withdraws the admission and then ends the watcher with
/// its error.
pub(crate) fn publish_status(
    feed: &Feed,
    update: &StatusUpdate,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let snapshot = verified(update, verify);
    match &snapshot {
        Ok(Some(snapshot)) => {
            let fields = snapshot.special_keys();
            feed.admit_laptop_keys(status::laptop_keys(&fields));
            feed.connected(status::decode(&fields));
        }
        Ok(None) => feed.forget(),
        Err(_) => feed.withdrawn(),
    }
    snapshot.map(drop)
}

/// The installed role.
pub(in crate::session_native) async fn run(
    origin: Arc<crate::loaded_origin::Origin>,
    stop: watch::Receiver<bool>,
    feed: Arc<Feed>,
    bound: Arc<Bound>,
    function_key: Arc<super::function_key::FunctionKey>,
) -> io::Result<()> {
    verify_origin(&origin)?;
    let path = super::user_environment::local_app_data()?
        .join(DIRECTORY)
        .join(PREFERENCES);
    // The reader ends with the transport as well as with the Agent: a role
    // that ended on its own must not leave a thread polling.
    let (retire, retired) = watch::channel(false);
    let input = {
        let (feed, bound, mut stop, mut retired) = (
            Arc::clone(&feed),
            Arc::clone(&bound),
            stop.clone(),
            retired.clone(),
        );
        async move {
            let shared = Arc::new(input::Shared::new(function_key));
            tokio::select! {
                result = input::supervise(
                    &feed,
                    &bound,
                    &shared,
                    input::Windows,
                    &mut stop,
                    |notice| record(Event::SpecialKeys(notice)),
                ) => result,
                () = stopped(&mut retired) => Ok(()),
            }
        }
    };
    let reader = read_bindings(
        Poller::new(DiskFile(path), Arc::clone(&bound)),
        stop.clone(),
        retired,
        |notice| record(Event::SpecialKeys(notice)),
        RETIRE,
    );
    let transport = async {
        let result = transport_thread::host("OpenBlade special keys", move || {
            transport(origin, stop, feed, bound)
        })
        .await;
        let _ = retire.send(true);
        result
    };
    let (transport, reader, input) = tokio::join!(transport, reader, input);
    transport.and(reader).and(input)
}

async fn transport(
    origin: Arc<crate::loaded_origin::Origin>,
    mut stop: watch::Receiver<bool>,
    feed: Arc<Feed>,
    bound: Arc<Bound>,
) -> io::Result<()> {
    let authority =
        WindowsInstalledServiceAuthority::from_agent(Arc::clone(&origin)).map_err(origin_error)?;
    let mut channel = ReportChannel::new(Some(&authority));
    // A Service that is not running yet is acquired again by the first request.
    let _ = channel.prime();
    let verify = || verify_origin(&origin);
    let mut service = Installed {
        channel: &mut channel,
        authority: &authority,
        stop: stop.clone(),
    };
    let mut desktop = effects::Windows;
    let work = drain(
        &feed,
        &bound,
        &mut service,
        &mut desktop,
        &verify,
        |notice| record(Event::SpecialKeys(notice)),
    );
    tokio::select! {
        biased;
        () = stopped(&mut stop) => Ok(()),
        result = work => result,
    }
}

/// The Service requests a press can need, behind a port. Production is
/// `Installed`; tests script it and never reach a pipe.
trait Service {
    /// `cyclePerformanceShortcut`: the `ControlOperationStatus`.
    async fn cycle_performance(&mut self) -> io::Result<u8>;
    /// Managed `GetStatusAsync().GamingModeEnabled`, read fresh.
    async fn gaming_mode(&mut self) -> io::Result<Option<bool>>;
    /// `applyOneShotLaptopControl` for Gaming mode: the `ControlOperationStatus`.
    async fn set_gaming_mode(&mut self, enabled: bool) -> io::Result<u8>;
    /// Managed `GetStatusAsync`'s lighting effects and desired lighting, read
    /// fresh.
    async fn lighting(&mut self) -> io::Result<Lighting>;
    /// `setLightingOverride` until the power source changes: the
    /// `ControlOperationStatus`.
    async fn set_lighting(&mut self, settings: &LightingSettings) -> io::Result<u8>;
}

struct Installed<'a, 'b> {
    channel: &'a mut ReportChannel<'b>,
    authority: &'b WindowsInstalledServiceAuthority,
    stop: watch::Receiver<bool>,
}

impl Installed<'_, '_> {
    /// One request over the held generation: the Service's status for it; a
    /// refusal is an error.
    async fn send(&mut self, (request_id, payload): (String, Vec<u8>)) -> io::Result<u8> {
        let reply = self
            .channel
            .exchange_on(
                &payload,
                || Ok(Instant::now() + REPORT_REPLY_BUDGET),
                service_client::connect_installed,
                service_client::installed_peer,
            )
            .await?;
        status_of(Response::decode(&reply, &request_id)?)
    }

    async fn status(&mut self) -> io::Result<service_client::StatusObservation> {
        service_client::get_status(Some(self.authority), stopped(&mut self.stop)).await
    }
}

impl Service for Installed<'_, '_> {
    async fn cycle_performance(&mut self) -> io::Result<u8> {
        self.send(wire::cycle_performance(random_guid()?)?).await
    }

    async fn gaming_mode(&mut self) -> io::Result<Option<bool>> {
        let observed = self.status().await?;
        Ok(status::gaming_mode(&observed.snapshot.special_keys()))
    }

    async fn set_gaming_mode(&mut self, enabled: bool) -> io::Result<u8> {
        self.send(wire::gaming_mode(random_guid()?, enabled)?).await
    }

    async fn lighting(&mut self) -> io::Result<Lighting> {
        let observed = self.status().await?;
        status::lighting(&observed.snapshot.special_keys())
    }

    async fn set_lighting(&mut self, settings: &LightingSettings) -> io::Result<u8> {
        self.send(wire::lighting(random_guid()?, settings)?).await
    }
}

/// Run each queued press in order, one at a time, as managed's pump does. A
/// press whose action fails is reported and the next one runs: the failure is
/// of that press alone. Origin loss (`verify`) ends the role; every other
/// failure is reported once while it repeats.
async fn drain(
    feed: &Feed,
    bound: &Bound,
    service: &mut impl Service,
    desktop: &mut impl Desktop,
    verify: &impl Fn() -> io::Result<()>,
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
        let Some(press) = feed.next() else {
            if changes.changed().await.is_err() {
                return Ok(());
            }
            continue;
        };
        let bindings = bound.current();
        let (slot, plan) = match press {
            Press::Bound(slot) => (slot, plan(slot, bindings.action(slot))),
            Press::Laptop(slot) => (slot, default_plan(slot)),
        };
        match execute(plan, service, desktop).await {
            Ok(()) => last = None,
            Err(failure) => note(Notice::ActionFailed(slot, failure), &mut last),
        }
    }
}

/// Managed `ExecuteAsync`'s effect for a plan, and `EnsureAccepted` for the
/// Service's answer.
async fn execute(
    plan: Plan<'_>,
    service: &mut impl Service,
    desktop: &mut impl Desktop,
) -> Result<(), ActionFailure> {
    fn accepted(result: io::Result<u8>) -> Result<(), ActionFailure> {
        match result {
            Err(error) => Err(ActionFailure::RequestFailed(error.kind())),
            Ok(status) if status >= wire::BLOCKED => Err(ActionFailure::NotAccepted(status)),
            Ok(_) => Ok(()),
        }
    }
    match plan {
        Plan::Nothing => Ok(()),
        Plan::ValueRequired => Err(ActionFailure::ValueRequired),
        Plan::Shortcut(text) => effects::shortcut(text, desktop),
        Plan::Text(text) => effects::send(Input::Text(text), desktop),
        Plan::Mouse(action) => effects::send(Input::Mouse(action), desktop),
        Plan::Media(key) => effects::send(Input::Keys(Sequence::tap(key)), desktop),
        Plan::ToggleMicrophone => effects::microphone(desktop).await,
        Plan::Application(target) => effects::launch(target, false, desktop).await,
        Plan::Website(target) => effects::launch(target, true, desktop).await,
        Plan::CyclePowerMode => accepted(service.cycle_performance().await),
        Plan::ToggleGamingMode => {
            let enabled = service
                .gaming_mode()
                .await
                .map_err(|error| ActionFailure::RequestFailed(error.kind()))?
                .ok_or(ActionFailure::GamingModeUnavailable)?;
            accepted(service.set_gaming_mode(!enabled).await)
        }
        Plan::CycleLightingEffect => {
            let lighting = service
                .lighting()
                .await
                .map_err(|error| ActionFailure::RequestFailed(error.kind()))?;
            let next = lighting::next(&lighting).ok_or(ActionFailure::LightingUnavailable)?;
            accepted(service.set_lighting(&next).await)
        }
    }
}

/// Keep the bindings current until `stop` or `retired`: poll the file on a
/// thread of its own and join it, waiting at most `retire` for a thread that
/// is inside a read. A thread that does not return in time finishes alone and
/// holds nothing but the shared bindings.
async fn read_bindings<F: File + Send + 'static>(
    mut poller: Poller<F>,
    mut stop: watch::Receiver<bool>,
    mut retired: watch::Receiver<bool>,
    report: impl Fn(Notice) + Send + 'static,
    retire: Duration,
) -> io::Result<()> {
    let (halt, halted) = std::sync::mpsc::channel::<()>();
    let (done_tx, done) = oneshot::channel();
    let thread = std::thread::Builder::new()
        .name("OpenBlade special-key bindings".into())
        .spawn(move || {
            loop {
                let now = std::time::Instant::now();
                if poller.poll(now) == Outcome::Failed {
                    report(Notice::BindingsUnreadable);
                }
                // A message or a closed channel is the stop.
                if !matches!(
                    halted.recv_timeout(poller.wait(std::time::Instant::now())),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
            let _ = done_tx.send(());
        })?;
    tokio::select! {
        () = stopped(&mut stop) => (),
        () = stopped(&mut retired) => (),
    }
    drop(halt);
    match timeout(retire, done).await {
        Ok(_) => thread
            .join()
            .map_err(|_| io::Error::other("special-key binding reader panicked")),
        // The thread releases itself when its read returns.
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "special-key binding reader did not retire",
        )),
    }
}
