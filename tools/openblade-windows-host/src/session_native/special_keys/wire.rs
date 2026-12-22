//! The managed v93 requests of the special keys. Members are written in
//! managed order: the operation, the body, then the version and request id
//! every request carries.
use std::io;

use openblade_domain::profile_set::{Json, LightingSettings, encode, json};
use serde::Serialize;

use crate::{
    service_status::{OneShotLaptopControl, PROTOCOL_VERSION},
    session_native::service_client::request_id_text as request_id,
};

/// Managed `OneShotLaptopControl.GamingMode`'s wire value.
const GAMING_MODE: i32 = 2;
/// Managed `PerformanceShortcutSource.DedicatedButton`.
const DEDICATED_BUTTON: i32 = 0;
/// Managed `OverrideLifetime.UntilPowerSourceChange`.
const UNTIL_POWER_SOURCE_CHANGE: i64 = 0;

/// Managed `ControlOperationStatus`: `Blocked` and `Failed` are refusals.
pub(super) const BLOCKED: u8 = 2;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CycleWire {
    operation: &'static str,
    source: i32,
    version: i32,
    request_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ApplyWire {
    operation: &'static str,
    value: OneShotLaptopControl,
    version: i32,
    request_id: String,
}

/// `cyclePerformanceShortcut` from the dedicated button: the request id and
/// its payload.
pub(super) fn cycle_performance(id: [u8; 16]) -> io::Result<(String, Vec<u8>)> {
    let request_id = request_id(id)?;
    let payload = serde_json::to_vec(&CycleWire {
        operation: "cyclePerformanceShortcut",
        source: DEDICATED_BUTTON,
        version: PROTOCOL_VERSION,
        request_id: request_id.clone(),
    })?;
    Ok((request_id, payload))
}

/// `applyOneShotLaptopControl` with Gaming mode as its control. Managed's
/// client writes the control's unused members as null.
pub(super) fn gaming_mode(id: [u8; 16], enabled: bool) -> io::Result<(String, Vec<u8>)> {
    let request_id = request_id(id)?;
    let payload = serde_json::to_vec(&ApplyWire {
        operation: "applyOneShotLaptopControl",
        value: OneShotLaptopControl {
            control: GAMING_MODE,
            enabled: Some(enabled),
            function_key_mode: None,
        },
        version: PROTOCOL_VERSION,
        request_id: request_id.clone(),
    })?;
    Ok((request_id, payload))
}

/// `setLightingOverride` with these settings until the power source changes.
/// The domain writer keeps the members in managed order, `kind` first in the
/// parameters, which managed's reader requires.
pub(super) fn lighting(id: [u8; 16], settings: &LightingSettings) -> io::Result<(String, Vec<u8>)> {
    let request_id = request_id(id)?;
    let object = |members: Vec<(&str, Json)>| {
        Json::Object(
            members
                .into_iter()
                .map(|(name, value)| (name.into(), value))
                .collect(),
        )
    };
    let request = object(vec![
        ("operation", Json::string("setLightingOverride")),
        (
            "value",
            object(vec![
                ("value", encode::lighting(settings)),
                ("lifetime", Json::int(UNTIL_POWER_SOURCE_CHANGE)),
            ]),
        ),
        ("version", Json::int(PROTOCOL_VERSION.into())),
        ("requestId", Json::string(&request_id)),
    ]);
    Ok((request_id, json::write(&request, false)))
}
