//! Managed `FileNotFoundException` and `DirectoryNotFoundException`, the
//! only open failures .NET reports as a missing file or directory.
//!
//! Rust's `ErrorKind::NotFound` also folds in `ERROR_BAD_NETPATH`,
//! `ERROR_BAD_NET_NAME` and `ERROR_INVALID_DRIVE`, which .NET raises as other
//! `IOException`s, so a reader that treats absence as "nothing recorded" must
//! not use it: an unreachable share or drive is an observation failure.
use std::io;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};

/// `ERROR_FILE_NOT_FOUND` or `ERROR_PATH_NOT_FOUND` from the OS.
pub(super) fn is_missing(error: &io::Error) -> bool {
    error
        .raw_os_error()
        .and_then(|code| u32::try_from(code).ok())
        .is_some_and(|code| code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND)
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::is_missing;

    #[test]
    fn only_a_missing_file_or_directory_is_absent() {
        // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND
        for code in [2, 3] {
            assert!(is_missing(&io::Error::from_raw_os_error(code)), "{code}");
        }
        // ERROR_INVALID_DRIVE, ERROR_BAD_NETPATH and ERROR_BAD_NET_NAME are
        // NotFound to Rust but not to .NET; ERROR_ACCESS_DENIED and
        // ERROR_SHARING_VIOLATION are not absence either.
        for code in [15, 53, 67] {
            let error = io::Error::from_raw_os_error(code);
            assert_eq!(error.kind(), io::ErrorKind::NotFound, "{code}");
            assert!(!is_missing(&error), "{code}");
        }
        for code in [5, 32] {
            assert!(!is_missing(&io::Error::from_raw_os_error(code)), "{code}");
        }
        // A synthesized NotFound carries no OS code and proves nothing.
        assert!(!is_missing(&io::ErrorKind::NotFound.into()));
    }

    #[test]
    fn opening_a_missing_file_or_directory_reads_as_absent() {
        let root = std::env::temp_dir().join(format!("ob-absence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = std::fs::File::open(root.join("missing.json")).unwrap_err();
        let directory = std::fs::File::open(root.join("missing").join("missing.json")).unwrap_err();
        assert!(is_missing(&file) && is_missing(&directory));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
