//! Managed `FanStopThermalPolicy` (`OpenBlade.FanStop.Core/FanStopThermalPolicy.cs`):
//! the thermal rules of one owned Stop.
//!
//! A sample is fresh only within `MAXIMUM_SAMPLE_AGE`, and a CPU reading
//! (and a GPU reading unless the GPU is explicitly powered down) must lie in
//! 10..=125 C. Auto ends at the fixed CPU limit and whenever the GPU is
//! active. Custom ends at either immediate raw cutoff, or when a complete
//! trailing window of `seconds_above_limit` averages, by elapsed time, above
//! its limit. Entry shares the raw cutoffs and grants no window credit: only
//! continuation samples advance the windows, and a missing interval between
//! them ends Stop as a safety condition.
//!
//! The policy is immutable for one Stop. Timestamps are 100 ns ticks of one
//! monotonic clock (`super::TICKS_PER_SECOND`), as managed's `TimeProvider`
//! counts them in its tests.

use super::{EndReason, FanStopSettings, TICKS_PER_SECOND};
use std::collections::VecDeque;

/// Managed `FanStopThermalPolicy.MaximumSampleAge`, in ticks.
pub const MAXIMUM_SAMPLE_AGE: i64 = 2 * TICKS_PER_SECOND;
/// Managed `TemperatureWindow.MaximumSegments`.
const MAXIMUM_SEGMENTS: usize = 4096;

/// One temperature acquisition: the readings, the GPU's activity and power
/// evidence, the acquisition's age in ticks and whether it was canceled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample {
    pub cpu: Option<i32>,
    pub gpu: Option<i32>,
    pub gpu_inactive: bool,
    pub gpu_powered_down: bool,
    pub age: i64,
    pub canceled: bool,
}

fn in_range(value: Option<i32>) -> bool {
    value.is_some_and(|celsius| (10..=125).contains(&celsius))
}

fn fresh(age: i64, canceled: bool) -> bool {
    !canceled && (0..=MAXIMUM_SAMPLE_AGE).contains(&age)
}

/// Managed `FanStopThermalPolicy.IsValidSample`.
pub fn is_valid_sample(sample: &Sample) -> bool {
    fresh(sample.age, sample.canceled)
        && in_range(sample.cpu)
        && (sample.gpu_powered_down || in_range(sample.gpu))
}

/// A temperature as the exact quotient managed reports in decimal: a raw
/// reading over one, or a window's weighted ticks over its coverage.
#[derive(Clone, Copy, Debug)]
pub struct Celsius {
    pub numerator: i64,
    pub denominator: i64,
}

impl Celsius {
    fn whole(celsius: i32) -> Self {
        Self {
            numerator: celsius.into(),
            denominator: 1,
        }
    }
    pub fn as_f64(self) -> f64 {
        self.numerator as f64 / self.denominator as f64
    }
}

impl PartialEq for Celsius {
    /// Managed compares the decimal values.
    fn eq(&self, other: &Self) -> bool {
        i128::from(self.numerator) * i128::from(other.denominator)
            == i128::from(other.numerator) * i128::from(self.denominator)
    }
}

/// Managed `FanStopThermalTrigger`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trigger {
    pub celsius: Celsius,
    pub limit_celsius: i32,
}

/// Managed `FanStopThermalDecision.Rule`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rule {
    AutoCpuLimit,
    ImmediateCutoff,
    RollingAverage,
}

impl Rule {
    /// Managed's rule name.
    pub fn name(self) -> &'static str {
        match self {
            Self::AutoCpuLimit => "AutoCpuLimit",
            Self::ImmediateCutoff => "ImmediateCutoff",
            Self::RollingAverage => "RollingAverage",
        }
    }
}

/// Managed `FanStopThermalDecision`: the sensors over their limits at the
/// decision, captured before rolling history is cleared.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decision {
    pub rule: Rule,
    pub cpu: Option<Trigger>,
    pub gpu: Option<Trigger>,
    pub window_ticks: i64,
    pub coverage_ticks: i64,
}

fn raw_decision(
    rule: Rule,
    cpu: Option<i32>,
    gpu: Option<i32>,
    gpu_powered_down: bool,
    cpu_limit: i32,
    gpu_limit: i32,
) -> Option<Decision> {
    let over = |reading: Option<i32>, limit: i32| {
        reading
            .filter(|&celsius| celsius > limit)
            .map(|celsius| Trigger {
                celsius: Celsius::whole(celsius),
                limit_celsius: limit,
            })
    };
    let cpu = over(cpu, cpu_limit);
    let gpu = if gpu_powered_down {
        None
    } else {
        over(gpu, gpu_limit)
    };
    (cpu.is_some() || gpu.is_some()).then_some(Decision {
        rule,
        cpu,
        gpu,
        window_ticks: 0,
        coverage_ticks: 0,
    })
}

/// Managed `TemperatureWindow`: piecewise-constant integration over elapsed
/// time, trimmed exactly at the trailing boundary, with a hard segment bound
/// whose exhaustion ends Stop instead of approximating history.
#[derive(Debug, Default)]
struct Window {
    segments: VecDeque<(i64, i32)>,
    previous: Option<i32>,
    coverage: i64,
    weighted: i64,
}

impl Window {
    fn observe(&mut self, temperature: i32, elapsed: i64, duration: i64) -> bool {
        if let Some(prior) = self.previous
            && elapsed > 0
        {
            match self.segments.back_mut() {
                Some((ticks, celsius)) if *celsius == prior => *ticks += elapsed,
                _ => {
                    if self.segments.len() >= MAXIMUM_SEGMENTS {
                        return false;
                    }
                    self.segments.push_back((elapsed, prior));
                }
            }
            self.coverage += elapsed;
            self.weighted += elapsed * i64::from(prior);
            while self.coverage > duration {
                let Some(first) = self.segments.front_mut() else {
                    break;
                };
                let trim = (self.coverage - duration).min(first.0);
                self.coverage -= trim;
                self.weighted -= trim * i64::from(first.1);
                if trim == first.0 {
                    self.segments.pop_front();
                } else {
                    first.0 -= trim;
                }
            }
        }
        self.previous = Some(temperature);
        true
    }

    fn is_above(&self, limit: i32, duration: i64) -> bool {
        self.coverage == duration && self.weighted > duration * i64::from(limit)
    }

    fn trigger(&self, limit: i32, duration: i64) -> Option<Trigger> {
        self.is_above(limit, duration).then_some(Trigger {
            celsius: Celsius {
                numerator: self.weighted,
                denominator: self.coverage,
            },
            limit_celsius: limit,
        })
    }

    fn clear(&mut self) {
        self.segments.clear();
        self.previous = None;
        self.coverage = 0;
        self.weighted = 0;
    }
}

/// Managed `FanStopThermalPolicy` for one owned Stop.
#[derive(Debug)]
pub struct ThermalPolicy {
    settings: FanStopSettings,
    previous_sample: Option<i64>,
    cpu_window: Window,
    gpu_window: Window,
    ended: EndReason,
    terminal: Option<Decision>,
    entry: Option<Decision>,
}

impl ThermalPolicy {
    /// `None` where managed's constructor throws: the settings are not
    /// well formed.
    pub fn new(settings: FanStopSettings) -> Option<Self> {
        settings.is_well_formed().then(|| Self {
            settings,
            previous_sample: None,
            cpu_window: Window::default(),
            gpu_window: Window::default(),
            ended: EndReason::None,
            terminal: None,
            entry: None,
        })
    }

    pub fn end_reason(&self) -> EndReason {
        self.ended
    }
    /// Managed `TerminalThermalDecision`: set only by a thermal end.
    pub fn terminal_decision(&self) -> Option<&Decision> {
        self.terminal.as_ref()
    }
    /// Managed `EntryThermalDecision`: the last entry assessment's.
    pub fn entry_decision(&self) -> Option<&Decision> {
        self.entry.as_ref()
    }

    fn duration(&self) -> i64 {
        i64::from(self.settings.seconds_above_limit) * TICKS_PER_SECOND
    }

    /// Managed `Assess`: a safety exit, a thermal exit with its decision, or
    /// `None` for a sample that continues Stop.
    fn assess(&self, sample: &Sample) -> (EndReason, Option<Decision>) {
        if !fresh(sample.age, sample.canceled) || !in_range(sample.cpu) {
            return (EndReason::SafetyCondition, None);
        }
        let decision = if !self.settings.custom() {
            // The original CPU-zone and inactive-GPU policy. GPU activity is
            // a safety exit and cannot rearm automation.
            if !sample.gpu_inactive {
                return (EndReason::SafetyCondition, None);
            }
            raw_decision(
                Rule::AutoCpuLimit,
                sample.cpu,
                None,
                true,
                FanStopSettings::AUTO_CPU_LIMIT_CELSIUS,
                0,
            )
        } else {
            if !sample.gpu_powered_down && !in_range(sample.gpu) {
                return (EndReason::SafetyCondition, None);
            }
            raw_decision(
                Rule::ImmediateCutoff,
                sample.cpu,
                sample.gpu,
                sample.gpu_powered_down,
                self.settings.cpu_immediate_cutoff_celsius,
                self.settings.gpu_immediate_cutoff_celsius,
            )
        };
        match decision {
            Some(_) => (EndReason::ThermalThreshold, decision),
            None => (EndReason::None, None),
        }
    }

    /// Managed `AdmitsEntry`. Custom entry shares the immediate raw cutoffs;
    /// average limits apply only to complete continuation windows.
    pub fn admits_entry(&mut self, sample: &Sample) -> bool {
        let (assessment, decision) = self.assess(sample);
        self.entry = decision;
        assessment == EndReason::None
    }

    /// Managed `Observe`: one continuation sample taken at `now`; false once
    /// Stop has ended.
    pub fn observe(&mut self, now: i64, sample: &Sample) -> bool {
        if self.ended != EndReason::None {
            return false;
        }
        // Continuity faults take priority even when this reading is hot: a
        // thermal completion may rearm automatic entry, a missing interval
        // may not.
        let (assessment, decision) = self.assess(sample);
        if assessment == EndReason::SafetyCondition || !self.has_continuity(now, sample.age) {
            return self.end(EndReason::SafetyCondition, None);
        }
        if assessment != EndReason::None {
            return self.end(assessment, decision);
        }
        if !self.settings.custom() {
            return true;
        }
        let elapsed = self.previous_sample.map_or(0, |last| now - last);
        self.previous_sample = Some(now);
        let duration = self.duration();
        let (Some(cpu), gpu) = (sample.cpu, sample.gpu) else {
            return self.end(EndReason::SafetyCondition, None);
        };
        if !self.cpu_window.observe(cpu, elapsed, duration) {
            return self.end(EndReason::SafetyCondition, None);
        }
        // D3 is an explicit exemption, never a fabricated zero-temperature
        // sample. A waking GPU must build a fresh complete window; CPU history
        // continues independently. A missing D0 reading already failed assess.
        if sample.gpu_powered_down {
            self.gpu_window.clear();
        } else if !gpu.is_some_and(|gpu| self.gpu_window.observe(gpu, elapsed, duration)) {
            return self.end(EndReason::SafetyCondition, None);
        }
        let gpu_above = !sample.gpu_powered_down
            && self
                .gpu_window
                .is_above(self.settings.gpu_limit_celsius, duration);
        if self
            .cpu_window
            .is_above(self.settings.cpu_limit_celsius, duration)
            || gpu_above
        {
            let decision = Decision {
                rule: Rule::RollingAverage,
                cpu: self
                    .cpu_window
                    .trigger(self.settings.cpu_limit_celsius, duration),
                gpu: if sample.gpu_powered_down {
                    None
                } else {
                    self.gpu_window
                        .trigger(self.settings.gpu_limit_celsius, duration)
                },
                window_ticks: duration,
                coverage_ticks: duration,
            };
            return self.end(EndReason::ThermalThreshold, Some(decision));
        }
        true
    }

    /// Managed `HasContinuity`. Acquisition time is not a missed
    /// observation; only the uncovered interval before it can break
    /// continuity. Entry never advances this timestamp.
    fn has_continuity(&self, now: i64, age: i64) -> bool {
        let Some(previous) = self.previous_sample else {
            return true;
        };
        if !self.settings.custom() {
            return true;
        }
        if now < previous {
            return false;
        }
        let uncovered = now - previous - age;
        (0..=MAXIMUM_SAMPLE_AGE).contains(&uncovered)
    }

    fn end(&mut self, reason: EndReason, decision: Option<Decision>) -> bool {
        self.ended = reason;
        self.terminal = if reason == EndReason::ThermalThreshold {
            decision
        } else {
            None
        };
        self.cpu_window.clear();
        self.gpu_window.clear();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cool(cpu: i32) -> Sample {
        Sample {
            cpu: Some(cpu),
            gpu: None,
            gpu_inactive: true,
            gpu_powered_down: true,
            age: 0,
            canceled: false,
        }
    }

    /// Managed `TemperatureWindow.MaximumSegments`: exhausting the bound ends
    /// Stop as a safety condition instead of approximating history.
    #[test]
    fn segment_capacity_exhaustion_ends_safely() {
        let settings = FanStopSettings {
            end_mode: crate::fan_stop::end_mode::CUSTOM,
            seconds_above_limit: 300,
            ..FanStopSettings::default()
        };
        let mut policy = ThermalPolicy::new(settings).expect("policy");
        let mut now = 0;
        assert!(policy.observe(now, &cool(50)));
        for index in 0..MAXIMUM_SEGMENTS {
            now += 1;
            assert!(
                policy.observe(now, &cool(50 + (index as i32 + 1) % 2)),
                "{index}"
            );
        }
        now += 1;
        assert!(!policy.observe(now, &cool(50)));
        assert_eq!(policy.end_reason(), EndReason::SafetyCondition);
        assert!(policy.terminal_decision().is_none());
    }

    /// Equal consecutive readings merge into one segment, so a steady
    /// temperature never approaches the bound.
    #[test]
    fn equal_readings_share_a_segment() {
        let settings = FanStopSettings {
            end_mode: crate::fan_stop::end_mode::CUSTOM,
            seconds_above_limit: 300,
            ..FanStopSettings::default()
        };
        let mut policy = ThermalPolicy::new(settings).expect("policy");
        for now in 0..=(MAXIMUM_SEGMENTS as i64 + 10) {
            assert!(policy.observe(now, &cool(50)));
        }
        assert_eq!(policy.cpu_window.segments.len(), 1);
    }
}
