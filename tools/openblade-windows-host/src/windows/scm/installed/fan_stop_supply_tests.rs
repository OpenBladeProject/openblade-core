//! The read source's supply state alone (`Supply`), on paused time: what a
//! job is asked to send and what is kept and backed off after it. The
//! reader side is `performance::fan_stop_supply_tests`; the composed path
//! is `readiness_tests::fan_stop_guardian`.
use super::*;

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

/// A supply on AC whose Schedule admits every job and pair.
fn supply() -> Supply {
    let supply = Supply::with_power(Arc::new(Ac));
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

/// A query asked for and never sent, because the worker found the pair out
/// of scope or no time for it, changes nothing: no back-off, and the kept
/// class stays.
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
