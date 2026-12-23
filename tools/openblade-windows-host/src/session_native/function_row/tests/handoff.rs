//! The function row's handoff to the Razer-driver coordinator: the runs that
//! may own the row register in `RowHooks` until they retire cleanly, and the
//! coordinator's ownership changes refresh the guard (managed
//! `WindowsFunctionRowOwnershipTracker`, `RefreshFunctionRowOwnershipGuard`
//! and `InvalidateFunctionRowBackendStatus`).
use super::*;

/// A guard whose ownership and announced changes the test sets.
#[derive(Clone, Copy, Debug)]
pub(super) struct Announced {
    ownership: Ownership,
    change: Option<bool>,
}

impl Guard for Scripted<Announced> {
    fn inspect(&mut self) -> Ownership {
        self.0.lock().unwrap().ownership
    }

    fn ownership_changed(&mut self) -> Option<bool> {
        self.0.lock().unwrap().change.take()
    }
}

pub(super) type AnnouncedSupervisor =
    Supervisor<FakeHooks, Scripted<Option<Backend>>, Scripted<Announced>, fn() -> bool>;

pub(super) fn announced(
    rig: &Rig,
    ownership: Ownership,
) -> (Scripted<Announced>, AnnouncedSupervisor) {
    let guard = Scripted(Arc::new(Mutex::new(Announced {
        ownership,
        change: None,
    })));
    let supervisor = Supervisor::new(
        rig.hooks.clone(),
        rig.preference.clone(),
        guard.clone(),
        local as fn() -> bool,
        Arc::clone(&rig.admission),
        record,
        rig.rows,
    );
    (guard, supervisor)
}

pub(super) fn set(guard: &Scripted<Announced>, ownership: Ownership, change: Option<bool>) {
    *guard.0.lock().unwrap() = Announced { ownership, change };
}

#[test]
fn a_run_that_owns_the_row_holds_it_until_it_retires_cleanly() {
    let now = Instant::now();
    for clean in [true, false] {
        let rig = Rig::new();
        rig.status("RZ09-0581", now);
        let mut supervisor = rig.supervisor(local, ignore);
        assert!(rig.rows.none_outstanding());
        supervisor.step(now, false).unwrap();
        assert_eq!(
            rig.hooks.0.lock().unwrap().starts[0].requested_backend,
            Some(Backend::WindowsHook)
        );
        assert!(!rig.rows.none_outstanding());
        // The preference leaves the hook: the run drains and retires.
        *rig.preference.0.lock().unwrap() = Some(Backend::RazerDriver);
        supervisor.step(now, false).unwrap();
        assert_eq!(rig.hooks.0.lock().unwrap().stops, 1);
        assert!(!rig.rows.none_outstanding());
        rig.finish(Retirement { clean, error: None });
        supervisor.step(now, false).unwrap();
        // An unclean retirement keeps the row owned.
        assert_eq!(rig.rows.none_outstanding(), clean, "clean {clean}");
    }
}

#[test]
fn a_run_refused_the_row_or_never_started_does_not_hold_it() {
    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    let mut supervisor = rig.supervisor(local, ignore);
    let mut at = now;
    for ownership in [
        Ownership::DriverHolds,
        Ownership::DriverRecoveryRequired,
        Ownership::JournalOwned,
    ] {
        *rig.journal.0.lock().unwrap() = ownership;
        at += RETRY;
        supervisor.step(at, false).unwrap();
        // A layer-only run, which never owns the row.
        assert_eq!(
            rig.hooks
                .0
                .lock()
                .unwrap()
                .starts
                .last()
                .unwrap()
                .requested_backend,
            None
        );
        assert!(rig.rows.none_outstanding(), "{ownership:?}");
        rig.finish(Retirement {
            clean: true,
            error: None,
        });
        supervisor.step(at, false).unwrap();
    }
    assert_eq!(rig.starts(), 3);
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    rig.hooks.0.lock().unwrap().start_error = true;
    let mut supervisor = rig.supervisor(local, ignore);
    assert!(supervisor.step(now, false).is_err());
    assert!(rig.rows.none_outstanding());
}

/// A refused handoff backs off, and the coordinator's confirmed cleanup
/// ends that backoff at once: the guard is read again (managed
/// `RefreshFunctionRowOwnershipGuard`). A change whose cleanup was not
/// confirmed keeps the backoff.
#[test]
fn a_confirmed_ownership_change_refreshes_the_guard() {
    let now = Instant::now();
    for confirmed in [true, false] {
        let rig = Rig::new();
        rig.status("RZ09-0581", now);
        let (guard, mut supervisor) = announced(&rig, Ownership::DriverHolds);
        supervisor.step(now, false).unwrap();
        assert_eq!(rig.starts(), 1);
        // The layer-only run's handoff check is refused and backs off.
        supervisor.step(now, false).unwrap();
        assert_eq!(rig.hooks.0.lock().unwrap().stops, 0);
        set(&guard, Ownership::Clear, Some(confirmed));
        let soon = now + Duration::from_millis(10);
        supervisor.step(soon, false).unwrap();
        assert_eq!(
            rig.hooks.0.lock().unwrap().stops,
            usize::from(confirmed),
            "confirmed {confirmed}"
        );
        // Either way the guard is read once the backoff ends.
        supervisor.step(now + RETRY, false).unwrap();
        assert_eq!(rig.hooks.0.lock().unwrap().stops, 1);
    }
}

/// A confirmed change ends only the backoff of a refused handoff: a retired
/// run's backoff still runs its course.
#[test]
fn a_confirmed_ownership_change_keeps_any_other_backoff() {
    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    let (guard, mut supervisor) = announced(&rig, Ownership::Clear);
    supervisor.step(now, false).unwrap();
    rig.finish(Retirement {
        clean: true,
        error: None,
    });
    supervisor.step(now, false).unwrap();
    set(&guard, Ownership::Clear, Some(true));
    let soon = now + Duration::from_millis(10);
    supervisor.step(soon, false).unwrap();
    assert_eq!(rig.starts(), 1);
    supervisor.step(now + RETRY, false).unwrap();
    assert_eq!(rig.starts(), 2);
}

/// The Razer-driver coordinator launches between this run's guard read and
/// its start, the worst moment for the order: the run registered before it
/// read, so the coordinator's gate sees it and refuses, and the row never
/// has two owners. The coordinator's side, claim before gate, is
/// `a_launch_claims_its_keys_before_it_asks_the_gate`.
#[cfg(feature = "agent-snap-tap-driver-v1")]
#[test]
fn a_driver_launch_inside_the_guard_read_never_shares_the_row() {
    use crate::session_native::{
        driver_journal::Features, input_owner::InputOwner,
        keyboard_driver::coordinator::transfer_gate,
    };

    /// Reads the coordinator's claim as the journal guard does, then runs
    /// the coordinator's launch handshake before the read returns.
    struct Racing {
        driver: Arc<InputOwner>,
        rows: &'static RowHooks,
        admitted: Arc<Mutex<Option<bool>>>,
    }

    impl Guard for Racing {
        fn inspect(&mut self) -> Ownership {
            let seen = if self.driver.can_transfer_function_row_ownership() {
                Ownership::Clear
            } else {
                Ownership::DriverHolds
            };
            self.driver.launching(false, true);
            self.driver.started();
            let admitted = transfer_gate(Features::FUNCTION_ROW, &InputOwner::default(), self.rows);
            if !admitted {
                self.driver.retired();
            }
            *self.admitted.lock().unwrap() = Some(admitted);
            seen
        }
    }

    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    let admitted = Arc::new(Mutex::new(None));
    let mut supervisor = Supervisor::new(
        rig.hooks.clone(),
        rig.preference.clone(),
        Racing {
            driver: Arc::default(),
            rows: rig.rows,
            admitted: Arc::clone(&admitted),
        },
        local as fn() -> bool,
        Arc::clone(&rig.admission),
        record,
        rig.rows,
    );
    supervisor.step(now, false).unwrap();
    assert_eq!(
        rig.hooks.0.lock().unwrap().starts[0].requested_backend,
        Some(Backend::WindowsHook)
    );
    assert_eq!(*admitted.lock().unwrap(), Some(false));
}

/// The row's whole transfer in a build with the driver backend, through the
/// coordinator, its gate and flags, the hook's registrations and the journal
/// guard as they ship: neither side starts while the other may own the row,
/// and each takes it once the other let go.
#[cfg(feature = "agent-snap-tap-driver-v1")]
#[test]
fn the_row_moves_to_the_driver_and_back_without_two_owners() {
    use crate::session_native::{
        driver_journal::Features,
        input_owner::InputOwner,
        keyboard_driver::{
            coordinator::{Coordinator, Helpers, Running, Surroundings, transfer_gate},
            preference::Selection,
        },
        snap_tap::status::{State, Status},
        time::{self, Ticks},
        ui_preferences::KeyboardBackend,
    };

    #[derive(Default)]
    struct World {
        states: Vec<State>,
        /// The features of each started helper.
        started: Vec<Features>,
        /// The running helper's exit code, once it has one.
        exit: Option<i32>,
    }

    struct Helper(Arc<Mutex<World>>);

    impl Running for Helper {
        fn id(&self) -> u32 {
            4321
        }
        fn request_stop(&mut self) {}
        fn wait(&mut self, _timeout: Duration) -> Option<i32> {
            self.0.lock().unwrap().exit
        }
    }

    struct Launches(Arc<Mutex<World>>);

    impl Helpers for Launches {
        type Running = Helper;
        fn start(&mut self, features: Features, _retry: bool) -> std::io::Result<Helper> {
            let mut world = self.0.lock().unwrap();
            world.started.push(features);
            world.exit = None;
            Ok(Helper(Arc::clone(&self.0)))
        }
    }

    struct Agent {
        world: Arc<Mutex<World>>,
        hook: InputOwner,
        owner: Arc<InputOwner>,
        rows: &'static RowHooks,
    }

    impl Surroundings for Agent {
        fn now(&self) -> Ticks {
            time::now()
        }
        fn publish(&mut self, status: &Status, _features: Features) -> bool {
            self.world.lock().unwrap().states.push(status.state);
            true
        }
        fn read_status(&mut self) -> Option<Status> {
            None
        }
        fn can_start(&mut self, features: Features) -> bool {
            transfer_gate(features, &self.hook, self.rows)
        }
        fn ownership_changed(&mut self, cleanup_confirmed: bool) {
            self.owner.ownership_changed(cleanup_confirmed);
        }
        fn retiring(&self) -> bool {
            false
        }
    }

    let selection = |backend| Selection {
        function_row_backend: Some(backend),
        ..Selection::default()
    };
    let directory = scratch("driver-transfer");
    let mut now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    let world = Arc::new(Mutex::new(World::default()));
    let owner = Arc::new(InputOwner::default());
    let mut coordinator = Coordinator::new(
        Launches(Arc::clone(&world)),
        Agent {
            world: Arc::clone(&world),
            hook: InputOwner::default(),
            owner: Arc::clone(&owner),
            rows: rig.rows,
        },
        std::process::id(),
        Duration::ZERO,
        selection(KeyboardBackend::WindowsHook),
    )
    .owned_by(Arc::clone(&owner));
    let mut supervisor = Supervisor::new(
        rig.hooks.clone(),
        rig.preference.clone(),
        JournalGuard::new(directory.clone(), Some(Arc::clone(&owner))),
        local as fn() -> bool,
        Arc::clone(&rig.admission),
        record,
        rig.rows,
    );
    let owns_row = |start: usize| {
        rig.hooks.0.lock().unwrap().starts[start].requested_backend == Some(Backend::WindowsHook)
    };
    // The hook has the row; the driver starts nothing.
    coordinator.step();
    supervisor.step(now, false).unwrap();
    assert!(rig.starts() == 1 && owns_row(0));
    // The user selects the driver: it waits for the hook to retire.
    *rig.preference.0.lock().unwrap() = Some(Backend::RazerDriver);
    coordinator.observe(selection(KeyboardBackend::RazerDriver));
    coordinator.step();
    supervisor.step(now, false).unwrap();
    coordinator.step();
    assert!(world.lock().unwrap().started.is_empty());
    assert_eq!(
        world.lock().unwrap().states.last(),
        Some(&State::WaitingForRelease)
    );
    assert!(owner.can_transfer_function_row_ownership());
    rig.finish(Retirement {
        clean: true,
        error: None,
    });
    supervisor.step(now, false).unwrap();
    coordinator.step();
    assert_eq!(world.lock().unwrap().started, [Features::FUNCTION_ROW]);
    assert!(!owner.can_transfer_function_row_ownership());
    // Meanwhile the hook runs again for the layer's other keys, without the
    // row, which the driver's gate does not wait for.
    now += RETRY;
    supervisor.step(now, false).unwrap();
    assert!(rig.starts() == 2 && !owns_row(1));
    assert!(rig.rows.none_outstanding());
    // Back to the hook: it waits for the helper's exit.
    *rig.preference.0.lock().unwrap() = Some(Backend::WindowsHook);
    coordinator.observe(selection(KeyboardBackend::WindowsHook));
    coordinator.step();
    let stops = || rig.hooks.0.lock().unwrap().stops;
    let before = stops();
    supervisor.step(now, false).unwrap();
    assert_eq!(stops(), before);
    assert!(!owner.can_transfer_function_row_ownership());
    // The helper's confirmed exit lets it take the row at once.
    world.lock().unwrap().exit = Some(0);
    coordinator.step();
    assert!(owner.can_transfer_function_row_ownership());
    supervisor.step(now, false).unwrap();
    assert_eq!(stops(), before + 1);
    rig.finish(Retirement {
        clean: true,
        error: None,
    });
    supervisor.step(now, false).unwrap();
    now += RETRY;
    supervisor.step(now, false).unwrap();
    assert!(rig.starts() == 3 && owns_row(2));
    assert_eq!(world.lock().unwrap().started, [Features::FUNCTION_ROW]);
    let _ = std::fs::remove_dir_all(directory);
}

/// Every ownership change, confirmed or not, notes the next refusal again
/// (managed `InvalidateFunctionRowBackendStatus` republishes the status).
#[test]
fn an_ownership_change_notes_the_next_refusal_again() {
    let now = Instant::now();
    for change in [None, Some(false), Some(true)] {
        let rig = Rig::new();
        rig.status("RZ09-0581", now);
        events();
        let (guard, mut supervisor) = announced(&rig, Ownership::DriverHolds);
        supervisor.step(now, false).unwrap();
        rig.finish(Retirement {
            clean: true,
            error: None,
        });
        supervisor.step(now, false).unwrap();
        set(&guard, Ownership::DriverHolds, change);
        supervisor.step(now + RETRY, false).unwrap();
        assert_eq!(rig.starts(), 2);
        let noted = events()
            .into_iter()
            .filter(|event| {
                matches!(
                    event,
                    Event::FunctionRow(FunctionRowNotice::DriverOwnerHoldsRow { .. })
                )
            })
            .count();
        assert_eq!(noted, 1 + usize::from(change.is_some()), "{change:?}");
    }
}

/// The journal guard reports the coordinator's changes once each.
#[test]
fn the_journal_guard_reports_each_ownership_change_once() {
    use crate::session_native::input_owner::InputOwner;
    let directory = scratch("ownership-changes");
    let driver = Arc::new(InputOwner::default());
    driver.ownership_changed(true);
    let mut guard = JournalGuard::new(directory.clone(), Some(Arc::clone(&driver)));
    // Changes before the guard existed are not reported.
    assert_eq!(guard.ownership_changed(), None);
    driver.ownership_changed(false);
    assert_eq!(guard.ownership_changed(), Some(false));
    assert_eq!(guard.ownership_changed(), None);
    driver.ownership_changed(false);
    driver.ownership_changed(true);
    assert_eq!(guard.ownership_changed(), Some(true));
    let mut alone = JournalGuard::new(directory.clone(), None);
    assert_eq!(alone.ownership_changed(), None);
    let _ = std::fs::remove_dir_all(directory);
}
