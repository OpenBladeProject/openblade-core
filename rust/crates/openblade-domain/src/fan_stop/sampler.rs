//! Managed `So6120ServiceSafetySampler` and the pure admission conditions
//! of `So6120ServiceDutyPlatform`, `So6120ServiceAdmissionPolicies` and
//! `FanStopPowerTransitionPolicy` (`OpenBlade.FanStop.Guardian`,
//! `OpenBlade.Service`).
//!
//! One sampler cycle observes volatile admission, then, if admitted, reads
//! CPU and GPU temperatures. The host performs both reads and reports their
//! timestamps; this module decides. A cycle is a proof only while its whole
//! duration and its age at use stay within `MAXIMUM_SAMPLE_AGE`. A stale,
//! canceled, failed or incomplete cycle is unavailable, and any end is
//! sticky: a later healthy read never revives it.
//!
//! Every timestamp is a tick of one monotonic clock
//! (`super::TICKS_PER_SECOND` per second). Managed's policy reads its clock
//! inside `Observe`, immediately after the cycle's completion stamp; this
//! port passes that completion stamp, which a frozen test clock makes equal.

use super::eligibility::power;
use super::thermal::{self, Decision, Sample, ThermalPolicy};
use super::{EndReason, FanStopSettings, TICKS_PER_SECOND};
use std::string::String;

/// Managed `PollInterval`: the start-to-start cadence.
pub const POLL_INTERVAL: i64 = TICKS_PER_SECOND;
/// Managed `MaximumSampleAge`: a cycle's whole duration and its proof's age.
pub const MAXIMUM_SAMPLE_AGE: i64 = thermal::MAXIMUM_SAMPLE_AGE;
/// Managed `PowerObservationFresh`'s bound on a reused typed power read.
pub const POWER_OBSERVATION_AGE: i64 = 2 * TICKS_PER_SECOND;

/// Managed detail texts the sampler itself publishes.
pub mod detail {
    pub const NONE_COMPLETED: &str = "No safety observation has completed.";
    pub const PROOF_EXPIRED: &str = "Safety proof is missing, expired, or its sampler is stopped.";
    pub const INITIAL_UNBOUNDED: &str =
        "Initial safety observation did not complete within its bound.";
    pub const OWNED_UNBOUNDED: &str =
        "First owned safety observation did not complete within its bound.";
    pub const POWER_ENDED: &str = "Typed power observation no longer admits owned Stop.";
}

/// Managed `FanTemperatureReadings`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Reading {
    pub cpu: Option<i32>,
    pub gpu: Option<i32>,
    pub gpu_inactive: bool,
    pub gpu_powered_down: bool,
}

/// Managed `So6120ServiceVolatileAdmission`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VolatileAdmission {
    pub admitted: bool,
    pub failure: EndReason,
    pub detail: Option<String>,
}

/// Managed `So6120ServiceSafetySnapshot`: one immutable proof.
#[derive(Clone, Debug, PartialEq)]
pub struct SafetySnapshot {
    pub revision: i64,
    pub admission_started: i64,
    pub temperature_started: i64,
    pub completed: i64,
    pub owned: bool,
    pub admitted: bool,
    pub reading: Reading,
    pub sample_age: i64,
    pub canceled: bool,
    pub end_reason: EndReason,
    pub thermal_decision: Option<Decision>,
    pub detail: Option<String>,
}

/// A started cycle: its start stamp and whether it samples an owned Stop.
/// An in-flight entry sample stays an entry sample after the handoff.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cycle {
    pub started: i64,
    pub for_owned_stop: bool,
}

/// What the host observed for one cycle.
#[derive(Clone, Debug, PartialEq)]
pub struct CycleObservation {
    pub admission: VolatileAdmission,
    /// Stamped after volatile admission, before the temperature read.
    pub temperature_started: i64,
    /// `Reading::default()` when admission refused the read.
    pub reading: Reading,
    pub completed: i64,
    /// The cycle's own deadline or the sampler's stop fired.
    pub deadline_canceled: bool,
}

/// Managed `So6120ServiceSafetySampler`'s decisions, without its worker.
#[derive(Debug)]
pub struct SafetySampler {
    policy: ThermalPolicy,
    snapshot: SafetySnapshot,
    owned: bool,
    disposed: bool,
}

impl SafetySampler {
    /// `None` where managed's policy constructor throws.
    pub fn new(settings: FanStopSettings) -> Option<Self> {
        Some(Self {
            policy: ThermalPolicy::new(settings)?,
            snapshot: SafetySnapshot {
                revision: 0,
                admission_started: 0,
                temperature_started: 0,
                completed: 0,
                owned: false,
                admitted: false,
                reading: Reading::default(),
                sample_age: 0,
                canceled: false,
                end_reason: EndReason::None,
                thermal_decision: None,
                detail: Some(detail::NONE_COMPLETED.into()),
            },
            owned: false,
            disposed: false,
        })
    }

    /// Managed `Current`.
    pub fn current(&self) -> &SafetySnapshot {
        &self.snapshot
    }

    pub fn owned(&self) -> bool {
        self.owned
    }

    /// The worker's loop condition: `None` once stopped or ended.
    pub fn begin_cycle(&self, now: i64) -> Option<Cycle> {
        (!self.disposed && self.snapshot.end_reason == EndReason::None).then_some(Cycle {
            started: now,
            for_owned_stop: self.owned,
        })
    }

    /// Managed cycle completion: bounds, admission, then the entry or
    /// continuation thermal rules, published as the next revision.
    pub fn complete(&mut self, cycle: Cycle, observation: CycleObservation) {
        let whole_age = observation.completed - cycle.started;
        let thermal_age = observation.completed - observation.temperature_started;
        let valid = (0..=MAXIMUM_SAMPLE_AGE).contains(&whole_age) && !observation.deadline_canceled;
        let mut reason = EndReason::None;
        let mut decision = None;
        let mut admitted = false;
        if !valid {
            reason = EndReason::SafetyCondition;
        } else if !observation.admission.admitted {
            reason = observation.admission.failure;
        } else {
            let reading = observation.reading;
            let sample = Sample {
                cpu: reading.cpu,
                gpu: reading.gpu,
                gpu_inactive: reading.gpu_inactive,
                gpu_powered_down: reading.gpu_powered_down,
                age: thermal_age,
                canceled: false,
            };
            if cycle.for_owned_stop {
                admitted = self.policy.observe(observation.completed, &sample);
                decision = self.policy.terminal_decision().copied();
            } else {
                admitted = self.policy.admits_entry(&sample);
                decision = self.policy.entry_decision().copied();
            }
            if !admitted {
                reason = if cycle.for_owned_stop {
                    self.policy.end_reason()
                } else if decision.is_none() {
                    EndReason::SafetyCondition
                } else {
                    EndReason::ThermalThreshold
                };
            }
        }
        self.publish(SafetySnapshot {
            revision: 0,
            admission_started: cycle.started,
            temperature_started: observation.temperature_started,
            completed: observation.completed,
            owned: cycle.for_owned_stop,
            admitted,
            reading: observation.reading,
            sample_age: thermal_age,
            canceled: observation.deadline_canceled,
            end_reason: reason,
            thermal_decision: decision,
            detail: observation.admission.detail,
        });
    }

    /// A cycle that raised or outlived its bound: unless the sampler is
    /// stopping, Stop ends as a safety condition. `error` names the
    /// exception, as managed's detail does.
    pub fn fail_cycle(&mut self, error: &str) {
        if !self.disposed {
            self.end(
                EndReason::SafetyCondition,
                &std::format!("Safety observation failed ({error})."),
            );
        }
    }

    /// The wait before the next cycle: start-to-start, never negative;
    /// `None` once ended. Overdue cycles run at once, never concurrently.
    pub fn next_delay(&self, cycle: Cycle, now: i64) -> Option<i64> {
        (self.snapshot.end_reason == EndReason::None)
            .then(|| (POLL_INTERVAL - (now - cycle.started)).max(0))
    }

    /// Managed `ReadFresh`: the current proof while admitted and within its
    /// age; otherwise a sticky safety end. A later valid read does not
    /// extend an earlier proof.
    pub fn read_fresh(&mut self, now: i64) -> SafetySnapshot {
        if self.snapshot.end_reason != EndReason::None {
            return self.snapshot.clone();
        }
        let age = now - self.snapshot.admission_started;
        if !self.disposed
            && self.snapshot.revision != 0
            && self.snapshot.admitted
            && (0..=MAXIMUM_SAMPLE_AGE).contains(&age)
        {
            return self.snapshot.clone();
        }
        self.snapshot = SafetySnapshot {
            admitted: false,
            end_reason: EndReason::SafetyCondition,
            thermal_decision: None,
            detail: Some(detail::PROOF_EXPIRED.into()),
            ..self.snapshot.clone()
        };
        self.snapshot.clone()
    }

    /// Managed `End`: the first reason wins.
    pub fn end(&mut self, reason: EndReason, detail: &str) {
        if self.snapshot.end_reason != EndReason::None {
            return;
        }
        self.snapshot.admitted = false;
        self.snapshot.end_reason = reason;
        self.snapshot.thermal_decision = None;
        self.snapshot.detail = Some(detail.into());
    }

    /// Managed `BeginOwnedStopAsync`'s handoff: later cycles sample the
    /// owned Stop. A stopped sampler stays stopped.
    pub fn begin_owned_stop(&mut self) {
        if !self.disposed {
            self.owned = true;
        }
    }

    /// Managed `Dispose`: no further cycle, and no proof is fresh.
    pub fn dispose(&mut self) {
        self.disposed = true;
    }

    fn publish(&mut self, mut next: SafetySnapshot) {
        if self.snapshot.end_reason != EndReason::None {
            return;
        }
        next.revision = self.snapshot.revision + 1;
        self.snapshot = next;
    }
}

// ------------------------------------------------------ volatile admission

/// Managed `So6120SessionMetadata`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionMetadata {
    pub interactive: bool,
    pub process_session: i32,
    pub console_session: u32,
    pub ac_line_status: u8,
}

impl SessionMetadata {
    /// Managed `ActiveSession`: the bound console session, still active.
    pub fn active(&self, bound_console: u32) -> bool {
        !matches!(self.console_session, 0 | u32::MAX) && self.console_session == bound_console
    }

    /// The non-interactive service session on the bound active console.
    pub fn admitted(&self, bound_console: u32) -> bool {
        self.active(bound_console) && !self.interactive && self.process_session == 0
    }
}

/// Managed `So6120ServiceVolatileMetadata`, reduced to what admission reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VolatileMetadata<'a> {
    pub started: i64,
    pub completed: i64,
    pub session: SessionMetadata,
    pub controller_count: usize,
    /// `ServiceControllerStatus.Running` was observed.
    pub service_running: bool,
    pub writer_pids: &'a [i32],
}

/// Managed `ObserveVolatileAdmission`: chronological metadata within its
/// age, the bound session, a known AC line, no competing controller, and
/// the original Service as the only OpenBlade writer. The process identity
/// check runs last, only when everything else holds. A session change is
/// its own end reason; every other refusal is a safety condition.
pub fn volatile_admission(
    now: i64,
    metadata: &VolatileMetadata<'_>,
    bound_console: u32,
    service_pid: i32,
    original_service_running: impl FnOnce() -> bool,
) -> VolatileAdmission {
    let session_admitted = metadata.session.admitted(bound_console);
    let age = now - metadata.started;
    let admitted = metadata.started <= metadata.completed
        && (0..=MAXIMUM_SAMPLE_AGE).contains(&age)
        && session_admitted
        && matches!(metadata.session.ac_line_status, 0 | 1)
        && metadata.controller_count == 0
        && metadata.service_running
        && metadata.writer_pids == [service_pid]
        && original_service_running();
    VolatileAdmission {
        admitted,
        failure: if session_admitted {
            EndReason::SafetyCondition
        } else {
            EndReason::SessionChanged
        },
        detail: (!admitted).then(|| "stage=Volatile".into()),
    }
}

// ------------------------------------------------------------------- power

/// Managed `So6120ServicePowerReadPolicy.Classify`: an `AdapterPowerState`
/// wire value to a `PowerSource` wire value.
pub const fn classify(adapter_state: i32) -> i32 {
    match adapter_state {
        9 => power::BATTERY,
        2 | 3 | 11 => power::PLUGGED_IN,
        1 | 4..=8 | 12 => power::USB_C,
        _ => power::EXTERNAL_UNKNOWN,
    }
}

/// Managed `FanStopPowerTransition`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerTransition {
    Continue,
    VerifyOwnedStop,
    Automatic,
}

/// Managed `FanStopPowerTransitionPolicy.Evaluate`: an upgrade or an
/// unknown source hands control back to firmware; a lower source may keep
/// the owned Stop only after independent control readback.
pub const fn transition(previous: i32, current: i32) -> PowerTransition {
    const fn rank(source: i32) -> i32 {
        match source {
            power::PLUGGED_IN => 2,
            power::USB_C => 1,
            power::BATTERY => 0,
            _ => -1,
        }
    }
    let (before, after) = (rank(previous), rank(current));
    if before < 0 || after < 0 || after > before {
        PowerTransition::Automatic
    } else if after < before {
        PowerTransition::VerifyOwnedStop
    } else {
        PowerTransition::Continue
    }
}

/// Managed `PowerObservationFresh`: a completed typed power read stamped at
/// its start, at most two seconds old.
pub fn power_observation_fresh(now: i64, power_timestamp: Option<i64>) -> bool {
    power_timestamp.is_some_and(|observed| (0..=POWER_OBSERVATION_AGE).contains(&(now - observed)))
}

/// Managed `RefreshEntryAdmission`'s reuse rule: a fresh typed power read is
/// reused only while Windows still reports AC online.
pub fn entry_needs_power_read(power_fresh: bool, ac_line_status: u8) -> bool {
    !power_fresh || ac_line_status != 1
}

/// The Stop entry power gate (`Program.cs` and `RefreshEntryAdmission` /
/// `CachedEntryAdmission` in `So6120ServiceDutyPlatform.cs`): entry needs a
/// resolved USB-C source.
///
/// This is evidence scope, not a firmware command contract. The attended
/// trials and the caller-loss validation cover the `91/91 -> 0/0 -> Auto`
/// sequence on exact RZ09-0581 at USB-C Balanced only
/// (`docs/so6120-fan-stop-crash-recovery.md`, introduction), and managed
/// says the same of the captured selector: "Auto is this experiment's scope,
/// not a firmware prerequisite" (`So6120DirectDutyCoordinator.cs`,
/// `EnterCore`); `FanStopController` describes Stop scope as "the reviewed
/// exact SO6120 USB-C Balanced path". No reviewed source makes the Stop or
/// Auto commands depend on the adapter. The port keeps managed's gate for
/// parity; widening it needs attended validation and an owner decision.
pub const fn entry_power_admitted(observed: i32) -> bool {
    observed == power::USB_C
}

/// Managed `ContinueStopAdmission`'s power rule: a resolved USB-C or
/// battery source keeps an owned Stop; anything else ends it.
pub const fn continuation_power_admitted(power_unresolved: bool, observed: i32) -> bool {
    !power_unresolved && matches!(observed, power::USB_C | power::BATTERY)
}

/// Managed `CachedEntryAdmission`: the publication-time entry check over
/// existing observations, with no new read.
pub fn cached_entry_admitted(
    session: &SessionMetadata,
    bound_console: u32,
    power_unresolved: bool,
    power_fresh: bool,
    safety_admitted: bool,
    observed: i32,
) -> bool {
    session.admitted(bound_console)
        && session.ac_line_status == 1
        && !power_unresolved
        && power_fresh
        && safety_admitted
        && entry_power_admitted(observed)
}

/// Managed `ContinueStopAdmission`: the owned proof and the power rule. A
/// power refusal ends the sampler with `PowerChanged`.
pub fn continue_stop_admitted(
    sampler: &mut SafetySampler,
    now: i64,
    power_unresolved: bool,
    observed: i32,
) -> bool {
    let sample = sampler.read_fresh(now);
    if !sample.admitted || !sample.owned {
        return false;
    }
    if !continuation_power_admitted(power_unresolved, observed) {
        sampler.end(EndReason::PowerChanged, detail::POWER_ENDED);
        return false;
    }
    true
}

/// Managed `So6120ServiceOwnedPowerMonitor`: power refreshes between
/// resolved native operations. A refusal is sticky. A power read or an
/// ownership verification that raises ends the monitor too, and the error
/// propagates; [`OwnedStopStep`] says what the caller does with it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OwnedPowerMonitor {
    current: i32,
    end_reason: EndReason,
    ended: bool,
}

/// The typed effects the monitor asks for.
pub trait PowerHooks {
    type Error;
    fn continuation(&mut self) -> bool;
    fn read_power(&mut self) -> Result<i32, Self::Error>;
    /// Reads the owned Stop back. `Ok(false)` is a confirmed read that no
    /// longer shows it; `Err` is a read that did not confirm anything.
    fn verify_owned_stopped(&mut self) -> Result<bool, Self::Error>;
}

/// What the guardian does with one monitor refresh while it owns Stop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnedStopStep<E> {
    /// Keep holding Stop.
    Hold,
    /// A confirmed refusal: hand the fans back to Auto.
    ReturnToAutomatic,
    /// The refresh raised. An owned Stop has already mutated, so managed
    /// `Program` reaches its catch and publishes `RecoveryRequired`
    /// without Auto: the state needs read-only reconciliation first.
    RecoveryRequired(E),
}

impl<E> From<Result<bool, E>> for OwnedStopStep<E> {
    fn from(refresh: Result<bool, E>) -> Self {
        match refresh {
            Ok(true) => Self::Hold,
            Ok(false) => Self::ReturnToAutomatic,
            Err(error) => Self::RecoveryRequired(error),
        }
    }
}

impl OwnedPowerMonitor {
    pub const fn new(initial: i32) -> Self {
        Self {
            current: initial,
            end_reason: EndReason::None,
            ended: false,
        }
    }

    pub const fn current(&self) -> i32 {
        self.current
    }

    pub const fn end_reason(&self) -> EndReason {
        self.end_reason
    }

    /// Managed `BeforeCoastObservation`: the caller's mandatory coast
    /// observation verifies a lower source.
    pub fn before_coast_observation<H: PowerHooks>(
        &mut self,
        hooks: &mut H,
    ) -> Result<bool, H::Error> {
        self.refresh(hooks, true)
    }

    /// Managed `BeforeHeldStop`.
    pub fn before_held_stop<H: PowerHooks>(&mut self, hooks: &mut H) -> Result<bool, H::Error> {
        self.refresh(hooks, false)
    }

    fn refresh<H: PowerHooks>(
        &mut self,
        hooks: &mut H,
        verification_follows: bool,
    ) -> Result<bool, H::Error> {
        if self.ended {
            return Ok(false);
        }
        match self.refresh_core(hooks, verification_follows) {
            Ok(admitted) => {
                self.ended = !admitted;
                Ok(admitted)
            }
            Err(error) => {
                self.ended = true;
                Err(error)
            }
        }
    }

    fn refresh_core<H: PowerHooks>(
        &mut self,
        hooks: &mut H,
        verification_follows: bool,
    ) -> Result<bool, H::Error> {
        if !hooks.continuation() {
            return Ok(false);
        }
        let next = hooks.read_power()?;
        if !hooks.continuation() {
            return Ok(false);
        }
        let step = transition(self.current, next);
        if step == PowerTransition::Automatic {
            self.end_reason = EndReason::PowerChanged;
            return Ok(false);
        }
        self.current = next;
        if step == PowerTransition::VerifyOwnedStop && !verification_follows {
            if !hooks.verify_owned_stopped()? || !hooks.continuation() {
                return Ok(false);
            }
            // The verification can take seconds: recheck before holding
            // Stop, without adding another verification.
            let after = hooks.read_power()?;
            if !hooks.continuation() {
                return Ok(false);
            }
            if transition(self.current, after) != PowerTransition::Continue {
                self.end_reason = EndReason::PowerChanged;
                return Ok(false);
            }
            self.current = after;
        }
        Ok(true)
    }
}
