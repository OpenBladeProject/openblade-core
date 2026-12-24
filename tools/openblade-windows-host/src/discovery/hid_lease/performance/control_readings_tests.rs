//! The read job's battery and laptop-control getters (`read_controls`) on the
//! Reader directly, over the in-memory port on paused time: they follow every
//! other read of the job, in managed's order, send getters alone within their
//! own budget, and a failure costs only what it has to.
use super::super::{
    Control, ControlQueries, ControlRead, ControlReads, ControlValue, EXCHANGE, QUERY_RESERVE,
    worker::Job,
};
use super::*;
use openblade_protocol::laptop_control::{FunctionKeyMode, Setting};

const ADMITTED: ReadAdmission = ReadAdmission {
    lifecycle: 1,
    generation: [9; 32],
};
const BUDGET: Duration = Duration::from_secs(3);
const PAIR: [(u8, u8); 2] = [(13, 0x82); 2];
/// Managed's read order.
const GETTERS: [(u8, u8); 5] = [(7, 0x92), (7, 0x8f), (0x0f, 0x98), (2, 0x86), (0, 0x88)];
const ALL: u8 = 0b1_1111;

/// Protection on at 65 percent with full charge on, the startup animation
/// off, media keys first and gaming mode on, behind a 10 ms port.
fn device() -> Fixture {
    let fixture = Fixture::new();
    {
        let mut s = fixture.state.lock().unwrap();
        s.selectors = [0; 2];
        s.fans = [0; 2];
        s.battery_raw = 0x80 | 65;
        s.temporary_raw = 4;
        s.one_shot = [1, 1, 1, 0];
        s.latency = Some(Duration::from_millis(10));
    }
    fixture
}

fn read(value: ControlValue) -> ControlRead {
    ControlRead::Confirmed(value)
}
fn values() -> [ControlRead; 5] {
    [
        read(ControlValue::BatteryPolicy(0x80 | 65)),
        read(ControlValue::TemporaryFullCharge(true)),
        read(ControlValue::Setting(Setting::StartupAnimation(false))),
        read(ControlValue::Setting(Setting::FunctionKeyPrimary(
            FunctionKeyMode::MultimediaKeys,
        ))),
        read(ControlValue::Setting(Setting::GamingMode(true))),
    ]
}
fn list(reads: &ControlReads) -> [ControlRead; 5] {
    Control::ALL.map(|control| reads.of(control))
}
/// Every request the port received, as (class, command): getters only.
fn sent(fixture: &Fixture) -> Vec<(u8, u8)> {
    let s = fixture.state.lock().unwrap();
    assert_eq!(s.writes, 0, "no setter");
    s.sent
        .iter()
        .map(|(class, command, ..)| (*class, *command))
        .collect()
}
fn after_pair(getters: &[(u8, u8)]) -> Vec<(u8, u8)> {
    [PAIR.as_slice(), getters].concat()
}

/// One read job as the production worker runs it (`Reader::job`).
async fn job(fixture: &Fixture, wanted: u8) -> (Option<[ControlRead; 5]>, ControlQueries) {
    let queries = ControlQueries::new(wanted);
    let mut job = Job::for_tests(Instant::now() + BUDGET);
    job.queries.controls = Some(queries.clone());
    let mut reader = Reader::new(fixture.port(), ADMITTED);
    let reading = reader
        .job(&mut || Some(ADMITTED), &job, true)
        .await
        .unwrap();
    (reading.map(|reading| list(&reading.controls)), queries)
}

/// The getters alone within `left`: what they read, whether the Reader was
/// sealed, and the time they took.
async fn alone(fixture: &Fixture, left: Duration) -> ([ControlRead; 5], bool, Duration) {
    let cancelled = AtomicBool::new(false);
    let mut reader = Reader::new(fixture.port(), ADMITTED);
    let began = Instant::now();
    let limit = Limit {
        deadline: began + left,
        cancelled: &cancelled,
    };
    let queries = ControlQueries::new(ALL);
    let reads = reader
        .read_controls(&mut || Some(ADMITTED), limit, &queries)
        .await;
    let sealed = reader.poisoned;
    reader.retire(None).await.unwrap();
    (list(&reads), sealed, began.elapsed())
}

/// The five getters ride the job after its thermal read, once each and in
/// managed's order, and every ID they used returns to the pool: only the
/// newest reply of each command keeps its own.
#[tokio::test(start_paused = true)]
async fn the_job_reads_the_five_getters_after_the_thermal_read_in_managed_order() {
    let fixture = device();
    let free = fixture.free_transactions();
    let (reads, queries) = job(&fixture, ALL).await;
    assert_eq!(reads, Some(values()));
    assert_eq!(sent(&fixture), after_pair(&GETTERS));
    assert!(Control::ALL.iter().all(|control| queries.sent(*control)));
    let after_first = fixture.free_transactions();
    // One answered ID per command: 0D/82 and the five getters.
    assert_eq!(free - after_first, 6);
    for _ in 0..80 {
        assert_eq!(job(&fixture, ALL).await.0, Some(values()));
    }
    assert_eq!(
        fixture.free_transactions(),
        after_first,
        "nothing is burned"
    );
}

/// A getter that was not asked for is not sent, and a job that asks for none
/// sends none.
#[tokio::test(start_paused = true)]
async fn only_the_asked_getters_are_sent() {
    let fixture = device();
    let wanted = Control::TemporaryFullCharge.bit() | Control::GamingMode.bit();
    let (reads, _) = job(&fixture, wanted).await;
    let all = values();
    let none = ControlRead::NotSent;
    assert_eq!(reads, Some([none, all[1], none, none, all[4]]));
    assert_eq!(sent(&fixture), after_pair(&[GETTERS[1], GETTERS[4]]));

    let fixture = device();
    assert_eq!(job(&fixture, 0).await.0, Some([none; 5]));
    assert_eq!(sent(&fixture), PAIR);
}

/// A reply that ends the exchange without a value, a policy this model does
/// not have or a FAILED status, is that getter's alone: the next ones are
/// still read and its ID is not lost.
#[tokio::test(start_paused = true)]
async fn a_refused_getter_costs_no_other_reading_and_no_id() {
    let fixture = device();
    fixture.state.lock().unwrap().battery_raw = 0x80 | 51;
    let mut expected = values();
    expected[0] = ControlRead::Refused;
    let (reads, _) = job(&fixture, ALL).await;
    assert_eq!(reads, Some(expected));
    let free = fixture.free_transactions();
    for _ in 0..80 {
        assert_eq!(job(&fixture, ALL).await.0, Some(expected));
    }
    assert_eq!(fixture.free_transactions(), free);

    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    for status in [3, 5] {
        let fixture = device();
        fixture.state.lock().unwrap().one_shot_query_status = Some(status);
        let mut expected = [ControlRead::Refused; 5];
        expected[..2].copy_from_slice(&values()[..2]);
        assert_eq!(alone(&fixture, BUDGET).await.0, expected, "{status}");
        assert_eq!(sent(&fixture), GETTERS);
    }
}

/// An exchange that may still be answered seals the Reader: nothing after it
/// is sent, its ID stays quarantined, and the thermal read stands.
#[tokio::test(start_paused = true)]
async fn an_incomplete_getter_seals_the_reader_and_keeps_the_thermal_read() {
    let fixture = device();
    let free = fixture.free_transactions();
    fixture.state.lock().unwrap().temporary_fail_read = true;
    let (reads, queries) = job(&fixture, ALL).await;
    let none = ControlRead::NotSent;
    let expected = [values()[0], ControlRead::Unconfirmed, none, none, none];
    assert_eq!(reads, Some(expected), "a thermal reading with them");
    assert_eq!(sent(&fixture), after_pair(&GETTERS[..2]));
    assert!(queries.sent(Control::TemporaryFullCharge));
    assert!(!queries.sent(Control::StartupAnimation));
    // 0D/82, 07/92 and the unanswered 07/8F; the unsent IDs are free again.
    assert_eq!(free - fixture.free_transactions(), 3);
    assert!(alone(&fixture, BUDGET).await.1, "sealed");

    // A malformed reply is no terminal one either.
    let fixture = device();
    fixture.state.lock().unwrap().temporary_bad_read = true;
    assert_eq!(alone(&fixture, BUDGET).await.0, expected);
}

/// The group ends at its own one-second budget and leaves the job's reserve:
/// a getter whose exchange no longer fits is not sent, and that is no
/// failure and no seal.
#[tokio::test(start_paused = true)]
async fn the_group_keeps_its_budget_and_the_reserve() {
    let none = [ControlRead::NotSent; 5];
    let fixture = device();
    let (reads, sealed, spent) = alone(&fixture, BUDGET).await;
    assert_eq!((reads, sealed), (values(), false));
    assert!(spent < Duration::from_millis(500), "{spent:?}");

    let short = QUERY_RESERVE + EXCHANGE - Duration::from_millis(1);
    for left in [Duration::from_millis(100), QUERY_RESERVE, short] {
        let fixture = device();
        assert_eq!(alone(&fixture, left).await.0, none, "{left:?}");
        assert!(sent(&fixture).is_empty(), "{left:?}");
    }
    let fixture = device();
    let (reads, sealed, _) = alone(&fixture, QUERY_RESERVE + EXCHANGE).await;
    assert_eq!(reads[0], values()[0]);
    assert_eq!((&reads[1..], sealed), (&none[1..], false));

    // Slow replies: 200 ms a transfer spends the second on two exchanges.
    let fixture = device();
    fixture.state.lock().unwrap().latency = Some(Duration::from_millis(200));
    let (reads, sealed, spent) = alone(&fixture, BUDGET).await;
    assert_eq!(reads[..2], values()[..2]);
    assert_eq!((reads[2], reads[3]), (ControlRead::Unconfirmed, none[3]));
    assert!(sealed && spent <= Duration::from_secs(1), "{spent:?}");
}

/// An entry checkpoint that spends the time the budget check found sends
/// nothing, so no ID is left for a reply that may still come. On the real
/// clock, as the checkpoint blocks its thread.
#[tokio::test]
async fn a_slow_entry_checkpoint_leaves_the_getter_unsent() {
    let fixture = device();
    let free = fixture.free_transactions();
    let cancelled = AtomicBool::new(false);
    let mut reader = Reader::new(fixture.port(), ADMITTED);
    let spare = Duration::from_millis(50);
    let limit = Limit {
        deadline: Instant::now() + QUERY_RESERVE + EXCHANGE + spare,
        cancelled: &cancelled,
    };
    let mut slow = Some(spare * 2);
    let mut authorize = || {
        if let Some(slow) = slow.take() {
            std::thread::sleep(slow);
        }
        Some(ADMITTED)
    };
    let queries = ControlQueries::new(ALL);
    let reads = reader.read_controls(&mut authorize, limit, &queries).await;
    assert_eq!(list(&reads), [ControlRead::NotSent; 5]);
    assert!(sent(&fixture).is_empty());
    reader.retire(None).await.unwrap();
    assert_eq!(fixture.free_transactions(), free);
}

/// A lost admission stops the group before its next SET and reads nothing.
#[tokio::test(start_paused = true)]
async fn a_lost_admission_sends_nothing_more() {
    let fixture = device();
    let cancelled = AtomicBool::new(false);
    let mut reader = Reader::new(fixture.port(), ADMITTED);
    let limit = Limit {
        deadline: Instant::now() + BUDGET,
        cancelled: &cancelled,
    };
    let queries = ControlQueries::new(ALL);
    let reads = reader.read_controls(&mut || None, limit, &queries).await;
    assert_eq!(list(&reads), [ControlRead::NotSent; 5]);
    assert!(sent(&fixture).is_empty() && reader.poisoned);
}
