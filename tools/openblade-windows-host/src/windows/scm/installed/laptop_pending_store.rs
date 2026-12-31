//! The protected adapter for the one-shot laptop-control pending record,
//! `laptop-control-pending.json` in the same original owner custody as the
//! thermal journal. Managed keeps its `LaptopControlPendingStore` document in
//! `ProgramData\OpenBlade`; native's also names each entry's owner run.
//! Never resolves a new root.
//!
//! This layer holds bytes only; the document's validation is the runtime's
//! (`one_shot_mutation`), as managed's `Load` validates after reading. Reads
//! fail closed: a record larger than managed's 8 KiB bound, one that names an
//! owner this history never made Active, or one beside a stage left by an
//! earlier replace, is refused. A later start removes such a
//! stage after a clean end (`laptop_remove_leftover_stage`); the record itself
//! is never repaired. A file of the wrong identity or protection is fatal admission evidence,
//! as for every owner record.
//!
//! Only the generation that activated this custody replaces the record, by
//! compare-and-swap on the bytes it read, through the same staged
//! publication as the thermal journal (`replace_staged`). A recovery-only
//! process never activates, so it can read the record but never write it.
use super::*;
use crate::installed::readiness::thermal_mutation::one_shot_owners;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

/// The record.
const RECORD: &str = "laptop-control-pending.json";
/// Its stage while a replace is in progress.
const STAGE: &str = "laptop-control-pending.json.pending";
/// The owner-directory names this family owns (`separately_validated`).
pub(super) const NAMES: [&str; 2] = [RECORD, STAGE];
/// Managed `LaptopControlPendingStore.Load`'s bound.
const MAX_BYTES: usize = 8192;

impl Store {
    /// The record's bytes, `None` while there is none. It authenticates the
    /// owner custody first and writes nothing.
    pub(in crate::installed) fn laptop_pending_read(&self) -> io::Result<Option<Vec<u8>>> {
        self.verify_journal_custody()?;
        if self.laptop_stage_present()? {
            return Err(deny());
        }
        let bytes = self.laptop_file()?;
        if bytes
            .as_deref()
            .is_some_and(|bytes| !self.laptop_owners_known(bytes))
        {
            return Err(deny());
        }
        Ok(bytes)
    }

    /// Whether every entry of a record names an owner that this history made
    /// Active. Bytes that are no record name none: the runtime refuses them.
    fn laptop_owners_known(&self, bytes: &[u8]) -> bool {
        one_shot_owners(bytes)
            .is_none_or(|owners| owners.iter().all(|owner| self.runs.owner(owner).is_some()))
    }

    /// Replaces the record with `next` only while it still holds `expected`
    /// (`None`: no record), and only as this process's own Active owner. An
    /// error that `certainly_not_stored` names leaves `expected` and no stage.
    /// Any other one after the stage is created leaves the record holding
    /// either `expected` or `next`, with the stage refusing later reads when it
    /// remains: the caller must treat both as possible.
    pub(in crate::installed) fn laptop_pending_replace_while(
        &self,
        again: Again<'_>,
        expected: Option<&[u8]>,
        next: &[u8],
    ) -> io::Result<()> {
        if next.is_empty() || next.len() > MAX_BYTES {
            return Err(deny());
        }
        self.laptop_writer()?;
        if !self.laptop_owners_known(next) {
            return Err(deny());
        }
        if self
            .before_a_stage(again, || self.laptop_pending_read())?
            .as_deref()
            != expected
        {
            return Err(deny());
        }
        self.replace_staged(
            Staged {
                stage: STAGE,
                target: RECORD,
                boundary: "laptop-pending",
                protection: "Laptop-control pending record staging protection is invalid.",
            },
            next,
            again,
            &|| Ok(self.laptop_file()?.as_deref() == expected),
            &|| Ok(self.laptop_pending_read()?.as_deref() == Some(next)),
        )
    }

    /// `laptop_pending_replace_while` for a caller that nothing hurries.
    #[cfg(test)]
    pub(in crate::installed) fn laptop_pending_replace(
        &self,
        expected: Option<&[u8]>,
        next: &[u8],
    ) -> io::Result<()> {
        self.laptop_pending_replace_while(&|| true, expected, next)
    }

    /// Removes a stage that an earlier process left beside a record this
    /// Service reads, or beside none (`Store::remove_leftover`). It runs
    /// after a clean end, before anything reads the record.
    pub(super) fn laptop_remove_leftover_stage(&self, _: &continuity::CleanEnd) -> io::Result<()> {
        if !self.laptop_stage_present()? {
            return Ok(());
        }
        if self
            .laptop_file()?
            .is_some_and(|bytes| one_shot_owners(&bytes).is_none())
        {
            return Err(deny());
        }
        self.remove_leftover(STAGE)
    }

    /// The generation that may write: the last owner record, Active, made by
    /// this process.
    fn laptop_writer(&self) -> io::Result<()> {
        self.last
            .as_ref()
            .filter(|last| self.activated_here && last.phase == Phase::Active)
            .map(|_| ())
            .ok_or_else(deny)
    }

    /// Whether anything holds the stage's name. Its content is evidence only
    /// and is never read.
    fn laptop_stage_present(&self) -> io::Result<bool> {
        match paths::open_relative(
            &self.root,
            OsStr::new(STAGE),
            FILE_GENERIC_READ,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_OPEN_REPARSE_POINT,
        ) {
            Err(error) if paths::missing_leaf(&error) => Ok(false),
            Err(error) => Err(error),
            Ok(_) => Ok(true),
        }
    }

    /// The record's bytes, `None` while there is none.
    fn laptop_file(&self) -> io::Result<Option<Vec<u8>>> {
        let mut file = match paths::open_relative(
            &self.root,
            OsStr::new(RECORD),
            FILE_GENERIC_READ,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        ) {
            Ok(file) => file,
            Err(error) if paths::missing_leaf(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        paths::check_regular_file(&file)
            .and_then(|_| self.check(&file, Policy::Record))
            .map_err(|_| {
                crate::installed::readiness::thermal_mutation::fatal_admission(
                    "Protected laptop-control pending record identity or protection changed.",
                )
            })?;
        let n = usize::try_from(file.metadata()?.len()).map_err(|_| deny())?;
        if n > MAX_BYTES {
            return Err(deny());
        }
        let mut bytes = vec![0; n];
        file.read_exact(&mut bytes)?;
        if file.metadata()?.len() != n as u64 {
            return Err(deny());
        }
        Ok(Some(bytes))
    }
}

#[cfg(test)]
#[path = "laptop_pending_store_tests.rs"]
mod tests;
