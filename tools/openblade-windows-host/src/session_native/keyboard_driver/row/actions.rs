//! The pump's actions: managed `FunctionRowActionExecutor` in the driver
//! worker, over the platform crate's `Executor`, the one port of its
//! decisions the Windows hook's worker runs too.
//!
//! - The media keys, Project and Print Screen inject managed's sequences
//!   here, as managed's `WindowsSpecialKeyInputSender` does in the worker.
//! - The keyboard brightness steps and the RZ09-0581 display-brightness
//!   usage go to the Service through the Agent's relay; the hook's reply
//!   classification decides what each outcome means.
//! - A display brightness press the Service blocks, or that the leased
//!   status does not offer the usage for, steps the panel instead, as
//!   managed's WMI fallback and the hook's route do: one relayed panel step
//!   per press and per repeat, which the Agent runs through its own
//!   brightness route and OSD (`relay::endpoint`). Without a panel step in
//!   the status the press has no route and does nothing, as in the hook.
//! - Managed throws whenever an effect does not do what the edge needs, and
//!   its `FunctionRowDriverActionGuard` latches on the throw. So does this:
//!   any effect with a reason not to count as done fails the edge, after the
//!   executor ran its own recovery (the neutralizing release of a press that
//!   may have been applied). A request the Agent denied, one it did not
//!   send, one with no verified reply and a lost relay all fail the edge.
//!   Nothing is replayed: the executor never sends a possibly submitted
//!   release again.
//! - A key's release that was certainly not submitted is the one exception,
//!   and there managed latches: the hold stays owed, the edge does not fail,
//!   and the pump asks again after `RELEASE_RETRY`, as the hook's worker does.
//!   At the end of the run nothing asks again, so there it fails the reset.
//! - A panel step the Agent answered is the hook's route outcome: a step
//!   that was refused, failed or left in doubt ends that press's repeats on
//!   the Agent and the run goes on, as in the hook, whose Display endpoint
//!   holds the doubt. Managed throws there and latches. A panel step the
//!   relay itself lost, denied or did not send fails the edge as any request
//!   does, and is never sent again.
use std::time::Instant;

use openblade_domain::function_row::Event;
use openblade_platform_windows::{
    agent_diagnostics::NotApplied,
    function_row_hook::{
        ActionFailure,
        executor::{
            ActionEffects, Direction, DisplayBrightnessUsage, EffectOutcome, Executor, Leftover,
            MediaEffect,
        },
    },
    key_input::{Inject, Sent},
};

use super::{
    super::{
        context::Cause,
        relay::{
            self,
            client::Client,
            wire::{self, Operation, Outcome, Panel, RowStatus},
        },
    },
    observer::Lease,
};
use crate::session_native::function_row::{
    display_usage, keyboard_brightness, media_outcome, media_sequence,
};

/// The pump's port to the Agent: one typed request, blocking until its
/// outcome, and the leased status of the context's own device.
pub(crate) trait Relay: Send {
    fn request(&self, operation: Operation) -> Outcome;
    fn status(&self) -> Option<RowStatus>;
}

/// The worker's relay client with its device's lease.
pub(crate) struct Leased {
    client: Client,
    lease: Lease,
}

impl Leased {
    pub(crate) fn new(client: Client, lease: Lease) -> Self {
        Self { client, lease }
    }
}

impl Relay for Leased {
    fn request(&self, operation: Operation) -> Outcome {
        self.client.request(operation)
    }

    fn status(&self) -> Option<RowStatus> {
        self.lease.current()
    }
}

/// Managed's exception for a failed action, with what failed inside it.
const ACTION_FAILED: &str = "InvalidOperationException";

/// Why one relay outcome did not count as done.
const fn relay_cause(outcome: Outcome) -> Cause {
    Cause::new(
        ACTION_FAILED,
        Some(match outcome {
            Outcome::Answered(_) => "NotApplied",
            Outcome::Refused => "RelayRefused",
            Outcome::NotSent => "RelayNotSent",
            Outcome::Uncertain => "RelayUncertain",
            Outcome::Denied => "RelayDenied",
            // A panel answer is never a failure (`Effects::adjust_wmi_brightness`).
            Outcome::Panel(_) => "NotApplied",
        }),
    )
}

/// Why injected input did not count as done.
const fn input_cause(reason: NotApplied) -> Cause {
    Cause::new(
        ACTION_FAILED,
        Some(match reason {
            NotApplied::InputPartial { .. } => "InputPartial",
            _ => "InputRefused",
        }),
    )
}

/// An executor failure that no effect named.
const fn failure_cause(failure: ActionFailure) -> Cause {
    Cause::new(
        ACTION_FAILED,
        Some(match failure {
            ActionFailure::NotSubmitted => "NotSubmitted",
            ActionFailure::PossiblySubmitted => "PossiblySubmitted",
        }),
    )
}

const fn direction(direction: Direction) -> wire::Direction {
    match direction {
        Direction::Decrease => wire::Direction::Decrease,
        Direction::Increase => wire::Direction::Increase,
    }
}

/// One edge's effects: the first reason it failed.
struct Effects<'a, R, I> {
    relay: &'a R,
    input: &'a mut I,
    /// The display usage this run sent and has not released. Its release
    /// goes to the Agent whatever the status says now, as the hook's does.
    /// Its refreshes are sent too, and the Agent denies one once its status
    /// stops offering the usage.
    holding: &'a mut Option<Direction>,
    /// The press this edge routed to the panel, whose first step starts the
    /// route's repeats afresh.
    pressed: Option<Direction>,
    failure: Option<Cause>,
    /// Why a release, or a refresh of the held usage, was not submitted,
    /// which fails the edge only when the executor says it does.
    unsent: Option<Cause>,
}

impl<R: Relay, I: Inject> Effects<'_, R, I> {
    fn fail(&mut self, cause: Cause) {
        self.failure.get_or_insert(cause);
    }

    /// A press the Service does not take steps the panel instead, when the
    /// Agent offers the step; otherwise it has no route, never
    /// `NotSubmitted`, so the executor selects none (the hook's
    /// `without_usage`).
    fn without_usage(&mut self, step: Direction, status: Option<RowStatus>) -> EffectOutcome<()> {
        if status.is_some_and(|status| status.panel_step) {
            self.pressed = Some(step);
            EffectOutcome::NotSubmitted
        } else {
            EffectOutcome::Unsupported
        }
    }

    fn request(
        &mut self,
        operation: Operation,
        classify: impl FnOnce(
            crate::session_native::function_row::Reply,
        ) -> (EffectOutcome<()>, Option<NotApplied>),
    ) -> EffectOutcome<()> {
        let outcome = self.relay.request(operation);
        let (effect, reason) = classify(relay::reply(outcome));
        let keeps_hold = match operation {
            Operation::DisplayUsage(wire::Usage::Released) => effect == EffectOutcome::NotSubmitted,
            Operation::DisplayUsage(wire::Usage::Held(_)) => {
                self.holding.is_some()
                    && matches!(
                        effect,
                        EffectOutcome::NotSubmitted | EffectOutcome::Unsupported
                    )
            }
            _ => false,
        };
        if keeps_hold {
            self.unsent = Some(relay_cause(outcome));
        } else if reason.is_some() {
            self.fail(relay_cause(outcome));
        }
        effect
    }
}

impl<R: Relay, I: Inject> ActionEffects for Effects<'_, R, I> {
    fn media(&mut self, effect: MediaEffect) -> EffectOutcome<()> {
        let sent: Sent = self.input.send(&media_sequence(effect));
        let (outcome, reason) = media_outcome(sent);
        if let Some(reason) = reason {
            self.fail(input_cause(reason));
        }
        outcome
    }

    fn step_keyboard_brightness_until_power_source_change(
        &mut self,
        step: Direction,
    ) -> EffectOutcome<()> {
        self.request(
            Operation::KeyboardBrightness(direction(step)),
            keyboard_brightness,
        )
    }

    fn display_brightness_usage(&mut self, usage: DisplayBrightnessUsage) -> EffectOutcome<()> {
        let idle = self.holding.is_none();
        let status = self.relay.status();
        let wire_usage = match usage {
            DisplayBrightnessUsage::Held(held) => {
                // A status that does not offer the usage is the Service's
                // refusal already, so nothing is sent (the hook's rule).
                if idle && !status.is_some_and(|status| status.display_usage) {
                    return self.without_usage(held, status);
                }
                wire::Usage::Held(direction(held))
            }
            DisplayBrightnessUsage::Released => wire::Usage::Released,
        };
        let outcome = self.request(Operation::DisplayUsage(wire_usage), |reply| {
            display_usage(usage, reply)
        });
        match (usage, outcome) {
            (
                DisplayBrightnessUsage::Held(held),
                EffectOutcome::Confirmed(()) | EffectOutcome::PossiblySubmitted,
            ) => *self.holding = Some(held),
            (DisplayBrightnessUsage::Released, EffectOutcome::Confirmed(())) => {
                *self.holding = None;
            }
            // The Service blocked a new press: managed's WMI fallback.
            (DisplayBrightnessUsage::Held(held), EffectOutcome::NotSubmitted) if idle => {
                return self.without_usage(held, status);
            }
            _ => {}
        }
        outcome
    }

    fn adjust_wmi_brightness(&mut self, step: Direction) -> EffectOutcome<u8> {
        let press = self.pressed.take() == Some(step);
        let outcome = self.relay.request(Operation::PanelStep {
            direction: direction(step),
            press,
        });
        match outcome {
            Outcome::Panel(Panel::Changed(level)) => EffectOutcome::Confirmed(level),
            Outcome::Panel(Panel::Unchanged) => EffectOutcome::NoOp,
            Outcome::Panel(Panel::NotApplied) => EffectOutcome::Unsupported,
            lost => {
                self.fail(relay_cause(lost));
                EffectOutcome::Unsupported
            }
        }
    }

    /// The Agent showed the OSD with the change it confirmed.
    fn show_brightness_osd(&mut self, _confirmed_level: u8) {}
}

/// The executor with its relay and input, owned by the pump's thread.
pub(crate) struct Actions<R, I> {
    relay: R,
    input: I,
    executor: Executor,
    /// The display usage the run may hold (`Effects::holding`).
    holding: Option<Direction>,
    /// An edge may have left output this run cannot resolve.
    output_uncertain: bool,
}

impl<R: Relay, I: Inject> Actions<R, I> {
    pub(crate) fn new(relay: R, input: I) -> Self {
        Self {
            relay,
            input,
            executor: Executor::default(),
            holding: None,
            output_uncertain: false,
        }
    }

    /// Managed `ExecuteAsync`: one edge.
    pub(crate) fn execute(&mut self, event: Event) -> Result<(), Cause> {
        self.run(|executor, effects| executor.execute(event, effects))
    }

    /// When the pump next calls `retry_release` (`Executor::retry_at`).
    pub(crate) fn retry_at(&self, at: Option<Instant>) -> Option<Instant> {
        self.executor.retry_at(at)
    }

    /// Asks once more for the release of a key that is up.
    pub(crate) fn retry_release(&mut self) -> Result<(), Cause> {
        self.run(|executor, effects| executor.retry_release(effects))
    }

    /// Managed `ResetAsync` while the run goes on: ends every press.
    pub(crate) fn cancel(&mut self) -> Result<(), Cause> {
        self.run(|executor, effects| executor.cancel(effects))
    }

    /// Managed `ResetAsync` at the end of the run: releases a native hold.
    pub(crate) fn reset(&mut self) -> Result<(), Cause> {
        self.run(|executor, effects| executor.reset(effects))
    }

    fn run(
        &mut self,
        step: impl FnOnce(&mut Executor, &mut Effects<'_, R, I>) -> Result<(), ActionFailure>,
    ) -> Result<(), Cause> {
        let mut effects = Effects {
            relay: &self.relay,
            input: &mut self.input,
            holding: &mut self.holding,
            pressed: None,
            failure: None,
            unsent: None,
        };
        let result = step(&mut self.executor, &mut effects);
        if result == Err(ActionFailure::PossiblySubmitted) {
            self.output_uncertain = true;
        }
        match (effects.failure, result) {
            (Some(cause), _) => Err(cause),
            (None, Err(failure)) => Err(effects.unsent.unwrap_or_else(|| failure_cause(failure))),
            (None, Ok(())) => Ok(()),
        }
    }

    /// What the run leaves to recovery now (the hook's `ReleaseLost` and
    /// `OutputUncertain`).
    pub(crate) fn leftover(&self) -> Leftover {
        let held = self.executor.leftover();
        Leftover {
            release_lost: held.release_lost,
            output_uncertain: held.output_uncertain || self.output_uncertain,
        }
    }
}
