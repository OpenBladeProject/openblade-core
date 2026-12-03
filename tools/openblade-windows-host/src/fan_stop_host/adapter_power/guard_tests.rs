//! AGENTS.md rule 6 lets the guardian open the laptop control HID only for
//! the exact model's reviewed 07/8C adapter-power query. This textual
//! allowlist fails when non-test source outside the Service's HID lease
//! reaches the control HID transport anywhere but the adapter channel, when
//! that channel implements a feature report for anything but
//! [`QueryReport`], or when guardian source builds any other report. It
//! does not see a use reached through a glob import or a macro.
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The one non-test file outside the Service's lease that names the
/// transport: the guardian's channel.
const CHANNEL: &str = "fan_stop_host/adapter_power/windows.rs";
/// The one file that builds the query.
const POLICY: &str = "fan_stop_host/adapter_power.rs";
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
            .any(|name| text.contains(name))
        })
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    assert_eq!(users, [CHANNEL]);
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
