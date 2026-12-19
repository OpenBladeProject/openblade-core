//! The function row's handoff to the Razer-driver coordinator: the runs that
//! may own the row register in `RowHooks` until they retire cleanly, and the
//! coordinator's ownership changes refresh the guard (managed
//! `WindowsFunctionRowOwnershipTracker`, `RefreshFunctionRowOwnershipGuard`
//! and `InvalidateFunctionRowBackendStatus`).
use super::*;

/// A guard whose ownership and announced changes the test sets.
#[derive(Clone, Copy, Debug)]
struct Announced {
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

type AnnouncedSupervisor =
    Supervisor<FakeHooks, Scripted<Option<Backend>>, Scripted<Announced>, fn() -> bool>;

fn announced(rig: &Rig, ownership: Ownership) -> (Scripted<Announced>, AnnouncedSupervisor) {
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

fn set(guard: &Scripted<Announced>, ownership: Ownership, change: Option<bool>) {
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
