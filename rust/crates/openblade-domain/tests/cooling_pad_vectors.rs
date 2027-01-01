#![cfg(feature = "cooling-pad")]
//! Replays the managed results `CoolingPadNativeVectorsTests` recorded.
use openblade_domain::cooling_pad::control::{History, auto_cpu_curve, auto_gpu_curve, evaluate};
use openblade_domain::cooling_pad::{
    AutoProfile, CurvePoint, FanMode, LightingMode, Settings, TemperatureSource, WaveDirection,
};
use openblade_domain::fan_curve::Temperatures;
use serde_json::Value;

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../../../tools/openblade-windows-host/tests/data/cooling-pad-vectors.json"
    ))
    .unwrap()
}

fn int(value: &Value) -> i32 {
    value.as_i64().unwrap().try_into().unwrap()
}

fn optional(value: &Value) -> Option<i32> {
    (!value.is_null()).then(|| int(value))
}

fn color(value: &Value) -> [u8; 3] {
    ["r", "g", "b"].map(|channel| value[channel].as_u64().unwrap().try_into().unwrap())
}

fn curve(value: &Value) -> Vec<CurvePoint> {
    let points = value.as_array().unwrap().iter();
    points
        .map(|point| CurvePoint {
            temperature_celsius: int(&point["temperatureCelsius"]),
            rpm: int(&point["rpm"]),
        })
        .collect()
}

/// None for an undefined enum, which managed's validation refuses.
fn settings(value: &Value) -> Option<Settings> {
    Some(Settings {
        fan_mode: FanMode::from_wire(int(&value["fanMode"]))?,
        fixed_rpm: int(&value["fixedRpm"]),
        allow_demand_api: value["allowDemandApi"].as_bool().unwrap(),
        temperature_source: TemperatureSource::from_wire(int(&value["temperatureSource"]))?,
        auto_profile: AutoProfile::from_wire(int(&value["autoProfile"]))?,
        cpu_curve: curve(&value["cpuCurve"]),
        gpu_curve: curve(&value["gpuCurve"]),
        lighting_mode: LightingMode::from_wire(int(&value["lightingMode"]))?,
        brightness_percent: int(&value["brightnessPercent"]),
        color: color(&value["color"]),
        secondary_color: (!value["secondaryColor"].is_null())
            .then(|| color(&value["secondaryColor"])),
        wave_direction: WaveDirection::from_wire(int(&value["waveDirection"]))?,
    })
}

#[test]
fn settings_are_well_formed_as_managed_judges_them() {
    let vectors = vectors();
    let rows = vectors["settings"].as_array().unwrap();
    assert_eq!(rows.len(), 27);
    for row in rows {
        let accepted = settings(&row["settings"]).is_some_and(|value| value.is_well_formed());
        assert_eq!(accepted, row["wellFormed"].as_bool().unwrap(), "{row}");
    }
    // The first row is managed's default document.
    assert_eq!(settings(&rows[0]["settings"]), Some(Settings::default()));
}

#[test]
fn every_curve_evaluates_as_managed_does() {
    let vectors = vectors();
    let rows = vectors["curves"].as_array().unwrap();
    assert_eq!(rows.len(), 9);
    for row in rows {
        let points: Vec<_> = row["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|point| CurvePoint {
                temperature_celsius: int(&point[0]),
                rpm: int(&point[1]),
            })
            .collect();
        if let Some(profile) = optional(&row["profile"]) {
            let profile = AutoProfile::from_wire(profile).unwrap();
            let table = match row["table"].as_str().unwrap() {
                "cpu" => auto_cpu_curve(profile),
                _ => auto_gpu_curve(profile),
            };
            assert_eq!(table, points);
        }
        let speeds = row["speeds"].as_array().unwrap();
        assert_eq!(speeds.len(), 121);
        for (temperature, speed) in (-5..).zip(speeds) {
            assert_eq!(evaluate(&points, temperature), int(speed), "{temperature}");
        }
    }
}

#[test]
fn an_automatic_target_follows_the_profile_and_source() {
    let vectors = vectors();
    let rows = vectors["automatic"].as_array().unwrap();
    assert_eq!(rows.len(), 45);
    for row in rows {
        let settings = Settings {
            fan_mode: FanMode::Auto,
            auto_profile: AutoProfile::from_wire(int(&row["profile"])).unwrap(),
            temperature_source: TemperatureSource::from_wire(int(&row["source"])).unwrap(),
            ..Settings::default()
        };
        let reading = Temperatures {
            cpu: optional(&row["cpu"]),
            gpu: optional(&row["gpu"]),
            gpu_powered_down: row["gpu"].is_null(),
            ..Temperatures::default()
        };
        // The first sample seeds the filter, so its target is the raw one.
        let target = History::default().target(&settings, reading, 0);
        assert_eq!(target, optional(&row["target"]), "{row}");
    }
}

#[test]
fn every_target_sequence_matches_managed() {
    let vectors = vectors();
    let rows = vectors["targets"].as_array().unwrap();
    assert_eq!(rows.len(), 48);
    let (mut sequence, mut history, mut now) = ("", History::default(), 0);
    for row in rows {
        if row["sequence"] != sequence {
            sequence = row["sequence"].as_str().unwrap();
            (history, now) = (History::default(), 0);
        }
        now += row["advanceMilliseconds"].as_i64().unwrap() * 10_000;
        if row["reset"] == true {
            history = History::default();
        }
        let reading = Temperatures {
            cpu: optional(&row["cpu"]),
            gpu: optional(&row["gpu"]),
            gpu_inactive: row["gpuInactive"].as_bool().unwrap(),
            gpu_powered_down: row["gpuPoweredDown"].as_bool().unwrap(),
        };
        let settings = settings(&row["settings"]).unwrap();
        let target = history.target(&settings, reading, now);
        assert_eq!(target, optional(&row["target"]), "{row}");
    }
}

#[test]
fn a_profile_entry_manages_the_pad_without_the_app_permission() {
    let page = Settings {
        fan_mode: FanMode::Fixed,
        allow_demand_api: true,
        ..Settings::default()
    };
    assert!(page.manages_pad() && !page.is_profile_entry());
    let entry = page.to_profile_entry().unwrap();
    assert!(entry.is_profile_entry());
    assert_eq!(
        Settings {
            allow_demand_api: true,
            ..entry
        },
        page
    );
    let kept = Settings::default();
    assert!(!kept.manages_pad() && !kept.is_profile_entry());
    assert_eq!(kept.to_profile_entry(), None);
    let lighting = Settings {
        lighting_mode: LightingMode::Off,
        ..kept
    };
    assert!(lighting.is_profile_entry());
}
