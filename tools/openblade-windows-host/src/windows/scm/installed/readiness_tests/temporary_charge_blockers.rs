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
/// Unplugs, runs the origin tick and returns the published message.
async fn unplug(r: &Rig) -> String {
    r.port.state.lock().unwrap().actual = 0;
    r.metadata.store(1, Ordering::Release);
    r.custody.lifecycle.ingress(
        windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT,
        10,
    );
    r.process_power_source().await.unwrap();
    r.get().await["status"]["message"].as_str().unwrap().into()
}

#[tokio::test]
async fn every_blocking_combination_refuses_a_request_with_managed_text() {
    for row in rows() {
        let r = Rig::new(MemoryFiles::default());
        r.get().await;
        r.port.state.lock().unwrap().temporary_raw = flags(&row);
        let result = change(&r, 900, row["enabled"].clone()).await;
        for member in ["status", "message"] {
            assert_eq!(result[member], row[member], "{row}");
        }
        {
            let port = r.port.state.lock().unwrap();
            assert_eq!((port.writes, port.temporary_raw), (0, flags(&row)));
        }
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
        assert!(!message.contains("cancellation is paused"), "{message}");
        assert!(!r.storage.pending());
        {
            let mut port = r.port.state.lock().unwrap();
            assert_eq!((port.writes, port.temporary_raw), (1, flags(&row)));
            port.temporary_raw = 0x04;
        }
        // The refusal ended the charge's ownership, so no later notice
        // retries. With the other setting off, the user can cancel.
        unplug(&r).await;
        assert_eq!(r.port.state.lock().unwrap().writes, 1);
        assert_eq!(change(&r, 911, json!(false)).await["status"], 1);
        assert_eq!(r.port.state.lock().unwrap().temporary_raw, 0);
        r.stop().await;
    }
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
        let result = change(&r, 920, json!(true)).await;
        assert_eq!(result["status"], if named { 3 } else { 2 });
        let message = result["message"].as_str().unwrap();
        assert_eq!(message.ends_with("that are on (local dimming)."), named);
        assert_eq!(message.contains("was not confirmed"), !named, "{message}");
        assert_eq!(r.port.state.lock().unwrap().writes, 0);
        assert!(!r.storage.pending());
        assert_eq!(fan_rows(&r).last().unwrap()["progress"], 6);
        r.stop().await;
    }
}

/// Managed validates the request before its port reads the byte, so a request
/// that needs battery protection is refused for that, not for the setting.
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
            &json!(2),
            &json!("Temporary charge admission refused the request; no setter was submitted.")
        )
    );
    assert_eq!(r.port.state.lock().unwrap().writes, 1);
    r.stop().await;
}
