//! The bound on what one helper's relay does once it is told to stop.
//!
//! The Agent's handle (`Handle`) stops the relay and waits up to `FINISH`
//! for its thread. The thread's port (`Fenced`) keeps the stop's promise:
//!
//! - A stop withdraws every request not yet written, except a release
//!   (`service::exchange` reads the cancel flag this sets).
//! - At most one exchange runs after the stop: the one in flight, or else
//!   the settle's owed release. A later send answers `NotSent` unsent, so
//!   the debt stays owed and is reported. One exchange under stop takes at
//!   most the connect budget and, once written, the stop grace, which
//!   `FINISH` covers.
//! - A thread that outlives `FINISH` is retired: no exchange starts after
//!   it, so no late release follows the next helper. One already running
//!   when the handle gives up still ends within its own budgets.
use std::{
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Release},
        },
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

use tokio::sync::watch;

use super::{
    endpoint::Port,
    wire::{Operation, Outcome, RowStatus},
};
use crate::session_native::{
    function_row::STOP_REPLY_GRACE, service_client::REPORT_CONNECT_BUDGET,
};

/// How long stopping a relay waits for its thread: one exchange under stop
/// (the connect budget, then the stop grace once written), and a second
/// more for the rest of the settle.
pub(crate) const FINISH: Duration = Duration::from_millis(
    REPORT_CONNECT_BUDGET.as_millis() as u64 + STOP_REPLY_GRACE.as_millis() as u64 + 1_000,
);

/// A new relay's two ends: the Agent's handle and its thread's fence.
pub(crate) fn fence() -> (Handle, Fence) {
    let (stop, stopped) = watch::channel(false);
    let (alive, finished) = mpsc::channel();
    let retired = Arc::new(AtomicBool::new(false));
    (
        Handle {
            stop,
            finished,
            retired: Arc::clone(&retired),
        },
        Fence {
            stop: stopped,
            retired,
            _alive: alive,
        },
    )
}

/// The Agent's end of one relay.
pub(crate) struct Handle {
    stop: watch::Sender<bool>,
    finished: mpsc::Receiver<()>,
    retired: Arc<AtomicBool>,
}

/// How stopping a relay came out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Finish {
    /// The thread is done.
    Finished,
    /// The thread outlived the wait; it starts no further exchange.
    Retired,
}

impl Handle {
    /// Stops the relay and waits up to `within` for its thread.
    pub(crate) fn stop(&self, within: Duration) -> Finish {
        self.stop.send_replace(true);
        // The thread's fence is dropped when it ends, which disconnects.
        match self.finished.recv_timeout(within) {
            Err(RecvTimeoutError::Timeout) => {
                self.retired.store(true, Release);
                Finish::Retired
            }
            Ok(()) | Err(RecvTimeoutError::Disconnected) => Finish::Finished,
        }
    }
}

/// The relay thread's end: its stop, and its life, which ends when the
/// fence (or the port made from it) is dropped.
pub(crate) struct Fence {
    stop: watch::Receiver<bool>,
    retired: Arc<AtomicBool>,
    _alive: mpsc::Sender<()>,
}

impl Fence {
    /// The stop, for the relay's own loop.
    pub(crate) fn stopped(&self) -> watch::Receiver<bool> {
        self.stop.clone()
    }

    /// `port` under this fence; `canceled` is the flag `port`'s exchange
    /// reads.
    pub(crate) fn port<P: Port>(self, port: P, canceled: Arc<AtomicBool>) -> Fenced<P> {
        Fenced {
            port,
            canceled,
            fence: self,
            spent: false,
        }
    }
}

/// A port that keeps the stop's bounds (module doc).
pub(crate) struct Fenced<P> {
    port: P,
    canceled: Arc<AtomicBool>,
    fence: Fence,
    /// An exchange has run after the stop.
    spent: bool,
}

impl<P> Fenced<P> {
    /// The port, once the relay is done with it.
    #[cfg(test)]
    pub(crate) fn into_inner(self) -> P {
        self.port
    }

    fn stopping(&self) -> bool {
        *self.fence.stop.borrow() || self.fence.stop.has_changed().is_err()
    }
}

impl<P: Port> Port for Fenced<P> {
    fn status(&self) -> Option<RowStatus> {
        self.port.status()
    }

    async fn send(&mut self, operation: Operation) -> Outcome {
        if self.spent || self.fence.retired.load(Acquire) {
            return Outcome::NotSent;
        }
        if self.stopping() {
            self.canceled.store(true, Release);
        }
        let outcome = {
            let Self {
                port,
                canceled,
                fence,
                ..
            } = &mut *self;
            let send = port.send(operation);
            tokio::pin!(send);
            // A stop during the exchange withdraws it if not yet written.
            tokio::select! {
                biased;
                outcome = &mut send => outcome,
                _ = fence.stop.wait_for(|stop| *stop) => {
                    canceled.store(true, Release);
                    send.await
                }
            }
        };
        if self.stopping() {
            self.spent = true;
        }
        outcome
    }
}
