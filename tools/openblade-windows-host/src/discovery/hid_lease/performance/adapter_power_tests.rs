//! The Fan Stop entry's adapter-power job on the Reader directly, over the
//! in-memory port on paused time: one 07/8C getter and nothing else, decoded
//! to managed's `PowerSource`, and no class from a reply that is not read.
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
/// A port fault on the next 07/8C read.
type Fault = fn(&mut State);

/// The job's permit, with Windows power as the fixture reports it.
struct Query {
    fixture: Fixture,
    job: AdapterPowerJob,
}

impl Permit for Query {
    fn adapter_power(&self) -> Option<&AdapterPowerJob> {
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

/// The adapter at `actual` and `recommended` levels behind a 100 ms port.
fn adapter(actual: u8, recommended: u8) -> Fixture {
    let fixture = Fixture::new();
    {
        let mut s = fixture.state.lock().unwrap();
        s.actual = actual;
        s.recommended = recommended;
        s.latency = Some(Duration::from_millis(100));
    }
    fixture
}

/// One job within `budget`: the class it read, and whether its Reader was
/// sealed by an incomplete exchange.
async fn query(fixture: &Fixture, budget: Duration) -> (Option<i32>, bool) {
    let permit = Query {
        fixture: fixture.clone(),
        job: AdapterPowerJob::new(),
    };
    let cancelled = AtomicBool::new(false);
    let limit = Limit {
        deadline: Instant::now() + budget,
        cancelled: &cancelled,
    };
    let mut reader = Reader::new(fixture.port(), ADMITTED);
    assert_eq!(reader.apply_preset(&permit, limit).await, None);
    let sealed = reader.poisoned;
    reader.retire(None).await.unwrap();
    (permit.job.source(), sealed)
}

/// Every request the port received, as (class, command).
fn sent(fixture: &Fixture) -> Vec<(u8, u8)> {
    let s = fixture.state.lock().unwrap();
    assert_eq!(s.writes, 0, "no setter");
    s.sent
        .iter()
        .map(|(class, command, ..)| (*class, *command))
        .collect()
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
            query(&fixture, BUDGET).await,
            (Some(expected), false),
            "{actual} {recommended}"
        );
        assert_eq!(sent(&fixture), [(7, 0x8c)]);
    }
    // A battery reading while Windows reports AC is not battery power.
    let fixture = adapter(0, 15);
    fixture.state.lock().unwrap().windows_on_battery = Some(Some(false));
    assert_eq!(
        query(&fixture, BUDGET).await,
        (Some(power::EXTERNAL_UNKNOWN), false)
    );
    // So is a correlated rejection: the query completed without wattage.
    for status in [3, 5] {
        let fixture = adapter(10, 15);
        fixture.state.lock().unwrap().power_status = status;
        assert_eq!(
            query(&fixture, BUDGET).await,
            (Some(power::EXTERNAL_UNKNOWN), false),
            "{status}"
        );
        assert_eq!(sent(&fixture), [(7, 0x8c)]);
    }
}

/// A reply that is not read leaves no class, and the query is not sent
/// again: a timeout, a malformed reply, and one that comes after the
/// deadline.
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
        assert_eq!(query(&fixture, BUDGET).await, (None, true), "{name}");
        assert_eq!(sent(&fixture), [(7, 0x8c)], "{name}");
    }
    // The same stall inside the deadline is read.
    let fixture = adapter(10, 15);
    fixture.state.lock().unwrap().power_stall = Some((1, BUDGET / 2));
    assert_eq!(query(&fixture, BUDGET).await, (Some(power::USB_C), false));
}

/// Managed classifies the adapter only on Windows AC, and a Windows change
/// while the query is in flight leaves no class.
#[tokio::test(start_paused = true)]
async fn the_query_is_bracketed_by_windows_ac() {
    for windows in [Some(true), None] {
        let fixture = adapter(10, 15);
        fixture.state.lock().unwrap().windows_on_battery = Some(windows);
        assert_eq!(query(&fixture, BUDGET).await, (None, false), "{windows:?}");
        assert!(sent(&fixture).is_empty(), "{windows:?}");
    }
    for windows in [Some(true), None] {
        let fixture = adapter(10, 15);
        {
            let mut s = fixture.state.lock().unwrap();
            s.windows_on_battery = Some(Some(false));
            s.change_windows = Some((1, windows));
        }
        assert_eq!(query(&fixture, BUDGET).await, (None, false), "{windows:?}");
        assert_eq!(sent(&fixture), [(7, 0x8c)], "{windows:?}");
    }
}
