//! Fn+R's queue and worker over a scripted cycle: order, bound, resets, the
//! admission recheck and what is recorded. No display is read or written.
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use openblade_platform_windows::agent_diagnostics::{Event, FunctionRowNotice, RefreshRateRefusal};

use serde_json::json;

use super::{
    Admission, Rig, StatusUpdate, events, firmware, publish_status, record, snapshot, verified,
};
use crate::session_native::{
    display_query::CycleOutcome,
    function_row::{
        Signals,
        refresh::{CAPACITY, Cycle, Queue, Refresh, SETTLE, run},
    },
};

const LIMIT: Duration = Duration::from_secs(10);
const REFUSED: CycleOutcome = CycleOutcome::Refused(RefreshRateRefusal::ContextMoved);

fn admitted() -> Arc<Admission> {
    let rig = Rig::new();
    rig.status("RZ09-0484", Instant::now());
    rig.admission
}

/// Answers each cycle from a script and closes the queue after the last one,
/// so the worker's loop ends on the test's own thread.
struct Script<'a> {
    outcomes: Mutex<VecDeque<CycleOutcome>>,
    queue: &'a Queue,
}

impl Cycle for Script<'_> {
    fn cycle(&self, canceled: &AtomicBool) -> CycleOutcome {
        assert!(!canceled.load(SeqCst));
        let mut outcomes = self.outcomes.lock().unwrap();
        let outcome = outcomes.pop_front().expect("unexpected cycle");
        if outcomes.is_empty() {
            self.queue.close();
        }
        outcome
    }

    fn settle(&self, _: &AtomicBool) {
        panic!("a queued press reads the display itself");
    }
}

#[test]
fn each_press_runs_one_cycle_and_a_repeated_failure_is_recorded_once() {
    use CycleOutcome::{Changed, Refused, Unavailable, Uncertain, Unchanged};
    use RefreshRateRefusal::{DisplayUnread, WritesPaused};
    events();
    let outcomes = [
        Changed,
        Refused(WritesPaused),
        Refused(WritesPaused),
        Changed,
        Refused(WritesPaused),
        Refused(DisplayUnread),
        Uncertain,
        Unavailable,
        Unchanged,
    ];
    let queue = Queue::default();
    for _ in 0..outcomes.len() {
        assert!(queue.push());
    }
    let script = Script {
        outcomes: Mutex::new(outcomes.into()),
        queue: &queue,
    };
    run(&queue, &script, &admitted(), record);
    assert!(script.outcomes.lock().unwrap().is_empty());
    assert_eq!(
        events(),
        [
            FunctionRowNotice::RefreshRateRefused(WritesPaused),
            FunctionRowNotice::RefreshRateRefused(WritesPaused),
            FunctionRowNotice::RefreshRateRefused(DisplayUnread),
            FunctionRowNotice::RefreshRateUnconfirmed,
            FunctionRowNotice::RefreshRateUnavailable,
        ]
        .map(Event::FunctionRow)
    );
}

/// A cycle that reports its start with its cancellation, and ends when the
/// test says how.
struct Held {
    started: Sender<bool>,
    finish: Mutex<Receiver<CycleOutcome>>,
    settled: Sender<bool>,
}

struct Presses {
    refresh: Refresh,
    admission: Arc<Admission>,
    started: Receiver<bool>,
    finish: Sender<CycleOutcome>,
    /// The later reads' cancellations.
    settled: Receiver<bool>,
    cycle: std::sync::Weak<Held>,
}

impl Cycle for Held {
    fn cycle(&self, canceled: &AtomicBool) -> CycleOutcome {
        self.started.send(canceled.load(SeqCst)).unwrap();
        let outcome = self.finish.lock().unwrap().recv_timeout(LIMIT).unwrap();
        self.started.send(canceled.load(SeqCst)).unwrap();
        outcome
    }

    fn settle(&self, canceled: &AtomicBool) {
        self.settled.send(canceled.load(SeqCst)).unwrap();
    }
}

impl Presses {
    fn over(admission: Arc<Admission>) -> Self {
        let (started, on_started) = channel();
        let (finish, on_finish) = channel();
        let (settled, on_settled) = channel();
        let cycle = Arc::new(Held {
            started,
            finish: Mutex::new(on_finish),
            settled,
        });
        let held = Arc::downgrade(&cycle);
        Self {
            refresh: Refresh::start(cycle, &admission, record).unwrap(),
            admission,
            started: on_started,
            finish,
            settled: on_settled,
            cycle: held,
        }
    }

    fn press(&self) {
        self.refresh.port()();
    }

    /// The running cycle's cancellation, at its start and at its end.
    fn canceled(&self) -> bool {
        self.started.recv_timeout(LIMIT).expect("a cycle")
    }

    fn idle(&self) -> bool {
        self.started
            .recv_timeout(Duration::from_millis(100))
            .is_err()
    }
}

#[test]
fn a_press_that_finds_the_queue_full_is_dropped_and_recorded() {
    events();
    let presses = Presses::over(admitted());
    presses.press();
    assert!(!presses.canceled());
    // One runs; the queue holds its sixteen.
    for _ in 0..CAPACITY {
        presses.press();
    }
    assert_eq!(events(), []);
    presses.press();
    assert_eq!(
        events(),
        [Event::FunctionRow(FunctionRowNotice::RefreshRateQueueFull)]
    );
    for remaining in (0..=CAPACITY).rev() {
        presses.finish.send(CycleOutcome::Changed).unwrap();
        assert!(!presses.canceled());
        if remaining > 0 {
            assert!(!presses.canceled());
        }
    }
    assert!(presses.idle());
}

/// Managed `ResetFunctionPInput`: a reset cancels the running press and drops
/// the queued ones; the next admitted press runs afresh.
#[test]
fn a_reset_cancels_the_running_press_and_drops_the_queued_ones() {
    let presses = Presses::over(admitted());
    presses.press();
    assert!(!presses.canceled());
    presses.press();
    presses.press();
    // The layer is still admitted, so only the reset drops them.
    presses.admission.cancel_layer_actions();
    presses.finish.send(REFUSED).unwrap();
    assert!(presses.canceled(), "the reset reached the running cycle");
    assert!(presses.idle());
    presses.press();
    assert!(!presses.canceled());
    publish_status(&presses.admission, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    presses.finish.send(REFUSED).unwrap();
    assert!(presses.canceled(), "a reconnect is a reset");
    // Until a status admits the layer again, a press runs nothing.
    presses.press();
    assert!(presses.idle());
    let rig = Rig {
        admission: Arc::clone(&presses.admission),
        ..Rig::new()
    };
    rig.status("RZ09-0484", Instant::now());
    presses.press();
    assert!(!presses.canceled());
    presses.finish.send(CycleOutcome::Changed).unwrap();
    assert!(!presses.canceled());
}

/// Managed's power notification resets the special keys: Fn reads released
/// everywhere, and no press from before a suspend changes the display after
/// the resume. The status still admits the next one.
#[cfg(feature = "agent-session-power-relay-v1")]
#[test]
fn a_suspend_or_resume_resets_the_input_and_drops_earlier_presses() {
    let presses = Presses::over(admitted());
    let recorder = super::Recorder::default();
    presses.admission.attach(Box::new(recorder.clone()));
    // What the Razer-driver worker's own Fn source follows.
    #[cfg(feature = "agent-snap-tap-driver-v1")]
    let mut resets = presses.admission.fn_resets();
    #[cfg(feature = "agent-snap-tap-driver-v1")]
    resets.mark_unchanged();
    recorder.1.lock().unwrap().clear();
    presses.press();
    assert!(!presses.canceled());
    presses.press();
    // Returns while the cycle still runs, as Windows waits for the callback.
    presses.admission.reset_input();
    #[cfg(feature = "agent-snap-tap-driver-v1")]
    assert!(resets.has_changed().unwrap());
    assert_eq!(*recorder.1.lock().unwrap(), [super::Layer::FnReset]);
    presses.finish.send(REFUSED).unwrap();
    assert!(presses.canceled());
    assert!(presses.idle());
    presses.press();
    assert!(!presses.canceled());
    presses.finish.send(CycleOutcome::Changed).unwrap();
    assert!(!presses.canceled());
}

#[test]
fn a_canceled_press_is_no_failure() {
    struct Reset<'a>(&'a Admission, &'a Queue);
    impl Cycle for Reset<'_> {
        fn cycle(&self, canceled: &AtomicBool) -> CycleOutcome {
            self.0.cancel_layer_actions();
            assert!(canceled.load(SeqCst));
            self.1.close();
            REFUSED
        }

        fn settle(&self, _: &AtomicBool) {
            unreachable!("nothing was submitted");
        }
    }
    events();
    let admission = admitted();
    let queue: &'static Queue = Box::leak(Box::default());
    admission.on_reset(Box::new(|| queue.reset()));
    assert!(queue.push());
    run(queue, &Reset(&admission, queue), &admission, record);
    assert_eq!(events(), []);
}

/// A queued press runs only while the latest status still admits the layer's
/// refresh-rate shortcut.
#[test]
fn a_press_no_longer_admitted_runs_nothing() {
    let nothing_runs = |admission: Arc<Admission>, why: &str| {
        let presses = Presses::over(admission);
        presses.press();
        assert!(presses.idle(), "{why}");
    };
    nothing_runs(Rig::new().admission, "no status");
    let invalidated = admitted();
    invalidated.invalidate();
    nothing_runs(invalidated, "no longer valid");
    let expired = Rig::new();
    expired.admission.observe(
        &verified("RZ09-0484", json!(true), json!(1)),
        Instant::now(),
    );
    nothing_runs(expired.admission, "expired");
    let blocked = Rig::new();
    blocked.admission.observe(
        &snapshot(&[
            ("deviceVerified", Some(json!(true))),
            ("firmware", Some(firmware("RZ09-0484"))),
            ("writesBlocked", Some(json!(true))),
        ]),
        Instant::now() + LIMIT,
    );
    nothing_runs(blocked.admission, "writes blocked");
    let legacy = Rig::new();
    legacy.status("RZ09-0370", Instant::now());
    nothing_runs(legacy.admission, "a layer without the shortcut");
}

/// It is recorded once per run, as any refusal.
#[test]
fn a_press_no_longer_admitted_is_recorded() {
    struct Never;
    impl Cycle for Never {
        fn cycle(&self, _: &AtomicBool) -> CycleOutcome {
            panic!("the press is not admitted");
        }

        fn settle(&self, _: &AtomicBool) {
            panic!("nothing is in doubt");
        }
    }
    thread_local!(static QUEUE: &'static Queue = Box::leak(Box::default()));
    fn close(event: Event) {
        record(event);
        QUEUE.with(|queue| queue.close());
    }
    events();
    let queue = QUEUE.with(|queue| *queue);
    assert!(queue.push());
    run(queue, &Never, &Rig::new().admission, close);
    assert_eq!(
        events(),
        [Event::FunctionRow(FunctionRowNotice::RefreshRateRefused(
            RefreshRateRefusal::PressNotAdmitted
        ))]
    );
}

/// An unconfirmed change is read once more, after the panel had time to
/// settle, unless a press, which reads it itself, or the role's end is first.
#[test]
fn an_unconfirmed_change_gets_one_later_read() {
    let started = |presses: &Presses| {
        assert!(!presses.canceled());
        assert!(!presses.canceled());
    };
    let presses = Presses::over(admitted());
    presses.press();
    presses.finish.send(CycleOutcome::Uncertain).unwrap();
    started(&presses);
    let ended = Instant::now();
    // A reset cancels the press before it, not the read.
    presses.admission.cancel_layer_actions();
    assert_eq!(presses.settled.recv_timeout(LIMIT), Ok(false));
    assert!(ended.elapsed() >= SETTLE / 2);
    assert!(presses.settled.recv_timeout(2 * SETTLE).is_err(), "once");
    // A refused or confirmed press leaves nothing to read.
    for outcome in [REFUSED, CycleOutcome::Changed] {
        presses.press();
        presses.finish.send(outcome).unwrap();
        started(&presses);
    }
    // A press comes first.
    presses.press();
    presses.finish.send(CycleOutcome::Uncertain).unwrap();
    started(&presses);
    presses.press();
    presses.finish.send(CycleOutcome::Changed).unwrap();
    started(&presses);
    assert!(presses.settled.recv_timeout(2 * SETTLE).is_err());
    // The role ends first.
    presses.press();
    presses.finish.send(CycleOutcome::Uncertain).unwrap();
    started(&presses);
    drop(presses.refresh);
    assert!(presses.settled.recv().is_err());
}

#[test]
fn a_stop_cancels_the_running_press() {
    let presses = Presses::over(admitted());
    presses.press();
    assert!(!presses.canceled());
    let (wake, _wakes) = std::sync::mpsc::sync_channel(1);
    Signals {
        stop: AtomicBool::new(false),
        wake,
    }
    .retire(&presses.admission);
    presses.finish.send(REFUSED).unwrap();
    assert!(presses.canceled());
}

/// However the role ends, its end cancels the running press and closes the
/// worker: a later press is dropped without a record.
#[test]
fn the_role_s_end_closes_the_worker() {
    events();
    let presses = Presses::over(admitted());
    presses.press();
    assert!(!presses.canceled());
    presses.press();
    let port = presses.refresh.port();
    let Presses {
        refresh,
        started,
        finish,
        cycle,
        ..
    } = presses;
    drop(refresh);
    port();
    finish.send(REFUSED).unwrap();
    assert!(started.recv_timeout(LIMIT).unwrap(), "the end canceled it");
    let deadline = Instant::now() + LIMIT;
    while cycle.strong_count() > 0 {
        assert!(Instant::now() < deadline, "the worker did not end");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(started.recv().is_err(), "a queued press ran");
    assert_eq!(events(), []);
}
