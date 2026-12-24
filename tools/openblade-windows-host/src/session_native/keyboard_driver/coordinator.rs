//! The Agent's owner of the one Razer-driver helper (managed
//! `SnapTapProcessCoordinator` as Program wires it for the RazerDriver
//! backend, with `RazerKeyboardDriverPreferenceSource`).
//!
//! - **One union helper.** SnapTap and the function row share one helper
//!   whose feature set is the union of what the preferences route to the
//!   driver (`preference::select`). Any change of the union is an Off
//!   generation followed by the new selection, as managed `SetFeatures`
//!   raises false then true: it stops the helper, and the next one starts
//!   with the new union.
//! - **Off generations** are the only restart authority. A helper that exits
//!   unasked or unsuccessfully latches until the next Off generation, which
//!   authorizes the next launch as an explicit retry (`explicit-retry`).
//! - **Admission-only latch.** Exits 3, 5, 6 and 7 whose terminal status
//!   claims no submission latch without raising the recovery barrier; the
//!   driver backend never changes, so only an Off generation clears them.
//! - **Terminal status.** The helper's last status is read back and used
//!   only when it is a terminal failure of that helper: its process id, and
//!   updated no earlier than its launch. Every decision keys on that status,
//!   never on the exit code alone: a claimed submission raises the barrier
//!   even after a successful stop.
//! - **Stop.** A requested stop waits ten seconds; a helper still running
//!   then is reported as `StopTimedOut`, is not replaced, and is observed when
//!   it exits.
//! - **Transfer flags.** The helper's keys and its recovery barrier are
//!   published as this owner's `InputOwner` flags, which the function row's
//!   journal guard and the Windows-hook SnapTap coordinator read. A launch
//!   waits, publishing `WaitingForRelease`, while the other owner of a key
//!   it would take cannot transfer it (managed `canStartChild`,
//!   `transfer_gate`). The launch claims its keys before it asks, and
//!   withdraws the claim when refused, so an owner that registers before it
//!   reads these flags (the function row's `RowHooks`) never takes a key
//!   this launch was admitted for.
//! - **Ownership changes.** A started helper (`false`) and an observed exit,
//!   with whether its cleanup was confirmed, are announced as managed
//!   `OwnershipChanged` once the flags are published.
//! - **Status.** Every status carries the RazerDriver backend and the
//!   features it describes, and is written only when it or its features
//!   differ from the last write but for its time; a failed write latches.
use std::{sync::Arc, time::Duration};

use super::preference::Selection;
use crate::session_native::{
    driver_journal::Features,
    input_owner::{InputOwner, RowHooks},
    snap_tap::status::{Driver, Failure, State, Status},
    time::Ticks,
};

/// Program's `stopTimeout` for the driver owner.
pub(crate) const STOP_TIMEOUT: Duration = Duration::from_secs(10);
/// The stop wait's slice: the Agent's own stop ends the wait at the next
/// one, and the helper's stop is left to `shutdown`.
const STOP_SLICE: Duration = Duration::from_millis(100);

/// Managed helper exit codes the coordinator distinguishes.
const ADMISSION: i32 = 3;
const RECOVERY: i32 = 4;
const DRIVER_MISSING: i32 = 5;
const UNSUPPORTED_MODEL: i32 = 6;
const MANUAL_DRIVER_SETUP: i32 = 7;

/// Launches one helper.
pub(crate) trait Helpers {
    type Running: Running;
    /// `features` is the union prepared for this launch, `retry` marks the
    /// first launch after an Off generation cleared a latch.
    fn start(&mut self, features: Features, retry: bool) -> std::io::Result<Self::Running>;
}

/// One running helper process.
pub(crate) trait Running {
    fn id(&self) -> u32;
    fn request_stop(&mut self);
    /// The exit code, if the helper ends within `timeout`.
    fn wait(&mut self, timeout: Duration) -> Option<i32>;
}

/// The injected world: the clock, the status file and the other owners.
pub(crate) trait Surroundings {
    fn now(&self) -> Ticks;
    /// Writes a status for `features`; false when the write failed.
    fn publish(&mut self, status: &Status, features: Features) -> bool;
    /// The helper's status file as it is now.
    fn read_status(&mut self) -> Option<Status>;
    /// Managed `canStartChild`: the other owner of every key in `features`
    /// can transfer it.
    fn can_start(&mut self, features: Features) -> bool;
    /// Managed `OwnershipChanged`: a helper started (`false`) or ended,
    /// with its cleanup confirmed or not.
    fn ownership_changed(&mut self, cleanup_confirmed: bool);
    /// The Agent is stopping, so `shutdown` follows this pass.
    fn retiring(&self) -> bool;
}

/// Whether this image's worker builds a function-row context
/// (`WorkerMachine::function_row`): only with the function row, whose Agent
/// role relays its Service requests. A driver-only image has neither, so its
/// function-row launch waits as `WaitingForRelease`: no helper starts whose
/// row could only fail.
pub(crate) const ROW_CONTEXT: bool = cfg!(feature = "agent-function-row-v1");

/// Program's `canStartChild` for the driver: the Windows-hook SnapTap
/// releases A/D (`hook`), and the function row's Windows hook has no run
/// that may own the row (`rows`).
pub(crate) fn transfer_gate(features: Features, hook: &InputOwner, rows: &RowHooks) -> bool {
    (!features.intersects(Features::FUNCTION_ROW) || ROW_CONTEXT && rows.none_outstanding())
        && (!features.intersects(Features::SNAP_TAP) || hook.can_transfer_ownership())
}

/// Managed `MatchingTerminalStatus`: the helper's own terminal failure.
pub(crate) fn matching_terminal_status(
    status: Option<Status>,
    process_id: u32,
    started_at: Ticks,
) -> Option<Status> {
    status.filter(|status| {
        status.process_id == process_id
            && status.updated_at >= started_at
            && status.state.terminal()
            && status.failure.is_some()
    })
}

fn may_have_submitted(terminal: Option<&Status>) -> bool {
    terminal
        .and_then(|status| status.failure.as_ref())
        .is_some_and(|failure| failure.may_have_submitted)
}

/// Managed `IsNoWriteAdmission`.
fn no_write_admission(code: i32, terminal: Option<&Status>) -> bool {
    matches!(
        code,
        ADMISSION | DRIVER_MISSING | UNSUPPORTED_MODEL | MANUAL_DRIVER_SETUP
    ) && !may_have_submitted(terminal)
}

/// The state a terminal exit without a matching status is published as.
fn exit_state(code: i32) -> State {
    match code {
        RECOVERY => State::RecoveryRequired,
        UNSUPPORTED_MODEL => State::UnsupportedModel,
        MANUAL_DRIVER_SETUP => State::ManualDriverSetupRequired,
        DRIVER_MISSING => State::DriverMissing,
        ADMISSION => State::Unavailable,
        _ => State::Failed,
    }
}

enum StopWait {
    Exited(i32),
    TimedOut,
    Retiring,
}

struct Child<R> {
    running: R,
    started_at: Ticks,
}

pub(crate) struct Coordinator<H: Helpers, S> {
    helpers: H,
    surroundings: S,
    process_id: u32,
    stop_timeout: Duration,
    retire_timeout: Duration,
    /// The selection last observed and the union it requests.
    selection: Selection,
    requested: Features,
    off_generation: u64,
    observed_off: u64,
    /// The union of the current launch, and the features statuses describe
    /// (Program's `driverLaunchFeatures` and `driverPublicationFeatures`).
    launch: Features,
    publication: Features,
    child: Option<Child<H::Running>>,
    stopping: bool,
    latched: bool,
    admission_only: bool,
    retry_authorized: bool,
    child_retry: bool,
    owner: Arc<InputOwner>,
    last: Option<(Status, Features)>,
}

impl<H: Helpers, S: Surroundings> Coordinator<H, S> {
    pub(crate) fn new(
        helpers: H,
        surroundings: S,
        process_id: u32,
        stop_timeout: Duration,
        selection: Selection,
    ) -> Self {
        let requested = selection.features();
        Self {
            helpers,
            surroundings,
            process_id,
            stop_timeout,
            retire_timeout: stop_timeout,
            selection,
            requested,
            off_generation: 0,
            observed_off: 0,
            launch: requested,
            publication: requested,
            child: None,
            stopping: false,
            latched: false,
            admission_only: false,
            retry_authorized: false,
            child_retry: false,
            owner: Arc::default(),
            last: None,
        }
    }

    /// Publishes this coordinator's flags through `owner`, which the
    /// function row and the Windows-hook SnapTap already hold.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn owned_by(mut self, owner: Arc<InputOwner>) -> Self {
        self.owner = owner;
        self
    }

    /// `shutdown` waits `timeout` for the helper instead of the stop
    /// timeout.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn retiring_within(mut self, timeout: Duration) -> Self {
        self.retire_timeout = timeout;
        self
    }

    /// The flags the function row and the Windows-hook SnapTap read; the
    /// role hands them out through `owned_by`.
    #[cfg(test)]
    pub(crate) fn owner(&self) -> Arc<InputOwner> {
        Arc::clone(&self.owner)
    }

    /// Managed `SetFeatures` with the selection the idle Off is published
    /// for: a changed union is an Off generation.
    pub(crate) fn observe(&mut self, selection: Selection) {
        self.selection = selection;
        let features = selection.features();
        if features != self.requested {
            self.off_generation += 1;
            self.requested = features;
        }
    }

    /// One pass of managed `RunAsync`'s loop. True while a launch waits for
    /// another owner to transfer its keys, so the caller polls.
    pub(crate) fn step(&mut self) -> bool {
        let off_observed = self.off_generation != self.observed_off;
        self.observed_off = self.off_generation;
        if off_observed {
            // Clearing a latch this way is the user's explicit retry.
            self.retry_authorized |= self.latched;
            self.latched = false;
            self.admission_only = false;
        }
        let requested = self.requested != Features(0);
        if let Some(child) = self.child.as_mut()
            && (off_observed || !requested)
            && !self.stopping
        {
            self.stopping = true;
            child.running.request_stop();
            match self.await_requested_stop() {
                StopWait::Exited(code) => self.observe_exit(code),
                // `shutdown` waits for it and publishes how it ended.
                StopWait::Retiring => {}
                StopWait::TimedOut => {
                    let published = self.publish(
                        State::Failed,
                        0,
                        Some(Failure::coordinator(
                            "StopChild",
                            "WaitForExit",
                            "StopTimedOut",
                        )),
                    );
                    self.latched |= !published;
                }
            }
        }
        if let Some(child) = self.child.as_mut()
            && let Some(code) = child.running.wait(Duration::ZERO)
        {
            self.observe_exit(code);
        }

        let requested = self.requested != Features(0);
        let mut blocked = false;
        if self.child.is_none() && requested && !self.latched {
            blocked = self.launch();
        } else if self.child.is_none() && !requested && !self.latched {
            // Off belongs to the selected backend even when SnapTap is
            // disabled; a retired role publishes nothing.
            self.publication = self.selection.idle_features();
            if self.publication != Features(0) {
                self.latched = !self.publish(State::Off, 0, None);
            }
        }
        blocked
    }

    fn observe_exit(&mut self, code: i32) {
        let Some(child) = self.child.take() else {
            return;
        };
        let successful = code == 0;
        let terminal = matching_terminal_status(
            self.surroundings.read_status(),
            child.running.id(),
            child.started_at,
        );
        let submitted = may_have_submitted(terminal.as_ref());
        self.admission_only = no_write_admission(code, terminal.as_ref());
        if !self.admission_only && (!successful || !self.stopping || submitted) {
            // An Off generation resets this owner's restart latch, never
            // its recovery barrier.
            self.owner.latch_recovery();
        }
        if !successful || !self.stopping {
            self.latched = true;
            let published = match terminal {
                Some(terminal) => {
                    let now = self.surroundings.now();
                    self.publish_status(Status {
                        updated_at: now,
                        ..terminal
                    })
                }
                None => self.publish(
                    exit_state(code),
                    0,
                    Some(
                        Failure::coordinator(
                            "ObserveChild",
                            "ProcessExit",
                            "TerminalStatusUnavailable",
                        )
                        .with_exit_code(code),
                    ),
                ),
            };
            self.latched |= !published;
        } else {
            self.latched |= !self.publish(State::Off, 0, None);
        }
        let cleanup_confirmed = successful && self.stopping && !submitted;
        if cleanup_confirmed && self.child_retry {
            // A retried owner started only after its checks released the
            // earlier journal, and has now proved its own cleanup.
            self.owner.clear_recovery();
        }
        self.child_retry = false;
        self.stopping = false;
        // Only after the exit's status, so no other owner takes the keys
        // first.
        self.owner.retired();
        self.surroundings.ownership_changed(cleanup_confirmed);
    }

    /// Managed `prepareChild` and the launch; true when it waits for a gate.
    fn launch(&mut self) -> bool {
        // One snapshot of the union binds the gate, the status, the flags
        // and the arguments; the helper itself refuses a stale one.
        self.launch = self.requested;
        self.publication = self.launch;
        // The claim comes first: the keys are recorded before the gate is
        // asked, and stay claimed until the helper retires.
        self.owner.launching(
            self.launch.intersects(Features::SNAP_TAP),
            self.launch.intersects(Features::FUNCTION_ROW),
        );
        self.owner.started();
        if !self.surroundings.can_start(self.launch) {
            self.owner.retired();
            self.latched |= !self.publish(State::WaitingForRelease, 0, None);
            return true;
        }
        // The helper publishes its own states once it runs.
        if !self.publish(State::Starting, self.process_id, None) {
            self.owner.retired();
            self.latched = true;
            return false;
        }
        let started_at = self.surroundings.now();
        self.admission_only = false;
        self.child_retry = self.retry_authorized;
        self.retry_authorized = false;
        match self.helpers.start(self.launch, self.child_retry) {
            Ok(running) => {
                self.child = Some(Child {
                    running,
                    started_at,
                });
                self.surroundings.ownership_changed(false);
            }
            Err(_) => {
                self.owner.retired();
                self.latched = true;
                self.publish(
                    State::Failed,
                    0,
                    Some(Failure::coordinator(
                        "StartChild",
                        "ProcessStart",
                        "HelperStartFailed",
                    )),
                );
            }
        }
        false
    }

    /// The requested stop's wait, up to the stop timeout, in slices that end
    /// at the Agent's own stop.
    fn await_requested_stop(&mut self) -> StopWait {
        let Some(child) = self.child.as_mut() else {
            return StopWait::TimedOut;
        };
        let mut waited = Duration::ZERO;
        loop {
            let slice = STOP_SLICE.min(self.stop_timeout - waited);
            if let Some(code) = child.running.wait(slice) {
                return StopWait::Exited(code);
            }
            waited += slice;
            if waited >= self.stop_timeout {
                return StopWait::TimedOut;
            }
            if self.surroundings.retiring() {
                return StopWait::Retiring;
            }
        }
    }

    /// Managed `finally`: stop the helper and publish how it ended.
    /// `failure` is a supervision failure already published. False when the
    /// helper did not end within the retire timeout.
    pub(crate) fn shutdown(&mut self, failure: Option<Failure>) -> bool {
        let Some(mut child) = self.child.take() else {
            // A launch that failed between its claim and its child, such as
            // a panic in the gate, the publication or the start, withdraws
            // the claim here.
            self.owner.retired();
            return true;
        };
        child.running.request_stop();
        let exit = child.running.wait(self.retire_timeout);
        let terminal = matching_terminal_status(
            self.surroundings.read_status(),
            child.running.id(),
            child.started_at,
        );
        let Some(code) = exit else {
            // Managed's barrier, practically redundant here: the owner still
            // has this child, which already blocks a transfer, and
            // `shutdown` is the coordinator's last act.
            self.owner.latch_recovery();
            let timed_out = Failure::coordinator("StopChild", "WaitForExit", "StopTimedOut");
            match (failure, terminal) {
                (Some(failure), _) => {
                    self.publish(State::Failed, 0, Some(timed_out.with_cause(failure)));
                }
                (None, Some(terminal)) => {
                    let now = self.surroundings.now();
                    self.publish_status(Status {
                        updated_at: now,
                        ..terminal
                    });
                }
                (None, None) => {
                    self.publish(State::Failed, 0, Some(timed_out));
                }
            }
            // The helper may still hold its keys: they stay owned.
            return false;
        };
        let success = code == 0;
        let no_write = no_write_admission(code, terminal.as_ref());
        let cleanup_confirmed = success && !may_have_submitted(terminal.as_ref());
        if success {
            match failure {
                None => self.publish(State::Off, 0, None),
                Some(failure) => self.publish(State::Failed, 0, Some(failure)),
            };
        } else if let Some(failure) = failure {
            self.publish(
                State::Failed,
                0,
                Some(
                    Failure::coordinator("StopChild", "ProcessExit", "StopFailed")
                        .with_cause(failure)
                        .with_exit_code(code),
                ),
            );
        } else if let Some(terminal) = terminal {
            let now = self.surroundings.now();
            self.publish_status(Status {
                updated_at: now,
                ..terminal
            });
        } else {
            self.publish(
                State::Failed,
                0,
                Some(
                    Failure::coordinator("StopChild", "ProcessExit", "StopFailed")
                        .with_exit_code(code),
                ),
            );
        }
        if !success && !no_write {
            self.owner.latch_recovery();
        }
        self.owner.retired();
        self.surroundings.ownership_changed(cleanup_confirmed);
        true
    }

    /// Managed `SupervisionFailed`, before `shutdown`.
    pub(crate) fn supervision_failed(&mut self) -> Failure {
        let failure = Failure::coordinator("Run", "Supervision", "SupervisionFailed");
        self.publish(State::Failed, 0, Some(failure.clone()));
        failure
    }

    fn publish(&mut self, state: State, process_id: u32, failure: Option<Failure>) -> bool {
        let now = self.surroundings.now();
        self.publish_status(Status {
            state,
            updated_at: now,
            process_id,
            failure,
            driver: Some(Driver::default()),
        })
    }

    fn publish_status(&mut self, status: Status) -> bool {
        let features = self.publication;
        if self
            .last
            .as_ref()
            .is_some_and(|(last, last_features)| *last_features == features && last.same(&status))
        {
            return true;
        }
        if self.surroundings.publish(&status, features) {
            self.last = Some((status, features));
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests;
