//! Selected manual `setBrightness` through the shared Rust WMI policy.
//!
//! Order mirrors the managed dispatcher and applier: a durable manual-hold
//! checkpoint precedes any device interaction, then fresh power admission,
//! then one fenced targeted write whose worker re-checks Origin, session,
//! power generation and panel topology after preparation. Every admitted
//! operation records its certainty before returning, even when the client,
//! deadline or Stop has already abandoned the reply.
//!
//! The function row's display brightness keys (`step_brightness`) run the
//! same operation with a step in place of a level, so the panel has one WMI
//! writer and one recovery checkpoint, and every step and Display endpoint
//! operation holds the one display operation gate (`write::Gate`). A step
//! keeps its own record in that checkpoint (`Recovery::begin_step`): no
//! manual hold.
#[cfg(test)]
use super::write::explicit_read;
#[cfg(test)]
pub(super) use super::write::{CHANGED_POWER, CHECKPOINT};
pub(super) use super::write::{STALE_AFTER, UNCONFIRMED_POWER, UNREFRESHED};
#[cfg(openblade_function_row_brightness)]
use super::write::{begin_step, read_step_doubt};
use super::{
    observation::{SharedBrightness, Snapshot},
    recovery::{CheckpointFile, Fields, Recovery, Status},
    write::{WindowsHost, begin, lock, power_refusal, refreshed},
};
use crate::session_native::power_admission::PowerContext;
use openblade_platform_windows::{
    brightness::{
        BrightnessError, BrightnessOutcome, BrightnessRequest, BrightnessTarget, NativeFailure,
        SubmissionFence,
    },
    display::{InternalDisplayTopology, read_internal_display},
};
use std::{
    io,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

pub(super) const PAUSED: &str =
    "Brightness changes are paused until a display read confirms the last change.";
pub(super) const STALE: &str =
    "The display operation became stale before the brightness change was submitted.";
pub(super) const PANEL_CHANGED: &str =
    "The internal display changed before the brightness change was submitted.";
pub(super) const CANCELED: &str =
    "The display operation was canceled before the brightness change was submitted.";
pub(super) const BUSY: &str = "Display brightness is busy. Try again.";
pub(super) const UNSUPPORTED: &str = "The display does not support the requested brightness.";
pub(super) const UNAVAILABLE: &str = "Display brightness is unavailable.";
pub(super) const UNCONFIRMED: &str = "Windows did not confirm the requested display brightness.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SetBrightness {
    pub(super) expected_power_source: u8,
    pub(super) percent: u8,
}

pub(super) struct WriteOutcome {
    pub(super) status: Status,
    pub(super) error: Option<&'static str>,
    pub(super) state: Snapshot,
}

/// Injected OS boundary. Production reads the trusted power context, CCD
/// topology and the full display snapshot; the fence re-verifies the loaded
/// Origin, active console session and power generation.
pub(super) trait WriteHost {
    fn power(&self) -> Option<PowerContext>;
    fn fence(&self, admitted: PowerContext) -> Arc<dyn SubmissionFence>;
    fn target(&mut self) -> Result<BrightnessTarget, BrightnessError>;
    fn query(
        &mut self,
        brightness: &SharedBrightness,
        canceled: &AtomicBool,
    ) -> io::Result<Snapshot>;
}

pub(super) fn set_brightness<F: CheckpointFile>(
    host: &mut impl WriteHost,
    brightness: &SharedBrightness,
    recovery: &Mutex<Recovery<F>>,
    request: SetBrightness,
    canceled: &AtomicBool,
) -> io::Result<WriteOutcome> {
    operate(
        host,
        brightness,
        recovery,
        Journal::Manual(request.expected_power_source),
        BrightnessRequest::SetPercent(request.percent),
        canceled,
    )
    .map(|(outcome, _)| outcome)
}

/// A function-row display brightness key: managed
/// `WmiDisplayBrightnessController.AdjustAsync`, one step of at least ten
/// points to the next supported level in `direction` (the shared WMI policy's
/// `StepDown` and `StepUp`), through the admission, fence, readback and
/// recovery of `set_brightness`, with the step's own record. A key names no
/// power source, as managed checks none, so any trusted manual context
/// admits it. Returns the reply and the level the
/// panel was confirmed at when this step changed it.
///
/// A step refused before its record (paused, no trusted power, or an unsaved
/// record) reads no reply: its state is unavailable. A confirmed step stays
/// confirmed when the power context moves after admission, as managed's
/// step checks none; only the source it recorded is dropped
/// (`Recovery::complete_step`).
///
/// A step whose brightness an earlier unconfirmed step left in doubt first
/// reads the display, which resolves that doubt or leaves the step paused.
#[cfg(openblade_function_row_brightness)]
pub(super) fn step_brightness<F: CheckpointFile>(
    host: &mut impl WriteHost,
    brightness: &SharedBrightness,
    recovery: &Mutex<Recovery<F>>,
    direction: openblade_platform_windows::function_row_hook::executor::Direction,
    canceled: &AtomicBool,
) -> io::Result<(WriteOutcome, Option<u8>)> {
    use openblade_platform_windows::function_row_hook::executor::Direction;
    let request = match direction {
        Direction::Decrease => BrightnessRequest::StepDown,
        Direction::Increase => BrightnessRequest::StepUp,
    };
    let resolved = read_step_doubt(brightness, recovery, Fields::BRIGHTNESS, || {
        host.query(brightness, canceled)
    })?;
    let stepped = operate(host, brightness, recovery, Journal::Step, request, canceled);
    if resolved {
        lock(recovery)?.resume_after_step();
    }
    stepped
}

/// Which record an operation keeps: a manual operation (managed
/// `BeginManualOperation`), or a function-row step, which managed keeps
/// outside the display automation coordinator (`Recovery::begin_step`).
#[derive(Clone, Copy)]
enum Journal {
    /// The request's power source.
    Manual(u8),
    #[cfg(openblade_function_row_brightness)]
    Step,
}

/// The admitted operation of both. A manual operation names its power source;
/// a step admits any trusted manual context. Returns the reply
/// and the level a successful write confirmed, if it changed the panel.
fn operate<F: CheckpointFile>(
    host: &mut impl WriteHost,
    brightness: &SharedBrightness,
    recovery: &Mutex<Recovery<F>>,
    journal: Journal,
    request: BrightnessRequest,
    canceled: &AtomicBool,
) -> io::Result<(WriteOutcome, Option<u8>)> {
    let power = host.power();
    let (refused, expected) = match journal {
        Journal::Manual(expected) => (
            begin(recovery, Fields::BRIGHTNESS, PAUSED, power, || {
                host.query(brightness, canceled)
            })?,
            Some(expected),
        ),
        #[cfg(openblade_function_row_brightness)]
        Journal::Step => {
            let refused = begin_step(recovery, Fields::BRIGHTNESS, PAUSED, power)?.map(|error| {
                super::write::Refused {
                    error,
                    state: Snapshot::unavailable(error),
                }
            });
            (refused, None)
        }
    };
    if let Some(refused) = refused {
        return Ok((
            WriteOutcome {
                status: Status::Blocked,
                error: Some(refused.error),
                state: refused.state,
            },
            None,
        ));
    }

    // Admitted manual operation: whatever happens next, record its certainty.
    let attempt = attempt(host, brightness, expected, request, power, canceled);
    let (status, error, confirmed, fatal) = match attempt {
        Ok((status, error, confirmed)) => (status, error, confirmed, None),
        Err((submitted, error)) => {
            let status = if submitted {
                Status::Indeterminate
            } else {
                Status::Failed
            };
            (status, Some(UNAVAILABLE), None, Some(error))
        }
    };
    // A failed reply query is fatal, but the admitted operation is recorded
    // first, as for HDR (a Confirmed level it cannot show is Indeterminate).
    let (state, fatal) = match fatal {
        Some(error) => (Snapshot::unavailable(UNREFRESHED), Some(error)),
        None => match refreshed(host.query(brightness, canceled)) {
            Ok(state) => (state, None),
            Err(error) => (Snapshot::unavailable(UNREFRESHED), Some(error)),
        },
    };
    let (mut status, mut error) = match confirmed {
        // Managed applier: success must still show the selected level.
        Some(percent) if state.brightness() != Some(percent) => {
            (Status::Indeterminate, Some(UNCONFIRMED))
        }
        _ => (status, error),
    };
    match journal {
        Journal::Manual(_) => {
            // Managed ExecuteSetterAsync.EnsureCurrent after a successful setter. A
            // no-op returns before the setter in managed SetBrightnessAsync, unchecked.
            // (Managed still checks a controller-level no-op after its fresh read; native
            // skips that too. Nothing is submitted on either path, so it is not uncertain.)
            if status == Status::Succeeded && confirmed.is_some() && host.power() != power {
                (status, error) = (Status::Indeterminate, Some(STALE_AFTER));
            }
            lock(recovery)?.complete(status, &state);
        }
        #[cfg(openblade_function_row_brightness)]
        Journal::Step => {
            let source = host.power().map(|power| power.source);
            lock(recovery)?.complete_step(status, source);
        }
    }
    match fatal {
        Some(error) => Err(error),
        None => Ok((
            WriteOutcome {
                status,
                error,
                state,
            },
            confirmed.filter(|_| status == Status::Succeeded),
        )),
    }
}

/// The status, error and confirmed level of one attempt, or a fatal error and
/// whether a submission may have occurred before it.
pub(super) type Attempt = Result<(Status, Option<&'static str>, Option<u8>), (bool, io::Error)>;

fn attempt(
    host: &mut impl WriteHost,
    brightness: &SharedBrightness,
    expected: Option<u8>,
    request: BrightnessRequest,
    power: Option<PowerContext>,
    canceled: &AtomicBool,
) -> Attempt {
    let refusal = match expected {
        Some(expected) => power_refusal(power, expected),
        None => power.is_none().then_some(UNCONFIRMED_POWER),
    };
    match (power, refusal) {
        (Some(power), None) => admitted(host, brightness, request, power, canceled),
        (_, refusal) => Ok((Status::Blocked, refusal.or(Some(UNCONFIRMED_POWER)), None)),
    }
}

/// One fenced targeted write after power admission. A confirmed level is
/// the worker's own readback; an unchanged one submitted nothing.
pub(super) fn admitted(
    host: &mut impl WriteHost,
    brightness: &SharedBrightness,
    request: BrightnessRequest,
    power: PowerContext,
    canceled: &AtomicBool,
) -> Attempt {
    let target = match host.target() {
        Ok(target) => target,
        Err(_) => return Ok((Status::Failed, Some(UNAVAILABLE), None)),
    };
    let fence = host.fence(power);
    let result = brightness
        .lock()
        .map_err(|_| (false, io::Error::other("brightness owner state failed")))?
        .apply(request, target, fence, canceled)
        .map_err(|error| (false, error))?;
    Ok(match result {
        // Nothing was submitted: the worker's own read is the confirmation,
        // and a later reply-query miss cannot make a no-op uncertain.
        Ok(BrightnessOutcome::Unchanged(_)) => (Status::Succeeded, None, None),
        Ok(BrightnessOutcome::Confirmed(observed)) => {
            (Status::Succeeded, None, Some(observed.percent))
        }
        Err(failure)
            if failure.reason == BrightnessError::Native(NativeFailure::WorkerDisconnected) =>
        {
            // The worker thread failed: stop the feature after recording.
            return Err((
                failure.submission_may_have_occurred,
                io::Error::other("brightness worker disconnected"),
            ));
        }
        Err(failure) if failure.submission_may_have_occurred => {
            (Status::Indeterminate, Some(UNCONFIRMED), None)
        }
        Err(failure) => match failure.reason {
            BrightnessError::Native(NativeFailure::AdmissionDenied) => {
                (Status::Blocked, Some(STALE), None)
            }
            BrightnessError::PanelChanged => (Status::Blocked, Some(PANEL_CHANGED), None),
            BrightnessError::SubmissionUnresolved => (Status::Blocked, Some(PAUSED), None),
            BrightnessError::Native(NativeFailure::Cancelled) => {
                (Status::Blocked, Some(CANCELED), None)
            }
            BrightnessError::Native(NativeFailure::WorkerBusy) => {
                (Status::Failed, Some(BUSY), None)
            }
            BrightnessError::UnsupportedLevel => (Status::Failed, Some(UNSUPPORTED), None),
            _ => (Status::Failed, Some(UNAVAILABLE), None),
        },
    })
}

impl WriteHost for WindowsHost {
    fn power(&self) -> Option<PowerContext> {
        WindowsHost::manual_power(self)
    }

    fn fence(&self, admitted: PowerContext) -> Arc<dyn SubmissionFence> {
        WindowsHost::fence(self, admitted)
    }

    fn target(&mut self) -> Result<BrightnessTarget, BrightnessError> {
        match read_internal_display().map_err(BrightnessError::Topology)? {
            InternalDisplayTopology::Single(display) => BrightnessTarget::from_display(&display),
            InternalDisplayTopology::MultipleInternalDisplays => {
                Err(BrightnessError::AmbiguousPanel)
            }
            _ => Err(BrightnessError::PanelUnavailable),
        }
    }

    fn query(
        &mut self,
        brightness: &SharedBrightness,
        canceled: &AtomicBool,
    ) -> io::Result<Snapshot> {
        WindowsHost::query(self, brightness, canceled)
    }
}

#[cfg(test)]
#[path = "brightness_write_tests.rs"]
pub(super) mod tests;
