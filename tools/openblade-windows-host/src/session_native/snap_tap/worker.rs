//! One hook lifetime on its own thread (managed `SnapTapInputHost.Run` with
//! `SnapTapWindowsHookLoop.Run`), ending in a managed helper exit code.
//!
//! Order, as managed:
//! 1. A fresh preference read must still select the Windows hook (exit 3), or
//!    fail (exit 1).
//! 2. A stop ends the run (exit 0).
//! 3. The per-session, per-user backend and A/D pair mutexes, shared by name
//!    with the managed helper, must be free (exit 1).
//! 4. Stop and preference again.
//! 5. A Razer-driver journal that may own A/D refuses (exit 4,
//!    `RecoveryRequired`).
//! 6. Native only: a marker of this boot whose owner process is proven gone
//!    is released once every input is up (`WaitingForRelease` until then).
//! 7. The policy's exact-host admission (exit 3, `UnsupportedModel` or
//!    `Unavailable`), keyboard speed (exit 1), stop (exit 0), then the
//!    ownership marker (exit 4), and the hook loop.
//! 8. A clean retirement deletes the marker (exit 0, or 4 when the marker
//!    changed); any other end keeps it latched (exit 1).
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering::SeqCst},
};

use openblade_platform_windows::snap_tap::{
    Admission, Failure as PolicyFailure, Host, LoopFailure, Reason, Retirement, Status as Policy,
};

use super::{
    marker::{Helper, Lease, MarkerFile, Settling},
    publisher::Publisher,
    status::{Failure, State, WORKER, reason},
    time::Ticks,
};
use crate::session_native::{driver_journal::Journal, live_process::Observed};

/// Managed helper exit codes.
pub(super) const CLEAN: i32 = 0;
pub(super) const FAILED: i32 = 1;
pub(super) const ADMISSION: i32 = 3;
pub(super) const RECOVERY: i32 = 4;
/// Native only: the worker thread panicked.
pub(super) const PANICKED: i32 = -1;

/// The host evidence the policy admits, owned so it can outlive a read.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Snapshot {
    pub(super) bios_manufacturer: String,
    pub(super) bios_product: String,
    pub(super) system_manufacturer: String,
    pub(super) system_product: String,
    pub(super) active_console: bool,
    pub(super) controllers_complete: bool,
    pub(super) competing_controller: bool,
}

impl Snapshot {
    fn view(&self) -> Admission<'_> {
        Admission {
            bios_manufacturer: &self.bios_manufacturer,
            bios_product: &self.bios_product,
            system_manufacturer: &self.system_manufacturer,
            system_product: &self.system_product,
            active_console: self.active_console,
            controllers_complete: self.controllers_complete,
            competing_controller: self.competing_controller,
        }
    }
}

/// Everything the worker reads from Windows except the hook itself.
pub(super) trait Machine {
    type Exclusion;
    /// The Windows hook is still selected; `None` is a failed read.
    fn selected(&mut self) -> Option<bool>;
    fn exclusion(&mut self) -> Option<Self::Exclusion>;
    fn driver_journal(&mut self) -> Journal;
    /// Registry, controller processes and console, read between messages.
    fn snapshot(&mut self) -> Snapshot;
    fn boot_identity(&mut self) -> Option<String>;
    /// The marker's writer, started at `started_at`.
    fn helper(&mut self, started_at: Ticks) -> Option<Helper>;
    fn process(&self, id: i32) -> Observed;
    /// Managed `AllReleased` on the desktop that has the user's input.
    fn inputs_released(&self) -> bool;
    fn now(&self) -> Ticks;
}

/// The hook loop: production runs `snap_tap::run_windows`. `acquire`
/// creates the marker and must be called at most once, after every other
/// start gate.
pub(super) trait HookLoop {
    fn run(
        &mut self,
        host: &mut dyn Host,
        acquire: &mut dyn FnMut() -> bool,
    ) -> Result<Option<Retirement>, Reason>;
}

/// The coordinator's stop request, and the end of its supervision.
#[derive(Clone)]
pub(super) struct Stop {
    pub(super) flag: Arc<AtomicBool>,
    pub(super) supervisor: Weak<()>,
}

impl Stop {
    pub(super) fn requested(&self) -> bool {
        self.flag.load(SeqCst) || self.supervisor.strong_count() == 0
    }
}

pub(super) fn run<M: Machine>(
    machine: &mut M,
    hook: &mut dyn HookLoop,
    marker: &MarkerFile,
    stop: &Stop,
    publisher: &mut Publisher,
) -> i32 {
    // The marker's HelperStartedAt: this lifetime's start, as managed records
    // its per-lifetime helper process's start. The Agent's own creation can
    // precede a forward clock step that moves the boot identity past it,
    // and a marker started before its boot is never discarded.
    let started_at = machine.now();
    match machine.selected() {
        Some(true) => {}
        Some(false) => return ADMISSION,
        None => return FAILED,
    }
    if stop.requested() {
        return CLEAN;
    }
    let Some(_exclusion) = machine.exclusion() else {
        return FAILED;
    };
    if stop.requested() {
        return CLEAN;
    }
    match machine.selected() {
        Some(true) => {}
        Some(false) => return ADMISSION,
        None => return FAILED,
    }
    let driver = match machine.driver_journal() {
        Journal::Clear => None,
        Journal::Owned => Some("DriverOwnershipRecoveryRequired"),
        Journal::Unobservable => Some("DriverOwnershipObservationFailed"),
    };
    if let Some(reason) = driver {
        publisher.publish(
            State::RecoveryRequired,
            Some(Failure::new(
                WORKER,
                "SelectBackend",
                "OwnershipJournal",
                reason,
                true,
            )),
        );
        return RECOVERY;
    }

    // Read-only evidence for the marker, read before the loop so the
    // acquisition borrows nothing the host uses.
    let boot = machine.boot_identity();
    let settled = marker.settle_ended_owner(
        boot.as_deref(),
        machine.now(),
        &mut EndedOwner {
            machine: &*machine,
            stop,
            publisher: &mut *publisher,
        },
    );
    if !settled {
        // Stopped while it waited, after it published that it does.
        publisher.publish(State::Off, None);
        return CLEAN;
    }
    let helper = machine.helper(started_at);
    let now = machine.now();
    let mut lease: Option<Lease> = None;
    let mut refused: Option<Failure> = None;
    let mut acquire = || {
        let acquired = match &helper {
            Some(helper) => marker.acquire(|| boot.clone(), helper, now),
            None => Err(Failure::new(
                WORKER,
                "WindowsOwnershipJournal",
                "OwnershipJournal",
                "WindowsOwnershipJournalCreateFailed",
                true,
            )),
        };
        match acquired {
            Ok(acquired) => {
                lease = Some(acquired);
                true
            }
            Err(failure) => {
                refused = Some(failure);
                false
            }
        }
    };
    let result = {
        let mut host = WorkerHost {
            machine: &mut *machine,
            snapshot: Snapshot::default(),
            stop,
            publisher: &mut *publisher,
        };
        hook.run(&mut host, &mut acquire)
    };

    match result {
        Err(reason) => rejected(reason, refused, publisher),
        // Stopped before arming: managed publishes Off only once it holds
        // the marker, and completes it as a clean stop.
        Ok(None) => match lease {
            None => CLEAN,
            Some(lease) => {
                publisher.publish(State::Off, None);
                complete(lease, publisher)
            }
        },
        Ok(Some(retirement)) => {
            let failure = retirement_failure(&retirement);
            let faulted = !retirement.clean() || failure.is_some();
            publisher.publish(if faulted { State::Failed } else { State::Off }, failure);
            if faulted || publisher.failed() {
                return FAILED;
            }
            match lease {
                Some(lease) => complete(lease, publisher),
                None => CLEAN,
            }
        }
    }
}

/// A start the policy refused, published as managed `Run` does.
fn rejected(reason: Reason, marker: Option<Failure>, publisher: &mut Publisher) -> i32 {
    let (state, failure, code) = match reason {
        Reason::UnsupportedModel => (
            State::UnsupportedModel,
            Failure::worker("Admission", self::reason(reason), false),
            ADMISSION,
        ),
        Reason::InactiveConsoleSession
        | Reason::IncompleteControllerObservation
        | Reason::CompetingController => (
            State::Unavailable,
            Failure::worker("Admission", self::reason(reason), false),
            ADMISSION,
        ),
        Reason::KeyboardSpeedUnavailable => (
            State::Failed,
            Failure::worker("InputConfiguration", self::reason(reason), false),
            FAILED,
        ),
        Reason::WindowsOwnershipRecoveryRequired => (
            State::RecoveryRequired,
            marker.unwrap_or_else(|| {
                Failure::new(
                    WORKER,
                    "WindowsOwnershipJournal",
                    "OwnershipJournal",
                    self::reason(reason),
                    true,
                )
            }),
            RECOVERY,
        ),
        Reason::DriverOwnershipRecoveryRequired => (
            State::RecoveryRequired,
            Failure::new(
                WORKER,
                "SelectBackend",
                "OwnershipJournal",
                self::reason(reason),
                true,
            ),
            RECOVERY,
        ),
        // The policy refuses a start for no other reason.
        other => (
            State::Failed,
            Failure::worker("Admission", self::reason(other), false),
            FAILED,
        ),
    };
    publisher.publish(state, Some(failure));
    code
}

fn complete(lease: Lease, publisher: &mut Publisher) -> i32 {
    match lease.complete_cleanly() {
        Ok(()) => CLEAN,
        Err(failure) => {
            publisher.publish(State::RecoveryRequired, Some(failure));
            RECOVERY
        }
    }
}

/// The failure managed's `finally` records: the policy's first failure, with
/// the native operation as the cause of a loop failure; otherwise a failed
/// unhook, then a failed timer cleanup.
fn retirement_failure(retirement: &Retirement) -> Option<Failure> {
    let loop_cause = retirement.loop_failure.map(|failure| match failure {
        LoopFailure::Install(code) => {
            Failure::worker("HookSetup", "NativeOperationFailed", false).with_native_error(code)
        }
        LoopFailure::TimerSetup(code) => {
            Failure::worker("TimerSetup", "NativeOperationFailed", false).with_native_error(code)
        }
        LoopFailure::Receive(code) => {
            Failure::worker("InputLoop", "NativeOperationFailed", false).with_native_error(code)
        }
        LoopFailure::Unwind => Failure::worker("InputLoop", "WorkerPanicked", false),
    });
    if let Some(policy) = retirement.policy_failure {
        let failure = Failure::policy(policy);
        return Some(match loop_cause {
            Some(cause) if policy.reason == Reason::HookLoopFailed => failure.with_cause(cause),
            _ => failure,
        });
    }
    if let Some(cause) = loop_cause {
        return Some(Failure::worker("InputLoop", "WindowsHookFailed", false).with_cause(cause));
    }
    if let Some(code) = retirement.unhook_error {
        return Some(
            Failure::worker("InputLoop", "UnhookFailed", false).with_cause(
                Failure::worker("Unhook", "UnhookFailed", false).with_native_error(code),
            ),
        );
    }
    if retirement.timer_error.is_some() {
        return Some(Failure::worker("InputLoop", "TimerCleanupFailed", false));
    }
    (retirement.policy_status != Policy::Off)
        .then(|| Failure::worker("InputLoop", "WindowsHookFailed", false))
}

/// The worker's side of releasing an ended owner's marker.
struct EndedOwner<'a, M> {
    machine: &'a M,
    stop: &'a Stop,
    publisher: &'a mut Publisher,
}

impl<M: Machine> Settling for EndedOwner<'_, M> {
    fn process(&self, id: i32) -> Observed {
        self.machine.process(id)
    }

    fn inputs_released(&self) -> bool {
        self.machine.inputs_released()
    }

    fn stop_requested(&self) -> bool {
        self.stop.requested()
    }

    fn waiting(&mut self) {
        self.publisher.publish(State::WaitingForRelease, None);
    }
}

/// The policy's view of the worker. Admission is read on the hook thread
/// between messages; publication only hands the status to the writer.
struct WorkerHost<'a, M> {
    machine: &'a mut M,
    snapshot: Snapshot,
    stop: &'a Stop,
    publisher: &'a mut Publisher,
}

impl<M: Machine> Host for WorkerHost<'_, M> {
    fn admission(&mut self) -> Admission<'_> {
        self.snapshot = self.machine.snapshot();
        self.snapshot.view()
    }

    fn stop_requested(&self) -> bool {
        self.stop.requested()
    }

    fn publisher_failed(&self) -> bool {
        self.publisher.failed()
    }

    fn publish(&mut self, status: Policy, failure: Option<PolicyFailure>) {
        self.publisher
            .publish(State::of(status), failure.map(Failure::policy));
    }
}
