//! GPU clock tuning on the explicit performance path of exact RZ09-0581: the
//! GPU half of managed `ControlCoordinator.ApplyPerformanceOutcomeAsync`
//! (`ControlCoordinator.cs:591-698`) over the clock-offset backend
//! (`gpu_clock_offsets`), composed by `service-gpu-clock-tuning-v1`.
//!
//! A performance step runs in two halves inside its request, both bounded by
//! the request's deadline:
//!
//! - [`Lane::prepare`] runs inside `RequestPermit::resolve`, after the
//!   override was stored and every firmware refusal was decided, before
//!   any journal row or setter. With no tuning selected it relinquishes
//!   management (managed `beforeInitialStateRead`). With tuning it reads the
//!   managed offsets (managed `ReadStateAsync`), then decides: the firmware
//!   destination already confirmed and the tuning matching is nothing to
//!   write; the firmware confirmed alone is the GPU-only setter (managed
//!   `CanApplyGpuClockOffsetsOnly`); otherwise it is the paired write, whose
//!   NVML preflight (managed `PreflightGpuClockOffsets`) runs here, so a
//!   refused range writes no firmware. A confirmed reset is reused for a
//!   paired disable without a query.
//! - [`Lane::complete`] runs after the firmware's independent readback
//!   confirmed the destination, under fresh write admission: the NVML
//!   submission, then the read that judges it (managed `matches(final)`, or
//!   `ResolveIndeterminateWriteByReadbackAsync` after a failed submission).
//!   A paired failure is managed's `The power mode was applied, but GPU clock
//!   tuning failed.` indeterminate write. Nothing is replayed.
//!
//! An explicit HyperBoost exit makes no GPU call before its firmware rows:
//! managed writes its firmware exit first and applies the tuning after it.
//! Its step keeps a [`Half::Deferred`] half, and [`Lane::complete`] runs
//! both halves in one call after the readback, so the firmware destination
//! is confirmed when the half is decided: the relinquish, nothing, or the
//! GPU-only setter, never the paired write. One call rather than two keeps
//! the half's decision and its submission under one budget, one boundary
//! crossing and one publication, with no gap a second call could lose.
//!
//! Each call is bounded by what is left of the request, less
//! [`REPLY_MARGIN`], and by [`CALL_BUDGET`], so the reply is sent before the
//! request's deadline. A started call cannot be withdrawn: one that outlives
//! its budget finishes on the worker after the reply, which reports it as
//! indeterminate. Once abandoned it begins no NVML submission, as managed
//! cancels before the NVIDIA write (`Management::submit`); a submission
//! already begun runs to its end. Until it finishes, and while its result or any other
//! submission leaves the management uncertain, [`Lane::fenced`] refuses
//! every native thermal writer (managed `PendingWriteConfirmationTracker`),
//! after one read-only resolution attempt under the management's own query
//! rules; [`Lane::prepare`] resolves it read-only too and replies pending
//! while it stays uncertain. The fence's attempt crosses the writer's own
//! boundary first, without a source of its own, so a power change since the
//! last call rearms the one ungated query and the next writer or trigger
//! admission takes it; a trigger checks the fence before any firmware read
//! and keeps what it owes (`request_triggers`). An observation makes the same
//! attempt (`ReadSource::settle_gpu_doubt`), because the status blocks writes
//! while a submission is in doubt ([`Lane::in_doubt`]) and no request may come
//! to end it. The writers are released only by a finished read that leaves
//! nothing uncertain.
//!
//! The low-power boundary and the power-change rearm are applied lazily:
//! each step carries the gate generation, the Windows power generation and
//! the power class it was admitted under ([`Boundary`]), and the first GPU
//! call after any moved invalidates the confirmations (managed
//! `InvalidateGpuClockOffsetConfirmation` at resume) or rearms the one
//! ungated query (managed `RearmUncertainGpuClockOffsetResolution` at a power
//! change) before it reads or writes anything.
//!
//! The first call the lane runs learns whether the installed GPU supports
//! clock offsets at all, with one read-only probe in the Service's life
//! (`Management::installed_support`), as managed's provider reads it with the
//! capabilities that precede every GPU step. A GPU whose driver refused them
//! is published with managed's `ObservedOnly` tuning ([`Lane::writable`]):
//! a performance step, the HyperBoost exit included, then drops its tuning
//! and relinquishes (managed `FilterUnsupportedGpuClockTuning`), and
//! `setGpuClockTuning` is unsupported. Until the driver answers, the model's
//! policy stands and every write reads the driver's ranges first.
//!
//! Nothing is written at Stop, shutdown or low power, as managed writes
//! nothing then. There is no durable record of a GPU submission: managed
//! keeps uncertainty in memory only, and a restart begins at `Unknown`.
use super::gpu_clock_offsets::{Called, Capabilities, Failure, Management, Nvml, State, Worker};
use openblade_domain::profile_set::model::GpuClockOffsets;
use serde_json::Value;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
    time::Duration,
};

/// The bound on each NVML call, measured on the real clock.
pub(super) const CALL_BUDGET: Duration = Duration::from_secs(5);
/// What each GPU call leaves of the request for the reply after it.
pub(super) const REPLY_MARGIN: Duration = Duration::from_millis(500);
/// The least budget a call starts with: less leaves an NVML call no time to
/// answer, so the call could only be abandoned. A shorter one is
/// `NotStarted`, which submitted nothing.
pub(super) const MIN_CALL_BUDGET: Duration = Duration::from_millis(50);
/// What the firmware half's pace leaves for the paired NVML submission after
/// its setters and its read (`Permit::reserve`). An explicit HyperBoost
/// exit's half reserves nothing: with no time left after its firmware exit,
/// [`Lane::complete`] starts nothing and the exit replies not fully restored.
pub(super) const COMPLETE_RESERVE: Duration = Duration::from_secs(1);
/// The bound on [`Lane::fenced`]'s read-only resolution attempt, which runs
/// before the writer's own rows.
pub(super) const FENCE_READ_BUDGET: Duration = Duration::from_secs(1);

/// The backend a lane drives: production NVML, or a scripted driver.
pub(super) type Backend = Box<dyn Nvml>;

/// What [`Lane::observe`] returned (`thermal_drift::Observed`, which the drift
/// decision judges).
pub(super) use super::thermal_mutation::GpuObserved as Observed;

/// Managed `GpuClockTuningSettings` as a step selected it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Tuning {
    pub(super) enabled: bool,
    pub(super) offsets: GpuClockOffsets,
}

impl Tuning {
    /// The saved JSON form (`{"enabled","offsets"}`), or None for tuning
    /// managed `GpuClockTuningSettings.IsWellFormed` refuses: null offsets.
    pub(super) fn parse(value: &Value) -> Option<Self> {
        let offset = |key: &str| {
            value["offsets"][key]
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
        };
        Some(Self {
            enabled: value["enabled"].as_bool()?,
            offsets: GpuClockOffsets {
                core_megahertz: offset("coreMegahertz")?,
                memory_megahertz: offset("memoryMegahertz")?,
            },
        })
    }

    /// Managed `EffectiveOffsets`: the offsets when enabled, else the
    /// defaults.
    pub(super) fn effective(self) -> GpuClockOffsets {
        if self.enabled {
            self.offsets
        } else {
            GpuClockOffsets::default()
        }
    }
}

/// The lifecycle a step was admitted under: the low-power gate's clear
/// generation, the Windows power generation and the classified power source
/// the step resolved, `None` where unknown. Managed rearms on any classified
/// source change (`ServiceControlRuntime.cs:18684`), PluggedIn and USB-C
/// included; a change and its return between two GPU calls is not seen,
/// which leaves the query unarmed: the safe side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Boundary {
    pub(super) gate: Option<u64>,
    pub(super) power: Option<u64>,
    pub(super) source: Option<i32>,
}

/// What the firmware step must leave to [`Lane::complete`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Half {
    /// No tuning: management was relinquished. Nothing follows.
    Relinquished,
    /// The tuning already matches. Nothing follows.
    Matches(Tuning),
    /// The firmware destination is confirmed already: the GPU-only setter
    /// (managed `SetGpuClockOffsetsAsync`), judged against `initial`, the
    /// managed offsets read before it.
    GpuOnly {
        tuning: Tuning,
        initial: Option<GpuClockOffsets>,
        /// The name its replies carry: `setGpuClockTuning` names the tuning,
        /// every other step the performance setting (`prepare`'s subject).
        subject: Subject,
    },
    /// The paired write, its preflight passed.
    Paired(Tuning),
    /// The paired disable that reuses a confirmed reset.
    PairedReuse,
    /// An explicit HyperBoost exit's tuning (None: none), decided and
    /// submitted in one call after the firmware readback, as a step whose
    /// firmware destination is confirmed decides it.
    #[cfg_attr(not(feature = "service-hyperboost-v1"), allow(dead_code))]
    Deferred(Option<Tuning>),
    /// An explicit HyperBoost exit's saved tuning that managed
    /// `GpuClockTuningSettings.IsWellFormed` refuses: nothing is submitted,
    /// and the exit replies [`Subject::unsupported`] after its firmware exit.
    #[cfg_attr(not(feature = "service-hyperboost-v1"), allow(dead_code))]
    Unsupported,
}

impl Half {
    fn subject(self) -> Subject {
        match self {
            Self::GpuOnly { subject, .. } => subject,
            _ => Subject::Performance,
        }
    }

    /// The offsets OpenBlade manages once this half settled, for the drift
    /// tracker's own state (`thermal_drift::Tracker::own_gpu`): `Some(None)`
    /// none, `None` where the half leaves them as they were. A half that
    /// writes counts only once `applied`: a failed or abandoned submission
    /// settles nothing (`submitted_offsets` is what it may have left).
    pub(super) fn managed_offsets(self, applied: bool) -> Option<Option<GpuClockOffsets>> {
        match self {
            Self::Relinquished => Some(None),
            Self::Matches(tuning) => Some(Some(tuning.effective())),
            Self::Paired(tuning) | Self::GpuOnly { tuning, .. } if applied => {
                Some(Some(tuning.effective()))
            }
            Self::PairedReuse if applied => Some(Some(GpuClockOffsets::default())),
            Self::Deferred(tuning) if applied => Some(tuning.map(Tuning::effective)),
            _ => None,
        }
    }

    /// The offsets a write half that did not settle may have left in the
    /// driver (`thermal_drift::Tracker::submitted_gpu`): its target.
    pub(super) fn submitted_offsets(self) -> Option<GpuClockOffsets> {
        match self {
            Self::Paired(tuning) | Self::GpuOnly { tuning, .. } => Some(tuning.effective()),
            Self::PairedReuse => Some(GpuClockOffsets::default()),
            Self::Deferred(tuning) => tuning.map(Tuning::effective),
            Self::Relinquished | Self::Matches(_) | Self::Unsupported => None,
        }
    }
}

/// [`Lane::prepare`]'s decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Prepared {
    Proceed(Half),
    /// An earlier submission is still uncertain after its read-only
    /// resolution: no thermal setter may be submitted.
    Pending,
    /// The managed reply: nothing was written. `failed` is managed's
    /// Failed status (a write refused as not applied); otherwise Blocked.
    Refused {
        message: String,
        failed: bool,
    },
}

/// [`Lane::complete`]'s result: managed's reply for the GPU half.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Completed {
    pub(super) applied: bool,
    /// Managed's Failed status (`Indeterminate`, `WriteRejected`), else
    /// Blocked (`CapabilityRefused`).
    pub(super) failed: bool,
    pub(super) message: String,
}

impl Completed {
    fn applied(message: &str) -> Self {
        Self {
            applied: true,
            failed: false,
            message: message.into(),
        }
    }

    fn failed(message: impl Into<String>) -> Self {
        Self {
            applied: false,
            failed: true,
            message: message.into(),
        }
    }

    pub(super) fn blocked(message: impl Into<String>) -> Self {
        Self {
            applied: false,
            failed: false,
            message: message.into(),
        }
    }
}

/// Managed's pending-confirmation block reason for a performance request
/// (`thermal_mutation`).
pub(super) use super::thermal_mutation::PENDING_PERFORMANCE as PENDING;
/// A GPU call that could not run within the request. Nothing was submitted.
pub(super) const UNRESPONSIVE: &str =
    "GPU clock management did not respond; no thermal setter was submitted.";
/// The name of managed's scoped reply family (`ControlCoordinator.Applied(name)`
/// and its siblings): the performance setting for every step that carries
/// its tuning, and the tuning itself for `setGpuClockTuning`
/// (`ApplyGpuClockTuningOutcomeAsync`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Subject {
    #[default]
    Performance,
    GpuClockTuning,
}

impl Subject {
    fn name(self) -> &'static str {
        match self {
            Self::Performance => "Performance",
            Self::GpuClockTuning => "GPU clock tuning",
        }
    }

    /// Managed `Unsupported(name)`: tuning `IsWellFormed` refuses, or a
    /// capability the table does not carry.
    pub(super) fn unsupported(self) -> String {
        format!(
            "{} value is not supported by the verified capability table.",
            self.name()
        )
    }

    /// Managed `Unchanged(name)`.
    pub(super) fn unchanged(self) -> String {
        format!("{} is already confirmed.", self.name())
    }

    /// Managed `Applied(name)`.
    pub(super) fn applied(self) -> String {
        format!("{} setting applied and confirmed by readback.", self.name())
    }

    fn applied_after_indeterminate(self) -> String {
        format!(
            "{} setting applied and confirmed by fresh readback after an indeterminate submission.",
            self.name()
        )
    }

    /// Managed `Indeterminate(name, null)`.
    fn readback_mismatch(self) -> String {
        format!(
            "{} write is indeterminate because readback did not match.",
            self.name()
        )
    }

    /// Managed `Indeterminate(name, exception)`.
    fn indeterminate(self, detail: &str) -> String {
        format!("{} write is indeterminate: {detail}", self.name())
    }

    /// Managed `WriteRejected(name, exception)`.
    pub(super) fn not_applied(self, detail: &str) -> String {
        format!("{} write was not applied: {detail}", self.name())
    }

    /// Managed `CapabilityRefused(name, exception)`.
    fn unavailable(self, detail: &str) -> String {
        format!("{} is unavailable: {detail}", self.name())
    }
}

const PAIRED_FAILED: &str = "The power mode was applied, but GPU clock tuning failed.";
const NOT_STARTED: &str = "GPU clock tuning did not start.";
const ABANDONED: &str = "GPU clock tuning did not finish within its budget.";
const UNADMITTED: &str = "GPU clock tuning lost its write admission before it was submitted.";

/// The calls the lane has started that have not finished, and whether the
/// management was left with an uncertain submission when the last finished.
/// A started call outlives its caller when its budget ends first.
#[derive(Default)]
struct Outstanding {
    calls: AtomicUsize,
    uncertain: AtomicBool,
    /// The write that runs now ([`NONE`], [`AWAITED`] or [`LEFT`]).
    write: AtomicU8,
}

/// No write runs.
const NONE: u8 = 0;
/// A write runs and its caller waits for it.
const AWAITED: u8 = 1;
/// A write runs and its caller stopped waiting for it.
const LEFT: u8 = 2;

/// Held by a call while it runs on the worker: its end, a panic included,
/// retires the call, after the call itself recorded the management's state.
struct Running(Arc<Outstanding>);

impl Drop for Running {
    fn drop(&mut self) {
        // A panic leaves an interrupted submission uncertain (`Worker`).
        if std::thread::panicking() {
            self.0.uncertain.store(true, Ordering::SeqCst);
        }
        // Last of all: whoever finds no write running finds what it left.
        self.0.write.store(NONE, Ordering::SeqCst);
        self.0.calls.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The confirmation the status publishes (`Lane::published`): the managed
/// offsets a finished call left confirmed, and the gate generation its
/// management had crossed then.
struct Published {
    offsets: Capabilities,
    gate: Option<u64>,
}

/// One clock-offset worker, the boundaries its management last saw, its
/// outstanding calls, the confirmation the status publishes and whether the
/// installed GPU refused clock offsets.
pub(super) struct Lane {
    worker: Worker<Backend>,
    seen: Arc<Mutex<Option<Boundary>>>,
    outstanding: Arc<Outstanding>,
    published: Arc<Mutex<Option<Published>>>,
    refused: Arc<AtomicBool>,
}

impl Lane {
    pub(super) fn new(worker: Worker<Backend>) -> Self {
        Self {
            worker,
            seen: Arc::new(Mutex::new(None)),
            outstanding: Arc::default(),
            published: Arc::default(),
            refused: Arc::default(),
        }
    }

    /// Whether the installed GPU may take tuning, as the last finished call
    /// left the driver's answer (`Management::known_support`): false once it
    /// refused clock offsets, which managed publishes as `ObservedOnly`
    /// tuning (`WithInstalledGpuClockOffsetSupport`). An unknown answer keeps
    /// the model's policy. It reads nothing from the driver.
    pub(super) fn writable(&self) -> bool {
        !self.refused.load(Ordering::SeqCst)
    }

    /// Managed status's `confirmedState.gpuClockOffsets` at gate generation
    /// `gate` (`Capabilities::status`): what the last finished call left
    /// confirmed (`Management::confirmed`), or None when nothing is, while a
    /// submission runs, in low power (`gate` None), or after a resume the
    /// management has not crossed yet, whose next call withdraws the
    /// confirmation (`cross`). It reads nothing from the driver: a status
    /// publishes what a GPU call last confirmed.
    pub(super) fn published(&self, gate: Option<u64>) -> Option<Value> {
        let published = self.published.lock().ok()?;
        published
            .as_ref()
            .filter(|published| gate.is_some() && published.gate == gate)
            .map(|published| &published.offsets)
            .filter(|offsets| offsets.is_well_formed())
            .map(Capabilities::status)
    }

    /// One call within `budget` (at most [`CALL_BUDGET`]), recording what it
    /// leaves even when it finishes after its caller stopped waiting. A
    /// budget below [`MIN_CALL_BUDGET`] starts nothing. A call abandoned at
    /// its budget's end begins no NVML submission it has not begun
    /// (`Management::submit`).
    fn call<R: Send + 'static>(
        &self,
        budget: Duration,
        job: impl FnOnce(&mut Management<Backend>) -> R + Send + 'static,
    ) -> Called<R> {
        let budget = budget.min(CALL_BUDGET);
        if budget < MIN_CALL_BUDGET {
            return Called::NotStarted;
        }
        let outstanding = self.outstanding.clone();
        let (seen, published) = (self.seen.clone(), self.published.clone());
        let refused = self.refused.clone();
        outstanding.calls.fetch_add(1, Ordering::SeqCst);
        let called = self.worker.call_blocking(budget, move |management| {
            let running = Running(outstanding);
            // Managed reads the installed GPU's support with the capabilities
            // before any GPU step; it probes once in the Service's life.
            let _ = management.installed_support();
            let result = job(management);
            running.0.uncertain.store(
                management.state() == State::SubmissionUncertain,
                Ordering::SeqCst,
            );
            refused.store(management.known_support() == Some(false), Ordering::SeqCst);
            publish(&published, &seen, management.confirmed());
            drop(running);
            result
        });
        // A call that never started never runs: it retires here.
        if matches!(called, Called::NotStarted) {
            self.outstanding.calls.fetch_sub(1, Ordering::SeqCst);
        }
        called
    }

    /// Whether every native thermal writer must refuse (managed
    /// `PendingWriteConfirmationTracker.Blocks`): a started call has not
    /// finished, or the management holds an uncertain submission after one
    /// read-only resolution attempt within `budget` less [`REPLY_MARGIN`],
    /// at most [`FENCE_READ_BUDGET`]. The attempt first crosses `boundary`,
    /// the writer's own, so a power change since the last call rearms the
    /// one ungated query it may take (managed
    /// `RearmUncertainGpuClockOffsetResolution`), then reads under the
    /// management's own query rules and writes nothing. Only a finished read
    /// that leaves nothing uncertain releases the writers.
    pub(super) fn fenced(&self, boundary: Boundary, budget: Duration) -> bool {
        if self.outstanding.calls.load(Ordering::SeqCst) > 0 {
            return true;
        }
        if !self.outstanding.uncertain.load(Ordering::SeqCst) {
            return false;
        }
        let seen = self.seen.clone();
        match self.call(
            budget.saturating_sub(REPLY_MARGIN).min(FENCE_READ_BUDGET),
            move |management| {
                cross(management, &seen, boundary);
                let _ = management.read();
            },
        ) {
            Called::Done(()) => self.outstanding.uncertain.load(Ordering::SeqCst),
            Called::NotStarted | Called::Abandoned => true,
        }
    }

    /// The first half (see the module) within `budget`;
    /// `firmware_unchanged` is whether the fresh reading already confirms
    /// the destination (`Plan::Unchanged`). `observed` is what this step's
    /// own drift decision read (`observe`), which stands for the read it
    /// would take: the step that takes the half reads once. A step behind a
    /// decision another step made has none, and reads for itself. `subject`
    /// is the request the half serves (see [`prepare`]).
    pub(super) fn prepare(
        &self,
        boundary: Boundary,
        tuning: Option<Tuning>,
        firmware_unchanged: bool,
        observed: Option<Observed>,
        subject: Subject,
        budget: Duration,
    ) -> Prepared {
        // A call that outlived its request may still submit: pending until
        // it finishes.
        if self.outstanding.calls.load(Ordering::SeqCst) > 0 {
            return Prepared::Pending;
        }
        let seen = self.seen.clone();
        match self.call(budget, move |management| {
            cross(management, &seen, boundary);
            prepare(management, tuning, firmware_unchanged, observed, subject)
        }) {
            Called::Done(prepared) => prepared,
            // A relinquish or a preflight is read-only: an abandoned one
            // submitted nothing, and fences the writers until it finishes.
            Called::NotStarted | Called::Abandoned => Prepared::Refused {
                message: UNRESPONSIVE.into(),
                failed: false,
            },
        }
    }

    /// The offsets the driver shows, from one read-only observation within
    /// `budget`: read as managed refreshes them on a state read
    /// (`Management::read`, only while the dGPU is active). It writes nothing,
    /// reads no idle dGPU and leaves the drift verdict to the tracker
    /// (`thermal_drift::Tracker`). `None` when it could not run: a call is
    /// outstanding, the budget left no time or the call outlived it
    /// (`Observed::Blind`): the drift decision then writes nothing of either
    /// thermal subsystem, and a later reconciliation observes afresh.
    pub(super) fn observe(&self, boundary: Boundary, budget: Duration) -> Observed {
        if self.outstanding.calls.load(Ordering::SeqCst) > 0 {
            return Observed::Blind;
        }
        let seen = self.seen.clone();
        match self.call(budget, move |management| {
            cross(management, &seen, boundary);
            management.read().as_ref().map(Capabilities::current)
        }) {
            Called::Done(Some(offsets)) => Observed::Offsets(offsets),
            Called::Done(None) => Observed::NoOffsets,
            Called::NotStarted | Called::Abandoned => Observed::Blind,
        }
    }

    /// The second half (see the module) within `budget`, or None when
    /// nothing follows.
    pub(super) fn complete(
        &self,
        boundary: Boundary,
        half: Half,
        budget: Duration,
    ) -> Option<Completed> {
        let paired = match half {
            Half::Relinquished | Half::Matches(_) => return None,
            Half::Unsupported => return Some(Completed::blocked(half.subject().unsupported())),
            Half::GpuOnly { .. } | Half::Deferred(_) => false,
            Half::Paired(_) | Half::PairedReuse => true,
        };
        let (seen, published) = (self.seen.clone(), self.published.clone());
        let outstanding = self.outstanding.clone();
        let called = self.call(budget, move |management| {
            outstanding.write.store(AWAITED, Ordering::SeqCst);
            cross(management, &seen, boundary);
            // The submission may change the offsets: none is published
            // until the call records what it left.
            publish(&published, &seen, None);
            complete(management, half)
        });
        if matches!(called, Called::Abandoned) {
            // Nothing changes when it has just ended.
            let _ = self.outstanding.write.compare_exchange(
                AWAITED,
                LEFT,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
        Some(match called {
            Called::Done(completed) => completed,
            // Nothing was submitted.
            Called::NotStarted if paired => {
                Completed::failed(Subject::Performance.indeterminate(&paired_detail(NOT_STARTED)))
            }
            Called::NotStarted => Completed::failed(half.subject().not_applied(NOT_STARTED)),
            // It may have submitted and finishes on the worker, which
            // records the driver's result; the writers stay fenced until
            // then (`fenced`), and no read can follow it now.
            Called::Abandoned if paired => {
                Completed::failed(Subject::Performance.indeterminate(&paired_detail(ABANDONED)))
            }
            Called::Abandoned => Completed::failed(half.subject().indeterminate(ABANDONED)),
        })
    }

    /// Whether a clock write may have been submitted and is not confirmed: the
    /// management holds it uncertain, or its call outlived its caller and still
    /// runs. A write its caller waits for is not in doubt yet.
    pub(super) fn in_doubt(&self) -> bool {
        self.outstanding.write.load(Ordering::SeqCst) == LEFT
            || self.outstanding.uncertain.load(Ordering::SeqCst)
    }

    /// The fence (`fenced`) for whoever was admitted under `boundary`.
    pub(super) fn fence(
        self: &Arc<Self>,
        boundary: Boundary,
    ) -> Arc<dyn Fn(Duration) -> bool + Send + Sync> {
        let lane = self.clone();
        Arc::new(move |budget| lane.fenced(boundary, budget))
    }

    /// Leaves the management's recorded state uncertain, as an
    /// unconfirmable submission does.
    #[cfg(test)]
    pub(super) fn mark_uncertain_for_tests(&self) {
        self.outstanding.uncertain.store(true, Ordering::SeqCst);
    }

    /// The boundaries the management last crossed.
    #[cfg(all(test, feature = "service-hyperboost-v1"))]
    pub(super) fn seen_for_tests(&self) -> Option<Boundary> {
        *self.seen.lock().unwrap()
    }

    /// One call within [`CALL_BUDGET`], recorded as the lane records its own.
    #[cfg(test)]
    pub(super) fn call_for_tests<R: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Management<Backend>) -> R + Send + 'static,
    ) -> Called<R> {
        self.call(CALL_BUDGET, job)
    }
}

/// The second half when the step lost its own write admission after the
/// firmware readback: nothing is submitted, and a paired write is left with
/// its firmware half applied.
pub(super) fn unadmitted(half: Half) -> Option<Completed> {
    match half {
        Half::Relinquished | Half::Matches(_) => None,
        Half::Unsupported => Some(Completed::blocked(half.subject().unsupported())),
        Half::GpuOnly { .. } | Half::Deferred(_) => {
            Some(Completed::failed(half.subject().not_applied(UNADMITTED)))
        }
        Half::Paired(_) | Half::PairedReuse => Some(Completed::failed(
            Subject::Performance.indeterminate(&paired_detail(UNADMITTED)),
        )),
    }
}

/// The second half whose blocking task ended without a result: it may
/// have submitted.
pub(super) fn lost(half: Half) -> Option<Completed> {
    match half {
        Half::Relinquished | Half::Matches(_) => None,
        Half::Unsupported => Some(Completed::blocked(half.subject().unsupported())),
        Half::GpuOnly { .. } | Half::Deferred(_) => {
            Some(Completed::failed(half.subject().indeterminate(ABANDONED)))
        }
        Half::Paired(_) | Half::PairedReuse => Some(Completed::failed(
            Subject::Performance.indeterminate(&paired_detail(ABANDONED)),
        )),
    }
}

/// The native reply for a confirmed step: the firmware destination, and the
/// GPU half `completed` confirmed, if it had one.
pub(super) fn confirmed(completed: Option<&Completed>) -> &'static str {
    match completed.map(|c| c.message.as_str()) {
        None => "Bounded thermal preset confirmed by independent paired readback.",
        Some(message) if message == Subject::Performance.applied() => {
            "Bounded thermal preset and GPU clock tuning confirmed by independent readback."
        }
        Some(_) => {
            "Bounded thermal preset confirmed by independent paired readback, and GPU clock tuning by fresh readback after an indeterminate submission."
        }
    }
}

/// Records `confirmed` as the status's confirmation, under the gate
/// generation in `seen`. A poisoned record publishes nothing.
fn publish(
    published: &Mutex<Option<Published>>,
    seen: &Mutex<Option<Boundary>>,
    confirmed: Option<&Capabilities>,
) {
    let gate = seen
        .lock()
        .ok()
        .and_then(|seen| seen.and_then(|seen| seen.gate));
    if let Ok(mut published) = published.lock() {
        *published = confirmed.map(|offsets| Published {
            offsets: offsets.clone(),
            gate,
        });
    }
}

/// Applies the boundaries crossed since the management's last call: a moved
/// gate generation is a resume, which withdraws every confirmation, and a
/// moved power generation or a changed classified source rearms the one
/// ungated query. A boundary without a source, as a writer's fence carries
/// (`Lane::fenced`), keeps the source last seen: an unknown source is no
/// change, so a fence between two steps at one class rearms nothing. The
/// first call has nothing to withdraw: the management starts `Unknown`.
fn cross<N: Nvml>(
    management: &mut Management<N>,
    seen: &Mutex<Option<Boundary>>,
    boundary: Boundary,
) {
    let record = |previous: Option<Boundary>| Boundary {
        source: boundary.source.or(previous.and_then(|p| p.source)),
        ..boundary
    };
    // A poisoned record is a crossed boundary of every kind. The lock is
    // only held for this replace, which cannot panic, so it stays poisoned
    // only in theory: each later call then also counts as crossed.
    let previous = match seen.lock() {
        Ok(mut seen) => {
            let previous = *seen;
            *seen = Some(record(previous));
            previous
        }
        Err(poisoned) => {
            let mut seen = poisoned.into_inner();
            *seen = Some(record(*seen));
            Some(Boundary {
                gate: boundary.gate.map(|g| g.wrapping_add(1)).or(Some(0)),
                power: boundary.power.map(|p| p.wrapping_add(1)).or(Some(0)),
                source: boundary.source,
            })
        }
    };
    let Some(previous) = previous else {
        return;
    };
    if previous.gate != boundary.gate {
        // Revalidation is the next read's: nothing is published here.
        let _ = management.invalidate();
    }
    let source_changed = boundary
        .source
        .is_some_and(|source| previous.source != Some(source));
    if previous.power != boundary.power || source_changed {
        management.rearm();
    }
}

/// Managed `GpuClockTuningMatches` (`ControlCoordinator.cs:3675-3688`)
/// against the managed offsets `current` read in `state`.
fn matches(tuning: Tuning, current: Option<GpuClockOffsets>, state: State) -> bool {
    if tuning.enabled {
        current == Some(tuning.effective())
    } else {
        current.is_none()
            && matches!(
                state,
                State::ResetConfirmed | State::RelinquishedDefaultConfirmed
            )
    }
}

/// The first half's decision on the worker. `subject` is the request the
/// half serves: a performance step (`Subject::Performance`) or
/// `setGpuClockTuning` (`Subject::GpuClockTuning`), whose GPU-only half
/// names the tuning in its replies.
pub(super) fn prepare<N: Nvml>(
    management: &mut Management<N>,
    tuning: Option<Tuning>,
    firmware_unchanged: bool,
    observed: Option<Observed>,
    subject: Subject,
) -> Prepared {
    // A GPU whose driver refused clock offsets is managed's `ObservedOnly`
    // tuning: a performance step drops its tuning
    // (`FilterUnsupportedGpuClockTuning`) and relinquishes, as with none, and
    // `setGpuClockTuning` fails its capability check
    // (`ApplyGpuClockTuningOutcomeAsync`). An unknown answer keeps the tuning.
    let tuning = match tuning {
        Some(_) if management.installed_support() == Some(false) => match subject {
            Subject::Performance => None,
            Subject::GpuClockTuning => {
                return Prepared::Refused {
                    message: subject.unsupported(),
                    failed: false,
                };
            }
        },
        tuning => tuning,
    };
    let Some(tuning) = tuning else {
        // Managed `RelinquishGpuClockOffsetManagementAsync`: an unreadable
        // uncertain submission is kept, and then blocks the write.
        if !management.relinquish() {
            return Prepared::Pending;
        }
        return Prepared::Proceed(Half::Relinquished);
    };
    // What the drift decision just read stands for the step's own read. A
    // lane that could not look there refused the step already.
    let current = match observed {
        Some(Observed::Offsets(offsets)) => Some(offsets),
        Some(Observed::NoOffsets) => None,
        Some(Observed::Blind) | None => management.read().as_ref().map(Capabilities::current),
    };
    if management.state() == State::SubmissionUncertain {
        return Prepared::Pending;
    }
    if firmware_unchanged {
        return Prepared::Proceed(if matches(tuning, current, management.state()) {
            Half::Matches(tuning)
        } else {
            Half::GpuOnly {
                tuning,
                initial: current,
                subject,
            }
        });
    }
    // Managed `PreflightGpuClockOffsets`: a disable reuses a reset the
    // device still holds as confirmed, without a query.
    if !tuning.enabled && management.has_confirmed_default_reset() {
        return Prepared::Proceed(Half::PairedReuse);
    }
    match management.preflight(tuning.effective(), tuning.enabled) {
        Ok(()) => Prepared::Proceed(Half::Paired(tuning)),
        Err(error) => match error.failure {
            Failure::Unavailable => Prepared::Refused {
                message: Subject::Performance.unavailable(&error.message),
                failed: false,
            },
            Failure::NotApplied | Failure::Indeterminate => Prepared::Refused {
                message: Subject::Performance.not_applied(&error.message),
                failed: true,
            },
        },
    }
}

/// What a reconciliation's drift decision needs to look at the GPU lane: the
/// lane, the lifecycle the step was admitted under and the request's
/// deadline, which bounds the observation.
#[derive(Clone)]
pub(super) struct Observer {
    lane: Arc<Lane>,
    boundary: Boundary,
    deadline: tokio::time::Instant,
}

impl Observer {
    pub(super) fn new(lane: Arc<Lane>, boundary: Boundary, deadline: tokio::time::Instant) -> Self {
        Self {
            lane,
            boundary,
            deadline,
        }
    }

    /// `Lane::observe` for the step at class `source`, bounded by what
    /// remains of the request less the reply margin.
    pub(super) fn observe(&self, source: i32) -> Observed {
        let budget = self
            .deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .saturating_sub(REPLY_MARGIN);
        let boundary = Boundary {
            source: Some(source),
            ..self.boundary
        };
        self.lane.observe(boundary, budget)
    }
}

pub(super) fn complete<N: Nvml>(management: &mut Management<N>, half: Half) -> Completed {
    match half {
        Half::Relinquished | Half::Matches(_) => {
            Completed::applied(&Subject::Performance.applied())
        }
        Half::GpuOnly {
            tuning,
            initial,
            subject,
        } => {
            match management.set(tuning.effective(), tuning.enabled) {
                Ok(_) => judged(management, tuning, subject),
                Err(error) => match error.failure {
                    Failure::Unavailable => Completed::blocked(subject.unavailable(&error.message)),
                    Failure::NotApplied => Completed::failed(subject.not_applied(&error.message)),
                    Failure::Indeterminate => {
                        resolve(
                            management,
                            tuning,
                            subject,
                            &error.message,
                            |current, state| {
                                // Managed `GpuClockOffsetsUnchangedAfterIndeterminateWrite`
                                // with the firmware half unchanged.
                                current.map(Capabilities::current) == initial
                                    && (current.is_some()
                                        || matches!(
                                            state,
                                            State::ResetConfirmed
                                                | State::RelinquishedDefaultConfirmed
                                        ))
                            },
                        )
                    }
                },
            }
        }
        Half::Paired(tuning) => paired(management, tuning),
        // The firmware readback confirmed the exit's destination, so the
        // half is decided as for an unchanged one and then submitted. A
        // relinquish an uncertain submission keeps is managed's pending
        // block, after the firmware exit.
        Half::Deferred(tuning) => {
            match prepare(management, tuning, true, None, Subject::Performance) {
                Prepared::Proceed(half) => complete(management, half),
                Prepared::Pending => Completed::blocked(PENDING),
                Prepared::Refused { message, failed } => Completed {
                    applied: false,
                    failed,
                    message,
                },
            }
        }
        Half::Unsupported => Completed::blocked(Subject::Performance.unsupported()),
        Half::PairedReuse => {
            // Managed `SetGpuClockOffsetManagementState(ResetConfirmed)`. A
            // reset no longer confirmed is submitted instead.
            if management.mark_reset_confirmed() {
                judged(
                    management,
                    Tuning {
                        enabled: false,
                        offsets: GpuClockOffsets::default(),
                    },
                    Subject::Performance,
                )
            } else {
                paired(
                    management,
                    Tuning {
                        enabled: false,
                        offsets: GpuClockOffsets::default(),
                    },
                )
            }
        }
    }
}

/// The paired submission after the firmware write (managed
/// `CompleteGpuClockOffsets`): any failure is indeterminate, since the
/// firmware half was applied.
fn paired<N: Nvml>(management: &mut Management<N>, tuning: Tuning) -> Completed {
    match management.submit(tuning.effective(), tuning.enabled) {
        Ok(_) => judged(management, tuning, Subject::Performance),
        // The firmware half changed, so the prior performance state is
        // never what remained (managed `PerformanceStateMatches`).
        Err(error) => resolve(
            management,
            tuning,
            Subject::Performance,
            &paired_detail(&error.message),
            |_, _| false,
        ),
    }
}

/// The final read after a completed setter (managed `ApplyScopedAsync`'s
/// `matches(final)`).
fn judged<N: Nvml>(management: &mut Management<N>, tuning: Tuning, subject: Subject) -> Completed {
    let current = management.read();
    if matches(
        tuning,
        current.as_ref().map(Capabilities::current),
        management.state(),
    ) {
        Completed::applied(&subject.applied())
    } else {
        Completed::failed(subject.readback_mismatch())
    }
}

/// Managed `ResolveIndeterminateWriteByReadbackAsync`
/// (`ControlCoordinator.cs:3172-3268`): one read-only read, never a replay.
fn resolve<N: Nvml>(
    management: &mut Management<N>,
    tuning: Tuning,
    subject: Subject,
    detail: &str,
    unchanged: impl FnOnce(Option<&Capabilities>, State) -> bool,
) -> Completed {
    let current = management.read();
    let state = management.state();
    let indeterminate = subject.indeterminate(detail);
    if matches(tuning, current.as_ref().map(Capabilities::current), state) {
        Completed::applied(&subject.applied_after_indeterminate())
    } else if current.is_none() && state == State::SubmissionUncertain {
        Completed::failed(format!(
            "{indeterminate} Fresh readback cannot confirm the GPU clock offsets."
        ))
    } else if unchanged(current.as_ref(), state) {
        Completed::failed(format!(
            "{indeterminate} Fresh readback confirmed that the prior performance state remained active."
        ))
    } else {
        Completed::failed(format!(
            "{indeterminate} Fresh readback did not match the requested or prior performance state."
        ))
    }
}

fn paired_detail(message: &str) -> String {
    format!("{PAIRED_FAILED} {message}")
}

#[cfg(test)]
#[path = "thermal_gpu_tests.rs"]
mod tests;
