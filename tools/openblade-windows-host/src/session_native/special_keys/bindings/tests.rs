//! The binding rows of the managed vectors.
//!
//! `SpecialKeyActionExecutorTests.NativeVectors` records, from the real managed
//! code, the normalized action, the default-override rule and the driver-mode
//! rule for each action (`binding`), and the bindings
//! `SpecialKeyBindingSource` reads from each preference file text
//! (`preference`). Each row must match managed; `BINDING_DIFFERENCES` names
//! the rows where native deliberately differs. The shared preference vectors
//! (`ui_preferences`) add every member of the file.
use openblade_domain::special_keys::{ActionKind, SLOT_COUNT, Slot};
use serde_json::Value;

use super::{Action, Bindings, MAXIMUM_BYTES, Unreadable, parse};

const VECTORS: &str = include_str!("../../../../tests/data/special-keys-vectors.json");

const BINDING_DIFFERENCES: &[(&str, &str)] = &[(
    "text/cut inside a pair",
    // The recorded value ends in half a surrogate pair, which a Rust string
    // (and the UTF-8 vector file) cannot hold; native drops the half pair.
    "a value cut inside a surrogate pair drops the half pair",
)];

fn section(name: &str) -> Vec<Value> {
    let root: Value = serde_json::from_str(VECTORS).expect("vectors parse");
    root[name].as_array().expect("section").clone()
}

fn kind_named(name: &str) -> ActionKind {
    ActionKind::ALL
        .into_iter()
        .find(|kind| kind.name() == name)
        .unwrap_or_else(|| panic!("kind {name}"))
}

#[test]
fn binding_rows_match_managed() {
    let rows = section("binding");
    let mut failures = Vec::new();
    assert!(rows.len() > 120, "{}", rows.len());
    for row in rows {
        let name = row["name"].as_str().unwrap();
        if let Some((_, reason)) = BINDING_DIFFERENCES.iter().find(|(case, _)| *case == name) {
            assert!(!reason.is_empty());
            continue;
        }
        let kind = row["kind"].as_i64().unwrap();
        let value = row["value"].as_str();
        let expect = &row["expect"];
        let action = match usize::try_from(kind)
            .ok()
            .and_then(|kind| ActionKind::ALL.get(kind))
        {
            Some(&kind) => Action::normalized(kind, value),
            // An undefined kind is Default with no value, as the reader decides.
            None => Action::DEFAULT,
        };
        if action.kind.name() != expect["kind"].as_str().unwrap() {
            failures.push(format!("{name}: kind {:?}", action.kind));
        }
        // Managed `Normalize` keeps an undefined kind's value; the reader and
        // this stage drop it, and nothing reads a Default action's value.
        let keeps_value =
            action.kind != ActionKind::Default || usize::try_from(kind).is_ok_and(|k| k < 24);
        if keeps_value && action.value.as_deref() != expect["value"].as_str() {
            failures.push(format!("{name}: value"));
        }
        if action.overrides_default() != expect["overrides"].as_bool().unwrap() {
            failures.push(format!("{name}: overrides {}", action.overrides_default()));
        }
        let driver = expect["driver"].as_array().unwrap();
        for slot in Slot::ALL {
            let bindings = {
                let mut bindings = Bindings::default();
                bindings.0[slot.index()] = action.clone();
                bindings
            };
            if (bindings.driver_mode_slots() & slot.flag() != 0)
                != driver[slot.index()].as_bool().unwrap()
            {
                failures.push(format!("{name}: driver {slot:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn preference_rows_match_managed() {
    let rows = section("preference");
    let mut failures = Vec::new();
    assert!(rows.len() > 60, "{}", rows.len());
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let file = row["file"].as_str();
        let got = parse(file.map(str::as_bytes));
        match (&row["expect"], got) {
            (Value::String(text), Err(Unreadable)) => assert_eq!(text, "Unreadable"),
            (Value::Array(actions), Ok(bindings)) => {
                assert_eq!(actions.len(), SLOT_COUNT);
                for slot in Slot::ALL {
                    let want = &actions[slot.index()];
                    let got = bindings.action(slot);
                    if (got.kind, got.value.as_deref())
                        != (
                            kind_named(want["kind"].as_str().unwrap()),
                            want["value"].as_str(),
                        )
                    {
                        failures.push(format!("{name} {slot:?}: {file:?}"));
                    }
                }
            }
            (want, got) => failures.push(format!(
                "{name}: managed {want}, native {}: {file:?}",
                got.is_ok()
            )),
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn an_oversize_file_is_unreadable_and_a_bom_is_allowed() {
    let padding = " ".repeat(MAXIMUM_BYTES as usize);
    let oversize = format!("{{}}{padding}");
    assert_eq!(parse(Some(oversize.as_bytes())), Err(Unreadable));
    let exact = format!("{{}}{}", " ".repeat(MAXIMUM_BYTES as usize - 2));
    assert!(parse(Some(exact.as_bytes())).is_ok());
    let bom = b"\xEF\xBB\xBF{\"specialKeyBindings\":[{\"slot\":\"M2\",\"action\":{\"kind\":\"Disabled\"}}]}";
    assert_eq!(
        parse(Some(bom)).unwrap().action(Slot::M2).kind,
        ActionKind::Disabled
    );
    assert_eq!(parse(Some(b"\xFF\xFE{}")), Err(Unreadable));
}

#[test]
fn a_value_cut_inside_a_surrogate_pair_drops_the_half_pair() {
    let value = format!("{}\u{1F600}", "a".repeat(249));
    let action = Action::normalized(ActionKind::TypeText, Some(&value));
    assert_eq!(action.value, Some("a".repeat(249)));
    let exact = format!("{}\u{1F600}", "a".repeat(248));
    let action = Action::normalized(ActionKind::TypeText, Some(&exact));
    assert_eq!(action.value.as_deref(), Some(exact.as_str()));
}

#[test]
fn an_input_member_that_does_not_bind_fails_the_read_and_others_do_not() {
    let tail = r#""specialKeyBindings":[{"slot":"M1","action":{"kind":"Disabled"}}]}"#;
    for other in ["\"snapTapEnabled\":\"yes\",", "\"snapTapBackend\":true,"] {
        let file = ["{", other, tail].concat();
        assert_eq!(parse(Some(file.as_bytes())), Err(Unreadable), "{other}");
    }
    // Members only the Tray reads are not bound here, as in managed.
    let file = ["{\"theme\":\"Purple\",\"x\":\"\\ud800\",", tail].concat();
    let bindings = parse(Some(file.as_bytes())).unwrap();
    assert_eq!(bindings.action(Slot::M1).kind, ActionKind::Disabled);
}

#[test]
fn every_kind_reads_by_its_managed_name() {
    for kind in ActionKind::ALL {
        let file = format!(
            r#"{{"specialKeyBindings":[{{"slot":"m2","action":{{"kind":"{}"}}}}]}}"#,
            kind.name().to_ascii_lowercase()
        );
        let bindings = parse(Some(file.as_bytes())).unwrap();
        assert_eq!(bindings.action(Slot::M2).kind, kind);
    }
}

/// Every row of the shared preference vectors, which the managed source read.
#[test]
fn the_shared_preference_rows_match_managed() {
    let mut failures = Vec::new();
    for (row, content) in crate::session_native::ui_preferences::tests::rows() {
        let case = row["case"].as_str().unwrap();
        match (parse(content.as_deref()), row["bindings"].as_array()) {
            (Err(Unreadable), None) => {}
            (Ok(bindings), Some(actions)) => {
                for slot in Slot::ALL {
                    let want = &actions[slot.index()];
                    let got = bindings.action(slot);
                    if (got.kind, got.value.as_deref())
                        != (
                            kind_named(want["kind"].as_str().unwrap()),
                            want["value"].as_str(),
                        )
                    {
                        failures.push(format!("{case} {slot:?}"));
                    }
                }
            }
            (got, _) => failures.push(format!("{case}: native read {}", got.is_ok())),
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
