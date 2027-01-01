//! What the status watcher tells the role: the listed model this session may
//! observe, and the advisory the Service publishes. Managed keeps the same in
//! `ServiceLampArrayObservationLoop`'s `eligibility`, `eligibilityGeneration`
//! and `publishedAdvisory` fields.
use std::sync::{Mutex, MutexGuard, PoisonError};

use openblade_domain::dynamic_lighting::{Advisory, LampArray};
use tokio::sync::watch;

/// The model to observe, with the generation it became eligible in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Eligible {
    pub(super) array: &'static LampArray,
    pub(super) generation: u64,
}

#[derive(Default)]
struct State {
    array: Option<&'static LampArray>,
    /// Advances whenever `array` changes, so an observation made for an
    /// earlier connection or model is dropped.
    generation: u64,
    /// The advisory the last status published; `None` is Unknown.
    published: Option<Advisory>,
}

/// Shared by the status watcher and the role's loop.
pub(crate) struct Feed {
    state: Mutex<State>,
    /// A counter the loop waits on: managed's single-slot
    /// `eligibilityChanges` channel. A change made while the loop works is
    /// seen by its next wait.
    changes: watch::Sender<u64>,
}

impl Default for Feed {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            changes: watch::Sender::new(0),
        }
    }
}

impl Feed {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Nothing panics while holding the lock; a poisoned state stays usable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Managed's `Connected` update. Only a change of eligibility wakes the
    /// loop: a published advisory is compared at the next observation.
    pub(super) fn connected(&self, array: Option<&'static LampArray>, published: Option<Advisory>) {
        let changed = {
            let mut state = self.lock();
            state.published = published;
            let changed = state.array != array;
            if changed {
                state.array = array;
                state.generation += 1;
            }
            changed
        };
        if changed {
            self.changes.send_modify(|count| *count += 1);
        }
    }

    /// Managed's `Reconnecting` update, and the same for a status the role
    /// cannot read: nothing is eligible and nothing is known to be published.
    pub(super) fn unavailable(&self) {
        self.connected(None, None);
    }

    /// The model to observe, or `None` while there is none.
    pub(super) fn observe(&self) -> Option<Eligible> {
        let state = self.lock();
        state.array.map(|array| Eligible {
            array,
            generation: state.generation,
        })
    }

    /// Whether `generation` is still the eligible model's.
    pub(super) fn current(&self, generation: u64) -> bool {
        self.lock().generation == generation
    }

    /// Whether `advisory`, observed for `generation`, is news to the Service.
    pub(super) fn wants(&self, generation: u64, advisory: Advisory) -> bool {
        let state = self.lock();
        state.generation == generation && state.published != Some(advisory)
    }
}
