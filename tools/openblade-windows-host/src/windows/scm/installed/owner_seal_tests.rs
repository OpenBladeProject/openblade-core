//! Sealed owner runs on real files: what both readers accept
//! (NativeSealedHistoryTests.cs reads the same vectors), a seal ended at
//! each of its steps, and an installation that keeps starting.
use super::super::{
    continuity::{self, CleanEnd, Unclean},
    fixture::OwnerRoot,
};
use super::*;
use crate::{
    native_owner_record::RUN,
    native_package::Undrained,
    windows_protected_path::oplock_tests::{Oplock, undisturbed},
};
use std::{
    collections::BTreeMap,
    os::windows::fs::OpenOptionsExt,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

/// The end before the process holding `store`, every earlier launch drained.
fn clean_end(store: &mut Store) -> Result<CleanEnd, Unclean> {
    continuity::clean_end(&Undrained::of(&[]), store)
}

/// Whether something held a file of `store` until its seal gave up.
fn held(store: &Store) -> bool {
    let failure = store.seal_failure.as_ref();
    failure.is_some_and(crate::held_file::outlasted)
}

/// Whether another program held a file of `store`'s seal, so that it ended
/// early (`undisturbed`).
fn disturbed(store: &Store) -> bool {
    let failure = store.seal_failure.as_ref();
    failure
        .is_some_and(|error| crate::held_file::outlasted(error) || error.raw_os_error().is_some())
}

/// A start after a clean end, and those after it that finish what another
/// program held.
fn start(root: &OwnerRoot) -> Store {
    undisturbed(|| {
        let mut store = root.store().unwrap();
        clean_end(&mut store).unwrap();
        (!held(&store)).then_some(store)
    })
}

#[derive(serde::Deserialize)]
struct Vectors {
    installation: String,
    generations: Vec<Generation>,
    cases: Vec<Case>,
    known: Known,
}
#[derive(serde::Deserialize)]
struct Generation {
    epoch: String,
    artifact: String,
}
#[derive(serde::Deserialize)]
struct Known {
    runs: usize,
    split: usize,
    sealed: usize,
    text: String,
}
#[derive(Clone, Default, serde::Deserialize)]
#[serde(default)]
struct Change {
    installation: Option<String>,
    artifact: Option<String>,
    process: Option<String>,
    nonce: Option<String>,
}
#[derive(serde::Deserialize)]
struct Case {
    name: String,
    /// The closed runs, from 1, of which `sealed` counts those of each sealed
    /// file.
    runs: usize,
    sealed: Vec<usize>,
    /// The closed runs that never became Active.
    #[serde(default)]
    reserved: Vec<usize>,
    /// The last run of the first generation; every run without it.
    split: Option<usize>,
    /// The phases of one more run.
    #[serde(default)]
    open: Vec<String>,
    /// The sealed records whose files are still there, and the other records
    /// whose files are not, by sequence.
    #[serde(default)]
    covered: Vec<(usize, usize)>,
    #[serde(default)]
    missing: Vec<(usize, usize)>,
    /// What run `key` names instead.
    #[serde(default)]
    change: BTreeMap<usize, Change>,
    stage: Option<Stage>,
    fault: Option<Fault>,
    /// The step, and which time it is reached, at which a seal ends so.
    crash: Option<(String, usize)>,
    loads: bool,
    retired: bool,
}
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Stage {
    Text(String),
    /// The file that seals this many runs next.
    Sealed {
        runs: usize,
    },
}
#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum Fault {
    ChangeRecord {
        sequence: u64,
        from: String,
        to: String,
    },
    TearRecord {
        sequence: u64,
    },
    RemoveRecord {
        sequence: u64,
    },
    ChangeSealed {
        number: u64,
        from: String,
        to: String,
    },
    TearSealed {
        number: u64,
    },
    RemoveSealed {
        number: u64,
    },
    CopySealed {
        number: u64,
        of: u64,
    },
    /// The file moves to another number and names it.
    RenumberSealed {
        number: u64,
        to: u64,
    },
    ForeignSealed {
        number: u64,
        run: usize,
        change: Change,
    },
    File {
        name: String,
        text: String,
    },
}

type Files = BTreeMap<String, Vec<u8>>;

fn vectors() -> Vectors {
    serde_json::from_str(include_str!(
        "../../../../tests/data/native-owner-runs-v1.json"
    ))
    .unwrap()
}

impl Vectors {
    fn case(&self, name: &str) -> &Case {
        self.cases.iter().find(|case| case.name == name).unwrap()
    }

    /// The first record of run `run`, without its place in a history.
    fn run(&self, run: usize, split: Option<usize>, change: Option<&Change>) -> Record {
        let generation = &self.generations[usize::from(split.is_some_and(|split| run > split))];
        let change = change.cloned().unwrap_or_default();
        Record {
            phase: Phase::Reserved,
            sequence: 1,
            predecessor: "0".repeat(64),
            installation: change
                .installation
                .unwrap_or_else(|| self.installation.clone()),
            epoch: generation.epoch.clone(),
            artifact: change
                .artifact
                .unwrap_or_else(|| generation.artifact.clone()),
            process: change
                .process
                .unwrap_or_else(|| format!("{run}:{}", 1000 + run)),
            nonce: change.nonce.unwrap_or_else(|| format!("{run:064x}")),
        }
    }

    /// The records of a case, with `change` over its own changes.
    fn records(&self, case: &Case, change: &BTreeMap<usize, Change>) -> Vec<Record> {
        let open: Vec<_> = RUN
            .into_iter()
            .filter(|phase| case.open.contains(&format!("{phase:?}")))
            .collect();
        let mut records: Vec<Record> = Vec::new();
        for run in 1..=case.runs + 1 {
            let phases = match run {
                run if run > case.runs => &open[..],
                run if case.reserved.contains(&run) => &RUN[..1],
                _ => &RUN[..],
            };
            for phase in phases {
                records.push(Record {
                    phase: phase.clone(),
                    sequence: records.len() as u64 + 1,
                    predecessor: records
                        .last()
                        .map_or("0".repeat(64), |prior| digest(&prior.bytes())),
                    ..self.run(
                        run,
                        case.split,
                        change.get(&run).or_else(|| case.change.get(&run)),
                    )
                });
            }
        }
        records
    }

    /// The files of a case beside the writer lock.
    fn files(&self, case: &Case) -> Files {
        // The records of the first `runs` runs.
        let length = |runs: usize| {
            (1..=runs)
                .map(|run| if case.reserved.contains(&run) { 1 } else { 4 })
                .sum::<usize>()
        };
        let sealed = |change: &BTreeMap<usize, Change>, number: usize, runs: usize| {
            let before = case.sealed[..number - 1].iter().sum::<usize>();
            let records = &self.records(case, change)[length(before)..length(before + runs)];
            Segment::seal(number as u64, records).unwrap().bytes()
        };
        let records = self.records(case, &BTreeMap::new());
        let through = length(case.sealed.iter().sum());
        let within = |ranges: &[(usize, usize)], sequence: usize| {
            ranges
                .iter()
                .any(|(first, last)| (*first..=*last).contains(&sequence))
        };
        let mut files: Files = records
            .iter()
            .enumerate()
            .filter(|(at, _)| {
                let sequence = at + 1;
                if sequence <= through {
                    within(&case.covered, sequence)
                } else {
                    !within(&case.missing, sequence)
                }
            })
            .map(|(_, record)| (record_name(record.sequence), record.bytes()))
            .collect();
        for (at, runs) in case.sealed.iter().enumerate() {
            files.insert(
                sealed::name(at as u64 + 1),
                sealed(&BTreeMap::new(), at + 1, *runs),
            );
        }
        match &case.stage {
            Some(Stage::Text(text)) => {
                files.insert(sealed::STAGE.into(), text.clone().into_bytes());
            }
            Some(Stage::Sealed { runs }) => {
                let bytes = Segment::seal(case.sealed.len() as u64 + 1, &records[..length(*runs)])
                    .unwrap()
                    .bytes();
                files.insert(sealed::STAGE.into(), bytes);
            }
            None => {}
        }
        let change = |files: &mut Files, name: String, from: &str, to: &str| {
            let text = String::from_utf8(files[&name].clone()).unwrap();
            let changed = text.replacen(from, to, 1);
            assert_ne!(changed, text, "{}", case.name);
            files.insert(name, changed.into_bytes());
        };
        let tear = |files: &mut Files, name: String| {
            let bytes = files.get_mut(&name).unwrap();
            bytes.truncate(bytes.len() / 2);
        };
        match &case.fault {
            None => {}
            Some(Fault::ChangeRecord { sequence, from, to }) => {
                change(&mut files, record_name(*sequence), from, to);
            }
            Some(Fault::ChangeSealed { number, from, to }) => {
                change(&mut files, sealed::name(*number), from, to);
            }
            Some(Fault::TearRecord { sequence }) => tear(&mut files, record_name(*sequence)),
            Some(Fault::TearSealed { number }) => tear(&mut files, sealed::name(*number)),
            Some(Fault::RemoveRecord { sequence }) => {
                files.remove(&record_name(*sequence)).unwrap();
            }
            Some(Fault::RemoveSealed { number }) => {
                files.remove(&sealed::name(*number)).unwrap();
            }
            Some(Fault::CopySealed { number, of }) => {
                let bytes = files[&sealed::name(*of)].clone();
                files.insert(sealed::name(*number), bytes);
            }
            Some(Fault::RenumberSealed { number, to }) => {
                let bytes = files.remove(&sealed::name(*number)).unwrap();
                files.insert(sealed::name(*to), bytes);
                change(
                    &mut files,
                    sealed::name(*to),
                    &format!("\n{number}\n"),
                    &format!("\n{to}\n"),
                );
            }
            Some(Fault::ForeignSealed {
                number,
                run,
                change,
            }) => {
                let at = *number as usize;
                let changes = BTreeMap::from([(*run, change.clone())]);
                let bytes = sealed(&changes, at, case.sealed[at - 1]);
                assert_ne!(
                    files.insert(sealed::name(*number), bytes.clone()),
                    Some(bytes)
                );
            }
            Some(Fault::File { name, text }) => {
                files.insert(name.clone(), text.clone().into_bytes());
            }
        }
        files
    }
}

/// `runs` closed runs in record files.
fn closed(runs: usize) -> Case {
    Case {
        runs,
        ..serde_json::from_str(
            r#"{"name":"closed","runs":0,"sealed":[],"loads":true,"retired":true}"#,
        )
        .unwrap()
    }
}

fn write(root: &OwnerRoot, files: &Files) {
    for (name, bytes) in files {
        std::fs::write(root.path(name), bytes).unwrap();
    }
}

fn on_disk(root: &OwnerRoot) -> Files {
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

/// A hook that runs `inject` the `at`th time a seal reaches `step`, and
/// whether it has.
fn at_step(
    step: &str,
    at: usize,
    inject: impl Fn() -> io::Result<()> + Send + Sync + 'static,
) -> (BoundaryCheck, Arc<AtomicBool>) {
    let (label, count) = (format!("owner-runs:{step}"), AtomicUsize::new(0));
    let ran = Arc::new(AtomicBool::new(false));
    let running = ran.clone();
    let hook: BoundaryCheck = Arc::new(move |reached| {
        if reached == label && count.fetch_add(1, Ordering::Relaxed) + 1 == at {
            running.store(true, Ordering::Relaxed);
            return inject();
        }
        Ok(())
    });
    (hook, ran)
}

/// The end of a step that fails.
fn interrupted() -> io::Result<()> {
    Err(io::ErrorKind::Interrupted.into())
}

/// Fails the `at`th time a seal reaches `step`.
fn fail_at(step: &str, at: usize) -> BoundaryCheck {
    at_step(step, at, interrupted).0
}

/// `clean_end` with `inject` run the `at`th time its seal reaches `step`.
/// `None` where another program held a file of the seal before it got there
/// (`undisturbed`); any other seal that never got there fails as such.
fn end_injecting(
    store: &mut Store,
    step: &str,
    at: usize,
    inject: impl Fn() -> io::Result<()> + Send + Sync + 'static,
) -> Option<Result<CleanEnd, Unclean>> {
    let (hook, ran) = at_step(step, at, inject);
    store.history_boundary = Some(hook);
    let end = clean_end(store);
    if ran.load(Ordering::Relaxed) {
        return Some(end);
    }
    assert!(
        disturbed(store),
        "the seal never reached owner-runs:{step} ({at}): {:?}, {:?}",
        end.err(),
        store.seal_failure
    );
    None
}

#[test]
fn both_readers_judge_the_shared_sealed_histories_alike() {
    let vectors = vectors();
    for (index, case) in vectors.cases.iter().enumerate() {
        let root = OwnerRoot::new(&format!("sealed-vector-{index}"));
        write(&root, &vectors.files(case));
        let store = root.store();
        assert_eq!(store.is_ok(), case.loads, "{}", case.name);
        if let Ok(mut store) = store {
            // The history ends as its record files alone would.
            let records = vectors.records(case, &BTreeMap::new());
            assert_eq!(store.last.as_ref(), records.last(), "{}", case.name);
            for record in &records {
                assert!(store.runs.opened(record), "{}", case.name);
            }
            assert_eq!(clean_end(&mut store).is_ok(), case.retired, "{}", case.name);
        } else {
            assert!(!case.retired, "{}", case.name);
        }
    }
    let known = &vectors.known;
    let case = Case {
        runs: known.runs,
        split: Some(known.split),
        sealed: vec![known.sealed],
        ..serde_json::from_str(
            r#"{"name":"known","runs":0,"sealed":[],"loads":true,"retired":true}"#,
        )
        .unwrap()
    };
    assert_eq!(
        String::from_utf8(vectors.files(&case)[&sealed::name(1)].clone()).unwrap(),
        known.text
    );
}

/// A seal that ends at any step leaves the state the vectors name, which
/// both readers accept. The process it failed in still opens its run, and
/// the next clean start finishes the seal.
#[test]
fn a_seal_that_ends_at_any_step_is_finished_by_a_later_start() {
    let vectors = vectors();
    let before = vectors.files(vectors.case("a crash once an old stage is gone"));
    let after = vectors.files(vectors.case("a finished seal"));
    let mut steps = 0;
    for (index, case) in vectors.cases.iter().enumerate() {
        let Some((step, at)) = &case.crash else {
            continue;
        };
        steps += 1;
        let (root, mut store) = undisturbed(|| {
            let root = OwnerRoot::new(&format!("sealed-crash-{index}"));
            write(&root, &before);
            // An old stage is replaced, never read.
            std::fs::write(root.path(sealed::STAGE), b"old").unwrap();
            let mut store = root.store().unwrap();
            end_injecting(&mut store, step, *at, interrupted)?.unwrap();
            (!held(&store)).then_some((root, store))
        });
        assert!(on_disk(&root) == vectors.files(case), "{}", case.name);
        store
            .activate_injected(vectors.run(66, None, None))
            .unwrap();
        store.retire_unhurried().unwrap();
        drop(store);
        drop(start(&root));
        let mut finished = on_disk(&root);
        for sequence in 261..=264 {
            finished.remove(&record_name(sequence)).unwrap();
        }
        // The next process seals only what is due, and here nothing more is
        // once 64 runs are sealed.
        assert!(finished == after, "{}", case.name);
    }
    // Every step of a seal, and the deletions at both ends and inside a run.
    assert_eq!(steps, 11);
}

/// A record that is not what was sealed is never deleted, and the process
/// that finds one stays recovery-only.
#[test]
fn a_record_that_changed_under_a_seal_is_kept_and_refuses() {
    let vectors = vectors();
    let (root, changed) = undisturbed(|| {
        let root = OwnerRoot::new("sealed-changed");
        write(
            &root,
            &vectors.files(vectors.case("a crash once an old stage is gone")),
        );
        let changed = root.path(&record_name(7));
        let mut store = root.store().unwrap();
        let path = changed.clone();
        let end = end_injecting(&mut store, "verified", 1, move || {
            std::fs::write(&path, b"changed")
        })?;
        assert_eq!(end.unwrap_err(), Unclean::OwnerSeal);
        drop(store);
        Some((root, changed))
    });
    assert_eq!(std::fs::read(&changed).unwrap(), b"changed");
    let left = on_disk(&root);
    assert!(!left.contains_key(&record_name(6)));
    assert!(left.contains_key(&record_name(8)));
    assert!(root.store().is_err());
}

/// A history that still reads but no longer ends as it did is refused too.
#[test]
fn a_history_that_lost_its_last_run_under_a_seal_refuses() {
    let vectors = vectors();
    let root = undisturbed(|| {
        let root = OwnerRoot::new("sealed-shorter");
        write(&root, &vectors.files(&closed(66)));
        let last: Vec<_> = (261..=264)
            .map(|sequence| root.path(&record_name(sequence)))
            .collect();
        let mut store = root.store().unwrap();
        let end = end_injecting(&mut store, "verified", 1, move || {
            last.iter().try_for_each(std::fs::remove_file)
        })?;
        assert_eq!(end.unwrap_err(), Unclean::OwnerSeal);
        drop(store);
        Some(root)
    });
    assert!(root.store().is_ok());
}

/// A launch that never drained and has no open run is no reason to stop
/// sealing or writing: old runs are sealed and the next one opens.
#[test]
fn an_undrained_launch_without_an_open_run_stops_neither_the_seal_nor_the_next_run() {
    let vectors = vectors();
    let files = vectors.files(vectors.case("a crash once an old stage is gone"));
    let closed = vectors.run(65, None, None).process;
    for (tag, undrained) in [("none", "4000000000:1"), ("retired", closed.as_str())] {
        let root = OwnerRoot::new(&format!("sealed-undrained-{tag}"));
        write(&root, &files);
        let mut store = root.store().unwrap();
        continuity::clean_end(&Undrained::of(&[undrained]), &mut store).unwrap();
        assert!(root.path(&sealed::name(1)).exists(), "{tag}");
        store
            .activate_injected(vectors.run(66, None, None))
            .unwrap();
    }
}

/// Nothing is folded unless everything before the process is closed.
#[test]
fn an_unclean_end_seals_nothing() {
    let vectors = vectors();
    let closed = vectors.case("a crash once an old stage is gone");
    let expect = |tag: &str, files: &Files, reason: Unclean| {
        let root = OwnerRoot::new(&format!("sealed-unclean-{tag}"));
        write(&root, files);
        let mut store = root.store().unwrap();
        assert_eq!(clean_end(&mut store).unwrap_err(), reason, "{tag}");
        assert!(on_disk(&root) == *files, "{tag}");
    };
    let files = vectors.files(closed);
    let mut staged = files.clone();
    staged.insert("thermal-mutation.journal.pending".into(), b"x".to_vec());
    expect("journal", &staged, Unclean::ThermalStage);
    let mut open = files.clone();
    let mut last = vectors.records(closed, &BTreeMap::new()).pop().unwrap();
    for phase in [Phase::Reserved, Phase::Active] {
        last = Record {
            phase,
            sequence: last.sequence + 1,
            predecessor: digest(&last.bytes()),
            ..vectors.run(66, None, None)
        };
        open.insert(record_name(last.sequence), last.bytes());
    }
    expect("open", &open, Unclean::UnretiredOwner);
}

/// An installation keeps starting: the files stay bounded, every earlier
/// owner still explains its journal rows, and no earlier identity returns.
#[test]
fn an_installation_keeps_starting_with_a_bounded_directory() {
    let vectors = vectors();
    let root = OwnerRoot::new("sealed-starts");
    let intent = digest(b"null");
    let mut most = 0;
    for run in 1..=200 {
        let mut store = start(&root);
        // The runs after 120 belong to another generation.
        store
            .activate_injected(vectors.run(run, Some(120), None))
            .unwrap();
        if run % 20 == 1 {
            let before = store.journal_read(false).unwrap();
            let mut rows = before.clone().unwrap_or_default();
            for progress in [0, 6] {
                rows.extend_from_slice(format!("{{\"request\":\"aaaaaaaa-bbbb-cccc-dddd-{run:012}\",\"owner\":\"{run:064x}\",\"user_sid\":\"S-1-5-21-111-222-333-1002\",\"caller_pid\":42,\"session\":7,\"requested\":null,\"destination\":1,\"intent\":\"{intent}\",\"progress\":{progress}}}\n").as_bytes());
            }
            store.journal_replace(before.as_deref(), &rows).unwrap();
        }
        store.retire_unhurried().unwrap();
        most = most.max(on_disk(&root).len());
    }
    // 65 runs, two sealed files and the journal at most.
    assert_eq!(most, 4 * 65 + 2 + 1);
    let mut store = start(&root);
    // The starts of runs 66, 130 and 194 sealed one file each.
    assert_eq!(store.files.sealed, 3);
    assert_eq!(store.files.records, 4 * (200 - 3 * 64));
    assert_eq!(store.last.as_ref().unwrap().sequence, 800);
    let rows = store.journal_read_release(false).unwrap().unwrap();
    assert_eq!(rows.iter().filter(|b| **b == b'\n').count(), 20);
    // Run 1 is sealed; neither its process nor its nonce opens another run.
    for change in [
        Change {
            nonce: Some("f".repeat(64)),
            ..Change::default()
        },
        Change {
            process: Some("9:9".into()),
            ..Change::default()
        },
    ] {
        let again = vectors.run(1, Some(120), Some(&change));
        assert!(store.activate_injected(again).is_err());
    }
    store
        .activate_injected(vectors.run(201, Some(120), None))
        .unwrap();
}

/// Runs that never became Active are sealed among the others, one line each,
/// and the history reads as before.
#[test]
fn runs_that_never_became_active_are_sealed_with_the_others() {
    let vectors = vectors();
    let case = Case {
        runs: 100,
        reserved: (1..=100).filter(|run| run % 3 == 0).collect(),
        ..serde_json::from_str(
            r#"{"name":"reserved","runs":0,"sealed":[],"loads":true,"retired":true}"#,
        )
        .unwrap()
    };
    let root = OwnerRoot::new("sealed-reserved");
    write(&root, &vectors.files(&case));
    let mut store = root.store().unwrap();
    undisturbed(|| {
        clean_end(&mut store).unwrap();
        (!held(&store)).then_some(())
    });
    // 43 whole runs and 21 reservations in the first 64.
    assert_eq!(store.files.sealed, 1);
    assert_eq!(store.files.through, 43 * 4 + 21);
    drop(store);
    let sealed = Case {
        sealed: vec![64],
        ..case
    };
    assert!(on_disk(&root) == vectors.files(&sealed));
}

#[test]
fn a_start_seals_a_bounded_number_of_files_and_a_history_holds_a_bounded_number() {
    let vectors = vectors();
    let case = |runs: usize, sealed: Vec<usize>| Case {
        runs,
        sealed,
        ..serde_json::from_str(
            r#"{"name":"bound","runs":0,"sealed":[],"loads":true,"retired":true}"#,
        )
        .unwrap()
    };
    // Sixty-four runs are not due: one has to be left behind a sealed file.
    let root = OwnerRoot::new("sealed-not-due");
    write(&root, &vectors.files(&case(64, vec![])));
    let store = start(&root);
    assert!(store.seal_failure.is_none());
    assert_eq!((store.files.sealed, store.files.records), (0, 4 * 64));
    drop(store);
    // Six files are due, after seals that failed for as long.
    let backlog = vectors.files(&case(6 * 64 + 1, vec![]));
    let root = undisturbed(|| {
        let root = OwnerRoot::new("sealed-backlog");
        write(&root, &backlog);
        let mut store = root.store().unwrap();
        clean_end(&mut store).unwrap();
        if held(&store) {
            return None;
        }
        assert_eq!(store.files.sealed, 4);
        assert_eq!(store.files.records, 4 * (2 * 64 + 1));
        drop(store);
        Some(root)
    });
    for _ in 0..2 {
        let store = start(&root);
        assert_eq!(store.files.sealed, 6);
        assert_eq!(store.files.records, 4);
    }
    // Every number is taken: the history loads and stays as it is.
    let root = OwnerRoot::new("sealed-bound");
    let bound = sealed::MAXIMUM as usize;
    let full = case(bound + 65, vec![1; bound]);
    let records = vectors.records(&full, &BTreeMap::new());
    for (at, record) in records.iter().enumerate().skip(4 * bound) {
        std::fs::write(root.path(&record_name(at as u64 + 1)), record.bytes()).unwrap();
    }
    for (at, run) in records[..4 * bound].chunks(4).enumerate() {
        let segment = Segment::seal(at as u64 + 1, run).unwrap();
        std::fs::write(root.path(&sealed::name(segment.number)), segment.bytes()).unwrap();
    }
    let mut store = root.store().unwrap();
    clean_end(&mut store).unwrap();
    assert_eq!(store.files.sealed, sealed::MAXIMUM);
    assert_eq!(store.files.records, 4 * 65);
    drop(store);
    std::fs::write(root.path(&sealed::name(sealed::MAXIMUM + 1)), b"x").unwrap();
    assert!(root.store().is_err());
}

/// Seals over 65 closed runs in the directory `tag` while something else has
/// the new sealed file open for `held_for`. Returns the directory, the end,
/// and how long it took.
fn seal_beside_a_holder(tag: &str, held_for: Duration) -> (OwnerRoot, Option<Unclean>, Duration) {
    undisturbed(|| try_seal_beside_a_holder(tag, held_for))
}

fn try_seal_beside_a_holder(
    tag: &str,
    held_for: Duration,
) -> Option<(OwnerRoot, Option<Unclean>, Duration)> {
    let vectors = vectors();
    let root = OwnerRoot::new(tag);
    write(
        &root,
        &vectors.files(vectors.case("a crash once an old stage is gone")),
    );
    let path = root.path(&sealed::name(1));
    let mut store = root.store().unwrap();
    let started = Instant::now();
    // The last step before the history is read again.
    let end = end_injecting(&mut store, "deleting", RECORDS as usize, move || {
        let holder = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)?;
        std::thread::spawn(move || {
            std::thread::sleep(held_for);
            drop(holder);
        });
        Ok(())
    })?
    .err();
    let took = started.elapsed();
    if end.is_none() && held(&store) {
        return None;
    }
    assert_eq!(end.is_some(), store.seal_failure.is_some());
    drop(store);
    Some((root, end, took))
}

/// A virus scanner or a backup program that has a new file to itself for a
/// moment does not cost the process its writes.
#[test]
fn a_file_that_is_open_elsewhere_for_a_moment_leaves_a_clean_end() {
    let (root, end, _) = seal_beside_a_holder("sealed-scanned", Duration::from_millis(200));
    assert_eq!(end, None);
    assert!(!root.path(&record_name(1)).exists());
}

#[test]
fn a_file_that_stays_open_elsewhere_ends_the_wait_and_the_next_start_is_clean() {
    let (root, end, took) = seal_beside_a_holder("sealed-held", 4 * RELOAD_WAIT);
    assert_eq!(end, Some(Unclean::OwnerSeal));
    assert!(took >= RELOAD_WAIT, "{took:?}");
    // The holder lets go in the end.
    std::thread::sleep(4 * RELOAD_WAIT);
    clean_end(&mut root.store().unwrap()).unwrap();
}

/// A record that something holds past the bound of its deletion only ends
/// the seal: the process keeps its clean end and says why it did not finish.
#[test]
fn a_held_record_ends_the_seal_and_not_the_process() {
    let vectors = vectors();
    let root = OwnerRoot::new("sealed-held-record");
    write(
        &root,
        &vectors.files(vectors.case("a crash once an old stage is gone")),
    );
    // The holder lets go once the deletion gave up, while the history is
    // read again.
    let holder = Oplock::attributes(&root.path(&record_name(9)))
        .acknowledging_after(Duration::from_millis(1500));
    let mut store = root.store().unwrap();
    clean_end(&mut store).unwrap();
    drop(holder);
    let failure = store.seal_failure.as_ref().unwrap();
    assert!(crate::held_file::outlasted(failure), "{failure:?}");
    assert!(root.path(&record_name(9)).exists());
    drop(store);
    assert!(start(&root).seal_failure.is_none());
    assert!(!root.path(&record_name(9)).exists());
}

/// A start whose time for sealing is over leaves the rest to the next one
/// and keeps its clean end.
#[test]
fn a_seal_ends_with_its_time_and_the_next_start_finishes_it() {
    let vectors = vectors();
    // A loaded host can spend a short budget before the deletions begin, so
    // a run that did not reach the ninth is made again with a longer one.
    let (root, store) = [200, 1_000, 5_000, 30_000]
        .into_iter()
        .map(Duration::from_millis)
        .find_map(|budget| {
            let root = OwnerRoot::new("sealed-late");
            write(
                &root,
                &vectors.files(vectors.case("a crash once an old stage is gone")),
            );
            let mut store = root.store().unwrap();
            store.fold_time = budget;
            // The ninth record takes longer than all that is left.
            let (hook, ran) = at_step("deleting", 9, move || {
                std::thread::sleep(budget + Duration::from_millis(100));
                Ok(())
            });
            store.history_boundary = Some(hook);
            clean_end(&mut store).unwrap();
            ran.load(Ordering::Relaxed).then_some((root, store))
        })
        .expect("no budget lasted until the ninth deletion");
    let failure = store.seal_failure.as_ref().unwrap();
    assert!(crate::held_file::outlasted(failure), "{failure:?}");
    drop(store);
    assert!(root.path(&record_name(9)).exists());
    assert!(start(&root).seal_failure.is_none());
    assert!(!root.path(&record_name(9)).exists());
}

/// What an interrupted seal left is deleted only while it is the record that
/// the sealed file stands for.
#[test]
fn a_leftover_that_changed_is_kept_and_refuses() {
    let vectors = vectors();
    let root = undisturbed(|| {
        let root = OwnerRoot::new("sealed-leftover");
        write(
            &root,
            &vectors.files(vectors.case("a crash once an old stage is gone")),
        );
        let mut store = root.store().unwrap();
        end_injecting(&mut store, "deleting", 5, interrupted)?.unwrap();
        drop(store);
        Some(root)
    });
    let mut store = root.store().unwrap();
    let changed = root.path(&record_name(7));
    std::fs::write(&changed, b"changed").unwrap();
    assert_eq!(clean_end(&mut store).unwrap_err(), Unclean::OwnerSeal);
    assert_eq!(std::fs::read(&changed).unwrap(), b"changed");
}

#[path = "owner_seal_journal_tests.rs"]
mod journal;
