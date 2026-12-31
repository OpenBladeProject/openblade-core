//! The lighting suppression and override policy slice (L4b) through the
//! installed dispatcher on exact RZ09-0581: managed's suppression ladder and
//! replies, a suppressed override writing Off, `forceWrite`, the low-power
//! and external-controller deferrals, the override policy's save, reapply and
//! release, the console display's own suppression, and the rules that clear,
//! adopt and remove the reasons.
use super::lighting_override::{OFF, STATIC_GREEN, frames, lit, sent, set, setters};
use super::lighting_policy::{commit_lighting, published, reply, request, saved, written};
use super::*;

const SUPPRESSED_OFF: &str = "Keyboard lighting was switched off by the lighting power policy.";
const RESTORED: &str = "Keyboard lighting was restored from the current OpenBlade settings.";
const CURRENT: &str = "Lighting power policy state is already current.";
const NOT_ENABLED: &str = "The requested lighting power policy is not enabled.";
const UPDATED: &str = "Lighting power policy state was updated.";
const DEFERRED_EXTERNAL: &str =
    "Lighting power policy state was recorded without changing externally controlled lighting.";
const DELEGATED: &str = "Keyboard lighting is delegated to Windows Dynamic Lighting. OpenBlade did not write the keyboard.";
const ENABLED: &str = "OpenBlade will reapply its last lighting effect after external changes.";
const DISABLED: &str = "OpenBlade will preserve confirmed external lighting changes.";
const PRESERVED: &str = "External lighting changes will be preserved.";
const OVERRIDE_DELEGATED: &str =
    "OpenBlade cannot override external keyboard lighting while control is delegated to Windows.";
const DISPLAY: i32 = 0;
const IDLE: i32 = 1;

/// Profiles whose lighting power policy enables the display-off reason
/// (`display`) and the idle one (`idle`) at every power class, over the
/// committed preferences with `always_override`.
fn files(display: bool, idle: bool, always_override: bool) -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles(1);
    let mut document = files.document("profiles.json");
    for source in ["pluggedIn", "battery", "usbC"] {
        document["profiles"][source]["lightingPowerPolicy"] = json!({
            "turnOffWhenDisplayTurnsOff": display,
            "idleTimeoutMinutes": idle.then_some(5),
        });
    }
    files.put("profiles.json", document);
    commit_lighting(&files, 0, always_override, 0);
    files
}

fn suppression(n: u8, reason: i32, suppressed: bool) -> Value {
    request(
        n,
        "setLightingSuppression",
        json!({"reason": reason, "suppressed": suppressed}),
    )
}

fn override_policy(n: u8, enabled: bool) -> Value {
    request(
        n,
        "setExternalLightingOverridePolicy",
        json!({"enabled": enabled}),
    )
}

async fn suppressions(rig: &Rig) -> Value {
    published(rig).await["lightingSuppressions"].clone()
}

async fn ownership(rig: &Rig) -> Value {
    published(rig).await["lightingRendererOwnership"].clone()
}

/// A suppressed keyboard is switched off, and released it is drawn again from
/// the saved lighting; each reply is managed's and the set is published.
#[tokio::test]
async fn a_suppression_switches_the_keyboard_off_and_its_release_restores_it() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    assert_eq!(ownership(&rig).await, 1);
    let drawn = frames(&rig);

    let off = rig.request(suppression(2, DISPLAY, true)).await;
    assert_eq!(reply(&off), (1, SUPPRESSED_OFF));
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    assert_eq!(suppressions(&rig).await, json!([0]));
    assert_eq!(ownership(&rig).await, 0);
    assert_eq!(frames(&rig), drawn);
    assert_eq!(
        reply(&rig.request(suppression(3, DISPLAY, true)).await),
        (0, CURRENT)
    );

    let on = rig.request(suppression(4, DISPLAY, false)).await;
    assert_eq!(reply(&on), (1, RESTORED));
    assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0);
    assert!(frames(&rig) > drawn);
    assert_eq!(suppressions(&rig).await, json!([]));
    assert_eq!(ownership(&rig).await, 1);
    rig.stop().await;
}

/// A reason the current profile does not enable is refused, and an unset
/// reason asked unset is already current whatever the profile says.
#[tokio::test]
async fn a_suppression_the_profile_does_not_enable_is_refused() {
    let rig = Rig::new(files(false, true, false));
    rig.get().await;
    rig.start_static_renderer().await;
    let before = written(&rig);
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (2, NOT_ENABLED)
    );
    assert_eq!(
        reply(&rig.request(suppression(3, DISPLAY, false)).await),
        (0, CURRENT)
    );
    assert_eq!(suppressions(&rig).await, json!([]));
    assert_eq!(written(&rig), before);
    rig.stop().await;
}

/// An override stored while a reason holds writes Off and no lit frame, and
/// the intent it stored is the one the release draws.
#[tokio::test]
async fn an_override_stored_while_suppressed_writes_off() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (1, SUPPRESSED_OFF)
    );
    let drawn = frames(&rig);
    let (status, message) = set(&rig, 3, Some(STATIC_GREEN), 1).await;
    assert_eq!(status, 1, "{message}");
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    assert_eq!(frames(&rig), drawn);
    assert_eq!(ownership(&rig).await, 0);

    assert_eq!(
        reply(&rig.request(suppression(4, DISPLAY, false)).await),
        (1, RESTORED)
    );
    assert!(frames(&rig) > drawn);
    rig.stop().await;
}

/// `forceWrite` skips only the shortcut that ends a write whose baseline
/// already matches: an Off the keyboard already reads is written and read
/// back, though no setter that its target does not need is sent.
#[tokio::test]
async fn force_skips_only_the_unchanged_shortcut() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    lit(&rig, [0, 1, 0]);
    // Classifies power, as any lighting job does.
    assert_eq!(set(&rig, 1, Some(OFF), 1).await.0, 1);
    let before = sent(&rig).len();
    let setters_before = setters(&rig);
    let off = rig.request(suppression(2, DISPLAY, true)).await;
    assert_eq!(reply(&off), (1, SUPPRESSED_OFF));
    assert_eq!(setters(&rig), setters_before, "no needless setter");
    assert!(
        sent(&rig).len() - before >= 4,
        "the forced job reads its write back"
    );
    rig.stop().await;
}

/// `force` applies only on the aggregate edge or when a write is owed: a
/// second reason beside the first changes the set and writes nothing.
#[tokio::test]
async fn a_second_reason_is_recorded_without_a_write() {
    let rig = Rig::new(files(true, true, false));
    rig.get().await;
    rig.start_static_renderer().await;
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (1, SUPPRESSED_OFF)
    );
    let before = written(&rig);
    assert_eq!(
        reply(&rig.request(suppression(3, IDLE, true)).await),
        (0, UPDATED)
    );
    assert_eq!(suppressions(&rig).await, json!([0, 1]));
    assert_eq!(
        reply(&rig.request(suppression(4, DISPLAY, false)).await),
        (0, UPDATED)
    );
    assert_eq!(suppressions(&rig).await, json!([1]));
    assert_eq!(written(&rig), before);
    // The last reason leaving is the edge that restores.
    assert_eq!(
        reply(&rig.request(suppression(5, IDLE, false)).await),
        (1, RESTORED)
    );
    rig.stop().await;
}

/// Another controller's presence records the change as a yield does, owes
/// the write, and the first request after it leaves applies it.
#[tokio::test]
async fn a_competing_controller_records_the_change_and_owes_the_write() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    rig.custody.controller.store(true, Ordering::Release);
    let before = written(&rig);
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (0, DEFERRED_EXTERNAL)
    );
    assert_eq!(suppressions(&rig).await, json!([0]));
    assert_eq!(written(&rig), before);

    rig.custody.controller.store(false, Ordering::Release);
    assert_eq!(
        reply(&rig.request(suppression(3, DISPLAY, true)).await),
        (1, SUPPRESSED_OFF)
    );
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    assert_eq!(
        reply(&rig.request(suppression(4, DISPLAY, true)).await),
        (0, CURRENT)
    );
    rig.stop().await;
}

/// The request needs the active interactive user and a saved delegation
/// refuses it before the ladder.
#[tokio::test]
async fn a_delegated_keyboard_refuses_the_suppression() {
    let files = files(true, false, false);
    commit_lighting(&files, 1, false, 0);
    let rig = Rig::new(files);
    rig.get().await;
    let before = written(&rig);
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (2, DELEGATED)
    );
    assert_eq!(suppressions(&rig).await, json!([]));
    assert_eq!(written(&rig), before);
    rig.stop().await;
}

/// Enabling the override policy saves it and reapplies the desired lighting
/// with `forceWrite`; managed's status message is published.
#[tokio::test]
async fn enabling_the_override_policy_saves_it_and_reapplies_the_lighting() {
    let files = files(false, false, false);
    let rig = Rig::new(files.clone());
    rig.get().await;
    rig.start_static_renderer().await;
    let drawn = frames(&rig);
    let enabled = rig.request(override_policy(2, true)).await;
    assert_eq!(reply(&enabled).0, 1, "{enabled}");
    assert_eq!(saved(&files), json!([0, true, 0]));
    assert_eq!(frames(&rig), drawn, "managed retains an unchanged renderer");
    let status = published(&rig).await;
    assert_eq!(status["alwaysOverrideExternalLightingChanges"], true);
    assert!(status["message"].as_str().unwrap().starts_with(ENABLED));
    rig.stop().await;
}

/// Disabling saves the preference and writes nothing; with another
/// controller present the renderer is released.
#[tokio::test]
async fn disabling_the_override_policy_releases_the_renderer_beside_a_controller() {
    let files = files(false, false, true);
    let rig = Rig::new(files.clone());
    rig.get().await;
    rig.start_static_renderer().await;
    let before = written(&rig);
    let disabled = rig.request(override_policy(2, false)).await;
    assert_eq!(reply(&disabled), (0, PRESERVED));
    assert_eq!(saved(&files), json!([0, false, 0]));
    assert!(
        published(&rig).await["message"]
            .as_str()
            .unwrap()
            .starts_with(DISABLED)
    );
    assert_eq!(written(&rig), before);
    assert_eq!(ownership(&rig).await, 1, "no controller: nothing released");

    assert_eq!(reply(&rig.request(override_policy(3, true)).await).0, 1);
    rig.custody.controller.store(true, Ordering::Release);
    let disabled = rig.request(override_policy(4, false)).await;
    assert_eq!(reply(&disabled), (0, PRESERVED));
    assert_eq!(ownership(&rig).await, 0);
    rig.stop().await;
}

/// Enabling while Windows owns the keyboard is refused and saves nothing;
/// disabling is admitted.
#[tokio::test]
async fn the_override_policy_cannot_be_enabled_while_delegated() {
    let files = files(false, false, false);
    commit_lighting(&files, 1, false, 0);
    let rig = Rig::new(files.clone());
    rig.get().await;
    assert_eq!(
        reply(&rig.request(override_policy(2, true)).await),
        (2, OVERRIDE_DELEGATED)
    );
    assert_eq!(saved(&files), json!([1, false, 0]));
    assert_eq!(
        reply(&rig.request(override_policy(3, false)).await),
        (0, PRESERVED)
    );
    rig.stop().await;
}
/// Asking for the saved value again replies as managed does and leaves the
/// saved preference as it is.
/// quarantined: managed's refusal, and the saved value is untouched.
#[tokio::test]
async fn an_unchanged_override_policy_publishes_nothing_new() {
    let files = files(false, false, true);
    let rig = Rig::new(files.clone());
    rig.get().await;
    rig.start_static_renderer().await;
    let prior = published(&rig).await["revision"].clone();
    let again = rig.request(override_policy(2, false)).await;
    assert_eq!(reply(&again), (0, PRESERVED));
    let again = rig.request(override_policy(3, false)).await;
    assert_eq!(reply(&again), (0, PRESERVED));
    assert!(published(&rig).await["revision"].as_i64() >= prior.as_i64());
    rig.stop().await;
}

/// A display-off report is adopted once the destination profile enables the
/// policy, and a profile that no longer enables a reason removes it.
#[tokio::test]
async fn adoption_and_removal_follow_the_profile() {
    use openblade_domain::lighting_policy::SuppressionReason;
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    let table = || rig.runtime.suppressions_for_tests();
    assert!(!rig.runtime.suppressed_for_tests(&rig.storage, Some(0)));
    // Nothing reported: nothing adopted.
    assert!(!table().contains(SuppressionReason::DisplayOff));
    rig.runtime.report_display_for_tests(false);
    assert!(rig.runtime.suppressed_for_tests(&rig.storage, Some(0)));
    assert_eq!(
        table().reasons().collect::<Vec<_>>(),
        [SuppressionReason::DisplayOff]
    );
    rig.stop().await;

    let rig = Rig::new(files(false, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    rig.runtime.report_display_for_tests(false);
    assert!(!rig.runtime.suppressed_for_tests(&rig.storage, Some(0)));
    assert!(table_empty(&rig));
    rig.stop().await;
}

fn table_empty(rig: &Rig) -> bool {
    !rig.runtime.suppressions_for_tests().any()
}

const PENDING: &str =
    "Lighting was not written because OpenBlade must confirm the current laptop state first.";
const MEMBERS: [&str; 6] = [
    "lightingSuppressions",
    "lightingRendererOwnership",
    "keyboardLightingControlMode",
    "alwaysOverrideExternalLightingChanges",
    "lightingRefreshRate",
    "message",
];

/// Every L4b writer takes the lighting doubt gate: a latched doubt is
/// resolved by a read and never written over, the reply is managed's pending
/// refusal, and the table keeps the change without owing a write.
#[tokio::test]
async fn a_suppression_under_a_latched_doubt_writes_nothing() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    let before = setters(&rig);
    rig.runtime.latch_lighting_for_tests();
    let refused = rig.request(suppression(2, DISPLAY, true)).await;
    assert_eq!(reply(&refused), (2, PENDING));
    assert_eq!(setters(&rig), before);
    assert!(!rig.runtime.lighting_latched_for_tests(), "a complete read");
    assert_eq!(suppressions(&rig).await, json!([0]));
    assert!(!rig.runtime.suppressions_for_tests().write_pending());
    rig.stop().await;
}

#[tokio::test]
async fn enabling_the_override_policy_under_a_latched_doubt_writes_nothing() {
    let files = files(false, false, false);
    let rig = Rig::new(files.clone());
    rig.get().await;
    rig.start_static_renderer().await;
    let before = setters(&rig);
    let drawn = frames(&rig);
    rig.runtime.latch_lighting_for_tests();
    let refused = rig.request(override_policy(2, true)).await;
    assert_eq!(reply(&refused), (2, PENDING));
    assert_eq!((setters(&rig), frames(&rig)), (before, drawn));
    assert_eq!(saved(&files), json!([0, true, 0]), "the preference is kept");
    assert!(!rig.runtime.lighting_latched_for_tests());
    rig.stop().await;
}

/// A locked console is not refused by managed; native records the change and
/// owes the write, which the next request after the unlock applies. The
/// restore slice writes it (`lighting_restore::a_locked_console_session_writes_its_suppression`).
#[cfg(not(feature = "service-lighting-restore-v1"))]
#[tokio::test]
async fn a_locked_console_records_the_change_and_owes_the_write() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    rig.custody.console_locked.store(true, Ordering::Release);
    let before = written(&rig);
    let deferred = rig.request(suppression(2, DISPLAY, true)).await;
    assert_eq!(reply(&deferred).0, 0, "{deferred}");
    assert!(reply(&deferred).1.contains("next policy request writes it"));
    assert_eq!(suppressions(&rig).await, json!([0]));
    assert_eq!(written(&rig), before);
    rig.custody.console_locked.store(false, Ordering::Release);
    assert_eq!(
        reply(&rig.request(suppression(3, DISPLAY, true)).await),
        (1, SUPPRESSED_OFF)
    );
    rig.stop().await;
}

/// A suppressed override takes the same projection as the apply: with the
/// semantic admission withheld nothing is written.
#[tokio::test]
async fn a_suppressed_override_needs_the_semantic_admission_too() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (1, SUPPRESSED_OFF)
    );
    rig.runtime.withhold_lighting_approval_for_tests();
    let before = setters(&rig);
    let stored = set(&rig, 3, Some(STATIC_GREEN), 1).await;
    assert_ne!(stored.0, 1, "{stored:?}");
    assert_eq!(setters(&rig), before);
    rig.stop().await;
}

/// A profile save that disables the last held reason restores the lighting
/// through the real save hook, and managed's reply stands when it applies.
#[tokio::test]
async fn a_profile_save_restores_the_lighting_it_released() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (1, SUPPRESSED_OFF)
    );
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    for source in ["pluggedIn", "battery", "usbC"] {
        profiles[source]["lightingPowerPolicy"]["turnOffWhenDisplayTurnsOff"] = json!(false);
    }
    let drawn = frames(&rig);
    let saved = rig
        .request(json!({"operation":"updateProfiles","version":95,"requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000009","profiles":profiles}))
        .await;
    assert_eq!(saved["result"]["status"], 0, "{saved}");
    assert_eq!(suppressions(&rig).await, json!([]));
    assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0);
    assert!(frames(&rig) > drawn);
    rig.stop().await;
}

/// The restore takes the gate too: under a latched doubt it writes nothing
/// and the reply says the profiles were stored.
#[tokio::test]
async fn a_profile_save_restore_under_a_latched_doubt_writes_nothing() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (1, SUPPRESSED_OFF)
    );
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    for source in ["pluggedIn", "battery", "usbC"] {
        profiles[source]["lightingPowerPolicy"]["turnOffWhenDisplayTurnsOff"] = json!(false);
    }
    let before = setters(&rig);
    rig.runtime.latch_lighting_for_tests();
    let saved = rig
        .request(json!({"operation":"updateProfiles","version":95,"requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000009","profiles":profiles}))
        .await;
    let (status, message) = reply(&saved);
    assert_eq!(status, 0, "{saved}");
    assert!(message.starts_with("Profiles were stored. Lighting restore result: "));
    assert!(message.ends_with(PENDING), "{message}");
    assert_eq!(setters(&rig), before);
    rig.stop().await;
}

/// A fresh Service has classified no power, so the profile's policy reads as
/// disabled until a job classifies it (the documented window).
#[tokio::test]
async fn before_any_classification_an_enabled_reason_reads_as_not_enabled() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (2, NOT_ENABLED)
    );
    rig.stop().await;
}

/// Each new request's publication is the status the next read returns, in
/// the owner's, another user's and the inactive view.
#[tokio::test]
async fn a_suppression_publication_equals_the_next_status_read() {
    let rig = Rig::new(files(true, false, true));
    rig.get().await;
    rig.start_static_renderer().await;
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await).0,
        1
    );
    let published = published(&rig).await;
    let read = rig.get().await["status"].clone();
    for member in &MEMBERS[..5] {
        assert_eq!(published[*member], read[*member], "{member}");
    }
    assert_eq!(read["lightingSuppressions"], json!([0]));
    for view in [
        super::lighting_policy::foreign_status(&rig).await,
        super::lighting_policy::inactive_status(&rig).await,
    ] {
        assert_eq!(view["lightingSuppressions"], json!([0]));
        assert_eq!(
            view["lightingRendererOwnership"],
            published["lightingRendererOwnership"]
        );
    }
    rig.stop().await;
}

/// A pending one-shot record pauses the suppression apply before any read,
/// and a fenced guardian startup does the same; the change is kept.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[tokio::test]
async fn a_pending_one_shot_record_pauses_the_suppression_apply() {
    use super::one_shot::{PAUSED, pend};
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    pend(&rig).await;
    let before = setters(&rig);
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (2, PAUSED)
    );
    assert_eq!(setters(&rig), before);
    assert_eq!(suppressions(&rig).await, json!([0]));
    rig.stop().await;
}

#[cfg(feature = "service-fan-stop-v1")]
#[tokio::test]
async fn a_fenced_startup_pauses_the_suppression_apply_and_the_policy_reapply() {
    use crate::service_status::fan_stop::RECOVERY;
    use openblade_domain::fan_stop::reservation::StartupDisposition;
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    super::fan_stop::fence(&rig, StartupDisposition::Unresolved);
    let before = setters(&rig);
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (2, RECOVERY)
    );
    assert_eq!(
        reply(&rig.request(override_policy(3, true)).await),
        (2, RECOVERY)
    );
    assert_eq!(setters(&rig), before);
    rig.stop().await;
}

const STORED_ONLY: &str = openblade_domain::profile_set::update::STORED_MESSAGE;
const FLAGGED: &str = r#"{"effect":1,"color":{"red":71,"green":225,"blue":12},"brightness":10,"parameters":{"kind":"static","color":{"red":71,"green":225,"blue":12}},"logoMode":null,"controlsKeyboardEffect":true}"#;
const STORED_FLAGGED: &str = "Lighting override intent was stored. Hardware result: Lighting value is not supported by the verified capability table.";
const NOT_SUPPORTED: &str = "Lighting value is not supported by the verified capability table.";
const UNCLASSIFIED: &str = "Hardware application was not confirmed. The external power adapter could not be classified; lighting power policy writes are blocked.";

fn save_request(n: u8, profiles: &Value) -> Value {
    json!({"operation":"updateProfiles","version":95,"requestId":format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}"),"profiles":profiles})
}

/// The saved profiles with the display-off policy turned off at every class.
fn without_display_policy(rig: &Rig) -> Value {
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    for source in ["pluggedIn", "battery", "usbC"] {
        profiles[source]["lightingPowerPolicy"]["turnOffWhenDisplayTurnsOff"] = json!(false);
    }
    profiles
}

/// A save that restores the lighting publishes what the restore confirmed,
/// as the suppression release and the tick do: the next status read and the
/// save's publication agree, and both match the release's.
#[tokio::test]
async fn a_profile_save_restore_publishes_what_it_confirmed() {
    let confirmed = |release: bool| async move {
        let rig = Rig::new(files(true, false, false));
        rig.get().await;
        assert_eq!(rig.set(90, value(2, 1)).await["result"]["status"], 1);
        rig.start_static_renderer().await;
        assert_eq!(
            reply(&rig.request(suppression(2, DISPLAY, true)).await),
            (1, SUPPRESSED_OFF)
        );
        let request = if release {
            suppression(3, DISPLAY, false)
        } else {
            save_request(3, &without_display_policy(&rig))
        };
        assert_eq!(
            reply(&rig.request(request).await).0,
            if release { 1 } else { 0 }
        );
        assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0);
        let published = published(&rig).await;
        let read = rig.get().await["status"].clone();
        for member in ["lighting", "logoLighting"] {
            assert_eq!(
                published["confirmedState"][member], read["confirmedState"][member],
                "{member}"
            );
        }
        assert_eq!(published["lightingRendererOwnership"], 1);
        rig.stop().await;
        published["confirmedState"].clone()
    };
    let saved = confirmed(false).await;
    assert_eq!(
        saved["lighting"],
        Value::Null,
        "the suppression's Off lingers"
    );
    assert_eq!(saved["lighting"], confirmed(true).await["lighting"]);
}

/// Managed restores only at PluggedIn, Battery or UsbC: on an adapter that
/// fresh evidence does not admit as a class the save replies for the stored
/// profiles alone and leaves the keyboard as it is.
#[tokio::test]
async fn a_profile_save_does_not_restore_on_an_unclassified_adapter() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await).0,
        1
    );
    rig.port.state.lock().unwrap().power_status = 3;
    let before = setters(&rig);
    let saved = rig
        .request(save_request(3, &without_display_policy(&rig)))
        .await;
    assert_eq!(reply(&saved), (0, STORED_ONLY));
    assert_eq!(setters(&rig), before);
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    assert!(!rig.runtime.suppressions_for_tests().any());
    rig.stop().await;
}

/// A suppression on an adapter that cannot be classified replies managed's
/// unclassified refusal and records nothing.
#[tokio::test]
async fn a_suppression_on_an_unclassified_adapter_is_refused() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    rig.port.state.lock().unwrap().windows_on_battery = Some(None);
    let before = setters(&rig);
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await),
        (2, UNCLASSIFIED)
    );
    assert_eq!(setters(&rig), before);
    assert!(!rig.runtime.suppressions_for_tests().any());
    rig.stop().await;
}

/// A reapply that fails after the policy was saved keeps the saved policy
/// and managed's prefix.
#[tokio::test]
async fn a_failed_reapply_keeps_the_saved_policy_and_the_prefix() {
    let files = files(false, false, false);
    let rig = Rig::new(files.clone());
    lit(&rig, [0xc5, 1, 0]);
    assert_eq!(set(&rig, 2, Some(OFF), 1).await.0, 1);
    // The keyboard is lit again, so the reapply's Off needs a setter, whose
    // reply times out.
    lit(&rig, [0xc5, 1, 0]);
    {
        let mut state = rig.port.state.lock().unwrap();
        let sent = state.lighting_sent.iter().filter(|sent| sent.2).count();
        state.lighting_timeout = Some(sent + 1);
    }
    let enabled = rig.request(override_policy(3, true)).await;
    rig.port.state.lock().unwrap().lighting_timeout = None;
    let (status, message) = reply(&enabled);
    assert_eq!(status, 3, "{message}");
    assert!(
        message.starts_with(openblade_domain::lighting_policy::REAPPLY_FAILED),
        "{message}"
    );
    assert_eq!(saved(&files), json!([0, true, 0]));
    rig.stop().await;
}

/// A suppression switches the keyboard off whatever the desired lighting is:
/// managed keeps the effect-controlling flag on the projection, which this
/// model refuses, so the projection is the unflagged Off. The restore writes
/// the desired lighting itself and keeps the refusal for a flagged one.
#[tokio::test]
async fn a_suppression_switches_a_flagged_lighting_off_and_its_restore_is_refused() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    // The flagged intent is stored, and its hardware result is the refusal.
    let stored = set(&rig, 2, Some(FLAGGED), 1).await;
    assert_eq!(
        (stored.0, stored.1.as_str()),
        (2, STORED_FLAGGED),
        "{stored:?}"
    );
    assert_eq!(
        reply(&rig.request(suppression(3, DISPLAY, true)).await),
        (1, SUPPRESSED_OFF)
    );
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    let released = rig.request(suppression(4, DISPLAY, false)).await;
    assert_eq!(reply(&released), (2, NOT_SUPPORTED));
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    rig.stop().await;
}

/// A save is paced as a recipe, not a frame: on a slow device its restore
/// still applies, as the suppression release does.
#[tokio::test]
async fn a_profile_save_restore_is_paced_as_a_recipe() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await).0,
        1
    );
    rig.port.state.lock().unwrap().latency = Some(Duration::from_millis(100));
    let saved = rig
        .request(save_request(3, &without_display_policy(&rig)))
        .await;
    rig.port.state.lock().unwrap().latency = None;
    assert_eq!(reply(&saved), (0, STORED_ONLY));
    assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0);
    rig.stop().await;
}

/// Every lighting writer takes the explicit fence of a startup the guardian
/// has not resolved, with a latched doubt too (which resolves read-only
/// elsewhere, but not under the fence): no read and no setter, each reply the
/// fence's.
#[cfg(feature = "service-fan-stop-v1")]
#[tokio::test]
async fn a_fenced_startup_pauses_every_lighting_writer_whatever_the_doubt() {
    use crate::service_status::fan_stop::RECOVERY;
    use openblade_domain::fan_stop::reservation::StartupDisposition;
    for latched in [false, true] {
        for writer in ["release", "enable", "save", "step"] {
            let rig = Rig::new(files(true, false, false));
            rig.get().await;
            rig.start_static_renderer().await;
            assert_eq!(
                reply(&rig.request(suppression(2, DISPLAY, true)).await).0,
                1
            );
            super::fan_stop::fence(&rig, StartupDisposition::Unresolved);
            if latched {
                rig.runtime.latch_lighting_for_tests();
            }
            let (before, reports) = (setters(&rig), sent(&rig).len());
            let request = match writer {
                "release" => suppression(3, DISPLAY, false),
                "enable" => override_policy(4, true),
                "save" => save_request(5, &without_display_policy(&rig)),
                _ => {
                    json!({"operation":"stepKeyboardBrightness","version":95,"requestId":"cccccccc-bbbb-cccc-dddd-000000000001","direction":1,"lifetime":0})
                }
            };
            let answered = rig.request(request).await;
            let (status, message) = reply(&answered);
            let case = format!("{writer} latched={latched}");
            if writer == "save" {
                assert_eq!(status, 0, "{case}");
                assert_eq!(
                    message,
                    format!("Profiles were stored. Lighting restore result: {RECOVERY}"),
                    "{case}"
                );
            } else {
                assert_eq!((status, message), (2, RECOVERY), "{case}");
            }
            assert_eq!(setters(&rig), before, "{case}: a setter");
            assert_eq!(sent(&rig).len(), reports, "{case}: a read");
            rig.stop().await;
        }
    }
}

/// A pending one-shot record pauses a save's restore as it pauses the other
/// writers: no setter, and the reply carries the pause.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[tokio::test]
async fn a_pending_one_shot_record_pauses_the_profile_save_restore() {
    use super::one_shot::{PAUSED, pend};
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    assert_eq!(
        reply(&rig.request(suppression(2, DISPLAY, true)).await).0,
        1
    );
    pend(&rig).await;
    let (before, reports) = (setters(&rig), sent(&rig).len());
    let saved = rig
        .request(save_request(3, &without_display_policy(&rig)))
        .await;
    let (status, message) = reply(&saved);
    assert_eq!(status, 0, "{saved}");
    assert!(message.ends_with(PAUSED), "{message}");
    assert_eq!(setters(&rig), before);
    assert_eq!(sent(&rig).len(), reports);
    rig.stop().await;
}

/// A write capture that is refused for any reason but a competing
/// controller or a locked session is the request's own refusal: nothing
/// is recorded or owed, so the Agent that retries finds the table as it
/// was. The tick's display report waits for the next evaluation instead.
#[tokio::test]
async fn another_capture_refusal_is_the_requests_own_refusal() {
    let rig = Rig::new(files(true, false, false));
    rig.get().await;
    rig.start_static_renderer().await;
    rig.custody.write_denied.store(true, Ordering::Release);
    let before = setters(&rig);
    let refused = rig.request(suppression(2, DISPLAY, true)).await;
    assert_eq!(reply(&refused).0, 2, "{refused}");
    assert!(!reply(&refused).1.contains("recorded"), "{refused}");
    assert!(!rig.runtime.suppressions_for_tests().any());
    assert!(!rig.runtime.suppressions_for_tests().write_pending());
    rig.custody.write_denied.store(false, Ordering::Release);
    assert_eq!(
        reply(&rig.request(suppression(3, DISPLAY, true)).await),
        (1, SUPPRESSED_OFF)
    );
    assert_eq!(setters(&rig), before + 1);
    rig.stop().await;
}

#[cfg(feature = "service-profile-triggers-v1")]
mod triggers {
    use super::*;
    const POLICY_DEFERRED: &str =
        "The preference was saved. The last lighting effect is not reapplied during standby.";
    const DEFERRED_LOW_POWER: &str = "Lighting power policy state was recorded without a firmware write while the low-power gate is active.";
    use openblade_domain::power_setting::{PBT_POWERSETTINGCHANGE, PowerSetting};
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;

    fn wired(rig: &Rig) {
        let custody = rig.custody.clone();
        rig.runtime
            .read_low_power(move || custody.lifecycle.low_power());
        let custody = rig.custody.clone();
        rig.runtime
            .read_console_display(move || custody.lifecycle.console_display());
        rig.runtime
            .read_console(|| Some((SID.to_owned(), USER.session)));
    }

    /// The first lifecycle tick, with a console user: the Service's own
    /// activation of that user, as `Runtime::native` composes it.
    async fn activate(rig: &Rig) {
        wired(rig);
        activate_wired(rig).await;
    }

    async fn activate_wired(rig: &Rig) {
        let epoch = rig.custody.clone();
        rig.runtime
            .read_admission_epoch(move || epoch.lifecycle.active());
        let custody = rig.custody.clone();
        rig.runtime
            .read_power_generation(move || custody.lifecycle.observe_power_kind(None));
        rig.custody.lifecycle.observe_power_kind(Some(2));
        let reconcile = rig.source.lock().await.reconcile_lifecycle();
        if let Some(reconcile) = reconcile {
            reconcile.await.unwrap();
        }
    }

    fn display(rig: &Rig, level: u32) {
        rig.custody.lifecycle.notice(
            POWER,
            PBT_POWERSETTINGCHANGE,
            Some(PowerSetting::ConsoleDisplay(level)),
        );
    }

    async fn tick(rig: &Rig) {
        let at = Instant::now();
        rig.held(
            HeldClock::Keep,
            Box::pin(async {
                let maintain = rig.source.lock().await.maintain_lighting(at);
                match maintain {
                    Some(maintain) => maintain.await,
                    None => Ok(()),
                }
            }),
        )
        .await
        .unwrap();
    }

    /// The display going off switches the keyboard off and its return
    /// restores it, from the Service's own tick, with no client asking.
    #[tokio::test]
    async fn the_console_display_drives_the_display_off_suppression() {
        let rig = Rig::new(files(true, false, false));
        wired(&rig);
        rig.get().await;
        rig.start_static_renderer().await;
        // The first read is the baseline: it signals nothing.
        display(&rig, 1);
        tick(&rig).await;
        assert!(!rig.runtime.suppressions_for_tests().any());

        display(&rig, 0);
        tick(&rig).await;
        assert!(
            rig.runtime
                .suppressions_for_tests()
                .contains(openblade_domain::lighting_policy::SuppressionReason::DisplayOff)
        );
        assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);

        display(&rig, 1);
        tick(&rig).await;
        assert!(!rig.runtime.suppressions_for_tests().any());
        assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0);
        rig.stop().await;
    }

    /// The display is recorded whatever the policy says, so a profile that
    /// enables the policy later adopts the report.
    #[tokio::test]
    async fn the_display_is_recorded_when_the_profile_keeps_the_keyboard_lit() {
        let rig = Rig::new(files(false, false, false));
        wired(&rig);
        rig.get().await;
        rig.start_static_renderer().await;
        display(&rig, 1);
        tick(&rig).await;
        display(&rig, 0);
        let before = written(&rig);
        tick(&rig).await;
        let table = rig.runtime.suppressions_for_tests();
        assert!(table.display_reported_off() && !table.any());
        assert_eq!(written(&rig), before);
        rig.stop().await;
    }

    /// The low-power gate records the display and nothing else: no request
    /// reaches the keyboard (managed skips the transition).
    #[tokio::test]
    async fn the_display_trigger_is_skipped_in_low_power() {
        let rig = Rig::new(files(true, false, false));
        wired(&rig);
        rig.get().await;
        rig.start_static_renderer().await;
        display(&rig, 1);
        tick(&rig).await;
        rig.custody.lifecycle.ingress(POWER, 4);
        let before = written(&rig);
        display(&rig, 0);
        tick(&rig).await;
        let table = rig.runtime.suppressions_for_tests();
        assert!(table.display_reported_off());
        assert!(!table.any());
        assert_eq!(written(&rig), before);
        rig.stop().await;
    }

    /// A request in low power records the change, owes the write and
    /// touches no device.
    #[tokio::test]
    async fn a_request_in_low_power_records_without_a_write() {
        let rig = Rig::new(files(true, false, false));
        wired(&rig);
        rig.get().await;
        rig.start_static_renderer().await;
        rig.custody.lifecycle.ingress(POWER, 4);
        let before = written(&rig);
        let deferred = rig.request(suppression(2, DISPLAY, true)).await;
        assert_eq!(reply(&deferred), (0, DEFERRED_LOW_POWER));
        assert_eq!(suppressions(&rig).await, json!([0]));
        assert_eq!(written(&rig), before);
        assert!(rig.runtime.suppressions_for_tests().write_pending());
        rig.custody.lifecycle.ingress(POWER, 18);
        // The owed write is applied by the next request.
        assert_eq!(
            reply(&rig.request(suppression(3, DISPLAY, true)).await),
            (1, SUPPRESSED_OFF)
        );
        assert!(!rig.runtime.suppressions_for_tests().write_pending());
        rig.stop().await;
    }

    /// A user activation clears the reasons and what they owe.
    #[tokio::test]
    async fn an_activation_clears_the_suppressions() {
        let rig = Rig::new(files(true, false, false));
        rig.get().await;
        rig.start_static_renderer().await;
        assert_eq!(
            reply(&rig.request(suppression(2, DISPLAY, true)).await),
            (1, SUPPRESSED_OFF)
        );
        // The first lifecycle tick activates the console user.
        activate(&rig).await;
        assert!(!rig.runtime.suppressions_for_tests().any());
        rig.stop().await;
    }

    /// A disable in standby replies as managed does and neither captures nor
    /// releases anything.
    #[tokio::test]
    async fn disabling_the_override_policy_in_low_power_is_preserved() {
        let files = files(false, false, true);
        let rig = Rig::new(files.clone());
        wired(&rig);
        rig.get().await;
        rig.start_static_renderer().await;
        rig.custody.lifecycle.ingress(POWER, 4);
        rig.custody.controller.store(true, Ordering::Release);
        let disabled = rig.request(override_policy(2, false)).await;
        assert_eq!(reply(&disabled), (0, PRESERVED));
        assert_eq!(saved(&files), json!([0, false, 0]));
        rig.stop().await;
    }

    /// The display tick takes the doubt gate too.
    #[tokio::test]
    async fn the_display_tick_under_a_latched_doubt_writes_nothing() {
        let rig = Rig::new(files(true, false, false));
        wired(&rig);
        rig.get().await;
        rig.start_static_renderer().await;
        display(&rig, 1);
        tick(&rig).await;
        let before = setters(&rig);
        rig.runtime.latch_lighting_for_tests();
        display(&rig, 0);
        tick(&rig).await;
        assert_eq!(setters(&rig), before);
        assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0);
        rig.stop().await;
    }

    /// A locked console at the display-off transition keeps the report, and
    /// the write the transition owes is applied by the next request. The
    /// restore slice writes it at the transition
    /// (`lighting_restore::a_display_off_while_locked_is_written`).
    #[cfg(not(feature = "service-lighting-restore-v1"))]
    #[tokio::test]
    async fn a_display_off_while_locked_is_recorded_and_owed() {
        let rig = Rig::new(files(true, false, false));
        wired(&rig);
        rig.get().await;
        rig.start_static_renderer().await;
        display(&rig, 1);
        tick(&rig).await;
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        rig.custody.console_locked.store(true, Ordering::Release);
        display(&rig, 0);
        tick(&rig).await;
        let table = rig.runtime.suppressions_for_tests();
        assert!(table.write_pending() && table.any());
        rig.custody.console_locked.store(false, Ordering::Release);
        assert_eq!(
            reply(&rig.request(suppression(2, DISPLAY, true)).await),
            (1, SUPPRESSED_OFF)
        );
        rig.stop().await;
    }

    /// With the restore slice the console session's own display-off
    /// transition is written while it is locked, at the transition.
    #[cfg(feature = "service-lighting-restore-v1")]
    #[tokio::test]
    async fn a_display_off_while_locked_is_written() {
        let rig = Rig::new(files(true, false, false));
        wired(&rig);
        rig.get().await;
        rig.start_static_renderer().await;
        display(&rig, 1);
        tick(&rig).await;
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        rig.custody.console_locked.store(true, Ordering::Release);
        display(&rig, 0);
        tick(&rig).await;
        let table = rig.runtime.suppressions_for_tests();
        assert!(!table.write_pending() && table.any());
        assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
        rig.stop().await;
    }

    /// A refusal's name, and the switch that starts and ends it.
    type Loss = (&'static str, fn(&Rig, bool));

    /// The adapter cannot be classified, or the write capture is refused:
    /// the two refusals that end a display report before anything was sent.
    const LOSSES: [Loss; 2] = [
        ("unclassified", |rig, lost| {
            rig.port.state.lock().unwrap().windows_on_battery = lost.then_some(None);
        }),
        ("capture", |rig, lost| {
            rig.custody.write_denied.store(lost, Ordering::Release);
        }),
    ];

    /// The keyboard Off at a display-off, with the baseline read before it.
    async fn dark() -> Rig {
        let rig = Rig::new(files(true, false, false));
        wired(&rig);
        rig.get().await;
        rig.start_static_renderer().await;
        display(&rig, 1);
        tick(&rig).await;
        display(&rig, 0);
        tick(&rig).await;
        assert!(rig.runtime.suppressions_for_tests().any());
        assert!(is_dark(&rig));
        rig
    }

    fn is_dark(rig: &Rig) -> bool {
        rig.port.state.lock().unwrap().lighting[0] == 0
    }

    /// `dark`, then a display-on that `lose` refused: the change is recorded,
    /// its write is owed and nothing was written.
    async fn refused_on(name: &str, lose: fn(&Rig, bool)) -> Rig {
        let rig = dark().await;
        lose(&rig, true);
        let before = written(&rig);
        display(&rig, 1);
        tick(&rig).await;
        let table = rig.runtime.suppressions_for_tests();
        assert!(!table.any() && table.write_pending(), "{name}: {table:?}");
        assert_eq!(written(&rig), before, "{name}");
        assert!(is_dark(&rig), "{name}");
        rig
    }

    /// Without the restore slice nothing repeats a refused display report:
    /// the change is recorded, and the next request writes it.
    #[cfg(not(feature = "service-lighting-restore-v1"))]
    #[tokio::test]
    async fn a_refused_display_on_is_recorded_for_the_next_request() {
        for (name, lose) in LOSSES {
            let rig = refused_on(name, lose).await;
            lose(&rig, false);
            assert_eq!(
                reply(&rig.request(suppression(2, DISPLAY, false)).await).0,
                1,
                "{name}"
            );
            assert!(!rig.runtime.suppressions_for_tests().write_pending());
            assert!(!is_dark(&rig), "{name}");
            rig.stop().await;
        }
    }

    /// An Agent request in the same state keeps its reply and records
    /// nothing: the Agent asks again, and the Service owes nothing for it.
    #[tokio::test]
    async fn an_agent_release_on_an_unclassified_adapter_is_only_refused() {
        let rig = dark().await;
        LOSSES[0].1(&rig, true);
        let (before, table) = (setters(&rig), rig.runtime.suppressions_for_tests());
        assert_eq!(
            reply(&rig.request(suppression(2, DISPLAY, false)).await),
            (2, UNCLASSIFIED)
        );
        assert_eq!(rig.runtime.suppressions_for_tests(), table);
        LOSSES[0].1(&rig, false);
        #[cfg(feature = "service-lighting-restore-v1")]
        {
            assert!(!rig.runtime.display_owed_for_tests());
            owed::pass(&rig).await;
        }
        assert_eq!(setters(&rig), before);
        assert!(is_dark(&rig));
        // The Agent's own retry writes it.
        assert_eq!(
            reply(&rig.request(suppression(3, DISPLAY, false)).await).0,
            1
        );
        assert!(!is_dark(&rig));
        rig.stop().await;
    }

    /// The one attempt a refused display report owes, on the restore pass
    /// (managed `ApplyLightingSuppressionDeferredByPowerClassificationAsync`).
    #[cfg(feature = "service-lighting-restore-v1")]
    mod owed {
        use super::*;

        /// One restore cadence of origin ticks.
        pub(super) async fn pass(rig: &Rig) {
            for _ in 0..30 {
                tick(rig).await;
            }
        }

        /// The display comes on while the adapter is unclassified, or the
        /// capture refused. The next pass after that ends lights the keyboard,
        /// once.
        #[tokio::test]
        async fn a_refused_display_on_is_written_by_the_next_pass() {
            for (name, lose) in LOSSES {
                let rig = refused_on(name, lose).await;
                assert!(rig.runtime.display_owed_for_tests(), "{name}");
                lose(&rig, false);
                pass(&rig).await;
                let table = rig.runtime.suppressions_for_tests();
                assert!(!table.any() && !table.write_pending(), "{name}: {table:?}");
                assert!(!rig.runtime.display_owed_for_tests(), "{name}");
                assert!(!is_dark(&rig), "{name}");
                let once = setters(&rig);
                pass(&rig).await;
                assert_eq!(setters(&rig), once, "{name}: written again");
                rig.stop().await;
            }
        }

        /// Still refused at the pass: nothing is written and it stays owed,
        /// for the pass after the refusal ends.
        #[tokio::test]
        async fn a_display_on_still_refused_stays_owed() {
            for (name, lose) in LOSSES {
                let rig = refused_on(name, lose).await;
                let before = written(&rig);
                for _ in 0..3 {
                    pass(&rig).await;
                    assert!(rig.runtime.display_owed_for_tests(), "{name}");
                    assert!(rig.runtime.suppressions_for_tests().write_pending());
                }
                assert_eq!(written(&rig), before, "{name}");
                lose(&rig, false);
                pass(&rig).await;
                assert!(!is_dark(&rig), "{name}");
                assert!(!rig.runtime.display_owed_for_tests(), "{name}");
                rig.stop().await;
            }
        }

        /// The display goes off again before the retry: the attempt follows
        /// the state the table holds then, and the keyboard stays Off.
        #[tokio::test]
        async fn a_display_off_before_the_retry_keeps_the_keyboard_off() {
            for (name, lose) in LOSSES {
                for lost in [true, false] {
                    let rig = refused_on(name, lose).await;
                    lose(&rig, lost);
                    display(&rig, 0);
                    tick(&rig).await;
                    assert!(rig.runtime.suppressions_for_tests().any(), "{name}");
                    assert_eq!(rig.runtime.display_owed_for_tests(), lost, "{name}");
                    lose(&rig, false);
                    pass(&rig).await;
                    let table = rig.runtime.suppressions_for_tests();
                    assert!(table.any() && !table.write_pending(), "{name}: {table:?}");
                    assert!(!rig.runtime.display_owed_for_tests(), "{name}");
                    assert!(is_dark(&rig), "{name}");
                    display(&rig, 1);
                    tick(&rig).await;
                    assert!(!is_dark(&rig), "{name}");
                    rig.stop().await;
                }
            }
        }

        /// The low-power gate raised in between: the attempt stays owed and
        /// sends no lighting report until the gate clears.
        #[tokio::test]
        async fn a_low_power_gate_holds_the_owed_attempt() {
            for (name, lose) in LOSSES {
                let rig = refused_on(name, lose).await;
                lose(&rig, false);
                rig.custody.lifecycle.ingress(POWER, 4);
                let before = sent(&rig).len();
                pass(&rig).await;
                assert_eq!(sent(&rig).len(), before, "{name}");
                assert!(rig.runtime.display_owed_for_tests(), "{name}");
                assert!(is_dark(&rig), "{name}");
                rig.custody.lifecycle.ingress(POWER, 18);
                pass(&rig).await;
                assert!(!is_dark(&rig), "{name}");
                assert!(!rig.runtime.display_owed_for_tests(), "{name}");
                rig.stop().await;
            }
        }

        /// The pass before and after a hold: the attempt stays owed and
        /// nothing is written for it.
        async fn held(hold: fn(&Rig)) {
            let (name, lose) = LOSSES[0];
            let rig = refused_on(name, lose).await;
            lose(&rig, false);
            hold(&rig);
            let before = written(&rig);
            pass(&rig).await;
            assert_eq!(written(&rig), before);
            assert!(
                rig.runtime.display_owed_for_tests(),
                "the attempt was spent"
            );
            rig.stop().await;
        }

        /// A doubt another write latched holds the attempt.
        #[tokio::test]
        async fn a_latched_doubt_holds_the_owed_attempt() {
            held(|rig| rig.runtime.latch_lighting_for_tests()).await;
        }

        /// The writers' pause holds it too.
        #[cfg(feature = "service-fan-stop-v1")]
        #[tokio::test]
        async fn a_writers_pause_holds_the_owed_attempt() {
            use openblade_domain::fan_stop::reservation::StartupDisposition;
            held(|rig| {
                super::super::super::fan_stop::fence(rig, StartupDisposition::Unresolved);
            })
            .await;
        }

        /// The attempt is spent when it is made: a setter that may have been
        /// submitted is not sent again, whatever the passes after it.
        #[tokio::test]
        async fn an_uncertain_owed_attempt_is_not_repeated() {
            let (name, lose) = LOSSES[0];
            let rig = refused_on(name, lose).await;
            lose(&rig, false);
            let before = setters(&rig);
            rig.port.state.lock().unwrap().lighting_timeout = Some(before + 1);
            pass(&rig).await;
            assert_eq!(setters(&rig), before + 1);
            assert!(rig.runtime.lighting_latched_for_tests());
            assert!(!rig.runtime.display_owed_for_tests());
            rig.port.state.lock().unwrap().lighting_timeout = None;
            for _ in 0..3 {
                pass(&rig).await;
            }
            assert_eq!(setters(&rig), before + 1, "the setter was replayed");
            rig.stop().await;
        }

        /// An Agent request that writes the table first makes the owed
        /// attempt, whatever came of it.
        #[tokio::test]
        async fn an_agent_write_spends_the_owed_attempt() {
            for uncertain in [false, true] {
                let (name, lose) = LOSSES[0];
                let rig = refused_on(name, lose).await;
                lose(&rig, false);
                if uncertain {
                    let next = setters(&rig) + 1;
                    rig.port.state.lock().unwrap().lighting_timeout = Some(next);
                }
                let answered = rig.request(suppression(2, DISPLAY, false)).await;
                assert_eq!(reply(&answered).0 == 1, !uncertain);
                rig.port.state.lock().unwrap().lighting_timeout = None;
                assert!(
                    !rig.runtime.display_owed_for_tests(),
                    "uncertain={uncertain}"
                );
                let before = setters(&rig);
                pass(&rig).await;
                pass(&rig).await;
                assert_eq!(setters(&rig), before, "uncertain={uncertain}");
                rig.stop().await;
            }
        }

        /// Another controller makes the attempt yield, which spends it: the
        /// write stays recorded for the next request, as after any yield, and
        /// no pass tries again once the controller is gone.
        #[tokio::test]
        async fn an_owed_attempt_that_yields_is_spent() {
            let (name, lose) = LOSSES[0];
            let rig = refused_on(name, lose).await;
            lose(&rig, false);
            rig.custody.controller.store(true, Ordering::Release);
            let before = setters(&rig);
            pass(&rig).await;
            assert!(!rig.runtime.display_owed_for_tests());
            assert!(rig.runtime.suppressions_for_tests().write_pending());
            rig.custody.controller.store(false, Ordering::Release);
            pass(&rig).await;
            assert_eq!(setters(&rig), before);
            rig.stop().await;
        }

        /// A write an Agent request recorded in low power belongs to the
        /// next request: the pass makes no attempt of its own for it.
        #[tokio::test]
        async fn a_write_an_agent_request_recorded_is_not_attempted() {
            let rig = Rig::new(files(true, false, false));
            wired(&rig);
            rig.get().await;
            rig.start_static_renderer().await;
            rig.custody.lifecycle.ingress(POWER, 4);
            assert_eq!(
                reply(&rig.request(suppression(2, DISPLAY, true)).await),
                (0, DEFERRED_LOW_POWER)
            );
            rig.custody.lifecycle.ingress(POWER, 18);
            let before = setters(&rig);
            pass(&rig).await;
            assert_eq!(setters(&rig), before);
            assert!(rig.runtime.suppressions_for_tests().write_pending());
            assert!(!is_dark(&rig));
            rig.stop().await;
        }

        /// A user activation clears the table, and with it the debt.
        #[tokio::test]
        async fn an_activation_drops_the_owed_attempt() {
            let (name, lose) = LOSSES[0];
            let rig = refused_on(name, lose).await;
            lose(&rig, false);
            activate_wired(&rig).await;
            assert!(!rig.runtime.suppressions_for_tests().write_pending());
            pass(&rig).await;
            assert!(!rig.runtime.display_owed_for_tests());
            rig.stop().await;
        }
    }

    /// A save that changes the active application's thermal intent keeps the
    /// reconciliation's reply, and a restore that is not Applied adds its
    /// result to the message. The reasons are removed after the
    /// reconciliation, so the restore runs where managed's
    /// `activeApplicationIntentChanged` would skip it.
    #[tokio::test]
    async fn a_reconciling_save_keeps_its_reply_and_appends_the_restore_result() {
        // One save, with or without a reason held. The second frame, which only
        // the restore of a held reason draws, fails.
        let save = |held: bool| async move {
            let rig = Rig::new(files(true, false, false));
            rig.get().await;
            rig.start_static_renderer().await;
            if held {
                assert_eq!(
                    reply(&rig.request(suppression(2, DISPLAY, true)).await).0,
                    1
                );
            }
            report_game(&rig).await;
            let mut profiles = without_display_policy(&rig);
            profiles["applicationProfiles"][0]["overrides"]["pluggedIn"]["performance"] = json!(0);
            rig.port.state.lock().unwrap().matrix_fail = Some(2);
            let answered = rig.request(save_request(3, &profiles)).await;
            let saved = (reply(&answered).0, reply(&answered).1.to_owned());
            rig.stop().await;
            saved
        };
        let (status, message) = save(false).await;
        assert_ne!(message, STORED_ONLY, "the control reconciles");
        assert_eq!(status, 1, "the reconciliation applied");
        let (held_status, held_message) = save(true).await;
        // A restore that is not Applied makes the combined reply Stored, as
        // managed's combined result does.
        assert_eq!(held_status, 0);
        assert!(
            held_message.starts_with(&format!(
                "{message} Lighting restore result: Lighting write is indeterminate: "
            )),
            "{held_message}"
        );
    }

    /// A reconciliation that leaves a write in doubt ends the save there, whatever
    /// left it in doubt: no lighting setter follows it, its reply stands, and
    /// the removal stays owed to the Agent's release instead of being lost.
    #[tokio::test]
    async fn a_save_whose_reconciliation_is_in_doubt_restores_nothing() {
        // The knob that leaves the reconciliation's write in doubt, with a
        // doubt latch on the lighting side or without.
        for knob in [
            "corrupt_ack",
            "corrupt_ack+latched",
            "final_read_timeout",
            "mismatch",
        ] {
            let save = |held: bool| async move {
                let rig = Rig::new(files(true, false, false));
                rig.get().await;
                rig.start_static_renderer().await;
                if held {
                    assert_eq!(
                        reply(&rig.request(suppression(2, DISPLAY, true)).await).0,
                        1
                    );
                }
                report_game(&rig).await;
                let mut profiles = without_display_policy(&rig);
                profiles["applicationProfiles"][0]["overrides"]["pluggedIn"]["performance"] =
                    json!(0);
                {
                    let mut state = rig.port.state.lock().unwrap();
                    match knob {
                        "final_read_timeout" => state.final_read_timeout = true,
                        "mismatch" => state.mismatch = true,
                        _ => state.corrupt_ack = Some(state.writes + 1),
                    }
                }
                if knob.ends_with("latched") {
                    rig.runtime.latch_lighting_for_tests();
                }
                let (before, reports) = (setters(&rig), sent(&rig).len());
                let answered = rig.request(save_request(3, &profiles)).await;
                let saved = (reply(&answered).0, reply(&answered).1.to_owned());
                {
                    let mut state = rig.port.state.lock().unwrap();
                    state.corrupt_ack = None;
                    state.final_read_timeout = false;
                    state.mismatch = false;
                }
                let dark = rig.port.state.lock().unwrap().lighting[0] == 0;
                let lighting = (setters(&rig) - before, sent(&rig).len() - reports);
                let table = rig.runtime.suppressions_for_tests();
                rig.stop().await;
                (saved.0, saved.1, dark, lighting, table)
            };
            let (status, message, _, _, plain) = save(false).await;
            assert!(!plain.any() && !plain.write_pending(), "{knob}");
            let (held_status, held_message, dark, lighting, table) = save(true).await;
            assert_eq!((held_status, held_message), (status, message), "{knob}");
            assert!(dark, "{knob}: the restore wrote after an unsettled write");
            assert_eq!(
                lighting.0, 0,
                "{knob}: a lighting setter followed the doubt"
            );
            // The reason is gone, the write it owed is not.
            assert!(!table.any() && table.write_pending(), "{knob}: {table:?}");
        }
    }

    /// A save that is past its deadline once the reconciliation is done does
    /// not wait on a dropped step's worker under the gate: the reply is the
    /// reconciliation's, at the bound, and the restore stays owed.
    #[tokio::test]
    async fn a_save_past_its_deadline_skips_the_restore_and_owes_it() {
        keep_real_clock();
        let rig = Rig::new(files(true, false, false));
        rig.get().await;
        rig.start_static_renderer().await;
        assert_eq!(
            reply(&rig.request(suppression(2, DISPLAY, true)).await).0,
            1
        );
        report_game(&rig).await;
        let mut profiles = without_display_policy(&rig);
        profiles["applicationProfiles"][0]["overrides"]["pluggedIn"]["performance"] = json!(0);
        // The step's worker hands back only after the bound: the watchdog
        // frees it a long time later, or when the test ends.
        let release = Arc::new(AtomicBool::new(false));
        let released = release.clone();
        let once = Arc::new(AtomicBool::new(false));
        rig.port.state.lock().unwrap().on_mutation_retired = Some(Arc::new(move || {
            if !once.swap(true, Ordering::AcqRel) {
                let held = Instant::now();
                while !released.load(Ordering::Acquire)
                    && held.elapsed() < std::time::Duration::from_secs(40)
                {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        }));
        let before = setters(&rig);
        let started = Instant::now();
        // A save that waits for the worker fails here instead of hanging.
        let saved = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            rig.request(save_request(3, &profiles)),
        )
        .await;
        let elapsed = started.elapsed();
        release.store(true, Ordering::Release);
        let saved = saved.expect("the save waited for the worker past 30 s");
        assert!(
            elapsed < std::time::Duration::from_secs(18),
            "the save waited for the worker: {elapsed:?}"
        );
        assert!(
            !reply(&saved).1.contains("Lighting restore result"),
            "{saved}"
        );
        assert_eq!(setters(&rig), before, "a lighting setter followed");
        let table = rig.runtime.suppressions_for_tests();
        assert!(!table.any() && table.write_pending(), "{table:?}");
        rig.port.state.lock().unwrap().on_mutation_retired = None;
        rig.stop().await;
    }

    /// A save in standby that releases the last reason defers the thermal
    /// change and skips the restore before its capture, with no restore result
    /// that would contradict the standby sentence. The removal stays owed, and
    /// the Agent's release after the resume writes it.
    #[tokio::test]
    async fn a_save_in_low_power_skips_the_restore_and_owes_it() {
        let rig = Rig::new(files(true, false, false));
        wired(&rig);
        rig.get().await;
        rig.start_static_renderer().await;
        assert_eq!(
            reply(&rig.request(suppression(2, DISPLAY, true)).await).0,
            1
        );
        report_game(&rig).await;
        let mut profiles = without_display_policy(&rig);
        profiles["applicationProfiles"][0]["overrides"]["pluggedIn"]["performance"] = json!(0);
        rig.custody.lifecycle.ingress(POWER, 4);
        let before = setters(&rig);
        let saved = rig.request(save_request(3, &profiles)).await;
        assert_eq!(reply(&saved).0, 0, "{saved}");
        assert!(reply(&saved).1.contains("after standby"), "{saved}");
        assert!(
            !reply(&saved).1.contains("Lighting restore result"),
            "{saved}"
        );
        assert_eq!(setters(&rig), before, "a lighting setter in standby");
        let table = rig.runtime.suppressions_for_tests();
        assert!(!table.any() && table.write_pending(), "{table:?}");
        rig.custody.lifecycle.ingress(POWER, 18);
        let release = rig.request(suppression(4, DISPLAY, false)).await;
        assert_eq!(reply(&release).0, 1, "{release}");
        assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0);
        assert!(!rig.runtime.suppressions_for_tests().write_pending());
        rig.stop().await;
    }

    /// Beside another controller managed yields before it applies or defers
    /// the restore, so the save removes the reason and owes nothing, in low
    /// power too: a later release finds nothing to write once it has left.
    #[tokio::test]
    async fn a_save_beside_a_controller_owes_no_lighting_restore() {
        for low_power in [false, true] {
            let rig = Rig::new(files(true, false, false));
            wired(&rig);
            rig.get().await;
            rig.start_static_renderer().await;
            assert_eq!(
                reply(&rig.request(suppression(2, DISPLAY, true)).await).0,
                1
            );
            let profiles = without_display_policy(&rig);
            rig.custody.scoped_fresh.store(true, Ordering::Release);
            rig.custody.controller.store(true, Ordering::Release);
            if low_power {
                rig.custody.lifecycle.ingress(POWER, 4);
            }
            let before = setters(&rig);
            let saved = rig.request(save_request(3, &profiles)).await;
            assert_eq!(reply(&saved), (0, STORED_ONLY), "{low_power}");
            let table = rig.runtime.suppressions_for_tests();
            assert!(!table.any() && !table.write_pending(), "{table:?}");
            rig.custody.controller.store(false, Ordering::Release);
            if low_power {
                rig.custody.lifecycle.ingress(POWER, 18);
            }
            let release = rig.request(suppression(4, DISPLAY, false)).await;
            assert_ne!(reply(&release).0, 1, "{release}");
            assert_eq!(setters(&rig), before, "{low_power}");
            rig.stop().await;
        }
    }

    /// A disable in standby replies as managed does, and an enable keeps the
    /// preference without reapplying anything.
    #[tokio::test]
    async fn enabling_the_override_policy_in_low_power_defers_the_reapply() {
        let files = files(false, false, false);
        let rig = Rig::new(files.clone());
        wired(&rig);
        rig.get().await;
        rig.start_static_renderer().await;
        rig.custody.lifecycle.ingress(POWER, 4);
        let before = written(&rig);
        assert_eq!(
            reply(&rig.request(override_policy(2, true)).await),
            (0, POLICY_DEFERRED)
        );
        assert_eq!(saved(&files), json!([0, true, 0]));
        assert_eq!(written(&rig), before);
        rig.stop().await;
    }

    /// A display-off transition under a fenced startup writes and reads
    /// nothing, and the report is kept for the next evaluation.
    #[cfg(feature = "service-fan-stop-v1")]
    #[tokio::test]
    async fn the_display_tick_under_a_fenced_startup_writes_nothing() {
        use openblade_domain::fan_stop::reservation::StartupDisposition;
        for latched in [false, true] {
            let rig = Rig::new(files(true, false, false));
            wired(&rig);
            rig.get().await;
            rig.start_static_renderer().await;
            display(&rig, 1);
            tick(&rig).await;
            super::super::fan_stop::fence(&rig, StartupDisposition::Unresolved);
            if latched {
                rig.runtime.latch_lighting_for_tests();
            }
            let (before, reports) = (setters(&rig), sent(&rig).len());
            display(&rig, 0);
            tick(&rig).await;
            assert_eq!(setters(&rig), before, "latched={latched}: a setter");
            assert_eq!(sent(&rig).len(), reports, "latched={latched}: a read");
            assert!(rig.runtime.suppressions_for_tests().display_reported_off());
            rig.stop().await;
        }
    }
}
