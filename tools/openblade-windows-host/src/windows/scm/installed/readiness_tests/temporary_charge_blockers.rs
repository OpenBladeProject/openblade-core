//! A temporary full charge change while another Power Mode Control setting is
//! on: nothing is written and the reply names the setting with managed's text
//! (`ServiceControlRuntimeTests.NativeTemporaryFullChargeVectors`).
use super::*;

fn rows() -> Vec<Value> {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../../tests/data/temporary-full-charge-refusal-vectors.json"
    ))
    .unwrap();
    let rows = vectors["rows"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 14);
    rows
}
fn flags(row: &Value) -> u8 {
    u8::try_from(row["flags"].as_u64().unwrap()).unwrap()
}
async fn change(r: &Rig, n: u32, enabled: Value) -> Value {
    r.request(battery_request(n, "setFullChargeOverride", enabled))
        .await["result"]
        .clone()
}
/// How many 07/8F reads the port has sent.
fn byte_reads(r: &Rig) -> usize {
    let port = r.port.state.lock().unwrap();
    port.sent.iter().filter(|x| (x.0, x.1) == (7, 0x8f)).count()
}
/// Unplugs, runs the origin tick on the frozen clock (`origin_tick`) and
/// returns the published message.
async fn unplug(r: &Rig) -> String {
    r.port.state.lock().unwrap().actual = 0;
    on_battery_notice(r).await
}
async fn on_battery_notice(r: &Rig) -> String {
    r.metadata.store(1, Ordering::Release);
    r.custody.lifecycle.ingress(
        windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT,
        10,
    );
    origin_tick(r).await;
    r.get().await["status"]["message"].as_str().unwrap().into()
}

#[tokio::test]
async fn every_blocking_combination_refuses_a_request_with_managed_text() {
    for row in rows() {
        let r = Rig::new(MemoryFiles::default());
        r.get().await;
        r.port.state.lock().unwrap().temporary_raw = flags(&row);
        let reads = byte_reads(&r);
        let result = change(&r, 900, row["enabled"].clone()).await;
        for member in ["status", "message"] {
            assert_eq!(result[member], row[member], "{row}");
        }
        {
            let port = r.port.state.lock().unwrap();
            assert_eq!((port.writes, port.temporary_raw), (0, flags(&row)));
        }
        // The refusal ends the attempt at its first read, before any row.
        assert_eq!(byte_reads(&r), reads + 1);
        assert!(fan_rows(&r).is_empty());
        r.stop().await;
    }
}

/// Synapse turned another setting on after OpenBlade started the charge: the
/// automatic cancel on battery power writes nothing and names the setting.
#[tokio::test]
async fn an_automatic_cancel_names_what_blocks_it_as_managed_does() {
    let active: Vec<Value> = rows()
        .into_iter()
        .filter(|row| row["unplugged"].is_string())
        .collect();
    assert_eq!(active.len(), 7);
    for row in active {
        let refusal = row["message"].as_str().unwrap();
        assert!(row["unplugged"].as_str().unwrap().contains(refusal));
        let r = Rig::new(MemoryFiles::default());
        r.get().await;
        assert_eq!(change(&r, 910, json!(true)).await["status"], 1);
        r.port.state.lock().unwrap().temporary_raw = flags(&row);
        let message = unplug(&r).await;
        assert!(message.contains(refusal), "{message}");
        assert!(message.contains("OpenBlade will try again"), "{message}");
        assert!(!message.contains("Close other"), "{message}");
        assert!(!r.storage.pending());
        {
            let mut port = r.port.state.lock().unwrap();
            assert_eq!((port.writes, port.temporary_raw), (1, flags(&row)));
            port.temporary_raw = 0x04;
        }
        // With the other setting off, the next notice cancels.
        let message = unplug(&r).await;
        assert!(message.contains("canceled on Battery"), "{message}");
        assert_eq!(r.port.state.lock().unwrap().writes, 2);
        assert_eq!(r.port.state.lock().unwrap().temporary_raw, 0);
        r.stop().await;
    }
}

/// The charge ended while another setting was on, so the automatic cancel has
/// nothing left to cancel: as in managed, no write and no refusal. Native also
/// has no journal row for that byte.
#[tokio::test]
async fn an_automatic_cancel_of_an_ended_charge_refuses_nothing() {
    for flags in [0x01, 0x02, 0x03, 0x08, 0x09, 0x0a, 0x0b] {
        let r = Rig::new(MemoryFiles::default());
        r.get().await;
        assert_eq!(change(&r, 940, json!(true)).await["status"], 1);
        r.port.state.lock().unwrap().temporary_raw = flags;
        let rows = fan_rows(&r).len();
        let message = unplug(&r).await;
        assert!(
            message.ends_with("Temporary full charge had already ended on Battery; configured charge policy is retained."),
            "{message}"
        );
        assert!(!message.contains("cancellation"), "{message}");
        assert_eq!(fan_rows(&r).len(), rows, "{flags}");
        assert!(!r.storage.pending());
        assert!(!r.runtime.temporary_owned_for_tests());
        {
            let port = r.port.state.lock().unwrap();
            assert_eq!((port.writes, port.temporary_raw), (1, flags));
        }
        r.stop().await;
    }
}

/// Windows reports battery power while the laptop still reports its adapter:
/// the cancel is blocked, and names no setting.
#[tokio::test]
async fn a_blocked_automatic_cancel_says_that_it_waits() {
    let r = Rig::new(MemoryFiles::default());
    r.get().await;
    assert_eq!(change(&r, 960, json!(true)).await["status"], 1);
    r.port.state.lock().unwrap().windows_on_battery = Some(Some(true));
    let message = on_battery_notice(&r).await;
    assert!(
        message.contains("could not be turned off on battery. OpenBlade will try again"),
        "{message}"
    );
    assert_eq!(r.port.state.lock().unwrap().writes, 1);
    r.stop().await;
}

/// A worker that fails after the refusal replies with its own failure, and
/// with that failure's status.
#[tokio::test]
async fn a_worker_failure_after_a_refusal_is_not_replied_as_the_refusal() {
    let r = Rig::new(MemoryFiles::default());
    r.get().await;
    {
        let mut port = r.port.state.lock().unwrap();
        port.temporary_raw = 0x08;
        port.mutation_worker_error = Some(Arc::new(|| io::Error::other("injected")));
    }
    let result = change(&r, 950, json!(true)).await;
    assert_eq!(result["status"], 2, "{result}");
    assert_eq!(
        result["message"],
        "Battery transport or settlement failed: firmware worker retirement is unconfirmed"
    );
    assert_eq!(r.port.state.lock().unwrap().writes, 0);
    assert!(fan_rows(&r).is_empty());
    // The failed worker stays unconfirmed, so Stop reports it.
    assert!(r.drain().await.is_err());
}

/// The setting came on between the first read and the read just before the
/// write. The Prepared row closes as not submitted.
#[tokio::test]
async fn the_read_before_the_write_names_a_setting_that_came_on() {
    for (second, named) in [(0x08, true), (0x04, false)] {
        let r = Rig::new(MemoryFiles::default());
        r.get().await;
        r.port
            .state
            .lock()
            .unwrap()
            .temporary_replies
            .extend([0, second]);
        let reads = byte_reads(&r);
        let result = change(&r, 920, json!(true)).await;
        assert_eq!(result["status"], if named { 3 } else { 2 });
        let message = result["message"].as_str().unwrap();
        assert_eq!(message.ends_with("that are on (local dimming)."), named);
        assert_eq!(message.contains("was not confirmed"), !named, "{message}");
        assert_eq!(r.port.state.lock().unwrap().writes, 0);
        assert_eq!(byte_reads(&r), reads + 2);
        assert!(!r.storage.pending());
        assert_eq!(fan_rows(&r).last().unwrap()["progress"], 6);
        r.stop().await;
    }
}

/// Managed validates the request before its port reads the byte, so an enable
/// that needs battery protection or external power is rejected for that, not
/// for the setting (`ServiceControlRuntime.SetFullChargeOverrideAsync`).
#[tokio::test]
async fn an_inadmissible_enable_is_refused_before_the_setting_is_named() {
    let r = Rig::new(MemoryFiles::default());
    r.get().await;
    let off = r
        .request(battery_request(930, "setBatteryProtection", json!(false)))
        .await;
    assert_eq!(off["result"]["status"], 1, "{off}");
    r.port.state.lock().unwrap().temporary_raw = 0x08;
    let result = change(&r, 931, json!(true)).await;
    assert_eq!(
        (&result["status"], &result["message"]),
        (
            &json!(3),
            &json!(
                "The requested intent was rejected: Temporary full charge requires battery protection to be enabled."
            )
        )
    );
    // The laptop already reports battery power, ahead of Windows.
    {
        let mut port = r.port.state.lock().unwrap();
        port.actual = 0;
        port.windows_on_battery = Some(Some(false));
    }
    let result = change(&r, 932, json!(true)).await;
    assert_eq!(
        (&result["status"], &result["message"]),
        (
            &json!(3),
            &json!(
                "The requested intent was rejected: Temporary full charge can only be enabled while plugged in."
            )
        )
    );
    // Once Windows reports it too, admission is lost before the check. Managed
    // still replies with the text above.
    r.port.state.lock().unwrap().windows_on_battery = None;
    let result = change(&r, 933, json!(true)).await;
    assert_eq!(result["status"], 2, "{result}");
    assert_eq!(
        result["message"],
        "Battery result lost original caller/owner admission; durable evidence remains retained."
    );
    assert_eq!(r.port.state.lock().unwrap().writes, 1);
    r.stop().await;
}
