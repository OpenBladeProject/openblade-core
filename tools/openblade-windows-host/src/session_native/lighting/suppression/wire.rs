//! The managed v92 `setLightingSuppression` request and its reply. Members
//! are written in managed order: the operation, the version and request id
//! every request carries, then the reason and the flag.
use std::io;

use openblade_application_reporter::Guid;
use openblade_windows_host::reporter_pipe::guid_text;
use serde::Serialize;

use super::policy::Reason;
use crate::service_status::PROTOCOL_VERSION;

/// One request under a fresh request id.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Request {
    pub(super) request_id: [u8; 16],
    pub(super) reason: Reason,
    pub(super) suppressed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Wire {
    operation: &'static str,
    version: i32,
    request_id: String,
    reason: i32,
    suppressed: bool,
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
                "invalid lighting suppression request",
            ));
        }
        Ok(serde_json::to_vec(&Wire {
            operation: "setLightingSuppression",
            version: PROTOCOL_VERSION,
            request_id: self.request_id_text(),
            reason: self.reason.wire(),
            suppressed: self.suppressed,
        })?)
    }
}

/// Whether a reply's `ControlOperationStatus` is one managed's loop records
/// as sent: Stored (0) or Applied (1). Blocked and Failed are not.
pub(super) fn accepted(status: u8) -> bool {
    matches!(status, 0 | 1)
}

pub(super) use crate::session_native::lighting::decode_reply;
