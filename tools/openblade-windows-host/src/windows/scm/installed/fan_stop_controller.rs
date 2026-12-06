//! Managed `FanStopController`'s guardian paths
//! (`OpenBlade.Service/FanStopController.cs`): the Fan Stop status, a manual
//! Stop or Auto (`SetGuardianModeAsync`, 510-618), the owned handback
//! (`ReturnGuardianToAutomaticAsync`, 620-657), and the reconciliation every
//! lifecycle path ends in (`ReconcileAsync`, 392-417).
//!
//! The caller holds the Service's operation gate, as managed's does. Nothing
//! here borrows the controller across a wait: each step borrows, decides and
//! releases, so a status read between two steps never finds it borrowed.
//!
//! # Cancellation
//!
//! Managed cancels a request through its token and then, once a Stop was
//! dispatched, still requests the owner's Auto with a budget of its own
//! (510-618). A native request is canceled by being dropped, so a dropped
//! Stop latches the same Auto as it goes ([`Guardian::set_mode`]); the
//! maintenance pass then observes the handback. Nothing is terminated and no
//! Auto is ever sent twice.
//!
//! # Deviations
//!
//! - An explicit Auto waits for the handback under
//!   [`AUTOMATIC_CLEANUP_BUDGET`], where managed waits on the listener's
//!   token alone: the native gate has no such token to end the wait.
//! - A hardware lease that could not be drained cleanly fences
//!   ([`AcquireError::Ambiguous`]); managed's single hardware gate can only
//!   be canceled while waiting.
use super::super::super::fan_stop_startup::Startup;
use super::backend::{Backend, Dispatch, Lease};
use crate::service_status::fan_stop::{Guardian as Published, RECOVERY, UNAVAILABLE, mode, state};
use openblade_windows_host::fan_stop_client::{
    Admission, ObservedState, OperationId, Phase, Snapshot, StartupDisposition, Submission,
};
use serde_json::Value;
use std::{cell::RefCell, future::Future, io, pin::Pin, rc::Rc, time::Duration};
use tokio::time::{Instant, sleep};

/// Managed's bound on the owner's startup and Stop confirmation (589).
pub(super) const CONFIRMATION_BUDGET: Duration = Duration::from_secs(45);
/// Managed `FanStopController.AutomaticCleanupBudget`.
pub(super) const AUTOMATIC_CLEANUP_BUDGET: Duration = Duration::from_secs(60);
/// Managed's polling interval while it waits for the owner (604, 646).
const POLL: Duration = Duration::from_millis(25);

/// Managed's reply when an Auto wait outlives its budget
/// (`ReleaseFanStopForLifecycleAsync`).
pub(super) const CLEANUP_EXPIRED: &str = "The independent fan-stop Auto cleanup budget expired; retained ownership or recovery state requires attention.";
const RELEASED: &str = "Guardian native ownership is released.";

/// Managed `ControlOperationStatus`, as the controller replies.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Verdict {
    Stored,
    Applied,
    Blocked,
}

/// Managed `ControlOperationResult`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Reply {
    pub(super) verdict: Verdict,
    pub(super) message: String,
}

impl Reply {
    fn new(verdict: Verdict, message: impl Into<String>) -> Self {
        Self {
            verdict,
            message: message.into(),
        }
    }
    fn blocked(message: impl Into<String>) -> Self {
        Self::new(Verdict::Blocked, message)
    }
    fn applied(message: impl Into<String>) -> Self {
        Self::new(Verdict::Applied, message)
    }
    pub(super) fn is_applied(&self) -> bool {
        self.verdict == Verdict::Applied
    }
}

/// Why the hardware lease was not taken.
#[derive(Debug)]
pub(super) enum AcquireError {
    /// Nothing was in flight or everything drained: nothing is uncertain,
    /// and the Stop is refused before dispatch.
    Refused,
    /// An operation in flight could not be drained cleanly, or its
    /// submission is unresolved. It is never replayed; Fan Stop fences.
    Ambiguous(io::Error),
}

/// Managed `ConfigureHardwareDelegation`: takes the exclusive hardware lease
/// for one guardian operation, after every ordinary operation has drained.
pub(super) trait Delegate {
    fn acquire(&self) -> Pin<Box<dyn Future<Output = Result<Lease, AcquireError>> + '_>>;
}

/// What a request or a lifecycle pass supplies: managed's callbacks to
/// `SetModeAsync` and `ReconcileAsync`, and the backend's admission reader.
pub(super) trait Context {
    /// Managed `Capabilities.HasFanStopEvidence`.
    fn has_evidence(&self) -> bool;
    /// Managed `ReadAdmissionAsync` (`ReadFanStopServiceAdmissionAsync`),
    /// which may read the device before a Stop is delegated.
    fn admission(&self) -> Pin<Box<dyn Future<Output = io::Result<Admission>> + '_>>;
    /// Managed `stillAdmitted` (`FanStopCommandAdmitted`).
    fn command_admitted(&self) -> bool;
    /// Managed `requestAdmitted` (the caller still controls the session).
    fn request_admitted(&self) -> bool;
    /// Managed `stopEntryAdmitted` (`FanStopEntryAdmitted`).
    fn stop_entry_admitted(&self) -> bool;
    /// Managed `ownedContinuationAdmitted`.
    fn continuation_admitted(&self) -> bool;
    /// Managed `ResolveCurrentFanIntent`, as the status publishes it.
    fn normal_fan_control(&self) -> Option<Value>;
    /// The hardware lease is held and the client is about to be asked to
    /// start. Whatever the owner's pump reads must be in place now: its
    /// first beat can come before this request's next step.
    fn leased(&self) {}
}

/// Managed `FanStopStatus`, without the members the projection adds.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Status {
    requested_mode: i32,
    state: i32,
    can_stop: bool,
    can_return_to_automatic: bool,
    normal_fan_control: Option<Value>,
    message: Option<String>,
}

impl Status {
    fn inactive() -> Self {
        Self {
            requested_mode: mode::AUTOMATIC,
            state: state::INACTIVE,
            can_stop: false,
            can_return_to_automatic: false,
            normal_fan_control: None,
            message: None,
        }
    }
}

struct Controller {
    backend: Backend,
    status: Status,
    confirmed_stop_generation: u64,
    counted: OperationId,
    hold: Startup,
}

impl Controller {
    /// Managed `RequiresRecovery`: this controller's fence, or the startup
    /// fence the shared handle carries.
    fn requires_recovery(&self) -> bool {
        self.status.state == state::RECOVERY_REQUIRED || self.hold.fenced()
    }

    fn owns_stop(&self) -> bool {
        self.status.state == state::STOPPED
    }

    fn holds_automatic(&self) -> bool {
        self.status.state == state::AUTOMATIC
    }

    fn blocks_ordinary_hardware(&self) -> bool {
        self.requires_recovery() || self.backend.blocks_ordinary_hardware()
    }

    /// The recovery status message every refused request replies with.
    fn recovery_message(&self) -> String {
        if self.status.state == state::RECOVERY_REQUIRED
            && let Some(message) = &self.status.message
        {
            return message.clone();
        }
        self.hold.pause().unwrap_or_else(|| RECOVERY.into())
    }

    fn message_or(&self, fallback: &str) -> String {
        self.status
            .message
            .clone()
            .unwrap_or_else(|| fallback.into())
    }

    /// Managed `Fence`: recovery is required for the rest of the process.
    fn fence(&mut self, message: &str, normal: Option<Value>) -> Reply {
        self.status.state = state::RECOVERY_REQUIRED;
        self.status.can_stop = false;
        self.status.can_return_to_automatic = false;
        if self.status.normal_fan_control.is_none() {
            self.status.normal_fan_control = normal;
        }
        self.status.message = Some(message.into());
        self.hold.fence(message);
        Reply::blocked(message)
    }

    /// Managed `ObserveGuardian`.
    fn observe(&mut self) {
        let snapshot = self.backend.snapshot();
        if snapshot.stop_confirmed && self.counted != snapshot.operation {
            self.counted = snapshot.operation;
            self.confirmed_stop_generation += 1;
        }
        if snapshot.unresolved
            || snapshot.phase == Phase::RecoveryRequired
            || snapshot.failure.is_some()
        {
            let message = snapshot
                .failure
                .or(snapshot.reason)
                .unwrap_or_else(|| "Guardian ownership or native command is unresolved.".into());
            self.fence(&message, None);
            return;
        }
        // A fence is never cleared by a later matching state: only the exact
        // active operation progresses to its terminal proof.
        if self.requires_recovery() || !self.backend.has_operation() {
            return;
        }
        if snapshot.released() {
            self.status = if snapshot.phase == Phase::Refused {
                Status {
                    message: Some(snapshot.reason.unwrap_or_else(|| {
                        "Guardian refused before hardware command submission; native ownership is released.".into()
                    })),
                    ..Status::inactive()
                }
            } else {
                Status {
                    state: state::AUTOMATIC,
                    message: Some(snapshot.reason.unwrap_or_else(|| {
                        "Firmware Auto, durable cleanup and native release confirmed.".into()
                    })),
                    ..Status::inactive()
                }
            };
            return;
        }
        let stopped = snapshot.phase == Phase::Stopped
            && snapshot.stop_confirmed
            && snapshot.confirmed_state == ObservedState::Stopped
            && !snapshot.command_pending;
        let returning = matches!(
            snapshot.phase,
            Phase::ReturningToAutomatic | Phase::Completed
        ) || snapshot.auto_confirmed;
        self.status.requested_mode = if returning {
            mode::AUTOMATIC
        } else {
            mode::STOP
        };
        self.status.state = if stopped {
            state::STOPPED
        } else if returning {
            state::RETURNING_TO_AUTOMATIC
        } else {
            state::STARTING
        };
        self.status.can_stop = false;
        self.status.can_return_to_automatic = true;
        self.status.message = Some(snapshot.reason.unwrap_or_else(|| {
            if stopped {
                "Guardian Stop independently confirmed."
            } else if returning {
                "Guardian is returning to Auto; native ownership is retained until cleanup completes."
            } else {
                "Guardian is preparing Stop under its independent safety admission."
            }
            .into()
        }));
    }

    /// Managed `GetStatus(hasTrialEvidence)` decides what of this is
    /// published (`Snapshot::with_fan_stop_guardian`).
    fn published(&self) -> Published {
        let availability = self.backend.availability();
        let recovery = self.requires_recovery();
        Published {
            requested_mode: self.status.requested_mode,
            state: if recovery {
                state::RECOVERY_REQUIRED
            } else {
                self.status.state
            },
            can_stop: !recovery && self.status.can_stop,
            can_return_to_automatic: !recovery && self.status.can_return_to_automatic,
            normal_fan_control: self.status.normal_fan_control.clone(),
            message: if recovery {
                Some(self.recovery_message())
            } else {
                self.status.message.clone()
            },
            unavailable_reason: availability.reason.wire(),
            unavailable_message: availability.message,
        }
    }
}

/// What the Service's lifecycle paths and status read of the controller
/// without changing it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct View {
    pub(super) requires_recovery: bool,
    pub(super) owns_stop: bool,
    pub(super) holds_automatic: bool,
    pub(super) blocks_ordinary_hardware: bool,
    pub(super) has_operation: bool,
    pub(super) backend_available: bool,
    pub(super) confirmed_stop_generation: u64,
    pub(super) published: Published,
}

impl View {
    /// Managed `BlocksOrdinaryThermalWrites`.
    pub(super) fn blocks_ordinary_thermal_writes(&self) -> bool {
        self.owns_stop || self.blocks_ordinary_hardware
    }
}

/// Restores an undispatched Stop when its wait for the hardware lease is
/// dropped: the operation it allocated never existed.
struct Undispatched<'a> {
    guardian: &'a Guardian,
    dispatch: Option<Dispatch>,
}

impl Drop for Undispatched<'_> {
    fn drop(&mut self) {
        if let Some(dispatch) = self.dispatch.take() {
            let mut controller = self.guardian.controller.borrow_mut();
            controller.backend.abort_stop(dispatch);
            controller.status = Status::inactive();
        }
    }
}

/// Latches the owner's Auto when a dispatched Stop request is dropped before
/// it replied (managed's `catch (OperationCanceledException)`, 548-562).
struct Dispatched<'a> {
    guardian: &'a Guardian,
    armed: bool,
}

impl Drop for Dispatched<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.guardian.abandon();
        }
    }
}

/// The guardian controller and its hardware delegation.
pub(super) struct Guardian {
    controller: RefCell<Controller>,
    delegate: Rc<dyn Delegate>,
}

impl Guardian {
    /// Managed's constructor: recovery is required from the start unless
    /// the reservation store was Clear.
    pub(super) fn new(backend: Backend, delegate: Rc<dyn Delegate>, hold: Startup) -> Self {
        let status = if backend.startup() == StartupDisposition::Clear {
            Status::inactive()
        } else {
            Status {
                state: state::RECOVERY_REQUIRED,
                message: Some(RECOVERY.into()),
                ..Status::inactive()
            }
        };
        let guardian = Self {
            controller: RefCell::new(Controller {
                backend,
                status,
                confirmed_stop_generation: 0,
                counted: OperationId::EMPTY,
                hold,
            }),
            delegate,
        };
        guardian.publish();
        guardian
    }

    /// Publishes the controller's status to the shared handle; true when it
    /// changed.
    pub(super) fn publish(&self) -> bool {
        let controller = self.controller.borrow();
        controller.hold.publish(controller.published())
    }

    pub(super) fn view(&self) -> View {
        let controller = self.controller.borrow();
        View {
            requires_recovery: controller.requires_recovery(),
            owns_stop: controller.owns_stop(),
            holds_automatic: controller.holds_automatic(),
            blocks_ordinary_hardware: controller.blocks_ordinary_hardware(),
            has_operation: controller.backend.has_operation(),
            backend_available: controller.backend.availability().available(),
            confirmed_stop_generation: controller.confirmed_stop_generation,
            published: controller.published(),
        }
    }

    /// Managed `ObserveGuardian`, then the view of what it left.
    pub(super) fn observe(&self) -> View {
        self.controller.borrow_mut().observe();
        self.view()
    }

    /// The accepted owner status (managed `Guardian.Snapshot`).
    pub(super) fn snapshot(&self) -> Snapshot {
        self.controller.borrow_mut().backend.snapshot()
    }

    /// Managed `Guardian.ConfigureSettings`, before a fresh Stop.
    pub(super) fn configure_settings(
        &self,
        settings: openblade_windows_host::fan_stop_client::FanStopSettings,
    ) -> bool {
        self.controller
            .borrow_mut()
            .backend
            .configure_settings(settings)
    }

    /// Managed `RetireAutomaticObservation`.
    pub(super) fn retire_automatic_observation(&self) {
        let mut controller = self.controller.borrow_mut();
        if controller.holds_automatic() {
            controller.status = Status::inactive();
        }
    }

    /// Managed `GuardianFanStopBackend.DisposeAsync`'s latch, and the client
    /// for its bounded wait.
    pub(super) fn close(
        &self,
    ) -> std::sync::Arc<dyn openblade_windows_host::fan_stop_client::GuardianClient> {
        let mut controller = self.controller.borrow_mut();
        controller.backend.close();
        controller.backend.client()
    }

    /// The client's change count (managed `SnapshotChanged`): it wakes the
    /// maintenance pass and carries no authority.
    pub(super) fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.controller.borrow().backend.client().changes()
    }

    /// Managed `SetGuardianModeAsync`.
    pub(super) async fn set_mode(&self, stop: bool, context: &dyn Context) -> Reply {
        let view = self.observe();
        if view.requires_recovery {
            return Reply::blocked(self.controller.borrow().recovery_message());
        }
        if !view.published.retained() && !(context.has_evidence() && view.backend_available) {
            // Managed `GetStatus` is Unavailable: no evidence, or the backend
            // reports why, with its own message or the controller's.
            let message = if context.has_evidence() {
                view.published
                    .unavailable_message
                    .unwrap_or_else(|| UNAVAILABLE.into())
            } else {
                crate::service_status::fan_stop::NO_EVIDENCE.into()
            };
            return Reply::blocked(message);
        }
        if !context.command_admitted() || !context.request_admitted() {
            return Reply::blocked("The active service control context changed.");
        }
        if !stop {
            return if view.blocks_ordinary_hardware {
                self.return_to_automatic(AUTOMATIC_CLEANUP_BUDGET).await
            } else {
                Reply::new(
                    Verdict::Stored,
                    "No guardian ownership needs Auto handback.",
                )
            };
        }
        if view.blocks_ordinary_hardware {
            return if view.owns_stop {
                Reply::applied(self.controller.borrow().message_or(""))
            } else {
                Reply::blocked(
                    "The previous guardian operation still owns hardware; a new Stop is refused.",
                )
            };
        }
        if !context.stop_entry_admitted() {
            return Reply::blocked(
                "Fan-stop entry is closed by the service lifecycle or configuration.",
            );
        }
        let Ok(admission) = context.admission().await else {
            return Reply::blocked("Guardian safety admission could not be observed.");
        };
        let normal = context.normal_fan_control();
        if !admission.transaction_resolved {
            return self.controller.borrow_mut().fence(
                "Guardian startup or transaction ownership is unresolved.",
                None,
            );
        }
        if !admission.can_stop()
            || !context.command_admitted()
            || !context.request_admitted()
            || !context.stop_entry_admitted()
        {
            return Reply::blocked(
                "Fresh device, controller, power, session and thermal admission is required.",
            );
        }
        self.controller.borrow_mut().status = Status {
            requested_mode: mode::STOP,
            state: state::STARTING,
            normal_fan_control: normal.clone(),
            message: Some("Guardian Stop dispatch is pending.".into()),
            ..Status::inactive()
        };
        let submission = match self.submit_stop(context).await {
            Ok(submission) => submission,
            Err(AcquireError::Ambiguous(error)) => {
                return self.controller.borrow_mut().fence(
                    &format!(
                        "Guardian hardware delegation could not drain an operation in flight ({error}); commands remain fenced."
                    ),
                    normal,
                );
            }
            Err(AcquireError::Refused) => {
                let mut controller = self.controller.borrow_mut();
                if controller.backend.blocks_ordinary_hardware() {
                    return controller.fence(
                        "Guardian dispatch failed after ownership may have transferred.",
                        normal,
                    );
                }
                controller.status = Status::inactive();
                return Reply::blocked(
                    "Exclusive guardian hardware admission failed before dispatch.",
                );
            }
        };
        match submission {
            Submission::Submitted => {}
            Submission::NotSubmitted => {
                self.controller.borrow_mut().status = Status::inactive();
                return Reply::blocked("Guardian refused before acquiring hardware.");
            }
            Submission::Uncertain => {
                return self.controller.borrow_mut().fence(
                    "Guardian dispatch is unresolved; commands remain fenced.",
                    normal,
                );
            }
        }
        // From here a dropped request still owes the owner its Auto.
        let mut dispatched = Dispatched {
            guardian: self,
            armed: true,
        };
        let reply = self.confirm_stop(context, normal).await;
        dispatched.armed = false;
        reply
    }

    /// The Stop's lease and dispatch: the delegation is taken first, and a
    /// dropped or failed wait for it restores the previous operation.
    async fn submit_stop(&self, context: &dyn Context) -> Result<Submission, AcquireError> {
        let dispatch = match self.controller.borrow_mut().backend.begin_stop() {
            Ok(dispatch) => dispatch,
            Err(submission) => return Ok(submission),
        };
        let mut pending = Undispatched {
            guardian: self,
            dispatch: Some(dispatch),
        };
        let lease = match self.delegate.acquire().await {
            Ok(lease) => lease,
            Err(error) => {
                if let Some(dispatch) = pending.dispatch.take() {
                    self.controller.borrow_mut().backend.abort_stop(dispatch);
                }
                return Err(error);
            }
        };
        let dispatch = pending.dispatch.take().expect("an undispatched Stop");
        context.leased();
        let (submission, held_auto) = {
            let mut controller = self.controller.borrow_mut();
            let submission = controller.backend.dispatch(dispatch, lease);
            (submission, controller.backend.take_held_auto_reply())
        };
        // An Auto held during the lease wait was forwarded with the start.
        // Its reply is judged as a direct request's is (629-637): anything
        // but a submitted one fences, unless the owner already released.
        if held_auto.is_some_and(|reply| reply != Submission::Submitted) {
            self.unresolved_auto();
        }
        Ok(submission)
    }

    /// Managed's mandatory confirmation after a submitted Stop (587-617):
    /// the owner's startup and confirmation outlive the request, within
    /// [`CONFIRMATION_BUDGET`].
    async fn confirm_stop(&self, context: &dyn Context, normal: Option<Value>) -> Reply {
        let expiry = Instant::now() + CONFIRMATION_BUDGET;
        loop {
            let view = self.observe();
            if view.requires_recovery {
                return Reply::blocked(self.controller.borrow().recovery_message());
            }
            let snapshot = self.snapshot();
            if snapshot.released() && snapshot.known_not_submitted {
                return Reply::blocked(self.controller.borrow().message_or(""));
            }
            if view.owns_stop
                || view.holds_automatic
                || view.published.state == state::RETURNING_TO_AUTOMATIC
            {
                break;
            }
            if !context.continuation_admitted() {
                break;
            }
            if Instant::now() >= expiry {
                return self.controller.borrow_mut().fence(
                    "Guardian Stop confirmation expired; retained ownership requires attention.",
                    normal,
                );
            }
            sleep(POLL).await;
        }
        if !context.continuation_admitted() {
            let cleanup = self.return_to_automatic(AUTOMATIC_CLEANUP_BUDGET).await;
            if !cleanup.is_applied() {
                return cleanup;
            }
        }
        // A confirmed Auto resolves ownership; it does not establish that
        // the requested Stop ever completed before the owner handed back.
        let confirmed = self.snapshot().stop_confirmed;
        let message = self.controller.borrow().message_or("");
        if confirmed {
            Reply::applied(message)
        } else {
            Reply::blocked(format!("Stop was not independently confirmed. {message}"))
        }
    }

    /// Managed `ReturnGuardianToAutomaticAsync`: signals the admitted owner
    /// once and waits for its terminal proof, at most `budget`. The owner
    /// rechecks every native command itself; the Service replays nothing.
    pub(super) async fn return_to_automatic(&self, budget: Duration) -> Reply {
        let view = self.observe();
        if view.requires_recovery {
            return Reply::blocked(self.controller.borrow().recovery_message());
        }
        if !view.blocks_ordinary_hardware {
            return Reply::applied(self.controller.borrow().message_or(RELEASED));
        }
        let result = self.controller.borrow_mut().backend.submit_auto();
        if result != Submission::Submitted {
            return match self.unresolved_auto() {
                Some(fenced) => fenced,
                None => Reply::applied(self.controller.borrow().message_or("")),
            };
        }
        {
            let mut controller = self.controller.borrow_mut();
            controller.status.requested_mode = mode::AUTOMATIC;
            controller.status.state = state::RETURNING_TO_AUTOMATIC;
            controller.status.can_return_to_automatic = true;
        }
        let expiry = Instant::now() + budget;
        loop {
            let view = self.observe();
            if view.requires_recovery {
                return Reply::blocked(self.controller.borrow().recovery_message());
            }
            let snapshot = self.snapshot();
            if snapshot.released() && snapshot.known_not_submitted || view.holds_automatic {
                return Reply::applied(self.controller.borrow().message_or(""));
            }
            if Instant::now() >= expiry {
                // The wait ends, never the owner or its independent Auto;
                // the hardware fence stays until its terminal proof.
                return Reply::blocked(CLEANUP_EXPIRED);
            }
            sleep(POLL).await;
        }
    }

    /// Managed `ReconcileAsync`'s guardian branch: `None` without an
    /// operation, otherwise the owned handback when it is forced or the
    /// admission no longer allows Stop.
    pub(super) async fn reconcile(
        &self,
        force_automatic: bool,
        context: &dyn Context,
        budget: Duration,
    ) -> Option<Reply> {
        let view = self.observe();
        if view.requires_recovery {
            return Some(Reply::blocked(self.controller.borrow().recovery_message()));
        }
        if !view.has_operation {
            return None;
        }
        if !view.blocks_ordinary_hardware {
            return Some(Reply::applied(
                self.controller.borrow().message_or(RELEASED),
            ));
        }
        let Ok(admission) = context.admission().await else {
            return Some(
                self.controller
                    .borrow_mut()
                    .fence("Guardian safety admission could not be observed.", None),
            );
        };
        if !admission.transaction_resolved {
            return Some(
                self.controller
                    .borrow_mut()
                    .fence("Guardian transaction is unresolved.", None),
            );
        }
        if force_automatic || !admission.can_stop() {
            return Some(self.return_to_automatic(budget).await);
        }
        Some(Reply::applied(
            self.controller
                .borrow()
                .message_or("Guardian ownership remains active."),
        ))
    }

    /// Latches the owner's Auto without waiting: what a dropped Stop request
    /// and a boundary with no time to wait leave to the maintenance pass.
    /// An unresolved or fenced operation is left alone, as managed sends no
    /// alternate write to an uncertain dispatch.
    pub(super) fn abandon(&self) {
        let view = self.observe();
        if view.requires_recovery || !view.has_operation || !view.blocks_ordinary_hardware {
            return;
        }
        let mut controller = self.controller.borrow_mut();
        if controller.backend.submit_auto() == Submission::Submitted {
            controller.status.requested_mode = mode::AUTOMATIC;
            controller.status.state = state::RETURNING_TO_AUTOMATIC;
            controller.status.can_return_to_automatic = true;
        } else {
            drop(controller);
            self.unresolved_auto();
        }
    }

    /// An Auto request the client did not take as submitted (managed
    /// 629-637). The owner can complete by itself between the cached status
    /// and the request, and its exact terminal proof resolves that race
    /// without another signal or an inferred Auto value: `None` then.
    /// Anything else fences, and the fence's reply is returned.
    fn unresolved_auto(&self) -> Option<Reply> {
        let view = self.observe();
        if !view.requires_recovery && self.snapshot().released() {
            return None;
        }
        Some(self.controller.borrow_mut().fence(
            "Guardian Auto request is unresolved; no replay is permitted.",
            None,
        ))
    }
}

#[cfg(test)]
#[path = "fan_stop_controller_tests.rs"]
mod tests;
