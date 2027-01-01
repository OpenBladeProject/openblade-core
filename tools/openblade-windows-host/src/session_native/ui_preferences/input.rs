//! The two input readers' shared pieces: the `KeyboardInputBackend` members
//! as `KeyboardInputBackendJsonConverter` binds them, and the one-second poll
//! of the file by its length and write time (managed
//! `SpecialKeyBindingSource`, whose directory watcher keeps the same
//! one-second fallback).
use std::{
    fs,
    io::{self, Read as _},
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

use super::{Decoded, Json, MAXIMUM_BYTES, Preferences, Unreadable, scalars::int32_number};

/// Managed `SpecialKeyBindingSource.FallbackRefreshInterval`.
const POLL: Duration = Duration::from_secs(1);

/// `KeyboardInputBackend` after managed `Normalize`; Unknown is `None`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_native) enum KeyboardBackend {
    WindowsHook,
    RazerDriver,
}

/// The member `name` of bound input preferences, or `absent` when the file
/// has none:
/// - a string is read by `Enum.TryParse(ignoreCase: true)` (`enum_parse`);
/// - a number must be a 32-bit integer;
/// - `null` and anything undefined is Unknown.
pub(in crate::session_native) fn keyboard_backend(
    preferences: &Preferences<'_>,
    name: &str,
    absent: KeyboardBackend,
) -> Result<Option<KeyboardBackend>, Unreadable> {
    match preferences.member(name) {
        None => Ok(Some(absent)),
        Some(Json::Null) => Ok(None),
        Some(Json::Number(number)) => Ok(int32_number(number).and_then(normalize)),
        Some(Json::String(text)) => match text.decode() {
            Decoded::Text(text) => Ok(enum_parse(&text).and_then(normalize)),
            _ => Err(Unreadable),
        },
        // The converter fails on any other JSON type, so the bind did.
        Some(_) => Err(Unreadable),
    }
}

/// Managed `KeyboardInputBackend.Normalize`.
fn normalize(value: i32) -> Option<KeyboardBackend> {
    match value {
        1 => Some(KeyboardBackend::WindowsHook),
        2 => Some(KeyboardBackend::RazerDriver),
        _ => None,
    }
}

/// `Enum.TryParse(ignoreCase: true)` for `KeyboardInputBackend`:
/// - leading white space (`char.IsWhiteSpace`) is skipped;
/// - text that then starts with a digit or sign is one 32-bit integer with
///   optional trailing ASCII white space (`NumberStyles.AllowTrailingWhite`)
///   and then optional NULs, which .NET number parsing ignores at the end;
///   never comma-joined;
/// - anything else is comma-separated names, each trimmed and matched without
///   ASCII case, combined with OR; an empty or unknown name fails.
fn enum_parse(text: &str) -> Option<i32> {
    let text = text.trim_start();
    let first = text.chars().next()?;
    if first.is_ascii_digit() || first == '-' || first == '+' {
        // No name starts with a digit or sign, so a failed number fails.
        return text
            .trim_end_matches('\0')
            .trim_end_matches([' ', '\t', '\n', '\u{b}', '\u{c}', '\r'])
            .parse()
            .ok();
    }
    let mut value = 0;
    for part in text.split(',') {
        let part = part.trim();
        value |= if part.eq_ignore_ascii_case("Unknown") {
            0
        } else if part.eq_ignore_ascii_case("WindowsHook") {
            1
        } else if part.eq_ignore_ascii_case("RazerDriver") {
            2
        } else {
            return None;
        };
    }
    Some(value)
}

/// `preferences.json` polled once a second; a changed length or write time is
/// read again. A failed read keeps the last value, as managed does, and is
/// reported once until a read succeeds.
pub(in crate::session_native) struct PolledPreference<T> {
    path: PathBuf,
    parse: fn(Option<&[u8]>) -> Result<T, Unreadable>,
    unreadable: Box<dyn Fn() + Send>,
    signature: Option<(u64, SystemTime)>,
    value: T,
    next: Option<Instant>,
    failing: bool,
}

impl<T: Copy> PolledPreference<T> {
    /// `initial` stands until the first successful read.
    pub(in crate::session_native) fn new(
        path: PathBuf,
        initial: T,
        parse: fn(Option<&[u8]>) -> Result<T, Unreadable>,
        unreadable: Box<dyn Fn() + Send>,
    ) -> Self {
        Self {
            path,
            parse,
            unreadable,
            signature: None,
            value: initial,
            next: None,
            failing: false,
        }
    }

    pub(in crate::session_native) fn poll(&mut self, now: Instant) -> T {
        if self.next.is_some_and(|next| now < next) {
            return self.value;
        }
        self.next = Some(now + POLL);
        match self.read() {
            Ok(value) => {
                self.value = value;
                self.failing = false;
            }
            Err(Unreadable) => {
                if !self.failing {
                    (self.unreadable)();
                }
                self.failing = true;
            }
        }
        self.value
    }

    fn read(&mut self) -> Result<T, Unreadable> {
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.signature = None;
                return (self.parse)(None);
            }
            Err(_) => return Err(Unreadable),
        };
        let metadata = file.metadata().map_err(|_| Unreadable)?;
        let signature = (metadata.len(), metadata.modified().map_err(|_| Unreadable)?);
        if self.signature == Some(signature) && !self.failing {
            return Ok(self.value);
        }
        if metadata.len() > MAXIMUM_BYTES {
            return Err(Unreadable);
        }
        let mut content = Vec::new();
        file.take(MAXIMUM_BYTES + 1)
            .read_to_end(&mut content)
            .map_err(|_| Unreadable)?;
        let value = (self.parse)(Some(&content))?;
        self.signature = Some(signature);
        Ok(value)
    }
}
