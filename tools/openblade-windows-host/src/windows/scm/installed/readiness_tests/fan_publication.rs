//! The status an accepted `setFanOverride` publishes with its reply carries
//! every private member the next `getStatus` of the same user carries: the
//! fan step projects the thermal family itself and the rest is projected as
//! every other publisher's is (`ReadSource::project_beside_thermal`).
use super::*;

/// The members a user's projection owns, as the publication and a status
/// read must agree on them.
const PRIVATE: [&str; 14] = [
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
    "alwaysOverrideExternalLightingChanges",
    "lightingRefreshRate",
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
        assert_private_agree(n, &published, &read);
        // The saved charge limit, not the default, is what it publishes.
        assert_eq!(
            published["desiredState"]["battery"]["configuredPolicy"]["chargeLimitPercent"], 70,
            "{n}: {published}"
        );
    }
    rig.stop().await;
}

// Temporary full charge is served only with its own feature.
#[cfg(feature = "service-temporary-charge-v1")]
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

/// Every member of `PRIVATE` agrees between the publication and the read.
fn assert_private_agree(n: u32, published: &Value, read: &Value) {
    let (published_members, read_members) = (private(published), private(read));
    for member in PRIVATE {
        let difference = first_difference(
            member.into(),
            &published_members[member],
            &read_members[member],
        );
        assert_eq!(difference, None, "{n}");
    }
}

/// With a Static renderer the publication and the next read also carry the
/// public renderer ownership the runtime decides
/// (`ReadSource::project_public`), which replacing the retained policy with
/// the fan request's does not drop. The saved lighting preferences are not
/// the defaults, so the two agree on the owner's saved values.
#[cfg(feature = "service-lighting-policy-v1")]
#[tokio::test]
async fn an_owned_renderer_is_published_as_the_next_status_read_carries_it() {
    const OWNERSHIP: &str = "lightingRendererOwnership";
    let files = MemoryFiles::default();
    files.profiles_with(2, Some(2));
    super::lighting_policy::commit_lighting(&files, 0, true, 1);
    let rig = fan_rig_files(0, 0, files);
    rig.get().await;
    rig.start_static_renderer().await;
    let publications = rig.source.lock().await.publications().unwrap();
    let owned = serde_json::to_value(&publications.borrow().active).unwrap()[OWNERSHIP].clone();
    assert_ne!(owned, 0);
    for (n, mode) in [(101, Some(1)), (102, None)] {
        let fan = rig.request(fan_request(n, mode, 3700)).await;
        assert_eq!(fan["result"]["status"], 1, "{fan}");
        let published = serde_json::to_value(&publications.borrow().active).unwrap();
        let read = rig.get().await["status"].clone();
        assert_private_agree(n, &published, &read);
        assert_eq!(
            published["alwaysOverrideExternalLightingChanges"], true,
            "{n}: {published}"
        );
        assert_eq!(published["lightingRefreshRate"], 1, "{n}: {published}");
        assert_eq!(published[OWNERSHIP], owned, "{n}: {published}");
        assert_eq!(read[OWNERSHIP], owned, "{n}: {read}");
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

/// The members of the request's own publication that the next status read
/// must carry unchanged, compared path by path.
fn assert_agree(n: u32, published: &Value, read: &Value, members: &[(&str, &str)]) {
    for (member, path) in members {
        let at = |status: &Value| {
            let mut value = &status[*member];
            for key in path.split('.').filter(|key| !key.is_empty()) {
                value = &value[key];
            }
            value.clone()
        };
        let difference = first_difference(member.to_string(), &at(published), &at(read));
        assert_eq!(difference, None, "{n}: {member}.{path}");
    }
}

/// A clear that selects nothing publishes the saved intent at the class its
/// own step classified, so an unclassified clear agrees with the next read
/// after a persistent and after a temporary Performance override.
#[tokio::test]
async fn an_unclassified_clear_with_nothing_owned_publishes_what_the_next_read_carries() {
    use super::unclassified_external::{Form, fans::unclassified_fan_rig};
    for lifetime in [1_u8, 0] {
        let rig = unclassified_fan_rig(0, 0, Form::Rejected(5));
        rig.get().await;
        let set = rig.set(1, value(2, lifetime)).await;
        assert_eq!(set["result"]["status"], 1, "{lifetime}: {set}");
        let publications = rig.source.lock().await.publications().unwrap();
        let clear = rig.request(fan_request(2, None, 0)).await;
        assert_eq!(clear["result"]["status"], 0, "{lifetime}: {clear}");
        let published = serde_json::to_value(&publications.borrow().active).unwrap();
        let read = rig.get().await["status"].clone();
        assert!(!published["desiredState"].is_null(), "{published}");
        assert_agree(
            u32::from(lifetime),
            &published,
            &read,
            &[("desiredState", ""), ("thermalConvergence", "")],
        );
        rig.origin.stop();
        rig.stop().await;
    }
}

/// A classified clear with no stored profile set selects nothing either, on
/// external power and on battery, where its class is not the coarse external
/// one a guessed fallback would read at.
async fn classified_clear_without_a_profile_set(battery: bool) {
    let rig = fan_rig_files(0, 0, MemoryFiles::default());
    if battery {
        rig.port.state.lock().unwrap().actual = 0;
        rig.metadata.store(1, Ordering::Release);
    }
    rig.get().await;
    let preset = if battery { 3 } else { 2 };
    let set = rig.set(1, value(preset, 1)).await;
    assert_eq!(set["result"]["status"], 1, "{battery}: {set}");
    let publications = rig.source.lock().await.publications().unwrap();
    let revision = publications.borrow().active.revision();
    let clear = rig.request(fan_request(2, None, 0)).await;
    // Stored, with the hardware result it could not apply.
    assert!(clear["result"]["message"].is_string(), "{clear}");
    assert!(
        publications.borrow().active.revision() > revision,
        "published"
    );
    let published = serde_json::to_value(&publications.borrow().active).unwrap();
    let read = rig.get().await["status"].clone();
    assert_agree(
        2,
        &published,
        &read,
        &[("desiredState", "performance"), ("thermalConvergence", "")],
    );
    rig.origin.stop();
    rig.stop().await;
}

#[tokio::test]
async fn a_classified_clear_without_a_profile_set_publishes_what_the_next_read_carries() {
    classified_clear_without_a_profile_set(false).await;
    classified_clear_without_a_profile_set(true).await;
}

/// A saved Custom destination keeps its levels through a fan change and the
/// return to Automatic.
#[tokio::test]
async fn a_fan_publication_keeps_the_saved_custom_destination() {
    let rig = fan_rig(0, 0);
    rig.get().await;
    let custom = json!({
        "value": 5, "lifetime": 1,
        "customPerformance": {"cpu": 2, "gpu": 1, "maximumFans": false, "gpuClockOffsets": null},
        "gpuClockTuning": null,
    });
    let set = rig.set(1, custom).await;
    assert_eq!(set["result"]["status"], 1, "{set}");
    let publications = rig.source.lock().await.publications().unwrap();
    for (n, mode) in [(101, Some(1)), (102, Some(0))] {
        let revision = publications.borrow().active.revision();
        let fan = rig.request(fan_request(n, mode, 3700)).await;
        assert!(fan["result"]["message"].is_string(), "{fan}");
        assert!(
            publications.borrow().active.revision() > revision,
            "published"
        );
        let published = serde_json::to_value(&publications.borrow().active).unwrap();
        let read = rig.get().await["status"].clone();
        assert!(
            !published["desiredState"]["customPerformance"].is_null(),
            "{n}: {published}"
        );
        assert_agree(
            n,
            &published,
            &read,
            &[("desiredState", "customPerformance")],
        );
    }
    rig.origin.stop();
    rig.stop().await;
}
