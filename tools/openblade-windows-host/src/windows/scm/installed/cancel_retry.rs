//! When a temporary full charge's automatic cancel is tried again after an
//! attempt that provably sent no setter (`Runtime::battery_source_event`).
//!
//! The enable stays the owner of the charge while its cancel waits: the
//! desired state has already given the charge up, and the journal room and the
//! reserved cancel IDs stay with the enable. The cancel is due again
//!
//! - at the next lifecycle epoch: another unplug, a resume, an unlock or a
//!   return to the session; and
//! - while the laptop stays on battery, at the pace below. An attempt that is
//!   not admitted reads no firmware and uses no transaction ID, so it is
//!   repeated for as long as the wait lasts.
//!
//! An attempt that did send leaves its transaction IDs unusable for the next
//! one, and one without a reply leaves an ID unusable for the process. So
//! those are counted: `SENT_LIMIT` per enable, each pause twice the last. After
//! that the wait ends, OpenBlade gives the charge up and the user is asked to
//! turn it off.
use std::{
    sync::{Mutex, PoisonError},
    time::Duration,
};
use tokio::time::Instant;

/// The pause before an attempt that was not admitted is repeated, and the
/// first one after an attempt that sent.
const PACE: Duration = Duration::from_secs(15);
/// Attempts of one enable that may send: one with its reserved IDs, the rest
/// with fresh ones.
const SENT_LIMIT: u8 = 5;
/// Attempts of one enable that failed before sending although their admission
/// held, such as one whose write port did not open, and are repeated at the
/// next tick. Later ones keep `PACE`.
const AT_ONCE: u8 = 2;

/// What the status says of a cancel without a named cause.
const FAILED: &str = "Temporary full charge could not be turned off on battery.";
const WAITING: &str = "OpenBlade will try again while the laptop stays on battery.";
const CONTROLLER: &str = "Close other laptop control apps, such as Razer Synapse.";
const RECORD_FULL: &str = "Temporary full charge could not be turned off on battery, because OpenBlade does not have enough room to record the change. Restart the laptop, then turn off temporary full charge.";
const PLUGGED: &str =
    "If you connect the charger before then, turn off temporary full charge yourself.";
const GIVEN_UP: &str = "OpenBlade will not try again. Turn off temporary full charge yourself to return to your saved charge limit.";
/// The status text once a waiting cancel's charge is read off.
pub(super) const OFF: &str = "Temporary full charge is off; your saved charge limit applies.";

/// Why a cancel wrote nothing, as far as its attempt knows.
pub(super) enum Cause {
    Unknown,
    /// The setting beside the charge that kept it on.
    Named(String),
    /// The journal had no space for its rows. Every other change leaves the
    /// cancel's, a return of held fans too, so nothing known leads here.
    /// Automatic fans would free none: the journal cannot roll beside the
    /// charge. A restarted Service keeps no room for the cancel, so the user's
    /// own off has it.
    RecordFull,
    /// A competing controller refused the capture.
    Controller,
}
/// The status text of a cancel that waits or was given up: why it failed and
/// what the user can do.
pub(super) fn warning(cause: &Cause, waits: bool) -> String {
    let failed = match cause {
        Cause::Named(cause) => cause,
        Cause::RecordFull => RECORD_FULL,
        Cause::Unknown | Cause::Controller => FAILED,
    };
    match (waits, cause) {
        (false, _) => format!("{failed} {GIVEN_UP}"),
        (true, Cause::Controller) => format!("{failed} {WAITING} {CONTROLLER} {PLUGGED}"),
        (true, _) => format!("{failed} {WAITING} {PLUGGED}"),
    }
}

/// One enable's automatic cancels so far.
#[derive(Default)]
pub(super) struct CancelRetry(Mutex<State>);
#[derive(Default)]
struct State {
    sent: u8,
    at_once: u8,
    waits: bool,
    // Only on battery (`external`).
    due: Option<Instant>,
}

impl CancelRetry {
    // Plain counters: a panic elsewhere cannot leave them half written.
    fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        change(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
    /// How many attempts sent. Once one did, its reserved IDs may still be
    /// answered, so every later attempt draws fresh ones.
    pub(super) fn sent(&self) -> u8 {
        self.update(|s| s.sent)
    }
    /// Counts an attempt that sent; whether another may.
    pub(super) fn record_sent(&self) -> bool {
        self.update(|s| {
            s.sent = s.sent.saturating_add(1);
            s.sent < SENT_LIMIT
        })
    }
    /// Counts an attempt that failed before sending while its admission held;
    /// whether the next tick may repeat it.
    pub(super) fn at_once(&self) -> bool {
        self.update(|s| {
            s.at_once = s.at_once.saturating_add(1);
            s.at_once <= AT_ONCE
        })
    }
    /// The cancel waits from `now` on.
    pub(super) fn wait(&self, now: Instant) {
        self.update(|s| {
            s.waits = true;
            s.due = Some(now + PACE * (1 << s.sent.saturating_sub(1)));
        });
    }
    /// Windows shows external power: only a later epoch can bring the battery
    /// evidence a cancel needs.
    pub(super) fn external(&self) {
        self.update(|s| s.due = None);
    }
    /// Whether the desired state has given the charge up and its cancel waits.
    pub(super) fn waiting(&self) -> bool {
        self.update(|s| s.waits)
    }
    pub(super) fn due(&self, now: Instant) -> bool {
        self.update(|s| s.due.is_some_and(|at| now >= at))
    }
    /// The pause of a waiting cancel over.
    #[cfg(test)]
    pub(super) fn end_pace(&self) {
        self.update(|s| s.due = s.due.map(|_| Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attempt_that_never_sent_is_repeated_at_one_pace() {
        let (retry, now) = (CancelRetry::default(), Instant::now());
        assert!(!retry.waiting() && !retry.due(now + PACE * 100));
        for _ in 0..20 {
            retry.wait(now);
            assert!(retry.waiting());
            assert!(!retry.due(now + PACE - Duration::from_millis(1)));
            assert!(retry.due(now + PACE));
        }
        retry.external();
        assert!(retry.waiting() && !retry.due(now + PACE * 100));
    }
    #[test]
    fn attempts_that_sent_are_bounded_and_double_their_pause() {
        let (retry, now) = (CancelRetry::default(), Instant::now());
        for pause in [1, 2, 4, 8] {
            assert!(retry.record_sent());
            retry.wait(now);
            assert!(!retry.due(now + PACE * pause - Duration::from_millis(1)));
            assert!(retry.due(now + PACE * pause));
        }
        assert!(!retry.record_sent());
        assert_eq!(retry.sent(), SENT_LIMIT);
    }
}
