//! `canStop` past the status's own retention of the thermal read: the
//! reader's kept supply class is the projection's scope evidence, dropped
//! by a pair out of scope, a write that may change the pair and a
//! delegation, and the Fan Stop maintenance pass keeps it fresh on the
//! read lane while a status subscriber exists or the console owner's
//! automatic Stop is armed.
use super::*;
use crate::installed::readiness::mailbox_read::RETENTION_WINDOW;

const SAVED: &str = "Fan Stop settings saved.";

/// Enables automatic Stop for the caller, which arms it.
async fn arm(guarded: &Guarded) {
    let reply = guarded
        .rig
        .request(json!({"operation": "setFanStopSettings", "version": 91, "requestId": "aaaaaaaa-bbbb-cccc-dddd-000000000090", "settings": {"automaticEnabled": true, "endMode": 1, "secondsBelowLimits": 3}}))
        .await;
    assert_eq!(reply["result"], json!({"status": 0, "message": SAVED}));
    let status = guarded.fan_stop().await;
    assert_eq!(status["automationState"], 1, "armed");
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

    /// One maintenance pass that, since `before` (`traffic`), made the
    /// supply read on the reader that was already observing: getters only,
    /// one 07/8C among them, no fan speed query (no live reading), and a
    /// fresh USB-C class kept.
    async fn refreshes(&self, subscribed: bool) {
        let worker = self.rig.reader.read_worker_for_tests();
        let (sends, reads, sent) = self.traffic();
        self.maintain_for(subscribed).await;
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
    async fn reads_nothing(&self, subscribed: bool, name: &str) {
        let before = self.traffic();
        let maintained = self
            .rig
            .runtime
            .maintain_fan_stop(&self.mailbox, subscribed)
            .await
            .unwrap();
        assert!(!maintained.observe, "{name}");
        self.maintain_for(subscribed).await;
        assert_eq!(self.traffic(), before, "{name}");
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

/// A status that still carries a preset must agree: a Performance pair an
/// observation published without a query (within the interval) projects no
/// Stop over a kept USB-C class. The next due query reads the pair out of
/// scope and drops the class, so its status expiring projects none either.
#[tokio::test]
async fn a_published_preset_out_of_scope_projects_no_stop() {
    let guarded = guarded();
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    assert_eq!(guarded.can_stop().await, true);
    let sends = guarded.supply_sends();
    guarded.rig.port.state.lock().unwrap().selectors = [2; 2];
    assert!(guarded.observes().await);
    assert_eq!(guarded.supply_sends(), sends, "not due");
    assert_eq!(guarded.status().await.confirmed_preset(), Some(2));
    assert_eq!(guarded.kept(), Some(power::USB_C));
    assert_eq!(guarded.can_stop().await, false);

    guarded.age_supply(INTERVAL);
    assert!(guarded.observes().await);
    assert_eq!(guarded.supply_sends(), sends, "nothing sent out of scope");
    assert_eq!(guarded.kept(), None);
    guarded.rig.reader.expire_for_tests();
    assert_eq!(guarded.can_stop().await, false);
    guarded.rig.stop().await;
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

/// The maintenance pass reads the supply for a status subscriber, at most
/// once per `INTERVAL`, on the reader that was already observing, with no
/// live reading. With no subscriber and automatic Stop off it reads
/// nothing, however old the class.
#[tokio::test]
async fn the_maintenance_pass_refreshes_the_supply_for_a_subscriber() {
    let guarded = guarded();
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    guarded.age_supply(INTERVAL);
    guarded.reads_nothing(false, "no consumer").await;
    for _ in 0..2 {
        guarded.refreshes(true).await;
        guarded.reads_nothing(true, "just read").await;
        guarded.age_supply(INTERVAL - Duration::from_secs(1));
        guarded.reads_nothing(true, "within the interval").await;
        guarded.age_supply(Duration::from_secs(1));
    }
    guarded.age_supply(MAXIMUM_AGE);
    guarded.reads_nothing(false, "no consumer").await;
    assert_eq!(guarded.kept(), None);
    assert!(guarded.client.calls().is_empty());
    guarded.rig.stop().await;
}

/// The maintenance pass reads the supply while the console owner's
/// automatic Stop is armed, with no subscriber; once a boundary pauses it,
/// it reads nothing again. The class it keeps reaches the power boundary
/// once, at the next pass: a stronger adapter pauses automatic Stop.
#[tokio::test]
async fn the_maintenance_pass_refreshes_the_supply_while_automatic_stop_is_armed() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    arm(&guarded).await;
    guarded.maintain().await;
    guarded.age_supply(INTERVAL);
    guarded.refreshes(false).await;
    guarded.reads_nothing(false, "within the interval").await;
    // An explicit Auto pauses it (ManualAuto).
    guarded.rig.request(mode(3, 0)).await;
    assert_eq!(guarded.fan_stop().await["automationState"], 2);
    guarded.age_supply(INTERVAL);
    guarded.reads_nothing(false, "paused").await;
    guarded.rig.stop().await;

    // The power boundary sees the class the pass's own read keeps.
    let guarded = self::guarded();
    fresh_observe(&guarded.rig).await;
    arm(&guarded).await;
    guarded.maintain().await;
    guarded.adapter(FULL);
    guarded.age_supply(INTERVAL);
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

/// The maintenance pass never reads while the reader is fenced or
/// delegated, subscriber or not, nor where no Stop could be admitted.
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
        guarded.age_supply(INTERVAL);
        gate(&guarded);
        guarded.reads_nothing(true, name).await;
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
    guarded.age_supply(INTERVAL);
    guarded.reads_nothing(true, "delegated").await;
    drop(lease);
    guarded.rig.stop().await;
}
