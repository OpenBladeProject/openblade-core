//! The managed vectors for the native manual fan curve.
//!
//! `FanCurveNativeVectorsTests` records, through managed
//! `ManualFanCurve.Interpolate`, `FanCurveCalculator.Calculate`,
//! `ServiceControlRuntime.CalculateManualFanCurveTargets` and
//! `FanCurveTemperatureFilter` over a manual clock, every expectation in the
//! shared file. Here each row replays through `openblade_domain::fan_curve`.
#![cfg(feature = "fan-curve")]
use openblade_domain::fan_curve::{
    self, Curve, CurvePoint, Filter, SpeedRange, Targets, Temperatures,
};
use serde_json::Value;
use std::collections::BTreeMap;

const VECTORS: &str =
    include_str!("../../../../tools/openblade-windows-host/tests/data/fan-curve-vectors.json");

struct Owned {
    cpu: Vec<CurvePoint>,
    gpu: Vec<CurvePoint>,
    use_higher: bool,
}

impl Owned {
    fn curve(&self) -> Curve<'_, CurvePoint> {
        Curve::new(&self.cpu, &self.gpu, self.use_higher).expect("a valid managed curve")
    }
}

fn vectors() -> Value {
    serde_json::from_str(VECTORS).expect("the vector file is JSON")
}

fn rows<'a>(root: &'a Value, section: &str) -> &'a Vec<Value> {
    let rows = root[section].as_array().expect(section);
    assert!(!rows.is_empty(), "{section} has rows");
    rows
}

fn int(value: &Value) -> i32 {
    i32::try_from(value.as_i64().expect("integer")).expect("i32")
}

fn optional(value: &Value) -> Option<i32> {
    (!value.is_null()).then(|| int(value))
}

fn points(value: &Value) -> Vec<CurvePoint> {
    value
        .as_array()
        .expect("points")
        .iter()
        .map(|pair| CurvePoint {
            temperature_celsius: int(&pair[0]),
            speed_rpm: int(&pair[1]),
        })
        .collect()
}

fn curves(root: &Value) -> BTreeMap<String, Owned> {
    rows(root, "curves")
        .iter()
        .map(|row| {
            (
                row["curve"].as_str().expect("name").to_owned(),
                Owned {
                    cpu: points(&row["cpu"]),
                    gpu: points(&row["gpu"]),
                    use_higher: row["useHigherTemperatureForBoth"].as_bool().expect("flag"),
                },
            )
        })
        .collect()
}

fn sample(row: &Value) -> Temperatures {
    Temperatures {
        cpu: optional(&row["cpu"]),
        gpu: optional(&row["gpu"]),
        gpu_inactive: row["inactive"].as_bool().expect("inactive"),
        gpu_powered_down: row["poweredDown"].as_bool().expect("poweredDown"),
    }
}

fn range(value: &Value) -> Option<SpeedRange> {
    (!value.is_null()).then(|| SpeedRange {
        minimum_rpm: int(&value[0]),
        maximum_rpm: int(&value[1]),
        step_rpm: int(&value[2]),
    })
}

fn result(value: &Value) -> Targets {
    Targets {
        fan1_rpm: int(&value[0]),
        fan2_rpm: int(&value[1]),
        fail_safe: value[2].as_bool().expect("failSafe"),
    }
}

#[test]
fn every_curve_interpolates_as_managed_does() {
    let root = vectors();
    let curves = curves(&root);
    for row in rows(&root, "interpolations") {
        let name = row["curve"].as_str().expect("curve");
        let curve = curves[name].curve();
        for side in ["cpu", "gpu"] {
            let speeds = row[side].as_array().expect(side);
            assert_eq!(speeds.len(), 141);
            for (offset, speed) in speeds.iter().enumerate() {
                let temperature = offset as i32 - 10;
                let actual = if side == "cpu" {
                    curve.interpolate_cpu(temperature)
                } else {
                    curve.interpolate_gpu(temperature)
                };
                assert_eq!(actual, int(speed), "{name} {side} at {temperature} C");
            }
        }
    }
}

#[test]
fn every_calculation_selects_managed_targets() {
    let root = vectors();
    let curves = curves(&root);
    for row in rows(&root, "calculations") {
        let curve = curves[row["curve"].as_str().expect("curve")].curve();
        let temperatures = sample(row);
        let actual = match range(&row["range"]) {
            Some(range) => fan_curve::calculate_in(&curve, temperatures, range),
            None => fan_curve::calculate(&curve, temperatures, int(&row["maximum"])),
        };
        assert_eq!(actual, Some(result(&row["result"])), "{row}");
    }
}

#[test]
fn raw_safety_and_filtered_targets_combine_as_managed_does() {
    let root = vectors();
    let curves = curves(&root);
    for row in rows(&root, "targets") {
        let curve = curves[row["curve"].as_str().expect("curve")].curve();
        let actual = fan_curve::targets(
            &curve,
            sample(&row["raw"]),
            sample(&row["filtered"]),
            range(&row["range"]).expect("range"),
        );
        assert_eq!(actual, Some(result(&row["result"])), "{row}");
    }
}

#[test]
fn every_filter_sequence_conditions_samples_as_managed_does() {
    let root = vectors();
    let curves = curves(&root);
    let default = curves["Default"].curve();
    let mut sequence = None;
    let (mut filter, mut now) = (Filter::new(), 0_i64);
    let mut sequences = 0;
    for row in rows(&root, "filters") {
        let name = row["sequence"].as_str().expect("sequence");
        if sequence != Some(name) {
            // Each sequence starts a fresh filter and clock.
            sequence = Some(name);
            sequences += 1;
            filter = Filter::new();
            now = 0;
        }
        now += row["advanceTicks"].as_i64().expect("advanceTicks");
        if row["reset"].as_bool().expect("reset") {
            filter.reset();
        }
        let raw = sample(row);
        let filtered = filter.filter(now, raw);
        assert_eq!(filtered, sample(&row["filtered"]), "{row}");
        assert_eq!(
            fan_curve::targets(&default, raw, filtered, SpeedRange::STANDARD),
            Some(result(&row["result"])),
            "{row}"
        );
    }
    assert!(sequences >= 10, "every recorded sequence replayed");
}
