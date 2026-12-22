//! Performance presets, their 0D/02 selector bytes, Custom levels, and what a
//! pair of 0D/82 replies means on each model.

use super::power::{BytePlan, MAXIMUM_FANS, plan_power_mode};

/// Managed `PerformancePreset`, with its wire values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Preset {
    Silent = 0,
    Balanced = 1,
    Performance = 2,
    BatterySaver = 3,
    BatteryBalanced = 4,
    Custom = 5,
    Turbo = 6,
    MaximumPower = 7,
    Gaming = 8,
    Creator = 9,
}
use Preset::{
    Balanced, BatteryBalanced, BatterySaver, Creator, Custom, Gaming, MaximumPower, Performance,
    Silent, Turbo,
};

/// Managed `CustomPerformanceLevel`, with its 0D/07 values. Boost is a CPU
/// level only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Level {
    Low = 0,
    Medium = 1,
    High = 2,
    Boost = 3,
}
use Level::{Boost, High, Low, Medium};

/// The power source, after the adapter reading and Windows agree.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerSource {
    PluggedIn,
    UsbC,
    /// Windows reports external power, and the adapter's completed reply names
    /// no known class. It is never full power: only the ordinary thermal
    /// controls take it (managed `OrdinaryThermalPowerAdmission`).
    UnclassifiedExternal,
    Battery,
}

/// CPU and GPU level pairs.
type Pairs = &'static [(Level, Level)];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CustomLevels {
    /// Pairs managed offers and writes.
    pub writable: Pairs,
    /// Pairs managed accepts from 0D/87 while the fans are Automatic.
    pub readable: Pairs,
    /// The 07/0F Custom maximum-fans bit.
    pub maximum_fans: bool,
}

/// What the mode and manual bytes of 0D/82 mean beyond the preset selectors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Readback {
    /// The manual byte reports the fan state and never changes the preset.
    Independent {
        /// Selector 7 reads as HyperBoost, with Automatic or manual fans.
        hyperboost: bool,
    },
    /// As `Independent` with HyperBoost. Selector 6 is Balanced on battery and
    /// BatteryBalanced on external power.
    IndependentBatteryBalanced,
    /// The manual byte reads as Maximum. Balanced with manual fans reports no
    /// preset, and HyperBoost reads only with Automatic fans.
    Linked,
}

/// The selector that means Balanced on battery under `IndependentBatteryBalanced`.
const BALANCED_ON_BATTERY: u8 = 6;
const HYPERBOOST: u8 = 7;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Thermal {
    /// Writable presets and their selector bytes, in managed preset order.
    pub presets: &'static [(Preset, u8)],
    pub custom: Option<CustomLevels>,
    pub readback: Readback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Preset(Preset),
    HyperBoost,
    /// The state is coherent but names no preset.
    Unreported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reading {
    pub mode: Mode,
    pub manual_fans: bool,
}

impl Preset {
    /// The two presets for battery power.
    #[must_use]
    pub const fn is_battery(self) -> bool {
        matches!(self, BatterySaver | BatteryBalanced)
    }
}

impl Thermal {
    /// The selector a preset request writes, or none when the model lacks the
    /// preset or the power source refuses it. Battery takes only the two
    /// battery presets, and unclassified external power takes only the others.
    #[must_use]
    pub fn selector(&self, preset: Preset, source: PowerSource) -> Option<u8> {
        match source {
            PowerSource::Battery if !preset.is_battery() => None,
            PowerSource::UnclassifiedExternal if preset.is_battery() => None,
            _ => self.byte(preset),
        }
    }

    /// The selector a fan write repeats beside its manual byte while `preset` is
    /// in effect, or none when the model lacks the preset or the source refuses
    /// it. `Fans::manual` decides whether the preset takes manual fans at all.
    #[must_use]
    pub fn fan_selector(&self, preset: Preset, source: PowerSource) -> Option<u8> {
        let held = match (source, self.readback) {
            (PowerSource::UnclassifiedExternal, _) if preset.is_battery() => return None,
            (PowerSource::Battery, Readback::IndependentBatteryBalanced) if preset == Balanced => {
                return self.byte(preset).map(|_| BALANCED_ON_BATTERY);
            }
            // The validated backends return to Balanced on battery from every
            // preset but the two battery ones. Only Automatic fans leave the
            // others, which take no manual fans there.
            (PowerSource::Battery, Readback::Linked) if !preset.is_battery() => Balanced,
            _ => preset,
        };
        self.byte(preset).and(self.byte(held))
    }

    /// Plans the 07/0F Custom maximum-fans bit over the confirmed 07/8F byte
    /// `flags`, which `battery::power_flags` decoded. Battery only turns it off,
    /// on a model that has a battery preset to go to.
    #[must_use]
    pub fn plan_maximum_fans(&self, on: bool, flags: u8, source: PowerSource) -> BytePlan {
        let supported = self.custom.is_some_and(|custom| custom.maximum_fans);
        let leaves_for_battery = !on && self.selector(BatteryBalanced, source).is_some();
        if supported && (source != PowerSource::Battery || leaves_for_battery) {
            plan_power_mode(flags, MAXIMUM_FANS, on)
        } else {
            BytePlan::Refused
        }
    }

    fn byte(&self, preset: Preset) -> Option<u8> {
        self.presets
            .iter()
            .find(|(candidate, _)| *candidate == preset)
            .map(|(_, selector)| *selector)
    }

    /// The mode and manual bytes of both 0D/82 channels as one state. Channels
    /// that disagree and bytes the model does not define are refused.
    #[must_use]
    pub fn decode(&self, first: [u8; 2], second: [u8; 2], source: PowerSource) -> Option<Reading> {
        let [selector, manual] = first;
        if first != second || manual > 1 {
            return None;
        }
        let manual_fans = manual == 1;
        let mode = match (self.readback, selector) {
            (Readback::Linked, HYPERBOOST) if !manual_fans => Mode::HyperBoost,
            (Readback::Independent { hyperboost: true }, HYPERBOOST)
            | (Readback::IndependentBatteryBalanced, HYPERBOOST) => Mode::HyperBoost,
            (Readback::IndependentBatteryBalanced, BALANCED_ON_BATTERY) => {
                Mode::Preset(match source {
                    PowerSource::Battery => Balanced,
                    PowerSource::PluggedIn
                    | PowerSource::UsbC
                    | PowerSource::UnclassifiedExternal => BatteryBalanced,
                })
            }
            _ => {
                let (preset, _) = self.presets.iter().find(|(_, byte)| *byte == selector)?;
                if self.readback == Readback::Linked && manual_fans && *preset == Balanced {
                    Mode::Unreported
                } else {
                    Mode::Preset(*preset)
                }
            }
        };
        Some(Reading { mode, manual_fans })
    }
}

/// Every Low, Medium and High pair but High with High.
const WITHOUT_HIGH_HIGH: Pairs = &[
    (Low, Low),
    (Low, Medium),
    (Low, High),
    (Medium, Low),
    (Medium, Medium),
    (Medium, High),
    (High, Low),
    (High, Medium),
];
const TO_HIGH: Pairs = &[
    (Low, Low),
    (Low, Medium),
    (Low, High),
    (Medium, Low),
    (Medium, Medium),
    (Medium, High),
    (High, Low),
    (High, Medium),
    (High, High),
];
const WITH_CPU_BOOST: Pairs = &[
    (Low, Low),
    (Low, Medium),
    (Low, High),
    (Medium, Low),
    (Medium, Medium),
    (Medium, High),
    (High, Low),
    (High, Medium),
    (High, High),
    (Boost, Low),
    (Boost, Medium),
    (Boost, High),
];

const fn levels(pairs: Pairs, maximum_fans: bool) -> Option<CustomLevels> {
    Some(CustomLevels {
        writable: pairs,
        readable: pairs,
        maximum_fans,
    })
}

const PLAIN: Readback = Readback::Independent { hyperboost: false };
const WITH_HYPERBOOST: Readback = Readback::Independent { hyperboost: true };

const VALIDATED_PRESETS: &[(Preset, u8)] = &[
    (Silent, 5),
    (Balanced, 0),
    (Performance, 2),
    (BatterySaver, 3),
    (BatteryBalanced, 6),
    (Custom, 4),
];
const BALANCED_AND_CUSTOM: &[(Preset, u8)] = &[(Balanced, 0), (Custom, 4)];
const THREE_PRESETS: Thermal = Thermal {
    presets: &[(Balanced, 0), (Gaming, 1), (Creator, 2)],
    custom: None,
    readback: PLAIN,
};
const SILENT_AND_BATTERY: Thermal = Thermal {
    presets: &[
        (Silent, 5),
        (Balanced, 0),
        (BatteryBalanced, 6),
        (Custom, 4),
    ],
    custom: levels(WITH_CPU_BOOST, false),
    readback: PLAIN,
};
const BALANCED_CUSTOM_TO_HIGH: Thermal = Thermal {
    presets: BALANCED_AND_CUSTOM,
    custom: levels(TO_HIGH, false),
    readback: PLAIN,
};
const BALANCED_CUSTOM_TO_BOOST: Thermal = Thermal {
    presets: BALANCED_AND_CUSTOM,
    custom: levels(WITH_CPU_BOOST, false),
    readback: PLAIN,
};
const TURBO_PRESETS: &[(Preset, u8)] = &[
    (Silent, 5),
    (Balanced, 0),
    (BatteryBalanced, 6),
    (Custom, 4),
    (Turbo, 1),
];

pub(super) const RZ09_0581: Thermal = Thermal {
    presets: VALIDATED_PRESETS,
    custom: levels(WITHOUT_HIGH_HIGH, false),
    readback: Readback::Linked,
};
/// High with Medium has no reviewed setter, but managed reads it.
pub(super) const RZ09_0528: Thermal = Thermal {
    presets: VALIDATED_PRESETS,
    custom: Some(CustomLevels {
        writable: &[
            (Low, Low),
            (Low, Medium),
            (Low, High),
            (Medium, Low),
            (Medium, Medium),
            (Medium, High),
            (High, Low),
        ],
        readable: WITHOUT_HIGH_HIGH,
        maximum_fans: false,
    }),
    readback: Readback::Linked,
};
pub(super) const RZ09_0483: Thermal = Thermal {
    presets: &[(Silent, 5), (Balanced, 0), (Performance, 2), (Custom, 4)],
    custom: levels(WITH_CPU_BOOST, true),
    readback: Readback::IndependentBatteryBalanced,
};
pub(super) const RZ09_0482: Thermal = Thermal {
    presets: &[(Silent, 5), (Balanced, 0), (Custom, 4)],
    custom: levels(WITHOUT_HIGH_HIGH, true),
    readback: Readback::IndependentBatteryBalanced,
};
pub(super) const RZ09_0530: Thermal = Thermal {
    presets: &[
        (Silent, 5),
        (Balanced, 0),
        (BatterySaver, 3),
        (BatteryBalanced, 6),
        (Custom, 4),
        (MaximumPower, 2),
    ],
    custom: levels(WITHOUT_HIGH_HIGH, false),
    readback: PLAIN,
};
/// Performance is selector 1 here and Creator is 2.
pub(super) const RZ09_0328: Thermal = Thermal {
    presets: &[
        (Silent, 5),
        (Balanced, 0),
        (Performance, 1),
        (Custom, 4),
        (Creator, 2),
    ],
    custom: levels(WITHOUT_HIGH_HIGH, false),
    readback: PLAIN,
};
pub(super) const RZ09_0484: Thermal = Thermal {
    presets: &[(Silent, 5), (Balanced, 0), (Performance, 2), (Custom, 4)],
    custom: levels(WITH_CPU_BOOST, true),
    readback: WITH_HYPERBOOST,
};
pub(super) const RZ09_0508: Thermal = Thermal {
    presets: TURBO_PRESETS,
    custom: levels(WITH_CPU_BOOST, true),
    readback: PLAIN,
};
pub(super) const RZ09_0510: Thermal = Thermal {
    presets: TURBO_PRESETS,
    custom: levels(WITH_CPU_BOOST, true),
    readback: WITH_HYPERBOOST,
};
pub(super) const RZ09_0509: Thermal = Thermal {
    presets: TURBO_PRESETS,
    custom: levels(TO_HIGH, true),
    readback: PLAIN,
};
pub(super) const RZ09_0529: Thermal = Thermal {
    presets: &[
        (Silent, 5),
        (Balanced, 0),
        (BatterySaver, 3),
        (BatteryBalanced, 6),
        (Custom, 4),
        (Turbo, 1),
        (MaximumPower, 2),
    ],
    custom: levels(TO_HIGH, false),
    readback: PLAIN,
};
pub(super) const RZ09_0370: Thermal = BALANCED_CUSTOM_TO_BOOST;
pub(super) const RZ09_0427: Thermal = SILENT_AND_BATTERY;
pub(super) const RZ09_0421: Thermal = SILENT_AND_BATTERY;
pub(super) const RZ09_0423: Thermal = SILENT_AND_BATTERY;
pub(super) const RZ09_0287: Thermal = BALANCED_CUSTOM_TO_HIGH;
pub(super) const RZ09_0313: Thermal = BALANCED_CUSTOM_TO_HIGH;
pub(super) const RZ09_0314: Thermal = BALANCED_CUSTOM_TO_HIGH;
pub(super) const RZ09_0409: Thermal = BALANCED_CUSTOM_TO_BOOST;
pub(super) const RZ09_0406: Thermal = BALANCED_CUSTOM_TO_BOOST;
pub(super) const RZ09_0330: Thermal = BALANCED_CUSTOM_TO_HIGH;
pub(super) const RZ09_0351: Thermal = THREE_PRESETS;
pub(super) const RZ09_0369: Thermal = THREE_PRESETS;
pub(super) const RZ09_0301: Thermal = BALANCED_CUSTOM_TO_HIGH;
pub(super) const RZ09_0300: Thermal = THREE_PRESETS;
