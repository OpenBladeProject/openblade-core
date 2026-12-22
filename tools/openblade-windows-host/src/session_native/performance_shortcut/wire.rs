//! The managed v93 requests of the performance shortcuts, all served by the
//! Service already: `setPerformanceOverride`, `cyclePerformanceShortcut` and
//! `setPerformanceShortcutPreview`. Members are written in managed order: the
//! operation, the body, then the version and request id every request
//! carries.
use std::io;

use openblade_domain::performance_shortcut::input::Source;
use serde::Serialize;
use serde_json::Value;

use crate::{
    service_status::PROTOCOL_VERSION, session_native::service_client::request_id_text as request_id,
};

/// Managed `OverrideLifetime.UntilPowerSourceChange`.
const UNTIL_POWER_SOURCE_CHANGE: u8 = 0;

/// Managed `PerformanceOverride`: a preset destination, with the Custom
/// settings it carries and no GPU tuning.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Override {
    pub(super) value: i32,
    lifetime: u8,
    pub(super) custom_performance: Option<Value>,
    gpu_clock_tuning: Option<Value>,
}

impl Override {
    /// Managed `CreatePerformanceShortcutOverride`'s record: until the power
    /// source changes.
    pub(super) fn new(value: i32, custom_performance: Option<Value>) -> Self {
        Self {
            value,
            lifetime: UNTIL_POWER_SOURCE_CHANGE,
            custom_performance,
            gpu_clock_tuning: None,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OverrideWire<'a> {
    operation: &'static str,
    value: &'a Override,
    version: i32,
    request_id: String,
}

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
struct PreviewWire<'a> {
    operation: &'static str,
    session_id: &'a str,
    generation: i64,
    preset: Option<i32>,
    version: i32,
    request_id: String,
}

/// One encoded request: its id and payload.
pub(super) type Request = (String, Vec<u8>);

pub(super) fn set_override(id: [u8; 16], value: &Override) -> io::Result<Request> {
    let request_id = request_id(id)?;
    let payload = serde_json::to_vec(&OverrideWire {
        operation: "setPerformanceOverride",
        value,
        version: PROTOCOL_VERSION,
        request_id: request_id.clone(),
    })?;
    Ok((request_id, payload))
}

pub(super) fn cycle(id: [u8; 16], source: Source) -> io::Result<Request> {
    let request_id = request_id(id)?;
    let payload = serde_json::to_vec(&CycleWire {
        operation: "cyclePerformanceShortcut",
        source: source.wire(),
        version: PROTOCOL_VERSION,
        request_id: request_id.clone(),
    })?;
    Ok((request_id, payload))
}

/// `setPerformanceShortcutPreview` for this role's session: `preset` is the
/// selection a press shows, `None` the clear of `generation`'s.
pub(super) fn preview(
    id: [u8; 16],
    session_id: &str,
    generation: i64,
    preset: Option<i32>,
) -> io::Result<Request> {
    let request_id = request_id(id)?;
    let payload = serde_json::to_vec(&PreviewWire {
        operation: "setPerformanceShortcutPreview",
        session_id,
        generation,
        preset,
        version: PROTOCOL_VERSION,
        request_id: request_id.clone(),
    })?;
    Ok((request_id, payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service_status::StatusRequest;

    const ID: [u8; 16] = [7; 16];

    fn parsed(payload: &[u8]) -> StatusRequest {
        serde_json::from_slice(payload).expect("the Service reads the request")
    }

    #[test]
    fn every_request_is_one_the_service_reads() {
        let custom = serde_json::json!({
            "cpu": 1, "gpu": 2, "maximumFans": false, "gpuClockOffsets": null
        });
        let (_, payload) = set_override(ID, &Override::new(5, Some(custom))).unwrap();
        assert!(matches!(
            parsed(&payload),
            StatusRequest::SetPerformanceOverride { value: Some(_), .. }
        ));
        let (_, payload) = set_override(ID, &Override::new(2, None)).unwrap();
        assert!(matches!(
            parsed(&payload),
            StatusRequest::SetPerformanceOverride { value: Some(_), .. }
        ));
        let (_, payload) = cycle(ID, Source::FunctionP).unwrap();
        assert!(matches!(
            parsed(&payload),
            StatusRequest::CyclePerformanceShortcut { source: 1, .. }
        ));
        let session = "0f0e0d0c-0b0a-0908-0706-050403020100";
        let (_, payload) = preview(ID, session, 3, Some(6)).unwrap();
        assert!(matches!(
            parsed(&payload),
            StatusRequest::SetPerformanceShortcutPreview {
                generation: 3,
                preset: Some(6),
                ..
            }
        ));
        let (_, payload) = preview(ID, session, 3, None).unwrap();
        assert!(matches!(
            parsed(&payload),
            StatusRequest::SetPerformanceShortcutPreview { preset: None, .. }
        ));
    }

    #[test]
    fn a_shortcut_override_lasts_until_the_power_source_changes() {
        let value = serde_json::to_value(Override::new(2, None)).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "value": 2, "lifetime": 0, "customPerformance": null, "gpuClockTuning": null
            })
        );
    }
}
