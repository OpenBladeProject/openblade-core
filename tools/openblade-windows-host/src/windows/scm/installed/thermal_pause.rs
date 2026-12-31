//! The pause after paired thermal reads (0D/82, and a Custom level getter)
//! that were sent and not answered.
//!
//! Such a read spends one transaction ID for the life of the process
//! (`transactions`), and every read and write draws on the same IDs: 254 on
//! this product's own reader, 31 on 34 other models. Managed starts its IDs
//! again with each session and has no such pause. So after a second unanswered
//! read in a row the next ordinary one waits 15 s, doubling with each further
//! one up to 5 minutes (`query_backoff`), and a confirmed read ends the pause.
//! One missed reply alone pauses nothing: the next poll, 2 s later, reads again
//! before the last confirmed state leaves the status. One pause covers a
//! client's polls and the Service's own reads: with nothing answered, 254 IDs
//! last over 20 hours and 31 about 2.
//!
//! These read at once, and count as any other read when they are not answered:
//!
//! - an explicit check, an ObserveState that asks for no live reading. The
//!   tray's "Check current state" and the Session Agent's one read after an
//!   unclear shortcut send it; a poll always asks for a live reading, and
//!   sends none when it has none to ask for;
//! - the first read job under a new read admission (`device_verification`),
//!   one per session, power or suspend notice;
//! - a mutation's preread and readback, which are part of a write and never
//!   pass through here.
//!
//! The laptop may still be waking at such a notice, so the first unanswered
//! read under a new admission pauses the reads for 15 s only, whatever the
//! pause had grown to. The next one in a row goes on where the pause was, so
//! a notice costs at most one more ID.
//!
//! The worker reports each read as it ends (`ThermalReads`), so one whose
//! caller has left by then is counted too. A read that sent nothing, was
//! canceled before its deadline or lost its admission changes nothing.
use super::{ReadCustody, query_backoff::Backoff};
use crate::discovery::performance::{ReadAdmission, ThermalReads, UnansweredJobs};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::time::Instant;

/// The unanswered reads in a row.
#[derive(Clone, Copy, Default)]
struct State {
    /// The pause, from the second one on.
    backoff: Backoff,
    /// Whether there was one.
    unanswered: bool,
    /// The read admission the last one ended under.
    admission: Option<ReadAdmission>,
}

#[derive(Clone, Default)]
pub(super) struct ThermalPause {
    state: Arc<Mutex<State>>,
    /// The mutation jobs that ended with a request unanswered (`ThermalReads`).
    unanswered_jobs: Arc<UnansweredJobs>,
}

impl ThermalPause {
    // Each update is one assignment, so a poisoned state is still whole.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether an ordinary thermal read waits at `now`.
    pub(super) fn holds(&self, now: Instant) -> bool {
        !self.state().backoff.due(now)
    }

    /// What a job under `lease` reports its thermal reads to.
    pub(super) fn reads(&self, lease: Arc<dyn ReadCustody>) -> ThermalReads {
        let pause = self.clone();
        ThermalReads::new(self.unanswered_jobs.clone(), move |confirmed| {
            pause.ended(confirmed, lease.authorize(), Instant::now());
        })
    }

    /// Whether the last thermal read that counted was unanswered.
    #[cfg(any(
        feature = "service-fan-curve-v1",
        feature = "service-keyboard-driver-mode-v1",
        feature = "service-lighting-restore-v1",
        all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1")
    ))]
    pub(super) fn unanswered(&self) -> bool {
        self.state().unanswered
    }

    /// How many mutation jobs have ended with a request unanswered.
    #[cfg(any(
        feature = "service-fan-curve-v1",
        feature = "service-keyboard-driver-mode-v1",
        feature = "service-lighting-restore-v1",
        all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1"),
        all(
            feature = "service-profile-triggers-v1",
            feature = "service-one-shot-laptop-controls-v1"
        )
    ))]
    pub(super) fn unanswered_jobs(&self) -> u64 {
        self.unanswered_jobs.any()
    }

    /// How many of those a reading ended.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn unanswered_readings(&self) -> u64 {
        self.unanswered_jobs.readings()
    }

    #[cfg(test)]
    #[cfg(any(
        feature = "service-fan-curve-v1",
        feature = "service-keyboard-driver-mode-v1",
        feature = "service-lighting-restore-v1",
        all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1")
    ))]
    pub(super) fn count_unanswered_job_for_tests(&self) {
        self.unanswered_jobs.record(true);
    }

    /// A thermal read ended at `now` under `admission`: confirmed, or with a
    /// request unanswered.
    pub(super) fn ended(&self, confirmed: bool, admission: Option<ReadAdmission>, now: Instant) {
        let mut state = self.state();
        let last = *state;
        let backoff = if confirmed || !last.unanswered {
            Backoff::default()
        } else if last.backoff.failing() && admission != last.admission {
            last.backoff.restarted(now)
        } else {
            last.backoff.after(false, now)
        };
        *state = State {
            backoff,
            unanswered: !confirmed,
            admission,
        };
    }

    /// The same failures with the pause over, as its interval passing would.
    #[cfg(test)]
    pub(super) fn end_for_tests(&self) {
        let mut state = self.state();
        state.backoff = state.backoff.ended();
    }
}

#[cfg(test)]
impl super::ReadSource {
    /// Whether an ordinary thermal read waits now.
    pub(in super::super) fn thermal_pause_holds_for_tests(&self) -> bool {
        self.thermal_pause.holds(Instant::now())
    }
    /// Whether the last thermal read that counted was unanswered.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(in super::super) fn thermal_read_unanswered_for_tests(&self) -> bool {
        self.thermal_pause.state().unanswered
    }
    /// Counts two unanswered reads now, which start the pause.
    #[cfg(any(
        feature = "service-live-readings-v1",
        feature = "service-thermal-mutation-v1",
        feature = "service-power-observation-v1"
    ))]
    pub(in super::super) fn pause_thermal_reads_for_tests(&self) {
        for _ in 0..2 {
            self.thermal_pause
                .ended(false, self.lease.authorize(), Instant::now());
        }
    }
    /// The pause `by` later.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn age_thermal_pause_for_tests(&self, by: std::time::Duration) {
        let mut state = self.thermal_pause.state();
        state.backoff = state.backoff.aged(by);
    }
    /// `ThermalPause::end_for_tests` on this source.
    pub(in super::super) fn end_thermal_pause_for_tests(&self) {
        self.thermal_pause.end_for_tests();
    }
}

#[cfg(test)]
#[path = "thermal_pause_tests.rs"]
mod tests;
