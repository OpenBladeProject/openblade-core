//! What managed publishes for exact RZ09-0528 (`1532:02C6`): the capabilities
//! profile validation reads, and the complete `DeviceCapabilities` record.
//!
//! Both start from the model's contract row. The record takes the members that
//! profile validation also reads from [`Capabilities::rz09_0528`]. This module
//! adds only what the row leaves out: the special keys, the frame rates, the
//! processor tuning ranges, the Fan Stop evidence and the firmware's own preset
//! per power source.
//!
//! `profile-capabilities-rz09-0528.json` records both from the real managed
//! factories. They describe the model and grant nothing. The native Service
//! does not serve RZ09-0528, and `served::NATIVE_SERVED` decides that. What a
//! stage that serves it must change in the record is under "Before a stage
//! publishes the record" in `docs/windows-native-model-contracts.md`.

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
use crate::{
    lighting_policy::{THIRTY_HZ, lamp_array_model},
    profile_set::{
        Capabilities, CustomPerformanceLevel, FanMode, LightingEffect, LogoLightingMode,
        PerformancePreset, PowerSource,
        json::Json,
        policy::{CustomPerformanceCapabilities, FanSpeedRange},
    },
    special_keys::Slot,
};
use std::vec::Vec;

/// Managed `DeviceFeatureAccess`.
const OBSERVED_ONLY: i64 = 0;
const READ_WRITE: i64 = 2;

/// The only rate this model's frames were reviewed at.
const REFRESH_RATES: [i32; 1] = [THIRTY_HZ];

/// The preset the firmware selects by itself on a source, for display.
struct ObservedSource {
    source: PowerSource,
    preset: Preset,
    warns_of_inadequate_power: bool,
}
const OBSERVED_SOURCES: [ObservedSource; 2] = [
    ObservedSource {
        source: PowerSource::Battery,
        preset: Preset::BatterySaver,
        warns_of_inadequate_power: false,
    },
    ObservedSource {
        source: PowerSource::UsbC,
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
            performance_presets: thermal::RZ09_0528
                .presets
                .iter()
                .map(|(preset, _)| PerformancePreset(*preset as i32))
                .collect(),
            fan_modes: [FanMode::AUTOMATIC, FanMode::FIXED, FanMode::MANUAL_CURVE]
                .into_iter()
                .chain(fans::RZ09_0528.maximum_mode.then_some(FanMode::MAXIMUM))
                .collect(),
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
            reports_performance_with_manual_fans: !matches!(
                thermal::RZ09_0528.readback,
                Readback::Linked
            ),
            supports_manual_fans_on_limited_power: fans::RZ09_0528.on_limited_power,
            supports_battery_saver_fan_stop: false,
        }
    }
}

/// Managed's complete `DeviceCapabilities` record, as its v94 status codec
/// writes it. A reader takes the sets in any order. The recorded vector has
/// them in numeric order and is compared as written, so they keep that order.
#[must_use]
pub fn capability_record() -> Json {
    let profile = Capabilities::rz09_0528();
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
        (
            "performancePresets",
            set(profile.performance_presets, |value| value.0),
        ),
        ("fanModes", set(profile.fan_modes, |value| value.0)),
        (
            "lightingEffects",
            set(profile.lighting_effects, |value| value.0),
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
        (
            "supportsBatterySaverFanStop",
            flag(profile.supports_battery_saver_fan_stop),
        ),
        // The firmware and host transport were reviewed. No attended Fan Stop
        // trial ran on this model.
        ("hasFanStopTrialEvidence", flag(false)),
        ("hasFanStopSourceEvidence", flag(true)),
        ("supportsFanStop", flag(false)),
        (
            "reportsPerformanceWithManualFans",
            flag(profile.reports_performance_with_manual_fans),
        ),
        (
            "supportsManualFansOnLimitedPower",
            flag(profile.supports_manual_fans_on_limited_power),
        ),
        (
            "supportsOrdinaryThermalControlOnUnclassifiedExternalPower",
            flag(true),
        ),
        ("supportsKeyboardBrightness", flag(true)),
        (
            "supportsVaporChamberLighting",
            flag(profile.supports_vapor_chamber_lighting),
        ),
        (
            "supportsTouchpadStatusIndicator",
            flag(profile.supports_touchpad_status_indicator),
        ),
        (
            "supportsBreathingColorSelection",
            flag(profile.supports_breathing_color_selection),
        ),
        (
            "supportedBreathingColorModes",
            optional(profile.supported_breathing_color_modes, |modes| {
                set(modes, |mode| mode.0)
            }),
        ),
        ("supportsUniformLightingFrames", flag(false)),
        (
            "supportsWaveDirectionSelection",
            flag(profile.supports_wave_direction_selection),
        ),
        ("supportsPlaybackMuteIndicator", flag(false)),
        (
            "fanSpeedRange",
            optional(profile.fan_speed_range, |range| {
                object([
                    ("minimumRpm", Json::int(range.minimum_rpm.into())),
                    ("maximumRpm", Json::int(range.maximum_rpm.into())),
                    ("stepRpm", Json::int(range.step_rpm.into())),
                    ("isWellFormed", flag(range.is_well_formed())),
                ])
            }),
        ),
        // One range serves every preset, so nothing is listed per preset.
        ("fanSpeedRangesByPerformancePreset", empty()),
        ("observedFanSpeedRangesByPerformancePreset", empty()),
        (
            "customPerformance",
            optional(profile.custom_performance, |custom| {
                object([
                    (
                        "allowedCombinations",
                        array(custom.allowed_combinations, |(cpu, gpu)| {
                            object([
                                ("cpu", Json::int(cpu.0.into())),
                                ("gpu", Json::int(gpu.0.into())),
                                ("isWellFormed", flag(true)),
                            ])
                        }),
                    ),
                    ("supportsMaximumFans", flag(custom.supports_maximum_fans)),
                    ("isWellFormed", flag(true)),
                ])
            }),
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
        (
            "writableSpecialKeySlots",
            Json::int(Slot::ALL.iter().map(|slot| i64::from(slot.flag())).sum()),
        ),
        (
            "lampArrayLightingAccess",
            optional(
                lamp_array_model("RZ09-0528").then_some(OBSERVED_ONLY),
                Json::int,
            ),
        ),
        (
            "thxAudio",
            object([
                ("access", Json::int(READ_WRITE)),
                ("productId", Json::string(THX_PRODUCT)),
            ]),
        ),
        (
            "keyboardLightingLayoutId",
            optional(profile.keyboard_lighting_layout_id, Json::string),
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
                    ("source", Json::int(observed.source as i64)),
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
        (
            "logoLightingModes",
            set(LogoLightingMode::ALL, |mode| mode.0),
        ),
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

fn set<T>(values: impl IntoIterator<Item = T>, value: impl Fn(T) -> i32) -> Json {
    array(values, |item| Json::int(value(item).into()))
}

fn optional<T>(value: Option<T>, json: impl FnOnce(T) -> Json) -> Json {
    value.map_or(Json::Null, json)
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
