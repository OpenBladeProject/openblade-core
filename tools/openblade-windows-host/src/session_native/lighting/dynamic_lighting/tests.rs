//! The observation loop over scripted Windows queries and Service replies,
//! with the managed vectors of `ServiceLampArrayObservationLoopTests`. No
//! test enumerates a device, reads the registry or opens a pipe; every
//! interval runs on the paused clock.
use std::{
    cell::{Cell, RefCell},
    future::Future,
    rc::Rc,
};

use openblade_domain::dynamic_lighting::VENDOR_ID;
use serde_json::{Value, json};
use tokio::{sync::Notify, time::advance};

use super::*;
use crate::session_native::service_client::tests::fixture_initial;

const VECTORS: &str = include_str!("../../../../tests/data/dynamic-lighting-agent-vectors.json");

fn vectors(set: &str) -> Vec<Value> {
    let root: Value = serde_json::from_str(VECTORS).unwrap();
    let rows = root[set].as_array().unwrap().clone();
    assert!(!rows.is_empty());
    rows
}

/// Let the loop run until it waits.
async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

/// The fixture status with the members the role reads.
fn status_value(inputs: &Value) -> Value {
    const FRAMES: &[u8] = include_bytes!("../../../../tests/fixtures/get-status-v95.frames");
    let request = i32::from_le_bytes(FRAMES[..4].try_into().unwrap()) as usize;
    let mut frame: Value = serde_json::from_slice(&FRAMES[4 + request + 4..]).unwrap();
    let mut status = frame["status"].take();
    status["deviceVerified"] = json!(inputs["verified"].as_bool().unwrap_or(true));
    status["controlAccess"] = json!(inputs["access"].as_i64().unwrap_or(0));
    status["firmware"] = match inputs["model"].as_str() {
        Some(model) => json!({"modelNumber": model}),
        None => Value::Null,
    };
    if let Some(advisory) = inputs.get("advisory") {
        status["windowsDynamicLightingAdvisory"] = advisory.clone();
    }
    status
}

fn update(inputs: &Value) -> StatusUpdate {
    let mut observation = fixture_initial().unwrap().1.into_observation();
    observation.snapshot = snapshot(inputs);
    StatusUpdate::Event(observation)
}

fn snapshot(inputs: &Value) -> Snapshot {
    serde_json::from_value(status_value(inputs)).unwrap()
}

fn connect(feed: &Feed, inputs: &Value) {
    publish(feed, Some(&snapshot(inputs)));
}

fn listed(model: &str) -> Value {
    json!({"model": model})
}

fn exact_array(product_id: u16) -> Endpoint {
    Endpoint {
        vendor_id: Some(VENDOR_ID),
        product_id: Some(product_id),
    }
}

/// Scripted Windows queries and Service around the loop under test. A `None`
/// answer fails.
#[derive(Clone)]
struct Rig {
    feed: Arc<Feed>,
    arrays: Rc<RefCell<Option<Vec<Endpoint>>>>,
    setting: Rc<Cell<Option<UserSetting>>>,
    reply: Rc<Cell<Option<u8>>>,
    array_reads: Rc<Cell<u32>>,
    setting_reads: Rc<Cell<u32>>,
    sent: Rc<RefCell<Vec<(&'static str, Advisory)>>>,
    /// While set, the next report waits for this before it is answered.
    gate: Rc<RefCell<Option<Rc<Notify>>>>,
    origin_lost: Rc<Cell<bool>>,
    notices: Rc<RefCell<Vec<Notice>>>,
}

impl Rig {
    /// One exact RZ09-0528 array, the switch on, and a Service that records.
    fn new() -> Self {
        Self {
            feed: Arc::default(),
            arrays: Rc::new(RefCell::new(Some(vec![exact_array(0x02C6)]))),
            setting: Rc::new(Cell::new(Some(UserSetting::Enabled))),
            reply: Rc::new(Cell::new(Some(wire::STORED))),
            array_reads: Rc::default(),
            setting_reads: Rc::default(),
            sent: Rc::default(),
            gate: Rc::default(),
            origin_lost: Rc::default(),
            notices: Rc::default(),
        }
    }

    async fn send(&self, array: &'static LampArray, advisory: Advisory) -> io::Result<u8> {
        self.sent.borrow_mut().push((array.model_number, advisory));
        let gate = self.gate.borrow_mut().take();
        if let Some(gate) = gate {
            gate.notified().await;
        }
        self.reply
            .get()
            .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))
    }

    async fn looping(&self) -> io::Result<()> {
        let sources = Sources {
            arrays: || {
                self.array_reads.set(self.array_reads.get() + 1);
                self.arrays
                    .borrow()
                    .clone()
                    .ok_or_else(|| io::Error::from_raw_os_error(5))
            },
            setting: || {
                self.setting_reads.set(self.setting_reads.get() + 1);
                self.setting
                    .get()
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
            },
        };
        poll(
            &self.feed,
            &sources,
            async |array, advisory| self.send(array, advisory).await,
            || match self.origin_lost.get() {
                false => Ok(()),
                true => Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            },
            |notice| self.notices.borrow_mut().push(notice),
        )
        .await
    }

    /// Run the loop beside `driver`; the loop ending first is a failure.
    async fn run(&self, driver: impl Future<Output = ()>) {
        tokio::select! {
            biased;
            () = driver => (),
            ended = self.looping() => panic!("the loop ended: {ended:?}"),
        }
    }

    fn sent(&self) -> Vec<(&'static str, Advisory)> {
        std::mem::take(&mut *self.sent.borrow_mut())
    }

    fn notices(&self) -> Vec<Notice> {
        std::mem::take(&mut *self.notices.borrow_mut())
    }
}

// The managed vectors.

#[test]
fn managed_eligibility_is_ours() {
    for row in vectors("eligibility") {
        let snapshot = snapshot(&row);
        let eligible = status::decode(&snapshot.dynamic_lighting())
            .unwrap()
            .eligible
            .map(|array| json!({"model": array.model_number, "productId": array.product_id}));
        assert_eq!(eligible.unwrap_or(Value::Null), row["expect"], "{row}");
    }
}

fn setting(value: &Value) -> UserSetting {
    match value.as_str().unwrap() {
        "NotConfigured" => UserSetting::NotConfigured,
        "Enabled" => UserSetting::Enabled,
        "Disabled" => UserSetting::Disabled,
        other => panic!("{other}"),
    }
}

#[test]
fn managed_classifications_are_ours() {
    for row in vectors("classifications") {
        let exact = usize::try_from(row["exact"].as_u64().unwrap()).unwrap();
        let advisory = classify(exact, setting(&row["setting"]));
        assert_eq!(
            json!(advisory.map(Advisory::wire)),
            row["expect"],
            "{exact} {}",
            row["setting"]
        );
    }
}

#[test]
fn the_request_is_what_managed_writes() {
    for row in vectors("requests") {
        let digits: String = row["request"].as_str().unwrap().replace('-', "");
        let request = wire::Request {
            request_id: u128::from_str_radix(&digits, 16).unwrap().to_be_bytes(),
            model_number: openblade_domain::dynamic_lighting::find(row["model"].as_str())
                .unwrap()
                .model_number,
            advisory: Advisory::from_wire(row["advisory"].as_i64().unwrap()).unwrap(),
        };
        assert_eq!(request.request_id_text(), row["request"].as_str().unwrap());
        assert_eq!(
            String::from_utf8(request.encode().unwrap()).unwrap(),
            row["expect"].as_str().unwrap()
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
}

/// Every step of managed's loop, with the interval it asks for checked to the
/// millisecond.
#[tokio::test(start_paused = true)]
async fn managed_loops_are_ours() {
    const STEP: Duration = Duration::from_millis(1);
    for row in vectors("loops") {
        let rig = Rig::new();
        let name = row["name"].as_str().unwrap();
        rig.run(async {
            let mut interval = None;
            let mut product = 0;
            let expected = row["expect"].as_array().unwrap();
            let steps = row["steps"].as_array().unwrap();
            assert_eq!(steps.len(), expected.len());
            for (step, expect) in steps.iter().zip(expected) {
                if let Some(array) =
                    openblade_domain::dynamic_lighting::find(step["status"]["model"].as_str())
                {
                    product = array.product_id;
                }
                if let Some(exact) = step.get("exact") {
                    *rig.arrays.borrow_mut() = exact
                        .as_u64()
                        .map(|exact| vec![exact_array(product); usize::try_from(exact).unwrap()]);
                }
                if let Some(value) = step.get("setting") {
                    rig.setting.set((value != "failed").then(|| setting(value)));
                }
                if let Some(reply) = step.get("reply") {
                    rig.reply
                        .set(reply.as_u64().map(|reply| u8::try_from(reply).unwrap()));
                }
                let reads = rig.array_reads.get();
                if step.get("elapse").is_some() {
                    let interval: Duration = interval.take().unwrap();
                    advance(interval - STEP).await;
                    settle().await;
                    assert_eq!(rig.array_reads.get(), reads, "{name}: early");
                    advance(STEP).await;
                } else if step.get("reconnect").is_some() {
                    publish_status(&rig.feed, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
                } else {
                    connect(&rig.feed, &step["status"]);
                }
                settle().await;
                assert_eq!(
                    rig.array_reads.get() - reads,
                    u32::try_from(expect["observed"].as_array().unwrap().len()).unwrap(),
                    "{name}: {step}"
                );
                if let Some(observed) = expect["observed"].get(0) {
                    assert_eq!(*observed, json!(product), "{name}");
                }
                let sent: Vec<Value> = rig
                    .sent()
                    .into_iter()
                    .map(|(model, advisory)| json!({"model": model, "advisory": advisory.wire()}))
                    .collect();
                assert_eq!(json!(sent), expect["sent"], "{name}: {step}");
                if let Some(seconds) = expect["intervals"].get(0) {
                    interval = Some(Duration::from_secs(seconds.as_u64().unwrap()));
                }
            }
            // The last interval too, unless nothing is being observed.
            let last = expected.last().unwrap();
            if let (Some(interval), Some(_)) = (interval, last["intervals"].get(0)) {
                let reads = rig.array_reads.get();
                advance(interval - STEP).await;
                settle().await;
                assert_eq!(rig.array_reads.get(), reads, "{name}: early");
                advance(STEP).await;
                settle().await;
                assert_eq!(rig.array_reads.get(), reads + 1, "{name}: late");
            }
        })
        .await;
    }
}

// The published status.

#[test]
fn an_undefined_advisory_and_a_lost_origin_leave_nothing_to_observe() {
    let feed = Feed::default();
    connect(&feed, &listed("RZ09-0528"));
    assert_eq!(feed.observe().unwrap().array.product_id, 0x02C6);
    // The subscription's first status is a status like any other.
    publish_status(
        &feed,
        &StatusUpdate::Opened(fixture_initial().unwrap().1),
        || Ok(()),
    )
    .unwrap();
    assert_eq!(feed.observe(), None, "the fixture's laptop is not listed");
    publish_status(&feed, &update(&listed("RZ09-0528")), || Ok(())).unwrap();
    assert!(feed.observe().is_some());
    for undefined in [json!(3), json!(-1), json!("off"), json!(1.5), Value::Null] {
        connect(&feed, &listed("RZ09-0528"));
        assert!(feed.observe().is_some());
        connect(
            &feed,
            &json!({"model": "RZ09-0528", "advisory": undefined.clone()}),
        );
        assert_eq!(feed.observe(), None, "{undefined}");
    }
    connect(&feed, &listed("RZ09-0528"));
    assert!(feed.observe().is_some());
    let error = publish_status(&feed, &update(&listed("RZ09-0528")), || {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    })
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(feed.observe(), None);
}

// Failure and recovery the vectors do not cover.

#[tokio::test(start_paused = true)]
async fn a_change_during_a_report_is_observed_at_once() {
    let rig = Rig::new();
    let gate = Rc::new(Notify::new());
    *rig.gate.borrow_mut() = Some(Rc::clone(&gate));
    rig.run(async {
        connect(&rig.feed, &listed("RZ09-0528"));
        settle().await;
        assert_eq!(rig.sent(), [("RZ09-0528", Advisory::MayControl)]);
        // The connection drops and returns while the report is outstanding.
        publish_status(&rig.feed, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
        connect(&rig.feed, &listed("RZ09-0528"));
        settle().await;
        assert!(rig.sent().is_empty(), "one report at a time");
        gate.notify_one();
        settle().await;
        assert_eq!(rig.sent(), [("RZ09-0528", Advisory::MayControl)]);
    })
    .await;
}

#[test]
fn an_observation_for_an_earlier_connection_is_not_reported() {
    let feed = Feed::default();
    connect(&feed, &listed("RZ09-0528"));
    let first = feed.observe().unwrap();
    assert!(feed.current(first.generation));
    assert!(feed.wants(first.generation, Advisory::MayControl));
    publish_status(&feed, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    assert!(!feed.current(first.generation));
    connect(&feed, &listed("RZ09-0528"));
    let second = feed.observe().unwrap();
    assert_ne!(first.generation, second.generation);
    assert!(!feed.wants(first.generation, Advisory::MayControl));
    // A published advisory alone changes neither the generation nor the wait.
    let changes = feed.subscribe();
    connect(&feed, &json!({"model": "RZ09-0528", "advisory": 2}));
    assert_eq!(feed.observe(), Some(second));
    assert!(!changes.has_changed().unwrap());
    assert!(!feed.wants(second.generation, Advisory::MayControl));
    assert!(feed.wants(second.generation, Advisory::Off));
}

/// The model changes while the arrays are being enumerated: what was seen
/// belongs to the earlier model.
#[tokio::test(start_paused = true)]
async fn a_model_change_during_the_enumeration_drops_the_observation() {
    let rig = Rig::new();
    let feed = Arc::clone(&rig.feed);
    let reads = Cell::new(0);
    let sources = Sources {
        arrays: || {
            reads.set(reads.get() + 1);
            if reads.get() == 1 {
                connect(&feed, &listed("RZ09-0529"));
                return Ok(vec![exact_array(0x02C6)]);
            }
            Ok(vec![exact_array(0x02C7)])
        },
        setting: || Ok(UserSetting::Enabled),
    };
    let notices = RefCell::new(Vec::new());
    connect(&rig.feed, &listed("RZ09-0528"));
    let looping = poll(
        &rig.feed,
        &sources,
        async |array, advisory| rig.send(array, advisory).await,
        || Ok(()),
        |notice| notices.borrow_mut().push(notice),
    );
    tokio::select! {
        biased;
        () = settle() => (),
        ended = looping => panic!("the loop ended: {ended:?}"),
    }
    assert_eq!(rig.sent(), [("RZ09-0529", Advisory::MayControl)]);
    assert_eq!(*notices.borrow(), [Notice::Observed { exact: 1 }]);
}

#[tokio::test(start_paused = true)]
async fn an_unidentified_array_is_a_failure_only_when_no_exact_one_is_present() {
    let rig = Rig::new();
    let unidentified = Endpoint {
        vendor_id: Some(VENDOR_ID),
        product_id: None,
    };
    *rig.arrays.borrow_mut() = Some(vec![unidentified]);
    rig.run(async {
        connect(&rig.feed, &listed("RZ09-0528"));
        settle().await;
        assert!(rig.sent().is_empty(), "a missing array is never inferred");
        assert_eq!(rig.notices(), [Notice::UnidentifiedArray]);
        *rig.arrays.borrow_mut() = Some(vec![unidentified, exact_array(0x02C6)]);
        advance(FAILURE_RETRY_INTERVAL).await;
        settle().await;
        assert_eq!(rig.sent(), [("RZ09-0528", Advisory::MayControl)]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_repeated_failure_is_one_notice_until_it_clears() {
    let rig = Rig::new();
    *rig.arrays.borrow_mut() = None;
    rig.run(async {
        connect(&rig.feed, &listed("RZ09-0528"));
        for _ in 0..3 {
            settle().await;
            advance(FAILURE_RETRY_INTERVAL).await;
        }
        assert_eq!(rig.notices(), [Notice::ObservationFailed(Some(5))]);
        assert_eq!(rig.setting_reads.get(), 0);
        *rig.arrays.borrow_mut() = Some(vec![exact_array(0x02C6)]);
        rig.reply.set(Some(2));
        settle().await;
        for _ in 0..3 {
            advance(OBSERVATION_INTERVAL).await;
            settle().await;
        }
        assert_eq!(
            rig.notices(),
            [Notice::Observed { exact: 1 }, Notice::NotRecorded(2)]
        );
        rig.setting.set(None);
        advance(OBSERVATION_INTERVAL).await;
        settle().await;
        rig.setting.set(Some(UserSetting::Enabled));
        rig.reply.set(None);
        advance(FAILURE_RETRY_INTERVAL).await;
        settle().await;
        assert_eq!(
            rig.notices(),
            [
                Notice::SettingUnreadable(None),
                Notice::RequestFailed(io::ErrorKind::TimedOut)
            ]
        );
        // A success clears the failure, so the same one is news again.
        rig.reply.set(Some(wire::STORED));
        advance(FAILURE_RETRY_INTERVAL).await;
        settle().await;
        rig.reply.set(None);
        advance(OBSERVATION_INTERVAL).await;
        settle().await;
        assert_eq!(
            rig.notices(),
            [Notice::RequestFailed(io::ErrorKind::TimedOut)]
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_lost_origin_ends_the_role_before_it_looks() {
    let rig = Rig::new();
    rig.origin_lost.set(true);
    connect(&rig.feed, &listed("RZ09-0528"));
    let error = rig.looping().await.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(rig.array_reads.get(), 0);
}
