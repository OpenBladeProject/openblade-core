//! The helper and worker modes of the Agent image (managed
//! `SnapTapInputHost.Run` for the RazerDriver backend): the argument check,
//! the preference rejection, the parent, the stop signals, then either the
//! supervisor under its exclusion mutexes, or one worker behind its start
//! gate.
//!
//! Exit codes are managed's: 2 for arguments or a parent it refuses, 3 for
//! a preference that no longer selects these features, 4 for a Windows-hook
//! ownership marker that needs recovery, 1 for anything that fails, else
//! the supervisor's or worker's own code.
use std::{
    cell::RefCell,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use openblade_platform_windows::snap_tap::driver::{
    progress::Progress, protocol::HookRecord, session::RecordFailed,
};

use super::{
    arguments::{self, Arguments, Backend, INPUT, Mode, RAZER_DRIVER, WORKER},
    preference,
    process::{
        self, Event, Job, Ownership, Process, SharedProgress, admission_name, exclusion_names,
        heartbeat_name, progress_name, start_name, stop_name, trusted_parent,
    },
    publish::DriverPublish,
    supervisor::{
        evidence,
        files::{Directory, Store},
        run::{self, Supervisor},
    },
    system::{SupervisorMachine, WorkerMachine},
    worker::{self, Clock, Link, Publish, Unavailable},
};
use crate::session_native::{
    driver_journal::Features,
    input_release::{WindowsDesktop, desktop_released},
    live_process::{self, Observed},
    snap_tap::{
        marker::{MarkerFile, Settling},
        status::{State, joint_name},
        system::active_console,
    },
    time,
    ui_preferences::MAXIMUM_BYTES,
};

const DIRECTORY: &str = "OpenBlade";
const PREFERENCES: &str = "preferences.json";
const REFUSED: i32 = 2;
const FAILED: i32 = 1;
const REJECTED: i32 = 3;
const RECOVERY: i32 = 4;
/// Managed's start-gate wait and poll.
const START_GATE: Duration = Duration::from_secs(10);
const START_POLL_MS: u32 = 50;

/// The image was started as a helper or worker: its first argument after
/// the image path names one of the two modes.
pub(crate) fn requested(arguments: &[OsString]) -> bool {
    arguments
        .get(1)
        .and_then(|mode| mode.to_str())
        .is_some_and(|mode| mode == INPUT || mode == WORKER)
}

/// Runs the selected mode to its exit code.
pub(crate) fn entry(arguments: &[OsString]) -> i32 {
    // As the THX helper: no DLL this process loads comes from its
    // directory or the current one.
    if !process::restrict_dll_search() {
        return FAILED;
    }
    let Some(parsed) = arguments::parse(arguments.get(1..).unwrap_or_default()) else {
        return REFUSED;
    };
    // The Windows hook runs inside the Agent, never as a helper of this
    // image.
    if parsed.parent == std::process::id() || parsed.backend != Backend::RazerDriver {
        return REFUSED;
    }
    run(parsed).unwrap_or(FAILED)
}

/// The stop of this process: its owner's stop or exit.
///
/// Managed also watches the Agent's shutdown event. This process holds no
/// handle to it: the native Agent reads an existing event as another Agent
/// of the session, so a handle kept here while the helper cleans up would
/// make a relaunched Agent exit. The Agent's stop reaches the helper as its
/// stop event, and the helper's reaches the worker the same way.
struct Signals {
    stop: Event,
    parent: Process,
}

impl Signals {
    fn should_stop(&self) -> bool {
        self.stop.wait(0) || self.parent.exited()
    }
}

fn run(arguments: Arguments) -> io::Result<i32> {
    let directory = crate::session_native::user_environment::local_app_data()?.join(DIRECTORY);
    let preferences = directory.join(PREFERENCES);
    if let Some(code) = rejection(&preferences, arguments.features)? {
        return Ok(code);
    }
    let Ok(parent) = Process::open(arguments.parent) else {
        return Ok(REFUSED);
    };
    if !trusted_parent(
        &parent,
        process::own_session(),
        process::own_image().as_deref(),
        process::own_user().as_deref(),
    ) {
        return Ok(REFUSED);
    }
    let signals = Signals {
        stop: Event::open(&stop_name(arguments.parent))?,
        parent,
    };
    let session = process::own_session().ok_or_else(|| io::Error::other("no session"))?;
    match arguments.mode {
        Mode::Worker => run_worker(&arguments, &directory, &preferences, signals, session),
        Mode::Input => run_supervisor(
            &arguments,
            &directory,
            &preferences,
            signals,
            session,
            std::env::current_exe()?,
        ),
    }
}

/// Managed `PreferenceRejection`: 3 unless the preferences still select
/// exactly these features. An unreadable file fails the run.
fn rejection(preferences: &Path, features: Features) -> io::Result<Option<i32>> {
    let content = match std::fs::File::open(preferences) {
        Ok(file) => {
            use std::io::Read as _;
            let mut content = Vec::new();
            file.take(MAXIMUM_BYTES + 1).read_to_end(&mut content)?;
            Some(content)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let selection = preference::parse(content.as_deref())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "unreadable preferences"))?;
    let current = selection.features();
    Ok((current == Features(0) || current != features).then_some(REJECTED))
}

fn run_worker(
    arguments: &Arguments,
    directory: &Path,
    preferences: &Path,
    signals: Signals,
    session: u32,
) -> io::Result<i32> {
    let start = Event::open(&start_name(arguments.parent))?;
    let begun = Instant::now();
    while !start.wait(START_POLL_MS) {
        if signals.should_stop() || begun.elapsed() > START_GATE {
            return Ok(FAILED);
        }
    }
    if signals.should_stop() {
        return Ok(FAILED);
    }
    if let Some(code) = rejection(preferences, arguments.features)? {
        return Ok(code);
    }
    let link = WindowsLink(Rc::new(LinkParts {
        heartbeat: Event::open(&heartbeat_name(arguments.parent))?,
        admission: Event::open(&admission_name(arguments.parent))?,
        // A missing record only loses diagnostics.
        progress: RefCell::new(
            SharedProgress::open(&progress_name(arguments.parent))
                .ok()
                .map(Progress::new),
        ),
        store: RefCell::new(Directory::new(directory.to_path_buf())),
        evidence: evidence::name(arguments.parent),
        signals,
    }));
    let mut status = DriverPublish::start(directory, session)?;
    let code = worker::run(
        &mut WorkerMachine::new(arguments.parent)?,
        &link,
        &Monotonic(Instant::now()),
        &mut status,
        arguments.features,
    );
    status.finish();
    Ok(code)
}

fn run_supervisor(
    arguments: &Arguments,
    directory: &Path,
    preferences: &Path,
    signals: Signals,
    session: u32,
    image: PathBuf,
) -> io::Result<i32> {
    let user = process::own_user().ok_or_else(|| io::Error::other("no user"))?;
    let [backend, pair] = exclusion_names(RAZER_DRIVER, session, &user);
    let Ownership::Owned(_backend) = process::own(&backend)? else {
        // Busy, or abandoned by a helper that might have submitted input:
        // never rearm automatically.
        return Ok(FAILED);
    };
    let _pair = if arguments.features.intersects(Features::SNAP_TAP) {
        let Ownership::Owned(pair) = process::own(&pair)? else {
            return Ok(FAILED);
        };
        Some(pair)
    } else {
        None
    };
    if signals.should_stop() {
        return Ok(0);
    }
    if let Some(code) = rejection(preferences, arguments.features)? {
        return Ok(code);
    }
    let mut status = DriverPublish::start(directory, session)?;
    status.configure(arguments.features);
    if arguments.features.intersects(Features::SNAP_TAP) {
        // The Windows hook's marker, judged as the Windows-hook worker does.
        let marker = MarkerFile::new(directory);
        let boot = time::boot_identity();
        let settled = marker.settle_ended_owner(
            boot.as_deref(),
            time::now(),
            &mut EndedOwner {
                signals: &signals,
                status: &mut status,
            },
        );
        if !settled {
            status.publish(State::Off, None);
            status.finish();
            return Ok(0);
        }
        if let Err(failure) = marker.reconcile(|| boot, time::now()) {
            status.publish(State::RecoveryRequired, Some(failure));
            status.finish();
            return Ok(RECOVERY);
        }
    }
    let supervisor = std::process::id();
    // The worker is told the features the Agent requested; the supervisor
    // narrows its own run to what the model admits.
    let worker_arguments = arguments::worker(supervisor, arguments.features)
        .ok_or_else(|| io::Error::other("undefined features"))?;
    let mut workers = WindowsWorkers {
        image,
        arguments: worker_arguments,
        signals: None,
        launcher: process::Launcher::new(),
    };
    let mut store = Directory::new(directory.to_path_buf());
    let mut host = WindowsHost {
        signals,
        started: Instant::now(),
    };
    let name = joint_name(session);
    let code = Supervisor::new(
        &mut SupervisorMachine,
        &mut workers,
        &mut store,
        &mut host,
        &mut status,
        supervisor,
        &name,
    )
    .run(arguments.features, arguments.retry);
    status.finish();
    Ok(code)
}

/// The helper's side of releasing an ended Windows-hook owner's marker.
struct EndedOwner<'a> {
    signals: &'a Signals,
    status: &'a mut DriverPublish,
}

impl Settling for EndedOwner<'_> {
    fn process(&self, id: i32) -> Observed {
        live_process::observe(id)
    }

    fn inputs_released(&self) -> bool {
        desktop_released(&WindowsDesktop)
    }

    fn stop_requested(&self) -> bool {
        self.signals.should_stop()
    }

    fn waiting(&mut self) {
        self.status.publish(State::WaitingForRelease, None);
    }
}

/// The worker's monotonic clock in 100 ns ticks.
#[derive(Clone, Copy)]
struct Monotonic(Instant);

impl Clock for Monotonic {
    fn now(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_nanos() / 100).unwrap_or(u64::MAX)
    }
}

/// The worker's side of its supervisor's signals, shared with the device
/// file's admission bracket.
#[derive(Clone)]
struct WindowsLink(Rc<LinkParts>);

struct LinkParts {
    signals: Signals,
    heartbeat: Event,
    admission: Event,
    progress: RefCell<Option<Progress<SharedProgress>>>,
    store: RefCell<Directory>,
    evidence: String,
}

impl Link for WindowsLink {
    fn should_stop(&self) -> bool {
        self.0.signals.should_stop() || !active_console()
    }

    fn heartbeat(&self) {
        self.0.heartbeat.set();
    }

    fn admitting(&self, open: bool) {
        if open {
            self.0.admission.set();
        } else {
            self.0.admission.reset();
        }
    }

    fn record_owned(&self, owned: &[HookRecord]) -> Result<(), RecordFailed> {
        let process = i32::try_from(std::process::id()).map_err(|_| RecordFailed)?;
        self.0
            .store
            .borrow_mut()
            .replace(
                &self.0.evidence,
                &evidence::encode(process, time::now(), owned),
            )
            .map_err(|_| RecordFailed)
    }

    fn enter(&self, stage: &str, now_ms: i64) {
        if let Some(progress) = self.0.progress.borrow_mut().as_mut() {
            progress.enter(stage, now_ms);
        }
    }

    fn hooks_set(&self, count: usize) {
        if let Some(progress) = self.0.progress.borrow_mut().as_mut() {
            progress.hooks_set(i32::try_from(count).unwrap_or(i32::MAX));
        }
    }

    fn admission(&self, elapsed_ms: i64) {
        if let Some(progress) = self.0.progress.borrow_mut().as_mut() {
            progress.admission(elapsed_ms);
        }
    }
}

/// The supervisor itself.
struct WindowsHost {
    signals: Signals,
    started: Instant,
}

impl run::Host for WindowsHost {
    fn now_ms(&self) -> i64 {
        i64::try_from(self.started.elapsed().as_millis()).unwrap_or(i64::MAX)
    }

    fn now(&self) -> time::Ticks {
        time::now()
    }

    fn sleep(&mut self, milliseconds: u32) {
        std::thread::sleep(Duration::from_millis(milliseconds.into()));
    }

    fn should_stop(&self) -> bool {
        self.signals.should_stop()
    }
}

/// Managed `WorkerInfrastructure`.
struct WorkerSignals {
    heartbeat: Event,
    admission: Event,
    start: Event,
    stop: Event,
    job: Job,
    progress: Option<Progress<SharedProgress>>,
}

/// The supervisor's worker processes.
struct WindowsWorkers {
    image: PathBuf,
    arguments: Vec<String>,
    signals: Option<WorkerSignals>,
    launcher: process::Launcher,
}

fn unavailable(error: &io::Error) -> Unavailable {
    Unavailable {
        native_error: error.raw_os_error().map(|code| code as u32),
    }
}

impl WindowsWorkers {
    fn signals(&self) -> Option<&WorkerSignals> {
        self.signals.as_ref()
    }
}

impl run::Workers for WindowsWorkers {
    type Worker = WindowsWorker;

    fn prepare(&mut self) -> Result<(), Unavailable> {
        let supervisor = std::process::id();
        let create = |name: String, manual| Event::create(&name, manual);
        let signals = (|| -> io::Result<WorkerSignals> {
            Ok(WorkerSignals {
                heartbeat: create(heartbeat_name(supervisor), false)?,
                admission: create(admission_name(supervisor), true)?,
                start: create(start_name(supervisor), true)?,
                job: Job::new()?,
                stop: create(stop_name(supervisor), true)?,
                // Managed `TryCreateProgress`: diagnostics only.
                progress: SharedProgress::create(&progress_name(supervisor))
                    .ok()
                    .map(Progress::new),
            })
        })()
        .map_err(|error| unavailable(&error))?;
        signals.start.reset();
        signals.stop.reset();
        self.signals = Some(signals);
        Ok(())
    }

    fn launch(&mut self) -> Result<WindowsWorker, Unavailable> {
        let signals = self
            .signals
            .as_ref()
            .ok_or(Unavailable { native_error: None })?;
        self.launcher
            .launch(
                process::hidden(&self.image, &self.arguments),
                &signals.job,
                Job::assign,
            )
            .map(|child| WindowsWorker { child })
            .map_err(|error| unavailable(&error))
    }

    fn reset(&mut self) {
        if let Some(signals) = self.signals.as_mut() {
            signals.start.reset();
            signals.stop.reset();
            signals.heartbeat.reset();
            signals.admission.reset();
            if let Some(progress) = signals.progress.as_mut() {
                progress.reset();
            }
        }
    }

    fn open_start_gate(&mut self) {
        if let Some(signals) = self.signals() {
            signals.start.set();
        }
    }

    fn request_stop(&mut self) {
        if let Some(signals) = self.signals() {
            signals.stop.set();
        }
    }

    fn admitting(&mut self) -> bool {
        self.signals()
            .is_some_and(|signals| signals.admission.wait(0))
    }

    fn heartbeat(&mut self, wait_ms: u32) -> bool {
        self.signals()
            .is_some_and(|signals| signals.heartbeat.wait(wait_ms))
    }
}

/// One worker process, in the job.
struct WindowsWorker {
    child: std::process::Child,
}

impl run::Worker for WindowsWorker {
    fn id(&self) -> u32 {
        self.child.id()
    }

    fn exit_code(&mut self) -> Option<i32> {
        process::wait_child(&mut self.child, Duration::ZERO)
    }

    fn wait(&mut self, milliseconds: u32) -> Option<i32> {
        process::wait_child(&mut self.child, Duration::from_millis(milliseconds.into()))
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
    }
}
