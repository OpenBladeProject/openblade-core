//! The worker's only path to driver output (managed `DriverKeyboardOutput`
//! and the output decisions of `SnapTapDriverLoop`).
//!
//! It records which keys Windows was sent down and not yet up, so a stop
//! that refuses output can release them instead of leaving a key stuck.
//! SnapTap priority output stays bound to the SnapTap target window and its
//! layout. A forwarded key replaces the physical key, which Windows delivers
//! to the current foreground, so it takes the focus-free route that only the
//! stop refuses: function-row keys, and A/D while priority is off.
use std::collections::BTreeSet;

use super::priority::{Batch, Sent, Uncertain};
use super::protocol::Stroke;

/// Managed `DriverOutputDecision`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    Allowed,
    TargetChanged,
    StopRequested,
}

/// Managed `IsOutputTargetCurrent`.
pub fn is_output_target_current(
    target_window: usize,
    target_layout: usize,
    current_window: usize,
    current_layout: usize,
    output_allowed: bool,
) -> bool {
    target_window != 0
        && target_layout != 0
        && current_window == target_window
        && current_layout == target_layout
        && output_allowed
}

/// Managed `OutputDecision`: the priority route. A stop requested while the
/// worker is not yet stopping refuses; the stop's own releases pass.
pub fn output_decision(
    target_window: usize,
    target_layout: usize,
    current_window: usize,
    current_layout: usize,
    stopping: bool,
    stop_requested: bool,
) -> Decision {
    if !is_output_target_current(
        target_window,
        target_layout,
        current_window,
        current_layout,
        true,
    ) {
        Decision::TargetChanged
    } else {
        function_row_output_decision(stopping, stop_requested)
    }
}

/// Managed `FunctionRowOutputDecision`: the focus-free route. Binding a
/// forwarded key to the SnapTap target refused it whenever focus moved
/// during its send, such as the F4 release after Alt+F4 closed the window,
/// and latched the worker as uncertain output; only the stop refuses it.
pub fn function_row_output_decision(stopping: bool, stop_requested: bool) -> Decision {
    if !stopping && stop_requested {
        Decision::StopRequested
    } else {
        Decision::Allowed
    }
}

/// What the transport did with a stroke the decision allowed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Submitted {
    Sent,
    /// The transport's own final check refused before submission.
    Deferred,
}

/// The routes' decisions and the transport behind them.
pub trait Submit {
    /// The decision for the priority route, or the focus-free one.
    fn decide(&mut self, focus_free: bool) -> Decision;
    /// One stroke, after the transport's final check on the same route.
    /// An error may follow a submission.
    fn submit(&mut self, stroke: Stroke, focus_free: bool) -> Result<Submitted, Uncertain>;
}

impl<S: Submit + ?Sized> Submit for &mut S {
    fn decide(&mut self, focus_free: bool) -> Decision {
        (**self).decide(focus_free)
    }

    fn submit(&mut self, stroke: Stroke, focus_free: bool) -> Result<Submitted, Uncertain> {
        (**self).submit(stroke, focus_free)
    }
}

/// A function-row stroke that did not reach the driver for certain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FunctionRowFault {
    /// Refused before submission. The processor still treats the stroke as
    /// uncertain and faults; only the output knows it was refused.
    Refused(Decision),
    Uncertain,
}

/// Managed `DriverKeyboardOutput`.
#[derive(Default)]
pub struct DriverOutput {
    delivered: BTreeSet<u16>,
    focus_free_delivered: BTreeSet<u16>,
    release_uncertain: bool,
    snap_stop_refused: bool,
    function_stop_refused: bool,
    function_refused_down: Option<u16>,
}

impl DriverOutput {
    pub fn delivered_count(&self) -> usize {
        self.delivered.len()
    }

    pub fn is_delivered(&self, scan: u16) -> bool {
        self.delivered.contains(&scan)
    }

    pub fn release_uncertain(&self) -> bool {
        self.release_uncertain
    }

    /// A/D output a stop refused before anything in its batch was submitted.
    pub fn snap_stop_refused(&self) -> bool {
        self.snap_stop_refused
    }

    /// Function-row output a stop refused before submission.
    pub fn function_stop_refused(&self) -> bool {
        self.function_stop_refused
    }

    /// A function-row press the stop refused; it never reached Windows.
    pub fn function_refused_down(&self) -> Option<u16> {
        self.function_refused_down
    }

    /// The A/D processor's senders: how many strokes were submitted, in
    /// order. Only a refusal before the batch's first stroke can be clean.
    pub fn send_batch(&mut self, batch: Batch, focus_free: bool, submit: &mut impl Submit) -> Sent {
        for (index, stroke) in batch.strokes().enumerate() {
            let decision = self.send(stroke, focus_free, submit)?;
            if decision != Decision::Allowed {
                self.snap_stop_refused |= index == 0 && decision == Decision::StopRequested;
                return Ok(index);
            }
        }
        Ok(batch.count())
    }

    /// The function-row processor's sender.
    pub fn send_function_row(
        &mut self,
        stroke: Stroke,
        submit: &mut impl Submit,
    ) -> Result<(), FunctionRowFault> {
        match self.send(stroke, true, submit) {
            Ok(Decision::Allowed) => Ok(()),
            Ok(decision) => {
                if decision == Decision::StopRequested {
                    self.function_stop_refused = true;
                    if stroke.down {
                        self.function_refused_down = Some(stroke.scan);
                    }
                }
                Err(FunctionRowFault::Refused(decision))
            }
            Err(Uncertain) => Err(FunctionRowFault::Uncertain),
        }
    }

    /// Submits `stroke` only when the decision allows it. A refusal is
    /// decided before submission, so nothing reached the driver.
    pub fn send(
        &mut self,
        stroke: Stroke,
        focus_free: bool,
        submit: &mut impl Submit,
    ) -> Result<Decision, Uncertain> {
        let decision = submit.decide(focus_free);
        if decision != Decision::Allowed {
            return Ok(decision);
        }
        if submit.submit(stroke, focus_free)? == Submitted::Deferred {
            // Only a stop that still holds counts as one.
            let again = submit.decide(focus_free);
            return Ok(if again == Decision::Allowed {
                Decision::TargetChanged
            } else {
                again
            });
        }
        if stroke.down {
            self.delivered.insert(stroke.scan);
            if focus_free {
                self.focus_free_delivered.insert(stroke.scan);
            } else {
                self.focus_free_delivered.remove(&stroke.scan);
            }
        } else {
            self.delivered.remove(&stroke.scan);
            self.focus_free_delivered.remove(&stroke.scan);
        }
        Ok(decision)
    }

    /// Sends an up for every key Windows may still hold down, in scan-code
    /// order. True only when every release was submitted; a failed
    /// submission may have reached the driver. A refusal is decided before
    /// submission, so the remaining keys are still released.
    pub fn try_release_delivered(&mut self, submit: &mut impl Submit) -> bool {
        let held: Vec<u16> = self.delivered.iter().copied().collect();
        for scan in held {
            let focus_free = self.focus_free_delivered.contains(&scan);
            if self
                .send(Stroke { scan, down: false }, focus_free, submit)
                .is_err()
            {
                self.release_uncertain = true;
                return false;
            }
        }
        self.delivered.is_empty()
    }
}
