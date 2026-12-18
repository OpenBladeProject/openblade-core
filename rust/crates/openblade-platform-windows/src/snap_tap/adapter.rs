//! Synchronous message-loop adapter for the fixed A/D policy.
//!
//! It publishes the policy status after each retrieved message, as managed
//! `SnapTapWindowsHookLoop.InputLoop` does, through the owner's publisher,
//! which must never write a file on this thread.
//!
//! Windows delivers low-level hook calls as sent messages, so they also arrive
//! while this thread waits inside its own `SendInput`: during a leased
//! callback's submission, a timer repeat, or the retirement release. The
//! policy is busy then, so the hook passes such an edge on and queues it
//! (`Pending`), and the adapter settles it right after the submission. The
//! retirement release is not settled: its edges belong to Windows.

use super::{
    Admission, Context, Failure, HookEvent, Output, OwnershipAdmission, Reason, SnapTap, Status,
    Stroke,
};
use std::panic::{AssertUnwindSafe, catch_unwind};

#[cfg(windows)]
#[cfg_attr(not(feature = "snap-tap-hook"), allow(dead_code))]
// Only the Agent role built with `snap-tap-hook` runs the native hook.
pub(super) mod native;

pub(super) type Route<'a> = dyn FnMut(HookEvent) -> bool + 'a;

/// Room for the edges one `SendInput` call can overlap. Physical A/D edges
/// come at least a key press apart, so more than this means input was lost.
const PENDING: usize = 8;

/// The A/D edges the hook passed on with no callback lease, oldest first,
/// and whether one was lost because the storage was full. Fixed storage: the
/// hook callback records into it and must not allocate.
#[derive(Clone, Copy, Default)]
pub(super) struct Pending {
    edges: [HookEvent; PENDING],
    len: usize,
    lost: bool,
}

impl Pending {
    /// Keeps a physical A/D edge. Injected and unrelated traffic is not the
    /// policy's to settle.
    fn record(&mut self, event: HookEvent) {
        if event.flags & 0x12 != 0 || event.stroke().is_none() {
            return;
        }
        match self.edges.get_mut(self.len) {
            Some(slot) => {
                *slot = event;
                self.len += 1;
            }
            None => self.lost = true,
        }
    }

    fn is_empty(&self) -> bool {
        self.len == 0 && !self.lost
    }

    fn edges(&self) -> &[HookEvent] {
        &self.edges[..self.len]
    }
}

trait Input: Output {
    fn admission(&mut self) -> Admission<'_>;
    fn stop_requested(&self) -> bool;
    fn keyboard_speed(&self) -> Option<u32>;
    fn released(&self, context: Context) -> (bool, bool);
    /// True once an earlier status write failed (managed `publisher.Failed`).
    fn publisher_failed(&self) -> bool;
    /// Hands the latest status to the owner's writer without blocking.
    fn publish(&mut self, status: Status, failure: Option<Failure>);
    /// Takes every edge the hook passed on with no callback lease so far.
    fn unleased(&mut self) -> Pending;
}

trait Messages {
    type Hook;
    type Message;

    fn install(&mut self) -> Result<Self::Hook, u32>;
    fn start_timer(&mut self) -> Result<usize, u32>;
    fn receive(&mut self, route: &mut Route<'_>) -> Result<Option<Self::Message>, u32>;
    fn timer_id(message: &Self::Message) -> Option<usize>;
    fn dispatch(&mut self, message: Self::Message, route: &mut Route<'_>);
    fn unhook(&mut self, hook: Self::Hook) -> Result<(), u32>;
    fn kill_timer(&mut self, timer: usize) -> Result<(), u32>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopFailure {
    Install(u32),
    TimerSetup(u32),
    Receive(u32),
    Unwind,
}

/// How an armed run ended. Only a policy `Off` with no loop, unhook or timer
/// error is a clean retirement; managed `CompleteCleanly` follows only that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retirement {
    pub policy_status: Status,
    pub policy_failure: Option<Failure>,
    pub loop_failure: Option<LoopFailure>,
    pub unhook_error: Option<u32>,
    pub timer_error: Option<u32>,
}

impl Retirement {
    pub fn clean(&self) -> bool {
        self.policy_status == Status::Off
            && self.policy_failure.is_none()
            && self.loop_failure.is_none()
            && self.unhook_error.is_none()
            && self.timer_error.is_none()
    }
}

struct Session<I> {
    input: I,
    state: SnapTap,
}

impl<I: Input> Session<I> {
    /// A leased hook callback: the policy decides, then settles the edges
    /// Windows delivered during any submission that decision made.
    fn callback(&mut self, event: HookEvent) -> bool {
        let suppress = self.route(event);
        self.settle();
        suppress
    }

    /// Settles the edges Windows passed on while this thread was inside its
    /// own `SendInput`, then those passed on during the settlement's own
    /// submissions. They already reached Windows, so each is routed as a
    /// forwarded edge and its decision is moot. Managed handles the same
    /// edge reentrantly and ends with no further repeats. A forwarded release
    /// of the key the policy holds also ends that hold here, and since the
    /// policy's own down of that key may have landed after it, the key is
    /// released once more, unless a later edge of the same call presses it
    /// again: Windows then ends with the key down whatever the order, as
    /// managed does. A lost edge leaves the held keys unknown and fails the
    /// run.
    fn settle(&mut self) {
        loop {
            let pending = self.input.unleased();
            if pending.is_empty() {
                return;
            }
            if pending.lost {
                self.state.fail(Reason::HeldOutputUncertain, false);
            }
            let edges = pending.edges();
            for (index, &event) in edges.iter().enumerate() {
                let winner = self.state.winner();
                self.route(event);
                if let (Some(stroke), Some(key)) = (event.stroke(), winner)
                    && !stroke.down
                    && stroke.key == key
                    && !edges[index + 1..]
                        .iter()
                        .any(|later| later.stroke() == Some(Stroke { key, down: true }))
                {
                    self.state.release_forwarded(key, &mut self.input);
                }
            }
        }
    }

    fn route(&mut self, event: HookEvent) -> bool {
        // Keep unrelated traffic out of the policy and out of foreground/session
        // sampling. The timer and admitted A/D events still check admission.
        let Some(stroke) = event.stroke() else {
            return false;
        };
        if event.flags & 0x12 != 0 || !self.state.live() {
            return false;
        }
        match catch_unwind(AssertUnwindSafe(|| {
            let observation = self.input.observe();
            if observation.stop_requested {
                // GetMessage can deliver sent callbacks after cancellation.
                // A forwarded release ends ownership of that press. A later
                // forwarded down belongs to Windows, including at retirement.
                if let Some(winner) = self.state.winner() {
                    if !observation.active_console
                        || !self.state.context_matches(observation.context)
                    {
                        self.state.fail(Reason::HeldOutputUncertain, true);
                    } else if !stroke.down && stroke.key == winner {
                        self.state.winner = None;
                        self.state.repeat = None;
                    }
                }
                return false;
            }
            self.state
                .on_key(observation, Some(event), &mut self.input)
                .suppress
        })) {
            Ok(suppress) => suppress,
            Err(_) => {
                self.state.fail(Reason::HookCallbackFailed, false);
                false
            }
        }
    }

    fn drive<M: Messages>(&mut self, messages: &mut M, timer: usize) -> Result<(), LoopFailure> {
        while self.state.live() && !self.input.stop_requested() {
            let Some(message) = messages
                .receive(&mut |event| self.callback(event))
                .map_err(LoopFailure::Receive)?
            else {
                break;
            };

            let observation = self.input.observe();
            if observation.stop_requested || !self.state.live() {
                break;
            }
            if self.state.refresh_due(observation.at) {
                self.state.refresh(observation.at, &self.input.admission());
            }
            if !self.state.live() {
                break;
            }

            let (global, mapped) = self.input.released(observation.context);
            self.state.reconcile(observation.context, global, mapped);
            if M::timer_id(&message) == Some(timer) {
                self.state.repeat(observation.at, false, &mut self.input);
                self.settle();
            }
            if self.input.publisher_failed() {
                self.state.fail(Reason::StatusWriteFailed, false);
            }
            self.input
                .publish(self.state.status(), self.state.failure());
            // Windows sees the original retrieved message after policy processing.
            messages.dispatch(message, &mut |event| self.callback(event));
        }
        Ok(())
    }

    fn stop(&mut self) {
        if !self.state.live() {
            return;
        }
        // No callback lease survives receive/dispatch. Resample admission before
        // the one possible owned release, even if the last snapshot is young.
        let mut observation = self.input.observe();
        if self.state.winner().is_some() {
            observation.active_console &= self.input.admission().rejection().is_none();
        }
        // No settlement follows: the policy has retired, and an edge passed on
        // during this last release belongs to Windows, like any later one.
        self.state.stop(observation, &mut self.input);
    }
}

/// `Ok(None)`: canceled before the hook was installed. The Windows marker may
/// already be acquired then, and managed completes it as a clean stop.
fn run<I: Input, M: Messages>(
    input: I,
    mut messages: M,
    ownership: OwnershipAdmission<impl FnOnce() -> bool>,
) -> Result<Option<Retirement>, Reason> {
    let mut input = input;
    let speed = input.keyboard_speed();
    let rejection = input.admission().rejection();
    let stop_requested = input.stop_requested();
    let Some(state) = SnapTap::start(rejection, speed, stop_requested, ownership, || {
        input.observe().at
    })?
    else {
        return Ok(None);
    };

    // Managed publishes WaitingForRelease before its last stop check and the
    // hook installation, whatever the policy's initial state.
    input.publish(Status::WaitingForRelease, None);
    if input.stop_requested() {
        return Ok(None);
    }

    let mut session = Session { input, state };
    let (mut hook, mut timer) = (None, None);
    let mut loop_failure = catch_unwind(AssertUnwindSafe(|| {
        hook = Some(messages.install().map_err(LoopFailure::Install)?);
        let id = messages.start_timer().map_err(LoopFailure::TimerSetup)?;
        timer = Some(id);
        session.drive(&mut messages, id)
    }))
    .unwrap_or(Err(LoopFailure::Unwind))
    .err();

    if loop_failure.is_some() {
        session.state.fail(Reason::HookLoopFailed, false);
    } else if catch_unwind(AssertUnwindSafe(|| session.stop())).is_err() {
        session.state.fail(Reason::OutputAdmissionRejected, false);
        loop_failure.get_or_insert(LoopFailure::Unwind);
    }

    // Neither teardown failure can skip the other attempt. An Off policy
    // status alone says nothing about hook or timer retirement.
    let unhook_error = hook.and_then(|hook| messages.unhook(hook).err());
    let timer_error = timer.and_then(|timer| messages.kill_timer(timer).err());
    Ok(Some(Retirement {
        policy_status: session.state.status(),
        policy_failure: session.state.failure(),
        loop_failure,
        unhook_error,
        timer_error,
    }))
}

#[cfg(test)]
mod tests;
