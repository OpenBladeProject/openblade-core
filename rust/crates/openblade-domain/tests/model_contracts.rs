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
        fans::{OnBattery, Range, Ranges, STEP_RPM},
        features::{
            CpuPowerLimit, CpuVoltageOffset, GpuOffsets, GpuTuning, HyperBoost, LaptopControl,
            REFUSED_SKU_INDEX, ThxStack,
        },
        find,
        lighting::{BreathingColors, Effect, FrameSelection, Keyboard, Setter},
        power::{Charging, LocalDimming, TemporaryFullCharge},
        served::{Area, NATIVE_SERVED, serves},
        thermal::{Mode, PowerSource, Preset, Readback},
        wire::Acknowledgement,
    },
    thermal_mutation::{self, Destination},
    thermal_observation::{CustomPerformanceLevel, ObservedPerformance},
};
use openblade_protocol::{RazerReport, battery, custom_performance, fan, lighting, thermal_preset};
use openblade_types::{CustomPerformanceComponent, InstalledThermalPreset};
use serde_json::{Map, Value, json};

const ROWS: &str =
    include_str!("../../../../tools/openblade-windows-host/tests/data/native-model-contracts.json");
const SOURCES: [PowerSource; 3] = [
    PowerSource::PluggedIn,
    PowerSource::UsbC,
    PowerSource::Battery,
];
const EFFECTS: [Effect; 14] = [
    Effect::Off,
    Effect::Static,
    Effect::Spectrum,
    Effect::Breathing,
    Effect::Reactive,
    Effect::Tidal,
    Effect::Starlight,
    Effect::Wave,
    Effect::Wheel,
    Effect::Ripple,
    Effect::AmbientAwareness,
    Effect::AudioMeter,
    Effect::Fire,
    Effect::Sequence,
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
    let validated = row.basis == Basis::PhysicallyValidated;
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
    let (source, trial) = fan_stop_evidence(row);
    assert!(validated || !trial);
    members.flag("hasFanStopSourceEvidence", source);
    members.flag("hasFanStopTrialEvidence", trial);
    members
}

/// The Fan Stop contracts need the `fan-stop` feature. Without it the recorded
/// members stand for themselves, and only their agreement is checked.
#[cfg(feature = "fan-stop")]
fn fan_stop(row: &ModelContract) -> Vec<(String, bool)> {
    row.fan_stop()
        .map(|contract| {
            let (major, minor) = contract.ec_version();
            let ssid = contract
                .board_ssid()
                .map_or("-".to_owned(), |ssid| format!("0x{ssid:04X}"));
            let validated = contract.physically_validated();
            let line = format!(
                "{};EC={major}.{minor};SSID={ssid};Validated={};Contract={}",
                contract.firmware_identity(),
                if validated { "True" } else { "False" },
                contract.contract_sha256().to_lowercase(),
            );
            (line, validated)
        })
        .collect()
}
#[cfg(not(feature = "fan-stop"))]
fn fan_stop(row: &ModelContract) -> Vec<(String, bool)> {
    let recorded = rows()
        .into_iter()
        .find(|recorded| recorded["model"] == row.model)
        .expect("recorded model");
    recorded["fanStop"]
        .as_array()
        .expect("fanStop")
        .iter()
        .map(|line| {
            let line = line.as_str().expect("contract").to_owned();
            let validated = line.contains(";Validated=True;");
            (line, validated)
        })
        .collect()
}

fn fan_stop_evidence(row: &ModelContract) -> (bool, bool) {
    let contracts = fan_stop(row);
    (
        !contracts.is_empty(),
        contracts.iter().any(|(_, validated)| *validated),
    )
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
    for source in SOURCES {
        let selectors = thermal
            .presets
            .iter()
            .filter_map(|(preset, _)| {
                let selector = thermal.selector(*preset, source)?;
                Some(format!("{preset:?}={selector}"))
            })
            .collect();
        members.set(&format!("presetSelectors{source:?}"), text(selectors));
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
        members.set(&format!("decode{source:?}"), text(decoded));
        for (name, curve) in [("Fixed", false), ("ManualCurve", true)] {
            let admitted = thermal
                .presets
                .iter()
                .filter(|(preset, _)| row.fans.manual(*preset, source, curve))
                .map(|(preset, _)| {
                    let range = row.fans.range(*preset).expect("manual range");
                    let target = if curve { range.maximum } else { range.minimum };
                    let selector = held_selector(row, *preset, source);
                    format!("{preset:?}={selector}@{target}")
                })
                .collect();
            members.set(&format!("fans{name}{source:?}"), text(admitted));
        }
        let automatic = thermal
            .presets
            .iter()
            .map(|(preset, _)| {
                let selector = match (source, row.fans.on_battery) {
                    (PowerSource::Battery, OnBattery::FixedAndCurve(_))
                        if !matches!(preset, Preset::BatterySaver | Preset::BatteryBalanced) =>
                    {
                        0
                    }
                    _ => held_selector(row, *preset, source),
                };
                format!("{preset:?}={selector}")
            })
            .collect();
        members.set(&format!("fansAutomatic{source:?}"), text(automatic));
    }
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

/// The selector a fan write repeats for a preset already in effect. The decode
/// names the byte that means Balanced on battery on two models.
fn held_selector(row: &ModelContract, preset: Preset, source: PowerSource) -> u8 {
    let external = row
        .thermal
        .selector(preset, PowerSource::PluggedIn)
        .expect("preset");
    let alias = row
        .thermal
        .decode([6, 0], [6, 0], source)
        .is_some_and(|reading| reading.mode == Mode::Preset(preset));
    if alias { 6 } else { external }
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
    members.set(
        "chargeLimit",
        row.power.charge_limit.map(|charge| {
            let writes = charge
                .limits
                .iter()
                .map(|limit| {
                    let current = if *limit == 70 { 0xCB } else { 0xC6 };
                    let raw = charge.encode(*limit, current).expect("admitted limit");
                    format!("{limit}={raw:02X}")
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
            json!({
                "writes": text(writes),
                "disable": format!("{:02X}", charge.disabled(0xC6)),
                "reads": reads.join(" "),
            })
        }),
    );
    let mut admitted = Vec::new();
    for source in SOURCES {
        for enable in [true, false] {
            for other in [0x00, 0x01, 0x02, 0x08] {
                let current = other | if enable { 0 } else { 4 };
                let encoded = row
                    .power
                    .temporary_full_charge
                    .encode(enable, current, source);
                if let Some(raw) = encoded {
                    admitted.push(format!("{source:?}/{current:02X}={raw:02X}"));
                }
            }
        }
    }
    members.set("temporaryFullCharge", text(admitted));
    members.set(
        "fanStop",
        fan_stop(row)
            .into_iter()
            .map(|(line, _)| line)
            .collect::<Vec<_>>(),
    );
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
    for effect in [
        Effect::Off,
        Effect::Static,
        Effect::Spectrum,
        Effect::Breathing,
        Effect::Wave,
    ] {
        if let Some(setter) = lighting.setter(effect) {
            setters.set(
                &format!("{effect:?}"),
                match setter {
                    Setter::Extended => "0F02",
                    Setter::Standard => "030A",
                    Setter::Frame => "030B 030A",
                    Setter::HostFrames => "HostFrames",
                },
            );
        }
    }
    for effect in EFFECTS {
        assert_eq!(
            lighting.setter(effect).is_some(),
            lighting.effects.contains(&effect),
            "{} {effect:?}",
            row.model
        );
    }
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

#[test]
fn every_row_is_managed_s() {
    let recorded = rows();
    assert_eq!(recorded.len(), ALL.len());
    for (recorded, row) in recorded.iter().zip(&ALL) {
        let recorded = recorded.as_object().expect("row");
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
    let mut distinct = native.clone();
    distinct.dedup_by(|a, b| a.0 == b.0);
    assert_eq!(distinct.len(), ALL.len());
    distinct.dedup_by(|a, b| a.1 == b.1);
    assert_eq!(distinct.len(), ALL.len());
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
            if other.model != row.model {
                assert_eq!(find(row.model, other.product_id), None);
            }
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
        for area in AREAS {
            assert_eq!(
                serves(row, area),
                row.model == "RZ09-0581" && row.product_id == 0x02E0 && area != Area::LocalDimming,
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
    let levels = [
        CustomPerformanceLevel::Low,
        CustomPerformanceLevel::Medium,
        CustomPerformanceLevel::High,
    ];
    for cpu in levels {
        for gpu in levels {
            assert_eq!(
                ObservedPerformance::rz09_0581_custom(false, cpu, gpu).is_some(),
                holds(custom.readable, cpu as u64, gpu as u64)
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
    for value in 0..=u8::MAX {
        assert_eq!(
            charge.limits.contains(&value),
            battery::admitted_limit(value)
        );
        assert_eq!(charge.encode(value, 0xC6), battery::target(true, value));
        assert_eq!(charge.decode(value).is_some(), battery::valid_policy(value));
        assert_eq!(Some(charge.disabled(value)), battery::target(false, 50));
        for source in SOURCES {
            for enable in [true, false] {
                assert_eq!(
                    row.power
                        .temporary_full_charge
                        .encode(enable, value, source),
                    battery::temporary_write_admitted(value)
                        .then(|| argument(&battery::temporary_setter(1, enable), 0)),
                );
            }
        }
    }
}

#[test]
fn the_rz09_0581_row_equals_the_native_lighting_constants() {
    let row = rz09_0581();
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
