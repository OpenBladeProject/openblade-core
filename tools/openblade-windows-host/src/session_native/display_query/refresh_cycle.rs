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
use super::{
    manual_write::{Attempt, ManualHost, ManualRequest},
    observation::SharedBrightness,
    recovery::{CheckpointFile, Fields, Recovery, Status},
    refresh_write::{PAUSED, SetRefreshRate, UNCONFIRMED},
    write::{Gate, begin_step, lock, operation_turn},
};
use openblade_platform_windows::display::refresh_write::RefreshNative;
use std::{
    io,
    sync::{Mutex, atomic::AtomicBool},
};

/// Blocking: one cycle. `Some` after a confirmed change; `Succeeded` without
/// one submitted nothing, as with fewer than two fixed options.
///
/// Nothing follows a refusal, and the key reads no reply: the write's own
/// readback already classified the rate.
pub(super) fn cycle<F: CheckpointFile, H: ManualHost<Native: RefreshNative>>(
    recovery: &Mutex<Recovery<F>>,
    gate: &Gate,
    host: &mut H,
    brightness: &SharedBrightness,
    canceled: &AtomicBool,
) -> io::Result<(Status, Option<()>)> {
    let _turn = operation_turn(recovery, gate, false)?;
    let Some(power) = host.power() else {
        return Ok((Status::Blocked, None));
    };
    // Nothing is submitted before this read, so its failure or a cancel is a
    // refusal rather than a doubt.
    let state = match host.query(brightness, canceled) {
        Ok(state) if state.available() => state,
        _ => return Ok((Status::Failed, None)),
    };
    let Some(key) = state.next_fixed_refresh() else {
        return Ok((Status::Succeeded, None));
    };
    let request = SetRefreshRate {
        expected_power_source: power.source,
        key: key.into(),
    };
    if begin_step(recovery, Fields::REFRESH, PAUSED, Some(power))?.is_some() {
        return Ok((Status::Blocked, None));
    }
    let attempt = request.attempt(host, power, canceled);
    let changed = matches!(attempt, Attempt::Confirmed);
    let (status, _) = attempt.resolve(true, UNCONFIRMED);
    let source = host.power().map(|power| power.source);
    lock(recovery)?.complete_step(status, source);
    Ok((status, changed.then_some(())))
}
