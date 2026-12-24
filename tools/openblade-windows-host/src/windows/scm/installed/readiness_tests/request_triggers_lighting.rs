//! The lighting step of a reconciliation (`lighting_step`): the keyboard
//! follows the power source, the application rules, the saved profiles and
//! the user after performance, fans and the battery policy, and comes back
//! when a manual lighting choice is cleared. Each case drives the rig's
//! reports, saves and lifecycle tick over the in-memory store and scripted
//! mailbox and matrix; no hardware or operating-system supplier is reached.
use super::super::super::super::{lighting_override, lighting_policy::commit_lighting};
use super::*;

const RENDERED: &str =
    "Lighting command completed, but this laptop does not report the resulting state.";
const PAUSED_LIGHTING: &str = "Automatic lighting profile application is paused because the setting changed outside OpenBlade.";
const PENDING: &str =
    "Lighting was not written because OpenBlade must confirm the current laptop state first.";
/// `WTS_SESSION_LOGON`.
const LOGON: u32 = 5;
/// The red part of each saved Static color, which names it below.
const RED: u8 = 200;
const GREEN: u8 = 71;
const BLUE: u8 = 1;

fn lighting(red: u8) -> Value {
    let color = json!({"red":red,"green":9,"blue":5});
    json!({"effect":1,"color":color,"brightness":10,"parameters":{"kind":"static","color":color},"logoMode":null})
}
fn unlit() -> Value {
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
fn put_profiles(files: &MemoryFiles, profiles: Value) {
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
async fn save(rig: &Rig, n: u8, profiles: &Value) -> (i64, String) {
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
    const SECOND: &str = "S-1-5-21-111-222-333-1002";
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

/// A frame that may have reached the keyboard is not sent again: the next
/// trigger only reads, and the retry after that read draws the lighting then
/// in effect.
#[tokio::test]
async fn an_unconfirmed_frame_is_read_before_anything_is_drawn_again() {
    let rig = running().await;
    let ac = rig.port.state.lock().unwrap().actual;
    rig.port.state.lock().unwrap().matrix_fail = Some(2);
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(drawn(&rig).1, 2);
    assert!(rig.runtime.lighting_latched_for_tests());
    // Not retried by itself, and performance and battery stay unfenced.
    assert_eq!(owed(&rig), None);
    assert!(!rig.storage.pending());
    let setters = lighting_setters(&rig);
    replug(&rig, ac);
    tick(&rig).await;
    assert_eq!((drawn(&rig).1, lighting_setters(&rig)), (2, setters));
    assert!(!rig.runtime.lighting_latched_for_tests());
    assert_eq!(owed(&rig), Some(1));
    assert_eq!(
        rig.runtime.step_replies.borrow().last().unwrap().message,
        PENDING
    );
    report(&rig, 2, Some(OTHER)).await;
    assert_eq!(drawn(&rig), (RED, 3));
    assert_eq!(owed(&rig), None);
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
