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

/// Fans only the battery profile saves manual: the unplug writes that
/// profile's preset first and enters its fans under it, and the replug
/// returns them with the AC preset.
#[tokio::test]
async fn battery_profile_fans_enter_on_unplug_and_return_on_replug() {
    let rig = plugged_in(FIXED).await;
    let ac = rig.port.state.lock().unwrap().actual;
    let from = sent(&rig);
    unplug(&rig);
    tick(&rig).await;
    let written = setters(&rig, from);
    assert_eq!(written[..4], [pair(3, 0), pair(3, 1)].concat());
    assert_eq!(written[4..].len(), 2, "{written:?}");
    assert_eq!(device(&rig), ([3; 2], [1; 2]));
    let from = sent(&rig);
    replug(&rig, ac);
    tick(&rig).await;
    assert_eq!(setters(&rig, from), pair(0, 0));
    assert_eq!(device(&rig), ([0; 2], [0; 2]));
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
    assert_eq!(device(&rig), ([3; 2], [1; 2]));
    let written = writes(&rig);
    suspend(&rig);
    tick(&rig).await;
    assert_eq!(writes(&rig), written);
    assert!(rig.storage.outstanding_fan());
    resume(&rig);
    tick(&rig).await;
    assert_eq!(device(&rig), ([3; 2], [1; 2]));
    let custody = rig.custody.clone();
    rig.runtime
        .read_cleanup(move |passed, scope| CleanupFresh::capture(custody.clone(), passed, scope));
    let from = sent(&rig);
    rig.stop().await;
    assert_eq!(setters(&rig, from), pair(3, 0));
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
        .read_cleanup(move |passed, scope| CleanupFresh::capture(custody.clone(), passed, scope));
    let from = sent(&rig);
    rig.stop().await;
    assert_eq!(setters(&rig, from), pair(5, 0));
}
