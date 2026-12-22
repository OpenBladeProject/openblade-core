//! The function row's route into the manual display writes.
//!
//! The function-row role and the Display endpoint are separate features. The
//! endpoint publishes its writer and brightness owner here once it holds the
//! managed Display pipe, and withdraws them before it drains the owner. A
//! display brightness key and Fn+R therefore reach the panel only through the
//! endpoint's one writer, write gate and recovery checkpoint, and only while
//! this Agent owns the Display pipe, which a managed Agent then cannot hold.
#[cfg(openblade_function_row_refresh)]
use super::refresh_cycle::CycleOutcome;
use super::{observation::SharedBrightness, write::Writer};
#[cfg(openblade_function_row_brightness)]
use openblade_platform_windows::function_row_hook::executor::Direction;
use std::{
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, atomic::AtomicBool},
    time::Duration,
};

/// How long a withdrawal waits for a running step before the drain: one
/// admitted write's three two-second WMI calls and its reply read, with room
/// for the gate; a refresh-rate change makes one CCD submission and its
/// readback. A step may first read the display to resolve an earlier one; if
/// its cancel comes during that read it submits nothing. It bounds that wait only: the hook's step waits for the gate as
/// managed's does, and a relayed one up to `RELAYED_GATE_WAIT`. A step
/// still running after it meets a draining owner, which makes it `Uncertain`
/// through the checkpoint like any other lost worker.
pub(in crate::session_native) const STEP_LIMIT: Duration = Duration::from_secs(8);

/// How long a step the Razer-driver worker relays waits for the display
/// operation gate; past it, or on the relay's cancel, it submits nothing.
#[cfg(all(
    openblade_function_row_brightness,
    feature = "agent-snap-tap-driver-v1"
))]
pub(in crate::session_native) const RELAYED_GATE_WAIT: Duration = Duration::from_secs(4);

/// The longest a relayed step runs: the gate wait, then the read that resolves
/// an earlier unconfirmed step, its one write and its reply read, each within
/// the brightness worker's own reply limit.
#[cfg(all(
    openblade_function_row_brightness,
    feature = "agent-snap-tap-driver-v1"
))]
pub(in crate::session_native) const RELAYED_STEP_LIMIT: Duration = RELAYED_GATE_WAIT
    .saturating_add(openblade_platform_windows::brightness::READ_LIMIT)
    .saturating_add(openblade_platform_windows::brightness::WRITE_LIMIT)
    .saturating_add(openblade_platform_windows::brightness::READ_LIMIT);

/// Shared by the installed monitor between the two roles. Tests publish
/// another route type to check the endpoint's publication order.
///
/// The slot holds only the route and a count of running steps, both whole
/// after any panic, so a poisoned lock is used as is: a withdrawal must
/// still withdraw, and a step still finds no route after it.
pub(in crate::session_native) struct DisplayPort<R = Route> {
    slot: Mutex<Slot<R>>,
    idle: Condvar,
    /// Told whether a route is published after each publication and
    /// withdrawal, and at once when it registers. It runs under this lock,
    /// never under the slot's, so it sees the changes in order.
    watcher: Mutex<Option<Watcher>>,
}

type Watcher = Box<dyn Fn(bool) + Send + Sync>;

struct Slot<R> {
    route: Option<R>,
    running: usize,
}

impl<R> Default for DisplayPort<R> {
    fn default() -> Self {
        Self {
            slot: Mutex::new(Slot {
                route: None,
                running: 0,
            }),
            idle: Condvar::new(),
            watcher: Mutex::new(None),
        }
    }
}

#[derive(Clone)]
pub(in crate::session_native) struct Route {
    writer: Writer,
    brightness: SharedBrightness,
}

/// What one display brightness step did.
#[cfg(openblade_function_row_brightness)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_native) enum StepOutcome {
    /// The step changed the panel, and its readback confirms this level.
    Changed(u8),
    /// Nothing was submitted: the panel is already at the end of its range.
    Unchanged,
    /// Refused or failed before any submission.
    Refused,
    /// A submission may have occurred without confirmation, or the operation
    /// failed after its admission.
    Uncertain,
    /// The Display endpoint is not serving.
    Unavailable,
}

/// Withdraws the route when dropped; `withdraw` also waits for running steps.
pub(in crate::session_native) struct Publication<R = Route>(Arc<DisplayPort<R>>);

impl<R> Drop for Publication<R> {
    fn drop(&mut self) {
        // A key must not reach a drained owner.
        self.0.slot().route = None;
        self.0.tell();
    }
}

impl<R: Send + 'static> Publication<R> {
    /// Withdraw the route, then wait up to `STEP_LIMIT` for a step that
    /// copied it before the withdrawal. Returns whether none still runs.
    pub(super) async fn withdraw(self) -> bool {
        let port = Arc::clone(&self.0);
        drop(self);
        tokio::task::spawn_blocking(move || port.wait_idle(STEP_LIMIT))
            .await
            .unwrap_or(false)
    }
}

/// One running step; ending it may let a withdrawal proceed.
struct Running<'a, R>(&'a DisplayPort<R>);

impl<R> Drop for Running<'_, R> {
    fn drop(&mut self) {
        let mut slot = self.0.slot();
        slot.running -= 1;
        if slot.running == 0 {
            self.0.idle.notify_all();
        }
    }
}

impl<R> DisplayPort<R> {
    fn slot(&self) -> MutexGuard<'_, Slot<R>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(in crate::session_native) fn publish(self: &Arc<Self>, route: R) -> Publication<R> {
        self.slot().route = Some(route);
        self.tell();
        Publication(Arc::clone(self))
    }

    /// Whether a route is published.
    pub(in crate::session_native) fn published(&self) -> bool {
        self.slot().route.is_some()
    }

    fn watcher(&self) -> MutexGuard<'_, Option<Watcher>> {
        self.watcher.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tell `watcher` whether a route is published, now and after every
    /// change; it replaces an earlier one.
    pub(in crate::session_native) fn watch(&self, watcher: Watcher) {
        let mut slot = self.watcher();
        watcher(self.published());
        *slot = Some(watcher);
    }

    fn tell(&self) {
        if let Some(watcher) = &*self.watcher() {
            watcher(self.published());
        }
    }

    /// A copy of the published route, counted as running until the guard
    /// drops. The slot is held only to copy the route, never across a step.
    fn enter(&self) -> Option<(R, Running<'_, R>)>
    where
        R: Clone,
    {
        let mut slot = self.slot();
        let route = slot.route.clone()?;
        slot.running += 1;
        Some((route, Running(self)))
    }

    /// Whether no step runs, waiting at most `limit` for one to end.
    fn wait_idle(&self, limit: Duration) -> bool {
        let (slot, _) = self
            .idle
            .wait_timeout_while(self.slot(), limit, |slot| slot.running > 0)
            .unwrap_or_else(PoisonError::into_inner);
        slot.running == 0
    }
}

impl DisplayPort {
    pub(super) fn publish_route(
        self: &Arc<Self>,
        writer: Writer,
        brightness: SharedBrightness,
    ) -> Publication {
        self.publish(Route { writer, brightness })
    }

    /// Blocking: one brightness step through the published route, waiting for the
    /// display operation gate as managed's does.
    ///
    /// A step that copied the route just before the endpoint withdrew it
    /// still runs, and the withdrawal waits for it before the drain. The
    /// endpoint sets its stop before withdrawing, which the write fence
    /// observes, so such a step is refused before any submission; one that
    /// passed the fence first is recorded through the checkpoint like any
    /// other.
    #[cfg(openblade_function_row_brightness)]
    pub(in crate::session_native) fn step(
        &self,
        direction: Direction,
        canceled: &AtomicBool,
    ) -> StepOutcome {
        self.run(direction, canceled, None)
    }

    /// Blocking: `step` for the Razer-driver worker's relay, within
    /// `RELAYED_STEP_LIMIT`: it waits at most `RELAYED_GATE_WAIT` for the
    /// gate, and a cancel ends that wait. Past either it is `Refused` with
    /// nothing submitted, on this thread, so nothing follows its answer.
    #[cfg(all(
        openblade_function_row_brightness,
        feature = "agent-snap-tap-driver-v1"
    ))]
    pub(in crate::session_native) fn relayed_step(
        &self,
        direction: Direction,
        canceled: &AtomicBool,
    ) -> StepOutcome {
        self.run(direction, canceled, Some(RELAYED_GATE_WAIT))
    }

    #[cfg(openblade_function_row_brightness)]
    fn run(
        &self,
        direction: Direction,
        canceled: &AtomicBool,
        gate_wait: Option<Duration>,
    ) -> StepOutcome {
        let Some((route, _running)) = self.enter() else {
            return StepOutcome::Unavailable;
        };
        classify(
            route
                .writer
                .step_brightness(&route.brightness, direction, canceled, gate_wait)
                .map(|(outcome, level)| (outcome.status, level)),
        )
    }

    /// Blocking: one Fn+R cycle through the published route, as `step`. A
    /// cancel that arrives before the submission leaves the panel as it is;
    /// a submitted change always runs to its readback.
    #[cfg(openblade_function_row_refresh)]
    pub(in crate::session_native) fn cycle_refresh(&self, canceled: &AtomicBool) -> CycleOutcome {
        let Some((route, _running)) = self.enter() else {
            return CycleOutcome::Unavailable;
        };
        // As in `classify`, a fatal error may follow a submission.
        route
            .writer
            .cycle_refresh_rate(&route.brightness, canceled)
            .unwrap_or(CycleOutcome::Uncertain)
    }

    /// Blocking: one read, with no press, that resolves what an `Uncertain`
    /// cycle left in doubt. What it cannot resolve waits for the next press or
    /// an explicit read.
    #[cfg(openblade_function_row_refresh)]
    pub(in crate::session_native) fn settle_refresh(&self, canceled: &AtomicBool) {
        if let Some((route, _running)) = self.enter() {
            let _ = route
                .writer
                .settle_refresh_rate(&route.brightness, canceled);
        }
    }
}

/// The step's outcome from the recorded operation. A fatal error may follow
/// a submission, so it is uncertain; that includes a poisoned recovery or
/// gate lock, which fails the operation after any admission it had.
#[cfg(openblade_function_row_brightness)]
fn classify(result: std::io::Result<(super::recovery::Status, Option<u8>)>) -> StepOutcome {
    use super::recovery::Status;
    match result {
        Ok((_, Some(shown))) => StepOutcome::Changed(shown),
        Ok((status, None)) => match status {
            Status::Succeeded => StepOutcome::Unchanged,
            Status::Blocked | Status::Failed => StepOutcome::Refused,
            Status::Indeterminate => StepOutcome::Uncertain,
        },
        Err(_) => StepOutcome::Uncertain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(openblade_function_row_brightness)]
    #[test]
    fn only_a_confirmed_change_carries_a_level() {
        use crate::session_native::display_query::recovery::Status;
        let without_level = |status| classify(Ok((status, None)));
        assert_eq!(
            classify(Ok((Status::Succeeded, Some(40)))),
            StepOutcome::Changed(40)
        );
        assert_eq!(without_level(Status::Succeeded), StepOutcome::Unchanged);
        for status in [Status::Blocked, Status::Failed] {
            assert_eq!(without_level(status), StepOutcome::Refused);
        }
        assert_eq!(without_level(Status::Indeterminate), StepOutcome::Uncertain);
        assert_eq!(
            classify(Err(std::io::Error::other("worker lost"))),
            StepOutcome::Uncertain
        );
    }

    /// A step that copied the route before the withdrawal holds the drain
    /// back until it ends; no step starts after the withdrawal.
    #[tokio::test]
    async fn a_withdrawal_waits_for_a_running_step_before_the_drain() {
        use std::sync::{atomic::Ordering::SeqCst, mpsc};
        let port = Arc::new(DisplayPort::<u8>::default());
        let published = port.publish(1);
        let (entered, on_entered) = mpsc::channel();
        let (finish, on_finish) = mpsc::channel::<()>();
        let ended = Arc::new(AtomicBool::new(false));
        let step = {
            let port = port.clone();
            let ended = ended.clone();
            std::thread::spawn(move || {
                let (route, running) = port.enter().unwrap();
                entered.send(route).unwrap();
                on_finish.recv().unwrap();
                ended.store(true, SeqCst);
                drop(running);
            })
        };
        assert_eq!(on_entered.recv().unwrap(), 1);
        let withdrawal = tokio::spawn(published.withdraw());
        while port.published() {
            tokio::task::yield_now().await;
        }
        assert!(
            port.enter().is_none(),
            "a step started after the withdrawal"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!withdrawal.is_finished(), "the drain did not wait");
        finish.send(()).unwrap();
        assert!(withdrawal.await.unwrap());
        assert!(ended.load(SeqCst));
        step.join().unwrap();
    }

    #[test]
    fn the_wait_for_a_running_step_is_bounded() {
        let port = Arc::new(DisplayPort::<u8>::default());
        let published = port.publish(1);
        let (_, running) = port.enter().unwrap();
        drop(published);
        assert!(!port.wait_idle(Duration::from_millis(20)));
        drop(running);
        assert!(port.wait_idle(Duration::from_millis(20)));
    }

    #[test]
    fn an_unpublished_port_is_unavailable() {
        let port = DisplayPort::default();
        let canceled = AtomicBool::new(false);
        #[cfg(openblade_function_row_brightness)]
        assert_eq!(
            port.step(Direction::Increase, &canceled),
            StepOutcome::Unavailable
        );
        #[cfg(openblade_function_row_refresh)]
        assert_eq!(port.cycle_refresh(&canceled), CycleOutcome::Unavailable);
    }
}
