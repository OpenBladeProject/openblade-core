//! What the status says of a write that nobody waits for any more, of a write
//! worker that never confirms its stop, and of change requests on a laptop
//! that does not answer. Each one blocks and says why, and ends with its
//! cause. The GPU clock doubt is beside its lane's tests (`gpu_clock_tuning`).
use super::*;

/// `writesBlocked`, `unconfirmedWrites` and `controlsOffReason`, as a client
/// that only asks for the status reads them.
pub(super) async fn shown(rig: &Rig) -> (bool, Value, u64) {
    let reply = rig.get().await;
    let status = &reply["status"];
    assert_eq!(status["deviceVerified"], true, "{reply}");
    (
        status["writesBlocked"].as_bool().unwrap(),
        status["unconfirmedWrites"].clone(),
        status["controlsOffReason"].as_u64().unwrap(),
    )
}

/// `ControlsOff::ChangeUnconfirmed`.
const CHANGE_UNCONFIRMED: u64 = 4;
/// `ControlsOff::LaptopReadUnavailable`.
const READ_UNAVAILABLE: u64 = 6;

/// Nothing blocks and nothing is named.
pub(super) fn open() -> (bool, Value, u64) {
    (false, json!([]), 0)
}

fn writes(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().writes
}

/// Drops `request` while its `nth` setter from now is held in the driver, as
/// the request's deadline does (`serve_mutation`), and gives what lets that
/// setter go. The write blocks and names nothing before it is dropped.
pub(super) async fn cut<T>(
    rig: &Rig,
    nth: usize,
    request: impl std::future::Future<Output = T>,
) -> Arc<AtomicBool> {
    let before = shown(rig).await;
    let running = async || {
        assert_eq!(shown(rig).await, before, "a running write is not in doubt");
    };
    cut_after(rig, nth, request, running).await
}

/// `cut`, with `running` run while the setter is held and still waited for.
async fn cut_after<T>(
    rig: &Rig,
    nth: usize,
    request: impl std::future::Future<Output = T>,
    running: impl AsyncFnOnce(),
) -> Arc<AtomicBool> {
    let release = Arc::new(AtomicBool::new(false));
    let holding = {
        let mut state = rig.port.state.lock().unwrap();
        state.held_write = Some((state.writes + nth, release.clone()));
        state.holding.clone()
    };
    tokio::pin!(request);
    tokio::select! {
        _ = &mut request => panic!("the request ended before its held setter"),
        held = tokio::time::timeout(HANG_GUARD, holding.notified()) => held.unwrap(),
    }
    running().await;
    release
}

/// The setter in the driver ends, and its worker with it.
pub(super) async fn let_go(rig: &Rig, release: &AtomicBool) {
    release.store(true, Ordering::Release);
    let end = std::time::Instant::now() + HANG_GUARD;
    loop {
        {
            let state = rig.port.state.lock().unwrap();
            if state.opened == state.retired {
                break;
            }
        }
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    // Later jobs keep the test's clock again.
    rig.port.state.lock().unwrap().held_write = None;
}

/// A row its request left blocks and names its subsystem from then on: while
/// the setter is still in the driver, once it has ended, and after the reading
/// that retires its worker, whoever asks.
async fn stays_in_doubt(rig: &Rig, release: &AtomicBool, subsystem: i32, reason: u64) {
    let doubt = (true, json!([subsystem]), reason);
    assert_eq!(shown(rig).await, doubt, "in the driver");
    let_go(rig, release).await;
    assert_eq!(shown(rig).await, doubt, "ended");
    assert_eq!(fresh_observe(rig).await["success"], true);
    assert_eq!(shown(rig).await, doubt, "read");
}

#[tokio::test]
async fn a_cut_performance_request_blocks_and_names_its_row() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    // The pair's second setter: a laptop with half a pair gives no reading.
    let release = cut(&rig, 2, rig.set(1, value(1, 1))).await;
    stays_in_doubt(&rig, &release, 0, CHANGE_UNCONFIRMED).await;
    let _ = rig.drain().await;
}

/// The next writers find the same: each is refused before it sends anything,
/// and none of the refusals opens the status.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[tokio::test]
async fn the_writers_after_a_cut_request_are_refused_and_change_no_status() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    let release = cut(&rig, 1, rig.set(1, value(1, 1))).await;
    let_go(&rig, &release).await;
    let (doubt, sent) = (shown(&rig).await, writes(&rig));
    assert_eq!(doubt, (true, json!([0]), CHANGE_UNCONFIRMED));
    let control = rig
        .request(json!({"operation":"applyOneShotLaptopControl","version":95,"requestId":"aaaaaaaa-bbbb-cccc-1111-000000000031","value":{"control":3,"enabled":true,"functionKeyMode":null}}))
        .await;
    assert_eq!(control["result"]["status"], 2, "{control}");
    assert_eq!(shown(&rig).await, doubt);
    let next = rig.set(2, value(2, 1)).await;
    assert_eq!(next["result"]["status"], 2, "{next}");
    assert_eq!(shown(&rig).await, doubt);
    assert_eq!(writes(&rig), sent);
    assert!(rig.port.state.lock().unwrap().one_shot_sent.is_empty());
    let _ = rig.drain().await;
}

/// The product cuts it at its deadline, with the client still connected.
#[tokio::test]
async fn a_request_the_service_cut_at_its_deadline_blocks_and_names_its_row() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    let (payload, holding, release) = disconnect::held_performance(&rig);
    if let Some((nth, _)) = &mut rig.port.state.lock().unwrap().held_write {
        *nth = 2;
    }
    let (mut client, server) = duplex(65536);
    let publications = rig.source.lock().await.publications();
    let served = serve_connection(
        Box::new(SidStream {
            inner: test_stream(server, USER, Fault::None),
            sid: SID.to_owned(),
        }),
        rig.source.clone(),
        publications,
        Rc::new(Subscriptions::new(2)),
    );
    let (served, ()) = tokio::time::timeout(HANG_GUARD, async {
        tokio::join!(served, async {
            crate::service_frame::write_payload(&mut client, &payload)
                .await
                .unwrap();
            holding.notified().await;
            assert_eq!(shown(&rig).await, open());
        })
    })
    .await
    .expect("the request ends at its deadline");
    assert!(served.is_err(), "{served:?}");
    stays_in_doubt(&rig, &release, 0, CHANGE_UNCONFIRMED).await;
    drop(client);
    let _ = rig.drain().await;
}

/// A fan row gives no reason while the Service's own look at the fans may still
/// settle it, and that look ends the block.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn a_cut_fan_request_blocks_until_a_look_at_the_fans_settles_it() {
    let rig = fan_rig(2, 0);
    fresh_observe(&rig).await;
    let release = cut(&rig, 1, rig.request(fan_request(104, Some(1), 3700))).await;
    let doubt = (true, json!([1]), 0);
    assert_eq!(shown(&rig).await, doubt);
    let_go(&rig, &release).await;
    assert_eq!(shown(&rig).await, doubt);
    // The firmware did not take the setter.
    rig.port.state.lock().unwrap().fans = [0; 2];
    assert_eq!(fresh_observe(&rig).await["success"], true);
    assert_eq!(shown(&rig).await, doubt, "an observation settles no row");
    fan_settlement::look(&rig).await;
    assert!(!rig.storage.pending());
    assert_eq!(shown(&rig).await, open());
    rig.stop().await;
}

#[cfg(feature = "service-battery-policy-v1")]
#[tokio::test]
async fn a_cut_battery_request_blocks_and_names_its_row() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    let policy = battery_request(1, "setBatteryPolicy", json!({"chargeLimitPercent":60}));
    let release = cut(&rig, 1, rig.request(policy)).await;
    stays_in_doubt(&rig, &release, 2, CHANGE_UNCONFIRMED).await;
    let _ = rig.drain().await;
}

/// A temporary full charge, and the cancel the Service sends by itself once
/// Windows runs on battery.
#[cfg(feature = "service-temporary-charge-v1")]
#[tokio::test]
async fn a_cut_temporary_charge_blocks_and_names_its_row() {
    let charge = || battery_request(2, "setFullChargeOverride", json!(true));
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    let release = cut(&rig, 1, rig.request(charge())).await;
    stays_in_doubt(&rig, &release, 2, CHANGE_UNCONFIRMED).await;
    let _ = rig.drain().await;

    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    let reply = rig.request(charge()).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    rig.port.state.lock().unwrap().actual = 0;
    rig.metadata.store(1, Ordering::Release);
    rig.custody.lifecycle.ingress(
        windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT,
        10,
    );
    fresh_observe(&rig).await;
    // The tick holds the source, so no status is asked for meanwhile.
    let release = cut_after(&rig, 1, rig.process_power_source(), async || {}).await;
    stays_in_doubt(&rig, &release, 2, CHANGE_UNCONFIRMED).await;
    let _ = rig.drain().await;
}

/// A write job that ended in an error, with and without a port, leaves a
/// worker that never confirms its stop: nothing reads or writes the laptop
/// again. The status says so at once and keeps saying it, with the row that
/// job left named beside it.
#[tokio::test]
async fn a_sealed_write_worker_blocks_and_says_so_until_the_restart() {
    for (never_opened, unconfirmed) in [(true, json!([])), (false, json!([0]))] {
        let rig = Rig::new(MemoryFiles::default());
        fresh_observe(&rig).await;
        assert_eq!(shown(&rig).await, open());
        {
            let mut state = rig.port.state.lock().unwrap();
            state.mutation_worker_error = Some(Arc::new(|| io::Error::other("injected")));
            if never_opened {
                state.mutation_open_fails = 1;
            } else {
                // The second setter is refused, which leaves the first one's row.
                state.fail_write = Some(2);
            }
        }
        let reply = rig.set(1, value(1, 1)).await;
        assert_ne!(reply["result"]["status"], 1, "{reply}");
        rig.port.state.lock().unwrap().mutation_worker_error = None;
        let sealed = (true, unconfirmed, READ_UNAVAILABLE);
        assert_eq!(shown(&rig).await, sealed);
        for _ in 0..5 {
            assert_eq!(fresh_observe(&rig).await["success"], false);
            assert_eq!(shown(&rig).await, sealed);
        }
        let sent = writes(&rig);
        let next = rig.set(2, value(2, 1)).await;
        assert_ne!(next["result"]["status"], 1, "{next}");
        assert_eq!(writes(&rig), sent);
        assert_eq!(shown(&rig).await, sealed);
        assert!(rig.drain().await.is_err());
    }
}

/// A read worker that a change finds without a confirmed stop is lost as much
/// as one an observation finds.
#[tokio::test]
async fn a_read_worker_that_a_change_cannot_stop_is_named() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    rig.port.state.lock().unwrap().read_worker_error =
        Some(Arc::new(|| io::Error::other("injected")));
    let held = Arc::new(AtomicBool::new(false));
    read_worker_restart::abandon_held_read(&rig, &held).await;
    let release = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        read_worker_restart::release_held_read(&rig, &held);
    };
    let (reply, ()) = tokio::join!(rig.set(1, value(1, 1)), release);
    assert_ne!(reply["result"]["status"], 1, "{reply}");
    rig.port.state.lock().unwrap().read_worker_error = None;
    assert_eq!(shown(&rig).await, (true, json!([]), READ_UNAVAILABLE));
    assert_eq!(writes(&rig), 0);
}

/// The seal is found by whoever drains the job when its own request has gone.
#[tokio::test]
async fn a_write_worker_that_fails_after_its_request_was_cut_is_sealed_too() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    rig.port.state.lock().unwrap().mutation_worker_error =
        Some(Arc::new(|| io::Error::other("injected")));
    let release = cut(&rig, 1, rig.set(1, value(1, 1))).await;
    assert_eq!(
        shown(&rig).await,
        (true, json!([0]), CHANGE_UNCONFIRMED),
        "nobody has asked the worker yet"
    );
    let_go(&rig, &release).await;
    assert_eq!(fresh_observe(&rig).await["success"], false);
    assert_eq!(shown(&rig).await, (true, json!([0]), READ_UNAVAILABLE));
    assert!(rig.drain().await.is_err());
}

/// The paired thermal getter.
pub(super) const THERMAL: (u8, u8, usize) = (13, 0x82, 0);

async fn observation_reason(rig: &Rig) -> u64 {
    rig.get().await["status"]["observationReason"]
        .as_u64()
        .unwrap()
}

/// Each change request whose own reading the laptop leaves unanswered is a
/// failed reading, once however many requests its job sent: two name the
/// reason, the third blocks, and one reading that succeeds ends both.
#[tokio::test]
async fn requests_a_silent_laptop_leaves_unanswered_block_at_the_third() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    rig.port.state.lock().unwrap().silent = vec![THERMAL];
    for (n, reason, blocked) in [(1, 2, false), (2, 2, false), (3, 0, true), (4, 0, true)] {
        let reply = rig.set(n, value(1, 1)).await;
        assert_ne!(reply["result"]["status"], 1, "{reply}");
        assert_eq!(shown(&rig).await, (blocked, json!([]), 0), "{n}");
        assert_eq!(observation_reason(&rig).await, reason, "{n}");
    }
    assert_eq!(writes(&rig), 0);
    rig.port.state.lock().unwrap().silent.clear();
    assert_eq!(fresh_observe(&rig).await["success"], true);
    assert_eq!(shown(&rig).await, open());
    assert_eq!(observation_reason(&rig).await, 0);
    rig.stop().await;
}

/// One observation with `budget`, dropped after `patience` as its caller's end
/// drops it, while it still waits.
async fn dropped_observation(rig: &Rig, budget: Duration, patience: Duration) {
    let now = Instant::now();
    let observation = rig
        .source
        .lock()
        .await
        .observe_performance(USER, now + budget);
    let ended = tokio::time::timeout_at(now + patience.min(budget), observation).await;
    assert!(ended.is_err(), "it waits for the worker");
}

/// A worker that stays in the driver, a write job's or the reader a change
/// tried to stop, ends no stop, so nothing can be read or changed. Each
/// observation that its deadline ends in that wait is a failed reading: the
/// third blocks, as for a silent laptop. One whose caller left or gave it too
/// little time is none. The block ends once the worker is back and a reading
/// succeeds, and nothing is sent meanwhile.
#[tokio::test]
async fn observations_a_stuck_worker_holds_up_block_at_the_third() {
    use crate::installed::readiness::mailbox_read::STUCK_WORKER as STUCK;
    for writer in [true, false] {
        let rig = Rig::new(MemoryFiles::default());
        fresh_observe(&rig).await;
        let release = Arc::new(AtomicBool::new(false));
        rig.port.state.lock().unwrap().held_read = Some(release.clone());
        let sent = || rig.port.state.lock().unwrap().sent.len();
        let idle = sent();
        let in_driver = async {
            while sent() == idle {
                tokio::task::yield_now().await;
            }
        };
        if writer {
            tokio::select! {
                _ = rig.set(1, value(1, 1)) => panic!("the change passed its held reading"),
                held = tokio::time::timeout(HANG_GUARD, in_driver) => held.unwrap(),
            }
        } else {
            // The reader, whose observation's caller leaves.
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut source = rig.source.lock().await;
            let observation = source.observe_performance(USER, deadline);
            drop(source);
            tokio::select! {
                _ = observation => panic!("the held reading ended"),
                held = tokio::time::timeout(HANG_GUARD, in_driver) => held.unwrap(),
            }
            let stopping = async {
                while rig.reader.idle_for_tests() {
                    tokio::task::yield_now().await;
                }
            };
            tokio::select! {
                _ = rig.set(1, value(1, 1)) => panic!("the change passed the held reader"),
                stops = tokio::time::timeout(HANG_GUARD, stopping) => stops.unwrap(),
            }
        }
        assert_eq!(shown(&rig).await, open(), "{writer}");
        for _ in 0..3 {
            dropped_observation(&rig, STUCK / 4, STUCK).await;
            dropped_observation(&rig, STUCK * 8, STUCK + STUCK / 4).await;
        }
        assert_eq!(shown(&rig).await, open(), "{writer}");
        assert_eq!(observation_reason(&rig).await, 0, "{writer}");
        let held = sent();
        for (reason, blocked) in [(2, false), (2, false), (0, true)] {
            dropped_observation(&rig, STUCK + STUCK / 4, STUCK * 2).await;
            assert_eq!(shown(&rig).await, (blocked, json!([]), 0), "{writer}");
            assert_eq!(observation_reason(&rig).await, reason, "{writer}");
        }
        assert_eq!(fresh_observe(&rig).await["success"], false);
        assert_eq!(shown(&rig).await, (true, json!([]), 0), "{writer}");
        assert_eq!((sent(), writes(&rig)), (held, 0), "{writer}");
        let_go(&rig, &release).await;
        rig.port.state.lock().unwrap().held_read = None;
        assert_eq!(fresh_observe(&rig).await["success"], true);
        assert_eq!(shown(&rig).await, open(), "{writer}");
        assert_eq!(observation_reason(&rig).await, 0, "{writer}");
        assert_eq!(writes(&rig), 0);
        rig.stop().await;
    }
}

/// A setter the laptop leaves unanswered puts its row in doubt. It is no failed
/// reading, so no transient reason hides what is unconfirmed.
#[tokio::test]
async fn an_unanswered_setter_is_no_failed_reading() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    rig.port.state.lock().unwrap().fail_write = Some(1);
    let reply = rig.set(1, value(1, 1)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!(shown(&rig).await, (true, json!([0]), CHANGE_UNCONFIRMED));
    assert_eq!(observation_reason(&rig).await, 0);
}

/// A change that is confirmed read the laptop, so it ends what the failed ones
/// before it counted.
#[tokio::test]
async fn a_confirmed_change_ends_the_count_of_unanswered_requests() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    for round in 0..3u8 {
        rig.port.state.lock().unwrap().silent = vec![THERMAL];
        for n in 1..=2 {
            rig.set(round * 3 + n, value(1, 1)).await;
        }
        assert_eq!(observation_reason(&rig).await, 2, "{round}");
        rig.port.state.lock().unwrap().silent.clear();
        let preset = 1 + i32::from(round % 2);
        let reply = rig.set(round * 3 + 3, value(preset, 1)).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        assert_eq!(shown(&rig).await, open(), "{round}");
        assert_eq!(observation_reason(&rig).await, 0, "{round}");
    }
    rig.stop().await;
}

/// A request that sent nothing says nothing about the laptop, whatever refused
/// it: its admission, or a job that could not start.
#[tokio::test]
async fn a_request_refused_before_it_sends_counts_nothing() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    let exchanged = || rig.port.state.lock().unwrap().sent.len();
    let before = exchanged();
    for n in 1..=4 {
        rig.custody.activation_refusal.store(1, Ordering::Release);
        let reply = rig.set(n, value(1, 1)).await;
        assert_ne!(reply["result"]["status"], 1, "{reply}");
    }
    rig.custody.activation_refusal.store(0, Ordering::Release);
    for n in 5..=8 {
        rig.port.state.lock().unwrap().mutation_open_fails = 1;
        let reply = rig.set(n, value(1, 1)).await;
        assert_ne!(reply["result"]["status"], 1, "{reply}");
        assert_eq!(rig.port.state.lock().unwrap().mutation_open_fails, 0);
    }
    assert_eq!(exchanged(), before);
    assert_eq!(shown(&rig).await, open());
    assert_eq!(observation_reason(&rig).await, 0);
    rig.stop().await;
}
