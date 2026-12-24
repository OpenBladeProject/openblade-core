//! A status whose write capture admits nothing shows the user's saved
//! settings (`thermal_mutation::saved_view`), as managed's status does
//! whatever the write admission. The view only reads: every case asserts that
//! no document, no capture record and no device changed, and that a request
//! in the same state is refused or answered as before.
use super::*;

const OTHER: &str = "S-1-5-21-111-222-333-1002";
const MESSAGE: &str = "Saved settings are shown. Changes to the laptop are paused.";
const UNAVAILABLE: &str = "Saved private policy is unavailable";

/// Saved settings that differ from the defaults a status without them shows:
/// a 70% limit without protection on the plugged-in profile, and a saved
/// Silent override.
fn files() -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles(1);
    let mut document = files.document("profiles.json");
    document["profiles"]["batteryPolicy"]["chargeLimitPercent"] = json!(70);
    document["profiles"]["pluggedIn"]["batteryProtectionEnabled"] = json!(false);
    files.put("profiles.json", document);
    files.commit_configuration();
    files.put(
        "manual-overrides.json",
        json!({"schemaVersion":11,"overrides":{"performance":3,"fans":null,"lighting":null,
            "customPerformance":null,"fanControl":null,"gpuClockTuning":null}}),
    );
    files
}

/// What refuses the write capture.
#[derive(Clone, Copy, Debug)]
enum Refused {
    /// Synapse, or another controller, runs.
    Controller,
    /// The session is locked.
    Locked,
    /// Windows suspends.
    LowPower,
}

const EVERY: [Refused; 3] = [Refused::Controller, Refused::Locked, Refused::LowPower];

impl Refused {
    fn enter(self, rig: &Rig) {
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        match self {
            Self::Controller => rig.custody.controller.store(true, Ordering::Release),
            Self::Locked => rig.custody.console_locked.store(true, Ordering::Release),
            Self::LowPower => rig.custody.lifecycle.ingress(13, 4),
        }
    }
}

fn get(n: u8) -> Value {
    json!({"operation":"getStatus","version":94,
        "requestId":format!("bbbbbbbb-cccc-dddd-eeee-{n:012}")})
}

/// The members `files` decides, and the preset the class of the status
/// selects: with no class read yet, the confirmed one, as an admitted status
/// shows it.
fn shown(status: &Value) -> Value {
    let battery = &status["desiredState"]["battery"];
    json!([
        status["profiles"]["batteryPolicy"]["chargeLimitPercent"],
        status["performanceOverride"]["value"],
        status["desiredState"]["performance"]["value"],
        battery["configuredPolicy"]["chargeLimitPercent"],
        battery["protectionEnabled"],
    ])
}

fn saved() -> Value {
    json!([70, 3, 1, 70, false])
}

fn defaults() -> Value {
    json!([80, null, 1, 80, true])
}

/// A rig whose console user is `SID`, before any request but reads.
fn rig(files: &MemoryFiles) -> Rig {
    let rig = Rig::new(files.clone());
    rig.runtime.read_console(|| Some((SID.to_owned(), 7)));
    rig
}

#[tokio::test]
async fn saved_settings_are_shown_before_any_request_and_nothing_is_written() {
    for refused in EVERY {
        let files = files();
        let prior = files.bytes.lock().unwrap().clone();
        let rig = rig(&files);
        refused.enter(&rig);
        let status = rig.get().await["status"].clone();
        assert_eq!(shown(&status), saved(), "{refused:?} {status}");
        assert!(status["message"].as_str().unwrap().contains(MESSAGE));
        assert_eq!(status["writesBlocked"], true, "{refused:?}");
        // The user is not the pair of any admitted request.
        assert!(!rig.runtime.has_captured(), "{refused:?}");
        let other = rig.request_as(get(2), USER, OTHER).await;
        assert_eq!(shown(&other["status"]), defaults(), "{refused:?}");
        assert!(
            !other["status"]["message"]
                .as_str()
                .unwrap()
                .contains(MESSAGE)
        );
        assert_eq!(*files.bytes.lock().unwrap(), prior, "{refused:?}");
        assert_eq!(rig.port.state.lock().unwrap().writes, 0, "{refused:?}");
        rig.stop().await;
    }
}

/// The same after a request, whose retained policy finds the capture refused.
#[tokio::test]
async fn saved_settings_stay_shown_when_writes_become_refused() {
    for refused in EVERY {
        let files = files();
        let rig = rig(&files);
        assert_eq!(rig.set(1, value(2, 1)).await["result"]["status"], 1);
        let prior = files.bytes.lock().unwrap().clone();
        let writes = rig.port.state.lock().unwrap().writes;
        refused.enter(&rig);
        let status = rig.get().await["status"].clone();
        assert_eq!(
            shown(&status),
            json!([70, 2, 2, 70, false]),
            "{refused:?} {status}"
        );
        assert_eq!(status["writesBlocked"], true, "{refused:?}");
        assert!(!status["message"].as_str().unwrap().contains(UNAVAILABLE));
        // The view admits nothing.
        let reply = rig.set(2, value(1, 1)).await;
        assert_eq!(reply["result"]["status"], 2, "{refused:?} {reply}");
        assert_eq!(*files.bytes.lock().unwrap(), prior, "{refused:?}");
        assert_eq!(rig.port.state.lock().unwrap().writes, writes, "{refused:?}");
        rig.stop().await;
    }
}

/// The policy a fan request retains is admitted by that request's own capture,
/// which ends when anything refuses a write.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn saved_settings_stay_shown_after_a_fan_request() {
    let rig = fan_rig_with(0, 0, 2);
    rig.get().await;
    let reply = rig.request(fan_request(101, Some(1), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let saved = rig.get().await["status"]["fanOverride"].clone();
    assert!(!saved.is_null());
    rig.custody.controller.store(true, Ordering::Release);
    let status = rig.get().await["status"].clone();
    assert_eq!(status["fanOverride"], saved, "{status}");
    assert_eq!(status["writesBlocked"], true);
    // The owned fans go back once it leaves.
    rig.custody.controller.store(false, Ordering::Release);
    rig.stop().await;
}

/// The settings are the console user's. Another signed-in user, whose store
/// this Service has not opened, is shown the defaults, and so is everyone
/// where the store cannot be read.
#[tokio::test]
async fn only_the_console_users_settings_are_shown() {
    let files = files();
    let other = Rig::new(files.clone());
    other.runtime.read_console(|| Some((OTHER.to_owned(), 7)));
    Refused::Controller.enter(&other);
    let status = other.get().await["status"].clone();
    assert_eq!(shown(&status), defaults(), "{status}");
    other.stop().await;

    let nobody = Rig::new(files.clone());
    nobody.runtime.read_console(|| None);
    let status = nobody.get().await["status"].clone();
    assert_eq!(shown(&status), defaults(), "{status}");
    nobody.stop().await;

    let changed = rig(&files);
    Refused::Controller.enter(&changed);
    files.put("manual-overrides.json", json!({"schemaVersion":11}));
    let status = changed.get().await["status"].clone();
    assert_eq!(shown(&status), defaults(), "{status}");
    changed.stop().await;

    // The console changes hands after the user's own request.
    let console = Arc::new(std::sync::Mutex::new(SID));
    let switched = Rig::new(self::files());
    let now = console.clone();
    switched
        .runtime
        .read_console(move || Some((now.lock().unwrap().to_string(), 7)));
    assert_eq!(switched.set(1, value(2, 1)).await["result"]["status"], 1);
    Refused::Controller.enter(&switched);
    let status = switched.get().await["status"].clone();
    assert_eq!(shown(&status), json!([70, 2, 2, 70, false]), "{status}");
    *console.lock().unwrap() = OTHER;
    let status = switched.get().await["status"].clone();
    assert_eq!(shown(&status), defaults(), "{status}");
    switched.stop().await;
}

/// A temporary override another class ended is not shown, and showing the
/// rest at that class retires nothing: only power evidence does.
#[tokio::test]
async fn showing_the_battery_settings_retires_nothing() {
    use openblade_domain::battery_history::Desired;
    let files = files();
    let mut document = files.document("profiles.json");
    document["profiles"]["battery"]["batteryProtectionEnabled"] = json!(false);
    files.put("profiles.json", document);
    files.commit_configuration();
    let storage = Storage::open(Box::new(files.clone()), SID).unwrap();
    let temporary = Desired {
        limit: 60,
        protection: true,
        temporary: true,
    };
    storage.commit_battery(0, temporary).unwrap();
    let (shown, limit, protection) = storage.saved_battery(1).unwrap();
    assert!(!shown.temporary && !shown.protection);
    assert_eq!((shown.limit, limit, protection), (60, Some(60), None));
    let rig = Rig::new(files);
    rig.get().await;
    let status = rig.source.lock().await.publications().unwrap();
    let on_battery = status
        .borrow()
        .active
        .clone()
        .thermal_intent(None, None, "", Some(1));
    rig.runtime
        .project_saved(on_battery, &storage, SID, 7)
        .unwrap();
    rig.stop().await;
    let (shown, limit, protection) = storage.saved_battery(0).unwrap();
    assert!(shown.temporary && shown.protection);
    assert_eq!((limit, protection), (Some(60), Some(true)));
    // The request's own reading at battery ends both.
    storage.battery_intent(1).unwrap();
    let (shown, _, protection) = storage.saved_battery(0).unwrap();
    assert!(!shown.temporary);
    assert_eq!(protection, None);
}
