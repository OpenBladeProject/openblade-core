//! Selected installed SnapTap role, Windows-hook backend: managed
//! `SnapTapProcessCoordinator` with `WindowsSnapTapPreferenceSource`,
//! `SnapTapInputHost` and `SnapTapWindowsHookLoop`, on the exact SnapTap
//! profiles (`openblade_platform_windows::snap_tap`). AGENTS.md architecture
//! rule 6, "SnapTap and function row".
//!
//! Layers:
//! - `preference` reads the per-user selection; the hook runs only while
//!   SnapTap is enabled with the WindowsHook backend.
//! - `coordinator` owns one worker: Off generations are the only restart
//!   authority, and any unrequested or unsuccessful exit latches.
//! - `worker` runs one hook lifetime: a fresh preference read, the shared
//!   managed mutexes, the driver journal guard, the policy's exact-host
//!   admission, the ownership `marker` and the platform hook loop.
//! - `publisher` writes the worker's `status` off the hook thread.
//! - `system` supplies Windows evidence.
//!
//! Deliberate differences from managed:
//! - The worker is a thread of the Agent, not a helper process. Its hook is
//!   its own `WH_KEYBOARD_LL` on its own thread, beside the function row's
//!   and the special keys' hooks; the key sets are disjoint and every hook
//!   passes other and injected keys on, so their order does not matter.
//! - Managed keeps its marker only when its own helper process ends abruptly.
//!   Here the hook ends with the Agent, so a crash, a forced end or a sign-out
//!   while armed leaves it. The next lifetime of the same Windows boot releases
//!   it once that Agent process is proven gone and every input reads released
//!   (`marker::settle_ended_owner`). That needs no helper process: Windows
//!   removes a low-level hook with its process, and a helper would not outlive a
//!   sign-out either. A lifetime that ended uncleanly in a living Agent, or
//!   outlived its stop there, latches its marker, so `RecoveryRequired` stays
//!   until Windows restarts.
//! - With `agent-snap-tap-driver-v1` the Razer-driver coordinator
//!   (`keyboard_driver::role`) runs beside this one: each gates its launch
//!   on the other's transfer flags (managed `canStartChild`,
//!   `input_owner`). Without it nothing gates a launch on them, and the
//!   worker's driver journal guard (`driver_journal`) still refuses while a
//!   journal of this boot may own A/D.
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

use tokio::sync::{oneshot, watch};

use super::feature_lifetime::stopped;
use super::keyboard_status::StatusFile;
use super::time;
use super::ui_preferences::PolledPreference;
use coordinator::{Coordinator, Exit, Running, STOP_TIMEOUT, Workers};
use marker::MarkerFile;
use preference::Selection;
use publisher::{FINISH, Publisher};
use status::Status;
use worker::{HookLoop, Machine, PANICKED, Stop};

mod coordinator;
pub(super) mod marker;
mod preference;
pub(super) mod publisher;
pub(super) mod status;
pub(super) mod system;
mod worker;

/// Managed `UiPreferenceStore.DefaultPath` and the journal directory.
const DIRECTORY: &str = "OpenBlade";
const PREFERENCES: &str = "preferences.json";
/// The supervisor's poll for preference changes and worker exits.
const TICK: Duration = Duration::from_millis(100);
/// The longest the role waits for the supervisor at stop: the worker's stop
/// timeout, its final status write, and margin. It stays under the ten
/// seconds the installed relaunch waits for the Agent to exit.
const RETIRE: Duration = Duration::from_secs(6);

/// The installed role. The supervisor runs on its own thread and each hook
/// lifetime on another; both end before this returns, within `RETIRE`.
/// With the function row in the same Agent, `function_row` is its
/// admission, which the Razer-driver helpers' relays serve from, and with
/// the brightness write `brightness` is the panel route their steps take.
pub(super) async fn run(
    origin: Arc<crate::loaded_origin::Origin>,
    stop: watch::Receiver<bool>,
    driver: Option<Arc<super::input_owner::InputOwner>>,
    #[cfg(all(
        feature = "agent-snap-tap-driver-v1",
        feature = "agent-function-row-v1"
    ))]
    function_row: Arc<super::function_row::Admission>,
    #[cfg(all(
        feature = "agent-snap-tap-driver-v1",
        openblade_function_row_brightness
    ))]
    brightness: Arc<super::display_query::DisplayPort>,
) -> io::Result<()> {
    super::verify_origin(&origin)?;
    let directory = super::user_environment::local_app_data()?.join(DIRECTORY);
    let status = Arc::new(status::snap_tap_file(&directory, origin.session));
    let publish_status = Arc::clone(&status);
    let workers = HookWorkers {
        directory: directory.clone(),
        status,
        supervisor: Arc::new(()),
    };
    let coordinator = Coordinator::new(
        workers,
        move |status: &Status| publish_status.write(status).is_ok(),
        time::now,
        std::process::id(),
        STOP_TIMEOUT,
    );
    let preference = preference::polled(directory.join(PREFERENCES));
    // A supervisor that failed cannot tell how its hook ended.
    let marker = MarkerFile::new(&directory);
    let outlived = move || marker.latch_outlived();
    let Some(driver) = driver else {
        return serve(coordinator, preference, stop, TICK, RETIRE, outlived).await;
    };
    let hook = coordinator.owner();
    let coordinator = coordinator.gated_by(Arc::clone(&driver));
    #[cfg(all(feature = "agent-snap-tap-driver-v1", not(test)))]
    {
        #[cfg(feature = "agent-function-row-v1")]
        let relay = Some(super::function_row::relay::starter(
            Arc::clone(&origin),
            function_row,
            #[cfg(openblade_function_row_brightness)]
            brightness,
        ));
        #[cfg(not(feature = "agent-function-row-v1"))]
        let relay = None;
        let (windows_hook, razer_driver) = tokio::join!(
            serve(
                coordinator,
                preference,
                stop.clone(),
                TICK,
                RETIRE,
                outlived
            ),
            super::keyboard_driver::role::run(
                directory,
                origin.session,
                origin.image.clone(),
                hook,
                driver,
                stop,
                relay,
            ),
        );
        windows_hook.and(razer_driver)
    }
    #[cfg(not(all(feature = "agent-snap-tap-driver-v1", not(test))))]
    {
        let _ = hook;
        #[cfg(all(
            feature = "agent-snap-tap-driver-v1",
            feature = "agent-function-row-v1"
        ))]
        let _ = function_row;
        #[cfg(all(
            feature = "agent-snap-tap-driver-v1",
            openblade_function_row_brightness
        ))]
        let _ = brightness;
        serve(coordinator, preference, stop, TICK, RETIRE, outlived).await
    }
}

/// Stop and wake for the supervisor thread.
struct Signals {
    stop: AtomicBool,
    wake: SyncSender<()>,
}

impl Signals {
    fn retire(&self) {
        self.stop.store(true, SeqCst);
        let _ = self.wake.try_send(());
    }
}

/// Retires the supervisor on every exit, including a dropped future.
struct Retire(Arc<Signals>);

impl Drop for Retire {
    fn drop(&mut self) {
        self.0.retire();
    }
}

/// `outlived` runs before an error returns: the supervisor failed, or it or its
/// hook thread did not end in time.
async fn serve<W>(
    coordinator: Coordinator<W, impl FnMut(&Status) -> bool + Send + 'static>,
    preference: PolledPreference<Selection>,
    stop: watch::Receiver<bool>,
    tick: Duration,
    retire: Duration,
    outlived: impl FnOnce(),
) -> io::Result<()>
where
    W: Workers + Send + 'static,
    W::Running: Send,
{
    let served = serve_until_stopped(coordinator, preference, stop, tick, retire).await;
    if served.is_err() {
        outlived();
    }
    served
}

async fn serve_until_stopped<W>(
    coordinator: Coordinator<W, impl FnMut(&Status) -> bool + Send + 'static>,
    preference: PolledPreference<Selection>,
    mut stop: watch::Receiver<bool>,
    tick: Duration,
    retire: Duration,
) -> io::Result<()>
where
    W: Workers + Send + 'static,
    W::Running: Send,
{
    let (wake, wakes) = sync_channel(1);
    let signals = Arc::new(Signals {
        stop: AtomicBool::new(false),
        wake,
    });
    let _retire = Retire(Arc::clone(&signals));
    let (exit_tx, exit) = oneshot::channel();
    let thread_signals = Arc::clone(&signals);
    let thread = thread::Builder::new()
        .name("OpenBlade SnapTap supervisor".into())
        .spawn(move || {
            let retired = supervise(coordinator, preference, &thread_signals, &wakes, tick);
            let _ = exit_tx.send(retired);
        })?;
    // A supervision failure ends the supervisor, never the Agent's other
    // roles: this waits for the stop either way (managed waits for
    // cancellation).
    stopped(&mut stop).await;
    signals.retire();
    let retired = match tokio::time::timeout(retire, exit).await {
        Ok(Ok(retired)) => retired,
        Ok(Err(_)) => false,
        Err(_) => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "SnapTap supervisor did not retire",
            ));
        }
    };
    thread
        .join()
        .map_err(|_| io::Error::other("SnapTap supervisor panicked"))?;
    if retired {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "SnapTap hook did not retire",
        ))
    }
}

/// The supervisor loop: true when no worker outlived the stop.
fn supervise<W: Workers>(
    mut coordinator: Coordinator<W, impl FnMut(&Status) -> bool>,
    mut preference: PolledPreference<Selection>,
    signals: &Signals,
    wakes: &Receiver<()>,
    tick: Duration,
) -> bool {
    let failure = loop {
        if signals.stop.load(SeqCst) {
            break None;
        }
        let pass = catch_unwind(AssertUnwindSafe(|| {
            let selection = preference.poll(Instant::now());
            coordinator.observe(selection.windows_hook());
            coordinator.step(selection.windows_backend());
        }));
        if pass.is_err() {
            break Some(coordinator.supervision_failed());
        }
        let _ = wakes.recv_timeout(tick);
    };
    if failure.is_some() {
        // Managed stops its helper when supervision fails and then waits for
        // cancellation without supervising.
        let retired = coordinator.shutdown(failure);
        while !signals.stop.load(SeqCst) {
            let _ = wakes.recv_timeout(tick);
        }
        return retired;
    }
    coordinator.shutdown(None)
}

/// Production workers: each hook lifetime on its own thread.
struct HookWorkers {
    directory: PathBuf,
    status: Arc<StatusFile>,
    /// Workers stop when the supervisor that owns this is gone.
    supervisor: Arc<()>,
}

struct HookThread {
    stop: Arc<AtomicBool>,
    exit: Receiver<Exit>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Workers for HookWorkers {
    type Running = HookThread;

    fn outlived(&mut self) {
        MarkerFile::new(&self.directory).latch_outlived();
    }

    fn start(&mut self) -> io::Result<HookThread> {
        let flag = Arc::new(AtomicBool::new(false));
        let stop = Stop {
            flag: Arc::clone(&flag),
            supervisor: Arc::downgrade(&self.supervisor),
        };
        let directory = self.directory.clone();
        let status = Arc::clone(&self.status);
        let (exit_tx, exit) = sync_channel(1);
        let thread = thread::Builder::new()
            .name("OpenBlade SnapTap hook".into())
            .spawn(move || {
                let mut machine = system::Windows::new(directory.clone());
                let exit = hook_lifetime(
                    &mut machine,
                    &mut system::WindowsHook,
                    &MarkerFile::new(&directory),
                    &stop,
                    Box::new(move |value: &Status| status.write(value)),
                );
                let _ = exit_tx.send(exit);
            })?;
        Ok(HookThread {
            stop: flag,
            exit,
            thread: Some(thread),
        })
    }
}

/// One worker run and its final status flush.
fn hook_lifetime<M: Machine>(
    machine: &mut M,
    hook: &mut dyn HookLoop,
    marker: &MarkerFile,
    stop: &Stop,
    write: publisher::Write,
) -> Exit {
    let Ok(mut publisher) = Publisher::start(write, std::process::id(), time::now) else {
        return Exit {
            code: worker::FAILED,
            terminal: None,
        };
    };
    let code = worker::run(machine, hook, marker, stop, &mut publisher);
    let finished = publisher.finish(FINISH);
    Exit {
        code,
        terminal: finished.terminal,
    }
}

impl Running for HookThread {
    fn request_stop(&mut self) {
        self.stop.store(true, SeqCst);
    }

    fn wait(&mut self, timeout: Duration) -> Option<Exit> {
        let exit = match self.exit.recv_timeout(timeout) {
            Ok(exit) => exit,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return None,
            // The thread ended without reporting: it panicked.
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Exit {
                code: PANICKED,
                terminal: None,
            },
        };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        Some(exit)
    }
}

#[cfg(test)]
mod tests;
