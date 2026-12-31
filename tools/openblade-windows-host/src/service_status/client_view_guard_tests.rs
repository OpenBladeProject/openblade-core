//! The published view (`client_view`) shows clients what the last completed
//! observation saw; every decision inside the Service reads the current
//! refresh. The types keep them apart: `ClientStatus` and `Retained` have no
//! accessor. These checks fail when one gains a way back to a value, or when
//! other non-test code names the view or builds a status in the client's form.
//!
//! They read text, as `writes_blocked_guard_tests` does: a name inside a macro
//! or a `/* */` comment counts too, and code that reads a sent frame back is
//! not seen.
use super::writes_blocked_guard_tests::source_texts;

/// What puts a value into the view, or names its types.
const VIEW: &[&str] = &[
    "ClientStatus",
    "client_view",
    "with_retained_observation",
    "with_retained_power",
    "with_shown_battery_intent",
    "with_retained_fan_stop_offer",
    "project_retained_fan_stop",
    "ShownFields",
];
/// Each use of `VIEW` outside the module that owns it: the file, the item it
/// is in, or `module`, and the name. The status types serialize the view and
/// overlay their own members, the publisher retains the observation, and the
/// writers add display values. None of them reads one back.
const VIEW_USES: &[&str] = &[
    "service_status.rs module client_view",
    "service_status.rs StatusResponse ClientStatus",
    "service_status.rs success ClientStatus",
    "service_status.rs Event ClientStatus",
    "service_status.rs of ClientStatus",
    "service_status.rs Snapshot client_view",
    "service_status/fan_stop.rs with_fan_stop_guardian project_retained_fan_stop",
    "service_status/fan_stop.rs with_fan_stop_can_stop project_retained_fan_stop",
    "windows/scm/installed/fan_stop_mutation.rs project_fan_stop with_retained_fan_stop_offer",
    "windows/scm/installed/readiness_export.rs capture ClientStatus",
    "windows/scm/installed/saved_view.rs project_saved with_shown_battery_intent",
    "windows/scm/installed/status_source.rs ShownFields ShownFields",
    "windows/scm/installed/status_source.rs ConfirmedHost ShownFields",
    "windows/scm/installed/status_source.rs Published ShownFields",
    "windows/scm/installed/status_source.rs present_host ShownFields",
    "windows/scm/installed/status_source.rs publish with_retained_observation",
    "windows/scm/installed/status_source.rs publish ShownFields",
    "windows/scm/installed/thermal_mutation.rs thermal_policy with_retained_power",
    "windows/scm/installed/thermal_mutation.rs project_saved_members with_retained_power",
];

/// What gives out a status in the client's form, which a decision could
/// serialize and read. `::success` is any path to `StatusResponse::success`.
const SENT: &[&str] = &[
    "status_event",
    "encode_status_event",
    "recorded_status_event",
    "::success",
];
/// The code that sends one: the reply to a request, the subscription's first
/// frame and its events. `service_status.rs` defines them.
const SENT_USES: &[&str] = &[
    // A mailbox reply, not a status.
    "fan_stop_owner/session.rs submit ::success",
    "service_status.rs status_event status_event",
    "service_status.rs encode_status_event encode_status_event",
    "service_status.rs encode_status_event status_event",
    "service_status.rs recorded_status_event recorded_status_event",
    "service_status.rs recorded_status_event encode_status_event",
    "windows/scm/installed/battery_mutation.rs tfc_release_public_notice_preserves_private_owner_and_each_family_degradation encode_status_event",
    "windows/scm/installed/battery_mutation.rs boundary_wire encode_status_event",
    "windows/scm/installed/cooling_pad.rs serve ::success",
    "windows/scm/installed/readiness.rs serve_observation ::success",
    "windows/scm/installed/readiness.rs status_payload ::success",
    "windows/scm/installed/subscription.rs serve_subscription ::success",
    "windows/scm/installed/subscription.rs serve_subscription status_event",
];

/// Where `text` names one of `names` as a whole word: `path`, the item
/// (function or type) and the name, once each, in order. Comment lines are
/// skipped, and so are imports, unless one renames the name.
fn uses(path: &str, text: &str, names: &[&str]) -> Vec<String> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut found: Vec<String> = Vec::new();
    let mut item = "module";
    let mut importing = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with("//") {
            continue;
        }
        let mut words = line
            .split(|c: char| !word(c))
            .filter(|part| !part.is_empty());
        while let Some(part) = words.next() {
            if matches!(part, "fn" | "struct" | "enum" | "type") {
                item = words.next().unwrap_or(item);
                break;
            }
        }
        let import =
            line.starts_with("use ") || line.starts_with("pub use ") || line.contains(") use ");
        importing |= import;
        for name in names {
            let named = line.match_indices(name).any(|(at, _)| {
                (name.starts_with(':') || !line[..at].ends_with(word))
                    && !line[at + name.len()..].starts_with(word)
            });
            if !named || importing && !line.contains(&format!("{name} as ")) {
                continue;
            }
            let entry = format!("{path} {item} {name}");
            if !found.contains(&entry) {
                found.push(entry);
            }
        }
        importing &= !line.ends_with(';');
    }
    found
}

fn assert_reviewed(names: &[&str], reviewed: &[&str]) {
    let named: Vec<String> = source_texts()
        .iter()
        .filter(|(path, _)| path != "service_status/client_view.rs")
        .flat_map(|(path, text)| uses(path, text, names))
        .collect();
    assert_eq!(named, reviewed, "the published view admits nothing");
}

#[test]
fn no_admission_names_the_published_view() {
    assert_reviewed(VIEW, VIEW_USES);
}

/// A decision that serializes the client's form reads retained values without
/// naming the view.
#[test]
fn only_a_reply_or_an_event_builds_the_clients_form() {
    assert_reviewed(SENT, SENT_USES);
}

/// Each function that uses a name is found, through an alias too, and so is an
/// import that renames one. A comment or a longer name is not.
#[test]
fn a_new_use_is_named_by_its_function() {
    let uses = |text: &str| uses("decision.rs", text, &[VIEW, SENT].concat());
    let decision = "
        use crate::service_status::{ClientStatus, status_event};
        /// Reads `status_event`.
        pub(super) fn classified(base: &Snapshot) -> Value {
            // Not a use: ClientStatus.
            serde_json::to_value(status_event(&base)).unwrap()
        }
        fn would_stop(status: &Snapshot) -> bool {
            let shown = ClientStatus::of(status.clone());
            let reply = Reply::success(&request, status.clone());
            read_status_event(&reply)
        }";
    assert_eq!(
        uses(decision),
        [
            "decision.rs classified status_event",
            "decision.rs would_stop ClientStatus",
            "decision.rs would_stop ::success"
        ]
    );
    for import in [
        "use crate::service_status::status_event as event;",
        "pub(crate) use super::{\n    Snapshot, status_event as event,\n};",
    ] {
        assert_eq!(
            uses(import),
            ["decision.rs module status_event"],
            "{import}"
        );
    }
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
            "pub(crate) fn with_shown_battery_intent(",
        ]
    );
}

/// The Service publishes the Driver mode and the laptop controls it holds and
/// never asks a status for them: its own steps read
/// `ReadSource::driver_mode_confirmed` and send a fresh getter.
#[test]
fn no_service_decision_reads_the_published_device_settings() {
    const PUBLISHED: [&str; 5] = [
        "\"keyboardDriverModeActive\"",
        "keyboard_driver_mode_active",
        "\"startupAnimationEnabled\"",
        "\"functionKeyPrimary\"",
        "\"gamingModeEnabled\"",
    ];
    let reads = |text: &str| PUBLISHED.iter().any(|member| text.contains(member));
    let named: Vec<String> = source_texts()
        .into_iter()
        .filter(|(path, text)| path.starts_with("windows/scm/installed/") && reads(text))
        .map(|(path, _)| path)
        .collect();
    assert!(named.is_empty(), "{named:?}");
}
