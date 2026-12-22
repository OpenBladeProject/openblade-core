//! HyperBoost with the cooling pad connected (`service-cooling-pad-v1`), after
//! managed `SetHyperBoostCoreAsync` and its pad check in `ObserveAsync`.
//!
//! RZ09-0581 admits both pad paths with the same command pair: the fresh
//! observation selects one, and every enable setter must find it unchanged.
//! While OpenBlade owns a session that entered with the pad, a confirmed
//! absence of the pad runs one exit, with every admission of an explicit one.
//! A failed observation is no absence.
//!
//! Managed journals which path a session entered on. The native thermal
//! history has no such field, so it is kept in memory: after a Service restart
//! an owned session stays on without the pad, which is this model's other
//! admitted path, until one of the ordinary exits.
use super::*;
use crate::cooling_pad::runtime::Connection;
use std::time::Duration;

/// Managed's replies, literally.
pub(super) const ENTERED: &str = "HyperBoost is active. Keep the supported cooling pad connected.";
const CONNECT: &str = "Connect the supported cooling pad before enabling HyperBoost.";
/// The exit found the pad again, or could not tell. Nobody asked for it.
pub(super) const NOT_LEFT: &str = "The cooling pad is still connected.";
/// How often an exit that was refused is tried again: managed's observation
/// period.
const RETRY: Duration = crate::installed::readiness::subscription::REFRESH_INTERVAL;

/// The owned session that entered with the pad, and when its exit may next be
/// tried.
#[derive(Clone)]
pub(in super::super) struct Session {
    sid: String,
    session: u32,
    next: Instant,
}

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
    /// Lets the next tick try the exit again.
    #[cfg(test)]
    pub(in super::super::super) fn retry_leave_without_pad(&self) {
        if let Some(held) = self.pad_session.borrow_mut().as_mut() {
            held.next = Instant::now();
        }
    }

    /// When the exit may next be tried; None without a session to end.
    #[cfg(test)]
    pub(in super::super::super) fn leave_without_pad_due(&self) -> Option<Instant> {
        self.pad_session.borrow().as_ref().map(|held| held.next)
    }

    /// Keeps which path a confirmed entry took. A request that found
    /// HyperBoost already active took none and changes nothing.
    pub(super) fn entered_with_pad(&self, status: u8, (path, sid, session): (Path, String, u32)) {
        let path = path.lock().ok().and_then(|path| *path);
        if let (1, Some(path)) = (status, path) {
            self.pad_session
                .replace((path == Pad::Present).then(|| Session {
                    sid,
                    session,
                    next: Instant::now(),
                }));
        }
    }

    /// Managed's one exit of an owned session whose pad left. The pad's own
    /// loop reports the absence, and the step confirms it before it writes.
    /// Returns the exit's status to publish.
    pub(in super::super::super) async fn leave_without_pad(
        &self,
        mailbox: &MailboxSource,
        status: impl FnOnce() -> Snapshot,
    ) -> io::Result<Option<Snapshot>> {
        let Some(Session { sid, session, next }) = self.pad_session.borrow().clone() else {
            return Ok(None);
        };
        let absent = self
            .cooling_pad()
            .is_some_and(|pad| pad.shared().status().connection == Connection::Absent);
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(None);
        };
        if !absent || Instant::now() < next || self.in_low_power() {
            return Ok(None);
        }
        let Ok(_serial) = self.gate.try_lock() else {
            return Ok(None);
        };
        verify_retained_failure(&self.fatal)?;
        if let Some(held) = self.pad_session.borrow_mut().as_mut() {
            held.next = Instant::now() + RETRY;
        }
        let storage = match self.capture(&sid, session, reader.custody()) {
            Ok((storage, _)) => storage,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            // Another controller, a locked session or another user: the exit
            // is tried again.
            Err(_) => return Ok(None),
        };
        if !self.owns_hyperboost(&storage) {
            self.pad_session.replace(None);
            return Ok(None);
        }
        let deadline = Instant::now() + crate::service_frame::RECONCILE_BUDGET;
        let left = Arc::<AtomicBool>::default();
        let exit = self
            .exit_owned_hyperboost_locked(
                mailbox,
                Exit {
                    caller: Caller {
                        pid: Some(std::process::id()),
                        logon: Logon::Interactive,
                        session,
                        control_session: Some(session),
                    },
                    sid: &sid,
                    request: &triggers::lifecycle::lifecycle_request(),
                    storage: &storage,
                    deadline,
                    bound: deadline + crate::service_frame::RECONCILE_MARGIN,
                    status: status(),
                    pad_left: Some(left.clone()),
                },
            )
            .await?;
        // One attempt for each owned session, as managed's.
        if left.load(Ordering::Acquire) || !self.owns_hyperboost(&storage) {
            self.pad_session.replace(None);
        }
        Ok(exit.and_then(|exit| exit.stepped.snapshot))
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
