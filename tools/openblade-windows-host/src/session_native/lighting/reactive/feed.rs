//! What the status watcher, the input sink and the sender share: the keyboard
//! the latest status asks to observe and the pulses waiting to be sent.
//!
//! One lock holds both, so a pulse can only be queued while the selection that
//! admits it stands. Withdrawing the selection, a reconnect or an unreadable
//! status empties the queue in the same step, so no pulse outlives the
//! ownership that asked for it and none is sent after a reconnect.
//!
//! Every change that matters to the sender advances a counter it waits on.
use std::sync::{Mutex, MutexGuard, PoisonError};

use openblade_domain::reactive_key_map::KeyboardModel;
use tokio::sync::watch;

use super::queue::{Pulse, Queue};

#[derive(Default)]
struct State {
    selected: Option<KeyboardModel>,
    queue: Queue,
}

pub(crate) struct Feed {
    state: Mutex<State>,
    /// Advances when the selection or the queue changes.
    changes: watch::Sender<u64>,
}

impl Default for Feed {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            changes: watch::channel(0).0,
        }
    }
}

impl Feed {
    fn state(&self) -> MutexGuard<'_, State> {
        // Every update is one short assignment sequence under the lock.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        self.changes.send_modify(|count| *count += 1);
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// A connected status: observe this keyboard, or nothing. A different
    /// keyboard or none discards what was queued.
    pub(super) fn connected(&self, selected: Option<KeyboardModel>) {
        {
            let mut state = self.state();
            if state.selected != selected {
                state.queue.clear();
            }
            state.selected = selected;
        }
        self.changed();
    }

    /// A reconnect or an unreadable status: observe nothing and forget every
    /// pulse.
    pub(super) fn unavailable(&self) {
        self.connected(None);
        self.state().queue.clear();
    }

    /// The keyboard to observe now.
    pub(super) fn selected(&self) -> Option<KeyboardModel> {
        self.state().selected
    }

    /// A key packet of the keyboard the sink recognized. It lights a slot
    /// only when that keyboard is the one the status selected and the key has
    /// a slot, as managed publishes only when `deviceKind` equals the
    /// verified kind. Called from the sink's thread.
    pub(super) fn press(&self, device: KeyboardModel, make_code: u16, flags: u16, observed: i64) {
        {
            let mut state = self.state();
            if state.selected != Some(device) {
                return;
            }
            let Some(slot) = device.slot(make_code, flags) else {
                return;
            };
            state.queue.push(Pulse { slot, observed });
        }
        self.changed();
    }

    /// The next pulse to send, while the keyboard is still selected.
    pub(super) fn next(&self) -> Option<Pulse> {
        let mut state = self.state();
        state.selected?;
        state.queue.pop()
    }

    /// Drop every pulse waiting, as after a send that failed.
    pub(super) fn discard(&self) {
        self.state().queue.clear();
    }

    /// Whether pulses were dropped for lack of room since this was last asked.
    pub(super) fn take_dropped(&self) -> bool {
        self.state().queue.take_dropped()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.state().queue.is_empty()
    }
}
