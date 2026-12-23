//! Managed `PersistentOverrideStore.Deserialize` where reading an override
//! document rewrites it (`PersistentOverrideStore.cs:366-455`): an older
//! schema, fans without their details, clock offsets still inside the Custom
//! settings, or lighting an older Synapse left invisible, become the
//! schema-11 document managed writes in its place.
//!
//! This is the payload half. When to migrate and the durable replacement are
//! the host's.

use super::decode;
use super::document;
use super::encode;
use super::json::{self, Json};
use super::lighting;
use super::model::*;
use super::normalize::Invalid;
use std::string::String;
use std::vec::Vec;

/// Managed `PersistentOverrideStore.CurrentSchemaVersion`.
pub const CURRENT_OVERRIDE_SCHEMA: i32 = 11;

/// Managed `PersistentOverrideState`.
#[derive(Clone, Debug, PartialEq)]
struct Overrides {
    performance: Option<PerformancePreset>,
    fans: Option<FanMode>,
    lighting: Option<LightingSettings>,
    custom_performance: Option<CustomPerformance>,
    fan_control: Option<FanControl>,
    gpu_clock_tuning: Option<GpuClockTuning>,
}

fn invalid(message: &str) -> Invalid {
    Invalid::new(message)
}

/// What managed writes back when it loads `bytes`: `Ok(None)` leaves the
/// document as it is, `Ok(Some)` is the document it writes in its place, and
/// a refusal quarantines it unchanged.
pub fn migrate_overrides(bytes: &[u8]) -> Result<Option<Vec<u8>>, Invalid> {
    let unsupported = || invalid("The persistent override schema is unsupported.");
    let root = json::parse(bytes).map_err(|_| unsupported())?;
    let schema = root
        .member("schemaVersion")
        .and_then(|version| version.integer(1, CURRENT_OVERRIDE_SCHEMA.into()))
        .ok_or_else(unsupported)? as i32;
    let stored = members(&root, &["schemaVersion", "overrides"], 2)
        .and_then(|_| root.member("overrides"))
        .and_then(|state| read(state, schema))
        .ok_or_else(|| invalid("The persistent override document is missing or invalid."))?;
    reject_newer_members(&root, &stored, schema)?;
    let normalized = normalize(stored.clone(), schema);
    validate(&normalized)?;
    Ok(
        (schema != CURRENT_OVERRIDE_SCHEMA || normalized != stored).then(|| {
            json::write(
                &object([
                    ("schemaVersion", Json::int(CURRENT_OVERRIDE_SCHEMA.into())),
                    ("overrides", encode(&normalized)),
                ]),
                true,
            )
        }),
    )
}

/// An object that holds the first `required` of `names` and nothing outside
/// `names`: `RespectRequiredConstructorParameters` and `Disallow`.
fn members<'a>(json: &'a Json, names: &[&str], required: usize) -> Option<&'a Json> {
    let known = json
        .members()?
        .iter()
        .all(|(name, _)| names.contains(&name.as_str()));
    let complete = names[..required]
        .iter()
        .all(|name| json.member(name).is_some());
    (known && complete).then_some(json)
}

/// The state as `schema` stores it. Schema 1 knows three members, schema 2
/// also requires the Custom settings, and later ones default the rest.
fn read(json: &Json, schema: i32) -> Option<Overrides> {
    const NAMES: [&str; 6] = [
        "performance",
        "fans",
        "lighting",
        "customPerformance",
        "fanControl",
        "gpuClockTuning",
    ];
    let (known, required) = match schema {
        1 => (3, 3),
        2 => (4, 4),
        _ => (6, 3),
    };
    let state = members(json, &NAMES[..known], required)?;
    // `None` refuses the document; `Some(None)` is an absent or null member.
    fn value<T>(
        state: &Json,
        name: &str,
        read: impl FnOnce(&Json) -> Option<T>,
    ) -> Option<Option<T>> {
        match state.member(name) {
            None | Some(Json::Null) => Some(None),
            Some(value) => read(value).map(Some),
        }
    }
    let wire = |value: &Json| {
        value
            .integer(i32::MIN.into(), i32::MAX.into())
            .map(|value| value as i32)
    };
    Some(Overrides {
        performance: value(state, NAMES[0], wire)?.map(PerformancePreset),
        fans: value(state, NAMES[1], wire)?.map(FanMode),
        lighting: value(state, NAMES[2], |json| decode::lighting(json).ok())?,
        custom_performance: value(state, NAMES[3], |json| {
            decode::custom_performance(json).ok()
        })?,
        fan_control: value(state, NAMES[4], |json| decode::fan_control(json).ok())?,
        gpu_clock_tuning: value(state, NAMES[5], |json| decode::gpu_clock_tuning(json).ok())?,
    })
}

/// Settings newer than the document's schema make it invalid, so an older
/// reader's document is never taken for a complete intent.
fn reject_newer_members(root: &Json, stored: &Overrides, schema: i32) -> Result<(), Invalid> {
    if schema < 8
        && stored
            .lighting
            .as_ref()
            .is_some_and(|lighting| lighting.independent_controls.is_some())
    {
        return Err(invalid(
            "Independent lighting controls require override schema 8.",
        ));
    }
    if schema < CURRENT_OVERRIDE_SCHEMA
        && document::contains_member(root, &["customPerformance"], document::selects_gpu_boost)
    {
        return Err(invalid("Custom GPU Boost requires override schema 11."));
    }
    let zones = [
        "vaporChamberLightingEnabled",
        "touchpadStatusIndicatorEnabled",
    ];
    if schema < 10 && document::contains_member(root, &zones, |value| !value.is_null()) {
        return Err(invalid(
            "Lighting zone controls require override schema 10.",
        ));
    }
    if schema < 9
        && document::contains_member(root, &["controlsKeyboardEffect"], |value| {
            *value != Json::Bool(false)
        })
    {
        return Err(invalid(
            "Keyboard effect control requires the current lighting-intent schema.",
        ));
    }
    Ok(())
}

/// `PreserveLegacyIndependentIntent` for schema 9, then
/// `NormalizeLegacyLighting`, `NormalizeLegacyFanControl` and
/// `NormalizeLegacyGpuClockTuning`.
fn normalize(mut state: Overrides, schema: i32) -> Overrides {
    if let Some(settings) = &mut state.lighting {
        if schema == 9 {
            lighting::preserve_legacy_independent_intent(settings);
        }
        lighting::normalize_legacy_visibility(settings);
    }
    // An undefined mode has no details; `validate` refuses it.
    if let (Some(fans), None) = (state.fans, &state.fan_control) {
        state.fan_control = FanControl::from_legacy(fans);
    }
    if state.gpu_clock_tuning.is_none()
        && state.performance == Some(PerformancePreset::CUSTOM)
        && let Some(custom) = &mut state.custom_performance
        && let Some(offsets) = custom.gpu_clock_offsets.take()
    {
        state.gpu_clock_tuning = Some(GpuClockTuning {
            enabled: true,
            offsets: Some(offsets),
        });
    }
    state
}

/// Managed `PersistentOverrideStore.Validate`. The decoder already bound the
/// Custom levels, the clock offsets and the fan details.
fn validate(state: &Overrides) -> Result<(), Invalid> {
    if state.performance.is_some_and(|value| !value.is_defined()) {
        return Err(invalid("The persistent performance override is undefined."));
    }
    let custom = state.performance == Some(PerformancePreset::CUSTOM);
    if custom != state.custom_performance.is_some() {
        return Err(invalid(
            "The persistent custom performance override is invalid.",
        ));
    }
    if let Some(tuning) = state.gpu_clock_tuning
        && (tuning.offsets.is_none()
            || state
                .custom_performance
                .is_some_and(|custom| custom.gpu_clock_offsets.is_some()))
    {
        return Err(invalid(
            "The persistent GPU clock tuning override is invalid.",
        ));
    }
    if state.fans.is_some_and(|fans| !fans.is_defined()) {
        return Err(invalid("The persistent fan override is undefined."));
    }
    if state.fans != state.fan_control.as_ref().map(|control| control.mode) {
        return Err(invalid(
            "The persistent fan override details do not match its mode.",
        ));
    }
    if state
        .lighting
        .as_ref()
        .is_some_and(|settings| !lighting::is_well_formed(settings))
    {
        return Err(invalid("The persistent lighting override is invalid."));
    }
    Ok(())
}

fn object<const N: usize>(members: [(&str, Json); N]) -> Json {
    Json::Object(
        members
            .into_iter()
            .map(|(name, value)| (String::from(name), value))
            .collect(),
    )
}

fn encode(state: &Overrides) -> Json {
    fn optional<T>(value: Option<T>, encode: impl FnOnce(T) -> Json) -> Json {
        value.map_or(Json::Null, encode)
    }
    object([
        (
            "performance",
            optional(state.performance, |value| Json::int(value.0.into())),
        ),
        (
            "fans",
            optional(state.fans, |value| Json::int(value.0.into())),
        ),
        (
            "lighting",
            optional(state.lighting.as_ref(), encode::lighting),
        ),
        (
            "customPerformance",
            optional(state.custom_performance, encode::custom_performance),
        ),
        (
            "fanControl",
            optional(state.fan_control.as_ref(), encode::fan_control),
        ),
        (
            "gpuClockTuning",
            optional(state.gpu_clock_tuning, encode::gpu_clock_tuning),
        ),
    ])
}
