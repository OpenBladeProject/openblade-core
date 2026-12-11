//! How long a confirmed read verifies the exact device, and when the read
//! source owes the read that keeps it verified.
//!
//! Managed sets `DeviceVerified` when an observation reads the device and
//! keeps it between observations (`ServiceControlRuntime.GetStatus`). It
//! withdraws it on the third consecutive observation that cannot find the
//! device (`ObservationFailureThreshold`, ServiceControlRuntime.cs 573;
//! `PublishUnavailableDeviceObservation`) or when a transition's admission
//! fails (`PublishFullUnavailable`); misses one and two publish
//! `CheckingConnection` and stay verified.
//!
//! Native verifies only from a confirmed read whose admission still holds
//! (`ReadSource::retained_verified`), so with no client polling, no read
//! would keep it. The origin tick therefore owes one read-only observation
//! at managed's periodic observation interval
//! (`ServicePeriodicObservationLoop.ObservationInterval`, [`INTERVAL`]),
//! measured from the start of the last read job of any caller, so a client
//! that observes more often defers it. A new read admission (a session,
//! power or suspend notice, or a re-acquired device) makes it owed at once,
//! as managed observes after its lifecycle notices. A job that brings back
//! no reading is a miss; [`MISSES`] in a row withdraw the verification. A
//! confirmed read is retained as verification for [`WINDOW`], the time the
//! third consecutive owed read has to settle, so the window withdraws only
//! where those reads could not run.
use crate::discovery::performance::ReadAdmission;
use std::{cell::Cell, time::Duration};
use tokio::time::Instant;

/// Managed `ServicePeriodicObservationLoop.ObservationInterval`.
pub(super) const INTERVAL: Duration = Duration::from_secs(15);
/// Managed `ObservationFailureThreshold`: the miss that withdraws.
pub(super) const MISSES: u8 = 3;
/// The owed read's deadline, the convergence loop's (`OBSERVE_BUDGET`).
pub(super) const BUDGET: Duration = Duration::from_secs(5);
/// How long a confirmed read verifies the device: [`MISSES`] intervals and
/// the last owed read's [`BUDGET`].
pub(super) const WINDOW: Duration =
    Duration::from_secs(INTERVAL.as_secs() * MISSES as u64 + BUDGET.as_secs());

/// The read source's verification cadence: when the last read job started,
/// under which admission, and how many jobs in a row brought back nothing.
#[derive(Default)]
pub(super) struct Cadence {
    started: Cell<Option<(ReadAdmission, Instant)>>,
    misses: Cell<u8>,
}

impl Cadence {
    /// A read job reached the worker at `at` under `admission`.
    pub(super) fn started(&self, admission: ReadAdmission, at: Instant) {
        self.started.set(Some((admission, at)));
    }

    /// A job's reading was retained.
    pub(super) fn confirmed(&self) {
        self.misses.set(0);
    }

    /// A job brought back no reading. True for the miss that withdraws the
    /// verification, which is published at once.
    pub(super) fn missed(&self) -> bool {
        let misses = self.misses.get().saturating_add(1);
        self.misses.set(misses);
        misses == MISSES
    }

    /// Whether a read that completed at `completed` still verifies the
    /// device at `now`. Its own admission is checked by the caller.
    pub(super) fn holds(&self, completed: Instant, now: Instant) -> bool {
        self.misses.get() < MISSES && now.saturating_duration_since(completed) < WINDOW
    }

    /// Whether the read source owes its own read under `admission` at
    /// `now`: none has started under it, or none for [`INTERVAL`].
    pub(super) fn due(&self, admission: ReadAdmission, now: Instant) -> bool {
        self.started.get().is_none_or(|(last, at)| {
            last != admission || now.saturating_duration_since(at) >= INTERVAL
        })
    }

    /// Moves the last job's start `by` into the past.
    #[cfg(test)]
    pub(super) fn age(&self, by: Duration) {
        if let Some((admission, at)) = self.started.get() {
            self.started.set(Some((admission, at - by)));
        }
    }
}
