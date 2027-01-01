//! The Fan Stop entry reading on the Reader directly, over the in-memory
//! port on paused time: the 0D/82 pair, then for a pair in the given scope
//! on Windows AC one 07/8C getter and nothing else, decoded to managed's
//! `PowerSource`, and no class from a reply that is not read.
use super::super::mutation::Permit;
use super::*;
use openblade_domain::{
    fan_stop::eligibility::power,
    thermal_mutation::{Destination, Progress},
};

const ADMITTED: ReadAdmission = ReadAdmission {
    lifecycle: 1,
    generation: [9; 32],
};
const BUDGET: Duration = Duration::from_secs(2);
const PAIR: [(u8, u8); 2] = [(13, 0x82); 2];
const QUERY: (u8, u8) = (7, 0x8c);
/// A port fault on the next 07/8C read.
type Fault = fn(&mut State);

/// The scope the jobs here are given: the Service's rule is its own
/// (`fan_stop_service::profile_in_scope`).
fn in_scope(performance: ObservedPerformance) -> bool {
    performance == ObservedPerformance::BalancedAutomatic
}

/// The job's permit, with Windows power as the fixture reports it.
struct Entry {
    fixture: Fixture,
    job: FanStopEntryJob,
}

impl Permit for Entry {
    fn fan_stop_entry(&self) -> Option<&FanStopEntryJob> {
        Some(&self.job)
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        Some(ADMITTED)
    }
    fn windows_on_battery(&self) -> Option<bool> {
        let s = self.fixture.state.lock().unwrap();
        s.windows_on_battery.unwrap_or(Some(s.actual == 0))
    }
    fn resolve(
        &self,
        _: i32,
        _: ObservedPerformance,
        _: &AtomicBool,
    ) -> io::Result<Option<Destination>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn record(&self, _: Progress) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

/// What one job read: the pair, the supply, and whether its Reader was
/// sealed by an incomplete exchange.
#[derive(Debug, PartialEq)]
struct Read {
    performance: Option<ObservedPerformance>,
    supply: Option<i32>,
    sealed: bool,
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

/// A read of a Balanced pair with this supply, by an unsealed Reader.
fn balanced(supply: Option<i32>) -> Read {
    Read {
        performance: Some(ObservedPerformance::BalancedAutomatic),
        supply,
        sealed: false,
    }
}

/// One job within `budget`.
async fn entry(fixture: &Fixture, budget: Duration) -> Read {
    let permit = Entry {
        fixture: fixture.clone(),
        job: FanStopEntryJob::new(in_scope),
    };
    let cancelled = AtomicBool::new(false);
    let limit = Limit {
        deadline: Instant::now() + budget,
        cancelled: &cancelled,
    };
    let mut reader = Reader::new(fixture.port(), ADMITTED);
    let performance = reader.apply_preset(&permit, limit).await;
    let sealed = reader.poisoned;
    reader.retire(None).await.unwrap();
    Read {
        performance,
        supply: permit.job.supply(),
        sealed,
    }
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

#[tokio::test(start_paused = true)]
async fn one_query_decodes_the_adapter_as_managed_classifies_it() {
    let cases = [
        // A limited adapter is managed's UsbC.
        ((10, 15), power::USB_C),
        // A full or sufficient one is PluggedIn.
        ((15, 15), power::PLUGGED_IN),
        // A reading with no recommended level classifies nothing.
        ((15, 0), power::EXTERNAL_UNKNOWN),
    ];
    for ((actual, recommended), expected) in cases {
        let fixture = adapter(actual, recommended);
        assert_eq!(
            entry(&fixture, BUDGET).await,
            balanced(Some(expected)),
            "{actual} {recommended}"
        );
        assert_eq!(sent(&fixture), pair_and_query());
    }
    // A battery reading while Windows reports AC is not battery power.
    let fixture = adapter(0, 15);
    fixture.state.lock().unwrap().windows_on_battery = Some(Some(false));
    assert_eq!(
        entry(&fixture, BUDGET).await,
        balanced(Some(power::EXTERNAL_UNKNOWN))
    );
    // So is a correlated rejection: the query completed without wattage.
    for status in [3, 5] {
        let fixture = adapter(10, 15);
        fixture.state.lock().unwrap().power_status = status;
        assert_eq!(
            entry(&fixture, BUDGET).await,
            balanced(Some(power::EXTERNAL_UNKNOWN)),
            "{status}"
        );
        assert_eq!(sent(&fixture), pair_and_query());
    }
}

/// A pair out of the job's scope ends it before the 07/8C query, and a pair
/// that is not read ends it with no reading at all. A Custom pair is read
/// without its level getters (0D/87).
#[tokio::test(start_paused = true)]
async fn only_a_pair_in_scope_is_followed_by_the_query() {
    for (selectors, fans, performance) in [
        ([2, 2], [0, 0], ObservedPerformance::PerformanceAutomatic),
        // Balanced with manual fans reports no preset.
        ([0, 0], [1, 1], ObservedPerformance::FixedMaximum),
        (
            [4, 4],
            [0, 0],
            ObservedPerformance::Custom {
                manual: false,
                levels: ReadCustomLevels::Unread,
            },
        ),
    ] {
        let fixture = adapter(10, 15);
        {
            let mut s = fixture.state.lock().unwrap();
            s.selectors = selectors;
            s.fans = fans;
        }
        let read = entry(&fixture, BUDGET).await;
        assert_eq!(
            read,
            Read {
                performance: Some(performance),
                supply: None,
                sealed: false
            }
        );
        assert_eq!(sent(&fixture), PAIR);
    }
    // A pair whose two channels disagree is not a reading.
    let fixture = adapter(10, 15);
    fixture.state.lock().unwrap().selectors = [0, 2];
    assert_eq!(
        entry(&fixture, BUDGET).await,
        Read {
            performance: None,
            supply: None,
            sealed: true
        }
    );
    assert_eq!(sent(&fixture), PAIR);
}

/// A reply that is not read leaves no class, and the query is not sent
/// again: a timeout, a malformed reply, and one that comes after the
/// deadline. The pair read before it is kept.
#[tokio::test(start_paused = true)]
async fn a_query_that_is_not_read_leaves_no_class_and_is_not_retried() {
    let faults: [(&str, Fault); 3] = [
        ("timeout", |s| s.power_timeout = Some(1)),
        ("malformed", |s| {
            s.power_edit = Some(Arc::new(|frame: &mut [u8; FRAME_LENGTH]| {
                // The checksum (report byte 88).
                frame[89] ^= 0xff
            }))
        }),
        ("late", |s| s.power_stall = Some((1, BUDGET))),
    ];
    for (name, fault) in faults {
        let fixture = adapter(10, 15);
        fault(&mut fixture.state.lock().unwrap());
        assert_eq!(
            entry(&fixture, BUDGET).await,
            Read {
                sealed: true,
                ..balanced(None)
            },
            "{name}"
        );
        assert_eq!(sent(&fixture), pair_and_query(), "{name}");
    }
    // The same stall inside the deadline is read.
    let fixture = adapter(10, 15);
    fixture.state.lock().unwrap().power_stall = Some((1, BUDGET / 2));
    assert_eq!(entry(&fixture, BUDGET).await, balanced(Some(power::USB_C)));
}

/// Managed classifies the adapter only on Windows AC, and a Windows change
/// while the query is in flight leaves no class.
#[tokio::test(start_paused = true)]
async fn the_query_is_bracketed_by_windows_ac() {
    for windows in [Some(true), None] {
        let fixture = adapter(10, 15);
        fixture.state.lock().unwrap().windows_on_battery = Some(windows);
        assert_eq!(entry(&fixture, BUDGET).await, balanced(None), "{windows:?}");
        assert_eq!(sent(&fixture), PAIR, "{windows:?}");
    }
    for windows in [Some(true), None] {
        let fixture = adapter(10, 15);
        {
            let mut s = fixture.state.lock().unwrap();
            s.windows_on_battery = Some(Some(false));
            s.change_windows = Some((1, windows));
        }
        assert_eq!(entry(&fixture, BUDGET).await, balanced(None), "{windows:?}");
        assert_eq!(sent(&fixture), pair_and_query(), "{windows:?}");
    }
}
