//! What a client is shown of a missed refresh, per member, and that only the
//! wire form carries it.
use super::*;
use serde_json::{json, to_value};

const UNKNOWN: i32 = 3;

/// A completed observation: Windows AC, or battery power.
fn completed(access: i32, battery: bool, controllers: &[&str]) -> Snapshot {
    let controllers = controllers.iter().map(|name| (*name).to_owned()).collect();
    Snapshot::observed_read_only(4, access, battery, false, controllers, None, String::new())
        .with_external_power_presence(!battery)
}

/// The refresh that brought no evidence after it.
fn missed(access: i32) -> Snapshot {
    Snapshot::observed_read_only(
        5,
        access,
        false,
        false,
        Vec::new(),
        Some("Controllers could not be read."),
        String::new(),
    )
}

fn strict(status: &Snapshot) -> Value {
    to_value(status).unwrap()
}

fn client(status: &Snapshot) -> Value {
    to_value(ClientStatus::of(status.clone())).unwrap()
}

/// Every observed member a missed refresh leaves unknown is shown as the last
/// completed one had it, and none reaches the status the Service decides from.
#[test]
fn clients_are_shown_each_retained_member() {
    let mut observed = completed(0, true, &["RazerAppEngine"]);
    for (member, value) in [
        ("unsupportedLaptop", json!(true)),
        ("displayBrightnessHidAvailability", json!(2)),
        ("padlessHyperBoostEligibility", json!(1)),
        ("hyperBoostBlockingControllers", json!(["RazerAppEngine"])),
    ] {
        observed.feature_fields.insert(member.into(), value);
    }
    let late = missed(0).with_retained_observation(observed.clone(), false);
    assert_eq!(strict(&late), strict(&missed(0)));
    let shown = client(&late);
    let observed = strict(&observed);
    for member in [
        "activePowerSource",
        "potentialControllers",
        "controllerDetectionWarning",
        "unsupportedLaptop",
        "displayBrightnessHidAvailability",
        "padlessHyperBoostEligibility",
        "hyperBoostBlockingControllers",
    ] {
        assert_eq!(shown[member], observed[member], "{member}");
        assert_ne!(shown[member], strict(&late)[member], "{member}");
    }
    assert_eq!(shown["writesBlocked"], true);
    assert_eq!(shown["revision"], 5);
}

/// `writesBlocked` follows the current status alone, in both directions.
#[test]
fn the_write_block_is_never_the_retained_one() {
    for (current, retained) in [(true, false), (false, true)] {
        let mut late = missed(0);
        late.writes_blocked = current;
        let mut observed = completed(0, false, &[]);
        observed.writes_blocked = retained;
        let late = late.with_retained_observation(observed, false);
        assert_eq!(client(&late)["writesBlocked"], current);
    }
}

/// Why the controls are off follows the current status alone, as the write
/// block it explains does: an old reason names nothing that holds now.
#[cfg(feature = "service-mailbox-observation-v1")]
#[test]
fn the_reason_the_controls_are_off_is_never_the_retained_one() {
    use observation::ControlsOff::{ChangeUnconfirmed, FansNotReturned};
    for (current, retained) in [
        (None, Some(FansNotReturned)),
        (Some(ChangeUnconfirmed), None),
        (Some(ChangeUnconfirmed), Some(FansNotReturned)),
    ] {
        let observed = completed(0, true, &[]).with_controls_off(retained);
        let late = missed(0)
            .with_controls_off(current)
            .with_retained_observation(observed, false);
        let shown = client(&late);
        assert_eq!(shown["activePowerSource"], 1);
        assert_eq!(
            shown["controlsOffReason"],
            current.map_or(0, |reason| reason as u8)
        );
    }
    // A status that carries no reason gains none.
    let observed = completed(0, true, &[]).with_controls_off(Some(FansNotReturned));
    let late = client(&missed(0).with_retained_observation(observed, false));
    assert!(late.get("controlsOffReason").is_none(), "{late}");
}

/// A power class the current status has of its own is not replaced.
#[test]
fn a_current_power_class_outranks_the_retained_battery() {
    for (current, shown) in [(0, 0), (2, 2), (UNKNOWN, 1)] {
        let mut late = missed(0);
        late.active_power_source = current;
        let late = late.with_retained_observation(completed(0, true, &[]), false);
        assert_eq!(client(&late)["activePowerSource"], shown, "{current}");
    }
}

/// Retained AC presence is shown under the conditions of a current one.
#[test]
fn retained_external_power_needs_a_verified_device_and_the_controls() {
    let late = |change: fn(&mut Snapshot)| {
        let mut late = missed(0);
        late.device_verified = true;
        late.feature_fields
            .insert("externalPowerPresent".into(), json!(false));
        late.feature_fields
            .insert("observationReason".into(), json!(0));
        change(&mut late);
        let late = late.with_retained_observation(completed(0, false, &[]), false);
        client(&late)["externalPowerPresent"].clone()
    };
    assert_eq!(late(|_| {}), true);
    assert_eq!(late(|status| status.device_verified = false), false);
    assert_eq!(late(|status| status.control_access = 1), false);
    assert_eq!(
        late(|status| status.diagnostics.caller_denied = true),
        false
    );
    for (reason, shown) in [(1, false), (2, false), (3, true)] {
        let mut status = missed(0);
        status.device_verified = true;
        status
            .feature_fields
            .insert("externalPowerPresent".into(), json!(false));
        status
            .feature_fields
            .insert("observationReason".into(), json!(reason));
        let status = status.with_retained_observation(completed(0, false, &[]), false);
        assert_eq!(client(&status)["externalPowerPresent"], shown, "{reason}");
    }
    // A build that publishes no such member gains none.
    let status = missed(0).with_retained_observation(completed(0, false, &[]), false);
    assert_eq!(
        client(&status).get("externalPowerPresent"),
        strict(&status).get("externalPowerPresent")
    );
}

/// A retained observation that ends, or that says something else, is a new
/// publication although the current status is the same.
#[test]
fn a_change_clients_alone_see_is_a_new_publication() {
    let battery = missed(0).with_retained_observation(completed(0, true, &[]), false);
    let named = missed(0).with_retained_observation(completed(0, true, &["Synapse"]), false);
    assert!(battery.publishes_as(&battery.clone()).unwrap());
    assert!(!battery.publishes_as(&named).unwrap());
    assert!(!battery.publishes_as(&missed(0)).unwrap());
    assert!(!missed(0).publishes_as(&battery).unwrap());
    // The same to a client, and not to the Service.
    let mut current = missed(0);
    current.active_power_source = 1;
    current.desired_state = completed(0, true, &[]).desired_state;
    let current = current.with_retained_observation(completed(0, true, &[]), false);
    assert_eq!(client(&current), client(&battery));
    assert!(!battery.publishes_as(&current).unwrap());
}

/// A controller the retained observation named pauses convergence for
/// clients, except where managed decides an earlier step first.
#[cfg(feature = "service-profile-triggers-v1")]
#[test]
fn a_retained_controller_pauses_the_shown_convergence() {
    let shown = |controllers: &[&str], state: i32, reason: i32, components: Value| {
        let mut late = missed(0);
        late.feature_fields.insert(
            "thermalConvergence".into(),
            json!({
                "policy": 0, "disclosure": 0, "state": state,
                "affectedComponents": components, "reason": reason,
                "explicitReapplyRequired": false,
            }),
        );
        let late = late.with_retained_observation(completed(0, true, controllers), false);
        let current = strict(&late)["thermalConvergence"].clone();
        let shown = client(&late)["thermalConvergence"].clone();
        (shown != current).then_some(shown)
    };
    const NAMED: &[&str] = &["RazerAppEngine"];
    const PAUSED: i32 = 3;
    let paused = shown(NAMED, 2, 0, json!([0])).unwrap();
    assert_eq!(paused["state"], PAUSED);
    assert_eq!(
        paused["reason"],
        thermal_convergence::Reason::CompetingControllerPresent as i32
    );
    assert_eq!(paused["affectedComponents"], json!([]));
    assert_eq!(shown(&[], 2, 0, json!([0])), None);
    use thermal_convergence::Reason;
    for earlier in [
        Reason::ConfigurationQuarantined,
        Reason::StrictPolicy,
        Reason::UpgradeDisclosurePending,
        Reason::LowPower,
        Reason::PowerUnsettled,
    ] {
        assert_eq!(shown(NAMED, PAUSED, earlier as i32, json!([])), None);
    }
    // A reservation that awaits its observation is shown as it is.
    assert_eq!(shown(NAMED, 1, 0, json!([0])), None);
    assert!(shown(NAMED, 1, 0, json!([])).is_some());
}

/// A status nobody owns is shown as the defaults, whatever its overlay holds,
/// and its owner's to nobody else.
#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn an_unowned_view_shows_no_retained_intent() {
    const OWNER: &str = "S-1-5-21-111-222-333-1001";
    const OTHER: &str = "S-1-5-21-111-222-333-1002";
    let late = missed(0).with_retained_observation(completed(0, true, &[]), false);
    let defaults = client(&late.without_private_policy());
    let held = late
        .with_retained_power(
            || Some(true),
            false,
            |battery| Ok(saved_on_battery(battery)),
        )
        .unwrap();
    for sid in [None, Some(OWNER), Some(OTHER)] {
        assert_eq!(client(&held.project_private(sid)), defaults, "{sid:?}");
    }
    let owned = held.bind_private_user(OWNER);
    let own = client(&owned.project_private(Some(OWNER)));
    let taken = client(&owned.bind_private_user(OTHER));
    for member in ["desiredState", "batteryPolicyOverride"] {
        assert_ne!(own[member], defaults[member], "{member}");
    }
    assert_eq!(
        taken["desiredState"]["battery"],
        defaults["desiredState"]["battery"]
    );
    assert_ne!(taken["desiredState"]["performance"]["value"], 0);
    assert!(taken["batteryPolicyOverride"].is_null(), "{taken}");
}

/// A saved battery preset with a 60% limit and no protection.
#[cfg(feature = "service-thermal-mutation-v1")]
fn saved_on_battery(mut battery: Snapshot) -> Snapshot {
    battery.desired_state.performance.value = 0;
    battery
        .saved_battery_settings(openblade_domain::battery_history::Desired {
            limit: 60,
            protection: false,
            temporary: false,
        })
        .with_battery_overrides(Some(60), Some(false))
}

/// A view of the saved settings resolves them on battery wherever clients are
/// shown battery, whether or not a capture agrees, and reads them nowhere
/// else.
#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn a_saved_view_follows_the_battery_source_clients_are_shown() {
    let shown = |status: Snapshot, battery: bool, capture: Option<Option<bool>>| {
        let late = status.with_retained_observation(completed(0, battery, &[]), false);
        let late = match capture {
            Some(capture) => late.with_retained_power(|| capture, true, Ok).unwrap(),
            None => late,
        };
        let mut read = false;
        let view = late.with_shown_battery_intent(|battery| {
            read = true;
            Ok(saved_on_battery(battery))
        });
        let view = client(&view.unwrap());
        let battery = &view["desiredState"]["battery"];
        let settings = json!([
            view["desiredState"]["performance"]["value"],
            battery["configuredPolicy"]["chargeLimitPercent"],
            battery["protectionEnabled"],
            view["batteryPolicyOverride"]["chargeLimitPercent"],
            view["batteryProtectionOverride"],
        ]);
        (view["activePowerSource"].clone(), settings, read)
    };
    let saved = json!([0, 60, false, 60, false]);
    for capture in [None, Some(None), Some(Some(true))] {
        let view = shown(missed(0), true, capture);
        assert_eq!(view, (json!(1), saved.clone(), true), "{capture:?}");
    }
    for (status, battery, capture) in [
        (missed(0), true, Some(Some(false))),
        (missed(0), false, None),
        // The status already shows its own class.
        (completed(0, true, &[]), true, None),
    ] {
        let (_, settings, read) = shown(status, battery, capture);
        assert_ne!(settings, saved);
        assert!(!read);
    }
}

/// A charge to full that continues on battery shows with the other battery
/// settings there.
#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn a_saved_view_shows_a_charge_to_full_on_battery() {
    let charging = openblade_domain::battery_history::Desired {
        limit: 60,
        protection: true,
        temporary: true,
    };
    let view = missed(0)
        .with_retained_observation(completed(0, true, &[]), false)
        .with_shown_battery_intent(|battery| {
            let battery = battery.saved_battery_settings(charging);
            Ok(battery.with_battery_overrides(None, None))
        })
        .unwrap();
    assert_eq!(client(&view)["fullChargeOverride"], true);
}

/// Another caller is shown neither the user's intent on battery nor the Stop
/// offered to their pair.
#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn a_redacted_view_drops_the_retained_private_members() {
    let intent = |blank: Snapshot| {
        let mut battery = blank;
        battery.desired_state.performance.value = 0;
        battery.performance_override = Some(FeatureRecord::from_iter([
            ("value".into(), json!(0)),
            ("lifetime".into(), json!(0)),
        ]));
        Ok(battery)
    };
    let late = missed(0)
        .with_retained_observation(completed(0, true, &[]), false)
        .with_retained_power(|| Some(true), false, intent)
        .unwrap();
    let shown = client(&late);
    assert_eq!(shown["desiredState"]["performance"]["value"], 0);
    assert_eq!(shown["performanceOverride"]["value"], 0);
    let redacted = client(&late.inactive_mutation());
    assert_eq!(redacted["activePowerSource"], 1);
    assert_eq!(redacted["performanceOverride"], Value::Null);
    assert_eq!(
        redacted["desiredState"]["performance"],
        strict(&completed(1, true, &[]))["desiredState"]["performance"]
    );
}

/// The Fan Stop status of the retained evidence is shown only where the
/// current refresh had none, with this user's own settings, and no other
/// caller is offered the Stop.
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[test]
fn a_retained_stop_is_offered_to_its_own_pair_alone() {
    // Managed `FanStopState.Inactive`.
    const INACTIVE: i32 = 1;
    let mut observed = completed(0, false, &[]);
    let mut offered = fan_stop::public_status();
    offered["unavailableReason"] = json!(0);
    offered["state"] = json!(INACTIVE);
    offered["canStop"] = json!(true);
    observed
        .feature_fields
        .insert("fanStopStatus".into(), offered.clone());
    let mut late = missed(0);
    late.feature_fields
        .insert("fanStopStatus".into(), fan_stop::public_status());
    let kept = |late: &Snapshot, evident| {
        late.clone()
            .with_retained_observation(observed.clone(), evident)
    };
    assert_eq!(client(&kept(&late, true))["fanStopStatus"], offered);
    assert_eq!(
        client(&kept(&late, false))["fanStopStatus"],
        strict(&late)["fanStopStatus"]
    );
    let redacted = kept(&late, true).inactive_mutation();
    assert_eq!(client(&redacted)["fanStopStatus"]["canStop"], false);
    // A status the guardian decided now stays.
    late.feature_fields.get_mut("fanStopStatus").unwrap()["unavailableReason"] = json!(3);
    assert_eq!(
        client(&kept(&late, true))["fanStopStatus"],
        strict(&late)["fanStopStatus"]
    );
}

/// A mutation's reply, rebased on a newer publication, keeps the intent on
/// battery its own projection resolved.
#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn a_rebase_carries_the_retained_intent() {
    let late = || missed(0).with_retained_observation(completed(0, true, &[]), false);
    let projected = late()
        .with_retained_power(
            || Some(true),
            false,
            |mut battery| {
                battery.desired_state.performance.value = 0;
                Ok(battery)
            },
        )
        .unwrap()
        .bind_private_user("S-1-5-21-111-222-333-1001");
    let rebased = client(&projected.rebase_thermal_mutation(&late()));
    assert_eq!(rebased["activePowerSource"], 1);
    assert_eq!(rebased["desiredState"]["performance"]["value"], 0);
}

/// Intent on battery is resolved only where the observation and the Service's
/// own capture agree and the status does not show it already.
#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn intent_on_battery_needs_the_capture_to_agree() {
    let asked = |battery: bool, capture: Option<bool>, resolved: bool| {
        let asked = std::cell::Cell::new(false);
        missed(0)
            .with_retained_observation(completed(0, battery, &[]), false)
            .with_retained_power(
                || capture,
                resolved,
                |blank| {
                    asked.set(true);
                    Ok(blank)
                },
            )
            .unwrap();
        asked.get()
    };
    assert!(asked(true, Some(true), false));
    assert!(!asked(true, Some(true), true));
    assert!(!asked(true, Some(false), false));
    assert!(!asked(true, None, false));
    assert!(!asked(false, Some(true), false));
    // Without a retained observation nothing is captured for it.
    missed(0)
        .with_retained_power(|| panic!("a capture"), false, |_| panic!("an intent"))
        .unwrap();
}
