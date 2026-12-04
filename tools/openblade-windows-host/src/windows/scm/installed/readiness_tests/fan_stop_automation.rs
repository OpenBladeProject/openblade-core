//! Automatic Stop's eligibility (`fan_stop_mutation::Automation`) at the
//! managed pause sites a Service reaches without a guardian, through the
//! real framed dispatcher: each changes only the published
//! `automationState` and `automationPauseReason`, and a request's ingress
//! runs before the operation gate. Ports of managed
//! `ServiceControlRuntimeTests.FanStopAutomation` scenarios; a Fan Stop
//! request reaches no hardware.
use super::*;
use openblade_domain::fan_stop::eligibility::{Mode, PauseReason};
use std::{future::Future, pin::Pin};

const SAVED: &str = "Fan Stop settings saved.";
const PAUSED_BY_BOUNDARY: &str =
    "Fan Stop settings saved; Automatic Stop remains paused after a concurrent control boundary.";
const RESUME_BLOCKED: &str =
    "Automatic Stop cannot resume in the current session or recovery state.";
const OTHER: &str = "S-1-5-21-111-222-333-1002";

/// Managed's `AutomaticCustomSettings`.
fn enabled() -> Value {
    json!({"automaticEnabled": true, "endMode": 1, "secondsBelowLimits": 3})
}

/// The owner's published (`automationState`, `automationPauseReason`).
async fn automation(rig: &Rig) -> (Value, Value) {
    let status = fan_stop(rig).await;
    (
        status["automationState"].clone(),
        status["automationPauseReason"].clone(),
    )
}

/// `rig` after its owner enabled automatic Stop, which arms it.
async fn armed(rig: Rig) -> Rig {
    rig.get().await;
    let reply = rig.request(settings(90, enabled())).await;
    assert_eq!(reply["result"], json!({"status": 0, "message": SAVED}));
    assert_eq!(automation(&rig).await, (json!(1), json!(0)));
    rig
}

fn files() -> MemoryFiles {
    files_with(&json!({}))
}

/// Polls `request` until the runtime has entered `count` requests in all,
/// so its ingress has run and it waits for the operation gate.
async fn waiting<F: Future<Output = Value>>(rig: &Rig, mut request: Pin<&mut F>, count: u64) {
    let entered = async {
        while rig.entered.get() < count {
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        biased;
        reply = &mut request => panic!("answered before it waited: {reply}"),
        waited = tokio::time::timeout(HANG_GUARD, entered) => waited.unwrap(),
    }
}

/// Managed `AutomaticFanStopEnableOrResumeCannotOverwriteConcurrentManualAuto`
/// (enable): an Automatic request that arrives while an enable waits for
/// the gate pauses before that gate, so the enable saves but cannot arm
/// and replies so.
#[tokio::test]
async fn an_enable_cannot_overwrite_a_concurrent_manual_auto() {
    let rig = Rig::new(files());
    rig.get().await;
    let entered = rig.entered.get();
    let held = rig.runtime.hold_mutation_gate();
    let enable = rig.request(settings(1, enabled()));
    tokio::pin!(enable);
    waiting(&rig, enable.as_mut(), entered + 1).await;
    let manual = rig.request(mode(2, json!(0)));
    tokio::pin!(manual);
    waiting(&rig, manual.as_mut(), entered + 2).await;
    // The Automatic request paused while it waits behind the enable.
    let view = rig.runtime.fan_stop_view_for_tests(SID, 7);
    assert_eq!(
        (view.mode(), view.reason()),
        (Mode::Paused, PauseReason::ManualAuto)
    );
    drop(held);
    let (enable, manual) = tokio::join!(enable, manual);
    assert_eq!(
        enable["result"],
        json!({"status": 0, "message": PAUSED_BY_BOUNDARY})
    );
    assert_eq!(manual["result"]["status"], 2, "{manual}");
    assert_eq!(stored(&rig.files).0["automaticEnabled"], true);
    assert_eq!(automation(&rig).await, (json!(2), json!(1)));
    no_hardware(&rig);
    rig.stop().await;
}

/// Without a guardian a resume is refused, as managed's unavailable
/// backend refuses it, and arms nothing.
#[tokio::test]
async fn a_resume_without_a_guardian_is_refused_and_arms_nothing() {
    let rig = armed(Rig::new(files())).await;
    rig.request(mode(1, json!(0))).await;
    assert_eq!(automation(&rig).await, (json!(2), json!(1)));
    let reply = rig.request(resume(2)).await;
    assert_eq!(
        reply["result"],
        json!({"status": 2, "message": RESUME_BLOCKED})
    );
    assert_eq!(automation(&rig).await, (json!(2), json!(1)));
    no_hardware(&rig);
    rig.stop().await;
}

/// Managed `AutomaticFanStopModeLifecycleAndPowerIncreasePauseEntry`
/// (mode): a Performance write and a Fans write each pause an armed Stop
/// with `ModeChanged`.
#[tokio::test]
async fn performance_and_fan_writes_pause_an_armed_stop() {
    let rig = armed(Rig::new(files())).await;
    let reply = rig.set(1, value(2, 1)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(automation(&rig).await, (json!(2), json!(2)));
    rig.stop().await;

    let rig = armed(fan_rig_files(0, 0, files())).await;
    let reply = rig.request(fan_request(101, Some(1), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(automation(&rig).await, (json!(2), json!(2)));
    rig.stop().await;
}

/// Managed `AutomaticFanStopDisabledBoundaryCannotSilentlyArm...`: a
/// boundary while automatic Stop is disabled leaves it disabled, and the
/// next enable arms it.
#[tokio::test]
async fn a_disabled_stop_is_not_armed_by_a_boundary_and_an_enable_arms_it() {
    let rig = armed(Rig::new(files())).await;
    let disabled = json!({"automaticEnabled": false, "endMode": 1, "secondsBelowLimits": 3});
    let reply = rig.request(settings(1, disabled)).await;
    assert_eq!(reply["result"], json!({"status": 0, "message": SAVED}));
    rig.set(2, value(2, 1)).await;
    assert_eq!(automation(&rig).await, (json!(0), json!(0)));
    let reply = rig.request(settings(3, enabled())).await;
    assert_eq!(reply["result"], json!({"status": 0, "message": SAVED}));
    assert_eq!(automation(&rig).await, (json!(1), json!(0)));
    rig.stop().await;
}

/// Managed `BeginSessionAdmission`: an admitted request of any kind from a
/// pair other than the owner pauses its armed Stop with `SessionChanged`;
/// the owner's own requests do not.
#[tokio::test]
async fn another_pair_s_request_pauses_the_owner_s_armed_stop() {
    let rig = armed(Rig::new(files())).await;
    rig.request(battery_saver(1, json!(false))).await;
    assert_eq!(automation(&rig).await, (json!(1), json!(0)));
    rig.request_as(battery_saver(2, json!(false)), USER, OTHER)
        .await;
    assert_eq!(automation(&rig).await, (json!(2), json!(3)));
    rig.stop().await;
}

/// A save that finds the configuration quarantined pauses automatic Stop
/// with `SafetyCondition`. The status then projects managed's defaults, so
/// only the eligibility shows it.
#[tokio::test]
async fn a_quarantined_save_pauses_for_safety() {
    let rig = armed(Rig::new(files())).await;
    rig.files
        .bytes
        .lock()
        .unwrap()
        .get_mut("profiles.json")
        .unwrap()
        .push(b' ');
    let reply = rig.request(settings(1, json!({"endMode": 0}))).await;
    assert_eq!(
        reply["result"],
        json!({"status": 2, "message": "Fan Stop settings require the active Windows session and an available configuration."})
    );
    let view = rig.runtime.fan_stop_view_for_tests(SID, 7);
    assert_eq!(
        (view.mode(), view.reason()),
        (Mode::Paused, PauseReason::SafetyCondition)
    );
    rig.stop().await;
}

/// Managed `AutomaticFanStopIdleArmedLowPowerBoundaryPausesWithoutWaitingForMaintenance`:
/// the low-power preparation pauses an armed Stop with `SessionChanged`,
/// whether or not a guardian is composed.
#[cfg(feature = "service-keyboard-driver-mode-v1")]
#[tokio::test]
async fn a_low_power_boundary_pauses_an_armed_stop() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT;
    const SUSPEND: u32 = 4;
    let rig = armed(Rig::new(files())).await;
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    rig.custody
        .lifecycle
        .ingress(SERVICE_CONTROL_POWEREVENT, SUSPEND);
    rig.runtime
        .prepare_for_low_power(&MailboxSource::Reader(rig.reader.clone()))
        .await
        .unwrap();
    // Read without a request: the status a low-power read projects depends
    // on the composition, not on this pause.
    let view = rig.runtime.fan_stop_view_for_tests(SID, 7);
    assert_eq!(
        (view.mode(), view.reason()),
        (Mode::Paused, PauseReason::SessionChanged)
    );
    rig.stop().await;
}
