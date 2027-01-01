//! An ObserveState on a read lane another job holds
//! (`ReadSource::enter_observation`): the client's request takes its turn, as
//! managed's observation waits for its operation gate, and reads only under
//! an admission still current after the wait.
use super::read_worker_restart::release_held_read;
use super::*;

fn observe_state(n: u32) -> Value {
    json!({"operation":"observeState","version":95,"requestId":format!("eeeeeeee-bbbb-cccc-dddd-{n:012}"),"includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0})
}

/// The observation readiness creates for an ObserveState, with a deadline the
/// host's delays do not reach.
pub(super) async fn client_observation(rig: &Rig) -> Observation {
    let request: crate::service_status::StatusRequest =
        serde_json::from_value(observe_state(9)).unwrap();
    let mut source = rig.source.lock().await;
    request.scope_observe_state(|| source.observe_performance(USER, Instant::now() + HANG_GUARD))
}

/// Polls `reply` for long enough that a refusal would have arrived.
pub(super) async fn unanswered(reply: impl std::future::Future) {
    tokio::select! {
        _ = reply => panic!("answered while the lane is held"),
        () = tokio::time::sleep(Duration::from_millis(50)) => {}
    }
}

/// The Service owes itself one read as it starts (`verify_device`), so the
/// first client can find it in flight. That is no fault: the observation
/// waits for it and is answered with a read of its own.
#[tokio::test]
async fn the_first_observation_waits_for_the_read_the_service_starts_with() {
    let rig = Rig::new(MemoryFiles::default());
    let events: Events = Rc::default();
    let controls = Controls::new();
    let (mut ports, tx) = ports(Fault::None, &events);
    ports.source = rig.source.clone();
    let held = Arc::new(AtomicBool::new(false));
    let holding = {
        let mut state = rig.port.state.lock().unwrap();
        state.held_read = Some(held.clone());
        state.holding.clone()
    };
    let service = lifecycle(&controls, Ok(ports), &events, || {});
    let exercise = async {
        // No client has asked for anything: the held read is the Service's.
        tokio::time::timeout(HANG_GUARD, holding.notified())
            .await
            .unwrap();
        let opened = rig.port.state.lock().unwrap().opened;
        let first = outer_request(&tx, observe_state(1));
        tokio::pin!(first);
        unanswered(&mut first).await;
        assert_eq!(rig.port.state.lock().unwrap().opened, opened);
        release_held_read(&rig, &held);
        let reply = first.await;
        assert_eq!(reply["success"], true, "{reply}");
        assert!(reply["status"]["confirmedState"].is_object(), "{reply}");
        assert!(rig.port.state.lock().unwrap().opened > opened);
        rig.origin.stop();
        assert_eq!(
            controls.handle(windows_sys::Win32::System::Services::SERVICE_CONTROL_STOP),
            0
        );
    };
    let (result, ()) = tokio::join!(service, exercise);
    result.unwrap();
    assert!(!events.borrow().contains(&"failed"));
}

/// An observation that arrives during a write waits for its settlement and
/// then reads what the write left.
#[tokio::test]
async fn an_observation_behind_a_write_reads_what_it_left() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    let held = Arc::new(AtomicBool::new(false));
    let holding = {
        let mut state = rig.port.state.lock().unwrap();
        state.held_write = Some((1, held.clone()));
        state.holding.clone()
    };
    let write = rig.set(1, value(1, 1));
    tokio::pin!(write);
    tokio::select! {
        reply = &mut write => panic!("the held write completed: {reply}"),
        entered = tokio::time::timeout(HANG_GUARD, holding.notified()) => entered.unwrap(),
    }
    let mut observation = client_observation(&rig).await;
    unanswered(&mut observation).await;
    held.store(true, Ordering::Release);
    let (write, observation) = tokio::join!(write, observation);
    assert_eq!(write["result"]["status"], 1, "{write}");
    let status = serde_json::to_value(observation.unwrap().expect("a fresh read")).unwrap();
    assert_eq!(status["confirmedState"]["performance"], 1);
    rig.stop().await;
}

/// A suspend during the wait ends the read admission the request arrived
/// under: the observation is refused and starts no job.
#[tokio::test]
async fn a_suspend_during_the_wait_refuses_the_observation_unread() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    let held = Arc::new(AtomicBool::new(false));
    let holding = {
        let mut state = rig.port.state.lock().unwrap();
        state.held_read = Some(held.clone());
        state.holding.clone()
    };
    // One of the Service's own reads: outside any ObserveState.
    let own = rig
        .source
        .lock()
        .await
        .observe_performance(USER, Instant::now() + HANG_GUARD);
    tokio::pin!(own);
    tokio::select! {
        _ = &mut own => panic!("the held read returned"),
        () = holding.notified() => {}
    }
    let mut observation = client_observation(&rig).await;
    unanswered(&mut observation).await;
    let opened = rig.port.state.lock().unwrap().opened;
    rig.custody.lifecycle.ingress(
        windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT,
        4,
    );
    release_held_read(&rig, &held);
    let (own, observation) = tokio::join!(own, observation);
    assert!(own.unwrap().is_none(), "lost its admission");
    assert!(observation.unwrap().is_none(), "refused");
    assert_eq!(rig.port.state.lock().unwrap().opened, opened);
}

/// Only an ObserveState queues. The Service's own read that finds the lane
/// held is refused at once, and its loop asks again.
#[tokio::test]
async fn the_service_s_own_read_never_queues() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    let lane = rig.reader.read_lane_for_tests();
    let held = lane.lock().await;
    let mut own = rig
        .source
        .lock()
        .await
        .observe_performance(USER, Instant::now() + HANG_GUARD);
    std::future::poll_fn(|cx| {
        assert!(
            matches!(own.as_mut().poll(cx), Poll::Ready(Ok(None))),
            "refused at once"
        );
        Poll::Ready(())
    })
    .await;
    drop(held);
    assert!(rig.observe(Duration::from_secs(2)).await.unwrap().is_some());
    rig.stop().await;
}

/// Readings are ordered by when their job held the lane, not by when a write
/// stores its own: a write's earlier reading neither discards nor replaces a
/// later observation, and a later one still discards an earlier observation.
#[tokio::test]
async fn a_write_s_reading_yields_to_a_later_observation_only() {
    let rig = Rig::new(MemoryFiles::default());
    fresh_observe(&rig).await;
    let earlier = rig.observe(HANG_GUARD).await.unwrap().expect("a reading");
    for later_write in [false, true] {
        let held = Arc::new(AtomicBool::new(false));
        let holding = {
            let mut state = rig.port.state.lock().unwrap();
            state.held_read = Some(held.clone());
            state.holding.clone()
        };
        let mut observation = client_observation(&rig).await;
        tokio::select! {
            _ = &mut observation => panic!("the held read returned"),
            () = holding.notified() => {}
        }
        let stored = if later_write {
            let taken = Instant::now();
            rig.source
                .lock()
                .await
                .publications()
                .unwrap()
                .borrow()
                .active
                .clone()
                .with_mailbox_read(
                    openblade_domain::thermal_observation::ObservedPerformance::BalancedAutomatic,
                    crate::service_status::ReadConfirmation::new(taken, taken + HANG_GUARD, || {
                        true
                    }),
                )
        } else {
            earlier.clone()
        };
        rig.reader.retain_mutation(&stored);
        release_held_read(&rig, &held);
        assert_eq!(observation.await.unwrap().is_none(), later_write);
        let completed = rig.reader.last_completed_for_tests();
        rig.reader.retain_mutation(&earlier);
        assert_eq!(rig.reader.last_completed_for_tests(), completed, "kept");
    }
    rig.stop().await;
}
