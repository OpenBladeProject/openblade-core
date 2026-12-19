//! Last-pressed A/D priority over strokes the driver already intercepted
//! (managed `SnapTapPriorityCore` and `SnapTapDriverInputProcessor`).
//!
//! The driver consumes every hooked A and D stroke, so nothing reaches
//! Windows unless the worker sends it back. The core decides which key wins
//! and asks for the releases and restorations priority needs; the processor
//! forwards each stroke the core does not suppress exactly once, through the
//! priority route while SnapTap decides the order and the focus-free
//! pass-through route otherwise. Any output that may have reached the driver
//! out of plan poisons both: nothing is retried, released or cleaned up
//! afterwards. Time is the worker's monotonic clock in 100 ns ticks.
use super::protocol::Stroke;

pub const A: u16 = 0x1E;
pub const D: u16 = 0x20;
/// Managed's default restored-key cadence, `1000d / 30` ms, in 100 ns ticks.
/// The worker always passes the cadence of the user's keyboard speed.
pub const DEFAULT_CADENCE: u64 = 333_333;

/// One or two strokes submitted together (managed `SnapTapOutputBatch`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Batch {
    first: Stroke,
    second: Option<Stroke>,
}

impl Batch {
    pub const fn one(stroke: Stroke) -> Self {
        Self {
            first: stroke,
            second: None,
        }
    }

    pub const fn pair(first: Stroke, second: Stroke) -> Self {
        Self {
            first,
            second: Some(second),
        }
    }

    pub const fn count(self) -> usize {
        if self.second.is_some() { 2 } else { 1 }
    }

    pub fn strokes(self) -> impl Iterator<Item = Stroke> {
        std::iter::once(self.first).chain(self.second)
    }
}

/// A sender failed after it may have submitted (managed: it threw).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Uncertain;

/// How many strokes of a batch a sender submitted, in order.
pub type Sent = Result<usize, Uncertain>;

/// Managed `SnapTapInputResult`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Decision {
    pub handled: bool,
    pub suppress: bool,
}

const fn up(scan: u16) -> Stroke {
    Stroke { scan, down: false }
}

const fn down(scan: u16) -> Stroke {
    Stroke { scan, down: true }
}

/// Managed `SnapTapPriorityCore`: single-threaded, one instance per worker.
pub struct PriorityCore {
    cadence: u64,
    restored_repeat: bool,
    emitted_repeat: bool,
    repeat_started: u64,
    next_repeat_due: u64,
    first: u16,
    second: u16,
    winner: u16,
    enabled: bool,
    faulted: bool,
}

impl PriorityCore {
    /// A zero or absent cadence takes the managed default.
    pub fn new(cadence: Option<u64>) -> Self {
        Self {
            cadence: cadence
                .filter(|cadence| *cadence > 0)
                .unwrap_or(DEFAULT_CADENCE),
            restored_repeat: false,
            emitted_repeat: false,
            repeat_started: 0,
            next_repeat_due: 0,
            first: 0,
            second: 0,
            winner: 0,
            enabled: false,
            faulted: false,
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn faulted(&self) -> bool {
        self.faulted
    }

    pub fn physically_released(&self) -> bool {
        self.first == 0 && self.second == 0
    }

    /// The scan code Windows currently holds down for priority, or zero.
    pub fn winner(&self) -> u16 {
        self.winner
    }

    pub fn enable(&mut self) -> bool {
        if self.faulted || !self.physically_released() || self.winner != 0 {
            return false;
        }
        self.enabled = true;
        true
    }

    pub fn poison(&mut self) {
        self.restored_repeat = false;
        self.enabled = false;
        self.faulted = true;
        self.winner = 0;
    }

    /// Turns priority off, releasing a held winner once.
    pub fn disable(&mut self, send: &mut dyn FnMut(Batch) -> Sent) {
        self.restored_repeat = false;
        let release = self.enabled && !self.faulted && self.winner != 0;
        self.enabled = false;
        if release {
            self.emit(Batch::one(up(self.winner)), 0, send);
        }
    }

    /// Repeats only a synthetically restored hold, once per due tick; missed
    /// ticks are never caught up.
    pub fn repeat_restored_winner(&mut self, now: u64, send: &mut dyn FnMut(Batch) -> Sent) {
        if !self.enabled || self.faulted || !self.restored_repeat || self.winner == 0 {
            return;
        }
        let elapsed = now.saturating_sub(self.repeat_started);
        if elapsed < self.next_repeat_due {
            return;
        }
        // Keep the phase at rates that are not multiples of the loop period,
        // but emit once even if the loop missed several deadlines.
        self.next_repeat_due = (elapsed / self.cadence + 1) * self.cadence;
        let winner = self.winner;
        self.emitted_repeat = self.emit(Batch::one(down(winner)), winner, send);
    }

    pub fn handle(
        &mut self,
        key: Stroke,
        now: u64,
        send: &mut dyn FnMut(Batch) -> Sent,
    ) -> Decision {
        if key.scan != A && key.scan != D {
            return Decision::default();
        }
        let held = self.first == key.scan || self.second == key.scan;
        if key.down && !held {
            if self.first == 0 {
                self.first = key.scan;
            } else {
                self.second = key.scan;
            }
        } else if !key.down && held {
            if self.first == key.scan {
                self.first = self.second;
            }
            self.second = 0;
        }
        if !self.enabled {
            return Decision::default();
        }

        let desired = if self.second != 0 {
            self.second
        } else {
            self.first
        };
        if desired == self.winner {
            if key.down && key.scan == self.winner {
                // Hardware resumed repeating this key; it owns the cadence again.
                let suppress = self.restored_repeat && self.emitted_repeat;
                self.restored_repeat = false;
                self.emitted_repeat = false;
                return Decision {
                    handled: true,
                    suppress,
                };
            }
            // Only a losing repeat is suppressed; it belongs to an older press.
            return Decision {
                handled: true,
                suppress: key.down && held && desired != key.scan,
            };
        }

        self.restored_repeat = false;
        if key.down {
            if self.winner != 0 && !self.emit(Batch::one(up(self.winner)), desired, send) {
                // No new down after an uncertain release.
                return Decision {
                    handled: false,
                    suppress: true,
                };
            }
            self.winner = desired;
            return Decision {
                handled: true,
                suppress: false,
            };
        }
        if desired == 0 {
            self.winner = 0;
            return Decision {
                handled: true,
                suppress: false,
            };
        }

        // Restoring a still-held key: the release and the restoration go
        // together, and the original release is suppressed on success.
        let restored = self.emit(Batch::pair(up(self.winner), down(desired)), desired, send);
        if restored {
            // A synthetic down holds the key but does not restart typematic.
            self.restored_repeat = true;
            self.emitted_repeat = false;
            self.repeat_started = now;
            self.next_repeat_due = self.cadence;
        }
        Decision {
            handled: restored,
            suppress: restored,
        }
    }

    fn emit(&mut self, batch: Batch, desired: u16, send: &mut dyn FnMut(Batch) -> Sent) -> bool {
        // A failure may follow a submission: never retry or clean up.
        if send(batch) != Ok(batch.count()) {
            self.poison();
            return false;
        }
        self.winner = desired;
        true
    }
}

/// Which sender a forwarded stroke uses (managed `send` and `passThrough`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Route {
    /// Bound to the SnapTap target window and its layout.
    Priority,
    /// Follows focus; only the stop refuses it.
    PassThrough,
}

/// The processor's output.
pub trait Output {
    fn send(&mut self, batch: Batch, route: Route) -> Sent;
}

/// The first output failure the processor saw (managed `Failure`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputFailure {
    /// `OutputCountMismatch`: fewer strokes than asked were submitted.
    CountMismatch { any_submitted: bool },
    /// `OutputSubmissionFailed`: the sender failed and may have submitted.
    SubmissionFailed,
}

impl OutputFailure {
    pub fn may_have_submitted(self) -> bool {
        match self {
            Self::CountMismatch { any_submitted } => any_submitted,
            Self::SubmissionFailed => true,
        }
    }
}

/// Managed `SnapTapDriverInputProcessor`.
pub struct Processor {
    core: PriorityCore,
    failure: Option<OutputFailure>,
}

impl Processor {
    pub fn new(cadence: Option<u64>) -> Self {
        Self {
            core: PriorityCore::new(cadence),
            failure: None,
        }
    }

    pub fn enabled(&self) -> bool {
        self.core.enabled()
    }

    pub fn faulted(&self) -> bool {
        self.core.faulted()
    }

    pub fn physically_released(&self) -> bool {
        self.core.physically_released()
    }

    pub fn winner(&self) -> u16 {
        self.core.winner()
    }

    pub fn failure(&self) -> Option<OutputFailure> {
        self.failure
    }

    /// Managed `ShouldSuspendPriority`: priority may turn off without a
    /// focused window only at an idle A/D, which emits nothing.
    pub fn should_suspend_priority(&self) -> bool {
        self.enabled() && !self.faulted() && self.winner() == 0 && self.physically_released()
    }

    /// Managed `CanPauseForDesktopLoss`: winner zero alone does not prove
    /// idle, as disabled processing tracks physical holds and a poison
    /// clears the winner.
    pub fn can_pause_for_desktop_loss(&self) -> bool {
        !self.faulted() && self.winner() == 0 && self.physically_released()
    }

    pub fn enable(&mut self) -> bool {
        self.core.enable()
    }

    pub fn poison(&mut self) {
        self.core.poison();
    }

    /// One intercepted A or D stroke. Any other scan code poisons: the driver
    /// contract admits only this pair, so an unexpected packet never becomes
    /// an arbitrary keyboard writer.
    pub fn handle(&mut self, key: Stroke, now: u64, output: &mut impl Output) -> bool {
        if key.scan != A && key.scan != D {
            self.core.poison();
            return false;
        }
        if self.core.faulted() {
            return false;
        }
        // Only enable and disable change this, between strokes.
        let route = if self.core.enabled() {
            Route::Priority
        } else {
            Route::PassThrough
        };
        let failure = &mut self.failure;
        let decision = self.core.handle(key, now, &mut |batch| {
            send(failure, output, batch, Route::Priority)
        });
        if self.core.faulted() {
            return false;
        }
        // The driver consumed the original, so forward it exactly once.
        if !decision.suppress && send(&mut self.failure, output, Batch::one(key), route) != Ok(1) {
            self.core.poison();
        }
        !self.core.faulted()
    }

    pub fn repeat_restored_winner(&mut self, now: u64, output: &mut impl Output) {
        let failure = &mut self.failure;
        self.core.repeat_restored_winner(now, &mut |batch| {
            send(failure, output, batch, Route::Priority)
        });
    }

    pub fn disable(&mut self, output: &mut impl Output) {
        let failure = &mut self.failure;
        self.core
            .disable(&mut |batch| send(failure, output, batch, Route::Priority));
    }
}

/// Records the first failure before the core poisons.
fn send(
    failure: &mut Option<OutputFailure>,
    output: &mut impl Output,
    batch: Batch,
    route: Route,
) -> Sent {
    let sent = output.send(batch, route);
    match sent {
        Ok(accepted) if accepted != batch.count() => {
            failure.get_or_insert(OutputFailure::CountMismatch {
                any_submitted: accepted > 0,
            });
        }
        Ok(_) => {}
        Err(Uncertain) => {
            failure.get_or_insert(OutputFailure::SubmissionFailed);
        }
    }
    sent
}
