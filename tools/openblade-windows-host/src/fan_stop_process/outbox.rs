//! The owner's statuses channel to the Service (managed
//! `Channel.CreateBounded(1, DropOldest)` with its single writer): the
//! hardware worker publishes without blocking, the writer thread takes the
//! newest unsent status, and a close still lets the writer drain the last
//! one, so the terminal status is sent before the owner exits.

use super::owner::Publish;
use openblade_domain::fan_stop::guardian::Snapshot;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

#[derive(Clone, Default)]
pub struct Outbox(Arc<(Mutex<Slot>, Condvar)>);

#[derive(Default)]
struct Slot {
    pending: Option<Snapshot>,
    closed: bool,
}

impl Outbox {
    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// No status is taken after this one; the pending one is still sent.
    pub fn close(&self) {
        self.lock().closed = true;
        self.0.1.notify_all();
    }

    /// The writer's next status: the pending one, even after the close,
    /// then `None` once closed.
    pub fn next(&self) -> Option<Snapshot> {
        let mut slot = self.lock();
        loop {
            if let Some(status) = slot.pending.take() {
                return Some(status);
            }
            if slot.closed {
                return None;
            }
            slot = self.0.1.wait(slot).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Publish for Outbox {
    fn publish(&self, snapshot: Snapshot) {
        let mut slot = self.lock();
        if !slot.closed {
            slot.pending = Some(snapshot);
        }
        drop(slot);
        self.0.1.notify_all();
    }
}
