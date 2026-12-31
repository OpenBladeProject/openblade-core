//! A saved configuration managed would quarantine, through the real framed
//! dispatcher: every request is refused with managed's text, stores nothing
//! and sends nothing, the files keep their bytes, and the status says that
//! the profiles it shows are defaults.
use super::*;

const REFUSED: &str = "OpenBlade preserved an unsupported or invalid configuration. Thermal settings are read-only until the service restarts with a valid configuration.";
const DEFAULTS_SHOWN: &str =
    "The saved profiles can't be read, so the profiles shown are OpenBlade's defaults.";
const RECORD: &str = "battery-configuration.commit.json.recovery-required";

/// The user's profiles, which are none of the defaults.
fn saved_profiles() -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles(2);
    files
}

fn edited(edit: impl FnOnce(&mut Value)) -> MemoryFiles {
    let files = saved_profiles();
    let mut document = files.document("profiles.json");
    edit(&mut document["profiles"]);
    files.put("profiles.json", document);
    files.commit_configuration();
    files
}

/// Configurations managed quarantines: ones its typed reader refuses, ones
/// the commit envelope refuses, and a transaction it could not finish.
fn refused_configurations() -> Vec<(&'static str, MemoryFiles)> {
    let custom = |gpu: Value| {
        edited(|profiles| {
            profiles["pluggedIn"]["customPerformance"] =
                json!({"cpu": 1, "gpu": gpu, "maximumFans": false, "gpuClockOffsets": null});
        })
    };
    let torn = saved_profiles();
    let mut document = torn.document("profiles.json");
    document["profiles"]["pluggedIn"]["performance"] = json!(1);
    torn.put("profiles.json", document);
    let recorded = saved_profiles();
    recorded.put(RECORD, json!({}));
    vec![
        ("a GPU level above Boost", custom(json!(4))),
        ("a GPU level by name", custom(json!("High"))),
        ("a GPU level as a quoted number", custom(json!("1"))),
        (
            "an unknown member",
            edited(|profiles| profiles["pluggedIn"]["unknown"] = json!(1)),
        ),
        ("a profile its marker does not commit", torn),
        ("an unfinished transaction", recorded),
    ]
}

fn bytes(files: &MemoryFiles) -> std::collections::BTreeMap<String, Vec<u8>> {
    files
        .bytes
        .lock()
        .unwrap()
        .iter()
        .map(|(name, bytes)| (name.clone(), bytes.clone()))
        .collect()
}

fn assert_refused(name: &str, reply: &Value) {
    assert_eq!(reply["result"]["status"], 2, "{name}: {reply}");
    assert_eq!(reply["result"]["message"], REFUSED, "{name}");
}

/// The status names the refusal first and shows managed's defaults.
fn assert_defaults(name: &str, status: &Value) {
    let message = status["message"].as_str().unwrap();
    assert!(
        message.starts_with(&format!("{REFUSED} {DEFAULTS_SHOWN}")),
        "{name}: {message}"
    );
    assert!(
        !message.contains("Saved private policy is unavailable"),
        "{name}: {message}"
    );
    assert_eq!(status["profiles"]["pluggedIn"]["performance"], 1, "{name}");
    assert_eq!(
        status["profiles"]["pluggedIn"]["customPerformance"]["gpu"], 2,
        "{name}"
    );
    assert_eq!(status["writesBlocked"], true, "{name}");
    #[cfg(feature = "service-profile-triggers-v1")]
    {
        assert_eq!(status["thermalConvergence"]["policy"], 1, "{name}: Strict");
        assert_eq!(
            status["thermalConvergence"]["reason"], 4,
            "{name}: quarantined"
        );
    }
}

#[tokio::test]
async fn a_refused_configuration_is_named_in_the_reply_and_the_status() {
    for (name, files) in refused_configurations() {
        let rig = Rig::new(files.clone());
        fresh_observe(&rig).await;
        let before = bytes(&files);

        assert_refused(name, &rig.set(1, value(2, 1)).await);

        assert_defaults(name, &rig.get().await["status"]);
        // Another user is told nothing of it.
        let other = rig
            .request_as(
                json!({"operation":"getStatus","version":95,"requestId":"bbbbbbbb-cccc-dddd-eeee-000000000098"}),
                USER,
                "S-1-5-21-9-9-9-1002",
            )
            .await;
        let message = other["status"]["message"].as_str().unwrap();
        assert!(!message.contains(DEFAULTS_SHOWN), "{name}: {message}");
        assert!(!message.contains(REFUSED), "{name}: {message}");
        assert_eq!(bytes(&files), before, "{name}: the files keep their bytes");
        assert_eq!(rig.port.state.lock().unwrap().writes, 0, "{name}");
        rig.stop().await;
    }
}

/// What refuses the write capture hides no refused configuration: the status
/// names it from the first one on, beside the saved overrides and in place of
/// the text that says saved settings are shown.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn a_refused_configuration_is_named_where_no_write_is_admitted() {
    let admitted = [None];
    let every = saved_view::EVERY.into_iter().map(Some);
    for refusal in admitted.into_iter().chain(every) {
        for (name, files) in refused_configurations() {
            let name = &format!("{name}, {refusal:?}");
            files.put(
                "manual-overrides.json",
                json!({"schemaVersion":11,"overrides":{"performance":3,"fans":null,"lighting":null,
                    "customPerformance":null,"fanControl":null,"gpuClockTuning":null}}),
            );
            let before = bytes(&files);
            let rig = Rig::new(files.clone());
            rig.runtime.read_console(|| Some((SID.to_owned(), 7)));
            if let Some(refusal) = refusal {
                refusal.enter(&rig);
            }
            let status = rig.get().await["status"].clone();
            assert_defaults(name, &status);
            assert_eq!(status["performanceOverride"]["value"], 3, "{name}");
            let battery = &status["desiredState"]["battery"];
            assert_eq!(
                battery["configuredPolicy"]["chargeLimitPercent"], 80,
                "{name}"
            );
            let message = status["message"].as_str().unwrap();
            assert!(!message.contains("Saved settings are shown"), "{message}");
            assert_eq!(bytes(&files), before, "{name}");
            assert_eq!(rig.port.state.lock().unwrap().writes, 0, "{name}");
            rig.stop().await;
        }
    }
}

/// Every other request that reads the saved configuration is refused alike.
#[tokio::test]
async fn no_request_writes_beside_a_refused_configuration() {
    let id = |n: usize| format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}");
    #[allow(unused_mut)]
    let mut requests: Vec<Value> = vec![json!({"operation":"setPerformanceOverride","value":null})];
    #[cfg(feature = "service-fan-mutation-v2")]
    requests.push(fan_request(1, Some(1), 3700));
    #[cfg(feature = "service-profiles-v1")]
    {
        requests.push(json!({"operation":"updateProfiles","profiles":saved_profiles().document("profiles.json")["profiles"]}));
        requests.push(json!({"operation":"setThermalControlPolicy","policy":1}));
    }
    #[cfg(feature = "service-thermal-convergence-v1")]
    requests.push(json!({"operation":"reapplyChangedSettings"}));
    #[cfg(feature = "service-firmware-override-v1")]
    requests.push(json!({"operation":"setFirmwareCompatibilityOverride","enabled":true}));
    #[cfg(feature = "service-lighting-v1")]
    requests.push(json!({"operation":"setLightingOverride","value":null}));
    #[cfg(feature = "service-battery-policy-v1")]
    requests.push(battery_request(
        1,
        "setBatteryPolicy",
        json!({"chargeLimitPercent":70}),
    ));
    #[cfg(feature = "service-fan-stop-v1")]
    requests.push(json!({"operation":"setBatterySaverFanStop","enabled":true}));
    let (_, files) = refused_configurations().swap_remove(0);
    let rig = Rig::new(files.clone());
    fresh_observe(&rig).await;
    let before = bytes(&files);
    for (n, mut request) in requests.into_iter().enumerate() {
        request["version"] = json!(95);
        request["requestId"] = json!(id(n + 1));
        let name = request["operation"].as_str().unwrap().to_owned();
        assert_refused(&name, &rig.request(request).await);
        assert_defaults(&name, &rig.get().await["status"]);
    }
    assert_eq!(bytes(&files), before);
    assert_eq!(rig.port.state.lock().unwrap().writes, 0);
    rig.stop().await;
}

/// Managed loads the overrides apart from the profiles, so a saved one still
/// shows beside the defaults. One that cannot be read leaves the refusal.
#[tokio::test]
async fn a_saved_override_shows_beside_the_defaults() {
    let saved = saved_profiles();
    let rig = Rig::new(saved.clone());
    fresh_observe(&rig).await;
    assert_eq!(rig.set(1, value(2, 1)).await["result"]["status"], 1);
    rig.stop().await;
    for (overrides, shown) in [
        (saved.document("manual-overrides.json"), json!(2)),
        (json!({"schemaVersion": 99}), Value::Null),
    ] {
        let (name, files) = refused_configurations().swap_remove(0);
        files.put("manual-overrides.json", overrides);
        let before = bytes(&files);
        let rig = Rig::new(files.clone());
        fresh_observe(&rig).await;

        assert_refused(name, &rig.set(1, value(0, 1)).await);

        let status = rig.get().await["status"].clone();
        assert_defaults(name, &status);
        assert_eq!(status["performanceOverride"]["value"], shown, "{status}");
        assert_eq!(bytes(&files), before);
        rig.stop().await;
    }
}

/// Where no write is admitted, as in low power, the owner's status still says
/// so and another user's does not.
#[cfg(all(
    feature = "service-fan-stop-v1",
    feature = "service-profile-triggers-v1"
))]
#[tokio::test]
async fn a_status_without_a_write_capture_names_the_refusal_to_its_owner() {
    let (name, files) = refused_configurations().swap_remove(0);
    let rig = Rig::new(files);
    fresh_observe(&rig).await;
    assert_refused(name, &rig.set(1, value(2, 1)).await);
    // An admission lost at any check of the status, and one refused before it.
    for lost in 1..=6 {
        rig.custody.refuse_at.store(lost, Ordering::Release);
        let own = rig.get().await["status"]["message"].clone();
        assert!(
            own.as_str().unwrap().contains(DEFAULTS_SHOWN),
            "{lost}: {own}"
        );
        rig.custody.refuse_at.store(0, Ordering::Release);
        rig.custody.fresh_refuse.store(false, Ordering::Release);
    }
    rig.custody.write_denied.store(true, Ordering::Release);

    let own = rig.get().await["status"]["message"].clone();
    assert!(own.as_str().unwrap().contains(DEFAULTS_SHOWN), "{own}");
    let other = rig
        .request_as(
            json!({"operation":"getStatus","version":95,"requestId":"bbbbbbbb-cccc-dddd-eeee-000000000098"}),
            USER,
            "S-1-5-21-9-9-9-1002",
        )
        .await;
    let message = other["status"]["message"].as_str().unwrap();
    assert!(!message.contains(REFUSED), "{message}");
    rig.stop().await;
}

/// Managed reads a quarantined configuration again only at a restart or a
/// user switch, so a file repaired meanwhile stays refused until then.
#[tokio::test]
async fn a_repaired_configuration_is_read_after_a_restart() {
    let (name, files) = refused_configurations().swap_remove(0);
    let rig = Rig::new(files.clone());
    fresh_observe(&rig).await;
    assert_refused(name, &rig.set(1, value(2, 1)).await);

    files.profiles(2);

    assert_refused(name, &rig.set(2, value(2, 1)).await);
    assert_defaults(name, &rig.get().await["status"]);
    rig.stop().await;

    let rig = Rig::restarted(files);
    fresh_observe(&rig).await;
    let reply = rig.set(3, value(0, 1)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let status = rig.get().await["status"].clone();
    assert_eq!(status["profiles"]["pluggedIn"]["performance"], 2);
    assert!(!status["message"].as_str().unwrap().contains(REFUSED));
    rig.stop().await;
}

/// Replaces the saved profiles as another writer would, with ones managed
/// refuses.
fn damage(files: &MemoryFiles) -> &'static str {
    let (name, damaged) = refused_configurations().swap_remove(0);
    for name in ["profiles.json", "battery-configuration.commit.json"] {
        files.put(name, damaged.document(name));
    }
    name
}

/// Another writer damages the profiles while the Service runs: the status
/// says so at its next read, and the next request is refused with the same
/// words.
#[tokio::test]
async fn a_configuration_damaged_while_running_reads_as_refused() {
    let files = saved_profiles();
    let rig = Rig::new(files.clone());
    fresh_observe(&rig).await;
    assert_eq!(rig.set(1, value(0, 1)).await["result"]["status"], 1);
    // A battery request's own projection reads the same store.
    #[cfg(feature = "service-battery-policy-v1")]
    {
        let limit = battery_request(5, "setBatteryPolicy", json!({"chargeLimitPercent":70}));
        let limit = rig.request(limit).await;
        assert_ne!(limit["result"]["status"], 2, "{limit}");
    }
    let name = damage(&files);
    let before = bytes(&files);
    let writes = rig.port.state.lock().unwrap().writes;

    let damaged = rig.get().await["status"].clone();
    assert_refused(name, &rig.set(2, value(2, 1)).await);

    for status in [damaged, rig.get().await["status"].clone()] {
        assert_defaults(name, &status);
        assert_eq!(status["performanceOverride"]["value"], 0, "{status}");
    }
    assert_eq!(bytes(&files), before);
    assert_eq!(rig.port.state.lock().unwrap().writes, writes);
    // Beside a controller, where the status takes the saved settings.
    #[cfg(feature = "service-profile-triggers-v1")]
    {
        rig.custody.controller.store(true, Ordering::Release);
        let status = rig.get().await["status"].clone();
        assert_defaults(name, &status);
        assert_eq!(status["performanceOverride"]["value"], 0, "{status}");
        rig.custody.controller.store(false, Ordering::Release);
    }

    files.profiles(2);
    let repaired = rig.get().await["status"].clone();
    assert_eq!(repaired["profiles"]["pluggedIn"]["performance"], 2);
    assert!(!repaired["message"].as_str().unwrap().contains(REFUSED));
    rig.stop().await;
}

/// The same after a fan request, whose own projection the status keeps. The
/// owned manual fans still go back to Automatic at Stop.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn a_configuration_damaged_after_a_fan_request_reads_as_refused() {
    let files = saved_profiles();
    let rig = fan_rig_files(0, 0, files.clone());
    fresh_observe(&rig).await;
    let fans = rig.request(fan_request(1, Some(1), 3700)).await;
    assert_eq!(fans["result"]["status"], 1, "{fans}");
    let name = damage(&files);
    let before = bytes(&files);
    let writes = rig.port.state.lock().unwrap().writes;

    let damaged = rig.get().await["status"].clone();
    assert_refused(name, &rig.request(fan_request(2, Some(1), 3900)).await);

    for status in [damaged, rig.get().await["status"].clone()] {
        assert_defaults(name, &status);
        assert_eq!(status["fanOverride"]["value"], 1, "{status}");
    }
    assert_eq!(bytes(&files), before);
    let port = rig.port.clone();
    assert_eq!(port.state.lock().unwrap().writes, writes);
    assert_eq!(port.state.lock().unwrap().fans, [1; 2]);
    rig.stop().await;
    assert_eq!(port.state.lock().unwrap().fans, [0; 2]);
}
