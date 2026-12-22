//! The adapter classification the read source samples on its own read jobs
//! (`service-power-observation-v1`): managed's periodic
//! `RefreshPowerSourceClassificationAsync` over
//! `ResolveCurrentPowerSourceAsync`, which every other native reading of
//! 07/8C leaves to the step that needs it. The runtime applies a round's
//! verdict (`Runtime::observe_power_class`); this module only samples.
//!
//! # Rounds
//!
//! One read job carries one 07/8C query (`SupplyQuery`), after its thermal
//! read, on Windows AC only. A round is owed every [`INTERVAL`], managed's
//! `ServicePeriodicObservationLoop`, and at once for a Windows power
//! generation no round has ended under. Its samples run at consecutive origin
//! ticks:
//!
//! - Two agreeing known samples classify, two that differ conflict, and
//!   [`SAMPLES`] samples without either classify nothing.
//! - A Windows change by the reply drops the round.
//!
//! # Failure
//!
//! As the Fan Stop query's: a query whose SET may have gone out and whose
//! reply was not read quarantines its transaction ID, so it ends the round
//! unclassified and pauses the next for the shared back-off
//! (`query_backoff`), where managed samples again at once and at each pass.
//! So does a job whose thermal read failed: each one also counts towards the
//! read source's failed reads, which managed counts once per 15 s
//! observation. Any other job without a class is an unknown sample.
use super::{fan_stop_supply::Power, query_backoff::Backoff};
use crate::discovery::performance::{SupplyQuery, SupplyRead, SupplySends};
use std::{
    cell::{Cell, OnceCell},
    sync::Arc,
    time::Duration,
};
use tokio::time::Instant;

/// Managed `ServicePeriodicObservationLoop`'s interval.
pub(in super::super) const INTERVAL: Duration = Duration::from_secs(15);
/// Managed `MaximumAdapterPowerClassificationSamples`.
const SAMPLES: u8 = 5;

/// What one round found under Windows AC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Verdict {
    /// Managed's `PowerSource` wire value, PluggedIn or UsbC.
    Classified(i32),
    /// No sample answered with a known class often enough.
    Unclassified,
    /// Two known samples differed.
    Conflicting,
}

/// The samples of a round so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Round {
    generation: u64,
    known: Option<i32>,
    samples: u8,
}

impl Round {
    /// The round after one sample, `None` for one that classified nothing,
    /// or its verdict.
    fn sampled(self, sample: Option<i32>) -> Result<Self, Verdict> {
        let samples = self.samples + 1;
        match (sample, self.known) {
            (Some(class), Some(known)) if class == known => Err(Verdict::Classified(class)),
            (Some(_), Some(_)) => Err(Verdict::Conflicting),
            _ if samples == SAMPLES => Err(Verdict::Unclassified),
            _ => Ok(Self {
                known: sample.or(self.known),
                samples,
                ..self
            }),
        }
    }
}

#[derive(Default)]
pub(in super::super) struct Observer {
    /// Unset while Windows power is not composed: no round runs.
    power: OnceCell<Arc<dyn Power>>,
    sends: SupplySends,
    backoff: Cell<Backoff>,
    round: Cell<Option<Round>>,
    /// The generation and end of the last round, or of the last one that
    /// could not run.
    ended: Cell<Option<(u64, Instant)>>,
    /// The next job created carries a sample.
    asked: Cell<bool>,
    verdict: Cell<Option<(u64, Verdict)>>,
}

impl Observer {
    /// An observer whose rounds sample Windows power from `power`: the
    /// acquired read source's (`NativePower`).
    pub(super) fn with_power(power: Arc<dyn Power>) -> Self {
        Self {
            power: power.into(),
            ..Self::default()
        }
    }

    /// Gives a composed test source its Windows power; false when it has one.
    #[cfg(test)]
    pub(in super::super) fn power_for_tests(&self, power: Arc<dyn Power>) -> bool {
        self.power.set(power).is_ok()
    }

    /// The Windows power generation a sample is owed under at `now`, or
    /// `None`: off Windows AC, during a back-off, and between rounds.
    pub(in super::super) fn due(&self, now: Instant) -> Option<u64> {
        let power = self.power.get()?;
        if !self.backoff.get().due(now) || power.on_battery() != Some(false) {
            return None;
        }
        let generation = power.generation()?;
        let running = self
            .round
            .get()
            .is_some_and(|round| round.generation == generation);
        let owed = self.ended.get().is_none_or(|(ended, at)| {
            ended != generation || now.saturating_duration_since(at) >= INTERVAL
        });
        (running || owed).then_some(generation)
    }

    /// Ends the round owed under `generation` with nothing read, so what
    /// refused it is asked again once per interval.
    pub(in super::super) fn skip(&self, generation: u64, now: Instant) {
        self.round.set(None);
        self.ended.set(Some((generation, now)));
    }

    /// Asks the read job created next for one sample.
    pub(super) fn ask(&self, generation: u64) {
        if self
            .round
            .get()
            .is_none_or(|round| round.generation != generation)
        {
            self.round.set(Some(Round {
                generation,
                known: None,
                samples: 0,
            }));
        }
        self.asked.set(true);
    }

    /// Whether the job being created carries a sample.
    pub(super) fn take(&self) -> bool {
        self.asked.take()
    }

    /// The query a started job carries.
    pub(super) fn query(&self) -> Option<SupplyQuery> {
        let power = self.power.get()?.clone();
        Some(SupplyQuery {
            in_scope: |_| true,
            windows_on_battery: Arc::new(move || power.on_battery()),
            sends: self.sends.clone(),
        })
    }

    /// Records what the job brought back at `now`: `None` when its thermal
    /// read failed.
    pub(super) fn settle(&self, read: Option<SupplyRead>, now: Instant) {
        let Some(round) = self.round.get() else {
            return;
        };
        let answered = matches!(
            read,
            Some(SupplyRead::Classified(_) | SupplyRead::WindowsChanged)
        );
        if self.unanswered(answered, now) || read.is_none() {
            return self.end(round.generation, Verdict::Unclassified, now);
        }
        let unchanged = self.power.get().is_some_and(|power| {
            power.on_battery() == Some(false) && power.generation() == Some(round.generation)
        });
        if !unchanged || read == Some(SupplyRead::WindowsChanged) {
            return self.round.set(None);
        }
        let sample = match read {
            Some(SupplyRead::Classified(class)) if matches!(class, 0 | 2) => Some(class),
            _ => None,
        };
        match round.sampled(sample) {
            Ok(next) => self.round.set(Some(next)),
            Err(verdict) => self.end(round.generation, verdict, now),
        }
    }

    /// The verdict of a round that has ended, once, with its generation. A
    /// query a dropped job sent is accounted first, as unanswered.
    pub(in super::super) fn finish(&self, now: Instant) -> Option<(u64, Verdict)> {
        self.asked.take();
        if self.unanswered(false, now)
            && let Some(round) = self.round.get()
        {
            self.end(round.generation, Verdict::Unclassified, now);
        }
        self.verdict.take()
    }

    fn end(&self, generation: u64, verdict: Verdict, now: Instant) {
        self.skip(generation, now);
        self.verdict.set(Some((generation, verdict)));
    }

    /// Accounts the queries sent since the last account; true when one was
    /// and no reply `answered` it, which starts or extends the back-off.
    fn unanswered(&self, answered: bool, now: Instant) -> bool {
        let backoff = self.backoff.get();
        let sent = self.sends.count();
        self.backoff.set(backoff.account(sent, answered, now));
        backoff.unaccounted(sent) && !answered
    }

    #[cfg(test)]
    pub(in super::super) fn sends_for_tests(&self) -> u64 {
        self.sends.count()
    }

    /// Moves the end of the last round `by` into the past, and with it a
    /// failure's back-off when `backoff`.
    #[cfg(test)]
    pub(in super::super) fn age_for_tests(&self, by: Duration, backoff: bool) {
        if let Some((generation, at)) = self.ended.get() {
            self.ended.set(Some((generation, at - by)));
        }
        if backoff {
            self.backoff.set(self.backoff.get().ended());
        }
    }
}

#[cfg(test)]
#[path = "power_observation_tests.rs"]
mod tests;
