//! The read source's supply state alone (`Supply`), on paused time: what a
//! job is asked to send and what is kept and backed off after it. The
//! reader side is `performance::fan_stop_supply_tests`; the composed path
//! is `readiness_tests::fan_stop_guardian`.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Windows on AC at one power generation.
struct Ac;

impl Power for Ac {
    fn on_battery(&self) -> Option<bool> {
        Some(false)
    }
    fn generation(&self) -> Option<u64> {
        Some(GENERATION)
    }
}

const GENERATION: u64 = 7;

/// Windows power a test changes: AC at `GENERATION` until it is switched.
struct Switched {
    battery: AtomicBool,
    generation: AtomicU64,
}

impl Switched {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            battery: AtomicBool::new(false),
            generation: AtomicU64::new(GENERATION),
        })
    }
}

impl Power for Switched {
    fn on_battery(&self) -> Option<bool> {
        Some(self.battery.load(Ordering::Acquire))
    }
    fn generation(&self) -> Option<u64> {
        Some(self.generation.load(Ordering::Acquire))
    }
}

/// A supply on AC whose Schedule admits every job and pair.
fn supply() -> Supply {
    supply_on(Arc::new(Ac))
}

/// A supply on `power` whose Schedule admits every job and pair.
fn supply_on(power: Arc<dyn Power>) -> Supply {
    let supply = Supply::with_power(power);
    assert!(supply.schedule(Schedule {
        admits: Box::new(|| true),
        in_scope: |_| true,
        observe: Box::new(|_| {}),
    }));
    supply
}

/// A query a job sent, as its worker counts it, and the job's settle.
fn answered(supply: &Supply, now: Instant, read: SupplyRead) {
    let asked = supply.query(now).expect("a due query");
    asked.query().sends.sent_for_tests();
    supply.settle(asked, read, now);
}

/// A query whose observation was dropped after its SET went out never
/// settles: the next job accounts it as failed, so the kept class is
/// dropped and the query backs off.
#[tokio::test(start_paused = true)]
async fn a_query_sent_by_a_dropped_observation_backs_off_at_the_next_job() {
    let supply = supply();
    let start = Instant::now();
    answered(&supply, start, SupplyRead::Classified(2));
    assert_eq!(supply.class(GENERATION, start), Some(2));

    let dropped = start + INTERVAL;
    let asked = supply.query(dropped).expect("a due query");
    asked.query().sends.sent_for_tests();
    drop(asked);

    let next = dropped + INTERVAL;
    assert!(supply.query(next).is_none(), "backed off");
    assert_eq!(supply.class(GENERATION, next), None);
    // The shared back-off's first pause.
    assert!(supply.query(next + Duration::from_secs(14)).is_none());
    assert!(supply.query(next + Duration::from_secs(15)).is_some());
}

/// A query asked for and never sent, because the worker found no time for
/// it or Windows off AC, changes nothing: no back-off, and the kept class
/// stays.
#[tokio::test(start_paused = true)]
async fn a_query_that_was_never_sent_changes_nothing() {
    let supply = supply();
    let start = Instant::now();
    answered(&supply, start, SupplyRead::Classified(2));
    let later = start + INTERVAL;
    let asked = supply.query(later).expect("a due query");
    supply.settle(asked, SupplyRead::NotRequested, later);
    assert_eq!(supply.class(GENERATION, later), Some(2));
    assert!(supply.query(later).is_some(), "still due");
}

/// A job that read a pair out of the Stop's scope sent nothing, so nothing
/// backs off, but the class kept from an earlier pair no longer describes
/// the device: it is dropped. So is it by a write or a delegation
/// (`clear`).
#[tokio::test(start_paused = true)]
async fn a_pair_out_of_scope_drops_the_kept_class() {
    let supply = supply();
    let start = Instant::now();
    answered(&supply, start, SupplyRead::Classified(2));
    let later = start + INTERVAL;
    let asked = supply.query(later).expect("a due query");
    supply.settle(asked, SupplyRead::OutOfScope, later);
    assert_eq!(supply.class(GENERATION, later), None);
    assert!(supply.query(later).is_some(), "still due: nothing was sent");

    answered(&supply, later, SupplyRead::Classified(2));
    assert_eq!(supply.class(GENERATION, later), Some(2));
    supply.clear();
    assert_eq!(supply.class(GENERATION, later), None);
}

/// A class projects only at the Windows power generation it was read at:
/// a later generation retires it, and a job across a generation change
/// keeps none.
#[tokio::test(start_paused = true)]
async fn a_windows_power_generation_change_retires_the_kept_class() {
    let power = Switched::new();
    let supply = supply_on(power.clone());
    let start = Instant::now();
    answered(&supply, start, SupplyRead::Classified(2));
    assert_eq!(supply.class(GENERATION, start), Some(2));
    power.generation.store(GENERATION + 1, Ordering::Release);
    assert_eq!(supply.class(GENERATION + 1, start), None);

    let later = start + INTERVAL;
    let asked = supply.query(later).expect("a due query");
    asked.query().sends.sent_for_tests();
    power.generation.store(GENERATION + 2, Ordering::Release);
    supply.settle(asked, SupplyRead::Classified(2), later);
    assert_eq!(supply.class(GENERATION + 2, later), None);
    assert_eq!(supply.class(GENERATION + 1, later), None);
}

/// `due` is the source's part of whether a job would send the query: the
/// interval since the last sent query elapsed, no back-off, and Windows
/// AC. It accounts nothing, so asking while a sent query is in flight
/// neither backs it off nor drops the class it then keeps.
#[tokio::test(start_paused = true)]
async fn the_query_is_due_after_its_interval_without_back_off_on_windows_ac() {
    let power = Switched::new();
    let supply = supply_on(power.clone());
    let start = Instant::now();
    assert!(supply.due(start), "nothing sent yet");

    let asked = supply.query(start).expect("a due query");
    asked.query().sends.sent_for_tests();
    assert!(supply.due(start), "an in-flight query is not accounted");
    supply.settle(asked, SupplyRead::Classified(2), start);
    assert_eq!(supply.class(GENERATION, start), Some(2));

    assert!(!supply.due(start + INTERVAL - Duration::from_millis(1)));
    assert!(supply.due(start + INTERVAL));
    power.battery.store(true, Ordering::Release);
    assert!(!supply.due(start + INTERVAL), "Windows battery");
    power.battery.store(false, Ordering::Release);

    // A sent query that was not read backs off.
    let failed = start + INTERVAL;
    let asked = supply.query(failed).expect("a due query");
    asked.query().sends.sent_for_tests();
    supply.settle(asked, SupplyRead::Unconfirmed, failed);
    let next = failed + INTERVAL;
    assert!(!supply.due(next), "backed off");
    supply.end_backoff_for_tests();
    assert!(supply.due(next));
}

/// A second controller cannot schedule the query over the first.
#[test]
fn the_query_is_scheduled_once() {
    let supply = supply();
    assert!(supply.scheduled());
    assert!(!supply.schedule(Schedule {
        admits: Box::new(|| false),
        in_scope: |_| false,
        observe: Box::new(|_| {}),
    }));
    assert!(Supply::default().schedule(Schedule {
        admits: Box::new(|| true),
        in_scope: |_| true,
        observe: Box::new(|_| {}),
    }));
}
