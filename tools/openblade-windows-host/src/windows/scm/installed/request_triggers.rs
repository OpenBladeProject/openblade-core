//! Request-driven reconciliation of saved intent (`service-profile-triggers-v1`):
//! managed `ReportApplicationContextAsync` and `UpdateProfilesAsync` apply
//! the saved intent through `ApplyFullTransitionAsync`.
//!
//! A pair owes a reconciliation from service start and after each change of
//! its active application or saved thermal intent (`Debt`). A report
//! reconciles while the pair owes one, and a save that changes the active
//! application's thermal intent reconciles at the changed classes. Every
//! reconciliation that reads firmware settles the debt, as managed attempts a
//! changed pair once, except a refusal that may clear by itself and
//! submitted nothing (`RETRIES`). Refusals before any step (unknown power,
//! no admission, a fenced store, a pending GPU clock confirmation) read no
//! firmware and leave the debt as it was; a step refused by saved intent
//! alone reads none either (`refused_by_saved_intent`).
//!
//! Each step runs under its own journal id (`step_request`), with every
//! per-write admission, `destination_holds` re-check, readback and
//! stop-on-ambiguity path of an explicit request. Nothing is stored and no
//! step is replayed: a fenced store stops the reconciliation. A step still
//! waiting on a transfer `RECONCILE_MARGIN` past the deadline is dropped as
//! an explicit request is at its own deadline, and the trigger answers.
//!
//! The low-power gate defers a reconciliation as managed
//! `ApplyFullTransitionAsync` does. Each write's own admission
//! (`WindowsGuard::authorize_for`, the gate's `epoch_for`) refuses a write
//! while the gate is set. The gate (`Runtime::gate`) is read before each
//! step, which stops that step itself, and after a trigger's or a step's
//! refusal, to give managed's reply and keep the debt owed without spending
//! a retry. A refused step is a deferral when the gate generation moved
//! during it, even if the gate cleared again. The lifecycle tick after the
//! boundary that clears the gate (`lifecycle`), or else the next report,
//! reconciles the debt.
use super::battery::step::BatteryStep;
use super::fan::FanRequest;
#[cfg(feature = "service-lighting-restore-v1")]
use super::lighting::{Drawn, LightingStep};
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
use super::one_shot::step as controls;
use super::profiles::Updated;
use super::*;
#[cfg(feature = "service-gpu-clock-tuning-v1")]
use crate::installed::readiness::mailbox_read::{GpuClockLane, GpuClockPublication};
use crate::installed::readiness::thermal_storage::ProfileSave;
use openblade_domain::profile_set::ProfileSet;
use tokio::time::timeout_at;

#[cfg(feature = "service-thermal-convergence-v1")]
#[path = "thermal_convergence_loop.rs"]
pub(super) mod convergence_loop;
#[cfg(feature = "service-fan-curve-v1")]
#[path = "fan_curve_loop.rs"]
pub(super) mod curve_loop;
#[path = "lifecycle_triggers.rs"]
pub(super) mod lifecycle;
#[cfg(feature = "service-thermal-convergence-v1")]
#[path = "thermal_reapply.rs"]
pub(super) mod reapply;

/// Managed `ReportApplicationContextAsync` (Blocked) for a reporter that no
/// longer controls the active local session.
pub(in super::super) const APPLICATION_SESSION_REQUIRED: &str =
    "Application context requires the active local Windows session.";
/// A trigger whose deadline passed while it waited for the mutation gate:
/// nothing was recorded, stored or submitted, so it may be sent again.
pub(super) const DEADLINE_PASSED: &str = "The request deadline passed before it was admitted; nothing was recorded, stored or submitted.";
const RECORDED: &str = "The active application profile was recorded.";
const RENEWED: &str = "The active application profile lease was renewed.";
const INACTIVE: &str = "No application profile is active.";
/// A reconciliation answered at its bound while a step had not finished.
pub(super) const UNFINISHED: &str = "The reconciliation did not finish within its budget.";
/// The same, when that step had journaled nothing that could be submitted.
pub(super) const UNFINISHED_UNSUBMITTED: &str =
    "The reconciliation did not finish within its budget; no thermal setter was submitted.";
/// A battery step dropped at the same bound with nothing journaled.
const UNFINISHED_BATTERY: &str = "The saved battery settings were not applied within the reconciliation's budget; no battery setter was submitted.";
/// A lighting step dropped at the same bound with nothing submitted.
#[cfg(feature = "service-lighting-restore-v1")]
const UNFINISHED_LIGHTING: &str =
    "The saved lighting was not applied in time; nothing was sent to the keyboard.";
/// A laptop-control step dropped at the same bound with nothing submitted.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
const UNFINISHED_CONTROLS: &str =
    "The saved laptop controls were not applied in time, so none of them was changed.";
/// A pair whose reconciliation was refused for a cause that may clear by
/// itself, before any submission (`Stepped::transient`), stays owed and is
/// retried on later reports, at most this many times: one change reads
/// firmware for at most three reconciliations. A renewal arrives every 5 s,
/// so an unbounded debt would read firmware, and draw transaction pairs, on
/// each one.
const RETRIES: u8 = 2;

/// The lifecycle a GPU clock step is admitted under
/// (`thermal_gpu::Boundary`): the gate's clear generation, which a
/// suspend and resume move, and the Windows power generation. Neither
/// admits anything; the lane only compares them with what it last saw.
#[cfg(feature = "service-gpu-clock-tuning-v1")]
fn gpu_boundary(
    low_power: &std::cell::OnceCell<LowPowerProbe>,
    power: &std::cell::OnceCell<PowerProbe>,
) -> super::thermal_gpu::Boundary {
    super::thermal_gpu::Boundary {
        gate: Gate::read(low_power).generation(),
        power: power.get().and_then(|read| read()),
        // The class the step resolves (`RequestPermit::prepare_gpu`); a
        // writer's fence resolves none, which keeps the class last seen.
        source: None,
    }
}

/// A trigger's admission before any firmware read or transaction pair
/// (`admit_trigger`).
enum TriggerAdmission {
    /// Control writes pause (`write_pause`): the one-shot record requires
    /// reconciliation, or the store is fenced by an earlier submission or a
    /// changed document. It names why.
    Fenced(String),
    /// Unclassified Windows power, nothing owed at a class it admits, or a
    /// refused fresh authorization: the owed classes it admits.
    Refused(Classes),
    /// The GPU clock lane holds an outstanding or uncertain submission
    /// (`Runtime::gpu_fenced`), for which managed's pending Performance
    /// confirmation blocks the transition before it reads anything.
    ThermalPending,
    /// The owed classes to reconcile.
    Admitted(Classes),
}

/// Managed applies only on classified power with a verified device and
/// writes not blocked (`ActivePowerSource`, `DeviceVerified`,
/// `WritesBlocked`, `pendingWriteConfirmations`, and
/// `RequiresReconciliation`, ServiceControlRuntime.cs 16870), which `pause`
/// carries (`write_pause`). Every write still passes
/// its own admission, and each step refuses an adapter its own reading
/// finds unclassified. A refusal here reads no firmware and leaves the debt
/// as it was. `gpu_fenced` is awaited last, so only a trigger admitted
/// otherwise reads the GPU clock lane.
async fn admit_trigger(
    pause: Option<String>,
    fresh: &dyn Fresh,
    owed: Classes,
    gpu_fenced: impl Future<Output = bool>,
) -> io::Result<TriggerAdmission> {
    let classes = owed.intersection(Classes::admitted(fresh));
    if let Some(pause) = pause {
        return Ok(TriggerAdmission::Fenced(pause));
    }
    fresh.verify_health()?;
    let admitted = !classes.is_empty() && fresh.authorize().is_some();
    fresh.verify_health()?;
    Ok(if !admitted {
        TriggerAdmission::Refused(classes)
    } else if gpu_fenced.await {
        TriggerAdmission::ThermalPending
    } else {
        TriggerAdmission::Admitted(classes)
    })
}
/// Managed `DeferLightingIntentForLowPower` (`ServiceControlRuntime.cs:19471`):
/// the message `ApplyFullTransitionAsync` is interrupted with, before any
/// device access, while the low-power gate is set (`:16360`).
pub(in super::super) const LOW_POWER_DEFERRED: &str =
    "Lighting intent was stored and will be applied after standby.";
/// Managed `ScopedThermalWriteBlockReason`'s low-power clause (`:15421`): a
/// step whose write admission refused it while the gate was set.
pub(in super::super) const LOW_POWER_STEP: &str =
    "The laptop entered a low-power transition before the thermal command was submitted.";
/// Managed `ScopedPerformanceWriteBlockReason`'s low-power clause (`:15375`):
/// the hardware result of an explicit performance request whose intent was
/// stored while the gate was set.
pub(in super::super) const LOW_POWER_PERFORMANCE: &str =
    "The laptop entered a low-power transition before the performance command was submitted.";
/// The battery class, the one class Windows alone establishes.
pub(super) const BATTERY: i32 = 1;

/// Why an explicit request stores no intent while the low-power gate is set
/// (`deferred_store_refusal`).
pub(super) enum DeferredRefusal {
    /// The storage admission refused: nothing is accepted.
    Admission,
    /// Windows reports AC or an unknown source. No admission reads the
    /// adapter while the gate is set, so the external class is unknown, and
    /// managed admits no unclassified external control in low power
    /// (`FreshUnclassifiedExternalControlIsAdmitted`): nothing is stored.
    Unclassified,
}
/// Whether an explicit request may store its intent while the low-power gate
/// is set, at the battery class: its fresh storage admission
/// (`Fresh::authorize_storage`) passes and Windows reports battery. Managed
/// `ResolveCurrentPowerSourceAsync` returns Battery from Windows alone,
/// without reading the adapter.
pub(super) fn deferred_store_refusal(fresh: &dyn Fresh) -> Option<DeferredRefusal> {
    if !fresh.authorize_storage() {
        Some(DeferredRefusal::Admission)
    } else if fresh.on_battery() != Some(true) {
        Some(DeferredRefusal::Unclassified)
    } else {
        None
    }
}

/// What an explicit request's low-power store reads and records: its
/// capture's storage and storage admission, the foreground it resolves the
/// profiles for, and the `(sid, session)` pair that then owes a
/// reconciliation (`Runtime::owe_stored_intent`).
pub(super) struct DeferredStore<'a> {
    pub(super) storage: &'a Storage,
    pub(super) fresh: &'a dyn Fresh,
    pub(super) application: &'a Foreground,
    pub(super) pair: (&'a str, u32),
}

/// Managed `AnyWritesAttempted` or `SubmissionPossible` for the step or
/// request `id`: a journal row of it that is not known unsubmitted, or a
/// fence that may hide a submission. A fence that provably reached none,
/// such as a changed override document, is not.
pub(super) fn submission_possible(storage: &Storage, id: &str) -> bool {
    storage.submission_possible()
        || (storage.last_request().as_deref() == Some(id)
            && storage.progress() != Some(Progress::KnownNotSubmitted as u8))
}

/// The low-power gate as an explicit request found it once it held its own
/// write authorization, after its capture (`Runtime::overtaken_by_gate`).
#[derive(Clone, Copy)]
pub(super) struct GateMark(Gate);

/// One reading of the low-power gate (`Runtime::gate`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// Clear at this gate generation. Every accepted boundary advances the
    /// generation, so a later reading that differs proves only that a
    /// boundary arrived in between: usually a suspend, possibly cleared
    /// again, but a new resume (`NEW_RESUME_TICKS` after the last boundary)
    /// moves it by two without setting the gate. Treating a step refused
    /// across that resume as a deferral is benign: nothing of it was
    /// submitted, and the debt stays owed for the next report.
    Clear(u64),
    /// Set, or the lifecycle is unreadable or exhausted.
    Low,
}

impl Gate {
    /// The lifecycle's low-power gate now (`Runtime::low_power`); set,
    /// unreadable or exhausted is `Low`. A composition that does not wire it
    /// reads clear.
    fn read(low_power: &std::cell::OnceCell<LowPowerProbe>) -> Self {
        match low_power.get().map(|read| read()) {
            None => Self::Clear(0),
            Some(Some(transition)) if !transition.suspending() => {
                Self::Clear(transition.generation)
            }
            Some(_) => Self::Low,
        }
    }

    /// The clear generation, or None in low power.
    #[cfg(feature = "service-gpu-clock-tuning-v1")]
    fn generation(self) -> Option<u64> {
        match self {
            Self::Clear(generation) => Some(generation),
            Self::Low => None,
        }
    }
}

/// The classified classes fresh Windows power admits before any adapter
/// reading: battery, or on AC the two classified external classes, which
/// only the step's own adapter reading tells apart. Unknown power admits
/// none, as managed applies nothing on an unknown source. The status base
/// cannot tell them apart either: it reports 3 for any power but battery.
fn reconcile_classes(fresh: &dyn Fresh) -> &'static [i32] {
    match fresh.on_battery() {
        Some(true) => &[1],
        Some(false) => &[0, 2],
        None => &[],
    }
}
impl Classes {
    const ALL: Self = Self(0b111);
    /// The classes fresh Windows power admits (`reconcile_classes`).
    pub(super) fn admitted(fresh: &dyn Fresh) -> Self {
        Self::of(reconcile_classes(fresh).iter().copied())
    }
    pub(super) fn of(classes: impl IntoIterator<Item = i32>) -> Self {
        Self(
            classes
                .into_iter()
                .filter(|class| (0..=2).contains(class))
                .fold(0, |mask, class| mask | (1 << class)),
        )
    }
    fn is_empty(self) -> bool {
        self.0 == 0
    }
    fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
    pub(super) fn iter(self) -> impl Iterator<Item = i32> {
        (0..=2).filter(move |&class| self.contains(class))
    }
}

/// What one `(sid, session)` pair owes (`Runtime::debts`). A pair without
/// an entry owes its startup reconciliation at every class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Debt {
    Settled,
    /// The saved intent at `classes` needs a reconciliation; `attempts`
    /// counts the transient refusals already spent on it (`RETRIES`).
    Owed {
        classes: Classes,
        attempts: u8,
    },
}
impl Debt {
    /// A new change at `classes`, with no attempt spent.
    fn owed(classes: Classes) -> Self {
        Self::Owed {
            classes,
            attempts: 0,
        }
    }
}

/// Where a user's startup reconciliation of performance and fans stands
/// (`Runtime::startup`; the battery and lighting steps keep their own,
/// `battery::step::Follow` and `LightingStep`), which
/// applies over confirmed drift as managed `ReconcileStartupProfileAsync`
/// does (`thermal_drift::Mode::Overwrite`). It is keyed on the SID, as
/// managed keys activation: the same user in a new session is not starting
/// again. Managed ends startup after one transition on classified power and
/// keeps it pending on unclassified power (`ReconcileStartupProfileCoreAsync`).
/// Native ends it once a starting reconciliation has compared a fresh reading
/// and a debt of that user then settles, or once a competing controller
/// drops a cause (`Runtime::drop_for_controller`). A debt that settles with
/// nothing compared, such as refusals on an adapter not classified yet or
/// saved intent that reads no firmware, leaves the user starting: its next
/// reconciliation still overwrites, instead of comparing an intent that
/// native never confirmed and pausing until an explicit request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Startup {
    /// A starting reconciliation compared a fresh reading
    /// (`thermal_drift::Transition::compared`).
    Compared,
    Ended,
}

/// Managed `ServiceTransitionApplicationOutcome.ToOperationResult`: Applied
/// (1) when fully applied, else Stored (0) when the trigger stored intent,
/// else Failed (3) when a setter may have been submitted, else Blocked (2).
pub(in super::super) fn operation_status(
    fully_applied: bool,
    intent_stored: bool,
    submitted: bool,
) -> u8 {
    if fully_applied {
        1
    } else if intent_stored {
        0
    } else if submitted {
        3
    } else {
        2
    }
}
/// Managed `DeviceSubsystemOrder.ForTransition`: fans go first only when the
/// confirmed fans are manual and the destination returns them to Automatic.
pub(in super::super) fn fans_first(confirmed_manual: bool, next_manual: bool) -> bool {
    confirmed_manual && !next_manual
}

/// One subsystem step of a reconciliation.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Step {
    Performance,
    Fans,
}
/// The subsystem a step of a reconciliation belongs to (`Ran`).
#[derive(Clone, Copy, Eq, PartialEq)]
enum Subsystem {
    Thermal(Step),
    Battery,
    #[cfg(feature = "service-lighting-restore-v1")]
    Lighting,
}
impl Subsystem {
    /// Managed `DeviceSubsystem`'s name in the diagnostic history.
    #[cfg(feature = "service-diagnostics-export-v1")]
    fn name(self) -> &'static str {
        match self {
            Self::Thermal(Step::Performance) => "Performance",
            Self::Thermal(Step::Fans) => "Fans",
            Self::Battery => "Battery",
            #[cfg(feature = "service-lighting-restore-v1")]
            Self::Lighting => "Lighting",
        }
    }
}
/// The journal id of one step of the trigger `request`. The journal keeps
/// one row chain per id, so the two steps of one trigger need distinct ids.
/// A step id is the first 16 bytes of SHA-256 over a fixed domain, the
/// lowercased trigger id and the step name, written as a GUID with version
/// 8 and the RFC 9562 variant: deterministic for its trigger, and distinct
/// from the version 4 ids managed clients send (`Guid.NewGuid`).
fn step_request(request: &str, step: Step) -> String {
    step_id(
        request,
        match step {
            Step::Performance => "performance",
            Step::Fans => "fans",
        },
    )
}
/// `step_request` for the step named `name`, such as a lifecycle HyperBoost
/// exit's (`hyperboost`).
pub(super) fn step_id(request: &str, name: &str) -> String {
    let digest = Sha256::digest(format!(
        "OpenBlade.ReconcileStep.v1\n{}\n{name}",
        request.to_ascii_lowercase()
    ));
    let mut id = [0u8; 16];
    id.copy_from_slice(&digest[..16]);
    id[6] = (id[6] & 0x0f) | 0x80;
    id[8] = (id[8] & 0x3f) | 0x80;
    let hex: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}
/// Whether `id` is a reconciliation step's journal id (`step_request`).
#[cfg(test)]
pub(in super::super) fn is_step_request(id: &str) -> bool {
    crate::service_frame::is_guid(id) && id.as_bytes()[14] == b'8' && id == id.to_ascii_lowercase()
}

/// One reconciliation of saved intent (`Runtime::reconcile_locked`): the
/// trigger's request, the user's store, the classes it applies at, and the
/// status the trigger was read against.
struct Reconcile<'a> {
    caller: Caller,
    sid: String,
    request: String,
    storage: &'a Storage,
    classes: Classes,
    deadline: Instant,
    status: Snapshot,
    // How the reconciliation treats confirmed drift, and whether it applies
    // a power change seen at a resume, whose firmware may still settle
    // (`thermal_drift`).
    mode: thermal_drift::Mode,
    resume: bool,
    // The user's own save, not a trigger that repeats by itself.
    #[cfg_attr(not(feature = "service-one-shot-laptop-controls-v1"), allow(dead_code))]
    explicit: bool,
    // A convergence attempt's scope: only its declared subsystems run, and
    // each write is admitted by its reservation (`convergence_loop`).
    #[cfg(feature = "service-thermal-convergence-v1")]
    scope: Option<Arc<dyn thermal_drift::Scope>>,
}
/// One step of a reconciliation that ran, or that the low-power gate stopped.
struct Ran {
    /// None for what managed counts as no subsystem: the battery boundary's
    /// HyperBoost exit and the laptop behavior. Readers go by it and not by
    /// the step's position, since a step that did not run leaves no gap.
    #[cfg_attr(
        not(any(
            feature = "service-thermal-convergence-v1",
            feature = "service-diagnostics-export-v1"
        )),
        allow(dead_code)
    )]
    subsystem: Option<Subsystem>,
    stepped: Stepped,
    /// Whether it may have submitted.
    possible: bool,
}
impl Ran {
    fn new(subsystem: Option<Subsystem>, stepped: Stepped, possible: bool) -> Self {
        Self {
            subsystem,
            stepped,
            possible,
        }
    }
    /// The step the low-power gate stopped. It submitted nothing and may run
    /// once the gate clears; it reports managed's per-write low-power refusal.
    fn deferred(subsystem: Option<Subsystem>) -> Self {
        let refused = Stepped::transient(Outcome::blocked(LOW_POWER_STEP));
        Self::new(subsystem, refused, false)
    }
}
/// How a step after the thermal ones ended (`Runtime::following_step`).
struct Followed {
    /// Its reply and whether it may have submitted; `None` when the low-power
    /// gate stopped it.
    step: Option<(Stepped, bool)>,
    /// It had not finished at the bound: its worker may still submit.
    unfinished: bool,
}
impl Followed {
    /// The step of `subsystem`, added to `steps`, or `stopped` when the gate
    /// stopped it.
    fn into_steps(
        self,
        subsystem: Option<Subsystem>,
        steps: &mut Vec<Ran>,
        stopped: &mut Option<Ran>,
    ) {
        match self.step {
            Some((stepped, possible)) => steps.push(Ran::new(subsystem, stepped, possible)),
            None => *stopped = Some(Ran::deferred(subsystem)),
        }
    }
}
/// What one reconciliation did, managed `ServiceTransitionApplicationOutcome`.
struct Reconciled {
    // Every step ran and each one that needed a change was confirmed
    // (`FullyApplied`).
    applied: bool,
    // A setter may have been submitted (`SubmissionPossible`,
    // `AnyConfirmedWrites`, `AnyWritesAttempted`).
    submitted: bool,
    // Every step found its class unchanged and wrote nothing.
    unchanged: bool,
    // Not applied, but each step that needed a change was confirmed or was
    // refused transiently (`Stepped::transient`) with nothing of it
    // journaled as possibly submitted, and the store is not fenced: running
    // the steps again replays no submission.
    retry: bool,
    // The low-power gate stopped a step before it started, or set during a
    // step that was then refused or not finished with nothing of it possibly
    // submitted, and the store is not fenced; no later step ran. The
    // deferred step runs once the gate clears, so the debt stays owed
    // whatever the earlier steps did, and a deferral spends no retry. A
    // relabelled step's own refusal is not reported for that reconciliation.
    deferred: bool,
    // The classes the readings of the steps that needed a change found.
    read: Classes,
    // A step had not finished at the bound (`RECONCILE_MARGIN`) and was not
    // a deferral: its worker may still submit.
    unfinished: bool,
    // The last step that needed a change was refused with nothing of it
    // possibly submitted, as managed's last attempt is KnownNotApplied
    // (`ThermalTransitionExecutor.Disposition`): the convergence loop's
    // Blocked.
    #[cfg(feature = "service-thermal-convergence-v1")]
    refused_last: bool,
    // Each thermal step that ran or was deferred, with its reply, in step
    // order (`reapply`).
    #[cfg(feature = "service-thermal-convergence-v1")]
    outcomes: Vec<(Step, Outcome)>,
    // The battery step's reply, or the low-power deferral that stopped it.
    #[cfg(feature = "service-thermal-convergence-v1")]
    battery: Option<Outcome>,
    message: String,
    snapshot: Option<Snapshot>,
}
impl Reconciled {
    /// The debt a report's reconciliation of `classes` leaves after
    /// `attempts` earlier transient refusals: settled, unless it may be
    /// retried and `RETRIES` allows another. A low-power deferral stays owed
    /// with the count kept, even after an earlier step that may not be
    /// retried, so renewals while the laptop sleeps never exhaust it and the
    /// deferred step is not dropped.
    fn after(&self, classes: Classes, attempts: u8) -> Debt {
        if self.deferred {
            Debt::Owed { classes, attempts }
        } else if self.retry && attempts < RETRIES {
            Debt::Owed {
                classes,
                attempts: attempts + 1,
            }
        } else {
            Debt::Settled
        }
    }
    /// A reconciliation that stopped at the battery boundary's HyperBoost
    /// exit, which did not settle: no other step runs, as managed's
    /// transition does not go on while owned HyperBoost has not left. A
    /// transient refusal with nothing possibly submitted may be retried; a
    /// possible submission fences the store and is never replayed.
    #[cfg(feature = "service-hyperboost-v1")]
    fn exit_unsettled(exit: hyperboost::LifecycleExit, storage: &Storage) -> Self {
        let stepped = exit.stepped;
        Self {
            applied: false,
            submitted: exit.possible,
            unchanged: false,
            retry: stepped.transient && !exit.possible && !storage.pending(),
            deferred: false,
            read: Classes::of(stepped.class),
            unfinished: exit.unfinished,
            #[cfg(feature = "service-thermal-convergence-v1")]
            refused_last: !exit.possible,
            #[cfg(feature = "service-thermal-convergence-v1")]
            outcomes: Vec::new(),
            #[cfg(feature = "service-thermal-convergence-v1")]
            battery: None,
            message: stepped.outcome.message,
            snapshot: stepped.snapshot,
        }
    }
    /// The attempts a save's retryable reconciliation spent: the save itself,
    /// unless the low-power gate deferred it.
    fn spent(&self) -> u8 {
        u8::from(!self.deferred)
    }
    /// Managed `ToOperationResult(intentStored)`, with the trigger's prefix.
    /// Managed waits for every step; native answers at its bound while a step
    /// may still be submitting, which is Failed even after a save, so the
    /// caller does not take the stored profiles for a settled hardware result.
    fn into_outcome(self, intent_stored: bool, prefix: &str) -> (Outcome, Option<Snapshot>) {
        let message = if self.message.is_empty() {
            prefix.to_owned()
        } else {
            format!("{prefix} {}", self.message)
        };
        let status = if self.unfinished && self.submitted {
            3
        } else {
            operation_status(self.applied, intent_stored, self.submitted)
        };
        (Outcome { status, message }, self.snapshot)
    }
}
/// One admitted profile save (`Runtime::save_profiles_locked`).
pub(super) struct Saving<'a> {
    pub(super) mailbox: &'a MailboxSource,
    pub(super) caller: Caller,
    pub(super) sid: String,
    pub(super) request: String,
    pub(super) storage: &'a Storage,
    pub(super) fresh: Arc<dyn Fresh>,
    pub(super) profiles: &'a ProfileSet,
    pub(super) deadline: Instant,
    pub(super) status: Snapshot,
}

impl Runtime {
    /// Managed `ReportApplicationContextAsync` for one admitted report, under
    /// the mutation gate. The report selects the active application pair once
    /// (`Storage::select_application`); a changed pair owes a reconciliation,
    /// and a pair that owes one reconciles (`reconcile_locked`).
    // Every caller, including the shared mutation tests, passes the admitted request fields individually.
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) async fn application(
        &self,
        mailbox: MailboxSource,
        caller: Caller,
        sid: String,
        request: String,
        instance: String,
        sequence: i64,
        path: Option<String>,
        deadline: Instant,
        status: Snapshot,
    ) -> io::Result<(Outcome, Option<Snapshot>)> {
        let stored = |message: &str| {
            Ok((
                Outcome {
                    status: 0,
                    message: message.into(),
                },
                None,
            ))
        };
        if caller.logon != Logon::Interactive || caller.control_session != Some(caller.session) {
            return Ok((Outcome::blocked(APPLICATION_SESSION_REQUIRED), None));
        }
        let Some(pid) = caller.pid else {
            return Ok((Outcome::blocked("Application context was rejected."), None));
        };
        if sequence <= 0
            || !crate::service_frame::is_guid(&instance)
            || path
                .as_ref()
                .is_some_and(|p| !super::super::thermal_storage::valid_application_path(p))
        {
            return Ok((Outcome::blocked("Application context was rejected."), None));
        }
        #[cfg(test)]
        self.entered.set(self.entered.get() + 1);
        // One mutation at a time, as managed's operation gate allows.
        let _serial = self.gate.lock().await;
        verify_retained_failure(&self.fatal)?;
        if let Some(old) = self.application.borrow().as_ref().filter(|old| {
            old.sid == sid
                && old.session == caller.session
                && old.instance.eq_ignore_ascii_case(&instance)
        }) {
            if old.pid != pid {
                return Ok((
                    Outcome::blocked("Application context belongs to another reporter."),
                    None,
                ));
            }
            if sequence <= old.sequence {
                return stored("A stale application context was ignored.");
            }
        }
        // The reconciliation after the record is bounded by its steps' own
        // pace (`readiness::reconciles`); the record itself is not late.
        if Instant::now() >= deadline {
            return Ok((Outcome::blocked(DEADLINE_PASSED), None));
        }
        // The lease bounds the pair: an expired one is no longer active.
        let prior = self.foreground(&sid, caller.session);
        // The sequence is accepted before the profiles are read, as managed
        // accepts it before `SetApplicationContext`; a read that fails keeps
        // the pair already selected.
        let record = |foreground: Foreground| {
            *self.application.borrow_mut() = Some(Application {
                sid: sid.clone(),
                session: caller.session,
                pid,
                instance: instance.clone(),
                sequence,
                foreground,
                expires: Instant::now() + super::APPLICATION_LEASE,
            });
        };
        let MailboxSource::Reader(reader) = &mailbox else {
            record(prior);
            return Ok((
                Outcome::blocked("Authenticated thermal custody is unavailable."),
                None,
            ));
        };
        reader.custody().verify_integrity()?;
        // In low power a storage capture records the pair; its refused write
        // admission below then takes the deferral.
        let captured = self.capture_intent(&sid, caller.session, reader.custody());
        let selected = captured.and_then(|(storage, fresh)| {
            let (next, changed) = storage.select_application(&prior, path.as_deref())?;
            Ok((storage, fresh, next, changed))
        });
        let (storage, fresh, next, changed) = match selected {
            Ok(value) => value,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => {
                record(prior);
                if is_competing_controller(&error) {
                    self.drop_for_controller(&sid, caller.session, &error);
                }
                return Ok((
                    Outcome::blocked(format!(
                        "Saved configuration or the current session is unavailable: {error}"
                    )),
                    None,
                ));
            }
        };
        let active = next.active_id().is_some();
        record(next);
        // Managed pauses an armed automatic Fan Stop when the active
        // application changes (`ReportApplicationContextAsync`,
        // ServiceControlRuntime.cs 2307).
        #[cfg(feature = "service-fan-stop-v1")]
        if changed {
            self.fan_stop_boundary(openblade_domain::fan_stop::eligibility::Boundary::Mode);
        }
        let key = (sid.clone(), caller.session);
        let idle = if active { RENEWED } else { INACTIVE };
        // Managed publishes the new application's desired state before its
        // transition reads the prior one, so its own preset under the old
        // application reads as drift and pauses the change. Native compares
        // with OpenBlade's own confirmed state as well, as managed's resolver
        // intends (`thermal_drift::Mode`).
        let mode = thermal_drift::Mode::WithPrior;
        // A changed pair owes a new reconciliation at every class.
        let debt = if changed {
            Debt::owed(Classes::ALL)
        } else {
            self.debt(&key)
        };
        self.owe(key.clone(), debt);
        let Debt::Owed {
            classes: owed,
            attempts,
        } = debt
        else {
            return stored(idle);
        };
        let unapplied = if changed { RECORDED } else { idle };
        // Managed releases an owned Fan Stop before the transition's first
        // write (ServiceControlRuntime.cs 16861).
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if let Some(refused) = self.release_fan_stop_for_write(reader, deadline).await {
            return Ok((
                Outcome::blocked(format!("{unapplied} {}", refused.message)),
                None,
            ));
        }
        let admission = admit_trigger(
            write_pause(reader, &storage)?,
            fresh.as_ref(),
            owed,
            self.gpu_fenced(deadline),
        )
        .await?;
        let classes = match admission {
            // A paused write, such as a store fenced by an override document
            // changed outside the Service, names its reconciliation before
            // any submission.
            TriggerAdmission::Fenced(pause) => {
                return Ok((Outcome::blocked(format!("{unapplied} {pause}")), None));
            }
            TriggerAdmission::Refused(classes) => {
                // Managed checks the gate inside `ApplyFullTransitionAsync`,
                // which only a changed pair on classified power reaches; it
                // defers before any device access and replies Blocked. The
                // debt is kept as it was for the next report after the gate
                // clears.
                if changed && !classes.is_empty() && self.gate() == Gate::Low {
                    return Ok((
                        Outcome::blocked(format!("{RECORDED} {LOW_POWER_DEFERRED}")),
                        None,
                    ));
                }
                return stored(unapplied);
            }
            // Managed keeps the transition for after the confirmation
            // resolves: the debt is kept as it was for the next report, which
            // runs it once a read resolves the GPU clock management.
            TriggerAdmission::ThermalPending => {
                return Ok((
                    Outcome::blocked(format!("{unapplied} {PENDING_OTHER}")),
                    None,
                ));
            }
            TriggerAdmission::Admitted(classes) => classes,
        };
        let reconciled = self
            .reconcile_locked(
                &mailbox,
                Reconcile {
                    caller,
                    sid,
                    request,
                    storage: &storage,
                    classes,
                    deadline,
                    status,
                    mode,
                    resume: false,
                    explicit: false,
                    #[cfg(feature = "service-thermal-convergence-v1")]
                    scope: None,
                },
            )
            .await?;
        let debt = reconciled.after(owed, attempts);
        #[cfg(feature = "service-power-observation-v1")]
        self.applied_power(owed, debt, reconciled.unchanged, &storage)?;
        self.owe(key, debt);
        if reconciled.unchanged {
            return stored(unapplied);
        }
        Ok(reconciled.into_outcome(false, RECORDED))
    }

    /// Managed `UpdateProfilesAsync` from its store, under the held gate:
    /// the save is stored, and when an application profile was active before
    /// it and the save changes that application's applied intent at a class
    /// fresh Windows power admits (`SaveIntent::applied_changed`), the saved
    /// intent is applied at those classes (`reconcile_locked`).
    pub(super) async fn save_profiles_locked(&self, saving: Saving<'_>) -> io::Result<Updated> {
        let Saving {
            mailbox,
            caller,
            sid,
            request,
            storage,
            fresh,
            profiles,
            deadline,
            status,
        } = saving;
        if Instant::now() >= deadline {
            return Ok(Updated::refused(Outcome::blocked(DEADLINE_PASSED)));
        }
        // The terms managed compares at its active power source. Native learns
        // the external class only from the step's own adapter reading, so
        // each class fresh Windows power admits is compared: a step whose
        // reading finds a class the save did not change writes nothing.
        // Managed applies only on classified power, so unknown power compares
        // nothing. A store that cannot be read now applies nothing after the
        // save.
        let classes = reconcile_classes(fresh.as_ref());
        let foreground = self.foreground(&sid, caller.session);
        let intents = |foreground: &Foreground| {
            classes
                .iter()
                .map(|&class| storage.save_intent(foreground, class))
                .collect::<io::Result<Vec<_>>>()
        };
        let prior = if !classes.is_empty() && foreground.active_id().is_some() {
            match intents(&foreground) {
                Ok(prior) => Some(prior),
                Err(error) if is_fatal_admission(&error) => return Err(error),
                Err(_) => None,
            }
        } else {
            None
        };
        // Measured against this user's status, without anything another's
        // projection left in it.
        match storage.save_profiles(profiles, &status.project_private(Some(&sid)))? {
            ProfileSave::Stored => self.record_stored_profiles(),
            // Managed `Failed`.
            ProfileSave::Rejected(message) => {
                return Ok(Updated::refused(Outcome { status: 3, message }));
            }
            ProfileSave::Blocked(message) => {
                return Ok(Updated::refused(Outcome::blocked(message)));
            }
        }
        let stored = || Ok(Updated::plain());
        // Managed `ProfileAutomationState.UpdateProfiles`: the active pair
        // survives only while its rule still holds its path. The save
        // committed, so a read that fails now leaves the stored reply.
        let next = match storage
            .retire_battery_overrides()
            .and_then(|()| storage.retain_application(&foreground))
        {
            Ok(next) => next,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => return stored(),
        };
        if let Some(application) = self
            .application
            .borrow_mut()
            .as_mut()
            .filter(|a| a.sid == sid && a.session == caller.session)
        {
            application.foreground = next.clone();
        }
        // Managed pauses an armed automatic Fan Stop when the save changes
        // the intent of the application active before it
        // (`activeApplicationIntentChanged`, ServiceControlRuntime.cs
        // 2177-2215): its id, or its intent at a class compared here.
        #[cfg(feature = "service-fan-stop-v1")]
        let pause = |intent_changed: bool| {
            if foreground.active_id().is_some()
                && (intent_changed || next.active_id() != foreground.active_id())
            {
                self.fan_stop_boundary(openblade_domain::fan_stop::eligibility::Boundary::Mode);
            }
        };
        let Some(prior) = prior else {
            #[cfg(feature = "service-fan-stop-v1")]
            pause(false);
            return stored();
        };
        let after = match intents(&next) {
            Ok(after) => after,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => Vec::new(),
        };
        #[cfg(feature = "service-fan-stop-v1")]
        pause(
            prior
                .iter()
                .zip(&after)
                .any(|(prior, after)| prior.changed(after)),
        );
        let changed = Classes::of(
            classes
                .iter()
                .zip(prior.iter().zip(&after))
                .filter(|(_, (prior, after))| prior.applied_changed(after))
                .map(|(&class, _)| class),
        );
        if changed.is_empty() {
            return stored();
        }
        let key = (sid.clone(), caller.session);
        // As a report's: managed `UpdateProfilesAsync` also publishes the
        // saved set before its transition reads the prior desired state.
        let mode = thermal_drift::Mode::WithPrior;
        let prior = self.debt(&key);
        // The save's change, with what the pair owed before it.
        let combined = match prior {
            Debt::Owed { classes, .. } => classes.union(changed),
            Debt::Settled => changed,
        };
        self.owe(key.clone(), Debt::owed(combined));
        // Managed also needs a verified device with writes not blocked; every
        // write still passes its own admission. A refusal here reads no
        // firmware and leaves the change owed to the next report.
        fresh.verify_health()?;
        let pending = storage.pending();
        let admitted = !pending && fresh.authorize().is_some();
        fresh.verify_health()?;
        if !admitted {
            // Managed `ApplyFullTransitionAsync` defers in low power after its
            // pending-reconciliation check; the save is Stored either way.
            if !pending && self.gate() == Gate::Low {
                return Ok(Updated::carrying(
                    Outcome {
                        status: 0,
                        message: format!("Profiles were stored. {LOW_POWER_DEFERRED}"),
                    },
                    None,
                ));
            }
            return stored();
        }
        // A pending GPU clock confirmation runs nothing either: the change
        // stays owed to the report after a read resolves it
        // (`TriggerAdmission::ThermalPending`).
        if self.gpu_fenced(deadline).await {
            return Ok(Updated::carrying(
                Outcome {
                    status: 0,
                    message: format!("Profiles were stored. {PENDING_OTHER}"),
                },
                None,
            ));
        }
        let reconciled = self
            .reconcile_locked(
                mailbox,
                Reconcile {
                    caller,
                    sid,
                    request,
                    storage,
                    classes: changed,
                    deadline,
                    status,
                    mode,
                    resume: false,
                    explicit: true,
                    #[cfg(feature = "service-thermal-convergence-v1")]
                    scope: None,
                },
            )
            .await?;
        let debt = if reconciled.unchanged {
            // The adapter reports a class the save did not change: managed
            // compares there and applies nothing, and what the pair owed
            // before the save is left as it was.
            prior
        } else if reconciled.retry || reconciled.deferred {
            // The save was the first attempt, unless the gate deferred it;
            // later reports retry. A deferral stays owed even after an
            // earlier step that may not be retried (`Reconciled::after`).
            Debt::Owed {
                classes: combined,
                attempts: reconciled.spent(),
            }
        } else {
            match prior {
                // A debt owed before the save is settled only by a
                // reconciliation whose reading found one of its classes:
                // the steps there apply the whole saved intent of that class.
                Debt::Owed { classes, .. } if reconciled.read.intersection(classes).is_empty() => {
                    prior
                }
                _ => Debt::Settled,
            }
        };
        self.owe(key, debt);
        if reconciled.unchanged {
            return stored();
        }
        let (outcome, snapshot) = reconciled.into_outcome(true, "Profiles were stored.");
        Ok(Updated::carrying(outcome, snapshot))
    }

    /// Managed `ApplyFullTransitionAsync` for performance, fans and the battery
    /// policy, under the held gate: the saved intent of `step.sid` is applied
    /// at `step.classes` without storing any. Fans go first when the confirmed
    /// fans are manual and every class returns them to Automatic
    /// (`DeviceSubsystemOrder.ForTransition`); that return carries the saved
    /// preset in the same pair (`FanPermit`). Otherwise performance goes first,
    /// and the battery step (`battery_step`), then the lighting step
    /// (`lighting_step`, with the restore slice) and then the laptop-control
    /// step (`controls_step`, with the one-shot slice) follow both. Every step runs
    /// unless the store becomes fenced, which stops the reconciliation; a
    /// failed step is recorded by its own permit and never replayed.
    async fn reconcile_locked(
        &self,
        mailbox: &MailboxSource,
        step: Reconcile<'_>,
    ) -> io::Result<Reconciled> {
        let Reconcile {
            caller,
            sid,
            request,
            storage,
            classes,
            deadline,
            status,
            mode,
            resume,
            explicit,
            #[cfg(feature = "service-thermal-convergence-v1")]
            scope,
        } = step;
        #[cfg(not(feature = "service-one-shot-laptop-controls-v1"))]
        let _ = explicit;
        // What the device left unanswered before the first step.
        #[cfg(feature = "service-one-shot-laptop-controls-v1")]
        let unanswered = mailbox.unanswered_jobs();
        // One drift decision for both steps, from the first step's own
        // fresh reading (`thermal_drift::Transition`). The user's startup
        // reconciliation applies over drift, whatever its cause; any resume
        // hold is stamped on this runtime's clock, which the status reading
        // that settles it reads too. The battery and lighting steps decide
        // from their own startups (`Started`), so they take the cause's own mode.
        let starting = self.starting(&sid);
        let caused = mode;
        let mode = if starting {
            thermal_drift::Mode::Overwrite
        } else {
            mode
        };
        let transition =
            thermal_drift::Transition::new(self.drift.clone(), mode, resume, Instant::now());
        // A scoped attempt runs only the subsystems it declared, so it never
        // runs the battery boundary's HyperBoost exit.
        #[cfg(feature = "service-thermal-convergence-v1")]
        let scoped = scope.is_some();
        #[cfg(not(feature = "service-thermal-convergence-v1"))]
        let scoped = false;
        #[cfg(feature = "service-thermal-convergence-v1")]
        let transition = transition.scoped(scope);
        let transition = Arc::new(transition);
        // The confirmed fans are the retained thermal observation's: the
        // published status is rebuilt from observed metadata and carries no
        // firmware fans. An owned fan change not yet handed back is manual
        // firmware fans this Service set, which the performance step would
        // refuse to write under, whatever that observation last saw.
        let manual = mailbox.confirmed_manual_fans() || storage.outstanding_fan();
        let order = if manual
            && match self.next_manual(storage, &sid, caller.session, classes) {
                Ok(next_manual) => fans_first(true, next_manual),
                Err(error) if is_fatal_admission(&error) => return Err(error),
                // The steps read the same store and report its failure.
                Err(_) => false,
            } {
            [Step::Fans, Step::Performance]
        } else {
            [Step::Performance, Step::Fans]
        };
        // A scoped attempt runs only the subsystems it declared.
        let order: Vec<Step> = order
            .into_iter()
            .filter(|kind| transition.declares(*kind == Step::Fans))
            .collect();
        // The trigger answers by this bound even when a step's transfer has
        // not retired (`RECONCILE_MARGIN`).
        let bound = deadline + crate::service_frame::RECONCILE_MARGIN;
        let mut steps: Vec<Ran> = Vec::with_capacity(order.len());
        let mut unfinished = false;
        // The step the low-power gate stopped.
        let mut stopped: Option<Ran> = None;
        // Managed `ApplyFullTransitionAsync` on Battery with owned HyperBoost
        // (`pendingOwnedHyperBoostPowerBoundaryExit`): the exit runs first,
        // from a fresh reading, and the transition goes on only once it
        // settled (`ExitOwnedHyperBoostForPowerSourceTransitionAsync`). The
        // battery class is the one Windows alone establishes, so `classes`
        // holds it exactly when fresh Windows power reports battery.
        #[cfg(feature = "service-hyperboost-v1")]
        let boundary = if !scoped
            && classes.contains(BATTERY)
            && !storage.pending()
            && self.gate() != Gate::Low
        {
            self.exit_owned_hyperboost_locked(
                mailbox,
                hyperboost::Exit {
                    caller,
                    sid: &sid,
                    request: &request,
                    storage,
                    deadline,
                    bound,
                    status: status.clone(),
                },
            )
            .await?
        } else {
            None
        };
        #[cfg(feature = "service-hyperboost-v1")]
        let boundary = match boundary {
            Some(exit) if !exit.settled => {
                return Ok(Reconciled::exit_unsettled(exit, storage));
            }
            boundary => boundary,
        };
        for &kind in &order {
            let subsystem = Some(Subsystem::Thermal(kind));
            if storage.pending() {
                break;
            }
            // Before the step's capture, firmware read or transaction pair,
            // as managed reads the gate before a transition touches the
            // device: a suspend after the previous step stops this one. This
            // check is the refusal itself; nothing of the step ran.
            let before = self.gate();
            if before == Gate::Low {
                stopped = Some(Ran::deferred(subsystem));
                break;
            }
            let epoch = self.admission_epoch();
            let id = step_request(&request, kind);
            let step = async {
                match kind {
                    Step::Performance => {
                        self.apply_locked(
                            mailbox.clone(),
                            ThermalStep {
                                caller,
                                sid: sid.clone(),
                                request: id.clone(),
                                value: None,
                                reconcile: Some(classes),
                                transition: Some(transition.clone()),
                                #[cfg(feature = "service-performance-shortcut-v1")]
                                shortcut: None,
                                #[cfg(feature = "service-hyperboost-v1")]
                                hyperboost: None,
                                #[cfg(feature = "service-gpu-clock-tuning-v1")]
                                gpu_clock: None,
                                deadline,
                                status: status.clone(),
                            },
                        )
                        .await
                    }
                    Step::Fans => {
                        self.apply_fan_locked(
                            mailbox.clone(),
                            FanRequest {
                                caller,
                                sid: sid.clone(),
                                request: id.clone(),
                                value: None,
                                settings: None,
                                deadline,
                                status: status.clone(),
                                #[cfg(feature = "service-fan-curve-v1")]
                                curve: None,
                                transition: Some(transition.clone()),
                            },
                            super::fan::FanStep::Reconcile(classes),
                        )
                        .await
                    }
                }
            };
            // At the bound the step is dropped exactly as `serve_mutation`
            // drops an explicit request at its deadline: the Reader keeps the
            // worker and permit it registered, so every later mutation first
            // waits for that worker's own retirement and then settles the
            // permit (`ReadSource::drain_mutation`), and a journal row past
            // its intent stays unsettled, fencing the store. No later request
            // can submit while this worker still might.
            let stepped = timeout_at(bound, step).await;
            // Managed `AnyWritesAttempted` or `SubmissionPossible`: a journal
            // row of this step that is not known unsubmitted, or a fence that
            // may hide a submission. A fence that provably reached none, such
            // as a changed override document, is Blocked.
            let possible = submission_possible(storage, &id);
            match stepped {
                Ok(stepped) => {
                    let mut stepped = stepped?;
                    // The drift decision excluded both thermal subsystems
                    // before any write: the other step does not run, and
                    // replies as managed's excluded subsystem does. Nothing
                    // is owed for later (managed attempts a transition once).
                    if stepped.excluded {
                        let class = stepped.class;
                        let rest = steps.len() + 1;
                        steps.push(Ran::new(subsystem, stepped, possible));
                        if let Some(exclusion) = transition.exclusion() {
                            for kind in &order[rest..] {
                                let message = exclusion.message(match kind {
                                    Step::Performance => "Performance",
                                    Step::Fans => "Fans",
                                });
                                steps.push(Ran::new(
                                    Some(Subsystem::Thermal(*kind)),
                                    Stepped {
                                        class,
                                        excluded: true,
                                        ..Stepped::new(Outcome::blocked(message), None)
                                    },
                                    false,
                                ));
                            }
                        }
                        break;
                    }
                    // A refusal by the step's own admission: its capture, its
                    // authorization before any firmware read or pair, or a
                    // write's authorization at submission (`epoch_for`).
                    // When the gate set at any time during the step, even if
                    // it cleared again, that refusal is the deferral. A step
                    // that may have submitted, found its class unchanged or
                    // fenced the store keeps its own result, since nothing
                    // of it is replayed.
                    if stepped.outcome.status == 2
                        && !stepped.unchanged
                        && !possible
                        && !storage.pending()
                        && self.gate() != before
                    {
                        stopped = Some(Ran::deferred(subsystem));
                        break;
                    }
                    // A refusal by a fence that left the gate generation in
                    // place, such as a repeated resume or a power-status
                    // change during the step, lost the step's admission with
                    // nothing submitted. It is no deferral, since the gate
                    // never set, but the cause clears by itself: the debt
                    // stays owed with a retry spent. A lifecycle attempt is
                    // retried by the tick once the write epoch has moved
                    // (`triggers::lifecycle`); otherwise the next report
                    // applies it under fresh admission.
                    if stepped.outcome.status == 2
                        && !stepped.unchanged
                        && !possible
                        && !storage.pending()
                        && epoch.is_some()
                        && self.admission_epoch() != epoch
                    {
                        stepped.transient = true;
                    }
                    steps.push(Ran::new(subsystem, stepped, possible));
                }
                Err(_) => {
                    // A step the gate interrupted that cannot have submitted
                    // anything is a deferral, as a refused one is: it spends
                    // no retry, and it replies as the pre-step deferral does,
                    // not as an unfinished step that may still submit.
                    if !possible && !storage.pending() && self.gate() != before {
                        stopped = Some(Ran::deferred(subsystem));
                        break;
                    }
                    unfinished = true;
                    let stepped = if possible {
                        let reason = if storage.pending() {
                            storage.pending_reason()?
                        } else {
                            ""
                        };
                        Stepped::new(
                            Outcome {
                                status: 3,
                                message: format!("{UNFINISHED} {reason}").trim_end().to_owned(),
                            },
                            None,
                        )
                    } else {
                        Stepped::transient(Outcome::blocked(UNFINISHED_UNSUBMITTED))
                    };
                    steps.push(Ran::new(subsystem, stepped, possible));
                    break;
                }
            }
        }
        // Managed `DeviceSubsystemOrder`: the battery policy follows the
        // thermal subsystems, whatever their own drift excluded. A fenced
        // store, an unfinished step or low power stops it with the rest.
        let thermal = steps.len();
        let declared = transition.declares_battery();
        let battery = declared && !unfinished && stopped.is_none() && !storage.pending();
        if battery {
            let followed = self
                .battery_step(
                    mailbox,
                    storage,
                    bound,
                    BatteryStep {
                        caller,
                        sid: sid.clone(),
                        request: step_id(&request, "battery"),
                        classes,
                        mode: caused,
                        deadline,
                    },
                )
                .await?;
            unfinished = followed.unfinished;
            followed.into_steps(Some(Subsystem::Battery), &mut steps, &mut stopped);
        }
        // Managed's transition applies the lighting last. It depends on
        // nothing the battery step wrote, but a fenced store stops it too. A
        // scoped attempt never declares it.
        #[cfg(feature = "service-lighting-restore-v1")]
        let lighting = battery && !scoped && !unfinished && stopped.is_none() && !storage.pending();
        #[cfg(feature = "service-lighting-restore-v1")]
        let drawn = Drawn::default();
        #[cfg(feature = "service-lighting-restore-v1")]
        if lighting {
            let step = LightingStep {
                sid: sid.clone(),
                session: caller.session,
                classes,
                mode: caused,
                deadline,
            };
            let followed = self
                .lighting_step(mailbox, storage, bound, step, &drawn)
                .await?;
            unfinished = followed.unfinished;
            followed.into_steps(Some(Subsystem::Lighting), &mut steps, &mut stopped);
        }
        #[cfg(not(feature = "service-lighting-restore-v1"))]
        let lighting = battery;
        // Managed applies the profile's laptop behavior once its transition
        // is done, and only if every step before it ended safely. A step the
        // bound cut leaves no time for it.
        #[cfg(feature = "service-one-shot-laptop-controls-v1")]
        let written = controls::Written::default();
        #[cfg(feature = "service-one-shot-laptop-controls-v1")]
        if !scoped
            && !unfinished
            && stopped.is_none()
            && let MailboxSource::Reader(reader) = mailbox
        {
            // Managed's aggregate read ends with `DeviceAccessFailed` at the
            // first getter without an answer, and with it the transition.
            let answered = mailbox.unanswered_jobs() == unanswered;
            let safe = answered
                && steps
                    .iter()
                    .all(|r| r.stepped.outcome.status == 1 || !r.possible);
            // Managed's status blocks writes for as long as a lighting write
            // is unconfirmed (17178-17185).
            #[cfg(feature = "service-lighting-restore-v1")]
            let safe = safe && !self.lighting_unconfirmed();
            // The class the last step that read one found. A device that did
            // not answer may have left none: the reply then still says that a
            // control saved for a class of this trigger was left alone.
            let class = steps.iter().rev().find_map(|r| r.stepped.class);
            let sources: Vec<i32> = match class {
                Some(class) => vec![class],
                None if !answered => (0..=2).filter(|class| classes.contains(*class)).collect(),
                None => Vec::new(),
            };
            // The status a step's own reading confirmed, or else the
            // trigger's: its record says which controls the laptop has.
            let status = steps
                .iter()
                .rev()
                .find_map(|r| r.stepped.snapshot.as_ref())
                .unwrap_or(&status);
            let wanted = if sources.is_empty() {
                Ok(Vec::new())
            } else {
                storage
                    .profile_layer(&self.foreground(&sid, caller.session))
                    .and_then(|layer| {
                        for source in &sources {
                            let wanted = layer.at(*source)?.map_or_else(Vec::new, |resolved| {
                                controls::wanted(&resolved.laptop_behavior, status)
                            });
                            if !wanted.is_empty() {
                                return Ok(wanted);
                            }
                        }
                        Ok(Vec::new())
                    })
            };
            match (wanted, class) {
                (Ok(wanted), _) if wanted.is_empty() => {}
                (Ok(wanted), Some(class)) if safe => {
                    let step = controls::ControlsStep {
                        sid: sid.clone(),
                        session: caller.session,
                        class,
                        wanted,
                        status: status.clone(),
                        explicit,
                        deadline,
                    };
                    let followed = self
                        .following_step(
                            storage,
                            bound,
                            self.follow_controls(reader, step, &written),
                            || written.uncertain.get(),
                            UNFINISHED_CONTROLS,
                        )
                        .await?;
                    unfinished = followed.unfinished;
                    followed.into_steps(None, &mut steps, &mut stopped);
                }
                (Ok(_), class) => {
                    steps.push(Ran::new(None, controls::unsafe_predecessor(class), false));
                }
                (Err(error), _) if is_fatal_admission(&error) => return Err(error),
                // In a thermal step's words, so one cause of both is said once.
                (Err(error), _) => steps.push(Ran::new(
                    None,
                    Stepped::transient(Outcome::blocked(format!(
                        "Saved thermal configuration or fresh admission is unavailable: {error}"
                    ))),
                    false,
                )),
            }
        }
        // A starting reconciliation that compared a reading ends startup
        // once the debt it runs for settles (`Runtime::owe`).
        if starting && transition.compared() {
            self.startup
                .borrow_mut()
                .entry(sid)
                .or_insert(Startup::Compared);
        }
        // A deferred step did not run, so the reconciliation did not run
        // every step.
        let deferred = stopped.is_some();
        steps.extend(stopped);
        // A settled boundary exit counts as a step that ran before the
        // others: one that wrote needed a change and was confirmed, and one
        // that settled read-only changed nothing (`Stepped::unchanged`).
        #[cfg(feature = "service-hyperboost-v1")]
        let exit = boundary.map(|exit| Ran::new(None, exit.stepped, exit.possible));
        #[cfg(not(feature = "service-hyperboost-v1"))]
        let exit: Option<Ran> = None;
        #[cfg(test)]
        self.step_replies
            .replace(steps.iter().map(|r| r.stepped.outcome.clone()).collect());
        let ran = !unfinished
            && !deferred
            && thermal == order.len()
            && battery == declared
            && (lighting || scoped);
        // How many of the steps below come before the battery step and those
        // after it.
        let thermal = thermal + usize::from(exit.is_some());
        let steps: Vec<Ran> = exit.into_iter().chain(steps).collect();
        let submitted = steps.iter().any(|r| r.possible);
        // A confirmed laptop control is submitted too, but its step may still
        // be retried: the next reading finds it equal.
        #[cfg(feature = "service-one-shot-laptop-controls-v1")]
        let submitted = submitted || written.confirmed.get();
        let unchanged = ran && steps.iter().all(|r| r.stepped.unchanged);
        // A step whose class did not change needed nothing; every other step
        // must be confirmed.
        let needed: Vec<&Ran> = steps.iter().filter(|r| !r.stepped.unchanged).collect();
        let applied =
            ran && !needed.is_empty() && needed.iter().all(|r| r.stepped.outcome.status == 1);
        // The steps after the thermal ones decide afresh from their own reading,
        // so a lasting refusal of theirs, such as a policy changed outside
        // OpenBlade, never holds back a thermal retry; and their own retry
        // replays no step that may have submitted without confirmation.
        let owed = |r: &Ran| r.stepped.transient && !r.possible;
        let ready = |r: &Ran| r.stepped.outcome.status == 1 || r.stepped.unchanged || owed(r);
        let (before, after) = steps.split_at(thermal.min(steps.len()));
        let retry = !applied
            && !needed.is_empty()
            && !storage.pending()
            && (before.iter().all(ready) && before.iter().any(owed)
                || after.iter().any(owed)
                    && steps
                        .iter()
                        .all(|r| r.stepped.outcome.status == 1 || !r.possible));
        let read = Classes::of(needed.iter().filter_map(|r| r.stepped.class));
        #[cfg(feature = "service-thermal-convergence-v1")]
        let refused_last = needed
            .last()
            .is_some_and(|r| r.stepped.outcome.status != 1 && !r.possible);
        // Both steps can refuse for one cause, which is said once.
        let mut said: Vec<&str> = Vec::with_capacity(steps.len());
        for Ran { stepped, .. } in if needed.is_empty() {
            steps.iter().collect()
        } else {
            needed
        } {
            if !said.contains(&stepped.outcome.message.as_str()) {
                said.push(&stepped.outcome.message);
            }
        }
        let message = said.join(" ");
        #[cfg(feature = "service-thermal-convergence-v1")]
        let outcomes = steps
            .iter()
            .filter_map(|r| match r.subsystem {
                Some(Subsystem::Thermal(step)) => Some((step, r.stepped.outcome.clone())),
                _ => None,
            })
            .collect();
        // A deferral is the last step, and it is the battery's reply too when
        // it stopped a step before that one.
        #[cfg(feature = "service-thermal-convergence-v1")]
        let battery = steps
            .iter()
            .find(|r| r.subsystem == Some(Subsystem::Battery))
            .or_else(|| steps.last().filter(|_| deferred))
            .filter(|_| declared)
            .map(|r| r.stepped.outcome.clone());
        // Managed `PublishFullTransitionOutcomeAsync` records each
        // subsystem's result (`RecordSubsystemResults`). What the laptop
        // behavior could not apply is in the trigger's own summary.
        #[cfg(feature = "service-diagnostics-export-v1")]
        for ran in &steps {
            let Some(subsystem) = ran.subsystem.map(Subsystem::name) else {
                continue;
            };
            let outcome = &ran.stepped.outcome;
            if ran.stepped.unchanged {
                self.diagnostic_history
                    .record_subsystem(subsystem, "Unchanged", &outcome.message);
            } else {
                self.record_request(Some(subsystem), outcome);
            }
        }
        Ok(Reconciled {
            applied,
            submitted,
            unchanged,
            retry,
            deferred,
            read,
            unfinished,
            #[cfg(feature = "service-thermal-convergence-v1")]
            refused_last,
            #[cfg(feature = "service-thermal-convergence-v1")]
            outcomes,
            #[cfg(feature = "service-thermal-convergence-v1")]
            battery,
            message,
            snapshot: {
                // A step after the thermal ones that decided from a reading
                // publishes through what it left retained, on whatever status
                // the thermal steps left.
                let shown = after.iter().any(|r| r.stepped.class.is_some());
                let snapshot = steps
                    .into_iter()
                    .rev()
                    .find_map(|r| r.stepped.snapshot)
                    .or_else(|| shown.then_some(status));
                #[cfg(feature = "service-lighting-restore-v1")]
                let snapshot = snapshot.map(|snapshot| {
                    let (brightness, logo) = drawn.reading.get();
                    snapshot.with_lighting_reading(brightness, logo)
                });
                snapshot
            },
        })
    }

    /// The battery step of one reconciliation (`Runtime::follow_battery`).
    async fn battery_step(
        &self,
        mailbox: &MailboxSource,
        storage: &Storage,
        bound: Instant,
        step: BatteryStep,
    ) -> io::Result<Followed> {
        let id = step.request.clone();
        self.following_step(
            storage,
            bound,
            self.follow_battery(mailbox, step),
            || submission_possible(storage, &id),
            UNFINISHED_BATTERY,
        )
        .await
    }

    /// The lighting step of one reconciliation (`Runtime::follow_lighting`).
    /// It journals nothing: a write that may have been submitted sets `sent`,
    /// or latches the lighting doubt when the bound drops it.
    #[cfg(feature = "service-lighting-restore-v1")]
    async fn lighting_step(
        &self,
        mailbox: &MailboxSource,
        storage: &Storage,
        bound: Instant,
        step: LightingStep,
        drawn: &Drawn,
    ) -> io::Result<Followed> {
        let doubted = self.lighting_in_doubt();
        self.following_step(
            storage,
            bound,
            self.follow_lighting(mailbox, step, drawn),
            || drawn.sent.get() || !doubted && self.lighting_in_doubt(),
            UNFINISHED_LIGHTING,
        )
        .await
    }

    /// One step after the thermal ones, under their gate, bound and low-power
    /// rules: the low-power gate defers it before it starts and when it set
    /// during a step refused with nothing possibly submitted, and a refusal by
    /// a fence that left the gate in place may be retried. `possible` says,
    /// after the step, whether it may have submitted; `unfinished` is the
    /// reply when the bound dropped it before any submission.
    async fn following_step(
        &self,
        storage: &Storage,
        bound: Instant,
        step: impl Future<Output = io::Result<Stepped>>,
        possible: impl Fn() -> bool,
        unfinished: &str,
    ) -> io::Result<Followed> {
        let deferred = Followed {
            step: None,
            unfinished: false,
        };
        let before = self.gate();
        if before == Gate::Low {
            return Ok(deferred);
        }
        let epoch = self.admission_epoch();
        // A step dropped at the bound keeps its worker and permit, as a
        // thermal step's: the next mutation waits for both.
        let stepped = timeout_at(bound, step).await;
        let possible = possible();
        let unsent = !possible && !storage.pending();
        let moved = self.gate() != before;
        let (stepped, unfinished) = match stepped {
            Ok(stepped) => {
                let mut stepped = stepped?;
                if stepped.outcome.status == 2 && !stepped.unchanged && !stepped.excluded && unsent
                {
                    if moved {
                        return Ok(deferred);
                    }
                    stepped.transient |= epoch.is_some() && self.admission_epoch() != epoch;
                }
                (stepped, false)
            }
            Err(_) if unsent && moved => return Ok(deferred),
            Err(_) if unsent => (Stepped::transient(Outcome::blocked(unfinished)), true),
            Err(_) => {
                let reason = if storage.pending() {
                    storage.pending_reason()?
                } else {
                    ""
                };
                let message = format!("{UNFINISHED} {reason}").trim_end().to_owned();
                (Stepped::new(Outcome { status: 3, message }, None), true)
            }
        };
        Ok(Followed {
            step: Some((stepped, possible)),
            unfinished,
        })
    }

    /// The lifecycle's low-power gate now (`Runtime::low_power`); set,
    /// unreadable or exhausted is `Low`. It stops a step before it starts and
    /// classifies a refusal that a write's own admission already made; it
    /// never admits a write. Test composition that does not wire it reads
    /// clear.
    fn gate(&self) -> Gate {
        Gate::read(&self.low_power)
    }

    /// The lifecycle a GPU clock step admitted now runs under (`gpu_boundary`).
    #[cfg(feature = "service-gpu-clock-tuning-v1")]
    pub(super) fn gpu_boundary(&self) -> super::thermal_gpu::Boundary {
        gpu_boundary(&self.low_power, &self.power_generation)
    }

    /// Publishes the GPU clock lane in `mailbox`'s statuses
    /// (`MailboxSource::publish_gpu_clock_lane`): whether one is composed
    /// (`Runtime::gpu`), whether the installed GPU may take tuning
    /// (`thermal_gpu::Lane::writable`), and the offsets it confirmed under
    /// the gate generation each publication reads
    /// (`thermal_gpu::Lane::published`).
    /// The lane and the gate are read at each publication, so a lane or a
    /// gate composed after this is published too. An observation gets the fence
    /// of a submission in doubt, to read the driver for it as a writer would.
    #[cfg(feature = "service-gpu-clock-tuning-v1")]
    pub(super) fn publish_gpu_clock_lane(&self, mailbox: &MailboxSource) {
        let (gpu, low_power) = (self.gpu.clone(), self.low_power.clone());
        let published = move || {
            let lane = gpu.get()?;
            Some(GpuClockPublication {
                writable: lane.writable(),
                confirmed: lane.published(Gate::read(&low_power).generation()),
            })
        };
        let gpu = self.gpu.clone();
        let (low_power, power) = (self.low_power.clone(), self.power_generation.clone());
        let doubt = move || {
            let lane = gpu.get().filter(|lane| lane.in_doubt())?;
            let boundary = gpu_boundary(&low_power, &power);
            // As in `gpu_fenced`: no GPU call runs in low power.
            boundary.gate.is_some().then(|| lane.fence(boundary))
        };
        mailbox.publish_gpu_clock_lane(GpuClockLane {
            published: Box::new(published),
            doubt: Box::new(doubt),
        });
    }

    /// Whether the GPU clock lane fences every native thermal writer now
    /// (`Runtime::gpu_fence`), for a trigger's admission before any firmware
    /// read. Its one read-only resolution attempt, bounded by what is left
    /// before `deadline`, runs on a pool thread, so the Service runtime never
    /// waits on NVML; an attempt that ended without a result fences. In low
    /// power it starts no call, as no GPU call runs there: a zero budget
    /// leaves only the recorded state to fence, and keeps the ungated query
    /// for after the boundary.
    async fn gpu_fenced(&self, deadline: Instant) -> bool {
        let Some(fenced) = self.gpu_fence() else {
            return false;
        };
        let budget = if self.gate() == Gate::Low {
            std::time::Duration::ZERO
        } else {
            deadline.saturating_duration_since(Instant::now())
        };
        tokio::task::spawn_blocking(move || fenced(budget))
            .await
            .unwrap_or(true)
    }

    /// The lifecycle's ordinary write epoch now (`Lifecycle::active`), `None`
    /// in low power, unreadable or unwired. It classifies a refusal a
    /// write's own admission already made, and tells the automatic Fan Stop
    /// monitor when its last capture may still answer a sample's session
    /// check; it never admits a write.
    pub(super) fn admission_epoch(&self) -> Option<u64> {
        self.admission_epoch.get().and_then(|read| read())
    }

    /// Whether the gate reads set, unreadable or exhausted now
    /// (`Runtime::gate`). A request that stores intent then takes a storage
    /// capture (`Runtime::capture_intent`); nothing is admitted to write.
    pub(super) fn in_low_power(&self) -> bool {
        self.gate() == Gate::Low
    }

    /// The gate now, for `overtaken_by_gate` after the request.
    pub(super) fn gate_mark(&self) -> GateMark {
        GateMark(self.gate())
    }

    /// Whether an explicit request that stored its intent and then lost its
    /// own write admission was overtaken by the low-power gate: the gate set
    /// at some time after `mark`, even if it cleared again, nothing of the
    /// request can have been submitted (`submission_possible`), and the store
    /// is not fenced. It is the rule by which `reconcile_locked` takes a
    /// refused step as a deferral, so the request replies as one stored while
    /// the gate was set and owes the same reconciliation
    /// (`owe_stored_intent`). A request that may have submitted keeps its own
    /// result.
    pub(super) fn overtaken_by_gate(
        &self,
        mark: GateMark,
        storage: &Storage,
        request: &str,
    ) -> bool {
        !submission_possible(storage, request) && !storage.pending() && self.gate_moved(mark)
    }

    /// Whether the gate set at some time after `mark`, even if it cleared
    /// again.
    pub(super) fn gate_moved(&self, mark: GateMark) -> bool {
        self.gate() != mark.0
    }

    /// An explicit request stored new intent while the gate was set: the
    /// pair owes a reconciliation at every class with no attempt spent, as
    /// after a save's change. The lifecycle tick after the boundary that
    /// clears the gate runs it for the reporting pair, or else the first
    /// report after it. A persistent override or a clear changes every class.
    pub(super) fn owe_stored_intent(&self, (sid, session): (&str, u32)) {
        self.owe((sid.to_owned(), session), Debt::owed(Classes::ALL));
    }

    /// The retries the pair has spent while it owes a reconciliation, or
    /// `None` once it is settled.
    #[cfg(test)]
    pub(in super::super) fn owed_attempts(&self, sid: &str, session: u32) -> Option<u8> {
        match self.debt(&(sid.to_owned(), session)) {
            Debt::Owed { attempts, .. } => Some(attempts),
            Debt::Settled => None,
        }
    }

    /// Ends the startup reconciliation a pair without a report owes, so a test
    /// sees only the debts of its own requests.
    #[cfg(all(test, feature = "service-hyperboost-v1"))]
    pub(in super::super) fn settle_debt_for_tests(&self, sid: &str, session: u32) {
        self.owe((sid.to_owned(), session), Debt::Settled);
    }

    /// Records what the pair `key` owes. A settled debt ends its user's
    /// startup reconciliation once a starting reconciliation compared a
    /// reading (`Startup`), however the debt settled: applied, excluded, or
    /// out of retries.
    pub(super) fn owe(&self, key: (String, u32), debt: Debt) {
        if debt == Debt::Settled
            && let Some(startup) = self.startup.borrow_mut().get_mut(&key.0)
        {
            *startup = Startup::Ended;
        }
        self.debts.borrow_mut().insert(key, debt);
    }

    /// A capture refused because fresh competing-controller absence is not
    /// confirmed: the pair's debt is dropped and its user's startup ends,
    /// whatever was compared. Strict thermal control stays advisory and
    /// keeps nothing owed for after the controller leaves, which would
    /// overwrite what the user chose there (Architecture rule 5).
    ///
    /// This is native's stricter write admission, not managed parity.
    /// Managed has no controller clause on startup or ordinary thermal
    /// transitions (`ApplyFullTransitionAsync`,
    /// `ScopedThermalWriteBlockReason`), so its startup under a controller
    /// writes the saved profile. Native refuses every write under a
    /// controller. A controller-detection failure, or an inventory slower
    /// than 1 s, returns the same denial with no controller present.
    ///
    /// With nothing of OpenBlade's own confirmed, the next power change then
    /// compares only its new intent. Unless firmware already shows it, the
    /// user sees `externalChanges` [0] although nothing changed outside
    /// OpenBlade. That heals when a later intent matches firmware; otherwise
    /// it stays paused until an explicit request, another user's activation
    /// or a restart.
    ///
    /// Only captures take this path. A step whose own authorization a
    /// controller refuses inside `reconcile_locked` spends a retry instead.
    pub(super) fn drop_for_controller(&self, sid: &str, session: u32, error: &io::Error) {
        self.startup
            .borrow_mut()
            .insert(sid.to_owned(), Startup::Ended);
        self.end_battery_startup(sid);
        #[cfg(feature = "service-lighting-restore-v1")]
        self.lose_lighting_to_controller(sid, error);
        #[cfg(not(feature = "service-lighting-restore-v1"))]
        let _ = error;
        self.owe((sid.to_owned(), session), Debt::Settled);
        #[cfg(feature = "service-power-observation-v1")]
        self.drop_power();
    }

    /// Whether the user `sid` is still in its startup reconciliation
    /// (`Startup`). A report, save or lifecycle cause that replaces its debt
    /// before it settled is part of it.
    fn starting(&self, sid: &str) -> bool {
        self.startup.borrow().get(sid) != Some(&Startup::Ended)
    }

    /// What the pair `key` owes; startup is owed until it is settled.
    fn debt(&self, key: &(String, u32)) -> Debt {
        self.debts
            .borrow()
            .get(key)
            .copied()
            .unwrap_or(Debt::owed(Classes::ALL))
    }

    /// Whether the saved fan intent is manual at any of `classes`.
    fn next_manual(
        &self,
        storage: &Storage,
        sid: &str,
        session: u32,
        classes: Classes,
    ) -> io::Result<bool> {
        let layer = storage.profile_layer(&self.foreground(sid, session))?;
        for class in classes.iter() {
            if storage.desired_manual_fans(class, layer.at(class)?.as_ref())? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
