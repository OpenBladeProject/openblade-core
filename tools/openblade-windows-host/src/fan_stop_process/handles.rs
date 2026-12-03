//! The owner's signals as the Windows host consumes them (slice 5c-2's
//! `Shell`): built from the shell's caller lifetime, its retained Service
//! process and its store, so the host performs no I/O for any of them.
//!
//! Managed `ExecuteOwner` passes the same three: the linked stop token over
//! the Service and proxy signals, `store.ReadReservation(operation) ==
//! reservation`, and `OriginalServiceStillRunning`.

use super::lease::Caller;
use super::store::{RunFiles, read_reservation};
use openblade_domain::fan_stop::reservation::Reservation;
use std::sync::Arc;

/// A signal the shell answers on the owner's thread.
pub type Signal = Box<dyn FnMut() -> bool>;
/// A signal the shell answers from any thread.
pub type SharedSignal = Arc<dyn Fn() -> bool + Send + Sync>;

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

/// The three signals the Windows host takes, ready to move into its shell.
pub struct Handles {
    /// The caller asked for Auto or was lost.
    pub stop_requested: SharedSignal,
    /// The Service's reservation for this run is unchanged; an unreadable
    /// reservation is not.
    pub ownership_still_delegated: Signal,
    /// The original Service process still runs; any thread may ask.
    pub original_service_running: SharedSignal,
}

impl Handles {
    pub fn new<K, S, F>(caller: Arc<K>, service: Arc<S>, files: F, reservation: Reservation) -> Self
    where
        K: Caller + Send + Sync + 'static,
        S: ServiceProcess + 'static,
        F: RunFiles + 'static,
    {
        Self {
            stop_requested: Arc::new(move || caller.stopped().is_some()),
            ownership_still_delegated: Box::new(move || {
                read_reservation(&files, reservation.operation_id)
                    .is_ok_and(|current| current == reservation)
            }),
            original_service_running: Arc::new(move || service.running()),
        }
    }
}
