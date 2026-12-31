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
    rig_with(files(always_override)).await
}

async fn rig_with(files: MemoryFiles) -> Rig {
    let rig = Rig::new(files);
    rig.runtime
        .read_console(|| Some((SID.to_owned(), USER.session)));
    rig.get().await;
    lit(&rig, [0x40, 1, 0]);
    rig
}

/// One `stepKeyboardBrightness` up for the console user.
async fn step(rig: &Rig, n: u8) -> (i64, String) {
    let response = rig
        .request(json!({
            "operation": "stepKeyboardBrightness",
            "version": 95,
            "requestId": format!("dddddddd-bbbb-cccc-dddd-{n:012}"),
            "direction": 1,
            "lifetime": 0,
        }))
        .await;
    let (status, message) = reply(&response);
    (status, message.to_owned())
}

/// Whether the published status carries a yield or a pause message of the
/// lighting ownership, for a named controller or a warning.
async fn yielded(rig: &Rig) -> bool {
    let mut texts = Vec::new();
    for (controller, explicit) in [(true, true), (true, false), (false, true), (false, false)] {
        let decision = Yield {
            controller,
            warning: !controller,
            explicit,
            ..Yield::default()
        };
        texts.extend([
            decision.pause_message(),
            decision.yield_message(true),
            decision.yield_message(false),
        ]);
    }
    for text in texts {
        if says(rig, text).await {
            return true;
        }
    }
    false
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

/// With the policy on, a lighting request or a brightness step that a named
/// controller refuses yields nothing: the renderer and its explicit
/// ownership stay, no yield or pause is published, and the next keepalive
/// still writes beside the controller (F1).
#[tokio::test]
async fn with_the_policy_on_a_refused_request_keeps_the_renderer() {
    for stepped in [false, true] {
        let rig = rig(true).await;
        rig.start_static_renderer().await;
        competitor(&rig, true, false);
        let (status, _) = if stepped {
            step(&rig, 2).await
        } else {
            set(&rig, 2, STATIC).await
        };
        assert_ne!(status, 1, "stepped={stepped}");
        assert!(
            rig.runtime.explicit_lighting_for_tests(),
            "stepped={stepped}"
        );
        assert!(rig.runtime.lighting_notice_for_tests().is_none());
        assert!(!yielded(&rig).await, "stepped={stepped}");
        let drawn = frames(&rig).len();
        origin(&rig, keepalive(&rig)).await;
        assert_eq!(frames(&rig).len(), drawn + 1, "stepped={stepped}");
        rig.stop().await;
    }
}

/// With the policy on, a request a detection warning refuses publishes no
/// pause and keeps the renderer (F1).
#[tokio::test]
async fn with_the_policy_on_a_warning_refusal_publishes_no_pause() {
    let rig = rig(true).await;
    rig.start_static_renderer().await;
    competitor(&rig, true, true);
    assert_ne!(set(&rig, 2, STATIC).await.0, 1);
    assert!(rig.runtime.lighting_notice_for_tests().is_none());
    assert!(rig.runtime.lighting_pause_for_tests().is_none());
    assert!(!yielded(&rig).await);
    assert!(rig.runtime.keepalive_due_for_tests().is_some());
    rig.stop().await;
}

/// With the policy off, the latch makes a detection warning's refusal
/// relinquish where a warning alone pauses (managed's yield predicate).
#[tokio::test]
async fn a_latched_warning_refusal_relinquishes() {
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    rig.runtime.latch_lighting_drift_for_tests();
    competitor(&rig, true, true);
    assert_ne!(set(&rig, 2, STATIC).await.0, 1);
    assert!(rig.runtime.keepalive_due_for_tests().is_none(), "retired");
    assert!(!rig.runtime.explicit_lighting_for_tests());
    assert!(rig.runtime.lighting_pause_for_tests().is_none());
    rig.stop().await;
}

/// Saved preferences that cannot be read count as the policy off, so a
/// named controller's refusal relinquishes even where the saved policy is
/// on.
#[tokio::test]
async fn unreadable_preferences_count_as_the_policy_off() {
    let files = files(true);
    let rig = rig_with(files.clone()).await;
    rig.start_static_renderer().await;
    competitor(&rig, true, false);
    // The status of the exchange reads the saved settings too.
    files
        .fail_preferences_read
        .store(u8::MAX, Ordering::Release);
    assert_ne!(set(&rig, 2, STATIC).await.0, 1);
    files.fail_preferences_read.store(0, Ordering::Release);
    assert!(rig.runtime.keepalive_due_for_tests().is_none(), "retired");
    assert!(!rig.runtime.explicit_lighting_for_tests());
    rig.stop().await;
}

/// While a one-shot record is pending, a refused request yields nothing, as
/// managed's relinquish returns first while a laptop-control record is
/// pending (T2).
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[tokio::test]
async fn a_pending_one_shot_record_keeps_what_a_refused_request_would_release() {
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    super::super::one_shot::pend(&rig).await;
    competitor(&rig, true, false);
    assert_ne!(set(&rig, 2, STATIC).await.0, 1);
    assert!(rig.runtime.keepalive_due_for_tests().is_some(), "kept");
    assert!(rig.runtime.explicit_lighting_for_tests());
    assert!(rig.runtime.lighting_notice_for_tests().is_none());
    rig.stop().await;
}

/// While the startup fence holds, a refused request yields nothing, as
/// managed's relinquish returns first while Fan Stop blocks hardware.
#[cfg(feature = "service-fan-stop-v1")]
#[tokio::test]
async fn a_fenced_startup_keeps_what_a_refused_request_would_release() {
    use openblade_domain::fan_stop::reservation::StartupDisposition;
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    super::super::fan_stop::fence(&rig, StartupDisposition::Unresolved);
    competitor(&rig, true, false);
    assert_ne!(set(&rig, 2, STATIC).await.0, 1);
    assert!(rig.runtime.keepalive_due_for_tests().is_some(), "kept");
    assert!(rig.runtime.explicit_lighting_for_tests());
    rig.stop().await;
}

/// A pause episode ends when an automatic capture admits a write again, so
/// a second warning pauses and publishes anew (F7).
#[tokio::test]
async fn a_second_warning_episode_pauses_again() {
    let rig = rig(false).await;
    rig.start_static_renderer().await;
    let pause = Yield {
        warning: true,
        explicit: true,
        ..Yield::default()
    }
    .pause_message();
    competitor(&rig, true, true);
    origin(&rig, keepalive(&rig)).await;
    assert_eq!(rig.runtime.lighting_pause_for_tests(), Some(pause));
    competitor(&rig, false, false);
    let drawn = frames(&rig).len();
    origin(&rig, keepalive(&rig)).await;
    assert_eq!(frames(&rig).len(), drawn + 1, "resumed");
    assert!(
        rig.runtime.lighting_pause_for_tests().is_none(),
        "episode over"
    );
    competitor(&rig, true, true);
    origin(&rig, keepalive(&rig)).await;
    assert_eq!(rig.runtime.lighting_pause_for_tests(), Some(pause));
    assert!(says(&rig, pause).await);
    rig.stop().await;
}

/// A pause withdraws an animated renderer's clean reading: after the policy
/// is disabled beside a detection warning, no stream frame is written until
/// a tick admits one again (F3).
#[tokio::test]
async fn a_pause_withdraws_the_stream_clean_reading() {
    let rig = rig(true).await;
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    competitor(&rig, true, true);
    let reading = Instant::now();
    origin(&rig, reading).await;
    assert!(rig.runtime.stream_clean_for_tests().is_some(), "beside it");
    rig.request(override_policy(3, false)).await;
    assert!(rig.runtime.stream_due_for_tests().is_some(), "paused, kept");
    assert!(rig.runtime.stream_clean_for_tests().is_none(), "withdrawn");
    let (next, _, _) = due(&rig);
    let drawn = frames(&rig).len();
    rig.runtime.stream_frame(next.max(reading)).await.ok();
    assert_eq!(frames(&rig).len(), drawn, "no frame while paused");
    competitor(&rig, false, false);
    origin(&rig, Instant::now()).await;
    assert!(
        rig.runtime.stream_clean_for_tests().is_some(),
        "admitted again"
    );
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

/// A restore keeps any owned renderer, even one no explicit request drew,
/// unless it corrects an external change (managed 14561-14571; the
/// correction is `the_always_override_policy_corrects_a_latched_external_change`):
/// the candidate is consumed and nothing is written (F5).
#[tokio::test]
async fn a_restore_keeps_an_owned_renderer_it_does_not_correct() {
    let rig = rig(false).await;
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    period(&rig).await;
    assert_eq!(frames(&rig).len(), 1, "the restore drew it");
    assert!(!rig.runtime.explicit_lighting_for_tests());
    let mut blue = green();
    blue.color.blue = 250;
    blue.parameters = Some(LightingParameters::Static { color: blue.color });
    rig.runtime.arm_restore_for_tests(SID, USER.session, blue);
    let before = written(&rig);
    period(&rig).await;
    assert!(!rig.runtime.restore_pending_for_tests(), "consumed");
    assert_eq!(written(&rig), before, "kept");
    rig.stop().await;
}

/// A delegated keyboard drops the pending restore unwritten.
#[tokio::test]
async fn a_delegated_keyboard_drops_the_restore() {
    let files = files(false);
    commit_lighting(&files, 1, false, 0);
    let rig = rig_with(files).await;
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    period(&rig).await;
    assert!(!rig.runtime.restore_pending_for_tests(), "dropped");
    assert!(frames(&rig).is_empty());
    rig.stop().await;
}

/// The low-power gate returns before the restore does anything: the
/// candidate is kept and nothing is published.
#[tokio::test]
async fn the_restore_waits_out_low_power() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;
    const SUSPEND: u32 = 4;
    let rig = rig(false).await;
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    rig.custody.lifecycle.ingress(POWER, SUSPEND);
    let before = written(&rig);
    period(&rig).await;
    assert!(rig.runtime.restore_pending_for_tests());
    assert_eq!(written(&rig), before);
    assert!(rig.runtime.lighting_notice_for_tests().is_none());
    assert!(!says(&rig, domain::RESTORE_DEFERRED).await);
    rig.stop().await;
}

/// The startup fence pauses the restore pass, with a latched doubt too: no
/// read, no setter, the candidate kept and nothing published (T2).
#[cfg(feature = "service-fan-stop-v1")]
#[tokio::test]
async fn a_fenced_startup_pauses_the_restore_pass_whatever_the_doubt() {
    use openblade_domain::fan_stop::reservation::StartupDisposition;
    for latched in [false, true] {
        let rig = rig(false).await;
        rig.runtime
            .arm_restore_for_tests(SID, USER.session, green());
        super::super::fan_stop::fence(&rig, StartupDisposition::Unresolved);
        if latched {
            rig.runtime.latch_lighting_for_tests();
        }
        let (before, reports) = (written(&rig), reads(&rig));
        period(&rig).await;
        assert_eq!(written(&rig), before, "latched={latched}");
        assert_eq!(reads(&rig), reports, "latched={latched}");
        assert!(rig.runtime.restore_pending_for_tests());
        assert!(!says(&rig, domain::RESTORE_DEFERRED).await);
        rig.stop().await;
    }
}

/// A pending one-shot record pauses the restore pass as it pauses every
/// other lighting writer (T2).
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[tokio::test]
async fn a_pending_one_shot_record_pauses_the_restore_pass() {
    let rig = rig(false).await;
    super::super::one_shot::pend(&rig).await;
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    let (before, reports) = (written(&rig), reads(&rig));
    period(&rig).await;
    assert_eq!(written(&rig), before);
    assert_eq!(reads(&rig), reports);
    assert!(rig.runtime.restore_pending_for_tests());
    assert!(!says(&rig, domain::RESTORE_DEFERRED).await);
    rig.stop().await;
}

/// The lighting reports the rig answered.
#[cfg(any(
    feature = "service-fan-stop-v1",
    feature = "service-one-shot-laptop-controls-v1"
))]
fn reads(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().lighting_sent.len()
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

/// While the device does not answer the adapter query, the passes ask for it
/// after 15, 30, 60 and then 120 s and keep the candidate, whether the class
/// or the restore's own preread goes unanswered first. A session notice lets
/// the next pass ask at once. The first answered one restores, and an answered
/// pass, one that keeps an owned renderer too, starts the waits over.
#[tokio::test]
async fn a_restore_the_device_does_not_answer_waits_longer_each_time() {
    const SESSION_CHANGE: u32 = 14;
    const WTS_SESSION_UNLOCK: u32 = 8;
    for answered in [0, 1] {
        let rig = rig(false).await;
        let queries = || {
            let state = rig.port.state.lock().unwrap();
            let sent = state.sent.iter();
            sent.filter(|(class, command, ..)| (*class, *command) == (7, 0x8c))
                .count()
        };
        let silent = |after: usize| {
            let from = queries() + after + 1;
            rig.port.state.lock().unwrap().silent = vec![(7, 0x8c, from)];
        };
        let arm = || {
            rig.runtime
                .arm_restore_for_tests(SID, USER.session, green());
        };
        let mut at = Instant::now();
        let mut pass = async || {
            let before = queries();
            for _ in 0..PERIOD {
                origin(&rig, at).await;
            }
            at += Duration::from_secs(15);
            queries() - before
        };
        arm();
        silent(answered);
        for expected in [1 + answered, 1, 0, 1, 0, 0, 0, 1] {
            assert_eq!(pass().await, expected);
        }
        assert!(rig.runtime.restore_pending_for_tests());
        rig.custody
            .lifecycle
            .ingress(SESSION_CHANGE, WTS_SESSION_UNLOCK);
        assert_eq!(pass().await, 1);
        assert!(frames(&rig).is_empty());
        for _ in 0..2 {
            rig.port.state.lock().unwrap().silent = vec![];
            assert!(pass().await > 0);
            assert!(!rig.runtime.restore_pending_for_tests());
            assert!(!frames(&rig).is_empty());
            arm();
            silent(0);
            // From the first wait again, also when the pass before this kept
            // the renderer.
            for expected in [1, 1, 0, 1] {
                assert_eq!(pass().await, expected);
            }
            rig.custody
                .lifecycle
                .ingress(SESSION_CHANGE, WTS_SESSION_UNLOCK);
        }
        rig.stop().await;
    }
}

/// The waits of a silent device and a write in doubt are apart. A long wait
/// for the adapter does not put off the read the doubt waits for, whose own
/// unanswered tries wait 15, 30 and 60 s. While the doubt then holds, the
/// passes neither ask nor use up the wait, and its end does not cut it short.
#[tokio::test]
async fn a_doubt_and_a_silent_device_wait_apart() {
    for past in [false, true] {
        let rig = rig(false).await;
        let count = |class: u8, command: u8| {
            let state = rig.port.state.lock().unwrap();
            let sent = state.sent.iter();
            sent.filter(|(c, k, ..)| (*c, *k) == (class, command))
                .count()
        };
        let lit = || rig.port.state.lock().unwrap().lighting_sent.len();
        let mut at = Instant::now();
        let mut pass = async || {
            let before = (count(7, 0x8c), lit());
            for _ in 0..PERIOD {
                origin(&rig, at).await;
            }
            at += Duration::from_secs(15);
            (count(7, 0x8c) - before.0, lit() - before.1)
        };
        rig.runtime
            .arm_restore_for_tests(SID, USER.session, green());
        rig.port.state.lock().unwrap().silent = vec![(7, 0x8c, 1)];
        // The fourth unanswered pass begins a wait of 120 s.
        for expected in [1, 1, 0, 1, 0, 0, 0, 1] {
            assert_eq!(pass().await, (expected, 0));
        }
        let custody = rig.custody.clone();
        rig.runtime
            .read_power_generation(move || Fresh::power_generation(custody.as_ref()));
        rig.runtime.latch_lighting_for_tests();
        for expected in [1, 1, 0] {
            rig.port.state.lock().unwrap().lighting_query_timeout = Some(lit() + 1);
            assert_eq!(pass().await, (0, expected));
            assert!(rig.runtime.lighting_latched_for_tests());
        }
        rig.port.state.lock().unwrap().lighting_query_timeout = None;
        let (asked, read) = pass().await;
        assert!(asked == 0 && read > 0, "{asked} {read}");
        assert!(!rig.runtime.lighting_latched_for_tests());
        assert_eq!(pass().await, (0, 0));
        if past {
            // The wait ends while the doubt still holds.
            for _ in 0..4 {
                assert_eq!(pass().await, (0, 0));
            }
        }
        // Unplugged and plugged in again: another power source.
        let ac = rig.port.state.lock().unwrap().actual;
        for actual in [0, ac] {
            rig.port.state.lock().unwrap().actual = actual;
            Fresh::power_generation(rig.custody.as_ref()).unwrap();
        }
        // 90 of the 120 s have passed.
        let waits: &[usize] = if past { &[1] } else { &[0, 0, 1] };
        for &expected in waits {
            assert_eq!(pass().await, (expected, 0), "{past}");
        }
        assert!(rig.runtime.restore_pending_for_tests());
        // The next doubt's read starts from the first wait again.
        rig.runtime.latch_lighting_for_tests();
        for _ in 0..2 {
            rig.port.state.lock().unwrap().lighting_query_timeout = Some(lit() + 1);
            assert_eq!(pass().await, (0, 1), "{past}");
        }
        rig.stop().await;
    }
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

/// Disabling the policy keeps the latch: only an applied request, an
/// applied recovery or enabling the policy acknowledge the change (T8).
#[tokio::test]
async fn disabling_the_policy_keeps_the_latch() {
    let rig = rig(true).await;
    rig.runtime.latch_lighting_drift_for_tests();
    rig.request(override_policy(2, false)).await;
    assert!(rig.runtime.lighting_drifted_for_tests());
    rig.stop().await;
}

/// OpenBlade's own suppression Off is its confirmed baseline: reading it
/// back when the display returns is no external change, even beside a
/// controller with the policy on (F2).
#[tokio::test]
async fn the_own_suppression_off_is_no_external_change() {
    let rig = rig(true).await;
    rig.start_static_renderer().await;
    competitor(&rig, true, false);
    assert_eq!(
        reply(&rig.request(suppression(2, true)).await),
        (1, SUPPRESSED_OFF)
    );
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    assert_eq!(reply(&rig.request(suppression(3, false)).await).0, 1);
    assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0, "restored");
    assert!(!rig.runtime.lighting_drifted_for_tests());
    let status = rig.get().await;
    assert!(
        !status["status"]["externalChanges"]
            .as_array()
            .is_some_and(|changes| changes.contains(&json!(3))),
        "{status}"
    );
    rig.stop().await;
}

/// Once OpenBlade relit the keyboard after its own Off, an Off read beside
/// the controller is another controller's again: the policy's reapply
/// latches it (L1).
#[tokio::test]
async fn an_off_after_the_own_relight_is_an_external_change() {
    let rig = rig(true).await;
    rig.start_static_renderer().await;
    competitor(&rig, true, false);
    assert_eq!(
        reply(&rig.request(suppression(2, true)).await),
        (1, SUPPRESSED_OFF)
    );
    assert_eq!(reply(&rig.request(suppression(3, false)).await).0, 1);
    assert!(!rig.runtime.lighting_drifted_for_tests());
    rig.port.state.lock().unwrap().lighting[0] = 0;
    assert_eq!(reply(&rig.request(override_policy(4, true)).await).0, 1);
    assert!(rig.runtime.lighting_drifted_for_tests());
    rig.stop().await;
}

/// An Off whose setter the firmware ignored leaves the keyboard lit and
/// claims nothing: an Off read when the display returns is another
/// controller's (L2).
#[tokio::test]
async fn an_off_the_firmware_ignored_claims_nothing() {
    let rig = rig(true).await;
    rig.start_static_renderer().await;
    competitor(&rig, true, false);
    {
        let mut state = rig.port.state.lock().unwrap();
        let next = state.lighting_sent.iter().filter(|sent| sent.2).count() + 1;
        state.lighting_ignore = vec![next];
    }
    assert_eq!(reply(&rig.request(suppression(2, true)).await).0, 3);
    assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0, "still lit");
    assert!(!rig.runtime.lighting_drifted_for_tests());
    rig.port.state.lock().unwrap().lighting[0] = 0;
    assert_eq!(reply(&rig.request(suppression(3, false)).await).0, 1);
    assert!(rig.runtime.lighting_drifted_for_tests());
    rig.stop().await;
}

/// An applied Faulted recovery acknowledges an external change, as
/// managed's does (22819, F6).
#[tokio::test]
async fn an_applied_recovery_clears_the_latch() {
    let rig = rig(true).await;
    assert_eq!(set(&rig, 1, &ambient()).await.0, 1);
    let drawn = refuse_one_frame(&rig).await;
    rig.runtime.latch_lighting_drift_for_tests();
    origin(&rig, Instant::now()).await;
    assert_eq!(frames(&rig).len(), drawn + 1, "recovered");
    assert!(!rig.runtime.lighting_drifted_for_tests());
    rig.stop().await;
}

/// A recovery whose apply is refused before anything was submitted is
/// consumed before that write and runs once (T1): whichever of its fresh
/// admissions refuses (the capture, the classification or the apply),
/// clearing the refusal does not run it again.
#[tokio::test]
async fn a_recovery_refused_before_submission_runs_once() {
    let mut refused = 0;
    for n in (1..=40).step_by(3) {
        let rig = rig(false).await;
        assert_eq!(set(&rig, 1, &ambient()).await.0, 1);
        refuse_one_frame(&rig).await;
        rig.custody.refuse_at.store(n, Ordering::Release);
        origin(&rig, Instant::now()).await;
        rig.custody.refuse_at.store(0, Ordering::Release);
        if rig.custody.fresh_refuse.swap(false, Ordering::AcqRel) {
            refused += 1;
            assert!(!rig.runtime.recovery_owed_for_tests(), "n={n}: consumed");
            let after = frames(&rig).len();
            origin(&rig, Instant::now()).await;
            assert_eq!(frames(&rig).len(), after, "n={n}: not run again");
        }
        rig.stop().await;
    }
    assert!(refused > 1, "the admissions were reached");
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

/// What the rig received and publishes, compared whole between two runs.
#[cfg(feature = "service-dynamic-lighting-v1")]
#[derive(Debug, PartialEq)]
struct Shown {
    step: &'static str,
    sent: Vec<(u8, bool)>,
    frames: Vec<MatrixFrame>,
    lighting: [u8; 3],
    pending: bool,
    published: [Value; 3],
}

/// The origin tick's lighting maintenance and the animated stream on a listed
/// laptop, step by step, with `advisory` recorded first. Every step that
/// ought to write is checked to have written, so equal runs are not idle ones.
#[cfg(feature = "service-dynamic-lighting-v1")]
async fn maintained(always_override: bool, advisory: Option<i64>) -> Vec<Shown> {
    use super::super::lighting_advisory::{ADVISORY, report, verified_with};
    use openblade_domain::power_setting::{PBT_POWERSETTINGCHANGE, PowerSetting};
    const SERVICE_CONTROL_POWEREVENT: u32 = 13;
    let display = |rig: &Rig, level| {
        rig.custody.lifecycle.notice(
            SERVICE_CONTROL_POWEREVENT,
            PBT_POWERSETTINGCHANGE,
            Some(PowerSetting::ConsoleDisplay(level)),
        );
    };
    let (rig, _console) = verified_with(files(always_override), "RZ09-0528").await;
    let custody = rig.custody.clone();
    rig.runtime
        .read_console_display(move || custody.lifecycle.console_display());
    if let Some(advisory) = advisory {
        let recorded = rig.request(report(2, "RZ09-0528", advisory)).await;
        assert_eq!(reply(&recorded).0, 0, "{recorded}");
    }
    let mut shown = Vec::new();
    let mut before = written(&rig);
    let mut show = async |step, writes: bool| {
        let status = rig.get().await["status"].clone();
        assert_eq!(status[ADVISORY], advisory.unwrap_or(0), "{step}");
        let now = written(&rig);
        assert_eq!(now != before, writes, "{step} {before:?} {now:?}");
        before = now;
        shown.push(Shown {
            step,
            sent: sent(&rig),
            frames: frames(&rig),
            lighting: rig.port.state.lock().unwrap().lighting,
            pending: rig.runtime.restore_pending_for_tests(),
            published: [
                "lightingRendererOwnership",
                "lightingSuppressions",
                "externalChanges",
            ]
            .map(|member| status[member].clone()),
        });
    };

    origin(&rig, keepalive(&rig)).await;
    show("keepalive", true).await;

    // The first display reading is the baseline.
    display(&rig, 1);
    origin(&rig, Instant::now()).await;
    display(&rig, 0);
    origin(&rig, Instant::now()).await;
    show("suppressed", true).await;
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    period(&rig).await;
    show("restore held by the suppression", false).await;
    display(&rig, 1);
    origin(&rig, Instant::now()).await;
    show("relit", true).await;

    if always_override {
        rig.runtime.latch_lighting_drift_for_tests();
        rig.port.state.lock().unwrap().lighting[0] = 0x10;
        period(&rig).await;
        show("external change corrected", true).await;
    } else {
        competitor(&rig, true, false);
        origin(&rig, keepalive(&rig)).await;
        assert!(rig.runtime.keepalive_due_for_tests().is_none(), "retired");
        show("yielded", false).await;
        competitor(&rig, false, false);
        rig.runtime
            .arm_restore_for_tests(SID, USER.session, green());
        period(&rig).await;
        show("restored", true).await;
    }

    assert_eq!(set(&rig, 3, SPECTRUM).await.0, 1);
    for _ in 0..3 {
        let (next, _, _) = due(&rig);
        rig.runtime.stream_frame(next).await.unwrap();
    }
    show("animated", true).await;
    rig.stop().await;
    shown
}

/// The Windows Dynamic Lighting advisory is advice for the user: with none,
/// Off or May control recorded, the same maintenance sends the same setters
/// and frames, under the same suppressions and ownership.
#[cfg(feature = "service-dynamic-lighting-v1")]
#[tokio::test]
async fn the_dynamic_lighting_advisory_changes_no_lighting_maintenance() {
    for always_override in [false, true] {
        let unknown = maintained(always_override, None).await;
        for advisory in [1, 2] {
            assert_eq!(
                maintained(always_override, Some(advisory)).await,
                unknown,
                "{always_override} {advisory}"
            );
        }
    }
}

#[path = "lighting_lifecycle.rs"]
mod lifecycle;
