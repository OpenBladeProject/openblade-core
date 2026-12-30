//! The supervisor's pure decisions (managed `SnapTapDriverSupervisor`'s
//! statics), which the managed vectors pin: the heartbeat budgets, the
//! rule-6 rearm budget and backoff, the wait for the session display, the
//! proof of a killed worker's exit, the clean pauses, the stop outcome, the
//! journal discard and retry rules, and the failures it publishes.
use std::collections::VecDeque;

use openblade_platform_windows::snap_tap::driver::protocol::{self, Purpose};

use super::super::{
    admission::Failure as AdmissionFailure,
    worker::{CLEAN_PAUSE, FUNCTION_ROW_CONTEXT_PAUSE},
};
use crate::session_native::{
    driver_journal,
    snap_tap::status::{Failure, State, Status, WORKER},
    time::Ticks,
};

/// Managed `SnapTapDiagnosticFailure.Supervisor`.
pub(crate) const SUPERVISOR: &str = "SnapTapSupervisor";

/// Managed `StartupHeartbeatBudgetMilliseconds`.
pub(crate) const STARTUP_HEARTBEAT_MS: i64 = 10_000;
/// Managed `InputHeartbeatBudgetMilliseconds`.
pub(crate) const INPUT_HEARTBEAT_MS: i64 = 1_500;
/// Managed `ExtendedHeartbeatBudgetMilliseconds`: a per-mutation admission
/// measured 1.7 s under boot load, and an ownership record can block during
/// standby, so the worker's progress window gets the startup bound.
pub(crate) const EXTENDED_HEARTBEAT_MS: i64 = 10_000;
/// Managed `RetryReleaseBudgetMilliseconds`: how long an explicit retry
/// waits for the keys and button used to change the setting.
pub(crate) const RETRY_RELEASE_MS: i64 = 5_000;
/// Managed `RecoveryRearmLimit` within `RecoveryRearmWindowMilliseconds`.
pub(crate) const REARM_LIMIT: usize = 5;
pub(crate) const REARM_WINDOW_MS: i64 = 10 * 60 * 1_000;
/// Managed `RecoveryDelayCapMilliseconds`.
pub(crate) const REARM_DELAY_CAP_MS: u32 = 16_000;
/// Managed `UncertainOutputQuietMilliseconds`: after output that may have
/// been submitted, any key event queued behind it lands first.
pub(crate) const UNCERTAIN_OUTPUT_QUIET_MS: u32 = 5_000;
/// Managed `LaunchAttempts`, one second apart.
pub(crate) const LAUNCH_ATTEMPTS: u32 = 3;
pub(crate) const LAUNCH_RETRY_MS: u32 = 1_000;
/// Managed `LatchMarkAttempts`, 50 ms apart.
pub(crate) const LATCH_MARK_ATTEMPTS: u32 = 3;
/// The supervisor's poll and heartbeat wait.
pub(crate) const POLL_MS: u32 = 50;
/// A requested stop's wait, then the wait after a kill.
pub(crate) const STOP_WAIT_MS: u32 = 6_000;
pub(crate) const KILL_WAIT_MS: u32 = 1_500;
/// How much longer a killed worker that stalled may take to exit.
pub(crate) const STALLED_EXIT_MS: u32 = 6_000;
/// The poll of the display wait and of a stalled worker's late exit.
pub(crate) const SLOW_POLL_MS: u32 = 250;

/// Managed `HeartbeatExpired`.
pub(crate) fn heartbeat_expired(elapsed_ms: i64, started: bool, progress_window: bool) -> bool {
    elapsed_ms
        > if !started {
            STARTUP_HEARTBEAT_MS
        } else if progress_window {
            EXTENDED_HEARTBEAT_MS
        } else {
            INPUT_HEARTBEAT_MS
        }
}

/// Managed `recoveryRearms` with `TryAdmitRecoveryRearm`: at most
/// `REARM_LIMIT` automatic rearms within `REARM_WINDOW_MS`, so a worker that
/// keeps failing latches a visible failure. Failed launches share it.
#[derive(Debug, Default)]
pub(crate) struct RearmBudget {
    recent: VecDeque<i64>,
}

impl RearmBudget {
    pub(crate) fn try_admit(&mut self, now_ms: i64) -> bool {
        while self
            .recent
            .front()
            .is_some_and(|admitted| now_ms - admitted >= REARM_WINDOW_MS)
        {
            self.recent.pop_front();
        }
        if self.recent.len() >= REARM_LIMIT {
            return false;
        }
        self.recent.push_back(now_ms);
        true
    }

    /// The rearms admitted within the window, this one included.
    pub(crate) fn admitted(&self) -> usize {
        self.recent.len()
    }
}

/// Managed `RecoveryDelayMilliseconds`: 1 s before the first rearm in the
/// window, doubling up to the cap.
pub(crate) fn recovery_delay_ms(attempt: usize) -> u32 {
    let shift = attempt.saturating_sub(1).min(4);
    (1_000u32 << shift).min(REARM_DELAY_CAP_MS)
}

/// Why a rearm or a stop left the journal for explicit recovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Refusal {
    BudgetExhausted,
    Stopped,
    /// The latch could not be cleared before a rearm.
    JournalUnavailable,
}

impl Refusal {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::BudgetExhausted => "BudgetExhausted",
            Self::Stopped => "Stopped",
            Self::JournalUnavailable => "JournalUnavailable",
        }
    }
}

/// What a launch or a rearm waits on.
pub(crate) trait Wait {
    fn should_stop(&mut self) -> bool;
    /// What it waits for holds.
    fn ready(&mut self) -> bool;
    fn sleep(&mut self, milliseconds: u32);
}

/// Managed `AwaitRecovery`: `None` when the next worker may start. After
/// the backoff it waits, without a time limit, until `ready`: no OpenBlade
/// hook exists meanwhile, so the keyboard works normally and a key left
/// pressed clears when the user presses it. `waiting` runs once, when the
/// backoff is over but input is not ready yet.
pub(crate) fn await_recovery(
    budget: &mut RearmBudget,
    now_ms: i64,
    wait: &mut impl Wait,
    minimum_delay_ms: u32,
    waiting: impl FnOnce(),
) -> Option<Refusal> {
    if !budget.try_admit(now_ms) {
        return Some(Refusal::BudgetExhausted);
    }
    let delay = recovery_delay_ms(budget.admitted()).max(minimum_delay_ms);
    let mut waited = 0;
    while waited < delay {
        if wait.should_stop() {
            return Some(Refusal::Stopped);
        }
        wait.sleep(POLL_MS);
        waited += POLL_MS;
    }
    let mut waiting = Some(waiting);
    while !wait.should_stop() {
        if wait.ready() {
            return None;
        }
        if let Some(waiting) = waiting.take() {
            waiting();
        }
        wait.sleep(POLL_MS);
    }
    Some(Refusal::Stopped)
}

/// Managed `WaitForDisplay`, before every launch attempt: an automatic
/// resume can arrive in Modern Standby with the screen still off. The wait is
/// outside the worker watchdog and the recovery budget; `paused` runs once if
/// the display is not on. False on a stop.
pub(crate) fn wait_for_display(wait: &mut impl Wait, paused: impl FnOnce()) -> bool {
    if !wait.ready() {
        paused();
        while !wait.should_stop() && !wait.ready() {
            wait.sleep(SLOW_POLL_MS);
        }
    }
    !wait.should_stop()
}

/// Managed `ConfirmKilledWorkerExit`: a killed worker that stalled can still
/// be finishing a write-through ownership record, and a later proof of its
/// exit still leads to verified cleanup. A requested stop never spends the
/// extra time.
pub(crate) fn confirm_killed_exit(
    mut wait_for_exit: impl FnMut(u32) -> bool,
    mut should_stop: impl FnMut() -> bool,
    stalled: bool,
) -> bool {
    if wait_for_exit(KILL_WAIT_MS) {
        return true;
    }
    let mut waited = 0;
    while stalled && waited < STALLED_EXIT_MS && !should_stop() {
        if wait_for_exit(SLOW_POLL_MS) {
            return true;
        }
        waited += SLOW_POLL_MS;
    }
    false
}

/// Managed `StopOutcome`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StopOutcome {
    /// Close the journal and report nothing.
    Close,
    /// Publish the worker's failure; the exit was clean.
    Report,
    /// An uncertain exit with a key or button still down, or off this
    /// desktop.
    Latch,
}

/// Managed `DecideStop`, after verified reconciliation.
pub(crate) fn decide_stop(
    clean: bool,
    exit_code: i32,
    observed: Option<&Failure>,
    reported: Option<&Failure>,
    clean_pause_status: bool,
    released: bool,
) -> StopOutcome {
    if !clean {
        // A clean-pause exit with its own fresh Paused status is certain even
        // after a stall made the supervisor mark it uncertain.
        return if clean_pause_status || released {
            StopOutcome::Close
        } else {
            StopOutcome::Latch
        };
    }
    if exit_code == 3 {
        return StopOutcome::Report;
    }
    let own_stall = observed.is_none_or(|observed| {
        observed.component == SUPERVISOR
            && matches!(
                observed.reason.as_ref(),
                "HeartbeatTimeout" | "UnrequestedExit"
            )
            && reported.is_none()
    });
    if own_stall {
        StopOutcome::Close
    } else {
        StopOutcome::Report
    }
}

/// The worker's own fresh status: written by `process_id` since `started_at`.
fn own(status: &Status, process_id: u32, started_at: Ticks) -> bool {
    status.process_id == process_id && status.updated_at >= started_at
}

/// A worker failure with no cause, nothing submitted, from its `Run`.
fn certain_run_failure(failure: &Failure) -> bool {
    failure.component == WORKER
        && failure.operation == "Run"
        && !failure.may_have_submitted
        && failure.cause.is_none()
}

/// Managed `IsCleanPause`: an input-desktop loss in the input loop, or a
/// subscription refused before submission during hook setup, each with the
/// worker's own fresh Paused status.
pub(crate) fn is_clean_pause(
    exit_code: i32,
    status: Option<&Status>,
    process_id: u32,
    started_at: Ticks,
) -> bool {
    exit_code == CLEAN_PAUSE
        && status.is_some_and(|status| {
            status.state == State::Paused
                && own(status, process_id, started_at)
                && status.failure.as_ref().is_some_and(|failure| {
                    certain_run_failure(failure)
                        && matches!(
                            (failure.stage.as_ref(), failure.reason.as_ref()),
                            ("InputLoop", "InputDesktopUnavailable")
                                | ("HookSetup", "SubscriptionDeferred")
                        )
                })
        })
}

/// Managed `IsFunctionRowContextPause`: the worker's own pause after a
/// function-row context failure with certain output.
pub(crate) fn is_function_row_context_pause(
    exit_code: i32,
    status: Option<&Status>,
    process_id: u32,
    started_at: Ticks,
) -> bool {
    exit_code == FUNCTION_ROW_CONTEXT_PAUSE
        && status.is_some_and(|status| {
            status.state == State::Paused
                && own(status, process_id, started_at)
                && status.failure.as_ref().is_some_and(|failure| {
                    certain_run_failure(failure)
                        && failure.stage == "InputLoop"
                        && failure.reason == "FunctionRowContextFailed"
                })
        })
}

/// Managed `MatchingTerminalFailure`.
pub(crate) fn matching_terminal_failure(
    status: Option<&Status>,
    process_id: u32,
    started_at: Ticks,
) -> Option<&Failure> {
    status
        .filter(|status| own(status, process_id, started_at) && status.state.terminal())
        .and_then(|status| status.failure.as_ref())
}

/// Managed `MatchingWorkerFailure`: any failure this worker published,
/// terminal or not, except the two fixed clean-pause failures.
pub(crate) fn matching_worker_failure(
    status: Option<&Status>,
    process_id: u32,
    started_at: Ticks,
) -> Option<&Failure> {
    matching_terminal_failure(status, process_id, started_at).or_else(|| {
        status
            .filter(|status| {
                own(status, process_id, started_at)
                    && !is_clean_pause(CLEAN_PAUSE, Some(status), process_id, started_at)
            })
            .and_then(|status| status.failure.as_ref())
    })
}

fn holds_feature_hook(hooks: &[impl AsRef<[u8]>]) -> bool {
    hooks.iter().any(|record| {
        protocol::decode_hook(record.as_ref())
            .is_some_and(|hook| hook.is_purpose(Purpose::Combined))
    })
}

/// Managed `CanDiscardJournal`: a journal of a strictly earlier boot, with no
/// OpenBlade hook left.
pub(crate) fn can_discard_journal(
    previous_boot: &str,
    current_boot: &str,
    hooks: &[impl AsRef<[u8]>],
    now: Ticks,
) -> bool {
    driver_journal::is_later_boot(previous_boot, current_boot, now) && !holds_feature_hook(hooks)
}

/// Managed `CanRetrySameBootJournal`. The residual risk is a key an earlier
/// worker sent as pressed that Windows does not report as down; the user
/// accepts it by explicitly retrying.
pub(crate) fn can_retry_same_boot_journal(
    retry: bool,
    previous_boot: &str,
    current_boot: &str,
    hooks: &[impl AsRef<[u8]>],
    input_released: bool,
) -> bool {
    retry && input_released && previous_boot == current_boot && !holds_feature_hook(hooks)
}

/// Managed `CanStartWithHooks`: RzCommon fans every matched global record to
/// the subscribed file, so no other owner's record may exist.
pub(crate) fn can_start_with_hooks(hooks: &[impl AsRef<[u8]>]) -> bool {
    hooks.is_empty()
}

/// Whether `hooks` hold an OpenBlade record (managed `IsPurposeHook` with
/// `Combined`): an orphaned feature hook needs recovery.
pub(crate) fn orphaned(hooks: &[impl AsRef<[u8]>]) -> bool {
    holds_feature_hook(hooks)
}

/// Managed `AdmissionExitCode`. Native admission inspects no installer, so
/// it never reports `DriverMissing` (exit 5).
pub(crate) fn admission_exit_code(failure: AdmissionFailure) -> i32 {
    match failure {
        AdmissionFailure::UnsupportedModel => 6,
        AdmissionFailure::ManualDriverSetupRequired => 7,
        _ => 3,
    }
}

/// Managed `AdmissionState`.
pub(crate) fn admission_state(exit_code: i32) -> State {
    match exit_code {
        4 => State::RecoveryRequired,
        5 => State::DriverMissing,
        6 => State::UnsupportedModel,
        7 => State::ManualDriverSetupRequired,
        _ => State::Unavailable,
    }
}

/// Managed `SnapTapDiagnosticFailure.Create` for the supervisor: a cause
/// that may have submitted makes the failure so.
pub(crate) fn failure(
    operation: &'static str,
    stage: &'static str,
    reason: &'static str,
    may_have_submitted: bool,
    cause: Option<Failure>,
    exit_code: Option<i32>,
) -> Failure {
    let submitted =
        may_have_submitted || cause.as_ref().is_some_and(|cause| cause.may_have_submitted);
    let mut failure = Failure::new(SUPERVISOR, operation, stage, reason, submitted);
    failure.cause = cause.map(Box::new);
    failure.process_exit_code = exit_code;
    failure
}

/// Managed `HeartbeatTimeoutFailure`.
pub(crate) fn heartbeat_timeout(started: bool) -> Failure {
    failure(
        "SuperviseWorker",
        if started {
            "InputLoop"
        } else {
            "WorkerStartup"
        },
        "HeartbeatTimeout",
        started,
        None,
        None,
    )
}

/// Managed `WithRecovery`: the refusal goes first.
pub(crate) fn with_recovery(failure: Failure, recovery: Option<Refusal>) -> Failure {
    let Some(recovery) = recovery else {
        return failure;
    };
    let context = match &failure.context {
        Some(context) => format!("Recovery={}; {context}", recovery.name()),
        None => format!("Recovery={}", recovery.name()),
    };
    failure.with_context(context)
}

/// Managed `RecoveryRequiredFailure`: the supervisor's observed cause, with
/// the worker's own reason in the context.
pub(crate) fn recovery_required(
    stage: &'static str,
    observed: Option<&Failure>,
    exit_code: i32,
    reported: Option<&Failure>,
    recovery: Option<Refusal>,
) -> Failure {
    let refusal = recovery.map_or_else(String::new, |recovery| {
        format!("Recovery={}; ", recovery.name())
    });
    failure(
        "ReconcileHooks",
        stage,
        "RecoveryRequired",
        observed.is_some_and(|observed| observed.may_have_submitted),
        observed.cloned(),
        Some(exit_code),
    )
    .with_context(refusal + &worker_summary(reported))
}

/// Managed `WorkerSummary`: the worker's reason ahead of its own context. A
/// native failure has no exception types. It needs no `LimitDetails`:
/// `Status::decode` reads names of at most 96 characters and a context of
/// at most 8192, managed's own limits, so the summary stays bounded.
pub(crate) fn worker_summary(reported: Option<&Failure>) -> String {
    let text = |value: Option<&str>| value.unwrap_or("None").to_owned();
    let native = first_native_error(reported)
        .map_or_else(|| "None".into(), |code| (code as i32).to_string());
    format!(
        "WorkerReason={}; WorkerStage={}; WorkerException=None; WorkerInnerException=None; WorkerNativeError={native}; WorkerMayHaveSubmitted={}; WorkerContext={}",
        text(reported.map(|failure| failure.reason.as_ref())),
        text(reported.map(|failure| failure.stage.as_ref())),
        match reported {
            None => "None",
            Some(failure) if failure.may_have_submitted => "True",
            Some(_) => "False",
        },
        text(reported.and_then(|failure| failure.context.as_deref())),
    )
}

/// Managed `FirstNativeError`: the first code in the cause chain, eight deep.
fn first_native_error(failure: Option<&Failure>) -> Option<u32> {
    let mut failure = failure;
    for _ in 0..8 {
        let current = failure?;
        if let Some(code) = current.native_error_code {
            return Some(code);
        }
        failure = current.cause.as_deref();
    }
    None
}

/// Managed `WithWorkerSummary`: a supervisor-observed failure without a
/// context gains the worker's reason.
pub(crate) fn with_worker_summary(observed: Failure, reported: Option<&Failure>) -> Failure {
    match reported {
        Some(reported) if observed.component == SUPERVISOR && observed.context.is_none() => {
            observed.with_context(worker_summary(Some(reported)))
        }
        _ => observed,
    }
}
