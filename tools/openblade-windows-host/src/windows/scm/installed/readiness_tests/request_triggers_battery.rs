//! The battery step of a reconciliation (`battery_step`): the saved charge
//! limit and battery protection follow the power source, the saved profiles
//! and the user after performance and fans. Each case drives the rig's
//! reports, saves and lifecycle tick over the in-memory store and scripted
//! mailbox; no hardware or operating-system supplier is reached.
use super::*;

const APPLIED: &str = "The saved charge limit and battery protection were applied and confirmed by independent readback.";
const PAUSED_BATTERY: &str = "Automatic battery profile application is paused because the setting changed outside OpenBlade.";
const CHARGE: &str = "Temporary full charge is active or its state is unknown, so the saved charge limit and battery protection were not applied.";
const BATTERY_DEADLINE: &str =
    "The remaining request time cannot cover the battery change; no setter was submitted.";
const LOST: &str =
    "Battery result lost caller or owner admission; submission evidence is retained.";
/// Protected at 80, 70 and 60 percent, and protection off.
const AT_80: u8 = 0xd0;
const AT_70: u8 = 0xc6;
const AT_60: u8 = 0xbc;
const OFF: u8 = 0x50;

/// The saved profiles with `limit`, and battery protection on AC and on
/// Battery.
fn protected(mut profiles: Value, limit: u8, ac: bool, battery: bool) -> Value {
    profiles["batteryPolicy"]["chargeLimitPercent"] = json!(limit);
    profiles["pluggedIn"]["batteryProtectionEnabled"] = json!(ac);
    profiles["battery"]["batteryProtectionEnabled"] = json!(battery);
    profiles
}
fn saved_profiles(rig: &Rig) -> Value {
    rig.files.document("profiles.json")["profiles"].clone()
}
/// Game's Performance on AC over a saved policy, at Balanced firmware.
fn rig_with(limit: u8, ac: bool, battery: bool) -> Rig {
    let files = files_with_game(json!({"pluggedIn":{"performance":2}}));
    let mut document = files.document("profiles.json");
    document["profiles"] = protected(document["profiles"].take(), limit, ac, battery);
    files.put("profiles.json", document);
    files.commit_configuration();
    rig_at(files, 0)
}
/// `rig_with` after Game's report, with the tick wired.
async fn running(limit: u8, ac: bool, battery: bool) -> Rig {
    let rig = rig_with(limit, ac, battery);
    let applied = report(&rig, 1, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(applied["result"]["status"], 1, "{applied}");
    wired(&rig).await;
    assert_eq!(owed(&rig), None);
    rig
}
fn policy(rig: &Rig) -> u8 {
    rig.port.state.lock().unwrap().battery_raw
}
fn set_policy(rig: &Rig, raw: u8) {
    rig.port.state.lock().unwrap().battery_raw = raw;
}
/// Policy setters (07/12) and full-charge setters (07/0F) sent.
fn setters(rig: &Rig) -> (usize, usize) {
    let s = rig.port.state.lock().unwrap();
    let count = |id| s.sent.iter().filter(|x| (x.0, x.1) == (7, id)).count();
    (count(0x12), count(0x0f))
}
/// The progress of each battery policy row, in order.
fn policy_rows(rig: &Rig) -> Vec<(String, u64)> {
    rig.files
        .read("thermal-mutation.journal")
        .unwrap()
        .unwrap_or_default()
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice::<Value>(line).unwrap())
        .filter(|row| !row["battery"].is_null())
        .map(|row| {
            (
                row["request"].as_str().unwrap().to_owned(),
                row["progress"].as_u64().unwrap(),
            )
        })
        .collect()
}
fn progress(rig: &Rig) -> Vec<u64> {
    policy_rows(rig).into_iter().map(|(_, p)| p).collect()
}

/// A power change applies the new source's battery protection once: one
/// setter under one journaled intent, confirmed by its own reading, and the
/// next tick reads nothing.
#[tokio::test]
async fn a_power_change_applies_the_new_sources_battery_protection_once() {
    let rig = running(80, true, false).await;
    assert_eq!((policy(&rig), setters(&rig)), (AT_80, (0, 0)));
    // The laptop already had the saved policy: no row was written for it.
    assert_eq!(progress(&rig), [0; 0]);
    let ac = rig.port.state.lock().unwrap().actual;
    unplug(&rig);
    tick(&rig).await;
    assert_eq!((policy(&rig), setters(&rig)), (OFF, (1, 0)));
    assert_eq!(owed(&rig), None);
    assert_eq!(progress(&rig), [0, 60, 61, 62]);
    let rows = policy_rows(&rig);
    assert!(
        rows.iter()
            .all(|(id, _)| is_step_request(id) && *id == rows[0].0)
    );
    let shown = rig.get().await;
    let shown = &shown["status"]["confirmedState"]["battery"];
    assert_eq!(shown["protectionEnabled"], false, "{shown}");
    let after = sent(&rig);
    tick(&rig).await;
    assert_eq!(sent(&rig), after);
    replug(&rig, ac);
    tick(&rig).await;
    assert_eq!((policy(&rig), setters(&rig)), (AT_80, (2, 0)));
    assert!(!rig.storage.pending());
    rig.stop().await;
}

/// The first admitted report applies the saved policy over whatever the
/// laptop had, as it does the saved preset.
#[tokio::test]
async fn a_starting_users_report_applies_the_saved_policy_over_another() {
    let rig = rig_with(70, true, true);
    set_policy(&rig, AT_60);
    let applied = report(&rig, 1, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(
        applied["result"],
        json!({"status":1,"message":format!("{RECORDED} {CONFIRMED} {AUTOMATIC} {APPLIED}")})
    );
    assert_eq!((policy(&rig), setters(&rig)), (AT_70, (1, 0)));
    rig.stop().await;
}

/// A user whose activation finds another policy gets their own saved one,
/// even over a change made outside OpenBlade.
#[tokio::test]
async fn an_activation_applies_the_saved_policy_over_drift() {
    const OTHER: &str = "S-1-5-21-111-222-333-1002";
    let rig = running(80, true, true).await;
    *rig.custody.current_sid.lock().unwrap() = OTHER.to_owned();
    // WTS_SESSION_LOGON.
    rig.custody.lifecycle.ingress(SESSION_CHANGE, 5);
    tick(&rig).await;
    set_policy(&rig, AT_60);
    *rig.custody.current_sid.lock().unwrap() = SID.to_owned();
    rig.custody.lifecycle.ingress(SESSION_CHANGE, 5);
    tick(&rig).await;
    assert_eq!((policy(&rig), setters(&rig)), (AT_80, (1, 0)));
    rig.stop().await;
}

/// A save that changes only the charge limit applies it while an application
/// profile is active, and its reply carries the confirmed limit. Without an
/// active application a save applies nothing, as managed.
#[tokio::test]
async fn a_save_applies_a_changed_limit_only_with_an_active_application() {
    for active in [true, false] {
        let rig = rig_with(80, true, true);
        let path = if active {
            r"C:\Games\Game.exe"
        } else {
            r"C:\Tools\Other.exe"
        };
        let first = report(&rig, 1, Some(path)).await;
        assert_eq!(first["result"]["status"], 1, "{first}");
        let saved = rig
            .request(update(2, &protected(saved_profiles(&rig), 70, true, true)))
            .await;
        if active {
            assert_eq!(
                saved["result"],
                json!({"status":1,"message":format!("Profiles were stored. {CONFIRMED} {AUTOMATIC} {APPLIED}")})
            );
            assert_eq!((policy(&rig), setters(&rig)), (AT_70, (1, 0)));
            let shown = rig.get().await;
            let shown = &shown["status"]["confirmedState"]["battery"];
            assert_eq!(shown["chargeLimitPercent"], 70, "{shown}");
        } else {
            assert_eq!(saved["result"], json!({"status":0,"message":STORED}));
            assert_eq!((policy(&rig), setters(&rig)), (AT_80, (0, 0)));
        }
        rig.stop().await;
    }
}

/// A policy changed outside OpenBlade is left alone on every automatic
/// trigger and holds back nothing else, until an explicit request makes a
/// policy OpenBlade's own again.
#[tokio::test]
async fn a_policy_changed_outside_openblade_is_kept_until_an_explicit_request() {
    let rig = running(80, true, false).await;
    let ac = rig.port.state.lock().unwrap().actual;
    set_policy(&rig, AT_60);
    unplug(&rig);
    tick(&rig).await;
    // Performance still followed the power source.
    assert_eq!(
        performance(&rig.get().await),
        &saved_battery_performance(&rig)
    );
    assert_eq!((policy(&rig), setters(&rig)), (AT_60, (0, 0)));
    assert_eq!(owed(&rig), None);
    replug(&rig, ac);
    tick(&rig).await;
    let reply = report(&rig, 2, Some(r"C:\Tools\Other.exe")).await;
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(message.ends_with(PAUSED_BATTERY), "{reply}");
    assert_eq!((policy(&rig), setters(&rig)), (AT_60, (0, 0)));
    // Nothing of the preserved policy is journaled.
    assert_eq!(progress(&rig), [0; 0]);
    let explicit = rig
        .request(battery_request(
            30,
            "setBatteryPolicy",
            json!({"chargeLimitPercent":70}),
        ))
        .await;
    assert_eq!(explicit["result"]["status"], 1, "{explicit}");
    unplug(&rig);
    tick(&rig).await;
    assert_eq!((policy(&rig), setters(&rig)), (OFF, (2, 0)));
    rig.stop().await;
}

/// Performance changed outside OpenBlade pauses performance and fans only:
/// each setting is compared with its own change.
#[tokio::test]
async fn performance_drift_does_not_hold_back_the_battery_policy() {
    let rig = running(80, true, false).await;
    moved(&rig, 5, 0);
    assert_eq!(
        observe(&rig, 1).await["status"]["externalChanges"],
        json!([0])
    );
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(device(&rig).0, [5; 2]);
    assert_eq!((policy(&rig), setters(&rig)), (OFF, (1, 0)));
    // The status shows the confirmed policy although no thermal step has one.
    let shown = rig.get().await;
    let shown = &shown["status"]["confirmedState"]["battery"];
    assert_eq!(shown["protectionEnabled"], false, "{shown}");
    assert_eq!(owed(&rig), None);
    rig.stop().await;
}

/// A temporary full charge nothing here started is neither canceled nor
/// written over, and one that cannot be read counts as on.
#[tokio::test]
async fn a_temporary_charge_that_is_on_or_unreadable_stops_the_step() {
    // 0x80 is no decodable flag byte.
    for flags in [0x04, 0x80] {
        let rig = running(80, true, true).await;
        rig.port.state.lock().unwrap().temporary_raw = flags;
        let saved = rig
            .request(update(2, &protected(saved_profiles(&rig), 70, true, true)))
            .await;
        let message = saved["result"]["message"].as_str().unwrap();
        assert!(message.ends_with(CHARGE), "{saved}");
        assert_eq!((policy(&rig), setters(&rig)), (AT_80, (0, 0)));
        assert_eq!(rig.port.state.lock().unwrap().temporary_raw, flags);
        assert_eq!(progress(&rig), [0; 0]);
        assert_eq!(owed(&rig), None);
        rig.stop().await;
    }
}

/// The user's own temporary charge stays on over the saved policy: a report
/// has nothing to change. On Battery the Service cancels it first, and only
/// then does the saved policy of that source apply: on the same tick, or, when
/// the reconciliation came first, on the next report.
#[tokio::test]
async fn the_users_own_charge_is_canceled_before_the_battery_policy_applies() {
    for canceled_first in [true, false] {
        let rig = running(80, true, false).await;
        let on = rig
            .request(battery_request(30, "setFullChargeOverride", json!(true)))
            .await;
        assert_eq!(on["result"]["status"], 1, "{on}");
        let left = report(&rig, 2, Some(r"C:\Tools\Other.exe")).await;
        assert_eq!(left["result"]["status"], 1, "{left}");
        assert_eq!((policy(&rig), setters(&rig)), (AT_80, (0, 1)));
        unplug(&rig);
        if canceled_first {
            rig.process_power_source().await.unwrap();
            tick(&rig).await;
        } else {
            // Nothing is written over the charge, and the change stays owed.
            tick(&rig).await;
            assert_eq!((policy(&rig), setters(&rig)), (AT_80, (0, 1)));
            assert_eq!(owed(&rig), Some(1));
            rig.process_power_source().await.unwrap();
            report(&rig, 3, Some(r"C:\Tools\Other.exe")).await;
        }
        assert_eq!(rig.port.state.lock().unwrap().temporary_raw, 0);
        assert_eq!((policy(&rig), setters(&rig)), (OFF, (1, 2)));
        assert_eq!(owed(&rig), None);
        rig.stop().await;
    }
}

/// A setter whose reply never confirms leaves its row pending and fences the
/// store: no later trigger sends it again, nor any other setter.
#[tokio::test]
async fn an_unconfirmed_policy_setter_fences_and_is_never_replayed() {
    let rig = running(80, true, false).await;
    let ac = rig.port.state.lock().unwrap().actual;
    rig.port.state.lock().unwrap().battery_bad_ack = true;
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(setters(&rig), (1, 0));
    assert_eq!(progress(&rig), [0, 60]);
    assert!(rig.storage.pending());
    assert_eq!(owed(&rig), None);
    assert_eq!(rig.get().await["status"]["writesBlocked"], true);
    rig.port.state.lock().unwrap().battery_bad_ack = false;
    let before = writes(&rig);
    replug(&rig, ac);
    age(&rig, pace());
    tick(&rig).await;
    report(&rig, 2, Some(r"C:\Tools\Other.exe")).await;
    assert_eq!(writes(&rig), before);
    // The drain reports the submission it cannot settle.
    rig.origin.stop();
    assert!(rig.source.lock().await.drain().await.is_err());
}

/// A step that could not finish its setter and every confirmation read
/// before the shared deadline is refused before the setter. Its intent row is
/// settled as not submitted, the change stays owed, and the next report
/// applies it.
#[tokio::test]
async fn a_step_refused_at_its_pace_submits_nothing_and_is_retried() {
    let rig = rig_with(70, true, true);
    // The thermal steps finish at this pace; the battery step no longer fits.
    rig.port.state.lock().unwrap().latency = Some(std::time::Duration::from_millis(200));
    let paced = report(&rig, 1, Some(r"C:\Games\Game.exe")).await;
    rig.port.state.lock().unwrap().latency = None;
    assert_eq!(
        paced["result"],
        json!({"status":3,"message":format!("{RECORDED} {CONFIRMED} {AUTOMATIC} {BATTERY_DEADLINE}")})
    );
    assert_eq!((policy(&rig), setters(&rig)), (AT_80, (0, 0)));
    assert_eq!(progress(&rig), [0, 6]);
    assert!(!rig.storage.pending());
    assert_eq!(owed(&rig), Some(1));
    let next = report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(next["result"]["status"], 1, "{next}");
    assert_eq!((policy(&rig), setters(&rig)), (AT_70, (1, 0)));
    rig.stop().await;
}

/// A suspend between the thermal steps and the battery step defers it: no
/// reading, no setter, and the resume applies it once.
#[tokio::test]
async fn a_suspend_before_the_battery_step_defers_it() {
    let rig = rig_with(70, true, true);
    let calls = Rc::new(Cell::new(0u32));
    let custody = rig.custody.clone();
    let counted = calls.clone();
    rig.runtime.read_low_power(move || {
        counted.set(counted.get() + 1);
        // One check before each step; only a refused step is checked again.
        if counted.get() == 3 {
            custody.lifecycle.ingress(POWER, SUSPEND);
        }
        custody.lifecycle.low_power()
    });
    let reply = report(&rig, 1, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(
        reply["result"],
        json!({"status":3,"message":format!("{RECORDED} {CONFIRMED} {AUTOMATIC} {LOW_POWER_STEP}")})
    );
    assert_eq!((policy(&rig), setters(&rig)), (AT_80, (0, 0)));
    assert_eq!(progress(&rig), [0; 0]);
    assert_eq!(owed(&rig), Some(0));
    resume(&rig);
    let applied = report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(applied["result"]["status"], 1, "{applied}");
    assert_eq!((policy(&rig), setters(&rig)), (AT_70, (1, 0)));
    assert_eq!(owed(&rig), None);
    rig.stop().await;
}

/// The setter needs the admission its reading was taken under: a controller
/// that appears after the reading stops it before any submission.
#[tokio::test]
async fn a_controller_that_appears_before_the_setter_stops_it() {
    for at in 1..=3 {
        let rig = rig_with(70, true, true);
        let custody = rig.custody.clone();
        rig.port.state.lock().unwrap().on_power = Some(Arc::new(move |read| {
            if read == 3 + at {
                custody.fresh_refuse.store(true, Ordering::Release);
            }
        }));
        let reply = report(&rig, 1, Some(r"C:\Games\Game.exe")).await;
        rig.port.state.lock().unwrap().on_power = None;
        assert_ne!(reply["result"]["status"], 1, "{at}: {reply}");
        assert_eq!((policy(&rig), setters(&rig)), (AT_80, (0, 0)), "{at}");
        assert!(!rig.storage.pending(), "{at}");
        assert!(!progress(&rig).contains(&60), "{at}");
        rig.stop().await;
    }
}

/// A save that makes a temporary limit or protection the saved one ends it
/// (managed `UpdateProfiles`), so the next save is not held at the old value.
#[tokio::test]
async fn a_save_equal_to_a_temporary_value_ends_it() {
    let rig = running(80, true, true).await;
    for (n, operation, value) in [
        (30, "setBatteryPolicy", json!({"chargeLimitPercent":70})),
        (31, "setBatteryProtection", json!(false)),
    ] {
        let reply = rig.request(battery_request(n, operation, value)).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
    }
    assert_eq!(policy(&rig), OFF);
    // The temporary values hold over a save that does not match them.
    let kept = rig
        .request(update(2, &protected(saved_profiles(&rig), 60, true, true)))
        .await;
    assert_eq!(kept["success"], true, "{kept}");
    assert_eq!(policy(&rig), OFF);
    rig.request(update(3, &protected(saved_profiles(&rig), 70, false, true)))
        .await;
    assert_eq!(policy(&rig), OFF);
    let next = rig
        .request(update(4, &protected(saved_profiles(&rig), 60, true, true)))
        .await;
    assert_eq!(next["result"]["status"], 1, "{next}");
    assert_eq!(policy(&rig), AT_60);
    rig.stop().await;
}

/// A policy changed outside OpenBlade is a lasting refusal, so it does not
/// hold back the retry of a fan step refused at its pace.
#[tokio::test]
async fn a_kept_policy_does_not_hold_back_a_thermal_retry() {
    let rig = rig_at(
        files_with_game(serde_json::from_str(PRESET_AND_FIXED).unwrap()),
        0,
    );
    let first = report(&rig, 1, Some(r"C:\Tools\Other.exe")).await;
    assert_eq!(first["result"]["status"], 1, "{first}");
    set_policy(&rig, AT_60);
    rig.port.state.lock().unwrap().latency = Some(std::time::Duration::from_millis(250));
    let paced = report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    rig.port.state.lock().unwrap().latency = None;
    let message = paced["result"]["message"].as_str().unwrap();
    assert!(message.contains(FAN_DEADLINE), "{paced}");
    assert!(message.ends_with(PAUSED_BATTERY), "{paced}");
    assert_eq!(owed(&rig), Some(1));
    report(&rig, 3, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(device(&rig), ([2; 2], [1; 2]));
    assert_eq!((policy(&rig), setters(&rig)), (AT_60, (0, 0)));
    assert_eq!(owed(&rig), None);
    rig.stop().await;
}

/// A refusal of the battery step that may clear by itself retries nothing
/// when a thermal step before it may have submitted without a confirmed end.
#[tokio::test]
async fn a_battery_refusal_replays_no_submitted_thermal_step() {
    let rig = rig_with(70, true, true);
    let custody = rig.custody.clone();
    let retired = AtomicUsize::new(0);
    // A controller appears after the performance step's setters settled and
    // before its final authorization, and refuses every later capture.
    rig.port.state.lock().unwrap().on_mutation_retired = Some(Arc::new(move || {
        if retired.fetch_add(1, Ordering::AcqRel) == 0 {
            custody.controller.store(true, Ordering::Release);
        }
    }));
    let reply = report(&rig, 1, Some(r"C:\Games\Game.exe")).await;
    rig.port.state.lock().unwrap().on_mutation_retired = None;
    rig.custody.controller.store(false, Ordering::Release);
    assert_eq!(reply["result"]["status"], 3, "{reply}");
    assert!(!rig.storage.pending());
    let before = writes(&rig);
    assert!(before > 0);
    assert_eq!(owed(&rig), None);
    report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(writes(&rig), before);
    rig.stop().await;
}

/// Fresh admission lost at any one check up to the step's last: it is not
/// reported as applied, a setter is never sent twice, and one that was
/// refused before its intent row is applied by the next report.
#[tokio::test]
async fn admission_lost_at_any_check_never_replays_a_setter() {
    let (mut unsent, mut sent_once) = (0, 0);
    for at in 1..=200 {
        let rig = running(80, true, true).await;
        rig.custody.refuse_at.store(at, Ordering::Release);
        let saved = rig
            .request(update(2, &protected(saved_profiles(&rig), 70, true, true)))
            .await;
        // The checks after a confirmed step are the status publication's.
        let applied = saved["result"]["status"] == 1;
        rig.custody.fresh_refuse.store(false, Ordering::Release);
        rig.custody.refuse_at.store(0, Ordering::Release);
        let submitted = progress(&rig).contains(&60);
        assert!(setters(&rig).0 <= usize::from(submitted), "{at}");
        if !applied {
            rig.get().await;
            for sequence in 2..=4 {
                report(&rig, sequence, Some(r"C:\Games\Game.exe")).await;
            }
            let rows = progress(&rig);
            assert!(
                rows.iter().filter(|p| **p == 60).count() <= 1,
                "{at}: {rows:?}"
            );
            assert!(setters(&rig).0 <= 1, "{at}");
            if submitted {
                sent_once += 1;
            } else {
                unsent += 1;
            }
        }
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
        if applied {
            assert_eq!(progress(&rig), [0, 60, 61, 62], "{at}");
            assert_eq!(policy(&rig), AT_70);
            break;
        }
    }
    assert!(unsent > 0 && sent_once > 0, "{unsent} {sent_once}");
}

/// A profile whose performance and fans native cannot apply still gets its
/// battery protection, and the status shows it although no thermal step read
/// anything.
#[tokio::test]
async fn a_policy_applies_when_saved_intent_refuses_every_thermal_step() {
    let files = MemoryFiles::default();
    files.profiles(2);
    let mut document = files.document("profiles.json");
    let battery = &mut document["profiles"]["battery"];
    battery["performance"] = json!(3);
    battery["fans"] = json!(2);
    battery["batteryProtectionEnabled"] = json!(false);
    battery["gpuClockTuning"] =
        json!({"enabled":true,"offsets":{"coreMegahertz":10,"memoryMegahertz":20}});
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = rig_at(files, 3);
    rig.port.state.lock().unwrap().actual = 0;
    rig.metadata.store(1, Ordering::Release);
    let reply = report(&rig, 1, Some(r"C:\Tools\Other.exe")).await;
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(message.ends_with(APPLIED), "{reply}");
    assert_eq!((policy(&rig), setters(&rig)), (OFF, (1, 0)));
    // Published by the report itself, before any client asks.
    let published = rig
        .source
        .lock()
        .await
        .publications()
        .unwrap()
        .borrow()
        .active
        .clone();
    let published = serde_json::to_value(published.project_private(Some(SID))).unwrap();
    let shown = &published["confirmedState"]["battery"];
    assert_eq!(shown["protectionEnabled"], false, "{shown}");
    rig.stop().await;
}

/// Runs `act` once the third job of the next reconciliation retired: the
/// battery step's, after performance and fans.
pub(super) fn after_the_battery_step(rig: &Rig, act: impl Fn() + Send + Sync + 'static) {
    let retired = AtomicUsize::new(0);
    rig.port.state.lock().unwrap().on_mutation_retired = Some(Arc::new(move || {
        if retired.fetch_add(1, Ordering::AcqRel) == 2 {
            act();
        }
    }));
}

/// A confirmed setter whose admission is lost before the reply is not
/// reported as applied, and is not sent again.
#[tokio::test]
async fn a_confirmed_setter_without_final_admission_is_not_reported_applied() {
    let rig = rig_with(70, true, true);
    let custody = rig.custody.clone();
    after_the_battery_step(&rig, move || {
        custody.fresh_refuse.store(true, Ordering::Release)
    });
    let reply = report(&rig, 1, Some(r"C:\Games\Game.exe")).await;
    rig.port.state.lock().unwrap().on_mutation_retired = None;
    rig.custody.fresh_refuse.store(false, Ordering::Release);
    // The lighting step that follows has lost the same admission.
    let lighting = if cfg!(feature = "service-lighting-restore-v1") {
        " Current lighting write admission is unavailable."
    } else {
        ""
    };
    assert_eq!(
        reply["result"],
        json!({"status":3,"message":format!("{RECORDED} {CONFIRMED} {AUTOMATIC} {LOST}{lighting}")})
    );
    assert_eq!((policy(&rig), setters(&rig)), (AT_70, (1, 0)));
    assert_eq!(owed(&rig), None);
    report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(setters(&rig), (1, 0));
    rig.stop().await;
}

/// A step that found the policy changed outside OpenBlade has decided: a
/// power notice after its reading does not make it owed.
#[tokio::test]
async fn a_notice_after_a_kept_policy_was_read_owes_nothing() {
    let rig = running(80, true, true).await;
    set_policy(&rig, AT_60);
    let custody = rig.custody.clone();
    after_the_battery_step(&rig, move || custody.lifecycle.ingress(POWER, RESUME));
    let reply = report(&rig, 2, Some(r"C:\Tools\Other.exe")).await;
    rig.port.state.lock().unwrap().on_mutation_retired = None;
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(message.ends_with(PAUSED_BATTERY), "{reply}");
    assert_eq!(owed(&rig), None);
    rig.stop().await;
}
