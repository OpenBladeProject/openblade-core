//! Managed `ServiceLightingIdlePolicyLoop` over scripted idle time, display
//! state and Service replies. No test reaches Windows or a pipe; every delay
//! runs on the paused clock. Where managed's own test covers the case it is
//! named (`ServiceLightingIdlePolicyLoopTests`). The timing cases are the
//! arithmetic of `ServiceLightingIdlePolicyLoop.cs` lines 56-57 (the two
//! intervals), 220 (the boundary) and 301-323 (`NextEvaluationDelay`); the
//! managed loop runs only against Windows sources and a live watch client, so
//! no recorder drives it.
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::Future,
    rc::Rc,
};

use serde_json::{Value, json};
use tokio::{sync::Notify, time::advance};

use super::{feed::Observed, policy::*, *};
use crate::session_native::service_client::{StatusUpdate, tests::fixture_initial};

const MINUTE: Duration = Duration::from_secs(60);

fn policy(display: bool, minutes: Option<u8>) -> Policy {
    Policy {
        turn_off_when_display_turns_off: display,
        idle_timeout_minutes: minutes,
    }
}

/// Let the loop run until it waits.
async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

/// A scripted idle source and Service around the loop under test.
#[derive(Clone)]
struct Rig {
    feed: Arc<Feed>,
    idle: Rc<Cell<Duration>>,
    idle_error: Rc<Cell<Option<i32>>>,
    idle_reads: Rc<Cell<u32>>,
    /// Every request the loop sent, with the time it was sent.
    sends: Rc<RefCell<Vec<(Reason, bool, Duration)>>>,
    /// The next replies; Applied when empty.
    replies: Rc<RefCell<VecDeque<io::Result<u8>>>>,
    /// While set, the next request waits for this before it is answered.
    gate: Rc<RefCell<Option<Rc<Notify>>>>,
    notices: Rc<RefCell<Vec<Notice>>>,
    started: Instant,
}

impl Rig {
    fn new() -> Self {
        Self {
            feed: Arc::default(),
            idle: Rc::default(),
            idle_error: Rc::default(),
            idle_reads: Rc::default(),
            sends: Rc::default(),
            replies: Rc::default(),
            gate: Rc::default(),
            notices: Rc::default(),
            started: Instant::now(),
        }
    }

    fn read_idle(&self) -> io::Result<Duration> {
        self.idle_reads.set(self.idle_reads.get() + 1);
        match self.idle_error.get() {
            Some(code) => Err(io::Error::from_raw_os_error(code)),
            None => Ok(self.idle.get()),
        }
    }

    async fn send(&self, reason: Reason, suppressed: bool) -> io::Result<u8> {
        self.sends
            .borrow_mut()
            .push((reason, suppressed, self.started.elapsed()));
        let gate = self.gate.borrow_mut().take();
        if let Some(gate) = gate {
            gate.notified().await;
        }
        self.replies.borrow_mut().pop_front().unwrap_or(Ok(1))
    }

    /// The requests so far.
    fn sent(&self) -> Vec<(Reason, bool)> {
        self.sends
            .borrow()
            .iter()
            .map(|&(reason, suppressed, _)| (reason, suppressed))
            .collect()
    }

    /// When each request was sent, from the start of the test.
    fn sent_at(&self) -> Vec<Duration> {
        self.sends.borrow().iter().map(|&(.., at)| at).collect()
    }

    /// Run the loop beside `driver`; the loop ending first is a failure.
    async fn run<T>(&self, driver: impl Future<Output = T>) -> T {
        let (idle, send, notices) = (self.clone(), self.clone(), Rc::clone(&self.notices));
        let looping = poll(
            &self.feed,
            move || idle.read_idle(),
            async move |reason, suppressed| send.send(reason, suppressed).await,
            || Ok(()),
            move |notice| notices.borrow_mut().push(notice),
        );
        tokio::select! {
            biased;
            value = driver => value,
            ended = looping => panic!("the loop ended: {ended:?}"),
        }
    }
}

// Managed: IdleBoundarySuppressesOnceAndActivityRestoresOnce.
#[tokio::test(start_paused = true)]
async fn a_crossed_boundary_is_one_request_and_activity_restores_once() {
    let rig = Rig::new();
    rig.idle.set(6 * MINUTE);
    rig.run(async {
        rig.feed.connected(policy(false, Some(5)));
        settle().await;
        assert_eq!(rig.sent(), [(Reason::UserIdle, true)]);
        // The same status again changes nothing.
        rig.feed.connected(policy(false, Some(5)));
        settle().await;
        assert_eq!(rig.sent().len(), 1);
        // Suppressed, the loop looks every second and still sends no edge.
        for _ in 0..3 {
            advance(POLL_INTERVAL).await;
            settle().await;
        }
        assert_eq!(rig.sent().len(), 1, "a send that is not an edge");
        rig.idle.set(Duration::ZERO);
        advance(POLL_INTERVAL).await;
        settle().await;
        assert_eq!(
            rig.sent(),
            [(Reason::UserIdle, true), (Reason::UserIdle, false)]
        );
        advance(POLL_INTERVAL).await;
        settle().await;
        assert_eq!(rig.sent().len(), 2);
    })
    .await;
    assert!(rig.notices.borrow().is_empty());
}

// Managed: DisabledPolicyClearsStaleServiceSuppressionAfterReconnect.
#[tokio::test(start_paused = true)]
async fn a_disabled_policy_clears_a_stale_suppression_without_reading_the_clock() {
    let rig = Rig::new();
    rig.run(async {
        rig.feed.connected(Policy::default());
        settle().await;
        assert_eq!(rig.sent(), [(Reason::UserIdle, false)]);
        // Nothing needs the clock: no timer, no further request, however long.
        advance(Duration::from_secs(3600)).await;
        settle().await;
        assert_eq!(rig.sent().len(), 1);
    })
    .await;
    assert_eq!(rig.idle_reads.get(), 0);
}

// Managed: SessionDisplayOffSuppressesAndDisplayOnRestores.
#[tokio::test(start_paused = true)]
async fn the_display_state_is_an_edge_of_its_own_reason() {
    let rig = Rig::new();
    rig.run(async {
        rig.feed.connected(policy(true, None));
        settle().await;
        // The display state is not known yet, so nothing is requested for it.
        assert_eq!(rig.sent(), [(Reason::UserIdle, false)]);
        rig.feed.display(false);
        settle().await;
        rig.feed.display(false);
        settle().await;
        rig.feed.display(true);
        settle().await;
        rig.feed.display(true);
        settle().await;
    })
    .await;
    assert_eq!(
        rig.sent(),
        [
            (Reason::UserIdle, false),
            (Reason::DisplayOff, true),
            (Reason::DisplayOff, false),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_policy_that_ignores_the_display_requests_it_on() {
    // Managed requests `shouldSuppressForDisplay` (false) once the display
    // state is known, whatever the policy says.
    let rig = Rig::new();
    rig.run(async {
        rig.feed.display(false);
        rig.feed.connected(policy(false, None));
        settle().await;
    })
    .await;
    assert_eq!(
        rig.sent(),
        [(Reason::UserIdle, false), (Reason::DisplayOff, false)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_reconnect_discards_what_was_sent() {
    let rig = Rig::new();
    rig.idle.set(6 * MINUTE);
    rig.run(async {
        rig.feed.display(false);
        rig.feed.connected(policy(true, Some(5)));
        settle().await;
        assert_eq!(
            rig.sent(),
            [(Reason::UserIdle, true), (Reason::DisplayOff, true)]
        );
        // Nothing is sent while the status is unavailable.
        rig.feed.unavailable();
        settle().await;
        advance(MINUTE).await;
        settle().await;
        assert_eq!(rig.sent().len(), 2);
        // The Service it reconnects to may know nothing of those edges.
        rig.feed.connected(policy(true, Some(5)));
        settle().await;
    })
    .await;
    assert_eq!(
        rig.sent()[2..],
        [(Reason::UserIdle, true), (Reason::DisplayOff, true)]
    );
}

// Managed: PolicyChangeInterruptsLongBoundarySleep.
#[tokio::test(start_paused = true)]
async fn a_policy_change_evaluates_at_once_without_waiting_for_the_boundary() {
    let rig = Rig::new();
    rig.run(async {
        rig.feed.connected(policy(false, Some(30)));
        settle().await;
        assert_eq!(rig.sent(), [(Reason::UserIdle, false)]);
        // The timer is set for the 30-minute boundary; a new policy does not
        // wait for it.
        rig.idle.set(2 * MINUTE);
        rig.feed.connected(policy(false, Some(1)));
        settle().await;
        assert_eq!(
            rig.sent(),
            [(Reason::UserIdle, false), (Reason::UserIdle, true)]
        );
        rig.feed.connected(Policy::default());
        settle().await;
    })
    .await;
    assert_eq!(
        rig.sent(),
        [
            (Reason::UserIdle, false),
            (Reason::UserIdle, true),
            (Reason::UserIdle, false),
        ]
    );
    assert_eq!(rig.sent_at(), [Duration::ZERO; 3]);
}

#[tokio::test(start_paused = true)]
async fn an_acceptance_that_arrives_after_a_reconnect_is_not_recorded() {
    let rig = Rig::new();
    rig.idle.set(6 * MINUTE);
    let gate = Rc::new(Notify::new());
    *rig.gate.borrow_mut() = Some(Rc::clone(&gate));
    rig.run(async {
        rig.feed.connected(policy(false, Some(5)));
        settle().await;
        assert_eq!(rig.sent().len(), 1, "the first request waits for its reply");
        // The Service replies from the connection that is gone.
        rig.feed.unavailable();
        rig.feed.connected(policy(false, Some(5)));
        gate.notify_one();
        settle().await;
    })
    .await;
    // The reply was not taken for the new connection, which sends again.
    assert_eq!(
        rig.sent(),
        [(Reason::UserIdle, true), (Reason::UserIdle, true)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_request_the_service_did_not_accept_is_retried_after_five_seconds() {
    let rig = Rig::new();
    rig.idle.set(6 * MINUTE);
    // Blocked for the idle reason, then everything is accepted.
    rig.replies.borrow_mut().push_back(Ok(2));
    rig.run(async {
        rig.feed.display(false);
        rig.feed.connected(policy(true, Some(5)));
        settle().await;
        // Managed goes on to the display reason after a refused one.
        assert_eq!(
            rig.sent(),
            [(Reason::UserIdle, true), (Reason::DisplayOff, true)]
        );
        advance(RETRY_INTERVAL - Duration::from_millis(1)).await;
        settle().await;
        assert_eq!(rig.sent().len(), 2);
        advance(Duration::from_millis(1)).await;
        settle().await;
    })
    .await;
    // Only the refused edge is sent again.
    assert_eq!(rig.sent()[2..], [(Reason::UserIdle, true)]);
    assert_eq!(rig.sent_at()[2], RETRY_INTERVAL);
    assert_eq!(*rig.notices.borrow(), [Notice::NotAccepted(2)]);
}

// Managed: FailedSuppressionWriteUsesRetryDelayWhenPolicyIsDisabled.
#[tokio::test(start_paused = true)]
async fn a_failed_request_ends_the_evaluation_and_retries_after_five_seconds() {
    let rig = Rig::new();
    rig.replies
        .borrow_mut()
        .push_back(Err(io::Error::from(io::ErrorKind::BrokenPipe)));
    rig.run(async {
        rig.feed.display(false);
        rig.feed.connected(policy(true, None));
        settle().await;
        // An exception skips the rest of the evaluation, the display reason
        // included.
        assert_eq!(rig.sent(), [(Reason::UserIdle, false)]);
        advance(RETRY_INTERVAL).await;
        settle().await;
    })
    .await;
    assert_eq!(
        rig.sent(),
        [
            (Reason::UserIdle, false),
            (Reason::UserIdle, false),
            (Reason::DisplayOff, true),
        ]
    );
    assert_eq!(rig.sent_at()[1], RETRY_INTERVAL);
    assert_eq!(
        *rig.notices.borrow(),
        [Notice::RequestFailed(io::ErrorKind::BrokenPipe)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_repeating_failure_is_one_notice_until_a_request_succeeds() {
    let rig = Rig::new();
    for _ in 0..3 {
        rig.replies.borrow_mut().push_back(Ok(3));
    }
    rig.run(async {
        rig.feed.connected(Policy::default());
        settle().await;
        for _ in 0..3 {
            advance(RETRY_INTERVAL).await;
            settle().await;
        }
        // The fourth request is accepted; a failure after it is news again.
        assert_eq!(rig.sent().len(), 4);
        rig.feed.unavailable();
        rig.replies.borrow_mut().push_back(Ok(3));
        rig.feed.connected(Policy::default());
        settle().await;
    })
    .await;
    assert_eq!(
        *rig.notices.borrow(),
        [Notice::NotAccepted(3), Notice::NotAccepted(3)]
    );
}

// Managed: IdleSourceFailureUsesRetryDelayInsteadOfHotSpinning.
#[tokio::test(start_paused = true)]
async fn an_unreadable_idle_time_is_retried_after_five_seconds_without_a_request() {
    let rig = Rig::new();
    rig.idle_error.set(Some(5));
    rig.run(async {
        rig.feed.connected(policy(false, Some(5)));
        settle().await;
        assert_eq!(rig.idle_reads.get(), 1);
        for _ in 0..2 {
            advance(RETRY_INTERVAL).await;
            settle().await;
        }
        assert_eq!(rig.idle_reads.get(), 3);
        assert!(rig.sent().is_empty());
        rig.idle_error.set(None);
        rig.idle.set(6 * MINUTE);
        advance(RETRY_INTERVAL).await;
        settle().await;
    })
    .await;
    assert_eq!(rig.sent(), [(Reason::UserIdle, true)]);
    assert_eq!(*rig.notices.borrow(), [Notice::IdleUnavailable(Some(5))]);
}

#[tokio::test(start_paused = true)]
async fn a_lost_origin_ends_the_role_before_any_request() {
    let rig = Rig::new();
    rig.feed.connected(Policy::default());
    let error = poll(
        &rig.feed,
        || panic!("no idle time is read"),
        async |_: Reason, _: bool| -> io::Result<u8> { panic!("nothing is sent") },
        || Err(io::Error::from(io::ErrorKind::PermissionDenied)),
        |_| (),
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_evaluated_until_a_status_is_connected() {
    let rig = Rig::new();
    rig.run(async {
        rig.feed.display(false);
        settle().await;
        advance(MINUTE).await;
        settle().await;
    })
    .await;
    assert!(rig.sent().is_empty());
    assert_eq!(rig.idle_reads.get(), 0);
}

#[tokio::test(start_paused = true)]
async fn the_display_subscription_is_held_until_stop_and_then_released() {
    struct Guard(Rc<Cell<u32>>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let released = Rc::new(Cell::new(0));
    let feed = Arc::new(Feed::default());
    let (stop_tx, mut stop) = watch::channel(false);
    let registered = Cell::new(0);
    let watching = watch_display(
        &feed,
        |_| {
            registered.set(registered.get() + 1);
            Ok(Guard(Rc::clone(&released)))
        },
        &mut stop,
        |_| panic!("the registration succeeds"),
    );
    tokio::pin!(watching);
    assert!(
        tokio::time::timeout(MINUTE, &mut watching).await.is_err(),
        "it runs until stop"
    );
    assert_eq!((registered.get(), released.get()), (1, 0));
    stop_tx.send(true).unwrap();
    watching.await.unwrap();
    assert_eq!(released.get(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_failed_display_subscription_is_reported_and_tried_again_after_five_seconds() {
    let feed = Arc::new(Feed::default());
    let (stop_tx, mut stop) = watch::channel(false);
    let attempts = Cell::new(0u32);
    let notices = RefCell::new(Vec::new());
    let started = Instant::now();
    let watching = watch_display(
        &feed,
        |_| {
            attempts.set(attempts.get() + 1);
            // The same failure twice, then another, then success.
            match attempts.get() {
                1 | 2 => Err(1168),
                3 => Err(5),
                _ => Ok(()),
            }
        },
        &mut stop,
        |notice| notices.borrow_mut().push(notice),
    );
    tokio::pin!(watching);
    assert!(tokio::time::timeout(MINUTE, &mut watching).await.is_err());
    assert_eq!(attempts.get(), 4);
    assert_eq!(started.elapsed(), MINUTE);
    // A repeated failure is one notice; a different one is news.
    assert_eq!(
        *notices.borrow(),
        [
            Notice::DisplayRegistrationFailed(1168),
            Notice::DisplayRegistrationFailed(5)
        ]
    );
    stop_tx.send(true).unwrap();
    watching.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn stop_ends_a_pending_display_retry() {
    let feed = Arc::new(Feed::default());
    let (stop_tx, mut stop) = watch::channel(false);
    let watching = watch_display(&feed, |_| Err::<(), _>(5), &mut stop, |_| ());
    tokio::pin!(watching);
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut watching)
            .await
            .is_err()
    );
    stop_tx.send(true).unwrap();
    watching.await.unwrap();
}

// The feed's own rules.

#[test]
fn the_feed_wakes_the_loop_only_for_a_change() {
    let feed = Feed::default();
    let mut changes = feed.subscribe();
    let woken = |changes: &mut watch::Receiver<u64>| {
        let woken = changes.has_changed().unwrap();
        changes.borrow_and_update();
        woken
    };
    let enabled = policy(true, Some(5));
    feed.connected(enabled);
    assert!(woken(&mut changes), "a new connection");
    feed.connected(enabled);
    assert!(!woken(&mut changes), "the same policy again");
    feed.connected(policy(true, Some(6)));
    assert!(woken(&mut changes), "a changed policy");
    feed.display(true);
    assert!(woken(&mut changes), "the first display state");
    feed.display(true);
    assert!(!woken(&mut changes), "the same display state again");
    feed.display(false);
    assert!(woken(&mut changes));
    feed.unavailable();
    assert!(woken(&mut changes), "a reconnect");
}

#[test]
fn the_feed_keeps_sent_edges_per_connection() {
    let feed = Feed::default();
    assert_eq!(feed.observe(), None, "no status yet");
    feed.connected(policy(true, Some(5)));
    let first = feed.observe().unwrap();
    feed.accepted(first.epoch, Reason::UserIdle, true);
    feed.accepted(first.epoch, Reason::DisplayOff, false);
    let observed = feed.observe().unwrap();
    assert_eq!(observed.sent.get(Reason::UserIdle), Some(true));
    assert_eq!(observed.sent.get(Reason::DisplayOff), Some(false));
    // A repeated status of the same connection keeps them.
    feed.connected(policy(true, Some(5)));
    assert_eq!(feed.observe().unwrap(), observed);
    // A reconnect discards them, and a late acceptance is ignored.
    feed.unavailable();
    assert_eq!(feed.observe(), None);
    feed.connected(policy(true, Some(5)));
    let second = feed.observe().unwrap();
    assert_ne!(second.epoch, first.epoch);
    assert_eq!(second.sent.get(Reason::UserIdle), None);
    feed.accepted(first.epoch, Reason::UserIdle, true);
    assert_eq!(feed.observe().unwrap().sent.get(Reason::UserIdle), None);
    // The display state survives a reconnect, as managed's does.
    feed.display(false);
    feed.unavailable();
    feed.connected(Policy::default());
    let third: Observed = feed.observe().unwrap();
    assert_eq!(third.display_on, Some(false));
    assert_eq!(third.policy, Policy::default());
    assert_eq!(third.sent.get(Reason::DisplayOff), None);
}

// The status members the loop reads.

const FRAMES: &[u8] = include_bytes!("../../../../tests/fixtures/get-status-v95.frames");

/// The fixture status, on `source` with `policies` saved for the three
/// profiles and `reason` as its observation reason.
fn status_value(source: i32, reason: Option<i64>, policies: [Value; 3]) -> Value {
    let request = i32::from_le_bytes(FRAMES[..4].try_into().unwrap()) as usize;
    let mut frame: Value = serde_json::from_slice(&FRAMES[4 + request + 4..]).unwrap();
    let mut status = frame["status"].take();
    status["activePowerSource"] = json!(source);
    match reason {
        Some(reason) => status["observationReason"] = json!(reason),
        None => {
            status.as_object_mut().unwrap().remove("observationReason");
        }
    }
    for (name, policy) in ["pluggedIn", "battery", "usbC"].into_iter().zip(policies) {
        status["profiles"][name]["lightingPowerPolicy"] = policy;
    }
    status
}

fn saved(display: bool, minutes: Option<i64>) -> Value {
    json!({"turnOffWhenDisplayTurnsOff": display, "idleTimeoutMinutes": minutes})
}

fn snapshot(value: Value) -> crate::service_status::Snapshot {
    serde_json::from_value(value).unwrap()
}

fn decoded(value: Value) -> Option<Policy> {
    status::decode(snapshot(value).lighting_idle())
}

// Managed: Profiles.LightingPowerPolicyFor and
// RetainedSourceDoesNotApplyAnOldProfileIdlePolicy.
#[test]
fn the_policy_is_the_active_sources_and_a_retained_source_has_none() {
    let policies = || {
        [
            saved(true, Some(5)),
            saved(false, Some(10)),
            saved(true, None),
        ]
    };
    for (source, expected) in [
        (0, policy(true, Some(5))),
        (1, policy(false, Some(10))),
        (2, policy(true, None)),
        // ExternalUnknown is Disabled.
        (3, Policy::default()),
    ] {
        assert_eq!(
            decoded(status_value(source, Some(0), policies())),
            Some(expected),
            "source {source}"
        );
    }
    // The old profile's idle policy does not apply to a retained source.
    for source in 0..3 {
        assert_eq!(
            decoded(status_value(source, Some(3), policies())),
            Some(Policy::default())
        );
    }
    // An absent reason is managed's default, 0.
    assert_eq!(
        decoded(status_value(1, None, policies())),
        Some(policy(false, Some(10)))
    );
}

// Managed `PowerSourcePolicy.ProfileSource`: only current Windows presence on
// a verified, writable, controlled device selects the plugged-in preferences.
#[test]
fn an_unnamed_source_follows_the_plugged_in_preferences_only_on_confirmed_power() {
    let source = |active: i32, reason: Option<i64>, change: &dyn Fn(&mut Value)| {
        let mut status = status_value(active, reason, [Value::Null, Value::Null, Value::Null]);
        status["externalPowerPresent"] = json!(true);
        status["deviceVerified"] = json!(true);
        status["writesBlocked"] = json!(false);
        status["controlAccess"] = json!(0);
        change(&mut status);
        snapshot(status).profile_power_source()
    };
    let same = |_: &mut Value| {};
    // A classified source is its own, whatever else the status says.
    for active in 0..3 {
        for reason in [None, Some(0), Some(1), Some(2)] {
            let blocked = |status: &mut Value| status["writesBlocked"] = json!(true);
            assert_eq!(source(active, reason, &same), active);
            assert_eq!(source(active, reason, &blocked), active);
        }
        assert_eq!(source(active, Some(3), &same), 0, "retained {active}");
    }
    for reason in [None, Some(0), Some(3)] {
        assert_eq!(source(3, reason, &same), 0, "reason {reason:?}");
    }
    for reason in [1, 2] {
        assert_eq!(source(3, Some(reason), &same), 3, "reason {reason}");
    }
    for (member, value) in [
        ("externalPowerPresent", json!(false)),
        ("deviceVerified", json!(false)),
        ("writesBlocked", json!(true)),
        ("controlAccess", json!(1)),
    ] {
        let change = |status: &mut Value| status[member] = value.clone();
        assert_eq!(source(3, Some(0), &change), 3, "{member}");
        assert_eq!(source(1, Some(3), &change), 3, "{member}, retained");
    }
}

#[test]
fn a_profile_without_a_saved_policy_is_disabled_and_a_refused_one_is_unreadable() {
    let none = || [Value::Null, Value::Null, Value::Null];
    assert_eq!(
        decoded(status_value(0, Some(0), none())),
        Some(Policy::default())
    );
    // The managed profile codec refuses these, so no loop ever reads them.
    for refused in [
        saved(false, Some(0)),
        saved(false, Some(61)),
        json!({"turnOffWhenDisplayTurnsOff": false}),
        json!({"turnOffWhenDisplayTurnsOff": true, "idleTimeoutMinutes": 5, "extra": 1}),
        json!(7),
    ] {
        let mut policies = none();
        policies[0] = refused.clone();
        assert_eq!(
            decoded(status_value(0, Some(0), policies)),
            None,
            "{refused}"
        );
    }
    // Only the active source's policy is read.
    let mut policies = none();
    policies[1] = json!(7);
    assert_eq!(
        decoded(status_value(0, Some(0), policies)),
        Some(Policy::default())
    );
    // A reason managed does not define is refused.
    assert_eq!(decoded(status_value(0, Some(4), none())), None);
    assert_eq!(decoded(status_value(0, Some(-1), none())), None);
}

#[test]
fn published_statuses_follow_the_managed_loop() {
    let feed = Feed::default();
    let event = |value: Value| {
        let mut observation = fixture_initial().unwrap().1.into_observation();
        observation.snapshot = snapshot(value);
        StatusUpdate::Event(observation)
    };
    let enabled = || status_value(0, Some(0), [saved(true, Some(5)), Value::Null, Value::Null]);
    publish_status(&feed, &event(enabled()), || Ok(())).unwrap();
    assert_eq!(feed.observe().unwrap().policy, policy(true, Some(5)));
    // The subscription's first status is a status like any other.
    publish_status(
        &feed,
        &StatusUpdate::Opened(fixture_initial().unwrap().1),
        || Ok(()),
    )
    .unwrap();
    assert!(feed.observe().is_some());
    publish_status(&feed, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    assert_eq!(feed.observe(), None);
    publish_status(&feed, &event(enabled()), || Ok(())).unwrap();
    assert!(feed.observe().is_some());
    // A status whose policy cannot be read is unavailable.
    let refused = status_value(0, Some(0), [json!(7), Value::Null, Value::Null]);
    publish_status(&feed, &event(refused), || Ok(())).unwrap();
    assert_eq!(feed.observe(), None);
    // A lost Origin refuses the status and marks the feed unavailable too.
    publish_status(&feed, &event(enabled()), || Ok(())).unwrap();
    assert!(feed.observe().is_some());
    let error = publish_status(&feed, &event(enabled()), || {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    })
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(feed.observe(), None);
}

// The request.

#[test]
fn the_request_is_what_managed_writes() {
    let request = wire::Request {
        request_id: [0x11; 16],
        reason: Reason::UserIdle,
        suppressed: true,
    };
    assert_eq!(
        String::from_utf8(request.encode().unwrap()).unwrap(),
        r#"{"operation":"setLightingSuppression","version":95,"requestId":"11111111-1111-1111-1111-111111111111","reason":1,"suppressed":true}"#
    );
    let empty = wire::Request {
        request_id: [0; 16],
        ..request
    };
    assert_eq!(
        empty.encode().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn only_stored_and_applied_are_accepted() {
    for (status, expected) in [(0, true), (1, true), (2, false), (3, false)] {
        assert_eq!(wire::accepted(status), expected, "{status:?}");
    }
}

#[test]
fn a_reply_is_a_status_or_a_refusal() {
    const ID: &str = "11111111-1111-1111-1111-111111111111";
    let reply = |success: bool, result: Value, error: Value, code: Value| {
        serde_json::to_vec(&json!({
            "frame": "response", "version": 95, "requestId": ID, "success": success,
            "error": error, "status": null, "result": result, "archive": null,
            "errorCode": code,
        }))
        .unwrap()
    };
    let result = |status| json!({"status": status, "message": "m"});
    assert_eq!(
        wire::decode_reply(&reply(true, result(1), Value::Null, Value::Null), ID).unwrap(),
        1
    );
    // A refusal is an error, as managed throws for it.
    assert_eq!(
        wire::decode_reply(&reply(false, Value::Null, json!("no"), Value::Null), ID)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    for invalid in [
        reply(true, result(4), Value::Null, Value::Null),
        reply(true, Value::Null, Value::Null, Value::Null),
        reply(true, result(1), json!("e"), Value::Null),
        reply(true, result(1), Value::Null, json!(0)),
        reply(false, Value::Null, json!(" "), Value::Null),
    ] {
        assert!(wire::decode_reply(&invalid, ID).is_err());
    }
    let other = "22222222-2222-2222-2222-222222222222";
    assert!(wire::decode_reply(&reply(true, result(1), Value::Null, Value::Null), other).is_err());
}

// The rules.

#[test]
fn the_session_display_registration_reports_to_the_feed() {
    let feed = Arc::new(Feed::default());
    let sink: Arc<dyn session_display::Sink> = feed.clone();
    feed.connected(Policy::default());
    let display = || feed.observe().and_then(|observed| observed.display_on);
    assert_eq!(display(), None);
    sink.display(false);
    assert_eq!(display(), Some(false));
}

/// What `a_failed_display_unregistration_is_reported` runs in a process of its
/// own: the notice goes to that process's diagnostics.
#[test]
#[ignore = "the child of a_failed_display_unregistration_is_reported"]
fn failed_unregistration_child() {
    let sink: Arc<dyn session_display::Sink> = Arc::new(Feed::default());
    sink.unregistration_failed(5);
}

#[test]
fn a_failed_display_unregistration_is_reported() {
    // Without an open log the diagnostics print each event on standard error.
    let test = concat!(module_path!(), "::failed_unregistration_child");
    let (_, test) = test.split_once("::").unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--ignored", "--nocapture"])
        .output()
        .unwrap();
    assert!(child.status.success(), "{child:?}");
    let reported = String::from_utf8_lossy(&child.stderr);
    assert!(
        reported.contains("LightingSuppression(DisplayUnregistrationFailed(5))"),
        "{child:?}"
    );
}

#[test]
fn the_wanted_state_follows_managed() {
    let idle = |minutes: u64| Some(Duration::from_secs(minutes * 60));
    // The boundary counts (`elapsed >= timeout`).
    assert!(wanted(policy(false, Some(5)), idle(5), None).idle);
    assert!(
        !wanted(
            policy(false, Some(5)),
            Some(5 * MINUTE - Duration::from_millis(1)),
            None
        )
        .idle
    );
    // Without a timeout, or without a reading, nothing is idle.
    assert!(!wanted(policy(false, None), idle(600), None).idle);
    assert!(!wanted(policy(false, Some(5)), None, None).idle);
    // The display reason needs the policy and an off display.
    for (display, on, expected) in [
        (true, Some(false), Some(true)),
        (true, Some(true), Some(false)),
        (false, Some(false), Some(false)),
        (false, Some(true), Some(false)),
        (true, None, None),
    ] {
        assert_eq!(
            wanted(policy(display, None), None, on).display,
            expected,
            "{display} {on:?}"
        );
    }
}

#[test]
fn the_next_evaluation_follows_managed() {
    let at = |seconds| Some(Duration::from_secs(seconds));
    let five = policy(false, Some(5));
    // No timeout: wait for a policy change.
    assert_eq!(next_evaluation(Policy::default(), None, false), None);
    assert_eq!(next_evaluation(policy(true, None), at(5), true), None);
    // An unreadable idle time retries in five seconds.
    assert_eq!(next_evaluation(five, None, false), at(5));
    // Suppressed: the one-second activity response.
    assert_eq!(next_evaluation(five, at(400), true), at(1));
    // Not suppressed: sleep until the boundary, never under one second.
    assert_eq!(next_evaluation(five, at(0), false), at(300));
    assert_eq!(next_evaluation(five, at(100), false), at(200));
    assert_eq!(next_evaluation(five, at(298), false), at(2));
    assert_eq!(next_evaluation(five, at(299), false), at(1));
    assert_eq!(next_evaluation(five, at(300), false), at(1));
    assert_eq!(next_evaluation(five, at(900), false), at(1));
    assert_eq!(
        next_evaluation(five, Some(Duration::from_millis(298_500)), false),
        Some(Duration::from_millis(1_500))
    );
    assert_eq!(
        next_evaluation(five, Some(Duration::from_millis(299_500)), false),
        at(1)
    );
}

// A Service refusal is an exception in managed (`ValidateResponse`), so it
// ends the evaluation: the display reason waits for the retry.
#[tokio::test(start_paused = true)]
async fn a_refusal_ends_the_evaluation_like_any_failed_request() {
    let rig = Rig::new();
    rig.idle.set(6 * MINUTE);
    rig.replies
        .borrow_mut()
        .push_back(Err(io::Error::from(io::ErrorKind::InvalidData)));
    rig.run(async {
        rig.feed.display(false);
        rig.feed.connected(policy(true, Some(5)));
        settle().await;
    })
    .await;
    assert_eq!(rig.sent(), [(Reason::UserIdle, true)]);
}

// Managed wakes on a policy change without resetting what was sent, so a
// change that leaves both wanted values alone sends nothing.
#[tokio::test(start_paused = true)]
async fn a_policy_change_that_keeps_the_wanted_state_sends_nothing() {
    let rig = Rig::new();
    rig.run(async {
        rig.feed.display(true);
        rig.feed.connected(policy(true, Some(30)));
        settle().await;
        assert_eq!(
            rig.sent(),
            [(Reason::UserIdle, false), (Reason::DisplayOff, false)]
        );
        rig.feed.connected(policy(true, Some(20)));
        settle().await;
        rig.feed.connected(policy(false, Some(20)));
        settle().await;
    })
    .await;
    assert_eq!(rig.sent().len(), 2, "{:?}", rig.sent());
}

// Managed's PollAsync checks the user's session on every evaluation, and the
// Origin loss ends the role.
#[tokio::test(start_paused = true)]
async fn an_origin_lost_later_ends_the_role_before_the_next_request() {
    let feed = Feed::default();
    let lost = Cell::new(false);
    let sends = Cell::new(0u32);
    feed.connected(Policy::default());
    let looping = poll(
        &feed,
        || Ok(Duration::ZERO),
        async |_: Reason, _: bool| -> io::Result<u8> {
            sends.set(sends.get() + 1);
            Ok(1)
        },
        || {
            if lost.get() {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            } else {
                Ok(())
            }
        },
        |_| (),
    );
    tokio::pin!(looping);
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut looping)
            .await
            .is_err()
    );
    assert_eq!(sends.get(), 1);
    lost.set(true);
    feed.unavailable();
    feed.connected(Policy::default());
    let ended = tokio::time::timeout(Duration::from_secs(1), &mut looping)
        .await
        .expect("the role ends on the next evaluation");
    assert_eq!(ended.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(sends.get(), 1, "nothing is sent after the origin is lost");
}

// The other roles' publishers refuse a status that is no longer fresh.
#[test]
fn a_stale_status_is_refused_and_marks_the_feed_unavailable() {
    let feed = Feed::default();
    let enabled = || status_value(0, Some(0), [saved(true, Some(5)), Value::Null, Value::Null]);
    let event = |value: Value| {
        let mut observation = fixture_initial().unwrap().1.into_observation();
        observation.snapshot = snapshot(value);
        StatusUpdate::Event(observation)
    };
    publish_status(&feed, &event(enabled()), || Ok(())).unwrap();
    assert!(feed.observe().is_some());
    let stale = event(enabled());
    // The status budget runs on the wall clock.
    std::thread::sleep(Duration::from_millis(2_100));
    let error = publish_status(&feed, &stale, || Ok(())).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert_eq!(feed.observe(), None);
}
