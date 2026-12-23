//! The status's one reading of the saved documents, on real files in a
//! private directory under the temporary directory. The security verifier is
//! injected.
use super::*;
use std::{cell::Cell, collections::BTreeSet, os::windows::fs::OpenOptionsExt, path::PathBuf};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str) -> Self {
        let name = format!("openblade-saved-files-{tag}-{}", std::process::id());
        let folder = Self(paths::long_temp_dir().join(name));
        let _ = std::fs::remove_dir_all(&folder.0);
        std::fs::create_dir(&folder.0).unwrap();
        folder
    }
    fn open(&self) -> File {
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&self.0)
            .unwrap()
    }
    fn put(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.0.join(name), bytes).unwrap();
    }
    fn names(&self) -> BTreeSet<String> {
        std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_reading_changes_only_its_own_copy() {
    let folder = Folder::new("copy");
    folder.put("profiles.json", b"one");
    // The store that serves the user holds its files open for writing.
    let writer = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(folder.0.join("profiles.json"))
        .unwrap();
    let files = SavedFiles::read_from(&folder.open(), &|_| Ok(())).unwrap();
    drop(writer);
    assert_eq!(
        files.read("profiles.json").unwrap().as_deref(),
        Some(&b"one"[..])
    );
    assert!(files.read("manual-overrides.json").unwrap().is_none());
    // What a migration writes stays in the copy.
    assert!(
        files
            .replace("profiles.json", Some(b"other"), b"two")
            .is_err()
    );
    files
        .replace("profiles.json", Some(b"one"), b"two")
        .unwrap();
    files.replace("backup.json", None, b"one").unwrap();
    assert_eq!(
        files.read("profiles.json").unwrap().as_deref(),
        Some(&b"two"[..])
    );
    assert_eq!(
        std::fs::read(folder.0.join("profiles.json")).unwrap(),
        b"one"
    );
    assert_eq!(folder.names(), ["profiles.json".to_owned()].into());
}

/// The journal is the store's own evidence, and reading it can publish a
/// pending roll, so the view neither reads nor reports it.
#[test]
fn a_reading_holds_no_journal() {
    let folder = Folder::new("journal");
    folder.put(JOURNAL_NAME, b"{}\n");
    let files = SavedFiles::read_from(&folder.open(), &|_| Ok(())).unwrap();
    assert!(files.read(JOURNAL_NAME).unwrap().is_none());
}

const JOURNAL_NAME: &str = "thermal-mutation.journal";

#[test]
fn an_untrusted_or_oversized_document_or_a_folder_in_its_place_is_refused() {
    let folder = Folder::new("refused");
    folder.put("profiles.json", b"one");
    let checked = Cell::new(0);
    let refuse = |_: &File| {
        checked.set(checked.get() + 1);
        Err(deny())
    };
    assert!(SavedFiles::read_from(&folder.open(), &refuse).is_err());
    assert_eq!(checked.get(), 1);

    folder.put("profiles.json", &vec![b' '; MAX_DOCUMENT as usize]);
    assert!(SavedFiles::read_from(&folder.open(), &|_| Ok(())).is_ok());
    folder.put("profiles.json", &vec![b' '; MAX_DOCUMENT as usize + 1]);
    assert!(SavedFiles::read_from(&folder.open(), &|_| Ok(())).is_err());

    std::fs::remove_file(folder.0.join("profiles.json")).unwrap();
    std::fs::create_dir(folder.0.join("profiles.json")).unwrap();
    assert!(SavedFiles::read_from(&folder.open(), &|_| Ok(())).is_err());
}

#[test]
fn a_second_name_for_a_document_is_refused() {
    let folder = Folder::new("link");
    folder.put("elsewhere", b"one");
    std::fs::hard_link(folder.0.join("elsewhere"), folder.0.join("profiles.json")).unwrap();
    assert!(SavedFiles::read_from(&folder.open(), &|_| Ok(())).is_err());
}
