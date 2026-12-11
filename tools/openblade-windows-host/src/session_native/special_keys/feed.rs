//! What the status watcher, the input stage and the executor share: the
//! admission the latest status gives and the presses waiting to run.
//!
//! One lock holds both, so a press can only be queued while the admission that
//! allows it stands, and a status that withdraws or narrows the admission
//! drops the presses it no longer allows in the same step. A reconnect empties
//! the queue, so a key pressed before the reconnect is never run after it.
//! Managed keeps its queued presses across a reconnect; this is a deliberate,
//! documented deviation that fails towards no action.
//!
//! `press` is what a key hook calls, so it never waits on the executor and
//! never blocks beyond the short lock: a press that does not fit is refused
//! at once (managed `BoundedEnumActionPump.TryEnqueue`). The admission is also
//! mirrored in two atomics (`admits`, `device`) that a hook can read without
//! the lock.
use std::{
    collections::VecDeque,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU8, Ordering::Relaxed},
    },
};

use openblade_domain::{function_row::Device, special_keys::Slot};
use tokio::sync::watch;

use super::status::Admission;

/// Managed `BoundedEnumActionPump.DefaultCapacity`.
pub(super) const CAPACITY: usize = 16;

/// Why a press was not queued.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Refused {
    /// The status does not admit this key, so it passes through.
    NotAdmitted,
    /// The executor is behind and the queue is full.
    Full,
}

struct State {
    admission: Option<Admission>,
    queue: VecDeque<Slot>,
    /// A press was refused for lack of room since this was last asked.
    dropped: bool,
}

/// The queue is created at its bound, so a press never grows it: `Feed::press`
/// also runs inside the low-level hook's callback.
impl Default for State {
    fn default() -> Self {
        Self {
            admission: None,
            queue: VecDeque::with_capacity(CAPACITY),
            dropped: false,
        }
    }
}

pub(crate) struct Feed {
    state: Mutex<State>,
    /// The admitted `SpecialKeySlotSet`, readable without the lock.
    slots: AtomicU8,
    /// 0 none, 1 RZ09-0581, 2 RZ09-0528.
    device: AtomicU8,
    /// Advances when the admission or the queue changes.
    changes: watch::Sender<u64>,
}

impl Default for Feed {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            slots: AtomicU8::new(0),
            device: AtomicU8::new(0),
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

    fn publish(&self, admission: Option<Admission>) {
        self.device.store(
            match admission.map(|admission| admission.device) {
                None => 0,
                Some(Device::Rz09_0581) => 1,
                Some(Device::Rz09_0528) => 2,
                Some(Device::Rz09_0484) => 0,
            },
            Relaxed,
        );
        self.slots
            .store(admission.map_or(0, |admission| admission.slots), Relaxed);
    }

    /// A connected status: the admission it gives, or none. A press of a key
    /// the admission no longer allows is dropped.
    pub(super) fn connected(&self, admission: Option<Admission>) {
        {
            let mut state = self.state();
            state
                .queue
                .retain(|&slot| admission.is_some_and(|admission| admission.admits(slot)));
            state.admission = admission;
            self.publish(admission);
        }
        self.changed();
    }

    /// A reconnect: the admission stands, what was queued is forgotten.
    pub(super) fn reconnecting(&self) {
        self.state().queue.clear();
        self.changed();
    }

    /// An unreadable or unverified status: nothing is admitted.
    pub(super) fn withdrawn(&self) {
        self.connected(None);
    }

    /// Whether the status admits `slot`, without the lock.
    pub(crate) fn admits(&self, slot: Slot) -> bool {
        self.slots.load(Relaxed) & slot.flag() != 0
    }

    /// The exact model the status admits, without the lock.
    pub(crate) fn device(&self) -> Option<Device> {
        match self.device.load(Relaxed) {
            1 => Some(Device::Rz09_0581),
            2 => Some(Device::Rz09_0528),
            _ => None,
        }
    }

    /// A press of `slot`, called from the input stage's thread.
    pub(crate) fn press(&self, slot: Slot) -> Result<(), Refused> {
        {
            let mut state = self.state();
            if !state
                .admission
                .is_some_and(|admission| admission.admits(slot))
            {
                return Err(Refused::NotAdmitted);
            }
            if state.queue.len() >= CAPACITY {
                state.dropped = true;
                drop(state);
                self.changed();
                return Err(Refused::Full);
            }
            state.queue.push_back(slot);
        }
        self.changed();
        Ok(())
    }

    /// The next press to run, while a key is still admitted.
    pub(super) fn next(&self) -> Option<Slot> {
        let mut state = self.state();
        state.admission?;
        state.queue.pop_front()
    }

    /// Whether a press was refused for lack of room since this was last asked.
    pub(super) fn take_dropped(&self) -> bool {
        std::mem::take(&mut self.state().dropped)
    }

    #[cfg(test)]
    pub(super) fn pending(&self) -> usize {
        self.state().queue.len()
    }
}
