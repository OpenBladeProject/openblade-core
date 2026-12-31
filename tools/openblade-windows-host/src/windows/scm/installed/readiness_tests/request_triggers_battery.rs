//! The battery step of a reconciliation (`battery_step`): the saved charge
//! limit and battery protection follow the power source, the saved profiles
//! and the user after performance and fans. Each case drives the rig's
//! reports, saves and lifecycle tick over the in-memory store and scripted
//! mailbox; no hardware or operating-system supplier is reached.
use super::*;

const APPLIED: &str = "The saved charge limit and battery protection were applied and confirmed by independent readback.";
const PAUSED_BATTERY: &str = "Automatic battery profile application is paused because the setting changed outside OpenBlade.";
const CHARGE: &str = "Temporary full charge is active or its state is unknown, so the saved charge limit and battery protection were not applied.";
const UNOFFERED: &str =
    "The saved charge limit is not one this laptop offers, so it was not applied.";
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
/// The changes outside OpenBlade the status reports.
async fn external(rig: &Rig) -> Value {
    rig.get().await["status"]["externalChanges"].clone()
}
fn paused(reply: &Value) -> bool {
    let message = reply["result"]["message"].as_str().unwrap();
    message.ends_with(PAUSED_BATTERY)
}
/// Saves `limit` with protection on at every source.
async fn save_limit(rig: &Rig, n: u8, limit: u8) -> Value {
    rig.request(update(
        n,
        &protected(saved_profiles(rig), limit, true, true),
    ))
    .await
}
/// The other application's path at even sequences, Game's at odd ones: each
/// report in a row is a changed one.
fn alternating(n: i64) -> Option<&'static str> {
    Some(if n % 2 == 0 {
        r"C:\Tools\Other.exe"
    } else {
        r"C:\Games\Game.exe"
    })
}
/// Saved intent on the full adapter that native refuses at every thermal step
/// without a reading, with battery protection off: GPU tuning without its
/// writer and, in a build that runs no curves, a saved curve. Managed admits
/// GPU tuning on an external source only.
#[cfg(not(feature = "service-fan-curve-v1"))]
fn thermally_refused() -> Rig {
    let files = MemoryFiles::default();
    files.profiles(2);
    let mut document = files.document("profiles.json");
    let profile = &mut document["profiles"]["pluggedIn"];
    profile["fans"] = json!(2);
    profile["batteryProtectionEnabled"] = json!(false);
    profile["gpuClockTuning"] =
        json!({"enabled":true,"offsets":{"coreMegahertz":10,"memoryMegahertz":20}});
    files.put("profiles.json", document);
    files.commit_configuration();
    rig_at(files, 2)
}

/// The battery startup ends with the first policy OpenBlade confirmed for the
/// user, although the thermal startup goes on: its steps never compare a
/// reading, because the saved intent alone refuses them (a build without
/// curves) or because a HyperBoost this process did not start stays on. Every
/// later report keeps a policy set outside OpenBlade.
#[tokio::test]
async fn a_confirmed_policy_ends_the_battery_startup_while_the_thermal_one_lasts() {
    for hyperboost in [false, true] {
        if hyperboost && !cfg!(feature = "service-hyperboost-v1") {
            continue;
        }
        #[cfg(feature = "service-fan-curve-v1")]
        if !hyperboost {
            continue;
        }
        let (rig, confirmed) = if hyperboost {
            let rig = rig_with(70, true, true);
            moved(&rig, 7, 0);
            (rig, AT_70)
        } else {
            #[cfg(feature = "service-fan-curve-v1")]
            unreachable!();
            #[cfg(not(feature = "service-fan-curve-v1"))]
            (thermally_refused(), OFF)
        };
        report(&rig, 1, alternating(1)).await;
        assert_eq!((policy(&rig), setters(&rig)), (confirmed, (1, 0)));
        set_policy(&rig, AT_60);
        for n in 2..=4 {
            let kept = report(&rig, n, alternating(n)).await;
            assert!(paused(&kept), "{hyperboost} {n}: {kept}");
            assert_eq!((policy(&rig), setters(&rig)), (AT_60, (1, 0)));
        }
        assert_eq!(progress(&rig), [0, 60, 61, 62]);
        rig.stop().await;
    }
}

/// An explicit policy OpenBlade confirmed before the user's first
/// reconciliation ends the battery startup too: that reconciliation keeps
/// what was set outside OpenBlade since.
#[tokio::test]
async fn an_explicit_policy_ends_the_battery_startup() {
    let rig = rig_with(80, true, true);
    let explicit = rig
        .request(battery_request(
            30,
            "setBatteryPolicy",
            json!({"chargeLimitPercent":70}),
        ))
        .await;
    assert_eq!(explicit["result"]["status"], 1, "{explicit}");
    set_policy(&rig, AT_60);
    let kept = report(&rig, 1, alternating(1)).await;
    assert!(paused(&kept), "{kept}");
    assert_eq!((policy(&rig), setters(&rig)), (AT_60, (1, 0)));
    rig.stop().await;
}

/// A startup step refused at its pace is owed for two retries and then
/// dropped, with the battery startup still open: the next changed report
/// applies the saved policy instead of calling the untouched firmware value
/// changed outside OpenBlade.
#[tokio::test]
async fn a_startup_policy_refused_at_its_pace_is_applied_by_a_later_trigger() {
    let rig = rig_with(70, true, true);
    rig.port.state.lock().unwrap().latency = Some(std::time::Duration::from_millis(200));
    for (n, left) in [(1, Some(1)), (2, Some(2)), (3, None)] {
        let paced = report(&rig, n, Some(r"C:\Games\Game.exe")).await;
        let message = paced["result"]["message"].as_str().unwrap();
        assert!(message.ends_with(BATTERY_DEADLINE), "{n}: {paced}");
        assert_eq!(owed(&rig), left, "{n}");
    }
    rig.port.state.lock().unwrap().latency = None;
    assert_eq!(progress(&rig), [0, 6, 0, 6, 0, 6]);
    assert_eq!((policy(&rig), setters(&rig)), (AT_80, (0, 0)));
    let applied = report(&rig, 4, alternating(4)).await;
    assert_eq!(applied["result"]["status"], 1, "{applied}");
    assert_eq!((policy(&rig), setters(&rig)), (AT_70, (1, 0)));
    // That ended the startup.
    set_policy(&rig, AT_60);
    let kept = report(&rig, 5, alternating(5)).await;
    assert!(paused(&kept), "{kept}");
    assert_eq!((policy(&rig), setters(&rig)), (AT_60, (1, 0)));
    rig.stop().await;
}

/// A temporary full charge nothing here owns, such as the user's own over a
/// Service restart, stops the startup step. Once it ended, the next trigger
/// applies the saved policy, whatever firmware kept: a report, a power change
/// that finds the other source's saved policy, or a save.
#[tokio::test]
async fn a_startup_policy_under_a_foreign_charge_is_applied_once_it_ended() {
    // Firmware keeps 80 percent.
    for (limit, battery, by) in [
        (70, true, "a report"),
        (80, false, "an unplug"),
        (80, true, "a save"),
    ] {
        let rig = rig_with(limit, true, battery);
        rig.port.state.lock().unwrap().temporary_raw = 0x04;
        let first = report(&rig, 1, alternating(1)).await;
        let message = first["result"]["message"].as_str().unwrap();
        assert!(message.ends_with(CHARGE), "{by}: {first}");
        wired(&rig).await;
        assert_eq!((policy(&rig), setters(&rig)), (AT_80, (0, 0)), "{by}");
        rig.port.state.lock().unwrap().temporary_raw = 0;
        let expected = match by {
            "a report" => {
                report(&rig, 2, alternating(2)).await;
                AT_70
            }
            "an unplug" => {
                unplug(&rig);
                tick(&rig).await;
                OFF
            }
            _ => {
                let saved = save_limit(&rig, 2, 70).await;
                assert_eq!(saved["result"]["status"], 1, "{saved}");
                AT_70
            }
        };
        assert_eq!((policy(&rig), setters(&rig)), (expected, (1, 0)), "{by}");
        rig.stop().await;
    }
}

/// A saved limit this laptop does not offer applies nothing at startup, and
/// the save that corrects it applies over the firmware value.
#[tokio::test]
async fn a_corrected_startup_limit_is_applied_by_its_save() {
    let rig = rig_with(85, true, true);
    set_policy(&rig, AT_60);
    let first = report(&rig, 1, alternating(1)).await;
    let message = first["result"]["message"].as_str().unwrap();
    assert!(message.ends_with(UNOFFERED), "{first}");
    assert_eq!(setters(&rig), (0, 0));
    let saved = save_limit(&rig, 2, 70).await;
    assert_eq!(saved["result"]["status"], 1, "{saved}");
    assert_eq!((policy(&rig), setters(&rig)), (AT_70, (1, 0)));
    rig.stop().await;
}

/// A competing controller that drops the startup reconciliation ends the
/// battery startup with it: what the user chose there is kept once it left.
#[tokio::test]
async fn a_controller_dropped_startup_keeps_the_policy_it_left() {
    let rig = rig_with(70, true, true);
    rig.custody.controller.store(true, Ordering::Release);
    let refused = report(&rig, 1, alternating(1)).await;
    assert_eq!(refused["result"]["status"], 2, "{refused}");
    set_policy(&rig, AT_60);
    rig.custody.controller.store(false, Ordering::Release);
    // The refused report recorded no application, so this one is changed.
    let kept = report(&rig, 2, alternating(1)).await;
    assert!(paused(&kept), "{kept}");
    assert_eq!((policy(&rig), setters(&rig)), (AT_60, (0, 0)));
    rig.stop().await;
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
    assert_eq!(external(&rig).await, json!([2]));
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
    assert_eq!(external(&rig).await, json!([]));
    unplug(&rig);
    tick(&rig).await;
    assert_eq!((policy(&rig), setters(&rig)), (OFF, (2, 0)));
    rig.stop().await;
}

/// While the temporary charge cannot be read, a policy changed outside
/// OpenBlade is kept as ever but not published: managed's tracker compares no
/// battery without it. The next step that reads both publishes the change.
#[tokio::test]
async fn a_kept_policy_is_published_once_the_temporary_charge_is_read() {
    // A getter without an answer, and one with no decodable flag byte.
    for silent in [true, false] {
        let rig = running(80, true, false).await;
        let ac = rig.port.state.lock().unwrap().actual;
        let readable = rig.port.state.lock().unwrap().temporary_raw;
        {
            let mut s = rig.port.state.lock().unwrap();
            s.temporary_fail_read = silent;
            s.temporary_raw = if silent { readable } else { 0x80 };
        }
        set_policy(&rig, AT_60);
        unplug(&rig);
        tick(&rig).await;
        let reply = report(&rig, 2, Some(r"C:\Tools\Other.exe")).await;
        assert!(paused(&reply), "{reply}");
        assert_eq!(external(&rig).await, json!([]));
        {
            let mut s = rig.port.state.lock().unwrap();
            s.temporary_fail_read = false;
            s.temporary_raw = readable;
        }
        replug(&rig, ac);
        tick(&rig).await;
        assert_eq!(external(&rig).await, json!([2]));
        assert_eq!((policy(&rig), setters(&rig)), (AT_60, (0, 0)));
        assert_eq!(progress(&rig), [0; 0]);
        rig.stop().await;
    }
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

/// A later look settles the policy of an interrupted automatic step without
/// sending a setter, and the periodic reading says the same of it. The new
/// policy is OpenBlade's own, so the next power change follows the saved
/// intent. The old one is applied by the next power change that calls for it,
/// and by nothing before.
#[tokio::test]
async fn a_look_settles_an_interrupted_policy_step() {
    for landed in [true, false] {
        let rig = running(80, true, false).await;
        let ac = rig.port.state.lock().unwrap().actual;
        let before = policy(&rig);
        rig.port.state.lock().unwrap().battery_bad_ack = true;
        unplug(&rig);
        tick(&rig).await;
        rig.port.state.lock().unwrap().battery_bad_ack = false;
        assert!(rig.storage.pending() && policy(&rig) == OFF);
        if !landed {
            set_policy(&rig, before);
            // The earlier policy counts once the laptop cannot report it over
            // a setter that landed.
            rig.runtime.age_row_look(Duration::from_millis(2250));
        }
        assert_eq!(external(&rig).await, json!([]));
        fan_settlement::look(&rig).await;
        assert!(!rig.storage.pending(), "{landed}");
        assert_eq!(setters(&rig), (1, 0), "{landed}");
        assert_eq!(progress(&rig), [0, 60, 90]);
        assert_eq!(external(&rig).await, json!([]));
        tick(&rig).await;
        assert_eq!(setters(&rig), (1, 0), "{landed}");
        replug(&rig, ac);
        tick(&rig).await;
        let sent = if landed { 2 } else { 1 };
        assert_eq!((policy(&rig), setters(&rig)), (before, (sent, 0)));
        unplug(&rig);
        tick(&rig).await;
        assert_eq!((policy(&rig), setters(&rig)), (OFF, (sent + 1, 0)));
        rig.stop().await;
    }
}

/// A startup policy that a look finds in place ends the battery startup, as
/// its own readback would have: a policy set outside OpenBlade since is kept.
#[tokio::test]
async fn a_look_that_finds_the_startup_policy_ends_the_startup() {
    let rig = rig_with(70, true, true);
    rig.port.state.lock().unwrap().battery_bad_ack = true;
    report(&rig, 1, alternating(1)).await;
    rig.port.state.lock().unwrap().battery_bad_ack = false;
    assert_eq!((policy(&rig), progress(&rig)), (AT_70, vec![0, 60]));
    fan_settlement::look(&rig).await;
    assert!(!rig.storage.pending());
    set_policy(&rig, AT_60);
    let kept = report(&rig, 2, alternating(2)).await;
    assert!(paused(&kept), "{kept}");
    assert_eq!((policy(&rig), setters(&rig)), (AT_60, (1, 0)));
    rig.stop().await;
}

/// What a test does inside the setter, told whether Windows is on battery.
type During = fn(&Custody, bool);
/// The policy an automatic step writes while `during` runs inside its setter,
/// and the rows it leaves: by a save, as the setter is sent (after row 60);
/// by an unplug, at the first confirmation reading (after row 61). Captures
/// pin the lifecycle epoch, as the Service's do.
async fn written_with(save: bool, during: During) -> (Rig, u8) {
    let rig = running(80, true, false).await;
    rig.custody.pinned_fresh.store(true, Ordering::Release);
    let custody = rig.custody.clone();
    if save {
        let setter = writes(&rig) + 1;
        rig.port.state.lock().unwrap().before_write = Some(Arc::new(move |number| {
            if number == setter {
                during(&custody, false);
            }
        }));
        rig.request(update(2, &protected(saved_profiles(&rig), 70, true, false)))
            .await;
        rig.port.state.lock().unwrap().before_write = None;
    } else {
        let readings = AtomicUsize::new(0);
        rig.port.state.lock().unwrap().battery_getter_hook = Some(Arc::new(move |command, _| {
            if command == 0x92 && readings.fetch_add(1, Ordering::AcqRel) == 1 {
                during(&custody, true);
            }
        }));
        unplug(&rig);
        tick(&rig).await;
        rig.port.state.lock().unwrap().battery_getter_hook = None;
    }
    (rig, if save { AT_70 } else { OFF })
}
/// A power notice as native ingress delivers it: Windows' power source is
/// sampled first.
fn power_notice_on(custody: &Custody, battery: bool, event: u32) {
    let kind = if battery { 1 } else { 2 };
    custody.lifecycle.observe_power_kind(Some(kind));
    custody.lifecycle.ingress(POWER, event);
}

/// A battery percentage inside the automatic setter changes nothing it
/// depends on: the readback confirms it, nothing is fenced and the next
/// trigger still writes.
#[tokio::test]
async fn a_battery_percentage_does_not_fence_the_setter() {
    for save in [false, true] {
        let (rig, expected) = written_with(save, |custody, battery| {
            power_notice_on(custody, battery, POWER_STATUS)
        })
        .await;
        assert_eq!(progress(&rig), [0, 60, 61, 62], "{save}");
        assert_eq!((policy(&rig), setters(&rig)), (expected, (1, 0)), "{save}");
        assert!(!rig.storage.pending(), "{save}");
        assert_eq!(owed(&rig), None, "{save}");
        if save {
            unplug(&rig);
        } else {
            replug(&rig, 15);
        }
        age(&rig, pace());
        tick(&rig).await;
        assert_eq!(setters(&rig), (2, 0), "{save}");
        rig.stop().await;
    }
}

/// An unplug or replug, a suspend, a lock, another user and a refused Service
/// admission inside the setter still leave it unsettled: the store is fenced
/// and no later trigger sends a policy again.
#[tokio::test]
async fn a_change_during_the_setter_still_fences_it() {
    let changes: [(&str, During); 5] = [
        ("another source", |custody, battery| {
            power_notice_on(custody, !battery, POWER_STATUS)
        }),
        ("a suspend", |custody, battery| {
            power_notice_on(custody, battery, SUSPEND)
        }),
        // WTS_SESSION_LOCK; every write admission refuses a locked console.
        ("a lock", |custody, _| {
            custody.console_locked.store(true, Ordering::Release);
            custody.lifecycle.ingress(SESSION_CHANGE, 7);
        }),
        // WTS_SESSION_LOGON; the capture's own session and user checks refuse.
        ("another user", |custody, _| {
            custody.lifecycle.ingress(SESSION_CHANGE, 5);
            custody.fresh_refuse.store(true, Ordering::Release);
        }),
        ("a controller", |custody, battery| {
            power_notice_on(custody, battery, POWER_STATUS);
            custody.controller.store(true, Ordering::Release);
        }),
    ];
    for (name, during) in changes {
        for save in [false, true] {
            let case = format!("{name}, save {save}");
            let (rig, _) = written_with(save, during).await;
            let rows: &[u64] = if save { &[0, 60] } else { &[0, 60, 61] };
            assert_eq!(progress(&rig), rows, "{case}");
            assert!(rig.storage.pending(), "{case}");
            rig.custody.fresh_refuse.store(false, Ordering::Release);
            rig.custody.controller.store(false, Ordering::Release);
            rig.custody.console_locked.store(false, Ordering::Release);
            resume(&rig);
            let before = writes(&rig);
            for n in 2..=3 {
                age(&rig, pace());
                tick(&rig).await;
                report(&rig, n, alternating(n)).await;
            }
            assert_eq!((writes(&rig), setters(&rig)), (before, (1, 0)), "{case}");
            // The drain reports the submission it cannot settle.
            rig.origin.stop();
            assert!(rig.source.lock().await.drain().await.is_err(), "{case}");
        }
    }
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

/// A save over a policy changed outside OpenBlade keeps it, as every other
/// automatic trigger does; the saved limit is only stored.
#[tokio::test]
async fn a_save_keeps_a_policy_changed_outside_openblade() {
    let rig = running(80, true, true).await;
    set_policy(&rig, AT_60);
    let saved = save_limit(&rig, 2, 70).await;
    assert_eq!(saved["result"]["status"], 0, "{saved}");
    assert!(paused(&saved), "{saved}");
    assert_eq!((policy(&rig), setters(&rig)), (AT_60, (0, 0)));
    assert_eq!(progress(&rig), [0; 0]);
    rig.stop().await;
}

/// A save asks no pause of its own before its steps, so the battery step's is
/// what holds the setter back while another laptop control's setter is
/// unresolved: nothing is read or sent for the policy.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[tokio::test]
async fn a_save_the_one_shot_record_paused_sends_no_policy() {
    use super::super::super::super::one_shot::{PAUSED as RECORD_PAUSED, pend};
    let rig = running(80, true, true).await;
    pend(&rig).await;
    let before = (setters(&rig), sent(&rig));
    let saved = save_limit(&rig, 2, 70).await;
    assert_eq!(
        saved["result"],
        json!({"status":0,"message":format!("Profiles were stored. {RECORD_PAUSED}")})
    );
    assert_eq!(policy(&rig), AT_80);
    assert_eq!((setters(&rig), sent(&rig)), before);
    assert_eq!(progress(&rig), [0; 0]);
    rig.stop().await;
}

/// A boundary that passes during a step refused for a lasting reason keeps
/// the change owed, since the refusal may belong to the time before it: one
/// that moved the low-power gate defers it with no retry spent, and one that
/// moved only the admission epoch spends one. The next report applies it.
#[tokio::test]
async fn a_boundary_during_a_refused_step_keeps_the_change_owed() {
    let boundaries: [(&[u32], _, _); 2] = [
        (&[SUSPEND, RESUME], Some(0), LOW_POWER_STEP),
        (&[POWER_STATUS], Some(1), CHARGE),
    ];
    for (events, left, said) in boundaries {
        let rig = rig_with(70, true, true);
        rig.port.state.lock().unwrap().temporary_raw = 0x04;
        report(&rig, 1, alternating(1)).await;
        wired(&rig).await;
        assert_eq!(owed(&rig), None);
        let custody = rig.custody.clone();
        after_the_battery_step(&rig, move || {
            for event in events {
                custody.lifecycle.ingress(POWER, *event);
            }
        });
        let refused = report(&rig, 2, alternating(2)).await;
        rig.port.state.lock().unwrap().on_mutation_retired = None;
        let message = refused["result"]["message"].as_str().unwrap();
        assert!(message.ends_with(said), "{refused}");
        assert_eq!(owed(&rig), left, "{events:?}");
        rig.port.state.lock().unwrap().temporary_raw = 0;
        // The same application: only the owed change runs.
        report(&rig, 3, alternating(2)).await;
        assert_eq!((policy(&rig), setters(&rig)), (AT_70, (1, 0)));
        assert_eq!(owed(&rig), None);
        rig.stop().await;
    }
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
/// reported as applied, a setter is never sent twice, and a stored change
/// that was refused before its intent row is applied: by the next report
/// while it is owed, and otherwise by the next changed one.
/// Every `PARTS`th check from `first` on, until the step passes them all.
async fn never_replays_from(first: usize) {
    let (mut unsent, mut sent_once) = (0, 0);
    for at in (first..=200).step_by(PARTS) {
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
            let left = owed(&rig);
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
                let stored = saved_profiles(&rig)["batteryPolicy"]["chargeLimitPercent"] == 70;
                let expected = |applied| if stored && applied { AT_70 } else { AT_80 };
                assert_eq!(policy(&rig), expected(left.is_some()), "{at}: {saved}");
                report(&rig, 5, Some(r"C:\Tools\Other.exe")).await;
                assert_eq!(policy(&rig), expected(true), "{at}: {saved}");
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
/// The checks are shared out, so that no test takes minutes. Together the
/// tests lose the admission at each one. A second a check is too long for
/// every lane that runs these tests, so one lane asks for them by name.
const PARTS: usize = 6;
macro_rules! lost_at_any_check {
    ($($name:ident: $first:literal),+ $(,)?) => {
        const _: () = assert!([$($first),+].len() == PARTS);
        $(#[tokio::test]
        #[ignore = "long: run with --ignored"]
        async fn $name() {
            never_replays_from($first).await;
        })+
    };
}
lost_at_any_check! {
    admission_lost_at_any_check_1: 1,
    admission_lost_at_any_check_2: 2,
    admission_lost_at_any_check_3: 3,
    admission_lost_at_any_check_4: 4,
    admission_lost_at_any_check_5: 5,
    admission_lost_at_any_check_6: 6,
}

/// A profile whose performance and fans native cannot apply still gets its
/// battery protection, and the status shows it although no thermal step read
/// anything.
#[cfg(not(feature = "service-fan-curve-v1"))]
#[tokio::test]
async fn a_policy_applies_when_saved_intent_refuses_every_thermal_step() {
    let rig = thermally_refused();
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
