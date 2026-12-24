//! The pause after a paired thermal read (0D/82, and a Custom level getter)
//! that was sent and not answered.
//!
//! Such a read spends one transaction ID for the life of the process
//! (`transactions`), and every read and write draws on the same IDs: 254 on
//! this product's own reader, 31 on 34 other models. Managed starts its IDs
//! again with each session and has no such pause. So the next ordinary read
//! waits 15 s, doubling with each unanswered read in a row up to 5 minutes
//! (`query_backoff`), and a confirmed read ends the pause. One pause covers a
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
//! The worker reports each read as it ends (`ThermalReads`), so one whose
//! caller has left by then is counted too. A read that sent nothing, was
//! canceled before its deadline or lost its admission changes nothing.
use super::query_backoff::Backoff;
use crate::discovery::performance::ThermalReads;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::AtomicU64};
use tokio::time::Instant;

#[derive(Clone, Default)]
pub(super) struct ThermalPause {
    backoff: Arc<Mutex<Backoff>>,
    /// The mutation jobs that ended with a request unanswered (`ThermalReads`).
    unanswered_jobs: Arc<AtomicU64>,
}

impl ThermalPause {
    // Each update is one assignment, so a poisoned state is still whole.
    fn state(&self) -> MutexGuard<'_, Backoff> {
        self.backoff.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether an ordinary thermal read waits at `now`.
    pub(super) fn holds(&self, now: Instant) -> bool {
        !self.state().due(now)
    }

    /// What a job reports its thermal reads to.
    pub(super) fn reads(&self) -> ThermalReads {
        let pause = self.clone();
        ThermalReads::new(self.unanswered_jobs.clone(), move |confirmed| {
            pause.ended(confirmed, Instant::now());
        })
    }

    /// Whether the last thermal read that counted was unanswered.
    #[cfg(any(
        feature = "service-fan-curve-v1",
        feature = "service-keyboard-driver-mode-v1",
        all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1")
    ))]
    pub(super) fn unanswered(&self) -> bool {
        self.state().failing()
    }

    #[cfg(any(
        feature = "service-fan-curve-v1",
        feature = "service-keyboard-driver-mode-v1",
        all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1")
    ))]
    pub(super) fn unanswered_jobs(&self) -> u64 {
        self.unanswered_jobs
            .load(std::sync::atomic::Ordering::Acquire)
    }

    #[cfg(test)]
    #[cfg(any(
        feature = "service-fan-curve-v1",
        feature = "service-keyboard-driver-mode-v1",
        all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1")
    ))]
    pub(super) fn count_unanswered_job_for_tests(&self) {
        self.unanswered_jobs
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    pub(super) fn ended(&self, confirmed: bool, now: Instant) {
        let mut state = self.state();
        *state = state.after(confirmed, now);
    }

    /// The same failures with the pause over, as its interval passing would.
    #[cfg(test)]
    pub(super) fn end_for_tests(&self) {
        let mut state = self.state();
        *state = state.ended();
    }
}

#[cfg(test)]
impl super::ReadSource {
    /// Whether an ordinary thermal read waits now.
    pub(in super::super) fn thermal_pause_holds_for_tests(&self) -> bool {
        self.thermal_pause.holds(Instant::now())
    }
    /// Counts one unanswered read now.
    #[cfg(any(
        feature = "service-live-readings-v1",
        feature = "service-thermal-mutation-v1",
        feature = "service-power-observation-v1"
    ))]
    pub(in super::super) fn pause_thermal_reads_for_tests(&self) {
        self.thermal_pause.ended(false, Instant::now());
    }
    /// `ThermalPause::end_for_tests` on this source.
    pub(in super::super) fn end_thermal_pause_for_tests(&self) {
        self.thermal_pause.end_for_tests();
    }
}

#[cfg(test)]
#[path = "thermal_pause_tests.rs"]
mod tests;
