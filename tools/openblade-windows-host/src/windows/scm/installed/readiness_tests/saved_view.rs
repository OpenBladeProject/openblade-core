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
pub(super) enum Refused {
    /// Synapse, or another controller, runs.
    Controller,
    /// The session is locked.
    Locked,
    /// Windows suspends.
    LowPower,
}

pub(super) const EVERY: [Refused; 3] = [Refused::Controller, Refused::Locked, Refused::LowPower];

impl Refused {
    pub(super) fn enter(self, rig: &Rig) {
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        match self {
            Self::Controller => rig.custody.controller.store(true, Ordering::Release),
            Self::Locked => {
                rig.custody.console_locked.store(true, Ordering::Release);
                rig.custody.lifecycle.ingress(14, 7);
            }
            Self::LowPower => rig.custody.lifecycle.ingress(13, 4),
        }
    }
}

fn get(n: u8) -> Value {
    json!({"operation":"getStatus","version":95,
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

/// The application rule `MemoryFiles::profiles` saves.
const GAME: &str = "11111111-2222-3333-4444-555555555555";

/// Members only their owner's status carries.
const PRIVATE: [&str; 7] = [
    "activeApplicationProfileId",
    "effectiveLaptopBehavior",
    "batteryPolicyOverride",
    "batteryProtectionOverride",
    "fanControlOverride",
    "performanceOverride",
    "thermalConvergence",
];

/// A charge to full outlives a profile saved without battery protection, which
/// no managed status can carry. Its owner still sees every saved setting where
/// writes are refused, and nobody else sees any of them, whether they ask in
/// that session or in their own.
#[cfg(all(
    feature = "service-temporary-charge-v1",
    feature = "service-profile-triggers-v1"
))]
#[tokio::test]
async fn a_charge_held_over_a_profile_without_protection_stays_its_owners() {
    for refused in EVERY {
        let files = files();
        // A charge starts only over a protected profile.
        let mut document = files.document("profiles.json");
        document["profiles"]["pluggedIn"]["batteryProtectionEnabled"] = json!(true);
        files.put("profiles.json", document);
        files.commit_configuration();
        let rig = rig(&files);
        // The charge's own capture refuses what `refused` refuses, too.
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        rig.get().await;
        report_game(&rig).await;
        let charge = battery_request(701, "setFullChargeOverride", json!(true));
        let reply = rig.request(charge).await;
        assert_eq!(reply["result"]["status"], 1, "{refused:?} {reply}");
        let mut profiles = files.document("profiles.json")["profiles"].clone();
        profiles["pluggedIn"]["batteryProtectionEnabled"] = json!(false);
        let reply = rig
            .request(json!({"operation":"updateProfiles","version":95,
                "requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000702","profiles":profiles}))
            .await;
        assert_eq!(reply["result"]["status"], 0, "{refused:?} {reply}");
        refused.enter(&rig);

        let own = rig.get().await["status"].clone();
        assert_eq!(shown(&own), saved(), "{refused:?} {own}");
        assert_eq!(own["activeApplicationProfileId"], GAME, "{own}");
        assert!(own["effectiveLaptopBehavior"].is_object(), "{own}");
        assert_eq!(own["desiredState"]["battery"]["temporaryFullCharge"], false);
        assert_eq!(own["fullChargeOverride"], false);
        assert!(!own["message"].as_str().unwrap().contains(UNAVAILABLE));
        assert_eq!(own["writesBlocked"], true);

        let elsewhere = Caller {
            session: 8,
            control_session: Some(7),
            ..USER
        };
        for (n, caller) in [(2, USER), (3, elsewhere)] {
            let status = rig.request_as(get(n), caller, OTHER).await["status"].clone();
            assert_eq!(shown(&status), defaults(), "{refused:?} {status}");
            for member in PRIVATE {
                assert!(status[member].is_null(), "{refused:?} {member} {status}");
            }
            assert!(!status["message"].as_str().unwrap().contains(MESSAGE));
        }
        rig.stop().await;
    }
}

/// The saved members of a status nobody was made the owner of go to no
/// caller, and a new owner starts without the previous one's.
#[tokio::test]
async fn saved_members_are_shown_to_their_owner_alone() {
    use openblade_domain::profile_set::LaptopBehavior;
    let rig = Rig::new(files());
    let wire = |status: &Snapshot| serde_json::to_value(status).unwrap();
    rig.get().await;
    let status = rig.source.lock().await.publications().unwrap();
    let base = status.borrow().active.without_private_policy();
    let filled = |base: Snapshot| {
        base.with_battery_overrides(Some(60), Some(false))
            .waiting_fan_override(Some(json!({"mode":1,"fixedSpeedRpm":3700})))
            .with_active_application(Some(GAME), LaptopBehavior::default())
            .unwrap()
    };
    let unowned = filled(base.clone());
    assert_eq!(wire(&unowned)["activeApplicationProfileId"], GAME);
    for sid in [None, Some(SID), Some(OTHER)] {
        assert_eq!(wire(&unowned.project_private(sid)), wire(&base));
    }
    let owned = unowned.bind_private_user(SID);
    assert_eq!(wire(&owned.project_private(Some(SID))), wire(&owned));
    // A refused configuration is named to the user it is refused for.
    let refused = owned.clone().with_configuration_refused(OTHER);
    assert_eq!(
        wire(&refused),
        wire(&base.clone().with_configuration_refused(OTHER))
    );
    assert!(refused.configuration_refused());
    let taken = owned.bind_private_user(OTHER);
    assert_eq!(wire(&taken.project_private(Some(OTHER))), wire(&base));
    rig.stop().await;
}

/// A store whose custody or lifecycle state is lost ends the exchange, as in
/// every other capture, and shows nothing.
#[tokio::test]
async fn an_unhealthy_view_ends_the_exchange() {
    let files = files();
    let rig = rig(&files);
    rig.get().await;
    let status = rig.source.lock().await.publications().unwrap();
    let base = status.borrow().active.clone();
    let view = || {
        rig.runtime
            .project_saved_view(base.clone(), SID, 7, rig.custody.clone())
    };
    assert_eq!(
        shown(&serde_json::to_value(view().unwrap()).unwrap()),
        saved()
    );
    rig.custody.fatal_health.store(true, Ordering::Release);
    assert!(view().is_err());
    rig.custody.fatal_health.store(false, Ordering::Release);
    rig.stop().await;
}

/// The store a request opened is kept for its user. A status shows another
/// user a reading of their own and leaves it kept; only that user's request
/// replaces it, and one that cannot open its store leaves none.
#[test]
fn a_view_leaves_another_users_store_open() {
    use crate::installed::readiness::thermal_mutation::{Capture, saved_view::Stores};
    use std::cell::RefCell;
    let files = files();
    let opened = RefCell::new(Vec::new());
    let open = |sid: &'static str| {
        let (files, opened) = (&files, &opened);
        move |view: bool| {
            opened.borrow_mut().push((sid, view));
            Storage::open(Box::new(files.clone()), sid)
        }
    };
    let never = |_| -> io::Result<Arc<Storage>> { panic!("the store is kept") };
    let stores = Stores::default();
    // Nothing is kept for a view alone.
    let view = stores.serve(SID, Capture::View, open(SID)).unwrap();
    let kept = stores.serve(SID, Capture::Write, open(SID)).unwrap();
    assert!(!Arc::ptr_eq(&view, &kept));
    let shown = stores.serve(OTHER, Capture::View, open(OTHER)).unwrap();
    assert!(!Arc::ptr_eq(&shown, &kept));
    for capture in [Capture::Write, Capture::View] {
        assert!(Arc::ptr_eq(
            &stores.serve(SID, capture, never).unwrap(),
            &kept
        ));
    }
    let other = stores.serve(OTHER, Capture::Write, open(OTHER)).unwrap();
    assert!(Arc::ptr_eq(
        &stores.serve(OTHER, Capture::View, never).unwrap(),
        &other
    ));
    assert_eq!(
        *opened.borrow(),
        [(SID, true), (SID, false), (OTHER, true), (OTHER, false)]
    );
    assert!(
        stores
            .serve(SID, Capture::Write, |_| Err(io::ErrorKind::Other.into()))
            .is_err()
    );
    let again = stores.serve(OTHER, Capture::Write, open(OTHER)).unwrap();
    assert!(!Arc::ptr_eq(&again, &other));
    for sid in ["S-1-5-18", "S-1-5-21-1\\..", ""] {
        assert!(stores.serve(sid, Capture::View, never).is_err(), "{sid}");
    }
}
