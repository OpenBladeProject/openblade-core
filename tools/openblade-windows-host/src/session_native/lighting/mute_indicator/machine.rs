//! Managed `ServiceMuteIndicatorLoop`'s decisions, as a pure state machine:
//! which mute state to send, when to send it again and when to stop trying.
//!
//! Managed keeps these as interlocked fields shared by its status, mute and
//! send tasks. The state sent is remembered only while the Service may still
//! hold it: a new connection, a change of what the status allows, or a newly
//! opened status subscription forgets it, so the current mute state is sent
//! again after every reconnect.
use std::time::Duration;

/// Managed `FailureRetryInterval`.
pub(in super::super) const FAILURE_RETRY_INTERVAL: Duration = Duration::from_secs(2);
/// Managed `MaxConsecutiveFailures`: an unchanged state that keeps failing is
/// not resent forever.
const MAX_CONSECUTIVE_FAILURES: u8 = 3;

/// One state to send. `epoch` names the connection record the state would be
/// remembered in, and `generation` the status it was decided under.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super) struct Pending {
    pub(in super::super) muted: bool,
    pub(in super::super) epoch: u64,
    pub(in super::super) generation: u64,
}

/// What a failed send leaves to do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super) enum Failure {
    /// Try the state again after the interval.
    Retry,
    /// Give up on this state until it changes or the connection renews.
    Exhausted,
    /// The failure belongs to a connection that is gone, so it counts for
    /// nothing; evaluate again at once.
    Stale,
}

#[derive(Debug, Default)]
pub(in super::super) struct Machine {
    connected: bool,
    delivery: bool,
    /// Advances whenever the sent record is discarded, so an acceptance that
    /// arrives after a reconnect is not recorded against the new connection.
    epoch: u64,
    /// Managed `statusGeneration`: advances with every status.
    generation: u64,
    /// Managed `blockedStatusGeneration`: the Service blocked a send under
    /// this status, so nothing is sent until the next one.
    blocked: Option<u64>,
    latest: Option<bool>,
    last_sent: Option<bool>,
    exhausted: Option<bool>,
    failing: Option<bool>,
    consecutive_failures: u8,
}

impl Machine {
    fn forget_sent(&mut self) {
        self.epoch += 1;
        self.last_sent = None;
        self.exhausted = None;
    }

    /// A verified, fresh status. `opened` is a new status subscription,
    /// whose first status managed marks `SubscriptionOpened`.
    pub(in super::super) fn status(&mut self, delivery: bool, opened: bool) {
        self.generation += 1;
        let renewed = !self.connected || self.delivery != delivery || opened;
        self.connected = true;
        self.delivery = delivery;
        if renewed {
            self.forget_sent();
        }
    }

    /// A reconnect, or a status that cannot be read.
    pub(in super::super) fn reconnecting(&mut self) {
        self.generation += 1;
        self.connected = false;
        self.delivery = false;
        self.forget_sent();
    }

    /// The default endpoint's mute state, or `None` when unknown, which is
    /// never sent.
    pub(in super::super) fn muted(&mut self, state: Option<bool>) {
        self.latest = state;
    }

    /// Managed's send conditions. A state decided on clears its exhaustion,
    /// as managed does before it sends.
    pub(in super::super) fn pending(&mut self) -> Option<Pending> {
        let muted = self.latest?;
        if !self.connected
            || !self.delivery
            || self.blocked == Some(self.generation)
            || self.last_sent == Some(muted)
            || self.exhausted == Some(muted)
        {
            return None;
        }
        self.exhausted = None;
        Some(Pending {
            muted,
            epoch: self.epoch,
            generation: self.generation,
        })
    }

    /// The Service stored or applied the state.
    pub(in super::super) fn sent(&mut self, pending: Pending) {
        if pending.epoch == self.epoch {
            self.last_sent = Some(pending.muted);
        }
        self.failing = None;
        self.consecutive_failures = 0;
    }

    /// The Service blocked the state under the status it was decided under.
    pub(in super::super) fn blocked(&mut self, pending: Pending) {
        self.blocked = Some(pending.generation);
    }

    /// The request failed or the Service answered Failed.
    pub(in super::super) fn failed(&mut self, pending: Pending) -> Failure {
        // As an acceptance, a failure of a connection that is gone says
        // nothing about the new one.
        if pending.epoch != self.epoch {
            return Failure::Stale;
        }
        self.last_sent = None;
        self.consecutive_failures = if self.failing == Some(pending.muted) {
            self.consecutive_failures + 1
        } else {
            1
        };
        self.failing = Some(pending.muted);
        if self.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
            self.consecutive_failures = 0;
            self.exhausted = Some(pending.muted);
            Failure::Exhausted
        } else {
            Failure::Retry
        }
    }
}
