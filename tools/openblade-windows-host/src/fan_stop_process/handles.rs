//! The owner's signals as the Windows host consumes them
//! ([`crate::fan_stop_host::Shell`]): built from the shell's caller
//! lifetime, its retained Service process and its store, so the host
//! performs no I/O for any of them.
//!
//! Managed `ExecuteOwner` passes the same three: the linked stop token over
//! the Service and proxy signals, `store.ReadReservation(operation) ==
//! reservation`, and `OriginalServiceStillRunning`.

use super::lease::Caller;
use super::store::{RunFiles, read_reservation};
use crate::fan_stop_host::Shell;
use openblade_domain::fan_stop::reservation::Reservation;
use std::sync::Arc;

/// One observation of the original Service process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Observed {
    /// The same process still runs.
    Running,
    /// It has exited.
    Exited,
    /// Its evidence was lost: it can no longer be proven present.
    Lost,
}

impl Observed {
    /// Only a process seen running is running: a lost observation ends
    /// Stop as an exit does, since the Stop it reserved can no longer be
    /// tied to it.
    pub const fn running(self) -> bool {
        matches!(self, Self::Running)
    }
}

/// The original Service process as the shell retained it.
pub trait ServiceProcess: Send + Sync {
    fn observe(&self) -> Observed;

    fn running(&self) -> bool {
        self.observe().running()
    }
}

/// The host's three signals: the caller asked for Auto or was lost (which
/// also ends the sampler's preparation); the Service's reservation for this
/// run is unchanged, and an unreadable reservation is not; the original
/// Service process still runs, asked from any thread.
pub fn shell<K, S, F>(caller: Arc<K>, service: Arc<S>, files: F, reservation: Reservation) -> Shell
where
    K: Caller + Send + Sync + 'static,
    S: ServiceProcess + 'static,
    F: RunFiles + 'static,
{
    Shell {
        stop_requested: Arc::new(move || caller.stopped().is_some()),
        ownership_still_delegated: Box::new(move || {
            read_reservation(&files, reservation.operation_id)
                .is_ok_and(|current| current == reservation)
        }),
        original_service_running: Arc::new(move || service.running()),
    }
}
