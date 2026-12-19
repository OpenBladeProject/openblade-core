//! The microphone mute role over a scripted Core Audio watch, a scripted
//! Service and the paused clock. No test reaches Windows, a pipe or Core Audio.
//!
//! The machine's own cases (when to send again, give up or wait for the next
//! status) are covered once, in the lighting input tests that run the playback
//! indicator; these tests cover what the microphone role decides: its
//! eligibility, its request, what its feed hands the shared loop and how its
//! state follows the watch.
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::Future,
    io,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use openblade_platform_windows::{
    agent_diagnostics::{LightingInputNotice as Notice, LightingInputRole as Role},
    lighting_input::mute::{Event, Source, microphone_state},
};
use serde_json::{Value, json};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};

use super::{
    super::mute_indicator::{APPLIED, BLOCKED, FAILED, MuteFeed, loops},
    feed::Feed,
    status::delivery,
    wire,
};
use crate::{
    service_status::{OneShotLaptopControl, Snapshot},
    session_native::service_client::{StatusUpdate, tests::fixture_initial},
};

const FRAMES: &[u8] = include_bytes!("../../../../tests/fixtures/get-status-v92.frames");

async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

/// The managed v92 fixture status with the member under `capabilities`
/// replaced, and the verified and blocked flags set.
fn snapshot(verified: bool, blocked: bool, controls: Option<Value>) -> Snapshot {
    let request = i32::from_le_bytes(FRAMES[..4].try_into().unwrap()) as usize;
    let mut frame: Value = serde_json::from_slice(&FRAMES[4 + request + 4..]).unwrap();
    let status = &mut frame["status"];
    status["deviceVerified"] = json!(verified);
    status["writesBlocked"] = json!(blocked);
    match controls {
        Some(controls) => status["capabilities"]["oneShotLaptopControls"] = controls,
        None => {
            status["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("oneShotLaptopControls");
        }
    }
    serde_json::from_value(frame["status"].take()).unwrap()
}

fn decoded(verified: bool, blocked: bool, controls: Option<Value>) -> bool {
    delivery(&snapshot(verified, blocked, controls).microphone_mute())
}

fn event(snapshot: Snapshot) -> StatusUpdate {
    let mut observation = fixture_initial().unwrap().1.into_observation();
    observation.snapshot = snapshot;
    StatusUpdate::Event(observation)
}

// Eligibility. Managed `ServiceMicrophoneMuteIndicatorLoop`'s `canSend`:
// `DeviceVerified && !WritesBlocked && Capabilities.OneShotLaptopControls
// contains MicrophoneMuteIndicator`.

#[test]
fn the_role_needs_a_verified_unblocked_model_that_lists_the_indicator() {
    for verified in [false, true] {
        for blocked in [false, true] {
            for listed in [false, true] {
                let controls = json!(if listed { vec![0, 3] } else { vec![0, 2] });
                assert_eq!(
                    decoded(verified, blocked, Some(controls)),
                    verified && !blocked && listed,
                    "{verified} {blocked} {listed}"
                );
            }
        }
    }
}

#[test]
fn only_the_microphone_indicators_wire_value_in_the_published_list_makes_it_eligible() {
    for (controls, expected) in [
        (Some(json!([3])), true),
        (Some(json!([0, 1, 2, 3])), true),
        (Some(json!([0, 1, 2])), false),
        (Some(json!([])), false),
        (Some(json!(null)), false),
        (Some(json!(3)), false),
        (Some(json!(["3"])), false),
        (Some(json!([3.5])), false),
        (None, false),
    ] {
        assert_eq!(
            decoded(true, false, controls.clone()),
            expected,
            "{controls:?}"
        );
    }
    // The playback indicator's own capability does not stand in for it.
    let mut status = snapshot(true, false, Some(json!([0])));
    assert!(!delivery(&status.microphone_mute()));
    status = serde_json::from_value({
        let mut value = serde_json::to_value(&status).unwrap();
        value["capabilities"]["supportsPlaybackMuteIndicator"] = json!(true);
        value
    })
    .unwrap();
    assert!(!delivery(&status.microphone_mute()));
}

#[test]
fn a_published_status_reaches_the_feed_and_a_reconnect_withdraws_it() {
    let feed = Feed::default();
    let verify = || Ok(());
    // The fixture status is not verified, so nothing is deliverable yet.
    let (_pipes, initial) = fixture_initial().unwrap();
    super::publish_status(&feed, &StatusUpdate::Opened(initial), verify).unwrap();
    feed.muted(Some(true));
    assert_eq!(feed.pending(), None);
    // A verified status that lists the indicator makes the state pending.
    let eligible = snapshot(true, false, Some(json!([3])));
    super::publish_status(&feed, &event(eligible), verify).unwrap();
    assert_eq!(feed.pending().map(|pending| pending.muted), Some(true));
    // A reconnect withdraws it.
    super::publish_status(&feed, &StatusUpdate::Reconnecting, verify).unwrap();
    assert_eq!(feed.pending(), None);
    // A status that fails verification is withdrawn too, and ends the watcher.
    let eligible = snapshot(true, false, Some(json!([3])));
    super::publish_status(&feed, &event(eligible), verify).unwrap();
    let denied = || Err(io::Error::from(io::ErrorKind::PermissionDenied));
    let refused = snapshot(true, false, Some(json!([3])));
    assert!(super::publish_status(&feed, &event(refused), denied).is_err());
    assert_eq!(feed.pending(), None);
}

// The request. Managed's client writes
// `new ApplyOneShotLaptopControl(MicrophoneMuteIndicator, Enabled: muted)`
// with the control's numeric value and its unused member as null.

#[test]
fn the_request_is_managed_s_apply_one_shot_laptop_control_for_the_microphone_indicator() {
    for muted in [true, false] {
        let (id, payload) = wire::microphone_indicator([0x11; 16], muted).unwrap();
        assert_eq!(id, "11111111-1111-1111-1111-111111111111");
        assert_eq!(
            String::from_utf8(payload.clone()).unwrap(),
            format!(
                r#"{{"operation":"applyOneShotLaptopControl","value":{{"control":3,"enabled":{muted},"functionKeyMode":null}},"version":{},"requestId":"{id}"}}"#,
                crate::service_status::PROTOCOL_VERSION
            )
        );
        // The Service's own member, read back as it decodes it.
        let request: Value = serde_json::from_slice(&payload).unwrap();
        let control: OneShotLaptopControl =
            serde_json::from_value(request["value"].clone()).unwrap();
        assert_eq!(
            control.setting(),
            Some(openblade_protocol::laptop_control::Setting::MicrophoneMuteIndicator(muted))
        );
    }
    // Managed `IpcMessageCodec` refuses an empty request id.
    assert!(wire::microphone_indicator([0; 16], true).is_err());
}

// The mute loop over the microphone feed.

#[derive(Clone)]
struct Rig {
    feed: Arc<Feed>,
    sends: Rc<RefCell<Vec<(bool, Duration)>>>,
    replies: Rc<RefCell<VecDeque<io::Result<u8>>>>,
    notices: Rc<RefCell<Vec<Notice>>>,
    started: Instant,
}

impl Rig {
    fn new() -> Self {
        Self {
            feed: Arc::default(),
            sends: Rc::default(),
            replies: Rc::default(),
            notices: Rc::default(),
            started: Instant::now(),
        }
    }

    fn sent(&self) -> Vec<bool> {
        self.sends
            .borrow()
            .iter()
            .map(|&(muted, _)| muted)
            .collect()
    }

    /// Run the role's send loop beside `driver`, which ends the test.
    async fn run<T>(&self, driver: impl Future<Output = T>) -> T {
        let (rig, notices) = (self.clone(), Rc::clone(&self.notices));
        let looping = loops::poll(
            self.feed.as_ref(),
            Role::MicrophoneMute,
            async move |muted| {
                rig.sends.borrow_mut().push((muted, rig.started.elapsed()));
                rig.replies.borrow_mut().pop_front().unwrap_or(Ok(APPLIED))
            },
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

#[tokio::test(start_paused = true)]
async fn the_state_is_sent_on_every_change_and_again_after_each_reconnect() {
    let rig = Rig::new();
    rig.run(async {
        rig.feed.connected(true, true);
        rig.feed.muted(Some(true));
        settle().await;
        assert_eq!(rig.sent(), [true]);
        // The same state again is not sent again.
        rig.feed.muted(Some(true));
        settle().await;
        assert_eq!(rig.sent(), [true]);
        rig.feed.muted(Some(false));
        settle().await;
        assert_eq!(rig.sent(), [true, false]);
        // The same state again after a reconnect.
        rig.feed.unavailable();
        settle().await;
        assert_eq!(rig.sent().len(), 2, "nothing while disconnected");
        rig.feed.connected(true, true);
        settle().await;
        assert_eq!(rig.sent(), [true, false, false]);
        // And once more after another.
        rig.feed.unavailable();
        rig.feed.connected(true, true);
        settle().await;
        assert_eq!(rig.sent(), [true, false, false, false]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_default_device_change_sends_the_new_devices_state() {
    let rig = Rig::new();
    rig.run(async {
        rig.feed.connected(true, true);
        rig.feed.muted(Some(true));
        settle().await;
        // The watch has no state while it binds the new default devices, and
        // then the new devices' state.
        rig.feed.muted(None);
        rig.feed.muted(Some(false));
        settle().await;
        assert_eq!(rig.sent(), [true, false]);
        // A new default of the same state is nothing to send.
        rig.feed.muted(None);
        rig.feed.muted(Some(false));
        settle().await;
        assert_eq!(rig.sent(), [true, false]);
        // An unknown state is never sent.
        rig.feed.muted(None);
        settle().await;
        assert_eq!(rig.sent(), [true, false]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_while_the_status_does_not_list_the_indicator() {
    let rig = Rig::new();
    rig.run(async {
        rig.feed.connected(false, true);
        rig.feed.muted(Some(true));
        sleep(Duration::from_secs(10)).await;
        assert!(rig.sent().is_empty());
        // Once the status lists it, the waiting state goes out.
        rig.feed.connected(true, false);
        settle().await;
        assert_eq!(rig.sent(), [true]);
        // And it stops when the status no longer does.
        rig.feed.connected(false, false);
        rig.feed.muted(Some(false));
        sleep(Duration::from_secs(10)).await;
        assert_eq!(rig.sent(), [true]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn failures_are_reported_with_the_microphone_role_and_a_blocked_state_waits() {
    let rig = Rig::new();
    rig.replies.borrow_mut().extend([
        Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        Ok(FAILED),
        Ok(BLOCKED),
    ]);
    rig.run(async {
        rig.feed.connected(true, true);
        rig.feed.muted(Some(true));
        sleep(Duration::from_secs(10)).await;
        // Two failures retried two seconds apart, then the Service blocked it.
        let times: Vec<_> = rig.sends.borrow().iter().map(|&(_, at)| at).collect();
        assert_eq!(
            times,
            [
                Duration::ZERO,
                Duration::from_secs(2),
                Duration::from_secs(4)
            ]
        );
        // The next status lets it go out again.
        rig.feed.connected(true, false);
        settle().await;
        assert_eq!(rig.sent(), [true, true, true, true]);
    })
    .await;
    assert_eq!(
        *rig.notices.borrow(),
        [
            Notice::RequestFailed(Role::MicrophoneMute, io::ErrorKind::BrokenPipe),
            Notice::NotAccepted(Role::MicrophoneMute, FAILED),
            Notice::NotAccepted(Role::MicrophoneMute, BLOCKED),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn losing_the_origin_ends_the_role_before_anything_is_sent() {
    let feed = Feed::default();
    feed.connected(true, true);
    feed.muted(Some(true));
    let sends = Cell::new(0_u32);
    let ended = tokio::time::timeout(
        Duration::from_secs(10),
        loops::poll(
            &feed,
            Role::MicrophoneMute,
            async |_| {
                sends.set(sends.get() + 1);
                Ok(APPLIED)
            },
            || Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            |_| (),
        ),
    )
    .await
    .expect("the role ended");
    assert_eq!(ended.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(sends.get(), 0);
}

// The watch's states through the supervisor to the loop.

type Sinks = Rc<RefCell<Vec<Box<dyn Fn(Event) + Send>>>>;

/// The capture watch's published states reach the request: managed
/// `WindowsMicrophoneMuteStateSource`'s aggregate is the platform's
/// `microphone_state` over the states of the endpoints it binds.
#[tokio::test(start_paused = true)]
async fn the_indicator_follows_the_aggregate_of_the_watched_endpoints() {
    let rig = Rig::new();
    let (stop_tx, mut stop) = watch::channel(false);
    let sinks = Sinks::default();
    let notices = Rc::new(RefCell::new(Vec::new()));
    let supervising = loops::supervise(
        &rig.feed,
        Role::MicrophoneMute,
        |sink, opened| {
            sinks.borrow_mut().push(sink);
            opened(Ok(()));
            Ok(())
        },
        &mut stop,
        |notice| notices.borrow_mut().push(notice),
    );
    let driver = rig.run(async {
        rig.feed.connected(true, true);
        settle().await;
        let publish = |states: &[bool]| {
            let sinks = sinks.borrow();
            sinks[0](Event::State(microphone_state(states)));
        };
        // No microphone at all is a known off state.
        publish(&[]);
        settle().await;
        assert_eq!(rig.sent(), [false]);
        // Every endpoint muted turns the indicator on, one unmuted turns it off.
        publish(&[true, true]);
        settle().await;
        publish(&[true, false]);
        settle().await;
        assert_eq!(rig.sent(), [false, true, false]);
        // A watch that has no state is not sent.
        sinks.borrow()[0](Event::State(None));
        settle().await;
        assert_eq!(rig.sent(), [false, true, false]);
        stop_tx.send(true).unwrap();
    });
    let (result, ()) = tokio::join!(supervising, driver);
    result.unwrap();
    assert!(notices.borrow().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_watch_that_fails_or_ends_is_reported_for_the_microphone_role() {
    let feed = Arc::new(Feed::default());
    let (stop_tx, mut stop) = watch::channel(false);
    let starts = Rc::new(Cell::new(0_u32));
    let sinks = Sinks::default();
    let failures = RefCell::new(VecDeque::from([0x8889_0004_u32]));
    let notices = Rc::new(RefCell::new(Vec::new()));
    let supervising = loops::supervise(
        &feed,
        Role::MicrophoneMute,
        |sink, opened| {
            starts.set(starts.get() + 1);
            match failures.borrow_mut().pop_front() {
                Some(code) => Err(code),
                None => {
                    sinks.borrow_mut().push(sink);
                    opened(Ok(()));
                    Ok(())
                }
            }
        },
        &mut stop,
        |notice| notices.borrow_mut().push(notice),
    );
    let driver = async {
        settle().await;
        sleep(Duration::from_secs(2)).await;
        settle().await;
        assert_eq!(starts.get(), 2);
        let sink = sinks.borrow_mut().pop().unwrap();
        sink(Event::BindFailed(7));
        settle().await;
        sink(Event::Ended);
        settle().await;
        sleep(Duration::from_secs(2)).await;
        settle().await;
        assert_eq!(starts.get(), 3);
        stop_tx.send(true).unwrap();
    };
    let (result, ()) = tokio::join!(supervising, driver);
    result.unwrap();
    assert_eq!(
        *notices.borrow(),
        [
            Notice::MuteWatchFailed(Role::MicrophoneMute, 0x8889_0004),
            Notice::MuteBindFailed(Role::MicrophoneMute, 7),
            Notice::MuteWatchEnded(Role::MicrophoneMute),
        ]
    );
}

// What makes the role the microphone's.

#[test]
fn the_role_is_the_microphones_in_its_notices_request_and_watch() {
    assert_eq!(super::SPEC.role, Role::MicrophoneMute);
    assert_eq!(super::SPEC.source, Source::Microphone);
    assert_eq!(super::SPEC.name, "OpenBlade microphone mute indicator");
    for muted in [true, false] {
        assert_eq!(
            (super::SPEC.request)([0x33; 16], muted).unwrap(),
            wire::microphone_indicator([0x33; 16], muted).unwrap()
        );
    }
}

// A new subscription sends the state again even when the delivery did not
// change and nothing reconnected in between.
#[tokio::test(start_paused = true)]
async fn an_opened_status_with_the_same_delivery_sends_the_state_again() {
    let rig = Rig::new();
    rig.run(async {
        rig.feed.connected(true, true);
        rig.feed.muted(Some(true));
        settle().await;
        assert_eq!(rig.sent(), [true]);
        // An ordinary status of the same delivery sends nothing.
        rig.feed.connected(true, false);
        settle().await;
        assert_eq!(rig.sent(), [true]);
        // The first status of a new subscription does.
        rig.feed.connected(true, true);
        settle().await;
        assert_eq!(rig.sent(), [true, true]);
    })
    .await;
}
