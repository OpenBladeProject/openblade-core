//! The read-run records of a native generation in the managed handoff root:
//! which process read the laptop through the generation's transfer, and that
//! its read custody retired.
//!
//! Every process that acquires read custody writes one acquisition record
//! when it acquires and one retirement record when the custody retires, each
//! create-new. The first process of a generation takes the generation's own
//! names, so its acquisition binds the transfer's mapping once. Every later
//! process must find that binding unchanged, made by another process, and
//! takes names of its own.
//!
//! A read run is evidence of custody and grants nothing. What a later
//! process may write is decided as its read run begins (`Run::begin`), from
//! the attempt and owner histories (`ownership::durable::continuity`) and
//! not from these records, and no reader needs a later run once it retired.
//! A process that found a clean end therefore deletes the retired runs before
//! it (`Run::delete_earlier`). The first run stays: it binds the mapping.
#[cfg(feature = "service-thermal-mutation-v1")]
use super::super::ownership::durable::{
    Store,
    continuity::{CleanEnd, Unclean, clean_end},
};
#[cfg(feature = "service-thermal-mutation-v1")]
use crate::native_package::Undrained;
use crate::native_package::{digest, encode};
#[cfg(feature = "service-thermal-mutation-v1")]
use std::io;

const ACQUISITION: &str = "OpenBlade.NativeMailboxRead.v1";
/// The retirement names of every read run after a generation's first.
#[cfg(feature = "service-thermal-mutation-v1")]
const RETIRED: &str = "read-run-retired-";

/// The record names of one read run.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Names {
    pub(super) acquired: String,
    pub(super) retired: String,
}

/// What a process recorded and decided as its read run began.
#[cfg(feature = "service-thermal-mutation-v1")]
#[derive(Debug)]
pub(super) struct Begun {
    /// The acquisition record the process created.
    pub(super) acquisition: Vec<u8>,
    /// The name its retirement record takes.
    pub(super) retired: String,
    /// The proof that it may open an owner run, or why it never will.
    pub(super) clean_end: Result<CleanEnd, Unclean>,
}

/// One process of a generation.
pub(super) struct Run<'a> {
    pub(super) epoch: &'a str,
    pub(super) pid: u32,
    pub(super) created: u64,
}

impl Run<'_> {
    /// This process's acquisition over `mapping`. Its digest is the read
    /// admission's generation, so it differs for every process.
    pub(super) fn acquisition(&self, mapping: &[u8]) -> Vec<u8> {
        encode(
            ACQUISITION,
            &[
                &digest(mapping),
                self.epoch,
                &self.pid.to_string(),
                &self.created.to_string(),
            ],
        )
    }

    /// This process's retirement.
    pub(super) fn retirement(&self) -> Vec<u8> {
        encode(
            "OpenBlade.NativeMailboxReadRetired.v1",
            &[self.epoch, &self.pid.to_string(), &self.created.to_string()],
        )
    }

    /// The names of the generation's first read run.
    pub(super) fn first(&self) -> Names {
        Names {
            acquired: format!("read-acquired-{}.bin", self.epoch),
            retired: format!("read-retired-{}.bin", self.epoch),
        }
    }

    /// The names of this process's read run after `first`, the acquisition
    /// the generation's first read run left. That record must bind the same
    /// mapping and generation and name another, well-formed process: a
    /// process never follows itself.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn later(&self, first: &[u8], mapping: &[u8]) -> io::Result<Names> {
        let fields = crate::native_package::lines(first, ACQUISITION, 4)?;
        let canonical = |field: &str, minimum: u64, maximum: u64| {
            field.parse::<u64>().is_ok_and(|value| {
                (minimum..=maximum).contains(&value) && value.to_string() == field
            })
        };
        if fields[0] != digest(mapping)
            || fields[1] != self.epoch
            || !canonical(fields[2], 1, u64::from(u32::MAX))
            || !canonical(fields[3], 1, u64::MAX)
            || (fields[2] == self.pid.to_string() && fields[3] == self.created.to_string())
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(self.own())
    }

    /// The names of a read run after the generation's first.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn own(&self) -> Names {
        let run = format!("{}-{}-{}", self.epoch, self.pid, self.created);
        Names {
            acquired: format!("read-run-acquired-{run}.bin"),
            retired: format!("{RETIRED}{run}.bin"),
        }
    }

    /// Deletes the records of this generation's earlier read runs that
    /// retired, from `root` at `path`. Both must be exact; the acquisition
    /// goes first, so an acquisition without its retirement always means a
    /// run that did not retire. This process has not retired, so its own
    /// acquisition is one of those. A pair that is not exact or cannot be
    /// opened is kept and does not keep the others: the last such error is
    /// returned at the end. Only a holder that outlasts its bound and the end
    /// of the fold's time end it.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn delete_earlier(
        &self,
        _clean: &CleanEnd,
        root: &std::fs::File,
        path: &std::path::Path,
        mapping: &[u8],
        check: &dyn Fn(&std::fs::File) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let folder = crate::sealed_files::Folder {
            directory: root,
            check,
            until: std::time::Instant::now() + crate::sealed_files::FOLD_TIME,
            boundary: &|_| Ok(()),
        };
        let prefix = format!("{RETIRED}{}-", self.epoch);
        let mut failed = None;
        for entry in std::fs::read_dir(path)? {
            let name = entry?.file_name();
            let Some((pid, created)) = name
                .to_str()
                .and_then(|name| name.strip_prefix(&prefix)?.strip_suffix(".bin"))
                .and_then(|run| run.split_once('-'))
                .and_then(|(pid, created)| Some((pid.parse().ok()?, created.parse().ok()?)))
            else {
                continue;
            };
            let earlier = Run {
                epoch: self.epoch,
                pid,
                created,
            };
            let names = earlier.own();
            if name != names.retired.as_str() {
                continue;
            }
            let deleted = folder.read(&names.retired).and_then(|retired| {
                // A retirement that a crash cut short did not retire.
                if retired != earlier.retirement() {
                    return Ok(());
                }
                folder.delete(&names.acquired, |bytes| {
                    bytes == earlier.acquisition(mapping)
                })?;
                folder.delete(&names.retired, |bytes| bytes == earlier.retirement())
            });
            if let Err(error) = deleted {
                let outlasted = crate::held_file::outlasted(&error);
                failed = Some(error);
                if outlasted {
                    break;
                }
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// Begins this process's read run in the handoff root, as
    /// `ReadLease::acquire` does once it holds the exclusion and the owner
    /// writer: `read` returns a record of that root and `create` makes one,
    /// create-new. The first process of a generation takes the generation's
    /// names, and a later one must find the first run's binding (`later`).
    /// Whether the process may ever write is decided here, once, from what
    /// the processes before it left (`continuity::clean_end`), and never
    /// from the record it then creates. That decision seals old owner runs,
    /// and its proof allows the other folds (`continuity::fold_earlier`).
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn begin(
        &self,
        mapping: &[u8],
        undrained: &Undrained,
        owner: &mut Store,
        read: impl FnOnce(&str) -> io::Result<Vec<u8>>,
        create: impl FnOnce(&str, &[u8]) -> io::Result<()>,
    ) -> io::Result<Begun> {
        let acquisition = self.acquisition(mapping);
        let names = self.first();
        let names = match read(&names.acquired) {
            // The process of that first run is gone, whatever it left.
            Ok(first) => self.later(&first, mapping)?,
            Err(error) if matches!(error.raw_os_error(), Some(2 | 3)) => names,
            Err(error) => return Err(error),
        };
        let clean_end = clean_end(undrained, owner);
        create(&names.acquired, &acquisition)?;
        Ok(Begun {
            acquisition,
            retired: names.retired,
            clean_end,
        })
    }
}

#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
mod tests {
    use super::super::super::ownership::durable::fixture::OwnerRoot;
    use super::*;
    use crate::windows_protected_path::oplock_tests::undisturbed;

    const EPOCH: &str = "22222222222222222222222222222222";

    fn run(pid: u32, created: u64) -> Run<'static> {
        Run {
            epoch: EPOCH,
            pid,
            created,
        }
    }

    #[test]
    fn every_process_has_its_own_admission_generation_and_names() {
        let first = run(17, 100);
        let later = run(18, 200);
        assert_ne!(first.acquisition(b"mapping"), later.acquisition(b"mapping"));
        assert_eq!(
            first.first(),
            Names {
                acquired: format!("read-acquired-{EPOCH}.bin"),
                retired: format!("read-retired-{EPOCH}.bin"),
            }
        );
        let names = later
            .later(&first.acquisition(b"mapping"), b"mapping")
            .unwrap();
        assert_eq!(
            names,
            Names {
                acquired: format!("read-run-acquired-{EPOCH}-18-200.bin"),
                retired: format!("read-run-retired-{EPOCH}-18-200.bin"),
            }
        );
        // A third process differs from the second by its own identity.
        let third = run(18, 201)
            .later(&first.acquisition(b"mapping"), b"mapping")
            .unwrap();
        assert_ne!(third, names);
        assert_eq!(
            String::from_utf8(later.retirement()).unwrap(),
            format!("OpenBlade.NativeMailboxReadRetired.v1\n{EPOCH}\n18\n200\n")
        );
    }

    #[test]
    fn a_later_run_needs_the_first_runs_exact_binding() {
        let first = run(17, 100).acquisition(b"mapping");
        let later = run(18, 200);
        assert!(later.later(&first, b"mapping").is_ok());
        // Another transfer, another generation, the same process.
        assert!(later.later(&first, b"other mapping").is_err());
        let other = Run {
            epoch: "55555555555555555555555555555555",
            ..run(18, 200)
        };
        assert!(other.later(&first, b"mapping").is_err());
        assert!(run(17, 100).later(&first, b"mapping").is_err());
        // The same pid at another creation time is another process.
        assert!(run(17, 101).later(&first, b"mapping").is_ok());
        // Torn or malformed first records.
        for n in 0..first.len() {
            assert!(later.later(&first[..n], b"mapping").is_err(), "{n}");
        }
        let text = String::from_utf8(first).unwrap();
        for (from, to) in [
            ("\n17\n", "\n0\n"),
            ("\n17\n", "\n017\n"),
            ("\n17\n", "\n4294967296\n"),
            ("\n100\n", "\n0\n"),
            ("\n100\n", "\n+100\n"),
            ("NativeMailboxRead.v1", "NativeMailboxRead.v2"),
        ] {
            let changed = text.replace(from, to);
            assert_ne!(changed, text);
            assert!(
                later.later(changed.as_bytes(), b"mapping").is_err(),
                "{from:?} -> {to:?}"
            );
        }
    }

    const MAPPING: &[u8] = b"mapping";
    /// The process the owner fixture's runs name.
    const OWNER: &str = "17:1";

    /// A handoff root on real files, so a missing record and a create-new
    /// clash are the system's own answers.
    struct Handoff(std::path::PathBuf);

    impl Handoff {
        fn new(tag: &str) -> Self {
            let name = format!("openblade-read-run-{tag}-{}", std::process::id());
            let root = Self(std::env::temp_dir().join(name));
            let _ = std::fs::remove_dir_all(&root.0);
            std::fs::create_dir_all(&root.0).unwrap();
            root
        }

        /// `run` begins after the launches `undrained` left no drain record.
        fn begin(&self, run: &Run, undrained: &[&str], owner: &mut Store) -> io::Result<Begun> {
            run.begin(
                MAPPING,
                &Undrained::of(undrained),
                owner,
                |name| std::fs::read(self.0.join(name)),
                |name, bytes| {
                    use std::io::Write;
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(self.0.join(name))?
                        .write_all(bytes)
                },
            )
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }

        fn record(&self, name: &str) -> Vec<u8> {
            std::fs::read(self.0.join(name)).unwrap()
        }

        fn write(&self, name: &str, bytes: &[u8]) {
            std::fs::write(self.0.join(name), bytes).unwrap();
        }

        /// The records of `run` over `mapping` once it retired.
        fn retired(&self, run: &Run, mapping: &[u8]) {
            self.write(&run.own().acquired, &run.acquisition(mapping));
            self.write(&run.own().retired, &run.retirement());
        }

        /// `delete_earlier`, again while another program holds a record.
        fn delete_undisturbed(&self, run: &Run, clean: &CleanEnd) -> io::Result<()> {
            undisturbed(|| match self.delete_earlier(run, clean) {
                Err(error) if crate::held_file::outlasted(&error) => None,
                ended => Some(ended),
            })
        }

        fn delete_earlier(&self, run: &Run, clean: &CleanEnd) -> io::Result<()> {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
            let root = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(&self.0)?;
            run.delete_earlier(clean, &root, &self.0, MAPPING, &|_| Ok(()))
        }
    }

    impl Drop for Handoff {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_first_process_binds_the_mapping_and_may_write() {
        let handoff = Handoff::new("first");
        let owner = OwnerRoot::new("read-run-first");
        let first = run(17, 100);
        let begun = handoff
            .begin(&first, &[], &mut owner.store().unwrap())
            .unwrap();
        assert!(begun.clean_end.is_ok());
        assert_eq!(begun.acquisition, first.acquisition(MAPPING));
        assert_eq!(begun.retired, first.first().retired);
        assert_eq!(handoff.names(), [first.first().acquired]);
        assert_eq!(handoff.record(&first.first().acquired), begun.acquisition);
        // A handoff root that is not there yet reads as no first run.
        let mut created = None;
        let begun = first
            .begin(
                MAPPING,
                &Undrained::of(&[]),
                &mut owner.store().unwrap(),
                |_| Err(io::Error::from_raw_os_error(3)),
                |name, _| {
                    created = Some(name.to_owned());
                    Ok(())
                },
            )
            .unwrap();
        assert!(begun.clean_end.is_ok());
        assert_eq!(created, Some(first.first().acquired));
    }

    #[test]
    fn a_later_process_takes_its_own_names_after_a_clean_end() {
        let handoff = Handoff::new("later");
        let owner = OwnerRoot::new("read-run-later");
        let first = run(17, 100);
        handoff
            .begin(&first, &[], &mut owner.store().unwrap())
            .unwrap();
        owner.active('2').retire_unhurried().unwrap();
        // A launch whose run is Retired left nothing in doubt, drained or not.
        let later = run(18, 200);
        let begun = handoff
            .begin(&later, &[OWNER], &mut owner.store().unwrap())
            .unwrap();
        assert!(begun.clean_end.is_ok());
        let names = later.later(&first.acquisition(MAPPING), MAPPING).unwrap();
        assert_eq!(begun.acquisition, later.acquisition(MAPPING));
        assert_eq!(begun.retired, names.retired);
        assert_eq!(
            handoff.names(),
            [first.first().acquired, names.acquired.clone()]
        );
        assert_eq!(handoff.record(&names.acquired), begun.acquisition);
        assert_eq!(
            handoff.record(&first.first().acquired),
            first.acquisition(MAPPING)
        );
    }

    #[test]
    fn a_process_after_an_open_run_reads_and_never_writes() {
        let handoff = Handoff::new("open");
        let owner = OwnerRoot::new("read-run-open");
        handoff
            .begin(&run(17, 100), &[], &mut owner.store().unwrap())
            .unwrap();
        // That process ended while it owned the laptop.
        drop(owner.active('2'));
        for (pid, undrained, why) in [
            (18, &[OWNER][..], Unclean::UndrainedLaunch),
            (19, &["18:1", OWNER][..], Unclean::UndrainedLaunch),
            // The open run's process drained, or another launch did not.
            (20, &[][..], Unclean::UnretiredOwner),
            (21, &["18:1"][..], Unclean::UnretiredOwner),
        ] {
            let later = run(pid, 200);
            let begun = handoff
                .begin(&later, undrained, &mut owner.store().unwrap())
                .unwrap();
            assert_eq!(begun.clean_end.unwrap_err(), why, "{pid}");
            // It still records its read run.
            let names = later
                .later(&run(17, 100).acquisition(MAPPING), MAPPING)
                .unwrap();
            assert_eq!(begun.retired, names.retired);
            assert_eq!(handoff.record(&names.acquired), later.acquisition(MAPPING));
        }
    }

    /// The start as `ReadLease::new` makes it, over the owner store, the read
    /// runs and the launch records: only a Stop that failed under the write
    /// lease passes its HyperBoost on, and a start that may not write leaves
    /// the entry for its own Stop to name.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    #[test]
    fn a_start_takes_over_only_the_hyperboost_a_failed_stop_left() {
        use super::super::super::ownership::durable::{
            continuity::hyperboost_disowned, fixture::reservation,
        };
        use crate::native_owner_record::{Record, digest};
        // The entering process left its drain record, and it retired its run;
        // then a process without the lease, if any, with its drain record.
        for (name, drained, retired, between, clean, disowned) in [
            ("a Stop that failed", false, true, None, true, false),
            ("a Stop that succeeded", true, true, None, true, true),
            ("an open run", false, false, None, false, false),
            ("no lease between", false, true, Some(false), true, true),
            ("no lease and drained", false, true, Some(true), true, true),
        ] {
            let handoff = Handoff::new("takeover");
            let owner = OwnerRoot::new("read-run-takeover");
            let entering = run(17, 1);
            let mut store = owner.store().unwrap();
            handoff.begin(&entering, &[], &mut store).unwrap();
            let active = Record {
                epoch: entering.epoch.to_owned(),
                process: OWNER.to_owned(),
                ..reservation('2')
            };
            let row = |progress| {
                format!(
                    "{{\"request\":\"aaaaaaaa-bbbb-cccc-dddd-000000000001\",\"owner\":\"{}\",\"user_sid\":\"S-1-5-21-111-222-333-1002\",\"caller_pid\":42,\"session\":7,\"requested\":null,\"destination\":100,\"intent\":\"{}\",\"progress\":{progress}}}\n",
                    active.nonce,
                    digest(b"null")
                )
            };
            let journal: String = (0..=5).map(row).collect();
            store.activate_injected(active.clone()).unwrap();
            store.journal_replace(None, journal.as_bytes()).unwrap();
            if retired {
                store.retire_unhurried().unwrap();
            }
            drop(store);

            let mut earlier = vec![((17, 1), drained)];
            earlier.extend(between.map(|drained| ((18, 2), drained)));
            let (latest, undrained) =
                crate::native_package::tests::launches_before((19, 3), &earlier);
            let mut store = owner.store().unwrap();
            let start = run(19, 3);
            let begun = start
                .begin(
                    MAPPING,
                    &undrained,
                    &mut store,
                    |file| std::fs::read(handoff.0.join(file)),
                    |file, bytes| std::fs::write(handoff.0.join(file), bytes),
                )
                .unwrap();
            assert_eq!(begun.clean_end.is_ok(), clean, "{name}");
            let found = hyperboost_disowned(
                &begun.clean_end,
                (latest.as_deref(), &undrained),
                start.epoch,
                &store,
            );
            assert_eq!(found, disowned, "{name}");
        }
    }

    #[test]
    fn a_foreign_first_run_or_a_clash_begins_nothing() {
        let owner = OwnerRoot::new("read-run-refused");
        let mut store = owner.store().unwrap();
        let first = run(17, 100);
        // The first run bound another transfer.
        let foreign = Handoff::new("foreign");
        std::fs::write(
            foreign.0.join(first.first().acquired),
            first.acquisition(b"other mapping"),
        )
        .unwrap();
        let error = foreign.begin(&run(18, 200), &[], &mut store).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(foreign.names().len(), 1);
        // A process never begins twice: not the first one, which would
        // follow itself, and not a later one, whose record is create-new.
        let handoff = Handoff::new("clash");
        handoff.begin(&first, &[], &mut store).unwrap();
        assert!(handoff.begin(&first, &[], &mut store).is_err());
        assert_eq!(handoff.names().len(), 1);
        let later = run(18, 200);
        let begun = handoff.begin(&later, &[], &mut store).unwrap();
        let error = handoff.begin(&later, &[], &mut store).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(handoff.names().len(), 2);
        let names = later.later(&first.acquisition(MAPPING), MAPPING).unwrap();
        assert_eq!(handoff.record(&names.acquired), begun.acquisition);
        // A first record that cannot be read is not a missing one.
        let error = later
            .begin(
                MAPPING,
                &Undrained::of(&[]),
                &mut store,
                |_| Err(io::Error::from_raw_os_error(5)),
                |_, _| panic!("a record was created"),
            )
            .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(5));
    }

    /// The proof `delete_earlier` needs, over an owner history of its own.
    fn clean(tag: &str) -> CleanEnd {
        let owner = OwnerRoot::new(tag);
        clean_end(&Undrained::of(&[]), &mut owner.store().unwrap()).unwrap()
    }

    #[test]
    fn a_clean_start_deletes_only_exact_earlier_runs_that_retired() {
        let handoff = Handoff::new("delete");
        let clean = clean("read-runs");
        let current = run(30, 900);
        let mut kept = Vec::new();
        let mut keep = |name: String, bytes: &[u8]| {
            handoff.write(&name, bytes);
            kept.push(name);
        };
        // The first run, this process's own, one that did not retire, one
        // whose records are not exact, another generation's and strangers.
        let first = run(17, 100);
        keep(first.first().acquired, &first.acquisition(MAPPING));
        keep(first.first().retired, &first.retirement());
        keep(current.own().acquired, &current.acquisition(MAPPING));
        let open = run(18, 200);
        keep(open.own().acquired, &open.acquisition(MAPPING));
        let torn = run(19, 300);
        keep(torn.own().acquired, &torn.acquisition(MAPPING));
        keep(torn.own().retired, &torn.retirement()[..20]);
        let other = Run {
            epoch: "55555555555555555555555555555555",
            ..run(20, 400)
        };
        keep(other.own().retired, &other.retirement());
        keep(format!("read-run-retired-{EPOCH}-021-400.bin"), b"x");
        keep(format!("read-run-retired-{EPOCH}-21.bin"), b"x");
        // Two that retired, and one whose deletion was interrupted.
        handoff.retired(&run(22, 500), MAPPING);
        handoff.retired(&run(23, 600), MAPPING);
        handoff.write(&run(24, 700).own().retired, &run(24, 700).retirement());
        handoff.delete_undisturbed(&current, &clean).unwrap();
        kept.sort();
        assert_eq!(handoff.names(), kept);
        // An acquisition of another mapping is kept with its retirement, and
        // so is a pair that is open elsewhere. Neither keeps the others.
        handoff.retired(&run(25, 800), b"other");
        let open = run(26, 810);
        handoff.retired(&open, MAPPING);
        let reader = std::fs::File::open(handoff.0.join(open.own().retired)).unwrap();
        for n in 0..20 {
            handoff.retired(&run(n + 40, u64::from(n) * 37 + 1), MAPPING);
        }
        assert!(handoff.delete_undisturbed(&current, &clean).is_err());
        assert_eq!(handoff.names().len(), kept.len() + 4);
        drop(reader);
    }

    /// Whoever holds the pairs costs a start one wait, not one for each.
    #[test]
    fn a_held_pair_ends_the_deletion() {
        use crate::windows_protected_path::oplock_tests::Oplock;
        let handoff = Handoff::new("held");
        let clean = clean("read-runs-held");
        let current = run(30, 900);
        let holders: Vec<_> = [run(22, 500), run(23, 600)]
            .iter()
            .map(|earlier| {
                handoff.retired(earlier, MAPPING);
                Oplock::attributes(&handoff.0.join(earlier.own().acquired))
            })
            .collect();
        let error = handoff.delete_earlier(&current, &clean).unwrap_err();
        assert!(crate::held_file::outlasted(&error));
        let asked = holders.iter().filter(|held| held.break_requested());
        assert_eq!(asked.count(), 1);
        drop(holders);
        handoff.delete_undisturbed(&current, &clean).unwrap();
        assert!(handoff.names().is_empty());
    }
}
