//! Managed's host-rendered manual fan curve, as pure rules: target selection
//! (`FanCurveCalculator.Calculate` and `ServiceControlRuntime.
//! CalculateManualFanCurveTargets`), interpolation between curve points
//! (`ManualFanCurve.Interpolate` with `FanControlSettings.QuantizeSpeed`),
//! range clamping (`FanSpeedRange.Quantize`) and the temperature filter
//! (`FanCurveTemperatureFilter`).
//!
//! Nothing here reads a sensor, a clock or the device. The host passes each
//! sample and its monotonic time in 100 ns ticks (`TimeSpan` ticks, as
//! `fan_stop::TICKS_PER_SECOND`), and keeps every admission and write
//! decision. `FanCurveNativeVectorsTests` records the managed results that
//! `tests/fan_curve_vectors.rs` replays here.
//!
//! The arithmetic is managed's, operation for operation: interpolation
//! rounds the scaled span half to even (`Math.Round(double)`), both speed
//! quantizations round half away from zero, and the filter's elapsed time is
//! `TimeSpan.TotalSeconds`, the tick count divided by 10^7.

/// Raw CPU temperature at which every curve runs its fans at maximum
/// (`FanCurveCalculator.EmergencyCpuCelsius`).
pub const EMERGENCY_CPU_CELSIUS: i32 = 95;
/// Raw GPU temperature at which every curve runs its fans at maximum
/// (`FanCurveCalculator.EmergencyGpuCelsius`).
pub const EMERGENCY_GPU_CELSIUS: i32 = 87;

/// `FanControlSettings.MinimumSpeedRpm`.
const MINIMUM_SPEED: i32 = 2000;
/// `FanControlSettings.MaximumSpeedRpm`: the standard range's maximum.
const MAXIMUM_SPEED: i32 = 5400;
/// `FanControlSettings.MaximumSupportedSpeedRpm`.
const MAXIMUM_SUPPORTED_SPEED: i32 = 5500;
/// `FanControlSettings.SpeedStepRpm`.
const SPEED_STEP: i32 = 100;

/// `FanCurveTemperatureFilter.TimeConstant`, in seconds.
const TIME_CONSTANT_SECONDS: f64 = 5.0;
/// `FanCurveTemperatureFilter.MaximumSampleGap`: samples further apart are
/// unrelated, and the next one seeds the filter again.
pub const MAXIMUM_SAMPLE_GAP_TICKS: i64 = 10 * TICKS_PER_SECOND;
/// `FanCurveTemperatureFilter.FallingDeadbandCelsius`.
const FALLING_DEADBAND_CELSIUS: f64 = 3.0;
/// `TimeSpan.TicksPerSecond`.
const TICKS_PER_SECOND: i64 = 10_000_000;

/// One curve point: managed `FanCurvePoint`. The profile model's point and
/// the convergence ledger's point both are one.
pub trait Point: Copy {
    fn temperature_celsius(self) -> i32;
    fn speed_rpm(self) -> i32;
}

/// A plain point, for hosts and tests without a model type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CurvePoint {
    pub temperature_celsius: i32,
    pub speed_rpm: i32,
}

impl Point for CurvePoint {
    fn temperature_celsius(self) -> i32 {
        self.temperature_celsius
    }
    fn speed_rpm(self) -> i32 {
        self.speed_rpm
    }
}

#[cfg(feature = "profile-set")]
impl Point for crate::profile_set::FanCurvePoint {
    fn temperature_celsius(self) -> i32 {
        self.temperature_celsius
    }
    fn speed_rpm(self) -> i32 {
        self.speed_rpm
    }
}

#[cfg(feature = "thermal-convergence")]
impl Point for crate::thermal_convergence::CurvePoint {
    fn temperature_celsius(self) -> i32 {
        self.temperature_celsius
    }
    fn speed_rpm(self) -> i32 {
        self.speed_rpm
    }
}

/// A valid managed `ManualFanCurve`, borrowed from its owner.
#[derive(Clone, Copy, Debug)]
pub struct Curve<'a, P> {
    cpu: &'a [P],
    gpu: &'a [P],
    use_higher_temperature_for_both: bool,
}

impl<'a, P: Point> Curve<'a, P> {
    /// The curve, when both point lists pass managed `ValidateCurve` and
    /// `FanCurvePoint`'s bounds: 2 to 10 points, 20 to 100 C strictly
    /// increasing, speeds of 2,000 to 5,500 RPM in 100 RPM steps that never
    /// decrease.
    pub fn new(cpu: &'a [P], gpu: &'a [P], use_higher_temperature_for_both: bool) -> Option<Self> {
        (valid_points(cpu) && valid_points(gpu)).then_some(Self {
            cpu,
            gpu,
            use_higher_temperature_for_both,
        })
    }

    /// `ManualFanCurve.InterpolateCpu`.
    pub fn interpolate_cpu(&self, temperature_celsius: i32) -> i32 {
        interpolate(self.cpu, temperature_celsius)
    }

    /// `ManualFanCurve.InterpolateGpu`.
    pub fn interpolate_gpu(&self, temperature_celsius: i32) -> i32 {
        interpolate(self.gpu, temperature_celsius)
    }
}

fn valid_speed(speed: i32) -> bool {
    (MINIMUM_SPEED..=MAXIMUM_SUPPORTED_SPEED).contains(&speed) && speed % SPEED_STEP == 0
}

fn valid_points<P: Point>(points: &[P]) -> bool {
    (2..=10).contains(&points.len())
        && points.iter().all(|point| {
            (20..=100).contains(&point.temperature_celsius()) && valid_speed(point.speed_rpm())
        })
        && points.windows(2).all(|pair| {
            pair[1].temperature_celsius() > pair[0].temperature_celsius()
                && pair[1].speed_rpm() >= pair[0].speed_rpm()
        })
}

/// `ManualFanCurve.Interpolate` over validated points.
fn interpolate<P: Point>(points: &[P], temperature_celsius: i32) -> i32 {
    // `Curve::new` admits no empty list; an impossible one runs at maximum.
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return MAXIMUM_SUPPORTED_SPEED;
    };
    if temperature_celsius <= first.temperature_celsius() {
        return first.speed_rpm();
    }
    for pair in points.windows(2) {
        let (lower, upper) = (pair[0], pair[1]);
        if temperature_celsius <= upper.temperature_celsius() {
            let position = f64::from(temperature_celsius - lower.temperature_celsius())
                / f64::from(upper.temperature_celsius() - lower.temperature_celsius());
            // `(int)Math.Round(double)`: half to even.
            let span =
                (f64::from(upper.speed_rpm() - lower.speed_rpm()) * position).round_ties_even();
            return quantize_speed(lower.speed_rpm() + span as i32);
        }
    }
    last.speed_rpm()
}

/// `FanControlSettings.QuantizeSpeed`: the nearest 100 RPM step, half away
/// from zero, within 2,000 to 5,500 RPM.
pub fn quantize_speed(speed_rpm: i32) -> i32 {
    quantize(
        speed_rpm,
        SPEED_STEP,
        MINIMUM_SPEED,
        MAXIMUM_SUPPORTED_SPEED,
    )
}

fn quantize(speed_rpm: i32, step: i32, minimum: i32, maximum: i32) -> i32 {
    // `Math.Round(x, MidpointRounding.AwayFromZero)` is `f64::round`.
    let steps = (f64::from(speed_rpm) / f64::from(step)).round() as i32;
    steps.saturating_mul(step).clamp(minimum, maximum)
}

/// Managed `FanSpeedRange`: the admitted target range of one preset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpeedRange {
    pub minimum_rpm: i32,
    pub maximum_rpm: i32,
    pub step_rpm: i32,
}

impl SpeedRange {
    /// `FanSpeedRange.Standard`.
    pub const STANDARD: Self = Self {
        minimum_rpm: MINIMUM_SPEED,
        maximum_rpm: MAXIMUM_SPEED,
        step_rpm: SPEED_STEP,
    };

    /// `FanSpeedRange.IsWellFormed`.
    pub fn is_well_formed(self) -> bool {
        self.minimum_rpm >= MINIMUM_SPEED
            && self.maximum_rpm <= MAXIMUM_SUPPORTED_SPEED
            && self.minimum_rpm <= self.maximum_rpm
            && self.step_rpm == SPEED_STEP
            && self.minimum_rpm % self.step_rpm == 0
            && self.maximum_rpm % self.step_rpm == 0
    }

    /// `FanSpeedRange.Supports`.
    pub fn supports(self, speed_rpm: i32) -> bool {
        self.is_well_formed()
            && (self.minimum_rpm..=self.maximum_rpm).contains(&speed_rpm)
            && speed_rpm % self.step_rpm == 0
    }

    /// `FanSpeedRange.Quantize`: the nearest step, half away from zero,
    /// within the range. Only a well-formed range quantizes.
    pub fn quantize(self, speed_rpm: i32) -> Option<i32> {
        self.is_well_formed()
            .then(|| quantize(speed_rpm, self.step_rpm, self.minimum_rpm, self.maximum_rpm))
    }
}

/// Managed `FanTemperatureReadings`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Temperatures {
    pub cpu: Option<i32>,
    pub gpu: Option<i32>,
    /// The workload counters report none. Never permission for CPU-only
    /// control.
    pub gpu_inactive: bool,
    /// Fresh Windows-reported D3 with no active workload: the only evidence
    /// that lets a missing GPU temperature follow the CPU.
    pub gpu_powered_down: bool,
}

/// Managed `FanTargetSpeeds`: fan 1 follows the CPU curve, fan 2 the GPU
/// curve.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Targets {
    pub fan1_rpm: i32,
    pub fan2_rpm: i32,
    /// Maximum for safety: a missing CPU, a missing GPU without power-down
    /// evidence, or an emergency temperature.
    pub fail_safe: bool,
}

impl Targets {
    const fn fail_safe(maximum_rpm: i32) -> Self {
        Self {
            fan1_rpm: maximum_rpm,
            fan2_rpm: maximum_rpm,
            fail_safe: true,
        }
    }
}

/// `FanCurveCalculator.Calculate(curve, temperatures, maximumRpm)`: none
/// where managed throws (a maximum that is not positive).
pub fn calculate<P: Point>(
    curve: &Curve<'_, P>,
    temperatures: Temperatures,
    maximum_rpm: i32,
) -> Option<Targets> {
    if maximum_rpm <= 0 {
        return None;
    }
    let Some(cpu) = temperatures.cpu else {
        return Some(Targets::fail_safe(maximum_rpm));
    };
    let gpu = match temperatures.gpu {
        Some(gpu) => gpu,
        // Only confirmed power-down permits CPU-only control; workload
        // absence does not establish that an awake GPU has cooled down.
        None if temperatures.gpu_powered_down => cpu,
        None => return Some(Targets::fail_safe(maximum_rpm)),
    };
    // Independent of the user curve: a bad or quiet curve cannot suppress
    // emergency cooling.
    if cpu >= EMERGENCY_CPU_CELSIUS || gpu >= EMERGENCY_GPU_CELSIUS {
        return Some(Targets::fail_safe(maximum_rpm));
    }
    let (cpu_input, gpu_input) = if curve.use_higher_temperature_for_both {
        let hotter = cpu.max(gpu);
        (hotter, hotter)
    } else {
        (cpu, gpu)
    };
    Some(Targets {
        fan1_rpm: curve.interpolate_cpu(cpu_input).min(maximum_rpm),
        fan2_rpm: curve.interpolate_gpu(gpu_input).min(maximum_rpm),
        fail_safe: false,
    })
}

/// `FanCurveCalculator.Calculate(curve, temperatures, activeRange)`: none
/// for a range that is not well formed, where managed throws.
pub fn calculate_in<P: Point>(
    curve: &Curve<'_, P>,
    temperatures: Temperatures,
    range: SpeedRange,
) -> Option<Targets> {
    let targets = calculate(curve, temperatures, range.maximum_rpm)?;
    Some(Targets {
        fan1_rpm: range.quantize(targets.fan1_rpm)?,
        fan2_rpm: range.quantize(targets.fan2_rpm)?,
        fail_safe: targets.fail_safe,
    })
}

/// `ServiceControlRuntime.CalculateManualFanCurveTargets`: the safety
/// decision stays on the raw sample, so a missing sensor or an emergency
/// temperature forces maximum at once; only an ordinary target uses the
/// filtered sample.
pub fn targets<P: Point>(
    curve: &Curve<'_, P>,
    raw: Temperatures,
    filtered: Temperatures,
    range: SpeedRange,
) -> Option<Targets> {
    let safety = calculate_in(curve, raw, range)?;
    if safety.fail_safe {
        Some(safety)
    } else {
        calculate_in(curve, filtered, range)
    }
}

/// `FanCurveTemperatureFilter`: each sensor is smoothed exponentially over
/// the actual elapsed time, then a falling-only deadband holds the value
/// until the smoothed reading drops clearly below it. There is no timed
/// cooldown hold, rate limit or minimum change. Callers keep every safety
/// decision on the raw readings (`targets`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Filter {
    cpu: Channel,
    gpu: Channel,
    last_sample: Option<i64>,
}

impl Filter {
    pub const fn new() -> Self {
        Self {
            cpu: Channel::EMPTY,
            gpu: Channel::EMPTY,
            last_sample: None,
        }
    }

    /// `Reset`: the next sample seeds every channel.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// `Filter`: adds one raw sample taken at `now` (100 ns ticks of one
    /// monotonic clock) and returns the conditioned readings. A gap that is
    /// negative or longer than `MAXIMUM_SAMPLE_GAP_TICKS` seeds both
    /// channels again. A missing sensor is returned as missing and its state
    /// discarded, so a returning sensor seeds from its first sample. The
    /// power flags pass through unchanged.
    pub fn filter(&mut self, now: i64, raw: Temperatures) -> Temperatures {
        let mut elapsed_seconds = None;
        if let Some(previous) = self.last_sample {
            match now.checked_sub(previous) {
                Some(elapsed) if (0..=MAXIMUM_SAMPLE_GAP_TICKS).contains(&elapsed) => {
                    // `TimeSpan.TotalSeconds`.
                    elapsed_seconds = Some(elapsed as f64 / TICKS_PER_SECOND as f64);
                }
                _ => {
                    self.cpu = Channel::EMPTY;
                    self.gpu = Channel::EMPTY;
                }
            }
        }
        self.last_sample = Some(now);
        Temperatures {
            cpu: self.cpu.update(raw.cpu, elapsed_seconds),
            gpu: self.gpu.update(raw.gpu, elapsed_seconds),
            ..raw
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Channel {
    seeded: bool,
    smoothed: f64,
    held: f64,
}

impl Channel {
    const EMPTY: Self = Self {
        seeded: false,
        smoothed: 0.0,
        held: 0.0,
    };

    fn update(&mut self, raw: Option<i32>, elapsed_seconds: Option<f64>) -> Option<i32> {
        let Some(value) = raw else {
            *self = Self::EMPTY;
            return None;
        };
        let Some(seconds) = elapsed_seconds.filter(|_| self.seeded) else {
            *self = Self {
                seeded: true,
                smoothed: f64::from(value),
                held: f64::from(value),
            };
            return Some(value);
        };
        let value = f64::from(value);
        let alpha = 1.0 - (-seconds / TIME_CONSTANT_SECONDS).exp();
        self.smoothed += alpha * (value - self.smoothed);
        if self.smoothed > self.held {
            self.held = self.smoothed;
        } else if self.smoothed < self.held - FALLING_DEADBAND_CELSIUS {
            self.held = self.smoothed + FALLING_DEADBAND_CELSIUS;
        }
        // `Math.Round(held, MidpointRounding.AwayFromZero)`.
        Some(self.held.round() as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(pairs: &[(i32, i32)]) -> std::vec::Vec<CurvePoint> {
        pairs
            .iter()
            .map(|&(temperature_celsius, speed_rpm)| CurvePoint {
                temperature_celsius,
                speed_rpm,
            })
            .collect()
    }

    fn sample(cpu: Option<i32>, gpu: Option<i32>) -> Temperatures {
        Temperatures {
            cpu,
            gpu,
            ..Temperatures::default()
        }
    }

    #[test]
    fn curves_admit_only_managed_valid_points() {
        let ok = points(&[(40, 2000), (90, 5400)]);
        assert!(Curve::new(&ok, &ok, true).is_some());
        for bad in [
            points(&[(40, 2000)]),
            points(&[(19, 2000), (90, 5400)]),
            points(&[(40, 2000), (101, 5400)]),
            points(&[(40, 1900), (90, 5400)]),
            points(&[(40, 2000), (90, 5600)]),
            points(&[(40, 2050), (90, 5400)]),
            points(&[(40, 2000), (40, 5400)]),
            points(&[(40, 3000), (90, 2000)]),
            points(&[(20, 2000); 11]),
        ] {
            assert!(Curve::new(&bad, &ok, true).is_none(), "{bad:?}");
            assert!(Curve::new(&ok, &bad, true).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn the_safety_rules_hold_whatever_the_curve() {
        let quiet = points(&[(20, 2000), (100, 2000)]);
        let curve = Curve::new(&quiet, &quiet, false).unwrap();
        let maximum = |t| calculate(&curve, t, 5400).unwrap();
        assert_eq!(maximum(sample(None, Some(40))), Targets::fail_safe(5400));
        assert_eq!(maximum(sample(Some(40), None)), Targets::fail_safe(5400));
        let inactive = Temperatures {
            gpu_inactive: true,
            ..sample(Some(40), None)
        };
        assert_eq!(maximum(inactive), Targets::fail_safe(5400));
        let down = Temperatures {
            gpu_powered_down: true,
            ..sample(Some(40), None)
        };
        assert!(!maximum(down).fail_safe);
        let hot_down = Temperatures {
            gpu_powered_down: true,
            ..sample(Some(87), None)
        };
        assert_eq!(maximum(hot_down), Targets::fail_safe(5400));
        assert_eq!(
            maximum(sample(Some(95), Some(40))),
            Targets::fail_safe(5400)
        );
        assert!(!maximum(sample(Some(94), Some(86))).fail_safe);
        assert_eq!(
            maximum(sample(Some(40), Some(87))),
            Targets::fail_safe(5400)
        );
        assert_eq!(calculate(&curve, sample(Some(40), Some(40)), 0), None);
    }

    #[test]
    fn a_target_is_clamped_to_the_range_and_its_steps() {
        let steep = points(&[(40, 2000), (90, 5500)]);
        let curve = Curve::new(&steep, &steep, true).unwrap();
        let range = SpeedRange {
            minimum_rpm: 2500,
            maximum_rpm: 4000,
            step_rpm: 100,
        };
        let at = |t| calculate_in(&curve, sample(Some(t), Some(t)), range).unwrap();
        assert_eq!(at(30).fan1_rpm, 2500);
        assert_eq!(at(89).fan2_rpm, 4000);
        assert_eq!(at(99), Targets::fail_safe(4000));
        let broken = SpeedRange {
            step_rpm: 50,
            ..range
        };
        assert_eq!(
            calculate_in(&curve, sample(Some(50), Some(50)), broken),
            None
        );
        // Both quantizations clamp on either side and round half away from zero.
        assert_eq!(range.quantize(4050), Some(4000));
        assert_eq!(range.quantize(2449), Some(2500));
        assert_eq!(range.quantize(3050), Some(3100));
        assert_eq!(broken.quantize(3000), None);
        assert_eq!(quantize_speed(5600), 5500);
        assert_eq!(quantize_speed(1949), 2000);
        assert_eq!(quantize_speed(3049), 3000);
    }

    #[test]
    fn raw_safety_wins_over_the_filtered_sample() {
        let curve_points = points(&[(40, 2000), (90, 5400)]);
        let curve = Curve::new(&curve_points, &curve_points, true).unwrap();
        let range = SpeedRange::STANDARD;
        let filtered = sample(Some(60), Some(60));
        assert!(
            targets(&curve, sample(Some(96), Some(60)), filtered, range)
                .unwrap()
                .fail_safe
        );
        assert_eq!(
            targets(&curve, sample(Some(70), Some(60)), filtered, range),
            calculate_in(&curve, filtered, range)
        );
    }

    #[test]
    fn the_filter_reseeds_after_a_gap_or_a_missing_sensor() {
        let mut filter = Filter::new();
        assert_eq!(filter.filter(0, sample(Some(60), Some(50))).cpu, Some(60));
        assert_eq!(
            filter
                .filter(TICKS_PER_SECOND, sample(Some(90), Some(50)))
                .cpu,
            Some(65)
        );
        // Exactly the maximum gap is still related.
        let kept = filter.filter(
            TICKS_PER_SECOND + MAXIMUM_SAMPLE_GAP_TICKS,
            sample(Some(30), None),
        );
        assert_ne!(kept.cpu, Some(30));
        assert_eq!(kept.gpu, None);
        let gap = filter.filter(
            TICKS_PER_SECOND + 2 * MAXIMUM_SAMPLE_GAP_TICKS + 1,
            sample(Some(30), Some(70)),
        );
        assert_eq!((gap.cpu, gap.gpu), (Some(30), Some(70)));
        let backwards = filter.filter(0, sample(Some(80), Some(40)));
        assert_eq!((backwards.cpu, backwards.gpu), (Some(80), Some(40)));
        filter.reset();
        assert_eq!(filter, Filter::new());
    }
}
