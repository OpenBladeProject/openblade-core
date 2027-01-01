//! The exact-model contract tables against the facts the managed classes
//! produce.
//!
//! `WindowsNativeModelContractVectorTests` records one row per admitted model.
//! `expected` rebuilds the complete row from the native table, so a recorded
//! fact without a native counterpart fails here as well as a wrong one.
use openblade_domain::{
    default_fn_layer::catalog,
    fan_recipe::FanIntent,
    model::{
        ALL, Basis, ControlCollection, ModelContract,
        fans::{Range, Ranges, STEP_RPM},
        features::{
            CpuPowerLimit, CpuVoltageOffset, GpuOffsets, GpuTuning, HyperBoost, LaptopControl,
            REFUSED_SKU_INDEX, ThxStack,
        },
        find,
        lighting::{
            BreathingColors, BreathingMode, Effect, EffectRequest, FrameSelection, Keyboard,
            Setter, WaveDirection,
        },
        maximum_fans::Request,
        power::{
            BytePlan, Charging, FullChargeReading, LocalDimming, MAXIMUM_FANS,
            TEMPORARY_FULL_CHARGE, TemporaryFullCharge,
        },
        served::{Area, NATIVE_SERVED, serves, serves_any},
        thermal::{Mode, PowerSource, Preset, Readback, Reading},
        wire::Acknowledgement,
    },
    thermal_mutation::{self, Destination},
    thermal_observation::{ReadCustomLevels, StoredCustomLevel},
};
use openblade_protocol::{RazerReport, battery, custom_performance, fan, lighting, thermal_preset};
use openblade_types::{CustomPerformanceComponent, InstalledThermalPreset};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

const ROWS: &str =
    include_str!("../../../../tools/openblade-windows-host/tests/data/native-model-contracts.json");
/// Every power source, with the recorded managed name.
const SOURCES: [(PowerSource, &str); 4] = [
    (PowerSource::PluggedIn, "PluggedIn"),
    (PowerSource::UsbC, "UsbC"),
    (PowerSource::UnclassifiedExternal, "ExternalUnknown"),
    (PowerSource::Battery, "Battery"),
];
/// Every effect request, with its recorded name.
const REQUESTS: [(EffectRequest, &str); 17] = [
    (EffectRequest::Off, "Off"),
    (EffectRequest::Static, "Static"),
    (EffectRequest::Spectrum, "Spectrum"),
    (
        EffectRequest::Breathing(BreathingMode::Random),
        "Breathing/Random",
    ),
    (
        EffectRequest::Breathing(BreathingMode::Single),
        "Breathing/Single",
    ),
    (
        EffectRequest::Breathing(BreathingMode::Dual),
        "Breathing/Dual",
    ),
    (EffectRequest::Reactive, "Reactive"),
    (EffectRequest::Tidal, "Tidal"),
    (EffectRequest::Starlight, "Starlight"),
    (
        EffectRequest::Wave(WaveDirection::Leftward),
        "Wave/Leftward",
    ),
    (
        EffectRequest::Wave(WaveDirection::Rightward),
        "Wave/Rightward",
    ),
    (EffectRequest::Wheel, "Wheel"),
    (EffectRequest::Ripple, "Ripple"),
    (EffectRequest::AmbientAwareness, "AmbientAwareness"),
    (EffectRequest::AudioMeter, "AudioMeter"),
    (EffectRequest::Fire, "Fire"),
    (EffectRequest::Sequence, "Sequence"),
];
/// Every preset, in managed order.
const EVERY_PRESET: [Preset; 10] = [
    Preset::Silent,
    Preset::Balanced,
    Preset::Performance,
    Preset::BatterySaver,
    Preset::BatteryBalanced,
    Preset::Custom,
    Preset::Turbo,
    Preset::MaximumPower,
    Preset::Gaming,
    Preset::Creator,
];
const AREAS: [Area; 10] = [
    Area::Performance,
    Area::Fans,
    Area::HyperBoost,
    Area::ChargeLimit,
    Area::TemporaryFullCharge,
    Area::Lighting,
    Area::LaptopControls,
    Area::GpuClocks,
    Area::FanStop,
    Area::LocalDimming,
];

/// Members the tables leave out: only the two validated models have them, and
/// the native Service and Session Agent keep them in their own reviewed
/// records. The values are pinned, so a change cannot pass unseen.
fn kept_elsewhere(row: &ModelContract) -> Vec<(&'static str, Value)> {
    match row.model {
        "RZ09-0581" => vec![
            ("supportsPlaybackMuteIndicator", json!(true)),
            ("specialKeyBindingsAccess", json!("ReadWrite")),
            ("writableSpecialKeySlots", json!("All")),
            (
                "supportedLightingRefreshRates",
                json!(["SixtyHz", "ThirtyHz"]),
            ),
        ],
        "RZ09-0528" => vec![
            ("specialKeyBindingsAccess", json!("ReadWrite")),
            ("writableSpecialKeySlots", json!("All")),
            ("lampArrayLightingAccess", json!("ObservedOnly")),
            ("supportedLightingRefreshRates", json!(["ThirtyHz"])),
        ],
        _ => vec![],
    }
}

fn rows() -> Vec<Value> {
    let root: Value = serde_json::from_str(ROWS).expect("rows parse");
    assert_eq!(root["schemaVersion"], 1);
    root["models"].as_array().expect("models").clone()
}

fn rz09_0581() -> &'static ModelContract {
    find("RZ09-0581", 0x02E0).expect("RZ09-0581")
}

fn text(parts: Vec<String>) -> Value {
    if parts.is_empty() {
        Value::Null
    } else {
        parts.join(" ").into()
    }
}

/// The recorder sorts every set by name.
fn set<T: std::fmt::Debug>(values: &[T]) -> Value {
    let mut names: Vec<String> = values.iter().map(|value| format!("{value:?}")).collect();
    names.sort();
    json!(names)
}

fn range(value: Range) -> String {
    format!("{}..{}/{STEP_RPM}", value.minimum, value.maximum)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// A 07/8F byte through the one decoder, in a complete reply.
fn power_flags(raw: u8) -> Option<u8> {
    let mut reply = RazerReport::create(1, 0x07, 0x8F, &[raw])
        .expect("reply")
        .encode();
    reply[0] = 2;
    battery::power_flags(&battery::temporary_query(1), &reply).ok()
}

/// The model rows and the protocol crate name the same bits.
#[test]
fn power_mode_bits_are_the_protocols() {
    assert_eq!(MAXIMUM_FANS, battery::MAXIMUM_FANS);
    assert_eq!(TEMPORARY_FULL_CHARGE, battery::TEMPORARY_FULL_CHARGE);
}

/// What a plan does over each recorded 07/8F byte. A byte the decoder rejects
/// leaves the request without a confirmed one, which refuses it.
fn by_power_mode_control(recorded: impl Fn(u8) -> bool, plan: impl Fn(u8) -> BytePlan) -> Value {
    (0x00..=0x10)
        .filter(|raw| recorded(*raw))
        .map(|raw| {
            let plan = power_flags(raw).map_or(BytePlan::Refused, &plan);
            format!("{raw:02X}={}", outcome(plan))
        })
        .collect::<Vec<_>>()
        .join(" ")
        .into()
}

fn outcome(plan: BytePlan) -> String {
    match plan {
        BytePlan::InEffect => "InEffect".to_owned(),
        BytePlan::Write(raw) => format!("{raw:02X}"),
        BytePlan::Refused => "Refused".to_owned(),
    }
}

struct Members(Map<String, Value>);

impl Members {
    fn set(&mut self, name: &str, value: impl Into<Value>) {
        assert!(self.0.insert(name.to_owned(), value.into()).is_none());
    }
    /// Capabilities omit false, null and empty members.
    fn flag(&mut self, name: &str, value: bool) {
        if value {
            self.set(name, true);
        }
    }
}

fn expected(row: &ModelContract) -> Map<String, Value> {
    let validated = row.basis == Basis::PhysicallyValidated;
    let mut members = Members(Map::new());
    members.set("model", row.model);
    members.set("productId", format!("0x{:04X}", row.product_id));
    members.set("productName", row.product_name);
    members.set("basis", format!("{:?}", row.basis));
    members.set(
        "controlUsage",
        match row.control {
            ControlCollection::Usage { page, usage } => json!(format!("{page:04X}:{usage:04X}")),
            ControlCollection::FunctionalProbe => Value::Null,
        },
    );
    if validated {
        // Managed repeats these two in both halves of a validated model.
        let mut device = device_capabilities(row);
        device.set("supportsBreathingColorSelection", true);
        device.set(
            "supportsWaveDirectionSelection",
            row.lighting.wave_direction,
        );
        members.set("capabilities", device);
        let mut capabilities = lighting_capabilities(row);
        for (name, value) in kept_elsewhere(row) {
            capabilities.set(name, value);
        }
        members.set("lightingCapabilities", capabilities.0);
        members.set(
            "lighting",
            json!({
                "brightnessQuery": hex(&[row.lighting.keyboard.brightness_storage(), 5, 0]),
                "logoQuery": row.lighting.logo_storage.map(|storage| hex(&[storage, 4, 0])),
            }),
        );
    } else {
        let mut capabilities = device_capabilities(row);
        for (name, value) in lighting_capabilities(row).0 {
            capabilities.set(&name, value);
        }
        members.set("capabilitiesEnabled", capabilities.0);
        members.set("capabilitiesDisabled", paused_capabilities(row));
        members.set("fanMetadataBounds", fan_metadata(row));
        members.set("localDimmingMiniLed", local_dimming(row));
        members.set("hyperBoostEntry", hyperboost_entry(row));
        members.set("lighting", lighting_wire(row));
    }
    thermal(row, &mut members);
    power(row, &mut members);
    members.0
}

impl From<Members> for Value {
    fn from(members: Members) -> Self {
        members.0.into()
    }
}

fn device_capabilities(row: &ModelContract) -> Members {
    let mut members = Members(Map::new());
    let presets: Vec<Preset> = row
        .thermal
        .presets
        .iter()
        .map(|(preset, _)| *preset)
        .collect();
    members.set("performancePresets", set(&presets));
    let mut modes = vec!["Automatic", "Fixed", "ManualCurve"];
    if row.fans.maximum_mode {
        modes.push("Maximum");
    }
    members.set("fanModes", modes);
    if let Some(charge) = row.power.charge_limit {
        members.set("chargeLimits", charge.limits);
        members.set("supportsBatteryProtectionOff", true);
    }
    members.flag(
        "supportsTemporaryFullCharge",
        row.power.temporary_full_charge != TemporaryFullCharge::NotEstablished,
    );
    members.flag(
        "supportsDirectManualFanTransitions",
        row.fans.direct_transitions,
    );
    members.flag(
        "supportsManualFansOnLimitedPower",
        row.fans.on_limited_power,
    );
    // Every admitted model controls thermals on an unclassified external source.
    members.set(
        "supportsOrdinaryThermalControlOnUnclassifiedExternalPower",
        true,
    );
    members.flag(
        "reportsPerformanceWithManualFans",
        row.thermal.readback != Readback::Linked,
    );
    match row.fans.ranges {
        Ranges::Static(value) => members.set("fanSpeedRange", range(value)),
        Ranges::PerPreset(ranges) | Ranges::Metadata(ranges) => {
            let balanced = row.fans.range(Preset::Balanced).expect("Balanced range");
            members.set("fanSpeedRange", range(balanced));
            let by_preset: Map<String, Value> = ranges
                .iter()
                .map(|(preset, value)| (format!("{preset:?}"), range(*value).into()))
                .collect();
            assert_eq!(
                by_preset.len(),
                ranges.len(),
                "{} repeats a preset",
                row.model
            );
            members.set("fanSpeedRangesByPerformancePreset", by_preset);
        }
    }
    if let Some(custom) = row.thermal.custom {
        let mut pairs: Vec<String> = custom
            .writable
            .iter()
            .map(|(cpu, gpu)| format!("{cpu:?}/{gpu:?}"))
            .collect();
        pairs.sort();
        let mut value = Members(Map::new());
        value.set("allowedCombinations", pairs);
        value.flag("supportsMaximumFans", custom.maximum_fans);
        members.set("customPerformance", value);
    }
    if row.features.gpu_mode_readout {
        members.set("gpuModeAccess", "ReadOnly");
    }
    if let Some((name, value)) = cpu_power_limit(row) {
        members.set(name, value);
    }
    match row.features.cpu_voltage_offset {
        CpuVoltageOffset::NotEstablished => {}
        CpuVoltageOffset::ObservedOnly => {
            members.set("cpuVoltageOptimizer", voltage("ObservedOnly"))
        }
        CpuVoltageOffset::ReadWrite => members.set("cpuVoltageOptimizer", voltage("ReadWrite")),
    }
    match row.features.gpu_tuning {
        GpuTuning::NotEstablished => {}
        GpuTuning::ObservedOnlyFirmwareGaming => {
            members.set("firmwareGamingGpuOverclockAccess", "ObservedOnly");
        }
        GpuTuning::ReadWrite { core, memory } => {
            let offsets = |value: GpuOffsets| {
                let step = value.step.map_or("-".to_owned(), |step| step.to_string());
                format!("{}..{}/{step}", value.minimum, value.maximum)
            };
            members.set(
                "gpuOverclock",
                json!({
                    "coreOffsetMegahertz": offsets(core),
                    "memoryOffsetMegahertz": offsets(memory),
                    "access": "ReadWrite",
                    "supportsEnableDisable": true,
                }),
            );
        }
    }
    // The mini-LED panel decides `ClearOnMiniLed`, so the static record omits it.
    if row.power.local_dimming == LocalDimming::ObservedOnly {
        members.set("localDimming", json!({ "access": "ObservedOnly" }));
    }
    match row.features.hyperboost {
        HyperBoost::NotEstablished => {}
        HyperBoost::ObservedOnly => members.set("hyperBoostAccess", "ObservedOnly"),
        HyperBoost::ReadWrite(entry) => {
            members.set("hyperBoostAccess", "ReadWrite");
            members.set("hyperBoostWithoutCoolingPadAccess", "ReadWrite");
            let access = |preset| {
                if entry.base_presets.contains(&preset) {
                    "ReadWrite"
                } else {
                    "ObservedOnly"
                }
            };
            let mut modes = Members(Map::new());
            modes.set("silent", access(Preset::Silent));
            modes.set("balanced", access(Preset::Balanced));
            modes.set("performance", access(Preset::Performance));
            modes.set("custom", access(Preset::Custom));
            if row
                .thermal
                .selector(Preset::Turbo, PowerSource::PluggedIn)
                .is_some()
            {
                modes.set("turbo", access(Preset::Turbo));
            }
            if let Some(preset) = entry.pad_entry_preset {
                modes.set("coolingPadEntryBaseMode", format!("{preset:?}"));
            }
            members.set("hyperBoostBaseModes", modes);
        }
    }
    if let Some(stack) = row.features.thx {
        members.set("thxAudio", thx(stack));
    }
    if !row.features.one_shot.is_empty() {
        members.set("oneShotLaptopControls", set(row.features.one_shot));
    }
    if !row.features.host_managed.is_empty() {
        members.set("hostManagedLaptopControls", set(row.features.host_managed));
    }
    if row.model == "RZ09-0528" {
        // Managed's observed firmware preset per source, published for display.
        members.set(
            "observedPowerSourceBehaviors",
            json!([
                { "source": "Battery", "selectedPerformance": "BatterySaver", "selectedFans": "Automatic" },
                { "source": "UsbC", "selectedPerformance": "Balanced", "selectedFans": "Automatic",
                    "inadequatePowerWarningVisible": true },
            ]),
        );
    }
    members
}

fn cpu_power_limit(row: &ModelContract) -> Option<(&'static str, Value)> {
    let intel = |ranges_known| {
        let mut value = Members(Map::new());
        if ranges_known {
            value.set("longTermPowerMilliwatts", "1000..190000/125");
            value.set("shortTermPowerMilliwatts", "1000..200000/125");
            value.set(
                "timeWindowSeconds",
                json!([
                    1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 32, 40, 48, 56, 64, 80, 96,
                    112, 128
                ]),
            );
            value.set("rangesKnown", true);
        }
        value.set("defaultLongTermPowerMilliwatts", 120_000);
        value.set("defaultShortTermPowerMilliwatts", 160_000);
        value.set("defaultTimeWindowSeconds", 56);
        value.set("access", "ObservedOnly");
        value.set("supportsShortTermPowerEnableDisable", true);
        value.into()
    };
    match row.features.cpu_power_limit {
        CpuPowerLimit::NotEstablished => None,
        CpuPowerLimit::ObservedOnlyAmd => Some((
            "cpuPowerLimit",
            json!({ "watts": "45..95/1", "access": "ObservedOnly" }),
        )),
        CpuPowerLimit::ObservedOnlyIntel { ranges_known } => {
            Some(("intelCpuPowerLimit", intel(ranges_known)))
        }
    }
}

fn voltage(access: &str) -> Value {
    json!({ "value": "-30..-1/1", "access": access, "supportsEnableDisable": true })
}

fn thx(stack: ThxStack) -> Value {
    let product = match stack {
        ThxStack::Rznb11 => "rznb11",
        ThxStack::Rznb12 => "rznb12",
    };
    json!({ "access": "ReadWrite", "productId": product })
}

/// Managed `SupportsIndependentLighting`: brightness and logo stay apart from
/// the keyboard effect.
fn independent(keyboard: Keyboard) -> bool {
    matches!(
        keyboard,
        Keyboard::BrightnessOnly
            | Keyboard::WithoutEffectReadback
            | Keyboard::McuStandardSetter
            | Keyboard::McuExtendedSetter
    )
}

fn lighting_capabilities(row: &ModelContract) -> Members {
    let lighting = &row.lighting;
    let validated = row.basis == Basis::PhysicallyValidated;
    let mut members = Members(Map::new());
    if !lighting.effects.is_empty() {
        members.set("lightingEffects", set(lighting.effects));
    }
    members.set("supportsKeyboardBrightness", true);
    members.flag("supportsWaveDirectionSelection", lighting.wave_direction);
    if validated {
        assert_eq!(lighting.breathing, BreathingColors::All);
        assert_eq!(lighting.frame, None);
        members.set("supportsBreathingColorSelection", true);
        members.set("keyboardLightingLayoutId", lighting.layout.expect("layout"));
        members.set(
            "logoLightingModes",
            ["Breathing", "Off", "Static"].as_slice(),
        );
        return members;
    }
    let colors: &[&str] = match lighting.breathing {
        BreathingColors::Random => &["Random"],
        BreathingColors::RandomOrSingle => &["Random", "Single"],
        BreathingColors::All => &["Dual", "Random", "Single"],
    };
    members.set("supportedBreathingColorModes", colors);
    members.flag("supportsUniformLightingFrames", lighting.frame.is_some());
    members.flag(
        "supportsIndependentLightingControls",
        independent(lighting.keyboard),
    );
    members.flag(
        "keyboardEffectReadbackUnavailable",
        lighting.keyboard == Keyboard::WithoutEffectReadback,
    );
    members.flag(
        "supportsVaporChamberLighting",
        lighting.vapor_chamber_and_touchpad,
    );
    members.flag(
        "supportsTouchpadStatusIndicator",
        lighting.vapor_chamber_and_touchpad,
    );
    if lighting.vapor_chamber_and_touchpad {
        members.set(
            "observedLightingZones",
            ["Touchpad", "UnderGlass"].as_slice(),
        );
    }
    if let Some(layout) = lighting.layout {
        members.set("keyboardLightingLayoutId", layout);
    }
    members.set("observedLightingEffects", set(lighting.observed_effects));
    if lighting.logo_storage.is_some() {
        members.set(
            "logoLightingModes",
            ["Breathing", "Off", "Static"].as_slice(),
        );
    }
    members
}

/// What managed still publishes while a source-reviewed model's controls are
/// paused: the observed facts, with every writable access reduced.
fn paused_capabilities(row: &ModelContract) -> Members {
    let mut members = Members(Map::new());
    let lighting = &row.lighting;
    members.flag(
        "supportsIndependentLightingControls",
        independent(lighting.keyboard),
    );
    members.flag("supportsWaveDirectionSelection", lighting.wave_direction);
    members.set("observedLightingEffects", set(lighting.observed_effects));
    if lighting.vapor_chamber_and_touchpad {
        members.set(
            "observedLightingZones",
            ["Touchpad", "UnderGlass"].as_slice(),
        );
    }
    if row.features.gpu_mode_readout {
        members.set("gpuModeAccess", "ReadOnly");
    }
    if let Some((name, value)) = cpu_power_limit(row) {
        members.set(name, value);
    }
    if row.features.cpu_voltage_offset != CpuVoltageOffset::NotEstablished {
        members.set("cpuVoltageOptimizer", voltage("ObservedOnly"));
    }
    if row.features.gpu_tuning == GpuTuning::ObservedOnlyFirmwareGaming {
        members.set("firmwareGamingGpuOverclockAccess", "ObservedOnly");
    }
    if row.features.hyperboost != HyperBoost::NotEstablished {
        members.set("hyperBoostAccess", "ObservedOnly");
    }
    if row.power.local_dimming == LocalDimming::ObservedOnly {
        members.set("localDimming", json!({ "access": "ObservedOnly" }));
    }
    // THX runs through the current user's audio stack, not the paused device.
    if let Some(stack) = row.features.thx {
        members.set("thxAudio", thx(stack));
    }
    members
}

fn thermal(row: &ModelContract, members: &mut Members) {
    let thermal = &row.thermal;
    members.set(
        "transactionIds",
        format!("1..{}", row.wire.last_transaction),
    );
    for (source, name) in SOURCES {
        let selectors = thermal
            .presets
            .iter()
            .filter_map(|(preset, _)| {
                let selector = thermal.selector(*preset, source)?;
                Some(format!("{preset:?}={selector}"))
            })
            .collect();
        members.set(&format!("presetSelectors{name}"), text(selectors));
        let mut decoded = Vec::new();
        for selector in 0..=8 {
            for manual in 0..=2 {
                let channel = [selector, manual];
                if let Some(reading) = thermal.decode(channel, channel, source) {
                    let mode = match reading.mode {
                        Mode::Preset(preset) => format!("{preset:?}"),
                        Mode::HyperBoost => "HyperBoost".to_owned(),
                        Mode::Unreported => "Unreported".to_owned(),
                    };
                    let fans = match (reading.manual_fans, thermal.readback) {
                        (false, _) => "Automatic",
                        (true, Readback::Linked) => "Maximum",
                        (true, _) => "Fixed",
                    };
                    decoded.push(format!("{selector}/{manual}={mode}/{fans}"));
                }
            }
        }
        members.set(&format!("decode{name}"), text(decoded));
        for (mode, curve) in [("Fixed", false), ("ManualCurve", true)] {
            let admitted = thermal
                .presets
                .iter()
                .filter(|(preset, _)| row.admits_manual_fans(*preset, source, curve, Some(0)))
                .map(|(preset, _)| {
                    let range = row.fans.range(*preset).expect("manual range");
                    let target = if curve { range.maximum } else { range.minimum };
                    let selector = thermal.fan_selector(*preset, source);
                    let selector = selector.expect("manual selector");
                    format!("{preset:?}={selector}@{target}")
                })
                .collect();
            members.set(&format!("fans{mode}{name}"), text(admitted));
        }
        // Every preset the model can be in, offered or not.
        let automatic = EVERY_PRESET
            .iter()
            .filter_map(|preset| {
                let selector = thermal.fan_selector(*preset, source)?;
                Some(format!("{preset:?}={selector}"))
            })
            .collect();
        members.set(&format!("fansAutomatic{name}"), text(automatic));
    }
    members.set("fansByPowerModeControl", fans_by_power_mode_control(row));
    members.set("maximumFans", maximum_fans(row));
    let refused = [([0, 0], [5, 0]), ([0, 0], [0, 1])].map(|(first, second)| {
        thermal
            .decode(first, second, PowerSource::PluggedIn)
            .map_or("Rejected", |_| "Accepted")
    });
    members.set("decodeSelectorDisagreement", refused.join(" "));
    let readable = thermal
        .custom
        .iter()
        .flat_map(|custom| custom.readable)
        .map(|(cpu, gpu)| format!("{}/{}", *cpu as u8, *gpu as u8))
        .collect();
    members.set("readableCustomLevels", text(readable));
    let unoffered = (0..=5)
        .flat_map(|cpu| (0..=5).map(move |gpu| (cpu, gpu)))
        .filter(|(cpu, gpu)| {
            thermal
                .custom
                .is_some_and(|custom| custom.reads_unoffered(*cpu, *gpu))
        })
        .map(|(cpu, gpu)| format!("{cpu}/{gpu}"))
        .collect();
    members.set("unofferedCustomLevels", text(unoffered));
    let queries = row.wire.query_profiles;
    members.set(
        "queryProfiles",
        json!({
            "selector": queries.selector,
            "selectorEchoRequired": queries.selector_echo,
            "customLevel": queries.custom_level,
            "fanTarget": queries.fan_target,
            "fanMetadata": queries.fan_metadata,
        }),
    );
    let acknowledgements = row.wire.acknowledgements;
    let rule = |value: Option<Acknowledgement>| value.map(|value| format!("{value:?}"));
    members.set(
        "acknowledgement",
        json!({
            "selector": rule(Some(acknowledgements.selector)),
            "customLevel": rule(acknowledgements.custom_level),
            "maximumFans": rule(acknowledgements.maximum_fans),
            "fanTarget": rule(Some(acknowledgements.fan_target)),
            "chargeLimit": rule(acknowledgements.charge_limit),
            "temporaryFullCharge": rule(acknowledgements.temporary_full_charge),
            "startupAnimation": rule(acknowledgements.startup_animation),
        }),
    );
    // A setter's rule exists exactly when the model has the setter.
    assert_eq!(
        acknowledgements.custom_level.is_some(),
        thermal.custom.is_some()
    );
    assert_eq!(
        acknowledgements.maximum_fans.is_some(),
        thermal.custom.is_some_and(|custom| custom.maximum_fans)
    );
    assert_eq!(
        acknowledgements.charge_limit.is_some(),
        row.power.charge_limit.is_some()
    );
    assert_eq!(
        acknowledgements.temporary_full_charge.is_some(),
        row.power.temporary_full_charge != TemporaryFullCharge::NotEstablished
    );
    assert_eq!(
        acknowledgements.startup_animation.is_some(),
        row.features
            .one_shot
            .contains(&LaptopControl::StartupAnimation)
    );
    assert_eq!(
        queries.fan_metadata.is_some(),
        matches!(row.fans.ranges, Ranges::Metadata(_))
    );
}

/// The presets that take one manual fan mode on every source.
fn manual_entries(row: &ModelContract, curve: bool, flags: Option<u8>) -> Vec<bool> {
    row.thermal
        .presets
        .iter()
        .flat_map(|(preset, _)| {
            SOURCES.map(|(source, _)| row.admits_manual_fans(*preset, source, curve, flags))
        })
        .collect()
}

fn fans_by_power_mode_control(row: &ModelContract) -> String {
    // An Automatic fan write takes no 07/8F byte.
    let mut outcomes = vec![
        "Automatic/02=Same".to_owned(),
        "Automatic/04=Same".to_owned(),
    ];
    for (mode, curve) in [("Fixed", false), ("ManualCurve", true)] {
        let usual = manual_entries(row, curve, Some(0));
        for raw in [0x02, 0x04, 0x10] {
            let entries = manual_entries(row, curve, power_flags(raw));
            let outcome = if entries == usual {
                "Same"
            } else {
                assert!(!entries.contains(&true), "{} {raw:02X}", row.model);
                "Refused"
            };
            outcomes.push(format!("{mode}/{raw:02X}={outcome}"));
        }
    }
    outcomes.join(" ")
}

fn maximum_fans(row: &ModelContract) -> Value {
    // An unconfirmed state or byte leaves nothing to plan over.
    let plan = |request, [mode, fan]: [u8; 2], flags: Option<u8>, source| {
        row.thermal
            .decode([mode, fan], [mode, fan], source)
            .zip(flags)
            .map_or(BytePlan::Refused, |(current, flags)| {
                row.plan_maximum_fans(request, current, flags, source)
            })
    };
    let supported = row.thermal.custom.is_some_and(|custom| custom.maximum_fans);
    // What the recorder asks for: the battery preset, where the model has one.
    let battery_target = [Preset::BatteryBalanced, Preset::Silent]
        .into_iter()
        .find(|preset| row.thermal.presets.iter().any(|(own, _)| own == preset))
        .unwrap_or(Preset::Silent);
    let request = |name, source| match name {
        "on" => Request::On,
        "off" => Request::Off,
        _ if source == PowerSource::Battery => Request::BeforePreset(battery_target),
        _ => Request::BeforePreset(Preset::Silent),
    };
    let mut outcomes = Members(Map::new());
    for name in ["on", "off", "leave"] {
        for (source, source_name) in SOURCES {
            let over = by_power_mode_control(
                |_| true,
                |flags| plan(request(name, source), [4, 0], Some(flags), source),
            );
            outcomes.set(&format!("{name}/{source_name}"), over);
        }
        for state in [[4, 1], [0, 0], [0, 1], [5, 0], [5, 1], [7, 0], [7, 1]] {
            let mut plans = Vec::new();
            for (source, source_name) in SOURCES {
                for raw in [0x00, 0x02, 0x06] {
                    let plan = plan(request(name, source), state, power_flags(raw), source);
                    assert!(supported || plan == BytePlan::Refused, "{}", row.model);
                    plans.push(format!("{source_name}/{raw:02X}={}", outcome(plan)));
                }
            }
            outcomes.set(&format!("{name}/{}/{}", state[0], state[1]), text(plans));
        }
    }
    if supported {
        outcomes.into()
    } else {
        Value::Null
    }
}

fn fan_metadata(row: &ModelContract) -> Value {
    let Ranges::Metadata(_) = row.fans.ranges else {
        for reply in [[0; 12], [0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 255, 0]] {
            assert_eq!(row.fans.bounded_range(Preset::Balanced, &reply), None);
        }
        return Value::Null;
    };
    let reviewed = row.fans.range(Preset::Balanced).expect("Balanced range");
    let low = (reviewed.minimum / STEP_RPM) as u8;
    let high = (reviewed.maximum / STEP_RPM) as u8;
    let cases = [
        [0, low, low, high],
        [0, 1, 1, 255],
        [0, low + 2, low + 3, high - 1],
        [0, low, high + 1, high + 1],
        [1, low, low, high],
        [0, 0, low, high],
        [0, low + 1, low, high],
        [0, low, high, high - 1],
        [0, 1, 1, low - 1],
        [0, high + 1, high + 1, high + 2],
    ];
    json!(cases.map(|[header, minimum, default, maximum]| {
        let reply = [header, 0, 0, 0, 0, 0, minimum, 0, default, 0, maximum, 0];
        let result = row
            .fans
            .bounded_range(Preset::Balanced, &reply)
            .map_or("Rejected".to_owned(), range);
        format!("{header}/{minimum}/{default}/{maximum}={result}")
    }))
}

fn power(row: &ModelContract, members: &mut Members) {
    let validated = row.basis == Basis::PhysicallyValidated;
    members.set("chargeLimit", charge_limit(row));
    let mut outcomes = Members(Map::new());
    if row.power.temporary_full_charge != TemporaryFullCharge::NotEstablished {
        for (on, requested) in [(true, "on"), (false, "off")] {
            for (charging, name) in [(Charging::Limited(70), "C6"), (Charging::Unlimited, "50")] {
                for (source, source_name) in SOURCES {
                    let recorded = !validated
                        || charging != Charging::Unlimited
                            && !(on && source == PowerSource::Battery);
                    if !recorded {
                        continue;
                    }
                    let outcome = by_power_mode_control(
                        |raw| {
                            if validated {
                                (raw & 4 != 0) != on
                            } else {
                                // The Service refuses this cancel, not the port.
                                on || charging != Charging::Unlimited || raw != 0x04
                            }
                        },
                        |flags| {
                            row.power
                                .plan_temporary_full_charge(on, charging, flags, source)
                        },
                    );
                    outcomes.set(&format!("{requested}/{name}/{source_name}"), outcome);
                }
            }
        }
    }
    members.set(
        "temporaryFullCharge",
        if outcomes.0.is_empty() {
            Value::Null
        } else {
            outcomes.into()
        },
    );
}

/// What a writer knows of temporary full charge after the reply `raw`.
fn full_charge(row: &ModelContract, raw: u8, last_seen_active: bool) -> FullChargeReading {
    if row.power.temporary_full_charge == TemporaryFullCharge::NotEstablished {
        return FullChargeReading::NotEstablished;
    }
    match power_flags(raw) {
        Some(flags) if flags & TEMPORARY_FULL_CHARGE != 0 => FullChargeReading::Active,
        Some(_) => FullChargeReading::Inactive,
        None => FullChargeReading::Unreadable { last_seen_active },
    }
}

fn charge_limit(row: &ModelContract) -> Value {
    let validated = row.basis == Basis::PhysicallyValidated;
    let temporary = row.power.temporary_full_charge;
    let Some(charge) = row.power.charge_limit else {
        return Value::Null;
    };
    let plan = |request, current, raw| {
        row.power
            .plan_charge_limit(request, current, full_charge(row, raw, false))
    };
    let by_flags = |request| {
        (0x00..=0x10)
            // The Service refuses the other bytes before the validated port.
            .filter(|raw| !validated || raw & 0x14 == 0)
            .map(|raw| format!("{raw:02X}={}", outcome(plan(request, 0xC6, raw))))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let writes = charge
        .limits
        .iter()
        .map(|limit| {
            let current = if *limit == 70 { 0xCB } else { 0xC6 };
            let request = charge.request(*limit).expect("admitted limit");
            format!("{limit}={}", outcome(plan(request, current, 0)))
        })
        .collect();
    let reads = [
        0x00, 0x46, 0x50, 0xB1, 0xB2, 0xB3, 0xC6, 0xD0, 0xD1, 0xD5, 0xE3, 0xE4, 0xE5,
    ]
    .map(|raw| {
        let state = match charge.decode(raw) {
            None => "Rejected".to_owned(),
            Some(Charging::Unlimited) => "Off".to_owned(),
            Some(Charging::Limited(percent)) => percent.to_string(),
        };
        format!("{raw:02X}={state}")
    });
    let repeated = [
        (Charging::Limited(70), 0xC6, 0x00),
        (Charging::Unlimited, 0x50, 0x00),
        (Charging::Limited(70), 0xC6, 0x04),
    ]
    .map(|(request, current, raw)| outcome(plan(request, current, raw)))
    .join(" ");
    let unreadable = [(0x00, false), (0x04, true)].map(|(last, last_seen_active)| {
        let plan = row.power.plan_charge_limit(
            Charging::Limited(60),
            0xC6,
            full_charge(row, 0x10, last_seen_active),
        );
        format!("{last:02X}={}", outcome(plan))
    });
    json!({
        "writes": text(writes),
        "disable": outcome(plan(Charging::Unlimited, 0xC6, 0)),
        "reads": reads.join(" "),
        "independentOfTemporaryFullCharge": temporary == TemporaryFullCharge::Independent,
        "repeated": (!validated).then_some(repeated),
        "limitByPowerModeControl": by_flags(Charging::Limited(60)),
        "disableByPowerModeControl": by_flags(Charging::Unlimited),
        "limitAfterUnreadable": (!validated).then(|| unreadable.join(" ")),
    })
}

fn local_dimming(row: &ModelContract) -> Value {
    match row.power.local_dimming {
        LocalDimming::NotEstablished => json!({ "enabled": null, "paused": null }),
        LocalDimming::ObservedOnly => json!({
            "enabled": { "access": "ObservedOnly" },
            "paused": { "access": "ObservedOnly" },
        }),
        LocalDimming::ClearOnMiniLed => json!({
            "enabled": { "access": "ReadOnly", "supportsClear": true },
            "paused": { "access": "ReadOnly" },
        }),
    }
}

fn hyperboost_entry(row: &ModelContract) -> Value {
    let HyperBoost::ReadWrite(entry) = row.features.hyperboost else {
        return Value::Null;
    };
    let version = entry.minimum_mcu.expect("source-reviewed minimum");
    let refused: String = ('0'..='9')
        .chain('A'..='Z')
        .filter(|character| {
            let sku = format!("{}{character}", "_".repeat(REFUSED_SKU_INDEX));
            !entry.sku_admits(Some(&sku))
        })
        .collect();
    assert_eq!(entry.sku_admits(None), entry.sku_admits(Some("RZ09-0483")));
    json!({
        "minimumMcuVersion": version.map(|part| part.to_string()).join("."),
        "refusedSkuCharacters": format!("{REFUSED_SKU_INDEX}:{refused}"),
        "unreadableSkuAdmitted": entry.sku_admits(None),
    })
}

fn lighting_wire(row: &ModelContract) -> Value {
    let lighting = &row.lighting;
    let mut setters = Members(Map::new());
    for (request, name) in REQUESTS {
        let setter = lighting.setter(request);
        if !lighting.effects.contains(&request.effect()) {
            assert_eq!(setter, None, "{} {name}", row.model);
            continue;
        }
        setters.set(
            name,
            match setter {
                None => "Refused",
                Some(Setter::Extended) => "0F02",
                Some(Setter::Standard) => "030A",
                Some(Setter::Frame) => "030B 030A",
                Some(Setter::HostFrames) => "HostFrames",
            },
        );
    }
    assert_eq!(
        lighting.wave_direction,
        lighting.effects.contains(&Effect::Wave)
    );
    let effect_query = match lighting.keyboard {
        Keyboard::SavedBank {
            effect_query_length,
        } => {
            let mut arguments = vec![1, 5];
            arguments.resize(usize::from(effect_query_length), 0);
            Some(hex(&arguments))
        }
        Keyboard::SingleZone => Some(hex(&[1, 5, 0])),
        Keyboard::McuStandardSetter | Keyboard::McuExtendedSetter => {
            Some(hex(&[0, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]))
        }
        Keyboard::Validated | Keyboard::BrightnessOnly | Keyboard::WithoutEffectReadback => None,
    };
    let zone = |id| {
        lighting
            .vapor_chamber_and_touchpad
            .then(|| hex(&[0, id, 0]))
    };
    let frame = lighting.frame.map(|frame| {
        let fixed = if frame.fixed_transaction { "/FF" } else { "" };
        let mut lines = vec![format!(
            "030B:{}x{}/{}{fixed}",
            frame.rows, frame.columns, frame.row_length
        )];
        match frame.selection {
            FrameSelection::Standard => lines.push("030A[0500]".to_owned()),
            FrameSelection::Extended => {
                lines.push("0F02[000508]".to_owned());
                if lighting.vapor_chamber_and_touchpad {
                    lines.push("0F02[002608]".to_owned());
                }
            }
        }
        lines
    });
    json!({
        "brightnessQuery": hex(&[lighting.keyboard.brightness_storage(), 5, 0]),
        "effectQuery": effect_query,
        "standardEffectQuery": (lighting.keyboard == Keyboard::SingleZone).then(|| hex(&[0; 5])),
        "logoQuery": lighting.logo_storage.map(|storage| hex(&[storage, 4, 0])),
        "vaporChamberQuery": zone(38),
        "touchpadIndicatorQuery": zone(1),
        "effectSetters": setters.0,
        "frame": frame,
    })
}

/// A recorded row without its Fan Stop facts, and those facts. The contracts
/// exist with the `fan-stop` feature only, and
/// `every_fan_stop_fact_is_managed_s` checks them there.
fn split_fan_stop(mut row: Value) -> (Map<String, Value>, [Value; 3]) {
    let row = row.as_object_mut().expect("row");
    let contracts = row.remove("fanStop").expect("fanStop");
    let capabilities = ["capabilities", "capabilitiesEnabled"]
        .into_iter()
        .find(|name| row.contains_key(*name))
        .expect("capabilities");
    let capabilities = row[capabilities].as_object_mut().expect("capabilities");
    let [source, trial] = ["hasFanStopSourceEvidence", "hasFanStopTrialEvidence"]
        .map(|name| capabilities.remove(name).unwrap_or(false.into()));
    (std::mem::take(row), [contracts, source, trial])
}

#[cfg(feature = "fan-stop")]
#[test]
fn every_fan_stop_fact_is_managed_s() {
    for (recorded, row) in rows().into_iter().zip(&ALL) {
        let (_, facts) = split_fan_stop(recorded);
        let contracts: Vec<String> = row
            .fan_stop()
            .map(|contract| {
                let (major, minor) = contract.ec_version();
                let ssid = contract
                    .board_ssid()
                    .map_or("-".to_owned(), |ssid| format!("0x{ssid:04X}"));
                format!(
                    "{};EC={major}.{minor};SSID={ssid};Validated={};Contract={}",
                    contract.firmware_identity(),
                    if contract.physically_validated() {
                        "True"
                    } else {
                        "False"
                    },
                    contract.contract_sha256().to_lowercase(),
                )
            })
            .collect();
        let source = !contracts.is_empty();
        let trial = row
            .fan_stop()
            .any(|contract| contract.physically_validated());
        let native = [json!(contracts), source.into(), trial.into()];
        assert_eq!(facts, native, "{}", row.model);
    }
}

#[test]
fn every_row_is_managed_s() {
    let recorded = rows();
    assert_eq!(recorded.len(), ALL.len());
    for (recorded, row) in recorded.into_iter().zip(&ALL) {
        let (recorded, _) = split_fan_stop(recorded);
        let expected = expected(row);
        for name in recorded.keys().chain(expected.keys()) {
            assert_eq!(
                recorded.get(name),
                expected.get(name),
                "{} {name}",
                row.model
            );
        }
    }
}

#[test]
fn the_model_sets_agree() {
    let models = |rows: Vec<(String, String)>| {
        let mut rows = rows;
        rows.sort();
        rows
    };
    let native = models(
        ALL.iter()
            .map(|row| (row.model.to_owned(), format!("0x{:04X}", row.product_id)))
            .collect(),
    );
    // The USB product is the identity. RZ09-0238 is the one number of two laptops.
    let products: BTreeSet<_> = native.iter().map(|(_, product)| product).collect();
    assert_eq!(products.len(), ALL.len());
    let shared: Vec<_> = native
        .windows(2)
        .filter(|pair| pair[0].0 == pair[1].0)
        .map(|pair| pair[0].0.as_str())
        .collect();
    assert_eq!(shared, ["RZ09-0238"]);
    let member = |row: &Value, name: &str| row[name].as_str().expect(name).to_owned();
    assert_eq!(
        native,
        models(
            rows()
                .iter()
                .map(|row| (member(row, "model"), member(row, "productId")))
                .collect()
        )
    );
    assert_eq!(
        native,
        models(
            catalog::PROFILES
                .iter()
                .map(|profile| (
                    profile.model_number.to_owned(),
                    format!("0x{}", profile.usb_product_id)
                ))
                .collect()
        )
    );
    for row in &ALL {
        let layer = row.default_fn_layer().expect("default Fn layer");
        assert_eq!(layer.model_number, row.model);
        assert_eq!(layer.usb_product_id, format!("{:04X}", row.product_id));
    }
}

#[cfg(feature = "fan-stop")]
#[test]
fn every_fan_stop_contract_belongs_to_one_row() {
    use openblade_domain::fan_stop::contract::Contract;
    let listed: usize = ALL.iter().map(|row| row.fan_stop().count()).sum();
    assert_eq!(listed, Contract::ALL.len());
}

#[test]
fn only_the_exact_model_and_product_id_find_a_row() {
    for row in &ALL {
        assert!(std::ptr::eq(find(row.model, row.product_id).unwrap(), row));
        for other in &ALL {
            let found = find(row.model, other.product_id);
            assert_eq!(found.is_some(), other.model == row.model);
            assert!(found.is_none_or(|found| std::ptr::eq(found, other)));
        }
        assert_eq!(find(&row.model.to_lowercase(), row.product_id), None);
        assert_eq!(find(&format!("{} ", row.model), row.product_id), None);
    }
    assert_eq!(find("RZ09-0999", 0x02E0), None);
    assert_eq!(find("", 0), None);
}

/// The mask is the only statement that native code writes a model. Changing it
/// is an activation, so its complete content is pinned here.
#[test]
fn only_rz09_0581_is_served() {
    let [served] = &NATIVE_SERVED;
    assert_eq!((served.model, served.product_id), ("RZ09-0581", 0x02E0));
    assert_eq!(served.areas, &AREAS[..9]);
    for row in &ALL {
        let served = row.model == "RZ09-0581" && row.product_id == 0x02E0;
        assert_eq!(serves_any(row), served, "{}", row.model);
        for area in AREAS {
            assert_eq!(
                serves(row, area),
                served && area != Area::LocalDimming,
                "{} {area:?}",
                row.model
            );
        }
    }
}

fn argument(report: &RazerReport, index: usize) -> u8 {
    report.encode()[8 + index]
}

#[test]
fn the_rz09_0581_row_equals_the_native_thermal_constants() {
    let row = rz09_0581();
    for (preset, selector) in row.thermal.presets {
        let native = match InstalledThermalPreset::from_wire(*preset as i32) {
            Some(native) => {
                assert_eq!(native.is_battery(), {
                    let battery = row.thermal.selector(*preset, PowerSource::Battery);
                    battery.is_some()
                });
                native.selector()
            }
            None => {
                assert_eq!(*preset as i32, thermal_mutation::CUSTOM);
                assert_eq!(
                    thermal_mutation::CUSTOM_SELECTOR,
                    thermal_preset::CUSTOM_SELECTOR
                );
                thermal_mutation::CUSTOM_SELECTOR
            }
        };
        assert_eq!(*selector, native, "{preset:?}");
    }
    assert_eq!(row.thermal.presets.len(), 6);
    assert_eq!(
        row.thermal
            .decode(
                [thermal_preset::HYPERBOOST_SELECTOR, 0],
                [thermal_preset::HYPERBOOST_SELECTOR, 0],
                PowerSource::PluggedIn
            )
            .map(|reading| reading.mode),
        Some(Mode::HyperBoost)
    );

    let custom = row.thermal.custom.expect("Custom");
    let holds = |pairs: &[(_, _)], cpu: u64, gpu: u64| {
        pairs
            .iter()
            .any(|(c, g): &(openblade_domain::model::thermal::Level, _)| {
                (
                    *c as u64,
                    *g as openblade_domain::model::thermal::Level as u64,
                ) == (cpu, gpu)
            })
    };
    for cpu in 0..5 {
        for gpu in 0..5 {
            assert_eq!(
                Destination::custom(cpu, gpu, false).is_some(),
                holds(custom.writable, cpu, gpu)
            );
            assert_eq!(
                Destination::custom(cpu, gpu, true).is_some(),
                custom.maximum_fans && holds(custom.writable, cpu, gpu)
            );
        }
    }
    let gpus = [
        StoredCustomLevel::Low,
        StoredCustomLevel::Medium,
        StoredCustomLevel::High,
    ];
    let cpus = gpus.into_iter().chain([
        StoredCustomLevel::Boost,
        StoredCustomLevel::SynapseCpuOverclock,
    ]);
    for cpu in cpus {
        for gpu in gpus {
            let levels = ReadCustomLevels::rz09_0581(cpu, gpu);
            let offered = holds(custom.readable, cpu as u64, gpu as u64);
            assert_eq!(levels.offered().is_some(), offered, "{cpu:?} {gpu:?}");
            assert_eq!(
                custom.reads_unoffered(cpu as u8, gpu as u8),
                !offered,
                "{cpu:?} {gpu:?}"
            );
        }
    }
    let query = custom_performance::CustomPerformanceQuery::new(1, CustomPerformanceComponent::Cpu);
    assert_eq!(
        Some(argument(query.request(), 0)),
        row.wire.query_profiles.custom_level
    );
}

#[test]
fn the_rz09_0581_row_equals_the_native_fan_constants() {
    let row = rz09_0581();
    let Ranges::Static(range) = row.fans.ranges else {
        panic!("RZ09-0581 has one fan range");
    };
    for rpm in (0..=7000).step_by(50) {
        let admitted = (range.minimum..=range.maximum).contains(&rpm) && rpm % STEP_RPM == 0;
        assert_eq!(
            fan::FanPair::target([1, 2], rpm).is_some(),
            admitted,
            "{rpm}"
        );
        assert_eq!(FanIntent::checked(1, rpm).is_some(), admitted, "{rpm}");
    }
    assert_eq!(FanIntent::CURVE.rpm, range.maximum);
    assert_eq!(
        FanIntent::checked(3, range.minimum).map(|intent| intent.rpm),
        Some(range.maximum)
    );
}

#[test]
fn the_rz09_0581_row_equals_the_native_power_constants() {
    let row = rz09_0581();
    let charge = row.power.charge_limit.expect("charge limit");
    let plan_limit =
        |request, current, reading| row.power.plan_charge_limit(request, current, reading);
    for value in 0..=u8::MAX {
        assert_eq!(
            charge.request(value).is_some(),
            battery::admitted_limit(value)
        );
        assert_eq!(charge.decode(value).is_some(), battery::valid_policy(value));
        let limit = plan_limit(Charging::Limited(value), 0x50, FullChargeReading::Inactive);
        assert_eq!(
            limit,
            battery::target(true, value).map_or(BytePlan::Refused, BytePlan::Write)
        );
        // No limit goes out unless 07/8F shows temporary full charge off.
        let flags = power_flags(value);
        assert_eq!(
            plan_limit(Charging::Limited(60), 0xC6, full_charge(row, value, false)),
            if flags.is_some_and(|flags| flags & TEMPORARY_FULL_CHARGE == 0) {
                BytePlan::Write(0xBC)
            } else {
                BytePlan::Refused
            }
        );
        let native = battery::temporary_write_admitted(value);
        for on in [true, false] {
            let plan = row.power.plan_temporary_full_charge(
                on,
                Charging::Limited(70),
                value,
                PowerSource::PluggedIn,
            );
            let setter = argument(&battery::temporary_setter(1, on), 0);
            assert_eq!(
                plan,
                match (native, value == setter) {
                    (true, false) => BytePlan::Write(setter),
                    (true, true) => BytePlan::InEffect,
                    (false, _) if (value & TEMPORARY_FULL_CHARGE != 0) == on => BytePlan::InEffect,
                    (false, _) => BytePlan::Refused,
                },
                "{value:02X} {on}"
            );
        }
    }
    assert_eq!(
        plan_limit(Charging::Unlimited, 0xC6, FullChargeReading::Inactive),
        battery::target(false, 50).map_or(BytePlan::Refused, BytePlan::Write)
    );
}

/// What the Service decides for RZ09-0581 and RZ09-0528 before the port sees a
/// request, so their recorded rows cannot hold it.
#[test]
fn the_validated_rows_hold_the_service_s_battery_rules() {
    for row in &ALL[..2] {
        assert_eq!(row.basis, Basis::PhysicallyValidated);
        let limit = |full_charge| {
            row.power
                .plan_charge_limit(Charging::Limited(60), 0xC6, full_charge)
        };
        let charge = |on, charging, flags, source| {
            row.power
                .plan_temporary_full_charge(on, charging, flags, source)
        };
        assert_eq!(limit(FullChargeReading::Active), BytePlan::Refused);
        for last_seen_active in [false, true] {
            assert_eq!(
                limit(FullChargeReading::Unreadable { last_seen_active }),
                BytePlan::Refused
            );
        }
        assert_eq!(limit(FullChargeReading::NotEstablished), BytePlan::Refused);
        let limited = Charging::Limited(70);
        assert_eq!(
            charge(true, limited, 0x00, PowerSource::Battery),
            BytePlan::Refused
        );
        assert_eq!(
            charge(true, Charging::Unlimited, 0x00, PowerSource::PluggedIn),
            BytePlan::Refused
        );
        assert_eq!(
            charge(true, limited, 0x04, PowerSource::PluggedIn),
            BytePlan::InEffect
        );
        assert_eq!(
            charge(false, limited, 0x00, PowerSource::Battery),
            BytePlan::InEffect
        );
        assert_eq!(
            row.power
                .plan_charge_limit(limited, 0xC6, FullChargeReading::Inactive),
            BytePlan::InEffect
        );
        assert_eq!(
            row.power
                .plan_charge_limit(limited, 0xC6, FullChargeReading::Active),
            BytePlan::InEffect
        );
    }
}

/// The managed port would cancel temporary full charge without an enabled limit.
/// The managed Service sends nothing, and the rows follow it.
#[test]
fn temporary_full_charge_changes_only_over_an_enabled_limit() {
    let mut models = 0;
    for row in &ALL {
        if row.power.temporary_full_charge == TemporaryFullCharge::NotEstablished {
            continue;
        }
        models += 1;
        for (source, _) in SOURCES {
            for (on, flags) in [(true, 0x00), (false, 0x04)] {
                let plan = |charging| {
                    row.power
                        .plan_temporary_full_charge(on, charging, flags, source)
                };
                assert_eq!(plan(Charging::Unlimited), BytePlan::Refused);
                assert_eq!(
                    plan(Charging::Limited(70)),
                    if on && source == PowerSource::Battery {
                        BytePlan::Refused
                    } else {
                        BytePlan::Write(if on { TEMPORARY_FULL_CHARGE } else { 0 })
                    },
                    "{} {on} {source:?}",
                    row.model
                );
            }
        }
    }
    assert_eq!(models, 9);
}

/// The protocol crate holds the one decoder of the shared byte, and this crate
/// cannot call it. The two must agree on every byte: which bit is temporary full
/// charge, and that no row writes over, or writes, a byte the decoder rejects.
#[test]
fn the_power_mode_rules_agree_with_the_one_decoder_on_every_byte() {
    for raw in 0..=u8::MAX {
        let flags = power_flags(raw);
        let mut reply = RazerReport::create(1, 0x07, 0x8F, &[raw])
            .expect("reply")
            .encode();
        reply[0] = 2;
        assert_eq!(
            battery::temporary(&battery::temporary_query(1), &reply).ok(),
            flags.map(|flags| flags & TEMPORARY_FULL_CHARGE != 0)
        );
        for row in &ALL {
            for (source, _) in SOURCES {
                for on in [true, false] {
                    let charge = row.power.plan_temporary_full_charge(
                        on,
                        Charging::Limited(70),
                        raw,
                        source,
                    );
                    let mut plans = vec![(on, charge, TEMPORARY_FULL_CHARGE)];
                    for mode in [
                        Mode::Preset(Preset::Custom),
                        Mode::Preset(Preset::Balanced),
                        Mode::HyperBoost,
                    ] {
                        for manual_fans in [false, true] {
                            let current = Reading { mode, manual_fans };
                            // Custom is no preset change: it has its own requests.
                            let custom = Request::BeforePreset(Preset::Custom);
                            assert_eq!(
                                row.plan_maximum_fans(custom, current, raw, source),
                                BytePlan::Refused
                            );
                            for request in [
                                Request::On,
                                Request::Off,
                                Request::BeforePreset(Preset::Silent),
                                Request::BeforePreset(Preset::BatteryBalanced),
                            ] {
                                let plan = row.plan_maximum_fans(request, current, raw, source);
                                plans.push((request == Request::On, plan, MAXIMUM_FANS));
                            }
                        }
                    }
                    for (on, plan, bit) in plans {
                        let BytePlan::Write(target) = plan else {
                            continue;
                        };
                        assert_eq!(flags, Some(raw), "{} {raw:02X}", row.model);
                        assert_eq!(power_flags(target), Some(target));
                        assert_eq!(raw ^ target, bit);
                        assert_eq!(target, if on { bit } else { 0 });
                    }
                }
            }
        }
    }
}

/// An unread charge policy leaves nothing to plan over.
#[test]
fn no_model_plans_over_a_charge_policy_it_cannot_decode() {
    for row in &ALL {
        for current in 0..=u8::MAX {
            let plan = row.power.plan_charge_limit(
                Charging::Unlimited,
                current,
                FullChargeReading::Inactive,
            );
            let readable = row
                .power
                .charge_limit
                .is_some_and(|limit| limit.decode(current).is_some());
            assert_eq!(plan == BytePlan::Refused, !readable, "{}", row.model);
        }
    }
}

#[test]
fn the_rz09_0581_row_equals_the_native_lighting_constants() {
    let row = rz09_0581();
    // The validated backends own their effects, so no row names a command.
    for row in &ALL[..2] {
        assert_eq!(row.lighting.keyboard, Keyboard::Validated);
        for (request, name) in REQUESTS {
            assert_eq!(row.lighting.setter(request), None, "{} {name}", row.model);
        }
    }
    assert_eq!(
        argument(lighting::BrightnessQuery::new(1).request(), 0),
        row.lighting.keyboard.brightness_storage()
    );
    for request in [
        lighting::LogoStateQuery::new(1).request(),
        lighting::LogoEffectQuery::new(1).request(),
    ] {
        assert_eq!(Some(argument(request, 0)), row.lighting.logo_storage);
    }
}

#[cfg(feature = "profile-set")]
#[test]
fn the_rz09_0581_row_equals_the_native_profile_policy() {
    use openblade_domain::profile_set::policy::Capabilities;
    let row = rz09_0581();
    let native = Capabilities::rz09_0581();
    let presets: Vec<i32> = row
        .thermal
        .presets
        .iter()
        .map(|(preset, _)| *preset as i32)
        .collect();
    assert_eq!(
        native
            .performance_presets
            .iter()
            .map(|preset| preset.0)
            .collect::<Vec<_>>(),
        presets
    );
    let effects: Vec<i32> = row
        .lighting
        .effects
        .iter()
        .map(|effect| *effect as i32)
        .collect();
    assert_eq!(
        native
            .lighting_effects
            .iter()
            .map(|effect| effect.0)
            .collect::<Vec<_>>(),
        effects
    );
    assert_eq!(native.keyboard_lighting_layout_id, row.lighting.layout);
    let range = row.fans.range(Preset::Balanced).expect("range");
    let native_range = native.fan_speed_range.expect("range");
    assert_eq!(
        (
            native_range.minimum_rpm,
            native_range.maximum_rpm,
            native_range.step_rpm
        ),
        (
            i32::from(range.minimum),
            i32::from(range.maximum),
            i32::from(STEP_RPM)
        )
    );
    let custom = row.thermal.custom.expect("Custom");
    let native_custom = native.custom_performance.expect("Custom");
    assert_eq!(native_custom.supports_maximum_fans, custom.maximum_fans);
    assert_eq!(
        native_custom
            .allowed_combinations
            .iter()
            .map(|(cpu, gpu)| (cpu.0, gpu.0))
            .collect::<Vec<_>>(),
        custom
            .writable
            .iter()
            .map(|(cpu, gpu)| (*cpu as i32, *gpu as i32))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        native.supports_manual_fans_on_limited_power,
        row.fans.on_limited_power
    );
}
