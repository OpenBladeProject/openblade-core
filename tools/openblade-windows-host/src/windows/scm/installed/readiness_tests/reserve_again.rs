//! A reservation that fails for a moment (`Storage::reserve_rows`): the
//! request of every family goes on when the second try works, and when a
//! suspend is in progress or a Stop came in between, the second try's own
//! admission refuses it with the result of a lasting failure. The store's
//! side is in
//! `thermal_history_store_tests`.
use super::*;

const POWER: u32 = 13;
const SUSPEND: u32 = 4;
const RESUME: u32 = 18;

/// What happens between the two tries.
type Between = fn(&MemoryFiles, &Custody);

/// One request of each family, and the setters it sends.
fn requests() -> Vec<(&'static str, Value)> {
    vec![
        (
            "preset",
            json!({"operation":"setPerformanceOverride","version":95,"requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000001","value":value(2,1)}),
        ),
        #[cfg(feature = "service-fan-mutation-v2")]
        ("fan", fan_request(1, Some(1), 3700)),
        #[cfg(feature = "service-battery-policy-v1")]
        (
            "battery",
            battery_request(1, "setBatteryPolicy", json!({"chargeLimitPercent":60})),
        ),
    ]
}
/// A rig for `name`'s request, whose next reservation another program refuses
/// once, after `then`.
async fn rig(name: &str, then: Between) -> Rig {
    let rig = match name {
        #[cfg(feature = "service-fan-mutation-v2")]
        "fan" => fan_rig(2, 0),
        "battery" => Rig::new(MemoryFiles::default()),
        _ => {
            let files = MemoryFiles::default();
            files.profiles(1);
            Rig::new(files)
        }
    };
    *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
    rig.get().await;
    let (files, custody) = (rig.files.clone(), rig.custody.clone());
    *rig.files.reserve_held.lock().unwrap() = Some(Box::new(move || {
        then(&files, &custody);
    }));
    rig
}

#[tokio::test]
async fn a_reservation_held_for_a_moment_costs_no_request() {
    for (name, request) in requests() {
        let rig = rig(name, |_, _| {}).await;
        let result = rig.request(request).await;
        assert_eq!(result["result"]["status"], 1, "{name} {result}");
        assert!(rig.files.reserve_held.lock().unwrap().is_none(), "{name}");
        assert_eq!(rig.files.reserved_again.load(Ordering::Acquire), 1);
        assert_eq!(rig.files.prepared_attempts.load(Ordering::Acquire), 1);
        assert!(rig.port.state.lock().unwrap().writes > 0, "{name}");
        #[cfg(feature = "service-fan-mutation-v2")]
        assert!(!rig.storage.pending(), "{name}");
        rig.origin.stop();
        rig.stop().await;
    }
}

#[tokio::test]
async fn a_suspend_or_a_stop_between_the_tries_ends_the_request_as_before() {
    let between: [(&str, Between); 3] = [
        ("lasting fault", |files, _| {
            files.reserve_uncertain.store(true, Ordering::Release);
        }),
        ("suspend", |_, custody| {
            drop(custody.lifecycle.notice(POWER, SUSPEND, None));
        }),
        ("Stop", |_, custody| {
            custody
                .origin_for_fan
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .stop();
        }),
    ];
    for (name, request) in requests() {
        for (what, then) in between {
            let rig = rig(name, then).await;
            // A Stop ends the connection before the reply.
            let payload = serde_json::to_vec(&request).unwrap();
            let (_, reply) = rig.exchange(payload, USER, SID).await;
            assert_eq!(reply.is_err(), what == "Stop", "{name}");
            if let Ok(reply) = reply {
                let result: Value = serde_json::from_slice(&reply).unwrap();
                assert_eq!(result["result"]["status"], 2, "{name} {what} {result}");
            }
            assert_eq!(rig.files.prepared_attempts.load(Ordering::Acquire), 0);
            assert!(rig.files.read(CUSTODY_JOURNAL).unwrap().is_none(), "{what}");
            assert_eq!(rig.port.state.lock().unwrap().writes, 0, "{name} {what}");
            #[cfg(feature = "service-fan-mutation-v2")]
            assert!(rig.storage.pending(), "{name} {what}");
            // Only the admission of the second try stopped the last two.
            let tried = rig.files.reserved_again.load(Ordering::Acquire);
            assert_eq!(tried, usize::from(what == "lasting fault"), "{name} {what}");
            // The Stop cannot tell what became of a fan request without a row.
            rig.origin.stop();
            assert_eq!(rig.drain().await.is_err(), name == "fan", "{name} {what}");
        }
    }
}

/// After a suspend that is over again the second try has an admission of its
/// own, so the store stays usable. The request's own one is gone: it sends no
/// setter and its row says so.
#[tokio::test]
async fn a_suspend_and_resume_between_the_tries_ends_the_request_before_its_setter() {
    for (name, request) in requests() {
        let rig = rig(name, |_, custody| {
            drop(custody.lifecycle.notice(POWER, SUSPEND, None));
            drop(custody.lifecycle.notice(POWER, RESUME, None));
        })
        .await;
        let payload = serde_json::to_vec(&request).unwrap();
        let (_, reply) = rig.exchange(payload, USER, SID).await;
        if let Ok(reply) = reply {
            let result: Value = serde_json::from_slice(&reply).unwrap();
            assert_ne!(result["result"]["status"], 1, "{name} {result}");
        }
        assert_eq!(rig.files.reserved_again.load(Ordering::Acquire), 1);
        assert_eq!(rig.port.state.lock().unwrap().writes, 0, "{name}");
        let journal = rig.files.read(CUSTODY_JOURNAL).unwrap().unwrap();
        let rows = String::from_utf8(journal).unwrap();
        let steps = rows.lines().map(|row| {
            let row: Value = serde_json::from_str(row).unwrap();
            row["progress"].as_u64().unwrap()
        });
        assert_eq!(steps.collect::<Vec<_>>(), [0, 6], "{name}");
        #[cfg(feature = "service-fan-mutation-v2")]
        assert!(!rig.storage.pending(), "{name}");
        rig.origin.stop();
        let _ = rig.drain().await;
    }
}
