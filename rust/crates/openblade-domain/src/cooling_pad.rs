//! The laptop cooling pad's settings: C# `CoolingPadSettings` with its
//! validation and profile form. The settings page saves one, and power and
//! application profiles may hold their own. Loading one starts no control.
//!
//! `control` holds the curves and their emergency limit, for the host that
//! runs the pad.
use std::vec::Vec;

#[cfg(feature = "cooling-pad")]
pub mod control;

/// `CoolingPadSettings.MinimumRpm`, `MaximumRpm`, `RpmStep` and
/// `MaximumCurvePoints`.
pub const MINIMUM_RPM: i32 = 500;
pub const MAXIMUM_RPM: i32 = 3200;
pub const RPM_STEP: i32 = 50;
pub const MAXIMUM_CURVE_POINTS: usize = 16;

/// A managed enum as its integer: the wire and file form. `from_wire` is
/// managed `Enum.IsDefined`.
macro_rules! wire_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$variant_meta:meta])* $variant:ident = $value:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[repr(i32)]
        pub enum $name { $($(#[$variant_meta])* $variant = $value),+ }

        impl $name {
            pub const fn from_wire(value: i32) -> Option<Self> {
                match value {
                    $($value => Some(Self::$variant),)+
                    _ => None,
                }
            }
            pub const fn wire(self) -> i32 {
                self as i32
            }
        }
    };
}

wire_enum!(
    /// `CoolingPadTemperatureSource`.
    TemperatureSource { Cpu = 0, Gpu = 1, Both = 2 }
);
wire_enum!(
    /// `CoolingPadFanMode`.
    FanMode { Keep = 0, Off = 1, Fixed = 2, HostCurve = 3, Auto = 4 }
);
wire_enum!(
    /// `CoolingPadAutoProfile`.
    AutoProfile { Quiet = 0, Balanced = 1, Performance = 2 }
);
wire_enum!(
    /// `CoolingPadLightingMode`.
    LightingMode {
        Keep = 0, Off = 1, Static = 2, Breathing = 3, Spectrum = 4, Wave = 5, KeyboardMirror = 6,
    }
);
wire_enum!(
    /// `CoolingPadWaveDirection`.
    WaveDirection { Left = 1, Right = 2 }
);

impl FanMode {
    /// `IsTemperatureDriven`: both send demands from fresh temperatures.
    pub const fn is_temperature_driven(self) -> bool {
        matches!(self, Self::HostCurve | Self::Auto)
    }
}

/// `CoolingPadCurvePoint`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CurvePoint {
    pub temperature_celsius: i32,
    pub rpm: i32,
}

const fn point(temperature_celsius: i32, rpm: i32) -> CurvePoint {
    CurvePoint {
        temperature_celsius,
        rpm,
    }
}

/// `CoolingPadSettings.DefaultCurve`.
const DEFAULT_CURVE: [CurvePoint; 6] = [
    point(40, 500),
    point(50, 500),
    point(60, 1150),
    point(70, 1850),
    point(80, 2500),
    point(90, 3200),
];

/// Managed `CoolingPadSettings`. Colors are red, green and blue.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Settings {
    pub fan_mode: FanMode,
    pub fixed_rpm: i32,
    pub allow_demand_api: bool,
    pub temperature_source: TemperatureSource,
    pub auto_profile: AutoProfile,
    pub cpu_curve: Vec<CurvePoint>,
    pub gpu_curve: Vec<CurvePoint>,
    pub lighting_mode: LightingMode,
    pub brightness_percent: i32,
    pub color: [u8; 3],
    pub secondary_color: Option<[u8; 3]>,
    pub wave_direction: WaveDirection,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fan_mode: FanMode::Keep,
            fixed_rpm: 1500,
            allow_demand_api: false,
            temperature_source: TemperatureSource::Both,
            auto_profile: AutoProfile::Balanced,
            cpu_curve: DEFAULT_CURVE.to_vec(),
            gpu_curve: DEFAULT_CURVE.to_vec(),
            lighting_mode: LightingMode::Keep,
            brightness_percent: 100,
            color: [0, 255, 0],
            secondary_color: None,
            wave_direction: WaveDirection::Right,
        }
    }
}

impl Settings {
    /// `IsWellFormed`, for what the types leave open.
    pub fn is_well_formed(&self) -> bool {
        is_valid_rpm(self.fixed_rpm)
            && (0..=100).contains(&self.brightness_percent)
            && is_valid_curve(&self.cpu_curve)
            && is_valid_curve(&self.gpu_curve)
    }

    /// `ManagesPad`: whether these control the fan or lighting instead of
    /// keeping the pad's own.
    pub fn manages_pad(&self) -> bool {
        self.fan_mode != FanMode::Keep || self.lighting_mode != LightingMode::Keep
    }

    /// `ToProfileEntry`: the form a power or application profile stores. The
    /// app cooling permission stays on the settings page. None when the
    /// settings control nothing.
    pub fn to_profile_entry(&self) -> Option<Self> {
        self.manages_pad().then(|| Self {
            allow_demand_api: false,
            ..self.clone()
        })
    }

    /// `IsProfileEntry`, for an entry that is present.
    pub fn is_profile_entry(&self) -> bool {
        self.is_well_formed() && self.manages_pad() && !self.allow_demand_api
    }
}

/// `CoolingPadSettings.ValidRpm`.
pub fn is_valid_rpm(rpm: i32) -> bool {
    (MINIMUM_RPM..=MAXIMUM_RPM).contains(&rpm) && rpm % RPM_STEP == 0
}

fn is_valid_curve(points: &[CurvePoint]) -> bool {
    (2..=MAXIMUM_CURVE_POINTS).contains(&points.len())
        && points
            .iter()
            .all(|point| (0..=110).contains(&point.temperature_celsius) && is_valid_rpm(point.rpm))
        && points.windows(2).all(|pair| {
            pair[1].temperature_celsius > pair[0].temperature_celsius && pair[1].rpm >= pair[0].rpm
        })
}
