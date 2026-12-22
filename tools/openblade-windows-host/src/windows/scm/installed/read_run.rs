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
//! (`ownership::durable::continuity`), not from these records.
use crate::native_package::{digest, encode};

const ACQUISITION: &str = "OpenBlade.NativeMailboxRead.v1";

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
        let run = format!("{}-{}-{}", self.epoch, self.pid, self.created);
        Ok(Names {
            acquired: format!("read-run-acquired-{run}.bin"),
            retired: format!("read-run-retired-{run}.bin"),
        })
    }
}

#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
mod tests {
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
}
