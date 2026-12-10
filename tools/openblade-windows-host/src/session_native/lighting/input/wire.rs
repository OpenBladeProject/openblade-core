//! The managed v92 requests of the lighting input roles. Members are written
//! in managed order: the operation, the version and request id every request
//! carries, then the body.
use std::io;

use openblade_application_reporter::Guid;
use openblade_windows_host::reporter_pipe::guid_text;
use serde::Serialize;

use super::render::Frame;
use crate::service_status::{AmbientFrame, PROTOCOL_VERSION};

/// Managed `ControlOperationStatus`.
pub(super) const APPLIED: u8 = 1;
pub(super) const BLOCKED: u8 = 2;
pub(super) const FAILED: u8 = 3;

fn request_id(id: [u8; 16]) -> io::Result<String> {
    // Managed `IpcMessageCodec` refuses an empty request id.
    if id == [0; 16] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid lighting input request",
        ));
    }
    Ok(guid_text(Guid(id)))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MuteWire {
    operation: &'static str,
    version: i32,
    request_id: String,
    muted: bool,
}

/// `setPlaybackMuteIndicator`: the request id and its payload.
pub(super) fn mute_indicator(id: [u8; 16], muted: bool) -> io::Result<(String, Vec<u8>)> {
    let request_id = request_id(id)?;
    let payload = serde_json::to_vec(&MuteWire {
        operation: "setPlaybackMuteIndicator",
        version: PROTOCOL_VERSION,
        request_id: request_id.clone(),
        muted,
    })?;
    Ok((request_id, payload))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FrameWire {
    operation: &'static str,
    version: i32,
    request_id: String,
    rgb_bytes: AmbientFrame,
}

/// `pushAmbientLightingFrame`: the request id and its payload. The frame's
/// layout holes must be black, as the Service's codec requires.
pub(super) fn ambient_frame(id: [u8; 16], frame: Frame) -> io::Result<(String, Vec<u8>)> {
    let request_id = request_id(id)?;
    let rgb_bytes = AmbientFrame::new(frame).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "invalid ambient lighting frame")
    })?;
    let payload = serde_json::to_vec(&FrameWire {
        operation: "pushAmbientLightingFrame",
        version: PROTOCOL_VERSION,
        request_id: request_id.clone(),
        rgb_bytes,
    })?;
    Ok((request_id, payload))
}
