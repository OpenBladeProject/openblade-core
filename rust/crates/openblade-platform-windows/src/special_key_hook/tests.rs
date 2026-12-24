//! The special-key hook over a scripted Win32 surface. No test installs a hook
//! or pumps a real message queue.
use std::{
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, channel},
    },
    thread,
    time::{Duration, Instant},
};

use super::{BUSY, Code, Decide, Edge, Hook, Owner, Surface, Waker, spawn};

const WAIT: Duration = Duration::from_secs(5);

/// A hook owner of this test alone, as the process has one.
fn owner() -> Owner {
    Box::leak(Box::new(AtomicBool::new(false)))
}

fn edge(virtual_key: u32) -> Edge {
    Edge {
        virtual_key,
        scan_code: 0x49,
        key_down: true,
        time: 5,
    }
}

/// What the scripted Win32 recorded, shared with the test.
#[derive(Default)]
struct Log {
    calls: Mutex<Vec<&'static str>>,
    woken: Mutex<bool>,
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
            .iter()
            .copied()
            .filter(|call| *call != "wake")
            .collect()
    }

    /// Wait until the script made `call` `count` times; the calls so far.
    fn until(&self, call: &'static str, count: usize) -> Vec<&'static str> {
        let end = Instant::now() + WAIT;
        loop {
            let calls = self.calls();
            if calls.iter().filter(|seen| **seen == call).count() >= count || Instant::now() > end {
                return calls;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn wake(&self) {
        self.push("wake");
        *self.woken.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.wake.notify_all();
    }

    /// Block until woken, as a message wait does, and consume the wake.
    fn wait_for_wake(&self) {
        let held = self.woken.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut held, _) = self
            .wake
            .wait_timeout_while(held, WAIT, |woken| !*woken)
            .unwrap_or_else(PoisonError::into_inner);
        *held = false;
    }
}

/// How the scripted message loop behaves after it showed its edges.
#[derive(Clone, Copy)]
enum Pump {
    /// Waits to be woken, like a loop with nothing to do.
    UntilWoken,
    Fails(Code),
    Quits,
    Panics,
}

struct Fake {
    log: Arc<Log>,
    install_fails: Option<Code>,
    /// The install after the first one fails with this.
    reinstall_fails: Option<Code>,
    /// The first removal fails with this.
    uninstall_fails: Option<Code>,
    /// Shown to the decision at the first pump.
    edges: Vec<Edge>,
    verdicts: Arc<Mutex<Vec<bool>>>,
    pump: Pump,
    /// The installation waits for this, like a Win32 that never answers.
    hold_install: Option<Receiver<()>>,
    installed: Arc<AtomicUsize>,
}

impl Fake {
    fn new(log: &Arc<Log>) -> Self {
        Self {
            log: Arc::clone(log),
            install_fails: None,
            reinstall_fails: None,
            uninstall_fails: None,
            edges: Vec::new(),
            verdicts: Arc::default(),
            pump: Pump::UntilWoken,
            hold_install: None,
            installed: Arc::default(),
        }
    }
}

impl Surface for Fake {
    type Handle = usize;

    fn install(&mut self) -> Result<usize, Code> {
        if let Some(hold) = self.hold_install.take() {
            let _ = hold.recv_timeout(WAIT);
        }
        self.log.push("install");
        if let Some(code) = self.install_fails {
            return Err(code);
        }
        let made = self.installed.fetch_add(1, Ordering::SeqCst) + 1;
        if made > 1
            && let Some(code) = self.reinstall_fails
        {
            return Err(code);
        }
        Ok(made)
    }

    fn pump(&mut self, decide: &mut dyn FnMut(Edge) -> bool) -> Result<bool, Code> {
        self.log.push("pump");
        for edge in self.edges.drain(..) {
            let verdict = decide(edge);
            self.verdicts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(verdict);
        }
        match self.pump {
            Pump::UntilWoken => {
                self.log.wait_for_wake();
                Ok(true)
            }
            Pump::Fails(code) => Err(code),
            Pump::Quits => Ok(false),
            Pump::Panics => panic!("the loop"),
        }
    }

    fn uninstall(&mut self, handle: usize) -> Result<(), Code> {
        assert!(handle > 0);
        self.log.push("uninstall");
        match self.uninstall_fails.take() {
            Some(code) => Err(code),
            None => Ok(()),
        }
    }

    fn waker(&self) -> Waker {
        let log = Arc::clone(&self.log);
        Arc::new(move || log.wake())
    }
}

struct Started {
    hook: Hook,
    opened: Receiver<Result<(), Code>>,
    ended: Receiver<Option<Code>>,
}

fn start(fake: Fake, owner: Owner, stop_wait: Duration, decide: Decide) -> Started {
    let (opened_tx, opened) = channel();
    let (ended_tx, ended) = channel();
    let hook = spawn(
        owner,
        stop_wait,
        move || fake,
        decide,
        move |result| {
            let _ = opened_tx.send(result);
        },
        move |code| {
            let _ = ended_tx.send(code);
        },
    )
    .unwrap();
    Started {
        hook,
        opened,
        ended,
    }
}

fn swallow_page_up() -> Decide {
    Box::new(|edge| edge.virtual_key == 0x21)
}

#[test]
fn the_hook_shows_each_edge_to_the_decision_and_a_stop_removes_it_once() {
    let log = Arc::new(Log::default());
    let owner = owner();
    let fake = Fake {
        edges: vec![edge(0x21), edge(0x22)],
        ..Fake::new(&log)
    };
    let verdicts = Arc::clone(&fake.verdicts);
    let started = start(fake, owner, WAIT, swallow_page_up());
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
    log.until("pump", 1);
    assert!(owner.load(Ordering::SeqCst));
    drop(started.hook);
    assert_eq!(
        *verdicts.lock().unwrap(),
        [true, false],
        "the decision answers each edge"
    );
    let calls = log.calls();
    assert_eq!(calls[..2], ["install", "pump"]);
    assert_eq!(calls.iter().filter(|call| **call == "uninstall").count(), 1);
    // A stop that is waited for has given everything back.
    assert!(!owner.load(Ordering::SeqCst));
    assert!(started.ended.try_recv().is_err());
}

#[test]
fn a_hook_that_cannot_take_the_owner_installs_nothing_and_leaves_it_alone() {
    let owner = owner();
    owner.store(true, Ordering::SeqCst);
    let log = Arc::new(Log::default());
    let started = start(Fake::new(&log), owner, WAIT, swallow_page_up());
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Err(BUSY)));
    drop(started.hook);
    assert!(log.calls().is_empty());
    assert!(owner.load(Ordering::SeqCst), "the other holder keeps it");
    assert!(started.ended.try_recv().is_err());
}

#[test]
fn a_failed_install_is_reported_and_gives_the_owner_back() {
    let owner = owner();
    let log = Arc::new(Log::default());
    let started = start(
        Fake {
            install_fails: Some(5),
            ..Fake::new(&log)
        },
        owner,
        WAIT,
        swallow_page_up(),
    );
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Err(5)));
    drop(started.hook);
    assert_eq!(log.calls(), ["install"]);
    assert!(!owner.load(Ordering::SeqCst));
    // A setup that failed is no hook that ended.
    assert!(started.ended.try_recv().is_err());
}

#[test]
fn a_reinstall_installs_the_new_hook_before_it_removes_the_old_one() {
    let owner = owner();
    let log = Arc::new(Log::default());
    let started = start(Fake::new(&log), owner, WAIT, swallow_page_up());
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
    log.until("pump", 1);
    started.hook.reinstall();
    let calls = log.until("pump", 2);
    let installs: Vec<_> = calls
        .iter()
        .enumerate()
        .filter(|(_, call)| matches!(**call, "install" | "uninstall"))
        .map(|(_, call)| *call)
        .collect();
    assert_eq!(installs, ["install", "install", "uninstall"]);
    // The setup is reported once, however often the hook is replaced.
    assert!(started.opened.try_recv().is_err());
    drop(started.hook);
    assert!(!owner.load(Ordering::SeqCst));
    assert_eq!(
        log.calls()
            .iter()
            .filter(|call| **call == "uninstall")
            .count(),
        2
    );
    assert!(started.ended.try_recv().is_err());
}

#[test]
fn a_reinstall_that_cannot_install_reports_the_error_and_removes_the_old_hook() {
    let owner = owner();
    let log = Arc::new(Log::default());
    let started = start(
        Fake {
            reinstall_fails: Some(31),
            ..Fake::new(&log)
        },
        owner,
        WAIT,
        swallow_page_up(),
    );
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
    log.until("pump", 1);
    started.hook.reinstall();
    assert_eq!(started.ended.recv_timeout(WAIT), Ok(Some(31)));
    let calls = log.until("uninstall", 1);
    assert_eq!(calls, ["install", "pump", "install", "uninstall"]);
    drop(started.hook);
    assert!(!owner.load(Ordering::SeqCst));
}

#[test]
fn a_reinstall_whose_old_hook_windows_already_removed_goes_on() {
    let owner = owner();
    let log = Arc::new(Log::default());
    let started = start(
        Fake {
            uninstall_fails: Some(1404),
            ..Fake::new(&log)
        },
        owner,
        WAIT,
        swallow_page_up(),
    );
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
    log.until("pump", 1);
    started.hook.reinstall();
    log.until("pump", 2);
    assert!(started.ended.try_recv().is_err());
    drop(started.hook);
    assert!(!owner.load(Ordering::SeqCst));
}

#[test]
fn a_reinstall_whose_old_hook_cannot_be_removed_ends_with_that_error() {
    let owner = owner();
    let log = Arc::new(Log::default());
    let started = start(
        Fake {
            uninstall_fails: Some(5),
            ..Fake::new(&log)
        },
        owner,
        WAIT,
        swallow_page_up(),
    );
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
    log.until("pump", 1);
    started.hook.reinstall();
    assert_eq!(started.ended.recv_timeout(WAIT), Ok(Some(5)));
    // The new hook is taken down too, so one hook never outlives the report.
    let calls = log.until("uninstall", 2);
    assert_eq!(calls.iter().filter(|c| **c == "uninstall").count(), 2);
    drop(started.hook);
    assert!(!owner.load(Ordering::SeqCst));
}

#[test]
fn a_loop_that_fails_or_quits_is_reported_ended_and_still_released() {
    for (pump, code) in [(Pump::Fails(9), Some(9)), (Pump::Quits, None)] {
        let owner = owner();
        let log = Arc::new(Log::default());
        let started = start(
            Fake {
                pump,
                ..Fake::new(&log)
            },
            owner,
            WAIT,
            swallow_page_up(),
        );
        assert_eq!(started.ended.recv_timeout(WAIT), Ok(code));
        let calls = log.until("uninstall", 1);
        assert_eq!(calls, ["install", "pump", "uninstall"]);
        drop(started.hook);
        assert!(!owner.load(Ordering::SeqCst));
    }
}

#[test]
fn a_panic_in_the_thread_is_reported_ended_and_gives_the_owner_back() {
    let owner = owner();
    let log = Arc::new(Log::default());
    let started = start(
        Fake {
            pump: Pump::Panics,
            ..Fake::new(&log)
        },
        owner,
        WAIT,
        swallow_page_up(),
    );
    assert_eq!(started.ended.recv_timeout(WAIT), Ok(None));
    drop(started.hook);
    assert!(!owner.load(Ordering::SeqCst));
}

#[test]
fn a_stop_while_the_thread_is_stuck_leaves_it_to_finish_alone() {
    let owner = owner();
    let log = Arc::new(Log::default());
    let (release, hold) = channel();
    let started = start(
        Fake {
            hold_install: Some(hold),
            ..Fake::new(&log)
        },
        owner,
        Duration::from_millis(100),
        swallow_page_up(),
    );
    let before = Instant::now();
    drop(started.hook);
    // The stop gave up after its wait, with the owner still held by the thread.
    assert!(before.elapsed() < WAIT);
    assert!(owner.load(Ordering::SeqCst));
    release.send(()).unwrap();
    // The setup finishes alone, sees the stop, removes its hook without ever
    // pumping, and gives the owner back.
    let calls = log.until("uninstall", 1);
    assert_eq!(calls, ["install", "uninstall"]);
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
    let end = Instant::now() + WAIT;
    while owner.load(Ordering::SeqCst) && Instant::now() < end {
        thread::sleep(Duration::from_millis(2));
    }
    assert!(!owner.load(Ordering::SeqCst));
    assert!(started.ended.try_recv().is_err());
}

#[test]
fn a_successor_is_refused_while_a_detached_hook_still_holds_the_owner() {
    let owner = owner();
    let first_log = Arc::new(Log::default());
    let (release, hold) = channel();
    let first = start(
        Fake {
            hold_install: Some(hold),
            ..Fake::new(&first_log)
        },
        owner,
        Duration::from_millis(50),
        swallow_page_up(),
    );
    drop(first.hook);
    let second_log = Arc::new(Log::default());
    let second = start(Fake::new(&second_log), owner, WAIT, swallow_page_up());
    assert_eq!(second.opened.recv_timeout(WAIT), Ok(Err(BUSY)));
    drop(second.hook);
    release.send(()).unwrap();
    first_log.until("uninstall", 1);
    let end = Instant::now() + WAIT;
    while owner.load(Ordering::SeqCst) && Instant::now() < end {
        thread::sleep(Duration::from_millis(2));
    }
    let third_log = Arc::new(Log::default());
    let third = start(Fake::new(&third_log), owner, WAIT, swallow_page_up());
    assert_eq!(third.opened.recv_timeout(WAIT), Ok(Ok(())));
    drop(third.hook);
}

#[test]
fn a_reinstaller_asks_from_any_thread_and_is_inert_after_the_stop() {
    let owner = owner();
    let log = Arc::new(Log::default());
    let started = start(Fake::new(&log), owner, WAIT, swallow_page_up());
    assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
    log.until("pump", 1);
    let reinstaller = started.hook.reinstaller();
    thread::spawn({
        let reinstaller = reinstaller.clone();
        move || reinstaller.request()
    })
    .join()
    .unwrap();
    let calls = log.until("pump", 2);
    assert_eq!(calls.iter().filter(|call| **call == "install").count(), 2);
    drop(started.hook);
    let before = log.calls().len();
    reinstaller.request();
    thread::sleep(Duration::from_millis(20));
    assert_eq!(log.calls().len(), before);
}
