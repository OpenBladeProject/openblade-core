//! The read-only 07/8C adapter-power query the observation job sends for
//! the Fan Stop `canStop` projection: managed's maintenance refreshes
//! `CanStop` from a fresh supply reading (`FanStopController.RefreshAsync`,
//! `ServiceControlRuntime.FanStop.cs` 258-310), and here the installed read
//! source asks for one on the serialized observation job instead of a
//! mutation-lane job, so the reader is never stopped for it.
//!
//! It sends the exchange every write step and the Stop entry already send
//! (`Attempt::exchange_power`, behind `read_power`), after the thermal read
//! on the same Reader, under that Reader's checkpoints and ID reservation,
//! and nothing else: no setter and no raw bytes. As the entry reading does,
//! it sends nothing for a pair outside the Service's scope, which it
//! reports (`SupplyRead::OutOfScope`), or unless Windows reports AC before
//! the query, and a Windows change by the reply leaves no class. Like the other observation queries (`fan_rpm`,
//! `mcu_version`) it runs within its own budget, ending `QUERY_RESERVE`
//! before the job deadline; an incomplete exchange seals the Reader, so it
//! sends nothing more, and nothing is retried. The job reports what it
//! read; the Service keeps it (`mailbox_read::fan_stop_supply`).
use super::fan_stop_entry::classify;
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// The query's own budget: one exchange with its checkpoints and settle. A
/// stalled query ends here rather than at the job deadline.
const QUERY_BUDGET: Duration = Duration::from_secs(1);

/// How many queries this process has started to send: shared by the read
/// source that asks for the query and the worker thread that sends it. A
/// query counts on the worker after its last checkpoint and budget check,
/// immediately before its SET is submitted (`exchange_power`), so a counted
/// query is one whose SET went out or may have; one whose observation was
/// dropped after that SET, and whose result therefore never reaches the read
/// source, still counts.
#[derive(Clone, Debug, Default)]
pub(crate) struct SupplySends(Arc<AtomicU64>);

impl SupplySends {
    pub(crate) fn count(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }

    fn sending(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }

    /// Counts a query as its SET would.
    #[cfg(test)]
    pub(crate) fn sent_for_tests(&self) {
        self.sending();
    }
}

/// What a job asks: the Service's profile scope, the Windows power kind read
/// on the worker thread at each call (`Some(false)` AC, `Some(true)`
/// battery, `None` unknown) and the counter the query is sent under.
#[derive(Clone)]
pub(crate) struct SupplyQuery {
    pub(crate) in_scope: fn(ObservedPerformance) -> bool,
    pub(crate) windows_on_battery: Arc<dyn Fn() -> Option<bool> + Send + Sync>,
    pub(crate) sends: SupplySends,
}

impl std::fmt::Debug for SupplyQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SupplyQuery")
            .field("sends", &self.sends)
            .finish_non_exhaustive()
    }
}

/// What one read job learned about the supply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SupplyRead {
    /// Not queried: not asked, Windows did not report AC, the Reader was
    /// already sealed, or the query's budget could not cover its exchange.
    #[default]
    NotRequested,
    /// Not queried: the job's own pair is outside the Stop's scope, so a
    /// class kept from an earlier pair no longer describes this one.
    OutOfScope,
    /// Queried, but no correlated reply was read within the query's budget
    /// (`SupplySends` tells whether its SET went out). It sealed the Reader.
    Unconfirmed,
    /// The reply was read, but Windows no longer reported AC after it: no
    /// class, as the entry reading keeps none.
    WindowsChanged,
    /// Managed's `PowerSource` wire value for the reply on Windows AC
    /// (`fan_stop_entry::classify`).
    Classified(i32),
}

impl<P: Port, A: ObservationProof> Reader<P, A> {
    /// The adapter query after `performance`, the job's own thermal read,
    /// within its own budget, ending `QUERY_RESERVE` before the job deadline,
    /// and only when that budget covers its exchange. An incomplete query
    /// seals this Reader like any incomplete exchange. `query.sends` counts
    /// it at its SET.
    pub(super) async fn read_fan_stop_supply(
        &mut self,
        authorize: Authorize<'_, A>,
        limit: Limit<'_>,
        performance: ObservedPerformance,
        query: &SupplyQuery,
    ) -> SupplyRead {
        // Managed queries the adapter only on Windows AC, and the entry
        // reading only after a pair in scope (`apply_fan_stop_entry`). The
        // pair was read whatever else holds, so its scope is reported first.
        if !(query.in_scope)(performance) {
            return SupplyRead::OutOfScope;
        }
        if self.poisoned || (query.windows_on_battery)() != Some(false) {
            return SupplyRead::NotRequested;
        }
        let now = Instant::now();
        let Some(deadline) = limit
            .deadline
            .checked_sub(QUERY_RESERVE)
            .map(|deadline| deadline.min(now + QUERY_BUDGET))
            .filter(|deadline| deadline.saturating_duration_since(now) >= EXCHANGE)
        else {
            return SupplyRead::NotRequested;
        };
        let bounded = Limit { deadline, ..limit };
        let admission = self.admission;
        let mut attempt = Attempt {
            reader: self,
            completed: false,
        };
        let Some(reading) = attempt
            .query_supply(authorize, admission, bounded, &query.sends)
            .await
        else {
            return SupplyRead::Unconfirmed;
        };
        attempt.completed = true;
        // A Windows change while the query was in flight leaves no class.
        if (query.windows_on_battery)() == Some(false) {
            SupplyRead::Classified(classify(reading))
        } else {
            SupplyRead::WindowsChanged
        }
    }
}

impl<P: Port, A: ObservationProof> Attempt<'_, P, A> {
    async fn query_supply(
        &mut self,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
        sends: &SupplySends,
    ) -> Option<mutation::Power> {
        self.checkpoint(authorize, admission, limit).ok()?;
        // IDs are reserved in pairs. The query sends the first; the second is
        // never sent, and retirement frees it.
        let [id, _] = self.reader.reserve_pair()?;
        // A slow entry checkpoint can spend the time the budget check found:
        // the SET then stays unsent and its ID free, rather than quarantined
        // by a timeout. As in `mcu_version`, no checkpoint sits between this
        // check, the count and the SET.
        if limit.deadline.saturating_duration_since(Instant::now()) < EXCHANGE {
            return None;
        }
        sends.sending();
        self.exchange_power(id, authorize, admission, limit).await
    }
}
