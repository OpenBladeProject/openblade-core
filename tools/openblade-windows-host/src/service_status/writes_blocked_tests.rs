//! `Snapshot::with_derived_writes_blocked`: every condition that blocks, and
//! the one healthy status that does not. The flag is a presentation fact;
//! `an_open_writes_blocked_flag_is_never_write_authority` (the readiness
//! mutation tests) shows no write path reads it.
use super::*;
use openblade_domain::thermal_observation::ObservedPerformance;
use std::time::Duration;

const ON_BATTERY: bool = true;
const EXTERNAL: bool = false;

/// A verified status with a fresh read, as `ReadSource` projects it before
/// the fold.
fn read(on_battery: bool, fresh: bool) -> Snapshot {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    Snapshot::observed_read_only(0, 0, on_battery, false, vec![], None, "Awaiting.".into())
        .with_mailbox_read(
            ObservedPerformance::BalancedAutomatic,
            ReadConfirmation::new(deadline, move || fresh),
        )
}

fn blocked(status: Snapshot, unsettled: bool) -> bool {
    status.with_derived_writes_blocked(unsettled).writes_blocked
}

#[test]
fn a_healthy_read_blocks_nothing() {
    assert!(!blocked(read(ON_BATTERY, true), false));
    // An unclassified external source stays open while Windows reports AC.
    assert!(!blocked(
        read(EXTERNAL, true).with_external_power_presence(true),
        false
    ));
}

#[test]
fn every_condition_blocks_alone() {
    let rows = [
        (
            "no verified device",
            Snapshot::observed_read_only(0, 0, ON_BATTERY, false, vec![], None, String::new()),
            false,
        ),
        (
            "unverified device with a fresh read",
            {
                let mut status = read(ON_BATTERY, true);
                status.device_verified = false;
                status
            },
            false,
        ),
        (
            "read retained or unavailable",
            read(ON_BATTERY, false),
            false,
        ),
        ("Fenced or unsettled record", read(ON_BATTERY, true), true),
        (
            "unconfirmed power, no AC presence",
            read(EXTERNAL, true),
            false,
        ),
        (
            "unconfirmed power, presence withdrawn",
            read(EXTERNAL, true).with_external_power_presence(false),
            false,
        ),
    ];
    for (name, status, unsettled) in rows {
        assert!(blocked(status, unsettled), "{name}");
    }
}

#[test]
fn the_fold_replaces_an_earlier_stage_s_value() {
    // A stage's forced true does not survive a healthy derivation, and a
    // stage's false does not hide a condition.
    let mut healthy = read(ON_BATTERY, true);
    healthy.writes_blocked = true;
    assert!(!blocked(healthy, false));
    let mut unsettled = read(ON_BATTERY, true);
    unsettled.writes_blocked = false;
    assert!(blocked(unsettled, true));
}

#[test]
fn saved_write_evidence_and_owned_hyperboost_block() {
    let thermal = read(ON_BATTERY, true).with_thermal_write_evidence(true, false);
    assert!(blocked(thermal, false), "pending thermal row");
    let battery = read(ON_BATTERY, true).with_battery_write_evidence(true);
    assert!(blocked(battery, false), "pending battery row");
    // Owned HyperBoost blocks on unclassified external power even with Windows
    // AC presence, and not on battery.
    let external = |owned| {
        read(EXTERNAL, true)
            .with_external_power_presence(true)
            .with_thermal_write_evidence(false, owned)
    };
    assert!(!blocked(external(false), false));
    assert!(blocked(external(true), false), "owned on external power");
    let on_battery = read(ON_BATTERY, true).with_thermal_write_evidence(false, true);
    assert!(!blocked(on_battery, false));
}

#[cfg(feature = "service-hyperboost-v1")]
#[test]
fn a_hyperboost_journal_fault_or_pending_restore_blocks() {
    let journal = |restore_pending, journal_blocked| HyperBoostStatus {
        restore_pending,
        journal_blocked,
        ..HyperBoostStatus::UNOBSERVED
    };
    for (name, status, expected) in [
        ("safe journal", journal(Some(false), Some(false)), false),
        ("restore pending", journal(Some(true), Some(true)), true),
        // Managed blocks an invalid document and reports no pending restore.
        ("journal fault", journal(Some(false), Some(true)), true),
        // The first unreadable journal resolves to pending and blocked.
        (
            "unreadable journal",
            journal(None, None).resolved(&HyperBoostStatus::UNOBSERVED),
            true,
        ),
        // An unreadable journal keeps the last answer.
        (
            "unreadable after safe",
            journal(None, None).resolved(&journal(Some(false), Some(false))),
            false,
        ),
    ] {
        let observed = read(ON_BATTERY, true).with_hyperboost(&status);
        assert_eq!(blocked(observed, false), expected, "{name}");
    }
}

/// The Agent's lighting ladder reads the folded flag: a false one leaves the
/// controls available, a true one makes them unavailable.
#[cfg(feature = "service-lighting-policy-v1")]
#[test]
fn the_lighting_view_admits_on_a_false_flag_and_refuses_on_a_true_one() {
    let view = |unsettled| {
        read(ON_BATTERY, true)
            .with_derived_writes_blocked(unsettled)
            .lighting_view()
            .uniform(false)
            .controls_unavailable
    };
    assert!(!view(false));
    assert!(view(true));
}

#[test]
fn a_status_redacted_for_another_caller_or_with_a_private_family_down_blocks() {
    let redacted = read(ON_BATTERY, true).redact_private();
    assert!(blocked(redacted, false), "redacted for another caller");
    for family in [PrivatePolicyFamily::Thermal, PrivatePolicyFamily::Battery] {
        let down = read(ON_BATTERY, true).private_policy_unavailable(family);
        assert!(
            blocked(down, false),
            "family {} unavailable",
            family as usize
        );
    }
}
