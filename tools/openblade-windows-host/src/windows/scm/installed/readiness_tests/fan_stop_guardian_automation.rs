//! Automatic Stop's eligibility with the guardian controller composed over
//! the scripted client: Resume, the handback before a different thermal
//! policy is saved, the owned handback's and the lifecycle release's
//! pauses, the completion each released operation reports, and the power
//! boundary the maintenance pass raises. Ports of managed
//! `ServiceControlRuntimeTests.FanStopAutomation` scenarios.
use super::*;
use openblade_domain::fan_stop::eligibility::{Mode, PauseReason};
use openblade_windows_host::fan_stop_client::Availability;

const SAVED: &str = "Fan Stop settings saved.";
const RESUME_BLOCKED: &str =
    "Automatic Stop cannot resume in the current session or recovery state.";
const RESUME_WAITING: &str = "Automatic Stop is waiting for a new cool interval.";
const RESUME_RACED: &str = "A control boundary changed while Automatic Stop was resuming; resume again from the active session.";
const SETTINGS_SESSION: &str =
    "The active Windows session changed before Fan Stop settings could be saved.";

pub(super) fn settings(n: u8, settings: Value) -> Value {
    json!({"operation": "setFanStopSettings", "version": 94, "requestId": format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}"), "settings": settings})
}

pub(super) fn resume(n: u8) -> Value {
    json!({"operation": "resumeAutomaticFanStop", "version": 94, "requestId": format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}")})
}

/// Managed's `AutomaticCustomSettings`, with `changes` over them.
pub(super) fn enabled(changes: Value) -> Value {
    let mut settings = json!({"automaticEnabled": true, "endMode": 1, "secondsBelowLimits": 3});
    for (name, value) in changes.as_object().into_iter().flatten() {
        settings[name] = value.clone();
    }
    settings
}

/// The caller's published (`automationState`, `automationPauseReason`).
pub(super) async fn automation(guarded: &Guarded) -> (Value, Value) {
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
pub(super) async fn armed() -> Guarded {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let reply = guarded.rig.request(settings(90, enabled(json!({})))).await;
    assert_eq!(reply["result"], json!({"status": 0, "message": SAVED}));
    assert_eq!(automation(&guarded).await, (json!(1), json!(0)));
    guarded
}

/// The eligibility the caller sees, read without a request.
pub(super) fn view(guarded: &Guarded) -> (Mode, PauseReason) {
    let eligibility = guarded.rig.runtime.fan_stop_view_for_tests(SID, 7);
    (eligibility.mode(), eligibility.reason())
}

/// The published (`automationState`, `automationPauseReason`) and the
/// revision, as the last publication carries them, without the projection
/// a request would take.
async fn published(guarded: &Guarded) -> (Value, Value, i64) {
    let status = guarded.status().await;
    let value = serde_json::to_value(&status).unwrap();
    (
        value["fanStopStatus"]["automationState"].clone(),
        value["fanStopStatus"]["automationPauseReason"].clone(),
        status.revision(),
    )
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

/// A resume acts on the fans, so unlike a save of the settings a competing
/// controller refuses it and nothing arms.
#[tokio::test]
async fn a_resume_beside_a_competing_controller_is_refused() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.rig.request(settings(1, enabled(json!({})))).await;
    guarded.rig.request(mode(2, 0)).await;
    let paused = view(&guarded);
    guarded
        .rig
        .custody
        .controller
        .store(true, Ordering::Release);
    let reply = guarded.rig.request(resume(3)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!(view(&guarded), paused);
    guarded.rig.stop().await;
}

/// Managed `ResumeAutomaticFanStopAsync` (`ServiceControlRuntime.FanStopAutomation.cs`
/// 141-143): a resume is refused while the guardian requires recovery,
/// while its backend is unavailable and while the configuration is not
/// admitted, and arms nothing. Native reads the settings from the admitted
/// configuration alone, so the last refusal also has them disabled.
#[tokio::test]
async fn a_resume_is_refused_in_recovery_without_a_backend_or_a_configuration() {
    for refusal in ["recovery", "backend", "configuration"] {
        let guarded = armed().await;
        guarded.rig.request(mode(1, 0)).await;
        match refusal {
            "recovery" => guarded.hold().set(StartupDisposition::Unresolved),
            "backend" => guarded
                .client
                .set_availability(Availability::GUARDIAN_UNAVAILABLE),
            _ => guarded
                .rig
                .files
                .bytes
                .lock()
                .unwrap()
                .get_mut("profiles.json")
                .unwrap()
                .push(b' '),
        }
        let reply = guarded.rig.request(resume(2)).await;
        assert_eq!(
            reply["result"],
            json!({"status": 2, "message": RESUME_BLOCKED}),
            "{refusal}"
        );
        assert_eq!(
            view(&guarded),
            (Mode::Paused, PauseReason::ManualAuto),
            "{refusal}"
        );
        guarded.rig.stop().await;
    }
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
        rig.waiting(resumed.as_mut(), entered + 1).await;
        let manual = async {
            if boundary == "manual" {
                rig.request(mode(3, 0)).await;
            }
        };
        tokio::pin!(manual);
        if boundary == "manual" {
            rig.waiting(manual.as_mut(), entered + 2).await;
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

/// A Resume queued behind an Automatic request that hands an owned Stop
/// back observes that release's `CallerRequest` completion before it
/// arms. Managed's maintenance pass, queued on the gate while the Stop is
/// owned (`MaintainFanStopAsync`, `ServiceControlRuntime.FanStop.cs`
/// 268-271), observes it ahead of the Resume, which reads its eligibility
/// only after the Automatic request (`ControlRequestHandler.cs` 169): the
/// arm fails, and automatic Stop stays paused.
#[tokio::test]
async fn a_resume_queued_behind_an_owned_handback_observes_its_completion_first() {
    let guarded = armed().await;
    guarded.stop(1).await;
    guarded.maintain().await;
    assert_eq!(automation(&guarded).await, (json!(3), json!(0)));
    guarded.client.complete_on_auto(true);
    let rig = &guarded.rig;
    let entered = rig.entered.get();
    let held = rig.runtime.hold_mutation_gate();
    let auto = rig.request(mode(2, 0));
    tokio::pin!(auto);
    rig.waiting(auto.as_mut(), entered + 1).await;
    let resumed = rig.request(resume(3));
    tokio::pin!(resumed);
    rig.waiting(resumed.as_mut(), entered + 2).await;
    drop(held);
    let (auto, resumed) = tokio::join!(auto, resumed);
    assert_eq!(auto["result"]["message"], RETURNED, "{auto}");
    assert_eq!(
        resumed["result"],
        json!({"status": 2, "message": RESUME_RACED})
    );
    assert_eq!(automation(&guarded).await, (json!(2), json!(1)));
    guarded.maintain().await;
    assert_eq!(automation(&guarded).await, (json!(2), json!(1)));
    guarded.rig.stop().await;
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
    let started = tokio::time::Instant::now();
    let reply = guarded
        .rig
        .request(settings(2, enabled(json!({"cpuLimitCelsius": 65}))))
        .await;
    // The handback waits what the request's 6 s budget leaves for its
    // reply, and the refusal is replied within that budget.
    let waited = started.elapsed();
    assert!(
        (Duration::from_secs(5)..Duration::from_secs(6)).contains(&waited),
        "{waited:?}"
    );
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

/// Managed `SetFanStopSettingsAsync` (`ServiceControlRuntime.FanStopAutomation.cs`
/// 103-104): a session lost while an owned Stop was handed back refuses
/// the save once the handback has applied.
#[tokio::test]
async fn a_session_lost_during_the_handback_refuses_the_save() {
    let guarded = armed().await;
    guarded.stop(1).await;
    let before = saved(&guarded);
    let custody = guarded.rig.custody.clone();
    guarded.client.observe(move |call| {
        if matches!(call, Call::RequestAuto(_)) {
            custody.current_session.store(9, Ordering::Release);
        }
    });
    guarded.client.complete_on_auto(true);
    let reply = guarded
        .rig
        .request(settings(2, enabled(json!({"cpuLimitCelsius": 65}))))
        .await;
    assert_eq!(
        reply["result"],
        json!({"status": 2, "message": SETTINGS_SESSION}),
        "{reply}"
    );
    assert_eq!(guarded.autos(), 1);
    assert!(!guarded.hold().blocks());
    assert_eq!(saved(&guarded), before);
    guarded
        .rig
        .custody
        .current_session
        .store(7, Ordering::Release);
    guarded.rig.stop().await;
}

/// Managed `HandleGuardianPowerBoundaryAsync` (`ServiceControlRuntime.FanStop.cs`
/// 65-104) at the boundaries a lifecycle reconciliation raises, Windows
/// battery or an unclassified external supply: an owned Stop keeps them
/// and automatic Stop is not paused. In recovery the Stop is released
/// through `ReleaseFanStopCoreAsync` instead, a mode boundary.
#[tokio::test]
async fn an_owned_release_at_a_power_boundary_pauses_automatic_stop() {
    let guarded = armed().await;
    guarded.stop(1).await;
    let deadline = || tokio::time::Instant::now() + Duration::from_millis(200);
    for source in [power::BATTERY, power::EXTERNAL_UNKNOWN] {
        assert!(
            guarded
                .rig
                .runtime
                .fan_stop_power_boundary(&guarded.rig.reader, source, deadline())
                .await,
            "{source}"
        );
        assert_eq!(view(&guarded), (Mode::Armed, PauseReason::None), "{source}");
    }
    assert_eq!(guarded.autos(), 0);
    guarded.hold().set(StartupDisposition::Unresolved);
    guarded
        .rig
        .runtime
        .fan_stop_power_boundary(&guarded.rig.reader, power::BATTERY, deadline())
        .await;
    assert_eq!(view(&guarded), (Mode::Paused, PauseReason::ModeChanged));
    guarded.rig.stop().await;
}

/// Managed `MaintainAutomaticFanStopAsync`: a pass while the guardian
/// requires recovery pauses an armed Stop for safety.
#[tokio::test]
async fn a_pass_in_recovery_pauses_automatic_stop_for_safety() {
    let guarded = armed().await;
    guarded.maintain().await;
    assert_eq!(view(&guarded), (Mode::Armed, PauseReason::None));
    guarded.hold().set(StartupDisposition::Unresolved);
    guarded.maintain().await;
    assert_eq!(view(&guarded), (Mode::Paused, PauseReason::SafetyCondition));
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
/// the adapter class a write step reads reaches the power boundary when the
/// step reads it, before any later request captures the eligibility. A
/// Resume right after the write arms and stays armed, and the class the
/// step read is the baseline the next one compares with. The write drops
/// the reader's kept class
/// (`fan_stop_guardian::can_stop::a_write_or_a_delegation_drops_the_kept_class`),
/// so only the step's queued reading can carry the full adapter there.
#[tokio::test]
async fn a_write_step_s_adapter_reading_reaches_the_power_boundary_first() {
    let guarded = armed().await;
    // The limited adapter the reader keeps: the baseline.
    assert_eq!(guarded.kept(), Some(power::USB_C));
    guarded.maintain().await;
    assert_eq!(automation(&guarded).await, (json!(1), json!(0)));
    assert_eq!(
        guarded.rig.runtime.fan_stop_power_for_tests(),
        Some(power::USB_C)
    );
    guarded.adapter(FULL);
    let reply = guarded.rig.set(1, value(2, 1)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(guarded.kept(), None);
    assert_eq!(automation(&guarded).await, (json!(2), json!(2)));
    let reply = guarded.rig.request(resume(2)).await;
    assert_eq!(reply["result"]["message"], RESUME_WAITING);
    assert_eq!(automation(&guarded).await, (json!(1), json!(0)));
    assert_eq!(
        guarded.rig.runtime.fan_stop_power_for_tests(),
        Some(power::PLUGGED_IN)
    );
    guarded.maintain().await;
    assert_eq!(automation(&guarded).await, (json!(1), json!(0)));
    guarded.rig.stop().await;
}

/// `Maintained.changed` covers an automation change: a pass that pauses
/// automatic Stop publishes the pause, whether it takes the gate or finds
/// it held.
#[tokio::test]
async fn a_pass_publishes_the_pause_it_raises() {
    let guarded = armed().await;
    guarded.maintain().await;
    for held in [false, true] {
        // A full adapter over the limited one, or over Windows battery.
        guarded.adapter(FULL);
        guarded.age_supply(INTERVAL);
        assert!(guarded.observes().await);
        let before = published(&guarded).await;
        assert_eq!((&before.0, &before.1), (&json!(1), &json!(0)), "{held}");
        {
            let _held = held.then(|| guarded.rig.runtime.hold_mutation_gate());
            guarded.maintain().await;
        }
        let after = published(&guarded).await;
        assert_eq!((&after.0, &after.1), (&json!(2), &json!(4)), "{held}");
        assert!(after.2 > before.2, "{held}");
        // Armed again over Windows battery for the next case.
        let reply = guarded.rig.request(resume(3 + u8::from(held))).await;
        assert_eq!(reply["result"]["message"], RESUME_WAITING);
        guarded.adapter(0);
        guarded.maintain().await;
    }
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
