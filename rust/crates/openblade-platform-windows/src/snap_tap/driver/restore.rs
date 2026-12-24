//! The guardian's owned-hook restoration after a worker exit (managed
//! `SnapTapDriverSupervisor.TryReconcileHooks`). The caller proves the
//! worker exited first; this clears only the hooks that worker owned,
//! confirms each clear by an independent read, and never synthesizes a key
//! release or resets the driver.
use super::{
    protocol::{self, CLEAR_HOOK_LENGTH, HookRecord, Purpose},
    session::RecordFailed,
    transport::{Error, Io, Transport},
};

/// The guardian's own transport: reads and the fixed clear records only.
pub trait Guardian {
    fn read_hooks(&mut self) -> Result<Vec<HookRecord>, Error>;
    fn clear_hook(&mut self, record: &[u8; CLEAR_HOOK_LENGTH]) -> Result<(), Error>;
}

impl<I: Io> Guardian for Transport<I> {
    fn read_hooks(&mut self) -> Result<Vec<HookRecord>, Error> {
        Transport::read_hooks(self)
    }

    fn clear_hook(&mut self, record: &[u8; CLEAR_HOOK_LENGTH]) -> Result<(), Error> {
        Transport::clear_hook(self, record)
    }
}

/// Why the hooks were left as they are (managed `failureReason`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// The table is not the one this worker could have left: refused
    /// before any clear.
    HookOwnershipChanged,
    /// A clear did not read back as the only change.
    HookCleanupUnconfirmed,
    /// Every owned hook is gone, but the unrelated records changed.
    RecoveryRequired,
}

impl Refusal {
    pub fn name(self) -> &'static str {
        match self {
            Self::HookOwnershipChanged => "HookOwnershipChanged",
            Self::HookCleanupUnconfirmed => "HookCleanupUnconfirmed",
            Self::RecoveryRequired => "RecoveryRequired",
        }
    }
}

/// A restoration that did not complete.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unrestored {
    /// The mutation gate could not be entered; nothing was read.
    Gate,
    Refused(Refusal),
    /// The evidence of the hooks still to clear could neither be written
    /// nor removed (managed `Recorder` throws): the clear it preceded was
    /// never submitted.
    Record,
    /// A request failed (managed throws); a clear may have run.
    Transport(Error),
}

impl From<Error> for Unrestored {
    fn from(error: Error) -> Self {
        Self::Transport(error)
    }
}

/// Clears exactly the owned hooks of `purpose` still present, under the
/// mutation gate `enter` holds throughout.
///
/// `baseline` is the table before the worker's setup; `confirmed_owned`,
/// when the journal has it, bounds which purpose records may be present.
/// Before each clear, `record_remaining` gets the owned records still to
/// clear without this one, so a process ended mid-cleanup stays
/// recoverable and an in-flight clear is never replayed. A recorder that
/// fails stops before that clear. `set_pending` brackets each submission.
pub fn reconcile_hooks<G: Guardian, Gate>(
    guardian: &mut G,
    baseline: &[impl AsRef<[u8]>],
    purpose: Purpose,
    confirmed_owned: Option<&[HookRecord]>,
    enter: impl FnOnce() -> Result<Gate, ()>,
    mut record_remaining: impl FnMut(&[HookRecord]) -> Result<(), RecordFailed>,
    mut set_pending: impl FnMut(bool),
) -> Result<(), Unrestored> {
    let _gate = enter().map_err(|()| Unrestored::Gate)?;
    let mut hooks = guardian.read_hooks()?;
    if baseline
        .iter()
        .any(|record| is_purpose(record.as_ref(), purpose))
        || !same_unowned_hooks(baseline, &hooks, purpose)
        || purpose.scan_codes().iter().any(|&scan| {
            let owned = owned(scan, purpose);
            hooks.iter().filter(|record| **record == owned).count() > 1
        })
        || confirmed_owned.is_some_and(|confirmed| {
            hooks
                .iter()
                .filter(|record| is_purpose(record.as_slice(), purpose))
                .any(|record| !confirmed.contains(record))
        })
    {
        return Err(Unrestored::Refused(Refusal::HookOwnershipChanged));
    }
    // The independently observed disjoint records, which may have changed
    // since the session started; each clear must leave them byte-exact.
    let current_unowned: Vec<HookRecord> = hooks
        .iter()
        .filter(|record| !is_purpose(record.as_slice(), purpose))
        .copied()
        .collect();
    let mut remaining: Vec<HookRecord> = hooks
        .iter()
        .filter(|record| is_purpose(record.as_slice(), purpose))
        .copied()
        .collect();
    for &scan in purpose.scan_codes() {
        let owned = owned(scan, purpose);
        if !hooks.contains(&owned) {
            continue;
        }
        remaining.retain(|record| *record != owned);
        record_remaining(&remaining).map_err(|RecordFailed| Unrestored::Record)?;
        let Some(clear) = protocol::encode_clear_hook(scan, purpose) else {
            unreachable!("every purpose scan code encodes");
        };
        set_pending(true);
        guardian.clear_hook(&clear)?;
        hooks = guardian.read_hooks()?;
        set_pending(false);
        if hooks.contains(&owned)
            || !same_records(
                current_unowned.iter().map(|record| record.as_slice()),
                hooks
                    .iter()
                    .filter(|record| !is_canonical(record.as_slice(), purpose))
                    .map(|record| record.as_slice()),
            )
            || hooks.iter().any(|record| {
                is_purpose(record.as_slice(), purpose) && !is_canonical(record.as_slice(), purpose)
            })
        {
            return Err(Unrestored::Refused(Refusal::HookCleanupUnconfirmed));
        }
    }
    if same_records(
        current_unowned.iter().map(|record| record.as_slice()),
        hooks.iter().map(|record| record.as_slice()),
    ) {
        Ok(())
    } else {
        Err(Unrestored::Refused(Refusal::RecoveryRequired))
    }
}

fn owned(scan: u16, purpose: Purpose) -> HookRecord {
    let Some(record) = protocol::encode_hook(scan, purpose) else {
        unreachable!("every purpose scan code encodes");
    };
    record
}

/// Managed `SameUnownedHooks`: apart from both features' canonical
/// records, the table is the baseline.
pub fn same_unowned_hooks(
    baseline: &[impl AsRef<[u8]>],
    current: &[HookRecord],
    purpose: Purpose,
) -> bool {
    let other = if purpose == Purpose::SnapTap {
        Purpose::FunctionRow
    } else {
        Purpose::SnapTap
    };
    same_records(
        baseline
            .iter()
            .map(AsRef::as_ref)
            .filter(|record| !is_canonical(record, other)),
        current
            .iter()
            .map(|record| record.as_slice())
            .filter(|record| !is_canonical(record, purpose) && !is_canonical(record, other)),
    )
}

/// The same records with the same multiplicity, in any order.
fn same_records<'a>(
    baseline: impl Iterator<Item = &'a [u8]>,
    current: impl Iterator<Item = &'a [u8]>,
) -> bool {
    let mut remaining: Vec<&[u8]> = current.collect();
    for record in baseline {
        let Some(index) = remaining.iter().position(|candidate| *candidate == record) else {
            return false;
        };
        remaining.remove(index);
    }
    remaining.is_empty()
}

fn is_canonical(record: &[u8], purpose: Purpose) -> bool {
    protocol::decode_hook(record).is_some_and(|hook| hook.is_owned(purpose))
}

fn is_purpose(record: &[u8], purpose: Purpose) -> bool {
    protocol::decode_hook(record).is_some_and(|hook| hook.is_purpose(purpose))
}
