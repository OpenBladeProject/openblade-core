//! The coordinator's restart authority, latches and status over scripted
//! workers, and the role's supervisor thread over the same workers.
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use super::{now, scratch};
use crate::session_native::snap_tap::{
    coordinator::{Coordinator, Exit, Running, Workers},
    status::{Failure, State, Status},
    time::Ticks,
    worker::{ADMISSION, CLEAN, FAILED, PANICKED, RECOVERY},
};

#[derive(Default)]
struct Script {
    starts: usize,
    stops: usize,
    start_fails: bool,
    /// The running worker's next exit, delivered on any wait.
    exit: Option<Exit>,
    /// What a requested stop ends with; `None` outlives the stop timeout.
    on_stop: Option<Exit>,
    stop_requested: bool,
    /// Workers that did not end within their stop.
    outlived: usize,
}

#[derive(Clone, Default)]
struct Fake(Rc<RefCell<Script>>);

struct Child(Rc<RefCell<Script>>);

impl Workers for Fake {
    type Running = Child;

    fn outlived(&mut self) {
        self.0.borrow_mut().outlived += 1;
    }

    fn start(&mut self) -> std::io::Result<Child> {
        let mut script = self.0.borrow_mut();
        script.starts += 1;
        script.stop_requested = false;
        if script.start_fails {
            return Err(std::io::Error::other("scripted"));
        }
        Ok(Child(Rc::clone(&self.0)))
    }
}

impl Running for Child {
    fn request_stop(&mut self) {
        let mut script = self.0.borrow_mut();
        script.stops += 1;
        script.stop_requested = true;
    }

    fn wait(&mut self, _: Duration) -> Option<Exit> {
        let mut script = self.0.borrow_mut();
        if let Some(exit) = script.exit.take() {
            return Some(exit);
        }
        if script.stop_requested {
            return script.on_stop.take();
        }
        None
    }
}

type Log = Rc<RefCell<Vec<Status>>>;
type Publish = Box<dyn FnMut(&Status) -> bool>;

struct Harness {
    script: Fake,
    log: Log,
    fail_publish: Rc<RefCell<bool>>,
    coordinator: Coordinator<Fake, Publish>,
}

fn harness() -> Harness {
    let script = Fake::default();
    script.0.borrow_mut().on_stop = Some(exit(CLEAN));
    let log = Log::default();
    let fail_publish = Rc::new(RefCell::new(false));
    let (sink, failing) = (Rc::clone(&log), Rc::clone(&fail_publish));
    let publish: Publish = Box::new(move |status: &Status| {
        if *failing.borrow() {
            return false;
        }
        sink.borrow_mut().push(status.clone());
        true
    });
    Harness {
        coordinator: Coordinator::new(script.clone(), publish, now, 77, Duration::from_secs(2)),
        script,
        log,
        fail_publish,
    }
}

impl Harness {
    fn step(&mut self, requested: bool) {
        self.coordinator.observe(requested);
        self.coordinator.step(true);
    }

    fn starts(&self) -> usize {
        self.script.0.borrow().starts
    }

    fn exit(&self, exit: Exit) {
        let mut script = self.script.0.borrow_mut();
        script.exit = Some(exit);
    }

    fn states(&self) -> Vec<State> {
        self.log
            .borrow()
            .iter()
            .map(|status| status.state)
            .collect()
    }

    fn last(&self) -> Status {
        self.log.borrow().last().unwrap().clone()
    }

    fn clear(&self) {
        self.log.borrow_mut().clear();
    }
}

fn exit(code: i32) -> Exit {
    Exit {
        code,
        terminal: None,
    }
}

fn terminal(code: i32, state: State, reason: &'static str, submitted: bool) -> Exit {
    Exit {
        code,
        terminal: Some(Status {
            state,
            updated_at: Ticks(1),
            process_id: 9,
            failure: Some(Failure::worker("Admission", reason, submitted)),
            driver: None,
        }),
    }
}

#[test]
fn idle_off_is_published_only_for_the_selected_windows_backend() {
    let mut harness = harness();
    harness.coordinator.observe(false);
    harness.coordinator.step(false);
    assert!(harness.states().is_empty());
    harness.coordinator.step(true);
    harness.coordinator.step(true);
    assert_eq!(harness.states(), [State::Off]);
    assert_eq!(harness.starts(), 0);
}

#[test]
fn a_request_starts_one_worker_announced_as_starting() {
    let mut harness = harness();
    harness.step(true);
    harness.step(true);
    assert_eq!(harness.starts(), 1);
    assert_eq!(harness.states(), [State::Starting]);
    assert_eq!(harness.last().process_id, 77);
}

#[test]
fn turning_the_selection_off_stops_the_worker_and_publishes_off() {
    let mut harness = harness();
    harness.step(true);
    harness.step(false);
    assert_eq!(harness.script.0.borrow().stops, 1);
    assert_eq!(harness.states(), [State::Starting, State::Off]);
    // A clean requested stop does not latch: the next request restarts.
    harness.step(true);
    assert_eq!(harness.starts(), 2);
}

#[test]
fn an_unrequested_exit_latches_until_an_off_generation() {
    let mut harness = harness();
    harness.step(true);
    harness.exit(terminal(
        ADMISSION,
        State::UnsupportedModel,
        "UnsupportedModel",
        false,
    ));
    harness.step(true);
    // The worker's terminal status is republished now.
    let last = harness.last();
    assert_eq!(last.state, State::UnsupportedModel);
    assert_eq!(last.updated_at, now());
    for _ in 0..3 {
        harness.step(true);
    }
    assert_eq!(harness.starts(), 1);
    // Off, then on again: the user's explicit retry.
    harness.step(false);
    assert_eq!(harness.states().last(), Some(&State::Off));
    harness.step(true);
    assert_eq!(harness.starts(), 2);
}

#[test]
fn an_exit_without_a_terminal_status_reports_its_code() {
    for (code, state) in [
        (RECOVERY, State::RecoveryRequired),
        (ADMISSION, State::Unavailable),
        (FAILED, State::Failed),
        (PANICKED, State::Failed),
        (CLEAN, State::Failed),
    ] {
        let mut harness = harness();
        harness.step(true);
        harness.exit(exit(code));
        harness.step(true);
        let last = harness.last();
        assert_eq!(last.state, state, "{code}");
        let failure = last.failure.unwrap();
        assert_eq!(
            (
                failure.component.as_ref(),
                failure.reason.as_ref(),
                failure.process_exit_code
            ),
            (
                "SnapTapCoordinator",
                "TerminalStatusUnavailable",
                Some(code)
            )
        );
        harness.step(true);
        assert_eq!(harness.starts(), 1, "{code} latches");
    }
}

#[test]
fn a_failed_stop_latches_like_an_unrequested_exit() {
    let mut harness = harness();
    harness.script.0.borrow_mut().on_stop =
        Some(terminal(FAILED, State::Failed, "HeldOutputUncertain", true));
    harness.step(true);
    harness.step(false);
    assert_eq!(harness.last().state, State::Failed);
    // Only the next Off generation releases it.
    harness.step(true);
    assert_eq!(harness.starts(), 1);
    harness.step(false);
    harness.step(true);
    assert_eq!(harness.starts(), 2);
}

#[test]
fn a_stop_that_times_out_is_reported_and_the_late_exit_observed() {
    let mut harness = harness();
    harness.script.0.borrow_mut().on_stop = None;
    harness.step(true);
    harness.step(false);
    let last = harness.last();
    assert_eq!(last.state, State::Failed);
    assert_eq!(last.failure.unwrap().reason, "StopTimedOut");
    // Not replaced while it runs, even when requested again.
    harness.step(true);
    assert_eq!(harness.starts(), 1);
    assert_eq!(harness.script.0.borrow().stops, 1);
    assert_eq!(harness.script.0.borrow().outlived, 1);
    // Its clean exit is a requested stop.
    harness.exit(exit(CLEAN));
    harness.step(false);
    assert_eq!(harness.states().last(), Some(&State::Off));
}

#[test]
fn a_failed_publication_latches() {
    let mut harness = harness();
    *harness.fail_publish.borrow_mut() = true;
    harness.step(true);
    assert_eq!(harness.starts(), 0);
    *harness.fail_publish.borrow_mut() = false;
    harness.step(true);
    assert_eq!(harness.starts(), 0);
    harness.step(false);
    harness.step(true);
    assert_eq!(harness.starts(), 1);
}

#[test]
fn a_failed_start_latches_with_its_failure() {
    let mut harness = harness();
    harness.script.0.borrow_mut().start_fails = true;
    harness.step(true);
    harness.step(true);
    assert_eq!(harness.starts(), 1);
    assert_eq!(harness.last().failure.unwrap().reason, "HelperStartFailed");
}

#[test]
fn ownership_recovery_follows_managed_cleanup_evidence() {
    // A no-write admission refusal leaves ownership transferable.
    let mut harness = harness();
    harness.step(true);
    assert!(!harness.coordinator.can_transfer_ownership());
    harness.exit(terminal(
        ADMISSION,
        State::Unavailable,
        "CompetingController",
        false,
    ));
    harness.step(true);
    assert!(harness.coordinator.can_transfer_ownership());
    // One that may have submitted does not.
    let mut harness = self::harness();
    harness.step(true);
    harness.exit(terminal(
        ADMISSION,
        State::Unavailable,
        "CompetingController",
        true,
    ));
    harness.step(true);
    assert!(!harness.coordinator.can_transfer_ownership());

    // An unrequested failure does not, until a retried worker proves its
    // own clean stop.
    let mut harness = self::harness();
    harness.step(true);
    harness.exit(exit(FAILED));
    harness.step(true);
    assert!(!harness.coordinator.can_transfer_ownership());
    harness.step(false);
    assert!(!harness.coordinator.can_transfer_ownership());
    harness.step(true);
    harness.step(false);
    assert!(harness.coordinator.can_transfer_ownership());

    // A requested stop that may have submitted keeps it.
    let mut harness = self::harness();
    harness.script.0.borrow_mut().on_stop =
        Some(terminal(CLEAN, State::Failed, "HeldOutputUncertain", true));
    harness.step(true);
    harness.step(false);
    assert!(!harness.coordinator.can_transfer_ownership());
    // Its stop does not latch, so the next worker is no retry, and its own
    // clean stop does not clear the barrier either.
    harness.script.0.borrow_mut().on_stop = Some(exit(CLEAN));
    harness.step(true);
    harness.step(false);
    assert_eq!(harness.starts(), 2);
    assert!(!harness.coordinator.can_transfer_ownership());
}

#[test]
fn the_published_flags_follow_the_worker_until_its_exit_is_reported() {
    let mut harness = harness();
    let owner = harness.coordinator.owner();
    assert!(owner.can_transfer_ownership());
    // A row-only owner's flag is never this coordinator's.
    assert!(owner.can_transfer_function_row_ownership());
    harness.step(true);
    assert!(owner.has_child());
    assert!(!owner.can_transfer_ownership());
    assert!(owner.can_transfer_function_row_ownership());
    harness.step(false);
    assert!(!owner.has_child());
    assert!(owner.can_transfer_ownership());
    // A failed start never had a worker.
    harness.script.0.borrow_mut().start_fails = true;
    harness.step(true);
    assert!(!owner.has_child());
    assert!(owner.can_transfer_ownership());
    // A stop that outlives its timeout keeps the worker and its barrier.
    let mut harness = self::harness();
    let owner = harness.coordinator.owner();
    harness.script.0.borrow_mut().on_stop = None;
    harness.step(true);
    harness.step(false);
    assert!(owner.has_child());
    assert!(!owner.can_transfer_ownership());
}

#[test]
fn a_worker_holds_a_d_until_its_exit_is_published() {
    use crate::session_native::input_owner::InputOwner;
    let slot: Rc<RefCell<Option<Arc<InputOwner>>>> = Rc::default();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let (owner, sink) = (Rc::clone(&slot), Rc::clone(&seen));
    let publish: Publish = Box::new(move |status: &Status| {
        let held = owner
            .borrow()
            .as_ref()
            .is_some_and(|owner| owner.has_child());
        sink.borrow_mut().push((status.state, held));
        true
    });
    let script = Fake::default();
    script.0.borrow_mut().on_stop = Some(exit(CLEAN));
    let mut coordinator = Coordinator::new(script.clone(), publish, now, 77, Duration::ZERO);
    *slot.borrow_mut() = Some(coordinator.owner());
    // A requested stop's Off, and an unrequested exit's failure, are both
    // published while the worker still holds A/D.
    for (requested, exit, state) in [
        (false, None, State::Off),
        (true, Some(exit(FAILED)), State::Failed),
    ] {
        coordinator.observe(true);
        coordinator.step(true);
        seen.borrow_mut().clear();
        script.0.borrow_mut().exit = exit;
        coordinator.observe(requested);
        coordinator.step(true);
        assert_eq!(seen.borrow().last(), Some(&(state, true)));
        assert!(!coordinator.owner().has_child());
    }
}

#[test]
fn a_wait_that_cannot_be_published_latches() {
    use crate::session_native::input_owner::InputOwner;
    let driver = Arc::new(InputOwner::default());
    let mut harness = harness();
    harness.coordinator = std::mem::replace(
        &mut harness.coordinator,
        Coordinator::new(
            Fake::default(),
            Box::new(|_: &Status| true) as Publish,
            now,
            0,
            Duration::ZERO,
        ),
    )
    .gated_by(Arc::clone(&driver));
    driver.launching(true, false);
    driver.started();
    *harness.fail_publish.borrow_mut() = true;
    harness.step(true);
    *harness.fail_publish.borrow_mut() = false;
    driver.retired();
    harness.step(true);
    assert_eq!(harness.starts(), 0);
    // Off, then on again: the user's explicit retry.
    harness.step(false);
    harness.step(true);
    assert_eq!(harness.starts(), 1);
}

#[test]
fn a_launch_waits_while_the_driver_owner_cannot_transfer_a_d() {
    use crate::session_native::input_owner::InputOwner;
    let driver = Arc::new(InputOwner::default());
    let mut harness = harness();
    harness.coordinator = std::mem::replace(
        &mut harness.coordinator,
        Coordinator::new(
            Fake::default(),
            Box::new(|_: &Status| true) as Publish,
            now,
            0,
            Duration::ZERO,
        ),
    )
    .gated_by(Arc::clone(&driver));
    driver.launching(true, false);
    driver.started();
    harness.step(true);
    harness.step(true);
    assert_eq!(harness.starts(), 0);
    // Published once: equal statuses are not written again.
    assert_eq!(harness.states(), [State::WaitingForRelease]);
    // A driver worker of the function row alone leaves A/D free.
    driver.launching(false, true);
    harness.step(true);
    assert_eq!(harness.starts(), 1);
    assert_eq!(
        harness.states(),
        [State::WaitingForRelease, State::Starting]
    );
    harness.step(false);
    // A recovery left by the driver's A/D worker holds the next launch.
    driver.launching(true, false);
    driver.latch_recovery();
    driver.retired();
    harness.clear();
    harness.step(true);
    assert_eq!(harness.starts(), 1);
    assert_eq!(harness.states(), [State::WaitingForRelease]);
    driver.clear_recovery();
    harness.step(true);
    assert_eq!(harness.starts(), 2);
}

#[test]
fn shutdown_stops_the_worker_and_reports_how_it_ended() {
    let mut harness = harness();
    harness.step(true);
    harness.clear();
    assert!(harness.coordinator.shutdown(None));
    assert_eq!(harness.states(), [State::Off]);
    assert_eq!(harness.script.0.borrow().outlived, 0);
    // A clean stop retires the worker and leaves A/D transferable.
    assert!(!harness.coordinator.owner().has_child());
    assert!(harness.coordinator.can_transfer_ownership());

    let mut harness = self::harness();
    harness.script.0.borrow_mut().on_stop = None;
    harness.step(true);
    assert!(!harness.coordinator.shutdown(None));
    assert_eq!(harness.script.0.borrow().outlived, 1);
    assert_eq!(harness.last().failure.unwrap().reason, "StopTimedOut");
    // The worker outlived its stop: it still holds A/D, and its recovery is
    // latched for when it finally exits.
    let owner = harness.coordinator.owner();
    assert!(owner.has_child());
    owner.retired();
    assert!(!owner.can_transfer_ownership());

    let mut harness = self::harness();
    harness.script.0.borrow_mut().on_stop = Some(exit(FAILED));
    harness.step(true);
    assert!(harness.coordinator.shutdown(None));
    let failure = harness.last().failure.unwrap();
    assert_eq!(
        (failure.reason.as_ref(), failure.process_exit_code),
        ("StopFailed", Some(FAILED))
    );
    // A failed stop retires the worker but leaves A/D in recovery.
    assert!(!harness.coordinator.owner().has_child());
    assert!(!harness.coordinator.can_transfer_ownership());

    // A failed stop that proves no write leaves A/D transferable.
    let mut harness = self::harness();
    harness.script.0.borrow_mut().on_stop = Some(terminal(
        ADMISSION,
        State::Unavailable,
        "CompetingController",
        false,
    ));
    harness.step(true);
    assert!(harness.coordinator.shutdown(None));
    assert!(harness.coordinator.can_transfer_ownership());
}

#[test]
fn a_supervision_failure_is_published_before_the_worker_stops() {
    let mut harness = harness();
    harness.step(true);
    let failure = harness.coordinator.supervision_failed();
    assert!(harness.coordinator.shutdown(Some(failure)));
    let last = harness.last();
    assert_eq!(last.state, State::Failed);
    assert_eq!(last.failure.unwrap().reason, "SupervisionFailed");
}

/// Serves the role over `preference` until `until` holds for the worker
/// starts and the written states, then stops it: (starts, written).
fn serve_until(
    name: &str,
    preference: &[u8],
    until: impl Fn(usize, &[State]) -> bool,
) -> (usize, Vec<State>) {
    use crate::session_native::snap_tap::{preference, serve};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    struct Thread(Arc<AtomicUsize>);
    struct Worker(Arc<AtomicUsize>, bool);
    impl Workers for Thread {
        type Running = Worker;
        fn outlived(&mut self) {}
        fn start(&mut self) -> std::io::Result<Worker> {
            self.0.fetch_add(1, SeqCst);
            Ok(Worker(Arc::clone(&self.0), false))
        }
    }
    impl Running for Worker {
        fn request_stop(&mut self) {
            self.1 = true;
        }
        fn wait(&mut self, _: Duration) -> Option<Exit> {
            self.1.then(|| exit(CLEAN))
        }
    }

    let directory = scratch(name);
    let path = directory.join("preferences.json");
    std::fs::write(&path, preference).unwrap();
    let starts = Arc::new(AtomicUsize::new(0));
    let written = Arc::new(Mutex::new(Vec::<State>::new()));
    let sink = Arc::clone(&written);
    let coordinator = Coordinator::new(
        Thread(Arc::clone(&starts)),
        move |status: &Status| {
            sink.lock().unwrap().push(status.state);
            true
        },
        now,
        5,
        Duration::from_secs(2),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let mut outlived = false;
    let result = runtime.block_on(async {
        let served = serve(
            coordinator,
            preference::polled(path),
            stopped,
            Duration::from_millis(5),
            Duration::from_secs(5),
            || outlived = true,
        );
        tokio::pin!(served);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !until(starts.load(SeqCst), &written.lock().unwrap())
            && tokio::time::Instant::now() < deadline
        {
            tokio::select! {
                _ = &mut served => panic!("the role ended before its stop"),
                () = tokio::time::sleep(Duration::from_millis(5)) => {}
            }
        }
        stop.send(true).unwrap();
        served.await
    });
    assert!(result.is_ok(), "{result:?}");
    assert!(!outlived);
    let _ = std::fs::remove_dir_all(directory);
    let written = written.lock().unwrap().clone();
    (starts.load(SeqCst), written)
}

/// The role's supervisor thread: an enabled Windows-hook selection in the
/// preference file starts a worker, and the role's stop shuts it down.
#[test]
fn the_supervisor_follows_the_preference_file_and_retires_on_stop() {
    let (starts, written) = serve_until(
        "supervisor",
        br#"{"snapTapEnabled":true,"snapTapBackend":"WindowsHook"}"#,
        |starts, _| starts > 0,
    );
    assert_eq!(starts, 1);
    assert_eq!(written, [State::Starting, State::Off]);
}

/// A disabled Windows-hook selection starts nothing; only its idle Off is
/// published, since the Windows backend owns the status file.
#[test]
fn a_disabled_windows_hook_selection_only_publishes_off() {
    let (starts, written) = serve_until(
        "supervisor-disabled",
        br#"{"snapTapEnabled":false,"snapTapBackend":"WindowsHook"}"#,
        |_, written| !written.is_empty(),
    );
    assert_eq!(starts, 0);
    assert_eq!(written, [State::Off]);
}

/// A supervisor that panicked or did not end in time cannot say how its hook
/// ended, so the role latches the marker before it reports the failure.
#[test]
fn a_supervisor_that_fails_at_the_stop_latches_the_marker() {
    use crate::session_native::snap_tap::{preference, serve};

    /// A worker whose stop panics, or lasts too long.
    struct Hook(Option<Duration>);
    struct Stopping(Option<Duration>);
    impl Workers for Hook {
        type Running = Stopping;
        fn start(&mut self) -> std::io::Result<Stopping> {
            Ok(Stopping(self.0))
        }
        fn outlived(&mut self) {}
    }
    impl Running for Stopping {
        fn request_stop(&mut self) {
            match self.0 {
                Some(late) => std::thread::sleep(late),
                None => std::panic::resume_unwind(Box::new("scripted")),
            }
        }
        fn wait(&mut self, _: Duration) -> Option<Exit> {
            None
        }
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    for (late, retire) in [
        (None, Duration::from_secs(5)),
        (Some(Duration::from_millis(500)), Duration::from_millis(10)),
    ] {
        let directory = scratch("supervisor-fails");
        let path = directory.join("preferences.json");
        std::fs::write(
            &path,
            br#"{"snapTapEnabled":true,"snapTapBackend":"WindowsHook"}"#,
        )
        .unwrap();
        let (started, starts) = std::sync::mpsc::channel();
        let coordinator = Coordinator::new(
            Hook(late),
            move |status: &Status| {
                let _ = started.send(status.state);
                true
            },
            now,
            5,
            Duration::from_millis(10),
        );
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let stopping = std::thread::spawn(move || {
            assert_eq!(starts.recv(), Ok(State::Starting));
            stop.send(true).unwrap();
        });
        let mut outlived = false;
        let result = runtime.block_on(serve(
            coordinator,
            preference::polled(path),
            stopped,
            Duration::from_millis(5),
            retire,
            || outlived = true,
        ));
        stopping.join().unwrap();
        assert!(result.is_err(), "{late:?}");
        assert!(outlived, "{late:?}");
        let _ = std::fs::remove_dir_all(directory);
    }
}
