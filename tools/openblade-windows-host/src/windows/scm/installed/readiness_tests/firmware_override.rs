//! Installed `setFirmwareCompatibilityOverride` through the real framed
//! dispatcher, and the `allowUntestedFirmware` member the status then
//! carries. The store is the in-memory model; no hardware, pipe or
//! operating-system supplier is reached, and every case asserts that no
//! mailbox command was written. The reply texts are managed's
//! (`SetFirmwareCompatibilityOverrideAsync`).
use super::*;

const PREFERENCES: &str = "battery-preferences.json";
const ENABLED: &str = "OpenBlade will allow this exact laptop model to run on untested firmware.";
const DISABLED: &str = "OpenBlade will require the tested firmware baseline.";
const INACTIVE: &str = "Another Windows session currently controls OpenBlade hardware.";
const QUARANTINED: &str = "OpenBlade preserved an unsupported or invalid configuration. Thermal settings are read-only until the service restarts with a valid configuration.";
const OTHER_SID: &str = "S-1-5-21-111-222-333-1002";

fn request_id(n: u8) -> String {
    format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}")
}

fn set_override(n: u8, enabled: Value) -> Value {
    json!({
        "operation": "setFirmwareCompatibilityOverride", "version": 95,
        "requestId": request_id(n), "enabled": enabled,
    })
}

fn result(status: u8, message: &str, n: u8) -> Value {
    json!({
        "frame": "response", "version": 95, "requestId": request_id(n),
        "success": true, "error": null, "status": null,
        "result": {"status": status, "message": message},
        "archive": null, "errorCode": null,
    })
}

/// The saved fixture aggregate.
fn committed() -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles(1);
    files.commit_configuration();
    files
}

/// The saved `allowUntestedFirmware`.
fn stored(files: &MemoryFiles) -> bool {
    files.document(PREFERENCES)["preferences"]["allowUntestedFirmware"] == true
}

fn no_hardware(rig: &Rig) {
    let port = rig.port.state.lock().unwrap();
    assert_eq!(port.writes, 0, "the override writes no mailbox command");
}

/// The member the owner's status carries.
async fn published(rig: &Rig) -> Value {
    rig.get().await["status"]["allowUntestedFirmware"].clone()
}

/// A request the framed endpoint closes without a reply:
/// the Service survives.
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

#[tokio::test]
async fn managed_replies_and_the_saved_value() {
    let files = committed();
    let rig = Rig::new(files.clone());
    rig.get().await;
    assert!(!stored(&files));
    // The member is the user's: it shows once the user's projection exists.
    assert_eq!(published(&rig).await, Value::Null);

    // Each value is stored, then repeated: the same reply and no write.
    for (n, enabled, message) in [(1, true, ENABLED), (3, false, DISABLED)] {
        assert_eq!(
            rig.request(set_override(n, json!(enabled))).await,
            result(0, message, n)
        );
        assert_eq!(stored(&files), enabled);
        assert_eq!(published(&rig).await, enabled);
        let saved = files.bytes.lock().unwrap().clone();
        assert_eq!(
            rig.request(set_override(n + 1, json!(enabled))).await,
            result(0, message, n + 1)
        );
        assert_eq!(*files.bytes.lock().unwrap(), saved, "an unchanged value");
        assert_eq!(published(&rig).await, enabled);
        // Managed records each stored change.
        #[cfg(feature = "service-diagnostics-export-v1")]
        {
            let results = rig.runtime.diagnostic_history().snapshot().unwrap().results;
            assert!(results.iter().any(
                |result| result.status == "Stored" && result.detail.as_deref() == Some(message)
            ));
        }
    }
    no_hardware(&rig);
    rig.stop().await;
}

#[tokio::test]
async fn the_value_is_published_to_the_active_user_only() {
    let files = committed();
    let rig = Rig::new(files.clone());
    rig.get().await;
    let publications = rig.source.lock().await.publications().unwrap();
    assert_eq!(
        rig.request(set_override(1, json!(true))).await["result"]["status"],
        0
    );

    // The stored change is published with its reply, before any status read.
    let publication = publications.borrow().clone();
    let active = serde_json::to_value(&publication.active).unwrap();
    assert_eq!(active["allowUntestedFirmware"], true);
    let inactive = serde_json::to_value(&publication.inactive).unwrap();
    assert_eq!(inactive["allowUntestedFirmware"], false, "{inactive}");

    // Another user's status of the same Service reads false.
    let other = rig
        .request_as(
            json!({"operation":"getStatus","version":95,"requestId":"bbbbbbbb-cccc-dddd-eeee-000000000077"}),
            USER,
            OTHER_SID,
        )
        .await;
    assert_eq!(other["status"]["allowUntestedFirmware"], false, "{other}");
    assert_eq!(published(&rig).await, true);
    no_hardware(&rig);
    rig.stop().await;
}

#[tokio::test]
async fn a_restarted_service_reads_the_saved_value() {
    let files = committed();
    let rig = Rig::new(files.clone());
    rig.request(set_override(1, json!(true))).await;
    rig.stop().await;

    let restarted = Rig::restarted(files.clone());
    assert!(stored(&files));
    // The value is the user's, so it shows once the user has made a request.
    let saved = files.bytes.lock().unwrap().clone();
    assert_eq!(
        restarted.request(set_override(2, json!(true))).await,
        result(0, ENABLED, 2)
    );
    assert_eq!(*files.bytes.lock().unwrap(), saved, "nothing was rewritten");
    assert_eq!(published(&restarted).await, true);
    no_hardware(&restarted);
    restarted.stop().await;
}

#[tokio::test]
async fn a_quarantined_configuration_is_refused_untouched() {
    let files = committed();
    let rig = Rig::new(files.clone());
    rig.get().await;
    // Another writer leaves a transaction record after the open.
    files.bytes.lock().unwrap().insert(
        "battery-configuration.commit.json.recovery-required".into(),
        b"{}".to_vec(),
    );
    let prior = files.bytes.lock().unwrap().clone();

    for (n, enabled) in [(1, true), (2, false)] {
        assert_eq!(
            rig.request(set_override(n, json!(enabled))).await,
            result(2, QUARANTINED, n)
        );
        assert_eq!(*files.bytes.lock().unwrap(), prior);
    }
    assert!(!stored(&files));
    assert_eq!(published(&rig).await, false);
    no_hardware(&rig);
    rig.stop().await;
}

#[tokio::test]
async fn an_inactive_session_is_refused_before_the_store() {
    let files = committed();
    let rig = Rig::new(files.clone());
    rig.get().await;
    let prior = files.bytes.lock().unwrap().clone();
    let calls = rig.factory_calls.load(Ordering::Acquire);

    // The runtime's own check: a caller outside the control session.
    let inactive = Caller {
        control_session: Some(9),
        ..USER
    };
    let (outcome, publish) = rig
        .runtime
        .set_firmware_override(
            MailboxSource::Reader(rig.reader.clone()),
            inactive,
            SID.into(),
            true,
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, 2);
    assert_eq!(outcome.message, INACTIVE);
    assert!(!publish);
    // No store was captured and nothing was written.
    assert_eq!(rig.factory_calls.load(Ordering::Acquire), calls);
    assert_eq!(*files.bytes.lock().unwrap(), prior);

    // Through the framed endpoint the same caller is closed without a reply;
    // the runtime's own check above is what stops the save.
    closed_without_reply(&rig, &set_override(1, json!(true)), inactive).await;
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    assert!(!stored(&files));
    no_hardware(&rig);
    rig.stop().await;
}

/// The request admits the session's identity alone, as managed does: a
/// competing controller, which refuses every write capture, refuses nothing.
#[tokio::test]
async fn a_competing_controller_does_not_refuse_the_save() {
    let files = committed();
    let rig = Rig::new(files.clone());
    rig.get().await;
    rig.custody.controller.store(true, Ordering::Release);

    assert_eq!(
        rig.request(set_override(1, json!(true))).await,
        result(0, ENABLED, 1)
    );
    assert!(stored(&files));
    no_hardware(&rig);
    rig.stop().await;
}

/// A session the factory refuses (native's identity check, or a store it
/// cannot open) is Blocked with the capture's reason and writes nothing.
#[tokio::test]
async fn a_refused_capture_is_blocked_with_its_reason() {
    let files = committed();
    let rig = Rig::new(files.clone());
    rig.get().await;
    let prior = files.bytes.lock().unwrap().clone();

    // A SID the factory does not know is refused as native's identity check
    // refuses it.
    let response = rig
        .request_as(set_override(1, json!(true)), USER, OTHER_SID)
        .await;
    assert_eq!(response["result"]["status"], 2, "{response}");
    assert!(
        response["result"]["message"]
            .as_str()
            .unwrap()
            .starts_with("Saved configuration or the current session is unavailable: "),
        "{response}"
    );
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    no_hardware(&rig);
    rig.stop().await;
}

#[tokio::test]
async fn a_malformed_value_closes_the_connection() {
    let files = committed();
    let rig = Rig::new(files.clone());
    rig.get().await;
    let prior = files.bytes.lock().unwrap().clone();
    for enabled in [json!(1), json!("true"), Value::Null] {
        closed_without_reply(&rig, &set_override(1, enabled), USER).await;
    }
    let mut missing = set_override(1, json!(true));
    missing.as_object_mut().unwrap().remove("enabled");
    closed_without_reply(&rig, &missing, USER).await;
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    no_hardware(&rig);
    rig.stop().await;
}

/// An accepted fan request's own publication carries the saved override, for a
/// set and for a clear: the fan step projects the saved members
/// (`Runtime::project_saved_members`) and the rebase keeps them.
#[tokio::test]
async fn an_accepted_fan_request_publishes_the_saved_override() {
    let rig = fan_rig_with(0, 0, 2);
    rig.get().await;
    assert_eq!(
        rig.request(set_override(1, json!(true))).await["result"]["status"],
        0
    );
    let publications = rig.source.lock().await.publications().unwrap();
    for (n, mode) in [(101, Some(1)), (102, None)] {
        let revision = publications.borrow().active.revision();
        let fan = rig.request(fan_request(n, mode, 3700)).await;
        assert_eq!(fan["result"]["status"], 1, "{fan}");
        let publication = publications.borrow().clone();
        assert!(publication.active.revision() > revision, "published");
        let active = serde_json::to_value(&publication.active).unwrap();
        assert_eq!(active["allowUntestedFirmware"], true, "{n}: {active}");
    }
    rig.stop().await;
}

/// The override request is Blocked, with nothing written, while another
/// (SID, session) pair holds a fan owner: that pair's cached store must not be
/// replaced (`Runtime::preferences_storage`).
#[tokio::test]
async fn another_pairs_fan_owner_blocks_the_save() {
    let rig = fan_rig_with(0, 0, 2);
    rig.get().await;
    let fan = rig.request(fan_request(101, Some(1), 3700)).await;
    assert_eq!(fan["result"]["status"], 1, "{fan}");
    assert!(
        rig.storage.outstanding_fan(),
        "the first user owns manual fans"
    );
    // The same SID signs in on session 8, which the store factory admits, so
    // only the fence refuses it.
    rig.custody.current_session.store(8, Ordering::Release);
    let prior = rig.files.bytes.lock().unwrap().clone();
    let (outcome, publish) = rig
        .runtime
        .set_firmware_override(
            MailboxSource::Reader(rig.reader.clone()),
            Caller {
                session: 8,
                control_session: Some(8),
                ..USER
            },
            SID.into(),
            true,
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, 2, "{}", outcome.message);
    assert!(
        outcome
            .message
            .starts_with("Saved configuration or the current session is unavailable: ")
    );
    assert!(!publish);
    assert_eq!(*rig.files.bytes.lock().unwrap(), prior);
    rig.stop().await;
}

/// The same fence for a temporary-charge owner of another pair: Blocked with
/// the capture's reason, nothing written and nothing published.
#[tokio::test]
async fn another_pairs_temporary_charge_owner_blocks_the_save() {
    let rig = fan_rig_with(0, 0, 2);
    rig.get().await;
    let full = rig
        .request(battery_request(1, "setFullChargeOverride", json!(true)))
        .await;
    assert_eq!(full["result"]["status"], 1, "{full}");
    let publications = rig.source.lock().await.publications().unwrap();
    let revision = publications.borrow().active.revision();
    let prior = rig.files.bytes.lock().unwrap().clone();
    // Session 8 is admitted by the store factory, so only the fence refuses it.
    rig.custody.current_session.store(8, Ordering::Release);
    let (outcome, publish) = rig
        .runtime
        .set_firmware_override(
            MailboxSource::Reader(rig.reader.clone()),
            Caller {
                session: 8,
                control_session: Some(8),
                ..USER
            },
            SID.into(),
            true,
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, 2, "{}", outcome.message);
    assert!(
        outcome
            .message
            .starts_with("Saved configuration or the current session is unavailable: ")
    );
    assert!(!publish);
    assert_eq!(*rig.files.bytes.lock().unwrap(), prior);
    assert_eq!(publications.borrow().active.revision(), revision);
    rig.stop().await;
}
