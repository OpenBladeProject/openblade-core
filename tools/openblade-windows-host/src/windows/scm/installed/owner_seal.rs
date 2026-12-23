//! Sealing old closed runs, so that an installation can start for its whole
//! life (docs/windows-native-package-epochs.md, "Sealed runs").
//!
//! It runs only over an end that `continuity` judged settled, in the process
//! that holds the owner writer, and touches only whole closed runs before the
//! last one. It is upkeep: when a step fails, the records it could not
//! fold stay files and a later start tries again. Whatever it did, the
//! history is then read again from the directory, and the process goes on
//! only if that history ends as before.
use super::{continuity::Unclean, history::record_name, *};
use crate::{
    native_owner_record::sealed::{self, Segment},
    sealed_files::{Folder, HELD_RETRY},
};
use std::time::{Duration, Instant};

/// The most records one sealed file stands for.
const RECORDS: u64 = sealed::RUNS as u64 * RUN_RECORDS;
/// The most files one start seals. Each start adds one run, so this catches
/// up after failed seals and still bounds what a start does.
const PER_START: usize = 4;
/// How long a file that another program has open may keep the history from
/// being read again. A backup program or a virus scanner opens a new file for
/// a moment, and every open here shares nothing.
const RELOAD_WAIT: Duration = Duration::from_secs(1);

impl Store {
    /// Seals the first `sealed::RUNS` closed runs in record files once there
    /// are more, or deletes what an earlier seal left. A step that failed is
    /// kept as `seal_failure`. It is an error only when the history no
    /// longer reads as it did.
    pub(super) fn seal_closed_runs(
        &mut self,
        _settled: &continuity::Settled,
    ) -> Result<(), Unclean> {
        let until = Instant::now() + self.fold_time;
        for _ in 0..PER_START {
            let due = self.seal_due();
            if !due && self.files.covered.is_empty() {
                return Ok(());
            }
            self.seal_failure = self.fold(due, until).err();
            if let Err(error) = self.reload(self.last.clone(), Instant::now() + RELOAD_WAIT) {
                self.seal_failure = Some(error);
                return Err(Unclean::OwnerSeal);
            }
            if self.seal_failure.is_some() {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Reads the history again, which must end in the record `last`: the one
    /// this store knows, or the one after it that this process may have
    /// published. A file that Windows could not open or read says nothing
    /// about the history, so that is tried again until `until`. A history
    /// that was read and refused, or that ends in another record, is never
    /// read twice.
    ///
    /// The rows of the sealed thermal history were joined to the owners read
    /// before, so its kept head (`thermal_history_store`) comes back only with
    /// that last record, whose predecessor digests name every one before.
    pub(super) fn reload(&mut self, last: Option<Record>, until: Instant) -> io::Result<()> {
        let kept = self.kept.take();
        while let Err(error) = self.load_history() {
            if error.raw_os_error().is_none() || Instant::now() >= until {
                return Err(error);
            }
            std::thread::sleep(HELD_RETRY);
        }
        if self.last != last {
            return Err(deny());
        }
        self.kept.set(kept);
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
    fn closed_runs(&self, folder: &Folder<'_>, count: usize) -> io::Result<Vec<Record>> {
        let mut records = Vec::new();
        let mut runs = 0;
        for sequence in self.files.through + 1.. {
            let record = Record::parse(&folder.read(&record_name(sequence))?)?;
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

    fn fold(&self, due: bool, until: Instant) -> io::Result<()> {
        let folder = Folder {
            directory: &self.root,
            check: &|file| self.check(file, Policy::Record),
            until,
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
        let records = self.closed_runs(&folder, sealed::RUNS)?;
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
