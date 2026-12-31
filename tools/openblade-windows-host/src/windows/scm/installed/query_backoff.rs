//! The pause after a read-only observation query that was sent and confirmed
//! nothing, shared by the queries the installed read source schedules on its
//! job: the paired thermal read itself (`thermal_pause`, from the second
//! unanswered read in a row), the 0D/88 fan speed
//! pair (`live_readings`), the 07/8C Fan Stop supply query
//! (`fan_stop_supply`) and the 07/8C adapter classification
//! (`power_observation`).
//!
//! An unconfirmed query quarantines the transaction ID it sent for the rest
//! of the process, and the pool is shared with every thermal read and
//! mutation. So after a query whose SET went out (counted on the worker as it
//! sends) and that confirmed nothing, the query is not sent again for
//! `FIRST_BACKOFF`, doubling per consecutive failure up to `MAX_BACKOFF`; a
//! confirmed query ends the back-off. A job that sent no SET leaves the
//! pause unchanged, whatever it brought back.
use std::time::Duration;
use tokio::time::Instant;

/// The pause after an unconfirmed query: the Driver-mode query's interval.
const FIRST_BACKOFF: Duration = Duration::from_secs(15);
/// The longest pause, so a query that never answers costs one transaction ID
/// per five minutes: the 253-ID pool then lasts about 21 hours.
const MAX_BACKOFF: Duration = Duration::from_secs(300);

/// Consecutive unconfirmed sent queries, the instant the next may be sent,
/// and the sent queries (the worker's count) already accounted for.
#[derive(Clone, Copy, Default)]
pub(super) struct Backoff {
    failures: u32,
    until: Option<Instant>,
    accounted: u64,
}

impl Backoff {
    /// The state after the queries counted up to `sent`: a confirmed query
    /// ends the pause, and otherwise a query sent since the last account
    /// doubles it. With no new query sent, an unconfirmed outcome changes
    /// nothing.
    pub(super) fn account(self, sent: u64, confirmed: bool, now: Instant) -> Self {
        if confirmed {
            return Self {
                accounted: sent,
                ..Self::default()
            };
        }
        if sent == self.accounted {
            return self;
        }
        let failures = self.failures.saturating_add(1);
        let doublings = failures.saturating_sub(1).min(16);
        let pause = FIRST_BACKOFF
            .saturating_mul(1 << doublings)
            .min(MAX_BACKOFF);
        Self {
            failures,
            until: Some(now + pause),
            accounted: sent,
        }
    }

    /// The state after one more sent query.
    pub(super) fn after(self, confirmed: bool, now: Instant) -> Self {
        self.account(self.accounted.wrapping_add(1), confirmed, now)
    }

    /// Whether the last query that counted was unconfirmed.
    pub(super) fn failing(self) -> bool {
        self.failures > 0
    }

    /// Whether the worker's count `sent` holds a query not yet accounted.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    pub(super) fn unaccounted(self, sent: u64) -> bool {
        sent != self.accounted
    }

    /// Whether the next query may be sent at `now`.
    pub(super) fn due(self, now: Instant) -> bool {
        self.until.is_none_or(|until| now >= until)
    }

    /// The same failures with the first pause from `now`.
    pub(super) fn restarted(self, now: Instant) -> Self {
        Self {
            until: Some(now + FIRST_BACKOFF),
            ..self
        }
    }

    /// The same failures `by` later.
    #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
    pub(super) fn aged(self, by: Duration) -> Self {
        Self {
            until: self.until.map(|until| until - by),
            ..self
        }
    }

    /// The same failures with the pause over.
    #[cfg(test)]
    pub(super) fn ended(self) -> Self {
        Self {
            until: None,
            ..self
        }
    }
}
