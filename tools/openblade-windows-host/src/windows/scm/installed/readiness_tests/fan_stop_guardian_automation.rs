//! Automatic Stop's eligibility with the guardian controller composed over
//! the scripted client: Resume, the handback before a different thermal
//! policy is saved, the owned handback's and the lifecycle release's
//! pauses, the completion each released operation reports, and the power
//! boundary the maintenance pass raises. Ports of managed
//! `ServiceControlRuntimeTests.FanStopAutomation` scenarios.
use super::*;
use std::{future::Future, pin::Pin};

const SAVED: &str = "Fan Stop settings saved.";
const RESUME_BLOCKED: &str =
    "Automatic Stop cannot resume in the current session or recovery state.";
const RESUME_WAITING: &str = "Automatic Stop is waiting for a new cool interval.";
const RESUME_RACED: &str = "A control boundary changed while Automatic Stop was resuming; resume again from the active session.";

fn settings(n: u8, settings: Value) -> Value {
    json!({"operation": "setFanStopSettings", "version": 91, "requestId": format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}"), "settings": settings})
}

fn resume(n: u8) -> Value {
    json!({"operation": "resumeAutomaticFanStop", "version": 91, "requestId": format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}")})
}

/// Managed's `AutomaticCustomSettings`, with `changes` over them.
fn enabled(changes: Value) -> Value {
    let mut settings = json!({"automaticEnabled": true, "endMode": 1, "secondsBelowLimits": 3});
    for (name, value) in changes.as_object().into_iter().flatten() {
        settings[name] = value.clone();
    }
    settings
}

/// The caller's published (`automationState`, `automationPauseReason`).
async fn automation(guarded: &Guarded) -> (Value, Value) {
    let status = guarded.fan_stop().await;
    (
        status["automationState"].clone(),
        status["automationPauseReason"].clone(),
    )
}

/// The saved Fan Stop settings.
fn saved(guarded: &Guarded) -> Value {
    guarded.rig.files.document("battery-preferences.json")["preferences"]["fanStopSettings"].clone()
}

/// `guarded` after the caller enabled automatic Stop, which arms it.
async fn armed() -> Guarded {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let reply = guarded.rig.request(settings(90, enabled(json!({})))).await;
    assert_eq!(reply["result"], json!({"status": 0, "message": SAVED}));
    assert_eq!(automation(&guarded).await, (json!(1), json!(0)));
    guarded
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

/// Managed `ResumeAutomaticFanStopAsync`: refused while automatic Stop is
/// disabled; otherwise it arms a paused Stop. It needs the backend, not
/// the device's Fan Stop evidence.
#[tokio::test]
async fn a_resume_arms_a_paused_stop_once_managed_s_checks_pass() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let reply = guarded.rig.request(resume(1)).await;
    assert_eq!(
        reply["result"],
        json!({"status": 2, "message": RESUME_BLOCKED})
    );
    assert_eq!(automation(&guarded).await, (json!(0), json!(0)));
    guarded.rig.request(settings(2, enabled(json!({})))).await;
    for (n, evidence) in [(3, 0), (5, 3)] {
        guarded.rig.metadata.store(evidence, Ordering::Release);
        guarded.rig.request(mode(n, 0)).await;
        assert_eq!(
            automation(&guarded).await,
            (json!(2), json!(1)),
            "{evidence}"
        );
        let reply = guarded.rig.request(resume(n + 1)).await;
        assert_eq!(
            reply["result"],
            json!({"status": 0, "message": RESUME_WAITING}),
            "{evidence}"
        );
        assert_eq!(
            automation(&guarded).await,
            (json!(1), json!(0)),
            "{evidence}"
        );
    }
    assert_eq!(guarded.starts(), 0);
    guarded.rig.stop().await;
}

/// Managed `AutomaticFanStopEnableOrResumeCannotOverwriteConcurrentManualAuto`
/// (resume) and `...ResumeCannotOverwriteLifecycleIngressWhileAlreadyPaused`:
/// a boundary raised while a resume waits for the gate, even one that
/// leaves a paused Stop paused, makes its arm fail.
#[tokio::test]
async fn a_resume_cannot_overwrite_a_boundary_raised_while_it_waits() {
    for boundary in ["manual", "lifecycle"] {
        let guarded = armed().await;
        let rig = &guarded.rig;
        rig.request(mode(1, 0)).await;
        let entered = rig.entered.get();
        let held = rig.runtime.hold_mutation_gate();
        let resumed = rig.request(resume(2));
        tokio::pin!(resumed);
        waiting(rig, resumed.as_mut(), entered + 1).await;
        let manual = async {
            if boundary == "manual" {
                rig.request(mode(3, 0)).await;
            }
        };
        tokio::pin!(manual);
        if boundary == "manual" {
            let wait = async {
                while rig.entered.get() < entered + 2 {
                    tokio::task::yield_now().await;
                }
            };
            tokio::select! {
                biased;
                () = &mut manual => panic!("answered before it waited"),
                waited = tokio::time::timeout(HANG_GUARD, wait) => waited.unwrap(),
            }
        } else {
            // Nothing is owned, so the release raises its boundary and
            // returns without the gate.
            assert!(
                rig.runtime
                    .release_fan_stop_for_lifecycle(&guarded.mailbox, Duration::from_millis(100))
                    .await
                    .is_none()
            );
        }
        drop(held);
        let (resumed, ()) = tokio::join!(resumed, manual);
        assert_eq!(
            resumed["result"],
            json!({"status": 2, "message": RESUME_RACED}),
            "{boundary}"
        );
        // Either boundary leaves the Automatic request's pause in place.
        assert_eq!(
            automation(&guarded).await,
            (json!(2), json!(1)),
            "{boundary}"
        );
        guarded.rig.stop().await;
    }
}

/// Managed `AutomaticFanStopOwnedPolicyChangeRequestsAutoWithoutMutatingCapturedPolicy`:
/// a save that changes the thermal policy of an owned Stop returns it to
/// Auto first, then saves; a change to the cool interval alone does not.
#[tokio::test]
async fn an_owned_stop_returns_to_auto_before_a_different_thermal_policy_is_saved() {
    for (field, value) in [
        ("cpuLimitCelsius", 65),
        ("cpuImmediateCutoffCelsius", 75),
        ("gpuImmediateCutoffCelsius", 75),
        ("secondsAboveLimit", 10),
    ] {
        let guarded = armed().await;
        assert_eq!(guarded.stop(1).await["message"], STOPPED, "{field}");
        let reply = guarded
            .rig
            .request(settings(2, enabled(json!({"secondsBelowLimits": 5}))))
            .await;
        assert_eq!(
            reply["result"],
            json!({"status": 0, "message": SAVED}),
            "{field}"
        );
        assert_eq!(guarded.autos(), 0, "{field}");
        assert!(guarded.hold().delegated(), "{field}");

        guarded.client.complete_on_auto(true);
        let changed = enabled(json!({"secondsBelowLimits": 5, field: value}));
        let reply = guarded.rig.request(settings(3, changed)).await;
        assert_eq!(
            reply["result"],
            json!({"status": 0, "message": SAVED}),
            "{field}"
        );
        assert_eq!(guarded.autos(), 1, "{field}");
        assert!(!guarded.hold().blocks(), "{field}");
        assert_eq!(saved(&guarded)[field], value, "{field}");
        // The owner's CallerRequest completion then pauses automatic Stop,
        // so it does not enter again by itself.
        guarded.maintain().await;
        assert_eq!(automation(&guarded).await, (json!(2), json!(1)), "{field}");
        assert_eq!(guarded.starts(), 1, "{field}");
        guarded.rig.stop().await;
    }
}

/// A different thermal policy is not saved while the owner has not handed
/// back in the request's time: the handback's refusal is the reply.
#[tokio::test]
async fn a_thermal_policy_change_is_refused_while_the_owner_has_not_handed_back() {
    let guarded = armed().await;
    guarded.stop(1).await;
    let before = saved(&guarded);
    let reply = guarded
        .rig
        .request(settings(2, enabled(json!({"cpuLimitCelsius": 65}))))
        .await;
    assert_eq!(
        reply["result"],
        json!({"status": 2, "message": EXPIRED}),
        "{reply}"
    );
    assert_eq!(saved(&guarded), before);
    assert_eq!(guarded.autos(), 1);
    assert!(guarded.hold().delegated());
    guarded.rig.stop().await;
}

/// Managed `ReleaseFanStopCoreAsync`: an owned Stop handed back at a power
/// boundary is a mode boundary for automatic Stop.
#[tokio::test]
async fn an_owned_handback_at_a_power_boundary_pauses_automatic_stop() {
    let guarded = armed().await;
    guarded.stop(1).await;
    assert_eq!(automation(&guarded).await, (json!(3), json!(0)));
    guarded.client.complete_on_auto(true);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(200);
    assert!(
        !guarded
            .rig
            .runtime
            .fan_stop_power_boundary(&guarded.rig.reader, power::PLUGGED_IN, deadline)
            .await
    );
    assert_eq!(guarded.autos(), 1);
    assert_eq!(automation(&guarded).await, (json!(2), json!(2)));
    guarded.rig.stop().await;
}

/// Managed `ReleaseFanStopForLifecycleAsync` pauses an armed Stop at Service
/// stop and low power, also when nothing is owned.
#[tokio::test]
async fn a_lifecycle_release_with_nothing_owned_pauses_automatic_stop() {
    let guarded = armed().await;
    assert!(
        guarded
            .rig
            .runtime
            .release_fan_stop_for_lifecycle(&guarded.mailbox, Duration::from_millis(100))
            .await
            .is_none()
    );
    assert_eq!(guarded.autos(), 0);
    assert_eq!(automation(&guarded).await, (json!(2), json!(3)));
    guarded.rig.stop().await;
}

/// Managed `AutomaticFanStopOnlyThermalCompletionRearmsAfterNativeAndOwnerRelease`
/// and `ObserveAutomaticFanStopCompletion`: the maintenance pass observes
/// each released operation once; only a completed thermal exit keeps
/// automatic Stop armed, every other end pauses it by its reason, and an
/// unresolved or failed owner pauses it for safety.
#[tokio::test]
async fn each_released_operation_s_end_reason_is_observed_once() {
    type End = fn(&Client);
    let rows: [(&str, End, i32, i32); 6] = [
        ("thermal", |c| c.complete(EndReason::ThermalThreshold), 1, 0),
        ("caller", |c| c.complete(EndReason::CallerRequest), 2, 1),
        ("power", |c| c.complete(EndReason::PowerChanged), 2, 4),
        ("session", |c| c.complete(EndReason::SessionChanged), 2, 3),
        ("safety", |c| c.complete(EndReason::SafetyCondition), 2, 5),
        ("failed", |c| c.fail("failed"), 2, 5),
    ];
    for (name, end, state, reason) in rows {
        let guarded = armed().await;
        guarded.stop(1).await;
        guarded.maintain().await;
        assert_eq!(automation(&guarded).await, (json!(3), json!(0)), "{name}");
        end(&guarded.client);
        guarded.maintain().await;
        let shown = automation(&guarded).await;
        assert_eq!(shown.1, json!(reason), "{name}");
        if name != "failed" {
            assert_eq!(shown.0, json!(state), "{name}");
        }
        if reason == 1 {
            // Observed once: an operation already observed does not pause
            // the next arming again.
            guarded.rig.request(resume(2)).await;
            guarded.maintain().await;
            assert_eq!(automation(&guarded).await, (json!(1), json!(0)), "{name}");
        }
        guarded.rig.stop().await;
    }
}

/// Managed `PauseAutomaticFanStopForPowerIncrease` and
/// `...LowerPowerTransitionKeepsWaitingIntent`: the supply classes the
/// reader keeps and Windows battery reach the maintenance pass's power
/// boundary; a decrease keeps automatic Stop waiting, an unclassified
/// supply keeps the last known baseline, and an increase pauses it.
#[tokio::test]
async fn a_supply_increase_pauses_automatic_stop_and_a_decrease_does_not() {
    let guarded = armed().await;
    assert_eq!(guarded.kept(), Some(power::USB_C));
    guarded.maintain().await;
    assert_eq!(automation(&guarded).await, (json!(1), json!(0)));
    // Windows battery: a decrease.
    guarded.adapter(0);
    guarded.maintain().await;
    assert_eq!(automation(&guarded).await, (json!(1), json!(0)));
    // An unclassified external supply feeds nothing.
    guarded.levels((LIMITED, 0));
    guarded.age_supply(INTERVAL);
    assert!(guarded.observes().await);
    assert_eq!(guarded.kept(), Some(power::EXTERNAL_UNKNOWN));
    guarded.maintain().await;
    assert_eq!(automation(&guarded).await, (json!(1), json!(0)));
    // USB-C over the Battery baseline is an increase.
    guarded.adapter(LIMITED);
    guarded.age_supply(INTERVAL);
    assert!(guarded.observes().await);
    assert_eq!(guarded.kept(), Some(power::USB_C));
    guarded.maintain().await;
    assert_eq!(automation(&guarded).await, (json!(2), json!(4)));
    guarded.rig.stop().await;
}

/// Managed `AutomaticFanStopPowerIncreaseDiscoveredByBatteryRequestAlsoPauses`:
/// the adapter class a write step reads reaches the power boundary too.
#[tokio::test]
async fn a_write_step_s_adapter_reading_reaches_the_power_boundary() {
    let guarded = armed().await;
    guarded.maintain().await;
    guarded.adapter(FULL);
    let reply = guarded.rig.set(1, value(2, 1)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(automation(&guarded).await, (json!(2), json!(2)));
    let reply = guarded.rig.request(resume(2)).await;
    assert_eq!(reply["result"]["message"], RESUME_WAITING);
    guarded.maintain().await;
    assert_eq!(automation(&guarded).await, (json!(2), json!(4)));
    guarded.rig.stop().await;
}

/// A Stop the owner refuses before it confirmed anything releases its
/// operation without a completion: whatever its end reason, the next
/// maintenance pass pauses automatic Stop for safety.
#[tokio::test]
async fn a_refused_stop_pauses_automatic_stop_for_safety() {
    let guarded = armed().await;
    let starts = guarded.starts();
    let request = guarded.rig.request(mode(1, 1));
    tokio::pin!(request);
    let mut refused = false;
    let reply = loop {
        tokio::select! {
            biased;
            reply = &mut request => break reply,
            () = tokio::task::yield_now(), if !refused => {
                if guarded.starts() > starts {
                    guarded.client.refuse(EndReason::ThermalThreshold, "refused");
                    refused = true;
                }
            }
        }
    };
    assert!(refused, "{reply}");
    assert!(!guarded.hold().blocks(), "{reply}");
    assert_eq!(automation(&guarded).await, (json!(1), json!(0)));
    guarded.maintain().await;
    assert_eq!(automation(&guarded).await, (json!(2), json!(5)));
    guarded.rig.stop().await;
}
