//! Fn+R's queue and worker: managed's `BoundedEnumActionPump` for the default
//! Fn layer's own actions, with the refresh-rate cycle as its one action
//! (`display_query::DisplayPort::cycle_refresh`).
//!
//! - A press only queues: neither the hook nor the action worker waits for a
//!   display write. Presses run one after another in order, and one that finds
//!   the queue full is dropped and recorded, as managed reports it.
//! - Managed `ResetFunctionPInput` (`Admission::on_reset`) and a stop drop the
//!   queued presses and cancel the running one before its submission. A
//!   submitted change always runs to its readback.
//! - A press runs only while the latest status still admits the layer's
//!   refresh-rate shortcut.
//! - As in managed there is no on-screen display and no retry; a failure is
//!   only recorded, with why the press was refused.
//! - After a change that may have been submitted without confirmation, the
//!   worker reads the display once more `SETTLE` later unless a press comes
//!   first (`DisplayPort::settle_refresh`): the doubt pauses display
//!   automation, which managed never does for Fn+R.
//!
//! The worker is not joined at the role's end. It may still be reading a
//! submitted change back, and the Display endpoint's withdrawal already waits
//! for that before it drains (`DisplayPort`).
use std::{
    io,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Release},
        },
    },
    thread,
    time::{Duration, Instant},
};

use openblade_domain::default_fn_layer::catalog::Shortcuts;
use openblade_platform_windows::agent_diagnostics::{Event, FunctionRowNotice, RefreshRateRefusal};

use super::{Admission, RefreshPort};
use crate::session_native::display_query::{CycleOutcome, DisplayPort};

/// Managed `BoundedEnumActionPump.DefaultCapacity`.
pub(super) const CAPACITY: usize = 16;
/// How long an unconfirmed change gets to settle before the worker reads the
/// display again.
pub(super) const SETTLE: Duration = Duration::from_secs(1);

/// The blocking refresh-rate operations.
pub(super) trait Cycle: Send + Sync {
    fn cycle(&self, canceled: &AtomicBool) -> CycleOutcome;
    /// The read that resolves an `Uncertain` cycle, if it can.
    fn settle(&self, canceled: &AtomicBool);
}

impl Cycle for DisplayPort {
    fn cycle(&self, canceled: &AtomicBool) -> CycleOutcome {
        self.cycle_refresh(canceled)
    }

    fn settle(&self, canceled: &AtomicBool) {
        self.settle_refresh(canceled);
    }
}

#[derive(Default)]
struct State {
    pending: usize,
    /// Cancels the cycles taken since the last reset.
    canceled: Arc<AtomicBool>,
    closed: bool,
}

impl State {
    /// Drop the queued presses and cancel the running one.
    fn reset(&mut self) {
        self.pending = 0;
        std::mem::take(&mut self.canceled).store(true, Release);
    }
}

#[derive(Default)]
pub(super) struct Queue {
    state: Mutex<State>,
    changed: Condvar,
}

impl Queue {
    /// The state is whole after any panic, so a poisoned lock is used as is.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the press was taken. A stopping role takes none silently.
    pub(super) fn push(&self) -> bool {
        let mut state = self.state();
        if state.closed {
            return true;
        }
        if state.pending == CAPACITY {
            return false;
        }
        state.pending += 1;
        self.changed.notify_one();
        true
    }

    pub(super) fn reset(&self) {
        self.state().reset();
    }

    pub(super) fn close(&self) {
        let mut state = self.state();
        state.reset();
        state.closed = true;
        self.changed.notify_one();
    }

    /// The next press with its cancellation, or none once closed.
    fn next(&self) -> Option<Arc<AtomicBool>> {
        let mut state = self
            .changed
            .wait_while(self.state(), |state| !state.closed && state.pending == 0)
            .unwrap_or_else(PoisonError::into_inner);
        if state.closed {
            return None;
        }
        state.pending -= 1;
        Some(Arc::clone(&state.canceled))
    }

    /// Wait `limit` without a press: the cancellation for what the worker
    /// does then, or none once a press is queued or the queue is closed.
    fn quiet(&self, limit: Duration) -> Option<Arc<AtomicBool>> {
        let (state, waited) = self
            .changed
            .wait_timeout_while(self.state(), limit, |state| {
                !state.closed && state.pending == 0
            })
            .unwrap_or_else(PoisonError::into_inner);
        waited.timed_out().then(|| Arc::clone(&state.canceled))
    }
}

/// The role's Fn+R worker, closed when dropped.
pub(super) struct Refresh {
    queue: Arc<Queue>,
    record: fn(Event),
}

impl Refresh {
    /// Start the worker over `cycle`; `admission` admits each press and tells
    /// the queue of its resets.
    pub(super) fn start(
        cycle: Arc<dyn Cycle>,
        admission: &Arc<Admission>,
        record: fn(Event),
    ) -> io::Result<Self> {
        let queue = Arc::new(Queue::default());
        let (worker, admits) = (Arc::clone(&queue), Arc::clone(admission));
        thread::Builder::new()
            .name("OpenBlade refresh-rate shortcut".into())
            .spawn(move || run(&worker, &*cycle, &admits, record))?;
        let resets = Arc::clone(&queue);
        admission.on_reset(Box::new(move || resets.reset()));
        Ok(Self { queue, record })
    }

    /// Where the hook runs send Fn+R.
    pub(super) fn port(&self) -> RefreshPort {
        let (queue, record) = (Arc::clone(&self.queue), self.record);
        Arc::new(move || {
            if !queue.push() {
                record(Event::FunctionRow(FunctionRowNotice::RefreshRateQueueFull));
            }
        })
    }
}

impl Drop for Refresh {
    fn drop(&mut self) {
        self.queue.close();
    }
}

pub(super) fn run(queue: &Queue, cycle: &dyn Cycle, admission: &Admission, record: fn(Event)) {
    let mut last = None;
    while let Some(canceled) = queue.next() {
        // The cancellation is taken first, so a reset after this check still
        // reaches the cycle.
        let outcome = if admission.admits_layer_shortcut(Shortcuts::REFRESH_RATE, Instant::now()) {
            cycle.cycle(&canceled)
        } else {
            CycleOutcome::Refused(RefreshRateRefusal::PressNotAdmitted)
        };
        let notice = match outcome {
            CycleOutcome::Changed | CycleOutcome::Unchanged => None,
            CycleOutcome::Unavailable => Some(FunctionRowNotice::RefreshRateUnavailable),
            // Managed's canceled action is no failure.
            CycleOutcome::Refused(_) if canceled.load(Acquire) => continue,
            CycleOutcome::Refused(why) => Some(FunctionRowNotice::RefreshRateRefused(why)),
            CycleOutcome::Uncertain => Some(FunctionRowNotice::RefreshRateUnconfirmed),
        };
        // Recorded once per run of the same failure.
        if let Some(notice) = notice.filter(|_| notice != last) {
            record(Event::FunctionRow(notice));
        }
        last = notice;
        if outcome == CycleOutcome::Uncertain
            && let Some(canceled) = queue.quiet(SETTLE)
        {
            cycle.settle(&canceled);
        }
    }
}
