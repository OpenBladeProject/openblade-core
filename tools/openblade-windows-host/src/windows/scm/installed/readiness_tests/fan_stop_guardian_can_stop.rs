//! `canStop` past the status's own retention of the thermal read: the
//! reader's kept supply class is the projection's scope evidence, dropped
//! by any read of a pair out of scope, a write that may change the pair and
//! a delegation, and the Fan Stop maintenance pass keeps it fresh on the
//! read lane while the console owner's automatic Stop is armed, landing
//! before the retained status expires and at most once per bound whatever
//! the read brought back. A pair no projection decided `canStop` for shows
//! none.
use super::*;
use crate::installed::readiness::mailbox_read::RETENTION_WINDOW;
use crate::installed::readiness::mailbox_read::fan_stop_supply::{
    REFRESH_LEAD, scope_fan_stop_supply,
};

const SAVED: &str = "Fan Stop settings saved.";
const OTHER: &str = "S-1-5-21-111-222-333-1002";
/// How long after a read the next maintenance read is owed.
const OWED: Duration = INTERVAL.saturating_sub(REFRESH_LEAD);

/// Enables automatic Stop for the caller, which arms it.
async fn arm(guarded: &Guarded) {
    let reply = guarded
        .rig
        .request(json!({"operation": "setFanStopSettings", "version": 94, "requestId": "aaaaaaaa-bbbb-cccc-dddd-000000000090", "settings": {"automaticEnabled": true, "endMode": 1, "secondsBelowLimits": 3}}))
        .await;
    assert_eq!(reply["result"], json!({"status": 0, "message": SAVED}));
    let status = guarded.fan_stop().await;
    assert_eq!(status["automationState"], 1, "armed");
}

fn observe_state(n: u32) -> Value {
    json!({"operation": "observeState", "version": 94, "requestId": format!("eeeeeeee-bbbb-cccc-dddd-{n:012}"), "includeLiveReadings": false, "requestedLiveReadings": 0, "effectiveLiveReadings": 0})
}

impl Guarded {
    /// The supply queries, 07/8C reads and requests sent so far.
    fn traffic(&self) -> (u64, usize, usize) {
        (
            self.supply_sends(),
            self.power_reads(),
            self.mailbox_exchanges(),
        )
    }

    /// Ages the supply state and the retained thermal read by `by`, as
    /// that much time passing would.
    fn age(&self, by: Duration) {
        self.age_supply(by);
        self.rig.reader.age_retained_for_tests(by);
    }

    /// Holds the reader's next read exchange until it is released.
    fn hold_next_read(&self) -> (Arc<AtomicBool>, Arc<tokio::sync::Notify>) {
        let held = Arc::new(AtomicBool::new(false));
        let mut s = self.rig.port.state.lock().unwrap();
        s.held_read = Some(held.clone());
        (held, s.holding.clone())
    }

    fn release(&self, held: &AtomicBool) {
        held.store(true, Ordering::Release);
        self.rig.port.state.lock().unwrap().held_read = None;
    }

    /// Republishes as the subscription refresh loop does at this instant,
    /// and asserts the status did not expire: it still carries a preset.
    async fn republish(&self, name: &str) {
        self.rig
            .source
            .lock()
            .await
            .refresh_publications()
            .await
            .unwrap();
        assert!(self.status().await.confirmed_preset().is_some(), "{name}");
    }

    /// One maintenance pass that made the supply read on the reader that
    /// was already observing: getters only, one 07/8C among them, no fan
    /// speed query (no live reading), and a fresh USB-C class kept.
    async fn refreshes(&self) {
        let worker = self.rig.reader.read_worker_for_tests();
        let (sends, reads, sent) = self.traffic();
        self.maintain().await;
        self.queried_once(reads, sent);
        assert_eq!(self.supply_sends(), sends + 1);
        let s = self.rig.port.state.lock().unwrap();
        assert!(
            s.sent[sent..]
                .iter()
                .all(|(class, command, ..)| (*class, *command) != (0x0d, 0x88)),
            "no live reading"
        );
        drop(s);
        assert_eq!(self.kept(), Some(power::USB_C));
        assert!(
            worker.same_for_tests(&self.rig.reader.read_worker_for_tests()),
            "the reader is never stopped for it"
        );
    }

    /// Maintenance that owes no supply read, and whose pass sends nothing to
    /// the device.
    async fn reads_nothing(&self, name: &str) {
        let before = self.traffic();
        let maintained = self
            .rig
            .runtime
            .maintain_fan_stop(&self.mailbox)
            .await
            .unwrap();
        assert!(!maintained.observe, "{name}");
        self.maintain().await;
        assert_eq!(self.traffic(), before, "{name}");
    }

    /// The owner write captures taken so far.
    fn captures(&self) -> usize {
        self.rig.factory_calls.load(Ordering::Acquire)
    }

    /// Two bounds of passes over a maintenance read owed that cannot start:
    /// the first pass of each tries it, taking a capture and sending
    /// nothing, and the rest of the bound take no capture.
    async fn bounded_without_starting(&self, name: &str) {
        for bound in 0..2 {
            self.age(OWED);
            let (captures, sent) = (self.captures(), self.mailbox_exchanges());
            self.maintain().await;
            assert!(self.captures() > captures, "{name} {bound}: tried");
            assert_eq!(self.mailbox_exchanges(), sent, "{name} {bound}: sent");
            for _ in 0..4 {
                let captures = self.captures();
                self.maintain().await;
                assert_eq!(self.captures(), captures, "{name} {bound}: bounded");
                assert_eq!(self.mailbox_exchanges(), sent, "{name} {bound}: sent");
            }
        }
    }

    /// A read created as the maintenance pass creates its own, already out
    /// of time: the worker brings nothing back. Whether it read.
    async fn refresh_out_of_time(&self) -> bool {
        let deadline = tokio::time::Instant::now();
        let observation = scope_fan_stop_supply(|| {
            self.rig
                .source
                .try_lock()
                .expect("the source is free")
                .observe_performance(USER, deadline)
        });
        observation.await.unwrap().is_some()
    }
}

/// A status published after `RETENTION_WINDOW` carries no preset, yet the
/// kept USB-C class, younger than `MAXIMUM_AGE`, still projects a Stop; and
/// the Stop it offers is admitted: the class is the request's evidence of
/// the device as the expired preset was, and the entry reads afresh.
#[tokio::test]
async fn can_stop_outlives_the_status_s_retention_and_its_stop_is_admitted() {
    assert!(RETENTION_WINDOW < MAXIMUM_AGE);
    let guarded = guarded();
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    assert_eq!(guarded.can_stop().await, true);
    guarded.rig.reader.expire_for_tests();
    assert_eq!(guarded.can_stop().await, true);
    assert_eq!(guarded.status().await.confirmed_preset(), None);
    let (reads, sent) = guarded.since();
    assert_eq!(
        guarded.stop(1).await,
        json!({"status": 1, "message": STOPPED})
    );
    guarded.queried_once(reads, sent);
    assert_eq!(guarded.starts(), 1);
    guarded.rig.stop().await;

    // Without a kept class the expired status refuses unread, as before.
    let guarded = self::guarded();
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    guarded.age_supply(MAXIMUM_AGE);
    guarded.rig.reader.expire_for_tests();
    assert_eq!(guarded.can_stop().await, false);
    let sent = guarded.mailbox_exchanges();
    assert_eq!(
        guarded.rig.request(mode(1, 1)).await["result"],
        refused_reply()
    );
    assert_eq!(guarded.mailbox_exchanges(), sent);
    assert!(guarded.client.calls().is_empty());
    guarded.rig.stop().await;
}

/// Any read of a pair out of the Stop's scope drops the kept USB-C class,
/// whether or not it carried the supply query (here within its interval):
/// a Performance pair, whose preset refuses anyway, and Balanced with
/// manual fans, which publishes no preset, so only the class stood between
/// it and a `canStop` whose Stop the entry would refuse.
#[tokio::test]
async fn a_pair_read_out_of_scope_drops_the_kept_class() {
    let faults: [(&str, Fault); 2] = [
        ("performance", |s, _| s.selectors = [2; 2]),
        ("manual fans", |s, _| s.fans = [1; 2]),
    ];
    for (name, fault) in faults {
        let guarded = guarded();
        bind(&guarded).await;
        fresh_observe(&guarded.rig).await;
        assert_eq!(guarded.can_stop().await, true);
        let sends = guarded.supply_sends();
        fault(&mut guarded.rig.port.state.lock().unwrap(), 0);
        assert!(guarded.observes().await);
        assert_eq!(guarded.supply_sends(), sends, "{name}: not due");
        assert_eq!(guarded.kept(), None, "{name}");
        assert_eq!(guarded.can_stop().await, false, "{name}");
        let sent = guarded.mailbox_exchanges();
        assert_eq!(
            guarded.rig.request(mode(1, 1)).await["result"],
            refused_reply(),
            "{name}"
        );
        if guarded.status().await.confirmed_preset().is_none() {
            assert_eq!(guarded.mailbox_exchanges(), sent, "{name}: unread");
        }
        assert!(guarded.client.calls().is_empty(), "{name}");
        guarded.rig.stop().await;
    }
}

/// A write that may change the pair drops the kept class before it
/// submits, even one that ends Balanced; a delegation drops it too. The
/// entry reading, which sends no setter, keeps it
/// (`a_stop_enters_on_a_fresh_adapter_reading_not_the_class_kept_for_can_stop`).
#[tokio::test]
async fn a_write_or_a_delegation_drops_the_kept_class() {
    let guarded = guarded();
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    assert_eq!(guarded.kept(), Some(power::USB_C));
    for (n, preset) in [(1, 2), (2, 1)] {
        let reply = guarded.rig.set(n, value(preset, 1)).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        assert_eq!(guarded.kept(), None, "{preset}");
    }
    assert_eq!(guarded.status().await.confirmed_preset(), Some(1));
    assert_eq!(guarded.can_stop().await, false);
    guarded.rig.stop().await;

    let guarded = self::guarded();
    fresh_observe(&guarded.rig).await;
    assert_eq!(guarded.kept(), Some(power::USB_C));
    let lease = guarded
        .rig
        .reader
        .delegate_fan_stop()
        .await
        .expect("a delegation");
    assert_eq!(guarded.kept(), None);
    drop(lease);
    guarded.rig.stop().await;
}

/// A delegation taken while an observation is in flight drops the class
/// that observation keeps: it clears once it holds the read lane, after
/// the observation settled.
#[tokio::test]
async fn a_delegation_drops_the_class_an_observation_in_flight_keeps() {
    let guarded = guarded();
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    guarded.age_supply(INTERVAL);
    let (held, holding) = guarded.hold_next_read();
    let observation = guarded.observes();
    tokio::pin!(observation);
    tokio::select! {
        _ = &mut observation => panic!("the held observation completed"),
        () = holding.notified() => {}
    }
    let delegation = guarded.rig.reader.delegate_fan_stop();
    tokio::pin!(delegation);
    std::future::poll_fn(|cx| {
        assert!(
            delegation.as_mut().poll(cx).is_pending(),
            "waits for the lane"
        );
        std::task::Poll::Ready(())
    })
    .await;
    guarded.release(&held);
    assert!(observation.await, "the observation read");
    let lease = delegation.await.expect("a delegation");
    assert_eq!(guarded.kept(), None);
    drop(lease);
    guarded.rig.stop().await;
}

/// `canStop` is the pair's own: a status for another user, or for the
/// owner outside the console session, whose Stop the entry admission would
/// refuse, offers none while the owner's does.
#[tokio::test]
async fn another_pair_s_status_offers_no_stop() {
    let guarded = guarded();
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    assert_eq!(guarded.can_stop().await, true);
    let get = json!({"operation": "getStatus", "version": 94, "requestId": "aaaaaaaa-bbbb-cccc-dddd-000000000099"});
    let elsewhere = Caller {
        session: 8,
        control_session: Some(7),
        ..USER
    };
    for (name, caller, sid) in [
        ("another user", USER, OTHER),
        ("another session", elsewhere, SID),
    ] {
        let reply = guarded.rig.request_as(get.clone(), caller, sid).await;
        let status = &reply["status"];
        assert!(status.is_object(), "{name}: {reply}");
        assert_eq!(status["fanStopStatus"]["canStop"], false, "{name}");
    }
    assert_eq!(guarded.can_stop().await, true, "the owner's");
    guarded.rig.stop().await;
}

/// The maintenance pass reads the supply while the console owner's
/// automatic Stop is armed, on the reader that was already observing, with
/// no live reading; with automatic Stop off it reads nothing however old
/// the class, and once a boundary pauses it, nothing again. The class it
/// keeps reaches the power boundary once, at the next pass: a stronger
/// adapter pauses automatic Stop.
#[tokio::test]
async fn the_maintenance_pass_refreshes_the_supply_while_automatic_stop_is_armed() {
    let guarded = guarded();
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    guarded.age(MAXIMUM_AGE);
    guarded.reads_nothing("automatic off").await;
    assert_eq!(guarded.kept(), None);
    guarded.rig.stop().await;

    let guarded = self::guarded();
    fresh_observe(&guarded.rig).await;
    arm(&guarded).await;
    guarded.maintain().await;
    guarded.age(OWED);
    guarded.refreshes().await;
    guarded.reads_nothing("just read").await;
    // An explicit Auto pauses it (ManualAuto).
    guarded.rig.request(mode(3, 0)).await;
    assert_eq!(guarded.fan_stop().await["automationState"], 2);
    guarded.age(OWED);
    guarded.reads_nothing("paused").await;
    guarded.rig.stop().await;

    // The power boundary sees the class the pass's own read keeps.
    let guarded = self::guarded();
    fresh_observe(&guarded.rig).await;
    arm(&guarded).await;
    guarded.maintain().await;
    guarded.adapter(FULL);
    guarded.age(OWED);
    let (sends, reads, sent) = guarded.traffic();
    guarded.maintain().await;
    guarded.queried_once(reads, sent);
    assert_eq!(guarded.supply_sends(), sends + 1);
    assert_eq!(guarded.kept(), Some(power::PLUGGED_IN));
    let status = guarded.fan_stop().await;
    assert_eq!(
        (&status["automationState"], &status["automationPauseReason"]),
        (&json!(1), &json!(0)),
        "fed at the next pass"
    );
    guarded.maintain().await;
    let status = guarded.fan_stop().await;
    assert_eq!(
        (&status["automationState"], &status["automationPauseReason"]),
        (&json!(2), &json!(4)),
        "a power increase"
    );
    guarded.rig.stop().await;
}

/// While armed, each maintenance read lands `REFRESH_LEAD` before the
/// retained thermal read it renews expires, so the status a subscriber is
/// sent never expires between reads, and the reads run once per
/// `INTERVAL - REFRESH_LEAD`. A client's own read renews the retention and
/// defers the next one.
///
/// On a frozen clock, which only `age` moves: the lead is one second, and a
/// loaded host can take longer between the aging and the check.
#[tokio::test]
async fn an_armed_refresh_lands_before_the_retained_status_expires() {
    let guarded = guarded();
    frozen(&guarded.rig.port, async {
        fresh_observe(&guarded.rig).await;
        arm(&guarded).await;
        guarded.maintain().await;
        for _ in 0..3 {
            guarded.reads_nothing("just read").await;
            guarded.age(OWED / 2);
            guarded.republish("halfway").await;
            guarded.reads_nothing("within the interval").await;
            guarded.age(OWED - OWED / 2);
            // Owed while the retained status is still current, `REFRESH_LEAD`
            // before it expires, and renewing it: no device job runs between
            // the aging and this check.
            guarded.republish("owed before expiry").await;
            let until = guarded.rig.reader.retained_until().unwrap();
            guarded.refreshes().await;
            let renewed = guarded.rig.reader.retained_until().unwrap();
            assert!(renewed > until, "renewed");
            guarded.republish("renewed").await;
        }
        guarded.age(OWED);
        assert!(guarded.observes().await);
        guarded
            .reads_nothing("a client's read renewed the retention")
            .await;
        guarded.age(OWED);
        guarded.refreshes().await;
    })
    .await;
    guarded.rig.stop().await;
}

/// The maintenance read is bounded whatever it brought back: a pair out of
/// scope, for which the query sends nothing, and a read the worker refused
/// out of time, which renewed no retention, are not read again at the next
/// pass, only once the bound has passed.
#[tokio::test]
async fn the_maintenance_read_is_bounded_whatever_it_brought_back() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    arm(&guarded).await;
    guarded.maintain().await;
    guarded.rig.port.state.lock().unwrap().selectors = [2; 2];
    guarded.age(OWED);
    let (sends, _, sent) = guarded.traffic();
    guarded.maintain().await;
    assert!(guarded.mailbox_exchanges() > sent, "read");
    assert_eq!(guarded.supply_sends(), sends, "nothing sent out of scope");
    for _ in 0..4 {
        guarded.reads_nothing("out of scope").await;
    }
    guarded.rig.stop().await;

    let guarded = self::guarded();
    fresh_observe(&guarded.rig).await;
    arm(&guarded).await;
    guarded.maintain().await;
    guarded.age(INTERVAL);
    guarded.rig.reader.expire_for_tests();
    let before = guarded.traffic();
    assert!(!guarded.refresh_out_of_time().await);
    assert_eq!(guarded.traffic(), before, "nothing read");
    for _ in 0..4 {
        guarded.reads_nothing("nothing brought back").await;
    }
    guarded.age(OWED);
    guarded.refreshes().await;
    guarded.rig.stop().await;
}

/// A maintenance read that finds another read holding the lane skips,
/// sending nothing and bounding nothing: the holder's read renews the
/// retention, so the next one is owed only as that read nears expiry, and
/// after a holder that brought nothing back it is owed at once.
#[tokio::test]
async fn the_maintenance_read_skips_a_busy_reader() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    arm(&guarded).await;
    guarded.maintain().await;
    guarded.age(OWED);
    let (held, holding) = guarded.hold_next_read();
    let observation = guarded.observes_unscoped();
    tokio::pin!(observation);
    tokio::select! {
        _ = &mut observation => panic!("the held observation completed"),
        () = holding.notified() => {}
    }
    let before = guarded.traffic();
    guarded.maintain().await;
    assert_eq!(guarded.traffic(), before, "skipped");
    guarded.release(&held);
    assert!(observation.await);
    guarded.reads_nothing("renewed by the holder").await;
    guarded.age(OWED);
    guarded.refreshes().await;

    // A holder that brings nothing back renews nothing, so the read the
    // busy lane skipped is still owed at the next pass.
    guarded.age(OWED);
    let until = guarded.rig.reader.retained_until();
    let (held, holding) = guarded.hold_next_read();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
    let observation = async {
        let observation = guarded
            .rig
            .source
            .lock()
            .await
            .observe_performance(USER, deadline);
        observation.await
    };
    tokio::pin!(observation);
    tokio::select! {
        _ = &mut observation => panic!("the held observation completed"),
        () = holding.notified() => {}
    }
    let before = guarded.traffic();
    guarded.maintain().await;
    assert_eq!(guarded.traffic(), before, "skipped");
    tokio::time::sleep_until(deadline).await;
    guarded.release(&held);
    let _ = observation.await;
    assert_eq!(guarded.rig.reader.retained_until(), until, "not renewed");
    let maintained = guarded
        .rig
        .runtime
        .maintain_fan_stop(&guarded.mailbox)
        .await
        .unwrap();
    assert!(maintained.observe, "still owed");
    guarded.rig.stop().await;
}

/// An ObserveState that arrives while the maintenance read holds the read
/// lane waits for it, then reads and is answered.
#[tokio::test]
async fn an_observe_state_waits_for_the_maintenance_read() {
    let guarded = guarded();
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    arm(&guarded).await;
    guarded.maintain().await;
    guarded.age(OWED);
    let (held, holding) = guarded.hold_next_read();
    let pass = guarded.maintain();
    tokio::pin!(pass);
    tokio::select! {
        () = &mut pass => panic!("the held maintenance read completed"),
        () = holding.notified() => {}
    }
    let request = guarded.rig.request(observe_state(7));
    tokio::pin!(request);
    tokio::select! {
        reply = &mut request => panic!("answered while the read is held: {reply}"),
        () = &mut pass => panic!("the held maintenance read completed"),
        () = tokio::time::sleep(Duration::from_millis(200)) => {}
    }
    guarded.release(&held);
    let (reply, ()) = tokio::join!(request, pass);
    assert_eq!(reply["success"], true, "{reply}");
    assert!(reply["status"]["confirmedState"].is_object(), "{reply}");
    guarded.rig.stop().await;
}

/// An ObserveState waiting for the read lane when a delegation is asked for is
/// refused unread, as one that arrives after it is: the delegation refuses every
/// later read at once, though the observation is ahead of it on the lane.
/// So it is behind the read the Service owes itself as behind any other.
#[tokio::test]
async fn a_delegation_during_the_wait_refuses_the_observation_unread() {
    for owed in [false, true] {
        let guarded = guarded();
        bind(&guarded).await;
        if !owed {
            fresh_observe(&guarded.rig).await;
        }
        let (held, holding) = guarded.hold_next_read();
        let own = async {
            if owed {
                let read = guarded.rig.source.lock().await.verify_device();
                read.expect("an owed read").await.unwrap();
                true
            } else {
                guarded.observes_unscoped().await
            }
        };
        tokio::pin!(own);
        tokio::select! {
            _ = &mut own => panic!("the held observation completed"),
            () = holding.notified() => {}
        }
        let request = guarded.rig.request(observe_state(8));
        tokio::pin!(request);
        tokio::select! {
            reply = &mut request => panic!("answered while the read is held: {reply}"),
            () = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        let opened = guarded.rig.port.state.lock().unwrap().opened;
        let delegation = guarded.rig.reader.delegate_fan_stop();
        let ((), read, reply, lease) =
            tokio::join!(async { guarded.release(&held) }, own, request, delegation);
        assert!(read, "the held observation read");
        assert_eq!(reply["success"], false, "{reply}");
        assert_eq!(guarded.rig.port.state.lock().unwrap().opened, opened);
        drop(lease.expect("a delegation"));
        guarded.rig.stop().await;
    }
}

/// A maintenance read owed that cannot start, because the owner's capture
/// refuses it or a write left the reader fenced, bounds the next one as a
/// read that started: the capture is taken once per bound, not at every
/// pass, and the read is owed again once the bound has passed.
#[tokio::test]
async fn a_maintenance_read_that_cannot_start_is_bounded() {
    type Case = (&'static str, fn(&Guarded));
    let cases: [Case; 3] = [
        ("competing controller", |g| {
            g.rig.custody.controller.store(true, Ordering::Release)
        }),
        ("capture refused", |g| {
            g.rig.custody.fresh_refuse.store(true, Ordering::Release)
        }),
        ("read custody not live", |g| {
            g.rig.custody.live.store(false, Ordering::Release)
        }),
    ];
    for (name, refuse) in cases {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        arm(&guarded).await;
        guarded.maintain().await;
        refuse(&guarded);
        guarded.bounded_without_starting(name).await;
        guarded.rig.stop().await;
    }

    // A write whose activation is in doubt fences the reader; automatic
    // Stop is armed again over it.
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    arm(&guarded).await;
    guarded.maintain().await;
    guarded
        .rig
        .custody
        .activation_refusal
        .store(2, Ordering::Release);
    let reply = guarded.rig.set(1, value(2, 1)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    let reply = guarded.rig.request(json!({"operation": "resumeAutomaticFanStop", "version": 94, "requestId": "aaaaaaaa-bbbb-cccc-dddd-000000000091"})).await;
    assert_eq!(reply["result"]["status"], 0, "{reply}");
    assert_eq!(guarded.fan_stop().await["automationState"], 1, "armed");
    guarded.bounded_without_starting("fenced").await;
    guarded.rig.stop().await;
}

/// A Stop entry reading that finds the pair out of the Stop's scope drops
/// the kept class, as an observation's does, though it sends no setter.
#[tokio::test]
async fn an_entry_reading_out_of_scope_drops_the_kept_class() {
    let guarded = guarded();
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    assert_eq!(guarded.kept(), Some(power::USB_C));
    guarded.rig.port.state.lock().unwrap().selectors = [2; 2];
    let reply = guarded.stop(1).await;
    assert_ne!(reply["status"], 1, "refused: {reply}");
    assert_eq!(guarded.starts(), 0);
    assert_eq!(guarded.kept(), None);
    guarded.rig.stop().await;
}

/// The maintenance pass never reads while the reader is fenced or
/// delegated, nor where no Stop could be admitted.
#[tokio::test]
async fn the_maintenance_pass_never_reads_while_fenced_or_delegated() {
    type Case = (&'static str, fn(&Guarded));
    let cases: [Case; 3] = [
        ("fenced", |g| g.hold().set(StartupDisposition::Unresolved)),
        ("no evidence", |g| g.hold().set_evident(false)),
        ("battery", |g| {
            g.rig.port.state.lock().unwrap().windows_on_battery = Some(Some(true))
        }),
    ];
    for (name, gate) in cases {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        arm(&guarded).await;
        guarded.age(OWED);
        gate(&guarded);
        guarded.reads_nothing(name).await;
        guarded.rig.stop().await;
    }

    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    arm(&guarded).await;
    let lease = guarded
        .rig
        .reader
        .delegate_fan_stop()
        .await
        .expect("a delegation");
    guarded.age(OWED);
    guarded.reads_nothing("delegated").await;
    drop(lease);
    guarded.rig.stop().await;
}

/// A status read in low power, past its write capture's refusal, shows the
/// owner's saved settings and automation but offers no Stop, though the
/// controller's own status could (the owner's `canStop` was true before),
/// and another pair's view of it stays redacted.
#[tokio::test]
async fn a_status_in_low_power_shows_the_saved_settings_and_offers_no_stop() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT;
    // The capture the suspend leaves `Ok` and unauthorizing, and, where the
    // storage-only capture exists, the one it refuses outright.
    for scoped in [
        false,
        #[cfg(feature = "service-profile-triggers-v1")]
        true,
    ] {
        let guarded = guarded();
        bind(&guarded).await;
        arm(&guarded).await;
        fresh_observe(&guarded.rig).await;
        assert_eq!(guarded.can_stop().await, true, "{scoped}");
        guarded
            .rig
            .custody
            .scoped_fresh
            .store(scoped, Ordering::Release);
        // PBT_APMSUSPEND.
        guarded
            .rig
            .custody
            .lifecycle
            .ingress(SERVICE_CONTROL_POWEREVENT, 4);
        // Whatever the controller itself published: the pair's `canStop` is
        // decided by the projection, and none is decided here.
        let mut published = guarded.hold().status().expect("the controller published");
        published.can_stop = true;
        guarded.hold().publish(published);
        let status = guarded.fan_stop().await;
        assert_eq!(status["settings"]["automaticEnabled"], true, "{scoped}");
        assert_eq!(status["canStop"], false, "{scoped}");
        let get = json!({"operation": "getStatus", "version": 94, "requestId": "aaaaaaaa-bbbb-cccc-dddd-000000000099"});
        let other = guarded.rig.request_as(get, USER, OTHER).await;
        let other = &other["status"]["fanStopStatus"];
        assert_eq!(other["settings"]["automaticEnabled"], false, "{scoped}");
        assert_eq!(other["canStop"], false, "{scoped}");
        guarded.rig.stop().await;
    }
}
