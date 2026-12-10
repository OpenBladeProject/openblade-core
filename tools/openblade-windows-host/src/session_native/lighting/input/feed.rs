//! What the status watcher, the playback mute watch and the roles share: the
//! mute machine and the frame configuration the latest status asks for.
//!
//! Every change advances a counter the roles wait on, so a role looks at the
//! feed again only when something changed.
use std::sync::{Mutex, MutexGuard, PoisonError};

use openblade_platform_windows::agent_diagnostics::{FramesIneligibility, LightingInputRole};
use tokio::sync::watch;

use super::{
    super::mute_indicator::{
        MuteFeed,
        machine::{Failure, Machine, Pending},
    },
    status::{Frames, Status},
};

#[derive(Default)]
struct State {
    machine: Machine,
    frames: Option<Frames>,
    ineligible: Option<(LightingInputRole, FramesIneligibility)>,
}

pub(crate) struct Feed {
    state: Mutex<State>,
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
        // A panic in a role cannot leave the state half updated: every
        // update is one assignment sequence under the lock.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        self.changes.send_modify(|count| *count += 1);
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// A connected status. `opened` is the first status of a new subscription.
    pub(super) fn connected(&self, status: Status, opened: bool) {
        {
            let mut state = self.state();
            state.machine.status(status.mute_delivery, opened);
            state.frames = status.frames;
            state.ineligible = status.ineligible;
        }
        self.changed();
    }

    /// A reconnect or an unreadable status: nothing is sent, no frame is
    /// rendered and what was sent is forgotten.
    pub(super) fn unavailable(&self) {
        {
            let mut state = self.state();
            state.machine.reconnecting();
            state.frames = None;
            state.ineligible = None;
        }
        self.changed();
    }

    /// Called from the playback mute worker thread.
    pub(super) fn muted(&self, state: Option<bool>) {
        self.state().machine.muted(state);
        self.changed();
    }

    pub(super) fn frames(&self) -> Option<Frames> {
        self.state().frames
    }

    pub(super) fn ineligible(&self) -> Option<(LightingInputRole, FramesIneligibility)> {
        self.state().ineligible
    }

    pub(super) fn pending(&self) -> Option<Pending> {
        self.state().machine.pending()
    }

    pub(super) fn sent(&self, pending: Pending) {
        self.state().machine.sent(pending);
    }

    pub(super) fn blocked(&self, pending: Pending) {
        self.state().machine.blocked(pending);
    }

    pub(super) fn failed(&self, pending: Pending) -> Failure {
        self.state().machine.failed(pending)
    }
}

/// The mute loops read and record through the same methods the role does.
impl MuteFeed for Feed {
    fn subscribe(&self) -> watch::Receiver<u64> {
        Self::subscribe(self)
    }

    fn muted(&self, state: Option<bool>) {
        Self::muted(self, state);
    }

    fn pending(&self) -> Option<Pending> {
        Self::pending(self)
    }

    fn sent(&self, pending: Pending) {
        Self::sent(self, pending);
    }

    fn blocked(&self, pending: Pending) {
        Self::blocked(self, pending);
    }

    fn failed(&self, pending: Pending) -> Failure {
        Self::failed(self, pending)
    }
}
