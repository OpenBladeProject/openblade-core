//! The per-user THX integration preference (managed
//! `UiPreferences.ThxAudioIntegrationEnabled`), read from the same
//! `preferences.json` the Tray writes, through the shared preference read
//! (`ui_preferences`).
//!
//! The controller's fresh read (`read`) is managed `UiPreferenceStore.LoadAsync`:
//! the whole `UiPreferences` record must bind, or the preference is `false`.
//! The coordinator's watch (`Watch`) is managed
//! `SpecialKeyBindingSource.PreferencesObserved`, which binds only the input
//! members and reports `false` for a failed read. A missing file, a file
//! without the member and a file that cannot be read are `false` in both.
//!
//! Deliberate difference: the watcher polls the file every second by its
//! length and write time. Managed uses a directory watcher with the same
//! one-second fallback.
use std::{
    fs,
    io::{self, Read as _},
    path::Path,
    time::SystemTime,
};

use crate::session_native::ui_preferences::{MAXIMUM_BYTES, Read, bind};

const MEMBER: &str = "thxAudioIntegrationEnabled";

/// The preference a file's content selects as `read` binds it; `None` is a
/// missing file.
pub(in crate::session_native::thx_audio) fn parse(content: Option<&[u8]>, read: Read) -> bool {
    bind(content, read).is_ok_and(|preferences| preferences.enabled(MEMBER))
}

/// A fresh read: managed constructs a new store and loads it for each check.
pub(in crate::session_native::thx_audio) fn read(path: &Path) -> bool {
    content(path).is_ok_and(|content| parse(content.as_deref(), Read::Preferences))
}

/// The file's content, bounded one byte past the limit, or `None` for a
/// missing file.
fn content(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut content = Vec::new();
    file.take(MAXIMUM_BYTES + 1).read_to_end(&mut content)?;
    Ok(Some(content))
}

/// The file's length and write time, or `None` for a missing file.
fn signature(path: &Path) -> io::Result<Option<(u64, SystemTime)>> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some((metadata.len(), metadata.modified()?))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Managed `SpecialKeyBindingSource.PreferencesObserved` for this member: the
/// first poll, a changed file, and every failed read until one succeeds
/// report the preference.
#[derive(Default)]
pub(in crate::session_native::thx_audio) struct Watch {
    signature: Option<Option<(u64, SystemTime)>>,
}

impl Watch {
    /// The preference to report, or `None` when the file did not change.
    pub(in crate::session_native::thx_audio) fn poll(&mut self, path: &Path) -> Option<bool> {
        let read = signature(path).and_then(|signature| {
            if self.signature == Some(signature) {
                return Ok(None);
            }
            let content = content(path)?;
            self.signature = Some(signature);
            Ok(Some(parse(content.as_deref(), Read::Input)))
        });
        read.unwrap_or_else(|_| {
            self.signature = None;
            Some(false)
        })
    }
}
