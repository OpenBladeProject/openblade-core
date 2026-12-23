//! The kept head of the sealed history on real files: what a row reads, what
//! drops the head, and what still finds a sealed file that changed. A new
//! `Store` is a new process. Only the security verifier is injected.
use super::super::fixture::OwnerRoot;
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const KINDS: [&str; 3] = ["segment", "checkpoint", "roll"];
const ERROR_SHARING_VIOLATION: i32 = 32;

/// Request `number` of owner 7 through `steps`.
fn request(number: u64, steps: &[u8]) -> Vec<u8> {
    let intent = history::digest(b"null");
    let owner = "7".repeat(64);
    steps
        .iter()
        .flat_map(|progress| {
            format!("{{\"request\":\"aaaaaaaa-bbbb-cccc-dddd-{number:012}\",\"owner\":\"{owner}\",\"user_sid\":\"S-1-5-21-111-222-333-1002\",\"caller_pid\":42,\"session\":7,\"requested\":null,\"destination\":1,\"intent\":\"{intent}\",\"progress\":{progress}}}\n").into_bytes()
        })
        .collect()
}
const CONFIRMED: &[u8] = &[0, 1, 2, 3, 4, 5];

fn append(store: &Store, rows: &[u8]) -> io::Result<()> {
    let before = store.journal_read(false)?;
    let mut after = before.clone().unwrap_or_default();
    after.extend_from_slice(rows);
    store.journal_replace(before.as_deref(), &after)
}
/// Appends one confirmed request and seals the whole tail.
fn seal(store: &Store, number: u64) {
    append(store, &request(number, CONFIRMED)).unwrap();
    let tail = store.journal_read(false).unwrap();
    let after = store.journal_reserve(tail.as_deref(), SEGMENT).unwrap();
    assert_eq!(after.as_deref(), Some(&[][..]));
}
/// A history of requests 1 to `segments`, each its own sealed segment, and
/// the process that wrote it.
fn sealed(tag: &str, segments: u64) -> (OwnerRoot, Store) {
    let root = OwnerRoot::new(tag);
    let store = root.active('7');
    for number in 1..=segments {
        seal(&store, number);
    }
    (root, store)
}
fn file(kind: &str, sequence: u64) -> String {
    format!("thermal-history/{}", history::name(kind, sequence))
}
fn active(root: &OwnerRoot) -> Vec<u8> {
    std::fs::read(root.path(ACTIVE)).unwrap()
}
/// Whether `store` keeps an authenticated head, left as it was.
fn keeps(store: &Store) -> bool {
    let kept = store.kept.take();
    let keeps = kept.is_some();
    store.kept.set(kept);
    keeps
}
/// The sealed files `store` holds open.
fn held(store: &Store) -> usize {
    let kept = store.kept.take();
    let held = kept.as_ref().map_or(0, |kept| kept.files.len());
    store.kept.set(kept);
    held
}

/// Each open is one verdict of the injected verifier. The first read of a
/// process opens every sealed file; every later read and row opens the same
/// files whatever the number of segments, none of them sealed.
#[test]
fn only_the_first_read_of_a_process_opens_a_sealed_file() {
    let (root, store) = sealed("history-opens", 0);
    drop(store);
    let opens = Arc::new(AtomicUsize::new(0));
    let mut costs = Vec::new();
    for segments in 1..=5 {
        seal(&root.store().unwrap(), segments);
        let count = opens.clone();
        let store = root
            .store_verified(Arc::new(move |_| {
                count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }))
            .unwrap();
        let spent = |run: &dyn Fn()| {
            let before = opens.load(Ordering::Relaxed);
            run();
            opens.load(Ordering::Relaxed) - before
        };
        let row = request(1000 + segments, CONFIRMED);
        let first = spent(&|| drop(store.journal_read(false).unwrap()));
        let [read, release, append, reserve] = [
            spent(&|| drop(store.journal_read(false).unwrap())),
            spent(&|| drop(store.journal_read_release(false).unwrap())),
            spent(&|| store.journal_replace(Some(&[]), &row).unwrap()),
            spent(&|| drop(store.journal_reserve(Some(&row), 1).unwrap())),
        ];
        assert!(first - read >= segments as usize * 3);
        assert_eq!(held(&store), segments as usize * 3);
        costs.push([read, release, append, reserve]);
    }
    assert!(costs.windows(2).all(|pair| pair[0] == pair[1]), "{costs:?}");
}

/// A process that read the history once holds every sealed file, the ones it
/// sealed itself included: nothing else opens, replaces or deletes one. Once
/// it ended, a changed or missing file is refused by the next process.
#[test]
fn a_sealed_file_cannot_change_under_a_process_and_the_next_one_authenticates_it() {
    let (root, store) = sealed("history-held", 2);
    drop(store);
    let store = root.store().unwrap();
    store.journal_read_release(false).unwrap();
    seal(&store, 3);
    let files = || (1..=3).flat_map(|n| KINDS.map(|kind| root.path(&file(kind, n))));
    let blocked = |outcome: io::Result<()>| {
        assert_eq!(
            outcome.unwrap_err().raw_os_error(),
            Some(ERROR_SHARING_VIOLATION)
        );
    };
    for path in files() {
        blocked(std::fs::read(&path).map(drop));
        blocked(std::fs::write(&path, b"x"));
        blocked(std::fs::rename(&path, root.path("moved")));
        blocked(std::fs::rename(root.path("writer.lock"), &path));
        blocked(std::fs::remove_file(&path));
    }
    append(&store, &request(4, CONFIRMED)).unwrap();
    let journal = active(&root);
    drop(store);
    for path in files() {
        let original = std::fs::read(&path).unwrap();
        let mut changed = original.clone();
        *changed.last_mut().unwrap() ^= 1;
        for replacement in [Some(&changed), None] {
            match replacement {
                Some(bytes) => std::fs::write(&path, bytes).unwrap(),
                None => std::fs::remove_file(&path).unwrap(),
            }
            let store = root.store().unwrap();
            assert!(store.journal_read_release(false).is_err(), "{path:?}");
            assert!(append(&store, &request(5, CONFIRMED)).is_err(), "{path:?}");
            assert!(!keeps(&store));
        }
        assert_eq!(active(&root), journal);
        std::fs::write(&path, original).unwrap();
    }
    append(&root.store().unwrap(), &request(5, CONFIRMED)).unwrap();
}

/// What appears beside the sealed files while the process runs, or a stage
/// of a roll, refuses the next row before it writes, and keeps refusing.
#[test]
fn a_name_added_while_the_process_runs_refuses_the_next_row() {
    let (root, store) = sealed("history-added", 2);
    let mut tail = request(3, CONFIRMED);
    append(&store, &tail).unwrap();
    for name in [
        file("segment", 3),
        file("roll", 3),
        "thermal-history/other".into(),
        STAGING.into(),
    ] {
        assert!(keeps(&store));
        let journal = active(&root);
        std::fs::write(root.path(&name), b"x").unwrap();
        let mut bytes = tail.clone();
        bytes.extend(request(4, CONFIRMED));
        // The row itself, not only a read before it.
        assert!(
            store.journal_replace(Some(&tail), &bytes).is_err(),
            "{name}"
        );
        assert!(!keeps(&store), "{name}");
        assert!(
            store.journal_replace(Some(&tail), &bytes).is_err(),
            "{name}"
        );
        assert!(store.journal_reserve(Some(&tail), 1).is_err(), "{name}");
        assert!(store.journal_read(false).is_err(), "{name}");
        assert!(store.journal_read_release(false).is_err(), "{name}");
        assert_eq!(active(&root), journal, "{name}");
        std::fs::remove_file(root.path(&name)).unwrap();
        // Nothing was in doubt but the name.
        assert_eq!(store.journal_read(false).unwrap(), Some(tail.clone()));
    }
    tail.extend(request(4, CONFIRMED));
    append(&store, &request(4, CONFIRMED)).unwrap();
    assert_eq!(store.journal_read(false).unwrap(), Some(tail));
}

/// The active journal is read and checked against the kept head by every
/// operation: rows the grammar refuses, an owner no record names, the last
/// sealed request again, or another head are refused by each.
#[test]
fn every_operation_checks_the_active_tail_against_the_kept_head() {
    let (root, store) = sealed("history-tail", 2);
    let genuine = active(&root);
    let (envelope, _) = genuine.split_at(genuine.len());
    let foreign = String::from_utf8(request(3, CONFIRMED))
        .unwrap()
        .replace(&"7".repeat(64), &"8".repeat(64))
        .into_bytes();
    let older = history::envelope(1, &history::digest(b"other"), &[]);
    let head = history::envelope(2, &history::digest(b"other"), &[]);
    for (case, physical, tail) in [
        ("skipped steps", None, request(3, &[0, 5])),
        ("a cut row", None, request(3, CONFIRMED)[..100].to_vec()),
        ("a foreign owner", None, foreign),
        ("the last sealed request", None, request(2, CONFIRMED)),
        ("an older sequence", Some(older), vec![]),
        ("another head", Some(head), vec![]),
        ("no envelope", Some(vec![]), vec![]),
    ] {
        assert!(keeps(&store), "{case}");
        let mut changed = physical.unwrap_or_else(|| envelope.to_vec());
        changed.extend_from_slice(&tail);
        std::fs::write(root.path(ACTIVE), &changed).unwrap();
        let mut bytes = tail.clone();
        bytes.extend(request(9, CONFIRMED));
        let operations: [(&str, &dyn Fn() -> io::Result<()>); 4] = [
            ("read", &|| store.journal_read(false).map(drop)),
            ("release", &|| store.journal_read_release(false).map(drop)),
            ("reserve", &|| {
                store.journal_reserve(Some(&tail), 1).map(drop)
            }),
            ("row", &|| store.journal_replace(Some(&tail), &bytes)),
        ];
        for (name, operation) in operations {
            // Each with a head kept, and again without one.
            std::fs::write(root.path(ACTIVE), &genuine).unwrap();
            store.journal_read(false).unwrap();
            std::fs::write(root.path(ACTIVE), &changed).unwrap();
            assert!(operation().is_err(), "{case}: {name}");
            // A row's own bytes may be refused before the journal is read.
            assert!(name == "row" || !keeps(&store), "{case}: {name}");
            assert!(operation().is_err(), "{case}: {name}, in full");
            assert_eq!(active(&root), changed, "{case}: {name}");
        }
        std::fs::write(root.path(ACTIVE), &genuine).unwrap();
        store.journal_read(false).unwrap();
    }
}

/// A replacement that does not start with the rows on disk, or whose rows do
/// not follow the last sealed one, is no append.
#[test]
fn a_row_only_extends_the_rows_on_disk() {
    let (root, store) = sealed("history-append", 1);
    let tail = request(2, CONFIRMED);
    append(&store, &tail).unwrap();
    let journal = active(&root);
    for bytes in [
        request(3, CONFIRMED),
        request(2, &[0, 6]),
        [&tail[..], &request(2, CONFIRMED)].concat(),
        [&tail[..], &request(3, &[1])].concat(),
    ] {
        assert!(store.journal_replace(Some(&tail), &bytes).is_err());
        assert_eq!(active(&root), journal);
    }
    // Nor is one whose caller read other rows than the ones on disk.
    let bytes = [&tail[..], &request(3, CONFIRMED)].concat();
    for expected in [None, Some(&[][..]), Some(&bytes[..])] {
        assert!(store.journal_replace(expected, &bytes).is_err());
        assert_eq!(active(&root), journal);
    }
    // Nor is one that completes a torn last row, or one with more after it.
    for torn in [
        &tail[..tail.len() - 1],
        &tail[..tail.len() - 9],
        &[&tail[..], b" "].concat(),
    ] {
        let kept = journal.len() - tail.len();
        let torn_journal = [&journal[..kept], torn].concat();
        std::fs::write(root.path(ACTIVE), &torn_journal).unwrap();
        assert!(store.journal_replace(Some(torn), &bytes).is_err());
        assert_eq!(active(&root), torn_journal);
        std::fs::write(root.path(ACTIVE), &journal).unwrap();
    }
    store.journal_replace(Some(&tail), &bytes).unwrap();
    let sealed_again = request(1, CONFIRMED);
    let (_root, store) = sealed("history-append-first", 1);
    assert!(store.journal_replace(Some(&[]), &sealed_again).is_err());
}

const ROLL: [&str; 18] = [
    "segment:created",
    "segment:written",
    "segment:flushed",
    "segment:readback",
    "checkpoint:created",
    "checkpoint:written",
    "checkpoint:flushed",
    "checkpoint:readback",
    "roll:created",
    "roll:written",
    "roll:flushed",
    "roll:readback",
    "active:created",
    "active:written",
    "active:flushed",
    "active:readback",
    "active:renamed",
    "active:verified",
];

/// Fails `store` at `boundary`, once.
fn cut(store: &mut Store, boundary: &'static str) -> Arc<AtomicUsize> {
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = hits.clone();
    store.history_boundary = Some(Arc::new(move |point| {
        if point == boundary && seen.fetch_add(1, Ordering::Relaxed) == 0 {
            return Err(io::ErrorKind::StorageFull.into());
        }
        Ok(())
    }));
    hits
}

/// A roll that failed anywhere leaves no head behind: the same process then
/// reads what a new one would, which is the recovered roll where its record
/// is complete and a refusal before.
#[test]
fn a_roll_cut_at_any_point_leaves_no_kept_head() {
    for (index, boundary) in ROLL.into_iter().enumerate() {
        let (root, mut store) = sealed("history-roll-cut", 1);
        let tail = request(2, CONFIRMED);
        append(&store, &tail).unwrap();
        assert!(keeps(&store));
        let hits = cut(&mut store, boundary);
        assert!(store.journal_reserve(Some(&tail), SEGMENT).is_err());
        assert_eq!(hits.load(Ordering::Relaxed), 1, "{boundary}");
        assert!(!keeps(&store), "{boundary}");
        let recoverable = matches!(index, 9..=11 | 13..=17);
        let read = store.journal_read(false);
        assert_eq!(read.is_ok(), recoverable, "{boundary}");
        if recoverable {
            assert_eq!(read.unwrap().as_deref(), Some(&[][..]), "{boundary}");
            assert_eq!(held(&store), 6, "{boundary}");
            append(&store, &request(3, CONFIRMED)).unwrap();
        } else {
            assert!(append(&store, &request(3, CONFIRMED)).is_err());
        }
        drop(store);
        let next = root.store().unwrap().journal_read(false);
        assert_eq!(next.is_ok(), recoverable, "{boundary}");
        if recoverable {
            assert_eq!(next.unwrap(), Some(request(3, CONFIRMED)));
        }
    }
}

/// A name that appears during a roll is found by the roll itself.
#[test]
fn a_name_added_during_a_roll_refuses_it() {
    let (root, mut store) = sealed("history-roll-added", 1);
    let tail = request(2, CONFIRMED);
    append(&store, &tail).unwrap();
    let other = root.path("thermal-history/other");
    let added = other.clone();
    store.history_boundary = Some(Arc::new(move |point| {
        if point == "active:verified" {
            std::fs::write(&added, b"x").unwrap();
        }
        Ok(())
    }));
    assert!(store.journal_reserve(Some(&tail), SEGMENT).is_err());
    assert!(!keeps(&store));
    std::fs::remove_file(other).unwrap();
    assert_eq!(store.journal_read(false).unwrap().as_deref(), Some(&[][..]));
    assert_eq!(held(&store), 6);
}

/// A process that takes the owner writer the moment an orderly end frees it
/// meets no sealed file still held. The other order leaves it up to 36 to meet.
#[test]
fn an_orderly_end_closes_the_sealed_files_before_the_lock() {
    use std::os::windows::fs::OpenOptionsExt;
    let (root, store) = sealed("history-drop-order", 12);
    let exclusive = |path: &std::path::Path| {
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
    };
    // The last sealed is the last closed.
    let files = (1..=12)
        .rev()
        .flat_map(|n| KINDS.map(|kind| root.path(&file(kind, n))))
        .collect::<Vec<_>>();
    let lock = root.path("writer.lock");
    assert_eq!(held(&store), files.len());
    let waiting = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let next = scope.spawn(|| {
            assert!(exclusive(&lock).is_err());
            waiting.wait();
            let _lock = loop {
                match exclusive(&lock) {
                    Ok(lock) => break lock,
                    Err(error) => assert_eq!(error.raw_os_error(), Some(ERROR_SHARING_VIOLATION)),
                }
            };
            files.iter().filter(|path| exclusive(path).is_err()).count()
        });
        waiting.wait();
        drop(store);
        assert_eq!(next.join().unwrap(), 0);
    });
}

/// The same for a row: what reached the journal is found by reading it.
#[test]
fn a_row_cut_at_any_point_leaves_no_kept_head() {
    for (boundary, published) in [
        ("journal:created", false),
        ("journal:written", false),
        ("journal:flushed", false),
        ("journal:readback", false),
        ("journal:renamed", true),
        ("journal:verified", true),
    ] {
        let (_root, mut store) = sealed("history-row-cut", 1);
        let row = request(2, CONFIRMED);
        let hits = cut(&mut store, boundary);
        assert!(store.journal_replace(Some(&[]), &row).is_err());
        assert_eq!(hits.load(Ordering::Relaxed), 1, "{boundary}");
        assert!(!keeps(&store), "{boundary}");
        let expected = if published { row } else { vec![] };
        assert_eq!(store.journal_read(false).unwrap(), Some(expected.clone()));
        // A stage left behind refuses the next row, as it always did.
        let next = [&expected[..], &request(3, CONFIRMED)].concat();
        let appended = store.journal_replace(Some(&expected), &next);
        assert_eq!(appended.is_ok(), published, "{boundary}");
    }
}

/// The release read of an interrupted roll neither finishes it nor keeps a
/// head for the reads that may.
#[test]
fn a_release_read_of_an_interrupted_roll_refuses_and_publishes_nothing() {
    let (root, mut store) = sealed("history-release", 1);
    let tail = request(2, CONFIRMED);
    append(&store, &tail).unwrap();
    cut(&mut store, "roll:readback");
    assert!(store.journal_reserve(Some(&tail), SEGMENT).is_err());
    let journal = active(&root);
    for _ in 0..2 {
        assert!(store.journal_read_release(false).is_err());
        assert!(!keeps(&store));
        assert_eq!(active(&root), journal);
        assert!(!root.path(STAGING).exists());
    }
    assert_eq!(store.journal_read(false).unwrap().as_deref(), Some(&[][..]));
    assert_ne!(active(&root), journal);
    store.journal_read_release(false).unwrap();
}

/// A capacity refusal is decided before anything is written, so it leaves
/// the head, and the next row reads no sealed file again.
#[test]
fn a_capacity_refusal_keeps_the_head() {
    let (_root, store) = sealed("history-capacity", 1);
    let error = store.journal_reserve(Some(&[]), SEGMENT + 1).unwrap_err();
    assert!(history::known_capacity_refusal(&error));
    assert!(keeps(&store));
    assert!(store.journal_reserve(Some(b"other"), 1).is_err());
    assert!(!keeps(&store));
}

/// The journal is compared once more right before the rename, so a change
/// after the row's first read is not overwritten.
#[test]
fn a_journal_changed_while_a_row_is_staged_is_not_replaced() {
    let (root, mut store) = sealed("history-staged", 1);
    let journal = root.path(ACTIVE);
    let mut changed = active(&root);
    changed.extend(request(5, CONFIRMED));
    let (path, other) = (journal.clone(), changed.clone());
    store.history_boundary = Some(Arc::new(move |point| {
        if point == "journal:flushed" {
            std::fs::write(&path, &other)?;
        }
        Ok(())
    }));
    assert!(
        store
            .journal_replace(Some(&[]), &request(2, CONFIRMED))
            .is_err()
    );
    assert!(!keeps(&store));
    assert_eq!(std::fs::read(&journal).unwrap(), changed);
}
