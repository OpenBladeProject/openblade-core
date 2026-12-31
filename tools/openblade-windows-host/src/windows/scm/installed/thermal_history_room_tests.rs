//! The compactions and split rolls that make room beside something live
//! (`Store::journal_room`), on real files: each of them cut at every durable
//! step, and what the same process, the next one and Setup find then. The
//! changes and their files are the ones of `thermal-history-v2.json`, whose
//! every cut the managed reader judges too (`NativeThermalHistoryV2Tests`).
use super::super::fixture::OwnerRoot;
use super::*;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicUsize, Ordering},
};

/// Every boundary of a split roll, in order. A compaction has the last six.
const STEPS: [&str; 18] = [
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
type Files = BTreeMap<String, Vec<u8>>;

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../../../tests/data/thermal-history-v2.json"
    ))
    .unwrap()
}
fn files_of(v: &Value, files: &Value) -> Files {
    let bytes = |parts: &Value| {
        let parts: Vec<&str> = parts
            .as_array()
            .unwrap()
            .iter()
            .map(|part| part.as_str().unwrap())
            .collect();
        let rows = parts[1..]
            .iter()
            .map(|row| format!("{}\n", v["rows"][row].as_str().unwrap()));
        (parts[0].to_owned() + &rows.collect::<String>()).into_bytes()
    };
    let files = files.as_object().unwrap().iter();
    files
        .map(|(name, parts)| (name.clone(), bytes(parts)))
        .collect()
}
/// `store` over a journal with rows of every family, whose producers pass.
fn admitting(mut store: Store) -> Store {
    store.battery_producer_fixture = Some(Arc::new(|_, _| Ok(())));
    store
}
/// The process that runs as owner 7, over `files`.
fn holding(files: &Files) -> (OwnerRoot, Store) {
    static ROOTS: AtomicUsize = AtomicUsize::new(0);
    // The tests run beside each other.
    let number = ROOTS.fetch_add(1, Ordering::Relaxed);
    let root = OwnerRoot::new(&format!("history-room-{number}"));
    let store = admitting(root.active('7'));
    std::fs::create_dir_all(root.path("thermal-history")).unwrap();
    for (name, bytes) in files {
        std::fs::write(root.path(name), bytes).unwrap();
    }
    (root, store)
}
/// Every file of the journal and its history, by name.
fn on_disk(root: &OwnerRoot) -> Files {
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
fn tail_of(files: &Files) -> Vec<u8> {
    history::active(files.get(ACTIVE).cloned()).unwrap().tail
}
/// Fails `store` at `boundary` the first `times`.
fn cut(store: &mut Store, boundary: &'static str, times: usize) -> Arc<AtomicUsize> {
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = hits.clone();
    store.history_boundary = Some(Arc::new(move |point| {
        if point == boundary && seen.fetch_add(1, Ordering::Relaxed) < times {
            return Err(io::ErrorKind::StorageFull.into());
        }
        Ok(())
    }));
    hits
}
/// Who is live after `tail`, as every reader of it finds them.
fn live(tail: &[u8]) -> Value {
    let owners = history::rows_with_owners(tail, |_, _| Ok(())).unwrap().2;
    serde_json::json!([owners.fan, owners.temporary, owners.hyperboost])
}
fn later() -> Option<Instant> {
    Some(Instant::now() + Duration::from_secs(60))
}

/// Wherever a change is cut, the next process reads the rows of one journal or
/// of the other, whole, with the same owners, and changes nothing. The same
/// process finishes it with the second try of the request, or with its next
/// read, as an uncut one ends. The next process reads as a build does that
/// writes no such record: it finishes nothing and has no part of the writer.
#[test]
fn a_change_cut_at_every_step_keeps_every_owner_and_is_finished() {
    let v = vectors();
    let names = [
        "replaced steps",
        "a step named by a charge limit",
        "after a segment",
        "held fans",
        "a live charge",
        #[cfg(feature = "service-hyperboost-v1")]
        "owned HyperBoost",
        #[cfg(feature = "service-hyperboost-v1")]
        "all three",
        "after a split roll",
    ];
    for name in names {
        let cases = v["operations"].as_array().unwrap();
        let case = cases.iter().find(|case| case["name"] == name).unwrap();
        let (before, after) = (files_of(&v, &case["before"]), files_of(&v, &case["after"]));
        let (old, new) = (tail_of(&before), tail_of(&after));
        assert_eq!(live(&old), live(&new), "{name}");
        assert_ne!(live(&old), serde_json::json!([null, null, null]));
        let want = Room::Beside(SEGMENT - new.len());
        let (root, store) = holding(&before);
        // Rows that the caller does not hold are not changed.
        let other = [&old[..], b"{}\n"].concat();
        assert!(store.journal_room(Some(&other), want, None).is_err());
        assert_eq!(
            (on_disk(&root), store.rolling.get()),
            (before.clone(), None)
        );
        let room = store.journal_room(Some(&old), want, None).unwrap();
        assert_eq!((room.as_ref(), store.rolling.get()), (Some(&new), None));
        // It is the head the next row goes on from, and there is no more to do.
        assert_eq!(store.journal_room(Some(&new), want, None).unwrap(), room);
        assert_eq!(store.journal_reserve(Some(&new), 1).unwrap(), room);
        drop(store);
        assert_eq!(on_disk(&root), after, "{name}");
        let steps = if case["kind"] == "roll" {
            &STEPS[..]
        } else {
            &STEPS[12..]
        };
        for boundary in steps {
            let what = format!("{name}: {boundary}");
            let interrupted = || {
                let (root, mut store) = holding(&before);
                let hits = cut(&mut store, boundary, 1);
                assert!(store.journal_room(Some(&old), want, None).is_err());
                assert_eq!(hits.load(Ordering::Relaxed), 1, "{what}");
                assert!(store.rolling.get().is_some());
                (root, store)
            };
            let (root, store) = interrupted();
            drop(store);
            let left = on_disk(&root);
            let renamed = matches!(*boundary, "active:renamed" | "active:verified");
            let next = admitting(root.store().unwrap());
            for read in [Store::journal_read, Store::journal_read_release] {
                let tail = read(&next, false).unwrap().unwrap();
                assert_eq!(tail, *if renamed { &new } else { &old }, "{what}");
            }
            if !renamed {
                assert!(next.journal_room(Some(&old), want, None).is_err());
                assert!(next.journal_room(Some(&old), want, later()).is_err());
                assert!(next.journal_replace(Some(&old), &old).is_err());
            }
            drop(next);
            assert_eq!(on_disk(&root), left, "{what}");
            drop(root);

            // So does the second try of a request that rolls the whole journal.
            if case["kind"] == "roll" {
                let (root, store) = interrupted();
                let made = store.journal_reserve_again(Some(&old), 1, later().unwrap());
                assert_eq!(made.unwrap().as_ref(), Some(&new), "{what}");
                drop(store);
                assert_eq!(on_disk(&root), after, "{what}");
                // One that needs more than the split roll left is held to the
                // rule of a full one.
                let (_root, store) = interrupted();
                match store.journal_reserve_again(Some(&old), SEGMENT, later().unwrap()) {
                    Ok(rows) => assert_eq!(rows, Some(vec![]), "{what}"),
                    Err(error) => assert!(history::known_capacity_refusal(&error), "{what}"),
                }
            }

            let (root, store) = interrupted();
            // The second try of other rows finishes nothing.
            let other = [&old[..], b"{}\n"].concat();
            assert!(store.journal_room(Some(&other), want, later()).is_err());
            assert!(
                store
                    .journal_room(Some(&old), want, Some(Instant::now()))
                    .is_err()
            );
            let made = store.journal_room(Some(&old), want, later()).unwrap();
            assert_eq!(made.as_ref(), Some(&new), "{what}");
            assert!(store.rolling.get().is_none());
            drop(store);
            assert_eq!(on_disk(&root), after, "{what}");
            drop(root);

            let (root, store) = interrupted();
            assert_eq!(store.journal_read(false).unwrap().as_ref(), Some(&new));
            store.journal_replace(Some(&new), &new).unwrap();
            drop(store);
            assert_eq!(on_disk(&root), after, "{what}");
        }
    }
}

/// Where a compaction and a split roll are both needed, one call makes both, and
/// a cut in the second still leaves the first one's journal for the second try.
#[test]
fn two_changes_of_one_request_are_finished_after_a_cut_in_either() {
    let v = vectors();
    let want = Room::Beside(SEGMENT);
    let cases = v["operations"].as_array().unwrap().iter();
    let before = cases
        .filter(|case| case.get("hyperBoost").is_none())
        .map(|case| files_of(&v, &case["before"]))
        .find(|files| history::made(&tail_of(files), want).unwrap().len() == 2)
        .unwrap();
    let old = tail_of(&before);
    let new = history::made(&old, want).unwrap().pop().unwrap();
    let whole = {
        let (root, store) = holding(&before);
        let room = store.journal_room(Some(&old), want, None).unwrap();
        assert_eq!(room.as_ref(), Some(&new));
        drop(store);
        on_disk(&root)
    };
    for boundary in STEPS {
        let (root, mut store) = holding(&before);
        cut(&mut store, boundary, 1);
        assert!(store.journal_room(Some(&old), want, None).is_err());
        let made = store.journal_room(Some(&old), want, later()).unwrap();
        assert_eq!(made.as_ref(), Some(&new), "{boundary}");
        drop(store);
        assert_eq!(on_disk(&root), whole, "{boundary}");
    }
}

/// The same 16 MiB of rows in segments of three lengths: what a process start
/// and a row cost then.
#[test]
#[ignore = "a measurement: run it alone from a release build"]
fn the_cost_of_small_segments() {
    use super::cost_tests::{cost, preset};
    let mut number = 0;
    for (count, length) in [
        (256, 64 * 1024),
        (128, 128 * 1024),
        (64, 256 * 1024),
        (16, SEGMENT),
    ] {
        let (root, store) = holding(&Files::new());
        let mut held = store.journal_read(false).unwrap();
        for _ in 0..count {
            let mut rows = Vec::new();
            loop {
                number += 1;
                let next = preset(number);
                if rows.len() + next.len() > length {
                    break;
                }
                rows.extend(next);
            }
            store.journal_replace(held.as_deref(), &rows).unwrap();
            held = store.journal_reserve(Some(&rows), SEGMENT).unwrap();
        }
        drop(store);
        let start = cost(|| {
            root.store().unwrap().journal_read_release(false).unwrap();
        });
        let store = root.store().unwrap();
        store.journal_read_release(false).unwrap();
        let read = cost(|| {
            store.journal_read_release(false).unwrap();
        });
        println!(
            "{count} of {} KB: a start {start}, a read {read} ms CPU/wall",
            length / 1024
        );
    }
}

#[cfg(feature = "service-fan-curve-v1")]
mod curve {
    use super::super::cost_tests::Journal;
    use super::*;
    use crate::installed::readiness::thermal_storage::Storage;
    use std::sync::{Mutex, atomic::AtomicBool};

    const SID: &str = "S-1-5-21-111-222-333-1002";
    /// A curve that one Service run holds, and the store it journals to.
    struct Curve {
        root: OwnerRoot,
        store: Arc<Mutex<Store>>,
        held: Arc<AtomicBool>,
        storage: Arc<Storage>,
        rows: BTreeMap<String, Entry>,
        number: u64,
    }
    impl Curve {
        /// The curve's entry after `filled` bytes of settled rows.
        fn entered(filled: usize) -> Self {
            let v = vectors();
            let rows = v["rows"].as_object().unwrap().iter();
            let rows = rows
                .filter_map(|(name, row)| {
                    let row = serde_json::from_str(row.as_str().unwrap()).ok()?;
                    Some((name.clone(), row))
                })
                .collect();
            let mut before = Files::new();
            let mut settled = Vec::new();
            for number in 1.. {
                if settled.len() >= filled {
                    break;
                }
                for progress in 0..=5 {
                    let row = v["rows"][format!("performance:{progress}")]
                        .as_str()
                        .unwrap();
                    let id = format!("eeeeeeee-bbbb-cccc-dddd-{number:012}");
                    settled.extend(row.replacen(&row[12..48], &id, 1).into_bytes());
                    settled.push(b'\n');
                }
            }
            if !settled.is_empty() {
                before.insert(ACTIVE.into(), settled);
            }
            let (root, store) = holding(&before);
            let store = Arc::new(Mutex::new(store));
            let held = Arc::new(AtomicBool::new(false));
            let journal = Journal(store.clone(), held.clone());
            let storage = Storage::open(Box::new(journal), SID).unwrap();
            let mut curve = Self {
                root,
                store,
                held,
                storage,
                rows,
                number: 0,
            };
            curve.write("entry", &[0, 10, 11, 12, 13, 14, 15, 16, 17, 30]);
            curve
        }
        fn write(&mut self, kind: &str, progress: &[u8]) {
            self.number += 1;
            for progress in progress {
                let mut row = self.rows[&format!("{kind}:{progress}")].clone();
                row.request = format!("cccccccc-dddd-eeee-ffff-{:012}", self.number);
                let until = tokio::time::Instant::now() + Duration::from_secs(5);
                self.storage.record_fan(row, None, until).unwrap();
            }
        }
        /// One step with other targets than the last one's.
        fn step(&mut self) {
            let kind = ["step-2", "step-3"][self.number as usize % 2];
            self.write(kind, &[0, 10, 11, 12, 13, 30]);
        }
        fn journal(&self) -> usize {
            std::fs::metadata(self.root.path(ACTIVE)).unwrap().len() as usize
        }
        /// The step that owns the fans.
        fn owner(&self) -> String {
            let store = self.store.lock().unwrap();
            let tail = store.journal_read_release(false).unwrap().unwrap();
            let owners = history::rows_with_owners(&tail, |_, _| Ok(())).unwrap().2;
            owners.fan.unwrap().request
        }
    }

    /// A curve leaves a journal that stays small however many steps it writes,
    /// seals nothing, and is owned by its last step.
    #[test]
    fn a_curve_keeps_its_journal_small() {
        let mut curve = Curve::entered(0);
        let entry = curve.journal();
        let (mut most, mut changes) = (0, 0);
        for _ in 0..40 {
            curve.step();
            most = most.max(curve.journal());
            changes += usize::from(curve.storage.tidy().unwrap());
            assert_eq!(
                curve.owner(),
                format!("cccccccc-dddd-eeee-ffff-{:012}", curve.number)
            );
        }
        assert!((3..=6).contains(&changes), "{changes}");
        assert!(most < entry + history::COMPACT + 10_000, "{most}");
        assert_eq!(file_count(&curve.root), 1, "no segment");
        assert!(!curve.storage.pending());
    }

    /// What was there before the curve is sealed once it is worth it, and the
    /// curve's own rows stay.
    #[test]
    fn a_curve_seals_the_rows_before_its_entry() {
        for (filled, sealed) in [(history::SPLIT - 8192, false), (history::SPLIT, true)] {
            let mut curve = Curve::entered(filled);
            curve.step();
            let owner = curve.owner();
            assert_eq!(curve.storage.tidy().unwrap(), sealed);
            assert_eq!(curve.owner(), owner);
            assert_eq!(file_count(&curve.root) == 4, sealed);
            assert_eq!(curve.journal() < 16_384, sealed);
            curve.step();
        }
    }

    /// A tidy that fails for a moment costs nothing at any step; one that keeps
    /// failing leaves a store that writes nothing more, as a failed row does.
    /// Where the journal could not even be opened, it is as it was.
    #[test]
    fn a_tidy_that_fails_for_a_moment_costs_nothing() {
        for boundary in STEPS {
            let mut curve = Curve::entered(history::SPLIT);
            curve.step();
            let hits = cut(&mut curve.store.lock().unwrap(), boundary, 1);
            assert!(curve.storage.tidy().unwrap(), "{boundary}");
            assert!(hits.load(Ordering::Relaxed) > 0);
            assert_eq!(file_count(&curve.root), 4);
            curve.step();
            assert!(!curve.storage.pending());
        }
        let mut curve = Curve::entered(history::SPLIT);
        curve.step();
        // The journal is still the old one, and the next step tries again.
        curve.held.store(true, Ordering::Relaxed);
        assert!(!curve.storage.tidy().unwrap());
        assert!(!curve.held.load(Ordering::Relaxed) && !curve.storage.pending());
        cut(&mut curve.store.lock().unwrap(), "roll:written", usize::MAX);
        assert!(curve.storage.tidy().is_err());
        assert!(curve.storage.pending());
        assert!(
            !curve.storage.tidy().unwrap(),
            "a store in doubt changes nothing"
        );
        let owner = curve.owner_after_restart();
        assert!(owner.ends_with(&format!("{:012}", curve.number)));
    }
    impl Curve {
        /// The fans' owner, as the next process reads it.
        fn owner_after_restart(&self) -> String {
            let copy = OwnerRoot::new("history-room-next");
            std::fs::create_dir_all(copy.path("thermal-history")).unwrap();
            drop(copy.active('7'));
            self.store.lock().unwrap().kept.take();
            for (name, bytes) in on_disk(&self.root) {
                std::fs::write(copy.path(&name), bytes).unwrap();
            }
            let next = admitting(copy.store().unwrap());
            let tail = next.journal_read_release(false).unwrap().unwrap();
            let owners = history::rows_with_owners(&tail, |_, _| Ok(())).unwrap().2;
            owners.fan.unwrap().request
        }
    }

    /// 1,000 steps of one hold: the bytes and the time of a step, of a
    /// compaction and of a split roll.
    #[test]
    #[ignore = "a measurement: run it alone from a release build"]
    fn the_cost_of_a_thousand_steps() {
        let mut curve = Curve::entered(900 * 1024);
        let mut steps = Vec::new();
        let mut changes: [Vec<(Duration, usize)>; 2] = Default::default();
        let (mut written, mut most, mut segments) = (0usize, 0, 1);
        for step in 0..1000 {
            let started = Instant::now();
            let from = curve.journal();
            curve.step();
            steps.push(started.elapsed());
            let to = curve.journal();
            let bytes = (from + to) / 2 * 6;
            let started = Instant::now();
            let changed = curve.storage.tidy().unwrap();
            let took = started.elapsed();
            let now = file_count(&curve.root);
            let mut change = 0;
            if changed {
                let roll = now != segments;
                change = curve.journal() + if roll { to } else { 0 };
                changes[usize::from(roll)].push((took, change));
                segments = now;
            }
            // The first steps still write what the roll then seals.
            if step >= 10 {
                written += bytes + change;
                most = most.max(to);
            }
        }
        let median = |times: &mut Vec<Duration>| {
            times.sort();
            times
                .get(times.len() / 2)
                .map(Duration::as_secs_f64)
                .unwrap_or(0.0)
                * 1000.0
        };
        println!(
            "a step: {:.1} ms, {} KB written with its share of the changes; the longest journal {} KB; {segments} files",
            median(&mut steps),
            written / 990 / 1000,
            most / 1000
        );
        for (what, change) in ["a compaction", "a split roll"].iter().zip(&changes) {
            let mut times: Vec<_> = change.iter().map(|(took, _)| *took).collect();
            let longest = times.iter().max().copied().unwrap_or_default();
            let bytes = change.iter().map(|(_, bytes)| bytes).sum::<usize>() / change.len().max(1);
            println!(
                "{what}: {} times, {:.1} ms, at most {:.1} ms, {} KB",
                change.len(),
                median(&mut times),
                longest.as_secs_f64() * 1000.0,
                bytes / 1000
            );
        }
    }
    /// The journal and the sealed files, which the store holds open.
    fn file_count(root: &OwnerRoot) -> usize {
        std::fs::read_dir(root.path("thermal-history"))
            .unwrap()
            .count()
            + 1
    }
}
