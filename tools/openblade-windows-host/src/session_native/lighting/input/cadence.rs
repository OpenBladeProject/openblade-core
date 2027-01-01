//! When a frame is sent and when to look again: managed
//! `SessionLightingFrameCadence` and `SessionLightingFramePacer`, as pure
//! decisions over an explicit clock.
use std::time::Duration;

use openblade_domain::lighting_policy::{SIXTY_HZ, THIRTY_HZ};
use tokio::time::Instant;

use super::render::Frame;

/// Managed `LightingRefreshRate`, the status's effective rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Rate {
    ThirtyHz,
    SixtyHz,
}

impl Rate {
    pub(super) fn from_wire(value: i64) -> Option<Self> {
        match i32::try_from(value).ok()? {
            THIRTY_HZ => Some(Self::ThirtyHz),
            SIXTY_HZ => Some(Self::SixtyHz),
            _ => None,
        }
    }

    /// Managed `TimeSpan.FromTicks(TicksPerSecond / rate)`, in whole 100 ns
    /// ticks.
    pub(super) fn active_interval(self) -> Duration {
        Duration::from_nanos(
            100 * match self {
                Self::ThirtyHz => 10_000_000 / 30,
                Self::SixtyHz => 10_000_000 / 60,
            },
        )
    }

    /// Managed `StaticFrameThreshold` (15 frames), doubled at 60 Hz.
    fn static_threshold(self) -> u32 {
        match self {
            Self::ThirtyHz => 15,
            Self::SixtyHz => 30,
        }
    }
}

/// Managed `SessionLightingFrameCadence.StaticInterval`.
pub(super) const STATIC_INTERVAL: Duration = Duration::from_millis(200);
/// Managed `SessionLightingFrameCadence.KeepaliveInterval`.
pub(super) const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);

/// What to do with the frame just sampled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Decision {
    pub(super) send: bool,
    pub(super) next_interval: Duration,
}

/// Managed `SessionLightingFrameCadence`. It reads the clock on the
/// monotonic timeline, where managed reads `GetUtcNow`, so a clock change
/// cannot hold back or hurry a keepalive.
#[derive(Debug)]
pub(super) struct Cadence {
    active: Duration,
    threshold: u32,
    last_sent: Option<Frame>,
    last_sent_at: Option<Instant>,
    unchanged: u32,
}

impl Cadence {
    pub(super) fn new(rate: Rate) -> Self {
        Self {
            active: rate.active_interval(),
            threshold: rate.static_threshold(),
            last_sent: None,
            last_sent_at: None,
            unchanged: 0,
        }
    }

    /// Managed `Evaluate`: a changed frame is sent and keeps the active
    /// cadence; an unchanged one is skipped, slowing to the static interval
    /// after the threshold, and sent again once the keepalive is due.
    pub(super) fn evaluate(&mut self, frame: &Frame, now: Instant) -> Decision {
        let changed = self.last_sent.as_ref() != Some(frame);
        let next_interval = if changed {
            self.unchanged = 0;
            self.active
        } else {
            self.unchanged = self.threshold.min(self.unchanged + 1);
            if self.unchanged >= self.threshold {
                STATIC_INTERVAL
            } else {
                self.active
            }
        };
        let keepalive_due = self
            .last_sent_at
            .is_none_or(|sent| now.saturating_duration_since(sent) >= KEEPALIVE_INTERVAL);
        Decision {
            send: changed || keepalive_due,
            next_interval,
        }
    }

    /// Managed `RecordSent`, after the Service applied the frame.
    pub(super) fn record_sent(&mut self, frame: Frame, now: Instant) {
        self.last_sent = Some(frame);
        self.last_sent_at = Some(now);
    }
}

/// Managed `SessionLightingFramePacer`: at 30 Hz each wait is the interval;
/// at 60 Hz the waits follow absolute deadlines, so a slow frame is made up
/// instead of shifting every later one.
#[derive(Debug)]
pub(super) struct Pacer {
    rate: Rate,
    origin: Instant,
    next_deadline: Option<Duration>,
    last_interval: Option<Duration>,
}

impl Pacer {
    pub(super) fn new(rate: Rate, now: Instant) -> Self {
        Self {
            rate,
            origin: now,
            next_deadline: None,
            last_interval: None,
        }
    }

    /// Managed `WaitAsync`'s delay: how long to wait for the next frame, or
    /// `None` when the deadline already passed.
    pub(super) fn wait(&mut self, interval: Duration, now: Instant) -> Option<Duration> {
        if self.rate == Rate::ThirtyHz {
            return Some(interval);
        }
        let elapsed = now.saturating_duration_since(self.origin);
        let deadline = match self.next_deadline {
            Some(deadline) if self.last_interval == Some(interval) => {
                let mut deadline = deadline + interval;
                while deadline <= elapsed {
                    deadline += interval;
                }
                deadline
            }
            _ => elapsed + interval,
        };
        self.next_deadline = Some(deadline);
        self.last_interval = Some(interval);
        deadline.checked_sub(elapsed).filter(|wait| !wait.is_zero())
    }

    /// Managed `Reset`: after a failure, pace from a fresh origin.
    pub(super) fn reset(&mut self, now: Instant) {
        self.origin = now;
        self.next_deadline = None;
        self.last_interval = None;
    }
}
