//! What managed publishes for exact RZ09-0528 (`1532:02C6`): the capabilities
//! profile validation reads, and the complete `DeviceCapabilities` record.
//!
//! Both are projections of the model's contract row, so a value lives in one
//! place. This module adds only what the tables leave out for this model: the
//! keyboard's special keys, its Windows Dynamic Lighting interface, the frame
//! rates, the Fan Stop evidence and the firmware's own preset per power source.
//!
//! `profile-capabilities-rz09-0528.json` records both from the real managed
//! factories. They describe the model and grant nothing. The native Service
//! does not serve RZ09-0528, and `served::NATIVE_SERVED` decides that: a stage
//! that does must first cut the record down to what it runs.

use super::{
    fans::{self, Range, Ranges, STEP_RPM},
    features::{
        self, CpuPowerLimit, CpuVoltageOffset, GpuOffsets, GpuTuning, HyperBoost, HyperBoostEntry,
        LaptopControl, ThxStack,
    },
    lighting::{self, BreathingColors},
    power::{self, ChargeLimit, LocalDimming, TemporaryFullCharge},
    thermal::{self, CustomLevels, Preset, Readback},
};
use crate::profile_set::{
    Capabilities, CustomPerformanceLevel, FanMode, LightingEffect, PerformancePreset,
    json::Json,
    policy::{CustomPerformanceCapabilities, FanSpeedRange},
};
use std::vec::Vec;

/// Managed `DeviceFeatureAccess`.
const OBSERVED_ONLY: i64 = 0;
const READ_WRITE: i64 = 2;

/// Managed `SpecialKeySlotSet`: M1 to M5.
const WRITABLE_SPECIAL_KEYS: i64 = 0b1_1111;
/// Managed `LightingRefreshRate.ThirtyHz`, the only rate this model's frames
/// were reviewed at.
const REFRESH_RATES: [i64; 1] = [0];

/// The preset the firmware selects by itself on a source, for display.
struct ObservedSource {
    /// Managed `PowerSource`.
    source: i64,
    preset: Preset,
    warns_of_inadequate_power: bool,
}
const OBSERVED_SOURCES: [ObservedSource; 2] = [
    ObservedSource {
        source: 1, // Battery
        preset: Preset::BatterySaver,
        warns_of_inadequate_power: false,
    },
    ObservedSource {
        source: 2, // UsbC
        preset: Preset::Balanced,
        warns_of_inadequate_power: true,
    },
];

// The row's variants, resolved when this compiles. A row of another shape stops
// the build instead of publishing a guess.
const FAN_RANGE: Range = match fans::RZ09_0528.ranges {
    Ranges::Static(range) => range,
    _ => panic!("RZ09-0528 has one fan range"),
};
const CUSTOM: CustomLevels = thermal::RZ09_0528.custom.expect("RZ09-0528 has Custom");
const CHARGE_LIMIT: ChargeLimit = power::RZ09_0528
    .charge_limit
    .expect("RZ09-0528 has a charge limit");
const HYPERBOOST: HyperBoostEntry = match features::RZ09_0528.hyperboost {
    HyperBoost::ReadWrite(entry) => entry,
    _ => panic!("RZ09-0528 has a writable HyperBoost"),
};
const GPU_OFFSETS: [GpuOffsets; 2] = match features::RZ09_0528.gpu_tuning {
    GpuTuning::ReadWrite { core, memory } => [core, memory],
    _ => panic!("RZ09-0528 has GPU clock offsets"),
};
const THX_PRODUCT: &str = match features::RZ09_0528.thx {
    Some(ThxStack::Rznb11) => "rznb11",
    _ => panic!("RZ09-0528 has the rznb11 THX stack"),
};
const _: () = assert!(
    matches!(
        features::RZ09_0528.cpu_power_limit,
        CpuPowerLimit::ObservedOnlyAmd
    ) && matches!(
        features::RZ09_0528.cpu_voltage_offset,
        CpuVoltageOffset::ReadWrite
    ) && matches!(power::RZ09_0528.local_dimming, LocalDimming::ObservedOnly)
        && matches!(lighting::RZ09_0528.breathing, BreathingColors::All)
        && lighting::RZ09_0528.logo_storage.is_some()
        && features::RZ09_0528.host_managed.is_empty()
);

const REPORTS_PERFORMANCE_WITH_MANUAL_FANS: bool =
    !matches!(thermal::RZ09_0528.readback, Readback::Linked);

impl Capabilities {
    /// What the managed composition admits for exact RZ09-0528 (`1532:02C6`):
    /// `CreateWindowsRz090528ProductionBattery` for the thermal members and
    /// `CreateWindowsRz090528ProductionLighting` for the lighting members.
    ///
    /// Fan speeds end at 5000 RPM here. A saved Maximum still carries 5400, managed's
    /// marker for Maximum on every model, and profile validation reads it as
    /// that intent.
    ///
    /// As in [`Self::rz09_0581`], Battery Saver fan stop is the factory value.
    #[must_use]
    pub fn rz09_0528() -> Self {
        Self {
            performance_presets: presets()
                .map(|preset| PerformancePreset(preset as i32))
                .collect(),
            fan_modes: fan_modes().collect(),
            lighting_effects: lighting::RZ09_0528
                .effects
                .iter()
                .map(|effect| LightingEffect(*effect as i32))
                .collect(),
            fan_speed_range: Some(FanSpeedRange {
                minimum_rpm: FAN_RANGE.minimum.into(),
                maximum_rpm: FAN_RANGE.maximum.into(),
                step_rpm: STEP_RPM.into(),
            }),
            fan_speed_ranges_by_performance_preset: Vec::new(),
            custom_performance: Some(CustomPerformanceCapabilities {
                allowed_combinations: CUSTOM
                    .writable
                    .iter()
                    .map(|(cpu, gpu)| {
                        (
                            CustomPerformanceLevel(*cpu as i32),
                            CustomPerformanceLevel(*gpu as i32),
                        )
                    })
                    .collect(),
                supports_maximum_fans: CUSTOM.maximum_fans,
            }),
            keyboard_lighting_layout_id: lighting::RZ09_0528.layout,
            supports_breathing_color_selection: true,
            supported_breathing_color_modes: None,
            supports_wave_direction_selection: lighting::RZ09_0528.wave_direction,
            supports_independent_lighting_controls: false,
            supports_vapor_chamber_lighting: lighting::RZ09_0528.vapor_chamber_and_touchpad,
            supports_touchpad_status_indicator: lighting::RZ09_0528.vapor_chamber_and_touchpad,
            reports_performance_with_manual_fans: REPORTS_PERFORMANCE_WITH_MANUAL_FANS,
            supports_manual_fans_on_limited_power: fans::RZ09_0528.on_limited_power,
            supports_battery_saver_fan_stop: false,
        }
    }
}

fn presets() -> impl Iterator<Item = Preset> {
    thermal::RZ09_0528.presets.iter().map(|(preset, _)| *preset)
}

fn fan_modes() -> impl Iterator<Item = FanMode> {
    [FanMode::AUTOMATIC, FanMode::FIXED, FanMode::MANUAL_CURVE]
        .into_iter()
        .chain(fans::RZ09_0528.maximum_mode.then_some(FanMode::MAXIMUM))
}

/// Managed's complete `DeviceCapabilities` record, as its v93 status codec
/// writes it. Sets are in table order, which carries no meaning.
///
/// The GPU offsets are the model's policy. Managed publishes them as
/// `ObservedOnly` once the installed GPU's driver refuses clock offsets, so the
/// publisher decides that from the driver's answer.
#[must_use]
pub fn capability_record() -> Json {
    let access = |writable| Json::int(if writable { READ_WRITE } else { OBSERVED_ONLY });
    let base_mode = |preset| access(HYPERBOOST.base_presets.contains(&preset));
    let flag = Json::Bool;
    let none = || Json::Array(Vec::new());
    let empty = || Json::Object(Vec::new());
    let [core, memory] = GPU_OFFSETS.map(|offsets| {
        numeric_range(
            offsets.minimum.into(),
            offsets.maximum.into(),
            offsets.step.map(Into::into),
        )
    });

    object([
        ("performancePresets", set(presets(), |value| value as i64)),
        ("fanModes", set(fan_modes(), |value| value.0.into())),
        (
            "lightingEffects",
            set(lighting::RZ09_0528.effects, |value| *value as i64),
        ),
        (
            "chargeLimits",
            set(CHARGE_LIMIT.limits, |percent| (*percent).into()),
        ),
        ("supportsBatteryProtectionOff", flag(true)),
        (
            "supportsTemporaryFullCharge",
            flag(!matches!(
                power::RZ09_0528.temporary_full_charge,
                TemporaryFullCharge::NotEstablished
            )),
        ),
        (
            "supportsDirectManualFanTransitions",
            flag(fans::RZ09_0528.direct_transitions),
        ),
        ("supportsBatterySaverFanStop", flag(false)),
        // The firmware and host transport were reviewed. No attended Fan Stop
        // trial ran on this model.
        ("hasFanStopTrialEvidence", flag(false)),
        ("hasFanStopSourceEvidence", flag(true)),
        ("supportsFanStop", flag(false)),
        (
            "reportsPerformanceWithManualFans",
            flag(REPORTS_PERFORMANCE_WITH_MANUAL_FANS),
        ),
        (
            "supportsManualFansOnLimitedPower",
            flag(fans::RZ09_0528.on_limited_power),
        ),
        (
            "supportsOrdinaryThermalControlOnUnclassifiedExternalPower",
            flag(true),
        ),
        ("supportsKeyboardBrightness", flag(true)),
        (
            "supportsVaporChamberLighting",
            flag(lighting::RZ09_0528.vapor_chamber_and_touchpad),
        ),
        (
            "supportsTouchpadStatusIndicator",
            flag(lighting::RZ09_0528.vapor_chamber_and_touchpad),
        ),
        ("supportsBreathingColorSelection", flag(true)),
        ("supportedBreathingColorModes", Json::Null),
        ("supportsUniformLightingFrames", flag(false)),
        (
            "supportsWaveDirectionSelection",
            flag(lighting::RZ09_0528.wave_direction),
        ),
        ("supportsPlaybackMuteIndicator", flag(false)),
        (
            "fanSpeedRange",
            object([
                ("minimumRpm", Json::int(FAN_RANGE.minimum.into())),
                ("maximumRpm", Json::int(FAN_RANGE.maximum.into())),
                ("stepRpm", Json::int(STEP_RPM.into())),
                ("isWellFormed", flag(true)),
            ]),
        ),
        ("fanSpeedRangesByPerformancePreset", empty()),
        ("observedFanSpeedRangesByPerformancePreset", empty()),
        (
            "customPerformance",
            object([
                (
                    "allowedCombinations",
                    array(CUSTOM.writable, |(cpu, gpu)| {
                        object([
                            ("cpu", Json::int(*cpu as i64)),
                            ("gpu", Json::int(*gpu as i64)),
                            ("isWellFormed", flag(true)),
                        ])
                    }),
                ),
                ("supportsMaximumFans", flag(CUSTOM.maximum_fans)),
                ("isWellFormed", flag(true)),
            ]),
        ),
        (
            "cpuPowerLimit",
            object([
                ("watts", numeric_range(45, 95, Some(1))),
                ("access", Json::int(OBSERVED_ONLY)),
                ("isWellFormed", flag(true)),
            ]),
        ),
        (
            "cpuVoltageOptimizer",
            object([
                ("value", numeric_range(-30, -1, Some(1))),
                ("access", Json::int(READ_WRITE)),
                ("supportsEnableDisable", flag(true)),
                ("isWellFormed", flag(true)),
            ]),
        ),
        (
            "gpuOverclock",
            object([
                ("coreOffsetMegahertz", core),
                ("memoryOffsetMegahertz", memory),
                ("access", Json::int(READ_WRITE)),
                ("supportsEnableDisable", flag(true)),
                ("isWellFormed", flag(true)),
            ]),
        ),
        (
            "localDimming",
            object([
                ("access", Json::int(OBSERVED_ONLY)),
                ("supportsClear", flag(false)),
                ("isWellFormed", flag(true)),
            ]),
        ),
        ("hyperBoostAccess", Json::int(READ_WRITE)),
        ("hyperBoostWithoutCoolingPadAccess", Json::int(READ_WRITE)),
        (
            "hyperBoostBaseModes",
            object([
                ("silent", base_mode(Preset::Silent)),
                ("balanced", base_mode(Preset::Balanced)),
                ("performance", base_mode(Preset::Performance)),
                ("custom", base_mode(Preset::Custom)),
                ("turbo", Json::Null),
            ]),
        ),
        ("hyperBoostEntryRestriction", Json::Null),
        ("specialKeyBindingsAccess", Json::int(READ_WRITE)),
        ("writableSpecialKeySlots", Json::int(WRITABLE_SPECIAL_KEYS)),
        ("lampArrayLightingAccess", Json::int(OBSERVED_ONLY)),
        (
            "thxAudio",
            object([
                ("access", Json::int(READ_WRITE)),
                ("productId", Json::string(THX_PRODUCT)),
            ]),
        ),
        (
            "keyboardLightingLayoutId",
            lighting::RZ09_0528.layout.map_or(Json::Null, Json::string),
        ),
        ("blade18KeyboardLayoutId", Json::Null),
        ("blade14KeyboardEdition", Json::Null),
        (
            "supportedLightingRefreshRates",
            set(REFRESH_RATES, |rate| rate),
        ),
        ("observedLightingEffects", none()),
        ("observedLightingZones", none()),
        (
            "observedPowerSourceBehaviors",
            array(OBSERVED_SOURCES, |observed| {
                object([
                    ("source", Json::int(observed.source)),
                    ("selectedPerformance", Json::int(observed.preset as i64)),
                    ("selectedFans", Json::int(FanMode::AUTOMATIC.0.into())),
                    ("fixedFanControlAvailable", flag(false)),
                    ("performanceModeAvailable", flag(false)),
                    ("customModeAvailable", flag(false)),
                    (
                        "inadequatePowerWarningVisible",
                        flag(observed.warns_of_inadequate_power),
                    ),
                    ("isWellFormed", flag(true)),
                ])
            }),
        ),
        // Managed `LogoLightingMode`: Static, Breathing and Off.
        ("logoLightingModes", set(0..=2, |mode| mode)),
        ("hostManagedLaptopControls", none()),
        (
            "oneShotLaptopControls",
            set(features::RZ09_0528.one_shot, |control| match control {
                LaptopControl::StartupAnimation => 0,
                LaptopControl::FunctionKeyPrimary => 1,
                LaptopControl::GamingMode => 2,
                LaptopControl::MicrophoneMuteIndicator => 3,
            }),
        ),
    ])
}

fn object<const N: usize>(members: [(&str, Json); N]) -> Json {
    Json::Object(
        members
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    )
}

fn array<T>(values: impl IntoIterator<Item = T>, element: impl Fn(T) -> Json) -> Json {
    Json::Array(values.into_iter().map(element).collect())
}

fn set<T>(values: impl IntoIterator<Item = T>, value: impl Fn(T) -> i64) -> Json {
    array(values, |item| Json::int(value(item)))
}

/// Managed `DeviceNumericRange`.
fn numeric_range(minimum: i64, maximum: i64, step: Option<i64>) -> Json {
    object([
        ("minimum", Json::int(minimum)),
        ("maximum", Json::int(maximum)),
        ("step", step.map_or(Json::Null, Json::int)),
        ("isWellFormed", Json::Bool(true)),
    ])
}
