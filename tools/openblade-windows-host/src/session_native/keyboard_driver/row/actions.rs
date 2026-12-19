//! The pump's actions: managed `FunctionRowActionExecutor` in the driver
//! worker, over the platform crate's `Executor`, the one port of its
//! decisions the Windows hook's worker runs too.
//!
//! - The media keys, Project and Print Screen inject managed's sequences
//!   here, as managed's `WindowsSpecialKeyInputSender` does in the worker.
//! - The keyboard brightness steps and the RZ09-0581 display-brightness
//!   usage go to the Service through the Agent's relay; the hook's reply
//!   classification decides what each outcome means.
//! - Managed throws whenever an effect does not do what the edge needs, and
//!   its `FunctionRowDriverActionGuard` latches on the throw. So does this:
//!   any effect with a reason not to count as done fails the edge, after the
//!   executor ran its own recovery (the neutralizing release of a press that
//!   may have been applied). A request the Agent denied, one it did not
//!   send, one with no verified reply and a lost relay all fail the edge.
//!   Nothing is replayed: the executor never sends a possibly submitted
//!   release again, and a release the relay did not apply stays owed.
//! - Managed steps the panel through WMI when the Service blocks a press.
//!   The worker has no WMI route: such a press does nothing, as a WMI
//!   controller that changes nothing would, and the run goes on.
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

use super::super::{
    context::Cause,
    relay::{
        self,
        client::Client,
        wire::{self, Operation, Outcome},
    },
};
use crate::session_native::function_row::{
    display_usage, keyboard_brightness, media_outcome, media_sequence,
};

/// The pump's Service port: one typed request, blocking until its outcome.
pub(crate) trait Relay: Send {
    fn request(&self, operation: Operation) -> Outcome;
}

impl Relay for Client {
    fn request(&self, operation: Operation) -> Outcome {
        Client::request(self, operation)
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
    failure: Option<Cause>,
}

impl<R: Relay, I: Inject> Effects<'_, R, I> {
    fn fail(&mut self, cause: Cause) {
        self.failure.get_or_insert(cause);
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
        if reason.is_some() {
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
        let wire_usage = match usage {
            DisplayBrightnessUsage::Released => wire::Usage::Released,
            DisplayBrightnessUsage::Held(held) => wire::Usage::Held(direction(held)),
        };
        self.request(Operation::DisplayUsage(wire_usage), |reply| {
            display_usage(usage, reply)
        })
    }

    fn adjust_wmi_brightness(&mut self, _direction: Direction) -> EffectOutcome<u8> {
        EffectOutcome::NoOp
    }

    fn show_brightness_osd(&mut self, _confirmed_level: u8) {}
}

/// The executor with its relay and input, owned by the pump's thread.
pub(crate) struct Actions<R, I> {
    relay: R,
    input: I,
    executor: Executor,
    /// An edge may have left output this run cannot resolve.
    output_uncertain: bool,
}

impl<R: Relay, I: Inject> Actions<R, I> {
    pub(crate) fn new(relay: R, input: I) -> Self {
        Self {
            relay,
            input,
            executor: Executor::default(),
            output_uncertain: false,
        }
    }

    /// Managed `ExecuteAsync`: one edge.
    pub(crate) fn execute(&mut self, event: Event) -> Result<(), Cause> {
        self.run(|executor, effects| executor.execute(event, effects))
    }

    /// Managed `ResetAsync`: releases a native hold.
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
            failure: None,
        };
        let result = step(&mut self.executor, &mut effects);
        if result == Err(ActionFailure::PossiblySubmitted) {
            self.output_uncertain = true;
        }
        match (effects.failure, result) {
            (Some(cause), _) => Err(cause),
            (None, Err(failure)) => Err(failure_cause(failure)),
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
