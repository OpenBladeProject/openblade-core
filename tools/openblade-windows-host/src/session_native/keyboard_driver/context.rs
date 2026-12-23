//! The driver worker's function-row context (managed
//! `FunctionRowDriverContext` with its `FunctionRowDriverActionGuard`,
//! `FunctionRowDriverStopOutcome` and the driver Fn reads of
//! `WindowsReactiveKeyboardSource`): the decisions over two injected parts.
//!
//! - **Observer.** The Service status the context admits on (the verified
//!   input device, the primary mode and Driver mode, or the RZ09-0484
//!   driver function-row admission) and the Fn observer (the shared
//!   report-4 observation on the RZ09-0581 and RZ09-0528, the RZ09-0484's
//!   own Fn source), with the delivery feed they share.
//! - **Pump.** The bounded queue of media and brightness edges, its final
//!   native-brightness reset and the action guard that latches the first
//!   failure.
//!
//! The context is ready only for its own device, with nothing failed, the
//! row admitted (Driver mode active, or the RZ09-0484 admission) and a
//! primary mode known. Fn is read only while the observer still verifies
//! that device. Its stop runs every step once, each bounded by
//! `STOP_STEP_BOUND`, the pump first, so a slow observer cannot delay the
//! final reset; a pump that did not stop keeps the action client its
//! release may still need.
//!
//! Every failure is described with type names only, as managed, so the
//! worker's diagnostics carry no key or action.
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};

use openblade_domain::function_row::{Actions, Device, Event, Phase, PrimaryMode};
use openblade_platform_windows::{
    function_row_hook::executor::Leftover, snap_tap::driver::delivery::Feed,
};

use super::worker::{FunctionRow, Rejected};

/// Managed `StopStepBound`: each step of a stop gets this long.
pub(crate) const STOP_STEP_BOUND: Duration = Duration::from_secs(1);

/// A failure's type and its inner failure's type, never its message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Cause {
    pub(crate) kind: &'static str,
    pub(crate) inner: Option<&'static str>,
}

impl Cause {
    pub(crate) const fn new(kind: &'static str, inner: Option<&'static str>) -> Self {
        Self { kind, inner }
    }

    /// A step that outlived its bound, named as managed names it.
    pub(crate) const TIMED_OUT: Self = Self::new("TimeoutException", None);
    /// A step canceled where cancellation is not its expected end.
    pub(crate) const CANCELED: Self = Self::new("TaskCanceledException", None);
}

/// Managed `FunctionRowDriverActionGuard.Describe`.
pub(crate) fn describe(cause: Option<Cause>) -> String {
    match cause {
        None => "ExceptionType=None".to_owned(),
        Some(cause) => format!(
            "ExceptionType={}; InnerExceptionType={}",
            cause.kind,
            cause.inner.unwrap_or("None")
        ),
    }
}

/// Managed `FunctionRowDriverActionGuard`: the pump's executor runs each
/// edge and reset through it. The first failure latches it; a latched guard
/// still runs releases, so a held key can come up.
#[derive(Debug, Default)]
pub(crate) struct ActionGuard {
    failed: AtomicBool,
    reset_uncertain: AtomicBool,
    failure: OnceLock<Cause>,
}

impl ActionGuard {
    pub(crate) fn failed(&self) -> bool {
        self.failed.load(SeqCst)
    }

    /// The most recent reset failed: a native brightness key may still be
    /// pressed.
    pub(crate) fn reset_uncertain(&self) -> bool {
        self.reset_uncertain.load(SeqCst)
    }

    /// The first failure that latched the guard.
    pub(crate) fn failure(&self) -> Option<Cause> {
        self.failure.get().copied()
    }

    /// Runs one edge; skipped, successfully, when the guard latched and the
    /// edge is not a release.
    pub(crate) fn execute(
        &self,
        phase: Phase,
        action: impl FnOnce() -> Result<(), Cause>,
    ) -> Result<(), Cause> {
        if self.failed() && phase != Phase::Up {
            return Ok(());
        }
        action().inspect_err(|cause| self.latch(*cause))
    }

    /// Runs one reset: a success clears the uncertainty an earlier failed
    /// one left.
    pub(crate) fn reset(&self, reset: impl FnOnce() -> Result<(), Cause>) -> Result<(), Cause> {
        match reset() {
            Ok(()) => {
                self.reset_uncertain.store(false, SeqCst);
                Ok(())
            }
            Err(cause) => {
                self.reset_uncertain.store(true, SeqCst);
                self.latch(cause);
                Err(cause)
            }
        }
    }

    fn latch(&self, cause: Cause) {
        let _ = self.failure.set(cause);
        self.failed.store(true, SeqCst);
    }
}

/// How one bounded stop step ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Completed,
    /// Ended by the context's own cancellation, as managed's tasks can. The
    /// native steps have no such end; the recorded decisions do.
    #[cfg_attr(not(test), allow(dead_code))]
    Canceled,
    /// Still running when its bound passed.
    TimedOut,
    Faulted(Cause),
}

/// Managed `FunctionRowDriverStopOutcome`: every step's end, and the first
/// failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StopOutcome {
    first: Option<(&'static str, bool, Cause)>,
    failed_steps: u32,
    output_certain: bool,
}

impl Default for StopOutcome {
    fn default() -> Self {
        Self {
            first: None,
            failed_steps: 0,
            output_certain: true,
        }
    }
}

impl StopOutcome {
    /// Records one step. `output` marks a step whose overrun leaves output
    /// uncertain; `canceled_ends` one that the context's cancellation ends
    /// as expected.
    pub(crate) fn run(
        &mut self,
        step: &'static str,
        output: bool,
        canceled_ends: bool,
        outcome: Outcome,
    ) {
        let (timed_out, cause) = match outcome {
            Outcome::Completed => return,
            Outcome::Canceled if canceled_ends => return,
            Outcome::Canceled => (false, Cause::CANCELED),
            Outcome::TimedOut => (true, Cause::TIMED_OUT),
            Outcome::Faulted(cause) => (false, cause),
        };
        if output || !timed_out {
            self.output_certain = false;
        }
        if self.failed_steps == 0 {
            self.first = Some((step, timed_out, cause));
        }
        self.failed_steps += 1;
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed_steps != 0
    }

    /// No step that carries output failed or outlived its bound.
    pub(crate) fn output_certain(&self) -> bool {
        self.output_certain
    }

    pub(crate) fn describe(&self) -> Option<String> {
        self.first.map(|(step, timed_out, cause)| {
            format!(
                "Condition=StopFailed; Step={step}; Outcome={}; FailedSteps={}; {}",
                if timed_out { "TimedOut" } else { "Faulted" },
                self.failed_steps,
                describe(Some(cause))
            )
        })
    }
}

/// The bounded steps of one stop.
pub(crate) trait StopSteps {
    /// Ends the pump after its final native-brightness reset.
    fn pump(&mut self) -> Outcome;
    fn observation(&mut self) -> Outcome;
    fn observer(&mut self) -> Outcome;
    fn action_client(&mut self) -> Outcome;
    fn status_client(&mut self) -> Outcome;
}

/// Managed `Stop` after the lifetime's cancellation: each step in order,
/// the action client only after a pump that stopped.
pub(crate) fn run_stop(steps: &mut impl StopSteps) -> StopOutcome {
    let mut outcome = StopOutcome::default();
    outcome.run("Pump", true, false, steps.pump());
    let pump_stopped = outcome.output_certain();
    outcome.run("Observation", false, true, steps.observation());
    outcome.run("Observer", false, false, steps.observer());
    if pump_stopped {
        // A pump still running may yet send its final release.
        outcome.run("ActionClient", false, false, steps.action_client());
    }
    outcome.run("StatusClient", false, false, steps.status_client());
    outcome
}

/// Managed `StopCompleted`: the final reset completed and no output step
/// faulted or outlived its bound.
pub(crate) fn stop_completed(outcome: &StopOutcome, reset_uncertain: bool) -> bool {
    outcome.output_certain() && !reset_uncertain
}

/// Managed `Failed`.
pub(crate) fn failed(
    queue_rejected: bool,
    actions_failed: bool,
    observation_faulted: bool,
    source_completed: bool,
) -> bool {
    queue_rejected || actions_failed || observation_faulted || source_completed
}

/// The reads `ready` consults, in managed `Ready`'s order.
pub(crate) struct Readiness<'a> {
    pub(crate) failed: &'a dyn Fn() -> bool,
    pub(crate) blade18_admitted: &'a dyn Fn() -> bool,
    pub(crate) driver_mode_allows: &'a dyn Fn() -> bool,
    pub(crate) primary_mode: &'a dyn Fn() -> Option<PrimaryMode>,
    pub(crate) verified: &'a dyn Fn() -> Option<Device>,
}

/// Managed `Ready` for a context with its source.
pub(crate) fn ready(expected: Device, reads: &Readiness<'_>) -> bool {
    !(reads.failed)()
        && if expected == Device::Rz09_0484 {
            (reads.blade18_admitted)()
        } else {
            (reads.driver_mode_allows)()
        }
        && (reads.primary_mode)().is_some()
        && (reads.verified)() == Some(expected)
}

/// Managed `CanReadDriverFunctionKeyState`: the source still runs and still
/// verifies the expected device; on the RZ09-0484 no Fn reset is pending.
pub(crate) fn can_read(
    expected: Device,
    stopped: bool,
    completed: bool,
    blade18_reset_requested: impl FnOnce() -> bool,
    verified: impl FnOnce() -> Option<Device>,
) -> bool {
    !stopped
        && !completed
        && (expected != Device::Rz09_0484 || !blade18_reset_requested())
        && verified() == Some(expected)
}

/// Managed `IsDriverFunctionKeyKnown`.
pub(crate) fn function_key_known(
    expected: Device,
    can_read: bool,
    blade18_admitted: impl FnOnce() -> bool,
    blade18_known: impl FnOnce() -> bool,
    known: impl FnOnce() -> bool,
) -> bool {
    can_read
        && if expected == Device::Rz09_0484 {
            blade18_admitted() && blade18_known()
        } else {
            known()
        }
}

/// Managed `ReadDriverFunctionKeyState`.
pub(crate) fn function_key(
    expected: Device,
    can_read: bool,
    key: impl FnOnce() -> Option<bool>,
    blade18_key: impl FnOnce() -> Option<bool>,
) -> Option<bool> {
    if !can_read {
        None
    } else if expected == Device::Rz09_0484 {
        blade18_key()
    } else {
        key()
    }
}

/// Managed `DescribeFailure`. `source` is the Fn source's end: none while it
/// runs, with its fault when it ended faulted.
pub(crate) fn describe_failure(
    queue_rejected: bool,
    actions: &ActionGuard,
    observation_fault: Option<Cause>,
    source: Option<Option<Cause>>,
) -> Option<String> {
    if queue_rejected {
        return Some("Condition=QueueRejected".to_owned());
    }
    if actions.reset_uncertain() {
        return Some(format!(
            "Condition=ResetFailed; {}",
            describe(actions.failure())
        ));
    }
    if actions.failed() {
        return Some(format!(
            "Condition=ActionFailed; {}",
            describe(actions.failure())
        ));
    }
    if let Some(cause) = observation_fault {
        return Some(format!(
            "Condition=ObservationFaulted; {}",
            describe(Some(cause))
        ));
    }
    source.map(|cause| format!("Condition=SourceCompleted; {}", describe(cause)))
}

/// Managed `DescribeStopFailure`.
pub(crate) fn describe_stop_failure(
    outcome: Option<&StopOutcome>,
    actions: &ActionGuard,
    queue_rejected: bool,
) -> String {
    if let Some(step) = outcome.and_then(StopOutcome::describe) {
        return step;
    }
    if actions.reset_uncertain() {
        return format!("Condition=ResetFailed; {}", describe(actions.failure()));
    }
    if actions.failed() {
        return format!("Condition=ActionFailed; {}", describe(actions.failure()));
    }
    if queue_rejected {
        "Condition=QueueRejected".to_owned()
    } else {
        "Condition=Unknown".to_owned()
    }
}

/// The hook's `Recovery::ReleaseLost` and `Recovery::OutputUncertain`,
/// after the condition they explain. Managed has neither: its executor
/// tracks no hold it could not release.
pub(crate) fn describe_leftover(described: &mut String, leftover: Leftover) {
    if leftover.release_lost {
        described.push_str("; ReleaseLost");
    }
    if leftover.output_uncertain {
        described.push_str("; OutputUncertain");
    }
}

/// Managed `Stopped`.
pub(crate) fn stopped(
    queue_rejected: bool,
    actions_failed: bool,
    outcome: Option<&StopOutcome>,
) -> bool {
    !queue_rejected && !actions_failed && !outcome.is_some_and(StopOutcome::failed)
}

/// The Service status and the Fn observer one context reads.
pub(crate) trait Observer {
    /// The input device the Service status verifies.
    fn verified_device(&self) -> Option<Device>;
    fn primary_mode(&self) -> Option<PrimaryMode>;
    /// Driver mode is known active (managed `AllowsFunctionRowInterception`).
    fn driver_mode_allows(&self) -> bool;
    /// The RZ09-0484's driver function row is admitted.
    fn blade18_admitted(&self) -> bool;
    /// The status observation faulted.
    fn observation_fault(&self) -> Option<Cause>;
    /// The Fn source ended, with its fault if it faulted.
    fn source_end(&self) -> Option<Option<Cause>>;
    /// The RZ09-0484 Fn source asked for its reset.
    fn blade18_reset_requested(&self) -> bool;
    /// The shared report-4 Fn observation.
    fn function_key(&self) -> Option<bool>;
    /// The RZ09-0484 Fn snapshot, admitted only for its own collection in
    /// the local session.
    fn blade18_function_key(&self) -> Option<bool>;
    fn blade18_known(&self) -> bool;
    fn take_delivery_feed(&mut self) -> Option<Feed>;
    /// Cancels the context's lifetime: the status observation ends.
    fn cancel(&mut self);
    fn stop_observation(&mut self) -> Outcome;
    fn stop_observer(&mut self) -> Outcome;
    fn stop_status_client(&mut self) -> Outcome;
}

/// The media and brightness pump one context feeds.
pub(crate) trait Pump {
    /// False when the queue refused the edge.
    fn try_enqueue(&mut self, event: Event) -> bool;
    fn reset(&mut self);
    fn performable(&self) -> Actions;
    fn guard(&self) -> &ActionGuard;
    /// What the actions left to recovery once the pump ran its final
    /// reset: a native usage whose release was not applied, or output that
    /// may have been submitted unconfirmed. Nothing before.
    fn leftover(&self) -> Leftover;
    /// Ends the queue after its final native-brightness reset.
    fn stop(&mut self) -> Outcome;
    fn stop_action_client(&mut self) -> Outcome;
}

/// One context for one expected device (managed `FunctionRowDriverContext`).
pub(crate) struct Context<O, P> {
    expected: Device,
    observer: O,
    pump: P,
    queue_rejected: bool,
    stop: Option<StopOutcome>,
    stop_completed: bool,
}

impl<O: Observer, P: Pump> Context<O, P> {
    pub(crate) fn new(expected: Device, observer: O, pump: P) -> Self {
        Self {
            expected,
            observer,
            pump,
            queue_rejected: false,
            stop: None,
            stop_completed: false,
        }
    }

    fn can_read(&self) -> bool {
        can_read(
            self.expected,
            self.stop.is_some(),
            self.observer.source_end().is_some(),
            || self.observer.blade18_reset_requested(),
            || self.observer.verified_device(),
        )
    }

    fn stopped(&self) -> bool {
        stopped(
            self.queue_rejected,
            self.pump.guard().failed(),
            self.stop.as_ref(),
        )
    }
}

impl<O: Observer, P: Pump> FunctionRow for Context<O, P> {
    fn failed(&self) -> bool {
        failed(
            self.queue_rejected,
            self.pump.guard().failed(),
            self.observer.observation_fault().is_some(),
            self.observer.source_end().is_some(),
        )
    }

    fn ready(&self) -> bool {
        ready(
            self.expected,
            &Readiness {
                failed: &|| self.failed(),
                blade18_admitted: &|| self.observer.blade18_admitted(),
                driver_mode_allows: &|| self.observer.driver_mode_allows(),
                primary_mode: &|| self.observer.primary_mode(),
                verified: &|| self.observer.verified_device(),
            },
        )
    }

    fn function_key(&self) -> Option<bool> {
        function_key(
            self.expected,
            self.can_read(),
            || self.observer.function_key(),
            || self.observer.blade18_function_key(),
        )
    }

    fn function_key_known(&self) -> bool {
        function_key_known(
            self.expected,
            self.can_read(),
            || self.observer.blade18_admitted(),
            || self.observer.blade18_known(),
            || self.observer.function_key().is_some(),
        )
    }

    fn device(&self) -> Option<Device> {
        self.observer.verified_device()
    }

    fn primary_mode(&self) -> Option<PrimaryMode> {
        self.observer.primary_mode()
    }

    fn driver_mode_allows(&self) -> bool {
        self.observer.driver_mode_allows()
    }

    fn performable(&self) -> Actions {
        self.pump.performable()
    }

    fn take_delivery_feed(&mut self) -> Option<Feed> {
        self.observer.take_delivery_feed()
    }

    fn publish(&mut self, event: Event) -> Result<(), Rejected> {
        if self.pump.try_enqueue(event) {
            Ok(())
        } else {
            self.queue_rejected = true;
            Err(Rejected)
        }
    }

    fn reset(&mut self) {
        self.pump.reset();
    }

    fn stop(&mut self) -> bool {
        if self.stop.is_some() {
            return self.stopped();
        }
        self.observer.cancel();
        let outcome = run_stop(&mut Parts(&mut self.observer, &mut self.pump));
        self.stop_completed = stop_completed(&outcome, self.pump.guard().reset_uncertain())
            && self.pump.leftover() == Leftover::default();
        self.stop = Some(outcome);
        self.stopped()
    }

    fn stop_completed(&self) -> bool {
        self.stop_completed
    }

    fn describe_failure(&self) -> Option<String> {
        describe_failure(
            self.queue_rejected,
            self.pump.guard(),
            self.observer.observation_fault(),
            self.observer.source_end(),
        )
    }

    fn describe_stop_failure(&self) -> String {
        let mut described =
            describe_stop_failure(self.stop.as_ref(), self.pump.guard(), self.queue_rejected);
        describe_leftover(&mut described, self.pump.leftover());
        described
    }
}

/// A context's parts as its stop steps.
struct Parts<'a, O, P>(&'a mut O, &'a mut P);

impl<O: Observer, P: Pump> StopSteps for Parts<'_, O, P> {
    fn pump(&mut self) -> Outcome {
        self.1.stop()
    }
    fn observation(&mut self) -> Outcome {
        self.0.stop_observation()
    }
    fn observer(&mut self) -> Outcome {
        self.0.stop_observer()
    }
    fn action_client(&mut self) -> Outcome {
        self.1.stop_action_client()
    }
    fn status_client(&mut self) -> Outcome {
        self.0.stop_status_client()
    }
}

#[cfg(test)]
mod tests;
