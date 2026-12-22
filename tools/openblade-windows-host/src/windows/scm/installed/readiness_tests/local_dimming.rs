//! Installed `clearLocalDimming` through the real framed dispatcher. Each
//! reply is the one managed gives on exact RZ09-0581
//! (`local-dimming-vectors.json`, `ServiceControlRuntimeTests.NativeLocalDimmingVectors`),
//! and every case asserts that the request sent nothing to the laptop and
//! saved nothing. The mailbox and the store are in-memory models.
use super::*;

fn clear(n: u8) -> Value {
    json!({
        "operation": "clearLocalDimming", "version": 92, "requestId": request_id(n),
    })
}

fn request_id(n: u8) -> String {
    format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}")
}

/// Managed's reply for one recorded case, as this dispatcher frames it.
fn managed(case: &str, n: u8) -> Value {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../../tests/data/local-dimming-vectors.json"
    ))
    .unwrap();
    let rows = vectors["replies"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    let row = rows.iter().find(|row| row["name"] == case).unwrap();
    assert_eq!((&row["clears"], &row["setters"]), (&json!(0), &json!(0)));
    json!({
        "frame": "response", "version": 92, "requestId": request_id(n),
        "success": true, "error": null, "status": null,
        "result": {"status": row["status"], "message": row["message"]},
        "archive": null, "errorCode": null,
    })
}

type Facts = (
    usize,
    usize,
    usize,
    usize,
    usize,
    std::collections::BTreeMap<String, Vec<u8>>,
);

/// Everything a request could have touched: the reports sent, the ports
/// opened, the setters and the two reads a device operation starts with, and
/// the saved files.
fn facts(rig: &Rig) -> Facts {
    let state = rig.port.state.lock().unwrap();
    (
        state.sent.len(),
        state.opened,
        state.writes,
        state.power_reads,
        state.temporary_reads,
        rig.files
            .bytes
            .lock()
            .unwrap()
            .iter()
            .map(|(name, bytes)| (name.clone(), bytes.clone()))
            .collect(),
    )
}

/// Sends one Clear and holds it to managed's reply and to no effect.
async fn refused(rig: &Rig, case: &str, n: u8) {
    let before = facts(rig);
    let entered = rig.entered.get();
    assert_eq!(rig.request(clear(n)).await, managed(case, n), "{case}");
    assert_eq!(
        rig.entered.get(),
        entered + 1,
        "{case}: the runtime answers"
    );
    assert_eq!(facts(rig), before, "{case}");
}

async fn closed_without_reply(rig: &Rig, request: &Value, caller: Caller) {
    let (mut client, server) = duplex(65536);
    let source = rig.source.clone();
    let publications = source.lock().await.publications();
    let served = serve_connection(
        Box::new(SidStream {
            inner: test_stream(server, caller, Fault::None),
            sid: SID.to_owned(),
        }),
        source,
        publications,
        Rc::new(Subscriptions::new(2)),
    );
    let payload = serde_json::to_vec(request).unwrap();
    let exchange = async {
        crate::service_frame::write_payload(&mut client, &payload)
            .await
            .unwrap();
        let mut reply = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut client, &mut reply)
            .await
            .unwrap();
        reply
    };
    let (served, reply) = tokio::join!(served, exchange);
    assert!(
        !matches!(served, Err(ExchangeError::Runtime(_))),
        "a client fault never fails the Service"
    );
    assert!(reply.is_empty(), "{}", String::from_utf8_lossy(&reply));
}

/// Managed's reply, with nothing read, written, saved or published, whatever a
/// competing controller does.
#[tokio::test]
async fn managed_refuses_it_without_touching_anything() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    rig.get().await;
    let publications = rig.source.lock().await.publications().unwrap();
    let revision = publications.borrow().active.revision();
    refused(&rig, "ready", 1).await;
    // A repeat is the same request: nothing was left pending.
    refused(&rig, "ready", 2).await;
    rig.custody.controller.store(true, Ordering::Release);
    refused(&rig, "ready", 3).await;
    rig.custody.controller.store(false, Ordering::Release);
    assert_eq!(publications.borrow().active.revision(), revision);
    rig.stop().await;
}

/// Managed records no operation result for it, so an export shows none.
#[cfg(feature = "service-diagnostics-export-v1")]
#[tokio::test]
async fn it_leaves_no_history_entry() {
    let rig = Rig::new(MemoryFiles::default());
    rig.get().await;
    let history = rig.runtime.diagnostic_history();
    let recorded = history.snapshot().unwrap().results.len();
    refused(&rig, "ready", 1).await;
    assert_eq!(history.snapshot().unwrap().results.len(), recorded);
    rig.stop().await;
}

/// Nor does it start a status observation: its reply depends on no reading.
#[cfg(feature = "service-brightness-hid-usage-v1")]
#[tokio::test]
async fn it_starts_no_observation() {
    let rig = Rig::new(MemoryFiles::default());
    rig.get().await;
    let observed = rig.observations.load(Ordering::Acquire);
    refused(&rig, "ready", 1).await;
    assert_eq!(rig.observations.load(Ordering::Acquire), observed);
    rig.stop().await;
}

/// The Tray needs `supportsClear` to offer its Clear row, and the status of a
/// build that serves the operation still does not claim it.
#[tokio::test]
async fn the_status_offers_no_clear() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    rig.get().await;
    let observed = rig
        .request(json!({
            "operation": "observeState", "version": 92, "requestId": request_id(1),
            "includeLiveReadings": false, "requestedLiveReadings": 0, "effectiveLiveReadings": 0,
        }))
        .await;
    let status = &observed["status"];
    let record = &status["capabilities"]["localDimming"];
    assert_eq!(record["supportsClear"], false, "{record}");
    let confirmed = &status["confirmedState"];
    assert!(confirmed.is_object());
    assert_eq!(confirmed["localDimmingActive"], Value::Null);
    refused(&rig, "ready", 2).await;
    rig.stop().await;
}

/// A suspended laptop is refused the same way, before any admission.
#[tokio::test]
async fn low_power_is_refused_without_a_read() {
    let rig = Rig::new(MemoryFiles::default());
    rig.get().await;
    // PBT_APMSUSPEND.
    rig.custody.lifecycle.ingress(
        windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT,
        4,
    );
    refused(&rig, "lowPower", 1).await;
}

/// With a temporary full charge on, the shared Power Mode Control byte keeps
/// every bit: the Clear neither ends the full charge nor touches bit 0x08,
/// and turning the full charge off is refused while Synapse holds that bit.
#[cfg(feature = "service-temporary-charge-v1")]
#[tokio::test]
async fn an_active_temporary_full_charge_keeps_the_shared_byte() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    rig.get().await;
    let full = |n, enabled: bool| {
        rig.request(json!({
            "operation": "setFullChargeOverride", "version": 92,
            "requestId": request_id(n), "enabled": enabled,
        }))
    };
    let armed = full(1, true).await;
    assert_eq!(armed["result"]["status"], 1, "{armed}");
    assert_eq!(rig.port.state.lock().unwrap().temporary_raw, 0x04);
    refused(&rig, "temporaryFullCharge", 2).await;
    assert_eq!(rig.port.state.lock().unwrap().temporary_raw, 0x04);

    // Windows HDR comes on: Synapse adds local dimming beside the full charge.
    rig.port.state.lock().unwrap().temporary_raw = 0x0C;
    let writes = rig.port.state.lock().unwrap().writes;
    refused(&rig, "temporaryFullCharge", 3).await;
    let ended = full(4, false).await;
    assert_ne!(ended["result"]["status"], 1, "{ended}");
    let state = rig.port.state.lock().unwrap();
    assert_eq!((state.temporary_raw, state.writes), (0x0C, writes));
}

/// One mutation at a time: the reply waits for the one in progress.
#[tokio::test]
async fn it_waits_for_the_operation_gate() {
    let rig = Rig::new(MemoryFiles::default());
    rig.get().await;
    let (gate, _) = rig.runtime.local_dimming_fences_for_tests();
    let held = gate.lock().await;
    // Polled directly: a framed exchange is also pending while its bytes move.
    let request = rig.runtime.clear_local_dimming();
    tokio::pin!(request);
    std::future::poll_fn(|cx| {
        assert!(request.as_mut().poll(cx).is_pending(), "it waits");
        Poll::Ready(())
    })
    .await;
    drop(held);
    let outcome = request.await.unwrap();
    let reply = &managed("ready", 1)["result"];
    assert_eq!(
        serde_json::to_value(outcome).unwrap(),
        *reply,
        "and then answers"
    );
    rig.stop().await;
}

/// Retained fatal admission evidence ends the Service, not only the request.
#[tokio::test]
async fn retained_fatal_evidence_ends_the_exchange() {
    let rig = Rig::new(MemoryFiles::default());
    rig.get().await;
    let (_, fatal) = rig.runtime.local_dimming_fences_for_tests();
    *fatal.lock().unwrap() = Some("injected retained failure");
    assert!(rig.runtime.clear_local_dimming().await.is_err());
}

/// A caller outside the control session, an extra body member and a missing
/// ID close without a reply, as for every other mutation.
#[tokio::test]
async fn an_inactive_caller_or_a_malformed_request_gets_no_reply() {
    let rig = Rig::new(MemoryFiles::default());
    rig.get().await;
    let before = facts(&rig);
    let inactive = Caller {
        control_session: Some(9),
        ..USER
    };
    closed_without_reply(&rig, &clear(1), inactive).await;
    assert_eq!(facts(&rig), before);
    let entered = rig.entered.get();
    let mut extra = clear(2);
    extra["enabled"] = json!(true);
    closed_without_reply(&rig, &extra, USER).await;
    let mut anonymous = clear(3);
    anonymous.as_object_mut().unwrap().remove("requestId");
    closed_without_reply(&rig, &anonymous, USER).await;
    assert_eq!(rig.entered.get(), entered);
    assert_eq!(facts(&rig), before);
    rig.stop().await;
}
