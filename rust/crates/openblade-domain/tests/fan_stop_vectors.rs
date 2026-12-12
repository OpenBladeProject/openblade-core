//! The managed vectors for the Fan Stop domain.
//!
//! `FanStopDomainNativeVectorsTests` records every expectation through managed
//! `FanStopThermalPolicy` and `ServiceControlRuntime`'s eligibility
//! transitions, and verifies the same file. Here each row replays through the
//! native port.
#![cfg(feature = "fan-stop")]
use openblade_domain::fan_stop::eligibility::{Boundary, Eligibility, Mode, PauseReason};
use openblade_domain::fan_stop::thermal::{
    Decision, Sample, ThermalPolicy, Trigger, is_valid_sample,
};
use openblade_domain::fan_stop::{EndReason, FanStopSettings};
use serde_json::{Map, Value, json};

const VECTORS: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/fan-stop-domain-vectors.json"
);

fn vectors() -> Value {
    serde_json::from_str(VECTORS).expect("vectors")
}

fn rows<'a>(root: &'a Value, section: &str) -> &'a Vec<Value> {
    root[section].as_array().expect(section)
}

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

fn sample(value: &Value) -> Sample {
    let members = object(value);
    assert_eq!(
        members.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "age",
            "canceled",
            "cpu",
            "gpu",
            "gpuInactive",
            "gpuPoweredDown"
        ]
    );
    Sample {
        cpu: optional(&members["cpu"]),
        gpu: optional(&members["gpu"]),
        gpu_inactive: flag(&members["gpuInactive"]),
        gpu_powered_down: flag(&members["gpuPoweredDown"]),
        age: members["age"].as_i64().expect("age"),
        canceled: flag(&members["canceled"]),
    }
}

/// The row's settings merged over the defaults, by managed's camelCase names.
fn settings(value: Option<&Value>) -> FanStopSettings {
    let mut settings = FanStopSettings::default();
    for (name, value) in value.map(object).into_iter().flatten() {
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
    settings
}

fn trigger(name: &str, observed: Option<&Trigger>, expected: &Value) {
    let Some(observed) = observed else {
        assert!(expected.is_null(), "{name}: missing trigger");
        return;
    };
    assert_eq!(observed.limit_celsius, int(&expected["limit"]), "{name}");
    // Managed reports the decimal quotient; the port keeps it exact.
    let celsius: f64 = expected["celsius"]
        .as_str()
        .expect("celsius")
        .parse()
        .expect("decimal");
    assert!(
        (observed.celsius.as_f64() - celsius).abs() < 1e-9,
        "{name}: {} != {celsius}",
        observed.celsius.as_f64()
    );
}

fn decision(name: &str, observed: Option<&Decision>, expected: &Value) {
    let Some(observed) = observed else {
        assert!(expected.is_null(), "{name}: missing decision");
        return;
    };
    assert_eq!(observed.rule.name(), expected["rule"], "{name}");
    trigger(name, observed.cpu.as_ref(), &expected["cpu"]);
    trigger(name, observed.gpu.as_ref(), &expected["gpu"]);
    assert_eq!(observed.window_ticks, expected["window"], "{name}");
    assert_eq!(observed.coverage_ticks, expected["coverage"], "{name}");
}

#[test]
fn valid_samples_match_managed() {
    let root = vectors();
    let rows = rows(&root, "validSamples");
    assert!(!rows.is_empty());
    for row in rows {
        let name = row["name"].as_str().expect("name");
        assert_eq!(
            is_valid_sample(&sample(&row["sample"])),
            flag(&row["valid"]),
            "{name}"
        );
    }
}

#[test]
fn thermal_policy_replays_managed_decisions() {
    let root = vectors();
    let mut replayed = 0;
    for row in rows(&root, "thermal") {
        let name = row["name"].as_str().expect("name");
        let policy = ThermalPolicy::new(settings(row.get("settings")));
        assert_eq!(policy.is_some(), flag(&row["wellFormed"]), "{name}");
        let Some(mut policy) = policy else {
            assert!(row["expect"].is_null(), "{name}");
            continue;
        };
        let steps = row["steps"].as_array().expect("steps");
        let expect = row["expect"].as_array().expect("expect");
        assert_eq!(steps.len(), expect.len(), "{name}");
        let mut now = 0_i64;
        for (index, (step, expected)) in steps.iter().zip(expect).enumerate() {
            let label = format!("{name}[{index}]");
            let result = if let Some(entry) = step.get("entry") {
                policy.admits_entry(&sample(entry))
            } else {
                now += step["advance"].as_i64().expect("advance");
                policy.observe(now, &sample(&step["observe"]))
            };
            assert_eq!(result, flag(&expected["result"]), "{label}");
            assert_eq!(policy.end_reason().wire(), int(&expected["end"]), "{label}");
            decision(&label, policy.terminal_decision(), &expected["terminal"]);
            decision(&label, policy.entry_decision(), &expected["entry"]);
        }
        replayed += 1;
    }
    assert!(replayed >= 30, "{replayed}");
}

fn reason(wire: i32) -> PauseReason {
    [
        PauseReason::None,
        PauseReason::ManualAuto,
        PauseReason::ModeChanged,
        PauseReason::SessionChanged,
        PauseReason::PowerChanged,
        PauseReason::SafetyCondition,
        PauseReason::AttemptFailed,
        PauseReason::Restarted,
    ]
    .into_iter()
    .find(|reason| reason.wire() == wire)
    .expect("pause reason")
}

/// Managed `AutomaticFanStopEligibilityMode` order.
fn mode(mode: Mode) -> i32 {
    match mode {
        Mode::Disabled => 0,
        Mode::Paused => 1,
        Mode::Armed => 2,
    }
}

#[test]
fn eligibility_replays_managed_transitions() {
    let root = vectors();
    let mut replayed = 0;
    for row in rows(&root, "eligibility") {
        let name = row["name"].as_str().expect("name");
        let mut eligibility = Eligibility::default();
        let mut captured = None;
        let steps = row["steps"].as_array().expect("steps");
        let expect = row["expect"].as_array().expect("expect");
        assert_eq!(steps.len(), expect.len(), "{name}");
        for (index, (step, expected)) in steps.iter().zip(expect).enumerate() {
            let label = format!("{name}[{index}]");
            let step = object(step);
            assert_eq!(step.len(), 1, "{label}");
            let (kind, value) = step.iter().next().expect("step");
            let mut result = Value::Null;
            match kind.as_str() {
                "pause" => eligibility.pause(reason(int(value))),
                "ifArmed" => eligibility.pause_if_armed(reason(int(value))),
                "disable" => eligibility.disable(),
                "capture" => captured = Some(eligibility),
                "arm" => result = json!(eligibility.arm(captured.expect("capture"))),
                "session" => eligibility.at(Boundary::Session),
                "mode" => eligibility.at(Boundary::Mode),
                "power" => eligibility.at(Boundary::Power {
                    from: int(&value[0]),
                    to: int(&value[1]),
                }),
                "project" => {
                    let settings = FanStopSettings {
                        automatic_enabled: flag(&value["automatic"]),
                        ..FanStopSettings::default()
                    };
                    // Managed projects Stopped for FanStopState Stopped (2)
                    // and Starting (5).
                    let stop_held = matches!(int(&value["state"]), 2 | 5);
                    let (state, pause) = eligibility.project(&settings, stop_held);
                    result = json!([state.wire(), pause.wire()]);
                }
                other => panic!("{label}: unknown step {other}"),
            }
            assert_eq!(
                json!({
                    "generation": eligibility.generation(),
                    "mode": mode(eligibility.mode()),
                    "reason": eligibility.reason().wire(),
                    "result": result,
                }),
                *expected,
                "{label}"
            );
        }
        replayed += 1;
    }
    assert!(replayed >= 15, "{replayed}");
}

/// Managed `ObserveAutomaticFanStopCompletion`'s end-reason mapping, which the
/// recorder cannot reach without a guardian snapshot: a completed thermal exit
/// keeps an armed eligibility, any other release pauses it by its reason.
#[test]
fn released_operations_pause_by_their_end_reason() {
    let armed = || {
        let mut eligibility = Eligibility::default();
        assert!(eligibility.arm(eligibility));
        eligibility
    };
    let cases = [
        (true, EndReason::ThermalThreshold, None),
        (
            false,
            EndReason::ThermalThreshold,
            Some(PauseReason::SafetyCondition),
        ),
        (
            true,
            EndReason::PowerChanged,
            Some(PauseReason::PowerChanged),
        ),
        (
            true,
            EndReason::SessionChanged,
            Some(PauseReason::SessionChanged),
        ),
        (
            true,
            EndReason::CallerRequest,
            Some(PauseReason::ManualAuto),
        ),
        (
            true,
            EndReason::SafetyCondition,
            Some(PauseReason::SafetyCondition),
        ),
        (true, EndReason::None, Some(PauseReason::SafetyCondition)),
    ];
    for (completed, end_reason, paused) in cases {
        let mut eligibility = armed();
        let before = eligibility;
        eligibility.at(Boundary::Released {
            completed,
            end_reason,
        });
        match paused {
            None => assert_eq!(eligibility, before, "{end_reason:?}"),
            Some(reason) => {
                assert_eq!(eligibility.mode(), Mode::Paused, "{end_reason:?}");
                assert_eq!(eligibility.reason(), reason, "{end_reason:?}");
                assert_eq!(eligibility.generation(), before.generation() + 1);
            }
        }
    }
}
