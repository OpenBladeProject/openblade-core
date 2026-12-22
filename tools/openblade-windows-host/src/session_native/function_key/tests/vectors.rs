//! The managed vectors for the shared Fn observer.
//!
//! `FunctionKeyObservationNativeVectorTests` replays each sequence through
//! managed `FunctionKeyObservation` and verifies the same file. Here each
//! sequence drives a freshly started `FunctionKey` with the events that stand
//! for managed's calls: a report is a Raw HID event, `assumeReleased` is a
//! device change and, separately, a session change (managed's source reset),
//! and `invalidate` is a failed packet. Native has no device kind for
//! RZ09-0530, RZ09-0529 or an unsupported keyboard: the sink never names one,
//! so their rows are replayed as a report of a model that has no such Fn
//! report, RZ09-0484, which must say nothing either. There are no differences.
use openblade_domain::function_row::Device;
use openblade_platform_windows::reactive_input::{Event, Hid, Report, Reset};
use serde_json::Value;

use super::super::FunctionKey;

const VECTORS: &str = include_str!("../../../../tests/data/function-key-vectors.json");

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn state(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(pressed) => Some(*pressed),
        Value::Null => None,
        other => panic!("not a state: {other}"),
    }
}

fn device(name: &str) -> Device {
    match name {
        "Rz09_0581" => Device::Rz09_0581,
        "Rz09_0528" => Device::Rz09_0528,
        "Rz09_0484" | "Rz09_0530" | "Rz09_0529" | "Unsupported" => Device::Rz09_0484,
        other => panic!("unknown device kind {other}"),
    }
}

#[test]
fn the_observer_reads_every_managed_sequence_as_managed_does() {
    let root: Value = serde_json::from_str(VECTORS).unwrap();
    let object = root.as_object().unwrap();
    assert!(
        object
            .keys()
            .all(|name| name == "comment" || name == "sequences")
    );
    let rows = root["sequences"].as_array().unwrap();
    assert_eq!(rows.len(), 84);
    let mut held = 0;
    for reset in [Reset::DeviceChanged, Reset::Session] {
        for row in rows {
            let name = row["name"].as_str().unwrap();
            let device = device(row["device"].as_str().unwrap());
            let key = FunctionKey::default();
            let generation = key.started();
            assert_eq!(key.read(), state(&row["initial"]), "{name}");
            let steps = row["steps"].as_array().unwrap();
            let expect = row["expect"].as_array().unwrap();
            assert_eq!(steps.len(), expect.len(), "{name}");
            for (index, (step, want)) in steps.iter().zip(expect).enumerate() {
                let event = match step.as_str().unwrap() {
                    "assumeReleased" => Event::Reset(reset),
                    "invalidate" => Event::Reset(Reset::PacketFailed),
                    report => Event::Hid(Hid {
                        device,
                        handle: 1,
                        report: Report::new(&hex(report)),
                    }),
                };
                key.observe(generation, &event);
                assert_eq!(key.read(), state(want), "{name} step {index} ({reset:?})");
                held += usize::from(key.read() == Some(true));
            }
        }
    }
    // The rows exercise a held Fn, not only the default.
    assert!(held > 20, "{held}");
}
