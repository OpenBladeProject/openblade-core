use super::*;
use openblade_windows_host::json_object;
use serde_json::Value;

const VECTORS: &str = include_str!("../../tests/data/lighting-policy-vectors.json");

/// Codec rows managed accepts and native refuses by design: native reads
/// the camelCase member names and JSON numbers only, as every native body
/// does, where managed's web defaults read any member case and numbers in
/// strings.
const STRICT_DEVIATIONS: [&str; 2] = ["mode/pascal-case", "uniform/quoted-red"];

const MALFORMED: &str = "the lighting request is invalid";
const UNSERVED: &str = "signed lighting policy composition is unavailable";

/// The nine lighting policy operations the codec rows cover, by name, so a
/// later operation appended to `StatusRequest::OPERATIONS` stays out.
const POLICY_OPERATIONS: [&str; 9] = [
    "setExternalLightingOverridePolicy",
    "setIndependentLightingOverride",
    "setKeyboardLightingControlMode",
    "setLightingSuppression",
    "pulseReactiveKey",
    "pushAmbientLightingFrame",
    "pushUniformLightingFrame",
    "setPlaybackMuteIndicator",
    "reportWindowsDynamicLightingAdvisory",
];

/// Whether native's codec admits `payload` as a lighting policy body,
/// whatever this composition serves: the decoder's member checks and
/// typed body, then `validate_lighting_policy`.
fn well_formed(payload: &[u8]) -> bool {
    if openblade_domain::thermal_history::validate_json_members(payload).is_err() {
        return false;
    }
    let Ok(request) = json_object::from_slice::<StatusRequest>(payload) else {
        return false;
    };
    match request.validate_lighting_policy() {
        Ok(()) => true,
        Err(error) => {
            let message = error.to_string();
            assert!(message == MALFORMED || message == UNSERVED, "{message}");
            message == UNSERVED
        }
    }
}

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

#[test]
fn native_admits_every_body_managed_admits_but_the_strict_deviations() {
    let vectors = vectors();
    let rows = vectors["codec"].as_array().unwrap();
    assert!(rows.len() >= 50, "{}", rows.len());
    let mut operations = std::collections::BTreeSet::new();
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let request = row["request"].as_str().unwrap();
        let accepted = row["accepted"].as_bool().unwrap();
        let operation: Value = serde_json::from_str(request).unwrap();
        operations.insert(operation["operation"].as_str().unwrap().to_owned());
        let expected = accepted && !STRICT_DEVIATIONS.contains(&name);
        assert_eq!(well_formed(request.as_bytes()), expected, "{name}");
    }
    // Every deviation is a row managed accepts.
    for name in STRICT_DEVIATIONS {
        let row = rows.iter().find(|row| row["name"] == name).unwrap();
        assert_eq!(row["accepted"], true, "{name}");
    }
    let expected: std::collections::BTreeSet<_> = POLICY_OPERATIONS
        .iter()
        .map(|operation| (*operation).to_owned())
        .collect();
    assert_eq!(operations, expected);
    #[cfg(feature = "installed-service-candidate")]
    for operation in POLICY_OPERATIONS {
        assert!(
            StatusRequest::OPERATIONS.contains(&operation),
            "{operation}"
        );
    }
}

/// The six served operations reach the runtime with the feature, and the
/// three input ones only with the host lighting input (L4d): without it their
/// well-formed bodies keep managed's unsupported reply.
#[test]
#[cfg(feature = "installed-service-candidate")]
fn only_the_policy_ladders_the_control_mode_and_the_suppressions_are_served() {
    let vectors = vectors();
    for row in vectors["codec"].as_array().unwrap() {
        let request = row["request"].as_str().unwrap();
        if !well_formed(request.as_bytes()) {
            continue;
        }
        let decoded: StatusRequest = json_object::from_slice(request.as_bytes()).unwrap();
        let operation = decoded.operation();
        let served = matches!(
            operation,
            "setExternalLightingOverridePolicy"
                | "setLightingSuppression"
                | "setIndependentLightingOverride"
                | "pushUniformLightingFrame"
                | "setKeyboardLightingControlMode"
                | "reportWindowsDynamicLightingAdvisory"
        ) && cfg!(feature = "service-lighting-policy-v1")
            || matches!(
                operation,
                "pulseReactiveKey" | "pushAmbientLightingFrame" | "setPlaybackMuteIndicator"
            ) && cfg!(feature = "service-lighting-input-v1");
        match decoded.validate_lighting_policy() {
            Ok(()) => assert!(served, "{operation}"),
            Err(error) => {
                assert!(!served, "{operation}");
                assert_eq!(error.to_string(), UNSERVED);
            }
        }
        #[cfg(feature = "installed-service-candidate")]
        assert_eq!(StatusRequest::serves(operation), served, "{operation}");
    }
}

#[test]
fn ambient_frames_round_trip_and_refuse_lit_holes_and_other_encodings() {
    let mut bytes = [0_u8; AMBIENT_BYTES];
    bytes[3] = 1;
    bytes[AMBIENT_BYTES - 1] = 0xFF;
    let frame = AmbientFrame::new(bytes).unwrap();
    let text = serde_json::to_string(&frame).unwrap();
    assert_eq!(text.len(), 408 + 2);
    let read: AmbientFrame = serde_json::from_str(&text).unwrap();
    assert_eq!(read.bytes(), &bytes);
    for hole in AMBIENT_HOLES {
        let mut lit = [0_u8; AMBIENT_BYTES];
        lit[hole * 3 + 2] = 1;
        assert!(AmbientFrame::new(lit).is_none(), "{hole}");
    }
    let black = "A".repeat(408);
    assert!(serde_json::from_str::<AmbientFrame>(&format!("\"{black}\"")).is_ok());
    for refused in [
        "A".repeat(404),
        "A".repeat(412),
        format!("{}==", "A".repeat(406)),
        format!("{}-", "A".repeat(407)),
        format!("{} ", "A".repeat(407)),
    ] {
        assert!(
            serde_json::from_str::<AmbientFrame>(&format!("\"{refused}\"")).is_err(),
            "{refused}"
        );
    }
    assert!(serde_json::from_str::<AmbientFrame>("null").is_err());
}

#[test]
fn independent_overrides_need_a_member_in_range() {
    let parse = |value: &str| serde_json::from_str::<IndependentOverride>(value);
    let well_formed = |value: &str| parse(value).unwrap().well_formed();
    assert!(well_formed(r#"{"value":{"brightness":0},"lifetime":0}"#));
    assert!(well_formed(r#"{"value":{"logoMode":2},"lifetime":1}"#));
    assert!(well_formed(
        r#"{"value":{"touchpadStatusIndicatorEnabled":false},"lifetime":1}"#
    ));
    assert!(!well_formed(
        r#"{"value":{"brightness":null},"lifetime":1}"#
    ));
    assert!(!well_formed(r#"{"value":{"logoMode":-1},"lifetime":1}"#));
    assert!(!well_formed(r#"{"value":{"brightness":1},"lifetime":-1}"#));
    assert!(parse(r#"{"value":{"brightness":256},"lifetime":1}"#).is_err());
    assert!(parse(r#"{"value":[],"lifetime":1}"#).is_err());
}

#[test]
fn the_control_mode_is_read_only_from_its_request() {
    let mode = |mode: i32| StatusRequest::SetKeyboardLightingControlMode {
        version: crate::service_status::PROTOCOL_VERSION,
        request_id: "aaaaaaaa-bbbb-cccc-dddd-000000000001".into(),
        mode,
    };
    assert_eq!(
        mode(0).lighting_control_mode(),
        Some(ControlMode::OpenBlade)
    );
    assert_eq!(
        mode(1).lighting_control_mode(),
        Some(ControlMode::WindowsDynamicLighting)
    );
    assert_eq!(mode(2).lighting_control_mode(), None);
    let other = StatusRequest::SetPlaybackMuteIndicator {
        version: crate::service_status::PROTOCOL_VERSION,
        request_id: "aaaaaaaa-bbbb-cccc-dddd-000000000001".into(),
        muted: true,
    };
    assert_eq!(other.lighting_control_mode(), None);
}
