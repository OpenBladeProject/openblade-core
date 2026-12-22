//! Publishing small protected records, and folding them into one sealed file
//! of the same directory.
//!
//! A record is written to a stage, flushed, read back and renamed into
//! place, so its name never holds less than all of it: a crash leaves either
//! the whole record or a stage. A stage is never evidence, so the next
//! publication replaces it.
//!
//! A sealed file is published the same way before any record it stands for
//! is deleted, so a crash leaves the records, or the sealed file with any
//! subset of them. What may be folded, and when, is the caller's decision
//! (`owner_seal`, `native_package::sealed_launches`).
use crate::windows_protected_path::{self as paths, denied, missing_leaf};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Seek, Write},
};
use windows_sys::{
    Wdk::Storage::FileSystem::{
        FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT,
    },
    Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE},
};

/// The largest record or sealed file read here.
const BYTES: u64 = 16384;

/// The directory of the records, under its retained custody.
pub(crate) struct Folder<'a> {
    pub(crate) directory: &'a File,
    /// Whether a file has the protection of a record.
    pub(crate) check: &'a dyn Fn(&File) -> io::Result<()>,
    /// A crash point of the tests.
    pub(crate) boundary: &'a dyn Fn(&str) -> io::Result<()>,
}

impl Folder<'_> {
    /// Publishes `bytes` as the new file `target` through `stage`. A target
    /// that exists refuses, and a stage left by an earlier publication is
    /// replaced. When it fails, the target may still have been published.
    pub(crate) fn publish(&self, stage: &str, target: &str, bytes: &[u8]) -> io::Result<()> {
        match self.open(stage, FILE_OPEN) {
            Ok(left) => paths::mark_for_deletion(&left)?,
            Err(error) if missing_leaf(&error) => {}
            Err(error) => return Err(error),
        }
        (self.boundary)("cleared")?;
        let mut file = self.open(stage, FILE_CREATE)?;
        (self.boundary)("created")?;
        file.write_all(bytes)?;
        (self.boundary)("written")?;
        file.sync_all()?;
        (self.boundary)("flushed")?;
        file.rewind()?;
        if read(&mut file)? != bytes {
            return Err(denied("a published record differs from its stage"));
        }
        (self.boundary)("readback")?;
        paths::rename_same_directory(&file, target, false)?;
        (self.boundary)("renamed")?;
        file.sync_all()?;
        drop(file);
        if self.read(target)? != bytes {
            return Err(denied("a record differs after its publication"));
        }
        (self.boundary)("verified")
    }

    /// Deletes the record `name` if it still holds what `folded` accepts.
    /// A record that is already gone was deleted by an earlier fold.
    pub(crate) fn delete(&self, name: &str, folded: impl FnOnce(&[u8]) -> bool) -> io::Result<()> {
        (self.boundary)("deleting")?;
        let mut file = match self.open(name, FILE_OPEN) {
            Ok(file) => file,
            Err(error) if missing_leaf(&error) => return Ok(()),
            Err(error) => return Err(error),
        };
        if !folded(&read(&mut file)?) {
            return Err(denied("a folded record changed"));
        }
        paths::mark_for_deletion(&file)
    }

    /// The bytes of the record `name`.
    pub(crate) fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        read(&mut self.open(name, FILE_OPEN)?)
    }

    fn open(&self, name: &str, disposition: u32) -> io::Result<File> {
        let file = paths::open_relative(
            self.directory,
            OsStr::new(name),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
            0,
            disposition,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        paths::check_regular_file(&file)?;
        (self.check)(&file)?;
        Ok(file)
    }
}

fn read(file: &mut File) -> io::Result<Vec<u8>> {
    if file.metadata()?.len() > BYTES {
        return Err(denied("a record exceeds its bound"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}
