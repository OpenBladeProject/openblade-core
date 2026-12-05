//! The lighting suppression and override policy slice (L4b) through the
//! installed dispatcher on exact RZ09-0581: managed's suppression ladder and
//! replies, a suppressed override writing Off, `forceWrite`, the low-power
//! and external-controller deferrals, the override policy's save, reapply and
//! release, the console display's own suppression, and the rules that clear,
//! adopt and remove the reasons.
use super::lighting_override::{OFF, STATIC_GREEN, frames, lit, set, setters};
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

/// `forceWrite`: an Off that the keyboard already reads is written again.
#[tokio::test]
async fn force_writes_an_off_the_keyboard_already_reads() {
    let rig = Rig::new(files(true, false, false));
    lit(&rig, [0, 1, 0]);
    assert_eq!(set(&rig, 1, Some(OFF), 1).await.0, 1);
    let before = setters(&rig);
    let off = rig.request(suppression(2, DISPLAY, true)).await;
    assert_eq!(reply(&off), (1, SUPPRESSED_OFF));
    assert_eq!(setters(&rig) - before, 1);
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
    assert!(frames(&rig) > drawn, "the lighting is drawn again");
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
    // The same profile still enables it: nothing leaves.
    rig.runtime
        .remove_disabled_after_save(&rig.storage)
        .unwrap();
    assert!(table().any());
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

#[cfg(feature = "service-profile-triggers-v1")]
mod triggers {
    use super::*;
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
        rig.runtime.lighting_activated();
        assert!(!rig.runtime.suppressions_for_tests().any());
        rig.stop().await;
    }
}
