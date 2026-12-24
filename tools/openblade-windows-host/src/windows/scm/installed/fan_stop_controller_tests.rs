//! The guardian controller's flows over the scripted client and a scripted
//! hardware delegate: no process, pipe, store or device. Time is paused, so
//! the 45 s and 60 s budgets run instantly.
use super::super::backend::tests::{Counted, operation};
use super::*;
use openblade_domain::fan_stop::{EndReason, eligibility::power};
use openblade_windows_host::fan_stop_client::{
    Availability, GuardianClient, UnavailableReason,
    fake::{self, Call, Client},
};
use std::{
    cell::Cell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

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

#[derive(Clone, Copy, Eq, PartialEq)]
enum Grant {
    Lease,
    Refuse,
    Ambiguous,
    Never,
    /// Granted once `Hardware::release` is notified.
    Held,
}

/// The hardware delegate: it logs each lease beside the client's calls.
struct Hardware {
    grant: Cell<Grant>,
    log: Arc<Mutex<Vec<String>>>,
    releases: Arc<AtomicUsize>,
    release: tokio::sync::Notify,
}

impl Delegate for Hardware {
    fn acquire(&self) -> Pin<Box<dyn Future<Output = Result<Lease, AcquireError>> + '_>> {
        Box::pin(async move {
            self.log.lock().unwrap().push("acquire".into());
            if self.grant.get() == Grant::Held {
                self.release.notified().await;
            }
            match self.grant.get() {
                Grant::Lease | Grant::Held => {
                    self.log.lock().unwrap().push("lease".into());
                    Ok(Lease::new(Counted(self.releases.clone())))
                }
                Grant::Refuse => Err(AcquireError::Refused),
                Grant::Ambiguous => Err(AcquireError::Ambiguous(io::Error::other(
                    "the mutation worker did not confirm its stop",
                ))),
                Grant::Never => std::future::pending().await,
            }
        })
    }
}

/// The request's callbacks, each a switch.
struct Probe {
    evidence: Cell<bool>,
    admission: Cell<Option<Admission>>,
    command: Cell<bool>,
    request: Cell<bool>,
    entry: Cell<bool>,
    continuation: Cell<bool>,
}

impl Default for Probe {
    fn default() -> Self {
        Self {
            evidence: Cell::new(true),
            admission: Cell::new(Some(SAFE)),
            command: Cell::new(true),
            request: Cell::new(true),
            entry: Cell::new(true),
            continuation: Cell::new(true),
        }
    }
}

impl Context for Probe {
    fn has_evidence(&self) -> bool {
        self.evidence.get()
    }
    fn admission(&self) -> Pin<Box<dyn Future<Output = io::Result<Admission>> + '_>> {
        Box::pin(std::future::ready(
            self.admission
                .get()
                .ok_or_else(|| io::ErrorKind::PermissionDenied.into()),
        ))
    }
    fn command_admitted(&self) -> bool {
        self.command.get()
    }
    fn request_admitted(&self) -> bool {
        self.request.get()
    }
    fn stop_entry_admitted(&self) -> bool {
        self.entry.get()
    }
    fn continuation_admitted(&self) -> bool {
        self.continuation.get()
    }
    fn normal_fan_control(&self) -> Option<Value> {
        Some(serde_json::json!({"mode": 0}))
    }
}

struct Rig {
    client: Arc<Client>,
    hardware: Rc<Hardware>,
    hold: Startup,
    guardian: Guardian,
    probe: Probe,
    log: Arc<Mutex<Vec<String>>>,
}

impl Rig {
    fn new() -> Self {
        Self::over(Client::default())
    }

    fn over(client: Client) -> Self {
        let client = Arc::new(client);
        let log = Arc::new(Mutex::new(Vec::new()));
        let calls = log.clone();
        client.observe(move |call| {
            calls.lock().unwrap().push(
                match call {
                    Call::Start(..) => "start",
                    Call::RequestAuto(_) => "auto",
                    Call::Close => "close",
                    Call::WaitClosed(_) => "wait",
                }
                .into(),
            );
        });
        let hardware = Rc::new(Hardware {
            grant: Cell::new(Grant::Lease),
            log: log.clone(),
            releases: Arc::default(),
            release: tokio::sync::Notify::new(),
        });
        let hold = Startup::default();
        let next = Rc::new(Cell::new(0u8));
        let backend = Backend::new(client.clone(), move || {
            next.set(next.get() + 1);
            operation(next.get())
        });
        Self {
            guardian: Guardian::new(backend, hardware.clone(), hold.clone()),
            client,
            hardware,
            hold,
            probe: Probe::default(),
            log,
        }
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn count(&self, entry: &str) -> usize {
        self.log().iter().filter(|logged| *logged == entry).count()
    }

    fn released(&self) -> usize {
        self.hardware.releases.load(Ordering::SeqCst)
    }

    fn state(&self) -> i32 {
        self.guardian.view().published.state
    }

    fn message(&self) -> String {
        self.guardian.view().published.message.unwrap_or_default()
    }

    /// A Stop whose owner confirms stopped fans 100 ms after dispatch.
    async fn stop(&self) -> Reply {
        let (reply, ()) = tokio::join!(self.guardian.set_mode(true, &self.probe), async {
            sleep(Duration::from_millis(100)).await;
            self.client.stopped(power::USB_C);
        });
        reply
    }

    /// An Auto whose owner hands back 100 ms after the request.
    async fn auto(&self) -> Reply {
        let (reply, ()) = tokio::join!(self.guardian.set_mode(false, &self.probe), async {
            sleep(Duration::from_millis(100)).await;
            self.client.complete(EndReason::CallerRequest);
        });
        reply
    }
}

#[tokio::test(start_paused = true)]
async fn a_stop_takes_the_hardware_lease_before_it_dispatches() {
    let rig = Rig::new();
    let reply = rig.stop().await;
    assert_eq!(
        reply,
        Reply::applied("Guardian Stop independently confirmed.")
    );
    assert_eq!(rig.log(), ["acquire", "lease", "start"]);
    assert_eq!(rig.released(), 0);
    let view = rig.guardian.view();
    assert!(view.owns_stop && view.blocks_ordinary_hardware);
    assert!(view.blocks_ordinary_thermal_writes());
    assert_eq!(view.confirmed_stop_generation, 1);
    assert_eq!(
        (view.published.requested_mode, view.published.state),
        (mode::STOP, state::STOPPED)
    );
    assert!(view.published.can_return_to_automatic && !view.published.can_stop);
    assert_eq!(
        view.published.normal_fan_control,
        Some(serde_json::json!({"mode": 0}))
    );
    assert!(!rig.hold.fenced());
}

#[tokio::test(start_paused = true)]
async fn a_start_that_was_not_submitted_releases_the_lease_and_is_inactive() {
    let rig = Rig::new();
    rig.client.script_start(Submission::NotSubmitted);
    let reply = rig.guardian.set_mode(true, &rig.probe).await;
    assert_eq!(
        reply,
        Reply::blocked("Guardian refused before acquiring hardware.")
    );
    assert_eq!(rig.log(), ["acquire", "lease", "start"]);
    assert_eq!(rig.released(), 1);
    let view = rig.guardian.view();
    assert!(!view.has_operation && !view.blocks_ordinary_hardware);
    assert_eq!(view.published.state, state::INACTIVE);
    assert!(!rig.hold.fenced());
}

#[tokio::test(start_paused = true)]
async fn a_refused_lease_dispatches_nothing() {
    let rig = Rig::new();
    rig.hardware.grant.set(Grant::Refuse);
    let reply = rig.guardian.set_mode(true, &rig.probe).await;
    assert_eq!(
        reply,
        Reply::blocked("Exclusive guardian hardware admission failed before dispatch.")
    );
    assert_eq!(rig.log(), ["acquire"]);
    let view = rig.guardian.view();
    assert!(!view.has_operation && !view.requires_recovery);
    assert_eq!(view.published.state, state::INACTIVE);
}

#[tokio::test(start_paused = true)]
async fn an_operation_in_flight_that_cannot_drain_fences_and_dispatches_nothing() {
    let rig = Rig::new();
    rig.hardware.grant.set(Grant::Ambiguous);
    let reply = rig.guardian.set_mode(true, &rig.probe).await;
    assert_eq!(reply.verdict, Verdict::Blocked);
    assert!(
        reply
            .message
            .starts_with("Guardian hardware delegation could not drain an operation in flight"),
        "{}",
        reply.message
    );
    assert_eq!(rig.log(), ["acquire"], "nothing was replayed or dispatched");
    assert!(rig.hold.fenced());
    assert_eq!(rig.hold.pause(), Some(reply.message.clone()));
    assert_eq!(rig.state(), state::RECOVERY_REQUIRED);
    // The fence outlives everything: no later Stop or Auto is dispatched.
    rig.hardware.grant.set(Grant::Lease);
    assert_eq!(
        rig.guardian.set_mode(true, &rig.probe).await,
        Reply::blocked(reply.message.clone())
    );
    assert_eq!(
        rig.guardian.set_mode(false, &rig.probe).await,
        Reply::blocked(reply.message)
    );
    assert_eq!(rig.log(), ["acquire"]);
}

#[tokio::test(start_paused = true)]
async fn an_uncertain_dispatch_fences_and_keeps_the_lease() {
    let rig = Rig::new();
    rig.client.script_start(Submission::Uncertain);
    let reply = rig.guardian.set_mode(true, &rig.probe).await;
    assert_eq!(
        reply,
        Reply::blocked("Guardian dispatch is unresolved; commands remain fenced.")
    );
    assert!(rig.hold.fenced());
    assert_eq!(rig.released(), 0);
    assert_eq!(rig.count("auto"), 0, "no alternate write into the doubt");
}

#[tokio::test(start_paused = true)]
async fn a_dropped_wait_for_the_lease_restores_the_previous_operation() {
    let rig = Rig::new();
    rig.hardware.grant.set(Grant::Never);
    let dropped = tokio::time::timeout(
        Duration::from_secs(1),
        rig.guardian.set_mode(true, &rig.probe),
    )
    .await;
    assert!(dropped.is_err());
    assert_eq!(rig.log(), ["acquire"]);
    let view = rig.guardian.view();
    assert!(!view.has_operation && !view.blocks_ordinary_hardware);
    assert_eq!(view.published.state, state::INACTIVE);
    // The next Stop is an ordinary one.
    rig.hardware.grant.set(Grant::Lease);
    assert!(rig.stop().await.is_applied());
}

#[tokio::test(start_paused = true)]
async fn a_stop_dropped_after_dispatch_latches_the_owner_s_auto_once() {
    let rig = Rig::new();
    // The owner never confirms; the request is dropped while it waits.
    let dropped = tokio::time::timeout(
        Duration::from_secs(2),
        rig.guardian.set_mode(true, &rig.probe),
    )
    .await;
    assert!(dropped.is_err());
    assert_eq!(rig.log(), ["acquire", "lease", "start", "auto"]);
    assert_eq!(rig.state(), state::RETURNING_TO_AUTOMATIC);
    assert!(rig.guardian.view().blocks_ordinary_hardware);
    assert_eq!(rig.released(), 0);
    // The handback then releases, and nothing asked for Auto again.
    rig.client.complete(EndReason::CallerRequest);
    let view = rig.guardian.observe();
    assert!(view.holds_automatic && !view.blocks_ordinary_hardware);
    assert_eq!(rig.released(), 1);
    assert_eq!(rig.count("auto"), 1);
}

#[tokio::test(start_paused = true)]
async fn an_auto_during_the_wait_for_the_lease_reaches_the_client_once_after_dispatch() {
    let rig = Rig::new();
    rig.hardware.grant.set(Grant::Held);
    let (reply, ()) = tokio::join!(rig.guardian.set_mode(true, &rig.probe), async {
        sleep(Duration::from_millis(50)).await;
        // A boundary that could not wait for the gate latches Auto while
        // the Stop is still taking its lease.
        rig.guardian.abandon();
        rig.guardian.abandon();
        assert_eq!(rig.log(), ["acquire"]);
        assert!(!rig.hold.fenced());
        rig.hardware.release.notify_one();
        sleep(Duration::from_millis(100)).await;
        rig.client.complete(EndReason::CallerRequest);
    });
    // The client got the operation first, then its one Auto.
    assert_eq!(rig.log(), ["acquire", "lease", "start", "auto"]);
    assert!(rig.client.auto_latched());
    assert_eq!(
        reply,
        Reply::blocked(
            "Stop was not independently confirmed. Firmware Auto, durable cleanup and native release confirmed."
        )
    );
    assert!(!rig.hold.fenced());
    assert_eq!(rig.released(), 1);
    // Later requests for the same run add nothing.
    rig.guardian.abandon();
    assert_eq!(rig.count("auto"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_held_auto_the_client_does_not_take_fences() {
    for reply in [Submission::Uncertain, Submission::NotSubmitted] {
        let rig = Rig::new();
        rig.hardware.grant.set(Grant::Held);
        rig.client.script_auto(reply);
        let (stop, ()) = tokio::join!(rig.guardian.set_mode(true, &rig.probe), async {
            sleep(Duration::from_millis(50)).await;
            rig.guardian.abandon();
            rig.hardware.release.notify_one();
        });
        // The forwarded Auto's reply is judged as a direct request's is.
        assert_eq!(rig.log(), ["acquire", "lease", "start", "auto"]);
        assert_eq!(
            stop,
            Reply::blocked("Guardian Auto request is unresolved; no replay is permitted.")
        );
        assert!(rig.hold.fenced(), "{reply:?}");
        assert_eq!(rig.released(), 0, "the lease is kept");
        rig.guardian.abandon();
        assert_eq!(rig.count("auto"), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_confirmation_that_expires_fences() {
    let rig = Rig::new();
    let started = Instant::now();
    let reply = rig.guardian.set_mode(true, &rig.probe).await;
    assert_eq!(
        reply,
        Reply::blocked(
            "Guardian Stop confirmation expired; retained ownership requires attention."
        )
    );
    assert!(started.elapsed() >= CONFIRMATION_BUDGET);
    assert!(started.elapsed() < CONFIRMATION_BUDGET + Duration::from_secs(1));
    assert!(rig.hold.fenced());
    assert_eq!(rig.released(), 0);
    assert_eq!(rig.count("auto"), 0);
}

#[tokio::test(start_paused = true)]
async fn an_owner_that_refuses_releases_and_is_not_a_stop() {
    let rig = Rig::new();
    let (reply, ()) = tokio::join!(rig.guardian.set_mode(true, &rig.probe), async {
        sleep(Duration::from_millis(100)).await;
        rig.client
            .refuse(EndReason::SafetyCondition, "The CPU is too warm for Stop.");
    });
    assert_eq!(reply, Reply::blocked("The CPU is too warm for Stop."));
    assert_eq!(rig.released(), 1);
    let view = rig.guardian.view();
    assert_eq!(view.published.state, state::INACTIVE);
    assert_eq!(view.confirmed_stop_generation, 0);
    assert!(!view.blocks_ordinary_hardware);
}

#[tokio::test(start_paused = true)]
async fn auto_is_requested_once_and_releases_on_the_owner_s_receipt() {
    let rig = Rig::new();
    rig.stop().await;
    let reply = rig.auto().await;
    assert_eq!(
        reply,
        Reply::applied("Firmware Auto, durable cleanup and native release confirmed.")
    );
    assert_eq!(rig.count("auto"), 1);
    assert_eq!(rig.released(), 1);
    let view = rig.guardian.view();
    assert!(view.holds_automatic && !view.blocks_ordinary_hardware);
    assert_eq!(
        (view.published.requested_mode, view.published.state),
        (mode::AUTOMATIC, state::AUTOMATIC)
    );

    // Nothing is owned now: Auto is a stored no-op, and no request is sent.
    assert_eq!(
        rig.guardian.set_mode(false, &rig.probe).await,
        Reply::new(
            Verdict::Stored,
            "No guardian ownership needs Auto handback."
        )
    );
    assert_eq!(rig.count("auto"), 1);
    rig.guardian.retire_automatic_observation();
    assert_eq!(rig.state(), state::INACTIVE);
}

#[tokio::test(start_paused = true)]
async fn repeated_auto_requests_never_replay_the_signal() {
    let rig = Rig::new();
    rig.stop().await;
    // The owner does not hand back within the budget.
    let first = rig
        .guardian
        .return_to_automatic(Duration::from_secs(1))
        .await;
    assert_eq!(first, Reply::blocked(CLEANUP_EXPIRED));
    // The status is the owner's, which has not acknowledged yet.
    assert_eq!(rig.state(), state::STOPPED);
    assert!(rig.guardian.view().blocks_ordinary_hardware);
    assert!(!rig.hold.fenced(), "an expired wait is not a fence");
    for _ in 0..3 {
        rig.guardian
            .return_to_automatic(Duration::from_millis(100))
            .await;
        rig.guardian.abandon();
    }
    assert_eq!(rig.count("auto"), 1);
    assert_eq!(rig.released(), 0);
    // The late receipt still releases.
    rig.client.complete(EndReason::CallerRequest);
    assert!(rig.guardian.observe().holds_automatic);
    assert_eq!(rig.released(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_uncertain_auto_fences_and_is_not_repeated() {
    let rig = Rig::new();
    rig.stop().await;
    rig.client.script_auto(Submission::Uncertain);
    let reply = rig.guardian.set_mode(false, &rig.probe).await;
    assert_eq!(
        reply,
        Reply::blocked("Guardian Auto request is unresolved; no replay is permitted.")
    );
    assert!(rig.hold.fenced());
    assert_eq!(rig.released(), 0);
    rig.client.script_auto(Submission::Submitted);
    rig.guardian.set_mode(false, &rig.probe).await;
    rig.guardian.abandon();
    rig.guardian
        .reconcile(true, &rig.probe, Duration::from_secs(1))
        .await;
    assert_eq!(rig.count("auto"), 1);
}

#[tokio::test(start_paused = true)]
async fn an_auto_that_races_the_owner_s_own_handback_is_resolved_by_its_receipt() {
    let rig = Rig::new();
    rig.stop().await;
    // The owner completes by itself; the client then refuses the request
    // for an operation it no longer runs.
    rig.client.complete(EndReason::ThermalThreshold);
    rig.client.script_auto(Submission::NotSubmitted);
    let reply = rig
        .guardian
        .return_to_automatic(Duration::from_secs(1))
        .await;
    assert!(reply.is_applied(), "{reply:?}");
    assert!(!rig.hold.fenced());
    assert_eq!(rig.count("auto"), 0, "a released operation is not asked");
    assert_eq!(rig.released(), 1);
}

#[tokio::test(start_paused = true)]
async fn evidence_that_regresses_requires_recovery_for_the_process() {
    let rig = Rig::new();
    rig.stop().await;
    let accepted = rig.client.snapshot();
    rig.client.set(Snapshot {
        revision: accepted.revision - 1,
        ..accepted
    });
    let view = rig.guardian.observe();
    assert!(view.requires_recovery);
    assert_eq!(
        view.published.message.as_deref(),
        Some("Guardian operation identity or monotonic evidence changed.")
    );
    assert!(rig.hold.fenced());
    // A released status afterwards clears nothing.
    rig.client.set(fake::completed(operation(1), 50, true));
    let view = rig.guardian.observe();
    assert!(view.requires_recovery && view.blocks_ordinary_hardware);
    assert_eq!(rig.released(), 0);
    assert_eq!(rig.state(), state::RECOVERY_REQUIRED);
    for stop in [true, false] {
        assert_eq!(
            rig.guardian.set_mode(stop, &rig.probe).await.verdict,
            Verdict::Blocked
        );
    }
    assert_eq!(rig.count("start"), 1);
    assert_eq!(rig.count("auto"), 0);
}

#[tokio::test(start_paused = true)]
async fn an_owner_s_failure_is_the_recovery_message() {
    let rig = Rig::new();
    rig.stop().await;
    rig.client.fail("Guardian channel failed (IOException).");
    let view = rig.guardian.observe();
    assert!(view.requires_recovery);
    assert_eq!(rig.message(), "Guardian channel failed (IOException).");
    assert_eq!(
        rig.hold.pause().as_deref(),
        Some("Guardian channel failed (IOException).")
    );
    // The Stop it had confirmed is still counted.
    assert_eq!(view.confirmed_stop_generation, 1);
}

#[tokio::test(start_paused = true)]
async fn a_startup_that_is_not_clear_stays_fenced_and_dispatches_nothing() {
    for startup in [StartupDisposition::Unresolved, StartupDisposition::Unknown] {
        let rig = Rig::over(Client::new(startup));
        let view = rig.guardian.view();
        assert!(view.requires_recovery && view.blocks_ordinary_hardware);
        assert_eq!(view.published.state, state::RECOVERY_REQUIRED);
        assert_eq!(view.published.message.as_deref(), Some(RECOVERY));
        for stop in [true, false] {
            assert_eq!(
                rig.guardian.set_mode(stop, &rig.probe).await,
                Reply::blocked(RECOVERY)
            );
        }
        assert_eq!(
            rig.guardian
                .reconcile(true, &rig.probe, Duration::from_secs(1))
                .await,
            Some(Reply::blocked(RECOVERY))
        );
        rig.guardian.abandon();
        // Nothing in the process clears it, whatever the client shows.
        rig.client.notify_only();
        assert!(rig.guardian.observe().requires_recovery);
        assert!(rig.log().is_empty());
    }
    // The shared handle's own startup fence refuses the same way.
    let rig = Rig::new();
    rig.hold.set(StartupDisposition::Unknown);
    assert_eq!(
        rig.guardian.set_mode(true, &rig.probe).await,
        Reply::blocked(RECOVERY)
    );
    assert!(rig.log().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_stop_is_refused_before_dispatch_by_each_admission() {
    type Deny = fn(&Probe);
    let cases: [(Deny, &str); 6] = [
        (
            |probe| probe.command.set(false),
            "The active service control context changed.",
        ),
        (
            |probe| probe.request.set(false),
            "The active service control context changed.",
        ),
        (
            |probe| probe.entry.set(false),
            "Fan-stop entry is closed by the service lifecycle or configuration.",
        ),
        (
            |probe| probe.admission.set(None),
            "Guardian safety admission could not be observed.",
        ),
        (
            |probe| {
                probe.admission.set(Some(Admission {
                    power_in_scope: false,
                    ..SAFE
                }))
            },
            "Fresh device, controller, power, session and thermal admission is required.",
        ),
        (
            |probe| probe.evidence.set(false),
            "Fan stop has no reviewed evidence for this device.",
        ),
    ];
    for (deny, message) in cases {
        let rig = Rig::new();
        deny(&rig.probe);
        assert_eq!(
            rig.guardian.set_mode(true, &rig.probe).await,
            Reply::blocked(message)
        );
        assert!(rig.log().is_empty(), "{message}");
        assert!(!rig.hold.fenced(), "{message}");
    }
    // An unavailable backend replies its own message, or the controller's.
    for (message, expected) in [
        (None, UNAVAILABLE),
        (
            Some("no reviewed model matches"),
            "no reviewed model matches",
        ),
    ] {
        let rig = Rig::new();
        rig.client.set_availability(Availability {
            reason: UnavailableReason::RecoveryNotValidated,
            message: message.map(str::to_owned),
        });
        assert_eq!(
            rig.guardian.set_mode(true, &rig.probe).await,
            Reply::blocked(expected)
        );
        assert!(rig.log().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn an_unresolved_transaction_at_a_stop_request_fences() {
    let rig = Rig::new();
    rig.probe.admission.set(Some(Admission {
        transaction_resolved: false,
        ..SAFE
    }));
    assert_eq!(
        rig.guardian.set_mode(true, &rig.probe).await,
        Reply::blocked("Guardian startup or transaction ownership is unresolved.")
    );
    assert!(rig.hold.fenced());
    assert!(rig.log().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_second_stop_while_one_is_held_dispatches_nothing() {
    let rig = Rig::new();
    rig.stop().await;
    assert_eq!(
        rig.guardian.set_mode(true, &rig.probe).await,
        Reply::applied("Guardian Stop independently confirmed.")
    );
    assert_eq!(rig.count("start"), 1);
    assert_eq!(rig.count("acquire"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_continuation_lost_during_confirmation_returns_to_auto_once() {
    let rig = Rig::new();
    let (reply, ()) = tokio::join!(rig.guardian.set_mode(true, &rig.probe), async {
        sleep(Duration::from_millis(100)).await;
        rig.probe.continuation.set(false);
        sleep(Duration::from_millis(100)).await;
        rig.client.complete(EndReason::SessionChanged);
    });
    assert_eq!(
        reply,
        Reply::blocked(
            "Stop was not independently confirmed. Firmware Auto, durable cleanup and native release confirmed."
        )
    );
    assert_eq!(rig.count("auto"), 1);
    assert_eq!(rig.released(), 1);
}

#[tokio::test(start_paused = true)]
async fn reconciliation_returns_to_auto_when_forced_or_no_longer_admitted() {
    // Nothing is owned: nothing to reconcile.
    let idle = Rig::new();
    assert_eq!(
        idle.guardian
            .reconcile(true, &idle.probe, Duration::from_secs(1))
            .await,
        None
    );

    // An admitted Stop stays.
    let held = Rig::new();
    held.stop().await;
    assert_eq!(
        held.guardian
            .reconcile(false, &held.probe, Duration::from_secs(1))
            .await,
        Some(Reply::applied("Guardian Stop independently confirmed."))
    );
    assert_eq!(held.count("auto"), 0);

    // Forced, or an admission that no longer allows Stop: one Auto each.
    for forced in [true, false] {
        let rig = Rig::new();
        rig.stop().await;
        if !forced {
            rig.probe.admission.set(Some(Admission {
                system_active: false,
                ..SAFE
            }));
        }
        let (reply, ()) = tokio::join!(
            rig.guardian
                .reconcile(forced, &rig.probe, AUTOMATIC_CLEANUP_BUDGET),
            async {
                sleep(Duration::from_millis(100)).await;
                rig.client.complete(EndReason::CallerRequest);
            }
        );
        assert!(reply.unwrap().is_applied());
        assert_eq!(rig.count("auto"), 1);
        assert_eq!(rig.released(), 1);
        // A released operation reconciles to its own status, with no Auto.
        assert!(
            rig.guardian
                .reconcile(true, &rig.probe, Duration::from_secs(1))
                .await
                .unwrap()
                .is_applied()
        );
        assert_eq!(rig.count("auto"), 1);
    }

    // An owned admission that cannot be read, or is unresolved, fences.
    for (admission, message) in [
        (None, "Guardian safety admission could not be observed."),
        (
            Some(Admission {
                transaction_resolved: false,
                ..SAFE
            }),
            "Guardian transaction is unresolved.",
        ),
    ] {
        let rig = Rig::new();
        rig.stop().await;
        rig.probe.admission.set(admission);
        assert_eq!(
            rig.guardian
                .reconcile(false, &rig.probe, Duration::from_secs(1))
                .await,
            Some(Reply::blocked(message))
        );
        assert!(rig.hold.fenced());
        assert_eq!(rig.count("auto"), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn the_published_status_follows_the_owner() {
    let rig = Rig::new();
    assert_eq!(rig.state(), state::INACTIVE);
    assert_eq!(rig.hold.status(), Some(rig.guardian.view().published));

    let (_, ()) = tokio::join!(rig.guardian.set_mode(true, &rig.probe), async {
        sleep(Duration::from_millis(50)).await;
        // Dispatched and not yet confirmed.
        let view = rig.guardian.observe();
        assert_eq!(view.published.state, state::STARTING);
        assert_eq!(view.published.requested_mode, mode::STOP);
        assert_eq!(
            view.published.message.as_deref(),
            Some("Guardian is preparing Stop under its independent safety admission.")
        );
        rig.client.stopped(power::USB_C);
    });
    assert_eq!(rig.message(), "Guardian Stop independently confirmed.");
    assert!(rig.guardian.publish());
    assert!(!rig.guardian.publish(), "an unchanged status is not news");

    let (_, ()) = tokio::join!(rig.guardian.set_mode(false, &rig.probe), async {
        sleep(Duration::from_millis(50)).await;
        // The owner acknowledges the request before it hands back.
        let stopped = rig.client.snapshot();
        rig.client.publish(Snapshot {
            phase: Phase::ReturningToAutomatic,
            command_pending: true,
            ..stopped
        });
        let view = rig.guardian.observe();
        assert_eq!(view.published.state, state::RETURNING_TO_AUTOMATIC);
        assert_eq!(
            view.published.message.as_deref(),
            Some(
                "Guardian is returning to Auto; native ownership is retained until cleanup completes."
            )
        );
        assert_eq!(view.published.requested_mode, mode::AUTOMATIC);
        assert!(view.published.can_return_to_automatic);
        rig.client.complete(EndReason::CallerRequest);
    });
    assert_eq!(rig.state(), state::AUTOMATIC);
    assert_eq!(
        rig.message(),
        "Firmware Auto, durable cleanup and native release confirmed."
    );
    // The owner's own reason is the message where it gives one.
    let rig = Rig::new();
    rig.stop().await;
    let snapshot = rig.client.snapshot();
    rig.client.publish(Snapshot {
        reason: Some("CPU 56 °C reached the limit.".into()),
        ..fake::completed(snapshot.operation, 0, true)
    });
    rig.guardian.observe();
    assert_eq!(rig.message(), "CPU 56 °C reached the limit.");
}

#[tokio::test(start_paused = true)]
async fn close_latches_auto_through_the_client() {
    let rig = Rig::new();
    rig.stop().await;
    let client = rig.guardian.close();
    assert!(client.wait_closed(Duration::from_secs(60)));
    assert_eq!(rig.log()[3..], ["close", "wait"]);
    assert!(rig.client.auto_latched());
    assert!(rig.guardian.view().blocks_ordinary_hardware);
}
