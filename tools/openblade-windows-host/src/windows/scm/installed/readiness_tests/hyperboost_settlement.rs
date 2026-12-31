//! An owned HyperBoost the laptop already left, in the process after the one
//! that entered it: beside a valid store and beside a refused one, on external
//! power and on battery, with the write lease and without it, at every
//! boundary and at Stop. Nothing is ever exited there. The journal's entry is
//! settled under the activated lease and kept otherwise, no error ends the
//! Service, and Stop succeeds because nothing was left on.
use super::*;
use crate::installed::readiness::{
    ownership::durable::fixture::OwnerRoot, tests::mutation::refused_stores::unknown_member,
};

const SETTLED: [(i64, u64); 2] = [(100, 0), (100, 6)];
const JOURNAL: &str = "thermal-mutation.journal";
const SEGMENT: usize = crate::thermal_history::SEGMENT;

/// The files a process leaves that ended in the HyperBoost it owns.
async fn left_owned(refused: bool) -> MemoryFiles {
    left(refused, false).await
}
/// The same, or those of one that `exited` it at its Stop.
async fn left(refused: bool, exited: bool) -> MemoryFiles {
    let entered = owned().await;
    let files = entered.files.clone();
    if exited {
        cleanup(&entered);
        stop(&entered).await.unwrap();
    } else {
        entered.stop_in_hyperboost().await;
    }
    if refused {
        unknown_member()(&files);
    }
    files
}
/// The HyperBoost rows and the settlement among `rows`: a valid store's own
/// saved intent journals others.
fn hyperboost_rows(rig: &Rig, skip: usize) -> Vec<(i64, u64)> {
    let rows = rows_after(rig, skip).into_iter();
    rows.filter(|(destination, _)| *destination == 100)
        .collect()
}
/// `owns` beside any store, a refused one included.
fn owns_any(rig: &Rig) -> bool {
    let files = Box::new(rig.files.clone());
    Storage::open_with(files, SID, str::eq_ignore_ascii_case)
        .unwrap()
        .owns_hyperboost()
}
type Cross = fn(&Rig);
/// The boundaries besides Stop, each taken by the ticks after it.
const BOUNDARIES: [(&str, Cross); 5] = [
    ("no boundary", |_| {}),
    ("suspend", |rig| suspend(rig)),
    ("display-off", |rig| display(rig, 0)),
    ("the battery", |rig| unplug(rig)),
    ("a resume", |rig| {
        suspend(rig);
        resume(rig);
    }),
];
/// Every step of the serving loop that may exit or settle.
pub(super) async fn ticks(rig: &Rig) {
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    super::beside_the_keyboard::keyboard_tick(rig).await;
    #[cfg(feature = "service-lighting-policy-v1")]
    super::display_off::lighting_tick(rig).await;
    tick(rig).await;
}

#[tokio::test]
async fn a_hyperboost_the_laptop_left_never_ends_the_service() {
    let leases: [(&str, bool, Arrange); 4] = [
        ("the lease", true, |_| {}),
        ("a refused activation", false, |rig| {
            rig.custody.activation_refusal.store(1, Ordering::Release);
        }),
        ("a recovery-only lease", false, |rig| {
            rig.custody.activation_refusal.store(3, Ordering::Release);
        }),
        ("a controller", false, |rig| {
            rig.custody.controller.store(true, Ordering::Release);
        }),
    ];
    for refused in [false, true] {
        for on_battery in [false, true] {
            for (lease, leased, arrange) in leases {
                for (boundary, cross) in BOUNDARIES {
                    let case = format!("{refused} {on_battery} {lease} {boundary}");
                    let files = left_owned(refused).await;
                    let mut rows = 0;
                    let rig = started(files, SELECTOR_BALANCED, |rig| {
                        rows = journal(rig).len();
                        rig.custody.generation.store(8, Ordering::Release);
                        arrange(rig);
                        if on_battery {
                            let mut state = rig.port.state.lock().unwrap();
                            state.actual = 0;
                            state.windows_on_battery = Some(Some(true));
                        }
                    })
                    .await;
                    #[cfg(feature = "service-lighting-policy-v1")]
                    super::display_off::watched(&rig).await;
                    ticks(&rig).await;
                    cross(&rig);
                    ticks(&rig).await;
                    ticks(&rig).await;
                    stop(&rig).await.unwrap();
                    let expected: &[(i64, u64)] = if leased { &SETTLED } else { &[] };
                    assert_eq!(hyperboost_rows(&rig, rows), expected, "{case}");
                    assert_eq!(owns_any(&rig), !leased, "{case}");
                    if refused {
                        assert_eq!(writes(&rig), 0, "{case}");
                        assert_eq!(rows_after(&rig, rows).len(), expected.len(), "{case}");
                    }
                }
            }
        }
    }
}

/// A process whose lease is refused leaves the entry in the journal although
/// it read HyperBoost off, and somebody turns HyperBoost on before the next
/// start. That start finds a process without the lease before it
/// (`continuity::hyperboost_disowned`) and ends the entry in the journal. At every
/// boundary and at Stop it sends what a start sends whose journal names no
/// entry: nothing beside a refused store, and beside a valid one the saved
/// intent of its activation.
#[tokio::test]
async fn a_skipped_settlement_passes_no_hyperboost_on() {
    for refused in [false, true] {
        for (boundary, cross) in BOUNDARIES {
            let case = format!("{refused} {boundary}");
            let files = left_owned(refused).await;
            let skipped = started(files, SELECTOR_BALANCED, |rig| {
                rig.custody.generation.store(8, Ordering::Release);
                rig.custody.activation_refusal.store(1, Ordering::Release);
            })
            .await;
            ticks(&skipped).await;
            let files = skipped.files.clone();
            stop(&skipped).await.unwrap();
            assert!(files.read(JOURNAL).unwrap().is_some());

            let mut outcomes = Vec::new();
            for (files, disowned) in [(files, true), (left(refused, true).await, false)] {
                files.disowned.store(disowned, Ordering::Release);
                let rig = started(files, SELECTOR_HYPERBOOST, |rig| {
                    rig.custody.generation.store(9, Ordering::Release);
                })
                .await;
                ticks(&rig).await;
                cross(&rig);
                ticks(&rig).await;
                ticks(&rig).await;
                stop(&rig).await.unwrap();
                assert!(!owns_any(&rig), "{case}");
                if refused {
                    let settled = hyperboost_rows(&rig, 0).last() == Some(&(100, 6));
                    assert_eq!(settled, disowned, "{case}");
                }
                outcomes.push((mode_setters(&rig, 0), selectors(&rig)));
            }
            assert_eq!(outcomes[0], outcomes[1], "{case}");
            if refused {
                assert_eq!(outcomes[0], (vec![], [SELECTOR_HYPERBOOST; 2]), "{case}");
            }
        }
    }
}

/// The entering process read HyperBoost off beside a controller, which refuses
/// every write, and the controller turned HyperBoost on again. Its settlement
/// sends nothing, so nothing refuses it, and the next start owns nothing.
#[tokio::test]
async fn a_controller_does_not_refuse_the_settlement() {
    let rig = owned_with_cleanup().await;
    let rows = journal(&rig).len();
    rig.custody.controller.store(true, Ordering::Release);
    rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
    observed(&rig, 1).await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_HYPERBOOST; 2];
    let before = writes(&rig);
    stop(&rig).await.unwrap();
    assert_eq!(rows_after(&rig, rows), SETTLED);
    assert_eq!(writes(&rig), before);
    assert!(!owns(&rig));
}

/// The settlement reads no thermal state, so the pause after unanswered
/// thermal reads (`thermal_pause`) does not hold it back once a reading showed
/// the end, and it ends no pause. The keyboard owner prepares the suspend.
#[cfg(feature = "service-keyboard-driver-mode-v1")]
#[tokio::test]
async fn a_pause_of_thermal_reads_holds_no_settlement() {
    let rig = started(left_owned(false).await, SELECTOR_HYPERBOOST, |rig| {
        rig.custody.generation.store(8, Ordering::Release);
    })
    .await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
    observed(&rig, 95).await;
    rig.reader.pause_thermal_reads_for_tests();
    let (rows, asked) = (journal(&rig).len(), sent(&rig));
    suspend(&rig);
    ticks(&rig).await;
    assert_eq!(rows_after(&rig, rows), SETTLED);
    assert_eq!(thermal_sent(&rig, asked), 0);
    assert!(rig.reader.thermal_pause_holds_for_tests());
    stop(&rig).await.unwrap();
}

/// The lease a handback takes early waits for whoever holds a file of the owner
/// run, as a request's does (`ReadSource::activate`).
#[tokio::test]
async fn the_owed_lease_waits_for_a_record_held_for_a_moment() {
    let rig = started(left_owned(true).await, SELECTOR_HYPERBOOST, |rig| {
        rig.custody.generation.store(8, Ordering::Release);
        rig.custody.activation_held.store(2, Ordering::Release);
    })
    .await;
    assert_eq!(rig.custody.activation_tries.load(Ordering::Acquire), 3);
    assert_eq!(rig.custody.activations.load(Ordering::Acquire), 1);
    stop(&rig).await.unwrap();
}

/// The journal keeps the entry, and the store stays usable, where the rows
/// have no place: past the room of the active segment and beside a row in
/// doubt. A store in doubt itself records nothing.
#[tokio::test]
async fn a_settlement_without_room_or_over_a_doubt_changes_nothing() {
    use openblade_domain::thermal_mutation::{Destination, Preset, Progress};
    let id = "aaaaaaaa-bbbb-cccc-dddd-000000000096";
    let files = left_owned(false).await;
    let bytes = files.read(JOURNAL).unwrap().unwrap();
    let storage = Storage::open(Box::new(files.clone()), SID).unwrap();
    let owner = storage.hyperboost_owner().unwrap();
    let settle = |entry: &str| storage.settle_hyperboost(entry, id).unwrap();
    // Another entry's end is not this one's.
    assert!(!settle(id));
    // The room a live temporary charge reserved is not the settlement's.
    for reserved in [SEGMENT - bytes.len(), SEGMENT] {
        storage.reserve_for_tests(reserved);
        assert!(!settle(&owner.request), "{reserved}");
        assert_eq!(files.read(JOURNAL).unwrap().unwrap(), bytes);
        assert!(storage.owns_hyperboost() && !storage.pending());
    }
    storage.reserve_for_tests(0);
    storage
        .record(
            "aaaaaaaa-bbbb-cccc-dddd-000000000095",
            &owner.owner,
            Destination::Preset(Preset::Balanced),
            &crate::native_owner_record::digest(b"null"),
            &None,
            owner.caller_pid,
            owner.session,
            Progress::Prepared,
            tokio::time::Instant::now(),
        )
        .unwrap();
    let doubt = files.read(JOURNAL).unwrap().unwrap();
    assert!(!settle(&owner.request));
    assert_eq!(files.read(JOURNAL).unwrap().unwrap(), doubt);
}

/// A settlement the lease did not record is not an error: neither ends the
/// Service nor fails its Stop, because nothing of OpenBlade's was left on. It
/// has no room, its store is in doubt, or its write fails before anything is
/// published. The Stop then leaves its drain record beside an entry whose
/// HyperBoost somebody else may turn on, and the next start leaves that alone
/// (`continuity::hyperboost_disowned`).
#[tokio::test]
async fn an_unrecorded_settlement_under_the_lease_passes_no_hyperboost_on() {
    use crate::installed::readiness::ownership::durable::continuity::{
        clean_end, hyperboost_disowned,
    };
    use crate::native_package::Undrained;
    let forms: [(&str, Change); 3] = [
        ("no room", |rig| {
            rig.runtime.captured_for_tests().reserve_for_tests(SEGMENT);
        }),
        ("a store in doubt", |rig| {
            rig.runtime.captured_for_tests().quarantine_for_tests();
        }),
        ("a failed write", |rig| {
            rig.files.fail_row.store(6, Ordering::Release);
        }),
    ];
    for (form, skip) in forms {
        let files = left_owned(false).await;
        let bytes = files.read(JOURNAL).unwrap().unwrap();
        let root = OwnerRoot::new("hyperboost-unrecorded");
        let rig = started(files, SELECTOR_HYPERBOOST, |rig| {
            rig.custody.generation.store(8, Ordering::Release);
        })
        .await;
        ticks(&rig).await;
        assert!(rig.reader.mutation_activated(), "{form}");
        // The run this process holds, over the journal it reads.
        let run = crate::installed::readiness::tests::mutation::run_of(&[8; 32]);
        let mut store = root.store().unwrap();
        store
            .activate_injected(crate::installed::readiness::tests::mutation::run_of(
                &[7; 32],
            ))
            .unwrap();
        store.journal_replace(None, &bytes).unwrap();
        store.retire_unhurried().unwrap();
        drop(store);
        let mut store = root.store().unwrap();
        let epoch = run.epoch.clone();
        let process = run.process.clone();
        store.activate_injected(run).unwrap();

        skip(&rig);
        rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
        observed(&rig, 95).await;
        suspend(&rig);
        ticks(&rig).await;
        let mut writes_at = writes(&rig);
        let settled = |rig: &Rig| rows_after(rig, 0).contains(&(100, 6));
        assert!(!settled(&rig), "{form}");
        rig.port.state.lock().unwrap().selectors = [SELECTOR_HYPERBOOST; 2];
        stop(&rig).await.unwrap_or_else(|e| panic!("{form}: {e}"));
        writes_at = writes(&rig) - writes_at;
        assert_eq!((writes_at, settled(&rig)), (0, false), "{form}");
        assert!(owns_any(&rig), "{form}");

        store.retire_unhurried().unwrap();
        drop(store);
        let mut store = root.store().unwrap();
        // The Stop succeeded, so its process is not among the undrained.
        let undrained = Undrained::of(&[]);
        let clean = clean_end(&undrained, &mut store);
        assert!(clean.is_ok(), "{form}");
        let latest = (Some(process.as_str()), &undrained);
        assert!(
            hyperboost_disowned(&clean, latest, &epoch, &store),
            "{form}"
        );
        // The same process after a Stop that failed.
        let undrained = Undrained::of(&[&process]);
        let latest = (Some(process.as_str()), &undrained);
        assert!(!hyperboost_disowned(&clean, latest, &epoch, &store));
    }
}

/// The settlement begins nothing once the cleanup's time is over, and the Stop
/// does not fail for it.
#[tokio::test]
async fn a_settlement_after_the_cleanup_deadline_is_left_out() {
    let rig = owned_with_cleanup().await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
    observed(&rig, 95).await;
    let (rows, mailbox) = (
        journal(&rig).len(),
        MailboxSource::Reader(rig.reader.clone()),
    );
    for (late, expected) in [(true, &[][..]), (false, &SETTLED[..])] {
        let deadline = if late {
            Instant::now()
        } else {
            Instant::now() + HANG_GUARD
        };
        rig.runtime
            .stop_hyperboost(&mailbox, deadline)
            .await
            .unwrap();
        assert_eq!(rows_after(&rig, rows), expected, "{late}");
    }
    stop(&rig).await.unwrap();
}

/// What a Stop that could not exit says of the entry is what the next start
/// does with it.
#[tokio::test]
async fn a_stop_says_who_may_exit_the_hyperboost_it_leaves() {
    for (leased, said) in [
        (true, "its ownership is retained"),
        (false, "the next start leaves it on"),
    ] {
        let rig = started(left_owned(false).await, SELECTOR_HYPERBOOST, |rig| {
            rig.custody.generation.store(8, Ordering::Release);
            if !leased {
                rig.custody.activation_refusal.store(1, Ordering::Release);
            }
        })
        .await;
        ticks(&rig).await;
        assert_eq!(rig.reader.mutation_activated(), leased);
        rig.custody.controller.store(true, Ordering::Release);
        let error = stop(&rig).await.unwrap_err().to_string();
        assert!(error.contains(said), "{leased}: {error}");
    }
}

/// Fatal evidence from the lease a handback takes early, or from the
/// settlement's own append, ends the Service as it does from a request's: it is
/// not one of the refusals that skip the settlement.
#[tokio::test]
async fn a_fatal_activation_or_append_is_returned() {
    for (refusal, fatal) in [
        (4, "injected fatal activation"),
        (0, "injected terminal staging protection failure"),
    ] {
        let files = left_owned(true).await;
        let rig = started(files, SELECTOR_BALANCED, |rig| {
            rig.custody.activation_refusal.store(1, Ordering::Release);
        })
        .await;
        rig.custody
            .activation_refusal
            .store(refusal, Ordering::Release);
        rig.files.fatal_terminal.store(true, Ordering::Release);
        unlock(&rig);
        let attempt = rig.source.lock().await.reconcile_lifecycle().unwrap();
        assert_eq!(attempt.await.unwrap_err().to_string(), fatal);
    }
}

/// A journal that somebody has open for a moment is settled once they let go,
/// as a request's rows are recorded then. One that stays open keeps its bytes.
#[tokio::test]
async fn a_settlement_waits_for_a_journal_held_for_a_moment() {
    use crate::installed::readiness::thermal_storage::RESERVE_AGAIN;
    let id = "aaaaaaaa-bbbb-cccc-dddd-000000000096";
    let bytes = left_owned(false).await.read(JOURNAL).unwrap().unwrap();
    let root = OwnerRoot::new("hyperboost-settlement-held");
    let mut store = root.store().unwrap();
    let run = crate::installed::readiness::tests::mutation::run_of(&[7; 32]);
    store.activate_injected(run).unwrap();
    store.journal_replace(None, &bytes).unwrap();
    for (held, settles) in [(4.0, false), (0.2, true)] {
        let holder = std::fs::File::open(root.path(JOURNAL)).unwrap();
        let settled = std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(RESERVE_AGAIN.mul_f32(held));
                drop(holder);
            });
            store.journal_settle_hyperboost(&bytes, id, SEGMENT)
        });
        assert_eq!(settled.is_ok(), settles, "{settled:?}");
        let journal = store.journal_read(false).unwrap().unwrap();
        assert_eq!(journal, settled.unwrap_or_else(|_| bytes.clone()));
        assert_eq!(journal == bytes, !settles);
    }
}

/// The same over the owner store on files, which refuses the rows of an owner
/// it never activated for good: with the lease the settlement is recorded and
/// the run retires, and without it the journal keeps its bytes.
#[tokio::test]
async fn the_owner_store_on_files_takes_the_settlement_only_under_the_lease() {
    for refused in [false, true] {
        for leased in [true, false] {
            for (boundary, cross) in BOUNDARIES {
                let case = format!("{refused} {leased} {boundary}");
                let files = left_owned(refused).await;
                let bytes = files.read(JOURNAL).unwrap().unwrap();
                let root = OwnerRoot::new("hyperboost-settlement");
                let mut store = root.store().unwrap();
                store
                    .activate_injected(crate::installed::readiness::tests::mutation::run_of(
                        &[7; 32],
                    ))
                    .unwrap();
                store.journal_replace(None, &bytes).unwrap();
                store.retire_unhurried().unwrap();
                drop(store);
                let rig = started(files, SELECTOR_BALANCED, |rig| {
                    rig.custody.generation.store(8, Ordering::Release);
                    *rig.custody.store.lock().unwrap() = Some(root.store().unwrap());
                    if !leased {
                        rig.custody.activation_refusal.store(1, Ordering::Release);
                    }
                })
                .await;
                ticks(&rig).await;
                cross(&rig);
                ticks(&rig).await;
                stop(&rig).await.unwrap();
                let mut store = rig.custody.store.lock().unwrap().take().unwrap();
                let journal = store.journal_read(false).unwrap().unwrap();
                assert_eq!(rig.files.read(JOURNAL).unwrap().unwrap(), journal, "{case}");
                assert_eq!(journal == bytes, !leased, "{case}");
                let owned = crate::thermal_history::hyperboost_owned(&journal).unwrap();
                assert_eq!(owned, !leased, "{case}");
                if leased {
                    store.retire_unhurried().unwrap();
                }
                // A run that is not open settles nothing, and says so without
                // fatal evidence.
                let id = "aaaaaaaa-bbbb-cccc-dddd-000000000097";
                let error = store
                    .journal_settle_hyperboost(&bytes, id, SEGMENT)
                    .unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{case}");
                assert_eq!(store.journal_read(false).unwrap().unwrap(), journal);
            }
        }
    }
}
