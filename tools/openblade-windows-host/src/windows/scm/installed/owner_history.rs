//! Reading an owner history: its sealed runs, then its record files.
//!
//! Sealed files are numbered from 1 without a gap and derive the records
//! they stand for (`native_owner_record::sealed`). Those records and the
//! record files after them are admitted by one `Chain`, so order, identity
//! and reuse are judged alike on both sides of a seal. A record file that a
//! sealed file covers is what an interrupted deletion left: it must equal
//! the derived record and adds nothing. The stages of a record and of a
//! sealed file are never evidence. NativeOwnerCustody.cs reads a history the
//! same way.
use super::*;
use crate::native_owner_record::{
    Chain,
    sealed::{self, Segment},
};

/// What the owner directory holds beside the records themselves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Files {
    /// The number of sealed files, which are numbered from 1.
    pub(super) sealed: u64,
    /// The sequence of the last sealed record.
    pub(super) through: u64,
    /// The number of record files, `covered` included.
    pub(super) records: u64,
    /// The record files that a sealed file covers: sequence and digest.
    pub(super) covered: Vec<(u64, String)>,
}

/// Where an owner record is written before it is renamed into place.
pub(super) const RECORD_STAGE: &str = "owner-record.pending";
/// The stages of an owner record. The second one, a sealed file's, is taken
/// while somebody holds the first; no process seals while it publishes.
pub(super) const RECORD_STAGES: [&str; 2] = [RECORD_STAGE, sealed::STAGE];

/// The file name of owner record `sequence`.
pub(super) fn record_name(sequence: u64) -> String {
    format!("owner-{sequence:020}.bin")
}

impl Store {
    /// Reads the whole history from the directory in place of what this
    /// store held, and keeps its last record open (`custody`).
    pub(super) fn load_history(&mut self) -> io::Result<()> {
        self.last_file.release();
        let mut segments = Vec::new();
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&self.path)? {
            let name = entry?.file_name().into_string().map_err(|_| deny())?;
            // Both families are bounded as NativeOwnerCustody.cs bounds them.
            // The thermal namespace never consumes or refills owner capacity.
            if matches!(name.as_str(), "writer.lock" | RECORD_STAGE | sealed::STAGE)
                || separately_validated(&name)
            {
                continue;
            } else if let Some(number) = sealed::number(&name) {
                segments.push(number);
            } else {
                names.push(name);
            }
            if segments.len() as u64 > sealed::MAXIMUM || names.len() as u64 > MAXIMUM_RECORDS {
                return Err(deny());
            }
        }
        segments.sort_unstable();
        names.sort_unstable();
        let mut files = Files {
            records: names.len() as u64,
            ..Files::default()
        };
        let mut chain = Chain::default();
        let mut names = names.into_iter().peekable();
        for number in segments {
            files.sealed += 1;
            if number != files.sealed {
                return Err(deny());
            }
            let segment = Segment::parse(&self.read_sealed(number)?)?;
            if segment.number != number {
                return Err(deny());
            }
            for derived in segment.derive()? {
                files.through = derived.record.sequence;
                if let Some(name) = names.next_if_eq(&record_name(files.through)) {
                    if bounded(&mut self.open_record(&name)?)? != derived.bytes {
                        return Err(deny());
                    }
                    files.covered.push((files.through, derived.digest.clone()));
                }
                chain.admit(derived.record, derived.digest)?;
            }
        }
        // A seal always leaves the last run in record files: that exact file
        // is what a process continues and what `verify_journal_custody` holds.
        if files.sealed != 0 && names.peek().is_none() {
            return Err(deny());
        }
        let mut last_file = None;
        for name in names {
            let mut file = self.open_record(&name)?;
            let bytes = bounded(&mut file)?;
            let record = Record::parse(&bytes)?;
            // A sealed file ends in a whole run, so a run starts after it.
            if name != record_name(record.sequence)
                || record.sequence == files.through + 1 && record.phase != Phase::Reserved
            {
                return Err(deny());
            }
            chain.admit(record, digest(&bytes))?;
            last_file = Some(file);
        }
        self.last_file.read(last_file);
        self.last = chain.last;
        self.runs = chain.runs;
        self.files = files;
        Ok(())
    }

    fn read_sealed(&self, number: u64) -> io::Result<Vec<u8>> {
        let mut file = self.open_record(&sealed::name(number))?;
        if file.metadata()?.len() > sealed::BYTES as u64 {
            return Err(deny());
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}
