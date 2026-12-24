//! What one complete ordinary read established on a source-reviewed laptop,
//! C# `ProductionPerformanceFanState`, decoded with that laptop's own row.
use super::{
    ModelContract,
    thermal::{Mode, Reading},
};

/// Managed `StoredCustomLevels`: what 0D/87 and 07/8F report under Custom.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StoredLevels {
    pub cpu: u8,
    pub gpu: u8,
    /// The model offers this pair. Another one that firmware can store leaves
    /// Custom confirmed with unreported levels.
    pub offered: bool,
    /// The 07/8F maximum-fans bit, or false where the model has none.
    pub maximum_fans: bool,
}

/// It carries no write authority and no value the row does not define.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelObservation {
    pub contract: &'static ModelContract,
    pub reading: Reading,
    /// Present exactly while the preset is Custom.
    pub custom: Option<StoredLevels>,
}

impl ModelObservation {
    /// The managed `PerformancePreset` and `FanMode` wire values and
    /// `HyperBoostActive`. Manual fans are Fixed: the manual byte reports no
    /// speed.
    #[must_use]
    pub fn projection(&self) -> (Option<i32>, i32, bool) {
        const AUTOMATIC: i32 = 0;
        const FIXED: i32 = 1;
        let (performance, hyper_boost) = match self.reading.mode {
            Mode::Preset(preset) => (Some(preset as i32), false),
            Mode::HyperBoost => (None, true),
            Mode::Unreported => (None, false),
        };
        let fans = if self.reading.manual_fans {
            FIXED
        } else {
            AUTOMATIC
        };
        (performance, fans, hyper_boost)
    }

    /// The levels a status may report: a pair the model offers.
    #[must_use]
    pub fn offered_levels(&self) -> Option<StoredLevels> {
        self.custom.filter(|levels| levels.offered)
    }
}
