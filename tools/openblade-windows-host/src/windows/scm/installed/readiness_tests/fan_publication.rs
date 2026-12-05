//! The status an accepted `setFanOverride` publishes with its reply carries
//! every private member the next `getStatus` of the same user carries: the
//! fan step projects the thermal family itself and the rest is projected as
//! every other publisher's is (`ReadSource::project_beside_thermal`).
use super::*;

/// The members a user's projection owns, as the publication and a status
/// read must agree on them.
const PRIVATE: [&str; 12] = [
    "profiles",
    "desiredState",
    "performanceOverride",
    "fanOverride",
    "fanControlOverride",
    "lightingOverride",
    "fullChargeOverride",
    "thermalConvergence",
    "fanStopStatus",
    "allowUntestedFirmware",
    "keyboardLightingControlMode",
    "externalChanges",
];

fn private(status: &Value) -> Value {
    let mut members = serde_json::Map::new();
    for member in PRIVATE {
        let mut value = status.get(member).cloned().unwrap_or(Value::Null);
        // Thermal desired state resolves at the power class each reader
        // classified, which differs between a step and a later read by design.
        if member == "desiredState" {
            for thermal in ["performance", "fans", "fanControl"] {
                value[thermal] = Value::Null;
            }
        }
        // Public parts of the Fan Stop status follow the live source, not the
        // user's projection.
        if member == "fanStopStatus" && !value.is_null() {
            value = json!({
                "settings": value["settings"],
                "automationState": value["automationState"],
                "automationPauseReason": value["automationPauseReason"],
            });
        }
        members.insert(member.into(), value);
    }
    Value::Object(members)
}

#[tokio::test]
async fn an_accepted_fan_request_publishes_what_the_next_status_read_carries() {
    let rig = fan_rig_with(0, 0, 2);
    rig.get().await;
    let limit = battery_request(1, "setBatteryPolicy", json!({"chargeLimitPercent":70}));
    let stored = rig.request(limit).await;
    assert!(
        matches!(stored["result"]["status"].as_u64(), Some(0 | 1)),
        "{stored}"
    );
    let publications = rig.source.lock().await.publications().unwrap();
    for (n, mode) in [(101, Some(1)), (102, None)] {
        let revision = publications.borrow().active.revision();
        let fan = rig.request(fan_request(n, mode, 3700)).await;
        assert_eq!(fan["result"]["status"], 1, "{fan}");
        let published = serde_json::to_value(&publications.borrow().active).unwrap();
        assert!(publications.borrow().active.revision() > revision);
        let read = rig.get().await["status"].clone();
        let (published_members, read_members) = (private(&published), private(&read));
        for member in PRIVATE {
            let difference = first_difference(
                member.into(),
                &published_members[member],
                &read_members[member],
            );
            assert_eq!(difference, None, "{n}");
        }
        // The saved charge limit, not the default, is what it publishes.
        assert_eq!(
            published["desiredState"]["battery"]["configuredPolicy"]["chargeLimitPercent"], 70,
            "{n}: {published}"
        );
    }
    rig.stop().await;
}

#[tokio::test]
async fn an_active_temporary_full_charge_survives_a_fan_request_publication() {
    let rig = fan_rig_with(0, 0, 2);
    rig.get().await;
    let full = rig
        .request(battery_request(1, "setFullChargeOverride", json!(true)))
        .await;
    assert_eq!(full["result"]["status"], 1, "{full}");
    let publications = rig.source.lock().await.publications().unwrap();
    assert_eq!(
        serde_json::to_value(&publications.borrow().active).unwrap()["fullChargeOverride"],
        true
    );
    for (n, mode) in [(101, Some(1)), (102, None)] {
        let fan = rig.request(fan_request(n, mode, 3700)).await;
        assert_eq!(fan["result"]["status"], 1, "{fan}");
        let published = serde_json::to_value(&publications.borrow().active).unwrap();
        assert_eq!(published["fullChargeOverride"], true, "{n}: {published}");
    }
    rig.stop().await;
}

/// The first path at which two values differ, for a readable failure.
fn first_difference(path: String, left: &Value, right: &Value) -> Option<String> {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => a.keys().chain(b.keys()).find_map(|key| {
            first_difference(
                format!("{path}.{key}"),
                a.get(key).unwrap_or(&Value::Null),
                b.get(key).unwrap_or(&Value::Null),
            )
        }),
        _ if left == right => None,
        _ => Some(format!("{path}: {left} != {right}")),
    }
}
