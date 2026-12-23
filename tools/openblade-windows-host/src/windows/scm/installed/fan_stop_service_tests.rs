//! The pure parts of `fan_stop_service`: what the heartbeat pump reads and
//! the power-boundary decision. The flows run through the framed dispatcher
//! in `readiness_tests/fan_stop_guardian.rs`.
use super::*;
use crate::discovery::performance::ReadCustomLevels;
use std::sync::atomic::{AtomicBool, Ordering};

const ADMITTED: Admission = Admission {
    exact_device_verified: true,
    controllers_absent: true,
    power_known: true,
    session_admitted: true,
    system_active: true,
    profile_in_scope: true,
    power_in_scope: true,
    temperature_safe: true,
    ownership_confirmed: true,
    transaction_resolved: true,
    observed_power: None,
};

#[test]
fn the_pump_reads_only_a_fresh_admission_of_a_running_service() {
    let ended = std::sync::Arc::new(AtomicBool::new(false));
    let flag = ended.clone();
    let continuity = Continuity::new(move || flag.load(Ordering::SeqCst));
    // Nothing published yet: managed's all-false admission is Automatic too.
    assert_eq!(continuity.admission(), None);

    continuity.publish(Some(ADMITTED));
    assert_eq!(continuity.admission(), Some(ADMITTED));
    assert!(continuity.admission().unwrap().can_stop());

    // The Service's stop or the low-power gate ends it at once, whatever
    // was published.
    ended.store(true, Ordering::SeqCst);
    assert_eq!(continuity.admission(), None);
    ended.store(false, Ordering::SeqCst);
    assert_eq!(continuity.admission(), Some(ADMITTED));

    // An operation that ended publishes nothing.
    continuity.publish(None);
    assert_eq!(continuity.admission(), None);
}

#[test]
fn an_admission_the_runtime_stopped_publishing_is_not_answered_for() {
    let continuity = Continuity::with_stale(|| false, Duration::from_millis(20));
    continuity.publish(Some(ADMITTED));
    assert_eq!(continuity.admission(), Some(ADMITTED));
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(continuity.admission(), None);
    // The next pass makes it fresh again.
    continuity.publish(Some(ADMITTED));
    assert_eq!(continuity.admission(), Some(ADMITTED));
}

#[test]
fn the_pump_s_source_is_shared_with_its_thread() {
    let continuity: std::sync::Arc<dyn Continuation> =
        std::sync::Arc::new(Continuity::new(|| false));
    let pump = continuity.clone();
    assert_eq!(
        std::thread::spawn(move || pump.admission()).join().unwrap(),
        None
    );
}

#[test]
fn a_power_boundary_keeps_a_stop_unless_the_supply_grew() {
    use Boundary::{Deferred, None as Nothing, Release};
    use power::{BATTERY, EXTERNAL_UNKNOWN, PLUGGED_IN, USB_C};
    // Nothing owned: the boundary is the ordinary one.
    for source in [PLUGGED_IN, BATTERY, USB_C, EXTERNAL_UNKNOWN] {
        assert_eq!(power_boundary(false, false, source, USB_C), Nothing);
        // Recovery never defers: the release path replies its message.
        assert_eq!(power_boundary(true, true, source, USB_C), Release);
    }
    for (source, current, expected) in [
        // Only the owner may classify an external supply while it holds
        // the hardware.
        (EXTERNAL_UNKNOWN, USB_C, Deferred),
        (EXTERNAL_UNKNOWN, BATTERY, Deferred),
        // A known decrease, or the same supply, keeps the Stop.
        (BATTERY, USB_C, Deferred),
        (BATTERY, PLUGGED_IN, Deferred),
        (USB_C, PLUGGED_IN, Deferred),
        (USB_C, USB_C, Deferred),
        (BATTERY, BATTERY, Deferred),
        // A known increase returns to Auto first.
        (PLUGGED_IN, USB_C, Release),
        (PLUGGED_IN, BATTERY, Release),
        (USB_C, BATTERY, Release),
        // An unknown current supply cannot rank the boundary.
        (BATTERY, EXTERNAL_UNKNOWN, Release),
    ] {
        assert_eq!(
            power_boundary(true, false, source, current),
            expected,
            "{current} -> {source}"
        );
    }
}

#[test]
fn history_names_each_state_as_managed_interpolates_it() {
    for (value, name) in [
        (state::UNAVAILABLE, "Unavailable"),
        (state::INACTIVE, "Inactive"),
        (state::STOPPED, "Stopped"),
        (state::AUTOMATIC, "Automatic"),
        (state::RECOVERY_REQUIRED, "RecoveryRequired"),
        (state::STARTING, "Starting"),
        (state::RETURNING_TO_AUTOMATIC, "ReturningToAutomatic"),
    ] {
        assert_eq!(state_name(value), name);
    }
}

/// What the entry admits comes from the reading under the gate alone: a
/// pair out of scope refuses a Stop whatever the adapter read, a supply
/// other than USB-C refuses it, and no reading leaves the device
/// unverified. Only a Balanced pair on a limited adapter can stop the fans.
#[test]
fn the_entry_admission_is_the_reading_under_the_gate() {
    let reading = |performance, supply| {
        Some(EntryReading {
            performance,
            supply,
        })
    };
    let admitted = entry_admission(
        reading(ObservedPerformance::BalancedAutomatic, Some(power::USB_C)),
        true,
        true,
        true,
    );
    assert!(admitted.can_stop(), "{admitted:?}");
    assert_eq!(admitted.observed_power, Some(power::USB_C));

    for performance in [
        ObservedPerformance::PerformanceAutomatic,
        ObservedPerformance::FixedMaximum,
        ObservedPerformance::Custom {
            manual: false,
            levels: ReadCustomLevels::Unread,
        },
    ] {
        let admission = entry_admission(reading(performance, Some(power::USB_C)), true, true, true);
        assert!(admission.exact_device_verified && admission.power_in_scope);
        assert!(!admission.profile_in_scope, "{performance:?}");
        assert!(!admission.can_stop(), "{performance:?}");
    }

    for supply in [
        Some(power::BATTERY),
        Some(power::PLUGGED_IN),
        Some(power::EXTERNAL_UNKNOWN),
        None,
    ] {
        let admission = entry_admission(
            reading(ObservedPerformance::BalancedAutomatic, supply),
            true,
            true,
            true,
        );
        assert!(admission.profile_in_scope, "{supply:?}");
        assert!(!admission.can_stop(), "{supply:?}");
        assert_eq!(
            admission.power_known,
            supply.is_some_and(|supply| supply != power::EXTERNAL_UNKNOWN)
        );
    }

    let unread = entry_admission(None, true, true, true);
    assert!(!unread.exact_device_verified && !unread.profile_in_scope);
    assert_eq!(unread.observed_power, None);
    assert!(!unread.can_stop());
    assert!(!unread.ownership_confirmed);

    // The conditions that need no reading pass through.
    let refused = entry_admission(
        reading(ObservedPerformance::BalancedAutomatic, Some(power::USB_C)),
        false,
        false,
        false,
    );
    assert!(!refused.controllers_absent && !refused.session_admitted);
    assert!(!refused.system_active && !refused.transaction_resolved);
}

/// One spelling of managed's Balanced scope, for the status's projection
/// and the pair the entry read.
#[test]
fn only_balanced_is_in_the_stop_s_profile_scope() {
    assert!(balanced(Some(BALANCED)));
    for preset in [None, Some(0), Some(2), Some(3)] {
        assert!(!balanced(preset), "{preset:?}");
    }
    assert!(profile_in_scope(ObservedPerformance::BalancedAutomatic));
    assert!(!profile_in_scope(ObservedPerformance::PerformanceAutomatic));
    assert!(!profile_in_scope(ObservedPerformance::FixedMaximum));
}
