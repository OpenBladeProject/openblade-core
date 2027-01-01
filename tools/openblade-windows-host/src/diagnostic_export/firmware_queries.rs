//! `firmware-queries.json`: the record of the getters this Service sent
//! (`performance::firmware_queries`), as managed serializes
//! `FirmwareQueryDiagnostic`. It copies the record and never queries hardware.
//!
//! The members are closed typed values and hex. Managed skips substring
//! redaction here, which would corrupt short hex values.

use std::fmt::Write as _;

use super::{
    Timestamp,
    json::{Json, timestamp},
};
use crate::discovery::performance::firmware_queries::{Entry, Observation};

pub(super) fn to_json(entries: &[Entry]) -> Json {
    Json::Array(entries.iter().map(entry).collect())
}

fn entry(entry: &Entry) -> Json {
    let failure = |failure: &Option<Observation>| {
        failure
            .as_ref()
            .map_or(Json::Null, |failure| observation(entry, failure))
    };
    Json::object([
        ("command", Json::Str(command(entry))),
        ("requestPayloadHex", Json::Str(hex(entry.request))),
        ("observationCount", int(entry.observations)),
        ("failureCount", int(entry.failures)),
        ("latest", observation(entry, &entry.latest)),
        ("firstFailure", failure(&entry.first_failure)),
        ("lastFailure", failure(&entry.last_failure)),
        ("lastResponseFailure", failure(&entry.last_response_failure)),
    ])
}

fn observation(entry: &Entry, observation: &Observation) -> Json {
    let fault = observation.fault;
    // The enums' variants carry managed's names.
    let name = |value: Option<String>| Json::nullable(value);
    Json::object([
        ("id", int(observation.id)),
        ("command", Json::Str(command(entry))),
        ("requestPayloadHex", Json::Str(hex(entry.request))),
        (
            "timestamp",
            Json::Str(timestamp(Timestamp::from_system(observation.at))),
        ),
        ("outcome", Json::Str(format!("{:?}", observation.outcome))),
        (
            "failure",
            name(fault.map(|fault| format!("{:?}", fault.kind))),
        ),
        (
            "phase",
            name(
                fault
                    .and_then(|fault| fault.phase)
                    .map(|phase| format!("{phase:?}")),
            ),
        ),
        (
            "protocolValidationFailure",
            name(
                fault
                    .and_then(|fault| fault.validation)
                    .map(|validation| format!("{validation:?}")),
            ),
        ),
        (
            "nativeWin32Error",
            optional(fault.and_then(|fault| fault.win32_error)),
        ),
        (
            "transferredByteCount",
            optional(fault.and_then(|fault| fault.transferred)),
        ),
        (
            "responsePayloadHex",
            Json::nullable(observation.payload.map(|payload| hex(payload.as_slice()))),
        ),
        (
            "responseStatus",
            optional(fault.and_then(|fault| fault.status)),
        ),
    ])
}

fn command(entry: &Entry) -> String {
    format!("{:02X}/{:02X}", entry.class, entry.command)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02X}");
        text
    })
}

fn int(value: impl TryInto<i64>) -> Json {
    Json::Int(value.try_into().unwrap_or(i64::MAX))
}

fn optional(value: Option<impl TryInto<i64>>) -> Json {
    value.map_or(Json::Null, int)
}

#[cfg(test)]
mod tests {
    use super::to_json;
    use crate::discovery::performance::firmware_queries::tests::replay;

    // Byte for byte the entry managed exports after the same exchanges.
    #[test]
    fn every_replayed_record_is_written_as_managed_writes_it() {
        for script in replay() {
            assert_eq!(
                to_json(&script.entries).write(true),
                script.expect,
                "{}",
                script.name
            );
        }
    }
}
