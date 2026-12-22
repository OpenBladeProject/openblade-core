//! HyperBoost, processor and graphics tuning, THX audio and the laptop
//! controls. `ObservedOnly` means the vendor sources show the feature and
//! OpenBlade has no admitted write for that exact model. It never stands for a
//! smaller write.

use super::thermal::Preset;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HyperBoost {
    NotEstablished,
    ObservedOnly,
    ReadWrite(HyperBoostEntry),
}

/// What entering HyperBoost needs beyond the shared thermal admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HyperBoostEntry {
    /// The lowest admitted MCU version. The physically validated models have
    /// none; their entry needs its own reviewed fixture.
    pub minimum_mcu: Option<[u8; 4]>,
    /// A fresh system SKU must pass `sku_admits`.
    pub sku_check: bool,
    /// Presets HyperBoost may start from. Every other preset is observed only.
    pub base_presets: &'static [Preset],
    /// The preset managed selects first when a cooling pad starts HyperBoost.
    pub pad_entry_preset: Option<Preset>,
}

/// The vendor disables HyperBoost for these characters at this SKU position.
pub const REFUSED_SKU_INDEX: usize = 9;
pub const REFUSED_SKU_CHARACTERS: &str = "56RS";

impl HyperBoostEntry {
    /// The vendor SKU rule. Only a read, listed character refuses, as in Synapse:
    /// a missing or short SKU admits the entry.
    #[must_use]
    pub fn sku_admits(&self, sku: Option<&str>) -> bool {
        !self.sku_check
            || sku
                .and_then(|sku| sku.chars().nth(REFUSED_SKU_INDEX))
                .is_none_or(|character| !REFUSED_SKU_CHARACTERS.contains(character))
    }
}

/// Processor power limits. No model has an admitted write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuPowerLimit {
    NotEstablished,
    /// AMD, 45 to 95 W in 1 W steps.
    ObservedOnlyAmd,
    /// Intel PL1, PL2 and time window, with or without reviewed ranges.
    ObservedOnlyIntel {
        ranges_known: bool,
    },
}

/// The all-core curve offset, -30 to -1.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuVoltageOffset {
    NotEstablished,
    ObservedOnly,
    ReadWrite,
}

/// NVIDIA clock offsets, or the firmware's own gaming overclock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GpuTuning {
    NotEstablished,
    /// The firmware applies its own overclock in Gaming mode. No offsets.
    ObservedOnlyFirmwareGaming,
    ReadWrite {
        core: GpuOffsets,
        memory: GpuOffsets,
    },
}

/// Offsets in MHz. Without a step the driver's own readback decides.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GpuOffsets {
    pub minimum: i16,
    pub maximum: i16,
    pub step: Option<u16>,
}

/// The installed THX stack the model's audio control needs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThxStack {
    Rznb11,
    Rznb12,
}

/// Managed `OneShotLaptopControl`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaptopControl {
    StartupAnimation,
    FunctionKeyPrimary,
    GamingMode,
    MicrophoneMuteIndicator,
}
use LaptopControl::{FunctionKeyPrimary, GamingMode, MicrophoneMuteIndicator, StartupAnimation};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Features {
    pub hyperboost: HyperBoost,
    pub cpu_power_limit: CpuPowerLimit,
    pub cpu_voltage_offset: CpuVoltageOffset,
    pub gpu_tuning: GpuTuning,
    pub thx: Option<ThxStack>,
    /// Controls the Service writes to firmware once per request.
    pub one_shot: &'static [LaptopControl],
    /// Controls the host performs without a firmware command.
    pub host_managed: &'static [LaptopControl],
}

const fn offsets(step: Option<u16>) -> GpuTuning {
    GpuTuning::ReadWrite {
        core: GpuOffsets {
            minimum: -1000,
            maximum: 400,
            step,
        },
        memory: GpuOffsets {
            minimum: -1000,
            maximum: 3000,
            step,
        },
    }
}

const NONE: Features = Features {
    hyperboost: HyperBoost::NotEstablished,
    cpu_power_limit: CpuPowerLimit::NotEstablished,
    cpu_voltage_offset: CpuVoltageOffset::NotEstablished,
    gpu_tuning: GpuTuning::NotEstablished,
    thx: None,
    one_shot: &[],
    host_managed: &[],
};
const FIRMWARE_GAMING: Features = Features {
    gpu_tuning: GpuTuning::ObservedOnlyFirmwareGaming,
    ..NONE
};
const VALIDATED_HYPERBOOST: HyperBoost = HyperBoost::ReadWrite(HyperBoostEntry {
    minimum_mcu: None,
    sku_check: false,
    base_presets: &[
        Preset::Silent,
        Preset::Balanced,
        Preset::Performance,
        Preset::Custom,
    ],
    pad_entry_preset: None,
});

pub(super) const RZ09_0581: Features = Features {
    hyperboost: VALIDATED_HYPERBOOST,
    gpu_tuning: offsets(None),
    thx: Some(ThxStack::Rznb12),
    one_shot: &[
        StartupAnimation,
        FunctionKeyPrimary,
        GamingMode,
        MicrophoneMuteIndicator,
    ],
    ..NONE
};
pub(super) const RZ09_0528: Features = Features {
    hyperboost: VALIDATED_HYPERBOOST,
    cpu_power_limit: CpuPowerLimit::ObservedOnlyAmd,
    cpu_voltage_offset: CpuVoltageOffset::ReadWrite,
    gpu_tuning: offsets(None),
    thx: Some(ThxStack::Rznb11),
    one_shot: &[StartupAnimation, FunctionKeyPrimary, GamingMode],
    host_managed: &[],
};
pub(super) const RZ09_0483: Features = Features {
    hyperboost: HyperBoost::ReadWrite(HyperBoostEntry {
        minimum_mcu: Some([1, 5, 0, 0]),
        sku_check: true,
        base_presets: &[
            Preset::Silent,
            Preset::Balanced,
            Preset::Performance,
            Preset::Custom,
        ],
        pad_entry_preset: None,
    }),
    cpu_power_limit: CpuPowerLimit::ObservedOnlyIntel {
        ranges_known: false,
    },
    ..NONE
};
pub(super) const RZ09_0482: Features = Features {
    hyperboost: HyperBoost::ReadWrite(HyperBoostEntry {
        minimum_mcu: Some([1, 1, 1, 3]),
        sku_check: false,
        base_presets: &[Preset::Silent, Preset::Balanced, Preset::Custom],
        pad_entry_preset: Some(Preset::Balanced),
    }),
    cpu_voltage_offset: CpuVoltageOffset::ReadWrite,
    ..NONE
};
pub(super) const RZ09_0530: Features = Features {
    cpu_power_limit: CpuPowerLimit::ObservedOnlyAmd,
    cpu_voltage_offset: CpuVoltageOffset::ObservedOnly,
    gpu_tuning: offsets(Some(1)),
    thx: Some(ThxStack::Rznb11),
    ..NONE
};
pub(super) const RZ09_0328: Features = FIRMWARE_GAMING;
pub(super) const RZ09_0484: Features = Features {
    hyperboost: HyperBoost::ObservedOnly,
    cpu_power_limit: CpuPowerLimit::ObservedOnlyIntel {
        ranges_known: false,
    },
    one_shot: &[StartupAnimation],
    host_managed: &[FunctionKeyPrimary, GamingMode],
    ..NONE
};
pub(super) const RZ09_0508: Features = Features {
    cpu_power_limit: CpuPowerLimit::ObservedOnlyAmd,
    cpu_voltage_offset: CpuVoltageOffset::ReadWrite,
    ..NONE
};
pub(super) const RZ09_0510: Features = Features {
    hyperboost: HyperBoost::ReadWrite(HyperBoostEntry {
        minimum_mcu: Some([1, 3, 0, 0]),
        sku_check: true,
        base_presets: &[
            Preset::Silent,
            Preset::Balanced,
            Preset::Custom,
            Preset::Turbo,
        ],
        pad_entry_preset: Some(Preset::Turbo),
    }),
    cpu_power_limit: CpuPowerLimit::ObservedOnlyIntel { ranges_known: true },
    ..NONE
};
pub(super) const RZ09_0509: Features = Features {
    cpu_power_limit: CpuPowerLimit::ObservedOnlyIntel { ranges_known: true },
    ..NONE
};
pub(super) const RZ09_0529: Features = Features {
    cpu_power_limit: CpuPowerLimit::ObservedOnlyIntel { ranges_known: true },
    gpu_tuning: offsets(Some(1)),
    ..NONE
};
pub(super) const RZ09_0370: Features = NONE;
pub(super) const RZ09_0427: Features = NONE;
pub(super) const RZ09_0421: Features = NONE;
pub(super) const RZ09_0423: Features = NONE;
pub(super) const RZ09_0287: Features = NONE;
pub(super) const RZ09_0313: Features = Features {
    host_managed: &[GamingMode],
    ..NONE
};
pub(super) const RZ09_0314: Features = NONE;
pub(super) const RZ09_0409: Features = NONE;
pub(super) const RZ09_0406: Features = NONE;
pub(super) const RZ09_0330: Features = NONE;
pub(super) const RZ09_0351: Features = FIRMWARE_GAMING;
pub(super) const RZ09_0369: Features = FIRMWARE_GAMING;
pub(super) const RZ09_0301: Features = NONE;
pub(super) const RZ09_0300: Features = FIRMWARE_GAMING;
