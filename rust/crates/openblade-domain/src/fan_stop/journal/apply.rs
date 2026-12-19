//! Managed `So6120DirectDutyJournal.Apply`: the order every record must
//! keep. A refused record leaves the state as it was before it.

use super::super::reservation::OperationId as Guid;
use super::model::{
    Checkpoint, Controls, DutyFailure, Entry, Identity, MailboxRequest, MailboxResult, Mutation,
    Observation, Owner, Plan, Register, Transfer, mailbox_failure, owned, port_effect,
    port_operation, profile,
};
use std::collections::HashSet;
use std::vec::Vec;

/// Managed's private `Phase`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Phase {
    #[default]
    Empty,
    Bound,
    Entry,
    EntryStopped,
    Exit,
    ExitStopped,
    Complete,
    Preparing,
    PlanApproved,
    Stop,
}

/// The intent a write must follow.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Intent {
    pub owner: Owner,
    pub mutation: Mutation,
    pub observation: Observation,
}

/// Managed's private `State`: what the records so far establish.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub format: i32,
    pub plan: Option<Plan>,
    pub sequence: i64,
    pub phase: Phase,
    pub identity: Option<Identity>,
    pub observation: Option<Observation>,
    pub checkpoint: Option<Checkpoint>,
    pub intent: Option<Intent>,
    pub transfer: Option<Transfer>,
    pub fenced: bool,
    pub write_attempted: bool,
    pub write_confirmed: bool,
    pub permission_possible: bool,
    pub permission_restored: bool,
    pub permission_before_transfer: bool,
    pub ids: HashSet<Guid>,
    pub requests: Vec<MailboxRequest>,
    pub published: HashSet<Guid>,
}

/// Managed's "Invalid or out-of-order SO6120 journal evidence."
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Refused;

fn require(condition: bool) -> Result<(), Refused> {
    if condition { Ok(()) } else { Err(Refused) }
}

const PHASES: [&str; 7] = [
    "idle",
    "stage",
    "pre-publication",
    "post-admission",
    "publish",
    "poll",
    "completion",
];

/// Managed `ValidateResultBounds`.
pub fn validate_result_bounds(result: &MailboxResult) -> Result<(), Refused> {
    require(
        (0..=mailbox_failure::LAST).contains(&result.failure)
            && (0..=2).contains(&result.commands_possibly_submitted)
            && result.commands_completed >= 0
            && result.commands_completed <= result.commands_possibly_submitted
            && result.operations.len() <= 4096,
    )?;
    for item in &result.operations {
        require(
            item.request_id != Guid::EMPTY
                && (0..=2).contains(&item.operation)
                && PHASES.contains(&item.phase.as_str())
                && item
                    .exception_type
                    .as_deref()
                    .is_none_or(|text| super::model::utf16_len(text) <= 256)
                && item
                    .result
                    .is_none_or(|native| (0..=2).contains(&native.effect)),
        )?;
    }
    Ok(())
}

fn validate_result_ids(result: &MailboxResult, state: &State) -> Result<(), Refused> {
    require(result.operations.iter().all(|operation| {
        state
            .requests
            .iter()
            .any(|request| request.id == operation.request_id)
    }))
}

fn require_active(state: &State) -> Result<(), Refused> {
    require(matches!(
        state.phase,
        Phase::Entry
            | Phase::Stop
            | Phase::Exit
            | Phase::EntryStopped
            | Phase::ExitStopped
            | Phase::Preparing
            | Phase::PlanApproved
    ))
}

fn validate_observation(
    observation: &Observation,
    state: &State,
    owner: &Owner,
    allow_same: bool,
) -> Result<(), Refused> {
    require(
        observation.owner == *owner
            && observation.snapshot.has_valid_readback(state.format == 3)
            && observation.sequence > 0
            && observation.started_timestamp >= 0
            && observation.completed_timestamp >= observation.started_timestamp,
    )?;
    if allow_same && state.observation.as_ref() == Some(observation) {
        return Ok(());
    }
    require(state.observation.as_ref().is_none_or(|previous| {
        observation.sequence > previous.sequence
            && observation.started_timestamp >= previous.completed_timestamp
    }))
}

/// Managed `RequestedDuty`: the plan's target, else the identity's.
fn requested_duty(state: &State, first: bool) -> Result<u8, Refused> {
    if let Some(plan) = &state.plan {
        return Ok(if first {
            plan.requested_duty1
        } else {
            plan.requested_duty2
        });
    }
    let identity = state.identity.as_ref().ok_or(Refused)?;
    if first {
        identity.requested_duty1
    } else {
        identity.requested_duty2
    }
    .ok_or(Refused)
}

/// Managed `NextMutation`: the first owned field, in entry or handback
/// order, that differs from the phase's target.
pub fn next_mutation(state: &State) -> Result<Option<Mutation>, Refused> {
    let current = state.checkpoint.as_ref().ok_or(Refused)?;
    let identity = state.identity.as_ref().ok_or(Refused)?;
    let target = match state.phase {
        Phase::Exit => current.baseline,
        Phase::Stop => Controls {
            staged1: 0,
            staged2: 0,
            ..current.expected
        },
        _ => current.baseline.direct_target(
            requested_duty(state, true)?,
            requested_duty(state, false)?,
            identity.requested_duty3,
        ),
    };
    let three = state.format == 3;
    let order = if state.phase == Phase::Exit {
        Controls::handback_order(three)
    } else {
        Controls::entry_order(three)
    };
    for &register in order {
        let value = target.read(register).map_err(|_| Refused)?;
        if current.expected.read(register).map_err(|_| Refused)? != value {
            let field = Controls::owned_field(register).map_err(|_| Refused)?;
            require(state.phase != Phase::Exit || current.owned & field != 0)?;
            return Ok(Some(Mutation {
                register,
                value,
                expected: current.expected,
            }));
        }
    }
    Ok(None)
}

fn defined_reason(reason: i32) -> bool {
    DutyFailure::from_wire(reason).is_some_and(|failure| failure != DutyFailure::None)
}

/// Managed `Apply`: the state after `record`, or a refusal.
pub fn apply(original: &State, sequence: i64, entry: &Entry) -> Result<State, Refused> {
    require(sequence == original.sequence.wrapping_add(1))?;
    require(
        original.phase != Phase::Complete
            && (!original.fenced || matches!(entry, Entry::Fence { .. })),
    )?;
    let mut next = original.clone();
    next.sequence = sequence;
    if let Entry::Binding(identity) = entry {
        require(original.sequence == 0)?;
        require(identity.is_valid())?;
        require(next.format == identity.format())?;
        next.identity = Some(identity.clone());
        next.phase = Phase::Bound;
        return Ok(next);
    }
    let identity = next.identity.clone().ok_or(Refused)?;
    let owner = &identity.owner;
    match entry {
        Entry::Binding(_) => unreachable!("handled above"),
        Entry::PreparationClaim(claimed) => {
            require(next.format == 2 && next.phase == Phase::Bound && claimed == owner)?;
            next.phase = Phase::Preparing;
        }
        Entry::ApprovedPlan { plan, approval } => {
            require(
                next.format == 2
                    && next.phase == Phase::Preparing
                    && next.plan.is_none()
                    && next.transfer.is_none()
                    && plan.is_valid(identity.captured_profile)
                    && next.observation.as_ref() == Some(&plan.baseline)
                    && plan.baseline.owner == *owner
                    && approval.matches(plan),
            )?;
            next.plan = Some(plan.clone());
            next.phase = Phase::PlanApproved;
        }
        Entry::EntryClaim {
            owner: claimed,
            profile: claimed_profile,
        } => {
            let expected = if next.format == 2 {
                Phase::PlanApproved
            } else {
                Phase::Bound
            };
            require(
                next.phase == expected
                    && claimed == owner
                    && *claimed_profile == identity.captured_profile,
            )?;
            next.phase = Phase::Entry;
        }
        Entry::StopClaim {
            checkpoint,
            observation: spinning,
        } => {
            let admitted = next.phase == Phase::Entry
                && next.plan.as_ref().is_some_and(|plan| {
                    plan.includes_stop()
                        && next.checkpoint.as_ref().is_some_and(|spun_up| {
                            checkpoint == spun_up
                                && spun_up.owner == *owner
                                && next.intent.is_none()
                                && next.transfer.is_none()
                                && next.observation.as_ref() == Some(spinning)
                                && spinning.sequence > spun_up.observation.sequence
                                && spinning.snapshot.controls == spun_up.expected
                                && spun_up.expected == plan.half_cycle_controls()
                                && spinning.snapshot.active()
                                && plan
                                    .admits_stop_write(Register::STAGED_DUTY1, &spinning.snapshot)
                        })
                });
            require(admitted)?;
            next.phase = Phase::Stop;
        }
        Entry::ExitClaim(exit) => {
            require(
                matches!(next.phase, Phase::Entry | Phase::EntryStopped | Phase::Stop)
                    && next.checkpoint.as_ref() == Some(exit)
                    && exit.owner == *owner
                    && next.intent.is_none()
                    && next.transfer.is_none(),
            )?;
            next.phase = Phase::Exit;
        }
        Entry::Observation(observation) => {
            require_active(&next)?;
            require(next.transfer.is_none())?;
            validate_observation(observation, &next, owner, false)?;
            next.observation = Some(observation.clone());
        }
        Entry::Intent {
            owner: claimed,
            mutation,
            observation,
        } => {
            require(matches!(
                next.phase,
                Phase::Entry | Phase::Stop | Phase::Exit
            ))?;
            require(
                next.intent.is_none()
                    && next.transfer.is_none()
                    && next.checkpoint.is_some()
                    && claimed == owner,
            )?;
            // Managed dereferences a null mutation when nothing remains to
            // change; here the payload always names one, so `None` refuses.
            require(next_mutation(&next)?.as_ref() == Some(mutation))?;
            validate_observation(observation, &next, owner, true)?;
            require(
                next.observation.as_ref() == Some(observation)
                    && observation.snapshot.controls == mutation.expected,
            )?;
            require(mutation.expected.policy_command == 0 && observation.snapshot.active())?;
            next.intent = Some(Intent {
                owner: claimed.clone(),
                mutation: mutation.clone(),
                observation: observation.clone(),
            });
            next.write_attempted = false;
            next.write_confirmed = false;
        }
        Entry::TransferBegin(transfer) => {
            require_active(&next)?;
            require(
                next.transfer.is_none()
                    && transfer.id != Guid::EMPTY
                    && next.ids.insert(transfer.id)
                    && transfer.register.is_defined()
                    && (next.format == 3 || transfer.register != Register::STAGED_DUTY3),
            )?;
            if let Some(value) = transfer.write_value {
                require(
                    matches!(next.phase, Phase::Entry | Phase::Stop | Phase::Exit)
                        && next.intent.is_some()
                        && !next.write_attempted,
                )?;
                let intent = next.intent.as_ref().ok_or(Refused)?;
                require(
                    transfer.register == intent.mutation.register && value == intent.mutation.value,
                )?;
                if matches!(next.phase, Phase::Entry | Phase::Stop)
                    && let Some(plan) = &next.plan
                {
                    // The session records its fresh pre-write snapshot after
                    // the intent and before beginning the transfer.
                    require(next.observation.as_ref().is_some_and(|live| {
                        live.snapshot.controls == intent.mutation.expected
                            && live.snapshot.active()
                            && (!plan.requires_post_intent_observation()
                                || live.sequence > intent.observation.sequence)
                            && if next.phase == Phase::Stop {
                                plan.admits_stop_write(transfer.register, &live.snapshot)
                            } else {
                                plan.admits_live_pwm(&live.snapshot)
                            }
                    }))?;
                }
                next.write_attempted = true;
            }
            next.transfer = Some(*transfer);
            next.permission_before_transfer = next.permission_possible;
            next.requests.clear();
            next.published.clear();
        }
        Entry::RequestPrepared(request) => {
            let transfer = next.transfer.ok_or(Refused)?;
            let expected = if transfer.write_value.is_some() { 2 } else { 1 };
            require(
                next.requests.len() < expected
                    && request.id != Guid::EMPTY
                    && next.ids.insert(request.id),
            )?;
            let write_value = if next.requests.is_empty() {
                transfer.write_value
            } else {
                None
            };
            require(request.register == transfer.register && request.write_value == write_value)?;
            if let Some(first) = next.requests.first() {
                require(next.published.contains(&first.id))?;
            }
            next.requests.push(*request);
        }
        Entry::Publication(id) => {
            require(next.transfer.is_some())?;
            let published = *next.requests.last().ok_or(Refused)?;
            require(published.id == *id && next.published.insert(*id))?;
            if published.register == Register::OVERRIDE
                && published.write_value.is_some_and(|flags| flags & 0x40 != 0)
            {
                next.permission_possible = true;
            }
        }
        Entry::TransferResult(result) => {
            let transfer = next.transfer.ok_or(Refused)?;
            validate_result_bounds(result)?;
            validate_result_ids(result, &next)?;
            if !result.success() {
                next.fenced = true;
                return Ok(next);
            }
            let count = if transfer.write_value.is_some() { 2 } else { 1 };
            require(
                next.requests.len() == count
                    && next.published.len() == count
                    && result.commands_possibly_submitted == count as i32
                    && result.commands_completed == count as i32
                    && result.write_handler_completed == transfer.write_value.is_some()
                    && result.value.is_some(),
            )?;
            require(
                !result.operations.is_empty()
                    && result.operations.iter().all(|operation| {
                        operation.exception_type.is_none()
                            && operation.result.is_some_and(|native| {
                                native.succeeded
                                    && native.effect == port_effect::PERFORMED
                                    && (operation.operation != port_operation::READ_DATA
                                        || native.bytes_returned == 1)
                            })
                    }),
            )?;
            for completed in &next.requests {
                let publications = result
                    .operations
                    .iter()
                    .filter(|operation| {
                        operation.request_id == completed.id
                            && operation.phase == "publish"
                            && operation.operation == port_operation::WRITE_DATA
                            && operation.argument == Some(completed.command())
                    })
                    .count();
                require(publications == 1)?;
            }
            // Even trusted caller evidence must include the distinct final
            // A0 payload read.
            let confirmation = next.requests.last().ok_or(Refused)?.id;
            let length = result.operations.len();
            require(length >= 2)?;
            let index = &result.operations[length - 2];
            let read = &result.operations[length - 1];
            require(
                index.request_id == confirmation
                    && index.phase == "completion"
                    && index.operation == port_operation::SELECT_INDEX
                    && index.argument == Some(0xA0)
                    && read.request_id == confirmation
                    && read.phase == "completion"
                    && read.operation == port_operation::READ_DATA
                    && read.argument.is_none()
                    && read.result.map(|native| native.value) == result.value,
            )?;
            if let Some(written) = transfer.write_value {
                require(result.value == Some(written))?;
                next.write_confirmed = true;
            }
            next.transfer = None;
            next.requests.clear();
            next.published.clear();
        }
        Entry::TransferNotSubmitted(unsubmitted) => {
            require(next.transfer.is_some())?;
            validate_result_bounds(unsubmitted)?;
            validate_result_ids(unsubmitted, &next)?;
            require(
                !unsubmitted.success()
                    && unsubmitted.commands_possibly_submitted == 0
                    && unsubmitted.commands_completed == 0
                    && !unsubmitted.write_handler_completed,
            )?;
            // A publication intent may precede a known-unperformed native
            // call. Counters alone cannot resolve an entered command call.
            require(
                unsubmitted
                    .operations
                    .iter()
                    .filter(|operation| {
                        operation.phase == "publish"
                            && operation.operation == port_operation::WRITE_DATA
                    })
                    .all(|operation| {
                        operation.exception_type.is_none()
                            && operation.result.is_some_and(|native| {
                                !native.succeeded && native.effect == port_effect::NOT_PERFORMED
                            })
                    }),
            )?;
            next.permission_possible = next.permission_before_transfer;
            next.transfer = None;
            next.requests.clear();
            next.published.clear();
        }
        Entry::IntentNotSubmitted {
            owner: claimed,
            mutation,
            reason,
        } => {
            require(
                next.intent
                    .as_ref()
                    .is_some_and(|intent| intent.mutation == *mutation)
                    && next.transfer.is_none()
                    && !next.write_confirmed
                    && claimed == owner
                    && defined_reason(*reason),
            )?;
            next.intent = None;
            next.phase = if next.phase == Phase::Exit {
                Phase::ExitStopped
            } else {
                Phase::EntryStopped
            };
        }
        Entry::Checkpoint(checkpoint) => {
            require_active(&next)?;
            require(
                next.transfer.is_none()
                    && checkpoint.owner == *owner
                    && checkpoint.profile == identity.captured_profile,
            )?;
            validate_observation(&checkpoint.observation, &next, owner, true)?;
            require(
                next.observation.as_ref() == Some(&checkpoint.observation)
                    && checkpoint.expected == checkpoint.observation.snapshot.controls
                    && checkpoint.expected.policy_command == 0
                    && checkpoint.expected.manual == 0
                    && checkpoint.observation.snapshot.active(),
            )?;
            match &next.checkpoint {
                None => {
                    let baseline = &checkpoint.baseline;
                    require(
                        next.phase == Phase::Entry
                            && checkpoint.generation == 1
                            && next.intent.is_none()
                            && checkpoint.baseline == checkpoint.expected
                            && checkpoint.owned == owned::NONE
                            && profile::selector(checkpoint.profile)
                                .is_some_and(|selector| baseline.selector == selector)
                            && baseline.override_flags & 0x60 == 0
                            && baseline.cycle != 0,
                    )?;
                    require(
                        requested_duty(&next, true)? <= baseline.cycle
                            && requested_duty(&next, false)? <= baseline.cycle
                            && identity
                                .requested_duty3
                                .is_none_or(|requested| requested <= baseline.cycle)
                            && next.plan.as_ref().is_none_or(|plan| {
                                *baseline == plan.baseline.snapshot.controls
                                    && plan.admits_live_pwm(&checkpoint.observation.snapshot)
                            }),
                    )?;
                }
                Some(previous) => {
                    let intent = next.intent.as_ref().ok_or(Refused)?;
                    require(
                        next.write_confirmed
                            && checkpoint.generation == previous.generation.wrapping_add(1)
                            && checkpoint.baseline == previous.baseline,
                    )?;
                    let mutation = &intent.mutation;
                    let field = Controls::owned_field(mutation.register).map_err(|_| Refused)?;
                    let expected = previous
                        .expected
                        .with(mutation.register, mutation.value)
                        .map_err(|_| Refused)?;
                    require(checkpoint.expected == expected)?;
                    let restored = mutation.value
                        == checkpoint
                            .baseline
                            .read(mutation.register)
                            .map_err(|_| Refused)?;
                    require(
                        checkpoint.owned
                            == if restored {
                                previous.owned & !field
                            } else {
                                previous.owned | field
                            },
                    )?;
                    if next.phase == Phase::Exit && mutation.register == Register::OVERRIDE {
                        next.permission_restored = true;
                    }
                }
            }
            next.checkpoint = Some(checkpoint.clone());
            next.intent = None;
            next.write_attempted = false;
            next.write_confirmed = false;
        }
        Entry::Fence {
            owner: claimed,
            reason,
        } => {
            require(claimed == owner && defined_reason(*reason))?;
            next.fenced = true;
        }
        Entry::Complete {
            owner: claimed,
            generation,
            observation_sequence,
        } => {
            let admitted = next.phase == Phase::Exit
                && next.transfer.is_none()
                && next.intent.is_none()
                && match (&next.checkpoint, &next.observation) {
                    (Some(checkpoint), Some(observation)) => {
                        claimed == owner
                            && *generation == checkpoint.generation
                            && *observation_sequence == observation.sequence
                            && checkpoint.owned == owned::NONE
                            && checkpoint.expected == checkpoint.baseline
                            && observation.snapshot.controls == checkpoint.baseline
                            && observation.snapshot.active()
                            && observation.sequence >= checkpoint.observation.sequence
                    }
                    _ => false,
                };
            require(admitted)?;
            next.phase = Phase::Complete;
        }
    }
    Ok(next)
}
