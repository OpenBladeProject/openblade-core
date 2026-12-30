//! What the status watcher and the display notification tell the role, and
//! the edges the role has sent. Managed keeps the same in
//! `ServiceLightingIdlePolicyLoop`'s `currentPolicy`, `connected`,
//! `displayOnState` and `lastSent*State` fields.
//!
//! An edge is recorded as sent only after the Service accepted it, and the
//! record is lost whenever the Service may have lost it: a reconnect, an
//! unreadable status. The loop then sends the state again, so a Service that
//! restarted never keeps a suppression the Agent no longer remembers.
use std::sync::{Mutex, MutexGuard, PoisonError};

use openblade_platform_windows::agent_diagnostics::{
    Event, LightingSuppressionNotice as Notice, record,
};
use tokio::sync::watch;

use super::policy::{Policy, Reason};
use crate::session_native::session_display::Sink;

/// The last accepted request of each reason.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Sent {
    idle: Option<bool>,
    display: Option<bool>,
}

impl Sent {
    pub(super) fn get(self, reason: Reason) -> Option<bool> {
        match reason {
            Reason::UserIdle => self.idle,
            Reason::DisplayOff => self.display,
        }
    }

    fn set(&mut self, reason: Reason, suppressed: bool) {
        match reason {
            Reason::UserIdle => self.idle = Some(suppressed),
            Reason::DisplayOff => self.display = Some(suppressed),
        }
    }
}

/// One consistent read for one evaluation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Observed {
    /// Names the connection the sent edges belong to.
    pub(super) epoch: u64,
    pub(super) policy: Policy,
    pub(super) display_on: Option<bool>,
    pub(super) sent: Sent,
}

#[derive(Default)]
struct State {
    /// Advances whenever the sent edges are discarded, so an acceptance that
    /// arrives after a reconnect is not recorded against the new connection.
    epoch: u64,
    connected: bool,
    policy: Policy,
    display_on: Option<bool>,
    sent: Sent,
}

impl State {
    fn forget_sent(&mut self) {
        self.sent = Sent::default();
        self.epoch += 1;
    }
}

/// Shared by the status watcher, the display callback and the role's loop.
pub(crate) struct Feed {
    state: Mutex<State>,
    /// A counter the loop waits on: managed's single-slot `policyChanges`
    /// channel. A change made while the loop works is seen by its next wait.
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

    fn changed(&self) {
        self.changes.send_modify(|count| *count += 1);
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Managed's `Connected` update: the policy of the status just read. The
    /// first status of a connection discards the sent edges, and the loop
    /// wakes for a new connection or a changed policy only.
    pub(super) fn connected(&self, policy: Policy) {
        let wake = {
            let mut state = self.lock();
            let changed = state.policy != policy;
            state.policy = policy;
            let newly = !std::mem::replace(&mut state.connected, true);
            if newly {
                state.forget_sent();
            }
            newly || changed
        };
        if wake {
            self.changed();
        }
    }

    /// Managed's `Reconnecting` update, and the same for a status the role
    /// cannot read: nothing is sent, the policy is disabled and the edges are
    /// discarded.
    pub(super) fn unavailable(&self) {
        {
            let mut state = self.lock();
            state.connected = false;
            state.policy = Policy::default();
            state.forget_sent();
        }
        self.changed();
    }

    /// The session display state. Only a change wakes the loop.
    pub(super) fn display(&self, on: bool) {
        let changed = self.lock().display_on.replace(on) != Some(on);
        if changed {
            self.changed();
        }
    }

    /// The state to evaluate, or `None` while no status is connected.
    pub(super) fn observe(&self) -> Option<Observed> {
        let state = self.lock();
        state.connected.then_some(Observed {
            epoch: state.epoch,
            policy: state.policy,
            display_on: state.display_on,
            sent: state.sent,
        })
    }

    /// The Service accepted `suppressed` for `reason`, as observed at `epoch`.
    /// An acceptance from before a reconnect is dropped.
    pub(super) fn accepted(&self, epoch: u64, reason: Reason, suppressed: bool) {
        let mut state = self.lock();
        if state.epoch == epoch {
            state.sent.set(reason, suppressed);
        }
    }
}

/// The session display registration reports here.
impl Sink for Feed {
    fn display(&self, on: bool) {
        Feed::display(self, on);
    }

    fn unregistration_failed(&self, code: u32) {
        record(Event::LightingSuppression(
            Notice::DisplayUnregistrationFailed(code),
        ));
    }
}
