use super::*;
use crate::service_status::{PROTOCOL_VERSION, thermal_convergence::DISCLOSURE_ACKNOWLEDGED};
use serde_json::json;

const ID: &str = "11111111-2222-3333-4444-555555555555";
const LEASE: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const USER: &str = "S-1-5-21-1-2-3-1001";

fn admitted(operation: &str, members: Value) -> bool {
    let mut request = members;
    request["operation"] = json!(operation);
    request["version"] = json!(PROTOCOL_VERSION);
    request["requestId"] = json!(ID);
    serde_json::from_value::<StatusRequest>(request).is_ok_and(|request| {
        assert!(request.is_cooling_pad());
        request.validate().is_ok()
    })
}

fn settings(change: impl FnOnce(&mut Value)) -> Value {
    let mut value = serde_json::to_value(SettingsDocument::default()).unwrap();
    change(&mut value);
    value
}

#[test]
fn requests_are_admitted_as_the_managed_codec_admits_them() {
    assert!(admitted("readCoolingPadStatus", json!({})));
    assert!(admitted("releaseCoolingPadControl", json!({})));
    assert!(!admitted(
        "releaseCoolingPadControl",
        json!({"force": true})
    ));
    for (rpm, seconds, id, accepted) in [
        (500, 1, LEASE, true),
        (3200, 30, LEASE, true),
        (450, 10, LEASE, false),
        (3250, 10, LEASE, false),
        (525, 10, LEASE, false),
        (900, 0, LEASE, false),
        (900, 31, LEASE, false),
        (900, 10, "00000000-0000-0000-0000-000000000000", false),
        (900, 10, "aaaaaaaa", false),
    ] {
        let members = json!({"leaseId": id, "rpm": rpm, "durationSeconds": seconds});
        assert_eq!(
            admitted("setCoolingPadDemandLease", members),
            accepted,
            "{rpm} {seconds} {id}"
        );
    }
    let remove = |id: &str| admitted("removeCoolingPadDemandLease", json!({"leaseId": id}));
    assert!(remove(LEASE));
    assert!(!remove("00000000-0000-0000-0000-000000000000"));
    let set = |value: Value| admitted("setCoolingPadSettings", json!({"settings": value}));
    assert!(set(settings(|_| {})));
    assert!(!set(settings(|value| value["fixedRpm"] = json!(525))));
    assert!(!set(settings(|value| value["fanMode"] = json!(5))));
    assert!(!set(settings(|value| value["waveDirection"] = json!(0))));
    assert!(!set(settings(
        |value| value["cpuCurve"] = json!([[40, 500]])
    )));
    assert!(!set(settings(|value| value["color"] = json!([1, 2, 3]))));
    assert!(!set(settings(|value| value["extra"] = json!(1))));
    assert!(!set(Value::Null));
}

fn status(access: i32) -> Snapshot {
    Snapshot::observed_read_only(1, access, false, false, vec![], None, String::new())
}

fn owned(policy: i32, disclosure: i32, lighting: Option<bool>) -> Snapshot {
    let convergence = json!({"policy": policy, "disclosure": disclosure});
    let mut value = status(0).bind_private_user(USER);
    let fields = &mut value.feature_fields;
    fields.insert("thermalConvergence".into(), convergence);
    fields.remove("alwaysOverrideExternalLightingChanges");
    if let Some(lighting) = lighting {
        let lighting = json!(lighting);
        fields.insert("alwaysOverrideExternalLightingChanges".into(), lighting);
    }
    value.with_cooling_pad_profile(Some((PowerSource::Battery, None)))
}

#[test]
fn the_policy_is_the_users_own_choice_after_its_disclosure() {
    let policy = |value: &Snapshot| {
        let policy = value.cooling_pad_policy(USER).unwrap();
        (policy.restore, policy.restore_lighting)
    };
    let seen = DISCLOSURE_ACKNOWLEDGED;
    let maintain = owned(MAINTAIN, seen, Some(true));
    assert_eq!(policy(&maintain), (true, true));
    assert_eq!(
        policy(&owned(MAINTAIN, DISCLOSURE_PENDING, Some(false))),
        (false, false)
    );
    assert_eq!(policy(&owned(MAINTAIN + 1, seen, None)), (false, false));
    assert_eq!(maintain.cooling_pad_policy("S-1-5-21-1-2-3-1002"), None);
    // A status whose user's store was not read decides nothing.
    let unread = status(0)
        .bind_private_user(USER)
        .with_cooling_pad_profile(Some((PowerSource::Battery, None)));
    assert_eq!(unread.cooling_pad_policy(USER), None);
}

#[test]
fn another_callers_status_carries_no_profile() {
    let shown = owned(MAINTAIN, 0, None);
    assert!(shown.cooling_pad_policy(USER).unwrap().profile.is_some());
    let inactive = shown.inactive_mutation();
    assert!(inactive.cooling_pad_profile.is_none());
    assert_eq!(inactive.cooling_pad_policy(USER), None);
    // A thermal request's own publication keeps it.
    let rebased = shown.rebase_thermal_mutation(&status(0));
    assert_eq!(
        rebased.cooling_pad_policy(USER),
        shown.cooling_pad_policy(USER)
    );
    // The profile never goes on the wire.
    let wire = serde_json::to_string(&shown).unwrap();
    assert!(!wire.to_lowercase().contains("coolingpadprofile"));
}
