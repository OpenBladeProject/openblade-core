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
//! process may write is decided from the attempt and owner histories
//! (`ownership::durable::continuity`), not from these records, and no reader
//! needs a later run once it retired. A process that found a clean end
//! therefore deletes the retired runs before it (`Run::delete_earlier`). The
//! first run stays: it binds the mapping.
#[cfg(feature = "service-thermal-mutation-v1")]
use super::super::ownership::durable::continuity::CleanEnd;
use crate::native_package::{digest, encode};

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
    pub(super) fn later(&self, first: &[u8], mapping: &[u8]) -> std::io::Result<Names> {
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
            return Err(std::io::ErrorKind::PermissionDenied.into());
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
    /// returned at the end. Only a holder that outlasts its bound ends it,
    /// so that one start waits for one of them at most.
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
}

#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
mod tests {
    use super::super::super::ownership::durable::{continuity::clean_end, fixture::OwnerRoot};
    use super::*;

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

    #[test]
    fn a_clean_start_deletes_only_exact_earlier_runs_that_retired() {
        use std::os::windows::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("openblade-read-runs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        let write = |name: &str, bytes: &[u8]| std::fs::write(path.join(name), bytes).unwrap();
        let current = run(30, 900);
        let owner = OwnerRoot::new("read-runs");
        let clean = clean_end(true, &mut owner.store().unwrap()).unwrap();
        let mut kept = Vec::new();
        let mut keep = |name: String, bytes: &[u8]| {
            write(&name, bytes);
            kept.push(name);
        };
        // The first run, this process's own, one that did not retire, one
        // whose records are not exact, another generation's and strangers.
        let first = run(17, 100);
        keep(first.first().acquired, &first.acquisition(b"mapping"));
        keep(first.first().retired, &first.retirement());
        keep(current.own().acquired, &current.acquisition(b"mapping"));
        let open = run(18, 200);
        keep(open.own().acquired, &open.acquisition(b"mapping"));
        let torn = run(19, 300);
        keep(torn.own().acquired, &torn.acquisition(b"mapping"));
        keep(torn.own().retired, &torn.retirement()[..20]);
        let other = Run {
            epoch: "55555555555555555555555555555555",
            ..run(20, 400)
        };
        keep(other.own().retired, &other.retirement());
        keep(format!("read-run-retired-{EPOCH}-021-400.bin"), b"x");
        keep(format!("read-run-retired-{EPOCH}-21.bin"), b"x");
        // Two that retired, and one whose deletion was interrupted.
        for earlier in [run(22, 500), run(23, 600)] {
            write(&earlier.own().acquired, &earlier.acquisition(b"mapping"));
            write(&earlier.own().retired, &earlier.retirement());
        }
        write(&run(24, 700).own().retired, &run(24, 700).retirement());
        let root = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS)
            .open(&path)
            .unwrap();
        current
            .delete_earlier(&clean, &root, &path, b"mapping", &|_| Ok(()))
            .unwrap();
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(&path)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        kept.sort();
        assert_eq!(names(), kept);
        // An acquisition of another mapping is kept with its retirement, and
        // so is a pair that is open elsewhere. Neither keeps the others.
        let strange = run(25, 800);
        write(&strange.own().acquired, &strange.acquisition(b"other"));
        write(&strange.own().retired, &strange.retirement());
        let open = run(26, 810);
        write(&open.own().acquired, &open.acquisition(b"mapping"));
        write(&open.own().retired, &open.retirement());
        let reader = std::fs::File::open(path.join(open.own().retired)).unwrap();
        for earlier in (0..20).map(|n| run(n + 40, u64::from(n) * 37 + 1)) {
            write(&earlier.own().acquired, &earlier.acquisition(b"mapping"));
            write(&earlier.own().retired, &earlier.retirement());
        }
        assert!(
            current
                .delete_earlier(&clean, &root, &path, b"mapping", &|_| Ok(()))
                .is_err()
        );
        assert_eq!(names().len(), kept.len() + 4);
        drop(reader);
        drop(root);
        std::fs::remove_dir_all(&path).unwrap();
    }

    /// Whoever holds the pairs costs a start one wait, not one for each.
    #[test]
    fn a_held_pair_ends_the_deletion() {
        use crate::windows_protected_path::oplock_tests::{Fixture, Oplock};
        let fixture = Fixture::new();
        let owner = OwnerRoot::new("read-runs-held");
        let clean = clean_end(true, &mut owner.store().unwrap()).unwrap();
        let holders: Vec<_> = [run(22, 500), run(23, 600)]
            .iter()
            .map(|earlier| {
                let names = earlier.own();
                let acquired = fixture.0.join(names.acquired);
                std::fs::write(&acquired, earlier.acquisition(b"mapping")).unwrap();
                std::fs::write(fixture.0.join(names.retired), earlier.retirement()).unwrap();
                Oplock::attributes(&acquired)
            })
            .collect();
        let delete = || {
            run(30, 900).delete_earlier(&clean, &fixture.parent(), &fixture.0, b"mapping", &|_| {
                Ok(())
            })
        };
        assert!(crate::held_file::outlasted(&delete().unwrap_err()));
        let asked = holders.iter().filter(|held| held.break_requested());
        assert_eq!(asked.count(), 1);
        drop(holders);
        delete().unwrap();
        assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(), 0);
    }
}
