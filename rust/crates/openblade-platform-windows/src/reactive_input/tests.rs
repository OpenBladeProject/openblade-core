//! The keyboard input sink over a scripted Win32 surface. No test creates a
//! window, registers for Raw Input or reads a real device.
use std::{
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, channel},
    },
    thread,
    time::{Duration, Instant},
};

use super::{
    ABORTED, BUSY, Code, Device, Dispatcher, Environment, Event, Hid, Hub, Input, Interest, Key,
    Listener, Names, Owner, Post, Poster, Registrar, Report, Reset, Shared, Subscriber, Typed,
    Watch, Win32, Window,
};

/// A registration owner of this test alone, as the process has one.
fn owner() -> Owner {
    Box::leak(Box::new(AtomicBool::new(false)))
}

const WAIT: Duration = Duration::from_secs(5);
/// The window the script creates.
const WINDOW: isize = 11;
/// The device the script resolves to the wanted keyboard.
const KEYBOARD: Device = 1;
const OTHER: Device = 2;
/// What the classifier makes of the wanted keyboard.
const WANTED: u8 = 7;

/// What the scripted Win32 recorded, shared with the test.
#[derive(Default)]
struct Log {
    calls: Mutex<Vec<&'static str>>,
    posted: Mutex<bool>,
    /// Registration requests posted and not yet served by the loop.
    nudges: Mutex<usize>,
    wake: Condvar,
}

impl Log {
    fn push(&self, call: &'static str) {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Wait until the script made `call`; the calls so far.
    fn until(&self, call: &'static str) -> Vec<&'static str> {
        let end = Instant::now() + WAIT;
        loop {
            let calls = self.calls();
            if calls.contains(&call) || Instant::now() > end {
                return calls;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn post(&self) {
        self.push("post");
        *self.posted.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.wake.notify_all();
    }

    fn nudge(&self) {
        self.push("post_registrations");
        *self.nudges.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.wake.notify_all();
    }

    /// Block until a close request or a registration request was posted, as a
    /// message loop does; the number of registration requests to serve and
    /// whether the loop is to end.
    fn wait_for_post(&self) -> (usize, bool) {
        let held = self.posted.lock().unwrap_or_else(PoisonError::into_inner);
        let pending = *self.nudges.lock().unwrap_or_else(PoisonError::into_inner) > 0;
        let held = if pending || *held {
            held
        } else {
            self.wake
                .wait_timeout(held, Duration::from_millis(5))
                .unwrap_or_else(PoisonError::into_inner)
                .0
        };
        let nudges =
            std::mem::take(&mut *self.nudges.lock().unwrap_or_else(PoisonError::into_inner));
        (nudges, *held)
    }
}

/// How the scripted message loop behaves.
enum Pump {
    /// Waits for the close request, like a loop with nothing to do.
    UntilClosed,
    /// Ends by itself, as a loop that failed.
    EndsAlone,
    Panics,
    /// Does not look at the close request until released, like a loop stuck
    /// in a callback.
    Busy(Receiver<()>),
}

struct Fake {
    log: Arc<Log>,
    fail: Option<&'static str>,
    inputs: Vec<Input>,
    pump: Pump,
    /// The owner that must still be held when the registration is removed.
    held_at_removal: Option<Owner>,
    /// The class registration waits for this, like a Win32 that never answers.
    hold_setup: Option<Receiver<()>>,
    /// The loop waits for this before it delivers its inputs, so a test can add
    /// subscribers first.
    gate: Option<Receiver<()>>,
    /// The HID registration waits for this after it is logged, like a slow
    /// Win32 call.
    hold_register: Option<Arc<Mutex<Receiver<()>>>>,
    /// Inputs delivered, once the loop is running, when the receiver fires.
    late: Option<(Receiver<()>, Vec<Input>)>,
}

impl Fake {
    fn new(log: &Arc<Log>) -> Self {
        Self {
            log: Arc::clone(log),
            fail: None,
            inputs: Vec::new(),
            pump: Pump::UntilClosed,
            hold_setup: None,
            gate: None,
            hold_register: None,
            late: None,
            held_at_removal: None,
        }
    }

    fn step(&self, call: &'static str) -> Result<(), Code> {
        self.log.push(call);
        if self.fail == Some(call) {
            Err(7)
        } else {
            Ok(())
        }
    }
}

impl Win32 for Fake {
    fn register_class(&mut self) -> Result<(), Code> {
        if let Some(hold) = self.hold_setup.take() {
            let _ = hold.recv_timeout(WAIT);
        }
        self.step("register_class")
    }

    fn create_window(&mut self) -> Result<isize, Code> {
        self.step("create_window").map(|()| WINDOW)
    }

    fn register_input(&mut self, window: isize) -> Result<(), Code> {
        assert_eq!(window, WINDOW);
        self.step("register_input")
    }

    fn pump(&mut self, on: &mut dyn FnMut(Input)) -> Result<(), Code> {
        self.log.push("pump");
        if let Some(gate) = self.gate.take() {
            let _ = gate.recv_timeout(WAIT);
        }
        for input in self.inputs.drain(..) {
            on(input);
        }
        match &self.pump {
            Pump::UntilClosed => loop {
                if let Some((release, _)) = &self.late
                    && release.try_recv().is_ok()
                {
                    for input in self.late.take().into_iter().flat_map(|(_, inputs)| inputs) {
                        on(input);
                    }
                }
                let (nudges, closed) = self.log.wait_for_post();
                for _ in 0..nudges {
                    on(Input::Registrations);
                }
                if closed {
                    return Ok(());
                }
            },
            Pump::EndsAlone => Err(1),
            Pump::Panics => panic!("the loop"),
            Pump::Busy(release) => {
                let _ = release.recv_timeout(WAIT);
                Ok(())
            }
        }
    }

    fn remove_input(&mut self, hid: bool) {
        if let Some(owner) = self.held_at_removal {
            assert!(
                owner.load(Ordering::SeqCst),
                "the owner was given back early"
            );
        }
        self.log.push(if hid {
            "remove_input_and_hid"
        } else {
            "remove_input"
        });
    }

    fn destroy_window(&mut self, window: isize) {
        assert_eq!(window, WINDOW);
        self.log.push("destroy_window");
    }

    fn unregister_class(&mut self) {
        self.log.push("unregister_class");
    }

    fn poster(&self) -> Poster {
        let log = Arc::clone(&self.log);
        Arc::new(move |window, post| {
            assert_eq!(window, WINDOW);
            match post {
                Post::Close => log.post(),
                Post::Registrations => log.nudge(),
            }
        })
    }

    fn hid_registrar(&self) -> Registrar {
        let log = Arc::clone(&self.log);
        let fail = self.fail == Some("register_hid");
        let hold = self.hold_register.clone();
        Arc::new(move |window, on| {
            assert_eq!(window, WINDOW);
            log.push(if on { "register_hid" } else { "remove_hid" });
            if on && let Some(hold) = &hold {
                let _ = hold.lock().unwrap().recv_timeout(WAIT);
            }
            if fail && on { Err(9) } else { Ok(()) }
        })
    }
}

fn key(device: Device) -> Input {
    Input::Key {
        device,
        make_code: 0x1E,
        flags: 0,
        virtual_key: 0x41,
        time: 77,
    }
}

/// An Fn-layer report of the wanted keyboard.
fn hid(device: Device) -> Input {
    Input::Hid {
        device,
        report: Report::new(&[0x04, 0x0A, 0xD3]),
    }
}

/// A keyboard that leaves: its name resolves once and never again, as a device
/// Windows has already removed does not.
const LEAVER: Device = 3;
static LEAVER_ASKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn resolve(device: Device) -> Result<Option<String>, Code> {
    if device == LEAVER {
        return if LEAVER_ASKS.fetch_add(1, Ordering::SeqCst) == 0 {
            Ok(Some("keyboard".to_owned()))
        } else {
            Err(2)
        };
    }
    Ok(Some(
        if device == KEYBOARD {
            "keyboard"
        } else {
            "other"
        }
        .to_owned(),
    ))
}

fn classify(path: &str) -> Option<u8> {
    (path == "keyboard").then_some(WANTED)
}

fn clock() -> i64 {
    42
}

// The window.

#[test]
fn opening_registers_the_class_the_window_and_the_input_in_order() {
    let log = Arc::new(Log::default());
    let mut window = Window::new(Fake::new(&log), owner());
    assert!(window.open().is_ok());
    assert_eq!(
        log.calls(),
        ["register_class", "create_window", "register_input"]
    );
}

#[test]
fn a_failed_step_releases_exactly_the_steps_before_it() {
    for (failing, released) in [
        ("register_class", &[][..]),
        ("create_window", &["unregister_class"][..]),
        (
            "register_input",
            &["destroy_window", "unregister_class"][..],
        ),
    ] {
        let log = Arc::new(Log::default());
        let mut window = Window::new(
            Fake {
                fail: Some(failing),
                ..Fake::new(&log)
            },
            owner(),
        );
        assert_eq!(window.open().err(), Some(7), "{failing}");
        let calls = log.calls();
        let at = calls.iter().position(|call| *call == failing).unwrap();
        assert_eq!(calls[at + 1..], *released, "{failing}");
        // A failed open leaves nothing for a second close to release.
        window.close();
        assert_eq!(log.calls(), calls, "{failing}");
    }
}

#[test]
fn closing_unregisters_the_input_then_destroys_the_window_and_the_class_once() {
    let log = Arc::new(Log::default());
    let mut window = Window::new(Fake::new(&log), owner());
    assert!(window.open().is_ok());
    window.close();
    window.close();
    assert_eq!(
        log.calls()[3..],
        ["remove_input", "destroy_window", "unregister_class"]
    );
}

#[test]
fn the_waker_posts_to_the_window_until_it_is_closed() {
    let log = Arc::new(Log::default());
    let mut window = Window::new(Fake::new(&log), owner());
    let Ok(waker) = window.open() else {
        panic!("the window opens");
    };
    waker();
    assert_eq!(
        log.calls().iter().filter(|call| **call == "post").count(),
        1
    );
    window.close();
    // A stop that comes late finds no window to post to.
    waker();
    assert_eq!(
        log.calls().iter().filter(|call| **call == "post").count(),
        1
    );
}

// The router.

struct Routed {
    events: Arc<Mutex<Vec<Event<u8>>>>,
    resolved: Mutex<Vec<Device>>,
}

impl Routed {
    fn new() -> Self {
        Self {
            events: Arc::default(),
            resolved: Mutex::default(),
        }
    }

    fn run(
        &self,
        inputs: &[Input],
        resolve: impl FnMut(Device) -> Result<Option<String>, Code>,
        classify: impl Fn(&str) -> Option<u8> + Send + 'static,
    ) {
        self.run_as(Interest::KEYS, inputs, resolve, classify);
    }

    fn run_as(
        &self,
        interest: Interest,
        inputs: &[Input],
        mut resolve: impl FnMut(Device) -> Result<Option<String>, Code>,
        classify: impl Fn(&str) -> Option<u8> + Send + 'static,
    ) {
        let mut recorded = |device| {
            self.resolved.lock().unwrap().push(device);
            resolve(device)
        };
        let events = Arc::clone(&self.events);
        let mut typed = Typed {
            interest,
            classify: Box::new(classify),
            publish: Box::new(move |event| events.lock().unwrap().push(event)),
            caught_up: None,
            known: std::collections::HashMap::new(),
        };
        let mut names = std::collections::HashMap::new();
        for input in inputs {
            // The dispatcher forgets a changed device's name before any subscriber hears.
            if let Input::DeviceChange(device) = input {
                names.remove(device);
            }
            typed.input(
                *input,
                &mut Names {
                    resolve: &mut recorded,
                    known: &mut names,
                },
                clock,
            );
        }
    }

    fn events(&self) -> Vec<Event<u8>> {
        self.events.lock().unwrap().clone()
    }

    fn resolved(&self) -> Vec<Device> {
        self.resolved.lock().unwrap().clone()
    }
}

#[test]
fn a_key_of_a_named_device_is_published_with_its_scan_code_flags_and_timestamp() {
    let routed = Routed::new();
    routed.run(
        &[Input::Key {
            device: KEYBOARD,
            make_code: 0x1E,
            flags: 2,
            virtual_key: 0x41,
            time: 77,
        }],
        resolve,
        classify,
    );
    assert_eq!(
        routed.events(),
        [Event::Key(Key {
            device: WANTED,
            make_code: 0x1E,
            flags: 2,
            virtual_key: 0x41,
            message_time: 77,
            observed: 42,
        })]
    );
}

/// What one subscriber heard, the caught-up marks among its events.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Heard {
    Key,
    CaughtUp,
}

fn marking(heard: &Arc<Mutex<Vec<Heard>>>, caught_up: bool) -> Typed<u8> {
    let (keys, marks) = (Arc::clone(heard), Arc::clone(heard));
    Typed {
        interest: Interest::KEYS,
        classify: Box::new(classify),
        publish: Box::new(move |_| keys.lock().unwrap().push(Heard::Key)),
        caught_up: caught_up.then(|| {
            Box::new(move || marks.lock().unwrap().push(Heard::CaughtUp)) as Box<dyn Fn() + Send>
        }),
        known: std::collections::HashMap::new(),
    }
}

#[test]
fn a_caught_up_mark_follows_the_packets_before_it_and_reaches_only_who_asked() {
    let inputs = [
        key(KEYBOARD),
        Input::CaughtUp,
        key(OTHER),
        key(KEYBOARD),
        Input::CaughtUp,
    ];
    for asked in [true, false] {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let mut typed = marking(&heard, asked);
        let mut names = std::collections::HashMap::new();
        let mut resolve = resolve;
        for input in inputs {
            typed.input(
                input,
                &mut Names {
                    resolve: &mut resolve,
                    known: &mut names,
                },
                clock,
            );
        }
        let expected: &[Heard] = if asked {
            &[Heard::Key, Heard::CaughtUp, Heard::Key, Heard::CaughtUp]
        } else {
            &[Heard::Key, Heard::Key]
        };
        assert_eq!(*heard.lock().unwrap(), expected, "asked: {asked}");
    }
}

#[test]
fn the_hub_hands_its_loop_s_caught_up_mark_to_the_subscriber_that_asked() {
    let log = Arc::new(Log::default());
    let hub = Hub::new();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let (keys, marks) = (Arc::clone(&heard), Arc::clone(&heard));
    let fake = Fake {
        inputs: vec![key(KEYBOARD), Input::CaughtUp],
        ..Fake::new(&log)
    };
    let (opened_tx, opened) = channel();
    let watch = hub
        .subscribe(
            Environment {
                owner: owner(),
                clock,
                stop_wait: WAIT,
            },
            move |_| fake,
            resolve,
            Subscriber {
                interest: Interest::KEYS,
                classify: Box::new(classify),
                publish: Box::new(move |_| keys.lock().unwrap().push(Heard::Key)),
                caught_up: Some(Box::new(move || {
                    marks.lock().unwrap().push(Heard::CaughtUp);
                })),
            },
            move |result| {
                let _ = opened_tx.send(result);
            },
        )
        .unwrap();
    assert_eq!(opened.recv_timeout(WAIT), Ok(Ok(())));
    let deadline = Instant::now() + WAIT;
    while heard.lock().unwrap().len() < 2 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(1));
    }
    drop(watch);
    assert_eq!(*heard.lock().unwrap(), [Heard::Key, Heard::CaughtUp]);
}

#[test]
fn a_key_of_another_keyboard_never_leaves_the_sink() {
    let routed = Routed::new();
    routed.run(&[key(OTHER), key(OTHER)], resolve, classify);
    assert!(routed.events().is_empty());
    // The decision is kept: the second key of the device is not asked again.
    assert_eq!(routed.resolved(), [OTHER]);
}

#[test]
fn a_device_is_asked_about_once_and_its_keys_all_pass() {
    let routed = Routed::new();
    routed.run(
        &[key(KEYBOARD), key(KEYBOARD), key(KEYBOARD)],
        resolve,
        classify,
    );
    assert_eq!(routed.events().len(), 3);
    assert_eq!(routed.resolved(), [KEYBOARD]);
}

#[test]
fn a_packet_that_carries_no_device_is_never_resolved_or_published() {
    let routed = Routed::new();
    routed.run(&[key(0), key(0)], resolve, |_| Some(WANTED));
    assert!(routed.events().is_empty());
    assert!(routed.resolved().is_empty());
}

#[test]
fn a_failed_name_query_is_asked_again_with_the_next_packet() {
    let routed = Routed::new();
    let mut answers = [Err(5), Ok(Some("keyboard".to_owned()))].into_iter();
    routed.run(
        &[key(KEYBOARD), key(KEYBOARD)],
        move |_| answers.next().unwrap(),
        classify,
    );
    // The key of the failed query is not published: nothing proves the device.
    assert_eq!(routed.events().len(), 1);
    assert_eq!(routed.resolved(), [KEYBOARD, KEYBOARD]);
}

#[test]
fn a_device_without_a_name_is_remembered_as_foreign_without_asking_the_classifier() {
    let routed = Routed::new();
    routed.run(
        &[key(KEYBOARD), key(KEYBOARD)],
        |_| Ok(None),
        |_| panic!("a nameless device is never classified"),
    );
    assert!(routed.events().is_empty());
    assert_eq!(routed.resolved(), [KEYBOARD]);
}

#[test]
fn a_keyboard_that_arrives_again_is_decided_again() {
    // The handle of the internal keyboard is replaced across sleep or a driver
    // restart: what it was is forgotten, so a new device on that handle is
    // judged by its own name.
    let routed = Routed::new();
    let mut names = ["keyboard", "other", "keyboard"].into_iter();
    routed.run(
        &[
            key(KEYBOARD),
            Input::DeviceChange(KEYBOARD),
            key(KEYBOARD),
            Input::DeviceChange(KEYBOARD),
            key(KEYBOARD),
        ],
        move |_| Ok(names.next().map(str::to_owned)),
        classify,
    );
    assert_eq!(routed.events().len(), 2);
    assert_eq!(routed.resolved(), [KEYBOARD, KEYBOARD, KEYBOARD]);
}

#[test]
fn a_device_change_forgets_only_that_device() {
    let routed = Routed::new();
    routed.run(
        &[
            key(KEYBOARD),
            key(OTHER),
            Input::DeviceChange(OTHER),
            key(KEYBOARD),
            key(OTHER),
        ],
        resolve,
        classify,
    );
    assert_eq!(routed.resolved(), [KEYBOARD, OTHER, OTHER]);
}

// The watch.

struct Started {
    watch: Watch,
    events: Receiver<Event<u8>>,
    opened: Receiver<Result<(), Code>>,
}

fn start(fake: Fake, stop_wait: Duration) -> Started {
    start_owned(fake, stop_wait, owner())
}

fn start_owned(fake: Fake, stop_wait: Duration, owner: Owner) -> Started {
    start_with(fake, stop_wait, owner, |_| ())
}

fn start_with(
    fake: Fake,
    stop_wait: Duration,
    owner: Owner,
    on_event: impl Fn(&Event<u8>) + Send + 'static,
) -> Started {
    start_in(
        &Hub::new(),
        Interest::KEYS,
        fake,
        stop_wait,
        owner,
        on_event,
    )
}

/// A subscriber of `hub`; the first one starts the sink with `fake`.
fn start_in(
    hub: &Hub,
    interest: Interest,
    fake: Fake,
    stop_wait: Duration,
    owner: Owner,
    on_event: impl Fn(&Event<u8>) + Send + 'static,
) -> Started {
    let (events_tx, events) = channel();
    let (opened_tx, opened) = channel();
    let watch = hub
        .subscribe(
            Environment {
                owner,
                clock,
                stop_wait,
            },
            move |_| fake,
            resolve,
            Subscriber {
                interest,
                classify: Box::new(classify),
                publish: Box::new(move |event| {
                    on_event(&event);
                    let _ = events_tx.send(event);
                }),
                caught_up: None,
            },
            move |result| {
                let _ = opened_tx.send(result);
            },
        )
        .unwrap();
    Started {
        watch,
        events,
        opened,
    }
}

/// No event arrives: the sender is either still open and silent or gone with the worker.
fn no_more(events: &Receiver<Event<u8>>) {
    assert!(events.recv_timeout(Duration::from_millis(50)).is_err());
}

#[test]
fn a_stop_ends_the_loop_unregisters_and_reports_no_end() {
    let log = Arc::new(Log::default());
    let started = start(
        Fake {
            inputs: vec![key(KEYBOARD), key(OTHER)],
            ..Fake::new(&log)
        },
        WAIT,
    );
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
    assert_eq!(
        started.events.recv_timeout(WAIT),
        Ok(Event::Key(Key {
            device: WANTED,
            make_code: 0x1E,
            flags: 0,
            virtual_key: 0x41,
            message_time: 77,
            observed: 42,
        }))
    );
    // A stop that is waited for has released everything when it returns.
    drop(started.watch);
    assert_eq!(
        log.calls(),
        [
            "register_class",
            "create_window",
            "register_input",
            "pump",
            "post",
            "remove_input",
            "destroy_window",
            "unregister_class",
        ]
    );
    no_more(&started.events);
}

#[test]
fn a_failed_setup_is_reported_and_releases_what_it_made() {
    let log = Arc::new(Log::default());
    let started = start(
        Fake {
            fail: Some("register_input"),
            ..Fake::new(&log)
        },
        WAIT,
    );
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Err(7)));
    drop(started.watch);
    assert_eq!(log.calls()[3..], ["destroy_window", "unregister_class"]);
    // A setup that failed is no watch that ended.
    no_more(&started.events);
}

#[test]
fn a_loop_that_ends_alone_is_reported_ended_and_still_released() {
    let log = Arc::new(Log::default());
    let started = start(
        Fake {
            pump: Pump::EndsAlone,
            ..Fake::new(&log)
        },
        WAIT,
    );
    assert_eq!(started.events.recv_timeout(WAIT), Ok(Event::Ended));
    let calls = log.until("unregister_class");
    assert_eq!(
        calls[calls.len() - 3..],
        ["remove_input", "destroy_window", "unregister_class"]
    );
}

#[test]
fn a_panic_in_the_loop_is_reported_ended_and_still_released() {
    let log = Arc::new(Log::default());
    let started = start(
        Fake {
            pump: Pump::Panics,
            ..Fake::new(&log)
        },
        WAIT,
    );
    assert_eq!(started.events.recv_timeout(WAIT), Ok(Event::Ended));
    let calls = log.until("unregister_class");
    assert_eq!(
        calls[calls.len() - 3..],
        ["remove_input", "destroy_window", "unregister_class"]
    );
}

#[test]
fn a_panic_in_the_callback_ends_the_watch_and_never_unwinds_out_of_the_worker() {
    let log = Arc::new(Log::default());
    let started = start_with(
        Fake {
            inputs: vec![key(KEYBOARD)],
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |event| {
            assert!(matches!(event, Event::Ended), "the callback panics");
        },
    );
    assert_eq!(started.events.recv_timeout(WAIT), Ok(Event::Ended));
    log.until("unregister_class");
}

#[test]
fn a_stop_while_the_loop_is_busy_leaves_the_worker_to_finish_alone() {
    let log = Arc::new(Log::default());
    let (release, busy) = channel();
    let started = start(
        Fake {
            pump: Pump::Busy(busy),
            ..Fake::new(&log)
        },
        Duration::from_millis(100),
    );
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
    // The loop is running, so the stop finds it busy.
    log.until("pump");
    let before = Instant::now();
    drop(started.watch);
    // The stop gave up after its wait, with the window still held by the worker.
    assert!(before.elapsed() < WAIT);
    assert!(!log.calls().contains(&"remove_input"), "{:?}", log.calls());
    release.send(()).unwrap();
    // Once the loop returns, the worker releases its own window.
    let calls = log.until("unregister_class");
    assert_eq!(
        calls[calls.len() - 3..],
        ["remove_input", "destroy_window", "unregister_class"]
    );
    // A stop is not an end.
    no_more(&started.events);
}

#[test]
fn a_stop_during_a_setup_that_never_finishes_does_not_wait_and_never_listens() {
    let log = Arc::new(Log::default());
    let (release, hold) = channel();
    let started = start(
        Fake {
            hold_setup: Some(hold),
            ..Fake::new(&log)
        },
        Duration::from_millis(100),
    );
    let before = Instant::now();
    drop(started.watch);
    assert!(before.elapsed() < WAIT);
    assert!(log.calls().is_empty());
    release.send(()).unwrap();
    // The setup finishes alone, sees the stop and releases itself without a loop.
    let calls = log.until("unregister_class");
    assert!(!calls.contains(&"pump"));
    assert_eq!(
        calls[calls.len() - 3..],
        ["remove_input", "destroy_window", "unregister_class"]
    );
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
    no_more(&started.events);
}

#[test]
fn dropping_the_sender_of_events_cannot_hold_the_worker() {
    // The worker owns its callbacks, so a caller that stopped listening
    // cannot make the loop wait for it.
    let log = Arc::new(Log::default());
    let started = start(
        Fake {
            inputs: vec![key(KEYBOARD); 4],
            ..Fake::new(&log)
        },
        WAIT,
    );
    drop(started.events);
    drop(started.watch);
    log.until("unregister_class");
}

// The process-wide registration owner.

#[test]
fn a_window_that_cannot_take_the_owner_registers_nothing_and_leaves_it_alone() {
    let owner = owner();
    owner.store(true, Ordering::SeqCst);
    let log = Arc::new(Log::default());
    let mut window = Window::new(Fake::new(&log), owner);
    assert_eq!(window.open().err(), Some(BUSY));
    // It releases what it made, never touches the registration it does not
    // hold, and the other holder keeps the owner.
    assert_eq!(
        log.calls(),
        [
            "register_class",
            "create_window",
            "destroy_window",
            "unregister_class"
        ]
    );
    assert!(owner.load(Ordering::SeqCst));
}

#[test]
fn the_owner_is_given_back_only_after_the_removal() {
    let owner = owner();
    let log = Arc::new(Log::default());
    let mut window = Window::new(
        Fake {
            held_at_removal: Some(owner),
            ..Fake::new(&log)
        },
        owner,
    );
    assert!(window.open().is_ok());
    assert!(owner.load(Ordering::SeqCst));
    window.close();
    assert!(!owner.load(Ordering::SeqCst));
    // A second window may now register.
    let mut next = Window::new(Fake::new(&log), owner);
    assert!(next.open().is_ok());
    next.close();
}

#[test]
fn a_failed_registration_gives_the_owner_back() {
    let owner = owner();
    let log = Arc::new(Log::default());
    let mut window = Window::new(
        Fake {
            fail: Some("register_input"),
            ..Fake::new(&log)
        },
        owner,
    );
    assert_eq!(window.open().err(), Some(7));
    assert!(!owner.load(Ordering::SeqCst));
}

#[test]
fn a_new_sink_cannot_register_while_a_detached_one_still_holds_the_entry() {
    let owner = owner();
    let first_log = Arc::new(Log::default());
    let (release, busy) = channel();
    let first = start_owned(
        Fake {
            pump: Pump::Busy(busy),
            ..Fake::new(&first_log)
        },
        Duration::from_millis(50),
        owner,
    );
    assert_eq!(first.opened.recv_timeout(WAIT), Ok(Ok(())));
    first_log.until("pump");
    // The stop gives up on the busy worker and detaches it.
    drop(first.watch);
    assert!(!first_log.calls().contains(&"remove_input"));
    // The successor is refused while the detached worker holds the entry.
    let second_log = Arc::new(Log::default());
    let second = start_owned(Fake::new(&second_log), WAIT, owner);
    assert_eq!(second.opened.recv_timeout(WAIT), Ok(Err(BUSY)));
    assert!(!second_log.calls().contains(&"register_input"));
    drop(second.watch);
    // The detached worker removes its own registration, then frees the entry,
    // and only then may a successor register.
    release.send(()).unwrap();
    first_log.until("unregister_class");
    let third_log = Arc::new(Log::default());
    let third = start_owned(Fake::new(&third_log), WAIT, owner);
    assert_eq!(third.opened.recv_timeout(WAIT), Ok(Ok(())));
    drop(third.watch);
    assert!(
        third_log.calls().contains(&"register_input"),
        "{:?}",
        third_log.calls()
    );
}

// Several subscribers, one sink.

/// Everything a subscriber was told, in order, from a channel.
fn heard(events: &Receiver<Event<u8>>, count: usize) -> Vec<Event<u8>> {
    (0..count)
        .map(|_| events.recv_timeout(WAIT).expect("an event"))
        .collect()
}

fn named_key() -> Event<u8> {
    Event::Key(Key {
        device: WANTED,
        make_code: 0x1E,
        flags: 0,
        virtual_key: 0x41,
        message_time: 77,
        observed: 42,
    })
}

#[test]
fn two_subscribers_each_hear_the_keys_and_one_leaving_leaves_the_other_registered() {
    let hub = Hub::new();
    let owner = owner();
    let log = Arc::new(Log::default());
    let (open, gate) = channel();
    let first = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            inputs: vec![key(KEYBOARD)],
            gate: Some(gate),
            ..Fake::new(&log)
        },
        WAIT,
        owner,
        |_| (),
    );
    assert_eq!(first.opened.recv_timeout(WAIT), Ok(Ok(())));
    // The second joins the running sink: its own Win32 surface is never used,
    // and it is told at once that the sink is open.
    let spare = Arc::new(Log::default());
    let second = start_in(&hub, Interest::KEYS, Fake::new(&spare), WAIT, owner, |_| ());
    assert_eq!(second.opened.recv_timeout(WAIT), Ok(Ok(())));
    assert!(spare.calls().is_empty());
    open.send(()).unwrap();
    assert_eq!(heard(&first.events, 1), [named_key()]);
    assert_eq!(heard(&second.events, 1), [named_key()]);

    drop(first.watch);
    // The other subscriber still has its registration and the owner.
    assert!(!log.calls().contains(&"remove_input"), "{:?}", log.calls());
    assert!(owner.load(Ordering::SeqCst));
    drop(second.watch);
    assert_eq!(
        log.calls(),
        [
            "register_class",
            "create_window",
            "register_input",
            "pump",
            "post",
            "remove_input",
            "destroy_window",
            "unregister_class",
        ]
    );
    assert!(!owner.load(Ordering::SeqCst));
}

#[test]
fn the_registration_is_removed_once_after_the_last_subscriber_whichever_leaves_last() {
    for first_leaves_first in [true, false] {
        let hub = Hub::new();
        let log = Arc::new(Log::default());
        let first = start_in(&hub, Interest::KEYS, Fake::new(&log), WAIT, owner(), |_| ());
        let second = start_in(&hub, Interest::KEYS, Fake::new(&log), WAIT, owner(), |_| ());
        assert_eq!(first.opened.recv_timeout(WAIT), Ok(Ok(())));
        assert_eq!(second.opened.recv_timeout(WAIT), Ok(Ok(())));
        let (earlier, later) = if first_leaves_first {
            (first.watch, second.watch)
        } else {
            (second.watch, first.watch)
        };
        drop(earlier);
        assert!(!log.calls().contains(&"remove_input"));
        drop(later);
        let calls = log.calls();
        assert_eq!(
            calls.iter().filter(|call| **call == "remove_input").count(),
            1
        );
        assert_eq!(calls.iter().filter(|call| **call == "post").count(), 1);
    }
}

#[test]
fn a_subscriber_that_joins_during_the_setup_is_answered_with_the_first() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (release, hold) = channel();
    let first = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            hold_setup: Some(hold),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    let second = start_in(
        &hub,
        Interest::KEYS,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    assert!(second.opened.try_recv().is_err());
    release.send(()).unwrap();
    assert_eq!(first.opened.recv_timeout(WAIT), Ok(Ok(())));
    assert_eq!(second.opened.recv_timeout(WAIT), Ok(Ok(())));
    assert_eq!(
        log.calls()
            .iter()
            .filter(|call| **call == "register_input")
            .count(),
        1
    );
}

#[test]
fn a_failed_setup_is_reported_to_every_subscriber_that_waited_for_it() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (release, hold) = channel();
    let first = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            fail: Some("register_input"),
            hold_setup: Some(hold),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    let second = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    release.send(()).unwrap();
    assert_eq!(first.opened.recv_timeout(WAIT), Ok(Err(7)));
    assert_eq!(second.opened.recv_timeout(WAIT), Ok(Err(7)));
    assert!(!log.calls().contains(&"register_hid"));
    no_more(&first.events);
    no_more(&second.events);
}

#[test]
fn a_subscriber_after_a_failed_setup_starts_a_sink_of_its_own() {
    let hub = Hub::new();
    let owner = owner();
    let failed_log = Arc::new(Log::default());
    let failed = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            fail: Some("create_window"),
            ..Fake::new(&failed_log)
        },
        WAIT,
        owner,
        |_| (),
    );
    assert_eq!(failed.opened.recv_timeout(WAIT), Ok(Err(7)));
    failed_log.until("unregister_class");
    let log = Arc::new(Log::default());
    let next = start_in(&hub, Interest::KEYS, Fake::new(&log), WAIT, owner, |_| ());
    assert_eq!(next.opened.recv_timeout(WAIT), Ok(Ok(())));
    assert!(log.calls().contains(&"register_input"));
}

#[test]
fn a_sink_that_is_closing_takes_no_subscriber_and_its_successor_waits_for_the_owner() {
    let hub = Hub::new();
    let owner = owner();
    let first_log = Arc::new(Log::default());
    let (release, busy) = channel();
    let first = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            pump: Pump::Busy(busy),
            ..Fake::new(&first_log)
        },
        Duration::from_millis(50),
        owner,
        |_| (),
    );
    assert_eq!(first.opened.recv_timeout(WAIT), Ok(Ok(())));
    first_log.until("pump");
    drop(first.watch);
    // The old worker is detached and still holds the entry. A new subscriber
    // must not join it: it starts its own sink, which is refused as busy.
    let second_log = Arc::new(Log::default());
    let second = start_in(
        &hub,
        Interest::KEYS,
        Fake::new(&second_log),
        WAIT,
        owner,
        |_| (),
    );
    assert_eq!(second.opened.recv_timeout(WAIT), Ok(Err(BUSY)));
    drop(second.watch);
    release.send(()).unwrap();
    first_log.until("unregister_class");
}

#[test]
fn hid_subscribers_add_the_page_only_entries_once_and_they_go_with_the_sink() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (open, gate) = channel();
    let keys = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            late: Some((
                gate,
                vec![
                    key(KEYBOARD),
                    hid(KEYBOARD),
                    hid(OTHER),
                    Input::Lost { device: KEYBOARD },
                    Input::Lost { device: OTHER },
                    Input::Lost { device: 0 },
                    Input::DeviceChange(OTHER),
                    Input::DeviceChange(KEYBOARD),
                ],
            )),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(keys.opened.recv_timeout(WAIT), Ok(Ok(())));
    // Nobody wants HID yet: the keyboard registration alone.
    assert!(!log.calls().contains(&"register_hid"));
    let spare = Arc::new(Log::default());
    let first = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake::new(&spare),
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(first.opened.recv_timeout(WAIT), Ok(Ok(())));
    let second = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake::new(&spare),
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(second.opened.recv_timeout(WAIT), Ok(Ok(())));
    let registered = |calls: Vec<&str>| calls.iter().filter(|c| **c == "register_hid").count();
    assert_eq!(registered(log.calls()), 1);
    open.send(()).unwrap();

    assert_eq!(heard(&first.events, 5), layers_heard());
    assert_eq!(heard(&second.events, 5), layers_heard());
    // A subscriber of keys alone hears no HID report and no reset.
    assert_eq!(heard(&keys.events, 1), [named_key()]);
    no_more(&keys.events);

    // The page entries stay while a HID subscriber remains, and go with the
    // last of them, while the keyboard registration stays for the subscriber
    // of keys.
    drop(first.watch);
    assert_eq!(registered(log.calls()), 1);
    drop(second.watch);
    let calls = log.until("remove_hid");
    assert!(!calls.contains(&"remove_input"), "{calls:?}");
    drop(keys.watch);
    let calls = log.calls();
    assert_eq!(
        calls[calls.len() - 3..],
        ["remove_input", "destroy_window", "unregister_class"]
    );
    assert!(!calls.contains(&"remove_input_and_hid"));
}

/// What a subscriber of keys and HID hears of the inputs of the HID test.
fn layers_heard() -> Vec<Event<u8>> {
    vec![
        named_key(),
        Event::Hid(Hid {
            device: WANTED,
            handle: KEYBOARD as u64,
            report: Report::new(&[0x04, 0x0A, 0xD3]),
        }),
        Event::Reset(Reset::PacketFailed),
        Event::Reset(Reset::PacketFailed),
        Event::Reset(Reset::DeviceChanged),
    ]
}

#[test]
fn a_hid_subscriber_that_joins_during_the_setup_adds_the_entries_after_it() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (release, hold) = channel();
    let keys = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            hold_setup: Some(hold),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    let layers = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    assert!(layers.opened.try_recv().is_err());
    release.send(()).unwrap();
    assert_eq!(keys.opened.recv_timeout(WAIT), Ok(Ok(())));
    assert_eq!(layers.opened.recv_timeout(WAIT), Ok(Ok(())));
    let calls = log.calls();
    let at = |name| calls.iter().position(|call| *call == name).unwrap();
    assert!(at("register_input") < at("register_hid"));
    assert_eq!(
        calls.iter().filter(|call| **call == "register_hid").count(),
        1
    );
}

#[test]
fn a_hid_registration_that_fails_fails_only_the_subscriber_that_needed_it() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (open, gate) = channel();
    let keys = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            fail: Some("register_hid"),
            late: Some((gate, vec![key(KEYBOARD)])),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(keys.opened.recv_timeout(WAIT), Ok(Ok(())));
    let layers = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(layers.opened.recv_timeout(WAIT), Ok(Err(9)));
    open.send(()).unwrap();
    // The sink and its other subscriber go on, with no HID entries to remove.
    assert_eq!(heard(&keys.events, 1), [named_key()]);
    no_more(&layers.events);
    drop(layers.watch);
    drop(keys.watch);
    assert!(log.calls().contains(&"remove_input"));
    assert!(!log.calls().contains(&"remove_input_and_hid"));
}

#[test]
fn a_subscriber_whose_callback_panics_ends_alone_and_the_others_go_on() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (open, gate) = channel();
    let panicking = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            inputs: vec![key(KEYBOARD), key(KEYBOARD)],
            gate: Some(gate),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |event| assert!(matches!(event, Event::Ended), "the callback panics"),
    );
    let steady = start_in(
        &hub,
        Interest::KEYS,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    open.send(()).unwrap();
    assert_eq!(panicking.events.recv_timeout(WAIT), Ok(Event::Ended));
    // Both keys reach the subscriber that did not panic, and the sink stays up.
    assert_eq!(heard(&steady.events, 2), [named_key(), named_key()]);
    // The one that panicked is gone from the sink: it hears nothing more.
    no_more(&panicking.events);
    assert!(!log.calls().contains(&"post"));
    drop(panicking.watch);
    assert!(!log.calls().contains(&"remove_input"));
    drop(steady.watch);
    assert!(log.calls().contains(&"remove_input"));
}

#[test]
fn a_loop_that_ends_alone_ends_every_subscriber() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (open, gate) = channel();
    let first = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            pump: Pump::EndsAlone,
            gate: Some(gate),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    let second = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    open.send(()).unwrap();
    assert_eq!(first.events.recv_timeout(WAIT), Ok(Event::Ended));
    assert_eq!(second.events.recv_timeout(WAIT), Ok(Event::Ended));
    // Ended after the registration is released, so a restart can register.
    let calls = log.until("unregister_class");
    assert!(calls.contains(&"remove_input_and_hid"));
}

#[test]
fn the_names_are_resolved_once_for_all_subscribers() {
    let shared = Shared::new();
    let events: Vec<Arc<Mutex<Vec<Event<u8>>>>> = (0..2).map(|_| Arc::default()).collect();
    for sink in &events {
        let sink = Arc::clone(sink);
        let listener = Typed {
            interest: Interest::KEYS,
            classify: Box::new(classify),
            publish: Box::new(move |event| sink.lock().unwrap().push(event)),
            caught_up: None,
            known: std::collections::HashMap::new(),
        };
        assert!(
            shared
                .join(Interest::KEYS, Box::new(listener), Box::new(|_| ()))
                .is_ok()
        );
    }
    let resolved = Mutex::new(Vec::new());
    let mut recorded = |device| {
        resolved.lock().unwrap().push(device);
        resolve(device)
    };
    let mut dispatcher = Dispatcher {
        shared: &shared,
        resolve: &mut recorded,
        clock,
        names: std::collections::HashMap::new(),
    };
    for input in [key(KEYBOARD), key(KEYBOARD), key(OTHER)] {
        dispatcher.on(input);
    }
    for sink in &events {
        assert_eq!(sink.lock().unwrap().len(), 2);
    }
    assert_eq!(*resolved.lock().unwrap(), [KEYBOARD, OTHER]);
}

#[test]
fn a_report_keeps_its_first_bytes_only() {
    let long: Vec<u8> = (0..80).collect();
    assert_eq!(super::REPORT_BYTES, 64);
    assert_eq!(Report::new(&long).bytes(), &long[..64]);
    assert_eq!(Report::new(&long[..64]).bytes(), &long[..64]);
    assert_eq!(Report::new(&long[..65]).bytes(), &long[..64]);
    assert_eq!(Report::new(&[4, 10]).bytes(), [4, 10]);
    assert!(Report::new(&[]).bytes().is_empty());
}

#[test]
fn a_closing_sink_hands_a_joining_listener_back() {
    let shared = Shared::new();
    shared.close_to_subscribers();
    let listener = Typed {
        interest: Interest::KEYS,
        classify: Box::new(classify),
        publish: Box::new(|_: Event<u8>| ()),
        caught_up: None,
        known: std::collections::HashMap::new(),
    };
    assert!(
        shared
            .join(Interest::KEYS, Box::new(listener), Box::new(|_| ()))
            .is_err()
    );
}

#[test]
fn a_device_that_changes_is_named_again_by_every_subscriber() {
    let shared = Shared::new();
    let events: Arc<Mutex<Vec<Event<u8>>>> = Arc::default();
    let sink = Arc::clone(&events);
    let listener = Typed {
        interest: Interest::KEYS,
        classify: Box::new(classify),
        publish: Box::new(move |event| sink.lock().unwrap().push(event)),
        caught_up: None,
        known: std::collections::HashMap::new(),
    };
    assert!(
        shared
            .join(Interest::KEYS, Box::new(listener), Box::new(|_| ()))
            .is_ok()
    );
    // The handle first names the wanted keyboard, then another device.
    let mut names = ["keyboard", "other"].into_iter();
    let mut resolve = move |_| Ok(names.next().map(str::to_owned));
    let mut dispatcher = Dispatcher {
        shared: &shared,
        resolve: &mut resolve,
        clock,
        names: std::collections::HashMap::new(),
    };
    for input in [key(KEYBOARD), Input::DeviceChange(KEYBOARD), key(KEYBOARD)] {
        dispatcher.on(input);
    }
    assert_eq!(events.lock().unwrap().len(), 1);
}

#[test]
fn a_session_change_resets_the_hid_subscribers_and_no_one_else() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (open, gate) = channel();
    let keys = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            late: Some((gate, vec![Input::Session, key(KEYBOARD)])),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(keys.opened.recv_timeout(WAIT), Ok(Ok(())));
    let layers = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(layers.opened.recv_timeout(WAIT), Ok(Ok(())));
    open.send(()).unwrap();
    assert_eq!(
        heard(&layers.events, 2),
        [Event::Reset(Reset::Session), named_key()]
    );
    assert_eq!(heard(&keys.events, 1), [named_key()]);
    no_more(&keys.events);
}

#[test]
fn a_device_change_resets_only_for_a_device_the_subscriber_names() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (open, gate) = channel();
    let layers = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake {
            late: Some((
                gate,
                vec![
                    // A mouse, never seen: not the keyboard.
                    Input::DeviceChange(OTHER),
                    // The keyboard arriving, never seen before.
                    Input::DeviceChange(KEYBOARD),
                    key(KEYBOARD),
                    // The keyboard leaving, which was known.
                    Input::DeviceChange(KEYBOARD),
                    // A foreign device that was known leaving.
                    key(OTHER),
                    Input::DeviceChange(OTHER),
                ],
            )),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(layers.opened.recv_timeout(WAIT), Ok(Ok(())));
    open.send(()).unwrap();
    assert_eq!(
        heard(&layers.events, 3),
        [
            Event::Reset(Reset::DeviceChanged),
            named_key(),
            Event::Reset(Reset::DeviceChanged),
        ]
    );
    no_more(&layers.events);
}

#[test]
fn the_page_entries_are_added_for_a_later_hid_subscriber_and_removed_with_the_last() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let keys = start_in(&hub, Interest::KEYS, Fake::new(&log), WAIT, owner(), |_| ());
    assert_eq!(keys.opened.recv_timeout(WAIT), Ok(Ok(())));
    let count = |name: &str| log.calls().iter().filter(|call| **call == name).count();
    for round in 1..=2 {
        let layers = start_in(
            &hub,
            Interest::KEYS_AND_HID,
            Fake::new(&Arc::default()),
            WAIT,
            owner(),
            |_| (),
        );
        // The worker makes the registration and answers.
        assert_eq!(layers.opened.recv_timeout(WAIT), Ok(Ok(())));
        assert_eq!(count("register_hid"), round);
        drop(layers.watch);
        log.until("remove_hid");
        let end = Instant::now() + WAIT;
        while count("remove_hid") < round && Instant::now() < end {
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(count("remove_hid"), round);
        // The keyboard registration is never touched while the keys remain.
        assert!(!log.calls().contains(&"remove_input"));
    }
    drop(keys.watch);
    assert!(log.calls().contains(&"remove_input"));
}

#[test]
fn a_hid_request_the_ending_worker_never_served_is_answered_with_an_error() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (open, gate) = channel();
    let keys = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            pump: Pump::EndsAlone,
            gate: Some(gate),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(keys.opened.recv_timeout(WAIT), Ok(Ok(())));
    let layers = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    // The worker is busy: the request waits, and nothing has been registered.
    assert!(layers.opened.try_recv().is_err());
    assert!(!log.calls().contains(&"register_hid"));
    open.send(()).unwrap();
    // The loop ends without serving it, and the subscriber is not left waiting.
    assert_eq!(layers.opened.recv_timeout(WAIT), Ok(Err(ABORTED)));
    // Told once: the answer is not followed by an end.
    no_more(&layers.events);
}

#[test]
fn a_named_keyboard_that_leaves_resets_even_when_its_name_no_longer_resolves() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (open, gate) = channel();
    let layers = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake {
            late: Some((gate, vec![key(LEAVER), Input::DeviceChange(LEAVER)])),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(layers.opened.recv_timeout(WAIT), Ok(Ok(())));
    open.send(()).unwrap();
    assert_eq!(
        heard(&layers.events, 2),
        [named_key(), Event::Reset(Reset::DeviceChanged)]
    );
}

#[test]
fn registrations_requested_while_the_worker_is_busy_are_made_once() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (open, gate) = channel();
    let keys = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            gate: Some(gate),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(keys.opened.recv_timeout(WAIT), Ok(Ok(())));
    let first = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    let second = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    // Two requests wait for the busy worker, each with its own wake.
    assert!(first.opened.try_recv().is_err());
    assert!(second.opened.try_recv().is_err());
    open.send(()).unwrap();
    assert_eq!(first.opened.recv_timeout(WAIT), Ok(Ok(())));
    assert_eq!(second.opened.recv_timeout(WAIT), Ok(Ok(())));
    // Let the second wake be served too before looking.
    thread::sleep(Duration::from_millis(50));
    let calls = log.calls();
    assert_eq!(calls.iter().filter(|c| **c == "register_hid").count(), 1);
    assert!(!calls.contains(&"remove_hid"));
}

#[test]
fn the_only_hid_subscriber_leaving_while_the_entries_are_added_has_them_removed() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (hold, held) = channel();
    let keys = start_in(
        &hub,
        Interest::KEYS,
        Fake {
            hold_register: Some(Arc::new(Mutex::new(held))),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    assert_eq!(keys.opened.recv_timeout(WAIT), Ok(Ok(())));
    let layers = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    // The worker is inside the registration when the subscriber leaves.
    log.until("register_hid");
    drop(layers.watch);
    hold.send(()).unwrap();
    let calls = log.until("remove_hid");
    assert!(calls.contains(&"remove_hid"), "{calls:?}");
    drop(keys.watch);
}

#[test]
fn a_hid_subscriber_that_leaves_during_the_first_setup_add_has_the_entries_removed() {
    let hub = Hub::new();
    let log = Arc::new(Log::default());
    let (hold, held) = channel();
    let layers = start_in(
        &hub,
        Interest::KEYS_AND_HID,
        Fake {
            hold_register: Some(Arc::new(Mutex::new(held))),
            ..Fake::new(&log)
        },
        WAIT,
        owner(),
        |_| (),
    );
    // The worker is inside the first add. A subscriber of keys joins, and the
    // HID subscriber leaves.
    log.until("register_hid");
    let keys = start_in(
        &hub,
        Interest::KEYS,
        Fake::new(&Arc::default()),
        WAIT,
        owner(),
        |_| (),
    );
    drop(layers.watch);
    hold.send(()).unwrap();
    assert_eq!(keys.opened.recv_timeout(WAIT), Ok(Ok(())));
    let calls = log.until("remove_hid");
    assert!(calls.contains(&"remove_hid"), "{calls:?}");
    drop(keys.watch);
}
