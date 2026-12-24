//! How a paired thermal read ended, reported where the worker knows it.
//!
//! The installed read source pauses its thermal reads after one that was sent
//! and not answered, because the ID of the unanswered request is spent for the
//! life of the process (`transactions`). A read job and a mutation's own
//! preread and readback share `Attempt::read_reserved`, so both report here.
//! A mutation's job also counts itself when it ends with any request
//! unanswered, its 07/8C adapter query included, for a loop that would
//! repeat it at once (`step_spacing`).
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// Hears `true` for a confirmed read and `false` for one that spent an ID.
#[derive(Clone)]
pub(crate) struct ThermalReads {
    ended: Arc<dyn Fn(bool) + Send + Sync>,
    // Counted by mutation jobs alone.
    #[cfg_attr(not(feature = "service-thermal-mutation-v1"), allow(dead_code))]
    unanswered_jobs: Arc<AtomicU64>,
}

impl ThermalReads {
    pub(crate) fn new(
        unanswered_jobs: Arc<AtomicU64>,
        ended: impl Fn(bool) + Send + Sync + 'static,
    ) -> Self {
        Self {
            ended: Arc::new(ended),
            unanswered_jobs,
        }
    }
}

impl std::fmt::Debug for ThermalReads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ThermalReads")
    }
}

impl<P: Port, A: ObservationProof> Reader<P, A> {
    /// Reports the read that just ended. Nothing is reported for one that sent
    /// no request, whose every request was answered, that was canceled before
    /// its deadline, or whose admission is gone: none of these says that the
    /// device stopped answering.
    pub(super) fn thermal_read_ended(
        &self,
        confirmed: bool,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) {
        if let Some(reads) = &self.thermal_reads
            && (confirmed || self.unanswered(authorize, admission, limit))
        {
            (reads.ended)(confirmed);
        }
    }

    /// Counts the mutation job that just ended if it left a request
    /// unanswered, under the same conditions.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn mutation_ended(&self, authorize: Authorize<'_, A>, limit: Limit<'_>) {
        if let Some(reads) = &self.thermal_reads
            && self.unanswered(authorize, self.admission, limit)
        {
            reads.unanswered_jobs.fetch_add(1, Ordering::AcqRel);
        }
    }

    fn unanswered(&self, authorize: Authorize<'_, A>, admission: A, limit: Limit<'_>) -> bool {
        // A caller that leaves at the deadline cancels too.
        let canceled = limit.cancelled.load(Ordering::Acquire) && Instant::now() < limit.deadline;
        self.request.is_some() && !canceled && verify_admission(authorize, admission).is_ok()
    }
}
