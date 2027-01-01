//! Managed's cooling pad documents as `CoolingPadStateStore` writes and reads
//! them: members in managed's order, enums as numbers, and unknown or
//! duplicate members refused. The settings record is also the wire form of
//! `setCoolingPadSettings` and of the status.
//!
//! Managed's reader also takes member names in any case. It never writes one,
//! so such a record is refused here and stays on disk for managed.
use super::{
    Fault,
    runtime::{Connection, MAXIMUM_MESSAGE, SOURCE, Status},
};
use crate::service_status::cooling_pad::{ColorDocument, SettingsDocument, objects};
use openblade_domain::cooling_pad::{self as pad, FanMode, LightingMode, Settings};
use openblade_protocol::cooling_pad::{
    CUSTOM_EFFECT, Color, DeviceMode, FanConfiguration, FanOwner, FanPreset, LightingConfiguration,
    LightingProfile, MAXIMUM_CONFIGURED_RPM,
};
use openblade_windows_host::json_object::{self, nullable_object, object};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// `CoolingPadDeviceSnapshot`: one confirmed configuration read. The target
/// is a request or the ramping speed, never a tachometer reading.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct DeviceSnapshot {
    pub(crate) identity: String,
    pub(crate) fan_mode: Option<FanMode>,
    pub(crate) target_rpm: Option<i32>,
    pub(crate) brightness_percent: Option<i32>,
    pub(crate) lighting_mode: Option<LightingMode>,
    pub(crate) lighting_settings: Option<Settings>,
    pub(crate) fan: Option<FanConfiguration>,
    /// Profile 1, the stored effect.
    pub(crate) lighting: Option<LightingConfiguration>,
    /// Profile 0, the unsaved effect.
    pub(crate) active_lighting: Option<LightingConfiguration>,
    pub(crate) brightness_raw: Option<u8>,
    pub(crate) device_mode: Option<DeviceMode>,
}

/// `CoolingPadOwnershipRecord`: the state to restore, and which parts of it
/// this service changed for `owner`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Ownership {
    pub(crate) owner: String,
    pub(crate) baseline: DeviceSnapshot,
    pub(crate) fan_changed: bool,
    pub(crate) lighting_changed: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SavedSettings {
    schema_version: i32,
    #[serde(default, deserialize_with = "nullable_object")]
    settings: Option<SettingsDocument>,
}

/// The resume and settled markers hold their schema version only.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Marker {
    schema_version: i32,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct FanDocument {
    ownership: i32,
    preset: i32,
    configured_rpm: i32,
}

/// Managed's constructor needs the colors; its other parameters default.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LightingDocument {
    #[serde(default)]
    profile: u8,
    #[serde(default)]
    region: u8,
    #[serde(default)]
    effect: u8,
    #[serde(default)]
    flags: u8,
    #[serde(default)]
    rate: u8,
    #[serde(deserialize_with = "objects")]
    colors: Vec<ColorDocument>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct SnapshotDocument {
    identity: String,
    fan_mode: Option<i32>,
    target_rpm: Option<i32>,
    brightness_percent: Option<i32>,
    lighting_mode: Option<i32>,
    #[serde(deserialize_with = "nullable_object")]
    lighting_settings: Option<SettingsDocument>,
    #[serde(deserialize_with = "nullable_object")]
    fan_configuration: Option<FanDocument>,
    #[serde(deserialize_with = "nullable_object")]
    lighting_configuration: Option<LightingDocument>,
    #[serde(deserialize_with = "nullable_object")]
    active_lighting_configuration: Option<LightingDocument>,
    brightness_raw: Option<u8>,
    device_mode: Option<i32>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OwnershipDocument {
    owner: String,
    #[serde(deserialize_with = "object")]
    baseline: SnapshotDocument,
    #[serde(default)]
    fan_changed: bool,
    #[serde(default)]
    lighting_changed: bool,
    schema_version: i32,
}

/// Managed's refusals. Each leaves the file as it is.
fn invalid(message: &str) -> Fault {
    Fault::Other(message.to_owned())
}

const UNSUPPORTED: &str = "Cooling pad state schema is unsupported.";
const INVALID: &str = "Cooling pad state is invalid.";
const RESTORATION: &str = "Cooling pad restoration state is unsupported or invalid.";

fn write<T: Serialize>(document: &T) -> Vec<u8> {
    serde_json::to_vec(document).expect("the cooling pad documents serialize")
}

fn read<'a, T: Deserialize<'a>>(bytes: &'a [u8], schema: fn(&T) -> i32) -> Result<T, Fault> {
    let document = json_object::from_slice(bytes).map_err(|_| invalid(INVALID))?;
    if schema(&document) == 1 {
        Ok(document)
    } else {
        Err(invalid(UNSUPPORTED))
    }
}

/// `CoolingPadStatusSnapshot`, the `coolingPad` member of every status. It
/// holds no measured speed: the pad reports none.
pub(crate) fn status_value(status: &Status) -> Value {
    json!({
        "connected": status.connected,
        "connection": status.connection as i32,
        "identity": status.identity,
        "requested": SettingsDocument::from(&status.requested),
        "active": status.active,
        "writesPaused": status.writes_paused,
        "recoveryRequired": status.recovery_required,
        "confirmedFanMode": status.confirmed_fan_mode.map(FanMode::wire),
        "confirmedTargetRpm": status.confirmed_target_rpm,
        "measuredRpm": null,
        "confirmedBrightnessPercent": status.confirmed_brightness_percent,
        "confirmedLightingMode": status.confirmed_lighting_mode.map(LightingMode::wire),
        "lightingKept": status.lighting_kept,
        "message": status.message,
        "source": SOURCE,
        "experimental": true,
    })
}

/// The `coolingPad` member that takes the most room: full curves, every
/// optional member, and a message of the greatest length. That length counts
/// ASCII, as the Service writes; Windows text in another script is far shorter.
/// The pad's current status says nothing about a later one, so
/// `Snapshot::largest_frame_bytes` measures this.
pub(crate) fn largest_status_value() -> Value {
    const HOTTEST: i32 = 110;
    let curve: Vec<_> = (0..pad::MAXIMUM_CURVE_POINTS as i32)
        .rev()
        .map(|below| pad::CurvePoint {
            temperature_celsius: HOTTEST - below,
            rpm: pad::MAXIMUM_RPM,
        })
        .collect();
    status_value(&Status {
        connected: false,
        connection: Connection::Unavailable,
        identity: Some("0".repeat(64)),
        requested: Settings {
            fixed_rpm: pad::MAXIMUM_RPM,
            allow_demand_api: false,
            cpu_curve: curve.clone(),
            gpu_curve: curve,
            brightness_percent: 100,
            color: [255; 3],
            secondary_color: Some([255; 3]),
            ..Settings::default()
        },
        active: false,
        writes_paused: false,
        recovery_required: false,
        confirmed_fan_mode: Some(FanMode::Auto),
        confirmed_target_rpm: Some(MAXIMUM_CONFIGURED_RPM),
        confirmed_brightness_percent: Some(100),
        confirmed_lighting_mode: Some(LightingMode::Keep),
        lighting_kept: false,
        message: "x".repeat(MAXIMUM_MESSAGE),
    })
}

pub(crate) fn write_settings(settings: &Settings) -> Vec<u8> {
    write(&SavedSettings {
        schema_version: 1,
        settings: Some(settings.into()),
    })
}

/// A record without settings reads as managed's `?? Default`.
pub(crate) fn read_settings(bytes: &[u8]) -> Result<Settings, Fault> {
    let document = read::<SavedSettings>(bytes, |document| document.schema_version)?;
    document
        .settings
        .map_or_else(|| Some(Settings::default()), SettingsDocument::settings)
        .ok_or_else(|| invalid("Saved cooling pad settings are unsupported or invalid."))
}

pub(crate) fn write_marker() -> Vec<u8> {
    write(&Marker { schema_version: 1 })
}

pub(crate) fn read_marker(bytes: &[u8]) -> Result<(), Fault> {
    read::<Marker>(bytes, |marker| marker.schema_version).map(drop)
}

pub(crate) fn write_ownership(record: &Ownership) -> Vec<u8> {
    let lighting = |light: LightingConfiguration| LightingDocument {
        profile: match light.profile() {
            LightingProfile::Active => 0,
            LightingProfile::Stored => 1,
        },
        region: 0,
        effect: light.effect(),
        flags: light.flags(),
        rate: light.rate(),
        colors: light.colors().iter().map(|color| (*color).into()).collect(),
    };
    let baseline = &record.baseline;
    write(&OwnershipDocument {
        owner: record.owner.clone(),
        baseline: SnapshotDocument {
            identity: baseline.identity.clone(),
            fan_mode: baseline.fan_mode.map(FanMode::wire),
            target_rpm: baseline.target_rpm,
            brightness_percent: baseline.brightness_percent,
            lighting_mode: baseline.lighting_mode.map(LightingMode::wire),
            lighting_settings: baseline.lighting_settings.as_ref().map(Into::into),
            fan_configuration: baseline.fan.map(|fan| FanDocument {
                ownership: fan.owner as i32,
                preset: fan.preset as i32,
                configured_rpm: fan.configured_rpm,
            }),
            lighting_configuration: baseline.lighting.map(lighting),
            active_lighting_configuration: baseline.active_lighting.map(lighting),
            brightness_raw: baseline.brightness_raw,
            device_mode: baseline.device_mode.map(|mode| mode as i32),
        },
        fan_changed: record.fan_changed,
        lighting_changed: record.lighting_changed,
        schema_version: 1,
    })
}

pub(crate) fn read_ownership(bytes: &[u8]) -> Result<Ownership, Fault> {
    let document = read::<OwnershipDocument>(bytes, |document| document.schema_version)?;
    let record = ownership(document).ok_or_else(|| invalid(RESTORATION))?;
    validate(&record)?;
    Ok(record)
}

/// The typed record; None when a value has no managed type.
fn ownership(document: OwnershipDocument) -> Option<Ownership> {
    /// A present value the type does not have fails the whole record.
    fn typed<S, T>(value: Option<S>, read: impl FnOnce(S) -> Option<T>) -> Option<Option<T>> {
        match value {
            None => Some(None),
            Some(value) => read(value).map(Some),
        }
    }
    let lighting = |light: LightingDocument| {
        let profile = match light.profile {
            0 => LightingProfile::Active,
            1 => LightingProfile::Stored,
            _ => return None,
        };
        let colors: Vec<Color> = light.colors.into_iter().map(Color::from).collect();
        (light.region == 0)
            .then(|| {
                LightingConfiguration::new(profile, light.effect, light.flags, light.rate, &colors)
            })
            .flatten()
    };
    let baseline = document.baseline;
    Some(Ownership {
        owner: document.owner,
        baseline: DeviceSnapshot {
            identity: baseline.identity,
            fan_mode: typed(baseline.fan_mode, FanMode::from_wire)?,
            target_rpm: baseline.target_rpm,
            brightness_percent: baseline.brightness_percent,
            lighting_mode: typed(baseline.lighting_mode, LightingMode::from_wire)?,
            lighting_settings: typed(baseline.lighting_settings, SettingsDocument::settings)?,
            fan: typed(baseline.fan_configuration, |fan| {
                Some(FanConfiguration {
                    owner: FanOwner::from_wire(fan.ownership)?,
                    preset: FanPreset::from_wire(fan.preset)?,
                    configured_rpm: fan.configured_rpm,
                })
            })?,
            lighting: typed(baseline.lighting_configuration, lighting)?,
            active_lighting: typed(baseline.active_lighting_configuration, lighting)?,
            brightness_raw: baseline.brightness_raw,
            device_mode: typed(baseline.device_mode, DeviceMode::from_wire)?,
        },
        fan_changed: document.fan_changed,
        lighting_changed: document.lighting_changed,
    })
}

/// `CoolingPadStateStore.Validate` for what the types leave open, with the
/// owner and identity forms managed requires of its protected directory.
pub(crate) fn validate(record: &Ownership) -> Result<(), Fault> {
    let snapshot = &record.baseline;
    let recorded_rpm =
        |rpm: i32| (0..=MAXIMUM_CONFIGURED_RPM).contains(&rpm) && rpm % pad::RPM_STEP == 0;
    if !(record.fan_changed || record.lighting_changed)
        || !snapshot.target_rpm.is_none_or(recorded_rpm)
        || !snapshot
            .brightness_percent
            .is_none_or(|percent| (0..=100).contains(&percent))
    {
        return Err(invalid(RESTORATION));
    }
    if snapshot.identity.len() != 64
        || !snapshot
            .identity
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
        || !super::windows::is_account_sid(&record.owner)
    {
        return Err(invalid("Cooling pad restoration identity is invalid."));
    }
    if record.fan_changed && snapshot.fan.is_none() {
        return Err(invalid("Cooling pad fan restoration state is missing."));
    }
    if snapshot
        .fan
        .is_some_and(|fan| !recorded_rpm(fan.configured_rpm))
    {
        return Err(invalid("Cooling pad fan restoration state is invalid."));
    }
    let restorable = |light: Option<LightingConfiguration>| {
        light.is_some_and(|light| light.effect() != CUSTOM_EFFECT)
    };
    if record.lighting_changed
        && !(restorable(snapshot.lighting)
            && restorable(snapshot.active_lighting)
            && snapshot.device_mode.is_some()
            && snapshot.brightness_raw.is_some())
    {
        return Err(invalid(
            "The original cooling pad lighting cannot be restored exactly.",
        ));
    }
    Ok(())
}
