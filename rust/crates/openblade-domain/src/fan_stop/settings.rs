//! Managed `FanStopSettings`: the user's Fan Stop policy, distinct from the
//! transient ownership of one Stop operation. `profile_set` stores it in the
//! preferences document; the thermal policy and the automation eligibility
//! read it.

/// Managed `FanStopEndMode` wire values.
pub mod end_mode {
    pub const AUTO: i32 = 0;
    pub const CUSTOM: i32 = 1;
}

/// Managed `FanStopSettings`; `end_mode` keeps its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FanStopSettings {
    pub end_mode: i32,
    pub cpu_limit_celsius: i32,
    pub gpu_limit_celsius: i32,
    pub cpu_immediate_cutoff_celsius: i32,
    pub gpu_immediate_cutoff_celsius: i32,
    pub seconds_above_limit: i32,
    pub automatic_enabled: bool,
    pub automatic_cpu_below_celsius: i32,
    pub automatic_gpu_below_celsius: i32,
    pub seconds_below_limits: i32,
}

impl Default for FanStopSettings {
    fn default() -> Self {
        Self {
            end_mode: end_mode::AUTO,
            cpu_limit_celsius: 55,
            gpu_limit_celsius: 55,
            cpu_immediate_cutoff_celsius: 65,
            gpu_immediate_cutoff_celsius: 65,
            seconds_above_limit: 5,
            automatic_enabled: false,
            automatic_cpu_below_celsius: 50,
            automatic_gpu_below_celsius: 50,
            seconds_below_limits: 30,
        }
    }
}

impl FanStopSettings {
    /// Managed `FanStopSettings.MaximumTemperatureCelsius`.
    pub const MAXIMUM_TEMPERATURE_CELSIUS: i32 = 100;
    /// The fixed CPU limit of the Auto end mode (managed
    /// `FanStopThermalPolicy.Assess` and `IsWellFormed`).
    pub const AUTO_CPU_LIMIT_CELSIUS: i32 = 55;

    /// Whether Stop ends by the Custom thresholds rather than Auto.
    pub fn custom(&self) -> bool {
        self.end_mode == end_mode::CUSTOM
    }

    /// Managed `FanStopSettings.IsWellFormed`.
    pub fn is_well_formed(&self) -> bool {
        let temperature = |value: i32| (10..=Self::MAXIMUM_TEMPERATURE_CELSIUS).contains(&value);
        let custom = self.custom();
        matches!(self.end_mode, end_mode::AUTO | end_mode::CUSTOM)
            && temperature(self.cpu_limit_celsius)
            && temperature(self.gpu_limit_celsius)
            && temperature(self.cpu_immediate_cutoff_celsius)
            && temperature(self.gpu_immediate_cutoff_celsius)
            && self.cpu_immediate_cutoff_celsius >= self.cpu_limit_celsius
            && self.gpu_immediate_cutoff_celsius >= self.gpu_limit_celsius
            && temperature(self.automatic_cpu_below_celsius)
            && temperature(self.automatic_gpu_below_celsius)
            && (1..=300).contains(&self.seconds_above_limit)
            && (1..=3600).contains(&self.seconds_below_limits)
            && (!self.automatic_enabled
                || self.automatic_cpu_below_celsius
                    < if custom {
                        self.cpu_limit_celsius
                    } else {
                        Self::AUTO_CPU_LIMIT_CELSIUS
                    }
                    && (!custom || self.automatic_gpu_below_celsius < self.gpu_limit_celsius))
    }
}
