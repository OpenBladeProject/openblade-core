//! Automatic Stop's lifecycle pause sites in the origin tick's
//! reconciliation (`Runtime::reconcile_lifecycle`): a resume boundary or a
//! gap only a sleep explains pauses an armed Stop with `SessionChanged`, an
//! expired application lease with `ModeChanged`, and the console user's
//! activation makes that pair the owner, as managed's `ActivateUserAsync`
//! does. A reconciliation's own steps change no mode.
use super::*;

const OTHER: &str = "S-1-5-21-111-222-333-1002";
const SAVED: &str = "Fan Stop settings saved.";
const PAUSED_BY_BOUNDARY: &str =
    "Fan Stop settings saved; Automatic Stop remains paused after a concurrent control boundary.";

fn settings(n: u8, enabled: bool) -> Value {
    json!({"operation": "setFanStopSettings", "version": 92, "requestId": format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}"), "settings": {"automaticEnabled": enabled, "endMode": 1, "secondsBelowLimits": 3}})
}

/// `applied_game` after its console user enabled automatic Stop, which arms
/// it.
async fn armed() -> Rig {
    let rig = applied_game().await;
    let reply = rig.request(settings(90, true)).await;
    assert_eq!(reply["result"]["message"], SAVED);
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

/// Managed `BeginResumeValidationAsync` pauses at the power event's ingress,
/// without the operation gate: an enable that waits for the gate while the
/// laptop suspends and resumes saves but cannot arm over that boundary, and
/// the tick that later takes the gate does not pause again.
#[tokio::test]
async fn a_resume_boundary_while_an_enable_waits_keeps_it_from_arming() {
    let rig = armed().await;
    let reply = rig.request(settings(91, false)).await;
    assert_eq!(reply["result"]["message"], SAVED);
    let entered = rig.entered.get();
    let held = rig.runtime.hold_mutation_gate();
    let enable = rig.request(settings(92, true));
    tokio::pin!(enable);
    rig.waiting(enable.as_mut(), entered + 1).await;
    suspend(&rig);
    tick(&rig).await;
    resume(&rig);
    tick(&rig).await;
    drop(held);
    let reply = enable.await;
    assert_eq!(
        reply["result"],
        json!({"status": 0, "message": PAUSED_BY_BOUNDARY})
    );
    let paused = automation(&rig).await;
    assert_eq!(paused.0, json!(2));
    tick(&rig).await;
    assert_eq!(automation(&rig).await, paused);
    let resumed = rig.runtime.fan_stop_view_for_tests(SID, 7).generation();
    tick(&rig).await;
    assert_eq!(
        rig.runtime.fan_stop_view_for_tests(SID, 7).generation(),
        resumed
    );
    rig.stop().await;
}

/// A gap in the ticks only a sleep explains is managed's resume boundary
/// too (`BeginResumeValidationAsync`, after a sleep without a suspend
/// notice): it pauses an armed Stop, and a stall short of it does not.
#[tokio::test]
async fn a_gap_only_a_sleep_explains_pauses_an_armed_stop() {
    let gap = crate::installed::readiness::thermal_mutation::Runtime::lifecycle_sleep_gap();
    let rig = armed().await;
    tick(&rig).await;
    rig.runtime
        .age_lifecycle_tick(gap - std::time::Duration::from_secs(1));
    tick(&rig).await;
    assert_eq!(automation(&rig).await, (json!(1), json!(0)));
    rig.runtime.age_lifecycle_tick(gap);
    tick(&rig).await;
    assert_eq!(automation(&rig).await, (json!(2), json!(3)));
    rig.stop().await;
}

/// Managed `ApplyFullTransitionAsync` reconciles the destination's saved
/// intent without a mode boundary: the Performance and Fans steps of a
/// power change's reconciliation leave an armed Stop armed. A decrease, so
/// no power boundary applies either.
#[tokio::test]
async fn a_power_change_s_reconciliation_steps_leave_an_armed_stop_armed() {
    let rig = armed().await;
    let writes_before = writes(&rig);
    unplug(&rig);
    tick(&rig).await;
    assert!(writes(&rig) > writes_before);
    assert_eq!(
        performance(&rig.get().await),
        &saved_battery_performance(&rig)
    );
    assert_eq!(automation(&rig).await, (json!(1), json!(0)));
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
