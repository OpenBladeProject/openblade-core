//! AGENTS.md rule 6 lets the guardian open the laptop control HID only for
//! the exact model's reviewed 07/8C adapter-power query. This textual
//! allowlist fails when non-test source outside the Service's HID lease
//! reaches the control HID transport anywhere but the adapter channel and the
//! cooling pad's own, which the guardian does not compile, when the adapter
//! channel implements a feature report for anything but [`QueryReport`], or
//! when guardian source builds any other report. It does not see a use
//! reached through a glob import or a macro.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

/// The one non-test file of the guardian that names the transport: its
/// channel.
const CHANNEL: &str = "fan_stop_host/adapter_power/windows.rs";
/// The one file that builds the query.
const POLICY: &str = "fan_stop_host/adapter_power.rs";
/// The Service's channel to the cooling pad, an accessory with its own USB
/// identity, which the guardian library does not compile either.
const PAD: &str = "cooling_pad/windows.rs";
/// The Service's HID lease, which the guardian library does not compile.
const SERVICE_LEASE: &str = "discovery/";

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// Test modules by this repository's naming (as `device_mode_guard_tests`).
fn is_test(path: &Path) -> bool {
    let name = path.file_name().unwrap().to_str().unwrap();
    name == "tests.rs"
        || name.ends_with("_tests.rs")
        || path.components().any(|part| {
            part.as_os_str()
                .to_str()
                .is_some_and(|part| part == "tests" || part.ends_with("_tests"))
        })
}

/// Every non-test source file, relative to `src` with `/` separators, and
/// its text before any inline test module.
fn sources(dir: &Path, found: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") && !is_test(&path) {
            let name = path
                .strip_prefix(src())
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            let text = fs::read_to_string(&path).unwrap();
            let text = match text.find("\n#[cfg(test)]\nmod tests {") {
                Some(end) => text[..end].to_owned(),
                None => text,
            };
            found.push((name, text));
        }
    }
}

fn host_sources() -> Vec<(String, String)> {
    let mut found = Vec::new();
    sources(&src(), &mut found);
    assert!(found.iter().any(|(name, _)| name == CHANNEL));
    found
}

#[test]
fn only_the_adapter_channel_reaches_the_control_transport() {
    let users = host_sources()
        .into_iter()
        .filter(|(name, _)| !name.starts_with(SERVICE_LEASE))
        .filter(|(_, text)| {
            [
                "control_hid",
                "HidHandle",
                "FeatureOperation",
                "FeatureReport",
            ]
            .iter()
            .any(|name| names_identifier(text, name))
        })
        .map(|(name, _)| name)
        .collect::<BTreeSet<_>>();
    assert_eq!(users, BTreeSet::from([PAD.into(), CHANNEL.into()]));
}

/// The pad's channel is no way to the laptop: it asks for write access to one
/// path, which `exact_control_path` admits by the pad's USB identity, and
/// only the Service image compiles it.
#[test]
fn the_cooling_pad_channel_opens_only_the_pad() {
    let sources = host_sources();
    let text = |name: &str| &sources.iter().find(|(found, _)| found == name).unwrap().1;
    let pad = text(PAD);
    assert!(pad.contains("vendor_id: 0x1532,\n    product_id: 0x0F43,"));
    assert_eq!(pad.matches("HidHandle::open(").count(), 2);
    assert_eq!(
        pad.matches("HidHandle::open(path, HidAccess::Metadata)")
            .count(),
        1
    );
    assert!(pad.contains("let Some(path) = exact_control_path(&WINDOWS) else {"));
    let write = "HidHandle::open(&path, HidAccess::ReadWriteOrMetadata)";
    assert_eq!(pad.matches(write).count(), 1);
    assert!(names_identifier(text("installed_main.rs"), "cooling_pad"));
    assert!(!names_identifier(text("lib.rs"), "cooling_pad"));
}

/// Whether `text` names `identifier` as a whole identifier or path segment.
/// A longer identifier that merely contains it, such as the HIDP_CAPS field
/// `FeatureReportByteLength` the descriptor diagnostics read, is not a use
/// of the transport.
fn names_identifier(text: &str, identifier: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(identifier).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(part)
            && !text[at + identifier.len()..]
                .chars()
                .next()
                .is_some_and(part)
    })
}

#[test]
fn a_longer_identifier_is_not_a_use_of_the_transport() {
    assert!(names_identifier(
        "impl FeatureReport<FRAME> for Q",
        "FeatureReport"
    ));
    assert!(names_identifier(
        "use crate::control_hid::HidHandle;",
        "control_hid"
    ));
    assert!(names_identifier(
        "use crate::control_hid::HidHandle;",
        "HidHandle"
    ));
    assert!(!names_identifier(
        "caps.FeatureReportByteLength",
        "FeatureReport"
    ));
    assert!(!names_identifier("my_control_hid_x", "control_hid"));
}

#[test]
fn the_channel_sends_only_the_query_report() {
    let (_, channel) = host_sources()
        .into_iter()
        .find(|(name, _)| name == CHANNEL)
        .unwrap();
    assert_eq!(channel.matches("impl FeatureReport").count(), 1);
    assert!(channel.contains("impl FeatureReport<FRAME> for QueryReport {"));
    // The one set issues the caller's query; the get carries no report.
    assert_eq!(channel.matches("FeatureOperation::set(").count(), 1);
    assert!(channel.contains("FeatureOperation::set(query)"));
    assert_eq!(channel.matches("HidHandle::open(").count(), 1);
}

#[test]
fn guardian_source_builds_no_other_report() {
    for (name, text) in host_sources() {
        if !name.starts_with("fan_stop_") {
            continue;
        }
        for encoder in ["RazerReport", "encode_report(", "feature_report()"] {
            assert!(!text.contains(encoder), "{name} names {encoder}");
        }
        let builds =
            text.matches("QueryReport(").count() - text.matches("struct QueryReport(").count();
        let queries = text.matches("AdapterPowerQuery::new(").count();
        if name == POLICY {
            assert_eq!((builds, queries), (1, 1), "{name}");
            assert!(text.contains("let report = QueryReport(query.encode());"));
        } else {
            assert_eq!((builds, queries), (0, 0), "{name}");
        }
    }
}
