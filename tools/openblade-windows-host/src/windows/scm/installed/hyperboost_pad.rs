//! HyperBoost with the cooling pad connected (`service-cooling-pad-v1`), after
//! managed `SetHyperBoostCoreAsync` and its pad check in `ObserveAsync`.
//!
//! RZ09-0581 admits both pad paths with the same command pair: the fresh
//! observation selects one, and every enable setter must find it unchanged.
//! While OpenBlade owns a session that entered with the pad, a confirmed
//! absence of the pad runs one exit. A failed observation is no absence.
//!
//! - **Admission.** Managed's exit reads no console session, so a locked one
//!   exits too. This is the Service's own cleanup exit
//!   (`Runtime::exit_owned_hyperboost_held`) under `CleanupScope::PadLeft`,
//!   with the admission, the ownership and the overtaking boundaries of a
//!   display-off's (`cleanup::display_off`). The pad's own loop reports the
//!   absence, and the exit confirms it before its first row
//!   (`ExitPermit::resolve`).
//! - **Destination.** The Balanced restore pair first, then the saved intent,
//!   as at a display-off. The admission names no console user, so the exit may
//!   resolve no saved intent, and only one owed reconciliation can apply it:
//!   the same tick's when the session is unlocked, else the first after the
//!   unlock. Until then the laptop stays in Balanced.
//! - **One exit.** A refused exit sent nothing, so it is tried again. Any
//!   other end forgets the session, a possible submission included.
//!
//! Managed journals which path a session entered on. The native thermal
//! history has no such field, so it is kept in memory: after a Service restart
//! an owned session stays on without the pad, which is this model's other
//! admitted path, until one of the ordinary exits.
use super::{cleanup::CleanupExit, *};
use crate::cooling_pad::runtime::Connection;
use std::time::Duration;

/// Managed's replies, literally.
pub(super) const ENTERED: &str = "HyperBoost is active. Keep the supported cooling pad connected.";
const CONNECT: &str = "Connect the supported cooling pad before enabling HyperBoost.";
/// How often an exit that was refused is tried again: managed's observation
/// period.
const RETRY: Duration = crate::installed::readiness::subscription::REFRESH_INTERVAL;

/// Managed reads an ambiguous pad as neither path.
pub(super) fn from(connection: Connection) -> Pad {
    match connection {
        Connection::Absent => Pad::Absent,
        Connection::PresentExact => Pad::Present,
        _ => Pad::ObservationFailed,
    }
}

/// Why an enable setter of an entry on `path` was refused.
pub(super) fn refusal(path: Option<Pad>) -> &'static str {
    match path {
        Some(Pad::Present) => CONNECT,
        _ => PAD_ABSENCE,
    }
}

impl Runtime {
    /// `Runtime::pad_exit_due`, to read it or to move it.
    #[cfg(test)]
    pub(in super::super::super) fn pad_exit_due_for_tests(
        &self,
    ) -> &std::cell::Cell<Option<Instant>> {
        &self.pad_exit_due
    }

    /// Keeps which path a confirmed entry took. A request that found
    /// HyperBoost already active took none and changes nothing.
    pub(super) fn entered_with_pad(&self, status: u8, path: &Path) {
        let path = path.lock().ok().and_then(|path| *path);
        if let (1, Some(path)) = (status, path) {
            self.pad_exit_due
                .set((path == Pad::Present).then(Instant::now));
        }
    }

    /// Managed's one exit of an owned session whose pad left. Returns whether
    /// it left firmware in a state no publication shows yet. Low power makes
    /// no attempt: its own preparation exits. Only fatal admission evidence is
    /// an error.
    pub(in super::super::super) async fn leave_without_pad(
        &self,
        mailbox: &MailboxSource,
    ) -> io::Result<bool> {
        if self
            .pad_exit_due
            .get()
            .is_none_or(|due| Instant::now() < due)
        {
            return Ok(false);
        }
        let absent = self
            .cooling_pad()
            .is_some_and(|pad| pad.shared().status().connection == Connection::Absent);
        if !absent || self.in_low_power() {
            return Ok(false);
        }
        // A gate no one can read names no generation to admit the exit at.
        let Some(gate) = self.low_power.get().and_then(|read| read()) else {
            return Ok(false);
        };
        let Ok(_serial) = self.gate.try_lock() else {
            return Ok(false);
        };
        verify_retained_failure(&self.fatal)?;
        let scope = CleanupScope::PadLeft {
            generation: gate.generation,
        };
        let deadline = Instant::now() + crate::service_frame::RECONCILE_BUDGET;
        let exit = self
            .exit_owned_hyperboost_held(mailbox, scope, deadline)
            .await?;
        self.pad_exit_due.set(match exit {
            CleanupExit::Refused | CleanupExit::Exhausted => Some(Instant::now() + RETRY),
            _ => None,
        });
        match exit {
            CleanupExit::Exited => {
                self.lifecycle_owes();
                self.record_exit(
                    "Applied",
                    "OpenBlade-owned HyperBoost exited after the cooling pad was disconnected.",
                );
            }
            CleanupExit::Unresolved => self.record_exit(
                "Failed",
                "OpenBlade-owned HyperBoost was not confirmed off after the cooling pad was disconnected. OpenBlade will not retry it.",
            ),
            _ => {}
        }
        // A suspend that overtook the exit is waiting for this tick, and the
        // resume reads the device itself.
        Ok(exit == CleanupExit::Exited && !self.in_low_power())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_exact_pad_is_present() {
        for (connection, pad) in [
            (Connection::Absent, Pad::Absent),
            (Connection::PresentExact, Pad::Present),
            (Connection::Ambiguous, Pad::ObservationFailed),
            (Connection::ObservationFailed, Pad::ObservationFailed),
            (Connection::Unavailable, Pad::ObservationFailed),
        ] {
            assert_eq!(from(connection), pad, "{connection:?}");
        }
    }
}
