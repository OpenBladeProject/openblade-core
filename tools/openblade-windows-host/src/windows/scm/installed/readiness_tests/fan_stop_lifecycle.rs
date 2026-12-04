//! Automatic Stop's lifecycle pause sites in the origin tick's
//! reconciliation (`Runtime::reconcile_lifecycle`): a resume boundary
//! pauses an armed Stop with `SessionChanged`, an expired application lease
//! with `ModeChanged`, and the console user's activation makes that pair
//! the owner, as managed's `ActivateUserAsync` does.
use super::*;

const OTHER: &str = "S-1-5-21-111-222-333-1002";

/// `applied_game` after its console user enabled automatic Stop, which arms
/// it.
async fn armed() -> Rig {
    let rig = applied_game().await;
    let request = json!({"operation": "setFanStopSettings", "version": 91, "requestId": "aaaaaaaa-bbbb-cccc-dddd-000000000090", "settings": {"automaticEnabled": true, "endMode": 1, "secondsBelowLimits": 3}});
    let reply = rig.request(request).await;
    assert_eq!(reply["result"]["message"], "Fan Stop settings saved.");
    assert_eq!(automation(&rig).await, (json!(1), json!(0)));
    rig
}

/// The console user's published (`automationState`,
/// `automationPauseReason`).
async fn automation(rig: &Rig) -> (Value, Value) {
    let status = &rig.get().await["status"]["fanStopStatus"];
    (
        status["automationState"].clone(),
        status["automationPauseReason"].clone(),
    )
}

/// Managed `AutomaticFanStopModeLifecycleAndPowerIncreasePauseEntry`
/// (lifecycle): a resume pauses an armed Stop at the next tick.
#[tokio::test]
async fn a_resume_boundary_pauses_an_armed_stop() {
    let rig = armed().await;
    suspend(&rig);
    tick(&rig).await;
    resume(&rig);
    tick(&rig).await;
    assert_eq!(automation(&rig).await, (json!(2), json!(3)));
    rig.stop().await;
}

/// Managed `ExpireApplicationContextAsync`: the lease's expiry is a mode
/// boundary.
#[tokio::test]
async fn an_expired_lease_pauses_an_armed_stop() {
    let rig = armed().await;
    tick(&rig).await;
    assert_eq!(automation(&rig).await, (json!(1), json!(0)));
    rig.runtime.expire_application_lease();
    tick(&rig).await;
    assert_eq!(automation(&rig).await, (json!(2), json!(2)));
    rig.stop().await;
}

/// A console user the tick activates becomes the owner: every other pair,
/// the previous owner included, sees the activation pause over its
/// eligibility.
#[tokio::test]
async fn the_console_user_s_activation_takes_the_eligibility() {
    let rig = armed().await;
    *rig.custody.current_sid.lock().unwrap() = OTHER.to_owned();
    // WTS_SESSION_LOGON.
    rig.custody.lifecycle.ingress(SESSION_CHANGE, 5);
    tick(&rig).await;
    assert_eq!(rig.runtime.owed_attempts(OTHER, 7), Some(0));
    let owner = rig.runtime.fan_stop_view_for_tests(OTHER, 7);
    let previous = rig.runtime.fan_stop_view_for_tests(SID, 7);
    assert_eq!(previous.generation(), owner.generation() + 1);
    rig.stop().await;
}

/// Managed `ReportApplicationContextAsync`: a report that changes the
/// active application profile is a mode boundary; a renewal is not.
#[tokio::test]
async fn a_changed_application_report_pauses_an_armed_stop() {
    let rig = armed().await;
    report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(automation(&rig).await, (json!(1), json!(0)));
    report(&rig, 3, Some(r"C:\Tools\Other.exe")).await;
    assert_eq!(automation(&rig).await, (json!(2), json!(2)));
    rig.stop().await;
}

/// Managed `UpdateProfilesAsync` (`activeApplicationIntentChanged`): a
/// save that changes the foreground application intent is a mode
/// boundary; a save that leaves it as it was is not.
#[tokio::test]
async fn a_profile_save_that_changes_the_foreground_intent_pauses_an_armed_stop() {
    let rig = armed().await;
    let unchanged = with_game_performance(&rig.files, 2);
    rig.request(update(2, &unchanged)).await;
    assert_eq!(automation(&rig).await, (json!(1), json!(0)));
    let changed = with_game_performance(&rig.files, 0);
    let saved = rig.request(update(3, &changed)).await;
    assert_eq!(saved["result"]["status"], 1, "{saved}");
    assert_eq!(automation(&rig).await, (json!(2), json!(2)));
    rig.stop().await;
}
