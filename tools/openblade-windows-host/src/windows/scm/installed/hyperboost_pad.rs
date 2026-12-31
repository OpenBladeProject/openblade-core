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
//! - **One exit.** A refused exit sent nothing, so it is tried again: every
//!   2 s, or, while its prereads get no reply, up to 15 s later
//!   (`step_spacing`). Any other end forgets the session, a possible
//!   submission included.
//!
//! Managed journals which path a session entered on. The native thermal
//! history has no such field, so it is kept in memory with the entry's own
//! request (`Session`), and no other entry is ended for the pad. After a
//! Service restart an owned session stays on without the pad, which is this
//! model's other admitted path, until one of the ordinary exits.
use super::{cleanup::CleanupExit, *};
use crate::{
    cooling_pad::runtime::Connection,
    installed::readiness::mailbox_read::step_spacing::{self, Spacing},
};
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

/// The owned HyperBoost that entered with the pad.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super::super) struct Session {
    /// The request of its entry's Confirmed row.
    pub(in super::super::super) entry: String,
    /// When its exit may next be tried.
    pub(in super::super::super) due: Instant,
    /// The wait after a try whose prereads got no reply.
    pub(in super::super::super) spacing: Spacing,
}

impl Runtime {
    /// `Runtime::pad_session`, to read it or to change it.
    #[cfg(test)]
    pub(in super::super::super) fn pad_session_for_tests(
        &self,
    ) -> &std::cell::RefCell<Option<Session>> {
        &self.pad_session
    }

    /// Keeps which path a confirmed entry took. A request that found
    /// HyperBoost already active took none and changes nothing.
    pub(super) fn entered_with_pad(&self, status: u8, path: &Path) {
        let path = path.lock().ok().and_then(|path| *path);
        if let (1, Some(path)) = (status, path) {
            let entered = || self.captured.borrow().as_ref()?.hyperboost_owner();
            let entered = (path == Pad::Present).then(entered).flatten();
            self.pad_session.replace(entered.map(|entered| Session {
                entry: entered.request,
                due: Instant::now(),
                spacing: Spacing::default(),
            }));
        }
    }

    /// Whether the entry of `request` is the one that took the pad's path.
    pub(super) fn needs_pad(&self, request: &str) -> bool {
        let session = self.pad_session.borrow();
        session
            .as_ref()
            .is_some_and(|session| session.entry == request)
    }

    /// Managed's one exit of an owned session whose pad left. Returns whether
    /// it left firmware in a state no publication shows yet. Low power makes
    /// no attempt: its own preparation exits. Only fatal admission evidence is
    /// an error.
    pub(in super::super::super) async fn leave_without_pad(
        &self,
        mailbox: &MailboxSource,
    ) -> io::Result<bool> {
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(false);
        };
        let before = reader.answers();
        let waits = |session: &Session| {
            let now = Instant::now();
            now < session.due || session.spacing.waits(before, now)
        };
        if self.pad_session.borrow().as_ref().is_none_or(waits) {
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
        // The same tick may have sampled the adapter already, and its
        // reconciliation must read neither as a sleep.
        self.running();
        let scope = CleanupScope::PadLeft {
            generation: gate.generation,
        };
        let deadline = Instant::now() + crate::service_frame::RECONCILE_BUDGET;
        let exit = self
            .exit_owned_hyperboost_held(mailbox, scope, deadline)
            .await?;
        if matches!(
            exit,
            CleanupExit::Refused | CleanupExit::Exhausted | CleanupExit::Unknown
        ) {
            if let Some(session) = self.pad_session.borrow_mut().as_mut() {
                let now = Instant::now();
                session.due = now + RETRY;
                let after = reader.answers();
                session
                    .spacing
                    .failed(step_spacing::LOOP, before, after, now);
            }
        } else {
            self.pad_session.replace(None);
        }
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
