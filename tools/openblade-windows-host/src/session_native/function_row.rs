//! Selected installed function-row role: the Windows-hook backend on exact
//! RZ09-0581 and RZ09-0528, driven by the Service's confirmed keyboard Driver
//! mode and the keyboard's Fn reports (managed `WindowsReactiveKeyboardSource`
//! with `FunctionRowKeyboardHookProcessor`), and the shared Synapse default Fn
//! layer on every catalogued model (managed `Blade18DefaultFnInputState`),
//! which runs first in the same hook.
//! AGENTS.md architecture rule 1: the Service alone owns Driver mode and the
//! Agent consumes its confirmed status only. Any unknown status passes every
//! key through.
//!
//! Layers:
//! - `admission` turns verified, fresh status and the shared Fn observer
//!   (`function_key`) into the hook's two expiring observations, the row's
//!   and the layer's, and invalidates them on reconnect, staleness or stop.
//!   The layer reads its own Fn from the keyboard's report 4 through the
//!   hook's Raw Input feed.
//! - `preference` reads the per-user backend choice (managed
//!   `SpecialKeyBindingSource.FunctionRowBackend`).
//! - `ownership` refuses installation while the Razer-driver coordinator or a
//!   driver journal may still own the function row (managed
//!   `WindowsFunctionRowOwnershipGuard` and `CanTransferFunctionRowOwnership`).
//! - `effects` performs every admitted action as managed
//!   `FunctionRowActionExecutor` does: the injected keys (`media`), the
//!   keyboard brightness step and the display-brightness usage through the
//!   Service (`service`), and the display brightness WMI fallback in a build
//!   that also selects the manual brightness write (`display_brightness`).
//!   The layer's navigation keys and touchpad toggle inject keys, and Fn+P
//!   goes to the performance shortcut role when it is built (`effects`).
//! - `refresh` queues Fn+R and cycles the refresh rate on its own worker, in
//!   a build that also selects the manual refresh-rate write.
//! - `host` owns the hook and worker threads and their retirement.
//! - `status` writes the function-row status the Tray reads.
//!
//! The renewal tick runs on the Agent's shared runtime, beside the status
//! subscription whose idle checks it stands in for. The supervisor runs on its
//! own thread because it reads files and joins threads.
use super::feature_lifetime::stopped;
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

use openblade_platform_windows::agent_diagnostics::record;
use tokio::{
    sync::{oneshot, watch},
    time::MissedTickBehavior,
};

mod admission;
#[cfg(openblade_function_row_brightness)]
mod display_brightness;
mod effects;
mod host;
mod media;
mod ownership;
mod preference;
#[cfg(openblade_function_row_refresh)]
mod refresh;
mod status;
// The Razer-driver worker's relay, which only the driver role starts.
#[cfg(all(feature = "agent-snap-tap-driver-v1", not(test)))]
pub(crate) mod relay;
mod service;

#[cfg_attr(test, allow(unused_imports))]
pub(crate) use admission::{Admission, publish_status};
// The Service exchange and reply classification the driver relay shares.
#[cfg(feature = "agent-snap-tap-driver-v1")]
pub(crate) use service::{Reply, Request, STOP_REPLY_GRACE, display_usage};
// The action classification and performable sets the driver worker's pump
// shares with the Windows hook's effects.
#[cfg(feature = "agent-snap-tap-driver-v1")]
pub(crate) use {
    effects::{DISPLAY as DISPLAY_KEYS, Served, performable, served},
    media::{outcome as media_outcome, sequence as media_sequence},
    service::keyboard_brightness,
};

/// Fn+P's destination: the performance shortcut role's queue (managed
/// `publishPerformanceShortcut(FunctionP)`), from a build with both roles.
pub(crate) type PerformancePort = Arc<dyn Fn() + Send + Sync>;
/// Fn+R's destination: the refresh-rate worker's queue (`refresh`), from a
/// build with the refresh-rate write.
type RefreshPort = Arc<dyn Fn() + Send + Sync>;
use host::{Hooks, Supervisor, WindowsHooks};
use ownership::{Guard, JournalGuard};
use preference::{FilePreference, Preference};
use status::Publisher;

use super::{
    keyboard_status::{self, StatusFile},
    time,
};

/// Managed `UiPreferenceStore.DefaultPath` and the driver journal directory.
const DIRECTORY: &str = "OpenBlade";
const PREFERENCES: &str = "preferences.json";

#[derive(Clone, Copy)]
struct Timing {
    /// The admission lease is renewed this often while the status subscription
    /// stays open; `admission::LEASE` bounds a missed renewal.
    renew: Duration,
    /// The supervisor's poll while it has nothing to wait for.
    tick: Duration,
    /// The longest stop waits for the hook and worker threads to retire.
    retire: Duration,
}

impl Timing {
    const INSTALLED: Self = Self {
        renew: Duration::from_millis(500),
        tick: Duration::from_millis(100),
        // A stop withdraws a request that is not written yet, except a
        // release, and cuts the wait for the reply to a written one at
        // `STOP_REPLY_GRACE`. At worst a written display press is cut, the
        // neutralizing release and the key's release each fail to connect, and
        // the reset's is written and cut: three connections and two graces,
        // plus two seconds for the hook's 250 ms drain, the unhook and the
        // rest of the reset. That stays under the ten seconds the installed
        // relaunch waits for the Agent to exit.
        retire: Duration::from_millis(
            2000 + 3 * super::service_client::REPORT_CONNECT_BUDGET.as_millis() as u64
                + 2 * service::STOP_REPLY_GRACE.as_millis() as u64,
        ),
    };
}

/// The installed role. Its supervisor runs on a dedicated thread; the hook and
/// its action worker run on two more, joined before this returns.
pub(super) async fn run(
    origin: Arc<crate::loaded_origin::Origin>,
    stop: watch::Receiver<bool>,
    admission: Arc<Admission>,
    performance: Option<PerformancePort>,
    driver: Option<Arc<super::input_owner::InputOwner>>,
    #[cfg(openblade_function_row_display)] display_port: Arc<super::display_query::DisplayPort>,
) -> io::Result<()> {
    super::verify_origin(&origin)?;
    // Only keys whose action this build can perform now are suppressed. Fn+P
    // needs the performance shortcut role's queue.
    #[cfg(openblade_function_row_display)]
    effects::watch(&admission, performance.is_some(), &display_port);
    #[cfg(not(openblade_function_row_display))]
    effects::admit(&admission, performance.is_some(), false);
    // Closed, and its running cycle canceled, when this role ends.
    #[cfg(openblade_function_row_refresh)]
    let refresh = refresh::Refresh::start(display_port.clone(), &admission, record)?;
    #[cfg(openblade_function_row_refresh)]
    let refresh_port = Some(refresh.port());
    #[cfg(not(openblade_function_row_refresh))]
    let refresh_port = None;
    let directory = super::user_environment::local_app_data()?.join(DIRECTORY);
    let session = origin.session;
    #[cfg(openblade_function_row_brightness)]
    let display = display_brightness::DisplayBrightness::new(
        display_port,
        Arc::new(display_brightness::Osd::current_user(record)),
    );
    let status = StatusFile::new(&directory, keyboard_status::FUNCTION_ROW, session);
    let supervisor = Supervisor::new(
        WindowsHooks::new(
            record,
            Arc::clone(&origin),
            performance,
            refresh_port,
            #[cfg(openblade_function_row_brightness)]
            display,
        ),
        FilePreference::new(directory.join(PREFERENCES), record),
        // The Razer-driver coordinator's flags, when this build runs it.
        JournalGuard::new(directory, driver),
        move || super::user_environment::active_console(session),
        Arc::clone(&admission),
        record,
        &super::input_owner::WINDOWS_ROW_HOOKS,
    )
    .publishing(Publisher::new(
        Box::new(move |next| status.write(next)),
        time::now,
        record,
    ));
    serve(
        supervisor,
        admission,
        stop,
        || super::verify_origin(&origin),
        Timing::INSTALLED,
    )
    .await
}

/// Stop and wake for the supervisor thread.
struct Signals {
    stop: AtomicBool,
    wake: SyncSender<()>,
}

impl Signals {
    /// Pass-through first, then retire the hook: every key passes before the
    /// supervisor can see the stop and start the drain. The layer's queued
    /// actions end with it.
    fn retire(&self, admission: &Admission) {
        admission.invalidate();
        admission.cancel_layer_actions();
        self.stop.store(true, SeqCst);
        let _ = self.wake.try_send(());
    }
}

/// Invalidates, then retires the supervisor, on every exit, including a
/// dropped future.
struct Retire(Arc<Signals>, Arc<Admission>);

impl Drop for Retire {
    fn drop(&mut self) {
        self.0.retire(&self.1);
    }
}

async fn serve<H, P, G, L>(
    supervisor: Supervisor<H, P, G, L>,
    admission: Arc<Admission>,
    mut stop: watch::Receiver<bool>,
    verify: impl Fn() -> io::Result<()>,
    timing: Timing,
) -> io::Result<()>
where
    H: Hooks + Send + 'static,
    H::Running: Send,
    P: Preference + Send + 'static,
    G: Guard + Send + 'static,
    L: Fn() -> bool + Send + 'static,
{
    let (wake, wakes) = sync_channel(1);
    let signals = Arc::new(Signals {
        stop: AtomicBool::new(false),
        wake,
    });
    let _retire = Retire(Arc::clone(&signals), Arc::clone(&admission));
    let (exit_tx, mut exit) = oneshot::channel();
    let thread_signals = Arc::clone(&signals);
    let thread = thread::Builder::new()
        .name("OpenBlade function-row supervisor".into())
        .spawn(move || {
            let result = supervise(supervisor, &thread_signals, &wakes, timing.tick);
            let _ = exit_tx.send(result);
        })?;

    let mut renew = tokio::time::interval(timing.renew);
    // Windows `Instant` keeps counting through sleep. A burst would replay every
    // tick missed during a suspend back to back on the Agent's shared runtime;
    // one renewal after resume re-verifies just as well.
    renew.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut finished = None;
    let result = loop {
        tokio::select! {
            biased;
            () = stopped(&mut stop) => break Ok(()),
            owner = &mut exit => {
                // The supervisor ends only when asked; anything else is a failure.
                finished = Some(match owner {
                    Ok(Err(error)) => Err(error),
                    _ => Err(io::Error::other("function-row supervisor stopped unexpectedly")),
                });
                break Ok(());
            }
            _ = renew.tick() => {
                if let Err(error) = verify() {
                    break Err(error);
                }
                admission.renew(Instant::now());
            }
        }
    };
    signals.retire(&admission);
    let joined = match finished {
        Some(result) => result,
        None => match tokio::time::timeout(timing.retire, exit).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(io::Error::other("function-row supervisor panicked")),
            // The threads retire themselves when their OS calls return; the
            // Agent must not wait on them beyond the bound.
            Err(_) => {
                return result.and(Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "function-row hook did not retire",
                )));
            }
        },
    };
    thread
        .join()
        .map_err(|_| io::Error::other("function-row supervisor panicked"))?;
    result.and(joined)
}

/// The supervisor loop. Each step is bounded; it waits for a wake or a tick.
fn supervise<H, P, G, L>(
    mut supervisor: Supervisor<H, P, G, L>,
    signals: &Signals,
    wakes: &Receiver<()>,
    tick: Duration,
) -> io::Result<()>
where
    H: Hooks,
    P: Preference,
    G: Guard,
    L: Fn() -> bool,
{
    loop {
        let stopping = signals.stop.load(SeqCst);
        if supervisor.step(Instant::now(), stopping)? {
            return Ok(());
        }
        let _ = wakes.recv_timeout(tick);
    }
}

#[cfg(test)]
mod tests;
