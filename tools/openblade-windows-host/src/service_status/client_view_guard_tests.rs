//! The published view (`client_view`) shows clients what the last completed
//! observation saw; every decision inside the Service reads the current
//! refresh. The types keep them apart: `ClientStatus` and `Retained` have no
//! accessor. These checks fail when one gains a way back to a value, or when
//! another non-test file names the view.
use super::writes_blocked_guard_tests::source_texts;

/// The files that may name the view: the one that owns it, the status types
/// that serialize it and overlay their own members, the publisher that
/// retains the observation, and the writers that add display values or
/// serialize a status for a client. None of them reads one back.
const ALLOWED: &[&str] = &[
    "service_status.rs",
    "service_status/client_view.rs",
    "service_status/fan_stop.rs",
    "service_status/observation.rs",
    "service_status/thermal_convergence.rs",
    "windows/scm/installed/fan_stop_mutation.rs",
    "windows/scm/installed/fan_stop_service.rs",
    "windows/scm/installed/readiness_export.rs",
    "windows/scm/installed/status_source.rs",
    "windows/scm/installed/thermal_mutation.rs",
];
const NAMES: &[&str] = &[
    "ClientStatus",
    "client_view",
    "with_retained_observation",
    "with_retained_power",
    "with_retained_fan_stop_offer",
    "project_retained_fan_stop",
    "ShownFields",
];

#[test]
fn no_admission_names_the_published_view() {
    let named: Vec<String> = source_texts()
        .into_iter()
        .filter(|(_, text)| NAMES.iter().any(|name| text.contains(name)))
        .map(|(path, _)| path)
        .collect();
    assert_eq!(named, ALLOWED, "the published view admits nothing");
}

/// What `client_view` offers the rest of the crate: values go in, and only a
/// serialized status or a comparison comes out.
#[test]
fn the_published_view_has_no_way_back() {
    let text: String = include_str!("client_view.rs")
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| [line, "\n"])
        .collect();
    for escape in [
        "Deref",
        "AsRef",
        "Borrow",
        "From<",
        "Into<",
        "Debug",
        "Deserialize",
    ] {
        assert!(!text.contains(escape), "{escape}");
    }
    let offered: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("pub"))
        .collect();
    assert_eq!(
        offered,
        [
            "pub(crate) struct ClientStatus(Snapshot);",
            "pub(crate) fn of(status: Snapshot) -> Self {",
            "pub(super) struct Retained {",
            "pub(crate) fn of(mut status: Snapshot) -> Self {",
            "pub(crate) fn with_retained_observation(",
            "pub(crate) fn publishes_as(&self, other: &Self) -> io::Result<bool> {",
            "pub(super) fn drop_retained_private(&mut self) {",
            "pub(super) fn carry_retained_private(&mut self, from: &Self) {",
            "pub(super) fn project_retained_fan_stop(&mut self, project: impl FnOnce(Self) -> Self) {",
            "pub(crate) fn with_retained_fan_stop_offer(",
            "pub(crate) fn with_retained_power(",
        ]
    );
}

/// The Service publishes the Driver mode it holds and never asks a status for
/// it: its own steps read `ReadSource::driver_mode_confirmed`.
#[test]
fn no_service_decision_reads_the_published_driver_mode() {
    let reads = |text: &str| {
        text.contains("\"keyboardDriverModeActive\"")
            || text.contains("keyboard_driver_mode_active")
    };
    let named: Vec<String> = source_texts()
        .into_iter()
        .filter(|(path, text)| path.starts_with("windows/scm/installed/") && reads(text))
        .map(|(path, _)| path)
        .collect();
    assert!(named.is_empty(), "{named:?}");
}
