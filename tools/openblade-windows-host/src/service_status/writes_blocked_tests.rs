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
    let taken = tokio::time::Instant::now();
    let deadline = taken + Duration::from_secs(60);
    Snapshot::observed_read_only(0, 0, on_battery, false, vec![], None, "Awaiting.".into())
        .with_mailbox_read(
            ObservedPerformance::BalancedAutomatic,
            ReadConfirmation::new(taken, deadline, move || fresh),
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
    let thermal = read(ON_BATTERY, true).with_write_fence(true, false);
    assert!(blocked(thermal, false), "pending thermal row");
    // Owned HyperBoost blocks on unclassified external power even with Windows
    // AC presence, and not on battery.
    let external = |owned| {
        read(EXTERNAL, true)
            .with_external_power_presence(true)
            .with_write_fence(false, owned)
    };
    assert!(!blocked(external(false), false));
    assert!(blocked(external(true), false), "owned on external power");
    let on_battery = read(ON_BATTERY, true).with_write_fence(false, true);
    assert!(!blocked(on_battery, false));
}

/// A refused saved configuration blocks every write, is named first in its
/// owner's message and in nobody else's, and is decided again by each thermal
/// projection.
#[test]
fn a_refused_configuration_blocks_and_is_named_to_its_owner() {
    const OWNER: &str = "S-1-5-21-111-222-333-1001";
    let healthy = read(ON_BATTERY, true).message;
    let refused = read(ON_BATTERY, true)
        .with_configuration_refused(OWNER)
        .with_derived_writes_blocked(false);
    assert!(refused.writes_blocked);
    assert_eq!(
        refused.message,
        format!("{CONFIGURATION_REFUSED} {DEFAULTS_SHOWN} {healthy}")
    );
    assert_eq!(
        refused.project_private(Some(OWNER)).message,
        refused.message
    );
    for other in [None, Some("S-1-5-21-111-222-333-1002")] {
        let message = refused.project_private(other).message;
        assert!(!message.contains(CONFIGURATION_REFUSED), "{message}");
    }
    let kept = refused
        .clone()
        .private_policy_reconciling(PrivatePolicyFamily::Battery);
    assert!(kept.configuration_refused());
    let repaired = refused.private_policy_reconciling(PrivatePolicyFamily::Thermal);
    assert_eq!(repaired.message, healthy);
    assert!(!blocked(repaired, false));
}

/// A recovery-only process blocks every write and its message says why, in
/// each later message too, until the reason is withdrawn.
#[test]
fn a_recovery_only_process_blocks_and_says_why() {
    const WHY: &str = "Laptop controls are off.";
    let healthy = read(ON_BATTERY, true).message;
    let mut status = read(ON_BATTERY, true).with_recovery_only(Some(WHY));
    assert_eq!(status.message, format!("{healthy} {WHY}"));
    status.set_public_message("Read.");
    assert_eq!(status.message, format!("Read. {WHY}"));
    let status = status.with_derived_writes_blocked(false);
    assert!(status.writes_blocked);
    let status = status
        .with_recovery_only(None)
        .with_derived_writes_blocked(false);
    assert_eq!(status.message, "Read.");
    assert!(!status.writes_blocked);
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

/// A retained adapter class admits what an unclassified one does, and a
/// conflicting one nothing.
#[test]
fn an_unconfirmed_class_blocks_as_unclassified_power() {
    use observation::PowerClass::{Confirmed, Conflicting, Retained};
    for (class, present, owned, expected) in [
        (Confirmed, false, true, false),
        (Retained, true, false, false),
        (Retained, false, false, true),
        (Retained, true, true, true),
        (Conflicting, true, false, true),
    ] {
        let mut status = read(EXTERNAL, true)
            .with_external_power_presence(present)
            .with_write_fence(false, owned);
        status.active_power_source = 0;
        status.power_class = class;
        assert_eq!(
            blocked(status, false),
            expected,
            "{class:?} {present} {owned}"
        );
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

/// The device verification every publication ends with
/// (`with_device_verification`) comes after the fold, so it can only add a
/// block: verifying keeps the derived flag, and withdrawing blocks.
#[test]
fn a_later_verification_never_clears_a_block_and_a_withdrawal_blocks() {
    // An own fresh read stays verified and open.
    let open = read(ON_BATTERY, true)
        .with_derived_writes_blocked(false)
        .with_device_verification(false);
    assert!(open.device_verified && !open.writes_blocked);
    // A retained read verifies a status the fold blocked; it stays blocked.
    let retained = read(ON_BATTERY, false)
        .with_derived_writes_blocked(false)
        .with_device_verification(true);
    assert!(retained.device_verified && retained.writes_blocked);
    // A stage's open flag on a status whose read lapsed is withdrawn and
    // blocked.
    let mut lapsed = read(ON_BATTERY, false);
    lapsed.writes_blocked = false;
    let lapsed = lapsed.with_device_verification(false);
    assert!(!lapsed.device_verified && lapsed.writes_blocked);
}

/// A status without its own fresh read, such as a metadata status past the
/// confirmed state's retention, is verified only by the read source's
/// retained read, whatever a copy claims, and verifying it never opens
/// writes.
#[test]
fn a_status_without_its_own_read_is_verified_only_by_the_retained_read() {
    let mut metadata =
        Snapshot::observed_read_only(0, 0, ON_BATTERY, false, vec![], None, String::new());
    metadata.device_verified = true;
    metadata.writes_blocked = false;
    let claimed = metadata.clone().with_device_verification(false);
    assert!(!claimed.device_verified && claimed.writes_blocked);
    metadata.writes_blocked = true;
    let retained = metadata.with_device_verification(true);
    assert!(retained.device_verified && retained.writes_blocked);
    assert!(retained.confirmed_state.is_none());
}
