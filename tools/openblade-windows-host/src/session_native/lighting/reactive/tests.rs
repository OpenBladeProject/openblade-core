//! The key-triggered role over a scripted sink, a scripted Service and the
//! paused clock. No test reaches Windows, Raw Input or a pipe.
//!
//! The key map itself is replayed against managed in the domain crate
//! (`reactive_key_map_vectors`); the Win32 sink's lifecycle and device
//! filter are tested in the platform crate (`reactive_input::tests`). These
//! tests cover what the role decides: when input is enabled, which presses
//! become pulses, and what is sent.
use std::{
    cell::RefCell,
    io,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use openblade_domain::reactive_key_map::KeyboardModel;
use openblade_platform_windows::{
    agent_diagnostics::LightingReactiveNotice as Notice,
    reactive_input::{Event, Key},
};
use serde_json::{Value, json};
use tokio::{sync::watch, time::sleep};

use super::{
    feed::Feed,
    queue::{CAPACITY, Pulse, Queue},
    send_pulses, status, supervise, wire,
};
use crate::{
    service_status::LightingReactiveFields,
    session_native::service_client::{StatusUpdate, tests::fixture_initial},
};

/// The `Reactive` and `Ripple` ownership wire values, and one that is not.
const REACTIVE: i64 = 4;
const RIPPLE: i64 = 10;
const STATIC: i64 = 1;
const A_MAKE: u16 = 0x1E;

async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

fn decode(model: Option<&str>, ownership: Option<Value>) -> Option<KeyboardModel> {
    status::decode(&LightingReactiveFields {
        model_number: model,
        ownership: ownership.as_ref(),
    })
}

fn press(feed: &Feed, device: KeyboardModel, make_code: u16, observed: i64) {
    // Epoch 0 is the feed's first, before any sink was started.
    feed.press(0, device, make_code, 0, observed);
}

fn pulse(slot: u8, observed: i64) -> Pulse {
    Pulse { slot, observed }
}

// Eligibility from the status.

#[test]
fn input_is_enabled_only_for_key_triggered_ownership_on_a_served_model() {
    let served = Some("RZ09-0581");
    for ownership in [REACTIVE, RIPPLE] {
        assert_eq!(
            decode(served, Some(json!(ownership))),
            Some(KeyboardModel::Rz09_0581)
        );
    }
    // Every other renderer ownership leaves the keys alone.
    for ownership in [0, 1, 2, 3, 5, 6, 7, 8, 9, 11, 12, 13, 14] {
        assert_eq!(decode(served, Some(json!(ownership))), None, "{ownership}");
    }
    // An unreadable or undefined ownership is no ownership.
    for ownership in [
        json!(null),
        json!("4"),
        json!(4.5),
        json!(15),
        json!(999),
        json!(-1),
    ] {
        assert_eq!(decode(served, Some(ownership)), None);
    }
    assert_eq!(decode(served, None), None);
}

#[test]
fn an_unverified_or_unserved_model_selects_nothing() {
    let reactive = Some(json!(REACTIVE));
    // No verified model number: the unverified status carries none.
    assert_eq!(decode(None, reactive.clone()), None);
    // The RZ09-0528 map is ported but its lighting is not served by this Service.
    assert_eq!(decode(Some("RZ09-0528"), reactive.clone()), None);
    // Any other laptop, and a model number that only resembles one.
    for model in ["RZ09-0530", "RZ09-0581 ", "rz09-0581", ""] {
        assert_eq!(decode(Some(model), reactive.clone()), None, "{model:?}");
    }
}

#[test]
fn a_reconnect_keeps_the_selection_and_a_later_status_withdraws_it() {
    let feed = Feed::default();
    let (_pipes, initial) = fixture_initial().unwrap();
    let update = StatusUpdate::Opened(initial);
    super::publish_status(&feed, &update, || Ok(())).unwrap();
    // The fixture status carries no key-triggered ownership.
    assert_eq!(feed.selected(), None);
    feed.connected(Some(KeyboardModel::Rz09_0581));
    // A reconnect keeps what the last status selected, as managed does.
    super::publish_status(&feed, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    assert_eq!(feed.selected(), Some(KeyboardModel::Rz09_0581));
    // The next real status that no longer qualifies withdraws it.
    super::publish_status(&feed, &update, || Ok(())).unwrap();
    assert_eq!(feed.selected(), None);
    // A status that fails verification is withdrawn too, and ends the watcher.
    feed.connected(Some(KeyboardModel::Rz09_0581));
    let denied = || Err(io::Error::from(io::ErrorKind::PermissionDenied));
    assert!(super::publish_status(&feed, &update, denied).is_err());
    assert_eq!(feed.selected(), None);
}

// The feed.

#[test]
fn a_press_of_the_selected_keyboard_is_queued_with_its_slot_and_timestamp() {
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 1234);
    let slot = KeyboardModel::Rz09_0581.slot(A_MAKE, 0).unwrap();
    assert_eq!(feed.next(), Some(pulse(slot, 1234)));
    assert_eq!(feed.next(), None);
}

#[test]
fn a_press_without_ownership_is_discarded() {
    // Pass-through: nothing is queued while the status selects no keyboard.
    let feed = Feed::default();
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 1);
    assert!(feed.is_empty());
    feed.connected(None);
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 2);
    assert!(feed.is_empty());
    assert_eq!(feed.next(), None);
}

#[test]
fn a_press_of_another_keyboard_kind_is_discarded() {
    // Managed publishes only when the device kind equals the verified kind.
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    press(&feed, KeyboardModel::Rz09_0528, A_MAKE, 1);
    assert!(feed.is_empty());
}

#[test]
fn a_key_without_a_slot_is_discarded() {
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    // A break code, a zero make code and a code the map does not name.
    feed.press(0, KeyboardModel::Rz09_0581, A_MAKE, 1, 1);
    feed.press(0, KeyboardModel::Rz09_0581, 0, 0, 2);
    feed.press(0, KeyboardModel::Rz09_0581, 0x7FFF, 0, 3);
    assert!(feed.is_empty());
}

#[test]
fn the_pulses_stop_when_the_ownership_is_withdrawn() {
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 1);
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 2);
    feed.connected(None);
    // What was queued is gone with the ownership, and nothing new is queued.
    assert_eq!(feed.next(), None);
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 3);
    assert_eq!(feed.next(), None);
    // Nor do the pulses of before the withdrawal come back with the ownership.
    feed.connected(Some(KeyboardModel::Rz09_0581));
    assert_eq!(feed.next(), None);
}

#[test]
fn a_reconnect_clears_the_queue_and_keeps_the_selection() {
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 1);
    feed.reconnecting();
    // Nothing pressed before the reconnect is left to send.
    assert_eq!(feed.next(), None);
    // The selection stands, so the next press counts without a new status.
    assert_eq!(feed.selected(), Some(KeyboardModel::Rz09_0581));
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 2);
    assert_eq!(feed.next().map(|pulse| pulse.observed), Some(2));
}

#[test]
fn the_presses_of_a_retired_sink_are_dropped() {
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    let first = feed.next_epoch();
    feed.press(first, KeyboardModel::Rz09_0581, A_MAKE, 0, 1);
    assert_eq!(feed.next().map(|pulse| pulse.observed), Some(1));
    // The sink is retired and a new one started: a stale worker is ignored.
    let _retired = feed.next_epoch();
    let second = feed.next_epoch();
    feed.press(first, KeyboardModel::Rz09_0581, A_MAKE, 0, 2);
    assert!(feed.is_empty());
    feed.press(second, KeyboardModel::Rz09_0581, A_MAKE, 0, 3);
    assert_eq!(feed.next().map(|pulse| pulse.observed), Some(3));
}

#[test]
fn the_same_selection_published_again_keeps_the_queue() {
    // Every status event republishes the ownership: it must not drop keys.
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 1);
    feed.connected(Some(KeyboardModel::Rz09_0581));
    assert_eq!(feed.next().map(|pulse| pulse.observed), Some(1));
}

// The queue.

#[test]
fn a_full_queue_drops_the_oldest_pulse_and_keeps_the_newest() {
    let mut queue = Queue::default();
    let total = CAPACITY as i64 + 5;
    for observed in 0..total {
        queue.push(pulse(1, observed));
    }
    assert!(queue.take_dropped());
    // The five oldest are gone, the newest are all there, in order.
    let kept: Vec<i64> = std::iter::from_fn(|| queue.pop())
        .map(|pulse| pulse.observed)
        .collect();
    assert_eq!(kept.len(), CAPACITY);
    assert_eq!(kept.first(), Some(&5));
    assert_eq!(kept.last(), Some(&(total - 1)));
    assert!(kept.windows(2).all(|pair| pair[0] + 1 == pair[1]));
}

#[test]
fn a_queue_with_room_drops_nothing_and_reports_a_drop_once() {
    let mut queue = Queue::default();
    for observed in 0..CAPACITY as i64 {
        queue.push(pulse(1, observed));
    }
    assert!(!queue.take_dropped());
    queue.push(pulse(1, -1));
    assert!(queue.take_dropped());
    assert!(!queue.take_dropped());
}

// The wire.

#[test]
fn the_pulse_request_is_managed_order_with_the_slot_and_the_timestamp() {
    let (request_id, payload) = wire::pulse([1; 16], pulse(13, 987_654_321)).unwrap();
    let text = String::from_utf8(payload).unwrap();
    assert_eq!(
        text,
        format!(
            "{{\"operation\":\"pulseReactiveKey\",\"version\":{},\"requestId\":\"{request_id}\",\"pulse\":{{\"matrixSlot\":13,\"observedTimestamp\":987654321}}}}",
            crate::service_status::PROTOCOL_VERSION
        )
    );
    assert!(wire::pulse([0; 16], pulse(1, 1)).is_err());
}

// The sender.

#[derive(Default)]
struct Sent {
    pulses: Vec<Pulse>,
}

fn script(
    answers: Vec<io::Result<u8>>,
) -> (Rc<RefCell<Sent>>, impl AsyncFnMut(Pulse) -> io::Result<u8>) {
    let sent = Rc::new(RefCell::new(Sent::default()));
    let answers = Rc::new(RefCell::new(answers.into_iter()));
    let record = Rc::clone(&sent);
    let send = async move |pulse| {
        record.borrow_mut().pulses.push(pulse);
        answers.borrow_mut().next().unwrap_or(Ok(wire::APPLIED))
    };
    (sent, send)
}

#[tokio::test(start_paused = true)]
async fn queued_pulses_are_sent_in_order_with_their_timestamps() {
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    let slot = KeyboardModel::Rz09_0581.slot(A_MAKE, 0).unwrap();
    for observed in [10, 20, 30] {
        press(&feed, KeyboardModel::Rz09_0581, A_MAKE, observed);
    }
    let (sent, send) = script(Vec::new());
    let notices = RefCell::new(Vec::new());
    tokio::select! {
        result = send_pulses(&feed, send, || Ok(()), |notice| notices.borrow_mut().push(notice)) => {
            panic!("the sender never ends: {result:?}");
        }
        () = settle() => (),
    }
    let observed: Vec<i64> = sent.borrow().pulses.iter().map(|p| p.observed).collect();
    assert_eq!(observed, [10, 20, 30]);
    assert!(sent.borrow().pulses.iter().all(|p| p.slot == slot));
    assert!(notices.borrow().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_press_that_arrives_while_the_sender_waits_is_sent() {
    let feed = Arc::new(Feed::default());
    feed.connected(Some(KeyboardModel::Rz09_0581));
    let (sent, send) = script(Vec::new());
    let sender = send_pulses(&feed, send, || Ok(()), |_| ());
    tokio::pin!(sender);
    tokio::select! {
        _ = &mut sender => panic!("the sender never ends"),
        () = settle() => (),
    }
    assert!(sent.borrow().pulses.is_empty());
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 7);
    tokio::select! {
        _ = &mut sender => panic!("the sender never ends"),
        () = settle() => (),
    }
    assert_eq!(sent.borrow().pulses.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn no_queued_pulse_is_sent_after_a_reconnect() {
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 1);
    feed.reconnecting();
    let (sent, send) = script(Vec::new());
    tokio::select! {
        _ = send_pulses(&feed, send, || Ok(()), |_| ()) => panic!("the sender never ends"),
        () = settle() => (),
    }
    assert!(sent.borrow().pulses.is_empty());
}

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_for_a_press_without_ownership() {
    let feed = Feed::default();
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 1);
    let (sent, send) = script(Vec::new());
    tokio::select! {
        _ = send_pulses(&feed, send, || Ok(()), |_| ()) => panic!("the sender never ends"),
        () = settle() => (),
    }
    assert!(sent.borrow().pulses.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_failed_request_drops_the_pulses_behind_it_and_is_reported_once() {
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    for observed in 1..=3 {
        press(&feed, KeyboardModel::Rz09_0581, A_MAKE, observed);
    }
    let failure = || Err(io::Error::from(io::ErrorKind::BrokenPipe));
    let (sent, send) = script(vec![failure(), failure()]);
    let notices = RefCell::new(Vec::new());
    let report = |notice| notices.borrow_mut().push(notice);
    let sender = send_pulses(&feed, send, || Ok(()), report);
    tokio::pin!(sender);
    tokio::select! {
        _ = &mut sender => panic!("the sender never ends"),
        () = settle() => (),
    }
    // Only the first was tried; the two behind it were dropped, not replayed.
    assert_eq!(sent.borrow().pulses.len(), 1);
    // The next press tries again, and the same failure is not reported twice.
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 4);
    tokio::select! {
        _ = &mut sender => panic!("the sender never ends"),
        () = settle() => (),
    }
    assert_eq!(sent.borrow().pulses.len(), 2);
    assert_eq!(
        *notices.borrow(),
        [Notice::RequestFailed(io::ErrorKind::BrokenPipe)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_pulse_the_service_does_not_apply_is_reported_and_drops_the_rest() {
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 1);
    press(&feed, KeyboardModel::Rz09_0581, A_MAKE, 2);
    let (sent, send) = script(vec![Ok(2)]);
    let notices = RefCell::new(Vec::new());
    tokio::select! {
        _ = send_pulses(&feed, send, || Ok(()), |n| notices.borrow_mut().push(n)) => {
            panic!("the sender never ends");
        }
        () = settle() => (),
    }
    assert_eq!(sent.borrow().pulses.len(), 1);
    assert_eq!(*notices.borrow(), [Notice::NotAccepted(2)]);
}

#[tokio::test(start_paused = true)]
async fn an_overflow_is_reported_once() {
    let feed = Feed::default();
    feed.connected(Some(KeyboardModel::Rz09_0581));
    for observed in 0..(CAPACITY as i64 + 3) {
        press(&feed, KeyboardModel::Rz09_0581, A_MAKE, observed);
    }
    let (sent, send) = script(Vec::new());
    let notices = RefCell::new(Vec::new());
    tokio::select! {
        _ = send_pulses(&feed, send, || Ok(()), |n| notices.borrow_mut().push(n)) => {
            panic!("the sender never ends");
        }
        () = settle() => (),
    }
    // The oldest three never went out; the rest did, in order.
    assert_eq!(sent.borrow().pulses.len(), CAPACITY);
    assert_eq!(sent.borrow().pulses[0].observed, 3);
    assert_eq!(*notices.borrow(), [Notice::Overflowed]);
}

#[tokio::test(start_paused = true)]
async fn the_loss_of_the_origin_ends_the_sender() {
    let feed = Feed::default();
    let (_sent, send) = script(Vec::new());
    let denied = || Err(io::Error::from(io::ErrorKind::PermissionDenied));
    let result = send_pulses(&feed, send, denied, |_| ()).await;
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
}

// The supervisor.

type Sink = Box<dyn Fn(Event<KeyboardModel>) + Send>;
type Opened = Box<dyn FnOnce(Result<(), u32>) + Send>;

/// What the scripted sink platform recorded.
#[derive(Default)]
struct Platform {
    started: usize,
    /// Sinks that are registered now: started and not yet dropped.
    live: usize,
    sinks: Vec<Sink>,
    /// Starts to refuse, with the Win32 error.
    refuse: Vec<u32>,
    /// The setup of a started sink never reports.
    hang: bool,
    /// The setup callbacks of the sinks that hang, kept so none is dropped.
    held: Vec<Opened>,
}

struct Registered(Arc<Mutex<Platform>>);

impl Drop for Registered {
    fn drop(&mut self) {
        self.0.lock().unwrap().live -= 1;
    }
}

fn starter(platform: &Arc<Mutex<Platform>>) -> impl FnMut(Sink, Opened) -> Result<Registered, u32> {
    let platform = Arc::clone(platform);
    move |sink, opened| {
        let mut state = platform.lock().unwrap();
        state.started += 1;
        if !state.refuse.is_empty() {
            let code = state.refuse.remove(0);
            return Err(code);
        }
        state.live += 1;
        if state.hang {
            state.held.push(opened);
        } else {
            opened(Ok(()));
        }
        state.sinks.push(sink);
        Ok(Registered(Arc::clone(&platform)))
    }
}

fn key(device: KeyboardModel, make_code: u16, observed: i64) -> Event<KeyboardModel> {
    Event::Key(Key {
        device,
        make_code,
        flags: 0,
        virtual_key: 0,
        message_time: 0,
        observed,
    })
}

struct Supervised {
    platform: Arc<Mutex<Platform>>,
    feed: Arc<Feed>,
    stop: watch::Sender<bool>,
    notices: Arc<Mutex<Vec<Notice>>>,
    task: tokio::task::JoinHandle<io::Result<()>>,
}

fn supervised(platform: Platform) -> Supervised {
    let platform = Arc::new(Mutex::new(platform));
    let feed = Arc::new(Feed::default());
    let (stop, stop_rx) = watch::channel(false);
    let notices = Arc::new(Mutex::new(Vec::new()));
    let task = {
        let (platform, feed, notices) = (
            Arc::clone(&platform),
            Arc::clone(&feed),
            Arc::clone(&notices),
        );
        tokio::spawn(async move {
            let mut stop = stop_rx;
            supervise(&feed, starter(&platform), &mut stop, move |notice| {
                notices.lock().unwrap().push(notice)
            })
            .await
        })
    };
    Supervised {
        platform,
        feed,
        stop,
        notices,
        task,
    }
}

impl Supervised {
    /// Ask the supervisor to stop and wait for it.
    async fn finish(&mut self) {
        self.stop.send(true).unwrap();
        (&mut self.task).await.unwrap().unwrap();
    }

    fn live(&self) -> usize {
        self.platform.lock().unwrap().live
    }

    fn started(&self) -> usize {
        self.platform.lock().unwrap().started
    }

    /// The callback of the `index`th sink started, as its thread calls it.
    fn emit_from(&self, index: usize, event: Event<KeyboardModel>) {
        (self.platform.lock().unwrap().sinks[index])(event);
    }

    /// The sink's callback, as the platform's sink thread calls it.
    fn emit(&self, event: Event<KeyboardModel>) {
        (self.platform.lock().unwrap().sinks.last().unwrap())(event);
    }
}

#[tokio::test(start_paused = true)]
async fn no_input_is_registered_until_the_status_names_key_triggered_ownership() {
    let mut supervised = supervised(Platform::default());
    settle().await;
    assert_eq!(supervised.started(), 0);
    supervised.feed.connected(Some(KeyboardModel::Rz09_0581));
    settle().await;
    assert_eq!((supervised.started(), supervised.live()), (1, 1));
    supervised.finish().await;
    // A stop unregisters the input.
    assert_eq!(supervised.live(), 0);
}

#[tokio::test(start_paused = true)]
async fn withdrawing_the_ownership_unregisters_the_input_and_returning_registers_it_again() {
    let mut supervised = supervised(Platform::default());
    supervised.feed.connected(Some(KeyboardModel::Rz09_0581));
    settle().await;
    assert_eq!(supervised.live(), 1);
    supervised.feed.connected(None);
    settle().await;
    assert_eq!(supervised.live(), 0);
    supervised.feed.connected(Some(KeyboardModel::Rz09_0581));
    settle().await;
    assert_eq!((supervised.started(), supervised.live()), (2, 1));
    supervised.finish().await;
    assert_eq!(supervised.live(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_reconnect_keeps_the_input_registered_and_drops_what_was_queued() {
    let mut supervised = supervised(Platform::default());
    supervised.feed.connected(Some(KeyboardModel::Rz09_0581));
    settle().await;
    supervised.emit(key(KeyboardModel::Rz09_0581, A_MAKE, 1));
    super::publish_status(&supervised.feed, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    settle().await;
    // The registration is kept, with no dead zone, and was not started again.
    assert_eq!((supervised.started(), supervised.live()), (1, 1));
    // The press queued before the reconnect is not sent after it.
    assert_eq!(supervised.feed.next(), None);
    // The same sink still delivers the presses that follow.
    supervised.emit(key(KeyboardModel::Rz09_0581, A_MAKE, 2));
    assert_eq!(supervised.feed.next().map(|pulse| pulse.observed), Some(2));
    // A later status without key-triggered ownership withdraws the input.
    supervised.feed.connected(None);
    settle().await;
    assert_eq!(supervised.live(), 0);
    supervised.finish().await;
}

#[tokio::test(start_paused = true)]
async fn the_keys_of_a_detached_sink_are_dropped_after_the_selection_returns() {
    let mut supervised = supervised(Platform::default());
    supervised.feed.connected(Some(KeyboardModel::Rz09_0581));
    settle().await;
    supervised.feed.connected(None);
    settle().await;
    supervised.feed.connected(Some(KeyboardModel::Rz09_0581));
    settle().await;
    assert_eq!(supervised.started(), 2);
    // The first sink was retired, but a worker that was stuck may still call it.
    supervised.emit_from(0, key(KeyboardModel::Rz09_0581, A_MAKE, 1));
    assert_eq!(supervised.feed.next(), None);
    supervised.emit_from(1, key(KeyboardModel::Rz09_0581, A_MAKE, 2));
    assert_eq!(supervised.feed.next().map(|pulse| pulse.observed), Some(2));
    supervised.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_key_of_the_sink_reaches_the_feed_only_for_the_selected_keyboard() {
    let mut supervised = supervised(Platform::default());
    supervised.feed.connected(Some(KeyboardModel::Rz09_0581));
    settle().await;
    supervised.emit(key(KeyboardModel::Rz09_0528, A_MAKE, 1));
    assert_eq!(supervised.feed.next(), None);
    supervised.emit(key(KeyboardModel::Rz09_0581, A_MAKE, 2));
    assert_eq!(supervised.feed.next().map(|pulse| pulse.observed), Some(2));
    supervised.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_sink_that_cannot_start_is_reported_once_and_started_again() {
    let mut supervised = supervised(Platform {
        refuse: vec![5, 5],
        ..Platform::default()
    });
    supervised.feed.connected(Some(KeyboardModel::Rz09_0581));
    sleep(Duration::from_secs(5)).await;
    settle().await;
    assert_eq!((supervised.started(), supervised.live()), (3, 1));
    // The failure that repeated is one notice.
    assert_eq!(
        *supervised.notices.lock().unwrap(),
        [Notice::WatchFailed(5)]
    );
    supervised.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_sink_that_ends_alone_is_reported_and_started_again() {
    let mut supervised = supervised(Platform::default());
    supervised.feed.connected(Some(KeyboardModel::Rz09_0581));
    settle().await;
    supervised.emit(Event::Ended);
    settle().await;
    assert_eq!(supervised.live(), 0);
    sleep(Duration::from_secs(3)).await;
    settle().await;
    assert_eq!((supervised.started(), supervised.live()), (2, 1));
    assert_eq!(*supervised.notices.lock().unwrap(), [Notice::WatchEnded]);
    supervised.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_stop_does_not_wait_for_a_setup_that_never_reports() {
    let mut supervised = supervised(Platform {
        hang: true,
        ..Platform::default()
    });
    supervised.feed.connected(Some(KeyboardModel::Rz09_0581));
    settle().await;
    assert_eq!(supervised.live(), 1);
    // The supervisor returns while the setup is still pending.
    supervised.finish().await;
    assert_eq!(supervised.live(), 0);
}
