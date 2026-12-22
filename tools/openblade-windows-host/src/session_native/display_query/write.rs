//! Production state shared by the selected partial display writes.
//!
//! One managed recovery checkpoint, one trusted power admission and one
//! submission fence serve manual `setBrightness`, `setHdr`, `setRefreshRate`,
//! `setColorProfile` and `applyProfile`. Brightness owns its operation order
//! (`brightness_write`); the other single-field writes share the
//! manual-operation frame of `manual_write`, and each supplies only its native
//! attempt and reply predicate. `profile_apply` composes those attempts.
use super::{
    observation::{SharedBrightness, Snapshot},
    recovery::{CheckpointFile, Epoch, Fields, Recovery, WindowsCheckpointFile},
};
use crate::{
    loaded_origin::Origin,
    session_native::{
        power_admission::{PowerAdmission, PowerContext},
        user_environment::active_console,
    },
};
use openblade_platform_windows::display::{
    DisplayReadError, InternalDisplayTopology, SubmissionFence, read_internal_display,
};
use std::{
    io,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::sync::watch;

pub(super) const CHECKPOINT: &str =
    "The display operation was blocked because its recovery checkpoint could not be saved.";
pub(super) const UNCONFIRMED_POWER: &str =
    "Display changes are blocked until the power source is confirmed.";
pub(super) const CHANGED_POWER: &str =
    "The active power source changed before the display operation began.";
pub(super) const UNREFRESHED: &str = "Display state could not be refreshed.";
/// Managed dispatcher: `EnsureCurrent` failed after a successful setter.
pub(super) const STALE_AFTER: &str =
    "The display operation became stale after the power source changed.";

/// Managed `ValidateExpectedAsync`: the refusal of `power` for a request that
/// expects `expected`, or None when admitted. A manual-external context is
/// unconfirmed, so it admits only an ExternalUnknown request and otherwise
/// reports the unconfirmed refusal; a confirmed one admits only its own source.
pub(super) fn power_refusal(power: Option<PowerContext>, expected: u8) -> Option<&'static str> {
    match power {
        None => Some(UNCONFIRMED_POWER),
        Some(power) if power.manual_external() && power.source != expected => {
            Some(UNCONFIRMED_POWER)
        }
        Some(power) if power.source != expected => Some(CHANGED_POWER),
        Some(_) => None,
    }
}

/// Managed `TryQueryFailureAsync`: report the reply query's snapshot, or an
/// unavailable one when the read itself is interrupted.
pub(super) fn refreshed(query: io::Result<Snapshot>) -> io::Result<Snapshot> {
    match query {
        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
            Ok(Snapshot::unavailable(UNREFRESHED))
        }
        result => result,
    }
}

pub(super) fn lock<F>(recovery: &Mutex<Recovery<F>>) -> io::Result<MutexGuard<'_, Recovery<F>>> {
    recovery
        .lock()
        .map_err(|_| io::Error::other("display recovery state failed"))
}

/// A manual request that was not admitted: managed returns Blocked without
/// completing the operation, with a fresh reply snapshot.
pub(super) struct Refused {
    pub(super) error: &'static str,
    pub(super) state: Snapshot,
}

/// Managed `BeginManualOperation`, after the native write gate, for every
/// manual display write: a request touching an unresolved field is refused
/// with `paused`, then the durable checkpoint for `fields` precedes any device
/// interaction. A refusal is answered by `query`; `None` admits the
/// operation, which must then be completed.
pub(super) fn begin<F: CheckpointFile>(
    recovery: &Mutex<Recovery<F>>,
    fields: Fields,
    paused: &'static str,
    power: Option<PowerContext>,
    query: impl FnOnce() -> io::Result<Snapshot>,
) -> io::Result<Option<Refused>> {
    let source = power.map(|power| power.source);
    let Some(error) = start(recovery, fields, paused, |recovery| {
        recovery.begin(fields, source)
    })?
    else {
        return Ok(None);
    };
    Ok(Some(Refused {
        error,
        state: refreshed(query())?,
    }))
}

/// `begin` for a function-row step of `fields`: the same write gate, but the
/// step's own record (`Recovery::begin_step`), and a step without a trusted
/// power context is refused before it. A refusal is the error alone: the key
/// reads no reply.
#[cfg(openblade_function_row_display)]
pub(super) fn begin_step<F: CheckpointFile>(
    recovery: &Mutex<Recovery<F>>,
    fields: Fields,
    paused: &'static str,
    power: Option<PowerContext>,
) -> io::Result<Option<&'static str>> {
    let Some(power) = power else {
        return Ok(Some(UNCONFIRMED_POWER));
    };
    start(recovery, fields, paused, |recovery| {
        recovery.begin_step(fields, Some(power.source))
    })
}

/// The write gate and then the operation's record; the refusal, if any.
fn start<F: CheckpointFile>(
    recovery: &Mutex<Recovery<F>>,
    fields: Fields,
    paused: &'static str,
    record: impl FnOnce(&mut Recovery<F>) -> bool,
) -> io::Result<Option<&'static str>> {
    let mut recovery = lock(recovery)?;
    Ok(if recovery.unresolved().overlaps(fields) {
        Some(paused)
    } else if !record(&mut recovery) {
        Some(CHECKPOINT)
    } else {
        None
    })
}

/// Managed `ResumeAfterSuccessfulExplicitRead`, plus the native write gates.
///
/// The brightness worker keeps its own in-process pause after a possible
/// submission (an unconfirmed acknowledgement, a native failure after the
/// submission boundary, or an abandoned started reply); a query never
/// resolves it. That gate reopens only when this explicit read, taken through
/// the same worker, observed brightness, which means the worker finished every
/// pending call. Before reopening, positively join and drop that worker so the
/// next write starts a fresh one: the same boundary an Agent restart provides.
/// A failed join keeps the gate closed and stops the feature. HDR,
/// refresh-rate and color-profile submissions are synchronous, so the read
/// itself is the only reopening condition. `taken` is the recovery epoch
/// from before the read (`Recovery::explicit_read_from`).
pub(super) fn explicit_read<F: CheckpointFile>(
    brightness: &SharedBrightness,
    recovery: &Mutex<Recovery<F>>,
    state: &Snapshot,
    taken: Epoch,
) -> io::Result<()> {
    reopen_brightness(brightness, recovery, state, taken)?;
    lock(recovery)?.explicit_read_from(state, taken);
    Ok(())
}

/// Join and drop the brightness worker when this read, taken at epoch
/// `taken`, resolves a brightness submission.
fn reopen_brightness<F: CheckpointFile>(
    brightness: &SharedBrightness,
    recovery: &Mutex<Recovery<F>>,
    state: &Snapshot,
    taken: Epoch,
) -> io::Result<()> {
    #[cfg(feature = "agent-display-brightness-write-v1")]
    if state.brightness().is_some() && {
        let recovery = lock(recovery)?;
        recovery.unresolved().brightness && recovery.epoch() == taken
    } {
        brightness
            .lock()
            .map_err(|_| io::Error::other("brightness owner state failed"))?
            .retire_worker()?;
    }
    #[cfg(not(feature = "agent-display-brightness-write-v1"))]
    let _ = (brightness, recovery, state, taken);
    Ok(())
}

/// A function-row step's own read, taken at epoch `taken` under its turn at
/// the display operation gate, resolves what an earlier unconfirmed step of
/// `fields` left (`Recovery::resolve_step`), so the key does not wait for an
/// explicit read. The uncertain write is not repeated: what follows is a new
/// step from the state just read. Brightness reopens its worker as an
/// explicit read does. True when it resolved a doubt.
#[cfg(openblade_function_row_display)]
pub(super) fn resolve_step<F: CheckpointFile>(
    brightness: &SharedBrightness,
    recovery: &Mutex<Recovery<F>>,
    fields: Fields,
    state: &Snapshot,
    taken: Epoch,
) -> io::Result<bool> {
    if lock(recovery)?.step_doubt(fields) != Some(taken) {
        return Ok(false);
    }
    #[cfg(openblade_function_row_brightness)]
    if fields.overlaps(Fields::BRIGHTNESS) {
        reopen_brightness(brightness, recovery, state, taken)?;
    }
    #[cfg(not(openblade_function_row_brightness))]
    let _ = brightness;
    Ok(lock(recovery)?.resolve_step(fields, state, taken))
}

/// `resolve_step` with a read made only for it: `query` runs only while an
/// unconfirmed step left `fields` in doubt, and its failure resolves nothing.
#[cfg(openblade_function_row_display)]
pub(super) fn read_step_doubt<F: CheckpointFile>(
    brightness: &SharedBrightness,
    recovery: &Mutex<Recovery<F>>,
    fields: Fields,
    query: impl FnOnce() -> io::Result<Snapshot>,
) -> io::Result<bool> {
    let Some(taken) = lock(recovery)?.step_doubt(fields) else {
        return Ok(false);
    };
    let Ok(state) = query() else {
        return Ok(false);
    };
    resolve_step(brightness, recovery, fields, &state, taken)
}

/// Managed `DisplayProfileApplier.operationGate`: manual queries and writes,
/// function-row steps and automatic transitions each hold it for one
/// complete operation. The endpoint serves one request at a time, but a step
/// runs on the function row's action worker and a transition on the
/// automation runner, so every operation takes the gate.
pub(super) type Gate = Arc<Mutex<()>>;

pub(super) fn turn(gate: &Gate) -> io::Result<MutexGuard<'_, ()>> {
    gate.lock()
        .map_err(|_| io::Error::other("display operation gate failed"))
}

/// How often a bounded wait for the gate tries it again.
#[cfg(openblade_function_row_brightness)]
const GATE_POLL: std::time::Duration = std::time::Duration::from_millis(10);

/// `turn` within `wait`, on this thread: the gate, or `None` once the wait
/// runs out or `canceled` is set first, with nothing taken.
#[cfg(openblade_function_row_brightness)]
fn turn_within<'a>(
    gate: &'a Gate,
    wait: std::time::Duration,
    canceled: &std::sync::atomic::AtomicBool,
) -> io::Result<Option<MutexGuard<'a, ()>>> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        match gate.try_lock() {
            Ok(turn) => return Ok(Some(turn)),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(io::Error::other("display operation gate failed"));
            }
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
        if canceled.load(std::sync::atomic::Ordering::Acquire)
            || std::time::Instant::now() >= deadline
        {
            return Ok(None);
        }
        std::thread::sleep(GATE_POLL);
    }
}

/// One manual operation's hold on the display operation gate. A mutation is
/// a pending manual operation from `preempt`, before the gate, until the turn
/// ends; ending it, still under the gate, clears what a mutation refused
/// before its `begin` left pending.
#[cfg(feature = "agent-display-automation-v1")]
pub(super) struct ManualTurn<'a, F: CheckpointFile> {
    mutation: Option<&'a Mutex<Recovery<F>>>,
    _gate: MutexGuard<'a, ()>,
}

#[cfg(feature = "agent-display-automation-v1")]
impl<F: CheckpointFile> Drop for ManualTurn<'_, F> {
    fn drop(&mut self) {
        // A poisoned recovery state already failed the operation and the
        // feature; nothing is pending that a later operation could observe.
        if let Some(Ok(mut recovery)) = self.mutation.map(Mutex::lock) {
            recovery.end_manual_turn();
        }
    }
}

/// The display operation gate for one manual operation. A mutation first
/// marks itself pending and cancels the running transition, as managed
/// `BeginManualOperation` runs before the applier's gate; the mutation's own
/// `begin` records the rest.
#[cfg(feature = "agent-display-automation-v1")]
pub(super) fn manual_turn<'a, F: CheckpointFile>(
    recovery: &'a Mutex<Recovery<F>>,
    gate: &'a Gate,
    mutation: bool,
) -> io::Result<ManualTurn<'a, F>> {
    let mutation = mutation.then_some(recovery);
    if mutation.is_some() {
        lock(recovery)?.preempt();
    }
    match turn(gate) {
        Ok(gate) => Ok(ManualTurn {
            mutation,
            _gate: gate,
        }),
        Err(error) => {
            if mutation.is_some() {
                lock(recovery)?.end_manual_turn();
            }
            Err(error)
        }
    }
}

/// The display operation gate for one operation: `manual_turn` with display
/// automation, else the gate alone, as there is no transition to preempt.
pub(super) fn operation_turn<'a, F: CheckpointFile + 'a>(
    recovery: &'a Mutex<Recovery<F>>,
    gate: &'a Gate,
    mutation: bool,
) -> io::Result<impl Sized + 'a> {
    #[cfg(feature = "agent-display-automation-v1")]
    return manual_turn(recovery, gate, mutation);
    #[cfg(not(feature = "agent-display-automation-v1"))]
    {
        let _ = (recovery, mutation);
        turn(gate)
    }
}

/// Blocking: one function-row display brightness step under the display
/// operation gate, so it never overlaps a query, a write or a transition. It
/// takes the gate as a query does: managed's Fn step bypasses the
/// coordinator, so it preempts no transition and waits for a running one.
///
/// The Windows hook's step waits for the gate as managed's does
/// (`gate_wait` `None`). A relayed step waits at most `gate_wait` and ends
/// that wait on `canceled`; past either it is `Blocked` with nothing
/// recorded or submitted, and it takes no turn later.
#[cfg(openblade_function_row_brightness)]
pub(super) fn step<F: CheckpointFile>(
    recovery: &Mutex<Recovery<F>>,
    gate: &Gate,
    host: &mut impl super::brightness_write::WriteHost,
    brightness: &SharedBrightness,
    direction: openblade_platform_windows::function_row_hook::executor::Direction,
    canceled: &std::sync::atomic::AtomicBool,
    gate_wait: Option<std::time::Duration>,
) -> io::Result<(super::brightness_write::WriteOutcome, Option<u8>)> {
    use super::brightness_write::{BUSY, CANCELED, WriteOutcome, step_brightness};
    let Some(wait) = gate_wait else {
        let _turn = operation_turn(recovery, gate, false)?;
        return step_brightness(host, brightness, recovery, direction, canceled);
    };
    if let Some(_turn) = turn_within(gate, wait, canceled)? {
        return step_brightness(host, brightness, recovery, direction, canceled);
    }
    let error = if canceled.load(std::sync::atomic::Ordering::Acquire) {
        CANCELED
    } else {
        BUSY
    };
    Ok((
        WriteOutcome {
            status: super::recovery::Status::Blocked,
            error: Some(error),
            state: Snapshot::unavailable(error),
        },
        None,
    ))
}

/// Production state shared by queries and writes on this Display endpoint.
#[derive(Clone)]
pub(super) struct Writer {
    recovery: Arc<Mutex<Recovery<WindowsCheckpointFile>>>,
    host: WindowsHost,
    gate: Gate,
}

impl Writer {
    /// Blocking: reads the current user's managed checkpoint once.
    #[cfg(not(feature = "agent-display-automation-v1"))]
    pub(super) fn load(
        origin: Arc<Origin>,
        power: PowerAdmission,
        stop: watch::Receiver<bool>,
    ) -> Self {
        Self {
            recovery: Arc::new(Mutex::new(Recovery::load(
                WindowsCheckpointFile::current_user(),
            ))),
            host: WindowsHost {
                origin,
                power,
                stop,
            },
            gate: Gate::default(),
        }
    }

    /// Display automation already loaded the checkpoint that both share.
    #[cfg(feature = "agent-display-automation-v1")]
    pub(super) fn new(
        recovery: Arc<Mutex<Recovery<WindowsCheckpointFile>>>,
        origin: Arc<Origin>,
        power: PowerAdmission,
        stop: watch::Receiver<bool>,
    ) -> Self {
        Self {
            recovery,
            host: WindowsHost {
                origin,
                power,
                stop,
            },
            gate: Gate::default(),
        }
    }

    /// The transition applier, on the same host, brightness owner and gate.
    #[cfg(feature = "agent-display-automation-v1")]
    pub(super) fn applier(
        &self,
        brightness: SharedBrightness,
    ) -> super::automation::ProfileApplier {
        super::automation::ProfileApplier {
            host: self.host.clone(),
            brightness,
            gate: self.gate.clone(),
        }
    }

    /// `operation_turn` on this endpoint's checkpoint and gate.
    fn turn(&self, mutation: bool) -> io::Result<impl Sized + '_> {
        operation_turn(&self.recovery, &self.gate, mutation)
    }

    /// Blocking: one explicit query; a completed one may resume paused
    /// recovery (managed `ResumeAfterSuccessfulExplicitRead`).
    pub(super) fn query(
        &self,
        brightness: &SharedBrightness,
        canceled: &std::sync::atomic::AtomicBool,
    ) -> io::Result<Snapshot> {
        let _turn = self.turn(false)?;
        let taken = lock(&self.recovery)?.epoch();
        let snapshot = self.host.query(brightness, canceled)?;
        explicit_read(brightness, &self.recovery, &snapshot, taken)?;
        Ok(snapshot)
    }

    /// Blocking: the complete admitted brightness operation, including its record.
    #[cfg(feature = "agent-display-brightness-write-v1")]
    pub(super) fn set_brightness(
        &self,
        brightness: &SharedBrightness,
        request: super::brightness_write::SetBrightness,
        canceled: &std::sync::atomic::AtomicBool,
    ) -> io::Result<super::brightness_write::WriteOutcome> {
        let _turn = self.turn(true)?;
        super::brightness_write::set_brightness(
            &mut self.host.clone(),
            brightness,
            &self.recovery,
            request,
            canceled,
        )
    }

    /// Blocking: `step` on the same gate, checkpoint and brightness owner as
    /// `set_brightness`.
    #[cfg(openblade_function_row_brightness)]
    pub(super) fn step_brightness(
        &self,
        brightness: &SharedBrightness,
        direction: openblade_platform_windows::function_row_hook::executor::Direction,
        canceled: &std::sync::atomic::AtomicBool,
        gate_wait: Option<std::time::Duration>,
    ) -> io::Result<(super::brightness_write::WriteOutcome, Option<u8>)> {
        step(
            &self.recovery,
            &self.gate,
            &mut self.host.clone(),
            brightness,
            direction,
            canceled,
            gate_wait,
        )
    }

    /// Blocking: the complete admitted HDR operation, including its record.
    #[cfg(feature = "agent-display-hdr-write-v1")]
    pub(super) fn set_hdr(
        &self,
        brightness: &SharedBrightness,
        request: super::hdr_write::SetHdr,
        canceled: &std::sync::atomic::AtomicBool,
    ) -> io::Result<super::manual_write::ManualWriteOutcome> {
        let _turn = self.turn(true)?;
        super::manual_write::run(
            &mut self.host.hdr_writer(),
            brightness,
            &self.recovery,
            &request,
            canceled,
        )
    }

    /// Blocking: the complete admitted refresh-rate operation, including its record.
    #[cfg(feature = "agent-display-refresh-write-v1")]
    pub(super) fn set_refresh_rate(
        &self,
        brightness: &SharedBrightness,
        request: &super::refresh_write::SetRefreshRate,
        canceled: &std::sync::atomic::AtomicBool,
    ) -> io::Result<super::manual_write::ManualWriteOutcome> {
        let _turn = self.turn(true)?;
        super::manual_write::run(
            &mut self.host.refresh_writer(),
            brightness,
            &self.recovery,
            request,
            canceled,
        )
    }

    /// Blocking: one Fn+R cycle on the same gate and checkpoint as
    /// `set_refresh_rate`.
    #[cfg(openblade_function_row_refresh)]
    pub(super) fn cycle_refresh_rate(
        &self,
        brightness: &SharedBrightness,
        canceled: &std::sync::atomic::AtomicBool,
    ) -> io::Result<super::refresh_cycle::CycleOutcome> {
        super::refresh_cycle::cycle(
            &self.recovery,
            &self.gate,
            &mut self.host.refresh_writer(),
            brightness,
            canceled,
        )
    }

    /// Blocking: `refresh_cycle::settle` on the same gate and checkpoint.
    #[cfg(openblade_function_row_refresh)]
    pub(super) fn settle_refresh_rate(
        &self,
        brightness: &SharedBrightness,
        canceled: &std::sync::atomic::AtomicBool,
    ) -> io::Result<()> {
        super::refresh_cycle::settle(
            &self.recovery,
            &self.gate,
            &mut self.host.refresh_writer(),
            brightness,
            canceled,
        )
    }

    /// Blocking: the complete admitted color-profile operation, including its record.
    #[cfg(feature = "agent-display-color-write-v1")]
    pub(super) fn set_color_profile(
        &self,
        brightness: &SharedBrightness,
        request: &super::color_write::SetColorProfile,
        canceled: &std::sync::atomic::AtomicBool,
    ) -> io::Result<super::manual_write::ManualWriteOutcome> {
        let _turn = self.turn(true)?;
        super::manual_write::run(
            &mut self.host.color_writer(),
            brightness,
            &self.recovery,
            request,
            canceled,
        )
    }

    /// Blocking: the complete admitted profile operation, including its record.
    #[cfg(feature = "agent-display-profile-apply-v1")]
    pub(super) fn apply_profile(
        &self,
        brightness: &SharedBrightness,
        request: &super::profile_apply::ApplyProfile,
        canceled: &std::sync::atomic::AtomicBool,
    ) -> io::Result<super::manual_write::ManualWriteOutcome> {
        let _turn = self.turn(true)?;
        super::profile_apply::run(
            &mut self.host.clone(),
            brightness,
            &self.recovery,
            request,
            canceled,
        )
    }
}

#[derive(Clone)]
pub(super) struct WindowsHost {
    origin: Arc<Origin>,
    power: PowerAdmission,
    /// The display feature stop, which every lifetime exit (Stop, Origin
    /// loss, status watcher or sibling failure) signals before draining.
    stop: watch::Receiver<bool>,
}

impl WindowsHost {
    /// The trusted confirmed power context, if any (automation and profile
    /// apply).
    #[cfg(feature = "agent-display-profile-apply-v1")]
    pub(super) fn power(&self) -> Option<PowerContext> {
        self.power.capture()
    }

    /// The context a manual setter may admit: confirmed, or managed
    /// `ManualExternalPowerPresent`.
    pub(super) fn manual_power(&self) -> Option<PowerContext> {
        self.power.capture_manual()
    }

    /// The production fence bound to the captured power context.
    pub(super) fn fence(&self, admitted: PowerContext) -> Arc<dyn SubmissionFence> {
        Arc::new(WindowsFence {
            host: self.clone(),
            admitted,
        })
    }

    pub(super) fn query(
        &self,
        brightness: &SharedBrightness,
        canceled: &std::sync::atomic::AtomicBool,
    ) -> io::Result<Snapshot> {
        super::observation::query(canceled, brightness.clone())
    }

    /// The setHdr host: this admission state and the real HDR native.
    #[cfg(feature = "agent-display-hdr-write-v1")]
    pub(super) fn hdr_writer(
        &self,
    ) -> super::manual_write::WindowsManualHost<
        openblade_platform_windows::display::hdr::WindowsHdrNative,
    > {
        super::manual_write::WindowsManualHost::new(
            self.clone(),
            openblade_platform_windows::display::hdr::WindowsHdrNative::current_user(),
        )
    }

    /// The setRefreshRate host: this admission state and the real CCD native.
    #[cfg(feature = "agent-display-refresh-write-v1")]
    pub(super) fn refresh_writer(
        &self,
    ) -> super::manual_write::WindowsManualHost<
        openblade_platform_windows::display::refresh_write::WindowsRefreshNative,
    > {
        super::manual_write::WindowsManualHost::new(
            self.clone(),
            openblade_platform_windows::display::refresh_write::WindowsRefreshNative::current_user(
            ),
        )
    }

    /// The setColorProfile host: this admission state and the real WCS native.
    #[cfg(feature = "agent-display-color-write-v1")]
    pub(super) fn color_writer(
        &self,
    ) -> super::manual_write::WindowsManualHost<
        openblade_platform_windows::color_profile::write::WindowsColorProfileNative,
    > {
        super::manual_write::WindowsManualHost::new(
            self.clone(),
            openblade_platform_windows::color_profile::write::WindowsColorProfileNative::current_user(),
        )
    }
}

/// Re-checked after preparation, immediately before the one possible native
/// submission: fresh CCD topology, the loaded Origin, the active console
/// session and the unchanged trusted power generation.
struct WindowsFence {
    host: WindowsHost,
    admitted: PowerContext,
}

impl SubmissionFence for WindowsFence {
    fn topology(&self) -> Result<InternalDisplayTopology, DisplayReadError> {
        read_internal_display()
    }

    fn admit(&self) -> bool {
        self.host.origin.verify().is_ok()
            && active_console(self.host.origin.session)
            && self.host.power.current(self.admitted)
            && !*self.host.stop.borrow()
    }
}
