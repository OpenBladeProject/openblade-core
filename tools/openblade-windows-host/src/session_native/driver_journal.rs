//! The Razer-driver helper's ownership journals, which the Windows-hook roles
//! read before they install a hook (managed `DriverOwnershipJournalReader`).
//!
//! The driver helper journals its subscription in
//! `function-row-driver-ownership.json`, or in `snaptap-driver-ownership.json`
//! for SnapTap and for a combined or legacy session, and deletes the journal
//! after confirmed cleanup. A journal admits a Windows hook only when it
//! excludes the hook's feature or comes from a strictly earlier Windows boot,
//! whose subscriptions cannot have survived (`AllowsWindowsBackend`).
//!
//! The reader binds the journal as managed `JsonSerializer` binds
//! `SnapTapDriverSupervisor.OwnershipJournal` and validates it as managed
//! `Read` does. A journal it cannot read, bind or validate, and a boot
//! identity it cannot read, leave ownership `Unobservable`, which refuses the
//! hook. Where the binding cannot match managed exactly it refuses more, never
//! less: a repeated journal member, which managed binds as the last; a
//! `CreatedAt` without an offset, which managed binds in local time, or in a
//! form `DateTimeOffset` parses more loosely; and invalid UTF-8 or a lone
//! surrogate escape in a member STJ skips. The readers never change or delete
//! a journal; only the driver supervisor reconciles them.
use std::{fmt, fs, io, os::windows::fs::OpenOptionsExt, path::Path};

use serde::de::{self, Deserialize, Deserializer, MapAccess};
use serde_json::Value;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use super::{
    absence,
    time::{self, Ticks},
};

/// SnapTap's journal, and the combined or legacy session's.
pub(super) const SNAP_TAP: &str = "snaptap-driver-ownership.json";
/// The function row's own journal.
pub(super) const FUNCTION_ROW: &str = "function-row-driver-ownership.json";
/// Managed `MaximumLength`, which the owned-hook evidence shares.
pub(super) const MAXIMUM_LENGTH: u64 = 131_072;
/// `JsonReaderOptions.MaxDepth`'s default; the root is depth one.
pub(super) const MAXIMUM_DEPTH: usize = 64;
/// Managed `RazerSnapTapDriverProtocol.HookRecordLength`.
const HOOK_RECORD_LENGTH: usize = 0x124;
/// Managed `RazerSnapTapDriverProtocol.MaximumHookEnumerationCount`.
const MAXIMUM_HOOKS: usize = 256;

/// Managed `KeyboardDriverFeatures`. A journal binds any 32-bit value, and
/// validation admits only the journal file's own sets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Features(pub(crate) i32);

#[cfg_attr(not(test), allow(dead_code))]
impl Features {
    pub(crate) const SNAP_TAP: Self = Self(1);
    pub(crate) const FUNCTION_ROW: Self = Self(2);
    pub(crate) const BOTH: Self = Self(3);

    pub(crate) fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

/// Managed `SnapTapDriverSupervisor.OwnershipJournal`, validated. The
/// Windows-hook roles read only the features and the boot; the hooks, the
/// writer and the latch are the driver supervisor's evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct OwnershipJournal {
    pub(super) boot_identity: String,
    pub(super) baseline_hooks: Vec<Vec<u8>>,
    pub(super) features: Features,
    pub(super) supervisor_process_id: Option<i32>,
    pub(super) created_at: Option<Ticks>,
    pub(super) latched: bool,
}

/// A journal that could not be read, bound or validated: managed's
/// observation exceptions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Unreadable;

/// Managed `Read` of the journal `name`: `None` when the file or its
/// directory is missing. Writers are shut out while it reads, as managed's
/// `FileShare.Read` does.
pub(super) fn read(
    directory: &Path,
    name: &str,
    now: Ticks,
) -> Result<Option<OwnershipJournal>, Unreadable> {
    use std::io::Read as _;
    let opening = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(directory.join(name));
    let Some(file) = opened(opening)? else {
        return Ok(None);
    };
    if file.metadata().map_err(|_| Unreadable)?.len() > MAXIMUM_LENGTH {
        return Err(Unreadable);
    }
    let mut bytes = Vec::new();
    file.take(MAXIMUM_LENGTH + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Unreadable)?;
    if bytes.len() as u64 > MAXIMUM_LENGTH {
        return Err(Unreadable);
    }
    bind(name, &bytes, now).map(Some)
}

/// The journal's open: absent only when the file or its directory is
/// missing; any other failure, an unreachable share or drive included, leaves
/// the journal unreadable.
fn opened<T>(opening: io::Result<T>) -> Result<Option<T>, Unreadable> {
    match opening {
        Ok(file) => Ok(Some(file)),
        Err(error) if absence::is_missing(&error) => Ok(None),
        Err(_) => Err(Unreadable),
    }
}

/// `JsonSerializer.Deserialize<OwnershipJournal>` and `Read`'s validation of
/// the journal named `name`.
pub(super) fn bind(name: &str, bytes: &[u8], now: Ticks) -> Result<OwnershipJournal, Unreadable> {
    if depth(bytes) > MAXIMUM_DEPTH {
        return Err(Unreadable);
    }
    // JSON null binds no journal, and anything but an object is none.
    let members: Members = serde_json::from_slice(bytes).map_err(|_| Unreadable)?;
    let journal = OwnershipJournal {
        boot_identity: text(&members, "BootIdentity")?.ok_or(Unreadable)?,
        baseline_hooks: hooks(&members)?.ok_or(Unreadable)?,
        // A journal from before the feature split is SnapTap's.
        features: Features(integer(&members, "Features", false)?.unwrap_or(1)),
        supervisor_process_id: integer(&members, "SupervisorProcessId", true)?,
        created_at: match members.get("CreatedAt")? {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(time::parse_offset(text).ok_or(Unreadable)?),
            Some(_) => return Err(Unreadable),
        },
        latched: match members.get("Latched")? {
            None => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err(Unreadable),
        },
    };
    let valid = in_scope(name, journal.features)
        && time::parse_boot(Some(&journal.boot_identity), now).is_some()
        && journal.supervisor_process_id.is_none_or(|id| id > 0)
        && journal.supervisor_process_id.is_none() == journal.created_at.is_none()
        && journal.baseline_hooks.len() <= MAXIMUM_HOOKS
        && journal
            .baseline_hooks
            .iter()
            .all(|record| record.len() == HOOK_RECORD_LENGTH);
    valid.then_some(journal).ok_or(Unreadable)
}

/// The journal object's members in document order, duplicates kept.
pub(super) struct Members(Vec<(String, Value)>);

impl Members {
    /// The member `name`. STJ converts every occurrence of a repeated member
    /// and keeps the last, so an invalid earlier one throws; refusing any
    /// repeated journal member refuses at least that much. Repeats of a
    /// member STJ skips stay admitted, as there.
    pub(super) fn get(&self, name: &str) -> Result<Option<&Value>, Unreadable> {
        let mut found = self.0.iter().filter(|(key, _)| key == name);
        match (found.next(), found.next()) {
            (_, Some(_)) => Err(Unreadable),
            (member, None) => Ok(member.map(|(_, value)| value)),
        }
    }
}

impl<'de> Deserialize<'de> for Members {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Members;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Members, A::Error> {
                let mut members = Vec::new();
                while let Some(member) = map.next_entry()? {
                    members.push(member);
                }
                Ok(Members(members))
            }
        }
        deserializer.deserialize_map(Visitor)
    }
}

/// Managed `SnapTapDriverSupervisor.IsValidOwnershipJournalScope`.
fn in_scope(name: &str, features: Features) -> bool {
    match name {
        SNAP_TAP => features == Features::SNAP_TAP || features == Features::BOTH,
        FUNCTION_ROW => features == Features::FUNCTION_ROW,
        _ => false,
    }
}

/// A string member; JSON null and a missing member bind null.
fn text(members: &Members, name: &str) -> Result<Option<String>, Unreadable> {
    match members.get(name)? {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(Unreadable),
    }
}

/// A 32-bit integer member; JSON null binds only when `nullable`.
pub(super) fn integer(
    members: &Members,
    name: &str,
    nullable: bool,
) -> Result<Option<i32>, Unreadable> {
    match members.get(name)? {
        None => Ok(None),
        Some(Value::Null) if nullable => Ok(None),
        Some(Value::Number(number)) => number
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .map(Some)
            .ok_or(Unreadable),
        Some(_) => Err(Unreadable),
    }
}

/// `BaselineHooks`: base64 strings. A null record binds as an empty one,
/// which validation refuses as it refuses managed's null.
fn hooks(members: &Members) -> Result<Option<Vec<Vec<u8>>>, Unreadable> {
    match members.get("BaselineHooks")? {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(records)) => records
            .iter()
            .map(|record| match record {
                Value::String(text) => base64(text).ok_or(Unreadable),
                Value::Null => Ok(Vec::new()),
                _ => Err(Unreadable),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(Unreadable),
    }
}

/// A byte array as STJ writes it: standard base64 with padding. Only the
/// driver supervisor writes journals and evidence.
#[cfg(feature = "agent-snap-tap-windows-v1")]
pub(super) fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = chunk.iter().enumerate().fold(0u32, |value, (index, byte)| {
            value | u32::from(*byte) << (16 - 8 * index)
        });
        for index in 0..4 {
            text.push(if index <= chunk.len() {
                char::from(ALPHABET[(value >> (18 - 6 * index) & 0x3F) as usize])
            } else {
                '='
            });
        }
    }
    text
}

/// `System.Buffers.Text.Base64` as STJ decodes a byte array: the standard
/// alphabet with padding, ignoring space, tab, carriage return and line feed.
/// Unused bits must be zero.
pub(super) fn base64(text: &str) -> Option<Vec<u8>> {
    let symbols: Vec<u8> = text
        .bytes()
        .filter(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        .collect();
    let (quads, rest) = symbols.as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }
    let last = quads.len().saturating_sub(1);
    let mut bytes = Vec::with_capacity(symbols.len() / 4 * 3);
    for (index, quad) in quads.iter().enumerate() {
        let padding = quad.iter().rev().take_while(|byte| **byte == b'=').count();
        if padding > 2 || (padding > 0 && index != last) {
            return None;
        }
        let mut value = 0u32;
        for &symbol in &quad[..4 - padding] {
            value = value << 6 | u32::from(sextet(symbol)?);
        }
        let decoded = (value << (6 * padding)).to_be_bytes();
        let kept = 3 - padding;
        if decoded[1 + kept..].iter().any(|byte| *byte != 0) {
            return None;
        }
        bytes.extend_from_slice(&decoded[1..=kept]);
    }
    Some(bytes)
}

fn sextet(symbol: u8) -> Option<u8> {
    match symbol {
        b'A'..=b'Z' => Some(symbol - b'A'),
        b'a'..=b'z' => Some(symbol - b'a' + 26),
        b'0'..=b'9' => Some(symbol - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// The deepest nesting of objects and arrays outside strings.
pub(super) fn depth(bytes: &[u8]) -> usize {
    let (mut depth, mut deepest) = (0usize, 0usize);
    let (mut string, mut escaped) = (false, false);
    for &byte in bytes {
        if string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => string = true,
            b'{' | b'[' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// Managed `IsLaterBoot`: both boots are valid and the current one is
/// strictly later.
pub(super) fn is_later_boot(previous: &str, current: &str, now: Ticks) -> bool {
    matches!(
        (time::parse_boot(Some(previous), now), time::parse_boot(Some(current), now)),
        (Some(previous), Some(current)) if current > previous
    )
}

/// A Windows-hook role's key set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Feature {
    #[cfg_attr(not(feature = "agent-snap-tap-windows-v1"), allow(dead_code))]
    SnapTap,
    #[cfg_attr(not(feature = "agent-function-row-v1"), allow(dead_code))]
    FunctionRow,
}

/// What the journals leave to a Windows-hook role.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Journal {
    /// No journal may own the feature's keys.
    Clear,
    /// A journal of this boot, or of a boot not provably earlier, may own them.
    Owned,
    /// A journal or the boot identity could not be read.
    Unobservable,
}

/// Managed `AllowsWindowsBackend`. The SnapTap file can hold a combined or
/// legacy session, so the function row reads it too; a row-only journal
/// cannot own A/D, so SnapTap reads only its own. `boot` is read only when a
/// journal names the feature.
pub(super) fn inspect(
    directory: &Path,
    feature: Feature,
    boot: impl FnOnce() -> Option<String>,
    now: Ticks,
) -> Journal {
    let (names, wanted): (&[&str], _) = match feature {
        Feature::SnapTap => (&[SNAP_TAP], Features::SNAP_TAP),
        Feature::FunctionRow => (&[FUNCTION_ROW, SNAP_TAP], Features::FUNCTION_ROW),
    };
    let mut previous_boots = Vec::new();
    for name in names {
        match read(directory, name, now) {
            Ok(Some(journal)) if journal.features.intersects(wanted) => {
                previous_boots.push(journal.boot_identity);
            }
            Ok(_) => {}
            Err(Unreadable) => return Journal::Unobservable,
        }
    }
    if previous_boots.is_empty() {
        return Journal::Clear;
    }
    let Some(current) = boot() else {
        return Journal::Unobservable;
    };
    if previous_boots
        .iter()
        .all(|previous| is_later_boot(previous, &current, now))
    {
        Journal::Clear
    } else {
        Journal::Owned
    }
}

#[cfg(test)]
pub(in crate::session_native) mod tests;
