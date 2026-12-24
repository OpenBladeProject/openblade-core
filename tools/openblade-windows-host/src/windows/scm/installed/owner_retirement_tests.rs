//! Stop on real files: a run retires only over a journal that holds nothing
//! in doubt, and a cut anywhere in the owner records leaves a history that
//! still reads and says what is known.
use super::super::{
    continuity::{Unclean, clean_end},
    fixture::{Ends, OwnerRoot, reservation},
    history::{RECORD_STAGE, RECORD_STAGES, record_name},
};
use super::*;
use crate::{native_owner_record::RUN, native_package::Undrained, sealed_files::RECORD_TIME};
use std::collections::BTreeMap;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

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
    let error = store.retire_unhurried().unwrap_err().to_string();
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
            store.retire_unhurried().unwrap();
            // Again is no other record.
            let before = on_disk(&root);
            store.retire_unhurried().unwrap();
            assert!(on_disk(&root) == before, "{case}");
            drop(store);
            assert_eq!(next_start(&root), None, "{case}");
        }
    }
}

/// Whether Stop ended both runs, and what the owner history ended in when the
/// read run's record was due. `publishes` says whether it can be written.
fn stop(store: &mut Store, root: &OwnerRoot, publishes: bool) -> (bool, Option<Phase>) {
    let (until, mut at) = (Instant::now() + std::time::Duration::from_secs(60), None);
    let ended = store.retire_runs(until, |end| {
        assert_eq!(end, until, "the records share one end");
        at = last_on_disk(root);
        publishes.then_some(()).ok_or_else(deny)
    });
    (ended.is_ok(), at)
}

/// The phase of the last record in the directory, whoever holds the store.
fn last_on_disk(root: &OwnerRoot) -> Option<Phase> {
    let files = on_disk(root);
    let (_, bytes) = files.iter().rfind(|(name, _)| name.ends_with(".bin"))?;
    Some(Record::parse(bytes).unwrap().phase)
}

/// The read run stays open while the owner run is in doubt. That doubt
/// settles, or a later start and Setup find it.
#[test]
fn a_stop_over_doubt_leaves_the_read_run_open() {
    let rows = Ends::read().rows("confirmed", &"4".repeat(64), 1);
    let root = OwnerRoot::new("retire-runs");
    let mut store = root.active('4');
    append(&store, &first(&rows, 3));
    let before = on_disk(&root);
    assert_eq!(stop(&mut store, &root, true), (false, None));
    assert!(on_disk(&root) == before);
    append(&store, &rows[first(&rows, 3).len()..]);
    // A read run that could not be ended is an error too, and the next try
    // finds the owner run retired.
    let retired = Some(Phase::Retired);
    assert_eq!(stop(&mut store, &root, false), (false, retired.clone()));
    assert_eq!(stop(&mut store, &root, true), (true, retired));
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
    store.retire_unhurried().unwrap();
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
    store.retire_unhurried().unwrap();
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
    reader.retire_unhurried().unwrap();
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
    store.retire_unhurried().unwrap();
    assert!(holder.break_requested());
    assert_eq!(store.last.as_ref().unwrap().phase, Phase::Retired);
    drop(store);
    assert!(!root.path(RECORD_STAGES[1]).exists());
    assert_eq!(next_start(&root), None);
}

/// Every step of a publication, and whether the record is in place then.
const STEPS: [(&str, bool); 7] = [
    ("cleared", false),
    ("created", false),
    ("written", false),
    ("flushed", false),
    ("readback", false),
    ("renamed", true),
    ("verified", true),
];

/// Fails the publication of owner record `records + 1` once, at `step`, and
/// returns the store of the process that met it: as it activated, or at its
/// first Stop.
fn failed(root: &OwnerRoot, records: usize, (step, published): (&'static str, bool)) -> Store {
    let mut store = root.store().unwrap();
    let cut = Arc::new(AtomicBool::new(false));
    let reached = cut.clone();
    let [before, target] = [records, records + 1].map(|at| root.path(&record_name(at as u64)));
    let label = format!("owner:{step}");
    store.history_boundary = Some(Arc::new(move |boundary| {
        // The step belongs to the record after the ones that are there.
        let here = target.exists() == published && (records == 0 || before.exists());
        if boundary == label && here && !reached.swap(true, Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    }));
    let opened = store.activate_injected(reservation('4'));
    assert_eq!(opened.is_err(), records < 2);
    if records >= 2 {
        assert!(store.retire_unhurried().is_err());
    }
    assert!(cut.load(Ordering::Relaxed));
    store
}

/// A process goes on from a record that failed: one that is certainly not
/// there leaves the history as it was, and one that may be there counts once
/// the history is read again and ends in it. Its Stop then ends the run, or
/// finds that none was opened.
#[test]
fn a_stop_goes_on_from_a_record_that_failed() {
    for (records, step) in (0..4).flat_map(|at| STEPS.map(|step| (at, step))) {
        let case = format!("{:?}-{}", RUN[records], step.0);
        let root = OwnerRoot::new(&format!("retire-on-{case}"));
        let mut store = failed(&root, records, step);
        store.retire_unhurried().unwrap();
        // An activation that failed before its Active record opened nothing.
        let opened = records > 1 || (records, step.1) == (1, true);
        let reserved = (records, step.1) != (0, false);
        let last = if opened {
            Phase::Retired
        } else {
            Phase::Reserved
        };
        assert_eq!(last_on_disk(&root), reserved.then_some(last), "{case}");
        // Again is no other record.
        let before = on_disk(&root);
        store.retire_unhurried().unwrap();
        assert!(on_disk(&root) == before, "{case}");
        assert_eq!(
            store.files.records,
            before.keys().filter(|name| name.ends_with(".bin")).count() as u64,
            "{case}"
        );
        drop(store);
        assert_eq!(next_start(&root), None, "{case}");
    }
}

/// No activation goes on from a record in doubt, a reservation included: it
/// could be published twice.
#[test]
fn an_activation_never_follows_a_record_in_doubt() {
    for records in 0..2 {
        let root = OwnerRoot::new(&format!("retire-activation-{records}"));
        let mut store = failed(&root, records, ("renamed", true));
        for (there, nonce) in [(true, '4'), (true, '5'), (false, '4')] {
            if !there {
                std::fs::remove_file(root.path(&record_name(records as u64 + 1))).unwrap();
            }
            let before = on_disk(&root);
            let failure = store.activate_injected(reservation(nonce)).unwrap_err();
            assert!(failure.in_doubt);
            assert!(on_disk(&root) == before);
        }
    }
}

/// A record that may be in place and is not found there stays in doubt for as
/// long as the process lives: it could still appear. Nothing is published
/// after it, and only that exact record ends the doubt.
#[test]
fn a_record_in_doubt_counts_only_when_it_is_found() {
    const WHY: &str = "an owner record may not have been published";
    for (records, phase) in RUN.iter().enumerate().skip(1) {
        let case = format!("{phase:?}");
        let root = OwnerRoot::new(&format!("retire-doubt-{case}"));
        let mut store = failed(&root, records, ("renamed", true));
        let name = record_name(records as u64 + 1);
        let record = std::fs::read(root.path(&name)).unwrap();
        let refused = |store: &mut Store, case: &str| {
            let before = on_disk(&root);
            for _ in 0..2 {
                let error = store.retire_unhurried().unwrap_err().to_string();
                assert!(error.ends_with(WHY), "{case}: {error}");
            }
            assert!(store.activate_injected(reservation('5')).is_err(), "{case}");
            assert!(on_disk(&root) == before, "{case}");
        };
        std::fs::remove_file(root.path(&name)).unwrap();
        refused(&mut store, &format!("{case} missing"));
        std::fs::write(root.path(&name), &record[..record.len() - 2]).unwrap();
        refused(&mut store, &format!("{case} torn"));
        // Another record that may follow here is not this process's own.
        let mut other = Record::parse(&record).unwrap();
        if records == 1 {
            other = Record {
                phase: Phase::Reserved,
                process: "18:2".into(),
                nonce: "5".repeat(64),
                ..other
            };
            std::fs::write(root.path(&name), other.bytes()).unwrap();
            refused(&mut store, &format!("{case} another"));
            // The process holds what it read last, so only a test can go on.
            store.last_file.release();
        }
        std::fs::write(root.path(&name), &record).unwrap();
        store.retire_unhurried().unwrap();
        assert_eq!(last_on_disk(&root), Some(Phase::Retired), "{case}");
    }
}

/// What another program has open for a moment, sharing everything but not
/// what a Service asks for: the journal and both stages of the next record.
/// The record that ends the history is in the Service's own hand (`custody`).
#[test]
fn a_stop_outlives_a_moments_holder() {
    use std::{os::windows::fs::OpenOptionsExt, time::Duration};
    let rows = Ends::read().rows("confirmed", &"4".repeat(64), 1);
    for held in [&[JOURNAL][..], &RECORD_STAGES] {
        let case = held.join(" ");
        let root = OwnerRoot::new(&format!("retire-moment-{}", held[0]));
        let mut store = root.active('4');
        append(&store, &rows);
        let before = on_disk(&root);
        let holders: Vec<File> = held
            .iter()
            .map(|name| {
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(RECORD_STAGES.contains(name))
                    .create(RECORD_STAGES.contains(name))
                    .truncate(false)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .open(root.path(name))
                    .unwrap()
            })
            .collect();
        // A holder that stays ends the Stop with its time and leaves the run
        // as it was, and nothing in doubt.
        let time = Duration::from_millis(200);
        let started = Instant::now();
        store.retire_active(started + time).unwrap_err();
        assert!(started.elapsed() >= time, "{case}: it was tried once");
        assert!(store.in_doubt.is_none(), "{case}");
        // The look at the rows has the time of the Stop, and not that of one
        // record.
        let kept = if held == [JOURNAL] {
            RECORD_TIME + Duration::from_secs(2)
        } else {
            time
        };
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(kept);
            drop(holders);
        });
        store
            .retire_active(Instant::now() + Duration::from_secs(60))
            .unwrap();
        letting_go.join().unwrap();
        assert!(
            before
                .iter()
                .all(|(name, bytes)| on_disk(&root).get(name) == Some(bytes))
        );
        drop(store);
        assert_eq!(next_start(&root), None, "{case}");
    }
}

/// A Stop outlives a moment's holder of `thermal-history` too, the directory
/// that the look lists once the journal has rolled. A reader that shares
/// everything never keeps it.
#[test]
fn a_stop_outlives_a_moments_holder_of_the_sealed_directory() {
    use std::{os::windows::fs::OpenOptionsExt, time::Duration};
    use windows_sys::Win32::{
        Foundation::GENERIC_READ,
        Storage::FileSystem::{DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES},
    };
    let rows = Ends::read().rows("confirmed", &"4".repeat(64), 1);
    let everything = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    for (at, (access, share)) in [
        (GENERIC_READ, 0),
        (DELETE | FILE_READ_ATTRIBUTES, everything),
    ]
    .into_iter()
    .enumerate()
    {
        let root = OwnerRoot::new(&format!("retire-sealed-{at}"));
        let mut store = root.active('4');
        append(&store, &rows);
        let rolled = store.journal_reserve(Some(&rows), crate::thermal_history::SEGMENT);
        assert_eq!(rolled.unwrap(), Some(vec![]));
        let holder = std::fs::OpenOptions::new()
            .access_mode(access)
            .share_mode(share)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(root.path("thermal-history"))
            .unwrap();
        // One that stays ends the Stop with its time, and the run is as it was.
        let time = Duration::from_millis(200);
        let started = Instant::now();
        store.retire_active(started + time).unwrap_err();
        assert!(started.elapsed() >= time, "{at}: it was tried once");
        assert_eq!(last_on_disk(&root), Some(Phase::Active), "{at}");
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(time);
            drop(holder);
        });
        store.retire_unhurried().unwrap();
        letting_go.join().unwrap();
        drop(store);
        assert_eq!(next_start(&root), None, "{at}");
    }
}

/// A holder of the journal that lets go right after the look that it spoiled
/// was the reason all the same, so the Stop looks again.
#[test]
fn a_stop_looks_again_when_its_holder_has_just_let_go() {
    use std::sync::Mutex;
    let holder: Arc<Mutex<Option<File>>> = Arc::default();
    let checks = Arc::new(Mutex::new(0));
    let (held, counted) = (holder.clone(), checks.clone());
    let root = OwnerRoot::new("retire-let-go");
    let mut store = root
        .store_verified(Arc::new(move |_| {
            let mut held = held.lock().unwrap();
            if held.is_some() {
                // Each read proves the directory, the lock and the last
                // record first. The look reads the stage and then the
                // journal, so the seventh check comes after it failed.
                let mut count = counted.lock().unwrap();
                *count += 1;
                if *count == 7 {
                    held.take();
                }
            }
            Ok(())
        }))
        .unwrap();
    store.activate_injected(reservation('4')).unwrap();
    append(&store, &Ends::read().rows("confirmed", &"4".repeat(64), 1));
    *holder.lock().unwrap() = Some(File::open(root.path(JOURNAL)).unwrap());
    store.retire_unhurried().unwrap();
    assert_eq!(*checks.lock().unwrap(), 7);
    assert_eq!(last_on_disk(&root), Some(Phase::Retired));
}

/// The records of a Stop share its end: after it none is begun, and the next
/// try finds the run as it was.
#[test]
fn a_stop_whose_time_is_over_publishes_nothing() {
    let root = OwnerRoot::new("retire-late");
    let mut store = root.active('4');
    let before = on_disk(&root);
    let error = store.retire_active(Instant::now()).unwrap_err();
    assert!(crate::held_file::outlasted(&error), "{error:?}");
    assert!(on_disk(&root) == before);
    // Retiring takes all the time there is, so nothing is left for Retired.
    let end = Instant::now() + std::time::Duration::from_secs(2);
    store.history_boundary = Some(Arc::new(move |boundary| {
        if boundary == "owner:verified" {
            std::thread::sleep(end.saturating_duration_since(Instant::now()));
        }
        Ok(())
    }));
    let error = store.retire_active(end).unwrap_err();
    assert!(crate::held_file::outlasted(&error), "{error:?}");
    assert_eq!(last_on_disk(&root), Some(Phase::Retiring));
    store.history_boundary = None;
    store.retire_unhurried().unwrap();
    assert_eq!(last_on_disk(&root), Some(Phase::Retired));
}

/// The process ends at every step of every owner record. The history reads,
/// and the record is there or it is not.
#[test]
fn a_cut_at_any_step_of_an_owner_record_leaves_a_readable_history() {
    for (records, step) in (0..4).flat_map(|at| STEPS.map(|step| (at, step))) {
        let case = format!("{:?}-{}", RUN[records], step.0);
        let root = OwnerRoot::new(&format!("retire-cut-{case}"));
        std::fs::write(root.path(RECORD_STAGE), b"left by an older cut").unwrap();
        drop(failed(&root, records, step));
        let published = records + usize::from(step.1);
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
            later.retire_unhurried().unwrap();
            assert!(!root.path(RECORD_STAGE).exists(), "{case}");
        }
    }
}
