//! One supervisor run (managed `SnapTapDriverSupervisor.Run`): exact-model
//! admission, the baseline hook table from its own unsubscribed device
//! file, the previous journals, its own journal, then one worker process at
//! a time until a stop or a terminal outcome.
//!
//! - **Proven exit first.** Hook records are touched only after the exact
//!   worker exited: the supervisor asks it to stop, waits, kills it, and
//!   gives up with `WorkerDidNotExit` (the journal stays latched) when even
//!   that is not confirmed. A worker killed for a stall gets longer to prove
//!   its exit than one a stop ended, and is killed once.
//! - **Session display.** The supervisor registers for this session's display
//!   state before it owns a journal and launches a worker only while the
//!   display is on, waiting outside the watchdog and the rearm budget. A
//!   state Windows has not reported yet is not on. A display that turns off
//!   later never ends a working subscription.
//! - **Owned hooks only.** Reconciliation clears exactly the records the
//!   worker evidenced, under the mutation gate, each read back
//!   (`restore::reconcile_hooks`); evidence shrinks before each clear.
//! - **Latch before cleanup.** Any exit other than 0, 3 or a clean pause
//!   latches the journal before reconciliation, so a supervisor killed
//!   during its own cleanup cannot look like a terminated owner.
//! - **Exit obligations.** An exit the supervisor did not request is a
//!   failure even with code 0 (`UnrequestedExit`); any other exit is the
//!   worker's own failure, or `UnexpectedExit` with its code, which an abort
//!   produces.
//! - **Rule-6 rearm.** After any proven, reconciled exit but a clean pause,
//!   the next worker starts only within the rearm budget, after its backoff
//!   (five seconds at least after uncertain output), with the display on, on
//!   an active console with no key or button down, and once the latch is
//!   cleared again.
//!   Failed launches take the same budget and backoff.
//! - **Recovery.** A same-boot journal is released only by an explicit
//!   retry, or when its own identified supervisor was terminated and that
//!   owner's worker evidence reconciles; both then need no OpenBlade hook
//!   and released input.
use openblade_platform_windows::snap_tap::{
    driver::{
        protocol::{HookRecord, Purpose},
        restore::{self, Guardian, Refusal as Restore, Unrestored},
        transport::{Error, Fault},
    },
    profile::Profile,
};

use super::{
    evidence,
    files::Store,
    journal,
    policy::{
        self, LAUNCH_ATTEMPTS, LAUNCH_RETRY_MS, POLL_MS, RETRY_RELEASE_MS, RearmBudget, Refusal,
        STOP_WAIT_MS, StopOutcome, UNCERTAIN_OUTPUT_QUIET_MS, Wait,
    },
};
use crate::session_native::{
    driver_journal::{self, Features},
    keyboard_driver::{
        admission::{Endpoint, Failure as AdmissionFailure},
        worker::{self, ADMISSION, CLEAN, FAILED, Publish, Unavailable},
    },
    snap_tap::status::{Failure, State, Status},
    time::Ticks,
};

/// Managed exit code 4: the journal is left for explicit recovery.
pub(crate) const RECOVERY: i32 = 4;
/// Managed exit code 6.
const UNSUPPORTED_MODEL: i32 = 6;
/// The joint status file's read bound: a failure chain stays far below it.
const STATUS_LIMIT: u64 = 1 << 20;

/// The admission and device side of a run.
pub(crate) trait Machine {
    type Guardian: Guardian;
    type Gate;
    /// Managed `TryGetEndpointWithFailure` from a fresh capture.
    fn endpoint(&mut self) -> Result<Endpoint, AdmissionFailure>;
    /// An unsubscribed device file of `purpose`, independent of every
    /// worker's: a duplicate of the worker's handle would keep its
    /// subscription after the worker died. Its transport re-checks this
    /// endpoint's admission before every write, as managed binds
    /// `admission.IsCurrent(endpoint)`.
    fn guardian(
        &mut self,
        endpoint: &Endpoint,
        purpose: Purpose,
    ) -> Result<Self::Guardian, Unavailable>;
    /// Registers for this session's display state (managed `new
    /// NativeSubscription()`), which `display_on` reads until the run ends.
    fn watch_display(&mut self) -> Result<(), Unavailable>;
    /// The display is on or dimmed, or off; `None` until Windows reports it.
    fn display_on(&self) -> Option<bool>;
    /// The shared hook-table mutation gate.
    fn enter_gate(&mut self) -> Result<Self::Gate, ()>;
    /// Managed `ReadBootIdentity`: the boot time as round-trip UTC text.
    fn boot_identity(&mut self) -> Option<String>;
    /// Managed `IsLiveSince`: a running process with this id started no
    /// later than `not_after`; an unreadable one cannot be ruled out.
    fn is_live_since(&mut self, process_id: i32, not_after: Ticks) -> bool;
    /// Managed `SnapTapDriverLoop.AllReleased` (`input_release::all_released`):
    /// this session's input desktop, read before and after the key scan, and
    /// no key or button down.
    fn all_released(&mut self) -> bool;
    /// Managed `HasActiveConsoleSession`.
    fn active_console(&mut self) -> bool;
}

/// The worker process side: its signals, job and launches.
pub(crate) trait Workers {
    type Worker: Worker;
    /// Managed `WorkerInfrastructure`: the heartbeat, progress window, start
    /// and stop signals, the kill-on-close job and the progress record.
    fn prepare(&mut self) -> Result<(), Unavailable>;
    /// One launch: on success the worker is in the job, waiting on the start
    /// gate; a child that could not be contained has been ended.
    fn launch(&mut self) -> Result<Self::Worker, Unavailable>;
    /// Closes the start gate, clears the stop, heartbeat and progress
    /// window signals, and resets the progress record.
    fn reset(&mut self);
    fn open_start_gate(&mut self);
    fn request_stop(&mut self);
    /// The worker's progress window is open: it is in a per-mutation admission
    /// or an ownership record, which get the extended heartbeat budget.
    fn progress_window(&mut self) -> bool;
    /// Consumes a heartbeat, waiting up to `wait_ms` for one.
    fn heartbeat(&mut self, wait_ms: u32) -> bool;
}

/// One launched worker process.
pub(crate) trait Worker {
    fn id(&self) -> u32;
    /// The exit code once the process has exited.
    fn exit_code(&mut self) -> Option<i32>;
    /// Waits up to `milliseconds` for the exit.
    fn wait(&mut self, milliseconds: u32) -> Option<i32>;
    fn kill(&mut self);
}

/// The supervisor process itself.
pub(crate) trait Host {
    /// Monotonic milliseconds.
    fn now_ms(&self) -> i64;
    fn now(&self) -> Ticks;
    fn sleep(&mut self, milliseconds: u32);
    /// The stop event or the parent's exit.
    fn should_stop(&self) -> bool;
}

/// A failure managed raises as an exception: the run ends `Failed`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Unexpected {
    native_error: Option<u32>,
}

impl From<Unavailable> for Unexpected {
    fn from(unavailable: Unavailable) -> Self {
        Self {
            native_error: unavailable.native_error,
        }
    }
}

impl From<Error> for Unexpected {
    fn from(error: Error) -> Self {
        Self {
            native_error: match error {
                Error::Io(Fault::Win32(code)) => Some(code),
                _ => None,
            },
        }
    }
}

impl From<Unrestored> for Unexpected {
    fn from(unrestored: Unrestored) -> Self {
        match unrestored {
            Unrestored::Transport(error) => error.into(),
            _ => Self::default(),
        }
    }
}

impl From<std::io::Error> for Unexpected {
    fn from(error: std::io::Error) -> Self {
        Self {
            native_error: error.raw_os_error().map(|code| code as u32),
        }
    }
}

/// How a worker round ended.
enum Next {
    Rearm,
    Exit(i32),
}

/// One worker's round state, which its `finally` reads.
struct Round<W> {
    worker: Option<W>,
    clean: bool,
    rearming: bool,
    /// The worker was killed: never again, and its exit was already waited
    /// for.
    kill_issued: bool,
}

/// A wait on the host until `ready` or a stop.
struct Until<'a, H, F> {
    host: &'a mut H,
    ready: F,
}

impl<H: Host, F: FnMut() -> bool> Wait for Until<'_, H, F> {
    fn should_stop(&mut self) -> bool {
        self.host.should_stop()
    }

    fn ready(&mut self) -> bool {
        (self.ready)()
    }

    fn sleep(&mut self, milliseconds: u32) {
        self.host.sleep(milliseconds);
    }
}

/// .NET's `bool.ToString()`.
fn dotnet(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

/// One supervisor run over its injected parts.
pub(crate) struct Supervisor<'a, M, W, S, H, P> {
    pub(crate) machine: &'a mut M,
    pub(crate) workers: &'a mut W,
    pub(crate) store: &'a mut S,
    pub(crate) host: &'a mut H,
    pub(crate) status: &'a mut P,
    /// This process's id, which names its journal and evidence.
    pub(crate) supervisor: u32,
    /// The joint status file the worker writes.
    pub(crate) status_name: &'a str,
    stage: &'static str,
    /// A reconciliation clear may have been submitted (managed
    /// `reconciliationMayHaveSubmitted`).
    pending: bool,
    /// What the supervisor observed of the current worker.
    observed: Option<Failure>,
}

impl<'a, M, W, S, H, P> Supervisor<'a, M, W, S, H, P>
where
    M: Machine,
    W: Workers,
    S: Store,
    H: Host,
    P: Publish,
{
    pub(crate) fn new(
        machine: &'a mut M,
        workers: &'a mut W,
        store: &'a mut S,
        host: &'a mut H,
        status: &'a mut P,
        supervisor: u32,
        status_name: &'a str,
    ) -> Self {
        Self {
            machine,
            workers,
            store,
            host,
            status,
            supervisor,
            status_name,
            stage: "Admission",
            pending: false,
            observed: None,
        }
    }

    /// Runs to a managed exit code.
    pub(crate) fn run(&mut self, features: Features, retry: bool) -> i32 {
        self.status.configure(features);
        match self.body(features, retry) {
            Ok(code) => code,
            Err(unexpected) => {
                let submitted = self.pending
                    || self
                        .observed
                        .as_ref()
                        .is_some_and(|observed| observed.may_have_submitted);
                let mut failure = policy::failure(
                    "Run",
                    self.stage,
                    "UnexpectedFailure",
                    submitted,
                    self.observed.take(),
                    None,
                );
                failure.native_error_code = unexpected.native_error;
                self.terminal(State::Failed, failure, FAILED)
            }
        }
    }

    fn terminal(&mut self, state: State, failure: Failure, code: i32) -> i32 {
        self.status.publish(state, Some(failure));
        code
    }

    fn body(&mut self, features: Features, retry: bool) -> Result<i32, Unexpected> {
        let endpoint = match self.machine.endpoint() {
            Ok(endpoint) => endpoint,
            Err(failure) => {
                let code = policy::admission_exit_code(failure);
                return Ok(self.terminal(
                    policy::admission_state(code),
                    worker::admission_failure(failure),
                    code,
                ));
            }
        };
        self.status.set_profile(endpoint.profile);
        let features = self.admit_features(features, endpoint.profile);
        if features == Features(0) {
            return Ok(self.terminal(
                State::UnsupportedModel,
                Failure::new(
                    "FunctionRowDriver",
                    "Admission",
                    "Model",
                    "UnsupportedModel",
                    false,
                ),
                UNSUPPORTED_MODEL,
            ));
        }
        self.status.configure(features);
        let purpose = worker::purpose(features).ok_or_else(Unexpected::default)?;
        self.stage = "GuardianOpen";
        let mut guardian = self.machine.guardian(&endpoint, purpose)?;
        self.stage = "BaselineEnumeration";
        let mut baseline = guardian.read_hooks()?;
        self.stage = "OwnershipJournal";
        let journal = journal::name(features);
        let boot = self
            .machine
            .boot_identity()
            .ok_or_else(Unexpected::default)?;
        for previous in [driver_journal::SNAP_TAP, driver_journal::FUNCTION_ROW] {
            if let Some(code) = self.release_previous(
                previous,
                &boot,
                &mut baseline,
                &mut guardian,
                &endpoint,
                purpose,
                retry,
            )? {
                return Ok(code);
            }
        }
        if !policy::can_start_with_hooks(&baseline) {
            // Every matched global record reaches the subscribed file, and
            // an unknown owner's packets cannot be forwarded. Nothing has
            // been changed here.
            let orphaned = policy::orphaned(&baseline);
            return Ok(self.terminal(
                if orphaned {
                    State::RecoveryRequired
                } else {
                    State::Unavailable
                },
                policy::failure("GuardHooks", self.stage, "ExistingHooks", false, None, None),
                if orphaned { RECOVERY } else { ADMISSION },
            ));
        }
        self.stage = "SessionDisplay";
        self.machine.watch_display()?;
        self.stage = "OwnershipJournal";
        // Evidence an earlier process with this id left must not outlive
        // the journal this one is about to own.
        self.store.delete(&evidence::name(self.supervisor))?;
        let own = journal::create(
            &boot,
            &baseline,
            features,
            self.supervisor as i32,
            self.host.now(),
        );
        self.store.create_new(journal, &journal::encode(&own))?;
        self.stage = "WorkerInfrastructure";
        self.workers.prepare()?;
        let mut budget = RearmBudget::default();
        loop {
            let mut round = Round {
                worker: None,
                clean: false,
                rearming: false,
                kill_issued: false,
            };
            let next = self.round(
                &mut round,
                &mut guardian,
                &baseline,
                purpose,
                journal,
                &mut budget,
            );
            self.finish(&mut round, journal)?;
            match next? {
                Next::Rearm => {}
                Next::Exit(code) => return Ok(code),
            }
        }
    }

    /// Managed `AdmitFeatures`: the function row only on its three models.
    fn admit_features(&mut self, features: Features, profile: &'static Profile) -> Features {
        if features.intersects(Features::FUNCTION_ROW) && worker::device(profile).is_none() {
            self.status.function_row_unsupported(profile);
            return Features(features.0 & !Features::FUNCTION_ROW.0);
        }
        features
    }

    /// One previous journal: discarded, released, or refusing with an exit
    /// code.
    #[allow(clippy::too_many_arguments)]
    fn release_previous(
        &mut self,
        name: &str,
        boot: &str,
        baseline: &mut Vec<HookRecord>,
        guardian: &mut M::Guardian,
        endpoint: &Endpoint,
        purpose: Purpose,
        retry: bool,
    ) -> Result<Option<i32>, Unexpected> {
        let now = self.host.now();
        let Some(previous) =
            journal::read(self.store, name, now).map_err(|_| Unexpected::default())?
        else {
            return Ok(None);
        };
        if !policy::can_discard_journal(&previous.boot_identity, boot, baseline, now) {
            // Only two read-only-checked paths release a same-boot journal:
            // an explicit retry, or durable evidence that its owner was
            // terminated before its own reconciliation.
            let same_boot = previous.boot_identity == boot;
            let mut terminated = false;
            if let Some(owner) = journal::terminated_owner(
                self.store,
                &previous,
                boot,
                self.supervisor,
                |process, not_after| self.machine.is_live_since(process, not_after),
            ) {
                self.stage = "TerminatedOwnerReconciliation";
                let previous_purpose =
                    worker::purpose(previous.features).ok_or_else(Unexpected::default)?;
                let mut recovery = if previous_purpose == purpose {
                    None
                } else {
                    Some(self.machine.guardian(endpoint, previous_purpose)?)
                };
                let reconciled = self.reconcile(
                    recovery.as_mut().unwrap_or(&mut *guardian),
                    &previous.baseline_hooks,
                    previous_purpose,
                    &owner.hooks,
                    &owner.evidence,
                    owner.worker,
                );
                drop(recovery);
                match reconciled {
                    Ok(()) => {
                        terminated = true;
                        self.store.delete(&owner.evidence)?;
                        *baseline = guardian.read_hooks()?;
                    }
                    Err(Unrestored::Refused(Restore::HookOwnershipChanged)) => {}
                    Err(Unrestored::Refused(refusal)) => {
                        // Latch, as the owner itself would have after a
                        // failed cleanup.
                        self.mark_latched(name, &owner.evidence);
                        let failure = policy::failure(
                            "ReconcileTerminatedOwner",
                            self.stage,
                            refusal.name(),
                            true,
                            None,
                            None,
                        );
                        return Ok(Some(self.terminal(State::Failed, failure, FAILED)));
                    }
                    Err(unrestored) => {
                        if self.pending {
                            self.mark_latched(name, &owner.evidence);
                        }
                        return Err(unrestored.into());
                    }
                }
                self.stage = "OwnershipJournal";
            }
            let owned_hooks = policy::orphaned(baseline);
            let released = (retry || terminated)
                && same_boot
                && !owned_hooks
                && self.wait_for_released_input();
            if !policy::can_retry_same_boot_journal(
                retry || terminated,
                &previous.boot_identity,
                boot,
                baseline,
                released,
            ) {
                let failure = policy::failure(
                    "OwnershipJournal",
                    self.stage,
                    "RecoveryRequired",
                    false,
                    None,
                    None,
                )
                .with_context(format!(
                    "RetryRequested={}; SameBoot={}; OwnedHooks={}; InputReleased={}; TerminatedOwner={}",
                    dotnet(retry),
                    dotnet(same_boot),
                    dotnet(owned_hooks),
                    dotnet(released),
                    dotnet(terminated),
                ));
                return Ok(Some(self.terminal(
                    State::RecoveryRequired,
                    failure,
                    RECOVERY,
                )));
            }
        }
        self.store.delete(name)?;
        // A released or discarded journal's owner evidence can never be
        // used again.
        if let Some(owner) = previous.supervisor_process_id
            && owner > 0
            && owner as u32 != self.supervisor
        {
            self.store.delete(&evidence::name(owner as u32))?;
        }
        Ok(None)
    }

    /// Managed `WaitForReleasedInput` with the retry budget.
    fn wait_for_released_input(&mut self) -> bool {
        let started = self.host.now_ms();
        while !self.host.should_stop() {
            if self.machine.all_released() {
                return true;
            }
            if self.host.now_ms() - started >= RETRY_RELEASE_MS {
                return false;
            }
            self.host.sleep(POLL_MS);
        }
        false
    }

    /// `restore::reconcile_hooks` with this supervisor's gate, evidence and
    /// pending flag.
    fn reconcile(
        &mut self,
        guardian: &mut M::Guardian,
        baseline: &[impl AsRef<[u8]>],
        purpose: Purpose,
        confirmed: &[HookRecord],
        evidence_name: &str,
        worker: i32,
    ) -> Result<(), Unrestored> {
        let Self {
            machine,
            store,
            host,
            ..
        } = self;
        let mut pending = false;
        let result = restore::reconcile_hooks(
            guardian,
            baseline,
            purpose,
            Some(confirmed),
            || machine.enter_gate(),
            |remaining| {
                evidence::record_remaining(*store, evidence_name, worker, host.now(), remaining)
            },
            |value| pending = value,
        );
        self.pending = pending;
        result
    }

    fn mark_latched(&mut self, journal: &str, evidence_name: &str) -> bool {
        let now = self.host.now();
        let host = &mut *self.host;
        journal::mark_latched(
            self.store,
            journal,
            evidence_name,
            now,
            &mut |milliseconds| host.sleep(milliseconds),
        )
    }

    fn clear_latch(&mut self, journal: &str) -> bool {
        let now = self.host.now();
        let host = &mut *self.host;
        journal::clear_latch(self.store, journal, now, &mut |milliseconds| {
            host.sleep(milliseconds)
        })
    }

    fn read_status(&mut self) -> Option<Status> {
        let bytes = self.store.read(self.status_name, STATUS_LIMIT).ok()??;
        Status::decode(&bytes)
    }

    /// Managed `StartWorker`: a starved system can fail process creation or
    /// job assignment, so a launch is tried three times, a second apart.
    /// The session can go dark during that second too, so each attempt waits
    /// for the display. `None` when a stop ended the wait: no worker ran.
    fn launch(&mut self) -> Result<Option<W::Worker>, Unavailable> {
        let mut attempt = 1;
        loop {
            let Self {
                machine,
                host,
                status,
                ..
            } = self;
            let mut wait = Until {
                host: &mut **host,
                ready: || machine.display_on() == Some(true),
            };
            if !policy::wait_for_display(&mut wait, || status.publish(State::Paused, None)) {
                return Ok(None);
            }
            match self.workers.launch() {
                Ok(worker) => return Ok(Some(worker)),
                Err(error) if attempt >= LAUNCH_ATTEMPTS || self.host.should_stop() => {
                    return Err(error);
                }
                Err(_) => {
                    self.host.sleep(LAUNCH_RETRY_MS);
                    attempt += 1;
                }
            }
        }
    }

    /// Managed `AwaitRecovery`: a rearm needs the display on, an active
    /// console session and no key or button down. A failed launch's retry
    /// (`with_input` false) waits for none of them; `launch` waits for the
    /// display itself.
    fn rearm(
        &mut self,
        budget: &mut RearmBudget,
        uncertain: bool,
        with_input: bool,
    ) -> Option<Refusal> {
        let now = self.host.now_ms();
        let Self {
            host,
            machine,
            status,
            ..
        } = self;
        let mut wait = Until {
            host: &mut **host,
            ready: || {
                !with_input
                    || machine.display_on() == Some(true)
                        && machine.active_console()
                        && machine.all_released()
            },
        };
        policy::await_recovery(
            budget,
            now,
            &mut wait,
            if uncertain {
                UNCERTAIN_OUTPUT_QUIET_MS
            } else {
                0
            },
            || status.publish(State::WaitingForRelease, None),
        )
    }

    /// One worker from launch to its proven, reconciled exit.
    #[allow(clippy::too_many_lines)]
    fn round(
        &mut self,
        round: &mut Round<W::Worker>,
        guardian: &mut M::Guardian,
        baseline: &[HookRecord],
        purpose: Purpose,
        journal: &str,
        budget: &mut RearmBudget,
    ) -> Result<Next, Unexpected> {
        self.workers.reset();
        self.observed = None;
        self.stage = "WorkerLaunch";
        let own_evidence = evidence::name(self.supervisor);
        self.store.delete(&own_evidence)?;
        let worker = match self.launch() {
            Ok(Some(worker)) => round.worker.insert(worker),
            Ok(None) => {
                // Stopped before a launch: no worker passed the gate, and
                // every earlier worker's hooks are already reconciled.
                round.clean = true;
                return Ok(Next::Exit(CLEAN));
            }
            Err(unavailable) => {
                // No worker ran, and every earlier worker's hooks are already
                // reconciled, so only the shared budget and backoff apply.
                if !self.host.should_stop() && self.rearm(budget, false, false).is_none() {
                    round.rearming = true;
                    return Ok(Next::Rearm);
                }
                return Err(unavailable.into());
            }
        };
        // After the wait for the display and before the worker can write
        // anything: older statuses and evidence are not this worker's.
        let started_at = self.host.now();
        self.workers.open_start_gate();
        let mut last_heartbeat = self.host.now_ms();
        let mut started = false;
        let mut interrupted = false;
        while worker.exit_code().is_none() {
            // The window flag before the heartbeat: the worker signals before
            // closing it, so a just-finished operation is always followed by
            // a heartbeat consumed in this same pass.
            let progress_window = self.workers.progress_window();
            if self.workers.heartbeat(POLL_MS) {
                last_heartbeat = self.host.now_ms();
                started = true;
            }
            let stop = self.host.should_stop();
            let timed_out = policy::heartbeat_expired(
                self.host.now_ms() - last_heartbeat,
                started,
                progress_window,
            );
            if stop || timed_out {
                interrupted = true;
                if timed_out {
                    self.observed = Some(policy::heartbeat_timeout(started));
                }
                self.workers.request_stop();
                if worker.wait(STOP_WAIT_MS).is_none() {
                    worker.kill();
                    round.kill_issued = true;
                    if !policy::confirm_killed_exit(
                        |milliseconds| worker.wait(milliseconds).is_some(),
                        || self.host.should_stop(),
                        timed_out && !stop,
                    ) {
                        let failure = self.observed.clone().unwrap_or_else(|| {
                            policy::failure(
                                "SuperviseWorker",
                                "WorkerExit",
                                "WorkerDidNotExit",
                                started,
                                None,
                                None,
                            )
                        });
                        return Ok(Next::Exit(self.terminal(State::Failed, failure, FAILED)));
                    }
                }
                break;
            }
        }
        // The exact child's exit, proven before any hook record is touched.
        let Some(code) = worker.exit_code() else {
            let failure = policy::failure(
                "SuperviseWorker",
                "WorkerExit",
                "WorkerDidNotExit",
                false,
                None,
                None,
            );
            return Ok(Next::Exit(self.terminal(State::Failed, failure, FAILED)));
        };
        let id = worker.id();
        let last = self.read_status();
        let last = last.as_ref();
        if self.observed.is_none() {
            self.observed = policy::matching_terminal_failure(last, id, started_at).cloned();
        }
        let clean_pause =
            policy::is_clean_pause(code, last, id, started_at) && self.observed.is_none();
        let context_pause = policy::is_function_row_context_pause(code, last, id, started_at);
        if code != CLEAN && !clean_pause && !context_pause && self.observed.is_none() {
            self.observed = Some(policy::failure(
                "SuperviseWorker",
                "WorkerExit",
                if code == ADMISSION {
                    "WorkerAdmissionUnavailable"
                } else {
                    "UnexpectedExit"
                },
                false,
                None,
                Some(code),
            ));
        }
        self.stage = "Reconciliation";
        let owned = evidence::read(self.store, self.supervisor, id, started_at, purpose)
            .map_err(|_| Unexpected::default())?;
        let certain = code == CLEAN || code == ADMISSION || clean_pause;
        if !certain {
            // Latched before cleanup, so a kill during it cannot look like a
            // terminated owner.
            self.mark_latched(journal, &own_evidence);
        }
        match self.reconcile(
            guardian,
            baseline,
            purpose,
            &owned,
            &own_evidence,
            id as i32,
        ) {
            Ok(()) => {}
            Err(Unrestored::Refused(refusal)) => {
                let cause = self.observed.clone().or_else(|| {
                    context_pause
                        .then(|| last.and_then(|status| status.failure.clone()))
                        .flatten()
                });
                let failure = policy::failure(
                    "ReconcileHooks",
                    self.stage,
                    refusal.name(),
                    true,
                    cause,
                    None,
                );
                return Ok(Next::Exit(self.terminal(State::Failed, failure, FAILED)));
            }
            Err(unrestored) => return Err(unrestored.into()),
        }
        round.clean = certain;
        if round.clean {
            // Verified cleanup after a clean exit leaves nothing to recover.
            self.store.delete(&own_evidence)?;
        }
        if clean_pause {
            if interrupted || self.host.should_stop() {
                return Ok(Next::Exit(CLEAN));
            }
            // The original baseline and journal stay; the next worker passes
            // fresh admission, desktop and release gates itself.
            round.clean = false;
            round.rearming = true;
            return Ok(Next::Rearm);
        }
        let reported = if context_pause {
            last.and_then(|status| status.failure.clone())
        } else {
            policy::matching_worker_failure(last, id, started_at).cloned()
        };
        if context_pause && self.observed.is_none() {
            self.observed = reported.clone();
        }
        // Every exit that reaches here is proven and reconciled; what may
        // stay uncertain is only a key the worker sent as pressed.
        let mut recovery = None;
        if !self.host.should_stop() {
            if code == CLEAN && self.observed.is_none() {
                // Only the worker's own stop condition ends it with exit 0
                // unasked; that is still a failure to recover from.
                self.observed = Some(policy::failure(
                    "SuperviseWorker",
                    "WorkerExit",
                    "UnrequestedExit",
                    false,
                    None,
                    Some(0),
                ));
            }
            self.status.publish(State::Starting, None);
            let uncertain = self
                .observed
                .as_ref()
                .is_some_and(|observed| observed.may_have_submitted)
                || reported
                    .as_ref()
                    .is_some_and(|reported| reported.may_have_submitted);
            recovery = self.rearm(budget, uncertain, true);
            if recovery.is_none() {
                if self.clear_latch(journal) {
                    round.clean = false;
                    round.rearming = true;
                    return Ok(Next::Rearm);
                }
                recovery = Some(Refusal::JournalUnavailable);
            }
        }
        if self.host.should_stop() {
            let released = !round.clean && self.machine.all_released();
            let clean_pause_status = policy::is_clean_pause(code, last, id, started_at);
            match policy::decide_stop(
                round.clean,
                code,
                self.observed.as_ref(),
                reported.as_ref(),
                clean_pause_status,
                released,
            ) {
                StopOutcome::Close => {
                    round.clean = true;
                    self.store.delete(&own_evidence)?;
                    return Ok(Next::Exit(CLEAN));
                }
                StopOutcome::Latch => {
                    recovery.get_or_insert(Refusal::Stopped);
                }
                StopOutcome::Report => {}
            }
        }
        if !round.clean {
            let failure = policy::recovery_required(
                self.stage,
                self.observed.as_ref(),
                code,
                reported.as_ref(),
                recovery,
            );
            return Ok(Next::Exit(self.terminal(
                State::RecoveryRequired,
                failure,
                RECOVERY,
            )));
        }
        if let Some(observed) = self.observed.clone() {
            let failure = policy::with_recovery(
                policy::with_worker_summary(observed, reported.as_ref()),
                recovery,
            );
            let state = if code == ADMISSION {
                State::Unavailable
            } else {
                State::Failed
            };
            return Ok(Next::Exit(self.terminal(state, failure, code)));
        }
        Ok(Next::Exit(code))
    }

    /// Managed's `finally` of each round: a worker still running is
    /// stopped, then killed unless it was already; a clean round closes the
    /// journal, and any other round that does not rearm leaves it latched.
    fn finish(&mut self, round: &mut Round<W::Worker>, journal: &str) -> Result<(), Unexpected> {
        if let Some(mut worker) = round.worker.take()
            && !round.kill_issued
            && worker.exit_code().is_none()
        {
            self.workers.request_stop();
            if worker.wait(STOP_WAIT_MS).is_none() {
                worker.kill();
                let _ = worker.wait(policy::KILL_WAIT_MS);
            }
        }
        if round.clean {
            self.store.delete(journal)?;
            self.store.delete(&evidence::name(self.supervisor))?;
        } else if !round.rearming {
            let own_evidence = evidence::name(self.supervisor);
            self.mark_latched(journal, &own_evidence);
        }
        Ok(())
    }
}
