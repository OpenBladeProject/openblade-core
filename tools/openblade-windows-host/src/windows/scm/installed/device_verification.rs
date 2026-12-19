//! When a confirmed read verifies the exact device, what withdraws it, and
//! when the read source owes the read that verifies it.
//!
//! Managed sets `DeviceVerified` when an observation reads the device and
//! keeps it between observations (`ServiceControlRuntime.GetStatus`); it has
//! no steady-state observation. It withdraws it on the third consecutive
//! observation whose presence probe cannot find the device
//! (`ObservationFailureThreshold`, ServiceControlRuntime.cs 573;
//! `PublishUnavailableDeviceObservation` 18379, `ObserveFastPathAsync`
//! 18633) and when a transition's admission fails (`PublishFullUnavailable`).
//! Misses one and two publish `CheckingConnection` and stay verified, and a
//! read failure on a present device never withdraws it (18584).
//!
//! Native keeps it the same way. A confirmed read verifies the device for as
//! long as reads stay admitted under the same device proof: low power and
//! lost custody admit none, so they withdraw it. A new lifecycle epoch alone
//! (a session, power or suspend notice) carries it over, as managed keeps it
//! across those notices. The device proof (the custody's lease generation)
//! is fixed for the life of the Service process, so in production only the
//! lifecycle epoch changes; a test custody also exercises a new proof.
//! Native's presence probe is the status metadata's HID enumeration
//! (`ObservedStatus::publish`), which runs at every subscription refresh and
//! `getStatus`: each completed enumeration other than a matched host with
//! one candidate control HID is a miss, and [`MISSES`] in a row withdraw the
//! verification until a confirmed read. A refresh that brought back no
//! enumeration (a stalled or still-running observer) is no probe at all, as
//! managed's blocked probe delays its observation without failing it.
//! Probes are not counted while reads are not admitted. A read failure counts
//! nothing.
//!
//! The read source owes the origin tick one read under each new read
//! admission, as managed observes after its lifecycle notices. While the
//! device is unverified (never verified or withdrawn) and the last probe
//! found it, it owes one again once [`RETRY`] has passed since the last read
//! job started, as managed's Driver-mode maintenance asks
//! `TryGetVerifiedDevice` every 15 s; so a device that returns, or a read
//! that failed, is read again within that interval and never more often. A
//! verified device owes none in steady state.
use crate::discovery::performance::ReadAdmission;
use std::{cell::Cell, time::Duration};
use tokio::time::Instant;

/// Managed `ObservationFailureThreshold`: the probe miss that withdraws.
pub(super) const MISSES: u8 = 3;
/// The owed read's deadline, the convergence loop's (`OBSERVE_BUDGET`).
pub(super) const BUDGET: Duration = Duration::from_secs(5);
/// The least time between the reads an unverified device is owed: managed's
/// Driver-mode maintenance interval.
pub(super) const RETRY: Duration = Duration::from_secs(15);

/// The read source's device verification.
#[derive(Default)]
pub(super) struct Cadence {
    /// The admission of the last confirmed read.
    confirmed: Cell<Option<ReadAdmission>>,
    /// The admission and start of the last read job that reached the worker.
    started: Cell<Option<(ReadAdmission, Instant)>>,
    /// Consecutive presence probes that did not find the device.
    misses: Cell<u8>,
    /// The probe withdrew the verification; only a confirmed read restores it.
    withdrawn: Cell<bool>,
    /// Whether the last counted probe found the device.
    found: Cell<bool>,
}

impl Cadence {
    /// A read job reached the worker under `admission` at `at`.
    pub(super) fn started(&self, admission: ReadAdmission, at: Instant) {
        self.started.set(Some((admission, at)));
    }

    /// A read confirmed under `admission` was retained.
    pub(super) fn confirmed(&self, admission: ReadAdmission) {
        self.confirmed.set(Some(admission));
        self.misses.set(0);
        self.withdrawn.set(false);
    }

    /// One completed presence probe, taken while reads are admitted.
    pub(super) fn probed(&self, present: bool) {
        self.found.set(present);
        if present {
            self.misses.set(0);
            return;
        }
        let misses = self.misses.get().saturating_add(1);
        self.misses.set(misses);
        if misses >= MISSES {
            self.withdrawn.set(true);
        }
    }

    /// Whether a confirmed read verifies the device while reads are
    /// admitted under `current`: one under the same device proof, not
    /// withdrawn by the probe.
    pub(super) fn holds(&self, current: ReadAdmission) -> bool {
        !self.withdrawn.get()
            && self
                .confirmed
                .get()
                .is_some_and(|confirmed| confirmed.generation == current.generation)
    }

    /// Whether the read source owes its own read under `admission` at `now`:
    /// none has started under it, or the device is unverified, the last probe
    /// found it and the last read job started at least [`RETRY`] ago.
    pub(super) fn due(&self, admission: ReadAdmission, now: Instant) -> bool {
        match self.started.get() {
            Some((started, at)) if started == admission => {
                !self.holds(admission)
                    && self.found.get()
                    && now.saturating_duration_since(at) >= RETRY
            }
            _ => true,
        }
    }

    /// Moves the last read job's start `by` into the past.
    #[cfg(test)]
    pub(super) fn age(&self, by: Duration) {
        if let Some((admission, at)) = self.started.get() {
            self.started.set(Some((admission, at - by)));
        }
    }
}
