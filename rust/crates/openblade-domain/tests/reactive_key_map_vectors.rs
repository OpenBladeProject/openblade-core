//! The managed vectors for the native key-triggered lighting input.
//!
//! `ReactiveKeyMapNativeVectorsTests` records, from managed
//! `ReactiveRawKeyboardInput.TryCreatePulses`, every make code and flag
//! combination that maps to a slot, swept over the whole `u16` range of make
//! codes for the plain and the `E0` flags, and verifies the same file. Here
//! each model's table must give exactly those slots and nothing else. The path
//! and model rows are `RazerBladeReactiveInputDevice.ClassifyPath` and
//! `ClassifyModel`: a managed kind that is not one of the two models with a
//! table is no keyboard of ours.
use std::collections::BTreeMap;

use openblade_domain::reactive_key_map::KeyboardModel;
use serde_json::Value;

const VECTORS: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/reactive-key-map-vectors.json"
);

fn vectors() -> Value {
    serde_json::from_str(VECTORS).expect("the vector file is JSON")
}

fn section(name: &str) -> Vec<Value> {
    vectors()[name]
        .as_array()
        .unwrap_or_else(|| panic!("section {name}"))
        .clone()
}

fn model(name: &str) -> KeyboardModel {
    match name {
        "Rz09_0581" => KeyboardModel::Rz09_0581,
        "Rz09_0528" => KeyboardModel::Rz09_0528,
        other => panic!("a model without a table: {other}"),
    }
}

/// What a managed kind name means here: the model with a table, or none.
fn kind(name: &str) -> Option<KeyboardModel> {
    match name {
        "Rz09_0581" | "Rz09_0528" => Some(model(name)),
        "Unsupported" | "Rz09_0484" | "Rz09_0530" | "Rz09_0529" => None,
        other => panic!("an unknown managed kind: {other}"),
    }
}

fn u16_of(row: &Value, member: &str) -> u16 {
    u16::try_from(row[member].as_u64().expect(member)).expect(member)
}

#[test]
fn every_make_code_maps_exactly_as_managed_does() {
    let mut recorded: BTreeMap<(&str, u16, u16), u8> = BTreeMap::new();
    let rows = section("slots");
    for row in &rows {
        let name = row["model"].as_str().expect("model");
        let slot = u8::try_from(row["slot"].as_u64().expect("slot")).expect("slot");
        let key = (name, u16_of(row, "makeCode"), u16_of(row, "flags"));
        assert!(recorded.insert(key, slot).is_none(), "a duplicate row");
    }
    // The file holds both tables, so a dropped model cannot pass unnoticed.
    assert!(recorded.keys().any(|key| key.0 == "Rz09_0581"));
    assert!(recorded.keys().any(|key| key.0 == "Rz09_0528"));
    for name in ["Rz09_0581", "Rz09_0528"] {
        for make_code in 0..=u16::MAX {
            for flags in [0, 2] {
                assert_eq!(
                    model(name).slot(make_code, flags),
                    recorded.get(&(name, make_code, flags)).copied(),
                    "{name} {make_code:#x} {flags}"
                );
            }
        }
    }
}

#[test]
fn the_flag_bits_act_exactly_as_managed_reads_them() {
    let rows = section("flags");
    // Five make codes, twelve flag values, two models.
    assert_eq!(rows.len(), 5 * 12 * 2);
    for row in &rows {
        let expected = row["slot"]
            .as_u64()
            .map(|slot| u8::try_from(slot).expect("slot"));
        assert_eq!(
            model(row["model"].as_str().expect("model"))
                .slot(u16_of(row, "makeCode"), u16_of(row, "flags")),
            expected,
            "{row}"
        );
    }
}

#[test]
fn a_device_path_is_the_internal_keyboard_exactly_as_managed_classifies_it() {
    let rows = section("paths");
    assert!(rows.len() > 30);
    for row in &rows {
        // A null path is no device name; the Agent never has one to classify.
        let expected = kind(row["kind"].as_str().expect("kind"));
        let actual = row["path"]
            .as_str()
            .and_then(KeyboardModel::from_device_path);
        assert_eq!(actual, expected, "{row}");
    }
    // Both internal keyboards are among the rows.
    let kinds: Vec<_> = rows.iter().filter_map(|row| row["kind"].as_str()).collect();
    assert!(kinds.contains(&"Rz09_0581") && kinds.contains(&"Rz09_0528"));
}

#[test]
fn a_model_number_selects_a_table_exactly_as_managed_classifies_it() {
    let rows = section("models");
    assert!(rows.len() > 8);
    for row in &rows {
        let expected = kind(row["kind"].as_str().expect("kind"));
        let actual = row["model"]
            .as_str()
            .and_then(KeyboardModel::from_model_number);
        assert_eq!(actual, expected, "{row}");
    }
}
