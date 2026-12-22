//! The plan rows of the managed vectors.
//!
//! `SpecialKeyActionExecutorTests.NativeVectors` runs the real managed
//! `SpecialKeyActionExecutor.ExecuteAsync` for every slot and action kind with
//! a recording Service client and input sender, and records the effects it
//! makes and the failure it throws. Every plan must name exactly those
//! effects, so no action managed runs is missing here.
use openblade_domain::special_keys::{ActionKind, Slot};
use serde_json::Value;

use super::{Plan, plan};
use crate::session_native::special_keys::bindings::Action;

const VECTORS: &str = include_str!("../../../../tests/data/special-keys-vectors.json");

fn rows() -> Vec<Value> {
    let root: Value = serde_json::from_str(VECTORS).expect("vectors parse");
    root["plan"].as_array().expect("plan").clone()
}

fn slot(name: &str) -> Slot {
    Slot::ALL
        .into_iter()
        .find(|slot| format!("{slot:?}") == name)
        .unwrap()
}

fn kind(name: &str) -> ActionKind {
    ActionKind::ALL
        .into_iter()
        .find(|kind| kind.name() == name)
        .unwrap()
}

/// The effect names managed's recording client and sender log for a plan, and
/// whether managed then throws. The recorded status reports `gaming` and no
/// lighting effect; `lighting` replays the cycles that have one.
fn managed_effects(plan: Plan<'_>, kind: ActionKind, gaming: Option<bool>) -> (Vec<String>, bool) {
    let one = |effect: String| (vec![effect], false);
    match plan {
        Plan::Nothing => (Vec::new(), false),
        Plan::ValueRequired => (Vec::new(), true),
        Plan::CyclePowerMode => one("CyclePerformanceShortcut:DedicatedButton".into()),
        Plan::ToggleGamingMode => match gaming {
            // The fresh status reports Gaming mode: one write of the opposite.
            Some(enabled) => (
                vec![
                    "GetStatus".into(),
                    format!(
                        "ApplyOneShotLaptopControl:GamingMode:{}",
                        if enabled { "False" } else { "True" }
                    ),
                ],
                false,
            ),
            // It does not: managed reads and then throws, writing nothing.
            None => (vec!["GetStatus".into()], true),
        },
        Plan::CycleLightingEffect => (vec!["GetStatus".into()], true),
        Plan::ToggleMicrophone => one("ToggleMicrophoneMute".into()),
        Plan::Shortcut(text) => one(format!("SendKeyboardShortcut:{text}")),
        Plan::Text(text) => one(format!("SendText:{text}")),
        Plan::Mouse(action) => one(format!("SendMouseAction:Mouse{action:?}")),
        // Managed logs the action, not its key: `media_keys` pins those.
        Plan::Media(_) => one(format!("SendMediaAction:{}", kind.name())),
        Plan::Application(target) => one(format!("Launch:{target}:False")),
        Plan::Website(target) => one(format!("Launch:{target}:True")),
    }
}

#[test]
fn plans_match_the_effects_managed_makes() {
    let rows = rows();
    assert!(rows.len() > 150, "{}", rows.len());
    let mut failures = Vec::new();
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let kind = kind(row["kind"].as_str().unwrap());
        let action = Action::normalized(kind, row["value"].as_str());
        let planned = plan(slot(row["slot"].as_str().unwrap()), &action);
        let effects: Vec<&str> = row["expect"]["effects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|effect| effect.as_str().unwrap())
            .collect();
        let failed = !row["expect"]["failure"].is_null();
        let (expected, fails) = managed_effects(planned, kind, row["gamingMode"].as_bool());
        if expected != effects || fails != failed {
            failures.push(format!("{name}: {planned:?} against {effects:?} {failed}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Managed `SendMediaAction`'s virtual keys.
#[test]
fn media_keys_are_managed_s() {
    for (kind, key) in [
        (ActionKind::MediaPreviousTrack, 0xB1),
        (ActionKind::MediaNextTrack, 0xB0),
        (ActionKind::MediaPlayPause, 0xB3),
        (ActionKind::VolumeMute, 0xAD),
        (ActionKind::VolumeDown, 0xAE),
        (ActionKind::VolumeUp, 0xAF),
    ] {
        let action = Action::normalized(kind, None);
        assert_eq!(plan(Slot::M1, &action), Plan::Media(key), "{kind:?}");
    }
}
