//! The function row's route into the manual brightness write.
//!
//! The function-row role and the Display endpoint are separate features. The
//! endpoint publishes its writer and brightness owner here once it holds the
//! managed Display pipe, and withdraws them before it drains the owner. A
//! display brightness key therefore reaches the panel only through the one
//! WMI writer, write gate and recovery checkpoint, and only while this Agent
//! owns the Display pipe, which a managed Agent then cannot hold.
use super::{
    brightness_write::WriteOutcome, observation::SharedBrightness, recovery::Status, write::Writer,
};
use openblade_platform_windows::function_row_hook::executor::Direction;
use std::{
    io,
    sync::{Arc, Mutex, PoisonError, atomic::AtomicBool},
};

/// Shared by the installed monitor between the two roles.
#[derive(Default)]
pub(in crate::session_native) struct BrightnessPort(Mutex<Option<Route>>);

#[derive(Clone)]
struct Route {
    writer: Writer,
    brightness: SharedBrightness,
}

/// What one function-row step did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_native) enum StepOutcome {
    /// The step changed the panel, and its readback shows this level.
    Changed(u8),
    /// Nothing was submitted: the panel is already at the end of its range.
    Unchanged,
    /// Refused or failed before any submission.
    Refused,
    /// A submission may have occurred without confirmation, or the operation
    /// failed after its admission.
    Uncertain,
    /// The Display endpoint is not serving.
    Unavailable,
}

/// Withdraws the route when dropped.
pub(super) struct Publication(Arc<BrightnessPort>);

impl Drop for Publication {
    fn drop(&mut self) {
        // A poisoned slot still withdraws: a key must not reach a drained owner.
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

impl BrightnessPort {
    pub(super) fn publish(
        self: &Arc<Self>,
        writer: Writer,
        brightness: SharedBrightness,
    ) -> Publication {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Route { writer, brightness });
        Publication(Arc::clone(self))
    }

    /// Blocking: one step through the published route. The slot is held only
    /// to copy the route, never across the operation.
    pub(in crate::session_native) fn step(
        &self,
        direction: Direction,
        canceled: &AtomicBool,
    ) -> StepOutcome {
        let route = match self.0.lock() {
            Ok(route) => route.clone(),
            Err(_) => None,
        };
        match route {
            Some(route) if !route.writer.stopping() => classify(route.writer.step_brightness(
                &route.brightness,
                direction,
                canceled,
            )),
            _ => StepOutcome::Unavailable,
        }
    }
}

/// The step's outcome from the recorded operation. A fatal error may follow
/// a submission, so it is uncertain.
fn classify(result: io::Result<(WriteOutcome, Option<u8>)>) -> StepOutcome {
    match result {
        Ok((_, Some(level))) => StepOutcome::Changed(level),
        Ok((outcome, None)) => match outcome.status {
            Status::Succeeded => StepOutcome::Unchanged,
            Status::Blocked | Status::Failed => StepOutcome::Refused,
            Status::Indeterminate => StepOutcome::Uncertain,
        },
        Err(_) => StepOutcome::Uncertain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_native::display_query::observation::Snapshot;

    fn outcome(status: Status) -> WriteOutcome {
        WriteOutcome {
            status,
            error: None,
            state: Snapshot::unavailable("test"),
        }
    }

    #[test]
    fn only_a_confirmed_change_carries_a_level() {
        assert_eq!(
            classify(Ok((outcome(Status::Succeeded), Some(40)))),
            StepOutcome::Changed(40)
        );
        assert_eq!(
            classify(Ok((outcome(Status::Succeeded), None))),
            StepOutcome::Unchanged
        );
        for status in [Status::Blocked, Status::Failed] {
            assert_eq!(classify(Ok((outcome(status), None))), StepOutcome::Refused);
        }
        assert_eq!(
            classify(Ok((outcome(Status::Indeterminate), None))),
            StepOutcome::Uncertain
        );
        assert_eq!(
            classify(Err(io::Error::other("worker lost"))),
            StepOutcome::Uncertain
        );
    }

    #[test]
    fn an_unpublished_port_is_unavailable() {
        let port = BrightnessPort::default();
        assert_eq!(
            port.step(Direction::Increase, &AtomicBool::new(false)),
            StepOutcome::Unavailable
        );
    }
}
