//! What a Fan Stop entry admission reads under the operation gate: managed
//! `ReadFanStopServiceAdmissionAsync` before delegation reads the thermal
//! state (`ReadPerformanceFanStateAsync`, `ServiceControlRuntime.FanStop.cs`
//! 182-186) and classifies the supply (`ResolveCurrentPowerSourceAsync`,
//! 188-189; `ServiceControlRuntime.cs` 17701-17868) on every Stop request,
//! with no cached class. The shared HID worker reads both in one job
//! (`FanStopEntryJob`), under the reader's serialization and the request
//! capture's fresh exact-device admission before each exchange. The request
//! runs it only on Windows AC (`Request::admission`); Windows battery by the
//! end of the job makes the supply battery.
//!
//! Deviation: managed takes up to five adapter samples and needs two
//! agreeing known ones. Native reads once, as every native class decision
//! does: a failed query refuses the entry where managed may sample again,
//! and one reading admits it where managed needs two. The owner classifies
//! the adapter itself before it acquires anything.
use super::super::{Fresh, Runtime, is_fatal_admission, remember_failure, verify_retained_failure};
use crate::discovery::performance::{
    FanStopEntryJob, ObservedPerformance, ReadAdmission,
    mutation::{Permit, Settlement},
};
use crate::installed::readiness::mailbox_read::ReadSource;
use openblade_domain::{
    fan_stop::eligibility::power,
    thermal_mutation::{Destination, Progress},
};
use std::{
    io,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};
use tokio::time::Instant;

/// What the request's deadline keeps after the job for the reader to retire
/// it (`ReadSource::drain_mutation`), so the bound on the lane wait does
/// not cut the drain.
const RETIRE_SLACK: Duration = Duration::from_millis(100);

/// The error of an entry job that brought back no pair.
const NO_PAIR: &str = "The Fan Stop entry reading returned no thermal pair.";

/// What one Stop entry read of the exact device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super::super) struct EntryReading {
    /// The thermal pair, read under the gate.
    pub(in super::super::super) performance: ObservedPerformance,
    /// Managed's `PowerSource` wire value: battery when Windows says so,
    /// otherwise the 07/8C class, `None` when no reply classified it.
    pub(in super::super::super) supply: Option<i32>,
}

/// The job's permit: the request capture's fresh admission before every
/// exchange. It keeps no journal row and records nothing.
struct EntryPermit {
    fresh: Arc<dyn Fresh>,
    job: FanStopEntryJob,
    fatal: Arc<Mutex<Option<&'static str>>>,
}

impl Permit for EntryPermit {
    fn fan_stop_entry(&self) -> Option<&FanStopEntryJob> {
        Some(&self.job)
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        self.fresh.authorize()
    }
    fn windows_on_battery(&self) -> Option<bool> {
        self.fresh.on_battery()
    }
    fn resolve(
        &self,
        _: i32,
        _: ObservedPerformance,
        _: &AtomicBool,
    ) -> io::Result<Option<Destination>> {
        Ok(None)
    }
    fn failed(&self, error: &io::Error) {
        remember_failure(&self.fatal, error)
    }
    fn retired(&self) -> io::Result<Settlement> {
        verify_retained_failure(&self.fatal)?;
        self.fresh.verify_health()?;
        Ok(Settlement::Complete)
    }
    fn record(&self, _: Progress) -> io::Result<()> {
        Err(io::Error::other(
            "The Fan Stop entry reading keeps no thermal journal row.",
        ))
    }
}

impl Runtime {
    /// The Stop entry reading under the capture `fresh`, by `deadline`, with
    /// the adapter queried only for a pair in the Stop's profile scope
    /// (`service::profile_in_scope`). `None`, with nothing sent, while the
    /// hardware is fenced or delegated: managed reads nothing then either.
    /// A job that brings back no pair (it failed, did not retire in time or
    /// had its result discarded) is an error, as managed's failed read
    /// throws, so the controller refuses the Stop as unobserved
    /// (`FanStopController.cs` 535-537). Nothing a job that did not complete
    /// read counts, and nothing is retried. Fatal admission evidence is
    /// latched and ends the request.
    pub(in super::super::super) async fn fan_stop_entry(
        &self,
        reader: &ReadSource,
        fresh: Arc<dyn Fresh>,
        deadline: Instant,
    ) -> io::Result<Option<EntryReading>> {
        // Managed's `!delegated && !RequiresRecovery` before its read
        // (`ServiceControlRuntime.FanStop.cs` 182).
        if reader.fan_stop_blocks() {
            return Ok(None);
        }
        let permit = Arc::new(EntryPermit {
            fresh: fresh.clone(),
            job: FanStopEntryJob::new(super::service::profile_in_scope),
            fatal: self.fatal.clone(),
        });
        let job_deadline = deadline.checked_sub(RETIRE_SLACK).unwrap_or(deadline);
        // The deadline also bounds the wait for the reader's serialization.
        let result = tokio::time::timeout_at(deadline, reader.mutate(permit.clone(), job_deadline))
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
        if let Err(error) = &result
            && is_fatal_admission(error)
        {
            remember_failure(&self.fatal, error);
        }
        verify_retained_failure(&self.fatal)?;
        let performance = result?.ok_or_else(|| io::Error::other(NO_PAIR))?;
        let supply = match fresh.on_battery() {
            Some(true) => Some(power::BATTERY),
            Some(false) => permit.job.supply(),
            None => None,
        };
        Ok(Some(EntryReading {
            performance,
            supply,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Unadmitted;

    impl Fresh for Unadmitted {
        fn authorize(&self) -> Option<ReadAdmission> {
            None
        }
    }

    /// The entry reading writes no journal row: its permit refuses every
    /// record a recipe would make.
    #[test]
    fn the_entry_permit_records_nothing() {
        let permit = EntryPermit {
            fresh: Arc::new(Unadmitted),
            job: FanStopEntryJob::new(|_| false),
            fatal: Arc::default(),
        };
        for progress in [
            Progress::Prepared,
            Progress::FirstIntent,
            Progress::Confirmed,
        ] {
            assert!(permit.record(progress).is_err(), "{progress:?}");
        }
    }
}
