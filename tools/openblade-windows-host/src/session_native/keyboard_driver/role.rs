//! The Agent's Razer-driver coordinator (managed `SnapTapProcessCoordinator`
//! for the RazerDriver backend with `RazerKeyboardDriverPreferenceSource`):
//! one helper process of this image for the union of the SnapTap and
//! function-row driver selections, supervised on its own thread beside the
//! Windows-hook SnapTap.
//!
//! - The helper is started hidden with the exact helper arguments and stops
//!   on the stop event this Agent sets for it, or on this Agent's exit.
//! - A launch waits for the Windows-hook SnapTap to transfer A/D
//!   (`hook.can_transfer_ownership`) and for the function row's Windows
//!   hook to retire every run that may own the row (`WINDOWS_ROW_HOOKS`).
//!   The worker of this image builds no function-row context yet
//!   (`system::ROW_CONTEXT`), so a function-row launch still publishes
//!   `WaitingForRelease`; the rest of driver slice 7 in
//!   `docs/windows-native-agent-snap-tap.md` lifts that.
//! - Every ownership change of the helper is announced through the owner's
//!   flags, which the function row reads to refresh its guard.
//! - At the Agent's stop the helper gets `RETIRE_WAIT` to end, not the full
//!   stop timeout, so the role retires before the installed relaunch gives up
//!   on the Agent; a helper still running then ends on the Agent's exit. A
//!   union change's stop wait ends at the Agent's stop too
//!   (`Surroundings::retiring`), leaving the helper to that retirement.
//! - A helper launched with the function row gets the Agent's end of its
//!   worker's relay (`relay`), started right after the launch and stopped
//!   when the helper is dropped, which settles a release its lost worker
//!   owed.
use std::{
    io::{self, Read as _},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    process::Child,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::{Receiver, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

use tokio::sync::{oneshot, watch};

use super::{
    arguments,
    coordinator::{Coordinator, Helpers, Running, STOP_TIMEOUT, Surroundings, transfer_gate},
    preference::{self, Selection},
    process::{self, Event, stop_name},
    system::ROW_CONTEXT,
};
use crate::session_native::{
    driver_journal::Features,
    feature_lifetime::stopped,
    input_owner::{InputOwner, WINDOWS_ROW_HOOKS},
    snap_tap::status::{DriverStatusFiles, Status},
    time::{self, Ticks},
    ui_preferences::{MAXIMUM_BYTES, PolledPreference},
};

const PREFERENCES: &str = "preferences.json";
const TICK: Duration = Duration::from_millis(100);
/// The helper's wait at the Agent's stop.
const RETIRE_WAIT: Duration = Duration::from_secs(4);
/// The role's whole retirement: a pass, the helper's wait and then its
/// relay's stop, which dropping the helper waits for.
const RETIRE: Duration = Duration::from_millis(7750);
#[cfg(feature = "agent-function-row-v1")]
const _: () = assert!(
    RETIRE.as_millis()
        > TICK.as_millis() + RETIRE_WAIT.as_millis() + super::relay::fence::FINISH.as_millis()
);
// The installed relaunch waits ten seconds for the Agent to exit.
const _: () = assert!(RETIRE.as_millis() < 10_000);

/// Starts the Agent's end of the function-row relay for the helper with
/// this process id (`function_row::relay`), in an Agent that runs the
/// function row. The relay serves until the returned value is dropped; a
/// relay that could not start is recorded there and is none here.
pub(crate) type RelayStart = Arc<dyn Fn(u32) -> Option<Box<dyn Send>> + Send + Sync>;

/// The installed role: supervises the helper until `stop`.
pub(crate) async fn run(
    directory: PathBuf,
    session: u32,
    image: PathBuf,
    hook: Arc<InputOwner>,
    owner: Arc<InputOwner>,
    mut stop: watch::Receiver<bool>,
    relay: Option<RelayStart>,
) -> io::Result<()> {
    let agent = std::process::id();
    let helpers = WindowsHelpers {
        image,
        agent,
        stop: Arc::new(Event::create(&stop_name(agent), true)?),
        relay,
    };
    let retiring = Arc::new(AtomicBool::new(false));
    let surroundings = WindowsSurroundings {
        files: DriverStatusFiles::new(&directory, session),
        hook,
        owner: Arc::clone(&owner),
        retiring: Arc::clone(&retiring),
    };
    let mut preference = preference::polled(directory.join(PREFERENCES));
    let coordinator = Coordinator::new(
        helpers,
        surroundings,
        agent,
        STOP_TIMEOUT,
        preference.poll(Instant::now()),
    )
    .owned_by(owner)
    .retiring_within(RETIRE_WAIT);

    let (wake, wakes) = sync_channel(1);
    let (exit_tx, exit) = oneshot::channel();
    let thread_retiring = Arc::clone(&retiring);
    let thread = thread::Builder::new()
        .name("OpenBlade Razer-driver coordinator".into())
        .spawn(move || {
            let retired = supervise(coordinator, preference, &thread_retiring, &wakes);
            let _ = exit_tx.send(retired);
        })?;
    // A supervision failure ends the coordinator, never the Agent's other
    // roles.
    stopped(&mut stop).await;
    retiring.store(true, SeqCst);
    let _ = wake.try_send(());
    let retired = match tokio::time::timeout(RETIRE, exit).await {
        Ok(Ok(retired)) => retired,
        Ok(Err(_)) => false,
        Err(_) => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Razer-driver coordinator did not retire",
            ));
        }
    };
    thread
        .join()
        .map_err(|_| io::Error::other("Razer-driver coordinator panicked"))?;
    if retired {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Razer-driver helper did not retire",
        ))
    }
}

/// The coordinator loop: true when the helper ended at the stop.
fn supervise<H: Helpers, S: Surroundings>(
    mut coordinator: Coordinator<H, S>,
    mut preference: PolledPreference<Selection>,
    retiring: &AtomicBool,
    wakes: &Receiver<()>,
) -> bool {
    let failure = loop {
        if retiring.load(SeqCst) {
            break None;
        }
        let pass = catch_unwind(AssertUnwindSafe(|| {
            coordinator.observe(preference.poll(Instant::now()));
            coordinator.step();
        }));
        if pass.is_err() {
            break Some(coordinator.supervision_failed());
        }
        let _ = wakes.recv_timeout(TICK);
    };
    if failure.is_some() {
        // Managed stops its helper when supervision fails, then waits for
        // cancellation.
        let retired = coordinator.shutdown(failure);
        while !retiring.load(SeqCst) {
            let _ = wakes.recv_timeout(TICK);
        }
        return retired;
    }
    coordinator.shutdown(None)
}

struct WindowsHelpers {
    image: PathBuf,
    agent: u32,
    stop: Arc<Event>,
    relay: Option<RelayStart>,
}

impl Helpers for WindowsHelpers {
    type Running = Helper;

    /// Managed `prepareChild` resets the stop the previous helper saw.
    fn start(&mut self, features: Features, retry: bool) -> io::Result<Helper> {
        self.stop.reset();
        let arguments = arguments::helper(self.agent, features, retry)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no helper features"))?;
        let child = process::hidden(&self.image, &arguments).spawn()?;
        let relay = self
            .relay
            .as_ref()
            .filter(|_| features.intersects(Features::FUNCTION_ROW))
            .and_then(|start| start(child.id()));
        Ok(Helper {
            child,
            stop: Arc::clone(&self.stop),
            _relay: relay,
        })
    }
}

struct Helper {
    child: Child,
    stop: Arc<Event>,
    /// Dropped after the helper's exit was observed, or at the Agent's stop.
    _relay: Option<Box<dyn Send>>,
}

impl Running for Helper {
    fn id(&self) -> u32 {
        self.child.id()
    }

    fn request_stop(&mut self) {
        self.stop.set();
    }

    fn wait(&mut self, timeout: Duration) -> Option<i32> {
        process::wait_child(&mut self.child, timeout)
    }
}

struct WindowsSurroundings {
    files: DriverStatusFiles,
    /// The Windows-hook SnapTap's flags.
    hook: Arc<InputOwner>,
    /// This coordinator's own flags, which announce its ownership changes.
    owner: Arc<InputOwner>,
    retiring: Arc<AtomicBool>,
}

/// The helper's joint status file, bounded as the Tray reads it.
fn read_joint(path: &Path) -> Option<Status> {
    let mut content = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAXIMUM_BYTES + 1)
        .read_to_end(&mut content)
        .ok()?;
    (content.len() as u64 <= MAXIMUM_BYTES)
        .then(|| Status::decode(&content))
        .flatten()
}

impl Surroundings for WindowsSurroundings {
    fn now(&self) -> Ticks {
        time::now()
    }

    /// The Agent never learns the function key's state, as managed's
    /// process-wide flag stays unset there.
    fn publish(&mut self, status: &Status, features: Features) -> bool {
        self.files.write(status, features, false).is_ok()
    }

    fn read_status(&mut self) -> Option<Status> {
        read_joint(self.files.joint_path())
    }

    fn can_start(&mut self, features: Features) -> bool {
        transfer_gate(features, &self.hook, &WINDOWS_ROW_HOOKS, ROW_CONTEXT)
    }

    fn ownership_changed(&mut self, cleanup_confirmed: bool) {
        self.owner.ownership_changed(cleanup_confirmed);
    }

    fn retiring(&self) -> bool {
        self.retiring.load(SeqCst)
    }
}
