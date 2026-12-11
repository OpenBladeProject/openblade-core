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
//! lost custody admit none, so they withdraw it, and so does a new device
//! proof. A new lifecycle epoch alone (a session, power or suspend notice)
//! carries it over, as managed keeps it across those notices. Native's
//! presence probe is the status metadata's HID enumeration
//! (`ObservedStatus::publish`), which runs at every subscription refresh and
//! `getStatus`: each outcome other than a matched host with one candidate
//! control HID is a miss, and [`MISSES`] in a row withdraw the verification
//! until a confirmed read. Probes are not counted while reads are not
//! admitted. A read failure counts nothing.
//!
//! The read source owes the origin tick one read under each new read
//! admission, and one when the probe finds the device again after it
//! withdrew the verification, as managed observes after its lifecycle and
//! device notices. It owes none in steady state.
use crate::discovery::performance::ReadAdmission;
use std::{cell::Cell, time::Duration};

/// Managed `ObservationFailureThreshold`: the probe miss that withdraws.
pub(super) const MISSES: u8 = 3;
/// The owed read's deadline, the convergence loop's (`OBSERVE_BUDGET`).
pub(super) const BUDGET: Duration = Duration::from_secs(5);

/// The read source's device verification.
#[derive(Default)]
pub(super) struct Cadence {
    /// The admission of the last confirmed read.
    confirmed: Cell<Option<ReadAdmission>>,
    /// The admission of the last read job that reached the worker.
    started: Cell<Option<ReadAdmission>>,
    /// Consecutive presence probes that did not find the device.
    misses: Cell<u8>,
    /// The probe withdrew the verification; only a confirmed read restores it.
    withdrawn: Cell<bool>,
    /// The probe found the device again after withdrawing it, and no read
    /// job has started since.
    returned: Cell<bool>,
}

impl Cadence {
    /// A read job reached the worker under `admission`.
    pub(super) fn started(&self, admission: ReadAdmission) {
        self.started.set(Some(admission));
        self.returned.set(false);
    }

    /// A read confirmed under `admission` was retained.
    pub(super) fn confirmed(&self, admission: ReadAdmission) {
        self.confirmed.set(Some(admission));
        self.misses.set(0);
        self.withdrawn.set(false);
    }

    /// One presence probe, taken while reads are admitted.
    pub(super) fn probed(&self, present: bool) {
        if present {
            self.misses.set(0);
            if self.withdrawn.get() {
                self.returned.set(true);
            }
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

    /// Whether the read source owes its own read under `admission`: none
    /// has started under it, or the probe found the device again.
    pub(super) fn due(&self, admission: ReadAdmission) -> bool {
        self.returned.get() || self.started.get() != Some(admission)
    }
}
