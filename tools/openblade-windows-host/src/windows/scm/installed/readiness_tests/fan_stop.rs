//! Installed `setFanStopMode`, `setFanStopSettings`, `resumeAutomaticFanStop`
//! and `setBatterySaverFanStop` through the real framed dispatcher, and the
//! `fanStopStatus` member the status then carries. The store is the in-memory
//! model; no hardware, pipe or operating-system supplier is reached, and every
//! case asserts that no mailbox command was written. Managed's replies and
//! statuses are replayed from `tests/data/fan-stop-vectors.json`.
use super::*;
use crate::service_status::fan_stop::{RECOVERY, UNAVAILABLE, public_status};
use openblade_domain::fan_stop::reservation::StartupDisposition;

const VECTORS: &str = include_str!("../../../../../tests/data/fan-stop-vectors.json");
const PROFILES: &str = "profiles.json";
const PREFERENCES: &str = "battery-preferences.json";
const RECORD: &str = "battery-configuration.commit.json.recovery-required";

fn id(n: u8) -> String {
    format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}")
}

fn mode(n: u8, mode: Value) -> Value {
    json!({"operation": "setFanStopMode", "version": 95, "requestId": id(n), "mode": mode})
}

fn settings(n: u8, settings: Value) -> Value {
    json!({"operation": "setFanStopSettings", "version": 95, "requestId": id(n), "settings": settings})
}

fn resume(n: u8) -> Value {
    json!({"operation": "resumeAutomaticFanStop", "version": 95, "requestId": id(n)})
}

fn battery_saver(n: u8, enabled: Value) -> Value {
    json!({"operation": "setBatterySaverFanStop", "version": 95, "requestId": id(n), "enabled": enabled})
}

/// A vector row's request as the framed request the Tray sends.
fn request(n: u8, row: &Value) -> Value {
    if let Some(value) = row.get("mode") {
        mode(n, value.clone())
    } else if let Some(value) = row.get("settings") {
        settings(n, value.clone())
    } else if let Some(value) = row.get("batterySaver") {
        battery_saver(n, value.clone())
    } else {
        resume(n)
    }
}

/// `members` over managed's default settings, as the managed codec reads them.
fn settings_over_defaults(members: &Value) -> Value {
    let mut merged = public_status()["settings"].clone();
    for (name, value) in members.as_object().into_iter().flatten() {
        merged[name] = value.clone();
    }
    merged
}

/// The saved fixture aggregate with a row's saved settings and Battery
/// profile flag, as managed saves them before the row's requests.
fn files_with(saved: &Value) -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles(1);
    let mut document = files.document(PREFERENCES);
    document["preferences"]["fanStopSettings"] =
        settings_over_defaults(saved.get("settings").unwrap_or(&json!({})));
    files.put(PREFERENCES, document);
    let mut document = files.document(PROFILES);
    document["profiles"]["battery"]["stopFansInBatterySaver"] = json!(saved["stopFans"] == true);
    files.put(PROFILES, document);
    files.commit_configuration();
    files
}

fn stored(files: &MemoryFiles) -> (Value, Value) {
    (
        files.document(PREFERENCES)["preferences"]["fanStopSettings"].clone(),
        files.document(PROFILES)["profiles"]["battery"]["stopFansInBatterySaver"].clone(),
    )
}

fn no_hardware(rig: &Rig) {
    let port = rig.port.state.lock().unwrap();
    assert_eq!(
        port.writes, 0,
        "a Fan Stop request writes no mailbox command"
    );
}

/// One framed exchange; empty when the Service closes without answering.
async fn exchange_as(rig: &Rig, request: &Value, caller: Caller) -> Vec<u8> {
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
    reply
}

async fn fan_stop(rig: &Rig) -> Value {
    rig.get().await["status"]["fanStopStatus"].clone()
}

/// `status` without the caller's saved settings and automation, which
/// native projects only once this user's request has captured the store.
fn unprojected(status: &Value) -> Value {
    let mut status = status.clone();
    let public = public_status();
    for member in ["settings", "automationState", "automationPauseReason"] {
        status[member] = public[member].clone();
    }
    status
}

#[tokio::test]
async fn managed_vectors_replay_through_the_dispatcher() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let mut replayed = 0;
    for row in vectors["sequences"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let files = files_with(&row["saved"]);
        let rig = Rig::new(files.clone());
        if row["evidence"] == false {
            // Without matched host metadata there is no reviewed evidence.
            rig.metadata.store(3, Ordering::Release);
        }
        if let Some(startup) = row.get("startup") {
            // What the guardian store inspected when the Service started.
            rig.reader.fan_stop_startup().set(disposition(startup));
        }
        assert_eq!(fan_stop(&rig).await, unprojected(&row["initial"]), "{name}");
        if row["quarantined"] == true {
            // Managed appends a space to profiles.json before activation.
            // This Service opens the store at start and refuses to start
            // over a preserved aggregate, so the space lands after it.
            files
                .bytes
                .lock()
                .unwrap()
                .get_mut(PROFILES)
                .unwrap()
                .push(b' ');
        }
        let prior = files.bytes.lock().unwrap().clone();
        let requests = row["requests"].as_array().unwrap();
        let steps = row["steps"].as_array().unwrap();
        assert_eq!(requests.len(), steps.len(), "{name}");

        if row["sessionChanged"] == true {
            // Native admits a request from the control session only, so a
            // caller outside it is closed without a reply where managed's
            // `stillControlsSession` answers Blocked.
            let other = Caller {
                control_session: Some(9),
                ..USER
            };
            for (n, step) in requests.iter().enumerate() {
                let request = request(n as u8 + 1, step);
                assert!(
                    exchange_as(&rig, &request, other).await.is_empty(),
                    "{name}"
                );
            }
            assert_eq!(*files.bytes.lock().unwrap(), prior, "{name}");
            assert_eq!(row["stored"]["written"], false, "{name}");
            no_hardware(&rig);
            rig.stop().await;
            continue;
        }

        for (n, (step, expected)) in requests.iter().zip(steps).enumerate() {
            let response = rig.request(request(n as u8 + 1, step)).await;
            assert_eq!(response["result"], expected["result"], "{name} step {n}");
            assert_eq!(fan_stop(&rig).await, expected["fanStop"], "{name} step {n}");
        }

        let written = *files.bytes.lock().unwrap() != prior;
        assert_eq!(json!(written), row["stored"]["written"], "{name}");
        let (settings, stop_fans) = stored(&files);
        // A preserved aggregate is not read back here; managed's own bytes
        // stay as they are.
        if row["quarantined"] != true {
            assert_eq!(settings, row["stored"]["settings"], "{name}");
            assert_eq!(stop_fans, row["stored"]["stopFans"], "{name}");
        }
        no_hardware(&rig);
        replayed += 1;
        rig.stop().await;
    }
    assert_eq!(replayed, 25);
}

/// Saved settings and the Battery Saver flag survive a restart, and the
/// restarted Service projects them from its first request.
#[tokio::test]
async fn saved_settings_survive_a_restart() {
    let files = files_with(&json!({"stopFans": true}));
    let rig = Rig::new(files.clone());
    rig.get().await;
    let saved = json!({"endMode": 1, "automaticEnabled": true, "secondsBelowLimits": 60});
    assert_eq!(
        rig.request(settings(1, saved.clone())).await["result"]["status"],
        0
    );
    assert_eq!(
        rig.request(battery_saver(2, json!(false))).await["result"]["status"],
        0
    );
    let before = fan_stop(&rig).await;
    assert_eq!(before["automationState"], 1, "enabling arms it: {before}");
    rig.stop().await;

    let rig = Rig::restarted(files.clone());
    assert_eq!(
        stored(&files),
        (settings_over_defaults(&saved), json!(false))
    );
    let response = rig.request(settings(3, saved.clone())).await;
    assert_eq!(
        response["result"]["message"],
        "Fan Stop settings are already saved."
    );
    let after = fan_stop(&rig).await;
    assert_eq!(after["settings"], settings_over_defaults(&saved));
    // A new Service is managed's new process: its eligibility starts paused.
    assert_eq!(after["automationState"], 2, "{after}");
    assert_eq!(
        rig.request(battery_saver(4, json!(false))).await["result"]["status"],
        0
    );
    assert_eq!(
        stored(&files),
        (settings_over_defaults(&saved), json!(false))
    );
    no_hardware(&rig);
    rig.stop().await;
}

/// A refused store write fails the request, keeps the aggregate and the
/// published projection, and the Service still saves afterwards.
#[tokio::test]
async fn a_refused_store_write_fails_the_change_and_keeps_the_aggregate() {
    let files = files_with(&json!({"stopFans": true}));
    let rig = Rig::new(files.clone());
    rig.get().await;
    let prior = files.bytes.lock().unwrap().clone();
    files.fail.store(true, Ordering::Release);
    let restored = "The requested intent was rejected: The configuration aggregate could not be replaced. The saved configuration is unchanged.";
    for request in [
        settings(1, json!({"endMode": 1})),
        battery_saver(2, json!(false)),
    ] {
        let response = rig.request(request).await;
        assert_eq!(
            response["result"],
            json!({"status": 3, "message": restored}),
            "{response}"
        );
    }
    files.fail.store(false, Ordering::Release);
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    assert_eq!(fan_stop(&rig).await["settings"]["endMode"], 0);
    assert_eq!(
        rig.request(settings(3, json!({"endMode": 1}))).await["result"]["status"],
        0
    );
    assert_eq!(stored(&files).0["endMode"], 1);
    no_hardware(&rig);
    rig.stop().await;
}

/// A transaction record another writer left closes the store to both
/// stored requests; Stop and Resume still answer managed's refusals.
#[tokio::test]
async fn a_recovery_record_blocks_the_stored_requests_untouched() {
    let files = files_with(&json!({}));
    let rig = Rig::new(files.clone());
    rig.get().await;
    files
        .bytes
        .lock()
        .unwrap()
        .insert(RECORD.into(), b"{}".to_vec());
    let prior = files.bytes.lock().unwrap().clone();
    for (request, message) in [
        (
            settings(1, json!({"endMode": 1})),
            "Fan Stop settings require the active Windows session and an available configuration.",
        ),
        (
            battery_saver(2, json!(false)),
            "OpenBlade preserved an unsupported or invalid configuration. Thermal settings are read-only until the service restarts with a valid configuration.",
        ),
        (mode(3, json!(1)), UNAVAILABLE),
        (
            resume(4),
            "Automatic Stop cannot resume in the current session or recovery state.",
        ),
    ] {
        let response = rig.request(request).await;
        assert_eq!(response["result"]["status"], 2, "{response}");
        assert_eq!(response["result"]["message"], message, "{response}");
    }
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    no_hardware(&rig);
    rig.stop().await;
}

/// Frames managed's codec refuses are closed without a change.
#[tokio::test]
async fn a_frame_managed_refuses_is_closed_without_a_change() {
    let files = files_with(&json!({}));
    let rig = Rig::new(files.clone());
    rig.get().await;
    let prior = files.bytes.lock().unwrap().clone();
    for request in [
        mode(1, json!(2)),
        mode(1, json!(-1)),
        mode(1, json!("stop")),
        json!({"operation": "setFanStopMode", "version": 95, "requestId": id(1)}),
        settings(1, json!({"endMode": 2})),
        settings(1, json!({"secondsAboveLimit": 0})),
        settings(1, json!({"unknown": 0})),
        settings(1, json!(null)),
        settings(1, json!([])),
        battery_saver(1, json!(1)),
        battery_saver(1, json!(null)),
        json!({"operation": "resumeAutomaticFanStop", "version": 95, "requestId": id(1), "extra": 0}),
    ] {
        assert!(
            exchange_as(&rig, &request, USER).await.is_empty(),
            "{request}"
        );
    }
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    no_hardware(&rig);
    rig.stop().await;
}

/// Another user's view publishes the unprojected status.
#[tokio::test]
async fn another_users_view_has_no_saved_settings() {
    let files = files_with(&json!({}));
    let rig = Rig::new(files.clone());
    rig.get().await;
    assert_eq!(
        rig.request(settings(1, json!({"endMode": 1, "automaticEnabled": true})))
            .await["result"]["status"],
        0
    );
    let own = fan_stop(&rig).await;
    assert_eq!(own["settings"]["endMode"], 1);
    let other = rig
        .request_as(
            json!({"operation": "getStatus", "version": 95, "requestId": id(2)}),
            USER,
            "S-1-5-21-1-2-3-1002",
        )
        .await;
    assert_eq!(other["status"]["fanStopStatus"], unprojected(&own));
    no_hardware(&rig);
    rig.stop().await;
}

/// SYSTEM reaches the requests and is answered with the managed session
/// refusals, as managed answers a caller that does not hold the session;
/// nothing is stored and automatic Stop is not paused for it.
#[tokio::test]
async fn a_caller_that_does_not_hold_the_session_is_refused_untouched() {
    let files = files_with(&json!({"settings": {"automaticEnabled": true}, "stopFans": true}));
    let rig = Rig::new(files.clone());
    rig.get().await;
    let prior = files.bytes.lock().unwrap().clone();
    let system = Caller {
        logon: Logon::System,
        ..USER
    };
    for (request, message) in [
        (
            mode(1, json!(0)),
            "The active Windows session changed before fan-stop dispatch.",
        ),
        (
            settings(2, json!({"endMode": 1})),
            "Fan Stop settings require the active Windows session and an available configuration.",
        ),
        (
            battery_saver(3, json!(false)),
            "The active Windows session changed before the fan preference could be saved.",
        ),
        (
            battery_saver(4, json!(true)),
            "The active Windows session changed before the fan preference could be saved.",
        ),
    ] {
        let reply = exchange_as(&rig, &request, system).await;
        assert!(reply.len() > 4, "SYSTEM is answered");
        let reply: Value = serde_json::from_slice(&reply[4..]).unwrap();
        assert_eq!(
            reply["result"],
            json!({"status": 2, "message": message}),
            "{request}"
        );
    }
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    // The owner's first request then shows the activation pause, not the
    // Automatic pause SYSTEM would have taken.
    assert_eq!(
        rig.request(settings(5, json!({"automaticEnabled": true})))
            .await["result"]["message"],
        "Fan Stop settings are already saved."
    );
    let status = fan_stop(&rig).await;
    assert_eq!(
        (&status["automationState"], &status["automationPauseReason"]),
        (&json!(2), &json!(3)),
        "{status}"
    );
    no_hardware(&rig);
    rig.stop().await;
}

/// A fan request's status carries the caller's saved Fan Stop members, as
/// every request's does (`Runtime::project_saved_members`).
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn a_fan_request_status_carries_the_saved_fan_stop_members() {
    let saved = json!({"endMode": 1, "automaticEnabled": true, "secondsBelowLimits": 60});
    let files = MemoryFiles::default();
    files.profiles_with(2, Some(2));
    let mut document = files.document(PREFERENCES);
    document["preferences"]["fanStopSettings"] = settings_over_defaults(&saved);
    files.put(PREFERENCES, document);
    files.commit_configuration();
    let rig = fan_rig_files(0, 0, files);
    let before = fresh_observe(&rig).await["status"]["fanStopStatus"].clone();
    assert_eq!(
        before,
        unprojected(&before),
        "no request captured the store"
    );
    let publications = rig.source.lock().await.publications().unwrap();
    let fan = rig.request(fan_request(101, Some(1), 3700)).await;
    assert_eq!(fan["result"]["status"], 1, "{fan}");
    // The fan request's own publication carries them too, for a clear as well.
    for (n, mode) in [(None, Some(1)), (Some(102), None)] {
        if let Some(n) = n {
            rig.request(fan_request(n, mode, 3700)).await;
        }
        let published = serde_json::to_value(&publications.borrow().active).unwrap();
        assert_eq!(
            published["fanStopStatus"]["settings"],
            settings_over_defaults(&saved),
            "{published}"
        );
    }
    let after = fan_stop(&rig).await;
    assert_eq!(after["settings"], settings_over_defaults(&saved), "{after}");
    assert_ne!(after, unprojected(&after), "{after}");
    rig.stop().await;
}

/// A row's recorded startup disposition (managed's wire value).
fn disposition(value: &Value) -> StartupDisposition {
    match value.as_i64() {
        Some(1) => StartupDisposition::Clear,
        Some(2) => StartupDisposition::Unresolved,
        Some(0) => StartupDisposition::Unknown,
        _ => panic!("startup disposition {value}"),
    }
}

/// `rig` as a Service whose guardian reservation was not Clear at start.
pub(super) fn fence(rig: &Rig, disposition: StartupDisposition) {
    rig.reader.fan_stop_startup().set(disposition);
}

/// The reply every fenced writer gives (managed `BlocksOrdinaryHardware`
/// with `RequiresRecovery`: the published status message).
pub(super) fn fenced_reply() -> Value {
    json!({"status": 2, "message": RECOVERY})
}

/// While the reservation is unresolved or unknown, status publishes
/// managed's recovery and an observation reads nothing, as managed
/// `ObserveAsync` returns while its guardian blocks ordinary hardware.
#[tokio::test]
async fn a_fenced_startup_publishes_recovery_and_observes_nothing() {
    for startup in [StartupDisposition::Unresolved, StartupDisposition::Unknown] {
        let rig = Rig::new(files_with(&json!({})));
        fence(&rig, startup);
        let status = rig.get().await["status"].clone();
        assert_eq!(status["fanStopStatus"]["state"], 4, "{status}");
        assert_eq!(status["fanStopStatus"]["message"], RECOVERY);
        assert_eq!(status["writesBlocked"], true);
        let observed = fresh_observe(&rig).await;
        assert!(observed["status"]["confirmedState"].is_null(), "{observed}");
        assert!(rig.port.state.lock().unwrap().sent.is_empty());
        no_hardware(&rig);
        rig.stop().await;
    }
}

/// A recovery blocks writes on a laptop that was read and is verified too.
#[tokio::test]
async fn a_recovery_blocks_writes_on_a_verified_laptop() {
    let rig = Rig::new(files_with(&json!({})));
    fresh_observe(&rig).await;
    for (startup, blocked) in [
        (StartupDisposition::Clear, false),
        (StartupDisposition::Unresolved, true),
    ] {
        fence(&rig, startup);
        let status = rig.get().await["status"].clone();
        assert_eq!(status["deviceVerified"], true);
        assert_eq!(status["writesBlocked"], blocked, "{status}");
    }
    rig.stop().await;
}

/// A Clear startup keeps today's status and observation.
#[tokio::test]
async fn a_clear_startup_changes_nothing() {
    let rig = Rig::new(files_with(&json!({})));
    fence(&rig, StartupDisposition::Clear);
    assert_eq!(fan_stop(&rig).await["message"], UNAVAILABLE);
    let observed = fresh_observe(&rig).await;
    assert!(
        !observed["status"]["confirmedState"].is_null(),
        "{observed}"
    );
    rig.stop().await;
}

/// The thermal writer (`thermal_mutation`) refuses with the recovery
/// message and sends nothing.
#[tokio::test]
async fn a_fenced_startup_refuses_thermal_writes() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    fence(&rig, StartupDisposition::Unresolved);
    assert_eq!(rig.set(1, value(1, 1)).await["result"], fenced_reply());
    no_hardware(&rig);
    rig.stop().await;
}

/// The fan writer (`fan_mutation`) refuses the same way.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn a_fenced_startup_refuses_fan_writes() {
    let rig = fan_rig_with(0, 0, 2);
    let writes = rig.port.state.lock().unwrap().writes;
    fence(&rig, StartupDisposition::Unresolved);
    let fan = rig.request(fan_request(1, Some(1), 3700)).await;
    assert_eq!(fan["result"], fenced_reply(), "{fan}");
    assert_eq!(rig.port.state.lock().unwrap().writes, writes);
    rig.stop().await;
}

/// The battery writer (`battery_mutation`) refuses the same way.
#[cfg(feature = "service-battery-policy-v1")]
#[tokio::test]
async fn a_fenced_startup_refuses_battery_writes() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    let raw = rig.port.state.lock().unwrap().battery_raw;
    fence(&rig, StartupDisposition::Unknown);
    let battery = rig
        .request(battery_request(
            1,
            "setBatteryPolicy",
            json!({"chargeLimitPercent":70}),
        ))
        .await;
    assert_eq!(battery["result"], fenced_reply(), "{battery}");
    assert_eq!(rig.port.state.lock().unwrap().battery_raw, raw);
    no_hardware(&rig);
    rig.stop().await;
}

/// The two predicates every native writer consults: `laptop_control_pause`
/// (battery, display brightness, keyboard owner, lifecycle triggers,
/// lighting, one-shot) and `write_pause` over it (battery, keyboard owner,
/// fans, lifecycle and request triggers, one-shot, thermal) give the
/// recovery message while fenced, and nothing when Clear. The one-shot
/// record's own pause, which its reconciliation and status keep, is not
/// the guardian's.
#[tokio::test]
async fn every_writer_predicate_pauses_with_the_recovery_message() {
    use crate::installed::readiness::thermal_mutation::write_pause;
    let rig = Rig::new(files_with(&json!({})));
    assert_eq!(rig.reader.laptop_control_pause(), None);
    assert_eq!(write_pause(&rig.reader, &rig.storage).unwrap(), None);
    fence(&rig, StartupDisposition::Unknown);
    assert_eq!(rig.reader.laptop_control_pause().as_deref(), Some(RECOVERY));
    assert_eq!(
        write_pause(&rig.reader, &rig.storage).unwrap().as_deref(),
        Some(RECOVERY)
    );
    assert_eq!(rig.reader.one_shot_control_pause(), None);
    rig.stop().await;
}

/// The owned cleanup lane's own fence (`ReadSource::mutate_cleanup_in`), on
/// its own: while fenced it refuses a non-fan permit before reading its
/// cleanup admission, as managed blocks the HyperBoost exit and the
/// driver-mode release, and lets a fan permit through to that admission,
/// as managed's owned fan handback has no recovery check. Neither sends.
#[tokio::test]
async fn a_fenced_startup_refuses_non_fan_cleanup_and_admits_the_fan_handback() {
    use crate::discovery::performance::mutation::Permit;
    use crate::installed::readiness::mailbox_read::CleanupScope;
    /// A cleanup permit that counts how often the lane reads its cleanup
    /// admission and authorizes nothing.
    struct Probe {
        fan: bool,
        reached: AtomicUsize,
    }
    impl Permit for Probe {
        fn authorize(&self) -> Option<ReadAdmission> {
            None
        }
        fn is_fan(&self) -> bool {
            self.fan
        }
        fn cleanup(&self) -> bool {
            self.reached.fetch_add(1, Ordering::AcqRel);
            true
        }
        fn resolve(
            &self,
            _: i32,
            _: crate::discovery::performance::ObservedPerformance,
            _: &AtomicBool,
        ) -> io::Result<Option<openblade_domain::thermal_mutation::Destination>> {
            Err(io::ErrorKind::PermissionDenied.into())
        }
        fn record(&self, _: openblade_domain::thermal_mutation::Progress) -> io::Result<()> {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }
    let rig = fan_rig_with(0, 0, 2);
    // A write activates the lane, so the fan permit reaches its admission;
    // an inactive lane would refuse it there too, and count nothing.
    let fan = rig.request(fan_request(1, Some(1), 3700)).await;
    assert_eq!(fan["result"]["status"], 1, "{fan}");
    fence(&rig, StartupDisposition::Unresolved);
    let sent = rig.port.state.lock().unwrap().sent.len();
    for fan in [false, true] {
        let probe = Arc::new(Probe {
            fan,
            reached: AtomicUsize::new(0),
        });
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        let result = rig
            .reader
            .mutate_cleanup_in(probe.clone(), CleanupScope::OwnedStop, deadline)
            .await;
        assert!(result.is_err(), "{fan}");
        assert_eq!(
            probe.reached.load(Ordering::Acquire),
            usize::from(fan),
            "{fan}"
        );
    }
    assert_eq!(rig.port.state.lock().unwrap().sent.len(), sent);
    rig.stop().await;
}

#[path = "fan_stop_automation.rs"]
mod automation;

/// The frames of the two modes, shared with the managed codec's test
/// (`IpcMessageCodecTests.FanStopModeFrames.cs`): the request it writes and
/// the reply it reads.
#[tokio::test]
async fn the_mode_frames_managed_writes_are_answered_in_the_shape_it_reads() {
    let frames: Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/fan-stop-mode-frames.json"
    ))
    .unwrap();
    let rig = Rig::new(files_with(&json!({})));
    rig.get().await;
    for frame in frames.as_array().unwrap() {
        let reply = exchange_as(&rig, &frame["request"], USER).await;
        let (length, body) = reply.split_at(4);
        assert_eq!(
            u32::from_le_bytes(length.try_into().unwrap()) as usize,
            body.len()
        );
        assert_eq!(
            serde_json::from_slice::<Value>(body).unwrap(),
            frame["reply"]
        );
    }
    no_hardware(&rig);
    rig.stop().await;
}
