//! Every name here is private to one test. The managed Agent is played by what
//! it does to a name: `NamedPipeServerStream` with `FirstPipeInstance`, two
//! instances and the same one-SID descriptor.

use std::{
    cell::{Cell, RefCell},
    env,
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::{
        Barrier,
        atomic::{AtomicU32, Ordering},
    },
};

use openblade_windows_host::pipe::{Connection, SESSION_INSTANCES};
use windows_sys::Win32::{
    Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT},
    System::Threading::{CreateMutexW, EVENT_ALL_ACCESS, OpenEventW, ResetEvent, SetEvent},
};

use super::*;

const PIPES: [SessionPipe; 4] = [
    SessionPipe::Display,
    SessionPipe::Gpu,
    SessionPipe::Audio,
    SessionPipe::Battery,
];
const MANAGED_INSTANCES: u32 = 2;

/// Time that passes only while a start waits, and what a dying Agent lets go of
/// on the way.
struct TestClock {
    start: Instant,
    waited: Cell<Duration>,
    held: RefCell<Vec<(Duration, OwnedHandle)>>,
}

impl TestClock {
    fn new() -> Self {
        Self::releasing(Vec::new())
    }

    fn releasing(held: Vec<(Duration, OwnedHandle)>) -> Self {
        Self {
            start: Instant::now(),
            waited: Cell::default(),
            held: RefCell::new(held),
        }
    }
}

impl Clock for TestClock {
    fn now(&self) -> Instant {
        self.start + self.waited.get()
    }

    fn sleep(&self, duration: Duration) {
        let now = self.waited.get() + duration;
        self.waited.set(now);
        self.held.borrow_mut().retain(|(at, _)| *at > now);
    }
}

/// One sign-in's names, and the stop events of the images started in it.
struct SignIn(String);

impl SignIn {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        Self(format!(
            "OpenBlade.Test.SignInLease.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn endpoint(&self, pipe: SessionPipe, instances: u32) -> Endpoint {
        Endpoint::new(format!(r"\\.\pipe\{}.{pipe:?}", self.0), instances).unwrap()
    }

    fn endpoints(&self) -> Endpoints {
        let of = |pipe| self.endpoint(pipe, SESSION_INSTANCES);
        Endpoints {
            display: of(SessionPipe::Display),
            gpu: of(SessionPipe::Gpu),
            audio: of(SessionPipe::Audio),
            battery: of(SessionPipe::Battery),
        }
    }

    fn stop(&self, image: &str) -> String {
        format!(r"Local\{}.Stop.{image}", self.0)
    }

    fn start(&self, image: &str) -> Result<SignInLease, Failure> {
        self.start_on(image, &TestClock::new())
    }

    fn start_on(&self, image: &str, clock: &impl Clock) -> Result<SignInLease, Failure> {
        SignInLease::acquire(self.endpoints(), &self.stop(image), clock)
    }

    /// Managed `TryAcquireStartupOwnership` of one pipe.
    fn managed(&self, pipe: SessionPipe) -> io::Result<Connection> {
        self.endpoint(pipe, MANAGED_INSTANCES).listen_first()
    }

    fn managed_agent(&self) -> io::Result<Vec<Connection>> {
        PIPES.into_iter().map(|pipe| self.managed(pipe)).collect()
    }

    fn assert_free(&self) {
        drop(
            self.start("after")
                .expect("a refusal kept part of the lease"),
        );
    }
}

#[track_caller]
fn owned(result: Result<SignInLease, Failure>) -> Owned {
    match result {
        Err(Failure::Quiet(owned)) => owned,
        Err(failure) => panic!("refused as {failure:?}"),
        Ok(_) => panic!("two Agents hold one sign-in"),
    }
}

fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16().chain([0]).collect()
}

/// Setup and the Tray open the event by name and never create it.
fn open_event(name: &str) -> Option<OwnedHandle> {
    // SAFETY: a NUL-terminated name; a successful open is owned here.
    unsafe {
        let raw = OpenEventW(EVENT_ALL_ACCESS, 0, wide(name).as_ptr());
        (!raw.is_null()).then(|| OwnedHandle::from_raw_handle(raw))
    }
}

#[test]
fn a_native_agent_refuses_every_later_agent_until_it_ends() {
    let sign_in = SignIn::new();
    let lease = sign_in.start("first").unwrap();
    // Another start of the image, and an upgraded one under another path,
    // whose stop event differs.
    for image in ["first", "upgraded"] {
        assert_eq!(
            owned(sign_in.start(image)),
            Owned::Pipe(SessionPipe::Display, 5)
        );
    }
    // A managed Agent fails on each of its names, not only the first.
    for pipe in PIPES {
        let error = sign_in.managed(pipe).expect_err("managed took a name");
        assert_eq!(error.raw_os_error(), Some(5), "{pipe:?}");
    }
    assert!(!lease.stop_requested().unwrap());
    drop(lease);
    sign_in.assert_free();
}

#[tokio::test]
async fn a_managed_agent_refuses_a_native_one_until_it_ends() {
    let sign_in = SignIn::new();
    let managed = sign_in.managed_agent().unwrap();
    assert_eq!(
        owned(sign_in.start("native")),
        Owned::Pipe(SessionPipe::Display, 5)
    );
    // Managed still has room for its second listener on every name.
    for pipe in PIPES {
        drop(sign_in.endpoint(pipe, MANAGED_INSTANCES).listen().unwrap());
    }
    drop(managed);
    // Tokio closes a pipe once its canceled completion has been drained.
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(sign_in.start_on("native", &SystemClock).unwrap());
    drop(sign_in.managed_agent().unwrap());
}

#[test]
fn any_held_part_refuses_the_whole_lease_and_names_itself() {
    for pipe in PIPES {
        let sign_in = SignIn::new();
        // A name made for one instance is full, which Windows reports as busy.
        for (instances, code) in [(1, 231), (MANAGED_INSTANCES, 5), (SESSION_INSTANCES, 5)] {
            let held = sign_in.endpoint(pipe, instances).claim().unwrap();
            assert_eq!(owned(sign_in.start("a")), Owned::Pipe(pipe, code));
            // What the refused start had taken is free again.
            for free in PIPES.into_iter().filter(|free| *free != pipe) {
                drop(sign_in.endpoint(free, SESSION_INSTANCES).claim().unwrap());
            }
            assert!(open_event(&sign_in.stop("a")).is_none());
            drop(held);
        }
        sign_in.assert_free();
    }
}

#[test]
fn an_existing_stop_event_is_refused_and_left_as_it_was() {
    let sign_in = SignIn::new();
    let name = sign_in.stop("a");
    let event = create_stop_event(&name).unwrap();
    // SAFETY: the event handle is owned by this test.
    unsafe {
        assert_ne!(SetEvent(event.as_raw_handle()), 0);
    }
    assert_eq!(owned(sign_in.start("a")), Owned::StopEndpoint(183));
    // SAFETY: as above.
    unsafe {
        assert_eq!(WaitForSingleObject(event.as_raw_handle(), 0), WAIT_OBJECT_0);
    }
    drop(event);
    // An object of another type under the name is no stop event either.
    // SAFETY: a NUL-terminated name; the handle is owned at once.
    let mutex = unsafe {
        let raw = CreateMutexW(std::ptr::null(), 0, wide(&name).as_ptr());
        assert!(!raw.is_null());
        OwnedHandle::from_raw_handle(raw)
    };
    assert_eq!(owned(sign_in.start("a")), Owned::StopEndpoint(6));
    drop(mutex);
    sign_in.assert_free();
}

#[test]
fn a_name_windows_cannot_create_is_a_failure_and_not_another_agent() {
    let sign_in = SignIn::new();
    let mut endpoints = sign_in.endpoints();
    endpoints.battery = Endpoint::new(r"\\.\not-a-pipe\battery".into(), 3).unwrap();
    let clock = TestClock::new();
    let failure = SignInLease::acquire(endpoints, &sign_in.stop("a"), &clock)
        .err()
        .expect("an invalid name was held");
    assert!(matches!(failure, Failure::Denied(_)), "{failure:?}");
    let failure = SignInLease::acquire(sign_in.endpoints(), r"Local\OpenBlade.Test\nested", &clock)
        .err()
        .expect("an invalid event name was held");
    assert!(matches!(failure, Failure::Denied(_)), "{failure:?}");
    // Neither is worth waiting for.
    assert_eq!(clock.waited.get(), Duration::ZERO);
    sign_in.assert_free();
}

/// A running or still ending Agent holds Display, so a duplicate never waits to
/// replace it.
#[test]
fn a_running_agent_is_refused_at_once() {
    let sign_in = SignIn::new();
    let _running = sign_in.start("a").unwrap();
    let clock = TestClock::new();
    assert_eq!(
        owned(sign_in.start_on("a", &clock)),
        Owned::Pipe(SessionPipe::Display, 5)
    );
    assert_eq!(clock.waited.get(), Duration::ZERO);
}

/// A dying Agent's handles close in any order. A start that has Display waits
/// for the rest, but no longer than two seconds.
#[test]
fn the_rest_of_an_ending_agent_is_awaited_within_the_bound() {
    const BOUND: Duration = Duration::from_secs(2);
    let sign_in = SignIn::new();
    let hold = |part: Option<SessionPipe>| match part {
        Some(pipe) => sign_in.endpoint(pipe, SESSION_INSTANCES).claim().unwrap(),
        None => create_stop_event(&sign_in.stop("a")).unwrap(),
    };
    for part in [
        Some(SessionPipe::Gpu),
        Some(SessionPipe::Audio),
        Some(SessionPipe::Battery),
        None,
    ] {
        for (released, starts) in [
            (Duration::from_secs(1), true),
            (BOUND, true),
            (BOUND + POLL, false),
        ] {
            let clock = TestClock::releasing(vec![(released, hold(part))]);
            assert_eq!(sign_in.start_on("a", &clock).is_ok(), starts, "{part:?}");
            assert_eq!(clock.waited.get(), released.min(BOUND), "{part:?}");
        }
    }
    sign_in.assert_free();
}

/// The names share one bound: time spent on one is gone for the next.
#[test]
fn a_name_that_closes_late_leaves_less_time_for_the_next() {
    let sign_in = SignIn::new();
    let claim = |pipe| sign_in.endpoint(pipe, SESSION_INSTANCES).claim().unwrap();
    let clock = TestClock::releasing(vec![
        (Duration::from_secs(1), claim(SessionPipe::Gpu)),
        (Duration::MAX, claim(SessionPipe::Audio)),
    ]);
    assert_eq!(
        owned(sign_in.start_on("a", &clock)),
        Owned::Pipe(SessionPipe::Audio, 5)
    );
    assert_eq!(clock.waited.get(), Duration::from_secs(2));
}

#[test]
fn of_agents_that_start_together_exactly_one_gets_the_sign_in() {
    const AGENTS: usize = 6;
    for round in 0..50 {
        let sign_in = SignIn::new();
        let barrier = Barrier::new(AGENTS);
        let (sign_in, barrier) = (&sign_in, &barrier);
        let results: Vec<_> = thread::scope(|scope| {
            let starts: Vec<_> = (0..AGENTS)
                .map(|agent| {
                    // Two images, so the stop event alone would admit two.
                    let image = if agent % 2 == 0 { "old" } else { "new" };
                    scope.spawn(move || {
                        barrier.wait();
                        let result = sign_in.start(image);
                        // Every loser has finished before the winner ends.
                        barrier.wait();
                        result.map(drop)
                    })
                })
                .collect();
            starts.into_iter().map(|s| s.join().unwrap()).collect()
        });
        let held = results.iter().filter(|result| result.is_ok()).count();
        assert_eq!(held, 1, "round {round}: {results:?}");
        for result in results.into_iter().filter(Result::is_err) {
            assert!(matches!(
                result,
                Err(Failure::Quiet(Owned::Pipe(SessionPipe::Display, _)))
            ));
        }
    }
}

/// A second session of the user, and another user after a fast switch, have
/// other names (`session_pipe_names_match_managed_endpoint_composition`).
#[test]
fn separate_sign_ins_hold_separate_leases() {
    let (first, second) = (SignIn::new(), SignIn::new());
    let _first = first.start("a").unwrap();
    let _second = second.start("a").unwrap();
    owned(first.start("a"));
    owned(second.start("a"));
}

/// The held instance is no listener: a role's two are, and a name whose role
/// this build does not have reads as busy, not as absent.
#[tokio::test]
async fn a_role_serves_beside_the_held_name_and_an_unserved_one_is_busy() {
    let sign_in = SignIn::new();
    let lease = sign_in.start("a").unwrap();
    let display = &lease.endpoints.display;
    let served = display.listen().unwrap();
    let _next = display.listen().unwrap();
    assert!(display.listen().is_err(), "a fourth instance");
    let client = |pipe| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!(r"\\.\pipe\{}.{pipe:?}", sign_in.0))
    };
    let _client = client(SessionPipe::Display).unwrap();
    tokio::time::timeout(Duration::from_secs(10), served.connect())
        .await
        .expect("the client reached another instance")
        .unwrap();
    for pipe in [SessionPipe::Gpu, SessionPipe::Audio, SessionPipe::Battery] {
        assert_eq!(client(pipe).unwrap_err().raw_os_error(), Some(231));
    }
}

#[test]
fn the_stop_event_reports_only_a_request() {
    let sign_in = SignIn::new();
    let lease = sign_in.start("a").unwrap();
    assert!(!lease.stop_requested().unwrap());
    let event = open_event(&sign_in.stop("a")).expect("the event has its name");
    // SAFETY: the opened event handle is owned here.
    unsafe {
        assert_ne!(SetEvent(event.as_raw_handle()), 0);
    }
    // It stays requested: the event is manual-reset.
    assert!(lease.stop_requested().unwrap());
    assert!(lease.stop_requested().unwrap());
    // SAFETY: as above.
    unsafe {
        assert_ne!(ResetEvent(event.as_raw_handle()), 0);
    }
    assert!(!lease.stop_requested().unwrap());
}

/// A child, such as the THX or SnapTap helper, must not keep the sign-in.
#[test]
fn no_child_process_inherits_the_lease() {
    let sign_in = SignIn::new();
    let lease = sign_in.start("a").unwrap();
    for handle in lease._claims.iter().chain([&lease.stop]) {
        let mut flags = 0;
        // SAFETY: a borrowed live handle and a writable u32.
        assert_ne!(
            unsafe { GetHandleInformation(handle.as_raw_handle(), &mut flags) },
            0
        );
        assert_eq!(flags & HANDLE_FLAG_INHERIT, 0);
    }
}

const HOLDER: &str = "session_native::sign_in_lease::tests::holds_a_lease_until_it_is_killed";
const HOLDER_NAMES: &str = "OPENBLADE_TEST_SIGN_IN_LEASE";

/// Run only as the child of `a_crashed_agent_leaves_nothing_behind`.
#[test]
#[ignore = "a child process of another test"]
fn holds_a_lease_until_it_is_killed() {
    let Ok(names) = env::var(HOLDER_NAMES) else {
        return;
    };
    let sign_in = SignIn(names);
    let _lease: &'static SignInLease =
        SignInLease::hold(sign_in.endpoints(), &sign_in.stop("a"), &SystemClock).unwrap();
    println!("held");
    std::io::stdout().flush().unwrap();
    thread::sleep(Duration::from_secs(60));
}

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_crashed_agent_leaves_nothing_behind() {
    let sign_in = SignIn::new();
    for _ in 0..3 {
        let mut holder = Killed(
            Command::new(env::current_exe().unwrap())
                .args(["--ignored", "--exact", HOLDER, "--nocapture"])
                .env(HOLDER_NAMES, &sign_in.0)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let held = BufReader::new(holder.0.stdout.take().unwrap())
            .lines()
            .any(|line| line.unwrap().ends_with("held"));
        assert!(held, "the holder did not start");
        assert_eq!(
            owned(sign_in.start("a")),
            Owned::Pipe(SessionPipe::Display, 5)
        );
        holder.0.kill().unwrap();
        holder.0.wait().unwrap();
        // The process object is signaled only after its handles are closed.
        sign_in.assert_free();
    }
}

/// `SessionAgentLeaseNativeVectorTests` records the managed names.
#[test]
fn stop_event_names_match_managed() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/data/session-lease-vectors.json"
    ))
    .unwrap();
    let rows = vectors["images"].as_array().unwrap();
    assert!(rows.len() >= 4);
    for row in rows {
        assert_eq!(
            stop_event_name(Path::new(row["path"].as_str().unwrap())),
            row["stop"],
            "{row}"
        );
    }
}
