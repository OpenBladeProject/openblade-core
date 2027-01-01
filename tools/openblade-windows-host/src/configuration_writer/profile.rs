//! Scoped domain decoding for the managed fixture. The untouched profile and
//! preferences fields must match the managed default fixture as JSON values.

use super::{CURRENT_SCHEMA, Inspection, inspect_bytes};
use crate::configuration::{
    COOLING_PAD_SCHEMA, GPU_BOOST_SCHEMA, cooling_pad_entry, digest_hex, gpu_boost,
    legacy_lighting_intent, web_integer,
};
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::{Value, json, value::RawValue};
use std::io;

pub(super) const LEGACY_SCHEMA: i32 = 24;
// Managed ProfileStore.FanStopRollingAverageSchemaVersion: the first schema
// that stores the immediate cutoffs instead of deriving them.
const FAN_STOP_CUTOFF_SCHEMA: i32 = 25;
// Managed ProfileStore.KeyboardEffectControlSchemaVersion.
const KEYBOARD_EFFECT_SCHEMA: i32 = 26;
// Managed lighting zone controls first appear in profile schema 27.
const ZONE_CONTROL_SCHEMA: i32 = 27;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ProfilePolicy {
    pub(super) charge_limit: u8,
    pub(super) fan_stop: FanStop,
}

impl Default for ProfilePolicy {
    fn default() -> Self {
        Self {
            charge_limit: 80,
            fan_stop: FanStop::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
enum EndMode {
    Auto = 0,
    Custom = 1,
}

impl<'de> Deserialize<'de> for EndMode {
    fn deserialize<D: Deserializer<'de>>(reader: D) -> Result<Self, D::Error> {
        match i32::deserialize(reader)? {
            0 => Ok(Self::Auto),
            1 => Ok(Self::Custom),
            _ => Err(de::Error::custom("unknown Fan Stop end mode")),
        }
    }
}

impl Serialize for EndMode {
    fn serialize<S: serde::Serializer>(&self, writer: S) -> Result<S::Ok, S::Error> {
        writer.serialize_i32(*self as i32)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct FanStop {
    end_mode: EndMode,
    #[serde(deserialize_with = "web_i32")]
    cpu_limit_celsius: i32,
    #[serde(deserialize_with = "web_i32")]
    gpu_limit_celsius: i32,
    #[serde(deserialize_with = "web_i32")]
    cpu_immediate_cutoff_celsius: i32,
    #[serde(deserialize_with = "web_i32")]
    gpu_immediate_cutoff_celsius: i32,
    #[serde(deserialize_with = "web_i32")]
    seconds_above_limit: i32,
    automatic_enabled: bool,
    #[serde(deserialize_with = "web_i32")]
    automatic_cpu_below_celsius: i32,
    #[serde(deserialize_with = "web_i32")]
    automatic_gpu_below_celsius: i32,
    #[serde(deserialize_with = "web_i32")]
    seconds_below_limits: i32,
}

impl Default for FanStop {
    fn default() -> Self {
        Self {
            end_mode: EndMode::Auto,
            cpu_limit_celsius: 55,
            gpu_limit_celsius: 55,
            cpu_immediate_cutoff_celsius: 65,
            gpu_immediate_cutoff_celsius: 65,
            seconds_above_limit: 5,
            automatic_enabled: false,
            automatic_cpu_below_celsius: 50,
            automatic_gpu_below_celsius: 50,
            seconds_below_limits: 30,
        }
    }
}

impl FanStop {
    fn read(value: Value, schema: i32) -> io::Result<Self> {
        let fields = value.as_object().ok_or_else(invalid)?;
        if schema >= FAN_STOP_CUTOFF_SCHEMA
            && (!fields.contains_key("cpuImmediateCutoffCelsius")
                || !fields.contains_key("gpuImmediateCutoffCelsius"))
        {
            return Err(invalid());
        }
        let mut settings: Self = serde_json::from_value(value)?;
        if schema < FAN_STOP_CUTOFF_SCHEMA {
            settings.cpu_immediate_cutoff_celsius =
                (i64::from(settings.cpu_limit_celsius) + 10).min(100) as i32;
            settings.gpu_immediate_cutoff_celsius =
                (i64::from(settings.gpu_limit_celsius) + 10).min(100) as i32;
        }
        if !settings.valid() {
            return Err(invalid());
        }
        Ok(settings)
    }

    fn valid(self) -> bool {
        let temperatures = [
            self.cpu_limit_celsius,
            self.gpu_limit_celsius,
            self.cpu_immediate_cutoff_celsius,
            self.gpu_immediate_cutoff_celsius,
            self.automatic_cpu_below_celsius,
            self.automatic_gpu_below_celsius,
        ];
        let automatic_thresholds_valid = match self.end_mode {
            EndMode::Auto => self.automatic_cpu_below_celsius < 55,
            EndMode::Custom => {
                self.automatic_cpu_below_celsius < self.cpu_limit_celsius
                    && self.automatic_gpu_below_celsius < self.gpu_limit_celsius
            }
        };
        temperatures.iter().all(|value| (10..=100).contains(value))
            && self.cpu_immediate_cutoff_celsius >= self.cpu_limit_celsius
            && self.gpu_immediate_cutoff_celsius >= self.gpu_limit_celsius
            && (1..=300).contains(&self.seconds_above_limit)
            && (1..=3600).contains(&self.seconds_below_limits)
            && (!self.automatic_enabled || automatic_thresholds_valid)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct BatteryPolicy {
    #[serde(deserialize_with = "web_i32")]
    charge_limit_percent: i32,
}

fn web_i32<'de, D: Deserializer<'de>>(reader: D) -> Result<i32, D::Error> {
    let value = Box::<RawValue>::deserialize(reader)?;
    web_integer(&value).ok_or_else(|| de::Error::custom("expected a managed Int32"))
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid fixture battery policy or Fan Stop settings",
    )
}

// Only typed schema 24 validation can construct this write precondition.
pub(super) struct LegacyPreimage<'a> {
    bytes: [&'a [u8]; 3],
    pub(super) policy: ProfilePolicy,
}

impl<'a> LegacyPreimage<'a> {
    pub(super) fn bytes(&self) -> [&'a [u8]; 3] {
        self.bytes
    }
}

pub(super) struct ProfileTemplate {
    profile: Value,
    preferences: Value,
}

impl ProfileTemplate {
    pub(super) fn from_managed(docs: &[String; 3]) -> io::Result<Self> {
        let mut profile: Value = serde_json::from_str(&docs[0])?;
        let mut preferences: Value = serde_json::from_str(&docs[1])?;
        take_fields(&mut profile, &mut preferences)?;
        Ok(Self {
            profile,
            preferences,
        })
    }

    pub(super) fn validate_legacy<'a>(
        &self,
        bytes: [&'a [u8]; 3],
    ) -> io::Result<LegacyPreimage<'a>> {
        let inspection = inspect_bytes(bytes.map(Some));
        if inspection
            != (Inspection::CommittedEnvelope {
                schema: LEGACY_SCHEMA,
            })
        {
            return Err(io::Error::other(format!(
                "fixture migration refused: {inspection:?}"
            )));
        }
        let policy = self.decode_verified(bytes, inspection)?;
        Ok(LegacyPreimage { bytes, policy })
    }

    // The caller supplies the envelope inspection for these exact bytes.
    pub(super) fn decode_verified(
        &self,
        docs: [&[u8]; 3],
        inspection: Inspection,
    ) -> io::Result<ProfilePolicy> {
        let Inspection::CommittedEnvelope {
            schema: schema @ LEGACY_SCHEMA..=CURRENT_SCHEMA,
        } = inspection
        else {
            return Err(io::Error::other(format!(
                "fixture policy refused: {inspection:?}"
            )));
        };
        let mut profile: Value = serde_json::from_slice(docs[0])?;
        let mut preferences: Value = serde_json::from_slice(docs[1])?;
        reject_legacy_lighting(&profile, schema)?;
        reject_legacy_lighting(&preferences, schema)?;
        if schema < COOLING_PAD_SCHEMA && cooling_pad_entry(&profile) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "cooling pad settings require a newer profile schema",
            ));
        }
        if schema < GPU_BOOST_SCHEMA && gpu_boost(&profile) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Custom GPU Boost requires a newer profile schema",
            ));
        }
        let (policy, fan_stop) = take_fields(&mut profile, &mut preferences)?;
        // The schema 26 independent-intent preservation rewrites only non-null
        // lighting, which the scoped template never contains.
        if profile != self.profile || preferences != self.preferences {
            return Err(io::Error::other(
                "profile or preferences outside the scoped fixture",
            ));
        }

        if !policy.is_object() {
            return Err(invalid());
        }
        let policy: BatteryPolicy = serde_json::from_value(policy)?;
        if !(50..=99).contains(&policy.charge_limit_percent) {
            return Err(invalid());
        }
        Ok(ProfilePolicy {
            charge_limit: policy.charge_limit_percent as u8,
            fan_stop: FanStop::read(fan_stop, schema)?,
        })
    }

    pub(super) fn encode(&self, policy: ProfilePolicy) -> io::Result<[String; 3]> {
        self.documents(
            CURRENT_SCHEMA,
            policy.charge_limit,
            serde_json::to_value(policy.fan_stop)?,
        )
    }

    // The fixture builder uses the same untouched managed document fields for
    // both schemas. It never receives a user-supplied path or payload.
    pub(super) fn documents(
        &self,
        schema: i32,
        charge_limit: u8,
        fan_stop: Value,
    ) -> io::Result<[String; 3]> {
        let mut profile = self.profile.clone();
        profile["schemaVersion"] = schema.into();
        profile["profiles"]["batteryPolicy"] = json!({ "chargeLimitPercent": charge_limit });
        let mut preferences = self.preferences.clone();
        preferences["schemaVersion"] = schema.into();
        preferences["preferences"]["fanStopSettings"] = fan_stop;
        let profile = serde_json::to_string_pretty(&profile)?;
        let preferences = serde_json::to_string_pretty(&preferences)?;
        let marker = commit_marker(schema, profile.as_bytes(), preferences.as_bytes())?;
        Ok([profile, preferences, marker])
    }
}

pub(super) fn commit_marker(schema: i32, profile: &[u8], preferences: &[u8]) -> io::Result<String> {
    Ok(serde_json::to_string_pretty(&json!({
        "schemaVersion": schema,
        "profileSha256": digest_hex(profile),
        "preferencesSha256": digest_hex(preferences),
    }))?)
}

fn reject_legacy_lighting(document: &Value, schema: i32) -> io::Result<()> {
    if legacy_lighting_intent(
        document,
        schema < ZONE_CONTROL_SCHEMA,
        schema < KEYBOARD_EFFECT_SCHEMA,
    ) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "lighting intent requires a newer profile schema",
        ));
    }
    Ok(())
}

fn take_fields(profile: &mut Value, preferences: &mut Value) -> io::Result<(Value, Value)> {
    profile
        .as_object_mut()
        .ok_or_else(invalid)?
        .remove("schemaVersion");
    preferences
        .as_object_mut()
        .ok_or_else(invalid)?
        .remove("schemaVersion");
    let battery = profile
        .get_mut("profiles")
        .and_then(Value::as_object_mut)
        .ok_or_else(invalid)?
        .remove("batteryPolicy")
        .ok_or_else(invalid)?;
    let fan_stop = preferences
        .get_mut("preferences")
        .and_then(Value::as_object_mut)
        .ok_or_else(invalid)?
        .remove("fanStopSettings")
        .ok_or_else(invalid)?;
    Ok((battery, fan_stop))
}
