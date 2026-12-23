//! One reading of a user's saved documents for a status that no store serves
//! (`Capture::View`).
//!
//! The documents are read once from the folder the store itself uses, through
//! the same folder and file checks, and kept in memory. What the store's open
//! would write, such as a migration, lands in that copy. So the reading takes
//! no writer lock, creates nothing and changes nothing on disk. It holds no
//! journal: a status learns of an unsettled write from the store that owns it.
use super::*;
use std::collections::BTreeMap;
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_WRITE};

/// Everything `Storage::open_view` reads of the folder.
const DOCUMENTS: [&str; 7] = [
    "profiles.json",
    "battery-preferences.json",
    "battery-configuration.commit.json",
    "battery-configuration.commit.json.recovery-required",
    "manual-overrides.json",
    "manual-overrides.json.pending",
    "thermal-convergence.json",
];

pub(super) struct SavedFiles(Mutex<BTreeMap<String, Vec<u8>>>);

impl SavedFiles {
    /// The documents in the folder at `path`, which must pass the checks the
    /// store's own open makes. A missing folder is an error: it holds nothing
    /// to show.
    #[cfg_attr(test, allow(dead_code))] // Only the native factory names the installed folder; tests inject theirs.
    pub(super) fn open_at(path: &Path) -> io::Result<Self> {
        let (root, _ancestors) = pin(path, USER_ROOT, 3)?;
        Self::read_from(&root, &|file| paths::verify_security(file, Policy::Record))
    }

    pub(super) fn read_from(
        root: &File,
        verify: &dyn Fn(&File) -> io::Result<()>,
    ) -> io::Result<Self> {
        let mut documents = BTreeMap::new();
        for name in DOCUMENTS {
            let file = match paths::open_relative(
                root,
                OsStr::new(name),
                FILE_GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                FILE_OPEN,
                FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
            ) {
                Err(error) if paths::missing_leaf(&error) => continue,
                opened => opened?,
            };
            paths::check_regular_file(&file)?;
            verify(&file)?;
            let mut bytes = Vec::new();
            (&file).take(MAX_DOCUMENT + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_DOCUMENT {
                return Err(deny());
            }
            documents.insert(name.to_owned(), bytes);
        }
        Ok(Self(Mutex::new(documents)))
    }

    fn documents(&self) -> io::Result<std::sync::MutexGuard<'_, BTreeMap<String, Vec<u8>>>> {
        self.0.lock().map_err(|_| deny())
    }
}

impl Files for SavedFiles {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self.documents()?.get(name).cloned())
    }
    fn replace(&self, name: &str, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        let mut documents = self.documents()?;
        if documents.get(name).map(Vec::as_slice) != expected {
            return Err(deny());
        }
        documents.insert(name.into(), bytes.to_vec());
        Ok(())
    }
    #[cfg(feature = "service-profiles-v1")]
    fn remove(&self, name: &str, expected: &[u8]) -> io::Result<()> {
        let mut documents = self.documents()?;
        if documents.get(name).map(Vec::as_slice) != Some(expected) {
            return Err(deny());
        }
        documents.remove(name);
        Ok(())
    }
    #[cfg(feature = "service-profiles-v1")]
    fn discard_stage(&self, _name: &str) -> io::Result<()> {
        Ok(()) // Nothing in memory is ever staged.
    }
}

#[cfg(test)]
#[path = "saved_files_tests.rs"]
mod tests;
