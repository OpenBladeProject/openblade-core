//! What the measured status holds, and what its reserve has to cover.
use super::*;
use crate::service_status::encode_status_event;
use openblade_domain::profile_set::{FanControl, FanMode};

fn status() -> Snapshot {
    Snapshot::observed_read_only(1, 0, false, false, vec![], None, String::new())
}

fn measured(status: &Snapshot) -> usize {
    status
        .largest_frame_bytes(&ProfileSet::safe_defaults())
        .unwrap()
}

/// A lighting value `extra` bytes longer than any saved one.
fn large_lighting(extra: usize) -> Value {
    json!({
        "effect": 0, "color": {"red": 0, "green": 0, "blue": 0}, "brightness": 0,
        "parameters": {"kind": "off"}, "padding": "x".repeat(extra),
    })
}

fn large_fan_control(extra: usize) -> Value {
    json!({"mode": 0, "padding": "x".repeat(extra)})
}

/// The measurement is the length of the frame this service writes, so
/// non-ASCII text counts its UTF-8 bytes, not managed's escapes.
#[test]
fn the_measurement_is_the_encoded_status_event() {
    let mut set = ProfileSet::safe_defaults();
    let mut verified = status();
    verified.device_verified = true;
    let ascii = verified.largest_frame_bytes(&set).unwrap();

    set.application_profiles.push(application("\u{6e38}"));
    let named = verified.largest_frame_bytes(&set).unwrap();
    set.application_profiles[0].name = "x".into();
    assert_eq!(named - verified.largest_frame_bytes(&set).unwrap(), 2);
    assert!(named > ascii);
    // A saved fan control is measured where the status would carry it.
    set.usb_c.fan_control = FanControl::from_legacy(FanMode::MAXIMUM);
    assert!(set.usb_c.fan_control.is_some());

    // The status that holds everything the measurement adds.
    let saved: Value =
        serde_json::from_slice(&json::write(&encode::profile_set(&set), false)).unwrap();
    let lighting = largest(
        members(&saved, "lighting")
            .chain([&Value::from(verified.desired_state.lighting.value.clone())]),
    )
    .unwrap();
    let mut full = verified.clone();
    full.profiles = serde_json::from_value(saved.clone()).unwrap();
    full.desired_state.lighting = Resolved {
        value: FeatureRecord::from(lighting.as_object().unwrap().clone()),
        source: 1,
    };
    full.confirmed_state = Some(unknown_state());
    full.confirmed_state
        .as_mut()
        .unwrap()
        .insert("lighting".into(), lighting.clone());
    full.lighting_override = Some(FeatureRecord::from_iter([
        ("value".into(), lighting),
        ("lifetime".into(), json!(1)),
    ]));
    if let Some(fan_control) = largest(members(&saved, "fanControl")) {
        full.desired_state
            .feature_fields
            .insert("fanControl".into(), fan_control.clone());
        full.feature_fields
            .insert("fanControlOverride".into(), fan_control);
    }
    #[cfg(feature = "service-cooling-pad-v1")]
    {
        full = full.with_cooling_pad(crate::cooling_pad::documents::largest_status_value());
    }
    assert_eq!(
        verified.largest_frame_bytes(&set).unwrap(),
        encode_status_event(&full).unwrap().len() + 4
    );
}

/// A pad's status is measured at its largest, whatever the pad shows now, and
/// with settings the user can save.
#[cfg(feature = "service-cooling-pad-v1")]
#[test]
fn the_cooling_pad_is_measured_at_its_largest() {
    use crate::cooling_pad::{documents, runtime};
    let largest = documents::largest_status_value();
    let shown = documents::status_value(&runtime::Status::default());
    assert_eq!(
        measured(&status().with_cooling_pad(shown)),
        measured(&status())
    );
    let requested = crate::service_status::cooling_pad::decode_settings(&largest["requested"]);
    let requested = requested.unwrap();
    let points = openblade_domain::cooling_pad::MAXIMUM_CURVE_POINTS;
    assert_eq!(
        (requested.cpu_curve.len(), requested.gpu_curve.len()),
        (points, points)
    );
    // No optional member is left out: the pad measures no speed.
    for (name, value) in largest.as_object().unwrap() {
        assert_eq!(value.is_null(), name == "measuredRpm", "{name}");
    }
    assert_eq!(
        largest["message"].as_str().unwrap().len(),
        runtime::MAXIMUM_MESSAGE
    );
}

fn application(name: &str) -> openblade_domain::profile_set::ApplicationProfile {
    use openblade_domain::profile_set::{ApplicationActivationMode, ApplicationProfile};
    ApplicationProfile {
        id: "00000001-0000-0000-0000-000000000000".into(),
        name: name.into(),
        executable_path: r"C:\Games\game.exe".into(),
        activation_mode: ApplicationActivationMode::FOREGROUND,
        overrides: Default::default(),
        enabled: true,
    }
}

/// The largest lighting and fan control count wherever they are: in a saved
/// power profile or application override, active, or set by hand.
#[test]
fn the_largest_lighting_and_fan_control_count_wherever_they_are() {
    let base = measured(&status());
    let lighting = large_lighting(1000);
    let record = |value: &Value| FeatureRecord::from(value.as_object().unwrap().clone());

    let mut active = status();
    active.desired_state.lighting.value = record(&lighting);
    let mut confirmed = status();
    confirmed.confirmed_state = Some(FeatureRecord::from_iter([(
        "lighting".into(),
        lighting.clone(),
    )]));
    let mut by_hand = status();
    by_hand.lighting_override = Some(FeatureRecord::from_iter([("value".into(), lighting)]));
    for (name, status) in [
        ("active", active),
        ("confirmed", confirmed),
        ("by hand", by_hand),
    ] {
        // Carried as confirmed, desired and overridden lighting.
        assert!(measured(&status) >= base + 2900, "{name}");
    }

    let fan_control = large_fan_control(1000);
    let mut desired = status();
    desired
        .desired_state
        .feature_fields
        .insert("fanControl".into(), fan_control.clone());
    let mut overridden = status();
    overridden
        .feature_fields
        .insert("fanControlOverride".into(), fan_control);
    for (name, status) in [("desired", desired), ("overridden", overridden)] {
        assert!(measured(&status) >= base + 1900, "{name}");
    }
}

#[test]
fn every_saved_place_is_searched() {
    let lit = |name: &str| json!({ (name): {"kind": name} });
    let saved = json!({
        "pluggedIn": lit("a"), "battery": lit("b"), "usbC": lit("c"),
        "applicationProfiles": [{"overrides": {
            "pluggedIn": lit("d"), "battery": lit("e"), "usbC": lit("f"),
        }}],
    });
    for name in ["a", "b", "c", "d", "e", "f"] {
        assert_eq!(members(&saved, name).count(), 1, "{name}");
    }
}

/// The reserve covers the members a later status gains that the measurement
/// neither holds nor fills: everything a verified laptop's status adds, the
/// temporary overrides and the observation members.
#[test]
fn the_reserve_covers_what_a_later_status_adds() {
    let bare = measured(&status());
    let mut later = status();
    later.message = "x".repeat(600);
    later.potential_controllers = vec!["RazerAppEngine".into(); 3];
    later.controller_detection_warning = None;
    later.confirmed_state = Some(FeatureRecord::from(
        json!({
            "performance": 9, "fans": 3, "hyperBoostActive": false,
            "battery": {"protectionEnabled": true, "chargeLimitPercent": 80, "temporaryFullCharge": false},
            "customPerformance": {"cpu": 3, "gpu": 2, "maximumFans": false},
            "logoLighting": 2,
        })
        .as_object()
        .unwrap()
        .clone(),
    ));
    // Published only beside the GPU clock lane (`serialize_confirmed_state`).
    if cfg!(feature = "service-gpu-clock-tuning-v1") {
        later.confirmed_state.as_mut().unwrap().insert(
            "gpuClockOffsets".into(),
            json!({"coreOffsetMegahertz": -1000, "memoryOffsetMegahertz": -1000}),
        );
    }
    later.performance_override = Some(FeatureRecord::from(
        json!({"value": 9, "lifetime": 1, "customPerformance": {"cpu": 3, "gpu": 2}})
            .as_object()
            .unwrap()
            .clone(),
    ));
    later.fan_override = Some(FeatureRecord::from(
        json!({"value": 3, "lifetime": 1})
            .as_object()
            .unwrap()
            .clone(),
    ));
    let version = "x".repeat(24);
    for (member, value) in [
        (
            "firmware",
            json!({
                "biosVersion": version, "ecVersion": version, "mcuVersion": version,
                "vbiosVersion": version, "modelNumber": version, "vbiosGpuName": version,
                "thunderboltFirmwareVersion": version, "touchpadFirmwareVersion": version,
                "thunderboltFirmwareAccess": 1, "touchpadFirmwareAccess": 1,
            }),
        ),
        (
            "batteryHealth",
            json!({"designCapacityMilliwattHours": 99999, "fullChargeCapacityMilliwattHours": 99999, "cycleCount": 9999, "healthPercent": 100}),
        ),
        (
            "activeApplicationProfileId",
            json!("00000001-0000-0000-0000-000000000000"),
        ),
        (
            "effectiveLaptopBehavior",
            json!({"gamingModeEnabled": false, "gamingModeKeyPolicy": {"disableWindowsKey": false, "disableAltTab": false, "disableAltF4": false}}),
        ),
        ("batteryPolicyOverride", json!({"chargeLimitPercent": 80})),
        ("batteryProtectionOverride", json!(false)),
        ("unconfirmedWrites", json!([0, 1, 2, 3])),
        ("observationReason", json!(3)),
        ("externalPowerPresent", json!(false)),
        ("firmwareCompatibility", json!(4)),
        ("keyboardDriverModeActive", json!(false)),
    ] {
        later.feature_fields.insert(member.into(), value);
    }
    later.live_readings = Some(
        serde_json::from_value(json!({
            "batteryPowerFlowMilliwatts": -200000, "fan1Rpm": 5500, "fan2Rpm": 5500,
            "cpuTemperatureCelsius": 100, "gpuTemperatureCelsius": 100,
        }))
        .unwrap(),
    );
    let added = measured(&later) - bare;
    assert!(added <= RESERVE_BYTES, "{added}");
}

#[test]
fn an_unidentified_laptop_is_measured_as_identified() {
    let mut identified = status();
    identified.capabilities = Some(capability_record::compiled(true));
    assert_eq!(measured(&status()), measured(&identified));
}
