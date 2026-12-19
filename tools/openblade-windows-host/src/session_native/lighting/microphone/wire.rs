//! The managed v92 request of the microphone mute role. Members are written
//! in managed order: the operation, the body, then the version and request id
//! every request carries (pinned by `IpcMessageCodecTests`).
use std::io;

use serde::Serialize;

use super::super::mute_indicator::request_id;
use crate::service_status::{MICROPHONE_MUTE_INDICATOR, OneShotLaptopControl, PROTOCOL_VERSION};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ApplyWire {
    operation: &'static str,
    value: OneShotLaptopControl,
    version: i32,
    request_id: String,
}

/// `applyOneShotLaptopControl` with the microphone mute indicator as its
/// control: the request id and its payload. Managed's client writes the
/// control's unused members as null.
pub(super) fn microphone_indicator(id: [u8; 16], muted: bool) -> io::Result<(String, Vec<u8>)> {
    let request_id = request_id(id)?;
    let payload = serde_json::to_vec(&ApplyWire {
        operation: "applyOneShotLaptopControl",
        value: OneShotLaptopControl {
            control: MICROPHONE_MUTE_INDICATOR,
            enabled: Some(muted),
            function_key_mode: None,
        },
        version: PROTOCOL_VERSION,
        request_id: request_id.clone(),
    })?;
    Ok((request_id, payload))
}
