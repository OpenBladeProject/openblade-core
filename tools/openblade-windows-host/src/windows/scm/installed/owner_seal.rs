//! Sealing old closed runs, so that an installation can start for its whole
//! life (docs/windows-native-package-epochs.md, "Sealed runs").
//!
//! It runs only over an end that `continuity` judged settled, in the process
//! that holds the owner writer, and touches only whole Retired runs before
//! the last one. It is upkeep: when a step fails, the records it could not
//! fold stay files and a later start tries again. Whatever it did, the
//! history is then read again from the directory, and the process goes on
//! only if that history ends as before.
use super::{history::record_name, *};
use crate::{
    native_owner_record::sealed::{self, Segment},
    sealed_files::Folder,
};

/// The most records one sealed file stands for.
const RECORDS: u64 = sealed::RUNS as u64 * RUN_RECORDS;
/// The most files one start seals. Each start adds one run, so this catches
/// up after failed seals and still bounds what a start does.
const PER_START: usize = 4;

impl Store {
    /// Seals the closed runs beyond the last `sealed::RUNS`, or deletes what
    /// an earlier seal left. Fails only when the history no longer reads as
    /// it did.
    pub(super) fn seal_closed_runs(&mut self, _settled: &continuity::Settled) -> io::Result<()> {
        for _ in 0..PER_START {
            let due = self.seal_due();
            if !due && self.files.covered.is_empty() {
                return Ok(());
            }
            let before = self.last.clone();
            let folded = self.fold(due);
            self.load_history()?;
            if self.last != before {
                return Err(deny());
            }
            if folded.is_err() {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Whether record files hold more than one sealed file can stand for, so
    /// that a run is left behind it. Runs that never became Active have fewer
    /// records and wait longer; what a start costs is bounded either way.
    fn seal_due(&self) -> bool {
        self.files.sealed < sealed::MAXIMUM
            && self
                .last
                .as_ref()
                .is_some_and(|last| last.sequence - self.files.through > RECORDS)
    }

    /// The records of the first `count` runs in record files.
    fn closed_runs(&self, count: usize) -> io::Result<Vec<Record>> {
        let mut records = Vec::new();
        let mut runs = 0;
        for sequence in self.files.through + 1.. {
            let bytes = bounded(&mut self.open_record(&record_name(sequence))?)?;
            let record = Record::parse(&bytes)?;
            if record.phase == Phase::Reserved {
                if runs == count {
                    break;
                }
                runs += 1;
            }
            records.push(record);
        }
        Ok(records)
    }

    fn fold(&self, due: bool) -> io::Result<()> {
        let folder = Folder {
            directory: &self.root,
            check: &|file| self.check(file, Policy::Record),
            boundary: &|stage| self.boundary("owner-runs", stage),
        };
        // Leftovers first: a seal never adds to files that already stand for
        // sealed records.
        for (sequence, expected) in &self.files.covered {
            folder.delete(&record_name(*sequence), |bytes| digest(bytes) == *expected)?;
        }
        if !due {
            return Ok(());
        }
        let records = self.closed_runs(sealed::RUNS)?;
        let segment = Segment::seal(self.files.sealed + 1, &records)?;
        folder.publish(
            sealed::STAGE,
            &sealed::name(segment.number),
            &segment.bytes(),
        )?;
        for record in &records {
            folder.delete(&record_name(record.sequence), |bytes| {
                bytes == record.bytes()
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "owner_seal_tests.rs"]
mod tests;
