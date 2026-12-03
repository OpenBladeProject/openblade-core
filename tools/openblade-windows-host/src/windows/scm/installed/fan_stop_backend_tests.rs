//! The evidence rules of `fan_stop_backend` over the scripted client: no
//! process, pipe, store or device.
use super::*;
use openblade_domain::fan_stop::{EndReason, eligibility::power};
use openblade_windows_host::fan_stop_client::{
    UnavailableReason,
    fake::{self, Call, Client},
    idle,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

pub(in super::super) fn operation(last: u8) -> OperationId {
    OperationId::parse(&format!("0f8fad5b-d9cb-469f-a165-7086772895{last:02x}")).unwrap()
}

/// A lease that counts its release.
pub(in super::super) struct Counted(pub(in super::super) Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

struct Rig {
    client: Arc<Client>,
    backend: Backend,
    releases: Arc<AtomicUsize>,
}

impl Rig {
    fn new() -> Self {
        Self::over(Client::default())
    }

    /// A backend whose operations are numbered from 1.
    fn over(client: Client) -> Self {
        let client = Arc::new(client);
        let next = Rc::new(Cell::new(0u8));
        let backend = Backend::new(client.clone(), move || {
            next.set(next.get() + 1);
            operation(next.get())
        });
        Self {
            client,
            backend,
            releases: Arc::default(),
        }
    }

    fn lease(&self) -> Lease {
        Lease::new(Counted(self.releases.clone()))
    }

    fn stop(&mut self) -> Submission {
        match self.backend.begin_stop() {
            Ok(dispatch) => {
                let lease = self.lease();
                self.backend.dispatch(dispatch, lease)
            }
            Err(submission) => submission,
        }
    }

    fn released(&self) -> usize {
        self.releases.load(Ordering::SeqCst)
    }

    fn starts(&self) -> usize {
        self.client.count(|call| matches!(call, Call::Start(..)))
    }

    fn autos(&self) -> usize {
        self.client
            .count(|call| matches!(call, Call::RequestAuto(_)))
    }
}

#[test]
fn a_stop_holds_the_lease_before_the_client_is_asked_to_start() {
    let mut rig = Rig::new();
    let dispatch = rig.backend.begin_stop().unwrap();
    // The operation exists and nothing was dispatched: no start, no lease.
    assert!(rig.backend.has_operation());
    assert_eq!(rig.starts(), 0);
    assert!(!rig.backend.holds_lease());
    let pending = rig.backend.snapshot();
    assert_eq!(
        (pending.operation, pending.revision, pending.phase),
        (operation(1), 0, Phase::Starting)
    );
    assert_eq!(pending.reason.as_deref(), Some(DISPATCH_PENDING));

    // The lease is alive when the client's start runs.
    let releases = rig.releases.clone();
    let at_start = Arc::new(AtomicUsize::new(usize::MAX));
    let seen = at_start.clone();
    rig.client.observe(move |call| {
        if matches!(call, Call::Start(..)) {
            seen.store(releases.load(Ordering::SeqCst), Ordering::SeqCst);
        }
    });
    let lease = rig.lease();
    assert_eq!(rig.backend.dispatch(dispatch, lease), Submission::Submitted);
    assert_eq!(at_start.load(Ordering::SeqCst), 0, "released before start");
    assert!(rig.backend.holds_lease());
    assert_eq!(
        rig.client.calls(),
        [Call::Start(operation(1), FanStopSettings::default())]
    );
    assert!(rig.backend.blocks_ordinary_hardware());
    assert_eq!(rig.released(), 0);
}

#[test]
fn a_start_that_was_not_submitted_releases_the_lease_and_restores_the_previous_operation() {
    let mut rig = Rig::new();
    assert_eq!(rig.stop(), Submission::Submitted);
    rig.client.stopped(power::USB_C);
    rig.client.complete(EndReason::CallerRequest);
    let released = rig.backend.snapshot();
    assert!(released.released());
    assert_eq!(rig.released(), 1);

    rig.client.script_start(Submission::NotSubmitted);
    assert_eq!(rig.stop(), Submission::NotSubmitted);
    assert_eq!(rig.released(), 2, "the refused start's lease");
    // The previous operation and its evidence stand.
    assert_eq!(rig.backend.snapshot(), released);
    assert!(!rig.backend.blocks_ordinary_hardware());
    assert!(!rig.backend.holds_lease());

    // And the next Stop is a fresh operation.
    rig.client.script_start(Submission::Submitted);
    assert_eq!(rig.stop(), Submission::Submitted);
    assert_eq!(rig.backend.snapshot().operation, operation(3));
}

#[test]
fn an_aborted_stop_never_existed() {
    let mut rig = Rig::new();
    let dispatch = rig.backend.begin_stop().unwrap();
    rig.backend.abort_stop(dispatch);
    assert!(!rig.backend.has_operation());
    assert!(!rig.backend.blocks_ordinary_hardware());
    assert_eq!(rig.backend.snapshot(), idle());
    assert_eq!(rig.starts(), 0);
}

#[test]
fn an_uncertain_start_keeps_the_operation_and_the_lease() {
    let mut rig = Rig::new();
    rig.client.script_start(Submission::Uncertain);
    assert_eq!(rig.stop(), Submission::Uncertain);
    assert!(rig.backend.has_operation() && rig.backend.holds_lease());
    assert!(rig.backend.snapshot().unresolved);
    assert_eq!(rig.released(), 0);
    // Nothing more can start, and Auto is not sent into the doubt.
    assert_eq!(rig.stop(), Submission::NotSubmitted);
    assert_eq!(rig.backend.submit_auto(), Submission::Uncertain);
    assert_eq!(rig.autos(), 0);
}

#[test]
fn the_lease_is_released_once_and_only_by_a_released_status() {
    let mut rig = Rig::new();
    rig.stop();
    rig.client.stopped(power::USB_C);
    assert!(rig.backend.snapshot().stop_confirmed);
    assert_eq!(rig.released(), 0);

    // Completed without the owner's observed exit is not released.
    let operation = rig.client.snapshot().operation;
    rig.client.publish(Snapshot {
        owner_exited: false,
        ..fake::completed(operation, 0, true)
    });
    assert!(!rig.backend.snapshot().released());
    assert_eq!(rig.released(), 0);
    assert!(rig.backend.blocks_ordinary_hardware());

    rig.client.complete(EndReason::CallerRequest);
    assert!(rig.backend.snapshot().released());
    assert_eq!(rig.released(), 1);
    // Reading the released status again releases nothing more.
    for _ in 0..3 {
        assert!(rig.backend.snapshot().released());
    }
    assert_eq!(rig.released(), 1);
    assert!(!rig.backend.blocks_ordinary_hardware());
}

#[test]
fn evidence_that_regresses_fences_for_good() {
    type Regress = fn(&Client, &Snapshot);
    let cases: [(&str, Regress); 5] = [
        ("a lower revision", |client, accepted| {
            client.set(Snapshot {
                revision: accepted.revision - 1,
                ..accepted.clone()
            });
        }),
        ("another status at the same revision", |client, accepted| {
            client.set(Snapshot {
                reason: Some("changed".into()),
                ..accepted.clone()
            });
        }),
        ("a withdrawn Stop confirmation", |client, accepted| {
            client.set(Snapshot {
                revision: accepted.revision + 1,
                stop_confirmed: false,
                ..accepted.clone()
            });
        }),
        ("another operation", |client, accepted| {
            client.set(Snapshot {
                operation: operation(0x77),
                revision: accepted.revision + 1,
                ..accepted.clone()
            });
        }),
        ("a negative revision", |client, accepted| {
            client.set(Snapshot {
                revision: -1,
                ..accepted.clone()
            });
        }),
    ];
    for (name, regress) in cases {
        let mut rig = Rig::new();
        rig.stop();
        rig.client.stopped(power::USB_C);
        let accepted = rig.backend.snapshot();
        regress(&rig.client, &accepted);

        let failed = rig.backend.snapshot();
        assert_eq!(failed.phase, Phase::RecoveryRequired, "{name}");
        assert_eq!(failed.failure.as_deref(), Some(CHANGED), "{name}");
        assert!(failed.unresolved && failed.stop_confirmed, "{name}");
        assert_eq!(failed.revision, accepted.revision, "{name}");

        // A later, perfectly released status does not clear it.
        rig.client.set(fake::completed(operation(1), 99, true));
        let still = rig.backend.snapshot();
        assert_eq!(still.failure.as_deref(), Some(INCONSISTENT), "{name}");
        assert!(rig.backend.blocks_ordinary_hardware(), "{name}");
        assert_eq!(rig.released(), 0, "{name}: the lease is kept");
        assert_eq!(rig.stop(), Submission::NotSubmitted, "{name}");
        assert_eq!(rig.backend.submit_auto(), Submission::Uncertain, "{name}");
        assert_eq!(rig.autos(), 0, "{name}");
    }
}

#[test]
fn a_withdrawn_release_fences() {
    let mut rig = Rig::new();
    rig.stop();
    rig.client.stopped(power::USB_C);
    rig.client.complete(EndReason::CallerRequest);
    let released = rig.backend.snapshot();
    assert!(released.released());
    rig.client.set(Snapshot {
        revision: released.revision + 1,
        owner_exited: false,
        ..released
    });
    assert_eq!(rig.backend.snapshot().failure.as_deref(), Some(CHANGED));
    assert!(rig.backend.blocks_ordinary_hardware());
}

#[test]
fn an_unowned_operation_is_never_adopted() {
    // Whatever the client shows without an operation of this backend's,
    // however complete it looks.
    for foreign in [
        fake::stopped(operation(0x50), 3, power::USB_C),
        fake::completed(operation(0x50), 3, true),
        Snapshot::new(OperationId::EMPTY, 0, Phase::Starting),
    ] {
        let mut rig = Rig::new();
        rig.client.set(foreign);
        let failed = rig.backend.snapshot();
        assert_eq!(failed.failure.as_deref(), Some(UNOWNED));
        assert_eq!(failed.operation, OperationId::EMPTY);
        assert!(rig.backend.blocks_ordinary_hardware());
        assert_eq!(rig.stop(), Submission::NotSubmitted);
        assert_eq!(rig.starts(), 0);
        // Idle evidence afterwards does not clear the fence.
        rig.client.set(idle());
        assert_eq!(
            rig.backend.snapshot().failure.as_deref(),
            Some(INCONSISTENT)
        );
    }
}

#[test]
fn unowned_unresolved_evidence_is_uncertain_before_an_operation_is_allocated() {
    let mut rig = Rig::new();
    rig.client.set(Snapshot {
        unresolved: true,
        ..idle()
    });
    assert_eq!(rig.stop(), Submission::Uncertain);
    assert!(!rig.backend.has_operation());
    assert_eq!(rig.starts(), 0);
}

#[test]
fn auto_is_forwarded_once_and_never_replayed() {
    let mut rig = Rig::new();
    assert_eq!(rig.backend.submit_auto(), Submission::NotSubmitted);
    assert_eq!(rig.autos(), 0, "nothing is owned");

    rig.stop();
    rig.client.stopped(power::USB_C);
    for _ in 0..4 {
        assert_eq!(rig.backend.submit_auto(), Submission::Submitted);
    }
    assert_eq!(rig.autos(), 1);
    assert_eq!(
        rig.client.calls().last(),
        Some(&Call::RequestAuto(operation(1)))
    );

    // A lost reply is not a reason to ask again either.
    let mut lost = Rig::new();
    lost.client.script_auto(Submission::Uncertain);
    lost.stop();
    assert_eq!(lost.backend.submit_auto(), Submission::Uncertain);
    assert_eq!(lost.backend.submit_auto(), Submission::Submitted);
    assert_eq!(lost.autos(), 1);

    // A released operation needs none.
    rig.client.complete(EndReason::CallerRequest);
    assert_eq!(rig.backend.submit_auto(), Submission::NotSubmitted);
    assert_eq!(rig.autos(), 1);

    // The next operation gets its own single request.
    rig.stop();
    assert_eq!(rig.backend.submit_auto(), Submission::Submitted);
    assert_eq!(rig.backend.submit_auto(), Submission::Submitted);
    assert_eq!(rig.autos(), 2);
    assert_eq!(
        rig.client.calls().last(),
        Some(&Call::RequestAuto(operation(2)))
    );
}

#[test]
fn an_auto_during_the_dispatch_is_held_and_forwarded_once_the_client_has_the_operation() {
    let mut rig = Rig::new();
    let dispatch = rig.backend.begin_stop().unwrap();
    // The lease is still being taken: the client knows no operation, and
    // would refuse an Auto for it.
    for _ in 0..3 {
        assert_eq!(rig.backend.submit_auto(), Submission::Submitted);
    }
    assert_eq!(rig.autos(), 0);

    let lease = rig.lease();
    assert_eq!(rig.backend.dispatch(dispatch, lease), Submission::Submitted);
    assert_eq!(
        rig.client.calls(),
        [
            Call::Start(operation(1), FanStopSettings::default()),
            Call::RequestAuto(operation(1)),
        ]
    );
    assert!(rig.client.auto_latched());
    // The client's reply to it is kept for the controller, once.
    assert_eq!(
        rig.backend.take_held_auto_reply(),
        Some(Submission::Submitted)
    );
    assert_eq!(rig.backend.take_held_auto_reply(), None);
    // It is this operation's one Auto.
    assert_eq!(rig.backend.submit_auto(), Submission::Submitted);
    assert_eq!(rig.autos(), 1);

    // An aborted or unsubmitted Stop forwards nothing, and holds nothing
    // over for the next one.
    rig.client.complete(EndReason::CallerRequest);
    rig.backend.snapshot();
    let dispatch = rig.backend.begin_stop().unwrap();
    assert_eq!(rig.backend.submit_auto(), Submission::Submitted);
    rig.backend.abort_stop(dispatch);
    rig.client.script_start(Submission::NotSubmitted);
    let dispatch = rig.backend.begin_stop().unwrap();
    assert_eq!(rig.backend.submit_auto(), Submission::Submitted);
    let lease = rig.lease();
    assert_eq!(
        rig.backend.dispatch(dispatch, lease),
        Submission::NotSubmitted
    );
    rig.client.script_start(Submission::Submitted);
    assert_eq!(rig.stop(), Submission::Submitted);
    assert_eq!(rig.autos(), 1);
    assert_eq!(rig.backend.submit_auto(), Submission::Submitted);
    assert_eq!(rig.autos(), 2);
}

#[test]
fn a_held_auto_s_reply_is_not_discarded() {
    for reply in [Submission::Uncertain, Submission::NotSubmitted] {
        let mut rig = Rig::new();
        rig.client.script_auto(reply);
        let dispatch = rig.backend.begin_stop().unwrap();
        assert_eq!(rig.backend.submit_auto(), Submission::Submitted);
        let lease = rig.lease();
        assert_eq!(rig.backend.dispatch(dispatch, lease), Submission::Submitted);
        assert_eq!(rig.backend.take_held_auto_reply(), Some(reply));
        assert_eq!(rig.autos(), 1);
    }
    // A dispatch without a held Auto has no reply to judge.
    let mut rig = Rig::new();
    rig.stop();
    assert_eq!(rig.backend.take_held_auto_reply(), None);
}

#[test]
fn a_startup_that_is_not_clear_starts_nothing_and_blocks() {
    for startup in [StartupDisposition::Unresolved, StartupDisposition::Unknown] {
        let mut rig = Rig::over(Client::new(startup));
        assert_eq!(rig.backend.startup(), startup);
        assert!(rig.backend.blocks_ordinary_hardware());
        assert_eq!(rig.stop(), Submission::NotSubmitted);
        assert!(!rig.backend.has_operation());
        assert_eq!(rig.starts(), 0);
    }
}

#[test]
fn an_unreleased_operation_refuses_the_next_stop() {
    let mut rig = Rig::new();
    rig.stop();
    assert_eq!(rig.stop(), Submission::NotSubmitted);
    rig.client.stopped(power::USB_C);
    assert_eq!(rig.stop(), Submission::NotSubmitted);
    assert_eq!(rig.starts(), 1);
    assert_eq!(rig.backend.snapshot().operation, operation(1));
}

#[test]
fn a_failed_identity_generator_starts_nothing() {
    let client = Arc::new(Client::default());
    let mut backend = Backend::new(client.clone(), || OperationId::EMPTY);
    assert_eq!(backend.begin_stop().err(), Some(Submission::NotSubmitted));
    assert!(!backend.has_operation());
    assert!(client.calls().is_empty());
}

#[test]
fn availability_gates_new_owners_only() {
    let mut rig = Rig::new();
    let unavailable = Availability {
        reason: UnavailableReason::RecoveryNotValidated,
        message: Some("Fan Stop is unavailable: reported EC firmware 1.05 has no reviewed contract for RZ09-0581.".into()),
    };
    rig.client.set_availability(unavailable.clone());
    assert_eq!(rig.backend.availability(), unavailable);

    rig.client.set_availability(Availability::AVAILABLE);
    rig.stop();
    rig.client.set_availability(unavailable.clone());
    // An existing owner keeps its status and its Auto.
    assert_eq!(rig.backend.availability(), Availability::AVAILABLE);
    rig.client.stopped(power::USB_C);
    rig.client.complete(EndReason::CallerRequest);
    rig.backend.snapshot();
    assert_eq!(rig.backend.availability(), unavailable);
}

#[test]
fn settings_are_the_next_owner_s_and_fixed_for_a_running_one() {
    let mut rig = Rig::new();
    let custom = FanStopSettings {
        end_mode: 1,
        cpu_limit_celsius: 60,
        ..FanStopSettings::default()
    };
    let malformed = FanStopSettings {
        cpu_limit_celsius: 0,
        ..FanStopSettings::default()
    };
    assert!(!rig.backend.configure_settings(malformed));
    assert!(rig.backend.configure_settings(custom));
    rig.stop();
    assert_eq!(rig.client.calls(), [Call::Start(operation(1), custom)]);

    // The same policy again is fine; another is refused while it runs.
    assert!(rig.backend.configure_settings(custom));
    assert!(!rig.backend.configure_settings(FanStopSettings::default()));
    rig.client.stopped(power::USB_C);
    rig.client.complete(EndReason::CallerRequest);
    assert!(rig.backend.configure_settings(FanStopSettings::default()));
}

#[test]
fn close_latches_the_client_and_terminates_nothing() {
    let mut rig = Rig::new();
    rig.stop();
    rig.backend.close();
    assert_eq!(rig.client.calls().last(), Some(&Call::Close));
    assert!(rig.client.auto_latched());
    assert!(rig.backend.blocks_ordinary_hardware());
    assert_eq!(rig.released(), 0);
}
