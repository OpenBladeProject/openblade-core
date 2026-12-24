//! Managed automatic Stop entry timing (`ServiceControlRuntime.FanStopAutomation.cs`):
//! the cool timer `ResetAutomaticFanStopTimer` resets and
//! `MaintainAutomaticFanStopAsync` advances from its epoch check on, and the
//! cool predicate it applies to each sample.
//!
//! Automatic Stop becomes due once valid samples have been continuously
//! cool for `seconds_below_limits`. Each sample has its own bounded age
//! (`thermal::MAXIMUM_SAMPLE_AGE`); only the uncovered interval between the
//! previous sample's completion and this sample's start can break
//! continuity, so read latency is never counted as a gap. A missing
//! interval, a clock that runs backwards or a warm sample restarts the
//! interval; an invalid sample resets the whole timer; a due interval resets
//! it too, so a later entry needs a new full interval.
//!
//! The timer belongs to one eligibility generation: a sample taken under a
//! different generation first resets it, as managed's epoch check does. The
//! host decides every precondition (settings, eligibility, power, session,
//! lifecycle, admission) and calls [`CoolTimer::reset`] where managed resets;
//! it never touches the timestamps. Timestamps are 100 ns ticks of one
//! monotonic clock (`super::TICKS_PER_SECOND`). Tick differences saturate:
//! each comparison keeps its exact outcome, so an out-of-range age still
//! fails safe as `Reset`, and an absurd clock cannot panic on overflow.

use super::sampler::Reading;
use super::thermal::{self, MAXIMUM_SAMPLE_AGE, Sample};
use super::{FanStopSettings, TICKS_PER_SECOND};

/// One automatic-entry temperature acquisition: the reading, the clock at
/// its start and completion, and whether its bounded deadline fired.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Acquisition {
    pub reading: Reading,
    pub started: i64,
    pub completed: i64,
    pub canceled: bool,
}

impl Acquisition {
    /// The sample managed validates: its age is the acquisition's latency.
    fn sample(&self) -> Sample {
        Sample {
            cpu: self.reading.cpu,
            gpu: self.reading.gpu,
            gpu_inactive: self.reading.gpu_inactive,
            gpu_powered_down: self.reading.gpu_powered_down,
            age: self.completed.saturating_sub(self.started),
            canceled: self.canceled,
        }
    }
}

/// What one observed acquisition did to the timer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tick {
    /// The sample was not valid: the timer was reset.
    Reset,
    /// A valid sample that was not cool: the interval restarts.
    Warm,
    /// Cool, with the interval not yet complete.
    Cooling,
    /// Cool for the whole interval: the timer was reset and entry may begin.
    Due,
}

/// Managed `sampledAutomaticFanStopEpoch`, `automaticFanStopCoolSince` and
/// `automaticFanStopLastSample`. The default is a new process's timer,
/// bound to no generation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CoolTimer {
    epoch: Option<u64>,
    cool_since: Option<i64>,
    last: Option<i64>,
}

impl CoolTimer {
    /// The generation the timer belongs to.
    pub fn epoch(&self) -> Option<u64> {
        self.epoch
    }
    /// When the current cool interval began.
    pub fn cool_since(&self) -> Option<i64> {
        self.cool_since
    }
    /// When the last valid sample completed.
    pub fn last_sample(&self) -> Option<i64> {
        self.last
    }

    /// Managed `ResetAutomaticFanStopTimer`: clears both timestamps and binds
    /// the timer to the current eligibility generation.
    pub fn reset(&mut self, generation: u64) {
        *self = Self {
            epoch: Some(generation),
            cool_since: None,
            last: None,
        };
    }

    /// One acquisition taken while `generation` was current and unchanged
    /// across it (managed rechecks the eligibility identity before this).
    pub fn observe(
        &mut self,
        settings: &FanStopSettings,
        acquisition: &Acquisition,
        generation: u64,
    ) -> Tick {
        if self.epoch != Some(generation) {
            self.reset(generation);
        }
        if !thermal::is_valid_sample(&acquisition.sample()) {
            self.reset(generation);
            return Tick::Reset;
        }
        let (started, now) = (acquisition.started, acquisition.completed);
        if let Some(last) = self.last
            && (started < last || started.saturating_sub(last) > MAXIMUM_SAMPLE_AGE)
        {
            self.cool_since = None;
        }
        self.last = Some(now);
        if !cool(settings, &acquisition.reading) {
            self.cool_since = None;
            return Tick::Warm;
        }
        let since = *self.cool_since.get_or_insert(now);
        let interval = i64::from(settings.seconds_below_limits) * TICKS_PER_SECOND;
        if now.saturating_sub(since) < interval {
            return Tick::Cooling;
        }
        self.reset(generation);
        Tick::Due
    }
}

/// Managed's automatic entry condition: the CPU below its limit, the GPU
/// below its limit unless explicitly powered down, and, in the Auto end
/// mode, an inactive GPU (Auto ends Stop whenever the GPU is active).
pub fn cool(settings: &FanStopSettings, reading: &Reading) -> bool {
    reading
        .cpu
        .is_some_and(|cpu| cpu < settings.automatic_cpu_below_celsius)
        && (reading.gpu_powered_down
            || reading
                .gpu
                .is_some_and(|gpu| gpu < settings.automatic_gpu_below_celsius))
        && (settings.custom() || reading.gpu_inactive)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fan_stop::end_mode;

    const SECOND: i64 = TICKS_PER_SECOND;

    fn settings() -> FanStopSettings {
        FanStopSettings {
            automatic_enabled: true,
            end_mode: end_mode::CUSTOM,
            seconds_below_limits: 3,
            ..FanStopSettings::default()
        }
    }

    fn reading(cpu: i32, gpu: i32) -> Reading {
        Reading {
            cpu: Some(cpu),
            gpu: Some(gpu),
            gpu_inactive: true,
            gpu_powered_down: false,
        }
    }

    fn at(started: i64, latency: i64) -> Acquisition {
        Acquisition {
            reading: reading(40, 40),
            started,
            completed: started + latency,
            canceled: false,
        }
    }

    fn timer() -> CoolTimer {
        let mut timer = CoolTimer::default();
        timer.reset(7);
        timer
    }

    #[test]
    fn a_full_continuous_interval_is_due_and_resets() {
        let mut timer = timer();
        for second in 0..3 {
            assert_eq!(
                timer.observe(&settings(), &at(second * SECOND, 0), 7),
                Tick::Cooling
            );
        }
        assert_eq!(timer.cool_since(), Some(0));
        assert_eq!(timer.observe(&settings(), &at(3 * SECOND, 0), 7), Tick::Due);
        assert_eq!(timer, {
            let mut reset = CoolTimer::default();
            reset.reset(7);
            reset
        });
        // A due interval grants nothing to the next one.
        assert_eq!(
            timer.observe(&settings(), &at(4 * SECOND, 0), 7),
            Tick::Cooling
        );
        assert_eq!(timer.cool_since(), Some(4 * SECOND));
    }

    #[test]
    fn a_new_generation_restarts_the_interval() {
        let mut timer = timer();
        timer.observe(&settings(), &at(0, 0), 7);
        timer.observe(&settings(), &at(SECOND, 0), 7);
        assert_eq!(
            timer.observe(&settings(), &at(2 * SECOND, 0), 8),
            Tick::Cooling
        );
        assert_eq!(timer.epoch(), Some(8));
        assert_eq!(timer.cool_since(), Some(2 * SECOND));
        assert_eq!(timer.last_sample(), Some(2 * SECOND));
    }

    #[test]
    fn a_sample_started_before_the_last_restarts_the_interval() {
        let mut timer = timer();
        timer.observe(&settings(), &at(0, 0), 7);
        timer.observe(&settings(), &at(2 * SECOND, 0), 7);
        assert_eq!(
            timer.observe(&settings(), &at(2 * SECOND - 1, 0), 7),
            Tick::Cooling
        );
        assert_eq!(timer.cool_since(), Some(2 * SECOND - 1));
        assert_eq!(timer.last_sample(), Some(2 * SECOND - 1));
    }

    #[test]
    fn only_a_gap_over_the_sample_age_restarts_the_interval() {
        let mut timer = timer();
        timer.observe(&settings(), &at(0, 0), 7);
        assert_eq!(
            timer.observe(&settings(), &at(MAXIMUM_SAMPLE_AGE, 0), 7),
            Tick::Cooling
        );
        assert_eq!(timer.cool_since(), Some(0));
        let late = 2 * MAXIMUM_SAMPLE_AGE + 1;
        assert_eq!(timer.observe(&settings(), &at(late, 0), 7), Tick::Cooling);
        assert_eq!(timer.cool_since(), Some(late));
    }

    #[test]
    fn read_latency_is_not_counted_as_a_gap() {
        let mut timer = timer();
        // The previous read took 1.9 s; the gap runs from its completion.
        timer.observe(&settings(), &at(0, 19 * SECOND / 10), 7);
        assert_eq!(timer.cool_since(), Some(19 * SECOND / 10));
        let started = 19 * SECOND / 10 + MAXIMUM_SAMPLE_AGE;
        assert_eq!(
            timer.observe(&settings(), &at(started, SECOND / 2), 7),
            Tick::Cooling
        );
        // ... and ends at this read's start, not its completion.
        assert_eq!(timer.cool_since(), Some(19 * SECOND / 10));
        assert_eq!(timer.last_sample(), Some(started + SECOND / 2));
    }

    #[test]
    fn an_invalid_sample_resets_the_timer() {
        let invalid = [
            Acquisition {
                reading: Reading {
                    cpu: None,
                    ..reading(40, 40)
                },
                ..at(SECOND, 0)
            },
            Acquisition {
                reading: Reading {
                    gpu: None,
                    ..reading(40, 40)
                },
                ..at(SECOND, 0)
            },
            Acquisition {
                canceled: true,
                ..at(SECOND, 0)
            },
            at(SECOND, MAXIMUM_SAMPLE_AGE + 1),
            // A read whose clock ran backwards has a negative age.
            at(SECOND, -1),
        ];
        for acquisition in invalid {
            let mut timer = timer();
            timer.observe(&settings(), &at(0, 0), 7);
            assert_eq!(timer.observe(&settings(), &acquisition, 9), Tick::Reset);
            assert_eq!(timer.epoch(), Some(9));
            assert_eq!(timer.cool_since(), None);
            assert_eq!(timer.last_sample(), None);
        }
        // A read of exactly the maximum age is valid, and its latency counts
        // toward the cool interval once the sample completes.
        let mut timer = timer();
        timer.observe(&settings(), &at(0, 0), 7);
        assert_eq!(
            timer.observe(&settings(), &at(SECOND, MAXIMUM_SAMPLE_AGE), 7),
            Tick::Due
        );
    }

    #[test]
    fn a_warm_sample_restarts_the_interval_but_keeps_continuity() {
        let mut timer = timer();
        timer.observe(&settings(), &at(0, 0), 7);
        let warm = Acquisition {
            reading: reading(50, 40),
            ..at(SECOND, 0)
        };
        assert_eq!(timer.observe(&settings(), &warm, 7), Tick::Warm);
        assert_eq!(timer.cool_since(), None);
        assert_eq!(timer.last_sample(), Some(SECOND));
    }

    #[test]
    fn the_cool_predicate_follows_the_end_mode() {
        let custom = settings();
        let auto = FanStopSettings {
            end_mode: end_mode::AUTO,
            ..custom
        };
        assert!(cool(&custom, &reading(49, 49)));
        assert!(!cool(&custom, &reading(50, 49)));
        assert!(!cool(&custom, &reading(49, 50)));
        let active = Reading {
            gpu_inactive: false,
            ..reading(40, 40)
        };
        assert!(cool(&custom, &active));
        assert!(!cool(&auto, &active));
        assert!(cool(&auto, &reading(40, 40)));
        let powered_down = Reading {
            gpu: None,
            gpu_powered_down: true,
            ..active
        };
        assert!(cool(&custom, &powered_down));
        assert!(!cool(
            &custom,
            &Reading {
                gpu: None,
                ..active
            }
        ));
    }
}
