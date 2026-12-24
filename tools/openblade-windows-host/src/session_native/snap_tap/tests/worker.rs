//! The worker's start gates, refusals and retirements over a scripted
//! machine and hook loop, with the real marker file and publisher.
use std::{
    cell::RefCell,
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

use openblade_platform_windows::snap_tap::{
    Failure as PolicyFailure, Host, LoopFailure, Reason, Retirement, Status as Policy,
};

use super::{BOOT, helper, now, publisher, scratch};
use crate::session_native::{
    driver_journal::Journal,
    live_process::Observed,
    snap_tap::{
        hook_lifetime,
        marker::{FILE, Helper, Marker, MarkerFile, can_discard},
        status::{State, Status},
        time::{self, Ticks},
        worker::{self, ADMISSION, CLEAN, FAILED, HookLoop, Machine, RECOVERY, Snapshot, Stop},
    },
};

struct Fake {
    selected: VecDeque<Option<bool>>,
    exclusion: bool,
    exclusions: usize,
    journal: Journal,
    snapshot: Snapshot,
    snapshots: usize,
    boot: Option<String>,
    /// What the marker's owner id reads as, for each read; the last stays.
    owner: RefCell<VecDeque<Observed>>,
    /// Each read of the inputs; released once they run out.
    released: RefCell<VecDeque<bool>>,
    observed: RefCell<Vec<i32>>,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            selected: VecDeque::new(),
            exclusion: true,
            exclusions: 0,
            journal: Journal::Clear,
            snapshot: admitted(),
            snapshots: 0,
            boot: Some(BOOT.into()),
            owner: RefCell::new([Observed::Unopened(Some(87))].into()),
            released: RefCell::default(),
            observed: RefCell::default(),
        }
    }
}

fn admitted() -> Snapshot {
    Snapshot {
        bios_manufacturer: "Razer".into(),
        bios_product: "Blade 16 - RZ09-0581".into(),
        system_manufacturer: "Razer".into(),
        system_product: "Blade 16 - RZ09-0581".into(),
        active_console: true,
        controllers_complete: true,
        competing_controller: false,
    }
}

impl Machine for Fake {
    type Exclusion = ();

    fn selected(&mut self) -> Option<bool> {
        self.selected.pop_front().unwrap_or(Some(true))
    }

    fn exclusion(&mut self) -> Option<()> {
        self.exclusions += 1;
        self.exclusion.then_some(())
    }

    fn driver_journal(&mut self) -> Journal {
        self.journal
    }

    fn snapshot(&mut self) -> Snapshot {
        self.snapshots += 1;
        self.snapshot.clone()
    }

    fn boot_identity(&mut self) -> Option<String> {
        self.boot.clone()
    }

    fn helper(&mut self, started_at: Ticks) -> Option<Helper> {
        Some(Helper {
            started_at,
            ..helper()
        })
    }

    fn process(&self, id: i32) -> Observed {
        self.observed.borrow_mut().push(id);
        let mut owner = self.owner.borrow_mut();
        if owner.len() > 1 {
            owner.pop_front().unwrap()
        } else {
            owner[0]
        }
    }

    fn inputs_released(&self) -> bool {
        self.released.borrow_mut().pop_front().unwrap_or(true)
    }

    fn now(&self) -> Ticks {
        now()
    }
}

type End = Box<dyn FnMut(&mut dyn Host, &PathBuf) -> Result<Option<Retirement>, Reason>>;

/// The policy's start as the platform runs it (`SnapTap::start`), then a
/// scripted end. `ran` counts runs; `acquired` the marker's result.
struct Script {
    end: End,
    marker: PathBuf,
    ran: usize,
    acquired: Option<bool>,
    stop_before_marker: bool,
}

impl Script {
    fn new(
        marker: PathBuf,
        end: impl FnMut(&mut dyn Host, &PathBuf) -> Result<Option<Retirement>, Reason> + 'static,
    ) -> Self {
        Self {
            end: Box::new(end),
            marker,
            ran: 0,
            acquired: None,
            stop_before_marker: false,
        }
    }
}

impl HookLoop for Script {
    fn run(
        &mut self,
        host: &mut dyn Host,
        acquire: &mut dyn FnMut() -> bool,
    ) -> Result<Option<Retirement>, Reason> {
        self.ran += 1;
        if let Some(reason) = host.admission().rejection() {
            return Err(reason);
        }
        if self.stop_before_marker {
            return Ok(None);
        }
        let acquired = acquire();
        self.acquired = Some(acquired);
        if !acquired {
            return Err(Reason::WindowsOwnershipRecoveryRequired);
        }
        host.publish(Policy::WaitingForRelease, None);
        (self.end)(host, &self.marker)
    }
}

fn clean() -> Retirement {
    Retirement {
        policy_status: Policy::Off,
        policy_failure: None,
        loop_failure: None,
        unhook_error: None,
        timer_error: None,
    }
}

fn stop() -> (Stop, Arc<()>) {
    let supervisor = Arc::new(());
    (
        Stop {
            flag: Arc::new(AtomicBool::new(false)),
            supervisor: Arc::downgrade(&supervisor),
        },
        supervisor,
    )
}

struct Outcome {
    code: i32,
    written: Vec<Status>,
    ran: usize,
    marker: bool,
}

fn run(name: &str, fake: &mut Fake, script: impl FnOnce(PathBuf) -> Script) -> Outcome {
    run_with(name, fake, script, |_| {})
}

fn run_with(
    name: &str,
    fake: &mut Fake,
    script: impl FnOnce(PathBuf) -> Script,
    prepare: impl FnOnce(&PathBuf),
) -> Outcome {
    let directory = scratch(&format!("worker-{name}"));
    let marker = directory.join(FILE);
    prepare(&marker);
    let mut script = script(marker.clone());
    let (stop, _supervisor) = stop();
    let (mut publisher, written) = publisher(false);
    let code = worker::run(
        fake,
        &mut script,
        &MarkerFile::new(&directory),
        &stop,
        &mut publisher,
    );
    publisher.finish(std::time::Duration::from_secs(5));
    let written = written.lock().unwrap().clone();
    let outcome = Outcome {
        code,
        written,
        ran: script.ran,
        marker: marker.exists(),
    };
    let _ = std::fs::remove_dir_all(directory);
    outcome
}

fn ends_clean(marker: PathBuf) -> Script {
    Script::new(marker, |_, _| Ok(Some(clean())))
}

fn last(outcome: &Outcome) -> (State, Option<&str>, bool) {
    let status = outcome.written.last().expect("a status");
    (
        status.state,
        status
            .failure
            .as_ref()
            .map(|failure| failure.reason.as_ref()),
        status
            .failure
            .as_ref()
            .is_some_and(|failure| failure.may_have_submitted),
    )
}

#[test]
fn a_fresh_preference_that_no_longer_selects_the_hook_ends_quietly() {
    for (selected, code) in [
        (vec![Some(false)], ADMISSION),
        (vec![None], FAILED),
        (vec![Some(true), Some(false)], ADMISSION),
        (vec![Some(true), None], FAILED),
    ] {
        let mut fake = Fake {
            selected: selected.into(),
            ..Fake::default()
        };
        let outcome = run("preference", &mut fake, ends_clean);
        assert_eq!(outcome.code, code);
        assert!(outcome.written.is_empty());
        assert_eq!(outcome.ran, 0);
        assert!(!outcome.marker);
    }
}

#[test]
fn a_held_exclusion_or_a_stop_ends_before_the_hook() {
    let mut fake = Fake {
        exclusion: false,
        ..Fake::default()
    };
    // Another owner may hold A/D: an ended owner's marker stays too.
    let outcome = run_with("exclusion", &mut fake, ends_clean, |marker| {
        std::fs::write(marker, crashed()).unwrap();
    });
    assert_eq!((outcome.code, outcome.ran), (FAILED, 0));
    assert!(outcome.written.is_empty());
    assert!(outcome.marker);

    let directory = scratch("worker-stop");
    let mut script = ends_clean(directory.join(FILE));
    let (stop, supervisor) = stop();
    drop(supervisor);
    let (mut publisher, _) = publisher(false);
    let mut fake = Fake::default();
    let code = worker::run(
        &mut fake,
        &mut script,
        &MarkerFile::new(&directory),
        &stop,
        &mut publisher,
    );
    assert_eq!((code, script.ran, fake.exclusions), (CLEAN, 0, 0));
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn a_driver_journal_that_may_own_a_d_refuses_before_admission() {
    for (journal, reason) in [
        (Journal::Owned, "DriverOwnershipRecoveryRequired"),
        (Journal::Unobservable, "DriverOwnershipObservationFailed"),
    ] {
        let mut fake = Fake {
            journal,
            ..Fake::default()
        };
        let outcome = run("journal", &mut fake, ends_clean);
        assert_eq!(outcome.code, RECOVERY);
        assert_eq!(
            last(&outcome),
            (State::RecoveryRequired, Some(reason), true)
        );
        assert_eq!((outcome.ran, fake.snapshots), (0, 0));
        assert!(!outcome.marker);
    }
}

#[test]
fn exact_host_admission_refuses_before_the_marker() {
    let mut foreign = admitted();
    foreign.system_product = "Blade 16 - RZ09-0582".into();
    let mut inactive = admitted();
    inactive.active_console = false;
    let mut competing = admitted();
    competing.competing_controller = true;
    let mut incomplete = admitted();
    incomplete.controllers_complete = false;
    for (snapshot, state, reason) in [
        (foreign, State::UnsupportedModel, "UnsupportedModel"),
        (inactive, State::Unavailable, "InactiveConsoleSession"),
        (competing, State::Unavailable, "CompetingController"),
        (
            incomplete,
            State::Unavailable,
            "IncompleteControllerObservation",
        ),
    ] {
        let mut fake = Fake {
            snapshot,
            ..Fake::default()
        };
        let outcome = run("admission", &mut fake, ends_clean);
        assert_eq!(outcome.code, ADMISSION, "{reason}");
        assert_eq!(last(&outcome), (state, Some(reason), false));
        assert!(!outcome.marker, "{reason}");
    }
}

#[test]
fn a_same_boot_marker_of_an_owner_not_proven_gone_refuses_and_is_kept() {
    let (created, running) = owner_created();
    let written = |change: fn(&mut Marker)| {
        let mut marker = super::previous();
        marker.owner_created_at = Some(created);
        change(&mut marker);
        marker.encode()
    };
    let gone = Observed::Unopened(Some(87));
    for (name, json, owner) in [
        ("live", written(|_| {}), Observed::Running(running)),
        ("denied", written(|_| {}), Observed::Unopened(Some(5))),
        ("unreadable", written(|_| {}), Observed::Unreadable),
        // Managed's marker, or one from an Agent before this rule.
        (
            "unproven",
            written(|marker| marker.owner_created_at = None),
            gone,
        ),
        ("latched", written(|marker| marker.latched = true), gone),
        ("version", written(|marker| marker.version = 2), gone),
        (
            "another-boot",
            written(|marker| {
                marker.boot_identity = Some("2026-12-17T07:58:59.0000000Z".into());
            }),
            gone,
        ),
    ] {
        refuses_and_is_kept(name, &json, owner);
    }
}

fn refuses_and_is_kept(name: &str, json: &str, owner: Observed) {
    let mut fake = Fake {
        owner: RefCell::new([owner].into()),
        ..Fake::default()
    };
    let outcome = run_with(name, &mut fake, ends_clean, |marker| {
        std::fs::write(marker, json).unwrap();
    });
    assert_eq!(outcome.code, RECOVERY);
    assert_eq!(
        last(&outcome),
        (
            State::RecoveryRequired,
            Some("WindowsOwnershipRecoveryRequired"),
            true
        )
    );
    assert!(outcome.marker, "{name}");
    assert!(
        outcome
            .written
            .iter()
            .all(|status| status.state != State::WaitingForRelease)
    );
}

/// The recorded owner's creation time, and the FILETIME a process reads it as.
fn owner_created() -> (Ticks, u64) {
    let created = time::parse_offset("2026-12-17T07:59:30.1234567Z").unwrap();
    let running = u64::try_from(created.0 - 504_911_232_000_000_000).unwrap();
    assert_eq!(Ticks::from_filetime(running), Some(created));
    (created, running)
}

fn crashed() -> String {
    Marker {
        owner_created_at: Some(owner_created().0),
        ..super::previous()
    }
    .encode()
}

/// An Agent that crashed, was ended or was signed out leaves its marker, and
/// its hook ended with it. The next lifetime of this boot releases that marker
/// and starts, with a marker of its own.
#[test]
fn an_ended_owners_marker_is_released_and_the_hook_starts() {
    let (_, running) = owner_created();
    for owner in [
        Observed::Unopened(Some(87)),
        Observed::Exited,
        // The id was reused.
        Observed::Running(running + 1),
        Observed::Running(running - 1),
    ] {
        let mut fake = Fake {
            owner: RefCell::new([owner].into()),
            ..Fake::default()
        };
        let outcome = run_with(
            "ended-owner",
            &mut fake,
            |marker| {
                Script::new(marker, |host, marker| {
                    let own = Marker::bind(&std::fs::read(marker).unwrap()).unwrap();
                    assert_eq!(own.unwrap().helper_started_at, now());
                    host.publish(Policy::Armed, None);
                    Ok(Some(clean()))
                })
            },
            |marker| std::fs::write(marker, crashed()).unwrap(),
        );
        assert_eq!((outcome.code, outcome.ran), (CLEAN, 1), "{owner:?}");
        assert!(!outcome.marker);
        assert!(fake.observed.borrow().iter().all(|id| *id == 4321));
        assert_eq!(last(&outcome), (State::Off, None, false));
    }
}

/// A key the ended owner may have left down keeps the marker, and nothing is
/// hooked, until Windows reports every input released.
#[test]
fn an_ended_owners_marker_waits_for_released_inputs() {
    let directory = scratch("worker-waiting");
    let marker = directory.join(FILE);
    std::fs::write(&marker, crashed()).unwrap();
    let mut fake = Fake {
        released: RefCell::new([false, false, false].into()),
        ..Fake::default()
    };
    let mut script = ends_clean(marker.clone());
    let (stop, _supervisor) = stop();
    let (mut publisher, written) = publisher(false);
    let code = worker::run(
        &mut fake,
        &mut script,
        &MarkerFile::new(&directory),
        &stop,
        &mut publisher,
    );
    publisher.finish(std::time::Duration::from_secs(5));
    assert_eq!((code, script.ran), (CLEAN, 1));
    assert!(fake.released.borrow().is_empty(), "read until released");
    assert!(!marker.exists());
    let states: Vec<_> = written.lock().unwrap().iter().map(|s| s.state).collect();
    assert_eq!(states.first(), Some(&State::WaitingForRelease));
    assert_eq!(states.last(), Some(&State::Off));
    let _ = std::fs::remove_dir_all(directory);
}

/// A stop ends the wait and keeps the marker for the next start.
#[test]
fn a_stop_ends_the_wait_and_keeps_the_marker() {
    let directory = scratch("worker-waiting-stop");
    let marker = directory.join(FILE);
    std::fs::write(&marker, crashed()).unwrap();
    let mut fake = Fake {
        released: RefCell::new(vec![false; 10_000].into()),
        ..Fake::default()
    };
    let mut script = ends_clean(marker.clone());
    let (stop, _supervisor) = stop();
    let flag = Arc::clone(&stop.flag);
    let (mut publisher, written) = publisher(false);
    let stopping = std::thread::spawn({
        let written = Arc::clone(&written);
        move || {
            while written.lock().unwrap().is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });
    let code = worker::run(
        &mut fake,
        &mut script,
        &MarkerFile::new(&directory),
        &stop,
        &mut publisher,
    );
    stopping.join().unwrap();
    publisher.finish(std::time::Duration::from_secs(5));
    assert_eq!((code, script.ran), (CLEAN, 0));
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), crashed());
    let states: Vec<_> = written.lock().unwrap().iter().map(|s| s.state).collect();
    assert_eq!(states, [State::WaitingForRelease, State::Off]);
    let _ = std::fs::remove_dir_all(directory);
}

/// The owner is judged again after the wait: one that reads as live then keeps
/// its marker.
#[test]
fn the_owner_is_judged_again_before_its_marker_goes() {
    let (_, running) = owner_created();
    let mut fake = Fake {
        owner: RefCell::new([Observed::Exited, Observed::Running(running)].into()),
        ..Fake::default()
    };
    let outcome = run_with("judged-again", &mut fake, ends_clean, |marker| {
        std::fs::write(marker, crashed()).unwrap();
    });
    assert_eq!(outcome.code, RECOVERY);
    assert!(outcome.marker);
}

/// An unclean end inside a living Agent latches the marker, a panic included,
/// so a later Agent restart does not take it for an ended owner's. The next
/// Windows start discards it as managed does.
#[test]
fn an_unclean_end_latches_the_marker_until_windows_restarts() {
    let uncertain = Retirement {
        policy_status: Policy::Failed,
        policy_failure: Some(PolicyFailure {
            reason: Reason::OutputFailed,
            output_uncertain: true,
        }),
        ..clean()
    };
    for panics in [false, true] {
        let directory = scratch(&format!("worker-latch-{panics}"));
        let marker = directory.join(FILE);
        let mut script = Script::new(marker.clone(), move |_, marker| {
            let held = Marker::bind(&std::fs::read(marker).unwrap()).unwrap();
            assert!(!held.unwrap().latched, "a crash now leaves it releasable");
            if panics {
                std::panic::resume_unwind(Box::new("scripted"));
            }
            Ok(Some(uncertain))
        });
        let (stop, _supervisor) = stop();
        let (mut publisher, _) = publisher(false);
        let mut fake = Fake::default();
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            worker::run(
                &mut fake,
                &mut script,
                &MarkerFile::new(&directory),
                &stop,
                &mut publisher,
            )
        }));
        assert_eq!(ended.ok(), (!panics).then_some(FAILED));
        let kept = Marker::bind(&std::fs::read(&marker).unwrap())
            .unwrap()
            .unwrap();
        assert!(kept.latched);
        assert_eq!(kept.owner_created_at, helper().created_at);
        assert!(can_discard(
            Some(&kept),
            "2026-12-18T12:00:00.0000000Z",
            Ticks(now().0 + 864_000_000_000)
        ));
        refuses_and_is_kept("latched-end", &kept.encode(), Observed::Unopened(Some(87)));
        let _ = std::fs::remove_dir_all(directory);
    }
}

#[test]
fn a_missing_boot_identity_refuses_without_a_marker() {
    let mut fake = Fake {
        boot: None,
        ..Fake::default()
    };
    let outcome = run("no-boot", &mut fake, ends_clean);
    assert_eq!(outcome.code, RECOVERY);
    assert_eq!(last(&outcome).1, Some("WindowsBootIdentityUnavailable"));
    assert!(!outcome.marker);
}

#[test]
fn a_clean_retirement_publishes_off_and_releases_the_marker() {
    let mut fake = Fake::default();
    let outcome = run("clean", &mut fake, |marker| {
        Script::new(marker, |host, marker| {
            assert!(marker.exists(), "the marker is held while the hook runs");
            host.publish(Policy::Armed, None);
            Ok(Some(clean()))
        })
    });
    assert_eq!(outcome.code, CLEAN);
    assert_eq!(last(&outcome), (State::Off, None, false));
    assert!(!outcome.marker);
}

#[test]
fn a_stop_after_the_marker_completes_it_as_a_clean_stop() {
    let mut fake = Fake::default();
    let outcome = run("stopped", &mut fake, |marker| {
        Script::new(marker, |_, _| Ok(None))
    });
    assert_eq!(outcome.code, CLEAN);
    assert_eq!(last(&outcome), (State::Off, None, false));
    assert!(!outcome.marker);

    // Before the marker: nothing to publish or release.
    let mut fake = Fake::default();
    let outcome = run("stopped-early", &mut fake, |marker| {
        let mut script = ends_clean(marker);
        script.stop_before_marker = true;
        script
    });
    assert_eq!(outcome.code, CLEAN);
    assert!(outcome.written.is_empty());
}

#[test]
fn an_unclean_retirement_fails_and_keeps_the_marker() {
    let uncertain = PolicyFailure {
        reason: Reason::OutputFailed,
        output_uncertain: true,
    };
    let cases: [(Retirement, &str, &str, bool, Option<u32>); 5] = [
        (
            Retirement {
                policy_status: Policy::Failed,
                policy_failure: Some(uncertain),
                ..clean()
            },
            "OutputFailed",
            "SendInput",
            true,
            None,
        ),
        (
            Retirement {
                policy_status: Policy::Failed,
                policy_failure: Some(PolicyFailure {
                    reason: Reason::HookLoopFailed,
                    output_uncertain: false,
                }),
                loop_failure: Some(LoopFailure::Install(5)),
                ..clean()
            },
            "WindowsHookFailed",
            "InputLoop",
            false,
            Some(5),
        ),
        (
            Retirement {
                unhook_error: Some(1404),
                ..clean()
            },
            "UnhookFailed",
            "InputLoop",
            false,
            Some(1404),
        ),
        (
            Retirement {
                timer_error: Some(6),
                ..clean()
            },
            "TimerCleanupFailed",
            "InputLoop",
            false,
            None,
        ),
        (
            Retirement {
                policy_status: Policy::Failed,
                policy_failure: Some(PolicyFailure {
                    reason: Reason::HeldOutputUncertain,
                    output_uncertain: true,
                }),
                unhook_error: Some(1404),
                ..clean()
            },
            "HeldOutputUncertain",
            "InputLoop",
            true,
            None,
        ),
    ];
    for (retirement, reason, stage, submitted, cause_code) in cases {
        let mut fake = Fake::default();
        let outcome = run("unclean", &mut fake, |marker| {
            Script::new(marker, move |_, _| Ok(Some(retirement)))
        });
        assert_eq!(outcome.code, FAILED, "{reason}");
        assert_eq!(last(&outcome), (State::Failed, Some(reason), submitted));
        let failure = outcome.written.last().unwrap().failure.clone().unwrap();
        assert_eq!(failure.stage, stage, "{reason}");
        assert_eq!(
            failure.cause.and_then(|cause| cause.native_error_code),
            cause_code,
            "{reason}"
        );
        assert!(outcome.marker, "{reason}");
    }
}

#[test]
fn a_marker_changed_during_the_run_is_kept_for_recovery() {
    let mut fake = Fake::default();
    let outcome = run("changed", &mut fake, |marker| {
        Script::new(marker, |_, marker| {
            std::fs::write(marker, br#"{"Version":1}"#).unwrap();
            Ok(Some(clean()))
        })
    });
    assert_eq!(outcome.code, RECOVERY);
    assert_eq!(
        last(&outcome),
        (
            State::RecoveryRequired,
            Some("WindowsOwnershipMarkerChanged"),
            true
        )
    );
    assert!(outcome.marker);
}

#[test]
fn a_failed_status_write_fails_the_run_and_keeps_the_marker() {
    let directory = scratch("worker-status");
    let marker = directory.join(FILE);
    let mut script = Script::new(marker.clone(), |host, _| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !host.publisher_failed() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(host.publisher_failed());
        Ok(Some(clean()))
    });
    let (stop, _supervisor) = stop();
    let (mut publisher, _) = publisher(true);
    let code = worker::run(
        &mut Fake::default(),
        &mut script,
        &MarkerFile::new(&directory),
        &stop,
        &mut publisher,
    );
    assert_eq!(code, FAILED);
    assert!(marker.exists());
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn the_lifetime_returns_its_terminal_failure_for_the_coordinator() {
    let directory = scratch("worker-lifetime");
    let (stop, _supervisor) = stop();
    let mut foreign = Fake {
        snapshot: Snapshot {
            system_product: "Blade 18 - RZ09-0509".into(),
            ..admitted()
        },
        ..Fake::default()
    };
    let exit = hook_lifetime(
        &mut foreign,
        &mut ends_clean(directory.join(FILE)),
        &MarkerFile::new(&directory),
        &stop,
        Box::new(|_: &Status| Ok(())),
    );
    assert_eq!(exit.code, ADMISSION);
    assert_eq!(
        exit.terminal
            .and_then(|status| status.failure)
            .map(|failure| failure.reason.into_owned()),
        Some("UnsupportedModel".to_owned())
    );

    let exit = hook_lifetime(
        &mut Fake::default(),
        &mut ends_clean(directory.join(FILE)),
        &MarkerFile::new(&directory),
        &stop,
        Box::new(|_: &Status| Ok(())),
    );
    assert_eq!((exit.code, exit.terminal), (CLEAN, None));
    let _ = std::fs::remove_dir_all(directory);
}

/// The marker records this lifetime's start, not the Agent's creation: a
/// forward clock step between them moves the boot identity past the Agent's
/// creation, and a marker started before its boot is never discarded.
#[test]
fn the_marker_records_this_lifetime_start_so_a_later_boot_discards_it() {
    let mut fake = Fake::default();
    let outcome = run("lifetime-start", &mut fake, |marker| {
        Script::new(marker, |_, marker| {
            let written = Marker::bind(&std::fs::read(marker).unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(written.helper_started_at, now());
            assert_eq!(written.boot_identity.as_deref(), Some(BOOT));
            let later = Ticks(now().0 + 864_000_000_000);
            assert!(can_discard(
                Some(&written),
                "2026-12-18T12:00:00.0000000Z",
                later
            ));
            Ok(Some(clean()))
        })
    });
    assert_eq!(outcome.code, CLEAN);
}
