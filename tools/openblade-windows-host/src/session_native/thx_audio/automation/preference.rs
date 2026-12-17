//! The per-user THX integration preference (managed
//! `UiPreferences.ThxAudioIntegrationEnabled`), read from the same
//! `preferences.json` the Tray writes. Only that member is read.
//!
//! Matching managed `UiPreferenceStore.LoadAsync`: a missing file, a file
//! without the member, a file over 1 MiB, malformed JSON and a member that is
//! not a JSON boolean are all `false`, as is a file that cannot be read (the
//! controller's catch, and `PreferencesObserved(null)`). The file may start
//! with a UTF-8 BOM, and the member matches case-insensitively
//! (`JsonSerializerDefaults.Web`). Of repeated members, whether their names
//! differ in case or not, the last one is read, and any one that is not a
//! boolean fails the read, as `System.Text.Json` binds each in turn. Arrays or
//! objects nested deeper than its `MaxDepth` read `false` too.
//!
//! Deliberate differences:
//! - Other members are not validated. Managed falls back to its defaults, and
//!   so to `false`, when any member of the whole preference record does not
//!   bind: a wrong JSON type, `null` or an undefined name for an enum, a
//!   number out of range, a malformed date, or a lone surrogate in a known
//!   string, at any depth. The managed vectors pin five such cases. Full
//!   parity is deferred to a shared fail-closed preference validator for THX,
//!   the function row and special keys, which comes before cutover.
//! - The watcher polls the file every second by its length and write time.
//!   Managed uses a directory watcher with the same one-second fallback.
use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, Visitor},
};
use std::{
    fmt, fs,
    io::{self, Read},
    path::Path,
    time::SystemTime,
};

/// Managed `UiPreferenceStore.MaximumFileSizeBytes`.
const MAXIMUM_BYTES: u64 = 1024 * 1024;
const MEMBER: &str = "thxAudioIntegrationEnabled";
/// Managed `JsonSerializerOptions.MaxDepth`, the `System.Text.Json` default:
/// the root object and every array or object nested in it count.
const MAXIMUM_DEPTH: usize = 64;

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
    within_depth(bytes) && serde_json::from_slice(bytes).is_ok_and(|Integration(enabled)| enabled)
}

/// Whether no array or object nests deeper than managed reads. This is a
/// separate pass because a serde skip that counts depth must visit every value,
/// and that rejects scalars managed skips unread in unknown members, such as
/// a lone surrogate or a number out of range. Only well-formed JSON needs the
/// right answer: the parse refuses the rest.
fn within_depth(bytes: &[u8]) -> bool {
    let mut depth = 0usize;
    let mut string = false;
    let mut escaped = false;
    for &byte in bytes {
        if string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => string = false,
                _ => (),
            }
            continue;
        }
        match byte {
            b'"' => string = true,
            b'[' | b'{' => {
                depth += 1;
                if depth > MAXIMUM_DEPTH {
                    return false;
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => (),
        }
    }
    true
}

/// The member of a preference object, read in file order: the last member
/// whose name matches it, `false` without one, and a failed read when any
/// matching one is not a boolean.
struct Integration(bool);

impl<'de> Deserialize<'de> for Integration {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members;
        impl<'de> Visitor<'de> for Members {
            type Value = Integration;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a preference object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut members: M) -> Result<Integration, M::Error> {
                let mut enabled = false;
                while let Some(name) = members.next_key::<String>()? {
                    if name.eq_ignore_ascii_case(MEMBER) {
                        enabled = members.next_value()?;
                    } else {
                        members.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Integration(enabled))
            }
        }
        deserializer.deserialize_map(Members)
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
