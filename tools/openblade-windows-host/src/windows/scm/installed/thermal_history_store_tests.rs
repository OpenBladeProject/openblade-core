//! The kept head of the sealed history on real files: what a row reads, what
//! drops the head, and what still finds a sealed file that changed. A new
//! `Store` is a new process. Only the security verifier is injected.
use super::super::fixture::{OwnerRoot, Program};
use super::*;
use crate::installed::readiness::thermal_storage::{Files, Storage};
use std::sync::{
    Arc, Mutex,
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
    assert!(store.rolling.get().is_none());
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
        file("segment", 4),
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
    cuts(store, boundary, 1)
}
/// Fails `store` at `boundary`, the first `times` it gets there: the first of
/// them as a full disk, the others as an unreachable one.
fn cuts(store: &mut Store, boundary: &'static str, times: usize) -> Arc<AtomicUsize> {
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = hits.clone();
    store.history_boundary = Some(Arc::new(move |point| {
        if point == boundary {
            match seen.fetch_add(1, Ordering::Relaxed) {
                0 => return Err(io::ErrorKind::StorageFull.into()),
                n if n < times => return Err(io::ErrorKind::NotConnected.into()),
                _ => {}
            }
        }
        Ok(())
    }));
    hits
}

/// Every file of the journal and its history, by name.
fn files(root: &OwnerRoot) -> std::collections::BTreeMap<String, Vec<u8>> {
    let history = std::fs::read_dir(root.path("thermal-history")).unwrap();
    let sealed = history.map(|entry| {
        let name = entry.unwrap().file_name().into_string().unwrap();
        format!("thermal-history/{name}")
    });
    sealed
        .chain([ACTIVE, STAGING, PENDING].map(str::to_owned))
        .filter_map(|name| match std::fs::read(root.path(&name)) {
            Ok(bytes) => Some((name, bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => panic!("{name}: {error}"),
        })
        .collect()
}
/// The files of the second roll, in the order it writes them.
fn second_roll() -> [String; 4] {
    let [segment, checkpoint, roll] = KINDS.map(|kind| file(kind, 2));
    [segment, checkpoint, roll, STAGING.into()]
}
/// A process that sealed request 1, confirmed request 2 and failed at
/// `boundary` while it sealed that one too.
fn interrupted(tag: &str, boundary: &'static str) -> (OwnerRoot, Store) {
    let (root, mut store) = sealed(tag, 1);
    append(&store, &request(2, CONFIRMED)).unwrap();
    assert!(keeps(&store));
    let hits = cut(&mut store, boundary);
    let tail = request(2, CONFIRMED);
    assert!(store.journal_reserve(Some(&tail), SEGMENT).is_err());
    assert_eq!(hits.load(Ordering::Relaxed), 1, "{boundary}");
    assert!(!keeps(&store), "{boundary}");
    (root, store)
}
/// What the second roll leaves when nothing cuts it. Each test names a root of
/// its own, as they run beside each other.
fn rolled(tag: &str) -> std::collections::BTreeMap<String, Vec<u8>> {
    let (root, store) = sealed(tag, 2);
    drop(store);
    files(&root)
}

/// The process whose roll failed finishes it at its next read, wherever it
/// failed, and also where that read fails too. It ends as an uncut roll does:
/// every row once.
#[test]
fn the_process_that_rolled_finishes_its_roll_from_every_cut() {
    let whole = rolled("history-roll-cut-whole");
    for boundary in ROLL {
        let (root, store) = interrupted("history-roll-cut", boundary);
        assert_eq!(store.journal_read(false).unwrap().as_deref(), Some(&[][..]));
        assert!(store.rolling.get().is_none(), "{boundary}");
        assert_eq!(held(&store), 6, "{boundary}");
        append(&store, &request(3, CONFIRMED)).unwrap();
        drop(store);
        let next = root.store().unwrap();
        assert_eq!(
            next.journal_read(false).unwrap(),
            Some(request(3, CONFIRMED))
        );
        drop(next);
        std::fs::write(root.path(ACTIVE), &whole[ACTIVE]).unwrap();
        assert_eq!(files(&root), whole, "{boundary}");
    }
    for first in ["segment:created", "checkpoint:written", "active:created"] {
        for again in ROLL {
            let (root, mut store) = interrupted("history-roll-cut-again", first);
            let hits = cut(&mut store, again);
            let read = store.journal_read(false);
            let missed = hits.load(Ordering::Relaxed) == 0;
            assert_eq!(read.is_ok(), missed, "{first} {again}");
            assert_eq!(store.journal_read(false).unwrap().as_deref(), Some(&[][..]));
            drop(store);
            assert_eq!(files(&root), whole, "{first} {again}");
        }
    }
}

/// The next process holds no run of its own. Until the new journal has taken
/// its name it reads the old rows, whatever the roll left, and changes no
/// file, however often it is asked. It keeps no head either.
#[test]
fn a_process_without_a_run_reads_the_old_journal_beside_a_cut_roll() {
    for (index, boundary) in ROLL.into_iter().enumerate() {
        let (root, store) = interrupted("history-roll-observed", boundary);
        drop(store);
        let before = files(&root);
        let renamed = index >= 16;
        let tail = if renamed {
            vec![]
        } else {
            request(2, CONFIRMED)
        };
        let store = root.store().unwrap();
        assert_eq!(store.segments.get(), None);
        for _ in 0..2 {
            for read in [Store::journal_read, Store::journal_read_release] {
                assert_eq!(read(&store, false).unwrap(), Some(tail.clone()));
                assert_eq!(keeps(&store), renamed, "{boundary}");
                assert_eq!(store.segments.get(), Some(1 + u64::from(renamed)));
            }
        }
        if !renamed {
            assert!(store.journal_reserve(Some(&tail), 1).is_err());
            assert!(store.journal_reserve(Some(&tail), SEGMENT).is_err());
            assert!(append(&store, &request(3, CONFIRMED)).is_err());
            assert!(store.journal_tail(Instant::now()).is_err());
        }
        drop(store);
        assert_eq!(files(&root), before, "{boundary}");
    }
}

/// The last file may hold whatever a cut write leaves. Anything else that is
/// not the roll of this journal refuses both processes, and stays as it was.
#[test]
fn only_what_a_cut_of_this_roll_leaves_is_accepted() {
    let whole = rolled("history-roll-left-whole");
    let names = second_roll();
    // Before the rename, so every file is there and complete.
    let (root, store) = interrupted("history-roll-left", "active:readback");
    let complete = files(&root);
    let read = |own: &Store| {
        let outcome = own.journal_read(false).map(Option::unwrap);
        // Drops the head, which holds the sealed files open.
        own.kept.take();
        (outcome, files(&root))
    };
    let put = |left: &std::collections::BTreeMap<String, Vec<u8>>| {
        for name in files(&root).into_keys() {
            std::fs::remove_file(root.path(&name)).unwrap();
        }
        for (name, bytes) in left {
            std::fs::write(root.path(name), bytes).unwrap();
        }
    };
    let mut cases = Vec::new();
    for left in 1..=4 {
        let mut found = complete.clone();
        for name in &names[left..] {
            found.remove(name);
        }
        let last = &names[left - 1];
        let length = found[last].len();
        for bytes in [vec![], vec![0; length / 2], vec![0; length]] {
            let mut torn = found.clone();
            torn.insert(last.clone(), bytes);
            cases.push((format!("{last} torn"), torn, true));
        }
        let mut change = |case: String, name: &str, edit: &dyn Fn(&mut Vec<u8>)| {
            let mut changed = found.clone();
            edit(changed.entry(name.into()).or_default());
            cases.push((case, changed, false));
        };
        change(format!("{last} too long"), last, &|bytes| bytes.push(0));
        for name in &names[..left - 1] {
            change(format!("{last} after a changed {name}"), name, &|bytes| {
                bytes[0] ^= 1;
            });
        }
        // The stage of a row, and even an empty one, is never a roll's.
        change(format!("{last} beside a row"), PENDING, &|_| ());
        change(format!("{last} and another"), &file("segment", 3), &|_| ());
        // A step of request 3 that nobody settled: no roll seals it, and its
        // evidence stays where it is.
        change(format!("{last} over an open row"), ACTIVE, &|bytes| {
            bytes.extend(request(3, &[0, 1]));
        });
        if left > 1 {
            let mut missing = found.clone();
            missing.remove(&names[left - 2]);
            cases.push((format!("{last} alone"), missing, false));
        }
    }
    assert_eq!(cases.iter().filter(|(.., accepted)| *accepted).count(), 12);
    for (case, left, accepted) in &cases {
        put(left);
        store.rolling.set(Some(Change::Full));
        let (outcome, after) = read(&store);
        assert_eq!(outcome.ok(), accepted.then(Vec::new), "{case}");
        assert_eq!(&after, if *accepted { &whole } else { left }, "{case}");
        // The same files are no roll of this process once its own is done.
        put(left);
        store.rolling.set(None);
        assert!(read(&store).0.is_err(), "{case}");
        assert_eq!(&files(&root), left, "{case}");
    }
    drop(store);
    let store = root.store().unwrap();
    for (case, left, accepted) in &cases {
        put(left);
        let (outcome, after) = read(&store);
        let old = accepted.then(|| request(2, CONFIRMED));
        assert_eq!(outcome.ok(), old, "{case}");
        assert_eq!(&after, left, "{case}");
    }
}

/// A clean end leaves no roll, so files of one beside a retired run have no
/// origin, though each byte of them is right.
#[test]
fn a_cut_roll_beside_a_retired_run_is_refused() {
    let (root, mut store) = sealed("history-roll-retired", 1);
    append(&store, &request(2, CONFIRMED)).unwrap();
    store.retire_unhurried().unwrap();
    let segment = root.path(&file("segment", 2));
    std::fs::write(&segment, request(2, CONFIRMED)).unwrap();
    store.kept.take();
    let before = files(&root);
    assert!(store.journal_read(false).is_err());
    assert!(store.journal_read_release(false).is_err());
    drop(store);
    let store = root.store().unwrap();
    assert!(store.journal_read(false).is_err());
    assert!(store.journal_read_release(false).is_err());
    assert_eq!(files(&root), before);
    std::fs::remove_file(segment).unwrap();
    assert!(store.journal_read(false).is_ok());
}

/// A run whose retirement may have been published is not this process's to
/// write for, so it leaves its own cut roll as it is.
#[test]
fn a_run_that_may_have_ended_does_not_finish_its_roll() {
    let (root, mut store) = interrupted("history-roll-ending", "roll:written");
    let before = files(&root);
    let mut ending = store.last.clone().unwrap();
    ending.sequence += 1;
    ending.phase = Phase::Retiring;
    store.in_doubt = Some(ending);
    assert!(store.journal_read(false).is_err());
    assert!(store.journal_read_release(false).is_err());
    assert_eq!(files(&root), before);
    store.in_doubt = None;
    assert_eq!(store.journal_read(false).unwrap().as_deref(), Some(&[][..]));
    drop(store);
    assert_eq!(files(&root), rolled("history-roll-ending-whole"));
}

/// Preset request `id` of owner 7 through the Service's own `Storage`, as long
/// before its deadline as a request arrives.
fn prepare(storage: &Storage, id: u64) -> io::Result<()> {
    use openblade_domain::thermal_mutation::Progress;
    record(storage, id, Progress::Prepared)
}
fn record(
    storage: &Storage,
    id: u64,
    progress: openblade_domain::thermal_mutation::Progress,
) -> io::Result<()> {
    // A request has 6 s, which a debug build on a loaded host can outlast.
    record_by(storage, id, progress, std::time::Duration::from_secs(60))
}
fn record_by(
    storage: &Storage,
    id: u64,
    progress: openblade_domain::thermal_mutation::Progress,
    left: std::time::Duration,
) -> io::Result<()> {
    let destination = openblade_domain::thermal_mutation::Preset::from_wire(1).unwrap();
    storage.record(
        &format!("bbbbbbbb-cccc-dddd-eeee-{id:012}"),
        &"7".repeat(64),
        destination.into(),
        &history::digest(b"null"),
        &None,
        42,
        7,
        progress,
        tokio::time::Instant::now() + left,
    )
}
/// As many settled requests as fit, so that the next one has to roll.
fn full() -> Vec<u8> {
    let (mut rows, mut number) = (Vec::new(), 1);
    for steps in [CONFIRMED, &[0, 6]] {
        loop {
            let next = request(number, steps);
            if rows.len() + next.len() > SEGMENT {
                break;
            }
            rows.extend(next);
            number += 1;
        }
    }
    rows
}

/// A roll that fails in both tries of a request makes `Storage` give the journal
/// up, so nothing reads it again before the Stop. The Stop finishes the roll, retires
/// the run, and the next process may write.
#[test]
fn a_stop_finishes_the_roll_that_a_request_could_not() {
    let rows = full();
    for held in [false, true] {
        let root = OwnerRoot::new(&format!("history-roll-request-{held}"));
        let mut store = root.active('7');
        store.journal_replace(None, &rows).unwrap();
        // Another program opens the journal while the roll writes its files,
        // or a write fails in both tries.
        let holder: Arc<Mutex<Option<File>>> = Arc::default();
        let hits = if held {
            let hits = Arc::new(AtomicUsize::new(0));
            let (seen, slot, journal) = (hits.clone(), holder.clone(), root.path(ACTIVE));
            store.history_boundary = Some(Arc::new(move |point| {
                if point == "roll:readback" && seen.fetch_add(1, Ordering::Relaxed) == 0 {
                    *slot.lock().unwrap() = Some(File::open(&journal).unwrap());
                }
                Ok(())
            }));
            hits
        } else {
            cuts(&mut store, "checkpoint:written", 2)
        };
        let store = Arc::new(Mutex::new(store));
        let user = "S-1-5-21-111-222-333-1002";
        let storage = Storage::open(Box::new(tried(store.clone())), user).unwrap();
        let error = prepare(&storage, 1).unwrap_err();
        assert_eq!(hits.load(Ordering::Relaxed), if held { 1 } else { 2 });
        assert_eq!(
            error.raw_os_error(),
            held.then_some(ERROR_SHARING_VIOLATION)
        );
        assert!(prepare(&storage, 2).is_err());
        let mut own = store.lock().unwrap();
        assert!(own.may_finish_roll().is_some(), "a request finished it");
        assert_eq!(active(&root), rows);
        if held {
            // The other program outlasts one Stop, which says so.
            let time = std::time::Duration::from_millis(200);
            let started = Instant::now();
            let refused = own.retire_active(started + time).unwrap_err().to_string();
            assert!(started.elapsed() >= time, "it was tried once");
            assert!(
                refused.contains("ThermalHistory, as a roll of the journal was not finished: ")
                    && refused.ends_with("(os error 32)"),
                "{refused}"
            );
            assert_eq!(own.last.as_ref().unwrap().phase, Phase::Active);
        } else {
            // Or it has the journal open as the process stops.
            *holder.lock().unwrap() = Some(File::open(root.path(ACTIVE)).unwrap());
        }
        // It lets go while the Stop still has time.
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            holder.lock().unwrap().take();
        });
        own.retire_unhurried().unwrap();
        letting_go.join().unwrap();
        drop(own);
        drop(storage);
        drop(store);
        let left = files(&root);
        assert_eq!(left[&file("segment", 1)], rows, "{held}");
        assert_eq!(left.len(), 4, "{held}");
        let mut next = root.store().unwrap();
        assert_eq!(next.last.as_ref().unwrap().phase, Phase::Retired);
        assert_eq!(next.journal_read(false).unwrap(), Some(vec![]));
        let undrained = crate::native_package::Undrained::of(&[]);
        assert!(continuity::clean_end(&undrained, &mut next).is_ok());
    }
}

/// The Service's files over a store, with what happens between the two tries of
/// a reservation.
struct Tried {
    files: super::cost_tests::Journal,
    first: Mutex<Option<io::Error>>,
    second: Mutex<Option<io::Error>>,
    between: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// When the first try failed, and when each second one began.
    times: Arc<Mutex<Vec<Instant>>>,
}
impl Files for Tried {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        self.files.read(name)
    }
    fn reserve(&self, expected: Option<&[u8]>, needed: usize) -> io::Result<Option<Vec<u8>>> {
        let first = self.first.lock().unwrap().take();
        let tried = first.map_or_else(|| self.files.reserve(expected, needed), Err);
        if tried.is_err() {
            *self.times.lock().unwrap() = vec![Instant::now()];
        }
        tried
    }
    fn reserve_again(
        &self,
        expected: Option<&[u8]>,
        needed: usize,
        until: Instant,
    ) -> io::Result<Option<Vec<u8>>> {
        self.times.lock().unwrap().push(Instant::now());
        if let Some(between) = self.between.lock().unwrap().take() {
            between();
        }
        // The Stop that waits for this has 2 s for its whole drain.
        assert!(until <= Instant::now() + std::time::Duration::from_millis(500));
        let second = self.second.lock().unwrap().take();
        // A debug build on a loaded host is slower than a request may be, and
        // can stall here too. A request that had no time left still has none.
        let failed = self.times.lock().unwrap()[0];
        let whole = until >= failed + std::time::Duration::from_millis(500);
        let until = until + std::time::Duration::from_secs(if whole { 60 } else { 0 });
        second
            .map_or_else(|| self.files.reserve_again(expected, needed, until), Err)
            .inspect_err(|error| eprintln!("second try: {error:?}"))
    }
    fn replace(&self, name: &str, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        self.files.replace(name, expected, bytes)
    }
}
fn tried(store: Arc<Mutex<Store>>) -> Tried {
    Tried {
        files: super::cost_tests::Journal(store),
        first: Mutex::default(),
        second: Mutex::default(),
        between: Mutex::default(),
        times: Arc::default(),
    }
}
const USER: &str = "S-1-5-21-111-222-333-1002";

/// A roll that a write failed once, anywhere in it, costs its request nothing:
/// the request finishes it as an uncut one ends, and the next one works too.
#[test]
fn a_request_goes_on_after_a_roll_that_failed_once() {
    use openblade_domain::thermal_mutation::Progress;
    let rows = full();
    let mut whole = None;
    for boundary in std::iter::once("").chain(ROLL) {
        let root = OwnerRoot::new("history-roll-again");
        let mut store = root.active('7');
        store.journal_replace(None, &rows).unwrap();
        let hits = cut(&mut store, boundary);
        let files_ = tried(Arc::new(Mutex::new(store)));
        let times = files_.times.clone();
        let storage = Storage::open(Box::new(files_), USER).unwrap();
        prepare(&storage, 1).unwrap();
        let failed = usize::from(!boundary.is_empty());
        assert!(hits.load(Ordering::Relaxed) >= failed, "{boundary}");
        assert_eq!(times.lock().unwrap().len(), failed * 2, "{boundary}");
        record(&storage, 1, Progress::KnownNotSubmitted).unwrap();
        prepare(&storage, 2).unwrap();
        drop(storage);
        let left = files(&root);
        assert_eq!(left[&file("segment", 1)], rows, "{boundary}");
        assert_eq!(
            &left,
            whole.get_or_insert_with(|| left.clone()),
            "{boundary}"
        );
    }
}

/// Another program that holds the journal for a moment, before a request reads
/// it or while its roll runs, costs the request nothing. One that keeps it
/// fails the request with its own error, and the store as before.
#[test]
fn a_request_waits_for_another_program_once() {
    let (rows, settled) = (full(), request(1, CONFIRMED));
    for (rolls, lets_go) in [(false, true), (true, true), (true, false)] {
        let root = OwnerRoot::new("history-reserve-held");
        let mut store = root.active('7');
        let holder: Arc<Mutex<Option<File>>> = Arc::default();
        let (slot, journal) = (holder.clone(), root.path(ACTIVE));
        let hold = move || *slot.lock().unwrap() = Some(File::open(&journal).unwrap());
        store
            .journal_replace(None, if rolls { &rows } else { &settled })
            .unwrap();
        let held = Arc::new(AtomicUsize::new(0));
        if rolls {
            let (seen, hold) = (held.clone(), hold.clone());
            store.history_boundary = Some(Arc::new(move |point| {
                if point == "roll:readback" && seen.fetch_add(1, Ordering::Relaxed) == 0 {
                    hold();
                }
                Ok(())
            }));
        }
        let files_ = tried(Arc::new(Mutex::new(store)));
        let (times, slot) = (files_.times.clone(), holder.clone());
        *files_.between.lock().unwrap() = Some(Box::new(move || {
            if lets_go {
                slot.lock().unwrap().take();
            }
        }));
        let storage = Storage::open(Box::new(files_), USER).unwrap();
        if !rolls {
            hold();
        }
        let first = prepare(&storage, 1);
        let tries = times.lock().unwrap().clone();
        assert_eq!(tries.len(), 2);
        assert!(tries[1] - tries[0] >= crate::sealed_files::HELD_RETRY);
        if lets_go {
            first.unwrap();
            assert_eq!(root.path(&file("segment", 1)).exists(), rolls);
        } else {
            let error = first.unwrap_err();
            assert_eq!(error.raw_os_error(), Some(ERROR_SHARING_VIOLATION));
            holder.lock().unwrap().take();
            assert!(prepare(&storage, 2).is_err());
            assert_eq!(times.lock().unwrap().len(), 2, "tried after it gave up");
            assert_eq!(active(&root), rows);
        }
    }
}

/// What the second try cannot settle ends the request with the failure it had
/// first. A refusal for capacity is known in either try, and only it leaves
/// the store usable. Neither it nor lost custody is tried again.
#[test]
fn a_reservation_that_fails_twice_ends_as_its_first_try() {
    use crate::installed::readiness::thermal_mutation::{fatal_admission, is_fatal_admission};
    use openblade_domain::thermal_mutation::Progress;
    let capacity = crate::thermal_history::capacity_refusal;
    let known = crate::thermal_history::known_capacity_refusal;
    let mut roots = 0;
    let mut open_with = |first, second, left| {
        roots += 1;
        let root = OwnerRoot::new(&format!("history-reserve-twice-{roots}"));
        let files_ = tried(Arc::new(Mutex::new(root.active('7'))));
        *files_.first.lock().unwrap() = Some(first);
        *files_.second.lock().unwrap() = second;
        let times = files_.times.clone();
        let storage = Storage::open(Box::new(files_), USER).unwrap();
        let error = record_by(&storage, 1, Progress::Prepared, left).unwrap_err();
        let tries = times.lock().unwrap().len();
        (root, storage, error, tries)
    };
    // The second try would work, but the request's time is over.
    let (_root, storage, error, tries) = open_with(
        io::ErrorKind::StorageFull.into(),
        None,
        std::time::Duration::ZERO,
    );
    assert_eq!((error.kind(), tries), (io::ErrorKind::StorageFull, 2));
    assert!(storage.pending() && prepare(&storage, 2).is_err());

    let mut open = |first, second| open_with(first, second, std::time::Duration::from_secs(60));
    let (_root, storage, error, tries) = open(
        io::ErrorKind::StorageFull.into(),
        Some(io::ErrorKind::NotConnected.into()),
    );
    assert_eq!((error.kind(), tries), (io::ErrorKind::StorageFull, 2));
    assert!(storage.pending() && prepare(&storage, 2).is_err());

    let (_root, storage, error, tries) = open(capacity(), None);
    assert!(known(&error) && tries == 1);
    prepare(&storage, 2).unwrap();
    record(&storage, 2, Progress::KnownNotSubmitted).unwrap();

    let (_root, storage, error, tries) = open(io::ErrorKind::StorageFull.into(), Some(capacity()));
    assert!(known(&error) && tries == 2);
    prepare(&storage, 2).unwrap();

    let (_root, storage, error, tries) = open(fatal_admission("lost"), None);
    assert!(is_fatal_admission(&error) && tries == 1);
    assert!(prepare(&storage, 2).is_err());

    let (_root, storage, error, tries) = open(
        io::ErrorKind::StorageFull.into(),
        Some(fatal_admission("lost")),
    );
    assert!(is_fatal_admission(&error) && tries == 2);
    assert!(prepare(&storage, 2).is_err());
}

/// The second try begins only when the last authentication of the history
/// would still fit, and it finishes only this process's roll of the very rows
/// that the request saw.
#[test]
fn a_second_try_keeps_to_its_time_and_to_its_own_roll() {
    let time = std::time::Duration::from_secs(60);
    let later = || Instant::now() + time;
    let interrupted = |tag, boundary| {
        let (root, mut store) = sealed(tag, 1);
        assert!(store.authenticated.get() > std::time::Duration::ZERO);
        let tail = request(2, CONFIRMED);
        append(&store, &tail).unwrap();
        cut(&mut store, boundary);
        assert!(store.journal_reserve(Some(&tail), SEGMENT).is_err());
        (root, store, tail)
    };
    let (root, store, tail) = interrupted("history-again-time", "segment:created");
    let before = files(&root);
    let again = |until| store.journal_reserve_again(Some(&tail), SEGMENT, until);
    assert!(again(Instant::now()).is_err());
    let took = store.authenticated.replace(time * 2);
    assert!(again(later()).is_err());
    assert_eq!(store.authenticated.get(), time * 2, "it read the history");
    store.authenticated.set(took);

    // The roll is another process's as soon as this one did not begin it.
    store.rolling.set(None);
    assert!(again(later()).is_err());
    store.rolling.set(Some(Change::Full));
    assert_eq!(files(&root), before);
    assert_eq!(again(later()).unwrap(), Some(vec![]));
    drop(store);
    assert_eq!(files(&root), rolled("history-again-whole"));

    // Another program wrote the journal between the tries. The leftover holds
    // no row yet, so only the request's own rows can tell.
    let (root, store, tail) = interrupted("history-again-rows", "segment:created");
    let changed = [active(&root), request(3, CONFIRMED)].concat();
    std::fs::write(root.path(ACTIVE), &changed).unwrap();
    let before = files(&root);
    let again = store.journal_reserve_again(Some(&tail), SEGMENT, later());
    assert!(again.is_err());
    assert_eq!(files(&root), before);

    // Nor does it take rows that this process did not seal for a new journal.
    let (root, store, tail) = interrupted("history-again-renamed", "active:renamed");
    let changed = [active(&root), request(3, CONFIRMED)].concat();
    std::fs::write(root.path(ACTIVE), &changed).unwrap();
    let again = store.journal_reserve_again(Some(&tail), SEGMENT, later());
    assert!(again.is_err());
    assert_eq!(active(&root), changed);
}

/// The files of an older state of the journal, or none at all, hold no rows
/// after their last segment either. The second try takes neither for the new
/// journal: the request's rows would be nowhere.
#[test]
fn a_second_try_takes_no_older_journal_for_a_new_one() {
    for gone in [false, true] {
        let (root, mut store) = sealed(&format!("history-again-older-{gone}"), 1);
        drop(store.kept.take());
        let old = files(&root);
        let tail = request(2, CONFIRMED);
        append(&store, &tail).unwrap();
        cut(&mut store, "segment:created");
        assert!(store.journal_reserve(Some(&tail), SEGMENT).is_err());
        for name in files(&root).keys() {
            std::fs::remove_file(root.path(name)).unwrap();
        }
        for (name, bytes) in old.iter().filter(|_| !gone) {
            std::fs::write(root.path(name), bytes).unwrap();
        }
        let before = files(&root);
        let later = Instant::now() + std::time::Duration::from_secs(60);
        let again = store.journal_reserve_again(Some(&tail), SEGMENT, later);
        assert!(again.is_err(), "{gone} {again:?}");
        assert!(!keeps(&store));
        assert_eq!(files(&root), before);
    }
}

/// Once the new journal has its name, no deadline makes the roll fail: neither
/// the one of a request's second try nor the one of a Stop.
#[test]
fn a_roll_that_renamed_its_journal_in_time_is_not_late() {
    use std::time::Duration;
    let whole = rolled("history-roll-late-whole");
    for stop in [false, true] {
        let (root, mut store) = sealed(&format!("history-roll-late-{stop}"), 1);
        let tail = request(2, CONFIRMED);
        append(&store, &tail).unwrap();
        cut(&mut store, "segment:created");
        assert!(store.journal_reserve(Some(&tail), SEGMENT).is_err());
        let until = Instant::now() + Duration::from_secs(3);
        let renamed = Arc::new(AtomicUsize::new(0));
        let seen = renamed.clone();
        store.history_boundary = Some(Arc::new(move |point| {
            if point == "active:renamed" {
                seen.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(until.saturating_duration_since(Instant::now()));
            }
            Ok(())
        }));
        if stop {
            store.finish_roll(until).unwrap();
        } else {
            let again = store.journal_reserve_again(Some(&tail), SEGMENT, until);
            assert_eq!(again.unwrap(), Some(vec![]));
        }
        assert_eq!(renamed.load(Ordering::Relaxed), 1);
        assert!(Instant::now() >= until && store.rolling.get().is_none());
        drop(store);
        assert_eq!(files(&root), whole, "{stop}");
    }
}

/// A holder of the new journal's stage that answers late costs the roll of a
/// request, and one that has to end earlier, no more than their own time. The
/// old journal stays, and the roll can still be finished.
#[test]
fn a_held_stage_ends_the_roll_in_its_time() {
    use crate::windows_protected_path::oplock_tests::Oplock;
    use std::time::Duration;
    let whole = rolled("history-roll-stage-whole");
    for again in [false, true] {
        let tag = format!("history-roll-stage-{again}");
        let (root, mut store) = sealed(&tag, 1);
        let tail = request(2, CONFIRMED);
        append(&store, &tail).unwrap();
        if again {
            cut(&mut store, "segment:created");
            assert!(store.journal_reserve(Some(&tail), SEGMENT).is_err());
        }
        let holder: Arc<Mutex<Option<std::thread::JoinHandle<()>>>> = Arc::default();
        let (hold, stage) = (holder.clone(), root.path(STAGING));
        store.history_boundary = Some(Arc::new(move |point| {
            let mut hold = hold.lock().unwrap();
            if point == "active:readback" && hold.is_none() {
                let (stage, (taken, wait)) = (stage.clone(), std::sync::mpsc::channel());
                // Later than either bound, and before the one of `held_file`.
                *hold = Some(std::thread::spawn(move || {
                    let late = Duration::from_millis(900);
                    let held = Oplock::attributes(&stage).acknowledging_after(late);
                    taken.send(()).unwrap();
                    drop(held);
                }));
                wait.recv().unwrap();
            }
            Ok(())
        }));
        let journal = active(&root);
        let refused = if again {
            let until = Instant::now() + Duration::from_millis(500);
            store.journal_reserve_again(Some(&tail), SEGMENT, until)
        } else {
            store.journal_reserve(Some(&tail), SEGMENT)
        };
        let error = refused.unwrap_err();
        assert!(crate::held_file::changed_nothing(&error), "{error:?}");
        if let Some(holder) = holder.lock().unwrap().take() {
            holder.join().unwrap();
        }
        assert_eq!(active(&root), journal);
        store.history_boundary = None;
        let until = Instant::now() + Duration::from_secs(60);
        let rest = store.journal_reserve_again(Some(&tail), SEGMENT, until);
        assert_eq!(rest.unwrap(), Some(vec![]));
        drop(store);
        assert_eq!(files(&root), whole, "{again}");
    }
}

/// A Stop that cannot finish the roll leaves the run open, names the cause,
/// and does not wait: the fault is no other program's.
#[test]
fn a_stop_that_cannot_finish_its_roll_names_the_cause() {
    let time = std::time::Duration::from_secs(60);
    for (again, cause) in [
        ("checkpoint:written", "no storage space"),
        ("active:readback", "no storage space"),
        ("", "the time for changing these records is over"),
    ] {
        let (root, mut store) = interrupted("history-roll-stop", "segment:written");
        let before = files(&root);
        cut(&mut store, again);
        let started = Instant::now();
        let until = if again.is_empty() {
            started
        } else {
            started + time
        };
        let refused = store.retire_active(until).unwrap_err().to_string();
        let why = "ThermalHistory, as a roll of the journal was not finished: ";
        assert!(refused.ends_with(&format!("{why}{cause}")), "{refused}");
        assert!(started.elapsed() < time / 2, "{again}: it was tried again");
        assert_eq!(files(&root) == before, again.is_empty(), "{again}");
        assert_eq!(active(&root), before[ACTIVE], "{again}");
        assert_eq!(store.last.as_ref().unwrap().phase, Phase::Active);
        // Nothing is lost for a later try.
        store.retire_unhurried().unwrap();
        drop(store);
        let whole = rolled("history-roll-stop-whole");
        assert_eq!(files(&root), whole, "{again}");
    }
}

/// A run that failed no roll pays for none at its Stop: the sealed files stay
/// as they were authenticated, and none is opened.
#[test]
fn a_stop_without_a_failed_roll_reads_no_sealed_file() {
    let (_root, mut store) = sealed("history-roll-none", 2);
    // The next read would have to open them all again.
    store.kept.take();
    store.retire_unhurried().unwrap();
    assert!(!keeps(&store));
}

/// The time of a Stop bounds each file: what is begun ends, and nothing
/// follows it.
#[test]
fn a_stop_begins_no_file_of_a_roll_after_its_time() {
    use std::{sync::atomic::AtomicBool, time::Duration};
    let time = Duration::from_millis(500);
    // Until the segment is written again.
    let (root, mut store) = interrupted("history-roll-late-write", "segment:created");
    let until = Instant::now() + time;
    store.history_boundary = Some(Arc::new(move |point| {
        if point == "segment:readback" {
            std::thread::sleep(until.saturating_duration_since(Instant::now()));
        }
        Ok(())
    }));
    let late = store.finish_roll(until).unwrap_err();
    assert_eq!(late.kind(), io::ErrorKind::TimedOut);
    let left = files(&root);
    assert_eq!(left[&file("segment", 2)], request(2, CONFIRMED));
    assert!(!left.contains_key(&file("checkpoint", 2)));
    assert!(!left.contains_key(STAGING));
    // Until the first file of a history is read.
    let (_root, mut store) = interrupted("history-roll-late-read", "segment:created");
    let armed = Arc::new(AtomicBool::new(false));
    let opened = Arc::new(AtomicUsize::new(0));
    let (on, seen, until) = (armed.clone(), opened.clone(), Instant::now() + time);
    store.verifier = Some(Arc::new(move |_| {
        if on.load(Ordering::Relaxed) {
            std::thread::sleep(until.saturating_duration_since(Instant::now()));
            seen.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }));
    armed.store(true, Ordering::Relaxed);
    let late = store.finish_roll(until).unwrap_err();
    assert_eq!(late.kind(), io::ErrorKind::TimedOut);
    // One read proves the root, the lock, the last record and its own file.
    assert_eq!(opened.load(Ordering::Relaxed), 4);
}

/// The head this process keeps is the roll it computed, and nothing reads the
/// sealed files again. So each file stays held through the one handle that
/// created it, until the new journal has its name and as long as the process
/// keeps the head.
#[test]
fn a_roll_opens_each_of_its_files_once_and_keeps_it() {
    let (root, mut store) = sealed("history-roll-kept", 1);
    let tail = request(2, CONFIRMED);
    append(&store, &tail).unwrap();
    let opened: Arc<Mutex<std::collections::BTreeMap<String, usize>>> = Arc::default();
    let seen = opened.clone();
    store.verifier = Some(Arc::new(move |file| {
        let path = String::from_utf16(&paths::final_path(file)?).unwrap();
        let name = path.rsplit('\\').next().unwrap().to_owned();
        *seen.lock().unwrap().entry(name).or_default() += 1;
        Ok(())
    }));
    let points = Arc::new(AtomicUsize::new(0));
    let (count, roll) = (points.clone(), second_roll().map(|name| root.path(&name)));
    let blocked = move |stage: &str| {
        for path in &roll {
            match File::open(path) {
                Ok(_) => return false,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    assert_eq!(
                        error.raw_os_error(),
                        Some(ERROR_SHARING_VIOLATION),
                        "{stage}"
                    );
                }
            }
        }
        true
    };
    let during = blocked.clone();
    store.history_boundary = Some(Arc::new(move |point| {
        count.fetch_add(1, Ordering::Relaxed);
        assert!(during(point), "{point}");
        Ok(())
    }));
    store.journal_reserve(Some(&tail), SEGMENT).unwrap();
    assert_eq!(points.load(Ordering::Relaxed), ROLL.len());
    assert!(blocked("afterwards"));
    for name in second_roll() {
        let name = name.rsplit('/').next().unwrap().to_owned();
        assert_eq!(opened.lock().unwrap()[&name], 1, "{name}");
    }
}

/// Neither before the new journal is staged nor after that does a roll replace
/// a journal other than the one it sealed.
#[test]
fn a_journal_changed_while_a_roll_replaces_it_is_not_replaced() {
    for (boundary, staged) in [("roll:readback", false), ("active:readback", true)] {
        let (root, mut store) = sealed("history-roll-changed", 1);
        let tail = request(2, CONFIRMED);
        append(&store, &tail).unwrap();
        let changed = [active(&root), request(3, CONFIRMED)].concat();
        let (journal, bytes) = (root.path(ACTIVE), changed.clone());
        store.history_boundary = Some(Arc::new(move |point| {
            if point == boundary {
                std::fs::write(&journal, &bytes)?;
            }
            Ok(())
        }));
        assert!(store.journal_reserve(Some(&tail), SEGMENT).is_err());
        assert_eq!(active(&root), changed, "{boundary}");
        assert_eq!(files(&root).contains_key(STAGING), staged, "{boundary}");
    }
}

/// A scanner that opens every new file as soon as it can meets each file of
/// the roll held from its creation on, so it cannot fail the roll.
#[test]
fn another_program_cannot_open_a_file_between_its_creation_and_its_readback() {
    let (root, store) = sealed("history-roll-raced", 0);
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        for name in ["segment", "checkpoint", "roll", STAGING] {
            let (root, done) = (&root, &done);
            scope.spawn(move || {
                let path = |n| match name {
                    STAGING => root.path(STAGING),
                    kind => root.path(&file(kind, n)),
                };
                let mut n = 1;
                while !done.load(Ordering::Relaxed) {
                    match std::fs::File::open(path(n)) {
                        Ok(_) => panic!("{name} {n} was open to another program"),
                        // Held: the next file is the one still to come.
                        Err(error) => {
                            n += u64::from(error.raw_os_error() == Some(ERROR_SHARING_VIOLATION));
                        }
                    }
                }
            });
        }
        let rolled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for number in 1..=40 {
                seal(&store, number);
            }
        }));
        done.store(true, Ordering::Relaxed);
        rolled.unwrap();
    });
    assert_eq!(store.segments.get(), Some(40));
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

/// Another program that opens the journal for a moment delays a row.
#[test]
fn a_row_waits_for_a_program_that_has_the_journal_open() {
    let root = OwnerRoot::new("history-row-held");
    let mut store = root.active('7');
    store.journal_replace(None, &request(1, CONFIRMED)).unwrap();
    let (program, path) = (Program::default(), root.path(ACTIVE));
    let holder = program.clone();
    let tries = store.before_each_try(move |number| {
        match number {
            1 => holder.opens(&path),
            _ => holder.closes(),
        }
        Ok(())
    });
    append(&store, &request(2, CONFIRMED)).unwrap();
    assert_eq!(tries.load(Ordering::Relaxed), 2);
    let rows = [request(1, CONFIRMED), request(2, CONFIRMED)].concat();
    assert_eq!(active(&root), rows);
    assert!(!root.path(PENDING).exists() && keeps(&store));
}

/// It may also open the journal before the row has a stage, or as soon as the
/// new one has its name. Neither leaves a doubt.
#[test]
fn a_row_waits_for_a_program_before_and_after_its_rename() {
    let root = OwnerRoot::new("history-row-around");
    let mut store = root.active('7');
    let (first, second, third) = (
        request(1, CONFIRMED),
        request(2, CONFIRMED),
        request(3, CONFIRMED),
    );
    store.journal_replace(None, &first).unwrap();
    let (rows, program) = ([first.clone(), second].concat(), Program::default());
    program.opens(&root.path(ACTIVE));
    let refused = store
        .journal_replace_while(&|| false, Some(&first), &rows)
        .unwrap_err();
    assert!(certainly_not_stored(&refused), "{refused:?}");
    assert!(!root.path(PENDING).exists());
    let lets_go = || {
        program.closes();
        true
    };
    store
        .journal_replace_while(&lets_go, Some(&first), &rows)
        .unwrap();
    assert_eq!(active(&root), rows);

    let looks = Arc::new(AtomicUsize::new(0));
    let (holder, path, seen) = (program.clone(), root.path(ACTIVE), looks.clone());
    store.history_boundary = Some(Arc::new(move |point| {
        if point == "journal:looking" && seen.fetch_add(1, Ordering::Relaxed) == 0 {
            holder.opens_alone(&path);
        }
        Ok(())
    }));
    let all = [rows.clone(), third].concat();
    store
        .journal_replace_while(&lets_go, Some(&rows), &all)
        .unwrap();
    assert_eq!(looks.load(Ordering::Relaxed), 2);
    assert_eq!(active(&root), all);
    assert!(keeps(&store));
}

/// One that keeps it open costs the row and nothing else: the Service's own
/// store takes the next one, and the next process finds no doubt.
#[test]
fn a_row_that_was_not_stored_leaves_the_store_and_the_next_start_usable() {
    use openblade_domain::thermal_mutation::Progress;
    let root = OwnerRoot::new("history-row-late");
    let mut store = root.active('7');
    let before = request(1, CONFIRMED);
    store.journal_replace(None, &before).unwrap();
    let (program, path) = (Program::default(), root.path(ACTIVE));
    let holder = program.clone();
    let tries = store.before_each_try(move |number| {
        if number == 1 {
            holder.opens(&path);
        }
        Ok(())
    });
    let store = Arc::new(Mutex::new(store));
    let storage = Storage::open(Box::new(tried(store.clone())), USER).unwrap();
    let error = prepare(&storage, 1).unwrap_err();
    assert!(certainly_not_stored(&error), "{error:?}");
    assert!(tries.load(Ordering::Relaxed) > 1);
    assert_eq!(active(&root), before);
    assert!(!root.path(PENDING).exists());
    assert!(!storage.pending());
    program.closes();
    prepare(&storage, 2).unwrap();
    record(&storage, 2, Progress::KnownNotSubmitted).unwrap();
    drop(storage);
    store.lock().unwrap().retire_unhurried().unwrap();
    drop(store);
    let mut next = root.store().unwrap();
    let undrained = crate::native_package::Undrained::of(&[]);
    assert!(continuity::clean_end(&undrained, &mut next).is_ok());
}

/// A Stop or a suspend goes on at once: its row is tried once, and no stage is
/// left. For a holder of the stage, which already cost it a second, it does not
/// wait again, so that stage stays.
#[test]
fn a_cleanup_row_never_waits_twice() {
    let rows = request(2, CONFIRMED);
    for held in [ACTIVE, PENDING] {
        let (root, mut store) = sealed("history-row-cleanup", 1);
        let before = active(&root);
        let (program, path) = (Program::default(), root.path(held));
        let holder = program.clone();
        let points = Arc::new(Mutex::new(Vec::new()));
        let seen = points.clone();
        store.history_boundary = Some(Arc::new(move |point| {
            seen.lock().unwrap().push(point.to_owned());
            if point != "journal:replacing" {
                return Ok(());
            }
            if held == ACTIVE {
                holder.opens(&path);
            } else {
                holder.holds(&path);
            }
            Ok(())
        }));
        let error = store
            .journal_replace_while(&|| false, Some(&[]), &rows)
            .unwrap_err();
        let ended = points.lock().unwrap().split_off(4);
        let expected: &[_] = if held == ACTIVE {
            &["journal:replacing", "journal:withdrawing"]
        } else {
            &["journal:replacing"]
        };
        assert_eq!(ended, expected);
        assert_eq!(certainly_not_stored(&error), held == ACTIVE, "{error:?}");
        assert_eq!(root.path(PENDING).exists(), held == PENDING);
        assert_eq!(active(&root), before);
        program.closes();
    }
}

/// A rename that may have happened is not repeated, and its stage is kept.
#[test]
fn a_rename_of_unknown_outcome_is_tried_once_and_leaves_its_stage() {
    let root = OwnerRoot::new("history-row-unknown");
    let mut store = root.active('7');
    let before = request(1, CONFIRMED);
    store.journal_replace(None, &before).unwrap();
    let tries = store.before_each_try(|_| Err(io::ErrorKind::TimedOut.into()));
    let error = append(&store, &request(2, CONFIRMED)).unwrap_err();
    assert!(!certainly_not_stored(&error), "{error:?}");
    assert_eq!(tries.load(Ordering::Relaxed), 1);
    assert_eq!(active(&root), before);
    assert_eq!(
        std::fs::read(root.path(PENDING)).unwrap(),
        [before, request(2, CONFIRMED)].concat()
    );
    assert!(append(&store, &request(3, CONFIRMED)).is_err());
}

/// A journal that somebody changed while the row waited, or while its stage
/// was about to go, proves nothing: the row is not published and its stage
/// stays.
#[test]
fn a_journal_changed_while_a_row_waits_keeps_the_stage() {
    for changed_at in ["journal:replacing", "journal:withdrawing"] {
        let (root, mut store) = sealed("history-row-changed", 1);
        let (program, path) = (Program::default(), root.path(ACTIVE));
        let other = request(5, CONFIRMED);
        let (holder, rows) = (program.clone(), other.clone());
        let tries = Arc::new(AtomicUsize::new(0));
        let seen = tries.clone();
        store.history_boundary = Some(Arc::new(move |point| {
            let number = match point {
                "journal:replacing" => seen.fetch_add(1, Ordering::AcqRel) + 1,
                _ => 2,
            };
            if number == 1 {
                holder.opens(&path);
            } else if number == 2 && point == changed_at {
                std::fs::write(&path, &rows)?;
                holder.closes();
            }
            Ok(())
        }));
        let error = append(&store, &request(2, CONFIRMED)).unwrap_err();
        assert!(!certainly_not_stored(&error), "{changed_at}: {error:?}");
        assert_eq!(
            tries.load(Ordering::Relaxed) == 2,
            changed_at == "journal:replacing"
        );
        assert_eq!(active(&root), other, "{changed_at}");
        assert!(root.path(PENDING).exists(), "{changed_at}");
    }
}

/// The rows of a vector that a full roll seals over a live charge.
#[cfg(feature = "service-temporary-charge-v1")]
fn live_charge() -> Vec<u8> {
    let v: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/data/thermal-history-v2.json"
    ))
    .unwrap();
    let mut cases = v["full"].as_array().unwrap().iter();
    let case = cases.find(|case| case["name"] == "a live charge").unwrap();
    let journal = case["before"][ACTIVE].as_array().unwrap();
    let mut bytes = journal[0].as_str().unwrap().as_bytes().to_vec();
    for name in &journal[1..] {
        bytes.extend(v["rows"][name.as_str().unwrap()].as_str().unwrap().bytes());
        bytes.push(b'\n');
    }
    bytes
}
#[cfg(feature = "service-temporary-charge-v1")]
fn charging(tag: &str) -> (OwnerRoot, Store) {
    let root = OwnerRoot::new(tag);
    let mut store = root.active('7');
    store.battery_producer_fixture = Some(Arc::new(|_, _| Ok(())));
    (root, store)
}
/// A full roll over a live charge that failed once is finished as a full one from
/// every cut. A segment that is still short is a split roll's as well, and the
/// second try used to finish it as one: a v2 record that nothing may write yet, a
/// tail with rows, and the journal given up until the Service ended. A later
/// process and an export read the old journal beside each cut and change nothing.
#[cfg(feature = "service-temporary-charge-v1")]
#[test]
fn a_full_roll_over_a_live_charge_is_finished_as_one_from_every_cut() {
    let rows = live_charge();
    let begun = |tag: &str| {
        let (root, store) = charging(tag);
        store.journal_replace(None, &rows).unwrap();
        (root, store)
    };
    let (root, store) = begun("history-charge-whole");
    let reserved = store.journal_reserve(Some(&rows), SEGMENT).unwrap();
    assert_eq!(reserved, Some(vec![]));
    drop(store);
    let whole = files(&root);
    assert!(
        !whole
            .values()
            .any(|bytes| bytes.starts_with(b"OpenBlade.ThermalRoll.v2"))
    );
    for boundary in ROLL {
        for finish in ["again", "read", "stop", "later"] {
            let (root, mut store) = begun("history-charge-cut");
            cut(&mut store, boundary);
            assert!(store.journal_reserve(Some(&rows), SEGMENT).is_err());
            let until = Instant::now() + Duration::from_secs(60);
            match finish {
                "again" => {
                    let again = store.journal_reserve_again(Some(&rows), SEGMENT, until);
                    assert_eq!(again.unwrap(), Some(vec![]), "{boundary}");
                }
                "read" => assert_eq!(store.journal_read(false).unwrap(), Some(vec![])),
                "stop" => store.finish_roll(until).unwrap(),
                _ => {
                    let left = files(&root);
                    drop(store);
                    let mut later = root.store().unwrap();
                    later.battery_producer_fixture = Some(Arc::new(|_, _| Ok(())));
                    let read = later.journal_read(false).unwrap();
                    // Once the new journal has its name, the roll is done.
                    if boundary == "active:renamed" || boundary == "active:verified" {
                        assert_eq!((read, &left), (Some(vec![]), &whole), "{boundary}");
                        continue;
                    }
                    assert_eq!(read.as_deref(), Some(&rows[..]), "{boundary}");
                    assert!(later.journal_reserve(Some(&rows), SEGMENT).is_err());
                    drop(later);
                    assert_eq!(files(&root), left, "{boundary}");
                    continue;
                }
            }
            drop(store);
            assert_eq!(files(&root), whole, "{boundary}: {finish}");
        }
    }
}
/// The same for a request after a restart, when nothing reserves room for the
/// charge: it goes on after one failed write, and so do the ones after it.
#[cfg(feature = "service-temporary-charge-v1")]
#[test]
fn a_request_over_a_live_charge_survives_one_failed_write() {
    use openblade_domain::thermal_mutation::Progress;
    for boundary in ["segment:created", "segment:written", "roll:written"] {
        let (root, mut store) = charging("history-charge-storage");
        let mut rows = live_charge();
        for number in 100.. {
            let next = request(number, &[0, 6]);
            if rows.len() + next.len() > SEGMENT {
                break;
            }
            rows.extend(next);
        }
        store.journal_replace(None, &rows).unwrap();
        cut(&mut store, boundary);
        let store = Arc::new(Mutex::new(store));
        let storage = Storage::open(Box::new(tried(store.clone())), USER).unwrap();
        prepare(&storage, 1).unwrap();
        record(&storage, 1, Progress::KnownNotSubmitted).unwrap();
        prepare(&storage, 2).unwrap();
        drop((storage, store));
        assert_eq!(files(&root)[&file("segment", 1)], rows, "{boundary}");
    }
}
