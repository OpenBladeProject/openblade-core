//! What the status watcher and the microphone mute watch share with the role:
//! the mute machine. Every change advances a counter the role waits on, so it
//! looks at the feed again only when something changed.
use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::sync::watch;

use super::super::mute_indicator::{
    MuteFeed,
    machine::{Failure, Machine, Pending},
};

pub(crate) struct Feed {
    machine: Mutex<Machine>,
    changes: watch::Sender<u64>,
}

impl Default for Feed {
    fn default() -> Self {
        Self {
            machine: Mutex::default(),
            changes: watch::channel(0).0,
        }
    }
}

impl Feed {
    fn machine(&self) -> MutexGuard<'_, Machine> {
        // A panic in a role cannot leave the machine half updated: every
        // update is one assignment sequence under the lock.
        self.machine.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        self.changes.send_modify(|count| *count += 1);
    }

    /// A connected status. `opened` is the first status of a new subscription.
    pub(super) fn connected(&self, delivery: bool, opened: bool) {
        self.machine().status(delivery, opened);
        self.changed();
    }

    /// A reconnect or an unreadable status: nothing is sent and what was sent
    /// is forgotten.
    pub(super) fn unavailable(&self) {
        self.machine().reconnecting();
        self.changed();
    }
}

impl MuteFeed for Feed {
    fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Called from the capture mute worker thread.
    fn muted(&self, state: Option<bool>) {
        self.machine().muted(state);
        self.changed();
    }

    fn pending(&self) -> Option<Pending> {
        self.machine().pending()
    }

    fn sent(&self, pending: Pending) {
        self.machine().sent(pending);
    }

    fn blocked(&self, pending: Pending) {
        self.machine().blocked(pending);
    }

    fn failed(&self, pending: Pending) -> Failure {
        self.machine().failed(pending)
    }
}
