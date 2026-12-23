//! Fan ranges per preset, the live 0D/83 bound, and which presets take manual
//! fans on each power source.

use super::thermal::{
    PowerSource,
    Preset::{
        self, Balanced, BatteryBalanced, BatterySaver, Creator, Custom, Gaming, MaximumPower,
        Performance, Silent, Turbo,
    },
};

/// Every admitted range moves in steps of 100 RPM, the unit of 0D/01.
pub const STEP_RPM: u16 = 100;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Range {
    pub minimum: u16,
    pub maximum: u16,
}

const fn rpm(minimum: u16, maximum: u16) -> Range {
    Range { minimum, maximum }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ranges {
    /// One reviewed range for every preset.
    Static(Range),
    /// A range per listed preset. An unlisted preset has no manual fans.
    PerPreset(&'static [(Preset, Range)]),
    /// As `PerPreset`, and each write is also bounded by a fresh 0D/83 reply.
    Metadata(&'static [(Preset, Range)]),
}

/// Manual fans on battery. Every other source rule is the same for all models:
/// full external power takes Fixed and a curve, and so does an adapter that
/// could not be classified.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OnBattery {
    AutomaticOnly,
    /// A Fixed target from these presets, but no curve.
    Fixed(&'static [Preset]),
    /// Fixed and a curve from these presets.
    FixedAndCurve(&'static [Preset]),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fans {
    pub ranges: Ranges,
    pub on_battery: OnBattery,
    /// Manual fans on a limited USB-C source.
    pub on_limited_power: bool,
    /// Managed `SupportsDirectManualFanTransitions`: manual to manual without a
    /// return to Automatic.
    pub direct_transitions: bool,
    /// Managed also offers Maximum as a saved fan mode.
    pub maximum_mode: bool,
}

impl Fans {
    /// The reviewed range of one preset, before any live bound.
    #[must_use]
    pub fn range(&self, preset: Preset) -> Option<Range> {
        match self.ranges {
            Ranges::Static(range) => Some(range),
            Ranges::PerPreset(ranges) | Ranges::Metadata(ranges) => ranges
                .iter()
                .find(|(candidate, _)| *candidate == preset)
                .map(|(_, range)| *range),
        }
    }

    /// The range one 12-byte 0D/83 reply leaves for a preset: the reviewed range
    /// cut to the reported minimum and maximum. A malformed reply, or one that
    /// shares no speed with the reviewed range, leaves none. So does a model
    /// that never sends the getter.
    #[must_use]
    pub fn bounded_range(&self, preset: Preset, reply: &[u8; 12]) -> Option<Range> {
        let Ranges::Metadata(_) = self.ranges else {
            return None;
        };
        let (minimum, default, maximum) = (reply[6], reply[8], reply[10]);
        if reply[0] != 0 || minimum == 0 || minimum > default || default > maximum {
            return None;
        }
        let reviewed = self.range(preset)?;
        let range = Range {
            minimum: reviewed.minimum.max(u16::from(minimum) * STEP_RPM),
            maximum: reviewed.maximum.min(u16::from(maximum) * STEP_RPM),
        };
        (range.minimum <= range.maximum).then_some(range)
    }

    /// The preset and source part of `ModelContract::admits_manual_fans`, which
    /// also asks about maximum fans.
    pub(super) fn manual(&self, preset: Preset, source: PowerSource, curve: bool) -> bool {
        if self.range(preset).is_none() {
            return false;
        }
        match (source, self.on_battery) {
            // A metadata model holds manual BatteryBalanced for battery only.
            (PowerSource::PluggedIn, _) => {
                !(matches!(self.ranges, Ranges::Metadata(_)) && preset == BatteryBalanced)
            }
            (PowerSource::UnclassifiedExternal, _) => !preset.is_battery(),
            (PowerSource::UsbC, _) => self.on_limited_power,
            (PowerSource::Battery, OnBattery::AutomaticOnly) => false,
            (PowerSource::Battery, OnBattery::Fixed(presets)) => {
                !curve && presets.contains(&preset)
            }
            (PowerSource::Battery, OnBattery::FixedAndCurve(presets)) => presets.contains(&preset),
        }
    }
}

const fn validated(range: Range) -> Fans {
    Fans {
        ranges: Ranges::Static(range),
        on_battery: OnBattery::FixedAndCurve(&[Balanced, BatterySaver, BatteryBalanced]),
        on_limited_power: true,
        direct_transitions: true,
        maximum_mode: true,
    }
}

const fn metadata(ranges: &'static [(Preset, Range)], on_battery: OnBattery) -> Fans {
    Fans {
        ranges: Ranges::Metadata(ranges),
        on_battery,
        on_limited_power: false,
        direct_transitions: false,
        maximum_mode: false,
    }
}

const fn external(ranges: &'static [(Preset, Range)]) -> Fans {
    metadata(ranges, OnBattery::AutomaticOnly)
}

pub(super) const RZ09_0581: Fans = validated(rpm(2000, 5400));
pub(super) const RZ09_0528: Fans = validated(rpm(2000, 5000));
pub(super) const RZ09_0483: Fans = Fans {
    ranges: Ranges::Static(rpm(2000, 5000)),
    on_battery: OnBattery::Fixed(&[Silent, Balanced, Performance, Custom]),
    on_limited_power: false,
    direct_transitions: true,
    maximum_mode: false,
};
pub(super) const RZ09_0482: Fans = Fans {
    ranges: Ranges::Static(rpm(2200, 5000)),
    on_battery: OnBattery::Fixed(&[Silent, Balanced, Custom]),
    on_limited_power: false,
    direct_transitions: true,
    maximum_mode: false,
};
pub(super) const RZ09_0530: Fans = metadata(
    &[
        (Balanced, rpm(2300, 5500)),
        (Silent, rpm(2300, 5500)),
        (MaximumPower, rpm(2300, 5500)),
        (Custom, rpm(2300, 5500)),
        (BatteryBalanced, rpm(2300, 5500)),
    ],
    OnBattery::Fixed(&[BatteryBalanced]),
);
pub(super) const RZ09_0328: Fans = external(&[
    (Balanced, rpm(4300, 5500)),
    (Performance, rpm(4900, 5500)),
    (Creator, rpm(4900, 5500)),
]);
pub(super) const RZ09_0484: Fans = Fans {
    ranges: Ranges::PerPreset(&[(Balanced, rpm(2200, 3800)), (Silent, rpm(2200, 5300))]),
    on_battery: OnBattery::Fixed(&[Silent, Balanced]),
    on_limited_power: false,
    direct_transitions: false,
    maximum_mode: false,
};
pub(super) const RZ09_0508: Fans = external(&[
    (Balanced, rpm(2000, 5400)),
    (Turbo, rpm(2000, 5400)),
    (Silent, rpm(2200, 3800)),
]);
pub(super) const RZ09_0510: Fans = external(&[
    (Balanced, rpm(2000, 5200)),
    (Silent, rpm(2000, 4800)),
    (Turbo, rpm(2000, 5400)),
]);
pub(super) const RZ09_0509: Fans = external(&[
    (Balanced, rpm(2200, 5300)),
    (Silent, rpm(2200, 5300)),
    (Turbo, rpm(2900, 5400)),
]);
pub(super) const RZ09_0529: Fans = metadata(
    &[
        (Balanced, rpm(2000, 5200)),
        (Silent, rpm(2000, 4600)),
        (Turbo, rpm(2000, 5400)),
        (MaximumPower, rpm(2000, 5400)),
        (Custom, rpm(2000, 5300)),
        (BatteryBalanced, rpm(2000, 5200)),
    ],
    OnBattery::Fixed(&[BatteryBalanced]),
);
pub(super) const RZ09_0370: Fans = external(&[(Balanced, rpm(3300, 5400))]);
pub(super) const RZ09_0427: Fans =
    external(&[(Balanced, rpm(3300, 5400)), (Silent, rpm(3000, 5400))]);
pub(super) const RZ09_0421: Fans =
    external(&[(Balanced, rpm(3400, 5200)), (Silent, rpm(2400, 5200))]);
pub(super) const RZ09_0423: Fans =
    external(&[(Balanced, rpm(2200, 3800)), (Silent, rpm(2200, 3800))]);
pub(super) const RZ09_0287: Fans = external(&[(Balanced, rpm(3700, 5200))]);
pub(super) const RZ09_0313: Fans = external(&[(Balanced, rpm(3700, 5300))]);
pub(super) const RZ09_0314: Fans = external(&[(Balanced, rpm(3700, 5200))]);
pub(super) const RZ09_0409: Fans = external(&[(Balanced, rpm(3400, 5200))]);
pub(super) const RZ09_0406: Fans = external(&[(Balanced, rpm(2300, 4300))]);
pub(super) const RZ09_0330: Fans = external(&[(Balanced, rpm(3700, 5300))]);
pub(super) const RZ09_0351: Fans = external(&[
    (Balanced, rpm(3600, 5200)),
    (Gaming, rpm(3600, 5200)),
    (Creator, rpm(3600, 5200)),
]);
pub(super) const RZ09_0369: Fans = external(&[
    (Balanced, rpm(4200, 5400)),
    (Gaming, rpm(4200, 5400)),
    (Creator, rpm(4200, 5400)),
]);
pub(super) const RZ09_0301: Fans = external(&[(Balanced, rpm(3700, 5300))]);
pub(super) const RZ09_0300: Fans = external(&[
    (Balanced, rpm(3500, 5500)),
    (Gaming, rpm(3900, 5500)),
    (Creator, rpm(3900, 5500)),
]);
pub(super) const RZ09_03135: Fans = external(&[(Balanced, rpm(3700, 5300))]);
pub(super) const RZ09_0329: Fans = external(&[(Balanced, rpm(2300, 4300))]);
pub(super) const RZ09_0368: Fans = external(&[(Balanced, rpm(2300, 4300))]);
pub(super) const RZ09_0367: Fans = external(&[(Balanced, rpm(3700, 5300))]);
pub(super) const RZ09_0410: Fans = external(&[
    (Balanced, rpm(4200, 5400)),
    (Gaming, rpm(4800, 5400)),
    (Creator, rpm(4800, 5400)),
]);
pub(super) const RZ09_0485: Fans =
    external(&[(Balanced, rpm(3400, 5200)), (Silent, rpm(3400, 5200))]);
pub(super) const RZ09_0288: Fans = external(&[
    (Balanced, rpm(3700, 5300)),
    (Gaming, rpm(4000, 5300)),
    (Creator, rpm(4000, 5300)),
]);
pub(super) const RZ09_0270: Fans =
    external(&[(Balanced, rpm(3700, 5300)), (Gaming, rpm(4000, 5300))]);
pub(super) const RZ09_0238_0233: Fans =
    external(&[(Balanced, rpm(4000, 5000)), (Gaming, rpm(4500, 5000))]);
pub(super) const RZ09_0238_0240: Fans = RZ09_0238_0233;
pub(super) const RZ09_0281: Fans =
    external(&[(Balanced, rpm(2200, 5300)), (Gaming, rpm(2200, 5300))]);
pub(super) const RZ09_0310: Fans =
    external(&[(Balanced, rpm(2500, 5500)), (Gaming, rpm(2500, 5500))]);
pub(super) const RZ09_03102: Fans =
    external(&[(Balanced, rpm(2500, 5500)), (Gaming, rpm(2500, 5500))]);
pub(super) const RZ09_0327: Fans =
    external(&[(Balanced, rpm(2500, 5500)), (Gaming, rpm(2500, 5500))]);
pub(super) const RZ09_0582: Fans = metadata(
    &[
        (Balanced, rpm(3400, 5200)),
        (Silent, rpm(3400, 3800)),
        (Turbo, rpm(3300, 5400)),
        (MaximumPower, rpm(3300, 5400)),
        (Custom, rpm(4000, 5300)),
        (BatteryBalanced, rpm(3400, 5200)),
    ],
    OnBattery::Fixed(&[BatteryBalanced]),
);
