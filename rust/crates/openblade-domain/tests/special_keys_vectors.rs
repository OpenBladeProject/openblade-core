//! The managed vectors for the native special keys' pure decisions.
//!
//! `SpecialKeyActionExecutorTests.NativeVectors` records each case from the
//! real managed code (the shortcut parser, the keyboard suppression state, the
//! Raw Input state and the two Raw HID decoders) and verifies the same file.
//! Here each case drives the domain functions. `DIFFERENCES` names every
//! case where native deliberately decides differently, with the native
//! outcome; every other case must match managed exactly.
use openblade_domain::{
    function_row::Device,
    special_keys::{
        FnReport, SLOT_COUNT, Slot, Suppression, default_laptop_trigger, fn_layer_trigger,
        fn_report, parse_shortcut, raw_keyboard_trigger, should_override,
    },
};
use serde_json::Value;

const VECTORS: &str =
    include_str!("../../../../tools/openblade-windows-host/tests/data/special-keys-vectors.json");

/// Every shortcut case native decides differently: the managed result is a
/// shortcut, and native refuses it (or the reverse), with the reason.
const SHORTCUT_DIFFERENCES: &[(&str, &str)] = &[];

fn section(name: &str) -> Vec<Value> {
    let root: Value = serde_json::from_str(VECTORS).expect("vectors parse");
    root[name].as_array().expect("section").clone()
}

fn text(value: &Value) -> &str {
    value.as_str().expect("string")
}

fn device(name: &str) -> Option<Device> {
    match name {
        "Rz09_0581" => Some(Device::Rz09_0581),
        "Rz09_0528" => Some(Device::Rz09_0528),
        "Rz09_0484" => Some(Device::Rz09_0484),
        _ => None,
    }
}

fn slot(name: &str) -> Slot {
    Slot::ALL
        .into_iter()
        .find(|slot| format!("{slot:?}") == name)
        .expect("slot name")
}

fn slot_or_none(value: &Value) -> Option<Slot> {
    value.as_str().map(slot)
}

fn slots(value: &Value) -> Vec<Slot> {
    value
        .as_array()
        .expect("slots")
        .iter()
        .map(|name| slot(text(name)))
        .collect()
}

fn hex(report: &str) -> Vec<u8> {
    (0..report.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&report[index..index + 2], 16).expect("hex"))
        .collect()
}

#[test]
fn shortcut_rows_match_managed() {
    let rows = section("shortcut");
    assert!(rows.len() > 80, "{}", rows.len());
    for row in rows {
        let name = text(&row["name"]);
        let got = parse_shortcut(text(&row["value"]));
        let expected = &row["expect"];
        if let Some((_, reason)) = SHORTCUT_DIFFERENCES
            .iter()
            .find(|(difference, _)| *difference == name)
        {
            assert!(!reason.is_empty());
            continue;
        }
        match (got, expected.is_null()) {
            (Err(_), true) => {}
            (Ok(shortcut), false) => {
                assert_eq!(
                    u64::from(shortcut.key),
                    expected["key"].as_u64().unwrap(),
                    "{name:?}"
                );
                let modifiers: Vec<u64> = expected["modifiers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|modifier| modifier.as_u64().unwrap())
                    .collect();
                let got: Vec<u64> = shortcut.modifiers().iter().map(|&m| u64::from(m)).collect();
                assert_eq!(got, modifiers, "{name:?}");
            }
            (got, _) => panic!("{name:?}: native {got:?}, managed {expected}"),
        }
    }
}

#[test]
fn edge_rows_match_managed() {
    let rows = section("edge");
    assert!(rows.len() >= 60, "{}", rows.len());
    for row in rows {
        let name = text(&row["name"]);
        let device = device(text(&row["device"]));
        let mut state = Suppression::default();
        let steps = row["steps"].as_array().unwrap();
        let expect = row["expect"].as_array().unwrap();
        assert_eq!(steps.len(), expect.len());
        for (index, (step, want)) in steps.iter().zip(expect).enumerate() {
            let admitted = slots(&step["admitted"]);
            let overrides = slots(&step["overrides"]);
            let got = state.edge(
                step["vk"].as_u64().unwrap() as u32,
                step["down"].as_bool().unwrap(),
                step["fn"].as_bool().unwrap(),
                device,
                |slot| admitted.contains(&slot),
                |slot| overrides.contains(&slot),
            );
            assert_eq!(
                (got.suppress, got.trigger),
                (
                    want["suppress"].as_bool().unwrap(),
                    slot_or_none(&want["trigger"])
                ),
                "{name} step {index}"
            );
        }
    }
}

#[test]
fn raw_rows_match_managed() {
    let rows = section("raw");
    assert!(rows.len() >= 30, "{}", rows.len());
    for row in rows {
        let name = text(&row["name"]);
        let device = device(text(&row["device"]));
        let mut pressed = [false; SLOT_COUNT];
        let steps = row["steps"].as_array().unwrap();
        let expect = row["expect"].as_array().unwrap();
        assert_eq!(steps.len(), expect.len(), "{name}");
        for (index, (step, want)) in steps.iter().zip(expect).enumerate() {
            let got = raw_keyboard_trigger(
                device,
                step["vk"].as_u64().unwrap() as u32,
                step["down"].as_bool().unwrap(),
                step["fn"].as_bool().unwrap(),
                &mut pressed,
            );
            assert_eq!(got, slot_or_none(want), "{name} step {index}");
        }
    }
}

#[test]
fn hid_rows_match_managed() {
    let rows = section("hid");
    assert!(rows.len() >= 100, "{}", rows.len());
    for row in rows {
        let name = text(&row["name"]);
        let device = device(text(&row["device"]));
        let mut fn_pressed = false;
        let mut pressed = [false; SLOT_COUNT];
        let reports = row["reports"].as_array().unwrap();
        let expect = row["expect"].as_array().unwrap();
        assert_eq!(reports.len(), expect.len(), "{name}");
        for (index, (report, want)) in reports.iter().zip(expect).enumerate() {
            let got = fn_layer_trigger(device, &hex(text(report)), &mut fn_pressed, &mut pressed);
            assert_eq!(got, slot_or_none(&want["trigger"]), "{name} report {index}");
            assert_eq!(
                fn_pressed,
                want["fn"].as_bool().unwrap(),
                "{name} fn {index}"
            );
        }
    }
}

/// The hid rows record managed `RazerBladeSpecialKeyRawHidInput`'s Fn, which
/// keeps its last value over a report it cannot read. Folding `fn_report`
/// the same way gives the same Fn after every report, on every device.
#[test]
fn hid_rows_read_fn_through_fn_report() {
    for row in section("hid") {
        let name = text(&row["name"]);
        let device = device(text(&row["device"]));
        let mut fn_pressed = false;
        let reports = row["reports"].as_array().unwrap();
        for (index, (report, want)) in reports
            .iter()
            .zip(row["expect"].as_array().unwrap())
            .enumerate()
        {
            if let FnReport::Fn(held) = fn_report(device, &hex(text(report))) {
                fn_pressed = held;
            }
            assert_eq!(
                fn_pressed,
                want["fn"].as_bool().unwrap(),
                "{name} fn {index}"
            );
        }
    }
}

/// Managed `FunctionKeyObservation.Observe`: only a function report of a
/// named model speaks, and one too short to read makes Fn unknown.
#[test]
fn fn_report_tells_a_short_function_report_from_any_other() {
    for device in [Device::Rz09_0581, Device::Rz09_0528] {
        let device = Some(device);
        assert_eq!(fn_report(device, &[0x04, 0x0A, 0x00]), FnReport::Fn(true));
        assert_eq!(
            fn_report(device, &[0x04, 0x0A, 0x03, 0x00]),
            FnReport::Fn(true)
        );
        assert_eq!(fn_report(device, &[0x04, 0x00, 0x00]), FnReport::Fn(false));
        // Report 4 is an unordered snapshot: Fn may sit in any slot, as
        // 0x0A or 0x0B, and a report longer than 64 bytes holds no key.
        assert_eq!(fn_report(device, &[0x04, 0x0B, 0x00]), FnReport::Fn(true));
        assert_eq!(fn_report(device, &[0x04, 0x03, 0x0A]), FnReport::Fn(true));
        assert_eq!(fn_report(device, &[0x04, 0x09, 0x00]), FnReport::Fn(false));
        let mut snapshot = [0; 65];
        snapshot[0] = 0x04;
        snapshot[63] = 0x0A;
        assert_eq!(fn_report(device, &snapshot[..64]), FnReport::Fn(true));
        snapshot[64] = 0x0A;
        assert_eq!(fn_report(device, &snapshot), FnReport::Fn(false));
        assert_eq!(fn_report(device, &[0x04]), FnReport::Unreadable);
        assert_eq!(fn_report(device, &[0x04, 0x0A]), FnReport::Unreadable);
        for other in [
            &[][..],
            &[0x01],
            &[0x01, 0x0A],
            &[0x01, 0x0A, 0x00],
            &[0x05, 0x0A, 0x00],
        ] {
            assert_eq!(fn_report(device, other), FnReport::Ignored, "{other:?}");
        }
    }
    for device in [None, Some(Device::Rz09_0484)] {
        for report in [&[0x04, 0x0A, 0x00][..], &[0x04, 0x0A], &[0x04]] {
            assert_eq!(
                fn_report(device, report),
                FnReport::Ignored,
                "{device:?} {report:?}"
            );
        }
    }
}

#[test]
fn default_key_rows_match_managed() {
    let rows = section("defaultKey");
    assert!(rows.len() >= 8, "{}", rows.len());
    for row in rows {
        let name = text(&row["name"]);
        let (mut gaming, mut microphone) = (false, false);
        let reports = row["reports"].as_array().unwrap();
        let expect = row["expect"].as_array().unwrap();
        assert_eq!(reports.len(), expect.len(), "{name}");
        for (index, (report, want)) in reports.iter().zip(expect).enumerate() {
            let got = default_laptop_trigger(&hex(text(report)), &mut gaming, &mut microphone);
            assert_eq!(got, slot_or_none(want), "{name} report {index}");
        }
    }
}

#[test]
fn override_rows_match_managed() {
    let rows = section("override");
    // Every model, slot and binding state managed was asked about.
    assert!(rows.len() >= 60, "{}", rows.len());
    for row in rows {
        let name = text(&row["name"]);
        let got = should_override(
            device(text(&row["device"])),
            slot(text(&row["slot"])),
            row["configured"].as_bool().unwrap(),
        );
        assert_eq!(got, row["expect"].as_bool().unwrap(), "{name}");
    }
}

#[test]
fn latches_round_trip_and_carry_the_decision_of_a_press_in_progress() {
    let mut latches = [None; SLOT_COUNT];
    latches[Slot::M1.index()] = Some(true);
    let mut state = Suppression::from_latches(latches);
    assert_eq!(state.latches(), latches);
    // The release of a swallowed press is swallowed, whoever made the state.
    let release = state.edge(0x21, false, false, None, |_| false, |_| false);
    assert!(release.suppress);
    assert_eq!(state.latches(), [None; SLOT_COUNT]);
}
