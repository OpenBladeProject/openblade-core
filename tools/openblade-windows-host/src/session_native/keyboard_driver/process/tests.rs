//! The process layer against real kernel objects and inert children of this
//! test binary. No child opens a device, installs a hook or registers Raw
//! Input: each waits, or sets one event, and exits.
use std::{
    env,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use super::*;

const MODE: &str = "OPENBLADE_KEYBOARD_DRIVER_INERT";
const EVENT: &str = "OPENBLADE_KEYBOARD_DRIVER_INERT_EVENT";
const INERT: &str = "session_native::keyboard_driver::process::tests::inert_child";

/// The inert child: ignored in ordinary runs, selected only by its exact
/// name with `MODE` set.
#[test]
#[ignore = "an inert child the process tests start"]
fn inert_child() {
    let Ok(mode) = env::var(MODE) else {
        return;
    };
    if mode == "signal" {
        Event::open(&env::var(EVENT).unwrap()).unwrap().set();
    }
    thread::sleep(Duration::from_secs(30));
}

fn inert(mode: &str, event: Option<&str>) -> Command {
    let image = env::current_exe().unwrap();
    let mut command = hidden(
        &image,
        &[
            "--ignored".to_owned(),
            "--exact".to_owned(),
            INERT.to_owned(),
            "--test-threads=1".to_owned(),
        ],
    );
    command.env(MODE, mode);
    if let Some(event) = event {
        command.env(EVENT, event);
    }
    command
}

fn unique(kind: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        r"Local\OpenBlade.Test.{kind}.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Relaxed)
    )
}

fn exits_within(process: &Process, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if process.exited() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    process.exited()
}

#[test]
fn every_name_is_the_managed_name() {
    assert_eq!(
        stop_name(42),
        r"Local\OpenBlade.SnapTap.Stop.42.razer-driver"
    );
    assert_eq!(heartbeat_name(42), r"Local\OpenBlade.SnapTap.Heartbeat.42");
    assert_eq!(start_name(42), r"Local\OpenBlade.SnapTap.Start.42");
    assert_eq!(admission_name(42), r"Local\OpenBlade.SnapTap.Admission.42");
    assert_eq!(progress_name(42), r"Local\OpenBlade.SnapTap.Progress.42");
    // Managed `Convert.ToHexString(SHA256.HashData(UTF8(sid)))[..16]`.
    let [backend, pair] = exclusion_names("razer-driver", 3, "S-1-5-21-1-2-3-1001");
    let hash = Sha256::digest(b"S-1-5-21-1-2-3-1001");
    let key: String = hash[..8].iter().map(|byte| format!("{byte:02X}")).collect();
    assert_eq!(
        backend,
        format!(r"Local\OpenBlade.SnapTap.razer-driver.3.{key}")
    );
    assert_eq!(pair, format!(r"Local\OpenBlade.SnapTapPair.3.{key}"));
    // The Windows hook shares the pair mutex.
    let [hook, hook_pair] = exclusion_names("windows-hook", 3, "S-1-5-21-1-2-3-1001");
    assert_eq!(
        hook,
        format!(r"Local\OpenBlade.SnapTap.windows-hook.3.{key}")
    );
    assert_eq!(hook_pair, pair);
}

use sha2::{Digest, Sha256};

#[test]
fn the_job_kills_only_on_close() {
    assert_eq!(
        kill_on_close_limits().BasicLimitInformation.LimitFlags,
        0x2000,
        "managed JobObjectLimitKillOnJobClose"
    );
}

#[test]
fn closing_the_job_ends_its_worker() {
    let job = Job::new().unwrap();
    let mut child = Launcher::new()
        .launch(inert("wait", None), &job, Job::assign)
        .unwrap();
    let process = Process::open(child.id()).unwrap();
    assert!(!process.exited());
    drop(job);
    let ended = exits_within(&process, Duration::from_secs(10));
    if !ended {
        let _ = child.kill();
    }
    assert!(ended, "a worker outlived its job");
    let _ = child.wait();
}

/// A start of an image that does not exist: it fails before any process.
fn missing() -> Command {
    let image = env::current_exe()
        .unwrap()
        .with_file_name("openblade-missing-worker.exe");
    hidden(&image, &[])
}

/// An inert child that cannot be put in its job: the launch fails with
/// `ACCESS_DENIED`, and `started` receives the child.
fn uncontained(launcher: &mut Launcher, job: &Job) -> (io::Error, Process) {
    let mut started = None;
    let error = launcher
        .launch(inert("wait", None), job, |_, child| {
            started = Some(Process::open(child.id()).unwrap());
            Err(io::Error::from_raw_os_error(5))
        })
        .unwrap_err();
    (error, started.unwrap())
}

#[test]
fn a_child_that_could_not_be_contained_is_ended() {
    let job = Job::new().unwrap();
    // A longer wait than the supervisor's, for a loaded runner.
    let mut launcher = Launcher::settling(|child| wait_child(child, Duration::from_secs(30)));
    let (error, process) = uncontained(&mut launcher, &job);
    assert_eq!(error.raw_os_error(), Some(5));
    assert!(process.exited(), "an uncontained child kept running");
    // Seen to end, so the next launch is attempted.
    let next = launcher.launch(missing(), &job, Job::assign).unwrap_err();
    assert_eq!(next.kind(), io::ErrorKind::NotFound);
}

#[test]
fn an_escaped_child_fails_every_later_launch_with_its_error() {
    let job = Job::new().unwrap();
    let mut launcher = Launcher::settling(|_| None);
    let (error, process) = uncontained(&mut launcher, &job);
    assert_eq!(error.raw_os_error(), Some(5));
    // Nothing is started again: an attempt would fail as not found.
    for _ in 0..2 {
        let refused = launcher.launch(missing(), &job, Job::assign).unwrap_err();
        assert_eq!(refused.raw_os_error(), Some(5));
    }
    assert!(exits_within(&process, Duration::from_secs(10)));
}

#[test]
fn a_launch_that_started_nothing_leaves_the_next_one_alone() {
    let job = Job::new().unwrap();
    let mut launcher = Launcher::settling(|child| wait_child(child, Duration::from_secs(30)));
    let error = launcher.launch(missing(), &job, Job::assign).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    let (next, process) = uncontained(&mut launcher, &job);
    assert_eq!(next.raw_os_error(), Some(5));
    assert!(process.exited());
}

#[test]
fn events_signal_across_processes_and_heartbeats_are_consumed() {
    let name = unique("Event");
    let event = Event::create(&name, true).unwrap();
    let job = Job::new().unwrap();
    let mut child = Launcher::new()
        .launch(inert("signal", Some(&name)), &job, Job::assign)
        .unwrap();
    assert!(event.wait(20_000), "the child never set the event");
    // Manual reset: it stays set until reset.
    assert!(event.wait(0));
    event.reset();
    assert!(!event.wait(0));
    drop(job);
    let _ = child.wait();

    let heartbeat = Event::create(&unique("Heartbeat"), false).unwrap();
    heartbeat.set();
    assert!(heartbeat.wait(0));
    assert!(!heartbeat.wait(0), "an auto-reset heartbeat is consumed");
    // Opening never creates: a helper or worker whose owner's event is
    // gone fails instead of making one.
    let missing = unique("Missing");
    assert!(Event::open(&missing).is_err());
    assert!(Event::open(&missing).is_err());
}

#[test]
fn the_progress_record_is_shared() {
    let name = unique("Progress");
    let mut supervisor = SharedProgress::create(&name).unwrap();
    let mut worker = SharedProgress::open(&name).unwrap();
    worker.write_i32(0, 7);
    worker.write_i64(32, -5);
    assert_eq!(supervisor.read_i32(0), 7);
    assert_eq!(supervisor.read_i64(32), -5);
    supervisor.write_i64(8, 1 << 40);
    assert_eq!(worker.read_i64(8), 1 << 40);
    // Out of bounds reads nothing and writes nothing.
    assert_eq!(worker.read_i64(SIZE - 4), 0);
    assert!(SharedProgress::open(&unique("Missing")).is_err());
}

struct Scripted {
    running: bool,
    session: Option<u32>,
    image: Option<&'static str>,
    user: Option<&'static str>,
}

impl Parent for Scripted {
    fn running(&self) -> bool {
        self.running
    }
    fn session(&self) -> Option<u32> {
        self.session
    }
    fn image(&self) -> Option<String> {
        self.image.map(str::to_owned)
    }
    fn user(&self) -> Option<String> {
        self.user.map(str::to_owned)
    }
}

#[test]
fn only_a_running_parent_of_this_session_image_and_user_is_trusted() {
    let good = || Scripted {
        running: true,
        session: Some(2),
        image: Some(r"C:\Program Files\OpenBlade\OpenBlade.SessionAgent.exe"),
        user: Some("S-1-5-21-1"),
    };
    let trusted = |parent: &Scripted| {
        trusted_parent(
            parent,
            Some(2),
            Some(r"c:\program files\openblade\OPENBLADE.SESSIONAGENT.EXE"),
            Some("S-1-5-21-1"),
        )
    };
    assert!(trusted(&good()));
    assert!(!trusted(&Scripted {
        running: false,
        ..good()
    }));
    assert!(!trusted(&Scripted {
        session: Some(3),
        ..good()
    }));
    assert!(!trusted(&Scripted {
        session: None,
        ..good()
    }));
    assert!(!trusted(&Scripted {
        image: Some(r"C:\Other\OpenBlade.SessionAgent.exe"),
        ..good()
    }));
    assert!(!trusted(&Scripted {
        image: None,
        ..good()
    }));
    assert!(!trusted(&Scripted {
        user: Some("S-1-5-21-2"),
        ..good()
    }));
    assert!(!trusted(&Scripted {
        user: None,
        ..good()
    }));
    // Nothing of this process could be read: nothing is trusted.
    assert!(!trusted_parent(&good(), None, None, None));
    assert!(!trusted_parent(
        &Scripted {
            session: None,
            ..good()
        },
        None,
        Some(r"C:\Program Files\OpenBlade\OpenBlade.SessionAgent.exe"),
        Some("S-1-5-21-1")
    ));
}

#[test]
fn a_child_of_this_image_and_user_reads_as_a_trusted_parent() {
    let job = Job::new().unwrap();
    let mut child = Launcher::new()
        .launch(inert("wait", None), &job, Job::assign)
        .unwrap();
    let process = Process::open(child.id()).unwrap();
    let (session, image, user) = (own_session(), own_image(), own_user());
    assert!(session.is_some() && image.is_some() && user.is_some());
    assert!(trusted_parent(
        &process,
        session,
        image.as_deref(),
        user.as_deref()
    ));
    drop(job);
    let _ = child.wait();
    assert!(exits_within(&process, Duration::from_secs(10)));
    assert!(!trusted_parent(
        &process,
        session,
        image.as_deref(),
        user.as_deref()
    ));
}

#[test]
fn a_live_owner_is_one_running_since_before_its_record() {
    let me = std::process::id() as i32;
    let now = crate::session_native::time::now();
    assert!(is_live_since(me, now));
    // A record older than this process names a reused id.
    assert!(!is_live_since(me, Ticks(0)));
    assert!(!is_live_since(-1, now));
    let job = Job::new().unwrap();
    let mut child = Launcher::new()
        .launch(inert("wait", None), &job, Job::assign)
        .unwrap();
    let id = child.id() as i32;
    drop(job);
    let _ = child.wait();
    // Its handle keeps the exited process readable: it is not live.
    assert!(!is_live_since(id, crate::session_native::time::now()));
}

#[test]
fn a_process_that_cannot_be_ruled_out_reads_as_live() {
    let not_after = Ticks(638_000_000_000_000_000);
    let created = u64::try_from(not_after.0 - 504_911_232_000_000_000).unwrap();
    // Lacking access to it proves nothing (managed reads access denied as
    // live); any other open failure means no such process.
    assert!(live_since(Observed::Unopened(Some(5)), not_after));
    assert!(!live_since(Observed::Unopened(Some(87)), not_after));
    assert!(!live_since(Observed::Unopened(None), not_after));
    assert!(live_since(Observed::Unreadable, not_after));
    assert!(!live_since(Observed::Exited, not_after));
    assert!(!live_since(Observed::InvalidId, not_after));
    assert!(live_since(Observed::Running(created), not_after));
    assert!(!live_since(Observed::Running(created + 1), not_after));
}

#[test]
fn a_mutex_is_owned_once_and_an_abandoned_one_refuses() {
    let name = unique("Mutex");
    let held = own(&name).unwrap();
    assert!(matches!(held, Ownership::Owned(_)));
    let other = name.clone();
    let busy = thread::spawn(move || matches!(own(&other).unwrap(), Ownership::Busy))
        .join()
        .unwrap();
    assert!(busy);
    drop(held);

    let abandoned = unique("Abandoned");
    let taker = abandoned.clone();
    thread::spawn(move || {
        let Ownership::Owned(owned) = own(&taker).unwrap() else {
            panic!("not owned");
        };
        // The thread ends holding it.
        std::mem::forget(owned);
    })
    .join()
    .unwrap();
    assert!(matches!(own(&abandoned).unwrap(), Ownership::Abandoned));
}
