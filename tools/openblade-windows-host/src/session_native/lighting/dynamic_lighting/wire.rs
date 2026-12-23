//! The managed v94 `reportWindowsDynamicLightingAdvisory` request. Members
//! are written in managed order: the operation, the model and the advisory, then
//! the version and request id every request carries.
use std::io;

use openblade_application_reporter::Guid;
use openblade_domain::dynamic_lighting::Advisory;
use openblade_windows_host::reporter_pipe::guid_text;
use serde::Serialize;

use crate::service_status::PROTOCOL_VERSION;

/// Managed `ControlOperationStatus.Stored`, the only status managed's loop
/// takes as recorded.
pub(super) const STORED: u8 = 0;

/// One request under a fresh request id.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Request {
    pub(super) request_id: [u8; 16],
    pub(super) model_number: &'static str,
    pub(super) advisory: Advisory,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Wire {
    operation: &'static str,
    model_number: &'static str,
    advisory: u8,
    version: i32,
    request_id: String,
}

impl Request {
    pub(super) fn request_id_text(&self) -> String {
        guid_text(Guid(self.request_id))
    }

    /// The payload managed writes after the length prefix. Managed
    /// `IpcMessageCodec` refuses an empty request id.
    pub(super) fn encode(&self) -> io::Result<Vec<u8>> {
        if self.request_id == [0; 16] {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Dynamic Lighting report",
            ));
        }
        Ok(serde_json::to_vec(&Wire {
            operation: "reportWindowsDynamicLightingAdvisory",
            model_number: self.model_number,
            advisory: self.advisory.wire(),
            version: PROTOCOL_VERSION,
            request_id: self.request_id_text(),
        })?)
    }
}
