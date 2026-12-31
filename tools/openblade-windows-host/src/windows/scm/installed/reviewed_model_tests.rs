//! What every publication carries on a source-reviewed laptop
//! (`Snapshot::with_reviewed_model`), over the real ReadSource and Worker with
//! a scripted reading. The reading itself is `functional_tests::reading`'s.
use super::driver_mode_rig::{Custody, Rig, status};
use super::*;
use crate::{
    discovery::performance::{ReviewedQuery, reviewed_worker},
    service_status::capability_record,
};
use openblade_domain::model::{
    self, ControlCollection,
    observation::ModelObservation,
    thermal::{Mode, Preset, Reading},
};
use serde_json::Value;
use std::{sync::atomic::AtomicBool, time::Duration};

type Script = Arc<Mutex<Option<ModelObservation>>>;

fn observation(contract: &'static ModelContract) -> ModelObservation {
    ModelObservation {
        contract,
        reading: Reading {
            mode: Mode::Preset(Preset::Balanced),
            manual_fans: true,
        },
        custom: None,
    }
}

/// A rig whose jobs read `script`'s laptop, after `during` ran.
fn rig(script: &Script, during: impl Fn(&Custody, &ReviewedQuery) + Send + Sync + 'static) -> Rig {
    let custody = Arc::new(Custody::new());
    let (script, owner) = (Arc::clone(script), Arc::clone(&custody));
    let source = ReadSource::compose(custody.clone(), move |_| {
        reviewed_worker(move |query| {
            during(&owner, query);
            if let Some(observation) = *script.lock().unwrap() {
                query.publish(observation);
            }
        })
    });
    Rig {
        custody,
        source,
        ..Rig::new()
    }
}

fn read_of(contract: &'static ModelContract) -> (Rig, Script) {
    let script = Arc::new(Mutex::new(Some(observation(contract))));
    (rig(&script, |_, _| {}), script)
}

fn refreshed(rig: &Rig) -> [Value; 2] {
    rig.source.probed(true);
    rig.source.decorate(&rig.publisher, None).unwrap();
    rig.published()
}

/// The members every status of a verified reviewed laptop carries.
fn assert_reviewed(status: &Value, contract: &ModelContract) {
    let name = contract.model;
    assert_eq!(status["deviceVerified"], true, "{name}");
    assert_eq!(status["isExperimentalDevice"], true, "{name}");
    assert_eq!(status["experimentalWritesPaused"], false, "{name}");
    assert_eq!(status["writesBlocked"], true, "{name}");
    // It has no writer, which is why its controls stay off.
    #[cfg(feature = "service-thermal-mutation-v1")]
    assert_eq!(status["controlsOffReason"], 10, "{name}");
    let capabilities = &status["capabilities"];
    assert_ne!(
        *capabilities,
        Value::from(capability_record::compiled(true))
    );
    assert_ne!(
        *capabilities,
        Value::from(capability_record::compiled(false))
    );
    #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
    assert!(status["keyboardDriverModeActive"].is_null(), "{name}");
}

#[tokio::test]
async fn a_reviewed_read_is_published_on_every_model_until_it_expires() {
    let mut models = 0;
    for contract in model::ALL
        .iter()
        .filter(|row| row.control == ControlCollection::FunctionalProbe)
    {
        models += 1;
        let (rig, _script) = read_of(contract);
        let reply = rig.observe().await.unwrap();
        assert_reviewed(&reply, contract);
        for status in rig.published().iter().chain(&refreshed(&rig)) {
            assert_reviewed(status, contract);
            assert_eq!(
                status["confirmedState"]["performance"],
                Preset::Balanced as i32
            );
            assert_eq!(status["confirmedState"]["fans"], 1);
            assert!(status["confirmedState"]["battery"].is_null());
        }
        // The settings expire as the exact model's do. The laptop stays known.
        rig.source.age_retained_for_tests(Duration::from_secs(3600));
        for status in &refreshed(&rig) {
            assert!(status["confirmedState"].is_null(), "{status}");
            assert_reviewed(status, contract);
        }
        assert!(rig.source.verification_read(&rig.publisher).is_none());
        // Nothing that serves the exact RZ09-0581 takes it for that laptop.
        assert!(!rig.source.retained_verified());
        #[cfg(feature = "service-profile-triggers-v1")]
        assert!(rig.source.drift.lock().unwrap().external().is_empty());
    }
    assert_eq!(models, 38);
}

/// Lost custody ends the verification, and with it the laptop's record.
#[tokio::test]
async fn an_unverified_reviewed_laptop_names_no_basis() {
    let (rig, _script) = read_of(model::ALL.last().unwrap());
    rig.observe().await.unwrap();
    rig.source.expire_for_tests();
    rig.custody.live.store(false, Ordering::Release);
    for status in &refreshed(&rig) {
        assert_eq!(status["deviceVerified"], false);
        assert!(status.get("isExperimentalDevice").is_none(), "{status}");
        assert_eq!(
            status["capabilities"],
            Value::from(capability_record::compiled(false))
        );
        assert_eq!(status["writesBlocked"], true);
    }
}

/// A late refresh shows clients the last observation's battery power
/// (`service_status::client_view`). Why the controls are off and what blocks
/// writes stay this laptop's own, and none of it is the exact model's, whose
/// controls stay usable there.
#[cfg(feature = "service-thermal-mutation-v1")]
#[tokio::test]
async fn a_late_refresh_keeps_the_laptops_own_reason() {
    use crate::service_status::ClientStatus;
    let battery = |access, reason| {
        Snapshot::observed_read_only(0, access, true, false, vec![], None, "Seen.".into())
            .with_controls_off(reason)
    };
    let contract = model::ALL.last().unwrap();
    let (reviewed, _script) = read_of(contract);
    for (rig, observed, reason) in [
        (reviewed, Some(ControlsOff::LaptopReadUnavailable), 10),
        (Rig::new(), Some(ControlsOff::ChangesNotSupported), 0),
    ] {
        rig.source.probed(true);
        rig.observe().await;
        let late = |access| {
            status(access)
                .with_external_power_presence(false)
                .with_retained_observation(battery(access, observed), false)
        };
        let late = Arc::new(Publication {
            active: late(0),
            inactive: late(1),
        });
        rig.source.decorate(&rig.publisher, Some(late)).unwrap();
        let published = rig.publisher.borrow().clone();
        for view in [&published.active, &published.inactive] {
            let shown = serde_json::to_value(ClientStatus::of(view.clone())).unwrap();
            assert_eq!(shown["activePowerSource"], 1, "{shown}");
            let strict = serde_json::to_value(view).unwrap();
            for (status, blocked) in [(&shown, reason == 10), (&strict, true)] {
                assert_eq!(status["controlsOffReason"], reason, "{status}");
                assert_eq!(status["writesBlocked"], blocked, "{status}");
            }
            if reason == 10 {
                assert_reviewed(&shown, contract);
            }
        }
    }
}

/// The battery and laptop-control readings this source holds are the exact
/// RZ09-0581's. A reviewed laptop's status has none of them.
#[cfg(feature = "service-battery-policy-v1")]
#[tokio::test]
async fn a_reviewed_laptop_shows_no_exact_model_reading() {
    let (reviewed, _script) = read_of(model::ALL.last().unwrap());
    for (rig, shown) in [(reviewed, false), (Rig::new(), true)] {
        rig.source
            .retain_battery_readings(control_readings::BatterySink {
                observe: Box::new(|_, _| {}),
                held: Box::new(|| Some((0xc6, Some(false)))),
            });
        #[cfg(feature = "service-one-shot-laptop-controls-v1")]
        rig.source
            .one_shot
            .borrow_mut()
            .confirm(openblade_protocol::laptop_control::Setting::StartupAnimation(true));
        let reply = rig.observe().await.unwrap();
        for status in rig
            .published()
            .iter()
            .chain(&refreshed(&rig))
            .chain([&reply])
        {
            assert!(status["confirmedState"].is_object(), "{status}");
            assert_eq!(status["confirmedState"]["battery"].is_object(), shown);
            #[cfg(feature = "service-one-shot-laptop-controls-v1")]
            assert_eq!(status.get("startupAnimationEnabled").is_some(), shown);
        }
    }
}

/// A failed read keeps the earlier one, as the exact model's does.
#[tokio::test]
async fn a_failed_reviewed_read_keeps_the_last_one() {
    let contract = model::ALL.last().unwrap();
    let (rig, script) = read_of(contract);
    rig.observe().await.unwrap();
    script.lock().unwrap().take();
    assert!(rig.observe().await.is_none());
    for status in &rig.published() {
        assert_reviewed(status, contract);
        assert_eq!(
            status["confirmedState"]["performance"],
            Preset::Balanced as i32
        );
    }
}

/// Readings that fail, and reads that the kept collection's pause skips, leave
/// every model blocked for its own reason. Only a reading that failed counts
/// towards managed's third, which ends the transient reason: a skipped one sent
/// nothing.
#[tokio::test]
async fn a_failed_or_paused_read_keeps_every_model_blocked_for_its_own_reason() {
    for contract in model::ALL
        .iter()
        .filter(|row| row.control == ControlCollection::FunctionalProbe)
    {
        let script = Arc::new(Mutex::new(Some(observation(contract))));
        let paused = Arc::new(AtomicBool::new(false));
        let pausing = Arc::clone(&paused);
        let rig = rig(&script, move |_, query| {
            if pausing.load(Ordering::Acquire) {
                query.wait();
            }
        });
        rig.observe().await.unwrap();
        script.lock().unwrap().take();
        for (skipped, reason) in [
            (false, 2),
            (true, 2),
            (true, 2),
            (false, 2),
            (true, 2),
            (false, 0),
            (true, 0),
        ] {
            paused.store(skipped, Ordering::Release);
            assert!(rig.observe().await.is_none());
            for status in rig.published().iter().chain(&refreshed(&rig)) {
                assert_reviewed(status, contract);
                assert_eq!(status["observationReason"], reason, "{status}");
            }
        }
    }
}

/// A reading whose admission changed under the job is not published, and
/// verifies nothing.
#[tokio::test]
async fn a_reading_under_a_lost_admission_is_dropped() {
    let script = Arc::new(Mutex::new(Some(observation(model::ALL.last().unwrap()))));
    let rig = rig(&script, |custody, _| {
        custody.lifecycle.fetch_add(1, Ordering::AcqRel);
    });
    assert!(rig.observe().await.is_none());
    for status in &refreshed(&rig) {
        assert_eq!(status["deviceVerified"], false);
        assert!(status["confirmedState"].is_null());
        assert!(status.get("isExperimentalDevice").is_none());
        // Nor is a laptop that was never read one without a writer.
        #[cfg(feature = "service-thermal-mutation-v1")]
        assert_eq!(status["controlsOffReason"], 0);
    }
    let _ = status(0);
}
