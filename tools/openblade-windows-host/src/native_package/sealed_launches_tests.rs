//! Sealed launches: what both readers accept (NativeSealedHistoryTests.cs
//! reads the same vectors) and a seal ended at each of its steps.
use super::{
    super::{ATTEMPT_STAGE, require_launch_budget},
    *,
};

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
        let all = processes(&files);
        for pid in &case.undrained {
            files.remove(&drain_name((*pid, 1000 + u64::from(*pid))));
        }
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
            history.is_ok_and(|history| history.drained),
            case.drained,
            "{}",
            case.name
        );
    }
}

/// The launches of the ends that NativeHandbackTests.UncleanEnds.cs and
/// `owner_continuity_tests` judge: whether all of them drained.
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
        let drained = end.launches.iter().all(|(_, drained)| *drained);
        assert_eq!(history.unwrap().drained, drained, "{}", end.name);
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

/// A seal that ends at any step leaves a history that reads as before, and
/// the next clean start finishes it.
#[cfg(feature = "service-thermal-mutation-v1")]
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
                read(&generation, &left).unwrap().drained,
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

#[test]
fn a_launch_seal_that_ends_at_any_step_is_finished_by_a_later_start() {
    use crate::sealed_files::Folder;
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
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        for (name, bytes) in &before {
            std::fs::write(path.join(name), bytes).unwrap();
        }
        std::fs::write(path.join(STAGE), b"old").unwrap();
        assert!(seal(Some((step, count))).is_err(), "{step}");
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
        assert!(!history.drained);
        // A later start.
        seal(None).unwrap();
        let mut finished = before.clone();
        for process in &all[..64] {
            finished.remove(&launch_name(*process)).unwrap();
            finished.remove(&drain_name(*process)).unwrap();
        }
        finished.insert(name(1), sealed_bytes.clone());
        assert!(on_disk() == finished, "{step} {count}");
    }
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
