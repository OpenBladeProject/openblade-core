//! The managed v92 requests of the special keys. Members are written in
//! managed order: the operation, the body, then the version and request id
//! every request carries.
use std::io;

use openblade_application_reporter::Guid;
use openblade_windows_host::reporter_pipe::guid_text;
use serde::Serialize;

use crate::service_status::{OneShotLaptopControl, PROTOCOL_VERSION};

/// Managed `OneShotLaptopControl.GamingMode`'s wire value.
const GAMING_MODE: i32 = 2;
/// Managed `PerformanceShortcutSource.DedicatedButton`.
const DEDICATED_BUTTON: i32 = 0;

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

/// The hyphenated text of a request id. Managed `IpcMessageCodec` refuses an
/// empty one.
fn request_id(id: [u8; 16]) -> io::Result<String> {
    if id == [0; 16] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid special-key request",
        ));
    }
    Ok(guid_text(Guid(id)))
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
