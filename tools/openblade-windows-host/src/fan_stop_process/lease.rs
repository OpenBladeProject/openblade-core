//! Managed `So6120GuardianSignals` (`OpenBlade.FanStop.Core`): one caller
//! channel's liveness lease, and the owner's two channels together.
//!
//! Only liveness and stop requests cross a caller boundary. A channel renews
//! its lease with byte 1, asks for Auto with byte 2 and is lost with any
//! other byte, a disconnect or a lapsed lease; the first reason wins and is
//! never cleared.

use core::time::Duration;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// Managed `So6120GuardianStopReason` with its wire value (`OperationLimit`
/// belongs to the attended trial and never reaches the owner).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum StopReason {
    None = 0,
    ExplicitAuto = 1,
    CallerDisconnected = 2,
    LeaseExpired = 3,
}

/// Managed `RunOwnerAsync`'s leases: both channels renew every 500 ms and
/// lapse after the default 5 s, or 10 s before their first heartbeat.
pub const LEASE: Duration = Duration::from_secs(5);
pub const STARTUP_LEASE: Duration = Duration::from_secs(10);

/// One channel's lease over caller-supplied monotonic ticks (100 ns).
#[derive(Clone, Copy, Debug)]
pub struct Lease {
    lease: i64,
    startup: i64,
    renewed: i64,
    first: bool,
    reason: StopReason,
}

fn ticks(duration: Duration) -> i64 {
    i64::try_from(duration.as_nanos() / 100).unwrap_or(i64::MAX)
}

impl Lease {
    /// Managed's constructor bounds: a lease of 100 ms to 30 s, and a
    /// startup lease from that lease to 30 s.
    pub fn new(now: i64, lease: Duration, startup: Duration) -> Option<Self> {
        let valid = (Duration::from_millis(100)..=Duration::from_secs(30)).contains(&lease)
            && (lease..=Duration::from_secs(30)).contains(&startup);
        valid.then(|| Self {
            lease: ticks(lease),
            startup: ticks(startup),
            renewed: now,
            first: false,
            reason: StopReason::None,
        })
    }

    pub const fn reason(&self) -> StopReason {
        self.reason
    }

    pub const fn first_heartbeat(&self) -> bool {
        self.first
    }

    /// Managed `Receive`: the deadline first, then a renewal (`true`) or a
    /// stop (`false`, as after any earlier stop).
    pub fn receive(&mut self, byte: u8, now: i64) -> bool {
        self.check(now);
        if self.reason != StopReason::None {
            return false;
        }
        if byte == 1 {
            self.renewed = now;
            self.first = true;
            return true;
        }
        self.stop(if byte == 2 {
            StopReason::ExplicitAuto
        } else {
            StopReason::CallerDisconnected
        });
        false
    }

    /// Managed `CallerDisconnected`.
    pub fn disconnected(&mut self) {
        self.stop(StopReason::CallerDisconnected);
    }

    /// Managed `CheckDeadlineLocked`: a lapse at or past the active lease.
    pub fn check(&mut self, now: i64) {
        let limit = if self.first { self.lease } else { self.startup };
        if now.saturating_sub(self.renewed) >= limit {
            self.stop(StopReason::LeaseExpired);
        }
    }

    fn stop(&mut self, reason: StopReason) {
        if self.reason == StopReason::None {
            self.reason = reason;
        }
    }
}

/// Which caller channel a byte or a loss came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel {
    /// The Service's named pipe (managed `serviceSignals`).
    Service,
    /// The proxy's inherited control pipe (managed `proxySignals`).
    Proxy,
}

/// Why the owner was asked to end Stop, across both channels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cause {
    /// A channel asked for Auto.
    Auto,
    /// A channel was lost, its lease lapsed or the startup handshake did not
    /// complete.
    Lost,
}

/// The owner's caller as the hold loop sees it: whether it asked to stop,
/// and a wait that a stop ends early.
pub trait Caller {
    fn stopped(&self) -> Option<Cause>;
    /// Waits `duration` or until [`Caller::stopped`].
    fn pause(&self, duration: Duration);
}

impl<T: Caller + ?Sized> Caller for std::sync::Arc<T> {
    fn stopped(&self) -> Option<Cause> {
        (**self).stopped()
    }

    fn pause(&self, duration: Duration) {
        (**self).pause(duration);
    }
}

struct Pair {
    service: Lease,
    proxy: Lease,
    /// Managed's linked `stop` cancelled directly: the handshake failed.
    canceled: bool,
}

impl Pair {
    fn lease(&mut self, channel: Channel) -> &mut Lease {
        match channel {
            Channel::Service => &mut self.service,
            Channel::Proxy => &mut self.proxy,
        }
    }

    fn cause(&self) -> Option<Cause> {
        if self.canceled {
            return Some(Cause::Lost);
        }
        // Managed links both stop tokens; an explicit Auto from either is
        // the caller's Auto, anything else a loss.
        match (self.service.reason(), self.proxy.reason()) {
            (StopReason::None, StopReason::None) => None,
            (StopReason::ExplicitAuto, _) | (_, StopReason::ExplicitAuto) => Some(Cause::Auto),
            _ => Some(Cause::Lost),
        }
    }
}

/// Both of the owner's channels, shared by their reader threads, the lease
/// watchdog and the hardware worker (managed's two `So6120GuardianSignals`
/// and their linked `stop` token). Time is this process's monotonic clock.
pub struct Signals {
    origin: Instant,
    pair: Mutex<Pair>,
    changed: Condvar,
}

impl Signals {
    pub fn new() -> Self {
        let origin = Instant::now();
        let lease = Lease::new(0, LEASE, STARTUP_LEASE).expect("managed lease bounds");
        Self {
            origin,
            pair: Mutex::new(Pair {
                service: lease,
                proxy: lease,
                canceled: false,
            }),
            changed: Condvar::new(),
        }
    }

    fn elapsed(&self) -> Duration {
        self.origin.elapsed()
    }

    fn lock(&self) -> MutexGuard<'_, Pair> {
        self.pair.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A channel's byte; `false` once that channel has stopped, when its
    /// reader returns.
    pub fn receive(&self, channel: Channel, byte: u8) -> bool {
        self.receive_at(channel, byte, self.elapsed())
    }

    /// [`Signals::receive`] at `elapsed` since this process's origin.
    pub(super) fn receive_at(&self, channel: Channel, byte: u8, elapsed: Duration) -> bool {
        let mut pair = self.lock();
        let renewed = pair.lease(channel).receive(byte, ticks(elapsed));
        drop(pair);
        self.changed.notify_all();
        renewed
    }

    pub fn disconnected(&self, channel: Channel) {
        self.lock().lease(channel).disconnected();
        self.changed.notify_all();
    }

    /// Managed's 50 ms watchdog tick on both leases.
    pub fn check(&self) {
        self.check_at(self.elapsed());
    }

    /// [`Signals::check`] at `elapsed` since this process's origin.
    pub(super) fn check_at(&self, elapsed: Duration) {
        let now = ticks(elapsed);
        let mut pair = self.lock();
        pair.service.check(now);
        pair.proxy.check(now);
        drop(pair);
        self.changed.notify_all();
    }

    /// Managed `stop.CancelAsync()` after a failed handshake.
    pub fn cancel(&self) {
        self.lock().canceled = true;
        self.changed.notify_all();
    }

    /// Waits up to `timeout` for both first heartbeats; `false` when it
    /// lapsed or a channel stopped first (managed `WhenAll(FirstHeartbeat)`
    /// with the startup token linked to `stop`).
    pub fn await_first_heartbeats(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut pair = self.lock();
        loop {
            if pair.cause().is_some() {
                return false;
            }
            if pair.service.first_heartbeat() && pair.proxy.first_heartbeat() {
                return true;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            pair = self
                .changed
                .wait_timeout(pair, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl Default for Signals {
    fn default() -> Self {
        Self::new()
    }
}

impl Caller for Signals {
    fn stopped(&self) -> Option<Cause> {
        self.lock().cause()
    }

    fn pause(&self, duration: Duration) {
        let deadline = Instant::now() + duration;
        let mut pair = self.lock();
        while pair.cause().is_none() {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return;
            };
            pair = self
                .changed
                .wait_timeout(pair, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}
