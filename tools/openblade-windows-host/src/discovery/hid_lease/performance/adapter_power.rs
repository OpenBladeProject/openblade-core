//! The read-only adapter-power job a mutation Reader runs for the Fan Stop
//! entry admission (`apply_adapter_power`): managed
//! `ResolveCurrentPowerSourceAsync` on Windows AC, as
//! `ReadFanStopServiceAdmissionAsync` calls it before a Stop is delegated
//! (`ServiceControlRuntime.FanStop.cs` 187-188).
//!
//! The job submits one typed 07/8C query, the shared `Attempt::read_power`
//! every thermal setter reads, under the job's checkpoints on the exact
//! device the Reader was admitted for, and decodes its reply to managed's
//! `PowerSource`. It submits no setter, and the 07/8C getter changes no
//! firmware state. A failed, timed-out or malformed reply leaves no class
//! and is not retried.
use super::*;
use openblade_domain::fan_stop::eligibility::power;
use std::sync::OnceLock;

/// One query, carried by its permit (`mutation::Permit::adapter_power`).
#[derive(Default)]
pub(crate) struct AdapterPowerJob {
    source: OnceLock<i32>,
}

impl AdapterPowerJob {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Managed's `PowerSource` wire value for the reply
    /// (`eligibility::power`). `None` when no reply was read, or when Windows
    /// did not report AC both before the query and after its reply.
    pub(crate) fn source(&self) -> Option<i32> {
        self.source.get().copied()
    }
}

/// Managed's mapping of a completed query on Windows AC
/// (`ResolveCurrentPowerSourceAsync`'s final switch): a full or sufficient
/// adapter is `PluggedIn`, a limited one `UsbC`, and a reply that
/// classifies nothing or reads battery against Windows AC `ExternalUnknown`.
fn source(reading: mutation::Power) -> i32 {
    match reading.source() {
        Some(0) => power::PLUGGED_IN,
        Some(2) => power::USB_C,
        _ => power::EXTERNAL_UNKNOWN,
    }
}

impl<P: Port> Reader<P, ReadAdmission> {
    /// The query (`AdapterPowerJob`). Its ID is reserved before the send, as
    /// every recipe's are.
    pub(super) async fn apply_adapter_power(
        &mut self,
        permit: &dyn mutation::Permit,
        job: &AdapterPowerJob,
        limit: Limit<'_>,
    ) {
        // Managed queries the adapter only when Windows reports external
        // power; its caller answers Windows battery without a job.
        if permit.windows_on_battery() != Some(false) {
            return;
        }
        let mut authorize = || permit.authorize();
        // IDs are reserved in pairs; the second is never sent.
        let Some([id, _]) = self.reserve_pair() else {
            return;
        };
        let admission = self.admission;
        let mut attempt = Attempt {
            reader: self,
            completed: false,
        };
        let Some(reading) = attempt
            .read_power(id, &mut authorize, admission, limit)
            .await
        else {
            return;
        };
        attempt.completed = true;
        // A Windows change while the query was in flight leaves no class,
        // as each setter's bracket refuses it (`PowerFence::admits`).
        if permit.windows_on_battery() == Some(false) {
            let _ = job.source.set(source(reading));
        }
    }
}
