//! A scripted [`GuardianClient`] for tests of the backend and the runtime
//! above it. It reaches no store, process, pipe or device, and nothing but a
//! test constructs it.
//!
//! Its own transitions are managed `WindowsFanStopGuardianClient`'s: a
//! submitted start publishes `Starting` at revision 1, an uncertain one the
//! unresolved recovery status, [`Client::publish`] counts a revision as
//! managed `Publish` does, and [`GuardianClient::request_auto`] latches for
//! the snapshot's operation only. [`Client::set`] replaces the snapshot as
//! given, for evidence a real client never publishes.

use super::{
    Availability, FanStopSettings, GuardianClient, OperationId, Phase, Snapshot,
    StartupDisposition, Submission, idle,
};
use openblade_domain::fan_stop::{EndReason, guardian::status};
use std::{
    sync::{Mutex, MutexGuard},
    time::Duration,
};
use tokio::sync::watch;

/// One call the client received, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Call {
    Start(OperationId, FanStopSettings),
    RequestAuto(OperationId),
    Close,
    WaitClosed(Duration),
}

type Observer = Box<dyn FnMut(Call) + Send>;

struct State {
    availability: Availability,
    startup: StartupDisposition,
    snapshot: Snapshot,
    start: Submission,
    auto: Submission,
    complete_on_auto: bool,
    wait_closed: bool,
    auto_latched: bool,
    closed: bool,
    calls: Vec<Call>,
    observer: Option<Observer>,
}

/// The scripted client. Every reply defaults to the healthy one: available,
/// a Clear startup, `Submitted` for both requests and a closed wait.
pub struct Client {
    state: Mutex<State>,
    changes: watch::Sender<u64>,
}

impl Default for Client {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                availability: Availability::AVAILABLE,
                startup: StartupDisposition::Clear,
                snapshot: idle(),
                start: Submission::Submitted,
                auto: Submission::Submitted,
                complete_on_auto: false,
                wait_closed: true,
                auto_latched: false,
                closed: false,
                calls: Vec::new(),
                observer: None,
            }),
            changes: watch::Sender::new(0),
        }
    }
}

impl Client {
    pub fn new(startup: StartupDisposition) -> Self {
        let client = Self::default();
        client.state().startup = startup;
        client
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("fake guardian client state")
    }

    fn record(&self, state: &mut State, call: Call) {
        state.calls.push(call);
        if let Some(observer) = state.observer.as_mut() {
            observer(call);
        }
    }

    fn notify(&self) {
        self.changes.send_modify(|count| *count += 1);
    }

    /// The reply to [`GuardianClient::availability`].
    pub fn set_availability(&self, availability: Availability) {
        self.state().availability = availability;
    }

    /// The reply to the next [`GuardianClient::start`].
    pub fn script_start(&self, submission: Submission) {
        self.state().start = submission;
    }

    /// The reply to [`GuardianClient::request_auto`] for the owned,
    /// resolved operation.
    pub fn script_auto(&self, submission: Submission) {
        self.state().auto = submission;
    }

    /// Whether a latched Auto completes the operation at once, as an owner
    /// that hands back within the request does.
    pub fn complete_on_auto(&self, complete: bool) {
        self.state().complete_on_auto = complete;
    }

    /// The reply to [`GuardianClient::wait_closed`].
    pub fn script_wait_closed(&self, closed: bool) {
        self.state().wait_closed = closed;
    }

    /// Called with every call as it arrives, so a test can order it against
    /// its other fakes.
    pub fn observe(&self, observer: impl FnMut(Call) + Send + 'static) {
        self.state().observer = Some(Box::new(observer));
    }

    /// Every call so far, in order.
    pub fn calls(&self) -> Vec<Call> {
        self.state().calls.clone()
    }

    /// How many calls so far satisfy `matches`.
    pub fn count(&self, matches: impl Fn(&Call) -> bool) -> usize {
        self.state()
            .calls
            .iter()
            .filter(|call| matches(call))
            .count()
    }

    /// Whether Auto is latched for the current operation.
    pub fn auto_latched(&self) -> bool {
        self.state().auto_latched
    }

    /// Managed `Publish`: `next` replaces the snapshot at the following
    /// revision, then the change count advances.
    pub fn publish(&self, next: Snapshot) {
        {
            let mut state = self.state();
            let revision = state.snapshot.revision + 1;
            state.snapshot = Snapshot { revision, ..next };
        }
        self.notify();
    }

    /// Replaces the snapshot exactly as given, then advances the change
    /// count: for a revision, an operation or a flag a client never
    /// publishes.
    pub fn set(&self, snapshot: Snapshot) {
        self.state().snapshot = snapshot;
        self.notify();
    }

    /// Advances the change count without a new status.
    pub fn notify_only(&self) {
        self.notify();
    }

    /// Publishes Stop held with stopped fans confirmed, on `power`.
    pub fn stopped(&self, power: i32) {
        let operation = self.state().snapshot.operation;
        self.publish(status::stopped(operation, 0, power));
    }

    /// Publishes the released Auto handback: completed, journaled, and the
    /// owner's exit observed.
    pub fn complete(&self, end_reason: EndReason) {
        let completed = Self::completed(&self.state().snapshot, end_reason);
        self.publish(completed);
    }

    /// Publishes the released refusal: nothing was submitted, and the
    /// owner's exit was observed.
    pub fn refuse(&self, end_reason: EndReason, detail: &str) {
        let operation = self.state().snapshot.operation;
        self.publish(Snapshot {
            owner_exited: true,
            ..status::refused(operation, 0, end_reason, detail.into())
        });
    }

    /// Publishes the unresolved recovery status with `failure`.
    pub fn fail(&self, failure: &str) {
        let prior = self.state().snapshot.clone();
        self.publish(Snapshot {
            phase: Phase::RecoveryRequired,
            unresolved: true,
            failure: Some(failure.into()),
            command_pending: false,
            ..prior
        });
    }

    fn completed(prior: &Snapshot, end_reason: EndReason) -> Snapshot {
        Snapshot {
            owner_exited: true,
            ..status::completed(
                prior.operation,
                prior.revision,
                prior.stop_confirmed,
                end_reason,
                None,
            )
        }
    }
}

impl GuardianClient for Client {
    fn availability(&self) -> Availability {
        self.state().availability.clone()
    }

    fn startup_disposition(&self) -> StartupDisposition {
        self.state().startup
    }

    fn snapshot(&self) -> Snapshot {
        self.state().snapshot.clone()
    }

    fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn start(&self, operation: OperationId, settings: FanStopSettings) -> Submission {
        let mut state = self.state();
        self.record(&mut state, Call::Start(operation, settings));
        let refused = state.closed
            || operation == OperationId::EMPTY
            || !settings.is_well_formed()
            || state.startup != StartupDisposition::Clear
            || state.snapshot.operation != OperationId::EMPTY && !state.snapshot.released();
        let submission = if refused {
            Submission::NotSubmitted
        } else {
            state.start
        };
        match submission {
            Submission::NotSubmitted => {}
            Submission::Submitted => {
                state.auto_latched = false;
                state.snapshot = status::starting(operation, 1);
            }
            Submission::Uncertain => {
                state.snapshot = Snapshot {
                    unresolved: true,
                    failure: Some("Guardian startup became uncertain.".into()),
                    ..Snapshot::new(operation, 1, Phase::RecoveryRequired)
                };
            }
        }
        submission
    }

    fn request_auto(&self, operation: OperationId) -> Submission {
        let completed = {
            let mut state = self.state();
            self.record(&mut state, Call::RequestAuto(operation));
            if operation == OperationId::EMPTY || operation != state.snapshot.operation {
                return Submission::NotSubmitted;
            }
            state.auto_latched = true;
            if state.snapshot.unresolved {
                return Submission::Uncertain;
            }
            if state.auto != Submission::Submitted || !state.complete_on_auto {
                return state.auto;
            }
            let revision = state.snapshot.revision + 1;
            state.snapshot = Snapshot {
                revision,
                ..Self::completed(&state.snapshot, EndReason::CallerRequest)
            };
            Submission::Submitted
        };
        self.notify();
        completed
    }

    fn close(&self) {
        let mut state = self.state();
        self.record(&mut state, Call::Close);
        state.closed = true;
        if state.snapshot.operation != OperationId::EMPTY {
            state.auto_latched = true;
        }
    }

    fn wait_closed(&self, budget: Duration) -> bool {
        let mut state = self.state();
        self.record(&mut state, Call::WaitClosed(budget));
        state.wait_closed
    }
}

/// A stopped status as an owner publishes it, for [`Client::set`].
pub fn stopped(operation: OperationId, revision: i64, power: i32) -> Snapshot {
    status::stopped(operation, revision, power)
}

/// A released completion at `revision`, for [`Client::set`].
pub fn completed(operation: OperationId, revision: i64, stop_confirmed: bool) -> Snapshot {
    Snapshot {
        owner_exited: true,
        ..status::completed(
            operation,
            revision,
            stop_confirmed,
            EndReason::CallerRequest,
            None,
        )
    }
}
