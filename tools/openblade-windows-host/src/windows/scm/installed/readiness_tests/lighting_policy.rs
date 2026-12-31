//! The lighting policy slice (L4a) through the installed dispatcher on exact
//! RZ09-0581: managed's refusal ladders for `setIndependentLightingOverride`,
//! `pushUniformLightingFrame`, `setKeyboardLightingControlMode` and
//! `reportWindowsDynamicLightingAdvisory`, the OpenBlade control mode, and
//! the lighting policy status members in every view. Managed's replies and
//! members are replayed from `tests/data/lighting-policy-vectors.json`.
//! Every case asserts that a policy request writes nothing to the mailbox or
//! the keyboard.
//!
//! Native publishes a verified status when a mutation has read the device,
//! and the next metadata refresh (any `getStatus`) publishes the retained,
//! unverified status again. Before any mutation, after the first refresh,
//! it is managed's unverified scenario; a policy request before that first
//! publication is refused as every status-dependent request is. A Balanced
//! performance override (`verify`) is the rig's verifying mutation. The uniform
//! ladder reads the published status as managed reads its cache, so it passes
//! the controls step while the laptop is verified, nothing blocks writes and
//! the charger has a name, which only a build with the power observation
//! publishes (`CONTROLS_UNAVAILABLE`).
use super::*;

const VECTORS: &str = include_str!("../../../../../tests/data/lighting-policy-vectors.json");
const PREFERENCES: &str = "battery-preferences.json";
const RECORD: &str = "battery-configuration.commit.json.recovery-required";
const MEMBERS: [&str; 5] = [
    "lightingRendererOwnership",
    "lightingSuppressions",
    "keyboardLightingControlMode",
    "alwaysOverrideExternalLightingChanges",
    "lightingRefreshRate",
];
const ALREADY: &str = "OpenBlade already controls keyboard lighting.";
const SAVED: &str =
    "OpenBlade keyboard lighting control is enabled. No lighting change was applied.";
const UNAVAILABLE_WDL: &str = "Windows Dynamic Lighting is not available for this keyboard.";
const MISMATCH: &str = "The Windows Dynamic Lighting report does not match the verified laptop.";
const CONTROLS_UNAVAILABLE: &str =
    "Uniform lighting is blocked while laptop controls are unavailable.";
const UNIFORM_UNAVAILABLE: &str = "Uniform host-rendered lighting is unavailable for this laptop.";
const DELEGATED: &str = "Keyboard lighting is delegated to Windows Dynamic Lighting. OpenBlade did not write the keyboard.";
/// The reply rows each scenario replays: eight policy requests and, with the
/// host lighting input, its pulse, ambient frame and mute.
const REPLIES: usize = if cfg!(feature = "service-lighting-input-v1") {
    11
} else {
    8
};
const MUTE_KEPT: &str = "The playback mute indicator was enabled.";
const FOREIGN: &str = "S-1-5-21-111-222-333-1002";

pub(super) fn request(n: u8, operation: &str, body: Value) -> Value {
    let mut request = json!({
        "operation": operation,
        "version": 95,
        "requestId": format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}"),
    });
    let members = request.as_object_mut().unwrap();
    members.extend(body.as_object().unwrap().clone());
    request
}

fn mode(n: u8, mode: i32) -> Value {
    request(n, "setKeyboardLightingControlMode", json!({ "mode": mode }))
}

/// The request a reply row names, as the recorder's runtime call makes it.
fn named(n: u8, name: &str) -> Value {
    match name {
        "independent/brightness" => request(
            n,
            "setIndependentLightingOverride",
            json!({"value":{"value":{"brightness":50},"lifetime":1}}),
        ),
        "independent/cleared" => {
            request(n, "setIndependentLightingOverride", json!({"value":null}))
        }
        "uniform/color" => request(
            n,
            "pushUniformLightingFrame",
            json!({"frame":{"color":{"red":1,"green":2,"blue":3}}}),
        ),
        "pulse/slot" => request(n, "pulseReactiveKey", json!({"pulse":{"matrixSlot":5}})),
        "ambient/black" => request(
            n,
            "pushAmbientLightingFrame",
            json!({"rgbBytes": base64_black()}),
        ),
        "mute/muted" => request(n, "setPlaybackMuteIndicator", json!({"muted":true})),
        "mode/windowsDynamicLighting" => mode(n, 1),
        "mode/openBlade" => mode(n, 0),
        advisory => {
            assert!(advisory.starts_with("advisory/"), "{advisory}");
            request(
                n,
                "reportWindowsDynamicLightingAdvisory",
                json!({"modelNumber":"RZ09-0528","advisory":2}),
            )
        }
    }
}

/// A black ambient frame as managed's codec carries it: 306 zero bytes in base64.
fn base64_black() -> String {
    "A".repeat(408)
}

/// Committed profiles and preferences with the given lighting members.
fn files_with(mode: i32, always_override: bool, refresh_rate: i32) -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles(1);
    commit_lighting(&files, mode, always_override, refresh_rate);
    files
}

/// Commits `files`' profiles and preferences with the given lighting
/// members.
pub(super) fn commit_lighting(
    files: &MemoryFiles,
    mode: i32,
    always_override: bool,
    refresh_rate: i32,
) {
    let mut document = files.document(PREFERENCES);
    let preferences = &mut document["preferences"];
    preferences["keyboardLightingControlMode"] = json!(mode);
    preferences["alwaysOverrideExternalLightingChanges"] = json!(always_override);
    preferences["lightingRefreshRate"] = json!(refresh_rate);
    files.put(PREFERENCES, document);
    files.commit_configuration();
}

pub(super) fn saved(files: &MemoryFiles) -> Value {
    let preferences = &files.document(PREFERENCES)["preferences"];
    json!([
        preferences["keyboardLightingControlMode"],
        preferences["alwaysOverrideExternalLightingChanges"],
        preferences["lightingRefreshRate"],
    ])
}

/// What the rig has written: mailbox writes, lighting setters and matrix
/// frames. A policy request changes none of them.
pub(super) fn written(rig: &Rig) -> (usize, usize, usize) {
    let port = rig.port.state.lock().unwrap();
    (
        port.writes,
        port.lighting_sent.iter().filter(|sent| sent.2).count(),
        port.matrix_frames.len(),
    )
}

/// Publishes a verified status through the rig's Balanced performance
/// override, which reads the device first; the published owner's status,
/// which a `getStatus` would refresh to the retained one. The override's
/// own write is part of every later baseline.
async fn verify(rig: &Rig) -> Value {
    let set = rig.set(90, value(2, 1)).await;
    assert_eq!(set["result"]["status"], 1, "{set}");
    let status = published(rig).await;
    assert_eq!(status["deviceVerified"], true, "{status}");
    // The write's own publication carries its fresh read, so the flag is open.
    assert_eq!(status["writesBlocked"], false, "{status}");
    status
}

/// The lighting policy members of a status document.
fn members(status: &Value) -> Value {
    Value::Object(
        MEMBERS
            .iter()
            .map(|member| ((*member).to_owned(), status[*member].clone()))
            .collect(),
    )
}

pub(super) fn reply(response: &Value) -> (i64, &str) {
    let result = &response["result"];
    (
        result["status"].as_i64().unwrap(),
        result["message"].as_str().unwrap(),
    )
}

/// The status another user of the console session reads.
pub(super) async fn foreign_status(rig: &Rig) -> Value {
    rig.request_as(
        json!({"operation":"getStatus","version":95,"requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000099"}),
        USER,
        FOREIGN,
    )
    .await["status"]
        .clone()
}

/// The inactive publication, which no interactive caller owns.
pub(super) async fn inactive_status(rig: &Rig) -> Value {
    let publications = rig.source.lock().await.publications().unwrap();
    serde_json::to_value(&publications.borrow().inactive).unwrap()
}

/// The active publication: the owner's view.
pub(super) async fn published(rig: &Rig) -> Value {
    let publications = rig.source.lock().await.publications().unwrap();
    serde_json::to_value(&publications.borrow().active).unwrap()
}

/// One framed exchange from `caller`; empty when the Service closes without
/// answering.
pub(super) async fn exchange_as(rig: &Rig, request: &Value, caller: Caller) -> Vec<u8> {
    let (mut client, server) = duplex(65536);
    let source = rig.source.clone();
    let publications = source.lock().await.publications();
    let served = serve_connection(
        Box::new(SidStream {
            inner: test_stream(server, caller, Fault::None),
            sid: SID.to_owned(),
        }),
        source,
        publications,
        Rc::new(Subscriptions::new(2)),
    );
    let payload = serde_json::to_vec(request).unwrap();
    let exchange = async {
        crate::service_frame::write_payload(&mut client, &payload)
            .await
            .unwrap();
        let mut reply = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut client, &mut reply)
            .await
            .unwrap();
        reply
    };
    let (served, reply) = tokio::join!(served, exchange);
    assert!(
        !matches!(served, Err(ExchangeError::Runtime(_))),
        "a client fault never fails the Service"
    );
    reply
}

/// Replays one scenario's reply rows on a fresh rig each. Without
/// `service-dynamic-lighting-v1` native reads no console user for a report, so
/// one from another user of the control session, sent here with a foreign SID,
/// reads as the active user's (`advisory/other-user`); and a caller that lost
/// the control session is closed without a reply, as every native mutation is, where managed
/// answers Blocked (`advisory/lost-session`). A verified native status is
/// still write-blocked, so a uniform frame stops at the controls step where
/// managed's unblocked cache reaches the capability (`uniform/color`); both
/// refuse before any device.
async fn replay(scenario: &str, setup: impl Fn(&Rig)) -> usize {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let mut replayed = 0;
    for row in vectors["replies"].as_array().unwrap() {
        if row["scenario"] != scenario {
            continue;
        }
        let name = row["request"].as_str().unwrap();
        // The host lighting input rows are served only with its feature; without
        // it these operations keep managed's unsupported reply (`unserved`).
        if !cfg!(feature = "service-lighting-input-v1")
            && ["pulse/", "ambient/", "mute/"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        {
            continue;
        }
        assert_eq!(row["lightingWrites"], 0, "{name}");
        let files = files_with(0, false, 0);
        let rig = Rig::new(files.clone());
        // Managed's unverified scenario has no device: the rig's first
        // published status stays unverified until a mutation reads the
        // device.
        if scenario == "unverified" {
            rig.get().await;
        } else {
            verify(&rig).await;
        }
        #[cfg(feature = "service-dynamic-lighting-v1")]
        rig.runtime
            .read_console(|| Some((SID.to_owned(), USER.session)));
        setup(&rig);
        let prior = files.bytes.lock().unwrap().clone();
        let before = written(&rig);
        let request = named(1, name);
        if name == "advisory/lost-session" {
            let other = Caller {
                control_session: Some(9),
                ..USER
            };
            assert!(
                exchange_as(&rig, &request, other).await.is_empty(),
                "{name}"
            );
        } else {
            let sid = if name == "advisory/other-user" {
                FOREIGN
            } else {
                SID
            };
            let response = rig.request_as(request, USER, sid).await;
            // The host lighting input (L4d) documents these deviations (four rows): native
            // publishes the playback mute capability, so a verified mute is
            // kept as the flag (`MUTE_KEPT`), and native reads no cached
            // status for the input ladders, so an unverified device reaches the
            // renderer check instead of managed's controls-unavailable refusal;
            // the frame admission is the hardware gate.
            let (status, expected) = match (name, scenario) {
                ("mute/muted", "verified") => (1, MUTE_KEPT),
                ("mute/muted", "unverified") => (1, MUTE_KEPT),
                ("pulse/slot", "unverified") => {
                    (2, "Key-triggered lighting is not currently active.")
                }
                ("ambient/black", "unverified") => {
                    (2, "Ambient Awareness is not currently active.")
                }
                _ => (row["status"].as_i64().unwrap(), ""),
            };
            let expected = match name {
                _ if !expected.is_empty() => expected,
                "advisory/other-user" if !cfg!(feature = "service-dynamic-lighting-v1") => MISMATCH,
                // The saved policy's step read the adapter: only where the
                // status publishes its class is the control available.
                "uniform/color"
                    if scenario == "verified"
                        && !cfg!(feature = "service-power-observation-v1") =>
                {
                    CONTROLS_UNAVAILABLE
                }
                _ => row["message"].as_str().unwrap(),
            };
            assert_eq!(reply(&response), (status, expected), "{name}");
        }
        assert_eq!(*files.bytes.lock().unwrap(), prior, "{name}");
        assert_eq!(saved(&files)[0], row["mode"], "{name}");
        assert_eq!(written(&rig), before, "{name}");
        replayed += 1;
        rig.stop().await;
    }
    replayed
}

#[tokio::test]
async fn managed_verified_replies_replay_through_the_dispatcher() {
    assert_eq!(replay("verified", |_| {}).await, REPLIES);
}

/// Before a mutation reads the device the published status is unverified,
/// which managed's ladders read as unavailable controls and no verified
/// model.
#[tokio::test]
async fn managed_unverified_replies_replay_through_the_dispatcher() {
    assert_eq!(replay("unverified", |_| {}).await, REPLIES);
}

/// Managed refuses a uniform frame during standby before anything else; the
/// other ladders do not read the low-power gate.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn managed_standby_replies_replay_through_the_dispatcher() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;
    const SUSPEND: u32 = 4;
    let replayed = replay("standby", |rig| {
        let custody = rig.custody.clone();
        rig.runtime
            .read_low_power(move || custody.lifecycle.low_power());
        rig.custody.lifecycle.ingress(POWER, SUSPEND);
    })
    .await;
    assert_eq!(replayed, REPLIES);
}

/// The recorded members of one managed status scenario, in each view.
fn status_row(name: &str) -> Value {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    vectors["status"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["scenario"] == name)
        .unwrap_or_else(|| panic!("{name}"))
        .clone()
}

/// The owner's status `own` and the foreign and inactive views the rig
/// publishes beside it hold the members of managed's `name` scenario.
async fn assert_views(rig: &Rig, own: &Value, name: &str) {
    let expected = status_row(name);
    assert_eq!(members(own), expected["active"], "{name}");
    assert_eq!(
        members(&foreign_status(rig).await),
        expected["inactiveSession"],
        "{name}"
    );
    assert_eq!(
        members(&inactive_status(rig).await),
        expected["notInteractive"],
        "{name}"
    );
}

/// The members managed publishes, in the owner's view and in the views of a
/// foreign user and of the inactive publication, unverified and verified.
/// The refresh after the verifying mutation is verified by its retained read,
/// as managed's steady state is, and publishes the same members.
#[tokio::test]
async fn status_members_match_managed_in_every_view() {
    let rig = Rig::new(files_with(0, false, 0));
    let own = rig.get().await["status"].clone();
    assert_eq!(own["deviceVerified"], false);
    assert_views(&rig, &own, "unverified").await;
    let own = verify(&rig).await;
    assert_views(&rig, &own, "verified").await;
    let refreshed = rig.get().await["status"].clone();
    assert_eq!(refreshed["deviceVerified"], true);
    assert_views(&rig, &refreshed, "verified").await;
    rig.stop().await;
}

/// Managed's standby members, after the low-power gate has closed.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn standby_status_members_match_managed_in_every_view() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;
    const SUSPEND: u32 = 4;
    let rig = Rig::new(files_with(0, false, 0));
    verify(&rig).await;
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    rig.custody.lifecycle.ingress(POWER, SUSPEND);
    let own = rig.get().await["status"].clone();
    // Low power withholds the read admission, so native withdraws the
    // verification its last read gave until a read after the resume; managed
    // keeps its last verified status (a known native difference).
    assert_eq!(own["deviceVerified"], false);
    assert_views(&rig, &own, "standby").await;
    rig.stop().await;
}

/// Non-default saved preferences show only in the owner's view, with the
/// refresh rate the capabilities list (`ProjectCommittedLightingPreferences`);
/// every other view keeps managed's inactive-session values. Taking the
/// keyboard back from Windows Dynamic Lighting replies and publishes
/// managed's "enabled" message, keeps the other preferences, and still masks
/// them in every other view.
#[tokio::test]
async fn saved_preferences_show_only_in_the_owners_view() {
    let files = files_with(1, true, 1);
    let rig = Rig::new(files.clone());
    let own = verify(&rig).await;
    let rates = own["capabilities"]["supportedLightingRefreshRates"].clone();
    assert_eq!(rates, json!([0, 1]), "the exact model lists 60 Hz");
    assert_views(&rig, &own, "seeded").await;
    // The retained status a refresh publishes keeps the owner's projection.
    let refreshed = rig.get().await["status"].clone();
    assert_eq!(refreshed["deviceVerified"], true);
    assert_views(&rig, &refreshed, "seeded").await;

    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let row = vectors["replies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["scenario"] == "seeded")
        .unwrap()
        .clone();
    assert_eq!(row["request"], "mode/openBlade");
    let before = written(&rig);
    let response = rig.request(named(2, "mode/openBlade")).await;
    assert_eq!(
        reply(&response),
        (
            row["status"].as_i64().unwrap(),
            row["message"].as_str().unwrap()
        )
    );
    assert_eq!(saved(&files)[0], row["mode"]);
    assert_eq!(written(&rig), before);
    // Managed's message is the public one, which leads every view; each
    // view still appends its standing diagnostics, as every native
    // publication does.
    let message = row["statusMessage"].as_str().unwrap();
    let saved_status = published(&rig).await;
    for status in [saved_status.clone(), inactive_status(&rig).await] {
        let shown = status["message"].as_str().unwrap();
        assert!(shown.starts_with(message), "{shown}");
    }
    assert_views(&rig, &saved_status, "seeded-saved").await;
    let refreshed = rig.get().await["status"].clone();
    assert_views(&rig, &refreshed, "seeded-saved").await;
    rig.stop().await;
}

/// The Static renderer's ownership is a public fact every view carries, on
/// the setter's own publication and on every refresh after it, unverified
/// until a read verifies the device and then verified, as managed's owned
/// scenario is. Only a lost custody, which managed reads as an unverified
/// device, masks it.
#[tokio::test]
async fn the_renderer_ownership_survives_a_status_refresh() {
    let rig = Rig::new(files_with(0, false, 0));
    rig.start_static_renderer().await;
    let own = published(&rig).await;
    assert_views(&rig, &own, "owned").await;
    for _ in 0..2 {
        let refreshed = rig.get().await["status"].clone();
        assert_eq!(refreshed["deviceVerified"], false);
        assert_views(&rig, &refreshed, "owned").await;
    }
    verify(&rig).await;
    let refreshed = rig.get().await["status"].clone();
    assert_eq!(refreshed["deviceVerified"], true);
    assert_views(&rig, &refreshed, "owned").await;

    rig.custody.live.store(false, Ordering::Release);
    let lost = rig.get().await["status"].clone();
    assert_eq!(lost["lightingRendererOwnership"], 0, "{lost}");
    assert_eq!(foreign_status(&rig).await["lightingRendererOwnership"], 0);
    assert_eq!(inactive_status(&rig).await["lightingRendererOwnership"], 0);
    rig.stop().await;
}

/// Managed reads the delegation from its cached status, so a delegated
/// keyboard refuses a uniform frame with the delegation reply; taking the
/// keyboard back saves the mode, keeps the other preferences, publishes it,
/// and survives a restart. A uniform frame is then judged as managed's: this
/// laptop does not have it.
#[tokio::test]
async fn the_openblade_mode_is_saved_published_and_kept_across_a_restart() {
    let files = files_with(1, true, 1);
    let rig = Rig::new(files.clone());
    assert_eq!(verify(&rig).await["keyboardLightingControlMode"], 1);
    let before = written(&rig);
    let uniform = rig.request(named(1, "uniform/color")).await;
    assert_eq!(reply(&uniform), (2, DELEGATED));

    let taken = rig.request(mode(2, 0)).await;

    assert_eq!(reply(&taken), (0, SAVED));
    assert_eq!(saved(&files), json!([0, true, 1]));
    let status = published(&rig).await;
    assert_eq!(status["keyboardLightingControlMode"], 0);
    assert_eq!(status["alwaysOverrideExternalLightingChanges"], true);
    assert_eq!(status["deviceVerified"], true, "the device stays verified");
    let status = rig.get().await;
    assert_eq!(status["status"]["keyboardLightingControlMode"], 0);
    let uniform = rig.request(named(3, "uniform/color")).await;
    let refusal = if cfg!(feature = "service-power-observation-v1") {
        UNIFORM_UNAVAILABLE
    } else {
        CONTROLS_UNAVAILABLE
    };
    assert_eq!(reply(&uniform), (2, refusal));
    assert_eq!(written(&rig), before);
    rig.stop().await;

    // A restart reloads the saved mode: a reply other than "already" would
    // mean the delegated mode came back. Before the first publication the
    // request is refused, as every status-dependent request is, and reads
    // nothing (managed initializes first, `EnsureInitialized`).
    let restarted = Rig::restarted(files.clone());
    let prior = files.bytes.lock().unwrap().clone();
    let before = written(&restarted);
    assert_eq!(
        reply(&restarted.request(mode(4, 0)).await),
        (2, "Status is not initialized.")
    );
    restarted.get().await;
    assert_eq!(reply(&restarted.request(mode(5, 0)).await), (0, ALREADY));
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    assert_eq!(saved(&files), json!([0, true, 1]));
    assert_eq!(written(&restarted), before);
    restarted.stop().await;
}

/// Before the first publication the policy arm is refused as its
/// neighbours are, so taking the keyboard back cannot save a mode that no
/// status publishes.
#[tokio::test]
async fn the_mode_is_not_saved_before_the_first_publication() {
    let files = files_with(1, true, 1);
    let rig = Rig::new(files.clone());
    let prior = files.bytes.lock().unwrap().clone();
    let before = written(&rig);
    assert_eq!(
        reply(&rig.request(mode(1, 0)).await),
        (2, "Status is not initialized.")
    );
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    assert_eq!(saved(&files), json!([1, true, 1]));
    assert_eq!(written(&rig), before);
    rig.get().await;
    assert_eq!(reply(&rig.request(mode(2, 0)).await), (0, SAVED));
    assert_eq!(saved(&files), json!([0, true, 1]));
    rig.stop().await;
}

/// Managed refuses delegation without a LampArray before it compares the
/// saved mode, so even a keyboard already delegated is refused, and nothing
/// is read or written.
#[tokio::test]
async fn delegation_needs_a_lamp_array_before_the_saved_mode_is_compared() {
    for saved_mode in [0, 1] {
        let files = files_with(saved_mode, false, 0);
        let rig = Rig::new(files.clone());
        verify(&rig).await;
        let prior = files.bytes.lock().unwrap().clone();
        let before = written(&rig);
        // The rig counts preference reads with the triggers.
        #[cfg(feature = "service-profile-triggers-v1")]
        let reads = files.preferences_reads.load(Ordering::Acquire);
        let response = rig.request(mode(1, 1)).await;
        assert_eq!(reply(&response), (2, UNAVAILABLE_WDL), "{saved_mode}");
        assert_eq!(*files.bytes.lock().unwrap(), prior);
        #[cfg(feature = "service-profile-triggers-v1")]
        assert_eq!(
            files.preferences_reads.load(Ordering::Acquire),
            reads,
            "the refusal reads no preferences"
        );
        assert_eq!(written(&rig), before);
        rig.stop().await;
    }
}

/// Managed compares its in-memory preferences, which hold its defaults
/// while the configuration is quarantined, so a fenced aggregate replies
/// "already" and is left as it is.
#[tokio::test]
async fn a_quarantined_configuration_is_left_as_it_is() {
    let files = files_with(1, false, 0);
    let rig = Rig::new(files.clone());
    verify(&rig).await;
    files
        .bytes
        .lock()
        .unwrap()
        .insert(RECORD.into(), b"{}".to_vec());
    let prior = files.bytes.lock().unwrap().clone();
    let before = written(&rig);
    assert_eq!(reply(&rig.request(mode(1, 0)).await), (0, ALREADY));
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    assert_eq!(written(&rig), before);
    rig.stop().await;
}

/// A caller outside the control session is closed without a reply and
/// saves nothing, as every native mutation is.
#[tokio::test]
async fn only_the_control_session_takes_the_keyboard_back() {
    let files = files_with(1, false, 0);
    let rig = Rig::new(files.clone());
    verify(&rig).await;
    let prior = files.bytes.lock().unwrap().clone();
    let before = written(&rig);
    let other = Caller { session: 8, ..USER };
    assert!(exchange_as(&rig, &mode(1, 0), other).await.is_empty());
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    assert_eq!(saved(&files), json!([1, false, 0]));
    assert_eq!(written(&rig), before);
    rig.stop().await;
}

/// The runtime keeps its own session gate behind the dispatcher's, which
/// closes these callers first: a caller outside the control session, or not
/// interactive, is refused before the capture and saves nothing.
#[tokio::test]
async fn the_runtime_refuses_a_caller_outside_the_control_session() {
    use crate::installed::readiness::thermal_mutation::LightingPolicyRequest;
    use openblade_domain::lighting_policy::ControlMode;
    const ACTIVE_USER: &str = "The active interactive Windows user is required.";
    let files = files_with(1, false, 0);
    let rig = Rig::new(files.clone());
    let prior = files.bytes.lock().unwrap().clone();
    let before = written(&rig);
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    let view = crate::service_status::LightingView::default;
    for caller in [
        Caller {
            control_session: Some(9),
            ..USER
        },
        Caller {
            logon: Logon::RemoteInteractive,
            ..USER
        },
    ] {
        let request = LightingPolicyRequest::ControlMode(ControlMode::OpenBlade);
        let (outcome, changed) = rig
            .runtime
            .lighting_policy(&mailbox, caller, SID, request, &view)
            .await
            .unwrap();
        assert_eq!(
            (outcome.status, outcome.message.as_str(), changed),
            (2, ACTIVE_USER, false)
        );
    }
    assert_eq!(*files.bytes.lock().unwrap(), prior);
    assert_eq!(written(&rig), before);
    rig.stop().await;
}

/// Managed records a saved control mode in the diagnostic history
/// (`history.RecordSummary(Stored, message)`); an unchanged mode returns
/// before it and records nothing.
#[cfg(feature = "service-diagnostics-export-v1")]
#[tokio::test]
async fn a_saved_mode_is_recorded_in_the_history() {
    let files = files_with(1, false, 0);
    let rig = Rig::new(files.clone());
    verify(&rig).await;
    let history = rig.runtime.diagnostic_history();
    let before = history.snapshot().unwrap().results.len();
    assert_eq!(reply(&rig.request(mode(1, 0)).await), (0, SAVED));
    assert_eq!(reply(&rig.request(mode(2, 0)).await), (0, ALREADY));
    let recorded: Vec<(String, String, String, Option<String>)> =
        history.snapshot().unwrap().results[before..]
            .iter()
            .map(|r| {
                (
                    r.subsystem.clone(),
                    r.action.clone(),
                    r.status.clone(),
                    r.detail.clone(),
                )
            })
            .collect();
    assert_eq!(
        recorded,
        [(
            "Service".to_owned(),
            "Reconcile".to_owned(),
            "Stored".to_owned(),
            Some(SAVED.to_owned()),
        )]
    );
    rig.stop().await;
}

/// The control mode takes the device-free preferences capture, as managed
/// admits it with the active session and an admitted configuration: a
/// competing controller, which refuses every write capture, refuses neither
/// the unchanged mode nor the switch back from Windows Dynamic Lighting.
#[tokio::test]
async fn a_competing_controller_does_not_refuse_the_control_mode() {
    for (saved_mode, expected) in [(0, ALREADY), (1, SAVED)] {
        let files = files_with(saved_mode, true, 1);
        let rig = Rig::new(files.clone());
        rig.get().await;
        rig.custody.controller.store(true, Ordering::Release);
        let before = written(&rig);
        assert_eq!(
            reply(&rig.request(mode(1, 0)).await),
            (0, expected),
            "{saved_mode}"
        );
        assert_eq!(saved(&files), json!([0, true, 1]), "{saved_mode}");
        assert_eq!(written(&rig), before, "{saved_mode}");
        rig.stop().await;
    }
}

/// An accepted fan request, set and clear, publishes the owner's committed
/// lighting preferences as the next status read does
/// (`Runtime::project_saved_members`), and the inactive publication keeps
/// managed's inactive-session values.
#[tokio::test]
async fn an_accepted_fan_request_publishes_the_lighting_preferences() {
    let files = MemoryFiles::default();
    files.profiles_with(2, Some(2));
    commit_lighting(&files, 1, true, 1);
    let rig = fan_rig_files(0, 0, files);
    rig.get().await;
    let expected = status_row("seeded");
    let publications = rig.source.lock().await.publications().unwrap();
    for (n, fan_mode) in [(101, Some(1)), (102, None)] {
        let revision = publications.borrow().active.revision();
        let fan = rig.request(fan_request(n, fan_mode, 3700)).await;
        assert_eq!(fan["result"]["status"], 1, "{fan}");
        let publication = publications.borrow().clone();
        assert!(publication.active.revision() > revision, "{n}");
        let active = serde_json::to_value(&publication.active).unwrap();
        let inactive = serde_json::to_value(&publication.inactive).unwrap();
        assert_eq!(members(&active), expected["active"], "{n}");
        assert_eq!(members(&inactive), expected["notInteractive"], "{n}");
    }
    rig.stop().await;
}

/// In low power the write capture admits nothing, and the read-only
/// projection still shows the owner's saved lighting preferences beside the
/// saved Fan Stop members (`Runtime::project_saved_read_only`), as managed's
/// status does.
#[cfg(all(
    feature = "service-fan-stop-v1",
    feature = "service-profile-triggers-v1"
))]
#[tokio::test]
async fn the_low_power_status_shows_the_lighting_preferences() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;
    const SUSPEND: u32 = 4;
    let rig = Rig::new(files_with(1, true, 1));
    verify(&rig).await;
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    rig.custody.lifecycle.ingress(POWER, SUSPEND);
    let own = rig.get().await["status"].clone();
    assert!(own["fanStopStatus"].is_object(), "{own}");
    let expected = status_row("seeded");
    assert_eq!(members(&own), expected["active"]);
    assert_eq!(
        members(&inactive_status(&rig).await),
        expected["notInteractive"]
    );
    rig.stop().await;
}

/// Starts the Static renderer, saves a 70% charge limit and arms a
/// temporary full charge on external power: the renderer ownership the
/// status then publishes.
#[cfg(feature = "service-temporary-charge-v1")]
async fn arm_temporary_charge(rig: &Rig) -> Value {
    rig.get().await;
    rig.start_static_renderer().await;
    let limit = battery_request(950, "setBatteryPolicy", json!({"chargeLimitPercent": 70}));
    let limit = rig.request(limit).await;
    assert_eq!(limit["result"]["status"], 1, "{limit}");
    rig.get().await;
    let full = rig
        .request(battery_request(951, "setFullChargeOverride", json!(true)))
        .await;
    assert_eq!(full["result"]["status"], 1, "{full}");
    let owned = published(rig).await["lightingRendererOwnership"].clone();
    assert_ne!(owned, 0);
    owned
}

/// A temporary-charge tick that finds battery power publishes its Windows
/// power observation, then the battery update rebased on it. Both carry the
/// Static renderer and the owner's saved lighting preferences: the
/// observation is decorated before the battery event awaits
/// (`GuardedStatus::observe_power`), and the battery update carries the
/// public facts (`ReadSource::project_public`). The battery update also
/// carries the saved charge limit. The observation does not: the power
/// notice has ended the battery request's capture, so its Battery family is
/// the unprojected one until the battery event admits a capture again.
/// The unverified status lists no refresh rate, so the saved 60 Hz shows as
/// 30 Hz there; the saved override shows that the owner's view is projected.
#[cfg(feature = "service-temporary-charge-v1")]
#[tokio::test]
async fn every_publication_of_a_temporary_charge_tick_keeps_the_owners_status() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;
    let rig = Rig::new(files_with(0, true, 1));
    let owned = arm_temporary_charge(&rig).await;

    let mut publications = rig.source.lock().await.publications().unwrap();
    publications.borrow_and_update();
    // Windows now reports battery power, which changes the metadata and
    // starts the battery-source event.
    rig.port.state.lock().unwrap().actual = 0;
    rig.metadata.store(1, Ordering::Release);
    rig.custody.lifecycle.ingress(POWER, 10);
    // Every publication a subscriber can see while the tick runs.
    let mut seen = Vec::new();
    {
        let tick = rig.process_power_source();
        tokio::pin!(tick);
        loop {
            tokio::select! {
                biased;
                changed = publications.changed() => {
                    changed.unwrap();
                    let active = &publications.borrow_and_update().active;
                    seen.push(serde_json::to_value(active).unwrap());
                }
                result = &mut tick => {
                    result.unwrap();
                    break;
                }
            }
        }
    }
    assert_eq!(seen.len(), 2, "the observation and the battery update");
    let update = &seen[1];
    assert_eq!(update["fullChargeOverride"], false, "{update}");
    assert_eq!(
        update["desiredState"]["battery"]["configuredPolicy"]["chargeLimitPercent"], 70,
        "{update}"
    );
    for (n, status) in seen.iter().enumerate() {
        assert_eq!(status["activePowerSource"], 1, "{n}: {status}");
        assert_eq!(
            members(status),
            json!({
                "lightingRendererOwnership": owned,
                "lightingSuppressions": [],
                "keyboardLightingControlMode": 0,
                "alwaysOverrideExternalLightingChanges": true,
                "lightingRefreshRate": 0,
            }),
            "{n}"
        );
    }
    rig.stop().await;
}

/// A battery update publishes the renderer ownership as it is when it
/// publishes (`ReadSource::project_public`), not as the status it rebases
/// on had it. Here a suspend and resume end the Static renderer without a
/// publication, and the tick's observation finds the metadata unchanged,
/// so nothing decorates the status before the battery update.
#[cfg(all(
    feature = "service-temporary-charge-v1",
    feature = "service-profile-triggers-v1"
))]
#[tokio::test]
async fn a_battery_update_publishes_the_renderer_ownership_as_it_is_now() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;
    const SUSPEND: u32 = 4;
    const RESUME: u32 = 18;
    let rig = Rig::new(files_with(0, true, 1));
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    let owned = arm_temporary_charge(&rig).await;
    // The status already shows battery power.
    rig.metadata.store(1, Ordering::Release);
    rig.get().await;
    let before = published(&rig).await;
    assert_eq!(before["lightingRendererOwnership"], owned, "{before}");
    rig.custody.lifecycle.ingress(POWER, SUSPEND);
    rig.custody.lifecycle.ingress(POWER, RESUME);
    rig.port.state.lock().unwrap().actual = 0;
    rig.custody.lifecycle.ingress(POWER, 10);
    rig.process_power_source().await.unwrap();
    let update = published(&rig).await;
    assert!(
        update["revision"].as_u64() > before["revision"].as_u64(),
        "{update}"
    );
    assert_eq!(update["fullChargeOverride"], false, "{update}");
    assert_eq!(update["lightingRendererOwnership"], 0, "{update}");
    rig.stop().await;
}

/// The renderer ownership is a public fact the runtime projects on every
/// status (`ReadSource::project_public`), not a member of a retained user
/// policy: an accepted fan request, set and clear, replaces that policy, and
/// its own publication and every status after it carry the Static renderer
/// in every view.
#[tokio::test]
async fn an_accepted_fan_request_keeps_the_renderer_ownership() {
    let files = MemoryFiles::default();
    files.profiles_with(2, Some(2));
    commit_lighting(&files, 0, false, 0);
    let rig = fan_rig_files(0, 0, files);
    rig.get().await;
    rig.start_static_renderer().await;
    for (n, fan_mode) in [(101, Some(1)), (102, None)] {
        let fan = rig.request(fan_request(n, fan_mode, 3700)).await;
        assert_eq!(fan["result"]["status"], 1, "{fan}");
        assert_views(&rig, &published(&rig).await, "owned").await;
        for _ in 0..2 {
            let refreshed = rig.get().await["status"].clone();
            assert_views(&rig, &refreshed, "owned").await;
        }
    }
    rig.stop().await;
}

/// A recoverable failure of the owner's policy projection masks the private
/// members of that view only; the ownership it carries is the one every
/// other view carries.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn a_failed_policy_projection_keeps_the_renderer_ownership() {
    let files = files_with(0, false, 0);
    let rig = Rig::new(files.clone());
    rig.start_static_renderer().await;
    let owned = status_row("owned")["active"]["lightingRendererOwnership"].clone();
    assert_ne!(owned, 0);
    files.fail_preferences_read.store(1, Ordering::Release);
    let own = rig.get().await["status"].clone();
    assert_eq!(files.fail_preferences_read.load(Ordering::Acquire), 0);
    assert!(
        own["message"]
            .as_str()
            .unwrap()
            .contains("Saved private policy is unavailable"),
        "{own}"
    );
    assert_eq!(own["lightingRendererOwnership"], owned, "{own}");
    assert_eq!(
        inactive_status(&rig).await["lightingRendererOwnership"],
        owned
    );
    assert_eq!(
        foreign_status(&rig).await["lightingRendererOwnership"],
        owned
    );
    rig.stop().await;
}

/// The preferences capture admits only the session's exact identity
/// (`PreferencesGuard::capture`): another user's SID in the control session,
/// or a session the console no longer holds, is refused before the store is
/// read, and nothing is saved or written.
#[tokio::test]
async fn a_mismatched_identity_refuses_the_control_mode() {
    use crate::installed::readiness::thermal_mutation::LightingPolicyRequest;
    use openblade_domain::lighting_policy::ControlMode;
    for (sid, session) in [(FOREIGN, 7), (SID, 8)] {
        let files = files_with(1, true, 1);
        let rig = Rig::new(files.clone());
        rig.get().await;
        rig.custody
            .current_session
            .store(session, Ordering::Release);
        let prior = files.bytes.lock().unwrap().clone();
        let before = written(&rig);
        let mailbox = MailboxSource::Reader(rig.reader.clone());
        let view = crate::service_status::LightingView::default;
        let request = LightingPolicyRequest::ControlMode(ControlMode::OpenBlade);
        let (outcome, changed) = rig
            .runtime
            .lighting_policy(&mailbox, USER, sid, request, &view)
            .await
            .unwrap();
        assert_eq!((outcome.status, changed), (2, false), "{sid} {session}");
        assert!(
            outcome
                .message
                .starts_with("Saved configuration or the current session is unavailable: "),
            "{sid} {session}: {}",
            outcome.message
        );
        assert_eq!(*files.bytes.lock().unwrap(), prior, "{sid} {session}");
        assert_eq!(written(&rig), before, "{sid} {session}");
        rig.stop().await;
    }
}
