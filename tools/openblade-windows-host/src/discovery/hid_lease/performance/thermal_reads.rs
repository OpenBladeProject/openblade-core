//! How a paired thermal read ended, reported where the worker knows it.
//!
//! The installed read source pauses its thermal reads after one that was sent
//! and not answered, because the ID of the unanswered request is spent for the
//! life of the process (`transactions`). A read job and a mutation's own
//! preread and readback share `Attempt::read_reserved`, so both report here.
use super::*;
use std::sync::{Arc, atomic::Ordering};

/// Hears `true` for a confirmed read and `false` for one that spent an ID.
#[derive(Clone)]
pub(crate) struct ThermalReads(Arc<dyn Fn(bool) + Send + Sync>);

impl ThermalReads {
    pub(crate) fn new(ended: impl Fn(bool) + Send + Sync + 'static) -> Self {
        Self(Arc::new(ended))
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
        let Some(ThermalReads(ended)) = &self.thermal_reads else {
            return;
        };
        // A caller that leaves at the deadline cancels too.
        let canceled = limit.cancelled.load(Ordering::Acquire) && Instant::now() < limit.deadline;
        if confirmed
            || (self.request.is_some()
                && !canceled
                && verify_admission(authorize, admission).is_ok())
        {
            ended(confirmed);
        }
    }
}
