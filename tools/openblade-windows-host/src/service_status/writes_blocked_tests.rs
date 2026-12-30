//! `writesBlocked` (`write_block`): a healthy status between two readings
//! blocks nothing, and each source of a block blocks alone. The flag is a
//! presentation fact; `an_open_writes_blocked_flag_is_never_write_authority`
//! (the readiness mutation tests) shows no write path reads it.
use super::*;

const ON_BATTERY: bool = true;
const EXTERNAL: bool = false;

/// The verified laptop between two readings: no fresh one, as managed's
/// status is a minute after its last observation.
fn healthy(on_battery: bool) -> Snapshot {
    let mut status =
        Snapshot::observed_read_only(0, 0, on_battery, false, vec![], None, "Awaiting.".into())
            .with_external_power_presence(!on_battery);
    status.device_verified = true;
    assert!(status.writes_blocked && status.read_confirmation.is_none());
    status
}

fn blocked(status: Snapshot, blocks: WriteBlocks) -> bool {
    status.with_write_blocks(blocks).writes_blocked
}

const NONE: WriteBlocks = WriteBlocks {
    unsettled: false,
    owns_hyperboost: false,
    one_shot_paused: false,
    fan_stop_recovery: false,
    reads_failed: false,
    classless: false,
    controls_off: false,
};

#[test]
fn a_healthy_laptop_between_two_readings_blocks_nothing() {
    assert!(!blocked(healthy(ON_BATTERY), NONE));
    // An unclassified external source stays open while Windows reports AC.
    assert!(!blocked(healthy(EXTERNAL), NONE));
}

/// Nothing but the read source opens writes: a status it never projected
/// blocks them, whatever its own facts say.
#[test]
fn a_status_no_read_source_projected_blocks() {
    let mut status = healthy(ON_BATTERY);
    status.writes_blocked = false;
    status.derive_writes_blocked();
    assert!(status.writes_blocked);
}

#[test]
fn every_source_the_read_source_knows_blocks_alone() {
    type Block = fn(&mut WriteBlocks);
    let rows: [(&str, Block); 5] = [
        ("an unsettled write", |b| b.unsettled = true),
        ("a one-shot pause", |b| b.one_shot_paused = true),
        ("a Fan Stop recovery", |b| b.fan_stop_recovery = true),
        ("a third failed reading", |b| b.reads_failed = true),
        ("a lasting reason", |b| b.controls_off = true),
    ];
    for (name, set) in rows {
        let mut blocks = NONE;
        set(&mut blocks);
        for on_battery in [ON_BATTERY, EXTERNAL] {
            assert!(blocked(healthy(on_battery), blocks), "{name}");
        }
    }
}

#[test]
fn an_unverified_device_blocks() {
    let mut status = healthy(ON_BATTERY);
    status.device_verified = false;
    assert!(blocked(status, NONE));
}

/// Each publication decides the flag anew: an earlier value neither stays nor
/// hides a block.
#[test]
fn the_flag_is_never_carried_over() {
    let held = healthy(ON_BATTERY).with_write_blocks(WriteBlocks {
        unsettled: true,
        ..NONE
    });
    assert!(held.writes_blocked && held.holds_unsettled_write());
    let settled = held.with_write_blocks(NONE);
    assert!(!settled.writes_blocked && !settled.holds_unsettled_write());
    let mut lost = settled;
    lost.device_verified = false;
    assert!(blocked(lost, NONE));
}

/// The charger's own rows: whether its class is current, Windows reports AC,
/// native owns HyperBoost, or a round found no class while the laptop was in
/// doubt.
#[test]
fn a_charger_without_a_current_class_blocks_unless_windows_confirms_it() {
    use observation::PowerClass::{Confirmed, Conflicting, Retained};
    const UNNAMED: i32 = 3;
    const PLUGGED_IN: i32 = 0;
    const USB_C: i32 = 2;
    for (source, class, present, owned, classless, expected) in [
        (PLUGGED_IN, Confirmed, false, true, true, false),
        (USB_C, Confirmed, false, true, true, false),
        (UNNAMED, Confirmed, true, false, false, false),
        (UNNAMED, Confirmed, false, false, false, true),
        (UNNAMED, Confirmed, true, true, false, true),
        (UNNAMED, Confirmed, true, false, true, true),
        // A retained class admits what an unnamed charger does.
        (PLUGGED_IN, Retained, true, false, false, false),
        (PLUGGED_IN, Retained, false, false, false, true),
        (PLUGGED_IN, Retained, true, true, false, true),
        (PLUGGED_IN, Retained, true, false, true, true),
        // Classes that contradict each other admit nothing.
        (PLUGGED_IN, Conflicting, true, false, false, true),
        (UNNAMED, Conflicting, true, false, false, true),
    ] {
        let mut status = healthy(EXTERNAL).with_external_power_presence(present);
        status.active_power_source = source;
        status.power_class = class;
        let blocks = WriteBlocks {
            owns_hyperboost: owned,
            classless,
            ..NONE
        };
        assert_eq!(
            blocked(status, blocks),
            expected,
            "{source} {class:?} {present} {owned} {classless}"
        );
    }
    let on_battery = WriteBlocks {
        owns_hyperboost: true,
        classless: true,
        ..NONE
    };
    assert!(!blocked(healthy(ON_BATTERY), on_battery));
}

/// A recovery-only process says why in each later message too, until the
/// reason is withdrawn. Its block is the lasting reason's.
#[test]
fn a_recovery_only_process_says_why() {
    const WHY: &str = "Laptop controls are off.";
    let message = healthy(ON_BATTERY).message;
    let mut status = healthy(ON_BATTERY).with_recovery_only(Some(WHY));
    assert_eq!(status.message, format!("{message} {WHY}"));
    status.set_public_message("Read.");
    assert_eq!(status.message, format!("Read. {WHY}"));
    assert_eq!(status.with_recovery_only(None).message, "Read.");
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
        let observed = healthy(ON_BATTERY).with_hyperboost(&status);
        assert_eq!(blocked(observed, NONE), expected, "{name}");
    }
}

/// The Agent's lighting ladder reads the derived flag: a false one leaves the
/// controls available, a true one makes them unavailable.
#[cfg(feature = "service-lighting-policy-v1")]
#[test]
fn the_lighting_view_admits_on_a_false_flag_and_refuses_on_a_true_one() {
    let view = |unsettled| {
        healthy(ON_BATTERY)
            .with_write_blocks(WriteBlocks { unsettled, ..NONE })
            .lighting_view()
            .uniform(false)
            .controls_unavailable
    };
    assert!(!view(false));
    assert!(view(true));
}

/// The active session's other account and a saved family that could not be
/// read are blocked. Another session keeps the Service's own answer, as
/// managed's does.
#[test]
fn a_view_without_the_users_saved_settings_blocks() {
    let open = healthy(ON_BATTERY).with_write_blocks(NONE);
    assert!(open.redact_private().writes_blocked);
    let inactive = open.inactive_mutation();
    assert!(!inactive.writes_blocked);
    assert_eq!(inactive.control_access, 1);
    let mut held = open.clone().with_write_blocks(WriteBlocks {
        unsettled: true,
        ..NONE
    });
    assert!(held.inactive_mutation().writes_blocked);
    // A user bound again is no longer another caller.
    held = open.redact_private().bind_private_user("S-1-5-21-1");
    assert!(!blocked(held, NONE));
    for family in [PrivatePolicyFamily::Thermal, PrivatePolicyFamily::Battery] {
        let down = open.private_policy_unavailable(family);
        assert!(down.writes_blocked, "family {}", family as usize);
        let up = down.private_policy_reconciling(family);
        assert!(!blocked(up, NONE), "family {}", family as usize);
    }
}

/// A status without its own fresh reading is verified only by the read
/// source's verification, whatever a copy claims.
#[test]
fn a_status_without_its_own_read_is_verified_only_by_the_read_source() {
    for retained in [false, true] {
        let status = healthy(ON_BATTERY).with_device_verification(retained);
        assert_eq!(status.device_verified, retained);
        assert!(status.confirmed_state.is_none());
        assert_eq!(blocked(status, NONE), !retained);
    }
}
