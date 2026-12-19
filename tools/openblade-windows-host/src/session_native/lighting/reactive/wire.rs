//! The managed v92 `pulseReactiveKey` request. Members are written in managed
//! order: the operation, the version and request id every request carries,
//! then the pulse.
use std::io;

use openblade_application_reporter::Guid;
use openblade_windows_host::reporter_pipe::guid_text;
use serde::Serialize;

use super::queue::Pulse;
use crate::service_status::PROTOCOL_VERSION;

/// Managed `ControlOperationStatus.Applied`: the status a pulse needs.
pub(super) const APPLIED: u8 = 1;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PulseWire {
    matrix_slot: u8,
    observed_timestamp: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RequestWire {
    operation: &'static str,
    version: i32,
    request_id: String,
    pulse: PulseWire,
}

/// `pulseReactiveKey`: the request id and its payload.
pub(super) fn pulse(id: [u8; 16], pulse: Pulse) -> io::Result<(String, Vec<u8>)> {
    // Managed `IpcMessageCodec` refuses an empty request id.
    if id == [0; 16] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid reactive lighting request",
        ));
    }
    let request_id = guid_text(Guid(id));
    let payload = serde_json::to_vec(&RequestWire {
        operation: "pulseReactiveKey",
        version: PROTOCOL_VERSION,
        request_id: request_id.clone(),
        pulse: PulseWire {
            matrix_slot: pulse.slot,
            observed_timestamp: pulse.observed,
        },
    })?;
    Ok((request_id, payload))
}
