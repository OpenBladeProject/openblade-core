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

/// Shared by the installed monitor between the two roles. Tests publish
/// another route type to check the endpoint's publication order.
pub(in crate::session_native) struct BrightnessPort<R = Route>(Mutex<Option<R>>);

impl<R> Default for BrightnessPort<R> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}

#[derive(Clone)]
pub(in crate::session_native) struct Route {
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
pub(super) struct Publication<R = Route>(Arc<BrightnessPort<R>>);

impl<R> Drop for Publication<R> {
    fn drop(&mut self) {
        // A poisoned slot still withdraws: a key must not reach a drained owner.
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

impl<R> BrightnessPort<R> {
    pub(super) fn publish(self: &Arc<Self>, route: R) -> Publication<R> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(route);
        Publication(Arc::clone(self))
    }

    /// Whether a route is published.
    #[cfg(test)]
    pub(super) fn published(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
}

impl BrightnessPort {
    pub(super) fn publish_route(
        self: &Arc<Self>,
        writer: Writer,
        brightness: SharedBrightness,
    ) -> Publication {
        self.publish(Route { writer, brightness })
    }

    /// Blocking: one step through the published route. The slot is held only
    /// to copy the route, never across the operation.
    ///
    /// A step that copied the route just before the endpoint withdrew it may
    /// still run while the owner drains. It is bounded there: the endpoint
    /// sets its stop before the drain, which `stopping` and the write fence
    /// both observe, so the step is refused before any submission; one that
    /// passed the fence first is recorded through the checkpoint like any
    /// other, and a worker lost to the drain makes it `Uncertain`.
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
