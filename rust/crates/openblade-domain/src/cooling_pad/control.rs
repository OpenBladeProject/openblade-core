//! The pad's curves as pure rules: C# `CoolingPadControlRuntime.Evaluate`,
//! `CoolingPadAutoCurves`, and the curve target with its emergency limit
//! (`CurveTargetAsync`).
//!
//! Nothing here reads a sensor, a clock or the device. The host passes each
//! temperature sample with its monotonic time in 100 ns ticks, and keeps
//! every admission and write decision. `CoolingPadNativeVectorsTests` records
//! the managed results that `tests/cooling_pad_vectors.rs` replays here.
use super::{
    AutoProfile, CurvePoint, FanMode, MAXIMUM_RPM, MINIMUM_RPM, RPM_STEP, Settings,
    TemperatureSource, point,
};
use crate::fan_curve::{EMERGENCY_CPU_CELSIUS, EMERGENCY_GPU_CELSIUS, Filter, Temperatures};
use crate::fan_stop::TICKS_PER_SECOND;

/// `CoolingPadControlRuntime.Evaluate`: linear interpolation in 50 RPM steps,
/// half away from zero, with the first point's speed below the curve and the
/// last point's above it. The curve must not be empty.
pub fn evaluate(curve: &[CurvePoint], temperature: i32) -> i32 {
    let (Some(first), Some(last)) = (curve.first(), curve.last()) else {
        // Validated settings and the fixed tables have points; an impossible
        // empty curve cools at full speed.
        return MAXIMUM_RPM;
    };
    if temperature <= first.temperature_celsius {
        return first.rpm;
    }
    for pair in curve.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        if temperature > right.temperature_celsius {
            continue;
        }
        let fraction = f64::from(temperature - left.temperature_celsius)
            / f64::from(right.temperature_celsius - left.temperature_celsius);
        let steps = ((f64::from(left.rpm) + fraction * f64::from(right.rpm - left.rpm)) / 50.0)
            .round() as i32;
        return (steps * RPM_STEP).clamp(MINIMUM_RPM, MAXIMUM_RPM);
    }
    last.rpm
}

/// `CoolingPadAutoCurves.Cpu`: Synapse's Smart CPU tables (product 3907
/// module 74967, pinned in docs/cooling-pad.md).
pub const fn auto_cpu_curve(profile: AutoProfile) -> &'static [CurvePoint] {
    match profile {
        AutoProfile::Quiet => {
            const {
                &[
                    point(40, 500),
                    point(50, 500),
                    point(85, 1000),
                    point(90, 1600),
                    point(100, 1600),
                ]
            }
        }
        AutoProfile::Balanced => const { &[point(40, 1000), point(90, 2200), point(100, 2200)] },
        AutoProfile::Performance => {
            const {
                &[
                    point(40, 1000),
                    point(55, 2000),
                    point(80, 2700),
                    point(100, 2700),
                ]
            }
        }
    }
}

/// `CoolingPadAutoCurves.Gpu`: the Smart GPU tables.
pub const fn auto_gpu_curve(profile: AutoProfile) -> &'static [CurvePoint] {
    match profile {
        AutoProfile::Quiet => {
            const {
                &[
                    point(30, 500),
                    point(40, 500),
                    point(75, 1000),
                    point(80, 1600),
                    point(90, 1600),
                ]
            }
        }
        AutoProfile::Balanced => const { &[point(30, 1000), point(80, 2200), point(90, 2200)] },
        AutoProfile::Performance => {
            const {
                &[
                    point(30, 1000),
                    point(45, 2000),
                    point(70, 2700),
                    point(90, 2700),
                ]
            }
        }
    }
}

/// The highest raw temperature a curve accepts as a reading.
const MAXIMUM_READING_CELSIUS: i32 = 115;

/// `CoolingPadControlRuntime.EmergencyLimit`: full pad speed once a raw
/// reading has stayed at or above the limit for `CONFIRMATION_TICKS`, held
/// until it falls more than `RELEASE_MARGIN_CELSIUS` below the limit.
#[derive(Clone, Copy, Debug)]
struct EmergencyLimit {
    limit_celsius: i32,
    hot_since: Option<i64>,
    active: bool,
}

const CONFIRMATION_TICKS: i64 = 2 * TICKS_PER_SECOND;
const RELEASE_MARGIN_CELSIUS: i32 = 3;

impl EmergencyLimit {
    const fn new(limit_celsius: i32) -> Self {
        Self {
            limit_celsius,
            hot_since: None,
            active: false,
        }
    }

    fn update(&mut self, celsius: Option<i32>, now: i64) -> bool {
        let Some(value) = celsius else {
            *self = Self::new(self.limit_celsius);
            return false;
        };
        if value >= self.limit_celsius {
            let since = *self.hot_since.get_or_insert(now);
            if now.saturating_sub(since) >= CONFIRMATION_TICKS {
                self.active = true;
            }
        } else {
            self.hot_since = None;
            if value < self.limit_celsius - RELEASE_MARGIN_CELSIUS {
                self.active = false;
            }
        }
        self.active
    }
}

/// The curve's temperature history: the laptop curve's filter and the two
/// emergency limits. New settings start a new one (`ResetTemperatureHistory`).
#[derive(Clone, Copy, Debug)]
pub struct History {
    filter: Filter,
    cpu_emergency: EmergencyLimit,
    gpu_emergency: EmergencyLimit,
}

impl Default for History {
    fn default() -> Self {
        Self {
            filter: Filter::new(),
            cpu_emergency: EmergencyLimit::new(EMERGENCY_CPU_CELSIUS),
            gpu_emergency: EmergencyLimit::new(EMERGENCY_GPU_CELSIUS),
        }
    }
}

impl History {
    /// `CurveTargetAsync` after its read: the pad speed for one raw sample
    /// taken at `now` (100 ns ticks of one monotonic clock). None when a
    /// selected source has no usable reading, which also starts a new
    /// history. Availability and the emergency limits are judged on the raw
    /// sample; only the curve input is filtered.
    ///
    /// A GPU that Windows reports powered down produces no heat and has no
    /// reading, so it is ignored rather than missing; workload absence alone
    /// does not establish that.
    pub fn target(&mut self, settings: &Settings, raw: Temperatures, now: i64) -> Option<i32> {
        let source = settings.temperature_source;
        let cpu = matches!(source, TemperatureSource::Cpu | TemperatureSource::Both);
        let gpu = matches!(source, TemperatureSource::Gpu | TemperatureSource::Both);
        let gpu_off = gpu && raw.gpu.is_none() && raw.gpu_powered_down;
        let gpu_read = gpu && !gpu_off;
        let usable = |reading: Option<i32>| {
            reading.is_some_and(|value| (0..=MAXIMUM_READING_CELSIUS).contains(&value))
        };
        if cpu && !usable(raw.cpu) || gpu_read && !usable(raw.gpu) {
            *self = Self::default();
            return None;
        }
        let filtered = self.filter.filter(now, raw);
        // Both limits are updated so each keeps its own streak.
        let cpu_hot = self
            .cpu_emergency
            .update(if cpu { raw.cpu } else { None }, now);
        let gpu_hot = self
            .gpu_emergency
            .update(if gpu_read { raw.gpu } else { None }, now);
        if cpu_hot || gpu_hot {
            return Some(MAXIMUM_RPM);
        }
        let (cpu_curve, gpu_curve) = if settings.fan_mode == FanMode::Auto {
            (
                auto_cpu_curve(settings.auto_profile),
                auto_gpu_curve(settings.auto_profile),
            )
        } else {
            (&*settings.cpu_curve, &*settings.gpu_curve)
        };
        let cpu_target = filtered
            .cpu
            .filter(|_| cpu)
            .map(|value| evaluate(cpu_curve, value));
        let gpu_target = filtered
            .gpu
            .filter(|_| gpu_read)
            .map(|value| evaluate(gpu_curve, value));
        // A GPU-only source with the GPU off runs at its coolest point.
        cpu_target
            .max(gpu_target)
            .or_else(|| gpu_curve.first().map(|point| point.rpm))
    }
}
