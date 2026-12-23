//! A fold of closed owner runs in the process that keeps the head of the
//! sealed thermal history (`thermal_history_store`). A start reads the whole
//! journal before it folds, so every start with a fold due folds with a kept
//! head. Each open of a file is one verdict of the injected verifier: a row
//! that authenticates the sealed segments again opens more files than one
//! that has a head.
use super::*;
use crate::thermal_history::{SEGMENT, name};

/// The rows of request `number`, by the owner of run `run`.
fn rows(number: u64, run: usize, steps: &[u8]) -> Vec<u8> {
    let intent = digest(b"null");
    steps
        .iter()
        .flat_map(|progress| {
            format!("{{\"request\":\"aaaaaaaa-bbbb-cccc-dddd-{number:012}\",\"owner\":\"{run:064x}\",\"user_sid\":\"S-1-5-21-111-222-333-1002\",\"caller_pid\":42,\"session\":7,\"requested\":null,\"destination\":1,\"intent\":\"{intent}\",\"progress\":{progress}}}\n").into_bytes()
        })
        .collect()
}
const CONFIRMED: &[u8] = &[0, 1, 2, 3, 4, 5];

fn append(store: &Store, rows: &[u8]) {
    let before = store.journal_read(false).unwrap();
    let mut after = before.clone().unwrap_or_default();
    after.extend_from_slice(rows);
    store.journal_replace(before.as_deref(), &after).unwrap();
}
fn seal_segment(store: &Store) {
    let tail = store.journal_read(false).unwrap();
    let after = store.journal_reserve(tail.as_deref(), SEGMENT).unwrap();
    assert_eq!(after.as_deref(), Some(&[][..]));
}
fn keeps(store: &Store) -> bool {
    let kept = store.kept.take();
    let keeps = kept.is_some();
    store.kept.set(kept);
    keeps
}

/// An installation whose first 64 of `runs` closed runs are due, with two
/// sealed segments: a request of the first run, and one of the last. A
/// settled request of the first run is in the active journal.
struct Installation {
    root: OwnerRoot,
    vectors: Vectors,
    opens: Arc<AtomicUsize>,
}
impl Installation {
    fn new(tag: &str, runs: usize) -> Self {
        let vectors = vectors();
        let root = OwnerRoot::new(&format!("sealed-journal-{tag}"));
        write(&root, &vectors.files(&closed(runs)));
        let store = root.store().unwrap();
        for (number, run) in [(1, 1), (2, runs)] {
            append(&store, &rows(number, run, CONFIRMED));
            seal_segment(&store);
        }
        append(&store, &rows(3, 1, CONFIRMED));
        let opens = Arc::default();
        Self {
            root,
            vectors,
            opens,
        }
    }
    /// The next process.
    fn store(&self) -> Store {
        let opens = self.opens.clone();
        self.root
            .store_verified(Arc::new(move |_| {
                opens.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }))
            .unwrap()
    }
    fn opens(&self, run: impl FnOnce()) -> usize {
        let before = self.opens.load(Ordering::Relaxed);
        run();
        self.opens.load(Ordering::Relaxed) - before
    }
    fn run(&self, run: usize) -> Record {
        self.vectors.run(run, None, None)
    }
    /// What a kept head promises: Windows refuses to open sealed segment
    /// `number` for anyone else.
    fn holds(&self, number: u64) -> bool {
        let path = format!("thermal-history/{}", name("segment", number));
        std::fs::read(self.root.path(&path)).is_err()
    }
}
/// `None` where another program held a file of the fold (`undisturbed`).
fn own<T>(store: &Store, outcome: T) -> Option<T> {
    let failure = store.seal_failure.as_ref();
    let disturbed = failure
        .is_some_and(|error| crate::held_file::outlasted(error) || error.raw_os_error().is_some());
    (!disturbed).then_some(outcome)
}

/// How a fold ends: done, or failed at one of its steps.
const FOLDS: [Option<(&str, usize)>; 4] = [
    None,
    Some(("created", 1)),
    Some(("renamed", 1)),
    Some(("deleting", 131)),
];

/// The owner history that a fold loads again is the one the rows were joined
/// to, so the head stays, and no row of the run that follows reads a sealed
/// segment. The next process authenticates every row against the owners that
/// are now sealed.
#[test]
fn a_fold_or_its_failure_leaves_the_kept_head_for_the_next_run() {
    for (index, failure) in FOLDS.into_iter().enumerate() {
        let (installation, store, row) = undisturbed(|| {
            let installation = Installation::new(&format!("kept-{index}"), 65);
            let mut store = installation.store();
            store.history_boundary = failure.map(|(step, at)| fail_at(step, at));
            let all = installation.opens(|| drop(store.journal_read_release(false).unwrap()));
            let read = installation.opens(|| drop(store.journal_read_release(false).unwrap()));
            assert!(all >= read + 6);
            let row = installation.opens(|| append(&store, &rows(4, 65, CONFIRMED)));
            let end = clean_end(&mut store);
            own(&store, end)?.unwrap();
            Some((installation, store, row))
        });
        let mut store = store;
        assert_eq!(store.seal_failure.is_some(), failure.is_some());
        assert_eq!(store.files.sealed, u64::from(index != 1));
        assert!(keeps(&store) && installation.holds(1) && installation.holds(2));
        store.activate_injected(installation.run(66)).unwrap();
        for step in CONFIRMED {
            let spent = installation.opens(|| append(&store, &rows(5, 66, &[*step])));
            assert_eq!(spent, row, "{failure:?}: {step}");
        }
        seal_segment(&store);
        assert!(installation.holds(3));
        let spent = installation.opens(|| append(&store, &rows(6, 66, CONFIRMED)));
        assert_eq!(spent, row, "{failure:?}");
        store.retire_active(record_end()).unwrap();
        drop(store);
        let next = start(&installation.root);
        assert_eq!(next.files.sealed, 1);
        let tail = next.journal_read_release(false).unwrap();
        assert_eq!(tail, Some(rows(6, 66, CONFIRMED)));
    }
}

/// Where the history does not come back as it was, the sealed rows were
/// joined to owners that this store no longer has. The head goes, and the
/// next read authenticates those rows against the history that is there.
#[test]
fn a_refused_reload_drops_the_kept_head() {
    let (_installation, store) = undisturbed(|| {
        let installation = Installation::new("refused", 66);
        let last: Vec<_> = (261..=264)
            .map(|sequence| installation.root.path(&record_name(sequence)))
            .collect();
        let mut store = installation.store();
        store.history_boundary = Some(Arc::new(move |reached| {
            if reached == "owner-runs:verified" {
                for path in &last {
                    std::fs::remove_file(path).unwrap();
                }
            }
            Ok(())
        }));
        let end = clean_end(&mut store).err();
        let end = own(&store, end)?;
        assert_eq!(end, Some(Unclean::OwnerSeal));
        Some((installation, store))
    });
    assert!(!keeps(&store));
    // The last record that was read is there, and so is every sealed file:
    // only the owner of the second segment is not.
    store.verify_journal_custody().unwrap();
    assert!(store.journal_read_release(false).is_err());
    assert!(store.journal_read(false).is_err());
    assert!(!keeps(&store));
}

/// So it does where the history no longer reads at all.
#[test]
fn a_failed_reload_drops_the_kept_head() {
    let (_installation, store) = undisturbed(|| {
        let installation = Installation::new("unreadable", 65);
        let changed = installation.root.path(&record_name(7));
        let mut store = installation.store();
        store.history_boundary = Some(Arc::new(move |reached| {
            if reached == "owner-runs:verified" {
                std::fs::write(&changed, b"changed").unwrap();
            }
            Ok(())
        }));
        let end = clean_end(&mut store).err();
        let end = own(&store, end)?;
        assert_eq!(end, Some(Unclean::OwnerSeal));
        Some((installation, store))
    });
    assert!(!keeps(&store));
}

/// Nothing folds between two rows of one recipe: its row, then its run, is
/// open. The refusal costs no row its head. Even a fold that did run there,
/// or failed, would change nothing for the rows that follow.
#[test]
fn the_rows_of_a_recipe_go_on_over_a_fold_between_them() {
    for (index, failure) in FOLDS.into_iter().enumerate() {
        undisturbed(|| {
            let installation = Installation::new(&format!("between-{index}"), 65);
            let mut store = installation.store();
            store.journal_read_release(false).unwrap();
            store.activate_injected(installation.run(66)).unwrap();
            let row = installation.opens(|| append(&store, &rows(4, 66, &[0])));
            let before = on_disk(&installation.root);
            assert_eq!(
                clean_end(&mut store).unwrap_err(),
                Unclean::ThermalUnsettled
            );
            assert!(on_disk(&installation.root) == before);
            store.history_boundary = failure.map(|(step, at)| fail_at(step, at));
            store.seal_failure = store.fold(true, Instant::now() + store.fold_time).err();
            own(&store, ())?;
            assert_eq!(store.seal_failure.is_some(), failure.is_some());
            let last = store.last.clone();
            if let Err(error) = store.reload(last, record_end()) {
                assert!(error.raw_os_error().is_some(), "{error}");
                return None;
            }
            for step in &CONFIRMED[1..] {
                let spent = installation.opens(|| append(&store, &rows(4, 66, &[*step])));
                assert_eq!(spent, row, "{failure:?}: {step}");
            }
            assert_eq!(clean_end(&mut store).unwrap_err(), Unclean::UnretiredOwner);
            assert!(keeps(&store));
            let expected = [rows(3, 1, CONFIRMED), rows(4, 66, CONFIRMED)].concat();
            assert_eq!(store.journal_read(false).unwrap(), Some(expected));
            Some(())
        });
    }
}

/// A roll left open drops the head and stops the fold. Once a read of the
/// same process finished the roll, the fold runs and keeps the new head.
#[test]
fn an_open_roll_stops_the_fold_until_it_is_finished() {
    undisturbed(|| {
        let installation = Installation::new("roll", 65);
        let mut store = installation.store();
        store.journal_read_release(false).unwrap();
        let row = installation.opens(|| append(&store, &rows(4, 65, CONFIRMED)));
        store.history_boundary = Some(Arc::new(|reached| {
            if reached == "roll:readback" {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(())
        }));
        let tail = store.journal_read(false).unwrap();
        assert!(store.journal_reserve(tail.as_deref(), SEGMENT).is_err());
        assert!(!keeps(&store));
        store.history_boundary = None;
        let before = on_disk(&installation.root);
        assert_eq!(clean_end(&mut store).unwrap_err(), Unclean::ThermalHistory);
        assert!(!keeps(&store) && on_disk(&installation.root) == before);
        assert_eq!(store.journal_read(false).unwrap().as_deref(), Some(&[][..]));
        let end = clean_end(&mut store);
        own(&store, end)?.unwrap();
        assert_eq!(store.files.sealed, 1);
        assert!(keeps(&store) && installation.holds(3));
        store.activate_injected(installation.run(66)).unwrap();
        let spent = installation.opens(|| append(&store, &rows(5, 66, CONFIRMED)));
        assert_eq!(spent, row);
        Some(())
    });
}
