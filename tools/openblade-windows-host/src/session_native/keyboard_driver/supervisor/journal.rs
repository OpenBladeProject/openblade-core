//! The supervisor's side of the ownership journals (managed
//! `SnapTapDriverSupervisor.OwnershipJournal` and its latch): the record it
//! creates before the first worker, and the latch that marks a journal left
//! for explicit recovery so a later start cannot mistake it for an owner
//! terminated before its own reconciliation. The readers are
//! `driver_journal`'s.
use std::fmt::Write as _;

use openblade_platform_windows::snap_tap::driver::protocol::HookRecord;

use super::{super::worker, evidence, files::Store, policy::LATCH_MARK_ATTEMPTS};
use crate::session_native::{
    driver_journal::{self, Features, MAXIMUM_LENGTH, OwnershipJournal},
    snap_tap::status::string as json_string,
    time::Ticks,
};

/// Managed's journal file for the admitted features.
pub(crate) fn name(features: Features) -> &'static str {
    if features.intersects(Features::SNAP_TAP) {
        driver_journal::SNAP_TAP
    } else {
        driver_journal::FUNCTION_ROW
    }
}

/// The journal's bytes as managed `JsonSerializer` writes the record.
pub(crate) fn encode(journal: &OwnershipJournal) -> Vec<u8> {
    let mut text = String::with_capacity(160 + journal.baseline_hooks.len() * 400);
    let _ = write!(
        text,
        r#"{{"BootIdentity":{},"BaselineHooks":["#,
        json_string(&journal.boot_identity)
    );
    for (index, hook) in journal.baseline_hooks.iter().enumerate() {
        let separator = if index == 0 { "" } else { "," };
        let _ = write!(
            text,
            "{separator}\"{}\"",
            driver_journal::encode_base64(hook)
        );
    }
    let _ = write!(
        text,
        r#"],"Features":{},"SupervisorProcessId":{},"CreatedAt":{},"Latched":{}}}"#,
        journal.features.0,
        journal
            .supervisor_process_id
            .map_or_else(|| "null".to_owned(), |id| id.to_string()),
        journal.created_at.map_or_else(
            || "null".to_owned(),
            |at| format!("\"{}\"", at.offset_text())
        ),
        journal.latched,
    );
    text.into_bytes()
}

/// A new journal for this supervisor.
pub(crate) fn create(
    boot_identity: &str,
    baseline: &[HookRecord],
    features: Features,
    supervisor: i32,
    now: Ticks,
) -> OwnershipJournal {
    OwnershipJournal {
        boot_identity: boot_identity.to_owned(),
        baseline_hooks: baseline.iter().map(|hook| hook.to_vec()).collect(),
        features,
        supervisor_process_id: Some(supervisor),
        created_at: Some(now),
        latched: false,
    }
}

/// Managed `DriverOwnershipJournalReader.Read` through the store.
pub(crate) fn read(
    store: &mut impl Store,
    name: &str,
    now: Ticks,
) -> Result<Option<OwnershipJournal>, driver_journal::Unreadable> {
    match store.read(name, MAXIMUM_LENGTH) {
        Ok(Some(bytes)) => driver_journal::bind(name, &bytes, now).map(Some),
        Ok(None) => Ok(None),
        Err(_) => Err(driver_journal::Unreadable),
    }
}

/// Managed `MarkJournalLatched`: retries briefly, then fails closed with a
/// refusal record in the owner's evidence, and as a last resort deletes the
/// evidence, so any remaining OpenBlade hook still refuses.
pub(crate) fn mark_latched(
    store: &mut impl Store,
    name: &str,
    evidence_name: &str,
    now: Ticks,
    sleep: &mut impl FnMut(u32),
) -> bool {
    if write_latch(store, name, true, now, sleep) {
        return true;
    }
    if evidence::write_refusal(store, evidence_name, now).is_err() {
        let _ = store.delete(&format!("{evidence_name}.tmp"));
        let _ = store.delete(evidence_name);
    }
    false
}

/// Managed `ClearJournalLatch`: reopens a journal this supervisor latched
/// before an uncertain cleanup that then passed every resume check. A
/// failure leaves it latched.
pub(crate) fn clear_latch(
    store: &mut impl Store,
    name: &str,
    now: Ticks,
    sleep: &mut impl FnMut(u32),
) -> bool {
    write_latch(store, name, false, now, sleep)
}

fn write_latch(
    store: &mut impl Store,
    name: &str,
    latched: bool,
    now: Ticks,
    sleep: &mut impl FnMut(u32),
) -> bool {
    for attempt in 0..LATCH_MARK_ATTEMPTS {
        let written = match read(store, name, now) {
            // A missing journal is latched, never open.
            Ok(None) => return latched,
            Ok(Some(journal)) if journal.latched == latched => return true,
            Ok(Some(journal)) => store
                .replace(name, &encode(&OwnershipJournal { latched, ..journal }))
                .is_ok(),
            Err(_) => false,
        };
        if written {
            return true;
        }
        if attempt + 1 < LATCH_MARK_ATTEMPTS {
            sleep(50);
        }
    }
    let _ = store.delete(&format!("{name}.tmp"));
    false
}

/// A same-boot journal's terminated owner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TerminatedOwner {
    /// The owner's evidence file.
    pub(crate) evidence: String,
    /// The hooks its worker evidenced, none without evidence.
    pub(crate) hooks: Vec<HookRecord>,
    /// That worker, 0 without evidence.
    pub(crate) worker: i32,
}

/// Managed `TryReadTerminatedOwner` with its caller's same-boot check: a
/// journal of this boot (`boot`), unlatched, whose
/// supervisor no longer runs was left by an owner terminated before its own
/// reconciliation. Its hooks come only from that owner's worker evidence;
/// none is needed when no OpenBlade hook remains, and reconciliation
/// refuses any hook the evidence does not name. `is_live_since` reports a
/// process with that id started no later than the time given.
pub(crate) fn terminated_owner(
    store: &mut impl Store,
    previous: &OwnershipJournal,
    boot: &str,
    current: u32,
    mut is_live_since: impl FnMut(i32, Ticks) -> bool,
) -> Option<TerminatedOwner> {
    if previous.boot_identity != boot {
        return None;
    }
    let owner = previous
        .supervisor_process_id
        .filter(|owner| !previous.latched && *owner > 0 && owner.cast_unsigned() != current)?;
    let created_at = previous.created_at?;
    if is_live_since(owner, created_at) {
        return None;
    }
    let name = evidence::name(owner.cast_unsigned());
    let purpose = worker::purpose(previous.features)?;
    let evidence = evidence::read_terminated_owner(store, &name, created_at, purpose).ok()?;
    if let Some(evidence) = &evidence
        && is_live_since(evidence.process_id, evidence.updated_at)
    {
        return None;
    }
    Some(match evidence {
        Some(evidence) => TerminatedOwner {
            evidence: name,
            hooks: evidence.hooks,
            worker: evidence.process_id,
        },
        None => TerminatedOwner {
            evidence: name,
            hooks: Vec::new(),
            worker: 0,
        },
    })
}
