//! Manual fans across an unplug and a replug: the power-source
//! reconciliation applies each side's saved fans and preset with the recipes
//! of that side (`fan_recipe::Plan::select`), as managed
//! `ApplyFullTransitionAsync` does.
use super::*;

const FIXED: i64 = 1;

/// Every fan setter sent from `from` on, as (command, payload).
fn setters(rig: &Rig, from: usize) -> Vec<(u8, Vec<u8>)> {
    rig.port.state.lock().unwrap().sent[from..]
        .iter()
        .filter(|sent| sent.0 == 13 && matches!(sent.1, 1 | 2))
        .map(|sent| (sent.1, sent.2.clone()))
        .collect()
}
fn pair(selector: u8, manual: u8) -> [(u8, Vec<u8>); 2] {
    [
        (2, vec![1, 1, selector, manual]),
        (2, vec![1, 2, selector, manual]),
    ]
}
fn target(value: u8) -> [(u8, Vec<u8>); 2] {
    [(1, vec![1, 1, value]), (1, vec![1, 2, value])]
}
/// A wired Balanced rig on AC whose battery profile (Battery Saver) saves
/// fan mode `battery`.
async fn plugged_in(battery: i64) -> Rig {
    let files = MemoryFiles::default();
    files.profiles(1);
    let mut document = files.document("profiles.json");
    document["profiles"]["battery"]["fans"] = json!(battery);
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = rig_at(files, 0);
    report(&rig, 1, Some(r"C:\Tools\Other.exe")).await;
    wired(&rig).await;
    rig
}

/// A saved Fixed override runs on both sides. Manual fans stay manual, so
/// each reconciliation writes the targets alone and leaves the preset for the
/// return to Automatic (managed's latent performance intent), on battery too.
/// That return then applies the battery preset.
#[tokio::test]
async fn saved_fixed_fans_stay_manual_across_an_unplug_and_a_replug() {
    let rig = plugged_in(0).await;
    let reply = rig.request(fan_request(2, Some(1), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let ac = rig.port.state.lock().unwrap().actual;
    for battery in [true, false, true] {
        let from = sent(&rig);
        if battery {
            unplug(&rig);
        } else {
            replug(&rig, ac);
        }
        tick(&rig).await;
        assert_eq!(setters(&rig, from), target(37), "{battery}");
        assert_eq!(device(&rig), ([0; 2], [1; 2]), "{battery}");
        assert!(!rig.storage.pending());
    }
    let from = sent(&rig);
    let reply = rig.request(fan_request(3, Some(0), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(setters(&rig, from), pair(3, 0));
    rig.stop().await;
}

/// Fans only the battery profile saves manual: the unplug enters them under
/// the selector it finds and leaves that profile's preset for their return to
/// Automatic, as managed's latent performance intent does whatever the fans
/// are now. The replug returns them with the AC preset.
#[tokio::test]
async fn battery_profile_fans_enter_on_unplug_and_return_on_replug() {
    let rig = plugged_in(FIXED).await;
    let ac = rig.port.state.lock().unwrap().actual;
    let from = sent(&rig);
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(setters(&rig, from), [pair(0, 1), target(37)].concat());
    assert_eq!(device(&rig), ([0; 2], [1; 2]));
    // The performance step's own reply is Stored, not a refusal.
    {
        let replies = rig.runtime.step_replies.borrow();
        let statuses: Vec<u8> = replies.iter().map(|reply| reply.status).collect();
        // The battery step's and the lighting step's follow: neither needed
        // a write.
        let lighting = usize::from(cfg!(feature = "service-lighting-restore-v1"));
        assert_eq!(statuses[..], [0, 1, 2, 2][..3 + lighting]);
        assert_eq!(
            replies[0].message,
            "Performance intent was stored and will be applied when fans return to Automatic."
        );
    }
    // The next ticks find nothing owed.
    tick(&rig).await;
    assert_eq!(setters(&rig, from).len(), 4);
    let from = sent(&rig);
    replug(&rig, ac);
    tick(&rig).await;
    assert_eq!(setters(&rig, from), pair(0, 0));
    assert_eq!(device(&rig), ([0; 2], [0; 2]));
    rig.stop().await;
}

/// The look at an interrupted fan change that a serving tick takes before its
/// reconciliation.
async fn look(rig: &Rig) {
    let settle = rig.source.lock().await.settle_open_row().unwrap();
    rig.held(HeldClock::Keep, settle).await.unwrap();
}

/// A replug during the unplug's own fan entry stops it after one setter. The
/// next tick looks first, so the replug's reconciliation runs in that tick
/// over the fans the look proved, and returns them with the AC preset.
#[tokio::test]
async fn a_replug_during_the_unplugs_fan_entry_is_reconciled_in_the_next_tick() {
    let rig = plugged_in(FIXED).await;
    let ac = {
        let mut s = rig.port.state.lock().unwrap();
        s.shared_flag = true;
        s.actual
    };
    unplug(&rig);
    let from = sent(&rig);
    {
        let mut s = rig.port.state.lock().unwrap();
        s.change_power_past_write = Some((s.writes + 1, ac));
    }
    tick(&rig).await;
    assert_eq!(setters(&rig, from), pair(0, 1)[..1]);
    assert!(rig.storage.pending());
    replug(&rig, ac);
    // Without the look the reconciliation is refused and stays owed.
    let from = sent(&rig);
    tick(&rig).await;
    assert_eq!(setters(&rig, from), []);
    assert!(rig.storage.pending());
    look(&rig).await;
    assert!(!rig.storage.pending());
    assert_eq!(setters(&rig, from), []);
    // No notice moves the epoch here: the look itself makes the cause due.
    tick(&rig).await;
    assert_eq!(setters(&rig, from), pair(0, 0));
    assert_eq!(device(&rig), ([0; 2], [0; 2]));
    assert!(!rig.storage.outstanding_fan());
    // Nothing more is owed, and no later look finds anything.
    rig.runtime.age_row_look(std::time::Duration::ZERO);
    let from = sent(&rig);
    look(&rig).await;
    tick(&rig).await;
    assert_eq!(sent(&rig), from);
    rig.stop().await;
}

/// Neither low power nor an operation in flight leaves room for a look:
/// nothing is read until the gate clears, and the next tick looks at once.
#[tokio::test]
async fn an_interrupted_change_is_looked_at_on_resume() {
    let rig = plugged_in(0).await;
    {
        let mut s = rig.port.state.lock().unwrap();
        s.shared_flag = true;
        s.corrupt_ack = Some(s.writes + 1);
    }
    let reply = rig.request(fan_request(2, Some(1), 3700)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    let from = sent(&rig);
    {
        let _held = rig.runtime.hold_mutation_gate();
        look(&rig).await;
        assert_eq!(sent(&rig), from);
    }
    look(&rig).await;
    assert_eq!(sent(&rig), from + 4);
    suspend(&rig);
    let (from, captured) = (sent(&rig), captures(&rig));
    look(&rig).await;
    assert_eq!((sent(&rig), captures(&rig)), (from, captured));
    resume(&rig);
    look(&rig).await;
    assert_eq!(sent(&rig), from + 4);
    let from = sent(&rig);
    // An epoch that moves without a gate also looks at once.
    look(&rig).await;
    assert_eq!(sent(&rig), from);
    unlock(&rig);
    look(&rig).await;
    assert_eq!(sent(&rig), from + 4);
    assert!(rig.storage.pending());
}

/// A preset left waiting on battery owes nothing: the report that finds it
/// is applied by its fan step alone, with no text about unapplied intent.
#[tokio::test]
async fn a_report_whose_battery_preset_waits_is_applied() {
    let rig = rig_at(files_with_game(json!({"battery":{"fans":1}})), 0);
    wired(&rig).await;
    unplug(&rig);
    let from = sent(&rig);
    let reply = report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(!message.contains("not applied"), "{reply}");
    assert!(!message.contains("stored"), "{reply}");
    assert_eq!(setters(&rig, from), [pair(0, 1), target(37)].concat());
    rig.stop().await;
}

/// The preset the unplug left waiting is the one the return to Automatic
/// writes, in its own pair.
#[tokio::test]
async fn the_preset_an_unplug_left_waiting_applies_when_the_fans_return() {
    let rig = plugged_in(FIXED).await;
    unplug(&rig);
    tick(&rig).await;
    let from = sent(&rig);
    let reply = rig.request(fan_request(5, Some(0), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(setters(&rig, from), pair(3, 0));
    rig.stop().await;
}

/// The AC presets whose selector enters no manual fans on battery, each with
/// that selector.
fn ordinary() -> [(Value, u8); 3] {
    let mut custom = value(5, 0);
    custom["customPerformance"] =
        json!({"cpu":1,"gpu":0,"maximumFans":false,"gpuClockOffsets":null});
    [(value(2, 0), 2), (value(0, 0), 5), (custom, 4)]
}
/// A rig unplugged under the AC preset `preset`, whose `selector` enters no
/// manual fans there: the reconciliation wrote nothing.
async fn unplugged_under(preset: Value, selector: u8) -> Rig {
    let rig = plugged_in(FIXED).await;
    let reply = rig.set(6, preset).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(device(&rig), ([selector; 2], [0; 2]));
    let from = sent(&rig);
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(setters(&rig, from), [], "{selector}");
    assert_eq!(device(&rig), ([selector; 2], [0; 2]));
    assert!(!rig.storage.pending() && !rig.storage.outstanding_fan());
    rig
}
fn message(status: &Value) -> &str {
    status["status"]["message"].as_str().unwrap()
}
const UNAPPLIED: &str = "The saved battery settings are not applied. An AC performance selector cannot enter manual fans on battery. Select Automatic fans or a battery preset.";

/// An AC selector other than Balanced enters no manual fans on battery, in
/// managed as in native, and the reconciliation leaves the preset that would
/// have replaced it: neither is written, and the fans stay in firmware
/// Automatic. The status says so. An explicit battery preset is not deferred
/// over Automatic fans, and the fans then enter under it.
#[tokio::test]
async fn an_unplug_from_an_ac_preset_enters_no_battery_fans() {
    for (preset, selector) in ordinary() {
        let rig = unplugged_under(preset, selector).await;
        let status = observe(&rig, 1).await;
        assert!(message(&status).contains(UNAPPLIED), "{selector}: {status}");
        let from = sent(&rig);
        let reply = rig.set(7, value(3, 1)).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        let status = observe(&rig, 2).await;
        assert!(!message(&status).contains(UNAPPLIED), "{status}");
        let reply = rig.request(fan_request(8, Some(1), 3700)).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        assert_eq!(
            setters(&rig, from),
            [pair(3, 0), pair(3, 1), target(37)].concat()
        );
        rig.stop().await;
    }
}

/// Beside saved profiles another writer damaged, the status gives no such
/// advice: both requests it names are refused then.
#[tokio::test]
async fn a_refused_configuration_advises_no_request_it_refuses() {
    let [(preset, selector), ..] = ordinary();
    let rig = unplugged_under(preset, selector).await;
    // An override, which the status shows beside the default profiles.
    let reply = rig.request(fan_request(8, Some(1), 3700)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert!(message(&observe(&rig, 1).await).contains(UNAPPLIED));
    rig.files.put(
        "battery-configuration.commit.json.recovery-required",
        json!({}),
    );
    let status = observe(&rig, 2).await;
    let shown = message(&status);
    assert!(
        shown.starts_with("OpenBlade preserved an unsupported or invalid"),
        "{shown}"
    );
    assert!(!shown.contains(UNAPPLIED), "{shown}");
    assert_eq!(status["status"]["fanOverride"]["value"], 1, "{status}");
    // Neither do clients see it while a refresh is late.
    rig.metadata.fetch_or(OBSERVER_EXPIRES, Ordering::AcqRel);
    let late = rig.get().await;
    assert_eq!(late["status"]["activePowerSource"], 1, "{late}");
    assert_eq!(late["status"]["fanOverride"]["value"], 1, "{late}");
    assert!(!message(&late).contains(UNAPPLIED), "{late}");
    rig.metadata.fetch_and(!OBSERVER_EXPIRES, Ordering::AcqRel);
    rig.stop().await;
}

/// The next application switch counts what such an unplug left as changed
/// outside OpenBlade, as managed does, and writes nothing.
#[tokio::test]
async fn an_application_switch_names_what_an_unplug_left_under_an_ac_preset() {
    for (preset, selector) in ordinary() {
        let rig = unplugged_under(preset, selector).await;
        let status = observe(&rig, 1).await;
        assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
        let from = sent(&rig);
        report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
        assert_eq!(setters(&rig, from), [], "{selector}");
        let status = observe(&rig, 2).await;
        let changed = &status["status"]["externalChanges"];
        assert_eq!(*changed, json!([0, 1]), "{status}");
        rig.stop().await;
    }
}

/// A stay on limited USB-C, or on it and then the full adapter, takes neither
/// setting off that list for good: back on battery the next application
/// switch counts both again, and a reapply writes the battery preset and
/// enters the fans. These are managed's changed settings after each step, but
/// for the full adapter, where managed reconciles the new class and counts
/// none (recorded from managed `ControlCoordinator`). Only a build with
/// thermal convergence serves the reapply.
#[cfg(feature = "service-thermal-convergence-v1")]
#[tokio::test]
async fn a_stay_on_usb_c_keeps_both_settings_an_unplug_left_for_the_reapply() {
    for full in [false, true] {
        let rig = unplugged_under(value(2, 0), 2).await;
        let ac = rig.port.state.lock().unwrap().actual;
        let from = sent(&rig);
        let mut seen = Vec::new();
        report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
        seen.push(changed(&rig, 1).await);
        replug(&rig, 10);
        tick(&rig).await;
        seen.push(changed(&rig, 2).await);
        let next = if full {
            replug(&rig, ac);
            tick(&rig).await;
            r"C:\Tools\Third.exe"
        } else {
            report(&rig, 3, Some(r"C:\Tools\Third.exe")).await;
            r"C:\Games\Game.exe"
        };
        changed(&rig, 3).await;
        unplug(&rig);
        tick(&rig).await;
        report(&rig, 4, Some(next)).await;
        seen.push(changed(&rig, 4).await);
        assert_eq!(seen, [json!([0, 1]), json!([0]), json!([0, 1])], "{full}");
        assert_eq!(setters(&rig, from), [], "{full}");
        // Only this feature serves the reapply.
        if !cfg!(feature = "service-thermal-convergence-v1") {
            rig.stop().await;
            continue;
        }
        let reply = rig
            .request(json!({"operation":"reapplyChangedSettings","version":95,"requestId":"ffffffff-bbbb-cccc-dddd-000000000001"}))
            .await;
        assert_eq!(
            reply["result"],
            json!({"status":1,"message":"OpenBlade reapplied Power mode, Fans from the current settings."}),
            "{full}"
        );
        assert_eq!(
            setters(&rig, from),
            [pair(3, 0), pair(3, 1), target(37)].concat(),
            "{full}"
        );
        assert_eq!(changed(&rig, 5).await, json!([]), "{full}");
        rig.stop().await;
    }
}
/// The same marks where the adapter is classified periodically: they follow
/// the class a round settles on, whether the plug-in's own step read limited
/// USB-C or no class at all. The round that then finds the full adapter clears
/// them, as managed's reconciliation of that class does, and the next unplug
/// leaves both settings again.
#[cfg(feature = "service-power-observation-v1")]
#[tokio::test]
async fn the_settings_an_unplug_left_follow_the_classified_adapter() {
    const USB_C: u8 = 10;
    for first in [Some(USB_C), None] {
        let rig = unplugged_under(value(2, 0), 2).await;
        power_class::compose(&rig);
        let from = sent(&rig);
        let mut seen = Vec::new();
        report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
        seen.push(changed(&rig, 1).await);
        replug(&rig, USB_C);
        for (n, actual) in [(2, first), (3, Some(USB_C)), (4, Some(15))] {
            power_class::adapter(&rig, actual);
            power_class::round(&rig).await;
            seen.push(changed(&rig, n).await);
        }
        power_class::adapter(&rig, Some(15));
        unplug(&rig);
        power_class::round(&rig).await;
        report(&rig, 3, Some(r"C:\Tools\Third.exe")).await;
        seen.push(changed(&rig, 5).await);
        let unread = if first.is_none() {
            json!([0, 1])
        } else {
            json!([0])
        };
        assert_eq!(
            seen,
            [json!([0, 1]), unread, json!([0]), json!([]), json!([0, 1])],
            "{first:?}"
        );
        assert_eq!(setters(&rig, from), [], "{first:?}");
        rig.stop().await;
    }
}
#[cfg(any(
    feature = "service-thermal-convergence-v1",
    feature = "service-power-observation-v1"
))]
async fn changed(rig: &Rig, n: u8) -> Value {
    observe(rig, n).await["status"]["externalChanges"].clone()
}

/// The status stops saying so while a preset the user then selected may have
/// been submitted: the confirmed state is the one before it, and the store
/// refuses both requests the line advises.
#[tokio::test]
async fn an_open_submission_ends_the_line_on_unapplied_battery_settings() {
    for lost in [1, 2] {
        let rig = unplugged_under(value(2, 0), 2).await;
        let status = observe(&rig, 1).await;
        assert!(message(&status).contains(UNAPPLIED), "{lost}: {status}");
        {
            let mut state = rig.port.state.lock().unwrap();
            state.fail_write = Some(state.writes + lost);
        }
        let reply = rig.set(7, value(3, 1)).await;
        assert_eq!(reply["result"]["status"], 2, "{lost}: {reply}");
        assert!(rig.storage.pending(), "{lost}");
        let status = rig.get().await;
        assert!(!message(&status).contains(UNAPPLIED), "{lost}: {status}");
        rig.origin.stop();
        assert!(rig.source.lock().await.drain().await.is_err(), "{lost}");
    }
}

/// The saved values stay shown to clients through a late refresh, so the line
/// that says the laptop does not run them does too, until a submission is
/// open. The status the Service decides from shows neither.
#[tokio::test]
async fn a_late_refresh_keeps_the_line_on_unapplied_battery_settings_for_clients() {
    let rig = unplugged_under(value(2, 0), 2).await;
    let status = observe(&rig, 1).await;
    assert!(message(&status).contains(UNAPPLIED), "{status}");
    rig.metadata.fetch_or(OBSERVER_EXPIRES, Ordering::AcqRel);
    let late = rig.get().await;
    assert_eq!(late["status"]["activePowerSource"], 1, "{late}");
    assert_eq!(late["status"]["desiredState"]["fans"]["value"], FIXED);
    assert_eq!(message(&late).matches(UNAPPLIED).count(), 1, "{late}");
    let decided = {
        let source = rig.source.lock().await;
        let publication = source.publications().unwrap().borrow().clone();
        serde_json::to_value(&publication.active).unwrap()
    };
    assert_eq!(decided["activePowerSource"], 3, "{decided}");
    assert!(!decided["message"].as_str().unwrap().contains(UNAPPLIED));

    rig.metadata.fetch_and(!OBSERVER_EXPIRES, Ordering::AcqRel);
    observe(&rig, 2).await;
    {
        let mut state = rig.port.state.lock().unwrap();
        state.fail_write = Some(state.writes + 1);
    }
    let reply = rig.set(7, value(3, 1)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert!(rig.storage.pending());
    rig.metadata.fetch_or(OBSERVER_EXPIRES, Ordering::AcqRel);
    let late = rig.get().await;
    assert_eq!(late["status"]["activePowerSource"], 1, "{late}");
    assert!(!message(&late).contains(UNAPPLIED), "{late}");
    rig.metadata.fetch_and(!OBSERVER_EXPIRES, Ordering::AcqRel);
    rig.origin.stop();
    assert!(rig.source.lock().await.drain().await.is_err());
}

/// Selecting Automatic fans there writes the preset that waits, from every
/// one of those selectors.
#[tokio::test]
async fn automatic_fans_apply_the_preset_an_unplug_left_under_an_ac_preset() {
    for (preset, selector) in ordinary() {
        let rig = unplugged_under(preset, selector).await;
        let from = sent(&rig);
        let reply = rig.request(fan_request(5, Some(0), 3700)).await;
        assert_eq!(
            reply["result"],
            json!({"status":1,"message":"Fans returned to Automatic with BatterySaver performance, confirmed by independent paired readback."}),
            "{selector}"
        );
        assert_eq!(setters(&rig, from), pair(3, 0), "{selector}");
        assert_eq!(device(&rig), ([3; 2], [0; 2]));
        assert!(!rig.storage.outstanding_fan());
        let status = observe(&rig, 1).await;
        assert!(!message(&status).contains(UNAPPLIED), "{status}");
        rig.stop().await;
    }
}

/// The status names nothing where the battery settings run, or where the
/// saved battery fans are Automatic.
#[tokio::test]
async fn an_unplug_that_applies_the_battery_settings_names_nothing_unapplied() {
    for battery in [FIXED, 0] {
        let rig = plugged_in(battery).await;
        unplug(&rig);
        tick(&rig).await;
        let status = observe(&rig, 1).await;
        assert!(!message(&status).contains(UNAPPLIED), "{battery}: {status}");
        // On external power an AC preset with Automatic fans is no gap.
        replug(&rig, 15);
        tick(&rig).await;
        let reply = rig.set(6, value(2, 0)).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        let status = observe(&rig, 2).await;
        assert!(!message(&status).contains(UNAPPLIED), "{battery}: {status}");
        rig.stop().await;
    }
    // Another program's AC preset is a change outside OpenBlade, not that
    // gap: under Automatic battery fans, and on external power under manual
    // ones.
    let rig = plugged_in(0).await;
    unplug(&rig);
    tick(&rig).await;
    moved(&rig, 2, 0);
    let status = observe(&rig, 3).await;
    assert!(!message(&status).contains(UNAPPLIED), "{status}");
    rig.stop().await;
    let rig = plugged_in(FIXED).await;
    let reply = rig.request(fan_request(9, Some(1), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    moved(&rig, 2, 0);
    let status = observe(&rig, 4).await;
    assert!(!message(&status).contains(UNAPPLIED), "{status}");
    rig.stop().await;
}

/// The preset waits under manual fans, and another program then sets exactly
/// that preset with Automatic fans: a plug-in applies the AC settings, as
/// managed's does, because the preset is one OpenBlade saved. The same preset
/// with manual fans is another program's state, and pauses.
#[tokio::test]
async fn a_plug_in_applies_over_the_waiting_preset_another_program_set() {
    for manual in [0, 1] {
        let rig = plugged_in(FIXED).await;
        let ac = rig.port.state.lock().unwrap().actual;
        unplug(&rig);
        tick(&rig).await;
        assert_eq!(device(&rig), ([0; 2], [1; 2]));
        moved(&rig, 3, manual);
        observe(&rig, 1).await;
        let from = sent(&rig);
        replug(&rig, ac);
        tick(&rig).await;
        let status = observe(&rig, 2).await;
        if manual == 0 {
            assert_eq!(device(&rig), ([0; 2], [0; 2]), "{status}");
            assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
        } else {
            assert_eq!(setters(&rig, from), [], "{status}");
            assert_eq!(status["status"]["externalChanges"], json!([0]), "{status}");
        }
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
    }
}

/// Manual fans OpenBlade entered under Performance on AC keep running on
/// battery, and an explicit battery preset returns them in its own pair. The
/// saved fans stay manual, so the fans count as changed outside OpenBlade, as
/// managed counts them, and an application switch leaves them alone.
#[tokio::test]
async fn a_battery_preset_ends_performance_fans_kept_over_an_unplug() {
    let rig = plugged_in(0).await;
    let reply = rig.set(2, value(2, 1)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let reply = rig.request(fan_request(3, Some(1), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(device(&rig), ([2; 2], [1; 2]));
    let status = observe(&rig, 3).await;
    assert!(!message(&status).contains(UNAPPLIED), "{status}");
    let from = sent(&rig);
    let reply = rig.set(4, value(3, 1)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(setters(&rig, from), pair(3, 0));
    let status = observe(&rig, 1).await;
    assert_eq!(status["status"]["externalChanges"], json!([1]), "{status}");
    assert_eq!(status["status"]["desiredState"]["fans"]["value"], 1);
    report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(setters(&rig, from).len(), 2);
    assert_eq!(device(&rig), ([3; 2], [0; 2]));
    rig.stop().await;
}

/// Manual fans on AC alone return on an unplug through the battery preset's
/// own pair, and the replug enters them again under the AC preset.
#[tokio::test]
async fn a_temporary_fixed_override_ends_at_the_unplug_through_the_battery_preset() {
    let rig = plugged_in(0).await;
    let mut request = fan_request(2, Some(1), 3700);
    request["value"]["lifetime"] = json!(0);
    let reply = rig.request(request).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let from = sent(&rig);
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(setters(&rig, from), pair(3, 0));
    assert_eq!(device(&rig), ([3; 2], [0; 2]));
    assert!(!rig.storage.outstanding_fan());
    rig.stop().await;
}

/// Between that unplug and its reconciliation the fans are still manual, but
/// Automatic is what battery saves. A preset request returns them at once in
/// its own pair, and the reconciliation finds nothing left to write.
#[tokio::test]
async fn a_preset_before_the_unplug_is_reconciled_returns_the_owned_fans() {
    let rig = plugged_in(0).await;
    let mut request = fan_request(2, Some(1), 3700);
    request["value"]["lifetime"] = json!(0);
    let reply = rig.request(request).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let from = sent(&rig);
    unplug(&rig);
    let reply = rig.set(3, value(4, 1)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(setters(&rig, from), pair(6, 0));
    tick(&rig).await;
    assert_eq!(setters(&rig, from).len(), 2);
    let status = observe(&rig, 1).await;
    assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
    rig.stop().await;
}

/// Manual fans set outside OpenBlade, under manual fans the battery profile
/// saves: the unplug takes them over with their targets and leaves the
/// preset, as managed's latent performance intent has no power condition,
/// while an explicit preset is applied, as managed defers one on external
/// power alone.
#[tokio::test]
async fn only_a_reconciliation_leaves_the_preset_under_foreign_manual_fans() {
    for explicit in [false, true] {
        let rig = plugged_in(FIXED).await;
        moved(&rig, 0, 1);
        observe(&rig, 1).await;
        let from = sent(&rig);
        unplug(&rig);
        if explicit {
            let reply = rig.set(4, value(4, 1)).await;
            assert_eq!(reply["result"]["status"], 1, "{reply}");
            assert_eq!(setters(&rig, from), pair(6, 0));
            assert_eq!(device(&rig), ([6; 2], [0; 2]));
        } else {
            tick(&rig).await;
            assert_eq!(setters(&rig, from), target(37));
            assert_eq!(device(&rig), ([0; 2], [1; 2]));
        }
        rig.stop().await;
    }
}

/// The low-power gate writes nothing to manual fans on battery, as managed
/// leaves ordinary manual fans to firmware's own sleep handling; Stop after
/// the resume still owns them, under the Service's cleanup admission.
#[tokio::test]
async fn low_power_leaves_battery_fans_and_stop_hands_them_back() {
    let rig = plugged_in(FIXED).await;
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(device(&rig), ([0; 2], [1; 2]));
    let written = writes(&rig);
    suspend(&rig);
    tick(&rig).await;
    assert_eq!(writes(&rig), written);
    assert!(rig.storage.outstanding_fan());
    resume(&rig);
    tick(&rig).await;
    assert_eq!(device(&rig), ([0; 2], [1; 2]));
    let custody = rig.custody.clone();
    rig.runtime
        .read_cleanup(move |passed, scope| capture_cleanup(custody.clone(), passed, scope));
    let from = sent(&rig);
    rig.origin.stop();
    rig.stop().await;
    assert_eq!(setters(&rig, from), pair(0, 0));
}

/// `plugged_in` with Silent saved, and Fixed fans too where `fixed`, for the
/// plugged-in profile alone.
async fn silent_plugged_in(fixed: bool) -> Rig {
    let files = files_with_profile(0, i32::from(fixed), json!({"pluggedIn":{"performance":2}}));
    let rig = rig_at(files, 0);
    report(&rig, 1, Some(r"C:\Tools\Other.exe")).await;
    wired(&rig).await;
    rig
}

/// Fans the plugged-in profile alone saves manual, under Silent: the unplug
/// returns them with the battery preset's own pair and the replug writes
/// Silent and enters them under it again. An application rule's preset waits
/// for the return to Automatic, and Stop hands the fans back under Silent.
#[tokio::test]
async fn silent_profile_fans_return_on_unplug_and_enter_again_on_replug() {
    let rig = silent_plugged_in(true).await;
    let ac = rig.port.state.lock().unwrap().actual;
    assert_eq!(device(&rig), ([5; 2], [1; 2]));
    let from = sent(&rig);
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(setters(&rig, from), pair(3, 0));
    assert_eq!(device(&rig), ([3; 2], [0; 2]));
    assert!(!rig.storage.outstanding_fan());
    let from = sent(&rig);
    replug(&rig, ac);
    tick(&rig).await;
    assert_eq!(
        setters(&rig, from),
        [pair(5, 0), pair(5, 1), target(37)].concat()
    );
    let from = sent(&rig);
    report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert!(
        setters(&rig, from).iter().all(|(command, _)| *command == 1),
        "{:?}",
        setters(&rig, from)
    );
    assert_eq!(device(&rig), ([5; 2], [1; 2]));
    let from = sent(&rig);
    rig.stop().await;
    assert_eq!(setters(&rig, from), pair(5, 0));
}

/// A saved Fixed override under Silent runs on both sides as targets alone,
/// since an entry under Silent is refused on battery but manual fans keep
/// their selector there. The return on battery applies the battery preset.
#[tokio::test]
async fn silent_fans_stay_manual_across_an_unplug_and_a_replug() {
    let rig = silent_plugged_in(false).await;
    let reply = rig.request(fan_request(2, Some(1), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let ac = rig.port.state.lock().unwrap().actual;
    for battery in [true, false, true] {
        let from = sent(&rig);
        if battery {
            unplug(&rig);
        } else {
            replug(&rig, ac);
        }
        tick(&rig).await;
        assert_eq!(setters(&rig, from), target(37), "{battery}");
        assert_eq!(device(&rig), ([5; 2], [1; 2]), "{battery}");
        assert!(!rig.storage.pending());
    }
    let from = sent(&rig);
    let reply = rig.request(fan_request(3, Some(0), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(setters(&rig, from), pair(3, 0));
    rig.stop().await;
}

/// The low-power gate writes nothing to manual fans under Silent, and Stop
/// after the resume hands them back under it.
#[tokio::test]
async fn low_power_leaves_silent_fans_and_stop_hands_them_back() {
    let rig = silent_plugged_in(true).await;
    let written = writes(&rig);
    suspend(&rig);
    tick(&rig).await;
    assert_eq!(writes(&rig), written);
    assert!(rig.storage.outstanding_fan());
    resume(&rig);
    tick(&rig).await;
    assert_eq!(device(&rig), ([5; 2], [1; 2]));
    let custody = rig.custody.clone();
    rig.runtime
        .read_cleanup(move |passed, scope| capture_cleanup(custody.clone(), passed, scope));
    let from = sent(&rig);
    rig.origin.stop();
    rig.stop().await;
    assert_eq!(setters(&rig, from), pair(5, 0));
}
