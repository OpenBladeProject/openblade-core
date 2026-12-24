//! The supervisor's durable files in `%LOCALAPPDATA%\OpenBlade`: the two
//! ownership journals, the owned-hook evidence and the joint status file.
//! `Store` is the narrow file surface the policy needs; `Directory` is the
//! real one, with managed's sharing and write-through.
use std::{
    fs, io,
    io::{Read as _, Write as _},
    os::windows::fs::OpenOptionsExt,
    path::PathBuf,
};

use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ};

use crate::session_native::absence;

pub(crate) trait Store {
    /// The file's bytes, `None` when it or its directory is missing. A file
    /// longer than `limit` is an error. Writers are shut out meanwhile.
    fn read(&mut self, name: &str, limit: u64) -> io::Result<Option<Vec<u8>>>;
    /// `FileMode.CreateNew` with write-through, readable by others while
    /// open, flushed to disk.
    fn create_new(&mut self, name: &str, bytes: &[u8]) -> io::Result<()>;
    /// Managed's atomic rewrite: `name.tmp` with write-through, flushed,
    /// then moved over `name`.
    fn replace(&mut self, name: &str, bytes: &[u8]) -> io::Result<()>;
    /// Deletes the file; a missing file or directory is not an error.
    fn delete(&mut self, name: &str) -> io::Result<()>;
}

/// The files of one directory.
pub(crate) struct Directory {
    path: PathBuf,
}

impl Directory {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Store for Directory {
    fn read(&mut self, name: &str, limit: u64) -> io::Result<Option<Vec<u8>>> {
        let file = match fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(self.path.join(name))
        {
            Ok(file) => file,
            Err(error) if absence::is_missing(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the file is oversized",
            ));
        }
        Ok(Some(bytes))
    }

    fn create_new(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        fs::create_dir_all(&self.path)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_WRITE_THROUGH)
            .open(self.path.join(name))?;
        file.write_all(bytes)?;
        file.sync_all()
    }

    fn replace(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let temporary = self.path.join(format!("{name}.tmp"));
        {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .share_mode(0)
                .custom_flags(FILE_FLAG_WRITE_THROUGH)
                .open(&temporary)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        // MoveFileExW with MOVEFILE_REPLACE_EXISTING, as `File.Move(..,
        // overwrite: true)`.
        fs::rename(&temporary, self.path.join(name))
    }

    fn delete(&mut self, name: &str) -> io::Result<()> {
        match fs::remove_file(self.path.join(name)) {
            Err(error) if absence::is_missing(&error) => Ok(()),
            result => result,
        }
    }
}
