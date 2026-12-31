//! Sealed launches: what both readers accept (NativeSealedHistoryTests.cs
//! reads the same vectors) and a seal ended at each of its steps.
use super::{
    super::{ATTEMPT_STAGE, Undrained, publish_attempt_record, require_launch_budget},
    *,
};
use crate::sealed_files::record_end;
#[cfg(feature = "service-thermal-mutation-v1")]
use crate::windows_protected_path::oplock_tests::undisturbed;
use std::time::{Duration, Instant};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    launch_cases: Vec<Case>,
    launch_known: Known,
}
/// Launch `n` is process `n`, created at `1000 + n`.
#[derive(serde::Deserialize)]
struct Case {
    name: String,
    launches: u32,
    #[serde(default)]
    undrained: Vec<u32>,
    /// The launches of each sealed file, taken in the order of their names.
    sealed: Vec<usize>,
    /// The record files of sealed launches that are still there.
    #[serde(default)]
    covered: Vec<String>,
    fault: Option<Fault>,
    loads: bool,
    drained: bool,
}
#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Fault {
    Change {
        name: String,
        from: String,
        to: String,
    },
    Tear {
        name: String,
    },
    Remove {
        name: String,
    },
    Copy {
        name: String,
        of: String,
    },
    Rename {
        name: String,
        to: String,
    },
    /// Sealed file `number` over these launches as they are listed.
    Reseal {
        number: u64,
        launches: Vec<u32>,
    },
    File {
        name: String,
        text: String,
    },
}
#[derive(serde::Deserialize)]
struct Known {
    origin: String,
    epoch: String,
    request: String,
    package: String,
    service: String,
    image: String,
    launches: Vec<Process>,
    number: u64,
    text: String,
}

type Files = BTreeMap<String, Vec<u8>>;

fn vectors() -> Vectors {
    serde_json::from_str(include_str!("../../tests/data/native-owner-runs-v1.json")).unwrap()
}

fn generation(known: &Known) -> Generation {
    let zero = "0".repeat(64);
    let epoch = Epoch {
        phase: "Committed".into(),
        id: known.epoch.clone(),
        predecessor: zero.clone(),
        ordinal: 1,
        installation: "1".repeat(32),
        package: known.package.clone(),
        request: known.request.clone(),
        service: known.service.clone(),
        agent: String::new(),
        guardian: None,
        readiness: zero.clone(),
        owner: zero,
    };
    Generation::new(
        &epoch,
        known.origin.as_bytes(),
        Path::new(&known.image),
        true,
    )
    .unwrap()
}

/// The records of launches 1 to `count`, all drained, with the custody lock.
fn records(generation: &Generation, count: u32) -> Files {
    let mut files = Files::from([("custody.lock".into(), Vec::new())]);
    for pid in 1..=count {
        let process = (pid, 1000 + u64::from(pid));
        let launch = generation.launch(process);
        files.insert(drain_name(process), generation.drain(&launch, process));
        files.insert(launch_name(process), launch);
    }
    files
}

/// The processes of `files` in the order of their record names.
fn processes(files: &Files) -> Vec<Process> {
    files
        .keys()
        .filter_map(|name| key_process(name.strip_prefix("launch-")?))
        .collect()
}

fn read(generation: &Generation, files: &Files) -> io::Result<History> {
    require_launch_budget(
        files.keys().cloned().collect(),
        |name| Ok(files[name].clone()),
        generation,
        (u32::MAX, 1),
    )
}

#[test]
fn both_readers_judge_the_shared_sealed_launches_alike() {
    let vectors = vectors();
    let known = &vectors.launch_known;
    let generation = generation(known);
    assert_eq!(
        String::from_utf8(generation.encode(known.number, &known.launches)).unwrap(),
        known.text
    );
    for case in &vectors.launch_cases {
        let mut files = records(&generation, case.launches);
        let mut all = processes(&files);
        for pid in &case.undrained {
            files.remove(&drain_name((*pid, 1000 + u64::from(*pid))));
        }
        // A sealed file holds drained launches only.
        all.retain(|(pid, _)| !case.undrained.contains(pid));
        let mut first = 0;
        for (at, count) in case.sealed.iter().enumerate() {
            let sealed = &all[first..first + count];
            first += count;
            for process in sealed {
                for name in [launch_name(*process), drain_name(*process)] {
                    if !case.covered.contains(&name) {
                        files.remove(&name).unwrap();
                    }
                }
            }
            let number = at as u64 + 1;
            files.insert(name(number), generation.encode(number, sealed));
        }
        match &case.fault {
            None => {}
            Some(Fault::Change { name, from, to }) => {
                let text = String::from_utf8(files[name].clone()).unwrap();
                let changed = text.replacen(from, to, 1);
                assert_ne!(changed, text, "{}", case.name);
                files.insert(name.clone(), changed.into_bytes());
            }
            Some(Fault::Tear { name }) => {
                let bytes = files.get_mut(name).unwrap();
                bytes.truncate(bytes.len() / 2);
            }
            Some(Fault::Remove { name }) => {
                files.remove(name).unwrap();
            }
            Some(Fault::Copy { name, of }) => {
                let bytes = files[of].clone();
                files.insert(name.clone(), bytes);
            }
            Some(Fault::Rename { name, to }) => {
                let bytes = files.remove(name).unwrap();
                files.insert(to.clone(), bytes);
            }
            Some(Fault::Reseal { number, launches }) => {
                let sealed: Vec<_> = launches
                    .iter()
                    .map(|pid| (*pid, 1000 + u64::from(*pid)))
                    .collect();
                files.insert(name(*number), generation.encode(*number, &sealed));
            }
            Some(Fault::File { name, text }) => {
                files.insert(name.clone(), text.clone().into_bytes());
            }
        }
        let history = read(&generation, &files);
        assert_eq!(history.is_ok(), case.loads, "{}", case.name);
        assert_eq!(
            history.is_ok_and(|history| history.undrained == Undrained::of(&[])),
            case.drained,
            "{}",
            case.name
        );
    }
}

/// The launches of the ends that NativeHandbackTests.UncleanEnds.cs and
/// `owner_continuity_tests` judge: which of them did not drain.
#[test]
fn both_readers_judge_the_launches_of_an_unclean_end_alike() {
    #[derive(serde::Deserialize)]
    struct Ends {
        cases: Vec<End>,
    }
    #[derive(serde::Deserialize)]
    struct End {
        name: String,
        launches: Vec<(String, bool)>,
        #[serde(default)]
        files: Vec<(String, String, String)>,
        next: Option<String>,
    }
    let ends: Ends =
        serde_json::from_str(include_str!("../../tests/data/native-unclean-ends-v1.json")).unwrap();
    let generation = generation(&vectors().launch_known);
    for end in &ends.cases {
        let mut files = Files::from([("custody.lock".into(), Vec::new())]);
        for (process, drained) in &end.launches {
            let (pid, created) = process.split_once(':').unwrap();
            let process = (pid.parse().unwrap(), created.parse().unwrap());
            let launch = generation.launch(process);
            if *drained {
                files.insert(drain_name(process), generation.drain(&launch, process));
            }
            files.insert(launch_name(process), launch);
        }
        let mut changed = false;
        for (_, name, text) in end.files.iter().filter(|(at, ..)| at == "attempts") {
            files.insert(name.clone(), text.clone().into_bytes());
            changed = true;
        }
        let history = read(&generation, &files);
        if changed && end.next.as_deref() == Some("unreadable") {
            assert!(history.is_err(), "{}", end.name);
            continue;
        }
        // The vectors name their processes in the order of the record names.
        let undrained: Vec<&str> = end
            .launches
            .iter()
            .filter(|(_, drained)| !drained)
            .map(|(process, _)| process.as_str())
            .collect();
        assert_eq!(
            history.unwrap().undrained,
            Undrained::of(&undrained),
            "{}",
            end.name
        );
    }
}

#[test]
fn a_sealed_file_is_one_spelling_and_a_generation_holds_a_bounded_number() {
    let vectors = vectors();
    let known = &vectors.launch_known;
    let generation = generation(known);
    let all = processes(&records(&generation, 65));
    let bytes = generation.encode(1, &all[..64]);
    assert_eq!(generation.parse(1, &bytes).unwrap(), all[..64]);
    assert!(generation.parse(1, &generation.encode(1, &all)).is_err());
    assert!(generation.parse(1, &generation.encode(1, &[])).is_err());
    for n in 0..bytes.len() {
        assert!(generation.parse(1, &bytes[..n]).is_err(), "{n}");
    }
    // Another package, or a composition with another drain.
    let other = Generation {
        package: "6".repeat(64),
        ..self::generation(known)
    };
    assert!(other.parse(1, &bytes).is_err());
    let other = Generation {
        drain: "OpenBlade.NativeStatusDrain.v2",
        ..self::generation(known)
    };
    assert!(other.parse(1, &bytes).is_err());
    // The bound on sealed files, whatever they hold.
    let mut files = Files::from([("custody.lock".into(), Vec::new())]);
    for number in 1..=MAXIMUM as u32 + 1 {
        let process = (number, 1);
        files.insert(
            name(number.into()),
            generation.encode(number.into(), &[process]),
        );
    }
    assert!(read(&generation, &files).is_err());
    files.pop_last();
    let history = read(&generation, &files).unwrap();
    assert_eq!(history.sealed.len(), MAXIMUM);
    // A sealed process is never admitted again.
    let relaunch = |process| {
        require_launch_budget(
            files.keys().cloned().collect(),
            |name| Ok(files[name].clone()),
            &generation,
            process,
        )
    };
    assert!(relaunch((7, 1)).is_err());
    assert!(relaunch((7, 2)).is_ok());
    for other in [
        STAGE,
        "launches-1.bin",
        "launches-00000000000000000000.bin",
        "launch-1-1.bin",
    ] {
        assert_eq!(number(other), None, "{other}");
    }
}

/// A launch or drain record that is cut has not happened: a later start reads
/// the generation as it was, and the next publication replaces the stage.
#[test]
fn a_cut_inside_a_launch_or_drain_record_leaves_the_generation_readable() {
    use crate::sealed_files::Folder;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

    let generation = generation(&vectors().launch_known);
    let path = std::env::temp_dir().join(format!(
        "openblade-attempt-{}-{}",
        module_path!().len(),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("custody.lock"), b"").unwrap();
    let root = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&path)
        .unwrap();
    let on_disk = || -> Files {
        std::fs::read_dir(&path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| {
                let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                (name, std::fs::read(path).unwrap())
            })
            .collect()
    };
    let publish = |name: &str, bytes: &[u8], end: &str| {
        Folder {
            directory: &root,
            check: &|_| Ok(()),
            until: later(),
            boundary: &|stage| {
                if stage == end {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                Ok(())
            },
        }
        .publish(ATTEMPT_STAGE, name, bytes)
    };
    let steps = [
        ("cleared", false),
        ("created", false),
        ("written", false),
        ("flushed", false),
        ("readback", false),
        ("renamed", true),
        ("verified", true),
    ];
    for (count, (step, published)) in (1..).zip(steps) {
        let process = (count, u64::from(count));
        let launch = generation.launch(process);
        let drain = generation.drain(&launch, process);
        for (name, bytes, drained) in [
            (launch_name(process), &launch, !published),
            (drain_name(process), &drain, published),
        ] {
            assert!(publish(&name, bytes, step).is_err(), "{name} {step}");
            let left = on_disk();
            assert_eq!(left.get(&name), published.then_some(bytes), "{name} {step}");
            assert_eq!(
                read(&generation, &left).unwrap().undrained == Undrained::of(&[]),
                drained,
                "{name} {step}"
            );
            if !published {
                publish(&name, bytes, "").unwrap();
            }
            assert!(!on_disk().contains_key(ATTEMPT_STAGE), "{name} {step}");
            // A record that exists is never replaced.
            assert!(publish(&name, b"other", "").is_err());
            assert!(on_disk().get(&name) == Some(bytes));
        }
    }
    drop(root);
    std::fs::remove_dir_all(&path).unwrap();
}

/// Whoever can list the folder can hold the stage of a launch or drain
/// record. Both are then published through the second stage, whole, and the
/// generation reads as if nobody held anything.
#[test]
fn a_held_stage_costs_a_launch_or_drain_record_time_and_nothing_else() {
    use crate::windows_protected_path::oplock_tests::{Fixture, Oplock};
    let generation = generation(&vectors().launch_known);
    let fixture = Fixture::new();
    std::fs::write(fixture.0.join("custody.lock"), b"").unwrap();
    std::fs::write(fixture.0.join(ATTEMPT_STAGE), b"left").unwrap();
    let holder = Oplock::attributes(&fixture.0.join(ATTEMPT_STAGE));
    let process = (17, 1);
    let launch = generation.launch(process);
    let drain = generation.drain(&launch, process);
    let read = || {
        let files: Files = std::fs::read_dir(&fixture.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .map(|name| (name.clone(), std::fs::read(fixture.0.join(&name)).unwrap()))
            .collect();
        read(&generation, &files).unwrap().undrained
    };
    for (name, bytes, undrained) in [
        (launch_name(process), &launch, &["17:1"][..]),
        (drain_name(process), &drain, &[][..]),
    ] {
        let started = Instant::now();
        publish_attempt_record(&fixture.parent(), &name, bytes, record_end(), &|_| Ok(())).unwrap();
        assert!(started.elapsed() < Duration::from_secs(3), "{name}");
        assert_eq!(std::fs::read(fixture.0.join(&name)).unwrap(), *bytes);
        assert_eq!(read(), Undrained::of(undrained));
        assert!(!fixture.0.join(STAGE).exists());
    }
    assert!(holder.break_requested());
}

/// A seal that ends at any step leaves a history that reads as before, and
/// the next clean start finishes it.
#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn a_launch_seal_that_ends_at_any_step_is_finished_by_a_later_start() {
    use crate::{held_file::outlasted, sealed_files::Folder};
    use std::{cell::Cell, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

    let generation = generation(&vectors().launch_known);
    let mut before = records(&generation, 71);
    // The process that seals has launched and not drained.
    before.remove(&drain_name((71, 1071))).unwrap();
    let mut all = processes(&before);
    all.retain(|process| process.0 != 71);
    let sealed_bytes = generation.encode(1, &all[..64]);
    let path = std::env::temp_dir().join(format!(
        "openblade-launch-seal-{}-{}",
        module_path!().len(),
        std::process::id()
    ));
    let on_disk = || -> Files {
        std::fs::read_dir(&path)
            .unwrap()
            .map(|entry| entry.unwrap())
            .map(|entry| {
                (
                    entry.file_name().into_string().unwrap(),
                    std::fs::read(entry.path()).unwrap(),
                )
            })
            .collect()
    };
    let seal = |fails: Option<(&str, usize)>| {
        let root = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&path)
            .unwrap();
        let reached = Cell::new(0);
        // As the launcher read it, before its own launch.
        let mut files = on_disk();
        files.remove(&launch_name((71, 1071))).unwrap();
        let mut foldable = read(&generation, &files).unwrap().foldable;
        foldable.seal(
            &generation,
            &Folder {
                directory: &root,
                check: &|_| Ok(()),
                until: later(),
                boundary: &|step| {
                    if fails.is_some_and(|(at, _)| at == step) {
                        reached.set(reached.get() + 1);
                        if fails.is_some_and(|(_, count)| count == reached.get()) {
                            return Err(io::ErrorKind::Interrupted.into());
                        }
                    }
                    Ok(())
                },
            },
        )
    };
    // The step, whether the sealed file is there, how much of its stage, and
    // how many of the 128 records are gone.
    for (step, count, published, staged, deleted) in [
        ("cleared", 1, false, None, 0),
        ("created", 1, false, Some(0), 0),
        ("written", 1, false, Some(sealed_bytes.len()), 0),
        ("readback", 1, false, Some(sealed_bytes.len()), 0),
        ("renamed", 1, true, None, 0),
        ("deleting", 1, true, None, 0),
        ("deleting", 2, true, None, 1),
        ("deleting", 70, true, None, 69),
        ("deleting", 128, true, None, 127),
    ] {
        let ended = undisturbed(|| {
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir(&path).unwrap();
            for (name, bytes) in &before {
                std::fs::write(path.join(name), bytes).unwrap();
            }
            std::fs::write(path.join(STAGE), b"old").unwrap();
            let ended = seal(Some((step, count))).unwrap_err();
            (!outlasted(&ended)).then_some(ended)
        });
        assert_eq!(ended.kind(), io::ErrorKind::Interrupted, "{step}");
        let mut expected = before.clone();
        for name in all[..64]
            .iter()
            .flat_map(|process| [launch_name(*process), drain_name(*process)])
            .take(deleted)
        {
            expected.remove(&name).unwrap();
        }
        if published {
            expected.insert(name(1), sealed_bytes.clone());
        }
        if let Some(length) = staged {
            expected.insert(STAGE.into(), sealed_bytes[..length].to_vec());
        }
        assert!(on_disk() == expected, "{step} {count}");
        let history = read(&generation, &on_disk()).unwrap();
        assert_eq!(history.undrained, Undrained::of(&["71:1071"]));
        // A later start.
        undisturbed(|| sealed(seal(None)));
        let mut finished = before.clone();
        for process in &all[..64] {
            finished.remove(&launch_name(*process)).unwrap();
            finished.remove(&drain_name(*process)).unwrap();
        }
        finished.insert(name(1), sealed_bytes.clone());
        assert!(on_disk() == finished, "{step} {count}");
    }
    // A generation at its bound seals nothing more.
    let root = std::fs::File::open(path.join("custody.lock")).unwrap();
    Foldable {
        files: MAXIMUM as u64,
        drained: all.clone(),
        covered: BTreeSet::new(),
    }
    .seal(
        &generation,
        &Folder {
            directory: &root,
            check: &|_| Ok(()),
            until: later(),
            boundary: &|step| panic!("{step}"),
        },
    )
    .unwrap();
    drop(root);
    // A record that changed after it was read is kept.
    std::fs::remove_dir_all(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    for (name, bytes) in &before {
        std::fs::write(path.join(name), bytes).unwrap();
    }
    let root = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&path)
        .unwrap();
    let mut files = before.clone();
    files.remove(&launch_name((71, 1071))).unwrap();
    let mut foldable = read(&generation, &files).unwrap().foldable;
    let changed = drain_name(all[1]);
    std::fs::write(path.join(&changed), b"changed").unwrap();
    assert!(
        foldable
            .seal(
                &generation,
                &Folder {
                    directory: &root,
                    check: &|_| Ok(()),
                    until: later(),
                    boundary: &|_| Ok(()),
                },
            )
            .is_err()
    );
    drop(root);
    assert_eq!(on_disk()[&changed], b"changed");
    assert!(on_disk().contains_key(&launch_name(all[2])));
    assert!(read(&generation, &on_disk()).is_err());
    std::fs::remove_dir_all(&path).unwrap();
}

/// The records of `count` launches on disk, all drained but `undrained`, as
/// a start finds them.
#[cfg(feature = "service-thermal-mutation-v1")]
struct Attempts {
    fixture: crate::windows_protected_path::oplock_tests::Fixture,
    generation: Generation,
}
#[cfg(feature = "service-thermal-mutation-v1")]
impl Attempts {
    fn new(count: u32, undrained: &[u32]) -> Self {
        let attempts = Self {
            fixture: crate::windows_protected_path::oplock_tests::Fixture::new(),
            generation: generation(&vectors().launch_known),
        };
        let mut files = records(&attempts.generation, count);
        for pid in undrained {
            files.remove(&drain_name(launch(*pid))).unwrap();
        }
        for (name, bytes) in &files {
            std::fs::write(attempts.path(name), bytes).unwrap();
        }
        attempts
    }
    fn path(&self, name: &str) -> std::path::PathBuf {
        self.fixture.0.join(name)
    }
    fn files(&self) -> Files {
        std::fs::read_dir(&self.fixture.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .map(|name| (name.clone(), std::fs::read(self.path(&name)).unwrap()))
            .collect()
    }
    fn history(&self) -> History {
        read(&self.generation, &self.files()).unwrap()
    }
    /// One start: it reads the history, and seals after a clean end.
    fn start(&self) -> io::Result<()> {
        self.start_for(Duration::from_secs(60))
    }
    /// A start, and those after it that finish what another program held.
    fn finish(&self) {
        undisturbed(|| sealed(self.start()));
    }
    /// One start that seals for `time`.
    fn start_for(&self, time: Duration) -> io::Result<()> {
        super::super::ServiceAttempt {
            attempts: self.fixture.parent(),
            launch: String::new(),
            undrained: self.history().undrained,
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-profile-triggers-v1"
            ))]
            latest: self.history().latest,
            generation: generation(&vectors().launch_known),
            foldable: self.history().foldable,
        }
        .seal_drained(time, &|_| Ok(()))
    }
    /// The launches in sealed files and those in record files.
    fn sealed_and_left(&self) -> (usize, usize) {
        (self.history().sealed.len(), processes(&self.files()).len())
    }
}
/// Whether a seal ran to its end, or another program held a file of it.
#[cfg(feature = "service-thermal-mutation-v1")]
fn sealed(ended: io::Result<()>) -> Option<()> {
    if ended.as_ref().is_err_and(crate::held_file::outlasted) {
        return None;
    }
    ended.unwrap();
    Some(())
}
/// An end of an operation that no test reaches.
fn later() -> Instant {
    Instant::now() + Duration::from_secs(60)
}
/// Launch `pid`, as `records` writes it.
#[cfg(feature = "service-thermal-mutation-v1")]
fn launch(pid: u32) -> Process {
    (pid, 1000 + u64::from(pid))
}

#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn a_start_seals_whole_files_and_a_bounded_number_of_them() {
    let few = Attempts::new(63, &[]);
    few.finish();
    assert_eq!(few.sealed_and_left(), (0, 63));
    let enough = Attempts::new(64, &[]);
    enough.finish();
    assert_eq!(enough.sealed_and_left(), (64, 0));
    // What seals that failed for as long left due.
    let backlog = undisturbed(|| {
        let backlog = Attempts::new(5 * 64 + 1, &[]);
        sealed(backlog.start()).map(|()| backlog)
    });
    assert_eq!(backlog.sealed_and_left(), (4 * 64, 64 + 1));
    backlog.finish();
    assert_eq!(backlog.sealed_and_left(), (5 * 64, 1));
}

/// An undrained launch is evidence of a process that may still have left
/// something in doubt. A file calls every launch in it drained, so it never
/// goes into one, wherever its name stands between the others, and every
/// later start still finds it.
#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn an_undrained_launch_is_never_sealed() {
    let names = processes(&records(&generation(&vectors().launch_known), 67));
    // The first, the last and one between them in the order they are sealed.
    let undrained = [names[0], names[30], names[66]];
    let named = undrained.map(|(pid, created)| format!("{pid}:{created}"));
    let named = Undrained::of(&named.each_ref().map(String::as_str));
    let attempts = Attempts::new(67, &undrained.map(|process| process.0));
    for _ in 0..2 {
        attempts.finish();
        let history = attempts.history();
        assert_eq!(history.undrained, named);
        assert_eq!(history.sealed.len(), 64);
        let files = attempts.files();
        assert_eq!(processes(&files), undrained);
        for process in undrained {
            assert!(!history.sealed.contains(&process));
            assert_eq!(
                files[&launch_name(process)],
                attempts.generation.launch(process)
            );
        }
    }
}

/// The last launch before this process is the one created last, whether its
/// record is still there, drained or not, or sealed. A clock that went back
/// between it and this process leaves none named.
#[cfg(all(
    feature = "service-hyperboost-v1",
    feature = "service-profile-triggers-v1"
))]
#[test]
fn the_last_launch_is_the_one_created_last() {
    let after = |attempts: &Attempts, process| {
        let files = attempts.files();
        require_launch_budget(
            files.keys().cloned().collect(),
            |name| Ok(files[name].clone()),
            &attempts.generation,
            process,
        )
        .unwrap()
        .latest
    };
    for (count, drained) in [(1, true), (3, false), (64, true), (67, true)] {
        let last = launch(count);
        let undrained: &[u32] = if drained { &[] } else { &[count] };
        let attempts = Attempts::new(count, undrained);
        for _ in 0..2 {
            for (created, named) in [(last.1 + 1, Some(last)), (last.1, None), (1, None)] {
                assert_eq!(
                    after(&attempts, (9999, created)),
                    named,
                    "{count} {created}"
                );
            }
            attempts.finish();
        }
    }
    assert_eq!(after(&Attempts::new(0, &[]), (9999, 1)), None);
}

/// Neither record of a launch is deleted unless it is what the file stands
/// for, whether this start sealed it or an earlier one did.
#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn a_launch_record_that_changed_is_kept() {
    let all = processes(&records(&generation(&vectors().launch_known), 64));
    for changed in [launch_name(all[1]), drain_name(all[1])] {
        let attempts = Attempts::new(64, &[]);
        let mut foldable = attempts.history().foldable;
        let mut seal = || {
            foldable.seal(
                &attempts.generation,
                &crate::sealed_files::Folder {
                    directory: &attempts.fixture.parent(),
                    check: &|_| Ok(()),
                    until: later(),
                    boundary: &|_| Ok(()),
                },
            )
        };
        std::fs::write(attempts.path(&changed), b"changed").unwrap();
        assert!(seal().is_err());
        assert_eq!(attempts.files()[&changed], b"changed");
        // As a leftover of that seal.
        std::fs::remove_file(attempts.path(&changed)).unwrap();
        let mut foldable = attempts.history().foldable;
        std::fs::write(attempts.path(&changed), b"changed").unwrap();
        foldable.covered.insert(all[1]);
        assert!(
            foldable
                .seal(
                    &attempts.generation,
                    &crate::sealed_files::Folder {
                        directory: &attempts.fixture.parent(),
                        check: &|_| Ok(()),
                        until: later(),
                        boundary: &|_| Ok(()),
                    },
                )
                .is_err()
        );
        assert_eq!(attempts.files()[&changed], b"changed");
    }
}

/// Any account that may list the folder can hold one of its files past every
/// share mode, for its attributes alone. That costs a start its bound: the
/// history still reads, and the next start finishes the seal.
#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn a_held_record_or_stage_ends_a_seal_that_a_later_start_finishes() {
    use crate::windows_protected_path::oplock_tests::Oplock;
    let all = processes(&records(&generation(&vectors().launch_known), 64));
    for held in [launch_name(all[3]), drain_name(all[3]), STAGE.to_owned()] {
        let attempts = undisturbed(|| {
            let attempts = Attempts::new(64, &[]);
            std::fs::write(attempts.path(STAGE), b"old").unwrap();
            let holder = Oplock::attributes(&attempts.path(&held));
            let error = attempts.start().unwrap_err();
            assert!(crate::held_file::outlasted(&error), "{held}: {error:?}");
            // The holder goes first: removing the fixture would wait on it.
            let asked = holder.break_requested();
            drop(holder);
            asked.then_some(attempts)
        });
        assert_eq!(attempts.history().undrained, Undrained::of(&[]), "{held}");
        attempts.finish();
        assert_eq!(attempts.sealed_and_left(), (64, 0), "{held}");
        assert!(!attempts.path(STAGE).exists(), "{held}");
    }
    // A handle for attributes without an oplock costs nothing: the names go
    // at once, and the next start reads the folder while it is still open.
    let attempts = Attempts::new(64, &[]);
    let other = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .access_mode(windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES)
            .open(attempts.path(&launch_name(all[3])))
            .unwrap()
    };
    attempts.finish();
    assert_eq!(attempts.sealed_and_left(), (64, 0));
    drop(other);
}

/// Holders that let go just within the bound of each deletion cost a start
/// the time of its fold, however many records they hold, and later starts
/// finish the seal.
#[cfg(feature = "service-thermal-mutation-v1")]
#[test]
fn holders_that_answer_late_cost_a_start_no_more_than_its_time() {
    use crate::windows_protected_path::oplock_tests::Oplock;
    let all = processes(&records(&generation(&vectors().launch_known), 64));
    let attempts = Attempts::new(64, &[]);
    let holders = all[..6].iter().map(|process| {
        Oplock::attributes(&attempts.path(&launch_name(*process)))
            .acknowledging_after(Duration::from_millis(700))
    });
    let holders: Vec<_> = holders.collect();
    let error = attempts.start_for(Duration::from_secs(2)).unwrap_err();
    assert!(crate::held_file::outlasted(&error), "{error:?}");
    let asked = holders.iter().filter(|holder| holder.break_requested());
    // Each one costs 0.7 s or more, so only three can fall into two seconds.
    // A slow machine reaches fewer.
    assert!(asked.count() <= 3);
    assert_eq!(attempts.history().undrained, Undrained::of(&[]));
    // The next start goes on past the holders that are left, unless one
    // outlasts its second.
    let _ = attempts.start();
    drop(holders);
    attempts.finish();
    assert_eq!(attempts.sealed_and_left(), (64, 0));
}
