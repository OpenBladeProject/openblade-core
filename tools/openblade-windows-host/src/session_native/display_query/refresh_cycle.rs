//! Fn+R: managed `Blade18FnActionExecutor.CycleRefreshRateAsync` over the
//! Display endpoint's refresh-rate write.
//!
//! One read picks the next fixed option of the internal display
//! (`Snapshot::next_fixed_refresh`), and `refresh_write`'s attempt validates,
//! submits and confirms it. As in managed, which uses the
//! `DisplayProfileApplier` rather than the `DisplayAutomationCoordinator`,
//! this is not a manual display operation: it sets no manual hold and leaves
//! display automation as it was (`Recovery::begin_step`).
//!
//! The display operation gate is held from the read to the readback, so the
//! option is chosen from the state it changes. The power context is taken
//! before the read, and the write fence refuses a submission once it moved.
//!
//! The same read resolves what an earlier unconfirmed cycle left in doubt
//! (`write::resolve_step`), and the cycle then goes on as a new request from
//! the state just read. `settle` makes such a read without a press.
use super::{
    manual_write::{Attempt, ManualHost, ManualRequest},
    observation::{SharedBrightness, Snapshot},
    recovery::{CheckpointFile, Fields, Recovery, Status},
    refresh_write::{PAUSED, SetRefreshRate, UNCONFIRMED},
    write::{CHECKPOINT, Gate, begin_step, lock, operation_turn, read_step_doubt, resolve_step},
};
use crate::session_native::power_admission::PowerContext;
use openblade_platform_windows::{
    agent_diagnostics::RefreshRateRefusal, display::refresh_write::RefreshNative,
};
use std::{
    io,
    sync::{Mutex, atomic::AtomicBool},
};

/// What one cycle did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_native) enum CycleOutcome {
    /// The readback confirms the change.
    Changed,
    /// Nothing was submitted: the panel has no other fixed refresh rate.
    Unchanged,
    /// Refused before any submission.
    Refused(RefreshRateRefusal),
    /// A submission may have occurred without confirmation, or the operation
    /// failed after its admission.
    Uncertain,
    /// The Display endpoint is not serving.
    Unavailable,
}

/// Blocking: one cycle. An error may follow a submission.
///
/// Nothing follows a refusal, and the key reads no reply: the write's own
/// readback already classified the rate.
pub(super) fn cycle<F: CheckpointFile, H: ManualHost<Native: RefreshNative>>(
    recovery: &Mutex<Recovery<F>>,
    gate: &Gate,
    host: &mut H,
    brightness: &SharedBrightness,
    canceled: &AtomicBool,
) -> io::Result<CycleOutcome> {
    let _turn = operation_turn(recovery, gate, false)?;
    let Some(power) = host.power() else {
        return Ok(CycleOutcome::Refused(RefreshRateRefusal::PowerUnconfirmed));
    };
    let taken = lock(recovery)?.epoch();
    // Nothing is submitted before this read, so its failure or a cancel is a
    // refusal rather than a doubt.
    let state = match host.query(brightness, canceled) {
        Ok(state) if state.available() => state,
        _ => return Ok(CycleOutcome::Refused(RefreshRateRefusal::DisplayUnread)),
    };
    let resolved = resolve_step(brightness, recovery, Fields::REFRESH, &state, taken)?;
    let outcome = request_next(recovery, host, &state, power, canceled);
    if resolved {
        lock(recovery)?.resume_after_step();
    }
    outcome
}

/// Blocking: one read that resolves what an unconfirmed cycle left in doubt,
/// so display automation does not wait for the next press. It reads and
/// submits nothing without such a doubt.
pub(super) fn settle<F: CheckpointFile, H: ManualHost<Native: RefreshNative>>(
    recovery: &Mutex<Recovery<F>>,
    gate: &Gate,
    host: &mut H,
    brightness: &SharedBrightness,
    canceled: &AtomicBool,
) -> io::Result<()> {
    let _turn = operation_turn(recovery, gate, false)?;
    if read_step_doubt(brightness, recovery, Fields::REFRESH, || {
        host.query(brightness, canceled)
    })? {
        lock(recovery)?.resume_after_step();
    }
    Ok(())
}

/// Request the option after the one `state` shows, as one recorded step.
fn request_next<F: CheckpointFile, H: ManualHost<Native: RefreshNative>>(
    recovery: &Mutex<Recovery<F>>,
    host: &mut H,
    state: &Snapshot,
    power: PowerContext,
    canceled: &AtomicBool,
) -> io::Result<CycleOutcome> {
    let Some(key) = state.next_fixed_refresh() else {
        return Ok(CycleOutcome::Unchanged);
    };
    let request = SetRefreshRate {
        expected_power_source: power.source,
        key: key.into(),
    };
    if let Some(error) = begin_step(recovery, Fields::REFRESH, PAUSED, Some(power))? {
        return Ok(CycleOutcome::Refused(if error == CHECKPOINT {
            RefreshRateRefusal::StepUnrecorded
        } else {
            RefreshRateRefusal::WritesPaused
        }));
    }
    let attempt = request.attempt(host, power, canceled);
    let changed = matches!(attempt, Attempt::Confirmed);
    let (status, _) = attempt.resolve(true, UNCONFIRMED);
    let source = host.power().map(|power| power.source);
    lock(recovery)?.complete_step(status, source);
    Ok(match status {
        Status::Succeeded if changed => CycleOutcome::Changed,
        Status::Succeeded => CycleOutcome::Unchanged,
        Status::Blocked => CycleOutcome::Refused(RefreshRateRefusal::ContextMoved),
        Status::Failed => CycleOutcome::Refused(RefreshRateRefusal::WriteRefused),
        Status::Indeterminate => CycleOutcome::Uncertain,
    })
}
