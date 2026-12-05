//! Managed `So6120DirectDutyCoordinator`, `So6120DirectDutyAutoExit` and
//! `So6120DutyWorkflow` (`OpenBlade.FanStop.Core/So6120DirectDutyCoordinator.cs`),
//! with the session's pure submission rules (`So6120DirectDutySession.cs`,
//! `So6120OwnedStopSession.cs`).
//!
//! The coordinator decides; its [`Boundary`] acts. Each effect is a typed
//! call: claim entry or exit, read the duty snapshot, record an intent,
//! admit a write, submit one owned field's change and confirm it, record a
//! non-submission, a checkpoint or a fence. Nothing here names a port or a
//! mailbox command, and the only writes are the owned direct-duty fields in
//! their fixed entry and handback orders.
//!
//! The decisions are managed's:
//! - an intent is recorded before every submission, and a fresh expected
//!   snapshot is observed after admission and before the write;
//! - a write is confirmed only by its transaction and then by a full
//!   snapshot that shows exactly the new controls; anything less fences;
//! - a write known not to have been submitted is recorded as such and stops
//!   the operation without a fence, so Auto may still be attempted;
//! - an unresolved read, write or record fences: no later command, retry or
//!   alternate writer is admitted ([`DutyOperation::fenced`]);
//! - entry and exit are each attempted once per operation, and exit only
//!   from the latest confirmed checkpoint;
//! - Auto restores the captured selector first, then every other owned
//!   field, each from the checkpoint's baseline.

use super::TICKS_PER_SECOND;
use super::journal::{
    Checkpoint, Controls, DutyFailure, MailboxResult, Mutation, Observation, Owner, Plan, Register,
    mailbox_failure, owned, port_effect, port_operation, profile,
};
use std::vec::Vec;

/// Managed `So6120DutyIoDisposition`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Disposition {
    Confirmed,
    DefinitelyUnsubmitted,
    Unresolved,
}

/// Managed `So6120DutyReadResult`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadResult {
    pub disposition: Disposition,
    pub observation: Option<Observation>,
}

/// Managed `So6120DutyWriteResult`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WriteResult {
    pub disposition: Disposition,
    pub transaction: Option<MailboxResult>,
}

/// A boundary call that raised instead of returning: its effect is unknown.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Raised;

/// Managed `ISo6120DirectDutyBoundary`: the typed effects the coordinator
/// asks for. `false` from a claim or record guarantees nothing was claimed
/// or submitted; `Err` leaves it unknown.
pub trait Boundary {
    /// Whether the caller asked to stop; checked between effects.
    fn cancelled(&mut self) -> bool;
    fn claim_entry(&mut self, owner: &Owner, captured_profile: i32) -> Result<bool, Raised>;
    fn claim_exit(&mut self, checkpoint: &Checkpoint) -> Result<bool, Raised>;
    /// One full duty snapshot.
    fn read_duty(&mut self) -> Result<ReadResult, Raised>;
    fn record_intent(
        &mut self,
        owner: &Owner,
        mutation: &Mutation,
        observation: &Observation,
    ) -> Result<bool, Raised>;
    fn admit_write(&mut self, owner: &Owner, mutation: &Mutation) -> Result<bool, Raised>;
    /// Submits `mutation` observed as `before`, and confirms its byte.
    fn submit(&mut self, mutation: &Mutation, before: &Observation) -> Result<WriteResult, Raised>;
    fn record_not_submitted(
        &mut self,
        owner: &Owner,
        mutation: &Mutation,
        reason: DutyFailure,
    ) -> Result<bool, Raised>;
    fn record_checkpoint(&mut self, checkpoint: &Checkpoint) -> Result<bool, Raised>;
    /// Called after the in-process fence is set; performs no hardware I/O.
    fn record_fence(&mut self, owner: &Owner, reason: DutyFailure) -> Result<bool, Raised>;
}

/// Managed `So6120DutyResult`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DutyResult {
    pub failure: DutyFailure,
    pub cleanup_checkpoint: Option<Checkpoint>,
    pub direct_entry_confirmed: bool,
    pub normal_mode_observed: bool,
    pub cleanup_confirmed: bool,
    pub commands_fenced: bool,
    pub durable_fence_confirmed: bool,
    pub permission_publication_possible: bool,
    pub permission_enabled_confirmed: bool,
    pub permission_restored_confirmed: bool,
    pub observations: Vec<Observation>,
    pub writes: Vec<WriteResult>,
}

impl DutyResult {
    pub fn success(&self) -> bool {
        self.failure == DutyFailure::None
    }

    pub fn permission_exposure_may_remain(&self) -> bool {
        self.permission_publication_possible && !self.permission_restored_confirmed
    }
}

/// Managed `EnterPrepared`'s PWM observation budget.
pub const PREPARED_PWM_OBSERVATIONS: i32 = 2;

/// The requested direct duty: two fans, or three on three-fan firmware.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Duties {
    pub first: u8,
    pub second: u8,
    pub third: Option<u8>,
}

impl Duties {
    /// The owned Stop's destination: zero on both fans.
    pub const STOP: Self = Self {
        first: 0,
        second: 0,
        third: None,
    };
}

/// Managed `So6120DirectDutyOperation`: one owner's entry and exit, sharing
/// every checkpoint. It refuses stale-checkpoint reuse in this process; the
/// boundary's journal owns durable fencing across processes.
#[derive(Debug)]
pub struct DutyOperation<B: Boundary> {
    owner: Owner,
    boundary: B,
    three_channels: bool,
    latest: Option<Checkpoint>,
    durable_fence_confirmed: bool,
    fenced: bool,
    entry_started: bool,
    entry_finished: bool,
    exit_started: bool,
    observation_sequence: i64,
    observation_timestamp: i64,
    direct_entry_confirmed: bool,
    permission_publication_possible: bool,
    permission_enabled_confirmed: bool,
    permission_restored_confirmed: bool,
}

/// How a step left the workflow: managed's `So6120DutyStopped`, or an
/// exception the boundary raised outside any wrapped call.
enum Escape {
    Stopped(DutyFailure),
    Raised,
}

impl From<Raised> for Escape {
    fn from(_: Raised) -> Self {
        Self::Raised
    }
}

/// Managed `So6120DutyWorkflow`: one entry's or exit's observations,
/// writes and checkpoint.
#[derive(Default)]
struct Workflow {
    observations: Vec<Observation>,
    writes: Vec<WriteResult>,
    checkpoint: Option<Checkpoint>,
    normal_mode_observed: bool,
    cleanup_confirmed: bool,
}

impl<B: Boundary> DutyOperation<B> {
    pub fn new(owner: Owner, boundary: B, three_channels: bool) -> Self {
        Self {
            owner,
            boundary,
            three_channels,
            latest: None,
            durable_fence_confirmed: false,
            fenced: false,
            entry_started: false,
            entry_finished: false,
            exit_started: false,
            observation_sequence: 0,
            observation_timestamp: 0,
            direct_entry_confirmed: false,
            permission_publication_possible: false,
            permission_enabled_confirmed: false,
            permission_restored_confirmed: false,
        }
    }

    pub fn boundary(&self) -> &B {
        &self.boundary
    }
    pub fn boundary_mut(&mut self) -> &mut B {
        &mut self.boundary
    }
    pub fn into_boundary(self) -> B {
        self.boundary
    }
    /// The latest confirmed checkpoint: the only one Auto may start from.
    pub fn latest(&self) -> Option<&Checkpoint> {
        self.latest.as_ref()
    }
    /// The most boundary calls this operation's [`DutyOperation::restore`]
    /// makes.
    pub fn restore_calls(&self) -> RestoreCalls {
        RestoreCalls::most(self.three_channels)
    }
    /// Set by any unresolved outcome; no later command is admitted.
    pub fn fenced(&self) -> bool {
        self.fenced
    }
    pub fn durable_fence_confirmed(&self) -> bool {
        self.durable_fence_confirmed
    }

    /// Managed `Fence`: once, then record it; a failed record leaves the
    /// in-process fence without a durable one.
    pub fn fence(&mut self, reason: DutyFailure) {
        if self.fenced {
            return;
        }
        self.fenced = true;
        self.durable_fence_confirmed = self
            .boundary
            .record_fence(&self.owner, reason)
            .unwrap_or(false);
    }

    fn accept_observation(&mut self, observation: &Observation) -> bool {
        if self.fenced
            || observation.owner != self.owner
            || observation.sequence <= self.observation_sequence
            || observation.started_timestamp < self.observation_timestamp
            || observation.completed_timestamp < observation.started_timestamp
            || !observation.snapshot.has_valid_readback(self.three_channels)
        {
            return false;
        }
        self.observation_sequence = observation.sequence;
        self.observation_timestamp = observation.completed_timestamp;
        true
    }

    fn result(&self, flow: Workflow, failure: DutyFailure) -> DutyResult {
        DutyResult {
            failure,
            cleanup_checkpoint: if self.fenced { None } else { flow.checkpoint },
            direct_entry_confirmed: self.direct_entry_confirmed,
            normal_mode_observed: flow.normal_mode_observed,
            cleanup_confirmed: flow.cleanup_confirmed,
            commands_fenced: self.fenced,
            durable_fence_confirmed: self.durable_fence_confirmed,
            permission_publication_possible: self.permission_publication_possible,
            permission_enabled_confirmed: self.permission_enabled_confirmed,
            permission_restored_confirmed: self.permission_restored_confirmed,
            observations: flow.observations,
            writes: flow.writes,
        }
    }

    fn finish(&mut self, flow: Workflow, outcome: Result<DutyFailure, Escape>) -> DutyResult {
        match outcome {
            Ok(failure) | Err(Escape::Stopped(failure)) => self.result(flow, failure),
            Err(Escape::Raised) => {
                self.fence(DutyFailure::BoundaryUnresolved);
                self.result(flow, DutyFailure::BoundaryUnresolved)
            }
        }
    }

    /// Managed `Enter` and `EnterThreeChannel`: claim, read the baseline,
    /// require it in scope, stage the duties, publish FE last, then look for
    /// the requested PWM at most `max_pwm_observations` times.
    pub fn enter(
        &mut self,
        captured_profile: i32,
        duties: Duties,
        max_pwm_observations: i32,
    ) -> DutyResult {
        self.enter_with(captured_profile, duties, max_pwm_observations, None)
    }

    /// Managed `EnterPrepared`: a two-fan entry to the approved plan's own
    /// duties, admitted only if the fresh baseline still matches the plan,
    /// with [`PREPARED_PWM_OBSERVATIONS`] looks for the requested PWM.
    pub fn enter_prepared(&mut self, captured_profile: i32, plan: &Plan) -> DutyResult {
        let duties = Duties {
            first: plan.requested_duty1,
            second: plan.requested_duty2,
            third: None,
        };
        self.enter_with(
            captured_profile,
            duties,
            PREPARED_PWM_OBSERVATIONS,
            Some(plan),
        )
    }

    fn enter_with(
        &mut self,
        captured_profile: i32,
        duties: Duties,
        max_pwm_observations: i32,
        approved_plan: Option<&Plan>,
    ) -> DutyResult {
        let mut flow = Workflow::default();
        if self.entry_started || self.fenced {
            return self.result(flow, DutyFailure::AlreadyUsed);
        }
        self.entry_started = true;
        let outcome = self.enter_core(
            &mut flow,
            captured_profile,
            duties,
            max_pwm_observations,
            approved_plan,
        );
        let result = self.finish(flow, outcome);
        self.entry_finished = true;
        result
    }

    fn enter_core(
        &mut self,
        flow: &mut Workflow,
        captured_profile: i32,
        duties: Duties,
        max_pwm_observations: i32,
        approved_plan: Option<&Plan>,
    ) -> Result<DutyFailure, Escape> {
        let Some(selector) = profile::selector(captured_profile) else {
            return Ok(DutyFailure::InvalidRequest);
        };
        if self.three_channels != duties.third.is_some()
            || !(1..=64).contains(&max_pwm_observations)
            || !self.owner.is_valid()
        {
            return Ok(DutyFailure::InvalidRequest);
        }
        self.check_cancellation()?;
        if !self.boundary.claim_entry(&self.owner, captured_profile)? {
            return Ok(DutyFailure::AdmissionRefused);
        }
        let baseline = self.observe(flow)?;
        let snapshot = baseline.snapshot;
        let controls = snapshot.controls;
        // Reobserve the exact approved controls and check the fresh PWM
        // against the approved targets without deriving new values.
        if let Some(plan) = approved_plan
            && (plan.baseline.owner != self.owner
                || controls != plan.baseline.snapshot.controls
                || !plan.admits_live_pwm(&snapshot))
        {
            return Ok(DutyFailure::BaselineRejected);
        }
        // Auto at the captured profile is this operation's scope, not a
        // firmware prerequisite. The policy command must be idle, and an
        // existing bit 6 owner or sensor-suppressing bit 5 is refused.
        if controls.selector != selector
            || controls.manual != 0
            || controls.policy_command != 0
            || controls.override_flags & 0x60 != 0
            || controls.cycle == 0
            || duties.first > controls.cycle
            || duties.second > controls.cycle
            || snapshot.actual1 > controls.cycle
            || snapshot.actual2 > controls.cycle
            || duties.third.is_some_and(|third| third > controls.cycle)
            || !snapshot.active()
        {
            return Ok(DutyFailure::BaselineRejected);
        }
        self.commit(
            flow,
            Checkpoint {
                owner: self.owner.clone(),
                generation: 1,
                profile: captured_profile,
                baseline: controls,
                expected: controls,
                owned: owned::NONE,
                observation: baseline,
            },
        )?;
        let target = controls.direct_target(duties.first, duties.second, duties.third);
        for &register in Controls::entry_order(self.three_channels) {
            let value = target.read(register).map_err(|_| Escape::Raised)?;
            self.change(flow, register, value, false)?;
        }
        for _ in 0..max_pwm_observations {
            let observation = self.observe_expected(flow)?;
            if observation
                .snapshot
                .matches_actual_duty(duties.first, duties.second, duties.third)
            {
                return Ok(DutyFailure::None);
            }
        }
        // Every command is resolved; a confirmed direct-entry checkpoint can
        // still be explicitly handed back. No automatic cleanup or retry.
        Ok(DutyFailure::PwmNotObserved)
    }

    /// Managed `So6120DirectDutyAutoExit.Restore` from the latest
    /// checkpoint: the captured selector first, then every other owned
    /// field, each confirmed by a full snapshot. No other destination exists.
    pub fn restore(&mut self) -> DutyResult {
        let mut flow = Workflow::default();
        let checkpoint = match &self.latest {
            Some(checkpoint) if self.entry_finished && !self.exit_started && !self.fenced => {
                checkpoint.clone()
            }
            _ => return self.result(flow, DutyFailure::AlreadyUsed),
        };
        self.exit_started = true;
        let outcome = self.restore_core(&mut flow, checkpoint);
        self.finish(flow, outcome)
    }

    fn restore_core(
        &mut self,
        flow: &mut Workflow,
        checkpoint: Checkpoint,
    ) -> Result<DutyFailure, Escape> {
        self.check_cancellation()?;
        if !self.boundary.claim_exit(&checkpoint)? {
            return Ok(DutyFailure::AdmissionRefused);
        }
        flow.checkpoint = Some(checkpoint.clone());
        self.observe_expected(flow)?;
        let order = Controls::handback_order(self.three_channels);
        let selector = order[0];
        let field = Controls::owned_field(selector).map_err(|_| Escape::Raised)?;
        if checkpoint.owned & field != 0 {
            let value = checkpoint
                .baseline
                .read(selector)
                .map_err(|_| Escape::Raised)?;
            self.change(flow, selector, value, true)?;
        }
        self.observe_expected(flow)?;
        // Observed state, not a settled-policy or cooling guarantee.
        flow.normal_mode_observed = true;
        // Saved staging bytes may exceed the current cycle. After confirmed
        // non-FE Auto they are inactive data and are restored exactly.
        for &register in &order[1..] {
            let value = checkpoint
                .baseline
                .read(register)
                .map_err(|_| Escape::Raised)?;
            self.change(flow, register, value, true)?;
        }
        self.observe_expected(flow)?;
        flow.cleanup_confirmed = true;
        Ok(DutyFailure::None)
    }

    /// Managed `So6120DutyWorkflow(operation).Result(failure)` before any
    /// effect: the operation's flags, no observation and no checkpoint. The
    /// owned Stop reports a refused entry admission this way
    /// (`So6120OwnedStopSession.EnterStopped`), without using the entry.
    pub fn declined(&self, failure: DutyFailure) -> DutyResult {
        self.result(Workflow::default(), failure)
    }

    /// Managed `So6120OwnedStopSession.VerifyOwnedStop` past its session
    /// checks: one expected-controls observation of the latest checkpoint,
    /// which must show zero actual duty on every fan with FE still active.
    /// A wrong state fences `StateChanged`; any other stop, a known-unsent
    /// read included, fences `CommandUnresolved` (managed's catch-all).
    pub fn verify_owned_stop(&mut self) -> ReadResult {
        const UNRESOLVED: ReadResult = ReadResult {
            disposition: Disposition::Unresolved,
            observation: None,
        };
        let mut flow = Workflow {
            checkpoint: self.latest.clone(),
            ..Workflow::default()
        };
        if flow.checkpoint.is_none() {
            return UNRESOLVED;
        }
        match self.observe_expected(&mut flow) {
            Ok(observation) if owned_stop_verified(&observation, self.three_channels) => {
                ReadResult {
                    disposition: Disposition::Confirmed,
                    observation: Some(observation),
                }
            }
            Ok(_) => {
                self.fence(DutyFailure::StateChanged);
                UNRESOLVED
            }
            Err(_) => {
                self.fence(DutyFailure::CommandUnresolved);
                UNRESOLVED
            }
        }
    }

    fn check_cancellation(&mut self) -> Result<(), Escape> {
        if self.boundary.cancelled() {
            return Err(Escape::Stopped(DutyFailure::Cancelled));
        }
        Ok(())
    }

    fn stop_unresolved(&mut self, failure: DutyFailure) -> Escape {
        self.fence(failure);
        Escape::Stopped(failure)
    }

    /// Managed `Observe`: a confirmed, accepted snapshot; a known-unsent
    /// read stops without a fence, anything else unresolved fences.
    fn observe(&mut self, flow: &mut Workflow) -> Result<Observation, Escape> {
        self.check_cancellation()?;
        if self.fenced {
            return Err(Escape::Stopped(DutyFailure::CommandUnresolved));
        }
        let Ok(result) = self.boundary.read_duty() else {
            return Err(self.stop_unresolved(DutyFailure::CommandUnresolved));
        };
        if result.disposition == Disposition::DefinitelyUnsubmitted {
            return Err(Escape::Stopped(DutyFailure::NotSubmitted));
        }
        let observation = match result {
            ReadResult {
                disposition: Disposition::Confirmed,
                observation: Some(observation),
            } => observation,
            _ => return Err(self.stop_unresolved(DutyFailure::CommandUnresolved)),
        };
        flow.observations.push(observation.clone());
        if !self.accept_observation(&observation) {
            return Err(self.stop_unresolved(DutyFailure::ObservationRejected));
        }
        Ok(observation)
    }

    /// Managed `ObserveExpected`: the checkpoint's controls, active.
    fn observe_expected(&mut self, flow: &mut Workflow) -> Result<Observation, Escape> {
        let observation = self.observe(flow)?;
        let expected = flow
            .checkpoint
            .as_ref()
            .map(|checkpoint| checkpoint.expected);
        if Some(observation.snapshot.controls) != expected || !observation.snapshot.active() {
            return Err(self.stop_unresolved(DutyFailure::StateChanged));
        }
        Ok(observation)
    }

    /// Managed `Change`: one owned field, intent first, confirmed twice.
    fn change(
        &mut self,
        flow: &mut Workflow,
        register: Register,
        value: u8,
        restoring: bool,
    ) -> Result<(), Escape> {
        let current = flow.checkpoint.clone().ok_or(Escape::Raised)?;
        let old = current
            .expected
            .read(register)
            .map_err(|_| Escape::Raised)?;
        if old == value {
            return Ok(()); // No write and no ownership for an unchanged field.
        }
        let field = Controls::owned_field(register).map_err(|_| Escape::Raised)?;
        if restoring && current.owned & field == 0 {
            return Err(self.stop_unresolved(DutyFailure::StateChanged));
        }
        let before = self.observe_expected(flow)?;
        let mutation = Mutation {
            register,
            value,
            expected: current.expected,
        };
        if self.boundary.record_intent(&self.owner, &mutation, &before) != Ok(true) {
            return Err(self.stop_unresolved(DutyFailure::JournalUnresolved));
        }
        let enables_permission =
            register == Register::OVERRIDE && old & 0x40 == 0 && value & 0x40 != 0;
        let mut invoked = false;
        let submitted = self.submit_admitted(flow, &mutation, enables_permission, &mut invoked);
        let result = match submitted {
            Ok(result) => result,
            Err(Escape::Stopped(failure)) => {
                if !invoked && !self.fenced {
                    self.resolve_unsubmitted(&mutation, failure)?;
                }
                return Err(Escape::Stopped(failure));
            }
            Err(Escape::Raised) => return Err(Escape::Raised),
        };
        flow.writes.push(result.clone());
        if result.disposition == Disposition::DefinitelyUnsubmitted
            && result.transaction.as_ref().is_some_and(|transaction| {
                transaction.commands_possibly_submitted == 0
                    && !transaction.write_handler_completed
                    && transaction.failure != mailbox_failure::NONE
            })
        {
            self.resolve_unsubmitted(&mutation, DutyFailure::NotSubmitted)?;
            if enables_permission {
                self.permission_publication_possible = false;
            }
            return Err(Escape::Stopped(DutyFailure::NotSubmitted));
        }
        let confirmed = result.disposition == Disposition::Confirmed
            && result.transaction.as_ref().is_some_and(|transaction| {
                transaction.write_confirmed()
                    && transaction.commands_completed == 2
                    && transaction.commands_possibly_submitted == 2
                    && transaction.value == Some(value)
            });
        if !confirmed {
            return Err(self.stop_unresolved(DutyFailure::CommandUnresolved));
        }
        let next = current
            .expected
            .with(register, value)
            .map_err(|_| Escape::Raised)?;
        // Once the write is acknowledged, a missing or interrupted full
        // confirmation is unresolved even though its own byte matched.
        let after = match self.observe(flow) {
            Ok(after) => after,
            Err(Escape::Stopped(_)) => {
                return Err(self.stop_unresolved(DutyFailure::CommandUnresolved));
            }
            Err(Escape::Raised) => return Err(Escape::Raised),
        };
        if after.snapshot.controls != next || !after.snapshot.active() {
            return Err(self.stop_unresolved(DutyFailure::StateChanged));
        }
        if enables_permission {
            self.permission_enabled_confirmed = true;
        }
        if restoring && register == Register::OVERRIDE {
            self.permission_restored_confirmed = true;
        }
        if register == Register::SELECTOR && value == 0xFE {
            self.direct_entry_confirmed = true;
        }
        if restoring && register == Register::SELECTOR {
            flow.normal_mode_observed = true;
        }
        let restored = value
            == current
                .baseline
                .read(register)
                .map_err(|_| Escape::Raised)?;
        self.commit(
            flow,
            Checkpoint {
                generation: current.generation + 1,
                expected: next,
                // Staging can return to its saved byte while FE is still
                // active, or touch staging that entry left unchanged.
                owned: if restored {
                    current.owned & !field
                } else {
                    current.owned | field
                },
                observation: after,
                ..current
            },
        )
    }

    /// The admitted part of `Change`: cancellation, admission, the fresh
    /// pre-write snapshot and the submission itself.
    fn submit_admitted(
        &mut self,
        flow: &mut Workflow,
        mutation: &Mutation,
        enables_permission: bool,
        invoked: &mut bool,
    ) -> Result<WriteResult, Escape> {
        self.check_cancellation()?;
        match self.boundary.admit_write(&self.owner, mutation) {
            Ok(true) => {}
            Ok(false) => return Err(Escape::Stopped(DutyFailure::AdmissionRefused)),
            Err(Raised) => return Err(self.stop_unresolved(DutyFailure::BoundaryUnresolved)),
        }
        // Mapped fields are read after admission and before the write. This
        // is not an atomic claim: residual contention remains.
        let before = self.observe_expected(flow)?;
        self.check_cancellation()?;
        *invoked = true;
        if enables_permission {
            self.permission_publication_possible = true;
        }
        match self.boundary.submit(mutation, &before) {
            Ok(result) => Ok(result),
            Err(Raised) => Err(self.stop_unresolved(DutyFailure::CommandUnresolved)),
        }
    }

    /// Managed `ResolveUnsubmitted`: a durable non-submission, or a fence.
    fn resolve_unsubmitted(
        &mut self,
        mutation: &Mutation,
        reason: DutyFailure,
    ) -> Result<(), Escape> {
        if self
            .boundary
            .record_not_submitted(&self.owner, mutation, reason)
            != Ok(true)
        {
            return Err(self.stop_unresolved(DutyFailure::JournalUnresolved));
        }
        Ok(())
    }

    /// Managed `Commit`: durable first, then the operation's latest.
    fn commit(&mut self, flow: &mut Workflow, candidate: Checkpoint) -> Result<(), Escape> {
        if self.boundary.record_checkpoint(&candidate) != Ok(true) {
            return Err(self.stop_unresolved(DutyFailure::JournalUnresolved));
        }
        flow.checkpoint = Some(candidate.clone());
        self.latest = Some(candidate);
        Ok(())
    }
}

// ------------------------------------------------- session submission rules

/// Managed `KnownUnsubmitted`: a cancelled, deadline or port failure whose
/// every native operation either completed cleanly or certainly did not run.
pub fn known_unsubmitted(result: &MailboxResult) -> bool {
    matches!(
        result.failure,
        mailbox_failure::CANCELLED | mailbox_failure::DEADLINE | mailbox_failure::PORT_FAILURE
    ) && result.commands_possibly_submitted == 0
        && result.commands_completed == 0
        && !result.write_handler_completed
        && result.operations.iter().all(|row| {
            row.exception_type.is_none()
                && row.result.is_some_and(|native| {
                    native.succeeded
                        && native.effect == port_effect::PERFORMED
                        && (row.operation != port_operation::READ_DATA
                            || native.bytes_returned == 1)
                        || !native.succeeded && native.effect == port_effect::NOT_PERFORMED
                })
        })
}

/// The session's `nativeCommandAmbiguity` contribution of one transfer: a
/// command that may have run without its completion, or a native call whose
/// outcome is not one of the two certain ones.
pub fn native_ambiguity(result: &MailboxResult) -> bool {
    result.commands_possibly_submitted != result.commands_completed
        || result.operations.iter().any(|row| {
            row.exception_type.is_some()
                || match row.result {
                    None => true,
                    Some(native) => {
                        native.effect == port_effect::MAY_HAVE_PERFORMED
                            || native.succeeded
                                && (native.effect != port_effect::PERFORMED
                                    || row.operation == port_operation::READ_DATA
                                        && native.bytes_returned != 1)
                            || !native.succeeded && native.effect != port_effect::NOT_PERFORMED
                    }
                }
        })
}

/// How the session records a finished transfer and whether it fences.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferOutcome {
    /// Recorded as its result; the command completed.
    Completed,
    /// Recorded as not submitted: no fence, and the operation may stop and
    /// still attempt Auto.
    NotSubmitted,
    /// Recorded as its result, then the session fences.
    Unresolved,
}

/// Managed `Transfer`'s classification: a failure is clean only while the
/// session is unfenced and the failure is known unsubmitted, or a soft
/// publication refusal that sent nothing.
pub fn transfer_outcome(
    result: &MailboxResult,
    session_fenced: bool,
    soft_publication_refused: bool,
) -> TransferOutcome {
    if result.success() {
        return TransferOutcome::Completed;
    }
    let clean = !session_fenced
        && (known_unsubmitted(result)
            || soft_publication_refused
                && result.failure == mailbox_failure::ADMISSION_REFUSED
                && result.commands_possibly_submitted == 0
                && result.commands_completed == 0
                && !result.write_handler_completed);
    if clean {
        TransferOutcome::NotSubmitted
    } else {
        TransferOutcome::Unresolved
    }
}

/// Managed `So6120SessionCommandEvidence`: the session's positive command
/// ledger, kept in memory through storage or admission failures.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CommandEvidence {
    pub commands_possibly_submitted: i32,
    pub commands_completed: i32,
    pub mutations_possibly_submitted: i32,
    pub native_ambiguity: bool,
    pub transfer_in_flight: bool,
}

impl CommandEvidence {
    /// Adds one finished transfer.
    pub fn record(&mut self, result: &MailboxResult, write: bool) {
        self.commands_possibly_submitted += result.commands_possibly_submitted;
        self.commands_completed += result.commands_completed;
        if write {
            self.mutations_possibly_submitted += result.commands_possibly_submitted;
        }
        self.native_ambiguity |= native_ambiguity(result);
    }

    /// Managed `CleanNoMutation`: what lets the guardian report a refusal
    /// as known not submitted rather than as needing reconciliation.
    pub fn clean_no_mutation(&self) -> bool {
        !self.transfer_in_flight
            && !self.native_ambiguity
            && self.mutations_possibly_submitted == 0
            && self.commands_possibly_submitted == self.commands_completed
    }
}

/// Managed `OwnedStopEntryLimit`: entry work is declined after 45 s.
pub const OWNED_STOP_ENTRY_LIMIT: i64 = 45 * TICKS_PER_SECOND;
/// Managed `OwnedStopAutoLimit`: Auto transfers are declined after 60 s.
pub const OWNED_STOP_AUTO_LIMIT: i64 = 60 * TICKS_PER_SECOND;

/// Managed `SessionEntryAllowed` for an owned Stop: Auto restoration is
/// always allowed; entry needs no cancellation, its 45 s budget and, when
/// thermal admission is checked, `admission`.
pub fn owned_stop_entry_allowed(
    restoring: bool,
    cancelled: bool,
    entry_elapsed: i64,
    check_thermal: bool,
    admission: impl FnOnce() -> bool,
) -> bool {
    if restoring {
        return true;
    }
    if cancelled || entry_elapsed >= OWNED_STOP_ENTRY_LIMIT {
        return false;
    }
    !check_thermal || admission()
}

/// Managed `SessionTransactionAllowed` for an owned Stop: entry transfers
/// are bounded by entry admission; Auto transfers by the 60 s Auto budget.
pub fn owned_stop_transaction_allowed(restoring: bool, auto_elapsed: Option<i64>) -> bool {
    !restoring || auto_elapsed.is_some_and(|elapsed| elapsed < OWNED_STOP_AUTO_LIMIT)
}

/// The boundary calls one complete [`DutyOperation::restore`] makes at most,
/// in managed `So6120DirectDutyAutoExit.Restore`'s shape: one exit claim; an
/// expected observation before the selector, after it and after the other
/// fields; and for every owned field that changes, its intent, a pre-write
/// and an admitted observation, one submission, a confirming observation
/// and one checkpoint. An owner that must keep Auto journalable prices these
/// calls in its own records ([`DutyOperation::restore_calls`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RestoreCalls {
    pub claims: usize,
    pub observations: usize,
    pub intents: usize,
    pub submissions: usize,
    pub checkpoints: usize,
}

impl RestoreCalls {
    /// Every owned field changes: the most calls a restore makes.
    fn most(three_channels: bool) -> Self {
        let fields = Controls::handback_order(three_channels).len();
        Self {
            claims: 1,
            observations: 3 + 3 * fields,
            intents: fields,
            submissions: fields,
            checkpoints: fields,
        }
    }
}

/// Managed `ObserveStoppedCoast`'s bound: at most four observations, one
/// second apart, for stopped tachometers.
pub const COAST_OBSERVATIONS: usize = 4;

/// Managed `So6120StopCoastResult`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoastResult {
    Stopped,
    AutomaticRequired,
    Unresolved,
}

/// One coast observation's verdict: `None` to keep looking.
pub fn coast_step(verified: &ReadResult, three_channels: bool) -> Option<CoastResult> {
    match verified {
        ReadResult {
            disposition: Disposition::Confirmed,
            observation: Some(observation),
        } => observation
            .snapshot
            .all_tach_stopped(three_channels)
            .then_some(CoastResult::Stopped),
        _ => Some(CoastResult::Unresolved),
    }
}

/// Managed `VerifyOwnedStop`'s check of an expected-controls observation:
/// zero actual duty on every fan, with FE still active. Anything else, or
/// an unresolved read, fences the owned Stop.
pub fn owned_stop_verified(observation: &Observation, three_channels: bool) -> bool {
    observation
        .snapshot
        .matches_actual_duty(0, 0, three_channels.then_some(0))
        && observation.snapshot.active()
}
