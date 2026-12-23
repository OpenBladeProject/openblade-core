//! Automatic Stop's eligibility (`fan_stop_mutation::Automation`) at the
//! managed pause sites a Service reaches without a guardian, through the
//! real framed dispatcher: each changes only the published
//! `automationState` and `automationPauseReason`, and a request's ingress
//! runs before the operation gate. Ports of managed
//! `ServiceControlRuntimeTests.FanStopAutomation` scenarios; a Fan Stop
//! request reaches no hardware.
use super::*;
use openblade_domain::fan_stop::eligibility::{Mode, PauseReason};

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

/// The eligibility the owner sees, read without a request.
fn owner_view(rig: &Rig) -> (Mode, PauseReason) {
    let view = rig.runtime.fan_stop_view_for_tests(SID, 7);
    (view.mode(), view.reason())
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
    rig.waiting(enable.as_mut(), entered + 1).await;
    let manual = rig.request(mode(2, json!(0)));
    tokio::pin!(manual);
    rig.waiting(manual.as_mut(), entered + 2).await;
    // The Automatic request paused while it waits behind the enable.
    assert_eq!(owner_view(&rig), (Mode::Paused, PauseReason::ManualAuto));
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

/// Managed `BeginUserAdmission` (`ControlRequestHandler.cs` 160-168): an
/// admitted request of any kind from a pair other than the owner, a status
/// read and an observation as much as a mutation, pauses its armed Stop with
/// `SessionChanged`; the owner's own requests do not, and neither does a
/// caller outside the control session.
#[tokio::test]
async fn another_pair_s_request_of_any_kind_pauses_the_owner_s_armed_stop() {
    let get = json!({"operation": "getStatus", "version": 94, "requestId": "bbbbbbbb-cccc-dddd-eeee-000000000098"});
    let observe = json!({"operation": "observeState", "version": 94, "requestId": "eeeeeeee-bbbb-cccc-dddd-000000000003", "includeLiveReadings": false, "requestedLiveReadings": 0, "effectiveLiveReadings": 0});
    for (kind, request) in [
        ("status", get),
        ("observation", observe),
        ("mutation", battery_saver(2, json!(false))),
    ] {
        let rig = armed(Rig::new(files())).await;
        rig.request(request.clone()).await;
        assert_eq!(owner_view(&rig), (Mode::Armed, PauseReason::None), "{kind}");
        // Another session than the control session admits nothing. Its
        // mutation is refused at the pipe, so only reads are sent from it.
        if kind != "mutation" {
            let outside = Caller { session: 9, ..USER };
            rig.request_as(request.clone(), outside, OTHER).await;
            assert_eq!(owner_view(&rig), (Mode::Armed, PauseReason::None), "{kind}");
        }
        rig.request_as(request, USER, OTHER).await;
        assert_eq!(
            owner_view(&rig),
            (Mode::Paused, PauseReason::SessionChanged),
            "{kind}"
        );
        rig.stop().await;
    }
}

/// Managed `ExecuteScopedMutationAsync` (`ServiceControlRuntime.cs`
/// 14893-14900): a Performance or Fans write pauses an armed Stop once its
/// session check passes, so one its capture then refuses has paused it.
#[tokio::test]
async fn a_write_its_capture_refuses_still_pauses_an_armed_stop() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT;
    const SUSPEND: u32 = 4;
    for fans in [false, true] {
        let rig = if fans {
            fan_rig_files(0, 0, files())
        } else {
            Rig::new(files())
        };
        let rig = armed(rig).await;
        // The production-shaped capture refuses every write while suspended.
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        rig.custody
            .lifecycle
            .ingress(SERVICE_CONTROL_POWEREVENT, SUSPEND);
        let reply = if fans {
            rig.request(fan_request(101, Some(1), 3700)).await
        } else {
            rig.set(1, value(2, 1)).await
        };
        let refused = if fans {
            "Fan configuration admission failed"
        } else {
            "Saved thermal configuration or fresh admission is unavailable"
        };
        assert_eq!(reply["result"]["status"], 2, "{reply}");
        assert!(
            reply["result"]["message"]
                .as_str()
                .is_some_and(|message| message.starts_with(refused)),
            "{reply}"
        );
        assert_eq!(
            owner_view(&rig),
            (Mode::Paused, PauseReason::ModeChanged),
            "{fans}"
        );
        no_hardware(&rig);
        rig.stop().await;
    }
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
    assert_eq!(
        owner_view(&rig),
        (Mode::Paused, PauseReason::SafetyCondition)
    );
    rig.stop().await;
}

/// Managed `AutomaticFanStopIdleArmedLowPowerBoundaryPausesWithoutWaitingForMaintenance`:
/// the low-power preparation pauses an armed Stop with `SessionChanged`,
/// whether or not a guardian is composed, also for a notice too old to
/// release anything (`PrepareForLowPowerCoreAsync` pauses first).
#[cfg(feature = "service-keyboard-driver-mode-v1")]
#[tokio::test]
async fn a_low_power_boundary_pauses_an_armed_stop() {
    use crate::installed::readiness::thermal_mutation::LOW_POWER_MAXIMUM_AGE;
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT;
    const SUSPEND: u32 = 4;
    for aged_out in [false, true] {
        let rig = armed(Rig::new(files())).await;
        // The production-shaped capture refuses every write while suspended.
        #[cfg(feature = "service-profile-triggers-v1")]
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        let custody = rig.custody.clone();
        rig.runtime
            .read_low_power(move || custody.lifecycle.low_power());
        if aged_out {
            rig.runtime.read_notice_age(|_| Some(LOW_POWER_MAXIMUM_AGE));
        }
        rig.custody
            .lifecycle
            .ingress(SERVICE_CONTROL_POWEREVENT, SUSPEND);
        rig.runtime
            .prepare_for_low_power(&MailboxSource::Reader(rig.reader.clone()))
            .await
            .unwrap();
        assert_eq!(
            owner_view(&rig),
            (Mode::Paused, PauseReason::SessionChanged),
            "{aged_out}"
        );
        // The status read the production-shaped capture refuses shows the
        // saved settings with that pause.
        #[cfg(feature = "service-profile-triggers-v1")]
        assert_eq!(automation(&rig).await, (json!(2), json!(3)), "{aged_out}");
        rig.stop().await;
    }
}

/// Managed stores the Fan Stop settings and the Battery Saver switch whatever
/// controller runs. A resume acts on the automation and stays refused.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn settings_are_stored_beside_a_competing_controller() {
    let rig = Rig::new(files_with(&json!({"stopFans": true})));
    rig.get().await;
    rig.custody.controller.store(true, Ordering::Release);
    let reply = rig.request(settings(91, enabled())).await;
    assert_eq!(reply["result"], json!({"status": 0, "message": SAVED}));
    let reply = rig.request(battery_saver(92, json!(false))).await;
    assert_eq!(reply["result"]["status"], 0, "{reply}");
    let (saved, stop_fans) = stored(&rig.files);
    assert_eq!(saved["automaticEnabled"], true, "{saved}");
    assert_eq!(stop_fans, false);
    assert_eq!(fan_stop(&rig).await["settings"], saved);
    let reply = rig.request(resume(93)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    no_hardware(&rig);
    rig.stop().await;
}

/// Where a status read's write capture admits nothing, and what puts the rig
/// there. A locked session and a competing controller are cases of
/// `saved_view`.
#[derive(Clone, Copy, Debug)]
enum Refused {
    /// A suspend the capture does not refuse: it is `Ok`, authorizes nothing.
    Unadmitted,
    /// A suspend the production-shaped capture refuses outright. Only the
    /// saved settings view then reads the saved members.
    #[cfg(feature = "service-profile-triggers-v1")]
    LowPower,
}

impl Refused {
    fn enter(self, rig: &Rig) {
        use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT;
        // PBT_APMSUSPEND.
        const SUSPEND: u32 = 4;
        #[cfg(feature = "service-profile-triggers-v1")]
        if matches!(self, Self::LowPower) {
            rig.custody.scoped_fresh.store(true, Ordering::Release);
        }
        rig.custody
            .lifecycle
            .ingress(SERVICE_CONTROL_POWEREVENT, SUSPEND);
    }
}

fn every_refusal() -> Vec<Refused> {
    vec![
        Refused::Unadmitted,
        #[cfg(feature = "service-profile-triggers-v1")]
        Refused::LowPower,
    ]
}

/// Managed `ProjectAutomaticFanStop` projects the active user's saved
/// settings and automation state whatever the write admission, so a status
/// read in low power shows them, where it showed the defaults.
#[tokio::test]
async fn a_status_outside_an_admitted_capture_shows_the_saved_settings_and_automation() {
    for refused in every_refusal() {
        let rig = armed(Rig::new(files())).await;
        let before = fan_stop(&rig).await;
        refused.enter(&rig);
        let status = fan_stop(&rig).await;
        assert_eq!(status["settings"], before["settings"], "{refused:?}");
        assert_eq!(status["settings"]["automaticEnabled"], true, "{refused:?}");
        assert_eq!(status["settings"]["secondsBelowLimits"], 3, "{refused:?}");
        assert_eq!(
            (&status["automationState"], &status["automationPauseReason"]),
            (&json!(1), &json!(0)),
            "{refused:?}"
        );
        assert_eq!(status["canStop"], false, "{refused:?}");
        no_hardware(&rig);
        rig.stop().await;
    }
}

/// The projection shows what the eligibility holds: a paused Stop reads as
/// paused with its reason.
#[tokio::test]
async fn a_status_outside_an_admitted_capture_shows_a_paused_automation() {
    for refused in every_refusal() {
        let rig = armed(Rig::new(files())).await;
        rig.request(mode(1, json!(0))).await;
        assert_eq!(owner_view(&rig), (Mode::Paused, PauseReason::ManualAuto));
        refused.enter(&rig);
        assert_eq!(automation(&rig).await, (json!(2), json!(1)), "{refused:?}");
        rig.stop().await;
    }
}

/// Another pair's view of the same status stays redacted: the saved
/// settings and automation belong to the user whose capture retained them.
#[tokio::test]
async fn another_pair_s_status_outside_an_admitted_capture_stays_redacted() {
    let get = json!({"operation": "getStatus", "version": 94, "requestId": "bbbbbbbb-cccc-dddd-eeee-000000000097"});
    for refused in every_refusal() {
        let rig = armed(Rig::new(files())).await;
        refused.enter(&rig);
        let own = rig.request(get.clone()).await;
        assert_eq!(
            own["status"]["fanStopStatus"]["settings"]["automaticEnabled"], true,
            "{refused:?}"
        );
        let other = rig.request_as(get.clone(), USER, OTHER).await;
        let public = public_status();
        for member in ["settings", "automationState", "automationPauseReason"] {
            assert_eq!(
                other["status"]["fanStopStatus"][member], public[member],
                "{refused:?} {member}"
            );
        }
        assert_eq!(
            other["status"]["fanStopStatus"]["canStop"], false,
            "{refused:?}"
        );
        no_hardware(&rig);
        rig.stop().await;
    }
}

/// The projection admits nothing: a write in the same state is refused as it
/// was, and nothing reaches the mailbox.
#[tokio::test]
async fn a_write_outside_an_admitted_capture_is_still_refused() {
    for refused in every_refusal() {
        let rig = armed(Rig::new(files())).await;
        refused.enter(&rig);
        automation(&rig).await;
        let reply = rig.set(1, value(2, 1)).await;
        assert_eq!(reply["result"]["status"], 2, "{refused:?} {reply}");
        no_hardware(&rig);
        rig.stop().await;
    }
}

/// A fatal admission error in the saved settings view a low-power status
/// read takes ends the exchange as every other capture's does, instead of
/// the status showing the defaults.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn a_fatal_storage_capture_failure_in_a_low_power_status_read_fails_the_exchange() {
    let rig = armed(Rig::new(files())).await;
    Refused::LowPower.enter(&rig);
    rig.custody.storage_fatal.store(true, Ordering::Release);
    let (mut client, server) = duplex(65536);
    let source = rig.source.clone();
    let publications = source.lock().await.publications();
    let served = serve_connection(
        Box::new(SidStream {
            inner: test_stream(server, USER, Fault::None),
            sid: SID.to_owned(),
        }),
        source,
        publications,
        Rc::new(Subscriptions::new(2)),
    );
    let get = json!({"operation": "getStatus", "version": 94, "requestId": "bbbbbbbb-cccc-dddd-eeee-000000000096"});
    let exchange = async {
        crate::service_frame::write_payload(&mut client, &serde_json::to_vec(&get).unwrap())
            .await
            .unwrap();
        crate::service_frame::read_payload(&mut client).await
    };
    let (served, reply) = tokio::join!(served, exchange);
    assert!(
        matches!(served, Err(ExchangeError::Runtime(_))),
        "{served:?}"
    );
    assert!(reply.is_err());
    no_hardware(&rig);
}

/// Managed's `SetGpuClockTuningAsync` runs through `ApplyScopedIntentAsync`,
/// not `ExecuteScopedMutationAsync`, so it takes no pause site: unlike a
/// Performance write, it leaves an armed automatic Stop armed.
#[cfg(feature = "service-gpu-clock-tuning-v1")]
#[tokio::test]
async fn a_gpu_tuning_request_does_not_pause_an_armed_stop() {
    use crate::installed::readiness::gpu_clock_offsets::fake::Fake;
    let fake = Fake::new(0, 0);
    let rig = armed(Rig::new(files())).await;
    crate::installed::readiness::tests::mutation::gpu_clock_tuning::compose(
        &rig,
        &fake,
        Arc::default(),
    );
    let reply = rig
        .request(json!({
            "operation":"setGpuClockTuning","version":94,
            "requestId":"aaaaaaaa-bbbb-cccc-eeee-000000000001",
            "value":{"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}},
            "lifetime":1
        }))
        .await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(fake.current(), (125, 500));
    assert_eq!(automation(&rig).await, (json!(1), json!(0)));
    rig.stop().await;
}
