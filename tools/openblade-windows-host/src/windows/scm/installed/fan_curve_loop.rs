//! ManualCurve maintenance: managed `ServiceFanCurveLoop` and
//! `MaintainFanCurveAsync` (`ServiceControlRuntime.cs` 2996-3268) as one
//! run of the loop the readiness serve loop starts every [`INTERVAL`]
//! (`Runtime::maintain_fan_curve`).
//!
//! A curve is entered by the ordinary fan paths: an explicit ManualCurve
//! request, or a reconciliation of saved ManualCurve intent, writes both fans
//! at the range maximum under the v4 fan record (`fan_history::CURVE_CONTRACT`).
//! A run steps only such an owner's manual fans. It checks managed's
//! preconditions without reading the device, samples both temperatures
//! outside the operation gate (`ReadSource::fan_curve_temperatures`),
//! filters them once (`fan_curve::Filter`) and computes the targets the
//! owner's saved curve gives. Targets equal to the owner's are not
//! rewritten unless the loop reset since its last applied step (managed
//! `ClearLastFanCurveTargets`), so a run admitted again writes once even
//! where its targets equal the record's. Otherwise, under the gate, the step is an ordinary fan write
//! (`Runtime::apply_fan_locked`): a reconciliation of saved intent at the
//! external classes, with every per-write admission, readback and
//! stop-on-ambiguity path, a drift decision that preserves external changes,
//! and this loop's scope (`Guard`). The step computes its own targets from
//! the curve it resolves afresh and writes one target pair, never a state
//! pair (`Plan::curve`).
//!
//! A step that may have been submitted without confirmation halts the loop:
//! nothing is replayed, the store's fence is reconciled read-only as for
//! every writer, and the loop resumes only after another fan write
//! establishes a fresh owner. Until then the status says so (`HALTED`), also
//! once a look has settled the step's row (`fan::settlement`): the fans keep
//! the speeds they have. A refusal with nothing submitted resets the
//! filter, and the next run starts over, as managed's does.
//!
//! While a step's prereads get no reply, the next steps wait
//! (`step_spacing`): each unanswered request spends one of the process's
//! transaction IDs, which a step every second would use up in minutes. The
//! runs keep sampling meanwhile, so the first step after the device answers
//! again, at most 15 s later, carries the current target or the fail-safe
//! maximum. A silent device could not have taken that write either.
//!
//! # Deviations
//!
//! - Battery runs no curve (`Plan::curve`), and there this loop writes
//!   nothing. Managed's loop hands owned curve fans back itself when the
//!   curve stops being admitted; native leaves that to the power-source
//!   trigger's reconciliation, which applies the battery profile's fans
//!   (`thermal_storage::curve_waits`), and to an explicit Automatic request
//!   or Stop. Until the reconciliation has written, the fans keep their last
//!   curve targets. External power enters the curve again at its maximum.
//! - A run that gets no sample within [`SAMPLE_BUDGET`] writes nothing; once
//!   no sample has arrived for [`STALE_SAMPLE`] the run treats the CPU
//!   temperature as unavailable, which forces the fail-safe maximum.
//!   Managed's source always answers, with missing readings where a sensor
//!   failed.
//! - Managed tries a target whose preread failed once more after 5 s and then
//!   drops its fan ownership (`exactFanControlOwnership`), so its curve stays
//!   stopped until another fan write. Native keeps the owner and tries again
//!   at the waits above, so the curve and its fail-safe come back by
//!   themselves.
//! - Unclassified external power writes nothing: a native reconciliation
//!   applies saved intent only on a classified class, where managed admits
//!   the curve with fresh AC presence.
//! - The halt after an uncertain step ends at any fresh owner this loop
//!   did not make, where managed names an explicit fan action. Besides an
//!   explicit request, that is a reconciliation's curve entry, which happens
//!   only where no running curve matches (`FanPermit::curve_running`): the
//!   saved curve changed, the fans read Automatic, the owner is gone, was
//!   handed back or is another user's, or the drift tracker did not own the
//!   manual fans before the reconciliation's reading, as after a fan change
//!   outside OpenBlade. Either write passes the full admission and needs the
//!   store's fence settled first.
//! - Managed says once that it will not replay the step, and lists the fans as
//!   changed outside OpenBlade until an explicit fan action. Native says it in
//!   every status while the halt holds, and lists no change: the fans run
//!   OpenBlade's own speeds, and a change listed would end the ownership that
//!   the hand-back and the next reconciliation go by.
use super::super::fan::{CurveOwner, CurveSample, curve_targets};
use super::*;
use crate::installed::readiness::mailbox_read::{
    ReadSource,
    step_spacing::{self, Spacing},
};
use openblade_domain::fan_curve::{Filter, Temperatures};
use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};

/// Managed's `PeriodicTimer(1 s)`.
pub(in super::super::super) const INTERVAL: Duration = Duration::from_secs(1);
/// What a run waits for both temperature workers.
const SAMPLE_BUDGET: Duration = Duration::from_secs(2);
/// No sample for this long reads as an unavailable CPU temperature: the
/// filter's own maximum gap (`fan_curve::MAXIMUM_SAMPLE_GAP_TICKS`).
const STALE_SAMPLE: Duration = Duration::from_secs(10);
/// What a run's write waits for the operation gate, as the automatic Fan
/// Stop monitor's decision does; a gate held longer skips the run.
const DECISION_WAIT: Duration = Duration::from_millis(500);
/// A step's deadline, a reconciliation step's.
const STEP_BUDGET: Duration = crate::service_frame::RECONCILE_BUDGET;
/// The domain of the trigger id each step's journal id derives from.
const REQUEST_DOMAIN: &str = "OpenBlade.FanCurve\n";
/// Managed's fail-safe status messages.
pub(in super::super::super) const CPU_UNAVAILABLE: &str =
    "Manual fan curve is using maximum speed because CPU package temperature is unavailable.";
pub(in super::super::super) const THERMAL_SAFETY: &str =
    "Manual fan curve is using maximum speed for thermal safety.";

/// Managed's sentence for a step whose submission stayed uncertain
/// (`MaintainFanCurveAsync`, ServiceControlRuntime.cs 3220).
pub(in super::super::super) const HALTED: &str = "Automatic fan-curve maintenance will not replay the target write until an explicit fan action establishes fresh ownership.";

/// A temperature sample a run awaits: `None` when the workers did not
/// answer within the bound.
pub(in super::super::super) type Sampled = Pin<Box<dyn Future<Output = Option<Temperatures>>>>;

/// Where a run's samples come from: the reader's temperature workers, or a
/// test's script.
pub(in super::super::super) trait Sampler {
    /// The sample to await, bounded by `until`; `None` when no worker takes
    /// the request.
    fn sample(&self, reader: &ReadSource, until: Instant) -> Option<Sampled>;
}

/// The reader's CPU and GPU workers (`ReadSource::fan_curve_temperatures`).
#[cfg_attr(test, allow(dead_code))]
struct Workers;

impl Sampler for Workers {
    fn sample(&self, reader: &ReadSource, until: Instant) -> Option<Sampled> {
        let sample = reader.fan_curve_temperatures(until)?;
        Some(Box::pin(sample))
    }
}

/// The loop's state on one runtime.
pub(in super::super) struct Loop {
    sampler: Box<dyn Sampler>,
    /// Set at Stop: no run starts and no write of a step in progress is
    /// admitted after it (`Guard`).
    stop: Arc<AtomicBool>,
    /// The filter's clock origin.
    epoch: Instant,
    filter: RefCell<Filter>,
    /// The last sample, or the start of the current admission: the stale
    /// rule counts from it.
    sampled: Cell<Option<Instant>>,
    /// The owner's journal id and the step's own when a step may have been
    /// submitted without confirmation: nothing is written until another fan
    /// write establishes an owner that is neither.
    halted: RefCell<Option<[String; 2]>>,
    /// Whether the owner's record targets are not known to run: set at the
    /// start and at every reset, cleared by an applied step. While it holds a
    /// run writes even targets equal to the record's, the fail-safe maximum
    /// included, as managed writes after `ClearLastFanCurveTargets`.
    stale: Cell<bool>,
    /// The wait after a step whose prereads got no reply.
    spacing: Spacing,
}

impl Loop {
    pub(in super::super) fn new(sampler: Box<dyn Sampler>) -> Self {
        Self {
            sampler,
            stop: Arc::default(),
            epoch: Instant::now(),
            filter: RefCell::new(Filter::new()),
            sampled: Cell::new(None),
            halted: RefCell::new(None),
            stale: Cell::new(true),
            spacing: Spacing::default(),
        }
    }
    /// The reader's workers.
    #[cfg_attr(test, allow(dead_code))]
    pub(in super::super) fn workers() -> Self {
        Self::new(Box::new(Workers))
    }
    /// Managed `ClearLastFanCurveTargets`: the next admitted run seeds the
    /// filter again and writes its targets even when they equal the record's.
    fn reset(&self) {
        self.filter.borrow_mut().reset();
        self.sampled.set(None);
        self.stale.set(true);
    }
    /// Whether the halt still holds for the owner `request`: it ends at a
    /// fresh owner that no step of this loop made. No step runs while it
    /// holds, so the owner it was set at and the halted step are the only
    /// owners this loop can have made.
    fn halted_for(&self, request: &str) -> bool {
        let mut halted = self.halted.borrow_mut();
        match halted.as_ref() {
            None => false,
            Some(made) if made.iter().any(|at| at == request) => true,
            Some(_) => {
                *halted = None;
                false
            }
        }
    }
}

/// One step's write admission (`thermal_drift::Scope`): it declares the
/// fans only, and closes at Stop or at its first refusal.
struct Guard {
    stop: Arc<AtomicBool>,
    refused: AtomicBool,
}

impl thermal_drift::Scope for Guard {
    fn declares(&self, fans: bool) -> bool {
        fans
    }
    fn open(&self) -> bool {
        !self.stop.load(Ordering::Acquire) && !self.refused.load(Ordering::Acquire)
    }
    fn admits(&self, fans: bool) -> bool {
        let admitted = self.open() && fans;
        if !admitted {
            self.refused.store(true, Ordering::Release);
        }
        admitted
    }
}

/// What one run leaves for its caller: a step's status to publish, and the
/// fail-safe message a confirmed maximum carries.
#[derive(Default)]
pub(in super::super::super) struct Curved {
    pub(in super::super::super) snapshot: Option<Snapshot>,
    pub(in super::super::super) message: Option<&'static str>,
}

/// The journal id of one step: a GUID, as the journal requires, through
/// `step_id` over a trigger id distinct across steps and Service restarts
/// (the process id, the wall clock and a process-wide counter), as
/// `lifecycle_request`'s.
fn curve_request() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    super::step_id(
        &format!(
            "{REQUEST_DOMAIN}{}\n{at}\n{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ),
        "fans",
    )
}

/// The fail-safe message for a raw sample, managed's: a missing CPU names
/// the CPU, anything else is thermal safety.
fn fail_safe_message(raw: &Temperatures) -> &'static str {
    if raw.cpu.is_none() {
        CPU_UNAVAILABLE
    } else {
        THERMAL_SAFETY
    }
}

impl Runtime {
    /// Stops the loop: no run starts and no write of a step in progress is
    /// admitted after this.
    pub(in super::super::super) fn stop_fan_curve(&self) {
        if let Some(loop_) = self.fan_curve.get() {
            loop_.stop.store(true, Ordering::Release);
        }
    }

    /// Runs the loop with `sampler` as its temperature source.
    #[cfg(test)]
    pub(in super::super::super) fn run_fan_curve(&self, sampler: Box<dyn Sampler>) {
        assert!(self.fan_curve.set(Loop::new(sampler)).is_ok());
    }
    /// `HALTED` while the loop is halted and the fans are still those of the
    /// owner it halted at or of the halted step.
    pub(in super::super) fn halted_curve(&self) -> Option<&'static str> {
        let halted = self.fan_curve.get()?.halted.borrow();
        let owner = self.fan_owner_request()?;
        halted.as_ref()?.contains(&owner).then_some(HALTED)
    }
    /// Whether a step left the loop halted.
    #[cfg(test)]
    pub(in super::super::super) fn fan_curve_halted(&self) -> bool {
        self.fan_curve
            .get()
            .is_some_and(|loop_| loop_.halted.borrow().is_some())
    }

    /// Managed's preconditions for the curve owner, read without the device:
    /// the gate clear and no lifecycle cause owed, Fan Stop holding nothing,
    /// a live curve owner whose pair has settled its startup and debts, its
    /// store unfenced, its manual fans exactly owned (`Runtime::owned_curve`,
    /// the rule a reconciliation's running-curve match shares) and confirmed, HyperBoost
    /// confirmed inactive, no potential competing controller and no battery.
    /// `None` resets the loop.
    ///
    /// The confirmed fans and HyperBoost come from the reader's retained last
    /// thermal observation, as managed's retained confirmed state does: the
    /// publication drops them once its read expires (`RETENTION_WINDOW`) while
    /// a client subscribes, and the loop requests no read. Each step reads
    /// firmware again under its own admission. The decoder reports HyperBoost
    /// on the 0581, so an unknown state is not admitted, as managed requires a
    /// confirmed inactive one.
    fn curve_admitted(
        &self,
        loop_: &Loop,
        reader: &ReadSource,
        status: &Snapshot,
    ) -> Option<CurveOwner> {
        if self.gate() == Gate::Low || self.lifecycle_pending() {
            return None;
        }
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if self.fan_stop_holds_fans() {
            return None;
        }
        let owner = self.owned_curve()?;
        let key = (owner.sid.clone(), owner.session);
        let admitted = !loop_.halted_for(&owner.request)
            && !self.starting(&owner.sid)
            && self.debt(&key) == Debt::Settled
            && !owner.storage.pending()
            && reader.confirmed_manual_fans()
            && reader.confirmed_hyper_boost() == Some(false)
            && !status.names_potential_controllers()
            && status.thermal_power_source() != BATTERY;
        admitted.then_some(owner)
    }

    /// One run of the curve loop over the latest publication `status`. Only
    /// fatal admission evidence is an error.
    pub(in super::super::super) async fn maintain_fan_curve(
        &self,
        mailbox: &MailboxSource,
        status: impl Fn() -> Snapshot,
    ) -> io::Result<Curved> {
        let Some(loop_) = self.fan_curve.get() else {
            return Ok(Curved::default());
        };
        if loop_.stop.load(Ordering::Acquire) {
            return Ok(Curved::default());
        }
        verify_retained_failure(&self.fatal)?;
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(Curved::default());
        };
        let Some(owner) = self.curve_admitted(loop_, reader, &status()) else {
            loop_.reset();
            return Ok(Curved::default());
        };
        // The stale rule counts from the first admitted run.
        let started = Instant::now();
        if loop_.sampled.get().is_none() {
            loop_.sampled.set(Some(started));
        }
        let sample = match loop_.sampler.sample(reader, started + SAMPLE_BUDGET) {
            Some(sample) => sample.await,
            None => None,
        };
        let now = Instant::now();
        let raw = match sample {
            Some(raw) => {
                loop_.sampled.set(Some(now));
                raw
            }
            None if loop_
                .sampled
                .get()
                .is_some_and(|at| now.saturating_duration_since(at) < STALE_SAMPLE) =>
            {
                return Ok(Curved::default());
            }
            // No sample for the stale span: the CPU temperature is
            // unavailable, which forces the fail-safe maximum.
            None => Temperatures::default(),
        };
        let ticks = i64::try_from(now.saturating_duration_since(loop_.epoch).as_nanos() / 100)
            .unwrap_or(i64::MAX);
        let filtered = loop_.filter.borrow_mut().filter(ticks, raw);
        let sample = CurveSample { raw, filtered };
        let Some(targets) = curve_targets(&owner.settings, sample) else {
            loop_.reset();
            return Ok(Curved::default());
        };
        // Managed: targets equal to the last applied ones are not rewritten.
        // A fail-safe maximum already applied still publishes its notice.
        // After a reset the record's targets are not trusted: the fans may
        // have left them while the curve was not admitted.
        if !loop_.stale.get() && targets.pair == owner.targets {
            return Ok(Curved {
                snapshot: None,
                message: targets.fail_safe.then(|| fail_safe_message(&raw)),
            });
        }
        if loop_.spacing.waits(reader.answers(), Instant::now()) {
            return Ok(Curved::default());
        }
        let Ok(_serial) = tokio::time::timeout(DECISION_WAIT, self.gate.lock()).await else {
            return Ok(Curved::default());
        };
        verify_retained_failure(&self.fatal)?;
        // Everything is judged again under the gate: a write may have run
        // while the sample was taken.
        let Some(held) = self.curve_admitted(loop_, reader, &status()) else {
            loop_.reset();
            return Ok(Curved::default());
        };
        if held.request != owner.request || loop_.stop.load(Ordering::Acquire) {
            return Ok(Curved::default());
        }
        // The console session's interactive user must still be the owner's.
        let Some(pair) = self
            .lifecycle_pair()
            .filter(|pair| pair.sid == held.sid && pair.session == held.session)
        else {
            loop_.reset();
            return Ok(Curved::default());
        };
        let request = curve_request();
        let guard = Arc::new(Guard {
            stop: loop_.stop.clone(),
            refused: AtomicBool::new(false),
        });
        let transition = Arc::new(
            thermal_drift::Transition::new(
                self.drift.clone(),
                thermal_drift::Mode::WithPrior,
                false,
                Instant::now(),
            )
            .scoped(Some(guard)),
        );
        let before = reader.answers();
        let deadline = Instant::now() + STEP_BUDGET;
        let step = self.apply_fan_locked(
            mailbox.clone(),
            FanRequest {
                // As a lifecycle attempt's: an interactive user controlling
                // the console session, checked again by the step's capture
                // and every write's authorization.
                caller: Caller {
                    pid: Some(pair.pid),
                    logon: Logon::Interactive,
                    session: pair.session,
                    control_session: Some(pair.session),
                },
                sid: pair.sid.clone(),
                request: request.clone(),
                value: None,
                settings: None,
                deadline,
                status: status(),
                curve: Some(sample),
                transition: Some(transition),
            },
            // The external classes: battery runs no curve, and an
            // unclassified reading applies no saved intent.
            super::super::fan::FanStep::Reconcile(Classes::of([0, 2])),
        );
        // As a reconciliation step: dropped at its bound, with the worker and
        // permit it registered left to settle (`reconcile_locked`).
        let stepped = timeout_at(deadline + crate::service_frame::RECONCILE_MARGIN, step).await;
        let possible = submission_possible(&held.storage, &request) || held.storage.pending();
        let stepped = match stepped {
            Ok(stepped) => Some(stepped?),
            Err(_) => None,
        };
        let applied = stepped
            .as_ref()
            .is_some_and(|stepped| stepped.outcome.status == 1)
            && self
                .curve_owner()
                .is_some_and(|owner| owner.request == request);
        if applied {
            loop_.spacing.answered();
            loop_.stale.set(false);
            return Ok(Curved {
                snapshot: stepped.and_then(|stepped| stepped.snapshot),
                message: targets.fail_safe.then(|| fail_safe_message(&raw)),
            });
        }
        if possible {
            // Never replayed: the store's fence is reconciled read-only, and
            // only a fresh owner ends the halt.
            *loop_.halted.borrow_mut() = Some([held.request, request]);
            // A setter goes out only after answered prereads, and no try
            // follows until then.
            loop_.spacing.answered();
        } else {
            loop_
                .spacing
                .failed(step_spacing::LOOP, before, reader.answers(), Instant::now());
        }
        loop_.reset();
        Ok(Curved {
            snapshot: stepped.and_then(|stepped| stepped.snapshot),
            message: None,
        })
    }
}

#[cfg(test)]
#[path = "fan_curve_loop_tests.rs"]
mod tests;
