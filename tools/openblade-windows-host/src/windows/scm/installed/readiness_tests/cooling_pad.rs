//! The cooling pad through the framed dispatcher and the laptop's own
//! lifecycle: a model pad on its real thread beside the fake laptop.
use super::*;
use crate::{
    cooling_pad::{
        mirror::Tap,
        pad_model::{Disk, Handle},
    },
    installed::readiness::cooling_pad::tests::{World, composed, held},
};
use openblade_domain::low_power_gate::Transition;
use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT;

const SUSPEND: u32 = 4;
const APPLIED: i64 = 1;

struct Padded {
    rig: Rig,
    world: World,
    pad: Handle,
    disk: Disk,
}

async fn padded() -> Padded {
    let rig = Rig::new(MemoryFiles::default());
    // The status the pad's writes are checked against.
    rig.get().await;
    let world = World::new(SID, USER.session);
    world.script().origin = rig.origin.clone();
    let (pad, disk) = (Handle::default(), Disk::default());
    let composed = composed(&world, &pad, &disk, Tap::default());
    rig.runtime
        .compose_cooling_pad(composed, &MailboxSource::Reader(rig.reader.clone()));
    let battery = rig.active().await.on_battery();
    world.script().battery = Some(battery);
    Padded {
        rig,
        world,
        pad,
        disk,
    }
}

/// Whether `status` shows OpenBlade in control of the pad.
fn active(status: &Snapshot) -> bool {
    serde_json::to_value(status).unwrap()["coolingPad"]["active"] == true
}

impl Rig {
    async fn active(&self) -> Snapshot {
        let publications = self.source.lock().await.publications().unwrap();
        publications.borrow().active.clone()
    }
}

fn request(operation: &str, members: Value) -> Value {
    let mut request = members;
    request["operation"] = json!(operation);
    request["version"] = json!(crate::service_status::PROTOCOL_VERSION);
    request["requestId"] = json!("aaaaaaaa-bbbb-cccc-dddd-0000000000aa");
    request
}

fn fixed(rpm: i32) -> Value {
    request(
        "setCoolingPadSettings",
        json!({"settings": {"fanMode": 2, "fixedRpm": rpm}}),
    )
}

fn read() -> Value {
    request("readCoolingPadStatus", json!({}))
}

#[tokio::test]
async fn only_the_active_interactive_session_reaches_the_pad() {
    let bench = padded().await;
    let elsewhere = Caller { session: 8, ..USER };
    for caller in [SYSTEM, elsewhere] {
        for request in [fixed(900), read()] {
            let reply = bench.rig.request_as(request, caller, SID).await;
            assert_eq!(
                reply["error"],
                "Cooling pad control requires the active local interactive Windows session.",
                "{reply}"
            );
        }
    }
    assert_eq!(bench.pad.pad().commands, 0);
    // The console user the pad reads itself is another one: no write.
    bench.world.script().user = Some(("S-1-5-21-111-222-333-1002".into(), USER.session));
    let reply = bench.rig.request(fixed(900)).await;
    assert_ne!(reply["result"]["status"], APPLIED, "{reply}");
    assert!(bench.pad.pad().writes.is_empty());
    bench.rig.stop().await;
}

#[tokio::test]
async fn a_service_without_a_pad_says_so() {
    let rig = Rig::new(MemoryFiles::default());
    let reply = rig.request(read()).await;
    assert_eq!(
        reply["error"], "Cooling pad control is unavailable in this Service.",
        "{reply}"
    );
    rig.stop().await;
}

/// The pad's operations change the pad and the published member, and never
/// the laptop. Stop hands the pad back.
#[tokio::test]
async fn an_operation_is_published_and_stop_hands_the_pad_back() {
    let bench = padded().await;
    let laptop = bench.rig.port.state.lock().unwrap().writes;
    let first = bench.rig.request(read()).await;
    assert_eq!(first["status"]["coolingPad"]["active"], false, "{first}");
    assert_eq!(first["status"]["coolingPad"]["experimental"], true);
    let reply = bench.rig.request(fixed(900)).await;
    assert_eq!(reply["result"]["status"], APPLIED, "{reply}");
    let shown = bench.rig.request(read()).await;
    let pad = &shown["status"]["coolingPad"];
    assert_eq!(pad["active"], true, "{shown}");
    assert_eq!(pad["requested"]["fixedRpm"], 900);
    assert!(shown["status"]["revision"].as_i64() > first["status"]["revision"].as_i64());
    // Every later status carries it, whoever published that one.
    let status = bench.rig.get().await;
    assert_eq!(&status["status"]["coolingPad"], pad);
    assert_eq!(bench.rig.port.state.lock().unwrap().writes, laptop);
    bench.rig.stop().await;
    assert!(bench.disk.ownership().is_none());
    assert_eq!(bench.rig.port.state.lock().unwrap().writes, laptop);
}

/// Reads the pad and leaves its thread in that read until the sender is
/// dropped. The connection has gone.
async fn hold(bench: &Padded) -> std::sync::mpsc::Sender<()> {
    let held = held(&bench.pad);
    tokio::select! {
        reply = bench.rig.request(read()) => panic!("the pad answered: {reply}"),
        release = held.entered() => release,
    }
}

/// A pad thread that does not end takes nothing from the laptop's Stop: the
/// reader retires at once, the drain succeeds within its bound, and the origin
/// the pad's handback needs is revoked last.
#[tokio::test]
async fn a_held_pad_thread_leaves_the_laptops_stop_alone() {
    use crate::installed::readiness::SOURCE_DRAIN_TIMEOUT;
    keep_real_clock();
    let bench = padded().await;
    let rig = &bench.rig;
    rig.request(fixed(900)).await;
    let release = hold(&bench).await;
    let began = tokio::time::Instant::now();
    let drain = async {
        let mut source = rig.source.lock().await;
        source.drain_by(began + SOURCE_DRAIN_TIMEOUT).await
    };
    let retired = async {
        while !rig.custody.retired.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(!rig.custody.origin_revoked.load(Ordering::Acquire));
        began.elapsed()
    };
    let (drained, retired) = tokio::join!(drain, retired);
    drained.unwrap();
    // The pad's own wait is two seconds from the start.
    assert!(retired < Duration::from_secs(2), "{retired:?}");
    assert!(began.elapsed() < SOURCE_DRAIN_TIMEOUT);
    assert!(rig.custody.origin_revoked.load(Ordering::Acquire));
    rig.source.lock().await.confirm_drained().unwrap();
    drop(release);
}

/// A pad that does not answer holds up its own request only.
#[tokio::test]
async fn a_held_pad_thread_leaves_the_laptops_requests_served() {
    let bench = padded().await;
    let rig = &bench.rig;
    let release = hold(&bench).await;
    let laptop = async {
        assert_eq!(rig.get().await["success"], true);
        rig.set(1, value(1, 1)).await
    };
    let reply = tokio::select! {
        reply = rig.request(fixed(900)) => panic!("the pad answered: {reply}"),
        reply = laptop => reply,
    };
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    drop(release);
    rig.stop().await;
}

/// A read the pad did not finish is no read: the published status is not
/// handed out as one.
#[tokio::test]
async fn a_read_without_an_answer_fails() {
    let bench = padded().await;
    let release = hold(&bench).await;
    let reply = bench.rig.request(read()).await;
    assert_eq!(reply["success"], false, "{reply}");
    assert_eq!(reply["error"], "Cooling pad control is busy. Try again.");
    drop(release);
    bench.rig.stop().await;
}

/// A Stop that no longer owns its cleanup writes nothing to the pad and
/// keeps the record for the next start.
#[tokio::test]
async fn a_stop_without_the_right_to_write_keeps_the_record() {
    let bench = padded().await;
    bench.rig.request(fixed(900)).await;
    let writes = bench.pad.pad().writes.len();
    let lost = Arc::new(crate::origin_lifetime::Lifetime::default());
    lost.lose_trust();
    bench.world.script().origin = lost;
    bench.rig.stop().await;
    assert_eq!(bench.pad.pad().writes.len(), writes);
    assert!(bench.disk.ownership().is_some());
}

#[tokio::test]
async fn the_low_power_preparation_hands_the_pad_back() {
    let bench = padded().await;
    let rig = &bench.rig;
    rig.request(fixed(900)).await;
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    rig.custody
        .lifecycle
        .ingress(SERVICE_CONTROL_POWEREVENT, SUSPEND);
    let transition = rig.custody.lifecycle.low_power().unwrap();
    assert!(transition.suspending());
    bench.world.script().low_power = Some(Transition { ..transition });
    rig.runtime
        .prepare_for_low_power(&MailboxSource::Reader(rig.reader.clone()))
        .await
        .unwrap();
    assert!(bench.disk.ownership().is_none());
    rig.stop().await;
}

/// The loop is the source's, taken once as connections are served.
#[tokio::test]
async fn the_loop_runs_beside_the_source() {
    let bench = padded().await;
    bench.rig.request(fixed(900)).await;
    let port = bench.rig.source.lock().await.cooling_pad().unwrap();
    // Changed elsewhere: control pauses, and the status says so.
    bench.pad.pad().fans[1] = [1, 40];
    let ended = async {
        while active(&bench.rig.active().await) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        result = port.run() => panic!("the loop ended: {result:?}"),
        done = tokio::time::timeout(HANG_GUARD, ended) => done.unwrap(),
    }
    bench.rig.stop().await;
}

/// The retained policy binds the profile of the user's store to the status.
#[tokio::test]
async fn the_status_carries_the_users_pad_policy() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    // No request has read the user's store yet.
    rig.get().await;
    assert!(rig.active().await.cooling_pad_policy(SID).is_none());
    let policy = request("setThermalControlPolicy", json!({"policy": 0}));
    let reply = rig.request(policy).await;
    assert_eq!(reply["success"], true, "{reply}");
    rig.get().await;
    let policy = rig.active().await.cooling_pad_policy(SID).unwrap();
    assert!(policy.restore);
    // No read has verified the laptop yet, so the unnamed power names no profile.
    assert_eq!(policy.profile, None);
    thermal_policy::observed(&rig, 1).await;
    let policy = rig.active().await.cooling_pad_policy(SID).unwrap();
    let plugged_in = openblade_domain::profile_set::PowerSource::PluggedIn;
    assert_eq!(policy.profile, Some((plugged_in, None)));
    thermal_policy::on_battery(&rig, 3);
    thermal_policy::observed(&rig, 2).await;
    let policy = rig.active().await.cooling_pad_policy(SID).unwrap();
    let battery = openblade_domain::profile_set::PowerSource::Battery;
    assert_eq!(policy.profile, Some((battery, None)));
    rig.stop().await;
}

/// The active application's pad settings win over the power profile's, and
/// an application without its own, or with settings that are not valid, leaves
/// the power profile's.
#[tokio::test]
async fn the_active_profile_names_its_pad_settings() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let mut document = files.document("profiles.json");
    let profiles = &mut document["profiles"];
    profiles["battery"]["coolingPad"] = json!({"fanMode": 2, "fixedRpm": 900});
    let game = profiles["applicationProfiles"][0].clone();
    profiles["applicationProfiles"][0]["overrides"] =
        json!({"battery": {"coolingPad": {"fanMode": 2, "fixedRpm": 1500}}});
    for (id, name, overrides) in [
        ("666666666666", "Other", json!({"performance": 0})),
        (
            "777777777777",
            "Wrong",
            json!({"coolingPad": {"fanMode": 2, "fixedRpm": 1}}),
        ),
    ] {
        let mut application = game.clone();
        application["id"] = json!(format!("11111111-2222-3333-4444-{id}"));
        application["name"] = json!(name);
        application["executablePath"] = json!(format!(r"C:\Tools\{name}.exe"));
        application["overrides"] = json!({"battery": overrides});
        profiles["applicationProfiles"]
            .as_array_mut()
            .unwrap()
            .push(application);
    }
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = Rig::new(files);
    rig.get().await;
    let policy = request("setThermalControlPolicy", json!({"policy": 0}));
    assert_eq!(rig.request(policy).await["success"], true);
    thermal_policy::on_battery(&rig, 3);
    thermal_policy::observed(&rig, 2).await;
    for (sequence, path, rpm) in [
        (1, None, 900),
        (2, Some(r"C:\Games\Game.exe"), 1500),
        (3, Some(r"C:\Tools\Other.exe"), 900),
        (4, Some(r"C:\Tools\Wrong.exe"), 900),
    ] {
        let report = json!({"instanceId": "cccccccc-bbbb-cccc-dddd-000000000003", "sequence": sequence, "executablePath": path});
        rig.request(request("reportApplicationContext", report))
            .await;
        rig.get().await;
        let policy = rig.active().await.cooling_pad_policy(SID).unwrap();
        let (_, settings) = policy.profile.unwrap();
        assert_eq!(settings.unwrap().fixed_rpm, rpm, "{path:?}");
    }
    rig.stop().await;
}

/// A charger Windows cannot name moves the pad to the plugged-in settings, the
/// active application's first. A build that classifies the adapter covers its
/// own unnamed charger in `power_class`.
#[cfg(not(feature = "service-power-observation-v1"))]
#[tokio::test]
async fn an_unnamed_charger_takes_the_plugged_in_pad_settings() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let mut document = files.document("profiles.json");
    let profiles = &mut document["profiles"];
    profiles["pluggedIn"]["coolingPad"] = json!({"fanMode": 2, "fixedRpm": 900});
    profiles["battery"]["coolingPad"] = json!({"fanMode": 2, "fixedRpm": 1200});
    profiles["applicationProfiles"][0]["overrides"] =
        json!({"pluggedIn": {"coolingPad": {"fanMode": 2, "fixedRpm": 1500}}});
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = Rig::new(files);
    rig.get().await;
    let policy = request("setThermalControlPolicy", json!({"policy": 0}));
    assert_eq!(rig.request(policy).await["success"], true);
    for (sequence, path, rpm) in [(1, None, 900), (2, Some(r"C:\Games\Game.exe"), 1500)] {
        let report = json!({"instanceId": "cccccccc-bbbb-cccc-dddd-000000000004", "sequence": sequence, "executablePath": path});
        rig.request(request("reportApplicationContext", report))
            .await;
        rig.get().await;
        let status = rig.active().await;
        assert_eq!(status.thermal_power_source(), 3);
        let (source, settings) = status.cooling_pad_policy(SID).unwrap().profile.unwrap();
        assert_eq!(
            source,
            openblade_domain::profile_set::PowerSource::PluggedIn
        );
        assert_eq!(settings.unwrap().fixed_rpm, rpm, "{path:?}");
    }
    rig.stop().await;
}

/// A fan request's own publication keeps the profile it resolved, so the pad
/// does not fall back to its saved settings until the next status read.
#[tokio::test]
async fn a_fan_request_publishes_the_pad_profile() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let mut document = files.document("profiles.json");
    document["profiles"]["battery"]["coolingPad"] = json!({"fanMode": 2, "fixedRpm": 900});
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = fan_rig_files(6, 0, files);
    thermal_policy::on_battery(&rig, 6);
    rig.get().await;
    let reply = rig.request(fan_request(1, Some(0), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let policy = rig.active().await.cooling_pad_policy(SID).unwrap();
    let (_, settings) = policy.profile.unwrap();
    assert_eq!(settings.unwrap().fixed_rpm, 900);
    rig.stop().await;
}

/// Entries managed refuses: one that is no settings, and settings out of
/// range, that manage nothing or that let applications ask for cooling.
fn refused_entries() -> [Value; 5] {
    [
        json!({"fanMode": 99}),
        json!({"fanMode": 2, "fixedRpm": 1}),
        json!({"fanMode": 2, "fixedRpm": 900, "brightnessPercent": 1000}),
        json!({"fanMode": 0, "lightingMode": 0}),
        json!({"fanMode": 2, "fixedRpm": 900, "allowDemandApi": true}),
    ]
}

/// A saved entry that managed refuses is no entry: the laptop's request is
/// served and the pad follows no profile. It is recorded once.
#[tokio::test]
async fn an_invalid_pad_entry_fails_no_laptop_request() {
    for entry in refused_entries() {
        let files = MemoryFiles::default();
        files.profiles(1);
        let mut document = files.document("profiles.json");
        document["profiles"]["battery"]["coolingPad"] = entry.clone();
        files.put("profiles.json", document);
        files.commit_configuration();
        let rig = fan_rig_files(6, 0, files);
        let world = World::new(SID, USER.session);
        let composed = composed(&world, &Handle::default(), &Disk::default(), Tap::default());
        rig.runtime
            .compose_cooling_pad(composed, &MailboxSource::Reader(rig.reader.clone()));
        thermal_policy::on_battery(&rig, 6);
        rig.get().await;
        for (request, rpm) in [(1, 3700), (2, 3800)] {
            let reply = rig.request(fan_request(request, Some(0), rpm)).await;
            assert_eq!(reply["result"]["status"], 1, "{reply}");
            rig.get().await;
            let policy = rig.active().await.cooling_pad_policy(SID).unwrap();
            let battery = openblade_domain::profile_set::PowerSource::Battery;
            assert_eq!(policy.profile, Some((battery, None)), "{entry}");
        }
        #[cfg(feature = "service-diagnostics-export-v1")]
        {
            let refused = crate::installed::readiness::cooling_pad::PROFILE_REFUSED;
            let results = rig.runtime.diagnostic_history().snapshot().unwrap().results;
            let recorded = results
                .iter()
                .filter(|result| result.detail.as_deref() == Some(refused));
            assert_eq!(recorded.count(), 1, "{entry}");
        }
        rig.stop().await;
    }
}

/// The app refuses a whole status for an entry it cannot read, and for an
/// application that sets nothing. The status leaves both out, keeps what is
/// valid, and the files stay as they are.
#[tokio::test]
async fn the_status_leaves_out_a_pad_entry_the_app_refuses() {
    let valid = json!({"fanMode": 2, "fixedRpm": 900});
    for entry in refused_entries() {
        let files = MemoryFiles::default();
        files.profiles(1);
        let mut document = files.document("profiles.json");
        let profiles = &mut document["profiles"];
        profiles["pluggedIn"]["coolingPad"] = valid.clone();
        profiles["battery"]["coolingPad"] = entry.clone();
        profiles["usbC"]["coolingPad"] = Value::Null;
        let mut only = profiles["applicationProfiles"][0].clone();
        let unset = json!({
            "refreshRateKey": null, "hdrEnabled": null, "colorProfileKey": null, "isConfigured": false,
        });
        profiles["applicationProfiles"][0]["overrides"] = json!({
            "pluggedIn": {"coolingPad": valid},
            "battery": {"coolingPad": entry, "display": unset, "isConfigured": true},
            "usbC": {"coolingPad": entry, "performance": 1},
        });
        only["id"] = json!("11111111-2222-3333-4444-666666666666");
        only["name"] = json!("Only");
        only["executablePath"] = json!(r"C:\Tools\Only.exe");
        only["overrides"] = json!({"pluggedIn": null, "battery": {"coolingPad": entry}});
        profiles["applicationProfiles"]
            .as_array_mut()
            .unwrap()
            .push(only);
        files.put("profiles.json", document.clone());
        files.commit_configuration();
        let rig = fan_rig_files(6, 0, files.clone());
        thermal_policy::on_battery(&rig, 6);
        rig.get().await;
        let reply = rig.request(fan_request(1, Some(0), 3700)).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        // As the request published it, and as the next read does.
        let published = serde_json::to_value(rig.active().await).unwrap();
        for status in [&published, &rig.get().await["status"]] {
            let shown = &status["profiles"];
            assert_eq!(shown["pluggedIn"]["coolingPad"], valid);
            assert!(shown["battery"].get("coolingPad").is_none(), "{shown}");
            assert_eq!(shown["usbC"]["coolingPad"], Value::Null);
            let applications = shown["applicationProfiles"].as_array().unwrap();
            assert_eq!(applications.len(), 1, "{shown}");
            assert_eq!(
                applications[0]["overrides"],
                json!({
                    "pluggedIn": {"coolingPad": valid},
                    "battery": null,
                    "usbC": {"performance": 1},
                })
            );
        }
        assert_eq!(files.document("profiles.json"), document);
        rig.stop().await;
    }
}

/// The pad mirrors the frames the renderer wrote, and nothing once it ended.
#[tokio::test]
async fn the_mirror_shows_the_renderers_own_frames() {
    let rig = Rig::new(MemoryFiles::default());
    let mirror = rig.runtime.mirror_tap();
    assert!(mirror.latest().is_none());
    rig.start_static_renderer().await;
    let frame = mirror.latest().unwrap();
    // The keyboard's columns 2 and 3 have no holes in this layout.
    assert_eq!(frame.colors[2], [200, 10, 5]);
    let payload = format!(
        r#"{{"operation":"setLightingOverride","version":95,"requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000002","value":{{"value":{},"lifetime":1}}}}"#,
        lighting_override::OFF
    );
    let off = rig
        .request_payload("setLightingOverride", payload.into_bytes(), USER, SID)
        .await;
    assert_eq!(off["result"]["status"], 1, "{off}");
    assert!(mirror.latest().is_none());
    rig.stop().await;
}
