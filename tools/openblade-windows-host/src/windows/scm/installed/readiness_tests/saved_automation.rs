//! `activeApplicationProfileId`, `effectiveLaptopBehavior`,
//! `batteryPolicyOverride` and `batteryProtectionOverride` (managed
//! `ProfileAutomationState`), which the Tray shows and the Agents apply.
use super::*;

const GAME: &str = "11111111-2222-3333-4444-555555555555";

/// On battery, whose class every build publishes, so a profile applies.
fn rig() -> Rig {
    let files = MemoryFiles::default();
    files.profiles(1);
    let mut document = files.document("profiles.json");
    let profiles = &mut document["profiles"];
    profiles["battery"]["laptopBehavior"] = json!({
        "startupAnimationEnabled": true, "functionKeyPrimary": 1,
        "gamingModeEnabled": false, "gamingModeKeyPolicy": null
    });
    profiles["battery"]["batteryProtectionEnabled"] = json!(true);
    profiles["batteryPolicy"] = json!({"chargeLimitPercent": 80});
    profiles["applicationProfiles"][0]["overrides"]["battery"] = json!({"gamingModeEnabled": true});
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = Rig::new(files);
    rig.metadata.store(1, Ordering::Release);
    rig.port.state.lock().unwrap().actual = 0;
    rig
}
fn behavior(gaming: bool) -> Value {
    json!({
        "startupAnimationEnabled": true, "functionKeyPrimary": 1,
        "gamingModeEnabled": gaming, "gamingModeKeyPolicy": null, "isConfigured": true
    })
}
async fn published(rig: &Rig) -> Value {
    let source = rig.source.lock().await;
    let publications = source.publications().unwrap();
    let active = publications.borrow().active.clone();
    serde_json::to_value(active).unwrap()
}

#[tokio::test]
async fn the_active_application_and_its_laptop_behavior_are_published() {
    let rig = rig();
    rig.get().await;
    // The user's saved policy is projected from its first admitted step on.
    assert_eq!(rig.set(1, value(3, 0)).await["result"]["status"], 1);
    let status = rig.get().await["status"].clone();
    assert_eq!(status["activePowerSource"], 1);
    assert_eq!(status["activeApplicationProfileId"], Value::Null);
    assert_eq!(status["effectiveLaptopBehavior"], behavior(false));
    report_game(&rig).await;
    let status = rig.get().await["status"].clone();
    assert_eq!(status["activeApplicationProfileId"], GAME);
    assert_eq!(status["effectiveLaptopBehavior"], behavior(true));
    // The publication of a performance request, and of a fan one, keeps both.
    assert_eq!(rig.set(2, value(4, 0)).await["result"]["status"], 1);
    let status = published(&rig).await;
    assert_eq!(status["activeApplicationProfileId"], GAME);
    assert_eq!(status["effectiveLaptopBehavior"], behavior(true));
    #[cfg(feature = "service-fan-mutation-v2")]
    {
        rig.request(fan_request(3, Some(1), 3700)).await;
        let status = published(&rig).await;
        assert!(!status["fanOverride"].is_null(), "{status}");
        assert_eq!(status["activeApplicationProfileId"], GAME);
        assert_eq!(status["effectiveLaptopBehavior"], behavior(true));
    }
    // No profile applies at an unknown class, whichever application runs.
    rig.metadata.store(3, Ordering::Release);
    rig.port.state.lock().unwrap().windows_on_battery = Some(None);
    let status = rig.get().await["status"].clone();
    assert_eq!(status["activeApplicationProfileId"], GAME);
    assert_eq!(status["effectiveLaptopBehavior"]["isConfigured"], false);
    // Stop hands the fans that request applied back on a known source only.
    rig.metadata.store(1, Ordering::Release);
    rig.port.state.lock().unwrap().windows_on_battery = None;
    rig.stop().await;
}

#[cfg(feature = "service-battery-policy-v1")]
#[tokio::test]
async fn a_temporary_battery_setting_is_an_override_until_it_matches_the_profile() {
    let rig = rig();
    rig.get().await;
    for (n, operation, sent, limit, protection) in [
        (
            1,
            "setBatteryPolicy",
            json!({"chargeLimitPercent": 70}),
            json!({"chargeLimitPercent": 70}),
            Value::Null,
        ),
        (
            2,
            "setBatteryProtection",
            json!(false),
            json!({"chargeLimitPercent": 70}),
            json!(false),
        ),
        (
            3,
            "setBatteryPolicy",
            json!({"chargeLimitPercent": 80}),
            Value::Null,
            json!(false),
        ),
        (
            4,
            "setBatteryProtection",
            json!(true),
            Value::Null,
            Value::Null,
        ),
    ] {
        let reply = rig.request(battery_request(n, operation, sent)).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        let current = rig.get().await["status"].clone();
        assert_eq!(current["batteryPolicyOverride"], limit, "{n}");
        assert_eq!(current["batteryProtectionOverride"], protection, "{n}");
    }
    rig.stop().await;
}

/// The saved automation is the user's: managed hides the profiles, and native
/// these four members with them, from another caller.
#[tokio::test]
async fn another_users_status_carries_no_saved_automation() {
    let rig = rig();
    rig.get().await;
    rig.set(9, value(3, 0)).await;
    report_game(&rig).await;
    #[cfg(feature = "service-battery-policy-v1")]
    rig.request(battery_request(
        1,
        "setBatteryPolicy",
        json!({"chargeLimitPercent": 70}),
    ))
    .await;
    assert_eq!(
        rig.get().await["status"]["activeApplicationProfileId"],
        GAME
    );
    let publications = rig.source.lock().await.publications().unwrap();
    let publication = publications.borrow().clone();
    for view in [&publication.active, &publication.inactive] {
        let view = serde_json::to_value(view.project_private(Some("S-1-5-21-9"))).unwrap();
        for member in [
            "activeApplicationProfileId",
            "effectiveLaptopBehavior",
            "batteryPolicyOverride",
            "batteryProtectionOverride",
        ] {
            assert!(view[member].is_null(), "{member} {view}");
        }
    }
    rig.stop().await;
}
