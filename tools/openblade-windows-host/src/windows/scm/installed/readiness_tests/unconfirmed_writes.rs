//! `unconfirmedWrites`: which subsystem an unsettled write names, against
//! managed's recorded rows, for a running Service and a restarted one.
use super::*;

fn recorded(family: Option<&str>) -> Value {
    let vectors: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/status-observation-vectors.json"
    )))
    .unwrap();
    let rows = vectors["unconfirmed"].as_array().unwrap();
    rows.iter()
        .find(|row| row["family"].as_str() == family)
        .unwrap()["unconfirmedWrites"]
        .clone()
}

/// The member on the status after an observation, which an unresolved write
/// may refuse, and on the publication it left, which must agree.
async fn unconfirmed(rig: &Rig) -> Value {
    let _ = fresh_observe(rig).await;
    let status = rig.get().await["status"].clone();
    let published = rig
        .source
        .lock()
        .await
        .publications()
        .unwrap()
        .borrow()
        .active
        .clone();
    let published = serde_json::to_value(published).unwrap()["unconfirmedWrites"].clone();
    assert_eq!(status["unconfirmedWrites"], published);
    if published != json!([]) && published != json!([3]) {
        assert_eq!(status["writesBlocked"], true);
    }
    published
}

/// `rig` holds `family`'s unsettled row, and so does a Service restarted over
/// its files, from its first status.
async fn holds(rig: &Rig, family: Option<&str>) {
    let expected = recorded(family);
    #[cfg(feature = "service-fan-mutation-v2")]
    assert!(rig.storage.pending(), "{family:?}");
    assert_eq!(unconfirmed(rig).await, expected, "{family:?}");
    let restarted = Rig::restarted(rig.files.clone());
    assert_eq!(unconfirmed(&restarted).await, expected, "{family:?}");
}

#[tokio::test]
async fn a_performance_write_in_doubt_names_performance_until_it_settles() {
    let rig = Rig::new(MemoryFiles::default());
    assert_eq!(unconfirmed(&rig).await, json!([]));
    assert_eq!(rig.set(1, value(1, 1)).await["result"]["status"], 1);
    assert_eq!(unconfirmed(&rig).await, json!([]));
    {
        let mut port = rig.port.state.lock().unwrap();
        port.mismatch_after = Some(port.writes + 2);
    }
    assert_eq!(rig.set(2, value(2, 1)).await["result"]["status"], 2);
    holds(&rig, Some("performance")).await;
}

#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn a_fan_write_in_doubt_names_the_fans() {
    let rig = fan_rig(2, 0);
    assert_eq!(unconfirmed(&rig).await, json!([]));
    rig.port.state.lock().unwrap().corrupt_ack = Some(2);
    let reply = rig.request(fan_request(104, Some(1), 3700)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    holds(&rig, Some("fan")).await;
}

#[cfg(feature = "service-battery-policy-v1")]
#[tokio::test]
async fn a_battery_write_in_doubt_names_the_battery() {
    let mut cases = vec![(
        "battery",
        "setBatteryPolicy",
        json!({"chargeLimitPercent":70}),
    )];
    if cfg!(feature = "service-temporary-charge-v1") {
        cases.push(("temporaryCharge", "setFullChargeOverride", json!(true)));
    }
    for (family, operation, requested) in cases {
        let rig = Rig::new(MemoryFiles::default());
        if family == "temporaryCharge" {
            // Without a limit there is nothing to lift and nothing is written.
            let limit = battery_request(1, "setBatteryPolicy", json!({"chargeLimitPercent":70}));
            assert_eq!(rig.request(limit).await["result"]["status"], 1);
        }
        assert_eq!(unconfirmed(&rig).await, json!([]));
        {
            let mut port = rig.port.state.lock().unwrap();
            (port.battery_bad_ack, port.temporary_bad_ack) = (true, true);
        }
        let reply = rig.request(battery_request(2, operation, requested)).await;
        assert_eq!(reply["result"]["status"], 2, "{family} {reply}");
        holds(&rig, Some(family)).await;
    }
}

/// A write whose intent row may not have been saved names every subsystem the
/// journal records. One that failed before its intent reached no submission:
/// writes stay blocked, and nothing is unconfirmed.
#[tokio::test]
async fn an_unknown_intent_names_every_subsystem_and_a_failed_preparation_none() {
    for (case, expected) in [
        ("intent", recorded(None)),
        ("prepared", json!([])),
        ("configuration", json!([])),
    ] {
        let files = MemoryFiles::default();
        match case {
            "intent" => files.fail_first_intent.store(3, Ordering::Release),
            "prepared" => files.fail_prepared.store(3, Ordering::Release),
            _ => files.fail.store(true, Ordering::Release),
        }
        let rig = Rig::new(files);
        assert_eq!(rig.set(1, value(1, 1)).await["result"]["status"], 2);
        assert_eq!(rig.port.state.lock().unwrap().writes, 0, "{case}");
        #[cfg(feature = "service-fan-mutation-v2")]
        assert!(rig.storage.pending(), "{case}");
        assert_eq!(unconfirmed(&rig).await, expected, "{case}");
        assert_eq!(rig.get().await["status"]["writesBlocked"], true, "{case}");
    }
}

/// An unconfirmed lighting write names Lighting. It does not block writes:
/// only the next lighting request resolves it, and a blocked status would
/// disable the controls that send one.
#[cfg(feature = "service-lighting-policy-v1")]
#[tokio::test]
async fn a_lighting_doubt_names_lighting_and_blocks_nothing() {
    let rig = Rig::new(MemoryFiles::default());
    assert_eq!(rig.set(1, value(1, 1)).await["result"]["status"], 1);
    let before = fresh_observe(&rig).await["status"]["writesBlocked"].clone();
    rig.runtime.latch_lighting_for_tests();
    assert_eq!(unconfirmed(&rig).await, json!([3]));
    let after = fresh_observe(&rig).await["status"]["writesBlocked"].clone();
    assert_eq!(after, before);
}
