use super::fake::{Call, Client};
use super::*;
use openblade_domain::fan_stop::{EndReason, eligibility::power};
use std::sync::{Arc, Mutex};

fn operation(last: u8) -> OperationId {
    OperationId::parse(&format!("0f8fad5b-d9cb-469f-a165-7086772895{last:02x}")).unwrap()
}

const SAFE: Admission = Admission {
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
    observed_power: Some(power::USB_C),
};

#[test]
fn admission_predicates_are_managed_s() {
    assert!(SAFE.can_write() && SAFE.can_stop() && SAFE.can_return_to_automatic());
    assert!(!Admission::NONE.can_write());
    // CanWrite's five inputs each refuse every predicate.
    for unsafe_write in [
        Admission {
            exact_device_verified: false,
            ..SAFE
        },
        Admission {
            controllers_absent: false,
            ..SAFE
        },
        Admission {
            power_known: false,
            ..SAFE
        },
        Admission {
            session_admitted: false,
            ..SAFE
        },
        Admission {
            transaction_resolved: false,
            ..SAFE
        },
    ] {
        assert!(!unsafe_write.can_write());
        assert!(!unsafe_write.can_stop());
        assert!(!unsafe_write.can_return_to_automatic());
    }
    // The entry conditions refuse Stop and leave Auto.
    for entry in [
        Admission {
            system_active: false,
            ..SAFE
        },
        Admission {
            profile_in_scope: false,
            ..SAFE
        },
        Admission {
            power_in_scope: false,
            ..SAFE
        },
        Admission {
            temperature_safe: false,
            ..SAFE
        },
    ] {
        assert!(entry.can_write() && !entry.can_stop());
        assert!(entry.can_return_to_automatic());
    }
    // Auto alone needs ownership.
    let unowned = Admission {
        ownership_confirmed: false,
        ..SAFE
    };
    assert!(unowned.can_stop() && !unowned.can_return_to_automatic());
}

#[test]
fn a_closure_is_a_continuation() {
    let source: Arc<dyn Continuation> = Arc::new(|| Some(SAFE));
    assert_eq!(source.admission(), Some(SAFE));
    let lost: Arc<dyn Continuation> = Arc::new(|| None);
    assert_eq!(lost.admission(), None);
}

#[test]
fn the_unavailable_client_keeps_its_startup_and_starts_nothing() {
    for startup in [
        StartupDisposition::Clear,
        StartupDisposition::Unresolved,
        StartupDisposition::Unknown,
    ] {
        let client = Unavailable::new(startup);
        assert_eq!(client.availability(), Availability::GUARDIAN_UNAVAILABLE);
        assert!(!client.availability().available());
        assert_eq!(client.startup_disposition(), startup);
        assert_eq!(client.snapshot(), idle());
        assert_eq!(
            client.start(operation(1), FanStopSettings::default()),
            Submission::NotSubmitted
        );
        assert_eq!(client.request_auto(operation(1)), Submission::NotSubmitted);
        client.close();
        assert!(client.wait_closed(Duration::ZERO));
        assert_eq!(client.snapshot(), idle());
        assert_eq!(*client.changes().borrow(), 0);
    }
}

#[test]
fn the_idle_status_is_unowned_and_unreleased() {
    let idle = idle();
    assert_eq!(idle.operation, OperationId::EMPTY);
    assert_eq!((idle.revision, idle.phase), (0, Phase::Idle));
    assert!(!idle.released());
}

#[test]
fn the_fake_starts_as_managed_s_client_does() {
    let client = Client::default();
    assert_eq!(client.availability(), Availability::AVAILABLE);
    let settings = FanStopSettings::default();

    assert_eq!(
        client.start(OperationId::EMPTY, settings),
        Submission::NotSubmitted
    );
    let malformed = FanStopSettings {
        cpu_limit_celsius: 0,
        ..settings
    };
    assert_eq!(
        client.start(operation(1), malformed),
        Submission::NotSubmitted
    );
    assert_eq!(client.snapshot(), idle());

    assert_eq!(client.start(operation(1), settings), Submission::Submitted);
    let starting = client.snapshot();
    assert_eq!(
        (starting.operation, starting.revision, starting.phase),
        (operation(1), 1, Phase::Starting)
    );
    assert!(starting.command_pending);
    // A start changes the snapshot without a notification, as managed's does.
    assert_eq!(*client.changes().borrow(), 0);

    // An unreleased operation refuses the next start.
    assert_eq!(
        client.start(operation(2), settings),
        Submission::NotSubmitted
    );
    assert_eq!(client.snapshot().operation, operation(1));

    client.stopped(power::USB_C);
    client.complete(EndReason::CallerRequest);
    assert!(client.snapshot().released());
    assert_eq!(client.snapshot().revision, 3);
    assert_eq!(client.start(operation(2), settings), Submission::Submitted);
    assert_eq!(client.snapshot().operation, operation(2));

    assert_eq!(
        client.calls(),
        [
            Call::Start(OperationId::EMPTY, settings),
            Call::Start(operation(1), malformed),
            Call::Start(operation(1), settings),
            Call::Start(operation(2), settings),
            Call::Start(operation(2), settings),
        ]
    );
}

#[test]
fn the_fake_refuses_a_start_while_startup_is_not_clear_or_after_close() {
    for startup in [StartupDisposition::Unresolved, StartupDisposition::Unknown] {
        let client = Client::new(startup);
        assert_eq!(
            client.start(operation(1), FanStopSettings::default()),
            Submission::NotSubmitted
        );
    }
    let client = Client::default();
    client.close();
    assert_eq!(
        client.start(operation(1), FanStopSettings::default()),
        Submission::NotSubmitted
    );
    assert!(!client.auto_latched());
}

#[test]
fn an_uncertain_start_leaves_the_unresolved_status() {
    let client = Client::default();
    client.script_start(Submission::Uncertain);
    assert_eq!(
        client.start(operation(1), FanStopSettings::default()),
        Submission::Uncertain
    );
    let snapshot = client.snapshot();
    assert_eq!(
        (snapshot.operation, snapshot.revision, snapshot.phase),
        (operation(1), 1, Phase::RecoveryRequired)
    );
    assert!(snapshot.unresolved && snapshot.failure.is_some());
    assert_eq!(client.request_auto(operation(1)), Submission::Uncertain);
}

#[test]
fn auto_latches_for_the_snapshot_s_operation_only() {
    let client = Client::default();
    assert_eq!(
        client.request_auto(OperationId::EMPTY),
        Submission::NotSubmitted
    );
    assert_eq!(client.request_auto(operation(1)), Submission::NotSubmitted);
    client.start(operation(1), FanStopSettings::default());
    assert_eq!(client.request_auto(operation(2)), Submission::NotSubmitted);
    assert!(!client.auto_latched());

    assert_eq!(client.request_auto(operation(1)), Submission::Submitted);
    assert!(client.auto_latched());
    assert_eq!(client.snapshot().phase, Phase::Starting);
    assert_eq!(client.count(|call| matches!(call, Call::RequestAuto(_))), 4);
}

#[test]
fn a_completing_auto_publishes_the_released_handback_and_notifies() {
    let client = Client::default();
    client.complete_on_auto(true);
    client.start(operation(1), FanStopSettings::default());
    client.stopped(power::USB_C);
    let mut changes = client.changes();
    changes.mark_unchanged();

    assert_eq!(client.request_auto(operation(1)), Submission::Submitted);
    assert!(changes.has_changed().unwrap());
    let snapshot = client.snapshot();
    assert!(snapshot.released() && snapshot.stop_confirmed);
    assert_eq!(snapshot.revision, 3);
    assert_eq!(snapshot.end_reason, EndReason::CallerRequest);
}

#[test]
fn published_statuses_count_revisions_and_set_keeps_the_given_one() {
    let client = Client::default();
    client.start(operation(1), FanStopSettings::default());
    let mut changes = client.changes();
    changes.mark_unchanged();

    client.stopped(power::BATTERY);
    assert_eq!(*changes.borrow_and_update(), 1);
    let stopped = client.snapshot();
    assert_eq!((stopped.revision, stopped.phase), (2, Phase::Stopped));
    assert_eq!(stopped.observed_power, Some(power::BATTERY));

    client.fail("Guardian channel failed (IOException).");
    let failed = client.snapshot();
    assert_eq!(failed.revision, 3);
    assert!(failed.unresolved && failed.stop_confirmed && !failed.released());

    client.set(fake::stopped(operation(1), 1, power::USB_C));
    assert_eq!(client.snapshot().revision, 1);
    client.set(fake::completed(operation(9), 7, true));
    assert_eq!(
        (client.snapshot().operation, client.snapshot().revision),
        (operation(9), 7)
    );
    assert!(client.snapshot().released());
    client.notify_only();
    assert_eq!(*changes.borrow_and_update(), 5);
}

#[test]
fn a_refusal_releases_without_a_confirmed_stop() {
    let client = Client::default();
    client.start(operation(1), FanStopSettings::default());
    client.refuse(EndReason::SafetyCondition, "The CPU is too warm.");
    let refused = client.snapshot();
    assert_eq!(refused.phase, Phase::Refused);
    assert!(refused.released() && !refused.stop_confirmed);
    assert_eq!(refused.confirmed_state, ObservedState::Ordinary);
}

#[test]
fn close_latches_auto_for_a_running_operation_and_the_observer_sees_the_order() {
    let client = Client::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    client.observe(move |call| log.lock().unwrap().push(call));
    client.script_wait_closed(false);

    client.start(operation(1), FanStopSettings::default());
    client.close();
    assert!(client.auto_latched());
    assert!(!client.wait_closed(Duration::from_secs(60)));

    let expected = [
        Call::Start(operation(1), FanStopSettings::default()),
        Call::Close,
        Call::WaitClosed(Duration::from_secs(60)),
    ];
    assert_eq!(*seen.lock().unwrap(), expected);
    assert_eq!(client.calls(), expected);
}

#[test]
fn the_client_is_shared_across_threads_as_a_trait_object() {
    let client: Arc<dyn GuardianClient> = Arc::new(Client::default());
    let worker = client.clone();
    std::thread::spawn(move || worker.start(operation(1), FanStopSettings::default()))
        .join()
        .unwrap();
    assert_eq!(client.snapshot().operation, operation(1));
}
