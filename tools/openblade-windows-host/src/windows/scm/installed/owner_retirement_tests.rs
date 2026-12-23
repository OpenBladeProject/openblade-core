//! Stop on real files: a run retires only over a journal that holds nothing
//! in doubt, and a cut anywhere in the owner records leaves a history that
//! still reads and says what is known.
use super::super::{
    continuity::{Unclean, clean_end},
    fixture::{Ends, OwnerRoot, reservation},
    history::{RECORD_STAGE, RECORD_STAGES, record_name},
};
use super::*;
use crate::{native_owner_record::RUN, native_package::Undrained};
use std::collections::BTreeMap;

const JOURNAL: &str = "thermal-mutation.journal";

/// The files of `root`, beside the writer lock and directories.
fn on_disk(root: &OwnerRoot) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(root.path(""))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file() && !path.ends_with("writer.lock"))
        .map(|path| {
            (
                path.file_name().unwrap().to_str().unwrap().to_owned(),
                std::fs::read(&path).unwrap(),
            )
        })
        .collect()
}

/// Appends `rows` as the process holding `store`.
fn append(store: &Store, rows: &[u8]) {
    let before = store.journal_read(false).unwrap();
    let after = [before.as_deref().unwrap_or_default(), rows].concat();
    store.journal_replace(before.as_deref(), &after).unwrap();
}

/// What a later process of a generation whose launches drained finds.
fn next_start(root: &OwnerRoot) -> Option<Unclean> {
    clean_end(&Undrained::of(&[]), &mut root.store().unwrap()).err()
}

/// The first `count` lines of `rows`.
fn first(rows: &[u8], count: usize) -> Vec<u8> {
    rows.split_inclusive(|byte| *byte == b'\n')
        .take(count)
        .flatten()
        .copied()
        .collect()
}

/// Stop refuses, says why, and changes nothing: what is left is what a crash
/// at that moment leaves.
fn assert_left_unretired(root: &OwnerRoot, store: &mut Store, why: &str, case: &str) {
    let before = on_disk(root);
    let error = store.retire_active().unwrap_err().to_string();
    assert!(error.ends_with(why), "{case}: {error}");
    assert!(on_disk(root) == before, "{case}");
    assert_eq!(store.last.as_ref().unwrap().phase, Phase::Active, "{case}");
}

#[test]
fn a_run_retires_over_a_settled_journal_only() {
    let ends = Ends::read();
    let nonce = "4".repeat(64);
    for kind in ["confirmed", "retired"] {
        let rows = ends.rows(kind, &nonce, 1);
        let count = rows.iter().filter(|byte| **byte == b'\n').count();
        for written in 0..=count {
            let case = format!("{kind}-{written}");
            let root = OwnerRoot::new(&format!("retire-{case}"));
            let mut store = root.active('4');
            if written != 0 {
                append(&store, &first(&rows, written));
            }
            if written != 0 && written != count {
                assert_left_unretired(&root, &mut store, "ThermalUnsettled", &case);
                // The row settles after all, and the run can end cleanly.
                append(&store, &rows[first(&rows, written).len()..]);
            }
            store.retire_active().unwrap();
            // Again is no other record.
            let before = on_disk(&root);
            store.retire_active().unwrap();
            assert!(on_disk(&root) == before, "{case}");
            drop(store);
            assert_eq!(next_start(&root), None, "{case}");
        }
    }
}

/// What Stop did beside the owner records: the read run's retirement and the
/// drained state. `publishes` says whether that retirement can be written.
fn stop(store: &mut Store, publishes: bool) -> (bool, Vec<&'static str>) {
    let steps = std::cell::RefCell::new(vec![]);
    let ended = store.retire_runs(
        || {
            steps.borrow_mut().push("read run");
            publishes.then_some(()).ok_or_else(deny)
        },
        || steps.borrow_mut().push("drained"),
    );
    (ended.is_ok(), steps.into_inner())
}

/// The read run stays open and the process never drained while the owner run
/// is in doubt. That doubt settles, or a later start and Setup find it.
#[test]
fn a_stop_over_doubt_leaves_the_read_run_open_and_reports_no_drain() {
    let rows = Ends::read().rows("confirmed", &"4".repeat(64), 1);
    let root = OwnerRoot::new("retire-runs");
    let mut store = root.active('4');
    append(&store, &first(&rows, 3));
    let before = on_disk(&root);
    assert_eq!(stop(&mut store, true), (false, vec![]));
    assert!(on_disk(&root) == before);
    append(&store, &rows[first(&rows, 3).len()..]);
    // A read run that could not be ended is not drained either.
    assert_eq!(stop(&mut store, false), (false, vec!["read run"]));
    assert_eq!(store.last.as_ref().unwrap().phase, Phase::Retired);
    assert_eq!(stop(&mut store, true), (true, vec!["read run", "drained"]));
}

#[test]
fn a_run_that_owns_the_fans_is_not_retired() {
    let chains: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/data/fan-caller-scope-chains.json"
    ))
    .unwrap();
    // A claim (10 rows), two requests that are settled and keep it, and the
    // rows that hand the fans back.
    let rows = chains["cases"][0]["journal"].as_str().unwrap().as_bytes();
    let count = rows.iter().filter(|byte| **byte == b'\n').count();
    let root = OwnerRoot::new("retire-fan");
    let mut store = root.active('7');
    let mut written = 0;
    for next in 1..=count {
        let prefix = first(rows, next);
        append(&store, &prefix[written..]);
        written = prefix.len();
        let why = match next {
            10 | 12 | 14 => "FanOwned",
            _ if next == count => break,
            _ => "ThermalUnsettled",
        };
        assert_left_unretired(&root, &mut store, why, &format!("{next} rows"));
    }
    store.retire_active().unwrap();
    drop(store);
    assert_eq!(next_start(&root), None);
}

/// A tail that cannot be read, or that a publication may still replace, is
/// in doubt.
#[test]
fn a_journal_that_cannot_be_read_keeps_the_run_unretired() {
    let ends = Ends::read();
    let rows = ends.rows("confirmed", &"4".repeat(64), 1);
    let put = |name: &'static str, bytes: Vec<u8>| {
        move |root: &OwnerRoot| std::fs::write(root.path(name), &bytes).unwrap()
    };
    type Leave = Box<dyn Fn(&OwnerRoot)>;
    let cases: Vec<(&str, Leave)> = vec![
        (
            "stage",
            Box::new(put("thermal-mutation.journal.pending", rows.clone())),
        ),
        (
            "empty stage",
            Box::new(put("thermal-mutation.journal.pending", vec![])),
        ),
        (
            "roll stage",
            Box::new(put("thermal-mutation.journal.rollover", rows.clone())),
        ),
        (
            "torn",
            Box::new(put(JOURNAL, rows[..rows.len() - 2].to_vec())),
        ),
        ("empty", Box::new(put(JOURNAL, vec![]))),
        (
            "stage that is no file",
            Box::new(|root: &OwnerRoot| {
                std::fs::create_dir(root.path("thermal-mutation.journal.pending")).unwrap();
            }),
        ),
        (
            "journal that is no file",
            Box::new(|root: &OwnerRoot| {
                std::fs::remove_file(root.path(JOURNAL)).unwrap();
                std::fs::create_dir(root.path(JOURNAL)).unwrap();
            }),
        ),
        (
            "part of a roll",
            Box::new(|root: &OwnerRoot| {
                std::fs::create_dir(root.path("thermal-history")).unwrap();
                std::fs::write(
                    root.path("thermal-history/segment-00000000000000000001.bin"),
                    b"x",
                )
                .unwrap();
            }),
        ),
    ];
    for (at, (case, leave)) in cases.iter().enumerate() {
        let root = OwnerRoot::new(&format!("retire-unread-{at}"));
        let mut store = root.active('4');
        append(&store, &rows);
        leave(&root);
        assert_left_unretired(&root, &mut store, "ThermalHistory", case);
    }
}

/// Only the rows after the last roll decide: a roll closes nothing in doubt.
#[test]
fn the_rows_after_the_last_roll_decide() {
    let ends = Ends::read();
    let nonce = "4".repeat(64);
    let root = OwnerRoot::new("retire-rolled");
    let mut store = root.active('4');
    let rows = ends.rows("confirmed", &nonce, 1);
    append(&store, &rows);
    let tail = store
        .journal_reserve(Some(&rows), crate::thermal_history::SEGMENT)
        .unwrap();
    assert_eq!(tail, Some(vec![]));
    append(&store, &ends.rows("submitted", &nonce, 2));
    assert_left_unretired(&root, &mut store, "ThermalUnsettled", "submitted");
    let settled = first(&ends.rows("confirmed", &nonce, 2)[..], 6);
    let submitted = ends.rows("submitted", &nonce, 2).len();
    append(&store, &settled[submitted..]);
    store.retire_active().unwrap();
    drop(store);
    // Stop has no time to authenticate what is sealed. The next start does.
    let segment = root.path("thermal-history/segment-00000000000000000001.bin");
    std::fs::write(&segment, b"changed").unwrap();
    assert_eq!(next_start(&root), Some(Unclean::ThermalHistory));
    std::fs::write(&segment, &rows).unwrap();
    assert_eq!(next_start(&root), None);
}

/// A process that opened no run has none to retire, whatever it finds.
#[test]
fn a_process_without_a_run_retires_nothing() {
    let root = OwnerRoot::new("retire-reader");
    let store = root.active('4');
    drop(store);
    let before = on_disk(&root);
    let mut reader = root.store().unwrap();
    reader.retire_active().unwrap();
    assert!(on_disk(&root) == before);
}

/// Somebody holds the stage of an owner record: each record is published
/// through the second stage, so a Stop still retires its run.
#[test]
fn a_held_stage_does_not_keep_a_run_from_retiring() {
    use crate::windows_protected_path::oplock_tests::Oplock;
    let root = OwnerRoot::new("retire-held");
    let mut store = root.active('4');
    std::fs::write(root.path(RECORD_STAGE), b"left").unwrap();
    let holder = Oplock::attributes(&root.path(RECORD_STAGE));
    store.retire_active().unwrap();
    assert!(holder.break_requested());
    assert_eq!(store.last.as_ref().unwrap().phase, Phase::Retired);
    drop(store);
    assert!(!root.path(RECORD_STAGES[1]).exists());
    assert_eq!(next_start(&root), None);
}

/// The process ends at every step of every owner record. The history reads,
/// the record is there or it is not, and a process that does not know
/// whether it is never says that its run is over.
#[test]
fn a_cut_at_any_step_of_an_owner_record_leaves_a_readable_history() {
    const STEPS: [&str; 7] = [
        "cleared", "created", "written", "flushed", "readback", "renamed", "verified",
    ];
    for (records, step) in (0..4).flat_map(|at| STEPS.map(|step| (at, step))) {
        let case = format!("{:?}-{step}", RUN[records]);
        let root = OwnerRoot::new(&format!("retire-cut-{case}"));
        std::fs::write(root.path(RECORD_STAGE), b"left by an older cut").unwrap();
        let mut store = root.store().unwrap();
        let cut = Arc::new(AtomicBool::new(false));
        let (reached, target) = (cut.clone(), record_name(records as u64 + 1));
        let before = root.path(&record_name(records as u64));
        let label = format!("owner:{step}");
        store.history_boundary = Some(Arc::new(move |boundary| {
            // The step belongs to the record after the ones that are there.
            let published = matches!(step, "renamed" | "verified");
            let here = if published {
                before.with_file_name(&target).exists()
            } else {
                (records == 0 || before.exists()) && !before.with_file_name(&target).exists()
            };
            if boundary == label && here && !reached.swap(true, Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(())
        }));
        let opened = store.activate_injected(reservation('4'));
        assert_eq!(opened.is_err(), records < 2, "{case}");
        if records < 2 {
            // A reservation opened nothing. An activation may have.
            assert_eq!(store.retire_active().is_ok(), records == 0, "{case}");
        } else {
            assert!(store.retire_active().is_err(), "{case}");
            // It stays unknown for as long as the process lives.
            assert!(store.retire_active().is_err(), "{case}");
        }
        assert!(cut.load(Ordering::Relaxed), "{case}");
        drop(store);
        let published = records + usize::from(matches!(step, "renamed" | "verified"));
        let mut later = root.store().unwrap();
        assert_eq!(
            later.last.as_ref().map(|last| last.phase.clone()),
            published.checked_sub(1).map(|last| RUN[last].clone()),
            "{case}"
        );
        let clean = matches!(published, 0 | 1 | 4);
        assert_eq!(
            clean_end(&Undrained::of(&[]), &mut later).err(),
            (!clean).then_some(Unclean::UnretiredOwner),
            "{case}"
        );
        // A later process goes on over a clean end, stage or not.
        let next = Record {
            process: "18:2".into(),
            nonce: "5".repeat(64),
            ..reservation('4')
        };
        assert_eq!(later.activate_injected(next).is_ok(), clean, "{case}");
        if clean {
            later.retire_active().unwrap();
            assert!(!root.path(RECORD_STAGE).exists(), "{case}");
        }
    }
}
