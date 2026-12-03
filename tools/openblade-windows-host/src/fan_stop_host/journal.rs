//! The run's direct-duty journal file (`openblade_domain::fan_stop::journal::
//! Files`) in its run root `<store>\<operation N>` (managed
//! `FanStopGuardianStore.RunRoot` and `So6120DirectDutyJournal`'s file
//! handling).
//!
//! Managed creates the run root, refuses a reparse point on it and its
//! ancestors, creates the file new and exclusive (`FileShare.None` for a
//! fixed-target run) with write-through, rechecks the path after opening,
//! then writes and flushes the header; every record is written and flushed
//! before the state advances (`So6120DirectDutyJournal.cs` 75-101, 133-168,
//! 557-592). Here the store comes pinned and verified from [`Storage`], the
//! run root is opened or created relative to it without following a
//! reparse point and must be a plain disk directory that passes the managed
//! `VerifyProtectedPath` owner and DACL rules (the run root
//! `RecordOwnerResult` verifies, `FanStopGuardianTransport.cs` 148-150),
//! and the file is opened relative to that held root. The writer keeps the
//! file open, sharing nothing, for the life of this value: appends go to its
//! end (append-only access) through `FILE_WRITE_THROUGH` and then
//! `FlushFileBuffers`, and reads while it is held go through the same handle.
//!
//! A read reports `ErrorKind::NotFound` exactly when the store, the run root
//! or the file does not exist: the owner treats only that as no earlier
//! journal. Any other failure, a refused check included, is reported with
//! another kind, even when the operating system's own error would read as
//! not found. A failure after the file is found (its open, its checks or
//! the read itself) carries [`PresentJournalUnreadable`], so the owner can
//! tell a present journal it cannot read from a store or run root it
//! cannot verify.

use crate::fan_stop_owner::PresentJournalUnreadable;
use crate::windows_protected_path as paths;
use openblade_domain::fan_stop::journal::{FILE_NAME, Files};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    os::windows::fs::FileExt,
    sync::{Mutex, MutexGuard},
};
use windows_sys::{
    Wdk::Storage::FileSystem::{
        FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
        FILE_OPEN_REPARSE_POINT, FILE_WRITE_THROUGH,
    },
    Win32::Storage::FileSystem::{
        FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_DATA,
    },
};

/// Append-only write access: every write lands at the end of the file
/// whatever the handle's position, so reads through the held handle never
/// move a later append.
const APPEND: u32 = FILE_GENERIC_WRITE & !FILE_WRITE_DATA;
/// One bounded read's chunk.
const CHUNK: usize = 64 * 1024;

/// Where the run roots live, and the checks a held handle must pass.
pub trait Storage {
    /// The verified store directory, or `None` when it does not exist.
    fn store(&self) -> io::Result<Option<File>>;
    /// Managed `VerifyProtectedPath(root, directory: true)`'s owner and DACL
    /// rules on a held run root, already known to be a plain directory.
    fn verify_run_root(&self, root: &File) -> io::Result<()>;
    /// The checks an existing journal passes before it is read.
    fn verify_journal(&self, file: &File) -> io::Result<()>;
}

/// The installed store under machine data (`fan_stop_store`).
pub struct GuardianStorage;

impl Storage for GuardianStorage {
    fn store(&self) -> io::Result<Option<File>> {
        crate::fan_stop_store::open_store()
    }

    fn verify_run_root(&self, root: &File) -> io::Result<()> {
        crate::fan_stop_store::verify_protected_directory(root)
    }

    fn verify_journal(&self, file: &File) -> io::Result<()> {
        paths::verify_security(file, paths::Policy::Record)
    }
}

/// Managed `So6120JournalWriteStage`, plus the open before the recheck:
/// the points a test may fail storage at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Created,
    BeforeWrite,
    BeforeFlush,
    AfterFlush,
}

#[cfg(test)]
type Fault = Box<dyn Fn(Stage) -> io::Result<()> + Send + Sync>;

/// One run's journal file.
pub struct RunJournal<S> {
    storage: S,
    /// The run root's name: the operation's 32 lowercase hex digits.
    run: String,
    writer: Mutex<Option<File>>,
    #[cfg(test)]
    fault: Option<Fault>,
}

impl<S: Storage> RunJournal<S> {
    /// Binds the journal of the run root `run`. Performs no I/O.
    pub fn new(storage: S, run: String) -> Self {
        Self {
            storage,
            run,
            writer: Mutex::new(None),
            #[cfg(test)]
            fault: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_fault(mut self, fault: Fault) -> Self {
        self.fault = Some(fault);
        self
    }

    fn stage(&self, _stage: Stage) -> io::Result<()> {
        #[cfg(test)]
        if let Some(fault) = &self.fault {
            return fault(_stage);
        }
        Ok(())
    }

    fn writer(&self) -> io::Result<MutexGuard<'_, Option<File>>> {
        self.writer
            .lock()
            .map_err(|_| io::Error::other("the journal writer is poisoned"))
    }

    /// Writes `bytes` at the end of the held file, then flushes it.
    fn write_durably(&self, file: &File, bytes: &[u8]) -> io::Result<()> {
        self.stage(Stage::BeforeWrite)?;
        let mut writer = file;
        writer.write_all(bytes)?;
        self.stage(Stage::BeforeFlush)?;
        file.sync_all()?;
        self.stage(Stage::AfterFlush)
    }

    /// The held run root, created when `create`; `None` when it does not
    /// exist. It must be a plain directory that passes the storage checks.
    fn run_root(&self, store: &File, create: bool) -> io::Result<Option<File>> {
        let root = match paths::open_relative(
            store,
            OsStr::new(&self.run),
            FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            if create { FILE_OPEN_IF } else { FILE_OPEN },
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        ) {
            Ok(root) => root,
            Err(error) if !create && paths::missing_leaf(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        self.verify_run_root(&root)?;
        Ok(Some(root))
    }

    fn verify_run_root(&self, root: &File) -> io::Result<()> {
        paths::directory_info(root)?;
        self.storage.verify_run_root(root)
    }

    /// The existing journal, opened for reading and verified; `None` when
    /// the store, the run root or the file does not exist. An error after
    /// the file is found is [`PresentJournalUnreadable`].
    fn open_existing(&self) -> io::Result<Option<File>> {
        let Some(store) = self.storage.store()? else {
            return Ok(None);
        };
        let Some(root) = self.run_root(&store, false)? else {
            return Ok(None);
        };
        let file = match paths::open_relative(
            &root,
            OsStr::new(FILE_NAME),
            FILE_GENERIC_READ,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        ) {
            Ok(file) => file,
            Err(error) if paths::missing_leaf(&error) => return Ok(None),
            // Present but not openable, such as a file another owner holds.
            Err(error) => return Err(PresentJournalUnreadable::wrap(error)),
        };
        paths::check_regular_file(&file).map_err(PresentJournalUnreadable::wrap)?;
        self.storage
            .verify_journal(&file)
            .map_err(PresentJournalUnreadable::wrap)?;
        Ok(Some(file))
    }
}

impl<S: Storage> Files for RunJournal<S> {
    fn create_new(&self, header: &[u8]) -> io::Result<()> {
        let mut writer = self.writer()?;
        if writer.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let store = self.storage.store()?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "the guardian store does not exist")
        })?;
        let root = self
            .run_root(&store, true)?
            .ok_or_else(|| io::Error::other("the run root was not created"))?;
        let file = paths::open_relative(
            &root,
            OsStr::new(FILE_NAME),
            FILE_GENERIC_READ | APPEND,
            0,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE | FILE_WRITE_THROUGH,
        )?;
        // From here an error leaves the file in place: its existence
        // consumes this run root, as managed preserves a partial file.
        self.stage(Stage::Created)?;
        // Recheck after opening (managed's second `ResolvePath`).
        self.verify_run_root(&root)?;
        paths::check_regular_file(&file)?;
        self.write_durably(&file, header)?;
        *writer = Some(file);
        Ok(())
    }

    fn append(&self, bytes: &[u8]) -> io::Result<()> {
        let writer = self.writer()?;
        let file = writer
            .as_ref()
            .ok_or_else(|| io::Error::other("the journal was not created by this owner"))?;
        self.write_durably(file, bytes)
    }

    fn read(&self, limit: usize) -> io::Result<Vec<u8>> {
        let writer = self.writer()?;
        if let Some(file) = writer.as_ref() {
            return read_bounded(file, limit).map_err(PresentJournalUnreadable::wrap);
        }
        match self.open_existing() {
            Ok(Some(file)) => read_bounded(&file, limit).map_err(PresentJournalUnreadable::wrap),
            Ok(None) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the run's journal does not exist",
            )),
            Err(error) => Err(unverifiable(error)),
        }
    }
}

/// An error from a present journal, or from a store or run root that could
/// not be verified: never `NotFound`, which would read as no earlier
/// journal.
fn unverifiable(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::NotFound {
        io::Error::other(error)
    } else {
        error
    }
}

/// At most `limit + 1` bytes of `file` from its start, by position, so the
/// held writer's appends are unaffected.
fn read_bounded(file: &File, limit: usize) -> io::Result<Vec<u8>> {
    let wanted = limit.saturating_add(1);
    let mut bytes = Vec::new();
    let mut chunk = vec![0; CHUNK];
    while bytes.len() < wanted {
        let take = CHUNK.min(wanted - bytes.len());
        let read = file.seek_read(&mut chunk[..take], bytes.len() as u64)?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;
