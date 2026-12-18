//! Presence of the Razer-driver helper's ownership journals, which the
//! Windows-hook roles read before they install a hook (managed
//! `DriverOwnershipJournalReader.AllowsWindowsBackend`).
//!
//! The driver helper journals its subscription in
//! `function-row-driver-ownership.json`, or in `snaptap-driver-ownership.json`
//! for SnapTap and for a combined or legacy session, and deletes the journal
//! after confirmed cleanup. A journal that is still present may own the keys.
//!
//! Managed parses each journal and still admits the Windows hook when the
//! journal excludes the feature or comes from a strictly earlier Windows
//! boot. The native readers are stricter: any journal that exists, or whose
//! existence cannot be observed, refuses the hook. They never read, change or
//! delete a journal; only the driver supervisor reconciles them.
use std::{io, path::Path};

/// SnapTap's journal, and the combined or legacy session's.
pub(super) const SNAP_TAP: &str = "snaptap-driver-ownership.json";
/// The function row's own journal.
#[cfg_attr(not(feature = "agent-function-row-v1"), allow(dead_code))]
pub(super) const FUNCTION_ROW: &str = "function-row-driver-ownership.json";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Journal {
    Clear,
    Present,
    Unobservable,
}

/// The first journal of `names` in `directory` that exists or cannot be
/// observed, in that order.
pub(super) fn inspect(directory: &Path, names: &[&str]) -> Journal {
    for name in names {
        match std::fs::symlink_metadata(directory.join(name)) {
            // A missing directory is also no journal, as in managed.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Journal::Unobservable,
            Ok(_) => return Journal::Present,
        }
    }
    Journal::Clear
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_journal_present_or_unobservable_refuses() {
        let directory =
            std::env::temp_dir().join(format!("openblade-driver-journal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        assert_eq!(inspect(&directory, &[SNAP_TAP]), Journal::Clear);
        std::fs::create_dir_all(&directory).unwrap();
        assert_eq!(
            inspect(&directory, &[SNAP_TAP, FUNCTION_ROW]),
            Journal::Clear
        );
        std::fs::write(directory.join(FUNCTION_ROW), b"{}").unwrap();
        assert_eq!(inspect(&directory, &[SNAP_TAP]), Journal::Clear);
        assert_eq!(
            inspect(&directory, &[SNAP_TAP, FUNCTION_ROW]),
            Journal::Present
        );
        // A name Windows cannot look up is no proof of absence.
        assert_eq!(
            inspect(&directory, &["bad\0name", FUNCTION_ROW]),
            Journal::Unobservable
        );
        assert_eq!(inspect(&directory, &[]), Journal::Clear);
        let _ = std::fs::remove_dir_all(directory);
    }
}
