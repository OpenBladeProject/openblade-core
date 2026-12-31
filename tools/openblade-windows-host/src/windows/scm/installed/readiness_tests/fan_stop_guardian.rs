//! An owned Fan Stop through the real framed dispatcher and the real mailbox
//! reader, over the scripted guardian client (`fan_stop_client::fake`): the
//! hardware delegation, the fence on ambiguity, the status, and every path
//! that returns the fans to Auto. The device is the in-memory fixture port;
//! no guardian process, pipe, store, HID device or SCM is reached.
use super::*;
use crate::discovery::performance::ObservedPerformance;
use crate::installed::readiness::fan_stop_startup::GUARDIAN_BLOCKED;
use crate::installed::readiness::mailbox_read::fan_stop_supply::{INTERVAL, MAXIMUM_AGE, Power};
use crate::installed::readiness::thermal_mutation::{
    FanStopContinuity, FanStopRequest, is_fatal_admission,
};
use crate::service_status::{StatusRequest, fan_stop::RECOVERY};
use openblade_domain::fan_stop::{EndReason, eligibility::power, reservation::StartupDisposition};
use openblade_windows_host::fan_stop_client::{
    Continuation, GuardianClient, OperationId, Submission,
    fake::{Call, Client},
};

const STOPPED: &str = "Guardian Stop independently confirmed.";
const RETURNED: &str = "Firmware Auto, durable cleanup and native release confirmed.";
const EXPIRED: &str = "The independent fan-stop Auto cleanup budget expired; retained ownership or recovery state requires attention.";
/// The adapter levels a 07/8C query reads as a limited (USB-C) and a full
/// adapter, against the fixture's recommended level 15.
const LIMITED: u8 = 10;
const FULL: u8 = 15;
/// A port fault, given the index of the next 07/8C read.
type Fault = fn(&mut crate::discovery::performance::mutation_fixture::State, usize);

/// Managed's reply to a Stop its entry admission refuses.
fn refused_reply() -> Value {
    json!({"status": 2, "message": "Fresh device, controller, power, session and thermal admission is required."})
}

/// Managed's reply when its entry admission read throws (`FanStopController.cs`
/// 535-537): the entry job brought back no pair.
fn unobserved_reply() -> Value {
    json!({"status": 2, "message": "Guardian safety admission could not be observed."})
}

/// Windows power as the rig's custody reads it, for the reader's Fan Stop
/// supply query (`NativePower` in production).
struct CustodyPower(Arc<Custody>);

impl Power for CustodyPower {
    fn on_battery(&self) -> Option<bool> {
        Fresh::on_battery(self.0.as_ref())
    }
    fn generation(&self) -> Option<u64> {
        Fresh::power_generation(self.0.as_ref())
    }
}

/// A framed rig with the guardian controller composed over the scripted
/// client, on a Balanced device whose adapter is limited, with the reader's
/// supply query reading Windows power from the rig's custody.
pub(super) struct Guarded {
    pub(super) rig: Rig,
    client: Arc<Client>,
    continuity: Arc<FanStopContinuity>,
    ended: Arc<AtomicBool>,
    mailbox: MailboxSource,
}

/// The guardian controller, composed over the scripted client on `rig`.
pub(super) fn compose(
    rig: &Rig,
) -> (
    Arc<Client>,
    Arc<FanStopContinuity>,
    Arc<AtomicBool>,
    MailboxSource,
) {
    let client = Arc::new(Client::default());
    let ended = Arc::new(AtomicBool::new(false));
    let flag = ended.clone();
    let continuity = Arc::new(FanStopContinuity::new(move || flag.load(Ordering::Acquire)));
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    let next = Rc::new(std::cell::Cell::new(0u8));
    assert!(rig.runtime.compose_fan_stop(
        client.clone(),
        &mailbox,
        continuity.clone(),
        move || {
            next.set(next.get() + 1);
            OperationId::parse(&format!(
                "0f8fad5b-d9cb-469f-a165-7086772895{:02x}",
                next.get()
            ))
            .unwrap()
        }
    ));
    (client, continuity, ended, mailbox)
}

pub(super) fn guarded() -> Guarded {
    let files = MemoryFiles::default();
    files.profiles(1);
    guarded_over(files)
}

/// `guarded` over `files` as they are, as a restarted Service finds them.
fn guarded_over(files: MemoryFiles) -> Guarded {
    let rig = Rig::new(files);
    {
        let mut state = rig.port.state.lock().unwrap();
        state.actual = LIMITED;
        state.selectors = [0; 2];
        state.fans = [0; 2];
    }
    assert!(
        rig.reader
            .fan_stop_supply()
            .power_for_tests(Arc::new(CustodyPower(rig.custody.clone())))
    );
    let (client, continuity, ended, mailbox) = compose(&rig);
    Guarded {
        rig,
        client,
        continuity,
        ended,
        mailbox,
    }
}

fn mode(n: u8, mode: i32) -> Value {
    json!({"operation": "setFanStopMode", "version": 95, "requestId": format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}"), "mode": mode})
}

impl Guarded {
    /// The class the reader's supply query keeps for `canStop`, at the
    /// current Windows power generation.
    fn kept(&self) -> Option<i32> {
        let generation = Fresh::power_generation(self.rig.custody.as_ref()).unwrap();
        self.rig
            .reader
            .fan_stop_supply()
            .class(generation, tokio::time::Instant::now())
    }

    /// The supply queries the reader's observation jobs have sent.
    fn supply_sends(&self) -> u64 {
        self.rig.reader.fan_stop_supply().sends_for_tests()
    }

    /// Ages the kept class and the last supply query by `by`.
    fn age_supply(&self, by: Duration) {
        self.rig.reader.fan_stop_supply().age_for_tests(by);
    }

    /// Ends a failed supply query's back-off.
    fn end_supply_backoff(&self) {
        self.rig.reader.fan_stop_supply().end_backoff_for_tests();
    }

    /// The `canStop` a status projects for the pair a request bound.
    async fn can_stop(&self) -> Value {
        self.fan_stop().await["canStop"].clone()
    }

    fn hold(&self) -> crate::installed::readiness::fan_stop_startup::Startup {
        self.rig.reader.fan_stop_startup().clone()
    }

    fn count(&self, matches: impl Fn(&Call) -> bool) -> usize {
        self.client.count(matches)
    }

    fn autos(&self) -> usize {
        self.count(|call| matches!(call, Call::RequestAuto(_)))
    }

    fn starts(&self) -> usize {
        self.count(|call| matches!(call, Call::Start(..)))
    }

    /// A Stop request whose owner confirms stopped fans once it is started.
    async fn stop(&self, n: u8) -> Value {
        let starts = self.starts();
        let request = self.rig.request(mode(n, 1));
        tokio::pin!(request);
        let mut confirmed = false;
        loop {
            tokio::select! {
                biased;
                reply = &mut request => return reply["result"].clone(),
                () = tokio::task::yield_now(), if !confirmed => {
                    if self.starts() > starts {
                        self.client.stopped(power::USB_C);
                        confirmed = true;
                    }
                }
            }
        }
    }

    async fn fan_stop(&self) -> Value {
        self.rig.get().await["status"]["fanStopStatus"].clone()
    }

    async fn maintain(&self) {
        let pass = self.rig.source.lock().await.maintain_fan_stop();
        pass.expect("a maintenance pass").await.unwrap();
    }

    /// One observation through the source's own entry point, created for an
    /// ObserveState with no live readings as readiness creates it: whether
    /// it read the device.
    async fn observes(&self) -> bool {
        let request: StatusRequest = serde_json::from_value(json!({"operation":"observeState","version":95,"requestId":"eeeeeeee-bbbb-cccc-dddd-000000000002","includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0})).unwrap();
        let mut source = self.rig.source.lock().await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let observation =
            request.scope_observe_state(|| source.observe_performance(USER, deadline));
        drop(source);
        observation.await.unwrap().is_some()
    }

    /// One observation created outside any ObserveState, as the convergence
    /// loop's periodic read is (`GuardedStatus::reconcile_lifecycle`):
    /// whether it read the device.
    async fn observes_unscoped(&self) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let observation = self
            .rig
            .source
            .lock()
            .await
            .observe_performance(USER, deadline);
        observation.await.unwrap().is_some()
    }

    fn mailbox_exchanges(&self) -> usize {
        self.rig.port.state.lock().unwrap().sent.len()
    }

    /// The level the next 07/8C query reads as the adapter's actual power.
    fn adapter(&self, actual: u8) {
        self.levels((actual, 15));
    }

    /// The (actual, recommended) levels the next 07/8C query reads: a
    /// recommended level of 0 classifies nothing (unknown external power),
    /// where an actual level of 0 would also put the rig's Windows on
    /// battery.
    fn levels(&self, (actual, recommended): (u8, u8)) {
        let mut s = self.rig.port.state.lock().unwrap();
        s.actual = actual;
        s.recommended = recommended;
    }

    /// One entry reading under the rig's custody, by `budget` from now:
    /// the pair and the supply it read.
    async fn entry(
        &self,
        budget: Duration,
    ) -> io::Result<Option<(ObservedPerformance, Option<i32>)>> {
        let fresh: Arc<dyn Fresh> = self.rig.custody.clone();
        let reading = self
            .rig
            .runtime
            .fan_stop_entry(
                &self.rig.reader,
                fresh,
                tokio::time::Instant::now() + budget,
            )
            .await?;
        Ok(reading.map(|reading| (reading.performance, reading.supply)))
    }

    /// The status a request observes before it takes the gate.
    async fn status(&self) -> Snapshot {
        let publications = self.rig.source.lock().await.publications().unwrap();
        publications.borrow().active.clone()
    }

    fn power_reads(&self) -> usize {
        self.rig.port.state.lock().unwrap().power_reads
    }

    /// The 07/8C queries and the requests sent so far.
    fn since(&self) -> (usize, usize) {
        (self.power_reads(), self.mailbox_exchanges())
    }

    /// Since `since` returned `(reads, sent)`: one 07/8C query, and every
    /// other request a getter, so nothing was written.
    fn queried_once(&self, reads: usize, sent: usize) {
        let s = self.rig.port.state.lock().unwrap();
        assert_eq!(s.power_reads, reads + 1);
        let since = &s.sent[sent..];
        assert!(
            since.iter().all(|(_, command, ..)| command & 0x80 != 0),
            "{since:?}"
        );
        let queries = since
            .iter()
            .filter(|(class, command, ..)| (*class, *command) == (7, 0x8c))
            .count();
        assert_eq!(queries, 1, "{since:?}");
    }
}

/// Before any Stop the controller publishes what the next request could do:
/// Inactive, with `canStop` for the pair whose status it is, and the
/// capability. Nothing is delegated and nothing pauses.
#[tokio::test]
async fn an_available_guardian_publishes_inactive_and_the_next_stop() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    // A request binds this pair's projection; with nothing owned an Auto
    // is a stored no-op.
    assert_eq!(
        guarded.rig.request(mode(9, 0)).await["result"],
        json!({"status": 0, "message": "No guardian ownership needs Auto handback."})
    );
    let observed = fresh_observe(&guarded.rig).await;
    let status = &observed["status"];
    let fan_stop = &status["fanStopStatus"];
    assert_eq!(fan_stop["state"], 1, "{fan_stop}");
    assert_eq!(fan_stop["unavailableReason"], 0);
    assert_eq!(fan_stop["canStop"], true, "{status}");
    assert_eq!(fan_stop["canReturnToAutomatic"], false);
    assert_eq!(fan_stop["message"], Value::Null);
    assert_eq!(status["capabilities"]["supportsFanStop"], true);
    assert!(!guarded.hold().blocks());
    assert_eq!(guarded.rig.reader.laptop_control_pause(), None);

    // On an adapter the next supply query reads as unknown external power,
    // or as a full adapter, the status projects no Stop, and the Stop
    // request, which reads the adapter afresh, is refused.
    for (levels, class) in [
        ((LIMITED, 0), power::EXTERNAL_UNKNOWN),
        ((FULL, 15), power::PLUGGED_IN),
    ] {
        guarded.levels(levels);
        guarded.age_supply(INTERVAL);
        let observed = fresh_observe(&guarded.rig).await;
        assert_eq!(guarded.kept(), Some(class), "{levels:?}");
        let fan_stop = &observed["status"]["fanStopStatus"];
        assert_eq!(fan_stop["canStop"], false, "{fan_stop}");
    }
    let refused = guarded.rig.request(mode(1, 1)).await["result"].clone();
    assert_eq!(refused, refused_reply());
    assert!(guarded.client.calls().is_empty());
    assert!(!guarded.hold().blocks());
    guarded.rig.stop().await;
}

/// A Stop reads the adapter afresh (managed `ResolveCurrentPowerSourceAsync`)
/// with one 07/8C query and no other exchange beyond the request's own
/// observation, and enters on its USB-C class whatever class the reader's
/// supply query kept for `canStop`, even when that class projects a Stop; a
/// full adapter or Windows battery refuses it. The entry query records no
/// class there, nor does its job drop the kept one, as a write would; the
/// delegation of an admitted Stop drops it.
#[tokio::test]
async fn a_stop_enters_on_a_fresh_adapter_reading_not_the_class_kept_for_can_stop() {
    for (kept, actual, admitted) in [
        // The kept class projects no Stop; the fresh read admits it.
        ((FULL, 15), LIMITED, true),
        ((LIMITED, 0), LIMITED, true),
        // The kept USB-C projects a Stop, and the request still reads.
        ((LIMITED, 15), LIMITED, true),
        ((LIMITED, 15), FULL, false),
    ] {
        let guarded = guarded();
        guarded.levels(kept);
        fresh_observe(&guarded.rig).await;
        let stale = guarded.kept().expect("a kept class");
        assert_eq!(stale == power::USB_C, kept == (LIMITED, 15), "{kept:?}");
        guarded.adapter(actual);
        let (reads, sent) = guarded.since();
        let reply = if admitted {
            guarded.stop(1).await
        } else {
            guarded.rig.request(mode(1, 1)).await["result"].clone()
        };
        if admitted {
            assert_eq!(reply, json!({"status": 1, "message": STOPPED}), "{stale}");
            assert_eq!(guarded.starts(), 1);
        } else {
            assert_eq!(reply, refused_reply(), "{stale}");
            assert!(guarded.client.calls().is_empty());
        }
        guarded.queried_once(reads, sent);
        assert_eq!(
            guarded.kept(),
            (!admitted).then_some(stale),
            "the query records nothing"
        );
        guarded.rig.stop().await;
    }

    // Windows battery or unknown power refuses the Stop whatever the
    // device reads, so nothing is read.
    for windows in [Some(true), None] {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        guarded.rig.port.state.lock().unwrap().windows_on_battery = Some(windows);
        let exchanges = guarded.mailbox_exchanges();
        assert_eq!(
            guarded.rig.request(mode(1, 1)).await["result"],
            refused_reply(),
            "{windows:?}"
        );
        assert_eq!(guarded.mailbox_exchanges(), exchanges, "{windows:?}");
        assert!(guarded.client.calls().is_empty());
        guarded.rig.stop().await;
    }
}

/// A query whose reply is not read, or that classifies nothing, refuses the
/// Stop with managed's reply: nothing is dispatched or delegated, the query
/// is not sent again, and nothing is recorded or fenced. The next Stop reads
/// afresh and enters.
#[tokio::test]
async fn an_adapter_query_that_fails_refuses_the_stop_without_a_retry() {
    let faults: [(&str, Fault); 4] = [
        ("timeout", |s, next| s.power_timeout = Some(next)),
        ("malformed", |s, _| {
            // The checksum (report byte 88).
            s.power_edit = Some(Arc::new(|frame: &mut [u8; 91]| frame[89] ^= 0xff));
        }),
        // A correlated FAILED reply classifies nothing.
        ("rejected", |s, _| s.power_status = 3),
        // Past the 6 s the lane gives the entry job (`RECIPE_BUDGET`), within
        // the request's deadline (6 s, or 11 s with profile triggers).
        ("late", |s, next| {
            s.power_stall = Some((next, Duration::from_secs(7)));
        }),
    ];
    for (name, fault) in faults {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        let (reads, sent) = guarded.since();
        fault(&mut guarded.rig.port.state.lock().unwrap(), reads + 1);
        assert_eq!(
            guarded.rig.request(mode(1, 1)).await["result"],
            refused_reply(),
            "{name}"
        );
        guarded.queried_once(reads, sent);
        assert!(guarded.client.calls().is_empty(), "{name}");
        let hold = guarded.hold();
        assert!(!hold.blocks() && !hold.fenced(), "{name}");
        assert_eq!(guarded.kept(), Some(power::USB_C), "{name}");

        {
            let mut s = guarded.rig.port.state.lock().unwrap();
            s.power_timeout = None;
            s.power_edit = None;
            s.power_status = 0;
            s.power_stall = None;
        }
        fresh_observe(&guarded.rig).await;
        assert_eq!(
            guarded.stop(2).await,
            json!({"status": 1, "message": STOPPED}),
            "{name}"
        );
        guarded.rig.stop().await;
    }
}

/// The query runs under the request's deadline: a reply that takes most of
/// it is still read.
#[tokio::test]
async fn an_adapter_query_may_take_what_the_request_deadline_leaves() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let (reads, sent) = guarded.since();
    guarded.rig.port.state.lock().unwrap().power_stall = Some((reads + 1, Duration::from_secs(4)));
    assert_eq!(
        guarded.stop(1).await,
        json!({"status": 1, "message": STOPPED})
    );
    guarded.queried_once(reads, sent);
    guarded.rig.stop().await;
}

/// A request binds the pair's `canStop` projection; with nothing owned an
/// Auto is a stored no-op.
async fn bind(guarded: &Guarded) {
    assert_eq!(
        guarded.rig.request(mode(9, 0)).await["result"],
        json!({"status": 0, "message": "No guardian ownership needs Auto handback."})
    );
}

/// The `canStop` supply rides the reader's own observation job, the read
/// lane: one 07/8C getter after the thermal read, on the read worker that
/// was already observing, which is never stopped or replaced for it, and at
/// most once per `INTERVAL` whatever the observation cadence. Its fresh
/// USB-C class projects a Stop with no write step behind it.
#[tokio::test]
async fn the_can_stop_supply_rides_the_read_job_and_the_reader_keeps_observing() {
    let guarded = guarded();
    let worker = guarded.rig.reader.read_worker_for_tests();
    bind(&guarded).await;
    let observed = fresh_observe(&guarded.rig).await;
    assert_eq!(observed["status"]["fanStopStatus"]["canStop"], true);
    assert_eq!(guarded.kept(), Some(power::USB_C));
    let sends = guarded.supply_sends();
    assert!(sends > 0);
    assert_eq!(guarded.power_reads() as u64, sends);
    for round in 1..=3 {
        // Within the interval the job carries no query.
        assert!(guarded.observes().await);
        assert_eq!(guarded.supply_sends(), sends + round - 1, "{round}");
        guarded.age_supply(INTERVAL);
        let (reads, sent) = guarded.since();
        assert!(guarded.observes().await);
        guarded.queried_once(reads, sent);
        assert_eq!(guarded.supply_sends(), sends + round, "{round}");
        assert_eq!(guarded.kept(), Some(power::USB_C), "{round}");
        assert!(
            worker.same_for_tests(&guarded.rig.reader.read_worker_for_tests()),
            "{round}"
        );
    }
    let writes = guarded.rig.port.state.lock().unwrap().writes;
    assert_eq!(writes, 0, "no write step ran");
    assert_eq!(guarded.can_stop().await, true);
    guarded.rig.stop().await;
}

/// No 07/8C goes out where no Stop could be admitted: without Fan Stop
/// evidence or an available guardian backend, while the Service ends, on
/// Windows battery or unknown power, for a pair that is not Balanced, and
/// while the reader is delegated or fenced. The reader still observes
/// wherever it is not blocked.
#[tokio::test]
async fn no_supply_query_is_sent_where_no_stop_could_be_admitted() {
    // The control: the same rig sends one.
    let control = guarded();
    control.rig.get().await;
    assert!(control.observes().await);
    assert_eq!((control.supply_sends(), control.power_reads()), (1, 1));
    control.rig.stop().await;

    // (name, the gate, whether the reader still observes).
    type Case = (&'static str, fn(&Guarded), bool);
    let cases: [Case; 7] = [
        ("no evidence", |g| g.hold().set_evident(false), true),
        (
            "no backend",
            |g| {
                g.client.set_availability(
                    openblade_windows_host::fan_stop_client::Availability::GUARDIAN_UNAVAILABLE,
                )
            },
            true,
        ),
        ("ending", |g| g.ended.store(true, Ordering::Release), true),
        (
            "battery",
            |g| g.rig.port.state.lock().unwrap().windows_on_battery = Some(Some(true)),
            true,
        ),
        (
            "unknown",
            |g| g.rig.port.state.lock().unwrap().windows_on_battery = Some(None),
            true,
        ),
        (
            "performance",
            |g| g.rig.port.state.lock().unwrap().selectors = [2; 2],
            true,
        ),
        (
            "fenced",
            |g| g.hold().set(StartupDisposition::Unresolved),
            false,
        ),
    ];
    for (name, gate, observes) in cases {
        let guarded = guarded();
        guarded.rig.get().await;
        for _ in 0..2 {
            // A status recomputes the evidence, so the gate is applied again
            // before each observation.
            gate(&guarded);
            assert_eq!(guarded.observes().await, observes, "{name}");
            guarded.age_supply(INTERVAL);
        }
        assert_eq!(
            (guarded.supply_sends(), guarded.power_reads()),
            (0, 0),
            "{name}"
        );
        assert_eq!(guarded.kept(), None, "{name}");
        guarded.rig.stop().await;
    }

    // Delegated: the reader refuses the job before any query.
    let guarded = guarded();
    guarded.rig.get().await;
    let lease = guarded
        .rig
        .reader
        .delegate_fan_stop()
        .await
        .expect("a delegation");
    assert!(!guarded.observes().await);
    assert_eq!((guarded.supply_sends(), guarded.power_reads()), (0, 0));
    drop(lease);
    guarded.rig.stop().await;
}

/// A status refresh that misses its budget keeps showing clients the host and
/// the Fan Stop status it last observed, the offer of a Stop included, and is
/// no Fan Stop evidence itself: it admits no supply query and no Stop.
#[tokio::test]
async fn a_late_status_refresh_shows_the_host_and_admits_no_stop() {
    const HOST: &str = "Matched RZ09-0581 host (matching control HID metadata).";
    let guarded = guarded();
    let host = |reply: &Value| {
        let message = reply["status"]["message"].as_str().unwrap();
        (
            message.contains(HOST),
            reply["status"]["firmwareCompatibility"].clone(),
        )
    };
    let shown = guarded.rig.get().await;
    assert_eq!(host(&shown), (true, json!(1)));
    bind(&guarded).await;
    assert!(guarded.observes().await);
    assert!(guarded.hold().evident());
    assert_eq!(guarded.supply_sends(), 1);
    let shown = guarded.rig.get().await;
    assert_eq!(shown["status"]["fanStopStatus"]["canStop"], true);

    guarded
        .rig
        .metadata
        .fetch_or(OBSERVER_EXPIRES, Ordering::AcqRel);
    let late = guarded.rig.get().await;
    assert_eq!(host(&late), (true, json!(1)));
    assert_eq!(late["status"]["writesBlocked"], true);
    assert_eq!(
        late["status"]["fanStopStatus"],
        shown["status"]["fanStopStatus"]
    );
    assert_eq!(late["status"]["fanStopStatus"]["canStop"], true);
    assert!(!guarded.hold().evident());
    let decided = {
        let source = guarded.rig.source.lock().await;
        let publication = source.publications().unwrap().borrow().clone();
        serde_json::to_value(&publication.active).unwrap()
    };
    assert_eq!(decided["fanStopStatus"]["canStop"], false);
    // The offer follows everything else a Stop needs now.
    guarded.rig.port.state.lock().unwrap().windows_on_battery = Some(None);
    let unpowered = guarded.rig.get().await;
    assert_eq!(unpowered["status"]["fanStopStatus"]["canStop"], false);
    guarded.rig.port.state.lock().unwrap().windows_on_battery = None;
    guarded.age_supply(INTERVAL);
    guarded.observes().await;
    assert_eq!(guarded.supply_sends(), 1);
    let reply = guarded.rig.request(mode(1, 1)).await;
    assert_eq!(
        reply["result"]["message"], "Fan stop has no reviewed evidence for this device.",
        "{reply}"
    );
    assert_eq!(guarded.starts(), 0);
    assert_eq!(guarded.rig.port.state.lock().unwrap().writes, 0);
    guarded.rig.stop().await;
}

/// A supply query that is not read clears the kept class, so `canStop` is
/// false, and is not sent again within the shared back-off, however often
/// the reader observes; the thermal reading beside it still publishes.
/// Once the back-off ends the next job reads it again.
#[tokio::test]
async fn a_supply_query_that_is_not_read_backs_off_and_projects_no_stop() {
    let faults: [(&str, Fault); 2] = [
        ("timeout", |s, next| s.power_timeout = Some(next)),
        ("malformed", |s, _| {
            // The checksum (report byte 88).
            s.power_edit = Some(Arc::new(|frame: &mut [u8; 91]| frame[89] ^= 0xff));
        }),
    ];
    for (name, fault) in faults {
        let guarded = guarded();
        bind(&guarded).await;
        fresh_observe(&guarded.rig).await;
        assert_eq!(guarded.can_stop().await, true, "{name}");
        let sends = guarded.supply_sends();
        let next = guarded.power_reads() + 1;
        fault(&mut guarded.rig.port.state.lock().unwrap(), next);
        guarded.age_supply(INTERVAL);
        let (reads, sent) = guarded.since();
        assert!(guarded.observes().await, "{name}");
        guarded.queried_once(reads, sent);
        assert_eq!(guarded.supply_sends(), sends + 1, "{name}");
        assert_eq!(guarded.kept(), None, "{name}");
        assert_eq!(guarded.can_stop().await, false, "{name}");
        {
            let mut s = guarded.rig.port.state.lock().unwrap();
            s.power_timeout = None;
            s.power_edit = None;
        }
        for _ in 0..3 {
            guarded.age_supply(INTERVAL);
            assert!(guarded.observes().await, "{name}");
        }
        assert_eq!(guarded.supply_sends(), sends + 1, "{name}: no retry");
        assert_eq!(guarded.can_stop().await, false, "{name}");
        guarded.end_supply_backoff();
        assert!(guarded.observes().await, "{name}");
        assert_eq!(guarded.supply_sends(), sends + 2, "{name}");
        assert_eq!(guarded.can_stop().await, true, "{name}");
        assert!(guarded.client.calls().is_empty(), "{name}");
        guarded.rig.stop().await;
    }
}

/// A store whose saved configuration is refused refuses every Stop request,
/// so its status projects none, though the supply admits one.
#[tokio::test]
async fn a_refused_store_projects_no_stop() {
    let files = MemoryFiles::default();
    files.put(
        "battery-configuration.commit.json.recovery-required",
        json!({}),
    );
    let guarded = guarded_over(files);
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    assert!(guarded.rig.storage.refused());
    assert_eq!(guarded.kept(), Some(power::USB_C));
    assert_eq!(guarded.can_stop().await, false);
    assert!(guarded.client.calls().is_empty());
    guarded.rig.stop().await;
}

/// A kept USB-C class projects a Stop only while it is younger than
/// `MAXIMUM_AGE` and Windows power is still at the generation it was read
/// at; a projection itself queries nothing. The next query restores it.
#[tokio::test]
async fn a_kept_class_projects_a_stop_only_while_fresh_and_at_its_windows_power() {
    let guarded = guarded();
    bind(&guarded).await;
    fresh_observe(&guarded.rig).await;
    assert_eq!(guarded.can_stop().await, true);

    let sends = guarded.supply_sends();
    guarded.age_supply(MAXIMUM_AGE);
    assert_eq!(guarded.kept(), None);
    assert_eq!(guarded.can_stop().await, false);
    assert_eq!(
        guarded.supply_sends(),
        sends,
        "a projection queries nothing"
    );
    assert!(guarded.observes().await);
    assert_eq!(guarded.can_stop().await, true);

    // A Windows battery sample between the reading and the projection
    // advances the power generation: back on AC the class is not current.
    guarded.rig.port.state.lock().unwrap().windows_on_battery = Some(Some(true));
    assert_eq!(guarded.can_stop().await, false);
    assert_eq!(guarded.kept(), None);
    guarded.rig.port.state.lock().unwrap().windows_on_battery = Some(Some(false));
    assert_eq!(guarded.kept(), None);
    assert_eq!(guarded.can_stop().await, false);
    guarded.age_supply(INTERVAL);
    assert!(guarded.observes().await);
    assert_eq!(guarded.can_stop().await, true);
    guarded.rig.stop().await;
}

/// Only an ObserveState's observation carries the supply query, with or
/// without live readings. One created outside any, as the convergence
/// loop's periodic read is (the reader's only other observation caller),
/// still reads the pair but sends no 07/8C, even when a query is due, and
/// leaves the kept class to age.
#[tokio::test]
async fn only_an_observe_state_observation_carries_the_supply_query() {
    let guarded = guarded();
    guarded.rig.get().await;
    for _ in 0..2 {
        let sent = guarded.mailbox_exchanges();
        assert!(guarded.observes_unscoped().await);
        assert!(guarded.mailbox_exchanges() > sent, "the pair is read");
        guarded.age_supply(INTERVAL);
    }
    assert_eq!((guarded.supply_sends(), guarded.power_reads()), (0, 0));
    assert_eq!(guarded.kept(), None);

    assert!(guarded.observes().await);
    assert_eq!((guarded.supply_sends(), guarded.power_reads()), (1, 1));
    assert_eq!(guarded.kept(), Some(power::USB_C));
    guarded.age_supply(INTERVAL);
    assert!(guarded.observes_unscoped().await);
    assert_eq!((guarded.supply_sends(), guarded.power_reads()), (1, 1));
    assert_eq!(guarded.kept(), Some(power::USB_C), "kept while fresh");
    guarded.rig.stop().await;
}

/// A reply read after Windows left AC keeps no class, but the query was
/// answered: it does not back off, so the next due job on AC reads the
/// adapter again and projects a Stop.
#[tokio::test]
async fn a_windows_change_by_the_reply_keeps_no_class_and_does_not_back_off() {
    for windows in [Some(true), None] {
        let guarded = guarded();
        bind(&guarded).await;
        fresh_observe(&guarded.rig).await;
        assert_eq!(guarded.kept(), Some(power::USB_C), "{windows:?}");
        let sends = guarded.supply_sends();
        {
            let mut s = guarded.rig.port.state.lock().unwrap();
            s.windows_on_battery = Some(Some(false));
            s.change_windows = Some((s.power_reads + 1, windows));
        }
        guarded.age_supply(INTERVAL);
        guarded.observes().await;
        assert_eq!(guarded.supply_sends(), sends + 1, "{windows:?}");
        assert_eq!(guarded.kept(), None, "{windows:?}");

        guarded.rig.port.state.lock().unwrap().windows_on_battery = Some(Some(false));
        guarded.age_supply(INTERVAL);
        assert!(guarded.observes().await, "{windows:?}");
        assert_eq!(
            guarded.supply_sends(),
            sends + 2,
            "{windows:?}: no back-off"
        );
        assert_eq!(guarded.kept(), Some(power::USB_C), "{windows:?}");
        assert_eq!(guarded.can_stop().await, true, "{windows:?}");
        guarded.rig.stop().await;
    }
}

/// A second composition is refused before it publishes or schedules
/// anything, on this runtime or as another controller over the same
/// reader: the first keeps the startup handle and the supply query.
#[tokio::test]
async fn a_second_composition_is_refused_and_changes_nothing() {
    use crate::installed::readiness::thermal_mutation::FanStopService;
    let guarded = guarded();
    // A client whose store is unresolved would fence the shared handle.
    let unresolved = || Arc::new(Client::new(StartupDisposition::Unresolved));
    let operation = || OperationId::parse("0f8fad5b-d9cb-469f-a165-7086772895ff").unwrap();
    assert!(!guarded.rig.runtime.compose_fan_stop(
        unresolved(),
        &guarded.mailbox,
        guarded.continuity.clone(),
        operation,
    ));
    assert!(!guarded.hold().fenced());
    assert!(
        FanStopService::new(
            unresolved(),
            Some(&guarded.rig.reader),
            guarded.hold(),
            guarded.continuity.clone(),
            operation,
            |_| {},
        )
        .is_none()
    );
    assert!(!guarded.hold().fenced());

    guarded.rig.get().await;
    assert!(guarded.observes().await);
    assert_eq!(guarded.supply_sends(), 1);
    guarded.rig.stop().await;
}

/// The entry reading itself is never issued while the hardware is fenced or
/// delegated: the reader's own refusal holds the delegation, and the
/// recovery fence holds the reading before the reader.
#[tokio::test]
async fn the_entry_reading_is_never_issued_while_fenced_or_delegated() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    // Without either, one job reads the pair and the adapter.
    let (reads, sent) = guarded.since();
    assert_eq!(
        guarded.entry(Duration::from_secs(2)).await.unwrap(),
        Some((ObservedPerformance::BalancedAutomatic, Some(power::USB_C)))
    );
    guarded.queried_once(reads, sent);

    let lease = guarded
        .rig
        .reader
        .delegate_fan_stop()
        .await
        .expect("a delegation");
    let exchanges = guarded.mailbox_exchanges();
    assert_eq!(guarded.entry(Duration::from_secs(2)).await.unwrap(), None);
    assert_eq!(guarded.mailbox_exchanges(), exchanges);
    drop(lease);

    guarded.hold().set(StartupDisposition::Unresolved);
    let exchanges = guarded.mailbox_exchanges();
    assert_eq!(guarded.entry(Duration::from_secs(2)).await.unwrap(), None);
    assert_eq!(guarded.mailbox_exchanges(), exchanges);
    guarded.rig.stop().await;
}

/// The entry judges the preset the device reports under the gate, not the
/// one the request's status observed before it (managed reads it again,
/// `ServiceControlRuntime.FanStop.cs` 182-186): a pair that is not Balanced
/// refuses the Stop with managed's reply and sends no 07/8C query, and a
/// Balanced pair admits it whatever the status said.
#[tokio::test]
async fn a_stop_is_judged_on_the_preset_the_device_reads_under_the_gate() {
    for (observed, now, admitted) in [
        // The device left Balanced after the status read it.
        ([0, 0], [2, 2], false),
        // It was never Balanced.
        ([2, 2], [2, 2], false),
        // It became Balanced after the status read Performance.
        ([2, 2], [0, 0], true),
    ] {
        let guarded = guarded();
        guarded.rig.port.state.lock().unwrap().selectors = observed;
        fresh_observe(&guarded.rig).await;
        guarded.rig.port.state.lock().unwrap().selectors = now;
        let (reads, sent) = guarded.since();
        if admitted {
            assert_eq!(
                guarded.stop(1).await,
                json!({"status": 1, "message": STOPPED})
            );
            guarded.queried_once(reads, sent);
        } else {
            assert_eq!(
                guarded.rig.request(mode(1, 1)).await["result"],
                refused_reply(),
                "{observed:?} {now:?}"
            );
            assert!(guarded.client.calls().is_empty());
            assert_eq!(guarded.power_reads(), reads, "no 07/8C query");
            let s = guarded.rig.port.state.lock().unwrap();
            let since = &s.sent[sent..];
            assert!(
                since
                    .iter()
                    .all(|(class, command, ..)| (*class, *command) == (13, 0x82)),
                "{since:?}"
            );
        }
        guarded.rig.stop().await;
    }
}

/// A Stop that waits for the gate behind another connection's Performance
/// write is judged on the Performance the write left, though its status
/// was observed at Balanced before the write landed.
#[tokio::test]
async fn a_stop_queued_behind_a_performance_write_is_refused() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let entered = guarded.rig.entered.get();
    let release = Arc::new(AtomicBool::new(false));
    guarded.rig.port.state.lock().unwrap().held_write = Some((1, release.clone()));
    let performance = guarded.rig.set(1, value(2, 1));
    let stop = guarded.rig.request(mode(2, 1));
    tokio::pin!(performance);
    tokio::pin!(stop);
    let (mut performance_reply, mut stop_reply) = (None, None);
    let began = std::time::Instant::now();
    while performance_reply.is_none() || stop_reply.is_none() {
        assert!(began.elapsed() < Duration::from_secs(60), "hung");
        tokio::select! {
            biased;
            reply = &mut performance, if performance_reply.is_none() => performance_reply = Some(reply),
            reply = &mut stop, if stop_reply.is_none() => stop_reply = Some(reply),
            () = tokio::time::sleep(Duration::from_millis(1)) => {
                // Both requests have entered and the write's first setter is
                // held: the Stop waits behind it.
                if guarded.rig.entered.get() >= entered + 2
                    && guarded.rig.port.state.try_lock().is_ok_and(|s| s.writes == 1)
                {
                    release.store(true, Ordering::Release);
                }
            }
        }
    }
    assert_eq!(performance_reply.unwrap()["result"]["status"], 1);
    assert_eq!(stop_reply.unwrap()["result"], refused_reply());
    assert_eq!(guarded.starts(), 0);
    assert_eq!(guarded.rig.port.state.lock().unwrap().selectors, [2, 2]);
    guarded.rig.stop().await;
}

/// A job that read a Balanced pair and a USB-C adapter and then failed to
/// retire counts for nothing: the Stop is refused as unobserved, managed's
/// reply to a read that throws, and nothing is dispatched, delegated or
/// fenced.
#[tokio::test]
async fn an_entry_job_that_fails_after_its_reads_refuses_the_stop() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.rig.port.state.lock().unwrap().mutation_worker_error =
        Some(Arc::new(|| io::Error::other("injected retirement failure")));
    let (reads, sent) = guarded.since();
    assert_eq!(
        guarded.rig.request(mode(1, 1)).await["result"],
        unobserved_reply()
    );
    guarded.queried_once(reads, sent);
    assert!(guarded.client.calls().is_empty());
    let hold = guarded.hold();
    assert!(!hold.fenced() && !hold.delegated() && !hold.blocks());
    // The failed worker's stop stays unconfirmed for the reader's drain
    // (`ReadSource::drain_mutation`), as after any failed job.
}

/// The request's deadline bounds the entry: a job whose worker reads in
/// time but is slow to retire refuses the Stop as unobserved at the
/// deadline instead of admitting it once the worker returns.
#[tokio::test]
async fn a_late_entry_job_refuses_the_stop_at_the_request_deadline() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let status = guarded.status().await;
    let gate = Arc::new(AtomicBool::new(false));
    let held = gate.clone();
    guarded.rig.port.state.lock().unwrap().on_mutation_retired = Some(Arc::new(move || {
        while !held.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }));
    let began = std::time::Instant::now();
    let request = guarded.rig.runtime.fan_stop(
        guarded.mailbox.clone(),
        USER,
        SID.into(),
        FanStopRequest::Mode(1),
        status,
        tokio::time::Instant::now() + Duration::from_secs(1),
    );
    // Bounded, so a request that admitted the Stop and waits on the parked
    // worker fails instead of hanging.
    let result = tokio::time::timeout(Duration::from_secs(10), request).await;
    let elapsed = began.elapsed();
    gate.store(true, Ordering::Release);
    let (outcome, _) = result.expect("the request ends by its deadline").unwrap();
    assert_eq!(serde_json::to_value(outcome).unwrap(), unobserved_reply());
    assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
    assert_eq!(guarded.starts(), 0);
    assert!(!guarded.hold().fenced());
    guarded.rig.stop().await;
}

/// The deadline also bounds the wait for the reader: a held observation
/// keeps the lane, and the entry fails at its deadline without an exchange.
/// Once the observation is released the next entry reads.
#[tokio::test]
async fn the_request_deadline_bounds_the_entry_s_wait_for_the_lane() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let held = Arc::new(AtomicBool::new(false));
    read_worker_restart::abandon_held_read(&guarded.rig, &held).await;
    let reads = guarded.power_reads();
    let began = std::time::Instant::now();
    let entry = tokio::time::timeout(
        Duration::from_secs(20),
        guarded.entry(Duration::from_millis(400)),
    )
    .await
    .expect("the deadline bounds the wait");
    let error = entry.unwrap_err();
    assert!(!is_fatal_admission(&error), "{error}");
    assert!(began.elapsed() < Duration::from_secs(5));
    assert_eq!(guarded.power_reads(), reads);
    read_worker_restart::release_held_read(&guarded.rig, &held);
    let entry = guarded.entry(Duration::from_secs(3)).await.unwrap();
    assert_eq!(entry.and_then(|(_, supply)| supply), Some(power::USB_C));
    guarded.rig.stop().await;
}

/// Fatal admission evidence the entry job finds ends the request with that
/// error once the controller has refused the Stop: nothing is dispatched.
#[tokio::test]
async fn fatal_evidence_found_by_the_entry_ends_the_request() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let status = guarded.status().await;
    let custody = guarded.rig.custody.clone();
    guarded.rig.port.state.lock().unwrap().on_power = Some(Arc::new(move |_| {
        custody.fatal_health.store(true, Ordering::Release);
    }));
    let reads = guarded.power_reads();
    let result = guarded
        .rig
        .runtime
        .fan_stop(
            guarded.mailbox.clone(),
            USER,
            SID.into(),
            FanStopRequest::Mode(1),
            status,
            tokio::time::Instant::now() + Duration::from_secs(6),
        )
        .await;
    let Err(error) = result else {
        panic!("the request was answered");
    };
    assert!(is_fatal_admission(&error), "{error}");
    assert!(guarded.client.calls().is_empty());
    assert_eq!(guarded.power_reads(), reads + 1);
}

/// A pair read that fails under the gate refuses the Stop as unobserved,
/// managed's reply when its read throws (`FanStopController.cs` 535-537):
/// channels that disagree, a selector no preset maps, and an exchange that
/// is not answered in time. Nothing is queried, dispatched or fenced, and
/// the next Stop reads afresh and enters. A Custom pair reads without its
/// level getters (0D/87) and is out of scope.
#[tokio::test]
async fn a_pair_read_that_fails_under_the_gate_refuses_the_stop_as_unobserved() {
    let faults: [(&str, Fault, Value); 4] = [
        ("mismatch", |s, _| s.selectors = [0, 2], unobserved_reply()),
        ("unknown", |s, _| s.selectors = [1, 1], unobserved_reply()),
        (
            "stall",
            |s, next| s.exchange_stall = vec![(next, Duration::from_secs(4))],
            unobserved_reply(),
        ),
        ("custom", |s, _| s.selectors = [4, 4], refused_reply()),
    ];
    for (name, fault, reply) in faults {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        let (reads, sent) = guarded.since();
        fault(&mut guarded.rig.port.state.lock().unwrap(), sent + 1);
        assert_eq!(
            guarded.rig.request(mode(1, 1)).await["result"],
            reply,
            "{name}"
        );
        assert_eq!(guarded.power_reads(), reads, "{name}");
        {
            let s = guarded.rig.port.state.lock().unwrap();
            let since = &s.sent[sent..];
            assert!(
                !since.is_empty()
                    && since
                        .iter()
                        .all(|(class, command, ..)| (*class, *command) == (13, 0x82)),
                "{name} {since:?}"
            );
            assert_eq!(s.writes, 0, "{name}");
        }
        assert!(guarded.client.calls().is_empty(), "{name}");
        let hold = guarded.hold();
        assert!(!hold.fenced() && !hold.blocks(), "{name}");
        {
            let mut s = guarded.rig.port.state.lock().unwrap();
            s.selectors = [0, 0];
            s.exchange_stall.clear();
        }
        fresh_observe(&guarded.rig).await;
        assert_eq!(
            guarded.stop(2).await,
            json!({"status": 1, "message": STOPPED}),
            "{name}"
        );
        guarded.rig.stop().await;
    }
}

/// Windows power is sampled again once the entry job has retired: a change
/// to battery leaves a battery supply and a change to unknown leaves none,
/// whatever the 07/8C query read on AC. A job that began on battery or
/// unknown power sends no query.
#[tokio::test]
async fn the_entry_supply_follows_windows_power_after_the_job() {
    for (before, after, queried, supply) in [
        (Some(false), Some(true), true, Some(power::BATTERY)),
        (Some(false), None, true, None),
        (Some(true), Some(false), false, None),
        (None, Some(false), false, None),
    ] {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        let state = guarded.rig.port.state.clone();
        {
            let mut s = guarded.rig.port.state.lock().unwrap();
            s.windows_on_battery = Some(before);
            s.on_mutation_retired = Some(Arc::new(move || {
                state.lock().unwrap().windows_on_battery = Some(after);
            }));
        }
        let reads = guarded.power_reads();
        assert_eq!(
            guarded.entry(Duration::from_secs(3)).await.unwrap(),
            Some((ObservedPerformance::BalancedAutomatic, supply)),
            "{before:?} {after:?}"
        );
        assert_eq!(
            guarded.power_reads(),
            reads + usize::from(queried),
            "{before:?} {after:?}"
        );
        guarded.rig.port.state.lock().unwrap().on_mutation_retired = None;
        guarded.rig.stop().await;
    }
}

/// A competing controller that appears at each successive fresh
/// authorization of a Stop request, and stays: nothing is written, and a
/// job whose admission is lost by the worker's check after its retirement
/// is discarded, whatever it read, so the Stop is refused, as unobserved
/// once its 07/8C query was sent. A Stop starts only once the controller
/// appears after that check.
///
/// Each Stop runs on a frozen clock: a status observer a loaded host starts
/// more than `status_source::REFRESH_BUDGET` late leaves the request no
/// evidence, which refuses the Stop with its admission intact.
#[tokio::test]
async fn admission_lost_at_each_authorization_never_admits_a_discarded_reading() {
    let mut discarded = 0;
    for n in 1..=64usize {
        let guarded = guarded();
        let (reads, sent) = frozen(&guarded.rig.port, async {
            fresh_observe(&guarded.rig).await;
            guarded.since()
        })
        .await;
        // Whether the entry job's result is discarded: its admission was
        // lost by its retirement, or is lost at the worker's check that
        // follows it, the next fresh authorization. Unset while nothing
        // retired.
        let discards = Arc::new(std::sync::OnceLock::new());
        let (seen, custody) = (discards.clone(), guarded.rig.custody.clone());
        guarded.rig.port.state.lock().unwrap().on_mutation_retired = Some(Arc::new(move || {
            let _ = seen.set(
                custody.fresh_refuse.load(Ordering::Acquire)
                    || custody.refuse_at.load(Ordering::Acquire) == 1,
            );
        }));
        guarded.rig.custody.refuse_at.store(n, Ordering::Release);
        let reply = frozen(&guarded.rig.port, guarded.stop(1)).await;
        let lost = guarded.rig.custody.fresh_refuse.load(Ordering::Acquire);
        let queried = guarded.power_reads() > reads;
        {
            let s = guarded.rig.port.state.lock().unwrap();
            assert_eq!(s.writes, 0, "{n}");
            assert!(s.sent.len() <= sent + 3, "{n}");
        }
        if discards.get() == Some(&true) {
            assert_eq!(guarded.starts(), 0, "{n} {reply}");
            if queried {
                discarded += 1;
                assert_eq!(reply, unobserved_reply(), "{n}");
            }
        }
        if guarded.starts() > 0 {
            assert_eq!(reply, json!({"status": 1, "message": STOPPED}), "{n}");
            assert!(queried, "{n}");
        } else {
            assert_eq!(reply["status"], 2, "{n} {reply}");
        }
        guarded.rig.port.state.lock().unwrap().on_mutation_retired = None;
        if !lost {
            assert_eq!(guarded.starts(), 1, "{n} {reply}");
            break;
        }
        assert!(n < 64, "admission was still lost at {n}");
    }
    assert!(discarded > 0, "no job was discarded after its query");
}

/// The entry reads the device only for a status that verified it with a
/// preset, and only with the transaction resolved: otherwise nothing is
/// sent. A verified device whose status has no preset (Balanced with
/// manual fans) is refused unread although it is Balanced Automatic by
/// the time the gate is taken, where managed reads it and may admit the
/// Stop (`ServiceControlRuntime.FanStop.cs` 181-186): a deviation the guide
/// records. A pending journal row fences the request unread.
#[tokio::test]
async fn an_entry_that_cannot_be_admitted_reads_nothing() {
    let guarded = guarded();
    guarded.rig.port.state.lock().unwrap().fans = [1; 2];
    fresh_observe(&guarded.rig).await;
    let status = guarded.status().await;
    assert_eq!(status.confirmed_preset(), None);
    guarded.rig.port.state.lock().unwrap().fans = [0; 2];
    let exchanges = guarded.mailbox_exchanges();
    let (outcome, _) = guarded
        .rig
        .runtime
        .fan_stop(
            guarded.mailbox.clone(),
            USER,
            SID.into(),
            FanStopRequest::Mode(1),
            status,
            tokio::time::Instant::now() + Duration::from_secs(6),
        )
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(outcome).unwrap(), refused_reply());
    assert_eq!(guarded.mailbox_exchanges(), exchanges);
    assert!(guarded.client.calls().is_empty());
    guarded.rig.stop().await;

    let guarded = self::guarded();
    fresh_observe(&guarded.rig).await;
    guarded.rig.storage.quarantine_settlement().unwrap();
    let exchanges = guarded.mailbox_exchanges();
    assert_eq!(
        guarded.rig.request(mode(1, 1)).await["result"],
        json!({"status": 2, "message": "Guardian startup or transaction ownership is unresolved."})
    );
    assert_eq!(guarded.mailbox_exchanges(), exchanges);
    assert!(guarded.client.calls().is_empty());
    assert!(guarded.hold().fenced());
    guarded.rig.stop().await;
}

/// A manual Stop delegates the control hardware before it dispatches; while
/// it is held nothing observes and every writer is refused without a
/// command; Auto returns the hardware on the owner's receipt.
#[tokio::test]
async fn a_stop_delegates_the_hardware_until_the_owner_s_release() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    // The delegation is in place when the client is asked to start.
    let hold = guarded.hold();
    // So is what the owner's pump reads: its first beat may come at once.
    let delegated_at_start = Arc::new(AtomicBool::new(false));
    let seen = delegated_at_start.clone();
    let continuity = guarded.continuity.clone();
    guarded.client.observe(move |call| {
        if matches!(call, Call::Start(..)) {
            let continues = continuity.admission().is_some_and(|a| a.can_stop());
            seen.store(hold.delegated() && continues, Ordering::Release);
        }
    });

    let reply = guarded.stop(1).await;
    assert_eq!(reply, json!({"status": 1, "message": STOPPED}));
    assert!(delegated_at_start.load(Ordering::Acquire));
    assert_eq!(guarded.starts(), 1);
    let hold = guarded.hold();
    assert!(hold.delegated() && hold.blocks() && !hold.fenced());

    let fan_stop = guarded.fan_stop().await;
    assert_eq!(fan_stop["state"], 2, "{fan_stop}");
    assert_eq!(fan_stop["requestedMode"], 1);
    assert_eq!(fan_stop["canStop"], false);
    assert_eq!(fan_stop["canReturnToAutomatic"], true);
    assert_eq!(fan_stop["message"], STOPPED);

    // No observation reaches the mailbox, and status keeps serving.
    let writes = guarded.rig.port.state.lock().unwrap().writes;
    let exchanges = guarded.mailbox_exchanges();
    assert!(!guarded.observes().await);
    assert_eq!(guarded.mailbox_exchanges(), exchanges);
    let status = guarded.rig.get().await["status"].clone();
    assert_eq!(status["fanStopStatus"]["state"], 2);
    // Delegation alone is not managed's `WritesBlocked` reason; the native
    // status sets it because no fresh read is confirmed.
    assert_eq!(status["writesBlocked"], true);
    // Every writer's predicate pauses with managed's delegation message.
    assert_eq!(
        guarded.rig.reader.laptop_control_pause().as_deref(),
        Some(GUARDIAN_BLOCKED)
    );
    #[cfg(feature = "service-battery-policy-v1")]
    {
        let battery = guarded
            .rig
            .request(battery_request(
                2,
                "setBatteryPolicy",
                json!({"chargeLimitPercent":70}),
            ))
            .await;
        assert_eq!(
            battery["result"],
            json!({"status": 2, "message": GUARDIAN_BLOCKED}),
            "{battery}"
        );
    }
    // A second Stop dispatches nothing more.
    assert_eq!(
        guarded.rig.request(mode(3, 1)).await["result"],
        json!({"status": 1, "message": STOPPED})
    );
    assert_eq!(guarded.starts(), 1);
    assert_eq!(guarded.rig.port.state.lock().unwrap().writes, writes);
    assert_eq!(guarded.mailbox_exchanges(), exchanges);

    // The pump's admission is published for the owner.
    assert!(guarded.continuity.admission().is_some_and(|a| a.can_stop()));

    guarded.client.complete_on_auto(true);
    let auto = guarded.rig.request(mode(4, 0)).await["result"].clone();
    assert_eq!(auto, json!({"status": 1, "message": RETURNED}));
    assert_eq!(guarded.autos(), 1);
    let hold = guarded.hold();
    assert!(!hold.delegated() && !hold.blocks());
    assert_eq!(guarded.rig.reader.laptop_control_pause(), None);
    assert_eq!(guarded.continuity.admission(), None);

    // The reader restarts with the next observation.
    let observed = fresh_observe(&guarded.rig).await;
    assert!(guarded.mailbox_exchanges() > exchanges);
    assert_eq!(observed["status"]["fanStopStatus"]["state"], 3);
    assert_eq!(observed["status"]["fanStopStatus"]["message"], RETURNED);
    // A repeated Auto has nothing to hand back and sends nothing.
    assert_eq!(
        guarded.rig.request(mode(5, 0)).await["result"],
        json!({"status": 0, "message": "No guardian ownership needs Auto handback."})
    );
    assert_eq!(guarded.autos(), 1);
    guarded.rig.stop().await;
}

/// A refused saved configuration refuses a Stop with managed's words, asks the
/// guardian nothing and shows in the status. One opened while a Stop is owned
/// never keeps Auto from handing it back.
#[tokio::test]
async fn a_refused_configuration_refuses_a_stop_and_never_an_auto() {
    const REFUSED: &str = "OpenBlade preserved an unsupported or invalid configuration. Thermal settings are read-only until the service restarts with a valid configuration.";
    let refuse = |files: &MemoryFiles| {
        files.put(
            "battery-configuration.commit.json.recovery-required",
            json!({}),
        );
    };
    let files = MemoryFiles::default();
    files.profiles(1);
    refuse(&files);
    let refused = guarded_over(files);
    fresh_observe(&refused.rig).await;
    assert_eq!(
        refused.stop(1).await,
        json!({"status": 2, "message": REFUSED})
    );
    assert_eq!(refused.starts(), 0);
    let status = refused.rig.get().await["status"].clone();
    assert!(
        status["message"].as_str().unwrap().starts_with(REFUSED),
        "{status}"
    );
    refused.rig.stop().await;

    let owned = guarded();
    fresh_observe(&owned.rig).await;
    assert_eq!(
        owned.stop(1).await,
        json!({"status": 1, "message": STOPPED})
    );
    refuse(&owned.rig.files);
    owned
        .rig
        .custody
        .other_storage
        .store(true, Ordering::Release);
    owned.client.complete_on_auto(true);
    assert_eq!(
        owned.rig.request(mode(2, 0)).await["result"],
        json!({"status": 1, "message": RETURNED})
    );
    assert_eq!(owned.autos(), 1);
    owned.rig.stop().await;
}

/// A client that leaves cancels neither a Stop nor an Auto (managed runs a
/// request on the server's token): the owner still confirms the stopped fans
/// and the hardware stays delegated, and the Auto still ends in the release.
#[tokio::test]
async fn a_disconnected_stop_or_auto_runs_on_to_the_owner_s_answer() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let payload = serde_json::to_vec(&mode(1, 1)).unwrap();
    let served = super::disconnect::serve_disconnected(
        &guarded.rig,
        payload,
        async {
            while guarded.starts() == 0 {
                tokio::task::yield_now().await;
            }
        },
        || guarded.client.stopped(power::USB_C),
    )
    .await;
    assert!(!matches!(served, Err(ExchangeError::Runtime(_))));
    assert_eq!((guarded.starts(), guarded.autos()), (1, 0));
    let hold = guarded.hold();
    assert!(hold.delegated() && !hold.fenced());
    let fan_stop = guarded.fan_stop().await;
    assert_eq!(fan_stop["state"], 2, "{fan_stop}");

    let payload = serde_json::to_vec(&mode(2, 0)).unwrap();
    let served = super::disconnect::serve_disconnected(
        &guarded.rig,
        payload,
        async {
            while guarded.autos() == 0 {
                tokio::task::yield_now().await;
            }
        },
        || guarded.client.complete(EndReason::CallerRequest),
    )
    .await;
    assert!(!matches!(served, Err(ExchangeError::Runtime(_))));
    assert_eq!((guarded.starts(), guarded.autos()), (1, 1));
    let hold = guarded.hold();
    assert!(!hold.blocks(), "the owner's release ends the delegation");
    let fan_stop = guarded.fan_stop().await;
    assert_eq!(fan_stop["state"], 3, "{fan_stop}");
    assert_eq!(fan_stop["message"], RETURNED);
    guarded.rig.stop().await;
}

/// A start the client did not submit releases the delegation, and nothing
/// stays paused.
#[tokio::test]
async fn a_start_that_was_not_submitted_releases_the_delegation() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.client.script_start(Submission::NotSubmitted);
    let reply = guarded.rig.request(mode(1, 1)).await["result"].clone();
    assert_eq!(
        reply,
        json!({"status": 2, "message": "Guardian refused before acquiring hardware."})
    );
    assert_eq!(guarded.starts(), 1);
    assert!(!guarded.hold().blocks());
    assert_eq!(guarded.fan_stop().await["state"], 1);
    let exchanges = guarded.mailbox_exchanges();
    fresh_observe(&guarded.rig).await;
    assert!(
        guarded.mailbox_exchanges() > exchanges,
        "observation resumed"
    );
    guarded.rig.stop().await;
}

/// The delegation refuses every new operation at once and waits for the one
/// in flight: a read job still on the port finishes before the lease is
/// granted. While the lease lives nothing observes and every writer is
/// refused without a command; dropping it restarts the reader.
#[tokio::test]
async fn the_delegation_drains_the_read_in_flight_and_refuses_new_operations() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let held = Arc::new(AtomicBool::new(false));
    read_worker_restart::abandon_held_read(&guarded.rig, &held).await;

    let reader = guarded.rig.reader.clone();
    let delegation = reader.delegate_fan_stop();
    tokio::pin!(delegation);
    tokio::select! {
        biased;
        granted = &mut delegation => panic!("granted over a read in flight: {}", granted.is_ok()),
        () = tokio::time::sleep(Duration::from_millis(150)) => {}
    }
    // The flag is set before the drain, so nothing new starts meanwhile.
    let hold = guarded.hold();
    assert!(hold.delegated() && hold.blocks());
    assert_eq!(
        guarded.rig.reader.laptop_control_pause().as_deref(),
        Some(GUARDIAN_BLOCKED)
    );

    read_worker_restart::release_held_read(&guarded.rig, &held);
    let lease = delegation.await.expect("a drained delegation");
    let writes = guarded.rig.port.state.lock().unwrap().writes;
    let exchanges = guarded.mailbox_exchanges();
    assert_eq!(
        guarded.rig.set(1, value(2, 1)).await["result"],
        json!({"status": 2, "message": GUARDIAN_BLOCKED})
    );
    assert!(!guarded.observes().await);
    #[cfg(feature = "service-battery-policy-v1")]
    assert_eq!(
        guarded
            .rig
            .request(battery_request(
                2,
                "setBatteryPolicy",
                json!({"chargeLimitPercent":70}),
            ))
            .await["result"],
        json!({"status": 2, "message": GUARDIAN_BLOCKED})
    );
    assert_eq!(guarded.mailbox_exchanges(), exchanges);
    assert_eq!(guarded.rig.port.state.lock().unwrap().writes, writes);
    // A second delegation cannot be taken over the first.
    assert!(guarded.rig.reader.delegate_fan_stop().await.is_err());
    assert!(guarded.hold().delegated());

    drop(lease);
    assert!(!guarded.hold().blocks());
    assert_eq!(guarded.rig.reader.laptop_control_pause(), None);
    assert!(guarded.observes().await);
    assert!(guarded.mailbox_exchanges() > exchanges);
    guarded.rig.stop().await;
}

/// A read job whose worker does not confirm its stop may still exchange
/// with the device: the delegation is refused in doubt, which the
/// controller fences on (`fan_stop_controller`), and its flag is cleared.
/// A wait that is dropped clears it too.
#[tokio::test]
async fn a_reader_that_does_not_confirm_its_stop_leaves_the_delegation_in_doubt() {
    use crate::installed::readiness::fan_stop_startup::Undelegated;
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let held = Arc::new(AtomicBool::new(false));
    read_worker_restart::abandon_held_read(&guarded.rig, &held).await;
    {
        let delegation = guarded.rig.reader.delegate_fan_stop();
        tokio::pin!(delegation);
        tokio::select! {
            biased;
            _ = &mut delegation => panic!("granted over a read in flight"),
            () = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        assert!(guarded.hold().delegated());
    }
    assert!(
        !guarded.hold().delegated(),
        "a dropped wait delegates nothing"
    );

    guarded.rig.port.state.lock().unwrap().read_worker_error = Some(Arc::new(|| {
        io::Error::other("injected read retirement failure")
    }));
    let release = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        read_worker_restart::release_held_read(&guarded.rig, &held);
    };
    let (delegation, ()) = tokio::join!(guarded.rig.reader.delegate_fan_stop(), release);
    match delegation {
        Err(Undelegated::InDoubt(error)) => {
            assert_eq!(error.to_string(), "injected read retirement failure");
        }
        other => panic!("{:?}", other.map(|_| "granted")),
    }
    assert!(!guarded.hold().delegated());
    assert!(guarded.client.calls().is_empty());
}

/// The owner's evidence going backwards fences for the process: the
/// delegation is kept, and a later released status clears nothing.
#[tokio::test]
async fn evidence_that_regresses_keeps_the_hardware_fenced() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    let accepted = guarded.client.snapshot();
    guarded
        .client
        .set(openblade_domain::fan_stop::guardian::Snapshot {
            revision: accepted.revision - 1,
            ..accepted.clone()
        });
    guarded.maintain().await;
    let hold = guarded.hold();
    assert!(hold.fenced() && hold.delegated());
    // Managed's status message once the fence has been read again, as a
    // pass reads it; the first reading's is in history.
    let message = "Guardian evidence previously became inconsistent.";
    assert_eq!(hold.pause().as_deref(), Some(message));
    guarded
        .client
        .set(openblade_windows_host::fan_stop_client::fake::completed(
            accepted.operation,
            90,
            true,
        ));
    guarded.maintain().await;
    let hold = guarded.hold();
    assert!(hold.fenced() && hold.delegated());
    assert_eq!(guarded.fan_stop().await["state"], 4);
    assert_eq!(
        guarded.rig.request(mode(2, 0)).await["result"],
        json!({"status": 2, "message": message})
    );
    assert_eq!(guarded.autos(), 0, "no Auto is sent into the doubt");
    guarded.rig.stop().await;
}

/// A startup that was not Clear stays fenced with a guardian composed: no
/// request dispatches, and nothing in the process clears it.
#[tokio::test]
async fn a_startup_that_is_not_clear_stays_fenced() {
    for startup in [StartupDisposition::Unresolved, StartupDisposition::Unknown] {
        let guarded = guarded();
        guarded.hold().set(startup);
        for (n, requested) in [(1, 1), (2, 0)] {
            assert_eq!(
                guarded.rig.request(mode(n, requested)).await["result"],
                json!({"status": 2, "message": RECOVERY})
            );
        }
        guarded.maintain().await;
        let status = guarded.rig.get().await["status"].clone();
        assert_eq!(status["fanStopStatus"]["state"], 4, "{status}");
        assert_eq!(status["fanStopStatus"]["message"], RECOVERY);
        assert_eq!(status["writesBlocked"], true);
        assert!(guarded.client.calls().is_empty());
        assert_eq!(
            guarded.rig.reader.laptop_control_pause().as_deref(),
            Some(RECOVERY)
        );
        guarded.rig.stop().await;
    }
}

/// A Performance write returns an owned Stop to Auto first, with exactly
/// one request to the owner, and then writes.
#[tokio::test]
async fn a_performance_write_returns_an_owned_stop_to_auto_first() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    guarded.client.complete_on_auto(true);
    let writes = guarded.rig.port.state.lock().unwrap().writes;
    let reply = guarded.rig.set(2, value(2, 1)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(guarded.autos(), 1);
    assert!(!guarded.hold().blocks());
    assert!(guarded.rig.port.state.lock().unwrap().writes > writes);
    // The handback is retired once ordinary control resumes.
    assert_eq!(guarded.fan_stop().await["state"], 1);
    guarded.rig.stop().await;
}

/// A Performance write whose owner does not hand back in the request's
/// time is refused with the cleanup's message; Auto stays latched, once.
#[tokio::test]
async fn a_write_is_refused_while_the_owner_has_not_handed_back() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    let writes = guarded.rig.port.state.lock().unwrap().writes;
    let reply = guarded.rig.set(2, value(2, 1)).await;
    assert_eq!(
        reply["result"],
        json!({"status": 2, "message": EXPIRED}),
        "{reply}"
    );
    assert_eq!(guarded.rig.port.state.lock().unwrap().writes, writes);
    assert_eq!(guarded.autos(), 1);
    assert!(guarded.hold().delegated());
    // The owner's late receipt releases through the maintenance pass.
    guarded.client.complete(EndReason::CallerRequest);
    guarded.maintain().await;
    assert!(!guarded.hold().blocks());
    assert_eq!(guarded.autos(), 1);
    guarded.rig.stop().await;
}

/// The automatic battery policy waits for an owned Stop as every other write
/// does: a save that changes only the charge limit returns the fans to Auto
/// with one request and then applies it, and sends no setter while the owner
/// has not handed back, for the cleanup's own reason.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn an_automatic_battery_policy_returns_an_owned_stop_to_auto_first() {
    for returns in [true, false] {
        let files = MemoryFiles::default();
        files.profiles(1);
        let mut document = files.document("profiles.json");
        let profiles = &mut document["profiles"];
        profiles["usbC"]["performance"] = json!(1);
        profiles["usbC"]["batteryProtectionEnabled"] = json!(true);
        profiles["batteryPolicy"]["chargeLimitPercent"] = json!(80);
        files.put("profiles.json", document);
        files.commit_configuration();
        let guarded = guarded_over(files);
        let rig = &guarded.rig;
        fresh_observe(rig).await;
        let active = rig.request(json!({"operation":"reportApplicationContext","version":PROTOCOL_VERSION,"requestId":"bbbbbbbb-bbbb-cccc-dddd-000000000001","instanceId":"cccccccc-bbbb-cccc-dddd-000000000003","sequence":1,"executablePath":r"C:\Games\Game.exe"})).await;
        assert_eq!(active["result"]["status"], 1, "{active}");
        guarded.stop(1).await;
        assert!(guarded.hold().delegated());
        guarded.client.complete_on_auto(returns);
        let policy = |rig: &Rig| rig.port.state.lock().unwrap().battery_raw;
        assert_eq!(policy(rig), 0xd0);
        let mut saved = rig.files.document("profiles.json")["profiles"].clone();
        saved["batteryPolicy"]["chargeLimitPercent"] = json!(70);
        let reply = rig.request(json!({"operation":"updateProfiles","version":PROTOCOL_VERSION,"requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000002","profiles":saved})).await;
        assert_eq!(guarded.autos(), 1, "{returns}");
        if returns {
            assert_eq!(reply["result"]["status"], 1, "{reply}");
            assert_eq!(policy(rig), 0xc6);
            assert!(!guarded.hold().blocks());
        } else {
            // The lighting step, where composed, is held by the same owner.
            let mut message = format!("Profiles were stored. {EXPIRED}");
            if cfg!(feature = "service-lighting-restore-v1") {
                message +=
                    " Ordinary hardware cleanup is blocked by the active fan guardian delegation.";
            }
            assert_eq!(reply["result"], json!({"status": 0, "message": message}));
            assert_eq!(policy(rig), 0xd0);
            assert!(guarded.hold().delegated());
            guarded.client.complete(EndReason::CallerRequest);
            guarded.maintain().await;
        }
        guarded.rig.stop().await;
    }
}

/// The maintenance pass keeps the pump's admission fresh while the Stop is
/// admitted, and requests Auto once when it no longer is.
#[tokio::test]
async fn the_maintenance_pass_ends_a_stop_that_lost_its_admission() {
    for lost in ["session", "stop"] {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        guarded.stop(1).await;
        guarded.maintain().await;
        assert!(guarded.continuity.admission().is_some_and(|a| a.can_stop()));
        assert_eq!(guarded.autos(), 0);

        match lost {
            // The console session moved to another user.
            "session" => guarded
                .rig
                .custody
                .current_session
                .store(9, Ordering::Release),
            // The Service is stopping, or the low-power gate is set.
            _ => guarded.ended.store(true, Ordering::Release),
        }
        guarded.client.complete_on_auto(true);
        // The capture's verdict is reused briefly; a pass after it sees the
        // loss.
        tokio::time::sleep(Duration::from_millis(600)).await;
        guarded.maintain().await;
        assert_eq!(guarded.autos(), 1, "{lost}");
        assert!(!guarded.hold().blocks(), "{lost}");
        assert_eq!(guarded.continuity.admission(), None, "{lost}");
        guarded.maintain().await;
        assert_eq!(guarded.autos(), 1, "{lost}");
        guarded.ended.store(false, Ordering::Release);
        guarded
            .rig
            .custody
            .current_session
            .store(7, Ordering::Release);
        guarded.rig.stop().await;
    }
}

/// The lifecycle release (Service stop, low power) requests Auto once and
/// waits within its budget; an owner that does not answer keeps the
/// hardware, and its late receipt still releases.
#[tokio::test]
async fn a_lifecycle_release_requests_auto_once_within_its_budget() {
    let guarded = guarded();
    // Nothing owned: nothing to release, nothing asked.
    assert!(
        guarded
            .rig
            .runtime
            .release_fan_stop_for_lifecycle(&guarded.mailbox, Duration::from_millis(100))
            .await
            .is_none()
    );
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;

    let expired = guarded
        .rig
        .runtime
        .release_fan_stop_for_lifecycle(&guarded.mailbox, Duration::from_millis(100))
        .await
        .unwrap();
    assert_eq!((expired.status, expired.message.as_str()), (2, EXPIRED));
    assert_eq!(guarded.autos(), 1);
    assert!(guarded.hold().delegated());

    // A second boundary asks nothing more.
    guarded.client.complete_on_auto(true);
    guarded
        .rig
        .runtime
        .release_fan_stop_for_lifecycle(&guarded.mailbox, Duration::from_millis(100))
        .await;
    assert_eq!(guarded.autos(), 1);
    guarded.client.complete(EndReason::SessionChanged);
    let released = guarded
        .rig
        .runtime
        .release_fan_stop_for_lifecycle(&guarded.mailbox, Duration::from_millis(100))
        .await;
    assert!(released.is_none(), "nothing blocks the writers any more");
    assert!(!guarded.hold().blocks());
    assert_eq!(guarded.autos(), 1);
    guarded.rig.stop().await;
}

/// Service stop returns an owned Stop to Auto before its drain, closes the
/// client and waits for its run, so the handback is archived.
#[tokio::test]
async fn service_stop_returns_an_owned_stop_to_auto_and_closes_the_client() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    guarded.client.complete_on_auto(true);
    guarded.ended.store(true, Ordering::Release);
    let release = guarded.rig.source.lock().await.release_fan_stop();
    release.expect("Stop's fan phase").await.unwrap();
    assert_eq!(guarded.autos(), 1);
    assert!(!guarded.hold().blocks());
    let calls = guarded.client.calls();
    assert!(
        matches!(calls[calls.len() - 2..], [Call::Close, Call::WaitClosed(_)]),
        "{calls:?}"
    );
    // The drain then runs with the hardware returned.
    guarded.rig.stop().await;
    assert_eq!(guarded.autos(), 1);
}

/// A power boundary to battery, or to a supply only the owner may classify,
/// keeps the Stop and leaves the destination profile owed; a known stronger
/// supply returns to Auto first, once.
#[tokio::test]
async fn a_power_boundary_keeps_a_stop_unless_the_supply_grew() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    let deadline = || tokio::time::Instant::now() + Duration::from_millis(200);
    for source in [power::BATTERY, power::EXTERNAL_UNKNOWN, power::USB_C] {
        assert!(
            guarded
                .rig
                .runtime
                .fan_stop_power_boundary(&guarded.rig.reader, source, deadline())
                .await,
            "{source}: the destination profile waits"
        );
        assert_eq!(guarded.autos(), 0, "{source}");
        assert!(guarded.hold().delegated(), "{source}");
        // The paused trigger keeps its debt: every writer still pauses.
        assert_eq!(
            guarded.rig.reader.laptop_control_pause().as_deref(),
            Some(GUARDIAN_BLOCKED)
        );
    }

    guarded.client.complete_on_auto(true);
    assert!(
        !guarded
            .rig
            .runtime
            .fan_stop_power_boundary(&guarded.rig.reader, power::PLUGGED_IN, deadline())
            .await,
        "the destination profile may run"
    );
    assert_eq!(guarded.autos(), 1);
    assert!(!guarded.hold().blocks());
    // With nothing owned a boundary is the ordinary one.
    assert!(
        !guarded
            .rig
            .runtime
            .fan_stop_power_boundary(&guarded.rig.reader, power::BATTERY, deadline())
            .await
    );
    assert_eq!(guarded.autos(), 1);
    guarded.rig.stop().await;
}

/// History carries managed's transition texts, the owner's failure
/// included.
#[cfg(feature = "service-diagnostics-export-v1")]
#[tokio::test]
async fn history_records_each_transition_with_managed_s_wording() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    guarded
        .client
        .fail("Guardian channel failed (IOException).");
    guarded.maintain().await;
    let recorded: Vec<(String, Option<String>)> = guarded
        .rig
        .runtime
        .diagnostic_history()
        .snapshot()
        .unwrap()
        .results
        .iter()
        .map(|result| (result.status.clone(), result.detail.clone()))
        .collect();
    let expected = [
        ("Applied", format!("Fan Stop/Auto Stopped: {STOPPED}")),
        (
            "Blocked",
            "Fan Stop/Auto RecoveryRequired: Guardian channel failed (IOException).".to_owned(),
        ),
    ];
    for (status, summary) in expected {
        assert!(
            recorded.contains(&(status.to_owned(), Some(summary.clone()))),
            "{summary}: {recorded:?}"
        );
    }
    guarded.rig.stop().await;
}

/// A permit that authorizes nothing and counts what the lane asks of it.
struct Probe {
    fan: bool,
    asked: AtomicUsize,
}

impl Probe {
    fn new(fan: bool) -> Arc<Self> {
        Arc::new(Self {
            fan,
            asked: AtomicUsize::new(0),
        })
    }
}

impl crate::discovery::performance::mutation::Permit for Probe {
    fn authorize(&self) -> Option<ReadAdmission> {
        self.asked.fetch_add(1, Ordering::AcqRel);
        None
    }
    fn is_fan(&self) -> bool {
        self.fan
    }
    fn cleanup(&self) -> bool {
        self.asked.fetch_add(1, Ordering::AcqRel);
        true
    }
    fn resolve(
        &self,
        _: i32,
        _: crate::discovery::performance::ObservedPerformance,
        _: &AtomicBool,
    ) -> io::Result<Option<openblade_domain::thermal_mutation::Destination>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn record(&self, _: openblade_domain::thermal_mutation::Progress) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

/// The mailbox reader's own refusal, behind every writer's pause: while the
/// hardware is delegated neither lane reads a permit's admission, an owned
/// fan handback's included, and nothing reaches the device. Without the
/// delegation both lanes get as far as that admission.
#[tokio::test]
async fn the_reader_refuses_every_job_and_cleanup_while_delegated() {
    use crate::installed::readiness::mailbox_read::CleanupScope;
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    // A write activates the cleanup lane, so a cleanup permit reaches its
    // admission unless something refuses it first.
    let written = guarded.rig.set(50, value(2, 1)).await;
    assert_eq!(written["result"]["status"], 1, "{written}");
    let deadline = || tokio::time::Instant::now() + Duration::from_secs(2);
    let lease = guarded
        .rig
        .reader
        .delegate_fan_stop()
        .await
        .expect("a delegation");
    let exchanges = guarded.mailbox_exchanges();
    let job = Probe::new(false);
    assert!(
        guarded
            .rig
            .reader
            .mutate(job.clone(), deadline())
            .await
            .is_err()
    );
    assert_eq!(job.asked.load(Ordering::Acquire), 0, "a job's admission");
    for fan in [false, true] {
        let cleanup = Probe::new(fan);
        let refused = guarded
            .rig
            .reader
            .mutate_cleanup_in(cleanup.clone(), CleanupScope::OwnedStop, deadline())
            .await;
        assert!(refused.is_err(), "{fan}");
        assert_eq!(cleanup.asked.load(Ordering::Acquire), 0, "{fan}");
    }
    assert_eq!(guarded.mailbox_exchanges(), exchanges);
    assert!(guarded.hold().delegated());

    drop(lease);
    // The same permits now reach their admission, which refuses them.
    let job = Probe::new(false);
    assert!(
        guarded
            .rig
            .reader
            .mutate(job.clone(), deadline())
            .await
            .is_err()
    );
    assert!(job.asked.load(Ordering::Acquire) > 0);
    let cleanup = Probe::new(true);
    let refused = guarded
        .rig
        .reader
        .mutate_cleanup_in(cleanup.clone(), CleanupScope::OwnedStop, deadline())
        .await;
    assert!(refused.is_err());
    assert!(cleanup.asked.load(Ordering::Acquire) > 0);
    guarded.rig.stop().await;
}

#[cfg(feature = "service-lighting-v1")]
mod lighting {
    use super::*;

    const STATIC: &str = r#"{"effect":1,"color":{"red":200,"green":10,"blue":5},"brightness":10,"parameters":{"kind":"static","color":{"red":200,"green":10,"blue":5}},"logoMode":null}"#;
    const STATIC_GREEN: &str = r#"{"effect":1,"color":{"red":71,"green":225,"blue":12},"brightness":10,"parameters":{"kind":"static","color":{"red":71,"green":225,"blue":12}},"logoMode":null}"#;

    async fn set(rig: &Rig, n: u8, settings: &str) -> Value {
        let request = format!(
            r#"{{"operation":"setLightingOverride","version":95,"requestId":"aaaaaaaa-bbbb-cccc-dddd-{n:012}","value":{{"value":{settings},"lifetime":1}}}}"#
        )
        .into_bytes();
        rig.request_payload("setLightingOverride", request, USER, SID)
            .await["result"]
            .clone()
    }

    /// A rig whose lighting doubt is latched by a frame that may have been
    /// submitted.
    async fn doubted() -> Guarded {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        guarded.rig.port.state.lock().unwrap().lighting = [0x40, 1, 0];
        set(&guarded.rig, 101, STATIC).await;
        guarded.rig.port.state.lock().unwrap().matrix_fail = Some(2);
        set(&guarded.rig, 102, STATIC_GREEN).await;
        assert!(guarded.rig.runtime.lighting_latched_for_tests());
        fresh_observe(&guarded.rig).await;
        guarded
    }

    fn exchanges(guarded: &Guarded) -> (usize, usize) {
        let state = guarded.rig.port.state.lock().unwrap();
        (state.lighting_sent.len(), state.sent.len())
    }

    /// A latched lighting doubt resolves read-only without the record's
    /// pause, so the delegation refuses the lighting request itself: managed's
    /// guardian-blocked reply, and not one exchange.
    #[tokio::test]
    async fn a_latched_lighting_doubt_is_not_resolved_while_delegated() {
        let guarded = doubted().await;
        let lease = guarded
            .rig
            .reader
            .delegate_fan_stop()
            .await
            .expect("a delegation");
        let before = exchanges(&guarded);
        assert_eq!(
            set(&guarded.rig, 103, STATIC).await,
            json!({"status": 2, "message": GUARDIAN_BLOCKED})
        );
        assert_eq!(exchanges(&guarded), before);
        assert!(guarded.rig.runtime.lighting_latched_for_tests());
        drop(lease);
        // Once the owner has released, the doubt resolves as before.
        let resolved = set(&guarded.rig, 104, STATIC).await;
        assert_ne!(resolved["message"], GUARDIAN_BLOCKED, "{resolved}");
        assert!(exchanges(&guarded) != before);
        guarded.rig.stop().await;
    }

    /// An unconfirmed lighting write is a pending write confirmation: a Stop
    /// requested over it dispatches nothing and fences, as managed does.
    #[tokio::test]
    async fn a_stop_over_a_latched_lighting_doubt_fences() {
        let guarded = doubted().await;
        let reply = guarded.rig.request(mode(1, 1)).await["result"].clone();
        assert_eq!(
            reply,
            json!({"status": 2, "message": "Guardian startup or transaction ownership is unresolved."})
        );
        assert!(guarded.client.calls().is_empty());
        let hold = guarded.hold();
        assert!(hold.fenced() && !hold.delegated());
        guarded.rig.stop().await;
    }
}

/// The display-brightness release at a boundary is refused with managed's
/// guardian-blocked reply while the hardware is delegated, and runs again
/// once the owner has released.
#[cfg(feature = "service-brightness-hid-usage-v1")]
#[tokio::test]
async fn the_brightness_release_is_refused_while_delegated() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    let end = || tokio::time::Instant::now() + Duration::from_millis(300);
    let refused = guarded
        .rig
        .runtime
        .release_display_brightness(Duration::from_millis(300), end())
        .await
        .expect("a refusal");
    assert_eq!(
        (refused.status, refused.message.as_str()),
        (2, GUARDIAN_BLOCKED)
    );
    guarded.client.complete_on_auto(true);
    guarded.rig.request(mode(2, 0)).await;
    let released = guarded
        .rig
        .runtime
        .release_display_brightness(Duration::from_millis(300), end())
        .await;
    assert!(released.is_none_or(|outcome| outcome.message != GUARDIAN_BLOCKED));
    guarded.rig.stop().await;
}

/// A Stop kept across a boundary to a known lower supply is published as
/// managed's status message by the next maintenance pass; a supply only
/// the owner may classify publishes none.
#[tokio::test]
async fn a_deferred_power_boundary_is_published_as_the_status_message() {
    use crate::installed::readiness::thermal_mutation::FAN_STOP_DEFERRED;
    for (source, published) in [(power::BATTERY, true), (power::EXTERNAL_UNKNOWN, false)] {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        guarded.stop(1).await;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(200);
        assert!(
            guarded
                .rig
                .runtime
                .fan_stop_power_boundary(&guarded.rig.reader, source, deadline)
                .await
        );
        // The message is this publication's, as managed's is: the next
        // projection composes its own.
        let publications = guarded.rig.source.lock().await.publications().unwrap();
        guarded.maintain().await;
        let status = serde_json::to_value(&publications.borrow().active).unwrap();
        assert_eq!(
            status["message"] == FAN_STOP_DEFERRED,
            published,
            "{source}: {}",
            status["message"]
        );
        assert_eq!(status["fanStopStatus"]["state"], 2);
        // It is owed once.
        guarded.maintain().await;
        guarded.maintain().await;
        guarded.client.complete_on_auto(true);
        guarded.rig.request(mode(2, 0)).await;
        guarded.rig.stop().await;
    }
}

/// Manual fans leave no confirmed preset on this model, so a Stop cannot
/// begin over fans the Service set: the ordinary fan ownership managed
/// retires at a confirmed Stop (`AdvanceFanAuthorityEpoch`) cannot exist
/// when one is confirmed here.
#[tokio::test]
async fn a_stop_cannot_begin_over_manual_fans() {
    let guarded = guarded();
    guarded.rig.port.state.lock().unwrap().fans = [1; 2];
    let observed = fresh_observe(&guarded.rig).await;
    assert!(
        observed["status"]["confirmedState"]["performance"].is_null(),
        "{observed}"
    );
    assert_eq!(
        guarded.rig.request(mode(1, 1)).await["result"],
        json!({"status": 2, "message": "Fresh device, controller, power, session and thermal admission is required."})
    );
    assert!(guarded.client.calls().is_empty());
    assert!(!guarded.hold().blocks());
    guarded.rig.stop().await;
}

#[path = "fan_stop_guardian_automation.rs"]
mod automation;

#[path = "fan_stop_guardian_can_stop.rs"]
mod can_stop;

#[cfg(feature = "service-fan-stop-automatic-v1")]
#[path = "fan_stop_guardian_automatic.rs"]
mod automatic;
