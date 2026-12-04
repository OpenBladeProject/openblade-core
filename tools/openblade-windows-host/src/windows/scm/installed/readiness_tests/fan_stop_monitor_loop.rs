//! The Fan Stop maintenance loop's automatic Stop monitor slot
//! (`maintain_fan_stop_loop`, `MonitorSlot`) over a source that counts its
//! passes and runs, on the paused clock: runs start only at interval ticks
//! and at most once per `FAN_STOP_MONITOR`, never at a change, one at a
//! time, with passes continuing beside a run in flight and the run polled
//! while the loop waits for the source, and dropping the loop drops the run.
use super::*;
use crate::installed::readiness::thermal_mutation::{FAN_STOP_MAINTENANCE, FAN_STOP_MONITOR};

/// What the loop did to the source.
#[derive(Default)]
struct Counts {
    passes: Cell<usize>,
    runs: Cell<usize>,
    finished: Cell<usize>,
    dropped: Cell<usize>,
    /// Holds every run until cleared.
    held: Cell<bool>,
}

struct MonitorSource {
    inner: TestSource,
    wake: watch::Receiver<u64>,
    counts: Rc<Counts>,
}

/// Counts a run dropped before it finished.
struct Run(Rc<Counts>, bool);

impl Drop for Run {
    fn drop(&mut self) {
        if !self.1 {
            self.0.dropped.set(self.0.dropped.get() + 1);
        }
    }
}

impl StatusSource for MonitorSource {
    fn snapshot(&mut self, caller: Caller, at: Instant) -> Pending<'_, Snapshot> {
        self.inner.snapshot(caller, at)
    }
    fn drain(&mut self) -> Pending<'_, ()> {
        self.inner.drain()
    }
    fn fan_stop_wake(&self) -> Option<watch::Receiver<u64>> {
        Some(self.wake.clone())
    }
    fn maintain_fan_stop(&mut self) -> Option<Reconciling> {
        let counts = self.counts.clone();
        counts.passes.set(counts.passes.get() + 1);
        Some(Box::pin(async { Ok(()) }))
    }
    fn monitor_fan_stop(&mut self) -> Option<Reconciling> {
        let counts = self.counts.clone();
        counts.runs.set(counts.runs.get() + 1);
        Some(Box::pin(async move {
            let mut run = Run(counts, false);
            while run.0.held.get() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            run.1 = true;
            run.0.finished.set(run.0.finished.get() + 1);
            Ok(())
        }))
    }
}

fn source() -> (Mutex<Box<dyn StatusSource>>, watch::Sender<u64>, Rc<Counts>) {
    let (wake, receiver) = watch::channel(0);
    let counts = Rc::new(Counts::default());
    let source = MonitorSource {
        inner: TestSource {
            fault: Fault::None,
            events: Events::default(),
            publications: None,
        },
        wake: receiver,
        counts: counts.clone(),
    };
    (Mutex::new(Box::new(source)), wake, counts)
}

async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

/// Advances the paused clock by `by` in maintenance intervals.
async fn elapse(by: Duration) {
    for _ in 0..by.as_millis() / FAN_STOP_MAINTENANCE.as_millis() {
        tokio::time::advance(FAN_STOP_MAINTENANCE).await;
        settle().await;
    }
}

/// Runs `script` beside the loop, which must not end.
async fn beside(source: &Mutex<Box<dyn StatusSource>>, script: impl Future<Output = ()>) {
    let maintained = maintain_fan_stop_loop(source);
    tokio::pin!(maintained);
    tokio::select! {
        biased;
        ended = &mut maintained => panic!("the loop ended: {ended:?}"),
        () = script => {}
    }
}

/// A run at the first tick, then one per monitor interval, each after
/// that tick's pass.
#[tokio::test(start_paused = true)]
async fn runs_start_at_ticks_once_per_monitor_interval() {
    let (source, _wake, counts) = source();
    beside(&source, async {
        settle().await;
        assert_eq!((counts.passes.get(), counts.runs.get()), (1, 1));
        elapse(FAN_STOP_MONITOR * 10).await;
        assert_eq!(counts.runs.get(), 11);
        assert_eq!(counts.finished.get(), 11);
        let per_run = (FAN_STOP_MONITOR.as_millis() / FAN_STOP_MAINTENANCE.as_millis()) as usize;
        assert_eq!(counts.passes.get(), 1 + 10 * per_run);
    })
    .await;
}

/// A change of the client's count wakes a pass and never a run, however
/// many arrive between ticks.
#[tokio::test(start_paused = true)]
async fn a_change_wakes_a_pass_and_never_starts_a_run() {
    let (source, wake, counts) = source();
    beside(&source, async {
        settle().await;
        assert_eq!((counts.passes.get(), counts.runs.get()), (1, 1));
        for change in 1..=20 {
            wake.send_replace(change);
            settle().await;
        }
        assert_eq!(counts.passes.get(), 21);
        assert_eq!(counts.runs.get(), 1);
    })
    .await;
}

/// A run in flight keeps the slot: passes go on at every tick and change
/// beside it, no second run starts, and the next starts at a tick once it
/// has finished.
#[tokio::test(start_paused = true)]
async fn passes_go_on_beside_a_run_in_flight() {
    let (source, wake, counts) = source();
    counts.held.set(true);
    beside(&source, async {
        settle().await;
        assert_eq!((counts.passes.get(), counts.runs.get()), (1, 1));
        elapse(FAN_STOP_MONITOR * 5).await;
        wake.send_replace(1);
        settle().await;
        let passes = counts.passes.get();
        assert!(passes >= 11, "{passes}");
        assert_eq!((counts.runs.get(), counts.finished.get()), (1, 0));
        counts.held.set(false);
        tokio::time::advance(Duration::from_millis(50)).await;
        settle().await;
        assert_eq!((counts.runs.get(), counts.finished.get()), (1, 1));
        elapse(FAN_STOP_MAINTENANCE).await;
        assert_eq!(counts.runs.get(), 2);
    })
    .await;
}

/// Dropping the loop drops the run in flight with it.
#[tokio::test(start_paused = true)]
async fn dropping_the_loop_drops_the_run() {
    let (source, _wake, counts) = source();
    counts.held.set(true);
    beside(&source, async {
        settle().await;
        elapse(FAN_STOP_MAINTENANCE * 3).await;
        assert_eq!((counts.runs.get(), counts.dropped.get()), (1, 0));
    })
    .await;
    assert_eq!((counts.runs.get(), counts.dropped.get()), (1, 1));
}

/// The origin tick holds the source while it waits for the operation gate,
/// which a run may hold until it is polled to its end: the loop keeps
/// polling the run while it waits for the source, so the holder that waits
/// for the run sees it finish.
#[tokio::test(start_paused = true)]
async fn a_run_is_polled_while_the_loop_waits_for_the_source() {
    let (source, _wake, counts) = source();
    counts.held.set(true);
    beside(&source, async {
        settle().await;
        assert_eq!((counts.runs.get(), counts.finished.get()), (1, 0));
        let holder = source.lock().await;
        // The next tick's pass waits for the source.
        elapse(FAN_STOP_MAINTENANCE).await;
        let passes = counts.passes.get();
        counts.held.set(false);
        tokio::time::advance(Duration::from_millis(100)).await;
        settle().await;
        assert_eq!((counts.finished.get(), counts.passes.get()), (1, passes));
        drop(holder);
        settle().await;
        assert_eq!(counts.passes.get(), passes + 1);
        elapse(FAN_STOP_MONITOR).await;
        assert_eq!(counts.runs.get(), 2);
    })
    .await;
}
