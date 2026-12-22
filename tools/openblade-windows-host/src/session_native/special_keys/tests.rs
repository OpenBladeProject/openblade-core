//! The special keys' role over a scripted Service and the paused clock. No test
//! reaches a hook, Raw Input, a pipe or the user's preferences.
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::Future,
    io,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use openblade_domain::{
    function_row::Device,
    profile_set::{LightingEffect, LightingSettings},
    special_keys::Slot,
};
use openblade_platform_windows::agent_diagnostics::{ActionFailure, SpecialKeysNotice as Notice};
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::{
    Bound, Feed, Service, drain,
    effects::tests::Script as Desktop,
    feed::{CAPACITY, Press, Refused},
    lighting::Lighting,
    publish_status,
    status::{self, Admission},
    wire,
};
use crate::{
    service_status::Snapshot,
    session_native::service_client::{StatusUpdate, tests::fixture_initial},
};

const FRAMES: &[u8] = include_bytes!("../../../tests/fixtures/get-status-v92.frames");

async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

/// The managed v92 fixture status with the verified model, the special-key
/// capabilities and Gaming mode replaced.
pub(super) fn snapshot(model: Option<&str>, access: Value, slots: Value) -> Snapshot {
    let request = i32::from_le_bytes(FRAMES[..4].try_into().unwrap()) as usize;
    let mut frame: Value = serde_json::from_slice(&FRAMES[4 + request + 4..]).unwrap();
    let status = &mut frame["status"];
    status["deviceVerified"] = json!(model.is_some());
    status["firmware"] = json!({ "modelNumber": model });
    status["capabilities"]["specialKeyBindingsAccess"] = access;
    status["capabilities"]["writableSpecialKeySlots"] = slots;
    serde_json::from_value(frame["status"].take()).unwrap()
}

fn admission(model: Option<&str>, access: Value, slots: Value) -> Option<Admission> {
    status::decode(&snapshot(model, access, slots).special_keys())
}

fn event(snapshot: Snapshot) -> StatusUpdate {
    let mut observation = fixture_initial().unwrap().1.into_observation();
    observation.snapshot = snapshot;
    StatusUpdate::Event(observation)
}

fn admitted(slots: u8) -> Admission {
    Admission {
        device: Device::Rz09_0581,
        slots,
    }
}

// Admission. Managed `IsSpecialKeyInputAdmitted`: the device is verified, the
// special-key access is ReadWrite and the slot is writable.

/// The native Service's own subscription refreshes, as recorded for the
/// managed Agent (`native_subscription_frames_match_the_recorded_managed_agent_input`):
/// a verified refresh after a Driver-mode read admits every slot; a refresh
/// after a session notice, still verified but withholding the access until
/// the mode is confirmed again, and an unverified one admit none.
#[test]
fn the_native_service_s_recorded_subscription_frames_admit_as_managed_does() {
    let recorded: Value = serde_json::from_str(include_str!(
        "../../../tests/data/special-key-native-subscription-frames.json"
    ))
    .unwrap();
    let frames = recorded["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 3);
    for row in frames {
        let name = row["name"].as_str().unwrap();
        let mut frame: Value = serde_json::from_str(row["frame"].as_str().unwrap()).unwrap();
        let snapshot: Snapshot = serde_json::from_value(frame["status"].take()).unwrap();
        let expected = row["admitted"].as_bool().unwrap().then(|| admitted(31));
        assert_eq!(status::decode(&snapshot.special_keys()), expected, "{name}");
    }
}

#[test]
fn a_slot_is_admitted_only_for_a_verified_model_with_read_write_access_to_it() {
    let all = json!(0b1_1111);
    assert_eq!(
        admission(Some("RZ09-0581"), json!(2), all.clone()),
        Some(Admission {
            device: Device::Rz09_0581,
            slots: 0b1_1111
        })
    );
    assert_eq!(
        admission(Some("RZ09-0528"), json!(2), json!(0b0_0101)),
        Some(Admission {
            device: Device::Rz09_0528,
            slots: 0b0_0101
        })
    );
    for (model, access, slots) in [
        // The models the keys are read on are exactly these two.
        (Some("RZ09-0484"), json!(2), all.clone()),
        (Some("RZ09-0530"), json!(2), all.clone()),
        (Some("rz09-0581"), json!(2), all.clone()),
        (None, json!(2), all.clone()),
        // Access must be ReadWrite.
        (Some("RZ09-0581"), json!(1), all.clone()),
        (Some("RZ09-0581"), json!(0), all.clone()),
        (Some("RZ09-0581"), json!(3), all.clone()),
        (Some("RZ09-0581"), json!("2"), all.clone()),
        (Some("RZ09-0581"), json!(null), all.clone()),
        // And a slot must be writable.
        (Some("RZ09-0581"), json!(2), json!(0)),
        (Some("RZ09-0581"), json!(2), json!(0b10_0000)),
        (Some("RZ09-0581"), json!(2), json!(null)),
        (Some("RZ09-0581"), json!(2), json!("31")),
    ] {
        assert_eq!(
            admission(model, access.clone(), slots.clone()),
            None,
            "{model:?} {access} {slots}"
        );
    }
}

#[test]
fn the_native_service_status_admits_no_key_so_every_key_passes_through() {
    // The status as the native Service publishes it: no special-key access
    // and no writable slot.
    let published = snapshot(Some("RZ09-0581"), json!(null), json!(0));
    assert_eq!(status::decode(&published.special_keys()), None);
    let feed = Feed::default();
    publish_status(&feed, &event(published), || Ok(())).unwrap();
    for slot in Slot::ALL {
        assert!(!feed.admits(slot));
        assert_eq!(feed.press(slot), Err(Refused::NotAdmitted));
    }
    assert_eq!(feed.device(), None);
}

#[test]
fn only_a_boolean_gaming_mode_is_read() {
    for (value, expected) in [
        (json!(true), Some(true)),
        (json!(false), Some(false)),
        (json!(null), None),
        (json!(1), None),
        (json!("true"), None),
    ] {
        let snapshot = snapshot(Some("RZ09-0581"), json!(2), json!(31));
        let mut raw = serde_json::to_value(&snapshot).unwrap();
        raw["gamingModeEnabled"] = value.clone();
        let snapshot: Snapshot = serde_json::from_value(raw).unwrap();
        assert_eq!(
            status::gaming_mode(&snapshot.special_keys()),
            expected,
            "{value}"
        );
    }
}

// The feed. A status admits keys; a press queues only while it does.

#[test]
fn a_published_status_admits_keys_and_a_reconnect_or_a_bad_status_withdraws_them() {
    let feed = Feed::default();
    let verify = || Ok(());
    assert_eq!(
        feed.press(Slot::M1),
        Err(Refused::NotAdmitted),
        "nothing is known yet"
    );

    let eligible = snapshot(Some("RZ09-0581"), json!(2), json!(0b0_0110));
    publish_status(&feed, &event(eligible), verify).unwrap();
    assert!(feed.admits(Slot::M2) && feed.admits(Slot::M3));
    assert!(!feed.admits(Slot::M1));
    assert_eq!(feed.device(), Some(Device::Rz09_0581));
    assert_eq!(feed.press(Slot::M1), Err(Refused::NotAdmitted));
    assert_eq!(feed.press(Slot::M2), Ok(()));
    assert_eq!(feed.pending(), 1);

    // A reconnect forgets the queued press and keeps the admission, so a key
    // pressed before the reconnect never runs after it.
    publish_status(&feed, &StatusUpdate::Reconnecting, verify).unwrap();
    assert_eq!(feed.pending(), 0);
    assert!(feed.admits(Slot::M2));

    // A status that narrows the admission drops the presses it no longer allows.
    assert_eq!(feed.press(Slot::M2), Ok(()));
    assert_eq!(feed.press(Slot::M3), Ok(()));
    let narrowed = snapshot(Some("RZ09-0581"), json!(2), json!(0b0_0100));
    publish_status(&feed, &event(narrowed), verify).unwrap();
    assert_eq!(feed.pending(), 1);
    assert_eq!(feed.next(), Some(Press::Bound(Slot::M3)));

    // A status that no longer admits anything passes every key.
    assert_eq!(feed.press(Slot::M3), Ok(()));
    let withdrawn = snapshot(Some("RZ09-0581"), json!(null), json!(0));
    publish_status(&feed, &event(withdrawn), verify).unwrap();
    assert_eq!(feed.pending(), 0);
    assert!(!feed.admits(Slot::M3));
    assert_eq!(feed.device(), None);

    // A status that fails verification withdraws the admission and ends the
    // watcher with the failure.
    let eligible = snapshot(Some("RZ09-0581"), json!(2), json!(31));
    publish_status(&feed, &event(eligible), verify).unwrap();
    assert!(feed.admits(Slot::M5));
    let denied = || Err(io::Error::from(io::ErrorKind::PermissionDenied));
    let refused = snapshot(Some("RZ09-0581"), json!(2), json!(31));
    let error = publish_status(&feed, &event(refused), denied).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(!feed.admits(Slot::M5));
    assert_eq!(feed.press(Slot::M5), Err(Refused::NotAdmitted));
}

#[test]
fn an_unverified_status_withdraws_the_admission() {
    let feed = Feed::default();
    feed.connected(Some(admitted(0b1_1111)));
    assert!(feed.admits(Slot::M1));
    let (_pipes, initial) = fixture_initial().unwrap();
    // The fixture's own status is not verified, so nothing is admitted.
    publish_status(&feed, &StatusUpdate::Opened(initial), || Ok(())).unwrap();
    assert!(!feed.admits(Slot::M1));
}

#[test]
fn the_queue_is_bounded_and_a_full_queue_refuses_at_once() {
    let feed = Feed::default();
    feed.connected(Some(admitted(0b1_1111)));
    for _ in 0..CAPACITY {
        assert_eq!(feed.press(Slot::M4), Ok(()));
    }
    assert_eq!(feed.press(Slot::M4), Err(Refused::Full));
    assert_eq!(feed.press(Slot::M1), Err(Refused::Full));
    assert_eq!(feed.pending(), CAPACITY);
    assert!(feed.take_dropped());
    assert!(!feed.take_dropped(), "asked once");
    // Presses leave in the order they arrived.
    let feed = Feed::default();
    feed.connected(Some(admitted(0b1_1111)));
    for slot in [Slot::M4, Slot::M1, Slot::M5] {
        feed.press(slot).unwrap();
    }
    let mut order = Vec::new();
    while let Some(press) = feed.next() {
        order.push(press);
    }
    assert_eq!(order, [Slot::M4, Slot::M1, Slot::M5].map(Press::Bound));
}

// The executor. A scripted Service stands in for the pipe.

#[derive(Default)]
struct Script {
    calls: RefCell<Vec<String>>,
    cycles: RefCell<VecDeque<io::Result<u8>>>,
    gaming: RefCell<VecDeque<io::Result<Option<bool>>>>,
    writes: RefCell<VecDeque<io::Result<u8>>>,
    /// The status of a lighting read; Static of the two effects 1 and 7 when none.
    lighting: RefCell<VecDeque<io::Result<Lighting>>>,
    lit: RefCell<VecDeque<io::Result<u8>>>,
    /// A cycle request that never completes until this is notified.
    stuck: Option<Rc<Notify>>,
    started: Cell<u32>,
}

impl Script {
    fn call(&self, name: String) {
        self.calls.borrow_mut().push(name);
    }
}

fn lighting(effects: &[i32]) -> Lighting {
    Lighting {
        effects: effects.iter().copied().map(LightingEffect).collect(),
        current: LightingSettings {
            effect: LightingEffect::STATIC,
            ..LightingSettings::off()
        },
    }
}

impl Service for &Script {
    async fn cycle_performance(&mut self) -> io::Result<u8> {
        self.call("cycle".into());
        self.started.set(self.started.get() + 1);
        if let Some(stuck) = &self.stuck {
            stuck.notified().await;
        }
        self.cycles.borrow_mut().pop_front().unwrap_or(Ok(1))
    }

    async fn gaming_mode(&mut self) -> io::Result<Option<bool>> {
        self.call("read".into());
        self.gaming
            .borrow_mut()
            .pop_front()
            .unwrap_or(Ok(Some(false)))
    }

    async fn set_gaming_mode(&mut self, enabled: bool) -> io::Result<u8> {
        self.call(format!("write:{enabled}"));
        self.writes.borrow_mut().pop_front().unwrap_or(Ok(1))
    }

    async fn lighting(&mut self) -> io::Result<Lighting> {
        self.call("read lighting".into());
        self.lighting
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| Ok(lighting(&[1, 7])))
    }

    async fn set_lighting(&mut self, settings: &LightingSettings) -> io::Result<u8> {
        self.call(format!("light:{}", settings.effect.0));
        self.lit.borrow_mut().pop_front().unwrap_or(Ok(1))
    }
}

struct Rig {
    feed: Arc<Feed>,
    bound: Arc<Bound>,
    script: Rc<Script>,
    desktop: Rc<Desktop>,
    notices: Rc<RefCell<Vec<Notice>>>,
}

impl Rig {
    fn new(script: Script) -> Self {
        let feed = Arc::<Feed>::default();
        feed.connected(Some(admitted(0b1_1111)));
        Self {
            feed,
            bound: Arc::default(),
            script: Rc::new(script),
            desktop: Rc::default(),
            notices: Rc::default(),
        }
    }

    fn bind(&self, file: &str) {
        self.bound
            .replace(super::bindings::parse(Some(file.as_bytes())).unwrap());
    }

    fn calls(&self) -> Vec<String> {
        self.script.calls.borrow().clone()
    }

    /// What reached the user's desktop.
    fn done(&self) -> Vec<String> {
        self.desktop.done.borrow().clone()
    }

    fn notices(&self) -> Vec<Notice> {
        self.notices.borrow().clone()
    }

    /// Run the executor beside `driver`, which ends the test.
    async fn run<T>(&self, driver: impl Future<Output = T>) -> T {
        let mut service = &*self.script;
        let mut desktop = &*self.desktop;
        let notices = Rc::clone(&self.notices);
        let working = drain(
            &self.feed,
            &self.bound,
            &mut service,
            &mut desktop,
            &|| Ok(()),
            move |notice| notices.borrow_mut().push(notice),
        );
        tokio::select! {
            biased;
            value = driver => value,
            ended = working => panic!("the executor ended: {ended:?}"),
        }
    }
}

/// One slot's action in a preference file.
fn bound(slot: &str, kind: &str, value: Value) -> String {
    json!({"specialKeyBindings": [{"slot": slot, "action": {"kind": kind, "value": value}}]})
        .to_string()
}

#[tokio::test(start_paused = true)]
async fn each_press_runs_its_bound_action_in_order() {
    let rig = Rig::new(Script::default());
    rig.run(async {
        // The defaults: M4 cycles the power mode, M3 toggles Gaming mode.
        for slot in [Slot::M4, Slot::M3, Slot::M4] {
            rig.feed.press(slot).unwrap();
        }
        settle().await;
    })
    .await;
    // Gaming mode was off, so the toggle writes it on, after a fresh read.
    assert_eq!(rig.calls(), ["cycle", "read", "write:true", "cycle"]);
    assert!(rig.notices().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_disabled_slot_and_a_bound_cycle_do_what_the_file_says() {
    let rig = Rig::new(Script::default());
    rig.bind(
        r#"{"specialKeyBindings":[
            {"slot":"M4","action":{"kind":"Disabled"}},
            {"slot":"M1","action":{"kind":"CyclePowerMode"}},
            {"slot":"M2","action":{"kind":"ToggleGamingMode"}}]}"#,
    );
    rig.script.gaming.borrow_mut().push_back(Ok(Some(true)));
    rig.run(async {
        for slot in [Slot::M4, Slot::M1, Slot::M2] {
            rig.feed.press(slot).unwrap();
        }
        settle().await;
    })
    .await;
    assert_eq!(rig.calls(), ["cycle", "read", "write:false"]);
    assert!(rig.notices().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_service_refusal_is_reported_once_and_does_not_stop_the_next_press() {
    let script = Script::default();
    // Blocked, then Failed, then Applied.
    script
        .cycles
        .borrow_mut()
        .extend([Ok(wire::BLOCKED), Ok(3), Ok(1)]);
    let rig = Rig::new(script);
    rig.run(async {
        for _ in 0..3 {
            rig.feed.press(Slot::M4).unwrap();
            settle().await;
        }
        // The same failure again after a success is a new report.
        rig.script.cycles.borrow_mut().push_back(Ok(2));
        rig.feed.press(Slot::M4).unwrap();
        settle().await;
    })
    .await;
    assert_eq!(rig.calls().len(), 4);
    assert_eq!(
        rig.notices(),
        [
            Notice::ActionFailed(Slot::M4, ActionFailure::NotAccepted(2)),
            Notice::ActionFailed(Slot::M4, ActionFailure::NotAccepted(3)),
            Notice::ActionFailed(Slot::M4, ActionFailure::NotAccepted(2)),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn the_same_failure_repeated_is_reported_once() {
    let script = Script::default();
    script
        .cycles
        .borrow_mut()
        .extend([Ok(wire::BLOCKED), Ok(wire::BLOCKED), Ok(wire::BLOCKED)]);
    let rig = Rig::new(script);
    rig.run(async {
        for _ in 0..3 {
            rig.feed.press(Slot::M4).unwrap();
            settle().await;
        }
    })
    .await;
    assert_eq!(rig.calls().len(), 3);
    assert_eq!(
        rig.notices(),
        [Notice::ActionFailed(
            Slot::M4,
            ActionFailure::NotAccepted(2)
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn a_dropped_service_fails_that_press_and_the_next_one_reaches_the_service_again() {
    let script = Script::default();
    script
        .cycles
        .borrow_mut()
        .extend([Err(io::Error::from(io::ErrorKind::BrokenPipe)), Ok(1)]);
    let rig = Rig::new(script);
    rig.run(async {
        rig.feed.press(Slot::M4).unwrap();
        settle().await;
        // The Service reconnects: a reconnect forgets what was queued but not
        // what is pressed after it.
        rig.feed.forget();
        rig.feed.press(Slot::M4).unwrap();
        settle().await;
    })
    .await;
    assert_eq!(rig.calls(), ["cycle", "cycle"]);
    assert_eq!(
        rig.notices(),
        [Notice::ActionFailed(
            Slot::M4,
            ActionFailure::RequestFailed(io::ErrorKind::BrokenPipe)
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn presses_queued_before_a_reconnect_never_run_after_it() {
    let rig = Rig::new(Script::default());
    // Queue before the executor runs, then reconnect, then let it run.
    rig.feed.press(Slot::M4).unwrap();
    rig.feed.press(Slot::M3).unwrap();
    rig.feed.forget();
    rig.run(settle()).await;
    assert!(rig.calls().is_empty());
}

#[tokio::test(start_paused = true)]
async fn gaming_mode_that_is_not_reported_or_cannot_be_read_writes_nothing() {
    let script = Script::default();
    script
        .gaming
        .borrow_mut()
        .extend([Ok(None), Err(io::Error::from(io::ErrorKind::TimedOut))]);
    let rig = Rig::new(script);
    rig.run(async {
        rig.feed.press(Slot::M3).unwrap();
        settle().await;
        rig.feed.press(Slot::M3).unwrap();
        settle().await;
    })
    .await;
    assert_eq!(rig.calls(), ["read", "read"]);
    assert_eq!(
        rig.notices(),
        [
            Notice::ActionFailed(Slot::M3, ActionFailure::GamingModeUnavailable),
            Notice::ActionFailed(
                Slot::M3,
                ActionFailure::RequestFailed(io::ErrorKind::TimedOut)
            ),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_refused_gaming_mode_write_is_reported() {
    let script = Script::default();
    script.writes.borrow_mut().push_back(Ok(wire::BLOCKED));
    let rig = Rig::new(script);
    rig.run(async {
        rig.feed.press(Slot::M3).unwrap();
        settle().await;
    })
    .await;
    assert_eq!(rig.calls(), ["read", "write:true"]);
    assert_eq!(
        rig.notices(),
        [Notice::ActionFailed(
            Slot::M3,
            ActionFailure::NotAccepted(2)
        )]
    );
}

/// Every action that acts on the user's desktop, from the file to its effect,
/// and none of them asks the Service for anything.
#[tokio::test(start_paused = true)]
async fn each_desktop_action_reaches_the_desktop_once() {
    for (kind, value, expected) in [
        (
            "KeyboardShortcut",
            json!("Ctrl+Shift+M"),
            "+11+10+4D-4D-10-11",
        ),
        ("MouseLeftClick", json!(null), "mouse LeftClick"),
        ("MouseRightClick", json!(null), "mouse RightClick"),
        ("MouseMiddleClick", json!(null), "mouse MiddleClick"),
        ("MouseBack", json!(null), "mouse Back"),
        ("MouseForward", json!(null), "mouse Forward"),
        ("MouseDoubleClick", json!(null), "mouse DoubleClick"),
        ("MouseScrollUp", json!(null), "mouse ScrollUp"),
        ("MouseScrollDown", json!(null), "mouse ScrollDown"),
        ("MediaPreviousTrack", json!(null), "+B1-B1"),
        ("MediaPlayPause", json!(null), "+B3-B3"),
        ("MediaNextTrack", json!(null), "+B0-B0"),
        ("VolumeMute", json!(null), "+AD-AD"),
        ("VolumeDown", json!(null), "+AE-AE"),
        ("VolumeUp", json!(null), "+AF-AF"),
        ("MicrophoneMute", json!(null), "microphone"),
        (
            "LaunchApplication",
            json!("notepad.exe"),
            "open notepad.exe",
        ),
        (
            "OpenWebsite",
            json!("https://example.com"),
            "open https://example.com",
        ),
        ("TypeText", json!("hi"), "text hi"),
    ] {
        let rig = Rig::new(Script::default());
        rig.bind(&bound("M4", kind, value));
        rig.run(async {
            rig.feed.press(Slot::M4).unwrap();
            settle().await;
        })
        .await;
        assert_eq!(rig.done(), [expected], "{kind}");
        assert!(rig.calls().is_empty() && rig.notices().is_empty(), "{kind}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_action_without_its_value_fails_and_the_next_press_runs() {
    for kind in [
        "KeyboardShortcut",
        "LaunchApplication",
        "OpenWebsite",
        "TypeText",
    ] {
        for value in [json!(null), json!("   ")] {
            let rig = Rig::new(Script::default());
            rig.bind(&bound("M4", kind, value));
            rig.run(async {
                rig.feed.press(Slot::M4).unwrap();
                settle().await;
                // The default microphone key still works.
                rig.feed.press(Slot::M5).unwrap();
                settle().await;
            })
            .await;
            assert_eq!(rig.done(), ["microphone"], "{kind}");
            assert_eq!(
                rig.notices(),
                [Notice::ActionFailed(Slot::M4, ActionFailure::ValueRequired)],
                "{kind}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn cycling_the_lighting_reads_first_and_a_failure_changes_nothing() {
    let rig = Rig::new(Script::default());
    rig.bind(&bound("M4", "CycleLightingEffect", json!(null)));
    rig.script.lighting.borrow_mut().extend([
        Ok(lighting(&[1, 7])),
        Ok(lighting(&[])),
        Err(io::ErrorKind::InvalidData.into()),
        Ok(lighting(&[1, 7])),
    ]);
    rig.script
        .lit
        .borrow_mut()
        .extend([Ok(1), Ok(wire::BLOCKED)]);
    rig.run(async {
        for _ in 0..4 {
            rig.feed.press(Slot::M4).unwrap();
            settle().await;
        }
    })
    .await;
    assert_eq!(
        rig.calls(),
        [
            "read lighting",
            "light:7",
            "read lighting",
            "read lighting",
            "read lighting",
            "light:7"
        ]
    );
    let failed = |failure| Notice::ActionFailed(Slot::M4, failure);
    assert_eq!(
        rig.notices(),
        [
            failed(ActionFailure::LightingUnavailable),
            failed(ActionFailure::RequestFailed(io::ErrorKind::InvalidData)),
            failed(ActionFailure::NotAccepted(wire::BLOCKED)),
        ]
    );
    assert!(rig.done().is_empty());
}

// The laptop's own keys. Managed `ExecuteDefaultLaptopKeyAsync`.

#[tokio::test(start_paused = true)]
async fn a_laptop_key_runs_its_default_whatever_is_bound_and_admitted() {
    let rig = Rig::new(Script::default());
    // M5 is bound to something else and no special key is admitted.
    rig.bind(&bound("M5", "TypeText", json!("hi")));
    rig.feed.connected(None);
    assert_eq!(
        rig.feed.press_laptop_key(Slot::M5),
        Err(Refused::NotAdmitted),
        "the status names no model yet"
    );
    rig.feed.admit_laptop_keys(true);
    rig.run(async {
        rig.feed.press_laptop_key(Slot::M5).unwrap();
        rig.feed.press_laptop_key(Slot::M3).unwrap();
        settle().await;
    })
    .await;
    assert_eq!(rig.done(), ["microphone"]);
    assert_eq!(rig.calls(), ["read", "write:true"]);
}

#[test]
fn only_a_verified_rz09_0581_admits_its_own_keys_and_losing_it_drops_them() {
    let verify = || Ok(());
    for (model, admitted) in [
        (Some("RZ09-0581"), true),
        (Some("RZ09-0528"), false),
        (Some("RZ09-0484"), false),
        (None, false),
    ] {
        let feed = Feed::default();
        // The special-key access is not asked, as managed does not.
        let status = snapshot(model, json!(null), json!(0));
        publish_status(&feed, &event(status), verify).unwrap();
        assert_eq!(feed.laptop_keys(), admitted, "{model:?}");
        assert_eq!(feed.press_laptop_key(Slot::M5).is_ok(), admitted);
        assert_eq!(feed.press(Slot::M5), Err(Refused::NotAdmitted));
    }

    let feed = Feed::default();
    let named = || event(snapshot(Some("RZ09-0581"), json!(2), json!(31)));
    publish_status(&feed, &named(), verify).unwrap();
    feed.press_laptop_key(Slot::M3).unwrap();
    feed.press(Slot::M4).unwrap();
    // Narrowed special keys keep the laptop key; another model drops it alone.
    let narrowed = snapshot(Some("RZ09-0581"), json!(null), json!(0));
    publish_status(&feed, &event(narrowed), verify).unwrap();
    assert_eq!(feed.pending(), 1);
    publish_status(&feed, &named(), verify).unwrap();
    feed.press(Slot::M4).unwrap();
    let other = snapshot(Some("RZ09-0528"), json!(2), json!(31));
    publish_status(&feed, &event(other), verify).unwrap();
    assert_eq!(feed.next(), Some(Press::Bound(Slot::M4)));
    assert_eq!(feed.next(), None);
    // A status that fails verification withdraws both.
    publish_status(&feed, &named(), verify).unwrap();
    feed.press_laptop_key(Slot::M3).unwrap();
    let denied = || Err(io::Error::from(io::ErrorKind::PermissionDenied));
    publish_status(&feed, &named(), denied).unwrap_err();
    assert_eq!(feed.pending(), 0);
    assert!(!feed.laptop_keys());
}

#[test]
fn both_kinds_of_press_share_one_bound() {
    let feed = Feed::default();
    feed.connected(Some(admitted(0b1_1111)));
    feed.admit_laptop_keys(true);
    for index in 0..CAPACITY {
        if index % 2 == 0 {
            feed.press(Slot::M4).unwrap();
        } else {
            feed.press_laptop_key(Slot::M5).unwrap();
        }
    }
    assert_eq!(feed.press_laptop_key(Slot::M5), Err(Refused::Full));
    assert_eq!(feed.press(Slot::M4), Err(Refused::Full));
    assert!(feed.take_dropped());
}

#[tokio::test(start_paused = true)]
async fn a_stuck_request_does_not_block_the_input_and_overflow_is_reported_afterwards() {
    let stuck = Rc::new(Notify::new());
    let rig = Rig::new(Script {
        stuck: Some(Rc::clone(&stuck)),
        ..Script::default()
    });
    rig.run(async {
        let started = tokio::time::Instant::now();
        rig.feed.press(Slot::M4).unwrap();
        settle().await;
        assert_eq!(
            rig.script.started.get(),
            1,
            "the action is running and stuck"
        );
        // The hook's side: every press returns at once, queued or refused.
        for _ in 0..CAPACITY {
            assert_eq!(rig.feed.press(Slot::M4), Ok(()));
        }
        assert_eq!(rig.feed.press(Slot::M4), Err(Refused::Full));
        assert_eq!(rig.feed.press(Slot::M1), Err(Refused::Full));
        assert!(rig.feed.admits(Slot::M4));
        assert_eq!(started.elapsed(), Duration::ZERO, "no press waited");
        assert_eq!(rig.script.started.get(), 1);
        // The Service answers; the queue then drains and the overflow is noted.
        for _ in 0..=CAPACITY {
            stuck.notify_one();
            settle().await;
        }
    })
    .await;
    assert_eq!(rig.script.started.get(), 1 + CAPACITY as u32);
    assert_eq!(rig.notices(), [Notice::Overflowed]);
}

#[tokio::test(start_paused = true)]
async fn losing_the_origin_ends_the_executor_before_a_press_runs() {
    let rig = Rig::new(Script::default());
    rig.feed.press(Slot::M4).unwrap();
    let mut service = &*rig.script;
    let ended = tokio::time::timeout(
        Duration::from_secs(10),
        drain(
            &rig.feed,
            &rig.bound,
            &mut service,
            &mut &*rig.desktop,
            &|| Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            |_| (),
        ),
    )
    .await
    .expect("the executor ended");
    assert_eq!(ended.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert!(rig.calls().is_empty());
}

#[tokio::test(start_paused = true)]
async fn withdrawing_the_admission_stops_queued_presses_from_running() {
    let rig = Rig::new(Script::default());
    rig.feed.press(Slot::M4).unwrap();
    rig.feed.press(Slot::M3).unwrap();
    rig.feed.withdrawn();
    rig.run(settle()).await;
    assert!(rig.calls().is_empty());
    assert_eq!(rig.feed.press(Slot::M4), Err(Refused::NotAdmitted));
}

// A press the executor is running is not interrupted by a status that
// withdraws the admission, as managed lets a started action finish.
#[tokio::test(start_paused = true)]
async fn a_running_action_finishes_when_the_admission_is_withdrawn() {
    let stuck = Rc::new(Notify::new());
    let rig = Rig::new(Script {
        stuck: Some(Rc::clone(&stuck)),
        ..Script::default()
    });
    rig.run(async {
        rig.feed.press(Slot::M4).unwrap();
        settle().await;
        rig.feed.withdrawn();
        stuck.notify_one();
        settle().await;
    })
    .await;
    assert_eq!(rig.calls(), ["cycle"]);
    assert!(rig.notices().is_empty());
}

#[test]
fn the_requests_are_the_ones_managed_sends() {
    let (id, payload) = wire::cycle_performance([7; 16]).unwrap();
    let value: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(value["operation"], "cyclePerformanceShortcut");
    assert_eq!(value["source"], 0);
    assert_eq!(value["requestId"], id);
    for enabled in [true, false] {
        let (id, payload) = wire::gaming_mode([7; 16], enabled).unwrap();
        let value: Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(value["operation"], "applyOneShotLaptopControl");
        assert_eq!(value["value"]["control"], 2);
        assert_eq!(value["value"]["enabled"], enabled);
        assert_eq!(value["value"]["functionKeyMode"], Value::Null);
        assert_eq!(value["requestId"], id);
    }
    assert!(wire::cycle_performance([0; 16]).is_err());
    assert!(wire::gaming_mode([0; 16], true).is_err());
}
