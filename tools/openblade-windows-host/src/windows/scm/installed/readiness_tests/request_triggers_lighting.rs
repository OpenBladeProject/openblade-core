//! The lighting step of a reconciliation (`lighting_step`): the keyboard
//! follows the power source, the application rules, the saved profiles and
//! the user after performance, fans and the battery policy, and comes back
//! when a manual lighting choice is cleared. Each case drives the rig's
//! reports, saves and lifecycle tick over the in-memory store and scripted
//! mailbox and matrix; no hardware or operating-system supplier is reached.
use super::super::super::super::{
    lighting_override,
    lighting_policy::{commit_lighting, published},
};
use super::*;

const RENDERED: &str =
    "Lighting command completed, but this laptop does not report the resulting state.";
const PAUSED_LIGHTING: &str = "Automatic lighting profile application is paused because the setting changed outside OpenBlade.";
const PENDING: &str =
    "Lighting was not written because OpenBlade must confirm the current laptop state first.";
const HELD: &str = "The keyboard lighting was not changed because an earlier lighting change could not be confirmed. Set the lighting again if the keyboard does not show it.";
/// `WTS_SESSION_LOGON`.
const LOGON: u32 = 5;
const SECOND: &str = "S-1-5-21-111-222-333-1002";
/// The red part of each saved Static color, which names it below.
const RED: u8 = 200;
const GREEN: u8 = 71;
const BLUE: u8 = 1;

pub(super) fn lighting(red: u8) -> Value {
    let color = json!({"red":red,"green":9,"blue":5});
    json!({"effect":1,"color":color,"brightness":10,"parameters":{"kind":"static","color":color},"logoMode":null})
}
pub(super) fn unlit() -> Value {
    let color = json!({"red":0,"green":0,"blue":0});
    json!({"effect":0,"color":color,"brightness":0,"parameters":{"kind":"off"},"logoMode":null})
}
/// `value` as managed writes it: a `kind` discriminator goes first, where
/// `Value` sorts it by name.
fn text(value: &Value) -> String {
    match value {
        Value::Object(members) => {
            let mut members: Vec<_> = members.iter().collect();
            members.sort_by_key(|(name, _)| *name != "kind");
            let members: Vec<_> = members
                .into_iter()
                .map(|(name, value)| format!("{}:{}", json!(name), text(value)))
                .collect();
            format!("{{{}}}", members.join(","))
        }
        Value::Array(items) => {
            let items: Vec<_> = items.iter().map(text).collect();
            format!("[{}]", items.join(","))
        }
        other => other.to_string(),
    }
}
pub(super) fn put_profiles(files: &MemoryFiles, profiles: Value) {
    let mut document = files.document("profiles.json");
    document["profiles"] = profiles;
    files
        .bytes
        .lock()
        .unwrap()
        .insert("profiles.json".into(), text(&document).into_bytes());
    files.commit_configuration();
}
/// RED on external power and GREEN on Battery, with Game's Performance on
/// AC beside `game`, the lighting its rule sets there.
fn files(game: Value) -> MemoryFiles {
    let files = files_with_game(json!({"pluggedIn":{"performance":2}}));
    let mut profiles = files.document("profiles.json")["profiles"].clone();
    for (source, color) in [("pluggedIn", RED), ("usbC", RED), ("battery", GREEN)] {
        profiles[source]["lighting"] = lighting(color);
    }
    if !game.is_null() {
        profiles["applicationProfiles"][0]["overrides"]["pluggedIn"]["lighting"] = game;
    }
    put_profiles(&files, profiles);
    files
}
/// `files` with the tick wired, which activates the console user, and then
/// the report of `application`.
async fn running_with(files: MemoryFiles, application: &str) -> Rig {
    let rig = rig_at(files, 0);
    wired(&rig).await;
    let reported = report(&rig, 1, Some(application)).await;
    assert!(
        reported["result"]["status"].as_i64() < Some(2),
        "{reported}"
    );
    // The activation that waited for a status before the first report ends at
    // the next notice.
    power_notice(&rig);
    tick(&rig).await;
    assert_eq!(owed(&rig), None);
    rig
}
const GAME: &str = r"C:\Games\Game.exe";
const OTHER: &str = r"C:\Tools\Other.exe";
async fn running() -> Rig {
    running_with(files(Value::Null), GAME).await
}
/// The red part of the last frame drawn, and the frames drawn.
fn drawn(rig: &Rig) -> (u8, usize) {
    let s = rig.port.state.lock().unwrap();
    let red = s.matrix_frames.last().map_or(0, |(_, report)| {
        let (_, frame) = openblade_protocol::lighting::matrix::decode_feature_report(report)
            .expect("a valid matrix report");
        frame.slots().iter().map(|slot| slot.red).max().unwrap()
    });
    (red, s.matrix_frames.len())
}
fn lighting_setters(rig: &Rig) -> usize {
    lighting_override::setters(rig)
}
/// The manual lighting choice `red`, persistent or temporary.
async fn choose(rig: &Rig, n: u8, red: u8, lifetime: u8) {
    let settings = text(&lighting(red));
    let set = lighting_override::set(rig, n, Some(&settings), lifetime).await;
    assert_eq!(set, (1, RENDERED.into()));
}
pub(super) async fn save(rig: &Rig, n: u8, profiles: &Value) -> (i64, String) {
    let payload = text(&update(n, profiles)).into_bytes();
    let saved = rig
        .request_payload("updateProfiles", payload, USER, SID)
        .await;
    let result = &saved["result"];
    (
        result["status"].as_i64().unwrap(),
        result["message"].as_str().unwrap().to_owned(),
    )
}
fn message(response: &Value) -> &str {
    response["result"]["message"].as_str().unwrap()
}

/// The user's first report draws the saved lighting, and each power change
/// the new source's, once: one frame, then no lighting traffic at all until
/// the next change.
#[tokio::test]
async fn a_power_change_draws_the_new_sources_lighting_once() {
    let rig = running().await;
    assert_eq!(drawn(&rig), (RED, 1));
    let ac = rig.port.state.lock().unwrap().actual;
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(drawn(&rig), (GREEN, 2));
    assert_eq!(owed(&rig), None);
    let after = sent(&rig);
    let lighting = lighting_override::sent(&rig).len();
    tick(&rig).await;
    assert_eq!(sent(&rig), after);
    assert_eq!(lighting_override::sent(&rig).len(), lighting);
    replug(&rig, ac);
    tick(&rig).await;
    assert_eq!(drawn(&rig), (RED, 3));
    // Managed records every subsystem of a transition.
    #[cfg(feature = "service-diagnostics-export-v1")]
    {
        let results = rig.runtime.diagnostic_history().snapshot().unwrap().results;
        let of = |subsystem: &str| -> Vec<String> {
            results
                .iter()
                .filter(|result| result.subsystem == subsystem)
                .map(|result| result.status.clone())
                .collect()
        };
        // The report, the first notice's activation, which finds the lighting
        // drawn, and the two power changes.
        assert_eq!(of("Battery"), ["Unchanged"; 4]);
        let mut lighting = of("Lighting");
        lighting.sort();
        assert_eq!(lighting, ["Applied", "Applied", "Applied", "Unchanged"]);
    }
    rig.stop().await;
}

/// Off is written, confirmed by its own reading and shown in the status.
#[tokio::test]
async fn a_source_saved_as_off_switches_the_keyboard_off() {
    let files = files(Value::Null);
    let mut profiles = saved_profiles(&files);
    profiles["battery"]["lighting"] = unlit();
    put_profiles(&files, profiles);
    let rig = running_with(files, GAME).await;
    assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0);
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    assert_eq!(rig.runtime.keepalive_due_for_tests(), None);
    let shown = rig.get().await;
    let shown = &shown["status"]["confirmedState"]["lighting"];
    assert_eq!(shown["parameters"]["kind"], "off", "{shown}");
    rig.stop().await;
}
fn saved_profiles(files: &MemoryFiles) -> Value {
    files.document("profiles.json")["profiles"].clone()
}

/// An application rule's lighting comes with its application and leaves with
/// it. A report that changes no lighting sends none and says nothing of it.
#[tokio::test]
async fn an_application_rules_lighting_follows_the_foreground() {
    let rig = running_with(files(lighting(BLUE)), OTHER).await;
    assert_eq!(drawn(&rig), (RED, 1));
    let entered = report(&rig, 2, Some(GAME)).await;
    assert_eq!(entered["result"]["status"], 1, "{entered}");
    assert!(message(&entered).ends_with(RENDERED), "{entered}");
    assert_eq!(drawn(&rig), (BLUE, 2));
    let left = report(&rig, 3, Some(OTHER)).await;
    assert_eq!(left["result"]["status"], 1, "{left}");
    assert_eq!(drawn(&rig), (RED, 3));
    rig.stop().await;

    let rig = running().await;
    let setters = lighting_setters(&rig);
    let left = report(&rig, 2, Some(OTHER)).await;
    assert_eq!(left["result"]["status"], 1, "{left}");
    assert!(!message(&left).contains(RENDERED), "{left}");
    assert_eq!((drawn(&rig), lighting_setters(&rig)), ((RED, 1), setters));
    rig.stop().await;
}

/// A save that changes only lighting applies it while an application profile
/// is active. Without one a save applies nothing, as managed, and neither
/// does an edit under a manual choice, which decides the lighting.
#[tokio::test]
async fn a_save_applies_changed_lighting_only_with_an_active_application() {
    for (application, chosen, applies) in [
        (GAME, false, true),
        (OTHER, false, false),
        (GAME, true, false),
    ] {
        let rig = running_with(files(Value::Null), application).await;
        if chosen {
            choose(&rig, 2, BLUE, 1).await;
        }
        let before = drawn(&rig);
        let mut profiles = saved_profiles(&rig.files);
        for source in ["pluggedIn", "usbC"] {
            profiles[source]["lighting"] = lighting(GREEN);
        }
        let saved = save(&rig, 3, &profiles).await;
        if applies {
            assert_eq!(
                saved,
                (
                    1,
                    format!("Profiles were stored. {CONFIRMED} {AUTOMATIC} {RENDERED}")
                )
            );
            assert_eq!(drawn(&rig), (GREEN, 2));
        } else {
            assert_eq!(saved, (0, STORED.into()), "{application}");
            assert_eq!(drawn(&rig), before, "{application}");
        }
        rig.stop().await;
    }
}

/// A persistent manual choice decides the lighting at every source: a power
/// change keeps its renderer and its explicit ownership. A temporary one ends
/// with its source, and the new source's lighting takes over.
#[tokio::test]
async fn a_manual_choice_stands_until_it_ends() {
    for (lifetime, shown) in [(1, (BLUE, 2)), (0, (GREEN, 3))] {
        let rig = running().await;
        choose(&rig, 2, BLUE, lifetime).await;
        assert!(rig.runtime.explicit_lighting_for_tests());
        unplug(&rig);
        tick(&rig).await;
        assert_eq!(drawn(&rig), shown);
        assert_eq!(rig.runtime.explicit_lighting_for_tests(), lifetime == 1);
        rig.stop().await;
    }
}

/// Clearing a manual choice draws the lighting now in effect: the active
/// rule's, or the power profile's. The renderer is no longer the user's own
/// choice.
#[tokio::test]
async fn a_cleared_choice_brings_the_profiles_lighting_back() {
    for (game, shown) in [(Value::Null, RED), (lighting(GREEN), GREEN)] {
        let rig = running_with(files(game), GAME).await;
        choose(&rig, 2, BLUE, 1).await;
        rig.runtime.latch_lighting_drift_for_tests();
        assert_eq!(
            lighting_override::set(&rig, 3, None, 0).await,
            (1, RENDERED.into())
        );
        assert_eq!(drawn(&rig), (shown, 3));
        assert!(!rig.runtime.explicit_lighting_for_tests());
        assert!(!rig.runtime.lighting_drifted_for_tests());
        assert_eq!(rig.get().await["status"]["lightingOverride"], Value::Null);
        rig.stop().await;
    }
}

/// The clear stays stored when its lighting does not apply, and the reply
/// says both. On an unclassified adapter nothing is written, and the renderer
/// of the cleared choice ends.
#[tokio::test]
async fn a_clear_stays_stored_when_its_lighting_does_not_apply() {
    // Refused before anything was sent: the removal is published at once.
    let rig = running().await;
    choose(&rig, 2, BLUE, 1).await;
    let custody = rig.custody.clone();
    rig.port.state.lock().unwrap().on_mutation_retired = Some(Arc::new(move || {
        custody.fresh_refuse.store(true, Ordering::Release)
    }));
    let (_, reply) = lighting_override::set(&rig, 3, None, 0).await;
    rig.port.state.lock().unwrap().on_mutation_retired = None;
    rig.custody.fresh_refuse.store(false, Ordering::Release);
    assert!(
        reply.starts_with("Lighting override was cleared. Hardware result: "),
        "{reply}"
    );
    assert_eq!(drawn(&rig), (BLUE, 2));
    let published = rig
        .source
        .lock()
        .await
        .publications()
        .unwrap()
        .borrow()
        .active
        .clone();
    let published = serde_json::to_value(published.project_private(Some(SID))).unwrap();
    assert_eq!(published["lightingOverride"], Value::Null);
    rig.stop().await;

    let rig = running().await;
    choose(&rig, 2, BLUE, 1).await;
    rig.port.state.lock().unwrap().matrix_fail = Some(3);
    let (status, reply) = lighting_override::set(&rig, 3, None, 0).await;
    assert_eq!(status, 3, "{reply}");
    assert!(
        reply.starts_with("Lighting override was cleared. Hardware result: Lighting write is"),
        "{reply}"
    );
    assert_eq!(rig.get().await["status"]["lightingOverride"], Value::Null);
    rig.stop().await;

    let rig = running().await;
    choose(&rig, 2, BLUE, 1).await;
    rig.port.state.lock().unwrap().power_status = 3;
    let setters = lighting_setters(&rig);
    assert_eq!(
        lighting_override::set(&rig, 3, None, 0).await,
        (
            0,
            "Override cleared. Power-profile application waits for adapter classification.".into()
        )
    );
    assert_eq!((drawn(&rig), lighting_setters(&rig)), ((BLUE, 2), setters));
    assert_eq!(rig.runtime.keepalive_due_for_tests(), None);
    assert!(!rig.runtime.explicit_lighting_for_tests());
    rig.stop().await;
}

/// Lighting changed outside OpenBlade is left alone by an automatic change,
/// which still applies the rest, unless the user's saved policy lets OpenBlade
/// take the keyboard back.
#[tokio::test]
async fn lighting_changed_outside_openblade_is_kept_without_the_override_policy() {
    for always_override in [false, true] {
        let files = files(Value::Null);
        commit_lighting(&files, 0, always_override, 0);
        let rig = running_with(files, OTHER).await;
        rig.runtime.latch_lighting_drift_for_tests();
        let entered = report(&rig, 2, Some(GAME)).await;
        assert_eq!(performance(&rig.get().await), 2);
        let mut expected = (RED, 1);
        if always_override {
            assert_eq!(entered["result"]["status"], 1, "{entered}");
        } else {
            assert_eq!(entered["result"]["status"], 3, "{entered}");
            assert!(message(&entered).ends_with(PAUSED_LIGHTING), "{entered}");
        }
        assert_eq!(drawn(&rig), expected);
        assert_eq!(rig.runtime.lighting_drifted_for_tests(), !always_override);
        rig.runtime.latch_lighting_drift_for_tests();
        unplug(&rig);
        tick(&rig).await;
        if always_override {
            expected = (GREEN, 2);
        }
        assert_eq!(drawn(&rig), expected);
        assert_eq!(rig.runtime.lighting_drifted_for_tests(), !always_override);
        assert_eq!(owed(&rig), None);
        rig.stop().await;
    }
}

/// The lighting startup ends with the first lighting a reconciliation applied
/// for the user, although the thermal startup goes on under a HyperBoost this
/// process did not start: lighting changed outside OpenBlade is then kept.
#[cfg(feature = "service-hyperboost-v1")]
#[tokio::test]
async fn applied_lighting_ends_its_startup_while_the_thermal_one_lasts() {
    let rig = rig_at(files(lighting(BLUE)), 7);
    // Over a change found before the first reconciliation.
    rig.runtime.latch_lighting_drift_for_tests();
    report(&rig, 1, Some(OTHER)).await;
    assert_eq!(drawn(&rig), (RED, 1));
    rig.runtime.latch_lighting_drift_for_tests();
    for (n, path) in [(2, GAME), (3, OTHER), (4, GAME)] {
        let kept = report(&rig, n, Some(path)).await;
        assert!(message(&kept).ends_with(PAUSED_LIGHTING), "{kept}");
        assert_eq!(drawn(&rig), (RED, 1), "{n}");
        assert!(rig.runtime.lighting_drifted_for_tests());
    }
    rig.stop().await;
}

/// A startup lighting step whose matrix did not open leaves the lighting
/// startup open after the thermal one ended, so the next changed report applies the
/// saved lighting over what it finds. A controller that drops the startup
/// ends it instead.
#[tokio::test]
async fn a_refused_startup_leaves_lighting_owed_unless_a_controller_drops_it() {
    for controller in [false, true] {
        let rig = rig_at(files(lighting(BLUE)), 0);
        if controller {
            rig.custody.controller.store(true, Ordering::Release);
            report(&rig, 1, Some(OTHER)).await;
            rig.custody.controller.store(false, Ordering::Release);
        } else {
            rig.port.state.lock().unwrap().matrix_open_fails = true;
            report(&rig, 1, Some(OTHER)).await;
            rig.port.state.lock().unwrap().matrix_open_fails = false;
        }
        assert_eq!(owed(&rig), None, "{controller}");
        assert_eq!(drawn(&rig), (0, 0), "{controller}");
        rig.runtime.latch_lighting_drift_for_tests();
        let reply = report(&rig, 4, Some(GAME)).await;
        let kept = message(&reply).ends_with(PAUSED_LIGHTING);
        assert_eq!(kept, controller, "{reply}");
        let expected = if controller { (0, 0) } else { (BLUE, 1) };
        assert_eq!(drawn(&rig), expected, "{controller}");
        rig.stop().await;
    }
}

/// A user whose activation finds lighting changed outside OpenBlade gets
/// their own saved lighting.
#[tokio::test]
async fn an_activation_draws_the_saved_lighting_over_drift() {
    let rig = running().await;
    *rig.custody.current_sid.lock().unwrap() = SECOND.to_owned();
    rig.custody.lifecycle.ingress(SESSION_CHANGE, LOGON);
    tick(&rig).await;
    unplug(&rig);
    rig.runtime.latch_lighting_drift_for_tests();
    *rig.custody.current_sid.lock().unwrap() = SID.to_owned();
    rig.custody.lifecycle.ingress(SESSION_CHANGE, LOGON);
    tick(&rig).await;
    assert_eq!(drawn(&rig).0, GREEN);
    assert!(!rig.runtime.lighting_drifted_for_tests());
    rig.stop().await;
}

/// A keyboard the user gave to Windows Dynamic Lighting is neither read nor
/// written, and holds back nothing else.
#[tokio::test]
async fn a_delegated_keyboard_is_left_alone() {
    let files = files(Value::Null);
    commit_lighting(&files, 1, false, 0);
    let rig = running_with(files, GAME).await;
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(
        performance(&rig.get().await),
        &saved_battery_performance(&rig)
    );
    assert!(lighting_override::sent(&rig).is_empty());
    assert_eq!((drawn(&rig), owed(&rig)), ((0, 0), None));
    rig.stop().await;
}

/// The lighting step's last reply.
fn last(rig: &Rig) -> crate::installed::readiness::thermal_mutation::Outcome {
    rig.runtime.step_replies.borrow().last().cloned().unwrap()
}
/// The change `cause` makes, whose lighting frame ends in doubt.
async fn doubt(rig: &Rig, cause: impl FnOnce(&Rig)) {
    let next = drawn(rig).1 + 1;
    rig.port.state.lock().unwrap().matrix_fail = Some(next);
    cause(rig);
    tick(rig).await;
    rig.port.state.lock().unwrap().matrix_fail = None;
    assert_eq!(drawn(rig).1, next);
    assert!(rig.runtime.lighting_latched_for_tests());
}
/// `running_with(files, GAME)` on battery, plugged in with a frame that ended
/// in doubt, and the adapter's actual byte there.
async fn in_doubt(files: MemoryFiles) -> (Rig, u8) {
    let rig = running_with(files, GAME).await;
    let ac = rig.port.state.lock().unwrap().actual;
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(drawn(&rig), (GREEN, 2));
    doubt(&rig, |rig| replug(rig, ac)).await;
    (rig, ac)
}
/// The read the next change makes, which ends no doubt.
async fn read(rig: &Rig) {
    report(rig, 2, Some(OTHER)).await;
    assert_eq!(last(rig).message, PENDING);
    assert!(!rig.runtime.lighting_latched_for_tests());
}
/// Suspends the rig, and `resumed` ends it.
async fn suspended(rig: &Rig) {
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    rig.custody.lifecycle.ingress(POWER, 4);
    origin_ticks(rig, 2).await;
    tick(rig).await;
}
async fn resumed(rig: &Rig) {
    rig.custody.lifecycle.ingress(POWER, 18);
    rig.custody.scoped_fresh.store(false, Ordering::Release);
    settle(rig).await;
}
/// The ticks and restore passes after which nothing automatic is left to run.
async fn settle(rig: &Rig) {
    for _ in 0..3 {
        age(rig, pace());
        power_notice(rig);
        tick(rig).await;
        origin_ticks(rig, 35).await;
    }
}

/// A frame that may have reached the keyboard leaves its lighting in doubt at
/// that power source, and no automatic cause writes lighting there: managed
/// excludes the pending lighting from every transition (`GetWriteExclusions`,
/// ServiceControlRuntime.cs 17314-17316 and 19661-19668), whatever caused it
/// and whether or not it changes the lighting. The next power source draws.
#[tokio::test]
async fn no_change_writes_lighting_that_is_in_doubt() {
    held_through(&[
        "another application",
        "an application rule",
        "an expired lease",
        "an activation",
        "a performance save",
        "a lighting save",
    ])
    .await;
}
/// The same for what runs without a change of the profile in effect.
#[tokio::test]
async fn no_upkeep_writes_lighting_that_is_in_doubt() {
    held_through(&[
        "nothing",
        "a restore",
        "a resume",
        "a display off",
        "a keyboard that reads off",
        "an adapter without a class",
    ])
    .await;
}
async fn held_through(cases: &[&str]) {
    for &case in cases {
        let (rig, ac) = in_doubt(files(Value::Null)).await;
        if case == "a keyboard that reads off" {
            // No evidence of what the lit frame left.
            rig.port.state.lock().unwrap().lighting[0] = 0;
        }
        read(&rig).await;
        let setters = lighting_setters(&rig);
        match case {
            "nothing" => {}
            "another application" | "a keyboard that reads off" => {
                report(&rig, 3, Some(GAME)).await;
                // Nothing the change could retry for.
                assert_eq!((last(&rig).message.as_str(), owed(&rig)), (HELD, None));
            }
            "an application rule" => {
                let mut profiles = saved_profiles(&rig.files);
                profiles["applicationProfiles"][0]["overrides"]["pluggedIn"]["lighting"] =
                    lighting(BLUE);
                put_profiles(&rig.files, profiles);
                let reply = report(&rig, 3, Some(GAME)).await;
                assert!(message(&reply).ends_with(HELD), "{reply}");
            }
            "an expired lease" => rig.runtime.expire_application_lease(),
            "an activation" => {
                for sid in [SECOND, SID] {
                    *rig.custody.current_sid.lock().unwrap() = sid.to_owned();
                    rig.custody.lifecycle.ingress(SESSION_CHANGE, LOGON);
                    age(&rig, pace());
                    tick(&rig).await;
                }
                assert_eq!(last(&rig).message, HELD);
            }
            "a performance save" | "a lighting save" => {
                report(&rig, 3, Some(GAME)).await;
                let mut profiles = with_game_performance(&rig.files, 1);
                if case == "a lighting save" {
                    profiles = saved_profiles(&rig.files);
                    profiles["pluggedIn"]["lighting"] = lighting(BLUE);
                }
                let saved = save(&rig, 3, &profiles).await;
                assert!(saved.1.starts_with("Profiles were stored. "), "{saved:?}");
                assert!(saved.1.ends_with(HELD), "{saved:?}");
            }
            "a restore" => {
                let settings = openblade_domain::profile_set::LightingSettings::off();
                rig.runtime
                    .arm_restore_for_tests(SID, USER.session, settings);
            }
            "a resume" => {
                suspended(&rig).await;
                resumed(&rig).await;
            }
            "an adapter without a class" => {
                rig.port.state.lock().unwrap().actual = 0x10;
                let settings = openblade_domain::profile_set::LightingSettings::off();
                rig.runtime
                    .arm_restore_for_tests(SID, USER.session, settings);
                settle(&rig).await;
                rig.port.state.lock().unwrap().actual = ac;
            }
            _ => {
                let mut profiles = saved_profiles(&rig.files);
                for source in ["pluggedIn", "usbC"] {
                    profiles[source]["lightingPowerPolicy"]["turnOffWhenDisplayTurnsOff"] =
                        json!(true);
                }
                put_profiles(&rig.files, profiles);
                rig.runtime.report_display_for_tests(false);
            }
        }
        settle(&rig).await;
        assert_eq!(drawn(&rig), (RED, 3), "{case}");
        assert_eq!(lighting_setters(&rig), setters, "{case}");
        unplug(&rig);
        tick(&rig).await;
        assert_eq!(drawn(&rig), (GREEN, 4), "{case}");
        rig.stop().await;
    }
}

/// The subsystems the status names as unconfirmed.
async fn named(rig: &Rig) -> Value {
    rig.get().await["status"]["unconfirmedWrites"].clone()
}

/// While a doubt holds a restore back, its passes keep the candidate, ask the
/// device for nothing and publish nothing, with write access or without, so
/// the reply that says to set the lighting again stays, as managed returns
/// there (ServiceControlRuntime.cs 14526-14529). The status names Lighting
/// for as long, and no longer.
#[tokio::test]
async fn a_held_restore_is_silent_and_the_status_names_its_doubt() {
    let (rig, _) = in_doubt(files(Value::Null)).await;
    assert_eq!(named(&rig).await, json!([3]));
    read(&rig).await;
    let reply = report(&rig, 3, Some(GAME)).await;
    assert!(message(&reply).ends_with(HELD), "{reply}");
    let settings = openblade_domain::profile_set::LightingSettings::off();
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, settings);
    let asked = |rig: &Rig| {
        let lighting = lighting_override::sent(rig).len();
        (rig.port.state.lock().unwrap().sent.len(), lighting)
    };
    let before = asked(&rig);
    let said = published(&rig).await["message"].clone();
    for denied in [false, true] {
        rig.custody.write_denied.store(denied, Ordering::Release);
        for _ in 0..2 {
            origin_ticks(&rig, 31).await;
            assert!(rig.runtime.restore_pending_for_tests(), "{denied}");
            assert_eq!(rig.runtime.lighting_notice_for_tests(), None, "{denied}");
            assert_eq!(published(&rig).await["message"], said, "{denied}");
        }
        assert_eq!(asked(&rig), before, "{denied}");
    }
    rig.custody.write_denied.store(false, Ordering::Release);
    assert_eq!(named(&rig).await, json!([3]));
    unplug(&rig);
    assert_eq!(named(&rig).await, json!([]));
    tick(&rig).await;
    assert_eq!(drawn(&rig), (GREEN, 4));
    rig.stop().await;
}

/// A restore pass finds a doubt ended at another class from the reading
/// another step made, and restores there.
#[cfg(feature = "service-power-observation-v1")]
#[tokio::test]
async fn a_held_restore_runs_at_another_class() {
    let (rig, _) = in_doubt(files(Value::Null)).await;
    read(&rig).await;
    let settings = openblade_domain::profile_set::LightingSettings::off();
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, settings);
    let setters = lighting_setters(&rig);
    origin_ticks(&rig, 31).await;
    assert_eq!(lighting_setters(&rig), setters);
    rig.port.state.lock().unwrap().actual = 10;
    let generation = Fresh::power_generation(rig.custody.as_ref()).unwrap();
    rig.storage.observe_power(2, generation).unwrap();
    origin_ticks(&rig, 31).await;
    assert!(!rig.runtime.restore_pending_for_tests());
    assert!(lighting_setters(&rig) > setters);
    rig.stop().await;
}

/// A change whose thermal step is still owed is retried, and its lighting
/// write in doubt is not: the retries only read, also once that read ended.
#[tokio::test]
async fn a_retry_never_sends_the_changes_own_unconfirmed_lighting_again() {
    let rig = running().await;
    let ac = rig.port.state.lock().unwrap().actual;
    unplug(&rig);
    tick(&rig).await;
    let fail_the_thermal_step = |rig: &Rig| {
        let mut port = rig.port.state.lock().unwrap();
        port.power_timeout = Some(port.power_reads + 1);
    };
    doubt(&rig, |rig| {
        fail_the_thermal_step(rig);
        replug(rig, ac);
    })
    .await;
    assert_eq!((drawn(&rig), owed(&rig)), ((RED, 3), Some(1)));
    let setters = lighting_setters(&rig);
    fail_the_thermal_step(&rig);
    let read = report(&rig, 2, Some(GAME)).await;
    assert!(message(&read).ends_with(PENDING), "{read}");
    assert!(!rig.runtime.lighting_latched_for_tests());
    assert_eq!(owed(&rig), Some(2));
    rig.port.state.lock().unwrap().power_timeout = None;
    let last = report(&rig, 3, Some(GAME)).await;
    assert!(message(&last).ends_with(HELD), "{last}");
    assert_eq!(owed(&rig), None);
    settle(&rig).await;
    assert_eq!((drawn(&rig), lighting_setters(&rig)), ((RED, 3), setters));
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(drawn(&rig), (GREEN, 4));
    rig.stop().await;
}

/// Another power source ends the doubt and draws its own lighting, whichever
/// source the write in doubt was for and whatever caused it, also after a
/// sleep, and the source after that draws as well (managed 18865 and
/// 19425-19433). The step reads once before it writes.
#[tokio::test]
async fn a_change_of_power_source_draws_after_a_write_in_doubt() {
    for read in [false, true] {
        // Plugged in, in doubt.
        let (rig, ac) = in_doubt(files(Value::Null)).await;
        if read {
            settle(&rig).await;
        }
        unplug(&rig);
        settle(&rig).await;
        assert_eq!(drawn(&rig), (GREEN, 4), "{read}");
        replug(&rig, ac);
        tick(&rig).await;
        assert_eq!(drawn(&rig), (RED, 5), "{read}");
        // On battery, in doubt.
        doubt(&rig, unplug).await;
        if read {
            settle(&rig).await;
        }
        replug(&rig, ac);
        settle(&rig).await;
        assert_eq!(drawn(&rig), (RED, 7), "{read}");
        unplug(&rig);
        tick(&rig).await;
        assert_eq!(drawn(&rig), (GREEN, 8), "{read}");
        rig.stop().await;
    }
    // Unplugged and plugged in again before a tick.
    let (rig, ac) = in_doubt(files(Value::Null)).await;
    read(&rig).await;
    unplug(&rig);
    Fresh::power_generation(rig.custody.as_ref()).unwrap();
    replug(&rig, ac);
    settle(&rig).await;
    assert_eq!(drawn(&rig), (RED, 4));
    rig.stop().await;
    // Unplugged during sleep.
    let (rig, _) = in_doubt(files(Value::Null)).await;
    suspended(&rig).await;
    rig.port.state.lock().unwrap().actual = 0;
    rig.metadata.store(1, Ordering::Release);
    resumed(&rig).await;
    assert_eq!(drawn(&rig), (GREEN, 4));
    rig.stop().await;
    // An application rule's write in doubt.
    let rig = running_with(files(lighting(BLUE)), OTHER).await;
    rig.port.state.lock().unwrap().matrix_fail = Some(2);
    report(&rig, 2, Some(GAME)).await;
    assert_eq!(drawn(&rig), (BLUE, 2));
    rig.port.state.lock().unwrap().matrix_fail = None;
    unplug(&rig);
    settle(&rig).await;
    assert_eq!(drawn(&rig), (GREEN, 3));
    rig.stop().await;
}

/// Another adapter at the same Windows power is another power source too, and
/// the first one draws again when it comes back.
#[cfg(feature = "service-power-observation-v1")]
#[tokio::test]
async fn a_change_of_adapter_draws_after_a_write_in_doubt() {
    let (rig, ac) = in_doubt(blue_at_usb_c()).await;
    read(&rig).await;
    // The same class named anew is no other source.
    rig.runtime.class_news_for_tests(0);
    tick(&rig).await;
    assert_eq!(last(&rig).message, HELD);
    assert_eq!(drawn(&rig), (RED, 3));
    // A read that finds the doubt first costs one more attempt.
    let adapter = |actual, class| {
        rig.port.state.lock().unwrap().actual = actual;
        rig.runtime.class_news_for_tests(class);
        settle(&rig)
    };
    // It ends the doubt also when its own lighting could not be sent.
    rig.port.state.lock().unwrap().matrix_open_fails = true;
    adapter(10, 2).await;
    assert_eq!(drawn(&rig), (RED, 3));
    rig.port.state.lock().unwrap().matrix_open_fails = false;
    adapter(ac, 0).await;
    assert_eq!(drawn(&rig), (RED, 4));
    adapter(10, 2).await;
    assert_eq!(drawn(&rig), (BLUE, 5));
    adapter(ac, 0).await;
    assert_eq!(drawn(&rig), (RED, 6));
    // The user's own write, and the frame that keeps the lighting, know their
    // source as well.
    let settings = text(&lighting(GREEN));
    rig.port.state.lock().unwrap().matrix_fail = Some(7);
    let failed = lighting_override::set(&rig, 8, Some(&settings), 0).await;
    assert_eq!(failed.0, 3, "{failed:?}");
    assert_eq!(lighting_override::set(&rig, 9, None, 0).await.1, PENDING);
    adapter(10, 2).await;
    assert_eq!(drawn(&rig).1, 8);
    rig.port.state.lock().unwrap().matrix_fail = Some(9);
    origin_tick(&rig, std::time::Duration::from_secs(6)).await;
    assert!(rig.runtime.lighting_latched_for_tests());
    adapter(ac, 0).await;
    assert_eq!(drawn(&rig).1, 10);
    rig.stop().await;
}

/// Profiles with BLUE at the USB-C class.
#[cfg(feature = "service-power-observation-v1")]
fn blue_at_usb_c() -> MemoryFiles {
    let files = files(Value::Null);
    let mut profiles = saved_profiles(&files);
    profiles["usbC"]["lighting"] = lighting(BLUE);
    put_profiles(&files, profiles);
    files
}

/// Another adapter ends the doubt also when the only step there just read and
/// the first adapter is back at the next one.
#[cfg(feature = "service-power-observation-v1")]
#[tokio::test]
async fn an_adapter_that_came_and_went_ends_the_doubt() {
    let (rig, ac) = in_doubt(blue_at_usb_c()).await;
    rig.port.state.lock().unwrap().actual = 10;
    rig.runtime.class_news_for_tests(2);
    tick(&rig).await;
    assert_eq!(last(&rig).message, PENDING);
    assert_eq!(drawn(&rig), (RED, 3));
    rig.port.state.lock().unwrap().actual = ac;
    rig.runtime.class_news_for_tests(0);
    settle(&rig).await;
    assert_eq!(drawn(&rig), (RED, 4));
    rig.stop().await;
}

/// `work` until `reached`, and then dropped.
async fn dropped_once(work: impl Future<Output = ()>, reached: impl Fn() -> bool) {
    tokio::select! {
        () = work => panic!("it ended before it was dropped"),
        () = async {
            while !reached() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        } => {}
    }
}

/// A request and an automatic step dropped while their setter is held leave
/// the lighting in doubt at the class their job read: it holds there, and
/// another adapter ends it.
#[cfg(feature = "service-power-observation-v1")]
#[tokio::test]
async fn a_write_dropped_at_its_setter_is_in_doubt_at_its_class() {
    let mut dimmer = lighting(GREEN);
    dimmer["brightness"] = json!(40);
    for automatic in [false, true] {
        let files = blue_at_usb_c();
        let mut profiles = saved_profiles(&files);
        let rule = &mut profiles["applicationProfiles"][0]["overrides"]["pluggedIn"]["lighting"];
        *rule = dimmer.clone();
        put_profiles(&files, profiles);
        let rig = running_with(files, OTHER).await;
        let ac = rig.port.state.lock().unwrap().actual;
        let held = lighting_setters(&rig) + 1;
        let release = Arc::new(AtomicBool::new(false));
        rig.port.state.lock().unwrap().lighting_held = Some((held, release.clone()));
        let settings = text(&dimmer);
        let work = async {
            if automatic {
                report(&rig, 2, Some(GAME)).await;
            } else {
                lighting_override::set(&rig, 8, Some(&settings), 0).await;
            }
        };
        dropped_once(work, || lighting_setters(&rig) == held).await;
        release.store(true, Ordering::Release);
        rig.reader.drain_active().await.unwrap();
        rig.port.state.lock().unwrap().lighting_held = None;
        assert!(rig.runtime.lighting_latched_for_tests(), "{automatic}");
        let frames = drawn(&rig).1;
        settle(&rig).await;
        for n in 3..5 {
            report(&rig, n, Some(GAME)).await;
        }
        assert_eq!(last(&rig).message, HELD, "{automatic}");
        assert_eq!(lighting_setters(&rig), held, "{automatic}");
        assert_eq!(named(&rig).await, json!([3]));
        for (actual, class) in [(10, 2), (ac, 0)] {
            rig.port.state.lock().unwrap().actual = actual;
            rig.runtime.class_news_for_tests(class);
            settle(&rig).await;
        }
        assert!(drawn(&rig).1 > frames + 1, "{automatic}");
        assert_eq!(named(&rig).await, json!([]));
        rig.stop().await;
    }
}

/// A lighting job dropped before the lane registered it sent nothing, so it
/// leaves no doubt and automatic causes go on. One dropped after that does
/// (`a_write_dropped_at_its_setter_is_in_doubt_at_its_class`).
#[tokio::test]
async fn a_write_dropped_before_its_job_is_registered_leaves_no_doubt() {
    for case in ["set", "stepped", "keepalive"] {
        let rig = running().await;
        let (frames, setters) = (drawn(&rig).1, lighting_setters(&rig));
        let pause = rig.reader.registration_pause_for_tests();
        pause.set(1);
        let settings = text(&lighting(BLUE));
        let work = async {
            match case {
                "set" => {
                    lighting_override::set(&rig, 8, Some(&settings), 0).await;
                }
                "stepped" => {
                    let step = json!({"operation":"stepKeyboardBrightness","version":PROTOCOL_VERSION,"requestId":"dddddddd-bbbb-cccc-dddd-000000000009","direction":1,"lifetime":0});
                    rig.request(step).await;
                }
                _ => origin_tick(&rig, std::time::Duration::from_secs(6)).await,
            }
        };
        dropped_once(work, || pause.get() == 2).await;
        pause.set(0);
        assert!(!rig.runtime.lighting_latched_for_tests(), "{case}");
        assert_eq!(named(&rig).await, json!([]), "{case}");
        assert_eq!((drawn(&rig).1, lighting_setters(&rig)), (frames, setters));
        unplug(&rig);
        settle(&rig).await;
        assert_eq!(drawn(&rig), (GREEN, frames + 1), "{case}");
        rig.stop().await;
    }
}

/// The user's own request ends the doubt: the first only reads, as managed
/// refuses it while the write is pending, the next one writes, and automatic
/// causes write again after it, as does the next power source. A cleared
/// choice brings the profile's lighting back the same way, and one stored in
/// standby is drawn after it.
#[tokio::test]
async fn the_users_own_lighting_ends_a_doubt() {
    for case in ["set", "cleared", "standby", "stepped"] {
        let (rig, _) = in_doubt(files(Value::Null)).await;
        let settings = text(&lighting(BLUE));
        let refused = lighting_override::set(&rig, 8, Some(&settings), 1).await;
        assert_eq!(refused, (2, PENDING.into()));
        assert_eq!(named(&rig).await, json!([3]));
        match case {
            "set" => choose(&rig, 9, BLUE, 1).await,
            "cleared" => assert_eq!(lighting_override::set(&rig, 9, None, 1).await.0, 1),
            "stepped" => {
                let step = json!({"operation":"stepKeyboardBrightness","version":PROTOCOL_VERSION,"requestId":"dddddddd-bbbb-cccc-dddd-000000000009","direction":1,"lifetime":0});
                let stepped = rig.request(step).await;
                assert_eq!(stepped["result"]["status"], 1, "{stepped}");
                assert_eq!(drawn(&rig), (RED, 3));
                report(&rig, 2, Some(OTHER)).await;
            }
            _ => {
                suspended(&rig).await;
                let stored = lighting_override::set(&rig, 9, Some(&settings), 1).await;
                assert_eq!(stored.0, 0, "{stored:?}");
                resumed(&rig).await;
            }
        }
        let profiles = matches!(case, "cleared" | "stepped");
        let chosen = if profiles { RED } else { BLUE };
        assert_eq!(drawn(&rig), (chosen, 4), "{case}");
        assert_eq!(named(&rig).await, json!([]), "{case}");
        if !profiles {
            assert_eq!(lighting_override::set(&rig, 10, None, 1).await.0, 1);
            assert_eq!(drawn(&rig), (RED, 5), "{case}");
        }
        let frames = drawn(&rig).1;
        unplug(&rig);
        tick(&rig).await;
        assert_eq!(drawn(&rig), (GREEN, frames + 1), "{case}");
        rig.stop().await;
    }
}

/// A choice the user set that was stored and not sent is a new one: the next
/// automatic cause draws it.
#[tokio::test]
async fn a_stored_choice_that_was_not_sent_is_drawn_later() {
    let (rig, _) = in_doubt(files(Value::Null)).await;
    read(&rig).await;
    let queries = lighting_override::sent(&rig)
        .iter()
        .filter(|sent| !sent.1)
        .count();
    rig.port.state.lock().unwrap().lighting_query_timeout = Some(queries + 1);
    let settings = text(&lighting(BLUE));
    let unread = lighting_override::set(&rig, 9, Some(&settings), 1).await;
    assert_eq!(unread.0, 3, "{unread:?}");
    rig.port.state.lock().unwrap().lighting_query_timeout = None;
    assert_eq!(drawn(&rig), (RED, 3));
    report(&rig, 3, Some(GAME)).await;
    settle(&rig).await;
    assert_eq!(drawn(&rig), (BLUE, 4));
    rig.stop().await;
}

/// The one write a read confirms is an Off: found Off, nothing is in doubt,
/// as managed's readable Off settles its pending write (19441). Found lit, it
/// stays in doubt and is not sent again.
#[tokio::test]
async fn an_off_in_doubt_ends_once_the_keyboard_reads_off() {
    for off in [true, false] {
        let files = files(
            json!({"effect":0,"color":{"red":0,"green":0,"blue":0},"brightness":0,"parameters":{"kind":"off"},"logoMode":null}),
        );
        let rig = running_with(files, OTHER).await;
        let setters = lighting_setters(&rig);
        rig.port.state.lock().unwrap().lighting_timeout = Some(setters + 1);
        report(&rig, 2, Some(GAME)).await;
        assert!(rig.runtime.lighting_latched_for_tests());
        rig.port.state.lock().unwrap().lighting_timeout = None;
        rig.port.state.lock().unwrap().lighting[0] = if off { 0 } else { 25 };
        for n in 3..5 {
            report(&rig, n, Some(OTHER)).await;
        }
        settle(&rig).await;
        let expected = if off { (RED, 2) } else { (RED, 1) };
        assert_eq!(drawn(&rig), expected, "{off}");
        rig.stop().await;
    }
}

/// A lighting write still running at the bound may have reached the keyboard:
/// the change reports that, and nothing sends it again there.
#[tokio::test]
async fn a_lighting_write_dropped_at_the_bound_is_not_owed() {
    let files = files(Value::Null);
    let mut profiles = saved_profiles(&files);
    let mut dimmer = lighting(GREEN);
    dimmer["brightness"] = json!(40);
    profiles["battery"]["lighting"] = dimmer;
    put_profiles(&files, profiles);
    let rig = running_with(files, GAME).await;
    let ac = rig.port.state.lock().unwrap().actual;
    let held = lighting_setters(&rig) + 1;
    let release = Arc::new(AtomicBool::new(false));
    rig.port.state.lock().unwrap().lighting_held = Some((held, release.clone()));
    unplug(&rig);
    // It is held until the reconciliation dropped it, on the real clock.
    super::tick(&rig).await;
    assert_eq!(last(&rig).status, 3, "{}", last(&rig).message);
    assert!(rig.runtime.lighting_latched_for_tests());
    assert_eq!(owed(&rig), None);
    release.store(true, Ordering::Release);
    rig.port.state.lock().unwrap().lighting_held = None;
    for n in 2..4 {
        report(&rig, n, Some(OTHER)).await;
        settle(&rig).await;
    }
    let frames = drawn(&rig).1;
    assert_eq!(lighting_setters(&rig), held);
    assert_eq!(last(&rig).message, HELD);
    replug(&rig, ac);
    settle(&rig).await;
    assert_eq!(drawn(&rig), (RED, frames + 1));
    rig.stop().await;
}

/// One origin tick on a held clock (`Rig::held`), so a loaded host spends none
/// of its jobs' budgets.
async fn tick(rig: &Rig) {
    rig.held(HeldClock::CatchUp, Box::pin(super::tick(rig)))
        .await;
}
/// The Service's 500 ms origin step, `ticks` times.
async fn origin_ticks(rig: &Rig, ticks: usize) {
    for _ in 0..ticks {
        origin_tick(rig, std::time::Duration::ZERO).await;
    }
}
/// One origin step `late` after now.
async fn origin_tick(rig: &Rig, late: std::time::Duration) {
    let step = async {
        let now = tokio::time::Instant::now() + late;
        let maintain = rig.source.lock().await.maintain_lighting(now);
        match maintain {
            Some(maintain) => maintain.await,
            None => Ok(()),
        }
    };
    rig.held(HeldClock::Keep, Box::pin(step)).await.unwrap();
}

/// A power change beside another controller applies nothing, except the
/// lighting when the user's override policy lets OpenBlade light the keyboard
/// over it: that is drawn once, at the next origin step. Without the policy,
/// or once it is turned off, nothing is drawn, also after the controller left.
#[tokio::test]
async fn the_override_policy_draws_a_changes_lighting_beside_another_controller() {
    for (policy, revoked) in [(true, false), (true, true), (false, false)] {
        let case = format!("{policy} {revoked}");
        let files = files(Value::Null);
        commit_lighting(&files, 0, policy, 0);
        let rig = running_with(files, GAME).await;
        let writes = rig.port.state.lock().unwrap().writes;
        rig.custody.controller.store(true, Ordering::Release);
        unplug(&rig);
        tick(&rig).await;
        assert_eq!(rig.runtime.restore_pending_for_tests(), policy, "{case}");
        if revoked {
            commit_lighting(&rig.files, 0, false, 0);
            rig.custody.controller.store(false, Ordering::Release);
        }
        origin_ticks(&rig, 1).await;
        let expected = if policy && !revoked {
            (GREEN, 2)
        } else {
            (RED, 1)
        };
        assert_eq!(drawn(&rig), expected, "{case}");
        origin_ticks(&rig, 40).await;
        rig.custody.controller.store(false, Ordering::Release);
        origin_ticks(&rig, 40).await;
        report(&rig, 2, Some(GAME)).await;
        assert_eq!(drawn(&rig).0, expected.0, "{case}");
        assert!(!rig.runtime.restore_pending_for_tests(), "{case}");
        assert_eq!(rig.port.state.lock().unwrap().writes, writes, "{case}");
        rig.stop().await;
    }
}

/// With the override policy on, a change dropped beside another controller
/// while a write is in doubt keeps its lighting owed: another power source's
/// is drawn once the doubt was read, and the one in doubt is not sent again.
/// Managed keeps the candidate too (14526) and drops the doubt at the power
/// change (18865).
#[tokio::test]
async fn a_controller_after_a_doubt_keeps_the_next_changes_lighting_owed() {
    for unplugged in [true, false] {
        let files = files(Value::Null);
        commit_lighting(&files, 0, true, 0);
        let (rig, _) = in_doubt(files).await;
        rig.custody.controller.store(true, Ordering::Release);
        if unplugged {
            unplug(&rig);
        } else {
            rig.runtime.expire_application_lease();
        }
        tick(&rig).await;
        assert!(rig.runtime.restore_pending_for_tests());
        // One origin step reads and the next one draws.
        assert!(rig.runtime.lighting_latched_for_tests());
        origin_ticks(&rig, 1).await;
        assert_eq!(drawn(&rig), (RED, 3));
        assert!(!rig.runtime.lighting_latched_for_tests());
        origin_ticks(&rig, 1).await;
        let drew = drawn(&rig).1;
        settle(&rig).await;
        assert_eq!(drawn(&rig).1, drew);
        let expected = if unplugged { (GREEN, 4) } else { (RED, 3) };
        assert_eq!(drawn(&rig), expected);
        assert_eq!(rig.runtime.restore_pending_for_tests(), !unplugged);
        rig.stop().await;
    }
}

/// A failed look for controllers says nothing about who set the keyboard, so
/// an Off found after it is drawn over, as managed writes over an Off nobody
/// is known to have set.
#[tokio::test]
async fn an_off_after_a_detection_warning_alone_is_not_kept() {
    for dropped in [true, false] {
        let rig = running().await;
        let ac = rig.port.state.lock().unwrap().actual;
        rig.custody
            .controller_warning
            .store(true, Ordering::Release);
        rig.custody.controller.store(true, Ordering::Release);
        if dropped {
            unplug(&rig);
            tick(&rig).await;
        } else {
            origin_tick(&rig, std::time::Duration::from_secs(6)).await;
        }
        rig.custody.controller.store(false, Ordering::Release);
        rig.custody
            .controller_warning
            .store(false, Ordering::Release);
        rig.port.state.lock().unwrap().lighting[0] = 0;
        if dropped {
            replug(&rig, ac);
        } else {
            unplug(&rig);
        }
        tick(&rig).await;
        let expected = if dropped { RED } else { GREEN };
        assert_eq!(drawn(&rig), (expected, 2), "{dropped}");
        assert!(!rig.runtime.lighting_drifted_for_tests(), "{dropped}");
        rig.stop().await;
    }
}

/// While a suppression holds, an Off keyboard is as OpenBlade wants it, so
/// nothing is taken for a change from outside.
#[tokio::test]
async fn a_suppressed_keyboard_found_off_is_no_change_from_outside() {
    let files = files(Value::Null);
    let mut profiles = saved_profiles(&files);
    profiles["battery"]["lightingPowerPolicy"]["turnOffWhenDisplayTurnsOff"] = json!(true);
    put_profiles(&files, profiles);
    let rig = running_with(files, GAME).await;
    unplug(&rig);
    tick(&rig).await;
    rig.custody.controller.store(true, Ordering::Release);
    origin_tick(&rig, std::time::Duration::from_secs(6)).await;
    rig.runtime.report_display_for_tests(false);
    assert!(rig.runtime.suppressed_for_tests(&rig.storage, Some(1)));
    rig.custody.controller.store(false, Ordering::Release);
    rig.port.state.lock().unwrap().lighting[0] = 0;
    report(&rig, 2, Some(OTHER)).await;
    assert!(rig.runtime.suppressions_for_tests().any());
    assert!(!rig.runtime.lighting_drifted_for_tests());
    rig.stop().await;
}

/// The keyboard turned Off while another controller ran stays Off after that
/// controller left, as managed keeps it, until the user chooses lighting or
/// signs in anew. A keyboard still lit follows the next change, and so does
/// any Off under the override policy.
#[tokio::test]
async fn an_off_set_beside_another_controller_is_kept_after_it_left() {
    for (off, policy) in [(true, false), (true, true), (false, false)] {
        let case = format!("{off} {policy}");
        let files = files(Value::Null);
        commit_lighting(&files, 0, policy, 0);
        let rig = running_with(files, GAME).await;
        let ac = rig.port.state.lock().unwrap().actual;
        rig.custody.controller.store(true, Ordering::Release);
        unplug(&rig);
        tick(&rig).await;
        if off {
            rig.port.state.lock().unwrap().lighting[0] = 0;
        }
        rig.custody.controller.store(false, Ordering::Release);
        let before = drawn(&rig);
        replug(&rig, ac);
        tick(&rig).await;
        let kept = off && !policy;
        assert_eq!(rig.runtime.lighting_drifted_for_tests(), kept, "{case}");
        assert_eq!(last(&rig).message == PAUSED_LIGHTING, kept, "{case}");
        if kept {
            assert_eq!(drawn(&rig), before, "{case}");
            assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
            // The user's own choice takes the keyboard back.
            choose(&rig, 2, BLUE, 0).await;
            unplug(&rig);
            tick(&rig).await;
            assert_eq!(drawn(&rig).0, GREEN);
        } else {
            assert_eq!(drawn(&rig).0, RED, "{case}");
        }
        // With no controller since, an Off is nobody's: a closed lid leaves
        // one too.
        rig.port.state.lock().unwrap().lighting[0] = 0;
        report(&rig, 3, Some(OTHER)).await;
        power_notice(&rig);
        if kept {
            replug(&rig, ac);
        } else {
            unplug(&rig);
        }
        tick(&rig).await;
        assert_eq!(drawn(&rig).0, if kept { RED } else { GREEN }, "{case}");
        assert!(!rig.runtime.lighting_drifted_for_tests(), "{case}");
        rig.stop().await;
    }
}

/// A controller that only the renderer's keepalive met counts as well. An
/// unread keyboard is not written and stays owed, and a source saved as Off
/// changes nothing.
#[tokio::test]
async fn an_off_after_the_keepalive_met_a_controller_is_kept_too() {
    for case in ["kept", "unread", "saved off"] {
        let files = files(Value::Null);
        if case == "saved off" {
            let mut profiles = saved_profiles(&files);
            profiles["battery"]["lighting"] = unlit();
            put_profiles(&files, profiles);
        }
        let rig = running_with(files, GAME).await;
        rig.custody.controller.store(true, Ordering::Release);
        origin_tick(&rig, std::time::Duration::from_secs(6)).await;
        rig.custody.controller.store(false, Ordering::Release);
        rig.port.state.lock().unwrap().lighting[0] = 0;
        let sent = lighting_override::sent(&rig);
        let queries = sent.iter().filter(|sent| !sent.1).count();
        if case == "unread" {
            rig.port.state.lock().unwrap().lighting_query_timeout = Some(queries + 1);
        }
        unplug(&rig);
        tick(&rig).await;
        assert_eq!(drawn(&rig), (RED, 1), "{case}");
        let latched = rig.runtime.lighting_drifted_for_tests();
        assert_eq!(latched, case == "kept", "{case}");
        assert_eq!(owed(&rig), (case == "unread").then_some(1), "{case}");
        rig.stop().await;
    }
}

/// The user's lighting startup lights a keyboard another controller left Off,
/// as it applies over any change from outside.
#[tokio::test]
async fn a_startup_lights_a_keyboard_a_controller_left_off() {
    let rig = rig_at(files(Value::Null), 0);
    // A lighting request refused beside the controller ends no startup.
    rig.custody.controller.store(true, Ordering::Release);
    let settings = text(&lighting(BLUE));
    let refused = lighting_override::set(&rig, 2, Some(&settings), 1).await;
    assert_ne!(refused.0, 1, "{refused:?}");
    rig.custody.controller.store(false, Ordering::Release);
    rig.port.state.lock().unwrap().lighting[0] = 0;
    report(&rig, 1, Some(OTHER)).await;
    assert_eq!(drawn(&rig), (RED, 1));
    assert!(!rig.runtime.lighting_drifted_for_tests());
    rig.stop().await;
}

/// An Off OpenBlade wrote is no change from outside, whoever ran meanwhile.
#[tokio::test]
async fn openblades_own_off_is_not_taken_for_a_controllers() {
    let files = files(Value::Null);
    let mut profiles = saved_profiles(&files);
    profiles["battery"]["lighting"] = unlit();
    put_profiles(&files, profiles);
    let rig = running_with(files, GAME).await;
    let ac = rig.port.state.lock().unwrap().actual;
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    rig.custody.controller.store(true, Ordering::Release);
    replug(&rig, ac);
    tick(&rig).await;
    rig.custody.controller.store(false, Ordering::Release);
    report(&rig, 2, Some(OTHER)).await;
    assert_eq!(drawn(&rig).0, RED);
    assert!(!rig.runtime.lighting_drifted_for_tests());
    rig.stop().await;
}

/// A step that could not read the keyboard sent nothing: the change stays
/// owed, performance and fans are not repeated in doubt, and the next report
/// draws it.
#[tokio::test]
async fn an_unread_keyboard_keeps_the_change_owed() {
    let rig = running().await;
    let queries = lighting_override::sent(&rig)
        .iter()
        .filter(|sent| !sent.1)
        .count();
    rig.port.state.lock().unwrap().lighting_query_timeout = Some(queries + 1);
    unplug(&rig);
    tick(&rig).await;
    assert_eq!((drawn(&rig), owed(&rig)), ((RED, 1), Some(1)));
    rig.port.state.lock().unwrap().lighting_query_timeout = None;
    report(&rig, 2, Some(OTHER)).await;
    assert_eq!((drawn(&rig), owed(&rig)), ((GREEN, 2), None));
    rig.stop().await;
}

/// A power source the lighting step could not read keeps the change owed as
/// well, with nothing drawn.
#[tokio::test]
async fn an_unread_power_source_keeps_the_change_owed() {
    let rig = running().await;
    let ac = rig.port.state.lock().unwrap().actual;
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(drawn(&rig), (GREEN, 2));
    let state = rig.port.state.clone();
    battery::after_the_battery_step(&rig, move || {
        let mut port = state.lock().unwrap();
        port.power_timeout = Some(port.power_reads + 1);
    });
    replug(&rig, ac);
    tick(&rig).await;
    assert_eq!((drawn(&rig), owed(&rig)), ((GREEN, 2), Some(1)));
    {
        let mut port = rig.port.state.lock().unwrap();
        port.on_mutation_retired = None;
        port.power_timeout = None;
    }
    report(&rig, 2, Some(OTHER)).await;
    assert_eq!((drawn(&rig), owed(&rig)), ((RED, 3), None));
    rig.stop().await;
}

/// Lighting the change applied, Off included, supersedes a restore owed from
/// before it.
#[tokio::test]
async fn an_applied_change_supersedes_an_owed_restore() {
    let files = files(Value::Null);
    let mut profiles = saved_profiles(&files);
    profiles["battery"]["lighting"] = unlit();
    put_profiles(&files, profiles);
    let rig = running_with(files, GAME).await;
    let earlier = openblade_domain::profile_set::LightingSettings::off();
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, earlier);
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    assert!(!rig.runtime.restore_pending_for_tests());
    rig.stop().await;
}

/// A keyboard whose lighting collection does not open is a lasting refusal:
/// nothing is owed, so no retry repeats it.
#[tokio::test]
async fn a_keyboard_that_does_not_open_is_not_retried() {
    let rig = running().await;
    rig.port.state.lock().unwrap().matrix_open_fails = true;
    unplug(&rig);
    tick(&rig).await;
    let last = rig.runtime.step_replies.borrow().last().unwrap().clone();
    assert_eq!(last.status, 2, "{}", last.message);
    assert_eq!((drawn(&rig), owed(&rig)), ((RED, 1), None));
    rig.stop().await;
}

/// A write the keyboard did not keep was put back, and the reply says a
/// command was sent.
#[tokio::test]
async fn a_write_put_back_is_reported_as_sent() {
    let files = files(Value::Null);
    let mut profiles = saved_profiles(&files);
    profiles["applicationProfiles"][0]["overrides"]["pluggedIn"] = json!({"lighting":unlit()});
    put_profiles(&files, profiles);
    let rig = running_with(files, OTHER).await;
    let next = lighting_setters(&rig) + 1;
    rig.port.state.lock().unwrap().lighting_ignore = vec![next];
    let entered = report(&rig, 2, Some(GAME)).await;
    assert_eq!(entered["result"]["status"], 3, "{entered}");
    assert!(!rig.runtime.lighting_latched_for_tests());
    assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0);
    assert_eq!(owed(&rig), None);
    rig.stop().await;
}

/// A lighting refusal that could be retried is not, once the battery step
/// before it sent a command that it could not confirm to the end.
#[tokio::test]
async fn a_retry_repeats_no_battery_command() {
    let files = files(Value::Null);
    let mut profiles = saved_profiles(&files);
    profiles["battery"]["batteryProtectionEnabled"] = json!(false);
    put_profiles(&files, profiles);
    let rig = running_with(files, GAME).await;
    let queries = lighting_override::sent(&rig)
        .iter()
        .filter(|sent| !sent.1)
        .count();
    rig.port.state.lock().unwrap().lighting_query_timeout = Some(queries + 1);
    // A repeated resume ends the admission the battery step held.
    let custody = rig.custody.clone();
    battery::after_the_battery_step(&rig, move || custody.lifecycle.ingress(POWER, RESUME));
    unplug(&rig);
    tick(&rig).await;
    rig.port.state.lock().unwrap().on_mutation_retired = None;
    let replies = rig.runtime.step_replies.borrow().clone();
    assert!(
        replies[2]
            .message
            .ends_with("submission evidence is retained."),
        "{}",
        replies[2].message
    );
    assert_eq!((replies.len(), replies[3].status), (4, 2));
    assert_eq!((drawn(&rig), owed(&rig)), ((RED, 1), None));
    rig.stop().await;
}

/// A save that changes only the limited adapter's lighting, with the full one
/// connected, leaves the keyboard alone, even one that no longer shows the
/// lighting in effect.
#[tokio::test]
async fn a_change_at_another_source_writes_no_lighting() {
    let rig = running().await;
    rig.port.state.lock().unwrap().lighting[0] = 0x10;
    let setters = lighting_setters(&rig);
    let mut profiles = saved_profiles(&rig.files);
    profiles["usbC"]["lighting"] = lighting(BLUE);
    assert_eq!(save(&rig, 3, &profiles).await, (0, STORED.into()));
    assert_eq!((drawn(&rig), lighting_setters(&rig)), ((RED, 1), setters));
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0x10);
    assert_eq!(owed(&rig), None);
    rig.stop().await;
}

/// The Fan Stop fence that every writer honours, raised while the change
/// runs, stops the lighting before it reads.
#[cfg(feature = "service-fan-stop-v1")]
#[tokio::test]
async fn a_fence_raised_during_the_change_stops_the_lighting() {
    use openblade_domain::fan_stop::reservation::StartupDisposition;
    let rig = running().await;
    let startup = rig.reader.fan_stop_startup().clone();
    battery::after_the_battery_step(&rig, move || {
        startup.set(StartupDisposition::Unresolved);
    });
    let before = lighting_override::sent(&rig).len();
    unplug(&rig);
    tick(&rig).await;
    rig.port.state.lock().unwrap().on_mutation_retired = None;
    assert_eq!(
        rig.runtime.step_replies.borrow().last().unwrap().message,
        crate::service_status::fan_stop::RECOVERY
    );
    assert_eq!(lighting_override::sent(&rig).len(), before);
    assert_eq!((drawn(&rig), owed(&rig)), ((RED, 1), None));
    rig.stop().await;
}

/// A battery setter in doubt fences the store, and the lighting after it is
/// not touched.
#[tokio::test]
async fn a_fenced_battery_step_stops_the_lighting() {
    let files = files(Value::Null);
    let mut profiles = saved_profiles(&files);
    profiles["battery"]["batteryProtectionEnabled"] = json!(false);
    put_profiles(&files, profiles);
    let rig = running_with(files, GAME).await;
    let before = lighting_override::sent(&rig).len();
    rig.port.state.lock().unwrap().battery_bad_ack = true;
    unplug(&rig);
    tick(&rig).await;
    assert!(rig.storage.pending());
    assert_eq!(lighting_override::sent(&rig).len(), before);
    assert_eq!(drawn(&rig), (RED, 1));
    rig.origin.stop();
    assert!(rig.source.lock().await.drain().await.is_err());
}

/// A display already off when the laptop moves to a source whose policy turns
/// the keyboard off with it: the step adopts the report and switches the
/// keyboard off instead of drawing the source's lighting.
#[tokio::test]
async fn a_power_change_adopts_the_display_off_its_policy_enables() {
    let files = files(Value::Null);
    let mut profiles = saved_profiles(&files);
    profiles["battery"]["lightingPowerPolicy"]["turnOffWhenDisplayTurnsOff"] = json!(true);
    put_profiles(&files, profiles);
    let rig = running_with(files, GAME).await;
    rig.runtime.report_display_for_tests(false);
    assert!(!rig.runtime.suppressions_for_tests().any());
    unplug(&rig);
    tick(&rig).await;
    assert!(rig.runtime.suppressions_for_tests().any());
    assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
    assert_eq!(drawn(&rig), (RED, 1));
    rig.stop().await;
}
