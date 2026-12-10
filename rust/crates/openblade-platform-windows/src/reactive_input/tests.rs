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
    BUSY, Code, Device, Environment, Event, Input, Key, Owner, Poster, Router, Watch, Win32,
    Window, spawn,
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

    /// Block until a close request was posted, as a message loop does.
    fn wait_for_post(&self) {
        let held = self.posted.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self
            .wake
            .wait_timeout_while(held, WAIT, |posted| !*posted)
            .unwrap_or_else(PoisonError::into_inner);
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
}

impl Fake {
    fn new(log: &Arc<Log>) -> Self {
        Self {
            log: Arc::clone(log),
            fail: None,
            inputs: Vec::new(),
            pump: Pump::UntilClosed,
            hold_setup: None,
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
        for input in self.inputs.drain(..) {
            on(input);
        }
        match &self.pump {
            Pump::UntilClosed => {
                self.log.wait_for_post();
                Ok(())
            }
            Pump::EndsAlone => Err(1),
            Pump::Panics => panic!("the loop"),
            Pump::Busy(release) => {
                let _ = release.recv_timeout(WAIT);
                Ok(())
            }
        }
    }

    fn remove_input(&mut self) {
        if let Some(owner) = self.held_at_removal {
            assert!(
                owner.load(Ordering::SeqCst),
                "the owner was given back early"
            );
        }
        self.log.push("remove_input");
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
        Arc::new(move |window| {
            assert_eq!(window, WINDOW);
            log.post();
        })
    }
}

fn key(device: Device) -> Input {
    Input::Key {
        device,
        make_code: 0x1E,
        flags: 0,
    }
}

fn resolve(device: Device) -> Result<Option<String>, Code> {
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
    events: Mutex<Vec<Event<u8>>>,
    resolved: Mutex<Vec<Device>>,
}

impl Routed {
    fn new() -> Self {
        Self {
            events: Mutex::default(),
            resolved: Mutex::default(),
        }
    }

    fn run(
        &self,
        inputs: &[Input],
        mut resolve: impl FnMut(Device) -> Result<Option<String>, Code>,
        classify: impl Fn(&str) -> Option<u8>,
    ) {
        let mut recorded = |device| {
            self.resolved.lock().unwrap().push(device);
            resolve(device)
        };
        let publish = |event| self.events.lock().unwrap().push(event);
        let mut router = Router {
            classify: &classify,
            resolve: &mut recorded,
            publish: &publish,
            clock,
            known: std::collections::HashMap::new(),
        };
        for input in inputs {
            router.on(*input);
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
            observed: 42,
        })]
    );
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
    let (events_tx, events) = channel();
    let (opened_tx, opened) = channel();
    let watch = spawn(
        Environment {
            owner,
            clock,
            stop_wait,
        },
        move || fake,
        resolve,
        classify,
        move |event| {
            on_event(&event);
            let _ = events_tx.send(event);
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
