//! The adapter class the published Fan Stop `canStop` projects
//! (`fan_stop_service::fan_stop_can_stop`), read by the installed read
//! source's own observation job (`SupplyQuery`). Managed's maintenance reads
//! the supply afresh for `CanStop` every second
//! (`ServiceControlRuntime.FanStop.cs` 258-310, `FanStopController.RefreshAsync`
//! 104-118); natively the query rides the observation job, the read lane, so
//! the reader keeps observing and no mutation-lane job is added.
//!
//! This is the one owner of that class, and the `canStop` projection is its
//! only reader; each class it keeps is also reported, once, to the
//! controller's automatic Stop power boundary (`Schedule::observe`). A
//! write step's own 07/8C reading (`Storage::observe_power`) keeps serving
//! its step and the profile convergence; the Stop request
//! reads afresh through the entry job, which records nothing here; the
//! guardian owner classifies its own supply.
//!
//! # When the query is sent
//!
//! Only on an observation that serves an ObserveState
//! (`StatusRequest::scope_observe_state`), the read whose status carries the
//! projection: the convergence loop's own read carries none. Then only where
//! `canStop` can be true: the guardian controller could run a Stop
//! (`Schedule::admits`: Fan Stop evidence, an available backend, nothing
//! owned or blocking), the reader is neither delegated nor fenced
//! (`observe_at` reads nothing then), Windows reports AC, and the job's own
//! pair is in the Stop's scope (Balanced, checked on the worker). It is sent
//! at most once per [`INTERVAL`], measured from when the previous sent
//! query settled, so at most 12 a minute, and not while a failure's back-off
//! lasts. The job brackets the query with Windows AC as the entry reading
//! does, and this source keeps its class only when the Windows power
//! generation is the one sampled before the job.
//!
//! # Failure
//!
//! As the other observation queries: a query whose SET went out, or may
//! have, and whose reply was not read seals its Reader, is not retried, and
//! pauses the next one for the shared back-off (`query_backoff`), since its
//! transaction ID is quarantined. That covers a timeout, a malformed or late
//! reply, an admission lost after the SET, a job that brought back no
//! reading after it, and an observation dropped after it, which is
//! accounted when the next query is asked for. Each also clears the kept
//! class, so one failed reading makes `canStop` false. A reply that was read
//! never backs off: a correlated rejection classifies as unknown external
//! power, and a Windows change by the reply keeps no class. A query that was
//! never sent changes nothing.
//!
//! # Age
//!
//! A class older than [`MAXIMUM_AGE`], or read at another Windows power
//! generation, projects no Stop.
use super::query_backoff::Backoff;
use crate::discovery::performance::{ObservedPerformance, SupplyQuery, SupplyRead, SupplySends};
use std::{
    cell::{Cell, OnceCell},
    sync::Arc,
    time::Duration,
};
use tokio::time::Instant;

/// The shortest time between two sent queries: the thermal read's own
/// retention (`RETENTION_WINDOW`). At the tray's default 2 s observation
/// cadence it is sent every third job.
pub(in super::super) const INTERVAL: Duration = super::RETENTION_WINDOW;
/// The tray's slowest periodic observation cadence, its 10 s live-readings
/// refresh (`MainViewModel.LiveReadingsObservationInterval`); with refresh
/// Off it observes only on demand.
const SLOWEST_TRAY_CADENCE: Duration = Duration::from_secs(10);
/// The oldest class `canStop` projects: the interval plus the slowest tray
/// cadence, so a class is replaced before it ages out while the tray
/// observes, and none outlives three missed intervals.
pub(in super::super) const MAXIMUM_AGE: Duration = INTERVAL.saturating_add(SLOWEST_TRAY_CADENCE);

/// Windows power as a request capture reads it (`Fresh::on_battery`,
/// `Fresh::power_generation`). `on_battery` is also read on the worker
/// thread, around the query.
pub(in super::super) trait Power: Send + Sync {
    /// `Some(false)` AC, `Some(true)` battery, `None` unknown.
    fn on_battery(&self) -> Option<bool>;
    /// The Windows power generation after a fresh sample of the kind.
    fn generation(&self) -> Option<u64>;
}

/// What the guardian controller decides for the query: whether a Stop could
/// be admitted now, and the Stop's profile scope for the job's pair.
pub(in super::super) struct Schedule {
    pub(in super::super) admits: Box<dyn Fn() -> bool>,
    pub(in super::super) in_scope: fn(ObservedPerformance) -> bool,
    /// Takes each class this source keeps, as it keeps it: the controller's
    /// automatic Stop power boundary.
    pub(in super::super) observe: Box<dyn Fn(i32)>,
}

/// One kept class and where it was read.
#[derive(Clone, Copy)]
struct Reading {
    class: i32,
    generation: u64,
    at: Instant,
}

/// A query given to one job, and the Windows power generation before it.
pub(super) struct Asked {
    query: SupplyQuery,
    generation: u64,
}

impl Asked {
    pub(super) fn query(&self) -> SupplyQuery {
        self.query.clone()
    }
}

/// The read source's Fan Stop supply state.
#[derive(Default)]
pub(in super::super) struct Supply {
    /// Unset reads unknown: no query is sent.
    power: OnceCell<Arc<dyn Power>>,
    /// Unset while no guardian controller is composed: no query is sent.
    schedule: OnceCell<Schedule>,
    sends: SupplySends,
    backoff: Cell<Backoff>,
    /// When the last query was accounted as sent.
    sent: Cell<Option<Instant>>,
    reading: Cell<Option<Reading>>,
}

impl Supply {
    /// A supply whose queries sample Windows power from `power`: the
    /// acquired read source's (`NativePower`). Without one nothing is sent.
    pub(super) fn with_power(power: Arc<dyn Power>) -> Self {
        Self {
            power: OnceCell::from(power),
            ..Self::default()
        }
    }

    /// Gives a composed test source its Windows power; false when it has one.
    #[cfg(test)]
    pub(in super::super) fn power_for_tests(&self, power: Arc<dyn Power>) -> bool {
        self.power.set(power).is_ok()
    }

    /// Whether a guardian controller has scheduled the query.
    pub(in super::super) fn scheduled(&self) -> bool {
        self.schedule.get().is_some()
    }

    /// Schedules the query for one guardian controller; false, changing
    /// nothing, when another has.
    pub(in super::super) fn schedule(&self, schedule: Schedule) -> bool {
        self.schedule.set(schedule).is_ok()
    }

    /// The query a job starting at `now` carries, or `None`. A query an
    /// earlier, dropped observation sent is accounted for first, as failed.
    pub(super) fn query(&self, now: Instant) -> Option<Asked> {
        self.account(false, now);
        let schedule = self.schedule.get()?;
        let power = self.power.get()?;
        if !self.backoff.get().due(now)
            || self.sent.get().is_some_and(|sent| now < sent + INTERVAL)
            || !(schedule.admits)()
            || power.on_battery() != Some(false)
        {
            return None;
        }
        let generation = power.generation()?;
        let probe = power.clone();
        Some(Asked {
            query: SupplyQuery {
                in_scope: schedule.in_scope,
                windows_on_battery: Arc::new(move || probe.on_battery()),
                sends: self.sends.clone(),
            },
            generation,
        })
    }

    /// Records what the job `asked` brought back at `now`: `NotRequested`
    /// when it brought back no reading. A class is kept only while Windows
    /// still reports AC at the generation sampled before the job.
    pub(super) fn settle(&self, asked: Asked, read: SupplyRead, now: Instant) {
        let answered = matches!(read, SupplyRead::Classified(_) | SupplyRead::WindowsChanged);
        let sent = self.account(answered, now);
        let unchanged = || {
            self.power.get().is_some_and(|power| {
                power.on_battery() == Some(false) && power.generation() == Some(asked.generation)
            })
        };
        match read {
            SupplyRead::Classified(class) if unchanged() => {
                self.reading.set(Some(Reading {
                    class,
                    generation: asked.generation,
                    at: now,
                }));
                if let Some(schedule) = self.schedule.get() {
                    (schedule.observe)(class);
                }
            }
            _ if sent => self.reading.set(None),
            _ => {}
        }
    }

    /// Windows power's kind as the query samples it: `Some(true)` on
    /// battery, `None` unknown or without Windows power.
    pub(in super::super) fn on_battery(&self) -> Option<bool> {
        self.power.get()?.on_battery()
    }

    /// The class read at Windows power `generation` no longer ago than
    /// `MAXIMUM_AGE` at `now`.
    pub(in super::super) fn class(&self, generation: u64, now: Instant) -> Option<i32> {
        self.reading
            .get()
            .filter(|reading| {
                reading.generation == generation
                    && now.saturating_duration_since(reading.at) < MAXIMUM_AGE
            })
            .map(|reading| reading.class)
    }

    /// Accounts the queries the worker sent since the last account: true
    /// when one was. One that was not `answered` extends the back-off and
    /// drops the kept class.
    fn account(&self, answered: bool, now: Instant) -> bool {
        let backoff = self.backoff.get();
        let count = self.sends.count();
        let sent = backoff.unaccounted(count);
        self.backoff.set(backoff.account(count, answered, now));
        if sent {
            self.sent.set(Some(now));
            if !answered {
                self.reading.set(None);
            }
        }
        sent
    }

    /// The queries this source has sent.
    #[cfg(test)]
    pub(in super::super) fn sends_for_tests(&self) -> u64 {
        self.sends.count()
    }

    /// Moves the kept class and the last send `by` into the past. A
    /// failure's back-off is left as it is.
    #[cfg(test)]
    pub(in super::super) fn age_for_tests(&self, by: Duration) {
        if let Some(reading) = self.reading.get() {
            self.reading.set(Some(Reading {
                at: reading.at - by,
                ..reading
            }));
        }
        if let Some(sent) = self.sent.get() {
            self.sent.set(Some(sent - by));
        }
    }

    /// Ends a failure's back-off, keeping its failure count.
    #[cfg(test)]
    pub(in super::super) fn end_backoff_for_tests(&self) {
        self.backoff.set(self.backoff.get().ended());
    }
}

/// Windows power as `WindowsGuard` reads it: the ACLineStatus kind, and the
/// loaded origin's power generation after sampling it.
#[cfg_attr(test, allow(dead_code))] // Only the acquired source reads Windows.
pub(super) struct NativePower(pub(super) Arc<crate::loaded_origin::Origin>);

impl Power for NativePower {
    fn on_battery(&self) -> Option<bool> {
        super::super::thermal_native::windows_on_battery()
    }
    fn generation(&self) -> Option<u64> {
        self.0
            .lifecycle
            .observe_power_kind(crate::origin_lifetime::sample_power_kind())
    }
}

#[cfg(test)]
#[path = "fan_stop_supply_tests.rs"]
mod tests;
