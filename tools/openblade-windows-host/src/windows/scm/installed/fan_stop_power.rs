//! The supply a Fan Stop entry admission reads: managed
//! `ReadFanStopServiceAdmissionAsync` before delegation calls
//! `ResolveCurrentPowerSourceAsync` on every Stop request
//! (`ServiceControlRuntime.FanStop.cs` 187-188), with no cached class
//! (`ServiceControlRuntime.cs` 17701-17868). Windows battery is answered
//! without a query; on Windows AC the shared HID worker reads the adapter
//! once (`AdapterPowerJob`), under the reader's serialization and the
//! request capture's fresh exact-device admission before each exchange.
//!
//! Deviation: managed takes up to five samples and needs two agreeing known
//! ones. Native reads once, as every native class decision does: a failed
//! read refuses the entry where managed may sample again, and one reading
//! admits it where managed needs two. The owner classifies the adapter
//! itself before it acquires anything.
use super::super::{Fresh, Runtime, is_fatal_admission, remember_failure, verify_retained_failure};
use crate::discovery::performance::{
    AdapterPowerJob, ObservedPerformance, ReadAdmission,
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

/// The query's permit: the request capture's fresh admission before every
/// exchange. It keeps no journal row and records no class.
struct EntryPowerPermit {
    fresh: Arc<dyn Fresh>,
    job: AdapterPowerJob,
    fatal: Arc<Mutex<Option<&'static str>>>,
}

impl Permit for EntryPowerPermit {
    fn adapter_power(&self) -> Option<&AdapterPowerJob> {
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
            "The Fan Stop entry's adapter query keeps no thermal journal row.",
        ))
    }
}

impl Runtime {
    /// Managed's `PowerSource` for a Stop entry under the capture `fresh`,
    /// by `deadline`: `None` when Windows power is unknown, the hardware is
    /// fenced or delegated, or no reply was read. Only fatal admission
    /// evidence is an error.
    pub(in super::super::super) async fn fan_stop_entry_power(
        &self,
        reader: &ReadSource,
        fresh: Arc<dyn Fresh>,
        deadline: Instant,
    ) -> io::Result<Option<i32>> {
        match fresh.on_battery() {
            Some(true) => return Ok(Some(power::BATTERY)),
            None => return Ok(None),
            Some(false) => {}
        }
        // Recovery holds every exchange; `mutate` itself refuses a
        // delegated reader.
        if reader.fan_stop_fenced() {
            return Ok(None);
        }
        let permit = Arc::new(EntryPowerPermit {
            fresh,
            job: AdapterPowerJob::new(),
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
        Ok(permit.job.source())
    }
}
