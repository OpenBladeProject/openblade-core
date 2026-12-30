//! The cooling pad on the wire: managed `CoolingPadSettings`, which the state
//! files also hold (`cooling_pad::documents`), the checks of managed's
//! `IpcMessageCodec` for the five requests, and the status member.
use crate::service_frame::{invalid, is_guid};
use openblade_domain::cooling_pad::{
    AutoProfile, CurvePoint, FanMode, LightingMode, Settings, TemperatureSource, WaveDirection,
    is_valid_rpm,
};
use openblade_domain::profile_set::PowerSource;
use openblade_protocol::cooling_pad::Color;
use openblade_windows_host::json_object::{Object, nullable_object, object};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io;

use super::{
    Snapshot, StatusRequest,
    thermal_convergence::{DISCLOSURE_PENDING, MAINTAIN},
};

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ColorDocument {
    r: u8,
    g: u8,
    b: u8,
}

impl From<Color> for ColorDocument {
    fn from([r, g, b]: Color) -> Self {
        Self { r, g, b }
    }
}

impl From<ColorDocument> for Color {
    fn from(color: ColorDocument) -> Self {
        [color.r, color.g, color.b]
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PointDocument {
    temperature_celsius: i32,
    rpm: i32,
}

/// `CoolingPadSettings`.
#[derive(Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SettingsDocument {
    fan_mode: i32,
    fixed_rpm: i32,
    allow_demand_api: bool,
    temperature_source: i32,
    auto_profile: i32,
    #[serde(deserialize_with = "objects")]
    cpu_curve: Vec<PointDocument>,
    #[serde(deserialize_with = "objects")]
    gpu_curve: Vec<PointDocument>,
    lighting_mode: i32,
    brightness_percent: i32,
    #[serde(deserialize_with = "object")]
    color: ColorDocument,
    #[serde(deserialize_with = "nullable_object")]
    secondary_color: Option<ColorDocument>,
    wave_direction: i32,
}

/// A list whose every item is a JSON object.
pub(crate) fn objects<'de, D, T>(source: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    let items = Vec::<Object<T>>::deserialize(source)?;
    Ok(items.into_iter().map(|Object(item)| item).collect())
}

impl Default for SettingsDocument {
    fn default() -> Self {
        Self::from(&Settings::default())
    }
}

impl From<&Settings> for SettingsDocument {
    fn from(settings: &Settings) -> Self {
        let curve = |points: &[CurvePoint]| {
            points
                .iter()
                .map(|point| PointDocument {
                    temperature_celsius: point.temperature_celsius,
                    rpm: point.rpm,
                })
                .collect()
        };
        Self {
            fan_mode: settings.fan_mode.wire(),
            fixed_rpm: settings.fixed_rpm,
            allow_demand_api: settings.allow_demand_api,
            temperature_source: settings.temperature_source.wire(),
            auto_profile: settings.auto_profile.wire(),
            cpu_curve: curve(&settings.cpu_curve),
            gpu_curve: curve(&settings.gpu_curve),
            lighting_mode: settings.lighting_mode.wire(),
            brightness_percent: settings.brightness_percent,
            color: settings.color.into(),
            secondary_color: settings.secondary_color.map(Into::into),
            wave_direction: settings.wave_direction.wire(),
        }
    }
}

impl SettingsDocument {
    /// The settings, if `IsWellFormed`.
    pub(crate) fn settings(self) -> Option<Settings> {
        let curve = |points: Vec<PointDocument>| {
            points
                .into_iter()
                .map(|point| CurvePoint {
                    temperature_celsius: point.temperature_celsius,
                    rpm: point.rpm,
                })
                .collect()
        };
        let settings = Settings {
            fan_mode: FanMode::from_wire(self.fan_mode)?,
            fixed_rpm: self.fixed_rpm,
            allow_demand_api: self.allow_demand_api,
            temperature_source: TemperatureSource::from_wire(self.temperature_source)?,
            auto_profile: AutoProfile::from_wire(self.auto_profile)?,
            cpu_curve: curve(self.cpu_curve),
            gpu_curve: curve(self.gpu_curve),
            lighting_mode: LightingMode::from_wire(self.lighting_mode)?,
            brightness_percent: self.brightness_percent,
            color: self.color.into(),
            secondary_color: self.secondary_color.map(Into::into),
            wave_direction: WaveDirection::from_wire(self.wave_direction)?,
        };
        settings.is_well_formed().then_some(settings)
    }
}

/// The settings of a `setCoolingPadSettings` request, refused unless managed
/// `CoolingPadSettings.IsWellFormed` admits them, as the codec refuses them.
pub(crate) fn decode_settings(value: &Value) -> io::Result<Settings> {
    serde_json::from_value::<SettingsDocument>(value.clone())
        .ok()
        .and_then(SettingsDocument::settings)
        .ok_or_else(|| invalid("the cooling pad settings are invalid"))
}

impl StatusRequest {
    pub(crate) fn is_cooling_pad(&self) -> bool {
        matches!(
            self,
            Self::SetCoolingPadSettings { .. }
                | Self::SetCoolingPadDemandLease { .. }
                | Self::RemoveCoolingPadDemandLease { .. }
                | Self::ReadCoolingPadStatus { .. }
                | Self::ReleaseCoolingPadControl { .. }
        )
    }

    /// Managed `IpcMessageCodec`: well-formed settings, a lease ID that is not
    /// empty, a speed the pad takes and a lease of 1 to 30 seconds.
    pub(super) fn validate_cooling_pad(&self) -> io::Result<()> {
        let valid = match self {
            Self::SetCoolingPadSettings { settings, .. } => {
                return decode_settings(settings).map(drop);
            }
            Self::SetCoolingPadDemandLease {
                lease_id,
                rpm,
                duration_seconds,
                ..
            } => is_guid(lease_id) && is_valid_rpm(*rpm) && (1..=30).contains(duration_seconds),
            Self::RemoveCoolingPadDemandLease { lease_id, .. } => is_guid(lease_id),
            _ => true,
        };
        if valid {
            Ok(())
        } else {
            Err(invalid("the cooling pad request is invalid"))
        }
    }
}

impl Snapshot {
    /// Whether this status reports battery power.
    pub(crate) fn on_battery(&self) -> bool {
        self.active_power_source == 1 // Battery
    }

    /// Managed `CoolingPad`: the pad's own status, whatever the laptop's is.
    pub(crate) fn with_cooling_pad(mut self, status: Value) -> Self {
        self.feature_fields.insert("coolingPad".into(), status);
        self
    }

    /// Whether this status carries `status` as the pad's.
    pub(crate) fn shows_cooling_pad(&self, status: &Value) -> bool {
        self.feature_fields.get("coolingPad") == Some(status)
    }
}

/// Managed `CoolingPadProfileIntent`: the classified power source, and the pad
/// settings its effective profile names, if any.
pub(crate) type PadProfile = (PowerSource, Option<Settings>);

/// The pad settings each classified source's effective profile names, by the
/// source's managed `PowerSource` wire value.
pub(crate) type SavedPadSettings = [Option<Settings>; 3];

/// What a user's saved preferences and profiles decide for the pad.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct UserPolicy {
    /// None while the status follows no power source.
    pub(crate) profile: Option<PadProfile>,
    /// Managed `CoolingPadRestoresOutsideChanges`.
    pub(crate) restore: bool,
    /// Managed `AlwaysOverrideExternalLightingChanges`.
    pub(crate) restore_lighting: bool,
}

impl Snapshot {
    /// Binds the pad settings the user's store resolved to this status, with
    /// that user's other private members.
    pub(crate) fn with_cooling_pad_settings(mut self, saved: Option<SavedPadSettings>) -> Self {
        self.cooling_pad_settings = saved;
        self
    }

    /// Managed `ResolveCoolingPadProfile`: the settings saved for the source
    /// this status follows (`profile_power_source`), and None while it follows
    /// none. It is decided as the status is read, so every fact is this one's.
    /// Only a lasting block counts (`writes_held`): the pad reads publications,
    /// none of which carries a fresh laptop read.
    fn cooling_pad_profile(&self) -> Option<PadProfile> {
        const SOURCES: [PowerSource; 3] = [
            PowerSource::PluggedIn,
            PowerSource::Battery,
            PowerSource::UsbC,
        ];
        let saved = self.cooling_pad_settings.as_ref()?;
        let wire = usize::try_from(self.profile_power_source_unless(self.writes_held)).ok()?;
        Some((*SOURCES.get(wire)?, saved.get(wire)?.clone()))
    }

    /// The pad policy this status carries for `user`. None while it is
    /// another user's status, or one whose store was not read.
    pub(crate) fn cooling_pad_policy(&self, user: &str) -> Option<UserPolicy> {
        if self.private_user_sid.as_deref() != Some(user) {
            return None;
        }
        let convergence = self.feature_fields.get("thermalConvergence")?;
        let choice = |name: &str| convergence.get(name).and_then(Value::as_i64);
        let lighting = self
            .feature_fields
            .get("alwaysOverrideExternalLightingChanges");
        Some(UserPolicy {
            profile: self.cooling_pad_profile(),
            restore: choice("policy") == Some(MAINTAIN.into())
                && choice("disclosure") != Some(DISCLOSURE_PENDING.into()),
            restore_lighting: lighting.and_then(Value::as_bool) == Some(true),
        })
    }
}

#[cfg(test)]
#[path = "cooling_pad_tests.rs"]
mod tests;
