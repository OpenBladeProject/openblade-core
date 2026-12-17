//! The managed vectors for the Agent's performance-shortcut decoders and
//! coalescing.
//!
//! `PerformanceShortcutInputNativeVectorTests` records each input sequence
//! from the real managed decoders, routed as `WindowsReactiveKeyboardSource`
//! routes a packet; `PerformanceShortcutPumpNativeVectorTests` records each
//! schedule from the real managed pump. Here the domain replays them: the
//! decoders with their own Fn, which the special-key decoder and the
//! RZ09-0581 decoder set from each function report and a reset leaves alone,
//! checked against managed's before each step; and the pump on a scripted
//! clock.
use openblade_domain::special_keys::{SLOT_COUNT, fn_layer_trigger};
use openblade_domain::{
    function_row::Device,
    performance_shortcut::{
        input::{Rz09_0528, Rz09_0581, Source},
        pump::{Pump, Step},
    },
};
use serde_json::Value;

const INPUT: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/performance-shortcut-input-vectors.json"
);
const PUMP: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/performance-shortcut-pump-vectors.json"
);

fn rows(text: &str, member: &str) -> Vec<Value> {
    let root: Value = serde_json::from_str(text).expect("vectors parse");
    root[member].as_array().expect(member).clone()
}

/// The device the Agent's classifier names: only the two models with
/// shortcuts. Every other kind reaches neither decoder.
fn device(name: &str) -> Option<Device> {
    match name {
        "Rz09_0581" => Some(Device::Rz09_0581),
        "Rz09_0528" => Some(Device::Rz09_0528),
        _ => None,
    }
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex byte"))
        .collect()
}

fn source_name(source: Option<Source>) -> Value {
    source.map_or(Value::Null, |source| {
        Value::from(match source {
            Source::DedicatedButton => "DedicatedButton",
            Source::FunctionP => "FunctionP",
        })
    })
}

#[test]
fn the_decoders_match_the_managed_input_vectors() {
    let sequences = rows(INPUT, "sequences");
    assert_eq!(sequences.len(), 6 * 18, "every kind and sequence");
    for row in sequences {
        let name = format!("{} {}", row["device"], row["name"]);
        let device = device(row["device"].as_str().unwrap());
        let mut rz09_0581 = Rz09_0581::default();
        let mut rz09_0528 = Rz09_0528::default();
        let mut admitted = true;
        // Managed `performanceFunctionKeyPressed` and the special-key
        // decoder's held keys.
        let mut function_key = false;
        let mut special = [false; SLOT_COUNT];
        let steps = row["steps"].as_array().unwrap();
        let expect = row["expect"].as_array().unwrap();
        assert_eq!(steps.len(), expect.len(), "{name}");
        for (step, expect) in steps.iter().zip(expect) {
            let step = step.as_str().unwrap();
            assert_eq!(
                Value::Bool(function_key),
                expect["fn"],
                "{name} {step}: Fn before the step"
            );
            let parts: Vec<&str> = step.split(':').collect();
            let mut trigger = None;
            match (parts[0], device) {
                ("admit", _) => admitted = true,
                ("deny", _) => admitted = false,
                ("reset", _) => rz09_0528.reset(),
                ("h", Some(device)) => {
                    let report = hex(parts[1]);
                    rz09_0528.report(Some(device), &report, admitted);
                    fn_layer_trigger(Some(device), &report, &mut function_key, &mut special);
                    if device == Device::Rz09_0581 {
                        trigger = rz09_0581.report(&report, &mut function_key);
                    }
                }
                ("k", Some(device)) => {
                    let field = |index: usize| u16::from_str_radix(parts[index], 16).unwrap();
                    let (make, flags, virtual_key) = (field(1), field(2), field(3));
                    trigger = rz09_0528.key(Some(device), make, flags, virtual_key, admitted);
                    if device == Device::Rz09_0581 {
                        trigger = rz09_0581.key(make, flags, function_key).or(trigger);
                    }
                }
                _ => (),
            }
            assert_eq!(source_name(trigger), expect["trigger"], "{name} {step}");
            assert_eq!(
                serde_json::json!([rz09_0581.dedicated, rz09_0581.function_p]),
                expect["latches"],
                "{name} {step}"
            );
        }
    }
}

#[test]
fn the_pump_matches_the_managed_schedules() {
    let root: Value = serde_json::from_str(PUMP).expect("vectors parse");
    let quiet = root["quietMs"].as_u64().unwrap();
    for row in rows(PUMP, "schedules") {
        let name = row["name"].as_str().unwrap();
        let hold = row["hold"].as_bool().unwrap();
        let events: Vec<(u64, Vec<String>)> = row["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| {
                let parts: Vec<String> = event
                    .as_str()
                    .unwrap()
                    .split(':')
                    .map(String::from)
                    .collect();
                (parts[0].parse().unwrap(), parts[1..].to_vec())
            })
            .collect();
        let mut pump = Pump::new(quiet);
        let mut sent = Vec::new();
        let mut sending = false;
        let mut now = 0;
        let mut next = 0;
        loop {
            // Advance the pump to `now`: a send returns at once unless held.
            let deadline = loop {
                match pump.poll(now) {
                    Step::Send(id) => {
                        sent.push(id);
                        if hold {
                            sending = true;
                        } else {
                            pump.sent();
                        }
                    }
                    Step::WaitUntil(until) => break Some(until),
                    Step::Idle | Step::Busy => break None,
                }
            };
            let event_at = events.get(next).map(|(at, _)| *at);
            match (deadline, event_at) {
                (Some(until), Some(at)) if until < at => now = until,
                (Some(until), None) => now = until,
                (_, Some(at)) => {
                    now = at;
                    let action = &events[next].1;
                    next += 1;
                    match action[0].as_str() {
                        "press" => pump.enqueue(action[1].parse::<i64>().unwrap()).unwrap(),
                        "clear" => drop(pump.clear()),
                        "release" if sending => {
                            sending = false;
                            pump.sent();
                        }
                        _ => (),
                    }
                }
                (None, None) => break,
            }
        }
        let expect: Vec<i64> = row["expect"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| id.as_i64().unwrap())
            .collect();
        assert_eq!(sent, expect, "{name}");
    }
}
