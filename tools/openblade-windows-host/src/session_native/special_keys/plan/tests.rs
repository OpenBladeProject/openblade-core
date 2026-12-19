//! The plan rows of the managed vectors.
//!
//! `SpecialKeyActionExecutorTests.NativeVectors` runs the real managed
//! `SpecialKeyActionExecutor.ExecuteAsync` for every slot and action kind with
//! a recording Service client and input sender, and records the effects it
//! makes and the failure it throws. A plan this stage serves must make
//! exactly those Service requests; every other plan is a gap and must be an
//! action managed does act on, so the gap is real and never silent.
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

#[test]
fn plans_match_the_effects_managed_makes() {
    let rows = rows();
    assert!(rows.len() > 150, "{}", rows.len());
    let mut failures = Vec::new();
    let (mut served, mut gaps) = (0, 0);
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let action = Action::normalized(kind(row["kind"].as_str().unwrap()), row["value"].as_str());
        let planned = plan(slot(row["slot"].as_str().unwrap()), &action);
        let effects: Vec<&str> = row["expect"]["effects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|effect| effect.as_str().unwrap())
            .collect();
        let failed = !row["expect"]["failure"].is_null();
        let gaming = row["gamingMode"].as_bool();
        let ok = match planned {
            Plan::Nothing => effects.is_empty() && !failed,
            Plan::ValueRequired => effects.is_empty() && failed,
            Plan::CyclePowerMode => {
                served += 1;
                effects == ["CyclePerformanceShortcut:DedicatedButton"] && !failed
            }
            Plan::ToggleGamingMode => {
                served += 1;
                match gaming {
                    // The fresh status reports Gaming mode: one write of the opposite.
                    Some(enabled) => {
                        let write = format!(
                            "ApplyOneShotLaptopControl:GamingMode:{}",
                            if enabled { "False" } else { "True" }
                        );
                        effects == ["GetStatus", write.as_str()] && !failed
                    }
                    // It does not: managed reads and then throws, writing nothing.
                    None => effects == ["GetStatus"] && failed,
                }
            }
            Plan::Unserved(_) => {
                gaps += 1;
                !effects.is_empty() || failed
            }
        };
        if !ok {
            failures.push(format!("{name}: {planned:?} against {effects:?} {failed}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(served >= 20 && gaps >= 100, "{served} {gaps}");
}
