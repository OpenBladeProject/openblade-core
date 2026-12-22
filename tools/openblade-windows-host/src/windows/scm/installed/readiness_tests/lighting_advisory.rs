//! The Windows Dynamic Lighting advisory through the installed dispatcher:
//! managed's replies and published advisories, replayed from
//! `tests/data/dynamic-lighting-service-vectors.json`, and that nothing reads
//! the advisory but status. The rig's firmware versions name a listed laptop,
//! since the exact RZ09-0581, the only laptop native admits, has no
//! LampArray.
use super::lighting_policy::{foreign_status, inactive_status, published, reply, request, written};
use super::*;

const VECTORS: &str =
    include_str!("../../../../../tests/data/dynamic-lighting-service-vectors.json");
const ADVISORY: &str = "windowsDynamicLightingAdvisory";
const OTHER: &str = "S-1-5-21-111-222-333-1002";
/// `SERVICE_CONTROL_SESSIONCHANGE` and `WTS_CONSOLE_CONNECT`.
const SESSION_CHANGE: u32 = 14;
const CONSOLE_CONNECT: u32 = 1;

/// The console session's user as Windows names it.
type Console = Rc<RefCell<Option<&'static str>>>;

/// A rig whose laptop is `model`, verified, with a Static renderer, and whose
/// console user the first lifecycle tick activated.
async fn verified(model: &str) -> (Rig, Console) {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    let console: Console = Rc::new(RefCell::new(Some(SID)));
    let read = console.clone();
    rig.runtime
        .read_console(move || (*read.borrow()).map(|sid| (sid.to_owned(), USER.session)));
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    let epoch = rig.custody.clone();
    rig.runtime
        .read_admission_epoch(move || epoch.lifecycle.active());
    let custody = rig.custody.clone();
    rig.runtime
        .read_power_generation(move || custody.lifecycle.observe_power_kind(None));
    rig.custody.lifecycle.observe_power_kind(Some(2));
    tick(&rig).await;
    rig.reader.identify_laptop_for_tests(model);
    read_device(&rig, 90).await;
    rig.start_static_renderer().await;
    let status = rig.get().await["status"].clone();
    assert_eq!(status["deviceVerified"], true, "{status}");
    assert_eq!(status["firmware"]["modelNumber"], model, "{status}");
    assert_eq!(status[ADVISORY], 0, "{status}");
    (rig, console)
}

/// A performance request, whose confirmed read verifies the laptop.
async fn read_device(rig: &Rig, n: u8) {
    let set = rig.set(n, value(2, 1)).await;
    assert_eq!(set["result"]["status"], 1, "{set}");
}

async fn tick(rig: &Rig) {
    let reconcile = rig.source.lock().await.reconcile_lifecycle();
    if let Some(reconcile) = reconcile {
        reconcile.await.unwrap();
    }
}

/// `user` signs in to the console and the lifecycle tick activates them.
async fn activate(rig: &Rig, console: &Console, user: &'static str) {
    *console.borrow_mut() = Some(user);
    rig.custody
        .lifecycle
        .ingress(SESSION_CHANGE, CONSOLE_CONNECT);
    tick(rig).await;
}

fn report(n: u8, model: &str, advisory: i64) -> Value {
    request(
        n,
        "reportWindowsDynamicLightingAdvisory",
        json!({"modelNumber": model, "advisory": advisory}),
    )
}

/// What lighting owns and shows, which no report may change.
async fn lighting(rig: &Rig) -> Value {
    let status = published(rig).await;
    json!({
        "written": json!(written(rig)),
        "ownership": status["lightingRendererOwnership"],
        "suppressions": status["lightingSuppressions"],
        "mode": status["keyboardLightingControlMode"],
        "message": status["message"],
    })
}

fn user(name: &Value) -> &'static str {
    match name.as_str().unwrap() {
        "first" => SID,
        "other" => OTHER,
        other => panic!("{other}"),
    }
}

#[tokio::test]
async fn managed_scenarios_replay_through_the_dispatcher() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let scenarios = vectors["scenarios"].as_array().unwrap();
    assert!(!scenarios.is_empty());
    for scenario in scenarios {
        let name = scenario["name"].as_str().unwrap();
        let (rig, console) = verified(scenario["model"].as_str().unwrap()).await;
        let steps = scenario["steps"].as_array().unwrap();
        let expected = scenario["expect"].as_array().unwrap();
        assert_eq!(steps.len(), expected.len(), "{name}");
        for (n, (step, expect)) in (10..).zip(steps.iter().zip(expected)) {
            if let Some(told) = step.get("report") {
                rig.get().await;
                let before = lighting(&rig).await;
                let revision = published(&rig).await["revision"].clone();
                let response = rig
                    .request_as(
                        report(
                            n,
                            told["model"].as_str().unwrap(),
                            told["advisory"].as_i64().unwrap(),
                        ),
                        USER,
                        user(&told["user"]),
                    )
                    .await;
                let (status, message) = reply(&response);
                assert_eq!(json!(status), expect["status"], "{name} {step}");
                assert_eq!(json!(message), expect["message"], "{name} {step}");
                assert_eq!(
                    json!(published(&rig).await["revision"] != revision),
                    expect["published"],
                    "{name} {step}"
                );
                assert_eq!(lighting(&rig).await, before, "{name} {step}");
                assert_eq!(
                    published(&rig).await[ADVISORY],
                    expect["advisory"],
                    "{name} {step}"
                );
            } else if let Some(who) = step.get("activate") {
                activate(&rig, &console, user(who)).await;
            } else if let Some(controls) = step.get("session") {
                *console.borrow_mut() = controls.as_bool().unwrap().then_some(SID);
            } else if let Some(present) = step.get("device") {
                if present.as_bool().unwrap() {
                    read_device(&rig, 91).await;
                } else {
                    for _ in 0..3 {
                        rig.reader.probed(false);
                    }
                }
            } else {
                assert_eq!(step["observe"], true, "{step}");
            }
            // The next refresh, in the owner's view and in every other.
            let status = rig.get().await["status"].clone();
            assert_eq!(status[ADVISORY], expect["advisory"], "{name} {step}");
            for view in [foreign_status(&rig).await, inactive_status(&rig).await] {
                assert_eq!(view[ADVISORY], expect["advisory"], "{name} {step}");
            }
        }
        rig.stop().await;
    }
}

/// A report whose session has no named console user is refused, and an
/// observation that outlives the name is Unknown until Windows names the same
/// user again.
#[tokio::test]
async fn an_unnamed_console_user_reports_nothing() {
    const SESSION: &str =
        "Windows Dynamic Lighting reports require the active local Windows session.";
    let (rig, console) = verified("RZ09-0528").await;
    *console.borrow_mut() = None;
    let refused = rig.request(report(2, "RZ09-0528", 2)).await;
    assert_eq!(reply(&refused), (2, SESSION));
    *console.borrow_mut() = Some(SID);
    assert_eq!(rig.get().await["status"][ADVISORY], 0, "nothing was kept");
    rig.stop().await;
}

/// Managed's session check needs every one of its parts: an interactive
/// caller, in the session it controls, signed in to the console as the
/// reporting user.
#[tokio::test]
async fn a_report_comes_from_the_console_user_s_own_session() {
    let (rig, _console) = verified("RZ09-0528").await;
    let reports = |caller, sid| rig.runtime.reports_for_console(caller, sid);
    assert!(reports(USER, SID));
    assert!(!reports(USER, OTHER));
    for (part, caller) in [
        Caller {
            logon: Logon::RemoteInteractive,
            ..USER
        },
        Caller {
            control_session: None,
            ..USER
        },
        Caller {
            control_session: Some(USER.session + 1),
            ..USER
        },
        Caller {
            session: USER.session + 1,
            control_session: Some(USER.session + 1),
            ..USER
        },
    ]
    .into_iter()
    .enumerate()
    {
        assert!(!reports(caller, SID), "{part}");
    }
    rig.stop().await;
}

/// An observation speaks for one laptop model. Another verified model is
/// Unknown until its own report.
#[tokio::test]
async fn an_observation_does_not_speak_for_another_model() {
    let (rig, _console) = verified("RZ09-0528").await;
    rig.request(report(2, "RZ09-0528", 2)).await;
    assert_eq!(rig.get().await["status"][ADVISORY], 2);
    rig.reader.identify_laptop_for_tests("RZ09-0529");
    assert_eq!(rig.get().await["status"][ADVISORY], 0);
    rig.stop().await;
}

/// The codec refuses Unknown and an undefined advisory, so neither replaces
/// what was recorded.
#[tokio::test]
async fn an_advisory_no_agent_reports_replaces_nothing() {
    let (rig, _console) = verified("RZ09-0528").await;
    rig.request(report(2, "RZ09-0528", 2)).await;
    for undefined in [0, 3] {
        let reply =
            super::lighting_policy::exchange_as(&rig, &report(3, "RZ09-0528", undefined), USER)
                .await;
        assert!(reply.is_empty(), "{undefined}");
    }
    assert_eq!(rig.get().await["status"][ADVISORY], 2);
    rig.stop().await;
}

/// The same lighting requests, with and without a recorded advisory: every
/// reply, every write and every published lighting member is the same.
#[tokio::test]
async fn lighting_does_the_same_whatever_the_advisory_says() {
    let mut seen = Vec::new();
    for advisory in [None, Some(1), Some(2)] {
        let (rig, _console) = verified("RZ09-0528").await;
        if let Some(advisory) = advisory {
            rig.request(report(2, "RZ09-0528", advisory)).await;
        }
        let expected = advisory.unwrap_or(0);
        assert_eq!(rig.get().await["status"][ADVISORY], expected);
        let mut trace = Vec::new();
        for (n, operation, body) in [
            (
                3,
                "setExternalLightingOverridePolicy",
                json!({"enabled": true}),
            ),
            (
                4,
                "setLightingSuppression",
                json!({"reason": 0, "suppressed": false}),
            ),
            (5, "setKeyboardLightingControlMode", json!({"mode": 0})),
            (6, "setKeyboardLightingControlMode", json!({"mode": 1})),
            (7, "setLightingOverride", json!({"value": null})),
        ] {
            let response = rig.request(request(n, operation, body)).await;
            trace.push(json!([response["result"], lighting(&rig).await]));
        }
        assert_eq!(rig.get().await["status"][ADVISORY], expected);
        seen.push(trace);
        rig.stop().await;
    }
    assert_eq!(seen[0], seen[1]);
    assert_eq!(seen[0], seen[2]);
}

/// The advisory is advice: no lighting, ownership or restore source names it,
/// but for the slot it is kept in and the request that records it.
#[test]
fn no_lighting_source_reads_the_advisory() {
    for (name, source, allowed) in [
        ("controls", include_str!("../lighting_controls.rs"), 0),
        ("hosted", include_str!("../lighting_hosted.rs"), 0),
        ("input", include_str!("../lighting_input.rs"), 0),
        ("lifecycle", include_str!("../lighting_lifecycle.rs"), 0),
        // The field, its comment and the module's two lines.
        ("mutation", include_str!("../lighting_mutation.rs"), 4),
        ("restore", include_str!("../lighting_restore.rs"), 0),
        ("storage", include_str!("../lighting_storage.rs"), 0),
        ("stream", include_str!("../lighting_stream.rs"), 0),
        ("suppression", include_str!("../lighting_suppression.rs"), 0),
    ] {
        let named = source
            .lines()
            .filter(|line| line.to_ascii_lowercase().contains("advisory"))
            .count();
        assert_eq!(named, allowed, "{name}");
    }
}
