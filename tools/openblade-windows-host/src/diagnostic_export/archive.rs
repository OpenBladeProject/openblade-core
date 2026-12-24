//! Managed `DiagnosticArchiveProvider.CreateAsync` and
//! `DiagnosticBundleExporter.ExportAsync`: the entries, their order, text and
//! redaction, the 16 MiB bound and the suggested file name.
//!
//! Gaps, each written as managed writes the section when its source is empty:
//! - `device-verification.json` is `NotObserved`: native keeps no cached
//!   advisory probe (`DiagnosticDeviceVerification`).
//! - `hid-descriptors.json` is native's own capture: zero-access descriptor
//!   reads of the recognized model's collections (`hid_descriptors`).
//! - `hyperboost-ownership.json` reads managed's journal where the build
//!   does, and is `Missing` elsewhere. Its restore intent is null.
//! - `experimental-support.json` is absent: native detects no experimental
//!   support evidence, and managed writes the entry only when it does.
//! - the three `capability.rz09-0581.*` configuration keys are
//!   `Unavailable`: native has no `Rz090581CapabilityDiagnostics` source.
//! - `thermal-history.json` is native's own: managed keeps no thermal
//!   history. It is absent before the Service read one.
//! - `logs.jsonl` is empty: native has no `ILogger` or trace producer.

use serde_json::Value;

use crate::discovery::performance::firmware_queries::Entry as FirmwareQuery;

use super::{
    Cancel, Failure, HostMetadata, Timestamp, firmware_queries,
    hid_descriptors::Report as HidDescriptorReport,
    history::{CommandResult, Snapshot},
    json::{Json, timestamp},
    redact::Plan,
    sections,
    zip::Writer,
};

/// What one export reads: the caller-projected status, the history, the host
/// metadata, the firmware getter record and the HID descriptor report, all
/// captured before the build starts.
pub(crate) struct Request {
    pub(crate) status: Value,
    pub(crate) history: Snapshot,
    pub(crate) metadata: HostMetadata,
    pub(crate) firmware_queries: Vec<FirmwareQuery>,
    pub(crate) hid_descriptors: HidDescriptorReport,
    pub(crate) thermal_segments: Option<u64>,
    /// `None` writes managed's `Missing`.
    pub(crate) hyperboost_ownership: Option<Json>,
    pub(crate) live_readings_enabled: bool,
}

/// Managed `DiagnosticArchive`.
#[derive(Debug)]
pub(crate) struct Archive {
    pub(crate) file_name: String,
    pub(crate) bytes: Vec<u8>,
}

/// Managed `DiagnosticBundle` with the sections native has.
pub(crate) struct Bundle {
    pub(crate) versions: Json,
    pub(crate) device: Json,
    pub(crate) capabilities: Vec<(String, bool)>,
    pub(crate) configuration: Vec<(String, String)>,
    pub(crate) history: Snapshot,
    pub(crate) tokens: Vec<String>,
    pub(crate) firmware_queries: Vec<FirmwareQuery>,
    /// Managed writes `hid-descriptors.json` only when the bundle has one.
    pub(crate) hid_descriptors: Option<HidDescriptorReport>,
    pub(crate) thermal_segments: Option<u64>,
    pub(crate) hyperboost_ownership: Option<Json>,
}

pub(crate) fn build(request: Request, cancel: &Cancel) -> Result<Archive, Failure> {
    build_bounded(request, cancel, super::MAXIMUM_ARCHIVE_BYTES)
}

pub(crate) fn build_bounded(
    request: Request,
    cancel: &Cancel,
    limit: usize,
) -> Result<Archive, Failure> {
    cancel.check()?;
    let status = &request.status;
    let bundle = Bundle {
        versions: sections::versions(status, &request.metadata.windows_version),
        device: sections::device(status),
        capabilities: sections::capabilities(status)?.into_iter().collect(),
        configuration: sections::configuration(status, request.live_readings_enabled)?
            .into_iter()
            .collect(),
        history: request.history,
        tokens: request.metadata.tokens,
        firmware_queries: request.firmware_queries,
        hid_descriptors: Some(request.hid_descriptors),
        thermal_segments: request.thermal_segments,
        hyperboost_ownership: request.hyperboost_ownership,
    };
    let mut writer = Writer::bounded(request.metadata.local_time.dos(), limit);
    for (name, text) in entries(&bundle, cancel)? {
        writer.add(name, text.as_bytes(), cancel)?;
    }
    let bytes = writer.finish()?;
    Ok(Archive {
        file_name: file_name(request.metadata.captured_at),
        bytes,
    })
}

/// Managed `DiagnosticHyperBoostOwnershipJournal.Missing`.
pub(crate) fn missing_ownership() -> Json {
    Json::object([
        ("exists", Json::Bool(false)),
        ("valid", Json::Bool(true)),
        ("state", Json::Null),
        ("baseMode", Json::Null),
        ("requiresCoolingPad", Json::Null),
        ("restoreIntent", Json::Null),
        ("sha256", Json::Null),
        ("restoreRetryDisposition", Json::Null),
        ("restoreRetryTarget", Json::Null),
        ("transitionId", Json::Null),
    ])
}

/// Managed `OpenBlade-diagnostics-{yyyyMMdd-HHmmss}Z.zip`.
pub(crate) fn file_name(captured_at: Timestamp) -> String {
    format!("OpenBlade-diagnostics-{}Z.zip", captured_at.compact())
}

/// The exporter's entries, in its order, as UTF-8 text without a BOM.
pub(crate) fn entries(
    bundle: &Bundle,
    cancel: &Cancel,
) -> Result<Vec<(&'static str, String)>, Failure> {
    let plan = Plan::new(&bundle.tokens);
    let redact = |text: &str| plan.apply(text);
    // `WriteJsonEntryAsync` with the bundle tokens: names and values.
    let redacted = |value: &Json| value.redacted(&redact, true).write(true);
    let mut entries = Vec::with_capacity(12);
    entries.push(("versions.json", redacted(&bundle.versions)));
    entries.push(("device.json", redacted(&bundle.device)));
    entries.push((
        "device-verification.json",
        Json::object([
            ("latestAttempt", Json::Null),
            ("lastFailure", Json::Null),
            ("evidenceSource", Json::str("CachedServiceAdvisoryProbe")),
        ])
        .write(true),
    ));
    entries.push((
        "capabilities.json",
        redacted(&Json::Object(
            bundle
                .capabilities
                .iter()
                .map(|(key, value)| (key.clone(), Json::Bool(*value)))
                .collect(),
        )),
    ));
    entries.push((
        "configuration.json",
        redacted(&Json::Object(
            bundle
                .configuration
                .iter()
                .map(|(key, value)| (key.clone(), Json::str(value.as_str())))
                .collect(),
        )),
    ));
    cancel.check()?;
    // `WriteCommandResultsEntryAsync`: the four text members redacted, the
    // timestamp, transition ID and member names kept.
    entries.push((
        "command-results.json",
        Json::Array(
            bundle
                .history
                .results
                .iter()
                .map(|result| command_result(result, &redact))
                .collect(),
        )
        .write(true),
    ));
    let history = &bundle.history;
    let count = |value: u64| Json::Int(i64::try_from(value).unwrap_or(i64::MAX));
    entries.push((
        "service-history.json",
        Json::object([
            ("evictedEntries", count(history.evicted)),
            ("droppedEntries", count(history.dropped)),
            ("truncatedValues", count(history.truncated)),
            ("retainedEntries", count(history.retained_entries as u64)),
            (
                "retainedCharacters",
                count(history.retained_characters as u64),
            ),
        ])
        .write(true),
    ));
    // Not redacted, as `hid-descriptors.json` below.
    entries.push((
        "firmware-queries.json",
        firmware_queries::to_json(&bundle.firmware_queries).write(true),
    ));
    // Closed typed descriptor metadata: hex usages, byte lengths and
    // `MI_xx`/`Colxx` tokens only. Managed skips substring redaction here,
    // which would corrupt short hex values.
    if let Some(report) = &bundle.hid_descriptors {
        entries.push(("hid-descriptors.json", report.to_json().write(true)));
    }
    entries.push((
        "hyperboost-ownership.json",
        bundle.hyperboost_ownership.as_ref().map_or_else(
            || missing_ownership().write(true),
            |value| value.write(true),
        ),
    ));
    if let Some(segments) = bundle.thermal_segments {
        entries.push((
            "thermal-history.json",
            Json::object([("sealedSegments", count(segments))]).write(true),
        ));
    }
    cancel.check()?;
    // `WriteLogEntryAsync`: one compact `{ line }` per line, its member name
    // redacted too, each followed by `Environment.NewLine`.
    let mut logs = String::new();
    for line in &history.log_lines {
        logs.push_str(
            &Json::object([("line", Json::str(line.as_str()))])
                .redacted(&redact, true)
                .write(false),
        );
        logs.push_str("\r\n");
    }
    entries.push(("logs.jsonl", logs));
    Ok(entries)
}

fn command_result(result: &CommandResult, redact: &impl Fn(&str) -> String) -> Json {
    Json::object([
        ("timestamp", Json::Str(timestamp(result.timestamp))),
        ("subsystem", Json::Str(redact(&result.subsystem))),
        ("action", Json::Str(redact(&result.action))),
        ("status", Json::Str(redact(&result.status))),
        (
            "detail",
            Json::nullable(result.detail.as_deref().map(redact)),
        ),
        ("transitionId", Json::Null),
    ])
}
