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
//! nothing towards the withdrawal, but the first and second in a row publish
//! managed's `RefreshingControls` until a read confirms the device or a third
//! fails ([`Cadence::transient`]), which blocks writes until one does
//! ([`Cadence::reads_failed`]). A write job whose own reading the device left
//! unanswered counts as one (`Cadence::mutations_unanswered`), so changes
//! requested of a silent device do not hold that block back. So does an
//! observation that its deadline ends while it waits for a worker that does not
//! stop (`Cadence::draining`): it could read nothing either.
//!
//! The read source owes the origin tick one read under each new read
//! admission, as managed observes after its lifecycle notices. While the
//! device is unverified (never verified or withdrawn) and the last probe
//! found it, it owes one again once [`RETRY`] has passed since the last read
//! job started, as managed's Driver-mode maintenance asks
//! `TryGetVerifiedDevice` every 15 s; so a device that returns, or a read
//! that failed, is read again within that interval and never more often. A
//! verified device owes none in steady state; one whose read failed owes the
//! next until it succeeds or the third fails, so the transient reason ends.
//! An owed read that is not the first under its admission also waits for the
//! thermal reads' pause (`thermal_pause`).
use crate::discovery::performance::ReadAdmission;
use std::{cell::Cell, time::Duration};
use tokio::time::Instant;

/// Managed `ObservationFailureThreshold`: the probe miss that withdraws.
pub(super) const MISSES: u8 = 3;
/// The deadline of a read the source makes for itself (`own_read`): over the
/// 3 s its worker job may take, and under the inter-tick gap the lifecycle
/// tick takes for a sleep (`lifecycle_triggers::SLEPT`), since the tick waits
/// for the read.
pub(in super::super) const BUDGET: Duration = Duration::from_secs(4);
/// The least time between the reads an unverified device is owed: managed's
/// Driver-mode maintenance interval.
pub(super) const RETRY: Duration = Duration::from_secs(15);
/// The least time an observation has waited for a stopping worker when its
/// deadline tells that the worker is stuck. A canceled job ends within
/// milliseconds, so one that had less time left was only late itself.
#[cfg(feature = "service-thermal-mutation-v1")]
pub(in super::super) const STUCK: Duration = Duration::from_millis(500);

/// The read source's device verification.
#[derive(Default)]
pub(super) struct Cadence {
    /// The admission of the last confirmed read.
    confirmed: Cell<Option<ReadAdmission>>,
    /// The admission and start of the last read job that reached the worker.
    started: Cell<Option<(ReadAdmission, Instant)>>,
    /// Consecutive presence probes that did not find the device.
    misses: Cell<u8>,
    /// Consecutive read jobs that brought back no reading, and write jobs whose
    /// own reading the laptop left unanswered.
    failures: Cell<u8>,
    /// The write jobs counted so far (`mutations_unanswered`).
    #[cfg(feature = "service-thermal-mutation-v1")]
    unanswered_mutations: Cell<u64>,
    /// The last adapter round found no class while the device was in doubt.
    #[cfg(feature = "service-power-observation-v1")]
    classless: Cell<bool>,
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
        self.failures.set(0);
        self.withdrawn.set(false);
        #[cfg(feature = "service-power-observation-v1")]
        self.classless.set(false);
    }

    /// A started read job brought back no reading while reads stayed
    /// admitted (managed `consecutiveReadFailures`).
    pub(super) fn failed(&self) {
        self.failures.set(self.failures.get().saturating_add(1));
    }

    /// A write job's worker has stopped, and `total` write jobs have ended with
    /// a reading the present laptop did not answer (`ThermalReads`). Each is a
    /// failed reading like an observation's, counted once however many requests
    /// it sent, so that clicking on a silent laptop brings the block nearer. A
    /// job that sent nothing, or was refused or canceled, is none, and an
    /// unanswered setter leaves its row in doubt instead.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn mutations_unanswered(&self, total: u64) {
        if self.unanswered_mutations.replace(total) != total {
            self.failed();
        }
    }

    /// An observation begins to wait for a stopping worker, until `deadline` at
    /// the latest. The caller keeps the answer while it waits.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn draining<A: Fn() -> Option<ReadAdmission>>(
        &self,
        deadline: Instant,
        admitted: A,
    ) -> Draining<'_, A> {
        Draining {
            cadence: self,
            admission: admitted(),
            admitted,
            began: Instant::now(),
            deadline,
        }
    }

    /// Managed's reason while a verified device is in doubt: probe misses one
    /// and two publish `CheckingConnection`, read failures one and two
    /// `RefreshingControls`. The third of either publishes none.
    pub(super) fn transient(&self) -> Option<u8> {
        use crate::service_status::observation::{
            REASON_CHECKING_CONNECTION, REASON_REFRESHING_CONTROLS,
        };
        let counted = |count: u8| (1..MISSES).contains(&count);
        if counted(self.misses.get()) {
            Some(REASON_CHECKING_CONNECTION)
        } else {
            counted(self.failures.get()).then_some(REASON_REFRESHING_CONTROLS)
        }
    }

    /// An adapter round ended without a class. Beside a reason that `stood`
    /// before its last job and still stands, managed blocks writes for it until
    /// the device is observed again
    /// (`PublishCompletedUnresolvedPowerClassification`). A reason that comes
    /// after the round does not, and neither does the one this round's own job
    /// gives: managed's samples are no observation, so one missed reply there
    /// blocks nothing. Returns whether that is news.
    #[cfg(feature = "service-power-observation-v1")]
    pub(super) fn found_no_class(&self, stood: bool) -> bool {
        let doubted = stood && self.transient().is_some();
        self.classless.replace(doubted) != doubted
    }

    /// Whether a round found no class beside the reason that still stands
    /// ([`Self::found_no_class`]).
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn classless(&self) -> bool {
        #[cfg(feature = "service-power-observation-v1")]
        return self.classless.get() && self.transient().is_some();
        #[cfg(not(feature = "service-power-observation-v1"))]
        false
    }

    /// Whether the third read in a row, or a later one, failed on the present
    /// device: it stays verified, and writes are blocked until a read confirms
    /// it (managed `PublishVerifiedDeviceObservationFailure`).
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn reads_failed(&self) -> bool {
        self.failures.get() >= MISSES
    }

    /// One completed presence probe, taken while reads are admitted.
    pub(super) fn probed(&self, present: bool) {
        self.found.set(present);
        if present {
            self.misses.set(0);
            #[cfg(feature = "service-power-observation-v1")]
            self.classless
                .set(self.classless.get() && self.transient().is_some());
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

    /// Whether no read job has started under `admission`.
    pub(super) fn unread(&self, admission: ReadAdmission) -> bool {
        self.started
            .get()
            .is_none_or(|(started, _)| started != admission)
    }

    /// Whether the read source owes its own read under `admission` at `now`:
    /// none has started under it, or the device is unverified or its last read
    /// failed (once or twice in a row), the last probe found it and the last
    /// read job started at least [`RETRY`] ago.
    pub(super) fn due(&self, admission: ReadAdmission, now: Instant) -> bool {
        match self.started.get() {
            Some((started, at)) if started == admission => {
                (!self.holds(admission) || (1..MISSES).contains(&self.failures.get()))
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

/// An observation that waits for a stopping worker (`Cadence::draining`).
/// Dropped at its deadline after a wait of [`STUCK`], under the admission it
/// began with, it counts as a failed reading, and as the start of one, so the
/// source's own next read keeps its pace. Any other end counts nothing: the
/// worker stopped, its caller left, or it had too little time.
#[cfg(feature = "service-thermal-mutation-v1")]
#[must_use]
pub(super) struct Draining<'a, A: Fn() -> Option<ReadAdmission>> {
    cadence: &'a Cadence,
    admission: Option<ReadAdmission>,
    admitted: A,
    began: Instant,
    deadline: Instant,
}

#[cfg(feature = "service-thermal-mutation-v1")]
impl<A: Fn() -> Option<ReadAdmission>> Draining<'_, A> {
    /// The wait ended: the worker stopped, or failed to.
    pub(super) fn ended(mut self) {
        self.admission = None;
    }
}

#[cfg(feature = "service-thermal-mutation-v1")]
impl<A: Fn() -> Option<ReadAdmission>> Drop for Draining<'_, A> {
    fn drop(&mut self) {
        let Some(admission) = self.admission else {
            return;
        };
        if Instant::now() >= self.deadline
            && self.deadline.saturating_duration_since(self.began) >= STUCK
            && (self.admitted)() == Some(admission)
        {
            self.cadence.started(admission, self.began);
            self.cadence.failed();
        }
    }
}
