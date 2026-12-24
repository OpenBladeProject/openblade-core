//! Typed current-user action boundary for the function-row queue.

use super::{
    ActionFailure, Delivered, FunctionRowHook, HookActions, HookControl, Navigation, Next,
    Recovery, SeqCst,
};
use openblade_domain::{
    default_fn_layer::Shortcut,
    function_row::{Action, Event, Phase},
};
use std::time::{Duration, Instant};

/// How long after a release that was not submitted, at a key that is already
/// up, the executor's owner asks for it again. Each ask is one request, and a
/// Service that starts again or ends its refusal is asked within this.
pub const RELEASE_RETRY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Decrease,
    Increase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisplayBrightnessUsage {
    Held(Direction),
    Released,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaEffect {
    VolumeMute,
    VolumeDown,
    VolumeUp,
    Project,
    PreviousTrack,
    PlayPause,
    NextTrack,
    PrintScreen,
}

/// Only the effect boundary can establish whether submission was possible.
/// NoOp and Unsupported are expected dispositions. NotSubmitted is a
/// positive submission-stage finding and is the only initial native outcome
/// that permits WMI fallback.
///
/// PossiblySubmitted retires the run uncleanly, so it is only for output this
/// run is left owning and cannot resolve: a native usage it may hold (which
/// the executor first tries to release) or input it may have left down. An
/// effect whose doubt another owner latches and resolves, such as a Service
/// request or the Display endpoint's recovery record, reports Unsupported and
/// the run goes on, as managed's pump does after the error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectOutcome<T> {
    Confirmed(T),
    NoOp,
    Unsupported,
    NotSubmitted,
    PossiblySubmitted,
}

impl<T> EffectOutcome<T> {
    fn delivery_result(self) -> Result<(), ActionFailure> {
        match self {
            Self::Confirmed(_) | Self::NoOp | Self::Unsupported => Ok(()),
            Self::NotSubmitted => Err(ActionFailure::NotSubmitted),
            Self::PossiblySubmitted => Err(ActionFailure::PossiblySubmitted),
        }
    }
}

/// The current-user consumer is the sole caller. Each method represents one
/// bounded operation. Only an applied native usage may return Confirmed.
pub trait ActionEffects {
    fn media(&mut self, effect: MediaEffect) -> EffectOutcome<()>;
    fn step_keyboard_brightness_until_power_source_change(
        &mut self,
        direction: Direction,
    ) -> EffectOutcome<()>;
    fn display_brightness_usage(&mut self, usage: DisplayBrightnessUsage) -> EffectOutcome<()>;
    fn adjust_wmi_brightness(&mut self, direction: Direction) -> EffectOutcome<u8>;
    fn show_brightness_osd(&mut self, confirmed_level: u8);
    /// A default Fn layer navigation key's press or repeat: managed
    /// `FunctionRowActionExecutor` sends the named key.
    fn navigation(&mut self, key: Navigation) -> EffectOutcome<()> {
        let _ = key;
        EffectOutcome::Unsupported
    }
    /// A default Fn layer shortcut (Fn+P, Fn+R, Fn+T). The hook delivers only
    /// what the host published as performable.
    fn layer_shortcut(&mut self, shortcut: Shortcut) -> EffectOutcome<()> {
        let _ = shortcut;
        EffectOutcome::Unsupported
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NativeState {
    Held,
    PressUncertain,
    ReleaseUncertain,
    ReleaseUnconfirmed,
}

struct NativeHold {
    direction: Direction,
    state: NativeState,
    /// The key is up and its release was not submitted: no edge is left to
    /// send it, so the owner asks again (`Executor::release_due`).
    due: bool,
}

impl NativeHold {
    /// No release of it was submitted yet, so one may be.
    fn releasable(&self) -> bool {
        matches!(self.state, NativeState::Held | NativeState::PressUncertain)
    }
}

/// What a hold the executor still has leaves to its owner's recovery
/// (the hook's `Recovery::ReleaseLost` and `Recovery::OutputUncertain`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Leftover {
    /// A native usage may still be held: its release was not applied.
    pub release_lost: bool,
    /// The press or release of that usage may have been submitted
    /// unconfirmed.
    pub output_uncertain: bool,
}

/// Managed `FunctionRowActionExecutor`'s decisions over typed effects: the
/// action of each edge, the one native display-brightness hold with its
/// neutralization, the WMI route per key, and the reset. The Windows hook's
/// action worker and the Razer-driver worker's pump both run it.
#[derive(Default)]
pub struct Executor {
    // There is one native HID usage, plus an independent WMI route per key.
    native: Option<NativeHold>,
    wmi_decrease: bool,
    wmi_increase: bool,
}

impl Executor {
    /// Performs one edge.
    pub fn execute(
        &mut self,
        event: Event,
        effects: &mut impl ActionEffects,
    ) -> Result<(), ActionFailure> {
        use Action::*;
        let media = match event.action {
            DisplayBrightnessDown => {
                return self.display(Direction::Decrease, event.phase, effects);
            }
            DisplayBrightnessUp => {
                return self.display(Direction::Increase, event.phase, effects);
            }
            _ if event.phase == Phase::Up => return Ok(()),
            KeyboardBrightnessDown | KeyboardBrightnessUp => {
                let direction = if event.action == KeyboardBrightnessDown {
                    Direction::Decrease
                } else {
                    Direction::Increase
                };
                return effects
                    .step_keyboard_brightness_until_power_source_change(direction)
                    .delivery_result();
            }
            VolumeMute => MediaEffect::VolumeMute,
            VolumeDown => MediaEffect::VolumeDown,
            VolumeUp => MediaEffect::VolumeUp,
            Project => MediaEffect::Project,
            PreviousTrack => MediaEffect::PreviousTrack,
            PlayPause => MediaEffect::PlayPause,
            NextTrack => MediaEffect::NextTrack,
            PrintScreen => MediaEffect::PrintScreen,
        };
        effects.media(media).delivery_result()
    }

    fn wmi_route(&mut self, direction: Direction) -> &mut bool {
        match direction {
            Direction::Decrease => &mut self.wmi_decrease,
            Direction::Increase => &mut self.wmi_increase,
        }
    }

    fn display(
        &mut self,
        direction: Direction,
        phase: Phase,
        effects: &mut impl ActionEffects,
    ) -> Result<(), ActionFailure> {
        let owns_native = self
            .native
            .as_ref()
            .is_some_and(|hold| hold.direction == direction);
        match phase {
            Phase::Down if *self.wmi_route(direction) => Ok(()),
            Phase::Down if owns_native && !self.release_due() => Ok(()),
            Phase::Down => {
                // While the release is not taken there is no press: the usage
                // stays the one the executor holds.
                if !self.release_or_owe(effects)? {
                    return Ok(());
                }
                self.native = Some(NativeHold {
                    direction,
                    state: NativeState::PressUncertain,
                    due: false,
                });
                match effects.display_brightness_usage(DisplayBrightnessUsage::Held(direction)) {
                    EffectOutcome::Confirmed(()) => {
                        self.native.as_mut().unwrap().state = NativeState::Held;
                        Ok(())
                    }
                    EffectOutcome::PossiblySubmitted => self.release_or_owe(effects).map(|_| ()),
                    outcome => {
                        self.native = None;
                        if outcome == EffectOutcome::NotSubmitted {
                            *self.wmi_route(direction) = true;
                            Self::wmi_step(direction, effects)
                        } else {
                            outcome.delivery_result()
                        }
                    }
                }
            }
            Phase::Repeat if *self.wmi_route(direction) => Self::wmi_step(direction, effects),
            // A press the owed release still stands before did nothing, and
            // neither do its repeats.
            Phase::Repeat if self.release_due() => Ok(()),
            Phase::Repeat if owns_native => {
                let hold = self.native.as_mut().unwrap();
                match hold.state {
                    NativeState::Held => {}
                    // A press whose neutralizing release was not sent: the
                    // release stays owed to the key's release, and nothing is
                    // refreshed meanwhile.
                    NativeState::PressUncertain => return Ok(()),
                    NativeState::ReleaseUncertain | NativeState::ReleaseUnconfirmed => {
                        return Err(ActionFailure::PossiblySubmitted);
                    }
                }
                // The same request again: the Service answers Applied and writes
                // nothing while the usage remains asserted (it has no watchdog to
                // refresh), and asserts it afresh if it no longer is.
                hold.state = NativeState::PressUncertain;
                match effects.display_brightness_usage(DisplayBrightnessUsage::Held(direction)) {
                    EffectOutcome::PossiblySubmitted => self.release_or_owe(effects).map(|_| ()),
                    outcome => {
                        hold.state = NativeState::Held;
                        require_applied(outcome)
                    }
                }
            }
            Phase::Up if owns_native => self.release_at_key_up(effects),
            Phase::Up => {
                *self.wmi_route(direction) = false;
                Ok(())
            }
            Phase::Repeat => Ok(()),
        }
    }

    fn wmi_step(
        direction: Direction,
        effects: &mut impl ActionEffects,
    ) -> Result<(), ActionFailure> {
        let outcome = effects.adjust_wmi_brightness(direction);
        if let EffectOutcome::Confirmed(level) = outcome {
            effects.show_brightness_osd(level);
        }
        outcome.delivery_result()
    }

    /// Releases the hold, at a key's release, before another press or to
    /// neutralize a press or refresh that may have been applied (managed
    /// `TryNeutralizeIndeterminatePressAsync`). True once nothing is held.
    /// False for a release that was not submitted: it stays owed, and the run
    /// goes on. One that may have been submitted, or was not confirmed, is
    /// never sent again: the run ends owning that hold.
    fn release_or_owe(&mut self, effects: &mut impl ActionEffects) -> Result<bool, ActionFailure> {
        match self.release_native(effects) {
            Ok(()) => Ok(true),
            Err(ActionFailure::NotSubmitted)
                if self.native.as_ref().is_some_and(NativeHold::releasable) =>
            {
                Ok(false)
            }
            Err(failure) => Err(failure),
        }
    }

    /// Releases the hold of a key that is up. If that is not submitted no
    /// later edge sends it, so it is due again.
    fn release_at_key_up(&mut self, effects: &mut impl ActionEffects) -> Result<(), ActionFailure> {
        if !self.release_or_owe(effects)?
            && let Some(hold) = self.native.as_mut()
        {
            hold.due = true;
        }
        Ok(())
    }

    /// The key of the hold is up and its release was not submitted. The owner
    /// calls `retry_release` `RELEASE_RETRY` later, until this is false.
    pub fn release_due(&self) -> bool {
        self.native
            .as_ref()
            .is_some_and(|hold| hold.due && hold.releasable())
    }

    /// When the owner next calls `retry_release`: none while nothing is due,
    /// and `at`, which it was told before, stands until it asked.
    pub fn retry_at(&self, at: Option<Instant>) -> Option<Instant> {
        self.release_due()
            .then(|| at.unwrap_or_else(|| Instant::now() + RELEASE_RETRY))
    }

    /// Asks once more for the release that is due.
    pub fn retry_release(&mut self, effects: &mut impl ActionEffects) -> Result<(), ActionFailure> {
        self.release_at_key_up(effects)
    }

    fn release_native(&mut self, effects: &mut impl ActionEffects) -> Result<(), ActionFailure> {
        let Some(hold) = self.native.as_mut() else {
            return Ok(());
        };
        let prior = hold.state;
        match prior {
            // Never sent again.
            NativeState::ReleaseUncertain => return Err(ActionFailure::PossiblySubmitted),
            NativeState::ReleaseUnconfirmed => return Err(ActionFailure::NotSubmitted),
            NativeState::Held | NativeState::PressUncertain => {}
        }
        hold.state = NativeState::ReleaseUncertain;
        match effects.display_brightness_usage(DisplayBrightnessUsage::Released) {
            EffectOutcome::Confirmed(()) => {
                self.native = None;
                Ok(())
            }
            EffectOutcome::NotSubmitted => {
                hold.state = prior;
                Err(ActionFailure::NotSubmitted)
            }
            EffectOutcome::NoOp | EffectOutcome::Unsupported => {
                hold.state = NativeState::ReleaseUnconfirmed;
                Err(ActionFailure::NotSubmitted)
            }
            EffectOutcome::PossiblySubmitted => Err(ActionFailure::PossiblySubmitted),
        }
    }

    /// Managed `ResetFunctionRowInput` while the run goes on: ends every press
    /// as its key's release does.
    pub fn cancel(&mut self, effects: &mut impl ActionEffects) -> Result<(), ActionFailure> {
        self.wmi_decrease = false;
        self.wmi_increase = false;
        self.release_at_key_up(effects)
    }

    /// Managed `ResetAsync` at the end of the run: ends the WMI routes and
    /// releases a native hold. Nothing asks after it, so a release that was
    /// not submitted fails it.
    pub fn reset(&mut self, effects: &mut impl ActionEffects) -> Result<(), ActionFailure> {
        self.wmi_decrease = false;
        self.wmi_increase = false;
        // Neutralization is a distinct effect from a possibly submitted press.
        // A possibly submitted release itself is never retried.
        self.release_native(effects)
    }

    /// What the hold left now means for recovery.
    pub fn leftover(&self) -> Leftover {
        self.native
            .as_ref()
            .map_or_else(Leftover::default, |hold| Leftover {
                release_lost: true,
                output_uncertain: matches!(
                    hold.state,
                    NativeState::PressUncertain | NativeState::ReleaseUncertain
                ),
            })
    }
}

fn require_applied(outcome: EffectOutcome<()>) -> Result<(), ActionFailure> {
    match outcome {
        EffectOutcome::Confirmed(()) => Ok(()),
        EffectOutcome::PossiblySubmitted => Err(ActionFailure::PossiblySubmitted),
        EffectOutcome::NoOp | EffectOutcome::Unsupported | EffectOutcome::NotSubmitted => {
            Err(ActionFailure::NotSubmitted)
        }
    }
}

/// Single current-user consumer. The caller supplies the effects and owns
/// their lifetime. The native Agent role `agent-function-row-v1` runs it with
/// effects that submit nothing.
pub struct ActionWorker {
    actions: HookActions,
    executor: Executor,
}

#[derive(Debug, Eq, PartialEq)]
pub struct WorkerReport {
    pub action_failure: Option<ActionFailure>,
    pub reset: Result<(), ActionFailure>,
}

impl ActionWorker {
    /// Drain until the hook drops its sender, then perform one reset. A
    /// cancellation skips queued ordinary effects while retaining cleanup.
    pub fn run(mut self, effects: &mut impl ActionEffects) -> WorkerReport {
        let shared = std::sync::Arc::clone(&self.actions.1);
        let cancelled = &shared.cancel_actions;
        let mut action_failure = None;
        let mut retry_at = None;
        loop {
            retry_at = self.executor.retry_at(retry_at);
            let next = self.actions.dispatch_until(retry_at, |delivered| {
                if cancelled.load(SeqCst) && !delivered.is_cleanup() {
                    return Ok(());
                }
                let result = match delivered {
                    Delivered::Row(event) => self.executor.execute(event, effects),
                    Delivered::Navigation { key, .. } => effects.navigation(key).delivery_result(),
                    Delivered::Shortcut(shortcut) => {
                        effects.layer_shortcut(shortcut).delivery_result()
                    }
                    // Managed `ResetFunctionRowInput` after the layer cancelled a
                    // delivered press.
                    Delivered::Reset => self.executor.cancel(effects),
                };
                action_failure = result.err();
                result
            });
            match next {
                Next::Dispatched => {}
                Next::Closed => break,
                Next::Elapsed => {
                    retry_at = None;
                    if let Err(failure) = self.executor.retry_release(effects) {
                        // As a key's release that fails: the run ends.
                        action_failure = Some(failure);
                        shared.flag(Recovery::ReleaseLost);
                    }
                }
            }
        }
        let reset = self.executor.reset(effects);
        WorkerReport {
            action_failure,
            reset,
        }
    }
}

impl Drop for ActionWorker {
    fn drop(&mut self) {
        let shared = &self.actions.1;
        let leftover = self.executor.leftover();
        if leftover.release_lost {
            shared.flag(Recovery::ReleaseLost);
        }
        if leftover.output_uncertain {
            shared.flag(Recovery::OutputUncertain);
        }
        shared.worker_pending.store(false, SeqCst);
        shared.release_slot_if_safe();
    }
}

impl FunctionRowHook {
    /// Construct the typed queue and its consumer together so clean handoff
    /// waits for the worker's reset as well as queue and hook retirement.
    pub fn with_executor() -> (Self, HookControl, ActionWorker) {
        let (hook, control, actions) = Self::new();
        hook.shared.worker_pending.store(true, SeqCst);
        let worker = ActionWorker {
            actions,
            executor: Executor::default(),
        };
        (hook, control, worker)
    }
}
