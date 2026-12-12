//! The managed vectors for the automatic Stop cool timer.
//!
//! `ServiceControlRuntimeTests.FanStopAutomaticNativeVectors` records every
//! expectation by driving managed `MaintainAutomaticFanStopAsync` through
//! the real runtime, and verifies the same file. Here each row replays
//! through `fan_stop::automatic`: a pass is one acquisition observed under
//! the current generation, a failed read is managed's reset, and a rebind
//! advances the generation without one.
#![cfg(feature = "fan-stop")]
use openblade_domain::fan_stop::automatic::{Acquisition, CoolTimer, Tick};
use openblade_domain::fan_stop::sampler::Reading;
use openblade_domain::fan_stop::{FanStopSettings, end_mode};
use serde_json::{Map, Value, json};

const VECTORS: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/fan-stop-automatic-vectors.json"
);

fn int(value: &Value) -> i32 {
    i32::try_from(value.as_i64().expect("integer")).expect("i32")
}

fn optional(value: &Value) -> Option<i32> {
    (!value.is_null()).then(|| int(value))
}

fn flag(value: &Value) -> bool {
    value.as_bool().expect("boolean")
}

fn object(value: &Value) -> &Map<String, Value> {
    value.as_object().expect("object")
}

fn keys(members: &Map<String, Value>) -> Vec<&str> {
    members.keys().map(String::as_str).collect()
}

/// Every member is required, so a dropped field cannot default silently.
fn reading(value: &Value) -> Reading {
    let members = object(value);
    assert_eq!(
        keys(members),
        ["cpu", "gpu", "gpuInactive", "gpuPoweredDown"]
    );
    Reading {
        cpu: optional(&members["cpu"]),
        gpu: optional(&members["gpu"]),
        gpu_inactive: flag(&members["gpuInactive"]),
        gpu_powered_down: flag(&members["gpuPoweredDown"]),
    }
}

/// The row's settings merged over the defaults, by managed's camelCase names.
fn settings(value: &Value) -> FanStopSettings {
    let mut settings = FanStopSettings::default();
    for (name, value) in object(value) {
        match name.as_str() {
            "endMode" => settings.end_mode = int(value),
            "cpuLimitCelsius" => settings.cpu_limit_celsius = int(value),
            "gpuLimitCelsius" => settings.gpu_limit_celsius = int(value),
            "cpuImmediateCutoffCelsius" => settings.cpu_immediate_cutoff_celsius = int(value),
            "gpuImmediateCutoffCelsius" => settings.gpu_immediate_cutoff_celsius = int(value),
            "secondsAboveLimit" => settings.seconds_above_limit = int(value),
            "automaticEnabled" => settings.automatic_enabled = flag(value),
            "automaticCpuBelowCelsius" => settings.automatic_cpu_below_celsius = int(value),
            "automaticGpuBelowCelsius" => settings.automatic_gpu_below_celsius = int(value),
            "secondsBelowLimits" => settings.seconds_below_limits = int(value),
            other => panic!("unknown setting {other}"),
        }
    }
    assert!(
        settings.is_well_formed(),
        "managed saves only well-formed settings"
    );
    settings
}

fn tick(tick: Tick) -> &'static str {
    match tick {
        Tick::Reset => "Reset",
        Tick::Warm => "Warm",
        Tick::Cooling => "Cooling",
        Tick::Due => "Due",
    }
}

/// The timer as the recorder writes it, relative to the row's start.
fn state(timer: &CoolTimer, generation: u64, tick: Option<Tick>) -> Value {
    json!({
        "tick": tick.map(self::tick),
        "generation": generation,
        "epoch": timer.epoch().expect("bound"),
        "coolSince": timer.cool_since(),
        "last": timer.last_sample(),
    })
}

/// One pass step: the clock advance, then the acquisition it observes.
struct Pass {
    advance: i64,
    reading: Option<Reading>,
    latency: i64,
    canceled: bool,
    fail: bool,
}

/// The recorder checks the member order; serde_json's map sorts members, so
/// only the set is checked here.
fn pass(name: &str, members: &Map<String, Value>) -> Pass {
    let keys = keys(members);
    let fail = keys == ["advance", "fail"];
    assert!(
        members.contains_key("advance")
            && (fail
                || keys
                    .iter()
                    .all(|key| ["advance", "canceled", "latency", "reading"].contains(key))),
        "{name}: unknown step {members:?}"
    );
    let canceled = members.get("canceled").is_some_and(flag);
    assert!(!(canceled && members.contains_key("latency")), "{name}");
    assert!(!fail || flag(&members["fail"]), "{name}");
    assert_eq!(members.contains_key("canceled"), canceled, "{name}");
    Pass {
        advance: members["advance"].as_i64().expect("advance"),
        reading: members.get("reading").map(reading),
        latency: members
            .get("latency")
            .map_or(0, |latency| latency.as_i64().expect("latency")),
        canceled,
        fail,
    }
}

fn replay(row: &Value) -> (Value, Vec<Value>) {
    let name = row["name"].as_str().expect("name");
    let settings = settings(&row["settings"]);
    let mut current = reading(&row["reading"]);
    // The row's save arms automatic Stop, which resets the timer.
    let mut generation = 0u64;
    let mut timer = CoolTimer::default();
    timer.reset(generation);
    let initial = state(&timer, generation, None);
    let mut clock = 0i64;
    let mut expect = Vec::new();
    for step in row["steps"].as_array().expect("steps") {
        let members = object(step);
        if keys(members) == ["rebind"] {
            assert!(flag(&members["rebind"]), "{name}");
            generation += 1;
            expect.push(state(&timer, generation, None));
            continue;
        }
        let pass = pass(name, members);
        clock += pass.advance;
        current = pass.reading.unwrap_or(current);
        if pass.fail {
            // Managed resets the timer when its read throws.
            timer.reset(generation);
            expect.push(state(&timer, generation, None));
            continue;
        }
        let started = clock;
        clock += pass.latency;
        let acquisition = Acquisition {
            reading: current,
            started,
            completed: clock,
            canceled: pass.canceled,
        };
        let tick = timer.observe(&settings, &acquisition, generation);
        expect.push(state(&timer, generation, Some(tick)));
    }
    (initial, expect)
}

#[test]
fn the_cool_timer_matches_managed() {
    let root: Value = serde_json::from_str(VECTORS).expect("vectors");
    assert_eq!(keys(object(&root)), ["comment", "timer"]);
    let rows = root["timer"].as_array().expect("timer");
    let mut names = std::collections::HashSet::new();
    let mut ticks = std::collections::HashSet::new();
    let mut end_modes = std::collections::HashSet::new();
    for row in rows {
        let name = row["name"].as_str().expect("name");
        assert!(names.insert(name), "{name}");
        assert_eq!(
            keys(object(row)),
            ["expect", "initial", "name", "reading", "settings", "steps"],
            "{name}"
        );
        let (initial, expect) = replay(row);
        assert_eq!(initial, row["initial"], "{name} initial");
        let recorded = row["expect"].as_array().expect("expect");
        // The recorder stops at the first Due, so every step being recorded
        // means no step follows it.
        assert_eq!(
            recorded.len(),
            row["steps"].as_array().expect("steps").len(),
            "{name}: steps after Due"
        );
        assert_eq!(expect.len(), recorded.len(), "{name}");
        for (index, (native, managed)) in expect.iter().zip(recorded).enumerate() {
            assert_eq!(native, managed, "{name} step {index}");
            ticks.insert(managed["tick"].clone());
        }
        end_modes.insert(settings(&row["settings"]).end_mode);
    }
    // Every outcome and both end modes are recorded.
    for outcome in ["Reset", "Warm", "Cooling", "Due"] {
        assert!(ticks.contains(&json!(outcome)), "{outcome}");
    }
    assert!(ticks.contains(&Value::Null));
    assert_eq!(end_modes.len(), 2);
    assert!(end_modes.contains(&end_mode::CUSTOM) && end_modes.contains(&end_mode::AUTO));
}
