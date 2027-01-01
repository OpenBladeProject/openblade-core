//! The owned-hook evidence (managed `RazerKeyboardOwnedHookEvidence`):
//! `keyboard-driver-owned-{supervisor}.json` records only hooks the
//! supervised worker read back independently, as
//! `{"ProcessId":worker,"UpdatedAt":time,"Hooks":[base64...]}`.
//!
//! The worker rewrites it after each confirmed hook; the supervisor shrinks
//! it before each cleanup clear, so a process ended mid-cleanup stays
//! recoverable and an in-flight clear is never replayed. A refusal record
//! (process id 0) is one no reader accepts.
use std::fmt::Write as _;

use openblade_platform_windows::snap_tap::driver::{
    protocol::{self, HookRecord, Purpose},
    session::RecordFailed,
};
use serde_json::Value;

use super::files::Store;
use crate::session_native::{
    driver_journal::{self, MAXIMUM_DEPTH, MAXIMUM_LENGTH, Members},
    time::{self, Ticks},
};

/// Managed `PathFor(parentId)`'s file name.
pub(crate) fn name(supervisor: u32) -> String {
    format!("keyboard-driver-owned-{supervisor}.json")
}

/// Managed `Evidence`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Evidence {
    pub(crate) process_id: i32,
    pub(crate) updated_at: Ticks,
    pub(crate) hooks: Vec<HookRecord>,
}

/// Evidence that does not match what its reader expects, or cannot be read
/// (managed throws).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Invalid;

/// The record's bytes as managed `JsonSerializer` writes them.
pub(crate) fn encode(process_id: i32, updated_at: Ticks, hooks: &[HookRecord]) -> Vec<u8> {
    let mut text = format!(
        r#"{{"ProcessId":{process_id},"UpdatedAt":"{}","Hooks":["#,
        updated_at.offset_text()
    );
    for (index, hook) in hooks.iter().enumerate() {
        let separator = if index == 0 { "" } else { "," };
        let _ = write!(
            text,
            "{separator}\"{}\"",
            driver_journal::encode_base64(hook)
        );
    }
    text.push_str("]}");
    text.into_bytes()
}

/// A bound record before validation.
struct Bound {
    process_id: i32,
    updated_at: Ticks,
    hooks: Vec<Vec<u8>>,
}

/// `JsonSerializer.Deserialize<Evidence>`. Every member is required: a
/// record without one fails each reader's validation anyway.
fn bind(bytes: &[u8]) -> Result<Bound, Invalid> {
    if driver_journal::depth(bytes) > MAXIMUM_DEPTH {
        return Err(Invalid);
    }
    let members: Members = serde_json::from_slice(bytes).map_err(|_| Invalid)?;
    let process_id = driver_journal::integer(&members, "ProcessId", false)
        .map_err(|_| Invalid)?
        .ok_or(Invalid)?;
    let updated_at = match members.get("UpdatedAt").map_err(|_| Invalid)? {
        Some(Value::String(text)) => time::parse_offset(text).ok_or(Invalid)?,
        _ => return Err(Invalid),
    };
    let hooks = match members.get("Hooks").map_err(|_| Invalid)? {
        Some(Value::Array(records)) => records
            .iter()
            .map(|record| match record {
                Value::String(text) => driver_journal::base64(text).ok_or(Invalid),
                _ => Err(Invalid),
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(Invalid),
    };
    Ok(Bound {
        process_id,
        updated_at,
        hooks,
    })
}

/// Managed `IsValid`: written by `child` no earlier than `started_at`, at
/// most the purpose's hooks, each one of its owned records, no repeats.
fn validate(
    bound: Bound,
    child: i32,
    started_at: Ticks,
    purpose: Purpose,
) -> Result<Evidence, Invalid> {
    if bound.process_id != child
        || bound.updated_at < started_at
        || bound.hooks.len() > purpose.scan_codes().len()
    {
        return Err(Invalid);
    }
    let mut hooks: Vec<HookRecord> = Vec::with_capacity(bound.hooks.len());
    for record in &bound.hooks {
        let owned = protocol::decode_hook(record).is_some_and(|hook| hook.is_owned(purpose));
        let record: HookRecord = record.as_slice().try_into().map_err(|_| Invalid)?;
        if !owned || hooks.contains(&record) {
            return Err(Invalid);
        }
        hooks.push(record);
    }
    Ok(Evidence {
        process_id: bound.process_id,
        updated_at: bound.updated_at,
        hooks,
    })
}

fn read_file(store: &mut impl Store, name: &str) -> Result<Option<Bound>, Invalid> {
    match store.read(name, MAXIMUM_LENGTH) {
        Ok(Some(bytes)) => bind(&bytes).map(Some),
        Ok(None) => Ok(None),
        Err(_) => Err(Invalid),
    }
}

/// Managed `Read`: the supervised worker's own evidence, none when absent.
pub(crate) fn read(
    store: &mut impl Store,
    supervisor: u32,
    worker: u32,
    started_at: Ticks,
    purpose: Purpose,
) -> Result<Vec<HookRecord>, Invalid> {
    let child = i32::try_from(worker).map_err(|_| Invalid)?;
    match read_file(store, &name(supervisor))? {
        None => Ok(Vec::new()),
        Some(bound) => validate(bound, child, started_at, purpose).map(|evidence| evidence.hooks),
    }
}

/// Managed `ReadTerminatedOwner`: a terminated supervisor's evidence, which
/// must name a plausible worker and be no older than its journal.
pub(crate) fn read_terminated_owner(
    store: &mut impl Store,
    name: &str,
    journal_created_at: Ticks,
    purpose: Purpose,
) -> Result<Option<Evidence>, Invalid> {
    let Some(bound) = read_file(store, name)? else {
        return Ok(None);
    };
    if bound.process_id <= 0 {
        return Err(Invalid);
    }
    let child = bound.process_id;
    validate(bound, child, journal_created_at, purpose).map(Some)
}

/// Managed `WriteRefusal`.
pub(crate) fn write_refusal(store: &mut impl Store, name: &str, now: Ticks) -> std::io::Result<()> {
    store.replace(name, &encode(0, now, &[]))
}

/// Managed `Recorder(path, workerId)`: rewrites the evidence to the hooks
/// still to clear. If the rewrite fails, deleting the evidence also
/// prevents a replay, since the remaining hooks then refuse automatic
/// recovery; if both fail, the clear must not be submitted.
pub(crate) fn record_remaining(
    store: &mut impl Store,
    name: &str,
    worker: i32,
    now: Ticks,
    remaining: &[HookRecord],
) -> Result<(), RecordFailed> {
    if store.replace(name, &encode(worker, now, remaining)).is_ok() {
        return Ok(());
    }
    store.delete(name).map_err(|_| RecordFailed)
}
