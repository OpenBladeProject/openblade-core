//! What the status watcher, the input sink and the sender share: the keyboard
//! the latest status asks to observe and the pulses waiting to be sent.
//!
//! One lock holds both, so a pulse can only be queued while the selection that
//! admits it stands. Withdrawing the selection empties the queue in the same
//! step, so no pulse outlives the ownership that asked for it.
//!
//! A reconnect follows managed's `ServiceReactiveLightingLoop`: it keeps the
//! selection, and with it the input registration, because tearing them down
//! leaves a visible dead zone on every short pipe reconnect. It empties the
//! queue, so nothing pressed before the reconnect is sent after it. The Service
//! checks the ownership of every pulse it receives.
//!
//! Each sink the supervisor starts has an epoch. A press carries the epoch of
//! the sink that observed it, and a press of any other sink is dropped: a sink
//! that was detached while it was stuck can still deliver keys after the
//! selection returned and a new sink was started.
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
    /// The epoch of the sink whose presses are accepted.
    epoch: u64,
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

    /// A reconnect: the selection stands, what was queued is forgotten.
    pub(super) fn reconnecting(&self) {
        self.state().queue.clear();
        self.changed();
    }

    /// An unreadable or unverified status: observe nothing and forget every
    /// pulse.
    pub(super) fn withdrawn(&self) {
        self.connected(None);
    }

    /// The keyboard to observe now.
    pub(super) fn selected(&self) -> Option<KeyboardModel> {
        self.state().selected
    }

    /// A new epoch: the presses of every earlier sink are dropped from now on.
    /// The supervisor takes one before it starts a sink and another when it
    /// retires it.
    pub(super) fn next_epoch(&self) -> u64 {
        let mut state = self.state();
        state.epoch += 1;
        state.epoch
    }

    /// A key packet of the keyboard the sink of `epoch` recognized. It lights
    /// a slot only when that sink is the current one, that keyboard is the one
    /// the status selected and the key has a slot, as managed publishes only
    /// when `deviceKind` equals the verified kind. Called from the sink's
    /// thread.
    pub(super) fn press(
        &self,
        epoch: u64,
        device: KeyboardModel,
        make_code: u16,
        flags: u16,
        observed: i64,
    ) {
        {
            let mut state = self.state();
            if state.epoch != epoch || state.selected != Some(device) {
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
