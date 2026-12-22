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

/// An AC selector other than Balanced enters no manual fans on battery, in
/// managed as in native, and the reconciliation leaves the preset that would
/// have replaced it: neither is written, and the fans stay in firmware
/// Automatic until a preset or fan request changes them.
#[tokio::test]
async fn an_unplug_from_an_ac_preset_enters_no_battery_fans() {
    for (ordinary, selector) in [(2, 2), (0, 5)] {
        let rig = plugged_in(FIXED).await;
        let reply = rig.set(6, value(ordinary, 0)).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        assert_eq!(device(&rig), ([selector; 2], [0; 2]));
        let from = sent(&rig);
        unplug(&rig);
        tick(&rig).await;
        assert_eq!(setters(&rig, from), [], "{selector}");
        assert_eq!(device(&rig), ([selector; 2], [0; 2]));
        assert!(!rig.storage.pending() && !rig.storage.outstanding_fan());
        // An explicit preset is not deferred over Automatic fans, and the
        // fans then enter under it.
        let reply = rig.set(7, value(3, 1)).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        let reply = rig.request(fan_request(8, Some(1), 3700)).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        assert_eq!(
            setters(&rig, from),
            [pair(3, 0), pair(3, 1), target(37)].concat()
        );
        rig.stop().await;
    }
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
/// Automatic is what battery saves. A preset request writes nothing and names
/// the open fan record: it does not wait for a return the user must ask for.
/// The reconciliation returns the fans with that preset.
#[tokio::test]
async fn a_preset_before_the_unplug_is_reconciled_is_no_manual_fan_deferral() {
    let rig = plugged_in(0).await;
    let mut request = fan_request(2, Some(1), 3700);
    request["value"]["lifetime"] = json!(0);
    let reply = rig.request(request).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let from = sent(&rig);
    unplug(&rig);
    let reply = rig.set(3, value(4, 1)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(
        message.contains("OpenBlade still owns a fan change"),
        "{reply}"
    );
    assert_eq!(setters(&rig, from), []);
    tick(&rig).await;
    assert_eq!(setters(&rig, from), pair(6, 0));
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
        .read_cleanup(move |passed, scope| CleanupFresh::capture(custody.clone(), passed, scope));
    let from = sent(&rig);
    rig.stop().await;
    assert_eq!(setters(&rig, from), pair(0, 0));
}
