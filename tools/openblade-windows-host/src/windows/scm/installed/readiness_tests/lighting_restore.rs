//! Slice L4e: keyboard lighting ownership and restore on exact RZ09-0581
//! through the installed dispatcher. Managed's yield to a competing
//! controller (G11) at the origin tick and before each request, the periodic
//! restore pass (G12) with its candidate, the Always Override correction, the
//! Faulted recovery folded into the restore candidate, the unmute
//! reconciliation, the lighting latch, the user's override policy admitting
//! automatic writes beside a controller (Q2), and the console session's own
//! automatic writes while it is locked. Every case counts what the rig wrote.
use super::super::lighting_policy::{commit_lighting, published, reply, request, written};
use super::hosted::ambient;
use super::input::{mute, refuse_one_frame, send};
use super::*;
use openblade_domain::lighting_policy::{self as domain, Yield};
use openblade_domain::profile_set::{
    LightingEffect, LightingParameters, LightingSettings, RgbColor,
};

const DISPLAY: i32 = 0;
const SUPPRESSED_OFF: &str = "Keyboard lighting was switched off by the lighting power policy.";
const DEFERRED_EXTERNAL: &str =
    "Lighting power policy state was recorded without changing externally controlled lighting.";
/// Managed's 15 s restore period on the 500 ms origin tick.
const PERIOD: usize = 30;
/// A console session that is not the caller's.
const OTHER_SESSION: u32 = 3;

/// Profiles whose lighting power policy switches the keyboard off with the
/// display, over committed preferences with `always_override`.
fn files(always_override: bool) -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles(1);
    let mut document = files.document("profiles.json");
    for source in ["pluggedIn", "battery", "usbC"] {
        document["profiles"][source]["lightingPowerPolicy"] = json!({
            "turnOffWhenDisplayTurnsOff": true,
            "idleTimeoutMinutes": null,
        });
    }
    files.put("profiles.json", document);
    commit_lighting(&files, 0, always_override, 0);
    files
}

/// The rig with its console user, a published status and a lit keyboard.
async fn rig(always_override: bool) -> Rig {
    let rig = Rig::new(files(always_override));
    rig.runtime
        .read_console(|| Some((SID.to_owned(), USER.session)));
    rig.get().await;
    lit(&rig, [0x40, 1, 0]);
    rig
}

fn suppression(n: u8, suppressed: bool) -> Value {
    request(
        n,
        "setLightingSuppression",
        json!({"reason": DISPLAY, "suppressed": suppressed}),
    )
}

fn override_policy(n: u8, enabled: bool) -> Value {
    request(
        n,
        "setExternalLightingOverridePolicy",
        json!({"enabled": enabled}),
    )
}

/// One origin tick's lighting step at `at`, run as a request's exchange is.
async fn origin(rig: &Rig, at: Instant) {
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

/// One restore period of origin ticks, none of which a keepalive is due at.
async fn period(rig: &Rig) {
    for _ in 0..PERIOD {
        origin(rig, Instant::now()).await;
    }
}

/// A named competing controller, or with `warning` a detection warning only.
fn competitor(rig: &Rig, present: bool, warning: bool) {
    rig.custody
        .controller_warning
        .store(warning, Ordering::Release);
    rig.custody.controller.store(present, Ordering::Release);
}

fn green() -> LightingSettings {
    let color = RgbColor {
        red: 71,
        green: 225,
        blue: 12,
    };
    LightingSettings {
        effect: LightingEffect::STATIC,
        color,
        brightness: 10,
        parameters: Some(LightingParameters::Static { color }),
        logo_mode: None,
        independent_controls: None,
        controls_keyboard_effect: false,
    }
}

async fn ownership(rig: &Rig) -> Value {
    published(rig).await["lightingRendererOwnership"].clone()
}

/// Whether the published message is `expected`: the rig appends its own
/// write-block notice to every public message.
async fn says(rig: &Rig, expected: &str) -> bool {
    let status = published(rig).await;
    status["message"]
        .as_str()
        .is_some_and(|message| message.starts_with(expected))
}

/// The lighting setters the rig received as mutations.
fn setters(rig: &Rig) -> usize {
    written(rig).1
}

/// The Static renderer's next keepalive instant.
fn keepalive(rig: &Rig) -> Instant {
    rig.runtime
        .keepalive_due_for_tests()
        .expect("an owned Static renderer")
}

// --- G11: the yield to a competing controller ---------------------------

/// With the policy off a named controller relinquishes the Static renderer
/// at its next keepalive, explicit or not, writes nothing and publishes None
/// with managed's yield message (the brief's Static fix).
#[tokio::test]
async fn a_named_controller_retires_the_static_renderer_with_the_policy_off() {
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    assert!(rig.runtime.explicit_lighting_for_tests());
    let due = keepalive(&rig);
    let before = written(&rig);
    competitor(&rig, true, false);
    origin(&rig, due).await;
    assert_eq!(written(&rig), before, "nothing beside the controller");
    assert!(rig.runtime.keepalive_due_for_tests().is_none(), "retired");
    assert!(!rig.runtime.explicit_lighting_for_tests());
    assert_eq!(ownership(&rig).await, 0);
    let expected = Yield {
        controller: true,
        explicit: true,
        ..Yield::default()
    }
    .yield_message(true);
    assert!(says(&rig, expected).await);
    rig.stop().await;
}

/// A detection warning without a named controller pauses: the renderer is
/// kept and writes nothing, the pause message publishes once, and the frames
/// resume when the warning clears.
#[tokio::test]
async fn a_detection_warning_pauses_the_renderer_without_retiring_it() {
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    let due = keepalive(&rig);
    let drawn = frames(&rig).len();
    competitor(&rig, true, true);
    origin(&rig, due).await;
    assert_eq!(frames(&rig).len(), drawn);
    let next = keepalive(&rig);
    assert!(next > due, "kept, at its next instant");
    assert_eq!(ownership(&rig).await, 1, "still owned");
    let pause = Yield {
        warning: true,
        explicit: true,
        ..Yield::default()
    }
    .pause_message();
    assert!(says(&rig, pause).await);
    assert!(rig.runtime.lighting_notice_for_tests().is_none(), "once");
    origin(&rig, next).await;
    assert!(rig.runtime.lighting_notice_for_tests().is_none());
    competitor(&rig, false, false);
    origin(&rig, keepalive(&rig)).await;
    assert_eq!(frames(&rig).len(), drawn + 1, "resumed");
    rig.stop().await;
}

/// A lighting request refused by a named controller still refuses before
/// its store, and releases what OpenBlade remembered as the tick would.
#[tokio::test]
async fn a_refused_request_relinquishes_as_the_tick_does() {
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    competitor(&rig, true, false);
    let before = written(&rig);
    let (status, _) = set(&rig, 2, STATIC).await;
    assert_ne!(status, 1);
    assert_eq!(written(&rig), before);
    assert!(rig.runtime.keepalive_due_for_tests().is_none());
    assert!(!rig.runtime.explicit_lighting_for_tests());
    rig.stop().await;
}

// --- Q2: the policy on admits automatic writes beside a controller ------

/// With the policy on, the keepalive writes beside a named controller.
#[tokio::test]
async fn with_the_policy_on_the_keepalive_writes_beside_a_controller() {
    let rig = rig(true).await;
    rig.start_static_renderer().await;
    let drawn = frames(&rig).len();
    competitor(&rig, true, false);
    origin(&rig, keepalive(&rig)).await;
    assert_eq!(frames(&rig).len(), drawn + 1);
    assert_eq!(ownership(&rig).await, 1);
    rig.stop().await;
}

/// The stream's clean reading: with the policy on a controller is admitted
/// and the frames go on; with it off the renderer is relinquished.
#[tokio::test]
async fn the_stream_writes_beside_a_controller_only_with_the_policy_on() {
    for always_override in [true, false] {
        let rig = rig(always_override).await;
        assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
        competitor(&rig, true, false);
        let reading = Instant::now();
        origin(&rig, reading).await;
        if always_override {
            let (next, _, _) = due(&rig);
            let drawn = frames(&rig).len();
            rig.runtime.stream_frame(next.max(reading)).await.unwrap();
            assert_eq!(frames(&rig).len(), drawn + 1, "a frame beside it");
        } else {
            assert!(rig.runtime.stream_due_for_tests().is_none(), "retired");
        }
        rig.stop().await;
    }
}

/// The suppression write: with the policy on it is written beside a
/// controller; with it off the change is recorded and owed.
#[tokio::test]
async fn the_suppression_writes_beside_a_controller_only_with_the_policy_on() {
    for always_override in [true, false] {
        let rig = rig(always_override).await;
        rig.start_static_renderer().await;
        competitor(&rig, true, false);
        let before = written(&rig);
        let response = rig.request(suppression(2, true)).await;
        if always_override {
            assert_eq!(reply(&response), (1, SUPPRESSED_OFF));
            assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
        } else {
            assert_eq!(reply(&response), (0, DEFERRED_EXTERNAL));
            assert_eq!(written(&rig), before);
        }
        rig.stop().await;
    }
}

/// Enabling the policy reapplies beside a present controller; disabling it
/// relinquishes the renderer without a write.
#[tokio::test]
async fn enabling_the_policy_reapplies_beside_a_controller() {
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    competitor(&rig, true, false);
    // The controller changed the brightness.
    rig.port.state.lock().unwrap().lighting[0] = 0x10;
    let sent = setters(&rig);
    let enabled = rig.request(override_policy(2, true)).await;
    assert_eq!(reply(&enabled).0, 1, "{enabled}");
    assert!(setters(&rig) > sent, "forced beside the controller");
    let before = written(&rig);
    let disabled = rig.request(override_policy(3, false)).await;
    assert_eq!(reply(&disabled).0, 0, "{disabled}");
    assert_eq!(written(&rig), before);
    assert_eq!(ownership(&rig).await, 0, "released");
    rig.stop().await;
}

/// The Faulted recovery: with the policy on it is written beside a
/// controller; with it off it is discarded unwritten.
#[tokio::test]
async fn the_recovery_writes_beside_a_controller_only_with_the_policy_on() {
    for always_override in [true, false] {
        let rig = rig(always_override).await;
        assert_eq!(set(&rig, 1, &ambient()).await.0, 1);
        let drawn = refuse_one_frame(&rig).await;
        competitor(&rig, true, false);
        origin(&rig, Instant::now()).await;
        assert!(!rig.runtime.recovery_owed_for_tests(), "consumed");
        let expected = drawn + usize::from(always_override);
        assert_eq!(frames(&rig).len(), expected);
        rig.stop().await;
    }
}

// --- G12: the periodic restore -----------------------------------------

/// The restore pass runs every 30th origin tick: a pending restore waits
/// for it, is consumed and applied, and publishes managed's message.
#[tokio::test]
async fn the_restore_pass_runs_every_thirtieth_origin_tick() {
    let rig = rig(false).await;
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    for _ in 1..PERIOD {
        origin(&rig, Instant::now()).await;
    }
    assert!(rig.runtime.restore_pending_for_tests());
    assert!(frames(&rig).is_empty(), "not before the 30th tick");
    origin(&rig, Instant::now()).await;
    assert!(!rig.runtime.restore_pending_for_tests());
    assert_eq!(frames(&rig).len(), 1);
    assert!(says(&rig, domain::RESTORE_APPLIED).await);
    assert_eq!(ownership(&rig).await, 1);
    // The next pass owes nothing.
    let before = written(&rig);
    period(&rig).await;
    assert_eq!(written(&rig), before);
    rig.stop().await;
}

/// A pending restore for another session is not the console's: it is kept
/// and never applied to the console user.
#[tokio::test]
async fn a_restore_for_another_session_is_not_applied() {
    let rig = rig(false).await;
    rig.runtime
        .arm_restore_for_tests(SID, OTHER_SESSION, green());
    period(&rig).await;
    assert!(rig.runtime.restore_pending_for_tests());
    assert!(frames(&rig).is_empty());
    rig.stop().await;
}

/// A restore refused before anything was submitted stays owed (Deferred)
/// and applies at a later pass.
#[tokio::test]
async fn a_restore_refused_before_submission_stays_owed() {
    let rig = rig(false).await;
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    rig.custody.write_denied.store(true, Ordering::Release);
    period(&rig).await;
    assert!(rig.runtime.restore_pending_for_tests());
    assert!(frames(&rig).is_empty());
    assert!(says(&rig, domain::RESTORE_DEFERRED).await);
    rig.custody.write_denied.store(false, Ordering::Release);
    period(&rig).await;
    assert!(!rig.runtime.restore_pending_for_tests());
    assert_eq!(frames(&rig).len(), 1);
    rig.stop().await;
}

/// A restore whose frame may have been submitted is consumed before the
/// write, publishes Faulted with managed's failure message and latches the
/// doubt: it is never replayed.
#[tokio::test]
async fn an_uncertain_restore_is_faulted_and_consumed_once() {
    let rig = rig(false).await;
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    rig.port.state.lock().unwrap().matrix_fail = Some(1);
    period(&rig).await;
    assert!(!rig.runtime.restore_pending_for_tests(), "consumed");
    assert!(rig.runtime.lighting_latched_for_tests());
    assert!(says(&rig, domain::RESTORE_FAILED).await);
    assert_eq!(ownership(&rig).await, 9);
    let before = written(&rig);
    period(&rig).await;
    period(&rig).await;
    assert_eq!(written(&rig), before, "never replayed");
    rig.stop().await;
}

/// No restore runs while the doubt is latched: the candidate is kept.
#[tokio::test]
async fn no_restore_runs_while_the_doubt_is_latched() {
    let rig = rig(false).await;
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    rig.runtime.latch_lighting_for_tests();
    period(&rig).await;
    assert!(rig.runtime.restore_pending_for_tests());
    assert!(frames(&rig).is_empty());
    rig.stop().await;
}

/// A held suppression returns before the restore writes anything, keeping
/// the candidate (managed's order: suppression before the yield and apply).
#[tokio::test]
async fn a_held_suppression_keeps_the_restore_owed() {
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    assert_eq!(
        reply(&rig.request(suppression(2, true)).await),
        (1, SUPPRESSED_OFF)
    );
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    let before = written(&rig);
    period(&rig).await;
    assert!(rig.runtime.restore_pending_for_tests());
    assert_eq!(written(&rig), before);
    rig.stop().await;
}

/// The restore pass's yield: with the policy off a named controller drops
/// the candidate unwritten; with it on the candidate is applied beside it.
#[tokio::test]
async fn the_restore_writes_beside_a_controller_only_with_the_policy_on() {
    for always_override in [true, false] {
        let rig = rig(always_override).await;
        rig.runtime
            .arm_restore_for_tests(SID, USER.session, green());
        competitor(&rig, true, false);
        period(&rig).await;
        assert!(!rig.runtime.restore_pending_for_tests());
        assert_eq!(frames(&rig).len(), usize::from(always_override));
        rig.stop().await;
    }
}

// --- the lighting latch and the Always Override correction --------------

/// With the policy on and the latch set, the pass corrects the external
/// change with the last known lighting, even over an explicit renderer, and
/// the latch is published in externalChanges.
#[tokio::test]
async fn the_always_override_policy_corrects_a_latched_external_change() {
    let rig = rig(true).await;
    rig.start_static_renderer().await;
    assert!(rig.runtime.explicit_lighting_for_tests());
    rig.runtime.latch_lighting_drift_for_tests();
    let status = rig.get().await;
    assert!(
        status["status"]["externalChanges"]
            .as_array()
            .unwrap()
            .contains(&json!(3)),
        "{status}"
    );
    // Another controller changed the brightness.
    rig.port.state.lock().unwrap().lighting[0] = 0x10;
    let sent = setters(&rig);
    period(&rig).await;
    assert!(setters(&rig) > sent, "corrected");
    assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0x10);
    assert!(says(&rig, domain::RESTORE_APPLIED).await);
    rig.stop().await;
}

/// With the policy off the latch yields: the next keepalive relinquishes
/// the renderer without a write, and no pass corrects anything.
#[tokio::test]
async fn with_the_policy_off_a_latched_change_relinquishes_the_renderer() {
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    rig.runtime.latch_lighting_drift_for_tests();
    let before = written(&rig);
    origin(&rig, keepalive(&rig)).await;
    period(&rig).await;
    assert_eq!(written(&rig), before);
    assert_eq!(ownership(&rig).await, 0);
    rig.stop().await;
}

/// An applied request and enabling the policy clear the latch.
#[tokio::test]
async fn an_applied_request_and_enabling_the_policy_clear_the_latch() {
    let rig = rig(false).await;
    rig.runtime.latch_lighting_drift_for_tests();
    assert_eq!(set(&rig, 1, STATIC).await.0, 1);
    assert!(!rig.runtime.lighting_drifted_for_tests());
    rig.runtime.latch_lighting_drift_for_tests();
    assert_eq!(reply(&rig.request(override_policy(2, true)).await).0, 1);
    assert!(!rig.runtime.lighting_drifted_for_tests());
    rig.stop().await;
}

/// The keyboard read Off before an automatic write beside a competitor
/// latches the change; the same Off with no competitor does not.
#[tokio::test]
async fn an_off_reading_latches_only_beside_a_competitor() {
    for present in [true, false] {
        let rig = rig(true).await;
        lit(&rig, [0, 1, 0]);
        rig.runtime
            .arm_restore_for_tests(SID, USER.session, green());
        competitor(&rig, present, false);
        period(&rig).await;
        assert!(!rig.runtime.restore_pending_for_tests());
        assert_eq!(rig.runtime.lighting_drifted_for_tests(), present);
        rig.stop().await;
    }
}

// --- the unmute reconciliation -------------------------------------------

/// An applied unmute runs the owed recovery at once, with no tick.
#[tokio::test]
async fn an_unmute_runs_the_owed_recovery_at_once() {
    let rig = rig(false).await;
    assert_eq!(set(&rig, 1, &ambient()).await.0, 1);
    let drawn = refuse_one_frame(&rig).await;
    assert_eq!(
        send(&rig, "setPlaybackMuteIndicator", mute(3, true))
            .await
            .0,
        1
    );
    assert!(rig.runtime.recovery_owed_for_tests(), "a mute does not");
    assert_eq!(
        send(&rig, "setPlaybackMuteIndicator", mute(4, false))
            .await
            .0,
        1
    );
    assert!(!rig.runtime.recovery_owed_for_tests());
    assert_eq!(frames(&rig).len(), drawn + 1, "recovered by the unmute");
    rig.stop().await;
}

// --- the locked console session ------------------------------------------

/// The console session's own suppression is written while it is locked;
/// another session is refused.
#[tokio::test]
async fn a_locked_console_session_writes_its_suppression() {
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    rig.custody.console_locked.store(true, Ordering::Release);
    assert_eq!(
        reply(&rig.request(suppression(2, true)).await),
        (1, SUPPRESSED_OFF)
    );
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    rig.custody.current_console.store(false, Ordering::Release);
    let before = written(&rig);
    assert_ne!(reply(&rig.request(suppression(3, false)).await).0, 1);
    assert_eq!(written(&rig), before, "another session writes nothing");
    rig.stop().await;
}

/// The Static keepalive keeps its frames while the console is locked, and
/// stops for another session.
#[tokio::test]
async fn a_locked_console_session_keeps_its_static_keepalive() {
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    rig.custody.console_locked.store(true, Ordering::Release);
    let drawn = frames(&rig).len();
    origin(&rig, keepalive(&rig)).await;
    assert_eq!(frames(&rig).len(), drawn + 1, "locked: still drawn");
    rig.custody.current_console.store(false, Ordering::Release);
    origin(&rig, keepalive(&rig)).await;
    assert_eq!(frames(&rig).len(), drawn + 1, "another session: none");
    rig.stop().await;
}

/// The Faulted recovery runs at once for the locked console session.
#[tokio::test]
async fn a_locked_console_session_is_recovered_at_once() {
    let rig = rig(false).await;
    assert_eq!(set(&rig, 1, &ambient()).await.0, 1);
    let drawn = refuse_one_frame(&rig).await;
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    rig.custody.console_locked.store(true, Ordering::Release);
    origin(&rig, Instant::now()).await;
    assert!(!rig.runtime.recovery_owed_for_tests());
    assert_eq!(frames(&rig).len(), drawn + 1);
    rig.stop().await;
}

// --- managed's recorded yield rows ----------------------------------------

const VECTORS: &str = include_str!("../../../../../tests/data/lighting-policy-vectors.json");

/// Managed's yield rows (`lighting-policy-vectors.json`): with an explicit
/// Static renderer managed relinquishes nothing and publishes no yield, with
/// the policy on or off, as its predicates say (`Relinquish` needs the latch
/// or a non-explicit renderer). Native agrees with the policy on, and keeps
/// two documented deviations with it off: a named controller retires the
/// renderer and publishes None with the yield message (the brief's Static
/// fix: nothing writes beside a controller with the policy off), and a
/// detection warning pauses it with the pause message.
#[tokio::test]
async fn managed_yield_rows_replay_with_the_documented_deviations() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let rows = vectors["yield"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for row in rows {
        let scenario = row["scenario"].as_str().unwrap();
        let (kind, policy) = scenario.split_once('/').unwrap();
        let (named, always_override) = (kind == "controller", policy == "policy-on");
        assert_eq!(row["ownership"], 1, "{scenario}");
        assert_eq!(row["lightingWrites"], 0, "{scenario}");
        let rig = rig(always_override).await;
        rig.start_static_renderer().await;
        competitor(&rig, true, !named);
        origin(&rig, keepalive(&rig)).await;
        let decision = Yield {
            controller: named,
            warning: !named,
            explicit: true,
            ..Yield::default()
        };
        match (always_override, named) {
            // Managed's message is its request's; neither publishes a yield.
            (true, _) => {
                assert_eq!(ownership(&rig).await, row["ownership"], "{scenario}");
                assert!(!says(&rig, decision.pause_message()).await, "{scenario}");
                assert!(
                    !says(&rig, decision.yield_message(true)).await,
                    "{scenario}"
                );
            }
            (false, false) => {
                assert_eq!(ownership(&rig).await, row["ownership"], "{scenario}");
                assert!(says(&rig, decision.pause_message()).await, "{scenario}");
            }
            (false, true) => {
                assert_eq!(ownership(&rig).await, 0, "{scenario}");
                assert!(says(&rig, decision.yield_message(true)).await, "{scenario}");
            }
        }
        rig.stop().await;
    }
}
