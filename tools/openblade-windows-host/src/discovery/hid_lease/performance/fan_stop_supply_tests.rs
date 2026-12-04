//! The read job's 07/8C adapter query for the Fan Stop `canStop`
//! (`read_fan_stop_supply`) on the Reader directly, over the in-memory port
//! on paused time: it follows the thermal read on the same read job, only
//! for a pair in scope on Windows AC, sends one getter and nothing else
//! within its own budget, decodes as the entry reading does, and a query
//! that is not read seals the Reader and is not sent again.
use super::super::{EXCHANGE, QUERY_RESERVE, SupplyQuery, SupplyRead, SupplySends, worker::Job};
use super::*;
use openblade_domain::fan_stop::eligibility::power;

const ADMITTED: ReadAdmission = ReadAdmission {
    lifecycle: 1,
    generation: [9; 32],
};
const BUDGET: Duration = Duration::from_secs(2);
const PAIR: [(u8, u8); 2] = [(13, 0x82); 2];
const QUERY: (u8, u8) = (7, 0x8c);
/// A port fault on the first 07/8C read.
type Fault = fn(&mut State);

/// The scope the jobs here are given: the Service's rule is its own
/// (`fan_stop_service::profile_in_scope`).
fn in_scope(performance: ObservedPerformance) -> bool {
    performance == ObservedPerformance::BalancedAutomatic
}

/// A Balanced pair and the adapter at `actual` and `recommended` levels
/// behind a 100 ms port.
fn adapter(actual: u8, recommended: u8) -> Fixture {
    let fixture = Fixture::new();
    {
        let mut s = fixture.state.lock().unwrap();
        s.selectors = [0; 2];
        s.fans = [0; 2];
        s.actual = actual;
        s.recommended = recommended;
        s.latency = Some(Duration::from_millis(100));
    }
    fixture
}

/// The query a read job is given, with Windows power as the fixture
/// reports it at each call.
fn query(fixture: &Fixture, sends: &SupplySends) -> SupplyQuery {
    let fixture = fixture.clone();
    SupplyQuery {
        in_scope,
        windows_on_battery: Arc::new(move || {
            let s = fixture.state.lock().unwrap();
            s.windows_on_battery.unwrap_or(Some(s.actual == 0))
        }),
        sends: sends.clone(),
    }
}

/// What one read job brought back.
#[derive(Debug, PartialEq)]
struct Outcome {
    performance: Option<ObservedPerformance>,
    supply: SupplyRead,
    /// Queries counted as sent (`SupplySends`).
    sends: u64,
}

/// A Balanced read that brought back `supply` after `sends` queries.
fn balanced(supply: SupplyRead, sends: u64) -> Outcome {
    Outcome {
        performance: Some(ObservedPerformance::BalancedAutomatic),
        supply,
        sends,
    }
}

/// One read job as the production worker runs it (`Reader::job`), asking
/// for the query, within `budget`.
async fn job(fixture: &Fixture, budget: Duration) -> Outcome {
    let sends = SupplySends::default();
    let mut job = Job::for_tests(Instant::now() + budget);
    job.queries.fan_stop_supply = Some(query(fixture, &sends));
    let mut reader = Reader::new(fixture.port(), ADMITTED);
    let reading = reader
        .job(&mut || Some(ADMITTED), &job, true)
        .await
        .unwrap();
    Outcome {
        performance: reading.as_ref().map(|reading| reading.performance),
        supply: reading.map_or(SupplyRead::NotRequested, |reading| reading.fan_stop_supply),
        sends: sends.count(),
    }
}

/// On one Reader: the thermal read, then the query within `left` of the
/// time after it, then the query again. What each query read, whether the
/// first sealed the Reader, and the queries counted as sent.
async fn twice(fixture: &Fixture, left: Duration) -> (SupplyRead, bool, SupplyRead, u64) {
    let sends = SupplySends::default();
    let query = query(fixture, &sends);
    let cancelled = AtomicBool::new(false);
    let mut reader = Reader::new(fixture.port(), ADMITTED);
    let thermal = Limit {
        deadline: Instant::now() + BUDGET,
        cancelled: &cancelled,
    };
    let performance = reader
        .observe(&mut || Some(ADMITTED), thermal)
        .await
        .expect("a thermal read");
    let limit = Limit {
        deadline: Instant::now() + left,
        cancelled: &cancelled,
    };
    let first = reader
        .read_fan_stop_supply(&mut || Some(ADMITTED), limit, performance, &query)
        .await;
    let sealed = reader.poisoned;
    let second = reader
        .read_fan_stop_supply(&mut || Some(ADMITTED), limit, performance, &query)
        .await;
    reader.retire(None).await.unwrap();
    (first, sealed, second, sends.count())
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

/// The pair and then one 07/8C query.
fn pair_and_query() -> Vec<(u8, u8)> {
    [PAIR.as_slice(), &[QUERY]].concat()
}

/// The query rides the read job after its thermal read: one 07/8C getter
/// on the same Reader, counted as sent, decoded as the entry reading
/// classifies it (`fan_stop_entry::classify`).
#[tokio::test(start_paused = true)]
async fn one_query_follows_the_thermal_read_on_the_read_job() {
    let cases = [
        // A limited adapter is managed's UsbC.
        ((10, 15), power::USB_C),
        // A full or sufficient one is PluggedIn.
        ((15, 15), power::PLUGGED_IN),
        // A reading with no recommended level classifies nothing.
        ((15, 0), power::EXTERNAL_UNKNOWN),
    ];
    for ((actual, recommended), class) in cases {
        let fixture = adapter(actual, recommended);
        assert_eq!(
            job(&fixture, BUDGET).await,
            balanced(SupplyRead::Classified(class), 1),
            "{actual} {recommended}"
        );
        assert_eq!(sent(&fixture), pair_and_query());
    }
    // A battery reading while Windows reports AC is not battery power, and
    // neither is a correlated rejection.
    let fixture = adapter(0, 15);
    fixture.state.lock().unwrap().windows_on_battery = Some(Some(false));
    assert_eq!(
        job(&fixture, BUDGET).await,
        balanced(SupplyRead::Classified(power::EXTERNAL_UNKNOWN), 1)
    );
    for status in [3, 5] {
        let fixture = adapter(10, 15);
        fixture.state.lock().unwrap().power_status = status;
        assert_eq!(
            job(&fixture, BUDGET).await,
            balanced(SupplyRead::Classified(power::EXTERNAL_UNKNOWN), 1),
            "{status}"
        );
        assert_eq!(sent(&fixture), pair_and_query());
    }
}

/// The query is sent only for a pair in the Stop's scope, after a thermal
/// read that completed, and only on Windows AC. A pair out of scope sends
/// nothing, whatever Windows reports; the Service drops the class it kept
/// from the pair itself.
#[tokio::test(start_paused = true)]
async fn only_a_pair_in_scope_on_windows_ac_is_queried() {
    for windows in [Some(false), Some(true)] {
        for (selectors, fans, performance) in [
            ([2, 2], [0, 0], ObservedPerformance::PerformanceAutomatic),
            // Balanced with manual fans reports no preset.
            ([0, 0], [1, 1], ObservedPerformance::FixedMaximum),
        ] {
            let fixture = adapter(10, 15);
            {
                let mut s = fixture.state.lock().unwrap();
                s.selectors = selectors;
                s.fans = fans;
                s.windows_on_battery = Some(windows);
            }
            assert_eq!(
                job(&fixture, BUDGET).await,
                Outcome {
                    performance: Some(performance),
                    supply: SupplyRead::NotRequested,
                    sends: 0
                },
                "{windows:?}"
            );
            assert_eq!(sent(&fixture), PAIR, "{windows:?}");
        }
    }
    // A pair whose two channels disagree is not a reading.
    let fixture = adapter(10, 15);
    fixture.state.lock().unwrap().selectors = [0, 2];
    assert_eq!(
        job(&fixture, BUDGET).await,
        Outcome {
            performance: None,
            supply: SupplyRead::NotRequested,
            sends: 0
        }
    );
    assert_eq!(sent(&fixture), PAIR);
    // Windows battery or an unknown kind sends nothing.
    for windows in [Some(true), None] {
        let fixture = adapter(10, 15);
        fixture.state.lock().unwrap().windows_on_battery = Some(windows);
        assert_eq!(
            job(&fixture, BUDGET).await,
            balanced(SupplyRead::NotRequested, 0),
            "{windows:?}"
        );
        assert_eq!(sent(&fixture), PAIR, "{windows:?}");
    }
}

/// A Windows change while the query is in flight leaves no class, as the
/// entry reading keeps none. The reply was read, so nothing is sealed.
#[tokio::test(start_paused = true)]
async fn a_windows_change_by_the_reply_leaves_no_class() {
    for windows in [Some(true), None] {
        let fixture = adapter(10, 15);
        {
            let mut s = fixture.state.lock().unwrap();
            s.windows_on_battery = Some(Some(false));
            s.change_windows = Some((1, windows));
        }
        let (first, sealed, _, _) = twice(&fixture, BUDGET).await;
        assert_eq!(first, SupplyRead::WindowsChanged, "{windows:?}");
        assert!(!sealed, "{windows:?}");
        assert_eq!(sent(&fixture), pair_and_query(), "{windows:?}");
    }
}

/// A reply that is not read within the query's own budget leaves no class,
/// seals the Reader like any incomplete exchange, and is not sent again: a
/// timeout, a malformed reply, and one later than the budget. The thermal
/// reading before it is kept.
#[tokio::test(start_paused = true)]
async fn a_query_that_is_not_read_seals_the_reader_and_is_not_retried() {
    let faults: [(&str, Fault); 3] = [
        ("timeout", |s| s.power_timeout = Some(1)),
        ("malformed", |s| {
            s.power_edit = Some(Arc::new(|frame: &mut [u8; FRAME_LENGTH]| {
                // The checksum (report byte 88).
                frame[89] ^= 0xff
            }))
        }),
        // Past the query's 1 s budget, inside the job's deadline.
        ("late", |s| {
            s.power_stall = Some((1, Duration::from_millis(1500)))
        }),
    ];
    for (name, fault) in faults {
        let fixture = adapter(10, 15);
        fault(&mut fixture.state.lock().unwrap());
        assert_eq!(
            twice(&fixture, BUDGET).await,
            (SupplyRead::Unconfirmed, true, SupplyRead::NotRequested, 1),
            "{name}"
        );
        assert_eq!(sent(&fixture), pair_and_query(), "{name}");

        let fixture = adapter(10, 15);
        fault(&mut fixture.state.lock().unwrap());
        assert_eq!(
            job(&fixture, BUDGET).await,
            balanced(SupplyRead::Unconfirmed, 1),
            "{name}"
        );
        assert_eq!(sent(&fixture), pair_and_query(), "{name}");
    }
    // A stall inside the budget is read.
    let fixture = adapter(10, 15);
    fixture.state.lock().unwrap().power_stall = Some((1, Duration::from_millis(500)));
    assert_eq!(
        job(&fixture, BUDGET).await,
        balanced(SupplyRead::Classified(power::USB_C), 1)
    );
}

/// The query ends `QUERY_RESERVE` before the job deadline, and is not sent
/// when what is left cannot cover its exchange: it then stays unsent and
/// uncounted.
#[tokio::test(start_paused = true)]
async fn the_query_is_not_sent_without_time_for_its_exchange() {
    let fixture = adapter(10, 15);
    let short = QUERY_RESERVE + EXCHANGE - Duration::from_millis(1);
    assert_eq!(
        twice(&fixture, short).await,
        (SupplyRead::NotRequested, false, SupplyRead::NotRequested, 0)
    );
    assert_eq!(sent(&fixture), PAIR);
}

/// On one Reader, after its thermal read: the query alone within `left`,
/// under `authorize`. What it read, the queries counted as sent, whether its
/// SET reached the port and whether it sealed the Reader.
async fn query_under(
    fixture: &Fixture,
    left: Duration,
    authorize: Authorize<'_, ReadAdmission>,
) -> (SupplyRead, u64, bool, bool) {
    let sends = SupplySends::default();
    let query = query(fixture, &sends);
    let cancelled = AtomicBool::new(false);
    let mut reader = Reader::new(fixture.port(), ADMITTED);
    let thermal = Limit {
        deadline: Instant::now() + BUDGET,
        cancelled: &cancelled,
    };
    let performance = reader
        .observe(&mut || Some(ADMITTED), thermal)
        .await
        .expect("a thermal read");
    let limit = Limit {
        deadline: Instant::now() + left,
        cancelled: &cancelled,
    };
    let read = reader
        .read_fan_stop_supply(authorize, limit, performance, &query)
        .await;
    let sealed = reader.poisoned;
    reader.retire(None).await.unwrap();
    let set = sent(fixture).contains(&QUERY);
    (read, sends.count(), set, sealed)
}

/// An admission lost at each of the query's authorizations: the entry
/// checkpoint's sends and counts nothing, the reply checkpoint's leaves a
/// sent query unread, and past those it reads. A query counts exactly when
/// its SET went out, since nothing checks the admission between the count
/// and the SET; every query that does not read seals the Reader.
#[tokio::test(start_paused = true)]
async fn an_admission_lost_at_each_authorization_counts_only_a_sent_query() {
    let unread = |sent| (SupplyRead::Unconfirmed, u64::from(sent), sent, true);
    // Each checkpoint authorizes twice: the entry, then the reply.
    for (lost_at, expected) in [
        (1, unread(false)),
        (2, unread(false)),
        (3, unread(true)),
        (4, unread(true)),
        (5, (SupplyRead::Classified(power::USB_C), 1, true, false)),
    ] {
        let fixture = adapter(10, 15);
        let mut calls = 0;
        let mut authorize = || {
            calls += 1;
            (calls < lost_at).then_some(ADMITTED)
        };
        assert_eq!(
            query_under(&fixture, BUDGET, &mut authorize).await,
            expected,
            "{lost_at}"
        );
    }
}

/// The budget is checked again after the entry checkpoint: a checkpoint
/// slow enough to leave less than one exchange sends and counts nothing, so
/// its ID stays free instead of being quarantined by a timeout. This runs
/// on the wall clock, since the slow checkpoint blocks the thread.
#[tokio::test]
async fn a_slow_entry_checkpoint_that_spends_the_exchange_sends_nothing() {
    // The query's own deadline leaves 100 ms beyond one exchange.
    let left = QUERY_RESERVE + EXCHANGE + Duration::from_millis(100);
    let slow = |at: usize| {
        let fixture = adapter(10, 15);
        fixture.state.lock().unwrap().latency = Some(Duration::from_millis(20));
        (fixture, at)
    };
    for (fixture, at) in [slow(1), slow(2)] {
        let mut calls = 0;
        let mut authorize = || {
            calls += 1;
            if calls == at {
                std::thread::sleep(Duration::from_millis(150));
            }
            Some(ADMITTED)
        };
        assert_eq!(
            query_under(&fixture, left, &mut authorize).await,
            (SupplyRead::Unconfirmed, 0, false, true),
            "{at}"
        );
    }
    // Without the slow checkpoint the same budget reads the adapter.
    let (fixture, _) = slow(0);
    assert_eq!(
        query_under(&fixture, left, &mut || Some(ADMITTED)).await,
        (SupplyRead::Classified(power::USB_C), 1, true, false)
    );
}
