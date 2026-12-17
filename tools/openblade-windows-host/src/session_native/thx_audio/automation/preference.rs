//! The per-user THX integration preference (managed
//! `UiPreferences.ThxAudioIntegrationEnabled`), read from the same
//! `preferences.json` the Tray writes. Only that member is read.
//!
//! Matching managed `UiPreferenceStore.LoadAsync`: a missing file, a file
//! without the member, a file over 1 MiB, malformed JSON and a member that is
//! not a JSON boolean are all `false`, as is a file that cannot be read (the
//! controller's catch, and `PreferencesObserved(null)`). The file may start
//! with a UTF-8 BOM, and the member matches case-insensitively
//! (`JsonSerializerDefaults.Web`).
//!
//! Deliberate differences:
//! - Other members are not validated. Managed falls back to its defaults, and
//!   so to `false`, when any member of the whole preference record is
//!   malformed.
//! - Two members whose names differ only in case read as `false`.
//! - The watcher polls the file every second by its length and write time.
//!   Managed uses a directory watcher with the same one-second fallback.
use serde_json::Value;
use std::{
    fs,
    io::{self, Read},
    path::Path,
    time::SystemTime,
};

/// Managed `UiPreferenceStore.MaximumFileSizeBytes`.
const MAXIMUM_BYTES: u64 = 1024 * 1024;
const MEMBER: &str = "thxAudioIntegrationEnabled";

/// The preference a file's content selects; `None` is a missing file.
pub(in crate::session_native::thx_audio) fn parse(content: Option<&[u8]>) -> bool {
    let Some(mut bytes) = content else {
        return false;
    };
    if bytes.len() as u64 > MAXIMUM_BYTES {
        return false;
    }
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        bytes = rest;
    }
    let Ok(Value::Object(object)) = serde_json::from_slice(bytes) else {
        return false;
    };
    let mut matching = object
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case(MEMBER));
    match (matching.next(), matching.next()) {
        (Some((_, Value::Bool(enabled))), None) => *enabled,
        _ => false,
    }
}

/// A fresh read: managed constructs a new store and loads it for each check.
pub(in crate::session_native::thx_audio) fn read(path: &Path) -> bool {
    content(path).is_ok_and(|content| parse(content.as_deref()))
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
            Ok(Some(parse(content.as_deref())))
        });
        read.unwrap_or_else(|_| {
            self.signature = None;
            Some(false)
        })
    }
}
