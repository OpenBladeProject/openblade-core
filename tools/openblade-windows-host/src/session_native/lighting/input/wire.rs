//! The managed v92 requests of the lighting input roles. Members are written
//! in managed order: the operation, the version and request id every request
//! carries, then the body.
use std::io;

use serde::Serialize;

pub(super) use super::super::mute_indicator::APPLIED;
use super::{super::mute_indicator::request_id, render::Frame};
use crate::service_status::{AmbientFrame, PROTOCOL_VERSION};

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
