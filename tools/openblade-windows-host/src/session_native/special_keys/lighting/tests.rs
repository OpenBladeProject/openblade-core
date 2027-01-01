//! The lighting rows of the managed vectors: the real managed
//! `CycleLightingEffectAsync` over a status, and its override as the managed
//! codec writes it.
use serde_json::Value;

use super::next;
use crate::{
    service_status::{Snapshot, StatusRequest},
    session_native::special_keys::{status, tests::snapshot, wire},
};

const VECTORS: &str = include_str!("../../../../tests/data/special-keys-vectors.json");

fn with_lighting(effects: Value, current: Value) -> Snapshot {
    let base = snapshot(Some("RZ09-0581"), Value::Null, Value::Null);
    let mut raw = serde_json::to_value(&base).unwrap();
    raw["capabilities"]["lightingEffects"] = effects;
    raw["desiredState"]["lighting"]["value"] = current;
    serde_json::from_value(raw).unwrap()
}

#[test]
fn every_status_gets_the_override_managed_sends() {
    let root: Value = serde_json::from_str(VECTORS).unwrap();
    let rows = root["lighting"].as_array().unwrap();
    assert!(rows.len() >= 40, "{}", rows.len());
    let mut refused = 0;
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let snapshot = with_lighting(row["effects"].clone(), row["current"].clone());
        let lighting = status::lighting(&snapshot.special_keys()).unwrap();
        let settings = next(&lighting);
        let Some(expected) = row["expect"]["override"].as_str() else {
            // Managed throws after the read and sends nothing.
            assert!(row["expect"]["failure"].is_string(), "{name}");
            assert_eq!(settings, None, "{name}");
            refused += 1;
            continue;
        };
        let (id, payload) = wire::lighting([7; 16], &settings.expect(name)).unwrap();
        // Byte for byte what managed's codec writes, envelope included.
        assert_eq!(
            String::from_utf8(payload.clone()).unwrap(),
            format!(
                r#"{{"operation":"setLightingOverride","value":{expected},"version":{},"requestId":"{id}"}}"#,
                crate::service_status::PROTOCOL_VERSION
            ),
            "{name}"
        );
        assert!(
            matches!(
                serde_json::from_slice(&payload).unwrap(),
                StatusRequest::SetLightingOverride { .. }
            ),
            "{name}"
        );
    }
    assert_eq!(refused, 3, "no capability, no effect and only Sequence");
}

#[test]
fn lighting_that_cannot_be_read_is_an_error_and_not_a_guess() {
    let lit = serde_json::json!({
        "effect": 1, "color": {"red": 1, "green": 2, "blue": 3}, "brightness": 5,
        "parameters": null, "logoMode": null
    });
    assert!(
        status::lighting(&with_lighting(serde_json::json!([1]), lit.clone()).special_keys())
            .is_ok()
    );
    for (effects, current) in [
        (serde_json::json!("1"), lit.clone()),
        (serde_json::json!(["Static"]), lit.clone()),
        (serde_json::json!([1.5]), lit),
        (serde_json::json!([1]), serde_json::json!({})),
        (
            serde_json::json!([1]),
            serde_json::json!({"effect": 1, "color": 7, "brightness": 5}),
        ),
    ] {
        let snapshot = with_lighting(effects.clone(), current.clone());
        let error = status::lighting(&snapshot.special_keys()).unwrap_err();
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::InvalidData,
            "{effects} {current}"
        );
    }
}
