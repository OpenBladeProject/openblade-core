//! The read-only job a mutation Reader runs for the Fan Stop entry
//! admission (`apply_fan_stop_entry`): managed
//! `ReadFanStopServiceAdmissionAsync` before a Stop is delegated, which
//! reads the thermal state under the operation gate
//! (`ReadPerformanceFanStateAsync`, `ServiceControlRuntime.FanStop.cs`
//! 182-186) and then classifies the supply (`ResolveCurrentPowerSourceAsync`,
//! 188-189).
//!
//! The job sends only getters the thermal recipes already send, under the
//! job's checkpoints on the exact device the Reader was admitted for: the
//! paired 0D/82 read without the Custom level getters (0D/87), as the fan
//! recipes read their confirmations, and then, only for a pair the Service's
//! entry scope admits on Windows AC, one 07/8C query (`Attempt::read_power`).
//! It sends no setter. A read that fails, times out or is malformed is not
//! retried; a failed pair read sends no 07/8C. The job reports what it read;
//! the Service judges it.
use super::*;
use openblade_domain::fan_stop::eligibility::power;
use std::sync::OnceLock;

/// One entry reading, carried by its permit
/// (`mutation::Permit::fan_stop_entry`). The pair travels as the job's
/// observation, which the worker discards past its deadline or after its
/// admission was lost; the supply travels here.
pub(crate) struct FanStopEntryJob {
    /// The Service's profile scope: whether a Stop may enter from a pair,
    /// and so whether the adapter is worth querying.
    in_scope: fn(ObservedPerformance) -> bool,
    supply: OnceLock<i32>,
}

impl FanStopEntryJob {
    pub(crate) fn new(in_scope: fn(ObservedPerformance) -> bool) -> Self {
        Self {
            in_scope,
            supply: OnceLock::new(),
        }
    }

    /// Managed's `PowerSource` wire value for the 07/8C reply
    /// (`eligibility::power`). `None` when no query was sent or no reply was
    /// read, or when Windows did not report AC both before the query and
    /// after its reply.
    pub(crate) fn supply(&self) -> Option<i32> {
        self.supply.get().copied()
    }
}

/// Managed's mapping of a completed query on Windows AC
/// (`ResolveCurrentPowerSourceAsync`'s final switch): a full or sufficient
/// adapter is `PluggedIn`, a limited one `UsbC`, and a reply that
/// classifies nothing or reads battery against Windows AC `ExternalUnknown`.
/// The observation job's `canStop` reading classifies with it too
/// (`fan_stop_supply`).
pub(super) fn classify(reading: mutation::Power) -> i32 {
    match reading.source() {
        Some(0) => power::PLUGGED_IN,
        Some(2) => power::USB_C,
        _ => power::EXTERNAL_UNKNOWN,
    }
}

impl<P: Port> Reader<P, ReadAdmission> {
    /// The entry reading (`FanStopEntryJob`): the pair, then the supply.
    /// Returns the pair, `None` when it was not read. Each ID is reserved
    /// before its send, as every recipe's are.
    pub(super) async fn apply_fan_stop_entry(
        &mut self,
        permit: &dyn mutation::Permit,
        job: &FanStopEntryJob,
        limit: Limit<'_>,
    ) -> Option<ObservedPerformance> {
        if self.poisoned {
            return None;
        }
        let mut authorize = || permit.authorize();
        let admission = self.admission;
        let performance = {
            // Bounded as every observation's pair read is (`observe`).
            let pair = Limit {
                deadline: limit.deadline.min(Instant::now() + MAX_OBSERVATION),
                ..limit
            };
            let mut attempt = Attempt {
                reader: self,
                completed: false,
            };
            attempt.checkpoint(&mut authorize, admission, pair).ok()?;
            let ids = attempt.reader.reserve_pair()?;
            // The scope needs only the selectors: a Custom pair reads
            // without its levels, and is out of scope either way.
            let performance = attempt
                .read_reserved_pair(&mut authorize, admission, pair, ids, false)
                .await;
            attempt.completed = performance.is_some();
            performance?
        };
        // A pair the scope refuses classifies nothing, and managed queries
        // the adapter only when Windows reports external power: its caller
        // answers Windows battery itself.
        if !(job.in_scope)(performance) || permit.windows_on_battery() != Some(false) {
            return Some(performance);
        }
        // IDs are reserved in pairs; the second is never sent.
        let Some([id, _]) = self.reserve_pair() else {
            return Some(performance);
        };
        let mut attempt = Attempt {
            reader: self,
            completed: false,
        };
        let Some(reading) = attempt
            .read_power(id, &mut authorize, admission, limit)
            .await
        else {
            return Some(performance);
        };
        attempt.completed = true;
        // A Windows change while the query was in flight leaves no class,
        // as each setter's bracket refuses it (`PowerFence::admits`).
        if permit.windows_on_battery() == Some(false) {
            let _ = job.supply.set(classify(reading));
        }
        Some(performance)
    }
}
