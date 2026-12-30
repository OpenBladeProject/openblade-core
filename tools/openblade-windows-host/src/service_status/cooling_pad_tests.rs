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
    // On battery, a source the status names.
    Snapshot::observed_read_only(1, access, true, false, vec![], None, String::new())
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
    value.with_cooling_pad_settings(Some(Default::default()))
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
        .with_cooling_pad_settings(Some(Default::default()));
    assert_eq!(unread.cooling_pad_policy(USER), None);
}

#[test]
fn another_callers_status_carries_no_profile() {
    let shown = owned(MAINTAIN, 0, None);
    assert!(shown.cooling_pad_policy(USER).unwrap().profile.is_some());
    let inactive = shown.inactive_mutation();
    assert!(inactive.cooling_pad_settings.is_none());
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

/// Saved settings that tell each source apart: 900, 1000 and 1100 RPM for
/// plugged in, battery and USB-C.
fn saved() -> SavedPadSettings {
    [900, 1000, 1100].map(|rpm| {
        Some(Settings {
            fan_mode: FanMode::Fixed,
            fixed_rpm: rpm,
            ..Settings::default()
        })
    })
}

/// The facts managed `PowerSourcePolicy.ProfileSource` reads.
#[derive(Clone, Copy)]
struct Facts {
    source: i32,
    reason: Option<i64>,
    external: Option<bool>,
    verified: bool,
    blocked: bool,
    access: i32,
}

/// An unnamed charger on a status that meets every condition.
const UNNAMED: Facts = Facts {
    source: 3,
    reason: Some(0),
    external: Some(true),
    verified: true,
    blocked: false,
    access: 0,
};

/// The source and speed the pad follows on a status of `facts`.
fn followed(facts: Facts) -> Option<(PowerSource, i32)> {
    let mut value = owned(MAINTAIN, 0, None).with_cooling_pad_settings(Some(saved()));
    value.active_power_source = facts.source;
    value.device_verified = facts.verified;
    // As every publication is: none carries a fresh read.
    value.writes_blocked = true;
    value.writes_held = facts.blocked;
    value.control_access = facts.access;
    for (name, member) in [
        ("observationReason", facts.reason.map(Value::from)),
        ("externalPowerPresent", facts.external.map(Value::from)),
    ] {
        match member {
            Some(member) => value.feature_fields.insert(name.into(), member),
            None => value.feature_fields.remove(name),
        };
    }
    let (source, settings) = value.cooling_pad_policy(USER).unwrap().profile?;
    Some((source, settings.unwrap().fixed_rpm))
}

/// Managed `CoolingPadChoosesAcOnlyWithFreshExternalPresenceWhenWattageIsMissing`,
/// with each condition of `PowerSourcePolicy.ProfileSource`.
#[test]
fn an_unnamed_or_retained_source_follows_plugged_in_only_on_confirmed_external_power() {
    let retained = Facts {
        source: 2,
        reason: Some(3),
        ..UNNAMED
    };
    let absent_reason = Facts {
        reason: None,
        ..UNNAMED
    };
    let retained_unnamed = Facts {
        reason: Some(3),
        ..UNNAMED
    };
    for facts in [UNNAMED, absent_reason, retained_unnamed, retained] {
        assert_eq!(followed(facts), Some((PowerSource::PluggedIn, 900)));
    }
    for base in [UNNAMED, retained] {
        for (condition, facts) in [
            (
                "no external power",
                Facts {
                    external: Some(false),
                    ..base
                },
            ),
            (
                "unpublished external power",
                Facts {
                    external: None,
                    ..base
                },
            ),
            (
                "unverified device",
                Facts {
                    verified: false,
                    ..base
                },
            ),
            (
                "blocked writes",
                Facts {
                    blocked: true,
                    ..base
                },
            ),
            ("inactive session", Facts { access: 1, ..base }),
        ] {
            assert_eq!(followed(facts), None, "{condition} {}", facts.source);
        }
    }
    // A missed probe or read is neither of the two reasons that confirm.
    for reason in [1, 2] {
        let facts = Facts {
            reason: Some(reason),
            ..UNNAMED
        };
        assert_eq!(followed(facts), None, "{reason}");
    }
}

/// A current class follows its own settings, whatever else the status says.
#[test]
fn a_classified_source_follows_its_own_settings() {
    for (source, expected) in [
        (0, (PowerSource::PluggedIn, 900)),
        (1, (PowerSource::Battery, 1000)),
        (2, (PowerSource::UsbC, 1100)),
    ] {
        let facts = Facts {
            source,
            external: Some(false),
            verified: false,
            blocked: true,
            ..UNNAMED
        };
        assert_eq!(followed(facts), Some(expected));
    }
}

/// An unnamed charger as the projections leave it before `writesBlocked` is
/// derived: the device is verified after that.
fn unnamed() -> Snapshot {
    let mut value = owned(MAINTAIN, 0, None).with_cooling_pad_settings(Some(saved()));
    value.active_power_source = 3;
    value.control_access = 0;
    value.external_power_present = true;
    value
        .feature_fields
        .insert("externalPowerPresent".into(), json!(true));
    value
}

/// `unnamed` as a publication ends: derived, then verified.
fn published(unsettled: bool) -> Snapshot {
    unnamed()
        .with_derived_writes_blocked(unsettled)
        .with_device_verification(true)
}

fn follows_a_profile(value: &Snapshot) -> bool {
    value.cooling_pad_policy(USER).unwrap().profile.is_some()
}

#[test]
fn a_missing_fresh_read_blocks_writes_and_not_the_pads_settings() {
    let published = published(false);
    assert!(published.writes_blocked);
    assert!(follows_a_profile(&published));
    // An unsettled write is a block managed's flag has too.
    assert!(!follows_a_profile(&self::published(true)));
}

#[cfg(feature = "service-fan-stop-v1")]
#[test]
fn a_fan_stop_recovery_holds_the_pads_settings() {
    assert!(!follows_a_profile(
        &published(false).with_fan_stop_writes_blocked(true)
    ));
}

#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[test]
fn a_paused_one_shot_holds_the_pads_settings() {
    let status = Default::default();
    assert!(follows_a_profile(
        &published(false).with_one_shot(&status, false)
    ));
    assert!(!follows_a_profile(
        &published(false).with_one_shot(&status, true)
    ));
}
