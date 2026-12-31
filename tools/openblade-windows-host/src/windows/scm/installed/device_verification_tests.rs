//! Managed `DeviceVerified` on every installed publication
//! (`ReadSource::project_device`), over the real ReadSource, Worker and
//! Reader with a fake keyboard behind the Port. A subscription refresh and
//! `getStatus` publish the metadata projection (`decorate`), which never read
//! the device: a confirmed read verifies it for as long as reads stay
//! admitted under the same device proof and the presence probe
//! (`ReadSource::probed`) has not missed it three times in a row
//! (`device_verification`). It does not age and a failed read changes
//! nothing. The source owes itself a read (`ReadSource::verification_read`)
//! under a new read admission, and while the device is unverified and the
//! probe finds it, at most once per `RETRY`.
use super::device_verification::{BUDGET, MISSES, RETRY};
use super::driver_mode_rig::{DRIVER, HEALTHY_BLOCKED, Rig, status};
use super::*;
use crate::service_status::capability_record;
use serde_json::{Value, json};
use std::time::Duration;

/// Both caller projections of a subscription refresh or `getStatus`, after
/// the presence probe that metadata observation takes (`present`).
fn probed(rig: &Rig, present: bool) -> [Value; 2] {
    rig.source.probed(present);
    rig.source.decorate(&rig.publisher, None).unwrap();
    rig.published()
}

/// A refresh whose probe finds the device.
fn refreshed(rig: &Rig) -> [Value; 2] {
    probed(rig, true)
}

fn verified(statuses: &[Value; 2]) -> [&Value; 2] {
    statuses.each_ref().map(|status| &status["deviceVerified"])
}

const VERIFIED: [&Value; 2] = [&Value::Bool(true); 2];
const UNVERIFIED: [&Value; 2] = [&Value::Bool(false); 2];

/// An event that changes the read admission.
type Change = fn(&Rig);

fn low_power(rig: &Rig) {
    rig.custody.live.store(false, Ordering::Release);
}
fn reacquired(rig: &Rig) {
    rig.custody.generation.fetch_add(1, Ordering::AcqRel);
}
/// A session, power or suspend notice: a new lifecycle epoch.
fn notice(rig: &Rig) {
    rig.custody.lifecycle.fetch_add(1, Ordering::AcqRel);
}

/// A verified rig: one confirmed read.
async fn read(rig: &Rig) {
    rig.reply(DRIVER);
    let reply = rig.observe().await.unwrap();
    assert_eq!(reply["deviceVerified"], true);
}

/// The read the source owes now, run to its end: whether one was owed.
async fn owed_read(rig: &Rig) -> bool {
    rig.reply(DRIVER);
    let Some((deadline, observe)) = rig.source.verification_read(&rig.publisher) else {
        return false;
    };
    assert!(deadline <= Instant::now() + BUDGET);
    observe.await.unwrap();
    true
}

/// The read the source owes now, failing: whether one was owed.
async fn failed_owed_read(rig: &Rig) -> bool {
    let next = rig.io.verifies.load(Ordering::Acquire) + 1;
    rig.io.fail_verify.store(next, Ordering::Release);
    let owed = match rig.source.verification_read(&rig.publisher) {
        Some((_, observe)) => {
            assert!(!matches!(observe.await, Ok(Some(_))));
            true
        }
        None => false,
    };
    rig.io.fail_verify.store(0, Ordering::Release);
    owed
}

/// A read job whose opened identity fails its next check: no reading.
async fn failed_read(rig: &Rig) {
    let next = rig.io.verifies.load(Ordering::Acquire) + 1;
    rig.io.fail_verify.store(next, Ordering::Release);
    let deadline = Instant::now() + Duration::from_secs(2);
    let result = rig
        .source
        .observe(status(0), deadline, rig.publisher.clone())
        .await;
    assert!(!matches!(result, Ok(Some(_))));
    rig.io.fail_verify.store(0, Ordering::Release);
}

fn sent(rig: &Rig) -> usize {
    rig.io.sent.lock().unwrap().len()
}

#[tokio::test]
async fn a_confirmed_read_verifies_every_refresh_and_blocks_nothing_between_reads() {
    let rig = Rig::new();
    assert_eq!(verified(&refreshed(&rig)), UNVERIFIED);
    read(&rig).await;
    // The read's own publication and every refresh after it, in the active
    // and the inactive view, as managed's verified status is in each.
    for statuses in [rig.published(), refreshed(&rig), refreshed(&rig)] {
        for status in &statuses {
            assert_eq!(status["deviceVerified"], true, "{status}");
            assert!(!status["confirmedState"].is_null(), "{status}");
            // A refresh carries no fresh read, and none is asked for here.
            assert_eq!(status["writesBlocked"], HEALTHY_BLOCKED, "{status}");
        }
    }
    rig.assert_reads_only();
}

/// With no client reading, the verification outlasts the confirmed state's
/// retention for as long as the probe finds the device: minutes of
/// subscription refreshes owe no read and send nothing. Past the retention
/// the status keeps the identified capability record with no confirmed
/// state and its writes open, as managed's verified status keeps both
/// between observations.
#[tokio::test]
async fn the_verification_holds_for_minutes_with_no_client_read() {
    let rig = Rig::new();
    assert!(owed_read(&rig).await);
    let commands = sent(&rig);
    // The record the confirmed read published, as this build projects it.
    let identified = rig.published()[0]["capabilities"].clone();
    assert_ne!(identified, Value::from(capability_record::compiled(false)));
    // Ten minutes of 2 s refreshes.
    for refresh in 0..300 {
        rig.source.age_retained_for_tests(Duration::from_secs(2));
        rig.source
            .age_verification_for_tests(Duration::from_secs(2));
        assert!(rig.source.verification_read(&rig.publisher).is_none());
        for status in &refreshed(&rig) {
            assert_eq!(status["deviceVerified"], true, "{refresh}: {status}");
            if refresh > 2 {
                assert!(status["confirmedState"].is_null(), "{refresh}: {status}");
                assert_eq!(status["capabilities"], identified, "{refresh}: {status}");
            }
            assert_eq!(
                status["writesBlocked"], HEALTHY_BLOCKED,
                "{refresh}: {status}"
            );
        }
    }
    assert_eq!(sent(&rig), commands);
}

/// Misses one and two keep the verification, as managed publishes
/// CheckingConnection and stays verified; the third in a row withdraws it,
/// to the unidentified record, until a confirmed read.
#[tokio::test]
async fn three_probe_misses_withdraw_the_verification_and_two_do_not() {
    assert_eq!(MISSES, 3);
    let rig = Rig::new();
    read(&rig).await;
    for _ in 1..MISSES {
        assert_eq!(verified(&probed(&rig, false)), VERIFIED);
    }
    for status in &probed(&rig, false) {
        assert_eq!(status["deviceVerified"], false, "{status}");
        assert_eq!(status["writesBlocked"], true, "{status}");
        assert_eq!(status["keyboardDriverModeActive"], Value::Null, "{status}");
    }
    rig.source.expire_for_tests();
    for status in &refreshed(&rig) {
        assert_eq!(status["deviceVerified"], false, "{status}");
        // The unidentified record, as this build projects it.
        assert_eq!(
            status["capabilities"]["performancePresets"],
            json!([]),
            "{status}"
        );
        assert_eq!(
            status["capabilities"]["chargeLimits"],
            json!([]),
            "{status}"
        );
    }
    read(&rig).await;
    assert_eq!(verified(&refreshed(&rig)), VERIFIED);
    rig.assert_reads_only();
}

/// A probe that finds the device, or a confirmed read, starts the count
/// again.
#[tokio::test]
async fn a_found_device_or_a_read_resets_the_probe_count() {
    let rig = Rig::new();
    read(&rig).await;
    for _ in 0..3 {
        probed(&rig, false);
        probed(&rig, false);
        assert_eq!(verified(&refreshed(&rig)), VERIFIED);
    }
    probed(&rig, false);
    probed(&rig, false);
    read(&rig).await;
    probed(&rig, false);
    assert_eq!(verified(&probed(&rig, false)), VERIFIED);
}

/// A read failure on a present device changes nothing: any number of them
/// keep the verification and owe no read.
#[tokio::test]
async fn read_failures_keep_the_device_verified() {
    let rig = Rig::new();
    failed_read(&rig).await;
    assert_eq!(verified(&refreshed(&rig)), UNVERIFIED);
    read(&rig).await;
    for _ in 0..(MISSES * 3) {
        failed_read(&rig).await;
        assert_eq!(verified(&refreshed(&rig)), VERIFIED);
        assert!(rig.source.verification_read(&rig.publisher).is_none());
    }
    rig.assert_reads_only();
}

/// Low power admits no read: it withdraws the verification, owes no read
/// and counts no probe miss. The resume's notice carries the verification
/// over and owes one read.
#[tokio::test]
async fn low_power_withdraws_the_verification_and_counts_no_probe() {
    let rig = Rig::new();
    read(&rig).await;
    probed(&rig, false);
    probed(&rig, false);
    low_power(&rig);
    for _ in 0..(MISSES * 2) {
        assert!(rig.source.verification_read(&rig.publisher).is_none());
        assert_eq!(verified(&probed(&rig, false)), UNVERIFIED);
    }
    rig.custody.live.store(true, Ordering::Release);
    notice(&rig);
    // The two misses before low power still count; the low-power probes
    // were not counted, so the confirmed read verifies on resume.
    assert_eq!(verified(&refreshed(&rig)), VERIFIED);
    assert!(owed_read(&rig).await);
    assert!(!owed_read(&rig).await);
    assert_eq!(verified(&refreshed(&rig)), VERIFIED);
    rig.assert_reads_only();
}

/// A session, power or suspend notice (a new lifecycle epoch) carries the
/// verification over and owes one prompt read; a re-acquired device (a new
/// device proof, which only a test custody changes: production's proof is
/// fixed per process) withdraws it until that read. Either way the source owes
/// exactly one read.
#[tokio::test]
async fn a_new_read_admission_owes_one_prompt_read() {
    let rig = Rig::new();
    read(&rig).await;
    assert!(rig.source.verification_read(&rig.publisher).is_none());
    let changes: [(&str, Change, [&Value; 2]); 2] = [
        ("lifecycle notice", notice, VERIFIED),
        ("re-acquired device", reacquired, UNVERIFIED),
    ];
    for (name, change, carried) in changes {
        change(&rig);
        assert_eq!(verified(&refreshed(&rig)), carried, "{name}");
        let commands = sent(&rig);
        assert!(owed_read(&rig).await, "{name}");
        assert!(sent(&rig) > commands, "{name}");
        assert_eq!(verified(&refreshed(&rig)), VERIFIED, "{name}");
        assert!(!owed_read(&rig).await, "{name}");
    }
    rig.assert_reads_only();
}

/// After the probe withdrew the verification, the probe finding the device
/// again owes one read once the last read job is `RETRY` old, as it is
/// after a verified stretch with no read; that read verifies it. A device
/// that stays missing owes none.
#[tokio::test]
async fn a_device_found_again_owes_one_read() {
    let rig = Rig::new();
    read(&rig).await;
    rig.source.age_verification_for_tests(RETRY);
    for _ in 0..MISSES {
        probed(&rig, false);
    }
    assert!(!owed_read(&rig).await);
    assert_eq!(verified(&probed(&rig, false)), UNVERIFIED);
    assert!(!owed_read(&rig).await);
    // Found, but unverified until the read.
    assert_eq!(verified(&refreshed(&rig)), UNVERIFIED);
    assert!(owed_read(&rig).await);
    assert_eq!(verified(&refreshed(&rig)), VERIFIED);
    assert!(!owed_read(&rig).await);
    rig.assert_reads_only();
}

/// While withdrawn reads keep failing on a found device, probe hits owe at
/// most one read per `RETRY`, not one per hit.
#[tokio::test]
async fn failing_reads_on_a_found_device_owe_one_read_per_retry() {
    let rig = Rig::new();
    read(&rig).await;
    rig.source.age_verification_for_tests(RETRY);
    for _ in 0..MISSES {
        probed(&rig, false);
    }
    // Each read job opens and checks the exact identity.
    let jobs = || rig.io.verifies.load(Ordering::Acquire);
    let before = jobs();
    let mut reads = 0;
    for _ in 0..10 {
        refreshed(&rig);
        reads += usize::from(failed_owed_read(&rig).await);
    }
    assert_eq!(reads, 1);
    let after = jobs();
    assert!(after > before);
    for _ in 0..10 {
        refreshed(&rig);
        assert!(!failed_owed_read(&rig).await);
    }
    assert_eq!(jobs(), after);
    rig.source.age_verification_for_tests(RETRY);
    refreshed(&rig);
    assert!(failed_owed_read(&rig).await);
    assert_eq!(verified(&refreshed(&rig)), UNVERIFIED);
    rig.assert_reads_only();
}

/// A failed startup read is retried within `RETRY` while the probe finds
/// the device, and the retry verifies it; a device the probe has not found
/// owes no retry.
#[tokio::test]
async fn a_failed_startup_read_is_retried_within_the_retry_interval() {
    let rig = Rig::new();
    assert!(failed_owed_read(&rig).await);
    assert!(!owed_read(&rig).await);
    rig.source.age_verification_for_tests(RETRY);
    probed(&rig, false);
    assert!(!owed_read(&rig).await);
    assert_eq!(verified(&refreshed(&rig)), UNVERIFIED);
    assert!(owed_read(&rig).await);
    assert_eq!(verified(&refreshed(&rig)), VERIFIED);
    // Verified: no further read, however long.
    rig.source.age_verification_for_tests(RETRY * 4);
    assert_eq!(verified(&refreshed(&rig)), VERIFIED);
    assert!(!owed_read(&rig).await);
    rig.assert_reads_only();
}

/// A copy of a verified status, taken while the verification held, is
/// withdrawn once it does not: a publisher that copies the latest status
/// cannot carry a stale verification.
#[tokio::test]
async fn a_copied_verified_status_is_withdrawn_with_the_verification() {
    let ends: [(&str, Change); 2] = [("low power", low_power), ("re-acquired", reacquired)];
    for (name, end) in ends {
        let rig = Rig::new();
        read(&rig).await;
        let latest = rig.publisher.borrow().active.clone();
        let kept = serde_json::to_value(rig.source.project_device(latest.clone())).unwrap();
        assert_eq!(kept["deviceVerified"], true, "{name}");
        end(&rig);
        let withdrawn = serde_json::to_value(rig.source.project_device(latest)).unwrap();
        assert_eq!(withdrawn["deviceVerified"], false, "{name}");
        assert_eq!(withdrawn["writesBlocked"], true, "{name}");
    }
}

/// A read job that starts and brings back no reading while reads stay
/// admitted: the keyboard answers nothing. The pause it starts is over before
/// the next read (`thermal_pause` has its own tests).
async fn unanswered_read(rig: &Rig) {
    rig.io.silent.store(true, Ordering::Release);
    let deadline = Instant::now() + Duration::from_secs(2);
    let result = rig
        .source
        .observe(status(0), deadline, rig.publisher.clone())
        .await;
    assert!(matches!(result, Ok(None)));
    rig.io.silent.store(false, Ordering::Release);
    rig.source.end_thermal_pause_for_tests();
}

/// Managed's recorded reasons across failed probes and failed reads: one and
/// two in a row publish it and stay verified, the third ends it, and a
/// successful observation clears it. External power is present only beside a
/// verified device under no transient reason, and never for another session.
#[tokio::test]
async fn failed_probes_and_reads_publish_managed_s_reasons() {
    let recorded: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/status-observation-vectors.json"
    )))
    .unwrap();
    let mut replayed = 0;
    for sequence in recorded["sequences"].as_array().unwrap() {
        let steps = sequence["steps"].as_array().unwrap();
        if steps.iter().any(|step| step["step"] == "classify") {
            continue;
        }
        let rig = Rig::new();
        read(&rig).await;
        for step in steps {
            match step["step"].as_str().unwrap() {
                "probe" => {
                    probed(&rig, false);
                }
                "read" => unanswered_read(&rig).await,
                "observe" => {
                    probed(&rig, true);
                    read(&rig).await;
                }
                other => panic!("{other}"),
            }
            let [active, inactive] = rig.published();
            for member in [
                "deviceVerified",
                "observationReason",
                "externalPowerPresent",
                #[cfg(feature = "service-thermal-mutation-v1")]
                "writesBlocked",
            ] {
                assert_eq!(active[member], step[member], "{member} {step}");
            }
            assert_eq!(
                inactive["externalPowerPresent"],
                step["inactiveExternalPowerPresent"]
            );
            replayed += 1;
        }
        rig.assert_reads_only();
    }
    assert_eq!(replayed, 8);
}

/// An adapter round that finds no class blocks only beside a reason that stood
/// before its own job, until the device is observed again. A reason that comes
/// later adds nothing, and neither does a new one after the first ended.
#[cfg(all(
    feature = "service-thermal-mutation-v1",
    feature = "service-power-observation-v1"
))]
#[tokio::test]
async fn a_round_without_a_class_blocks_only_beside_a_standing_reason() {
    let rig = Rig::new();
    let blocked = |statuses: [Value; 2]| statuses[0]["writesBlocked"].clone();
    read(&rig).await;
    rig.source.found_no_class(rig.source.in_doubt());
    assert_eq!(blocked(probed(&rig, false)), false);
    // The round's own job missed: nothing stood before it.
    rig.source.found_no_class(false);
    assert_eq!(blocked(rig.published()), false);
    rig.source.found_no_class(rig.source.in_doubt());
    assert_eq!(blocked(probed(&rig, false)), true);
    assert_eq!(blocked(probed(&rig, true)), false);
    assert_eq!(blocked(probed(&rig, false)), false);
    rig.source.found_no_class(rig.source.in_doubt());
    read(&rig).await;
    unanswered_read(&rig).await;
    assert_eq!(rig.published()[0]["observationReason"], 2);
    assert_eq!(blocked(rig.published()), false);
}

/// A verified device whose read failed owes the next read at `RETRY`, so the
/// reason ends: a read that succeeds clears it, and after the third failure
/// none is owed and none is published.
#[tokio::test]
async fn a_failed_read_of_a_verified_device_is_owed_again_until_the_third() {
    let rig = Rig::new();
    read(&rig).await;
    unanswered_read(&rig).await;
    assert_eq!(rig.published()[0]["observationReason"], 2);
    refreshed(&rig);
    assert!(!owed_read(&rig).await);
    rig.source.age_verification_for_tests(RETRY);
    assert!(owed_read(&rig).await);
    assert_eq!(rig.published()[0]["observationReason"], 0);
    rig.source.age_verification_for_tests(RETRY * 4);
    assert!(!owed_read(&rig).await);

    for failures in 1..=MISSES {
        unanswered_read(&rig).await;
        let reason = if failures < MISSES { 2 } else { 0 };
        assert_eq!(rig.published()[0]["observationReason"], reason);
    }
    rig.source.age_verification_for_tests(RETRY * 4);
    assert_eq!(verified(&refreshed(&rig)), VERIFIED);
    assert!(!owed_read(&rig).await);

    // A read under a lost admission failed nothing.
    let rig = Rig::new();
    read(&rig).await;
    low_power(&rig);
    let deadline = Instant::now() + Duration::from_secs(2);
    let refused = rig
        .source
        .observe(status(0), deadline, rig.publisher.clone())
        .await;
    assert!(matches!(refused, Ok(None)));
    assert_eq!(rig.published()[0]["observationReason"], 0);
    rig.custody.live.store(true, Ordering::Release);
    assert_eq!(refreshed(&rig)[0]["observationReason"], 0);

    // Nor did one whose admission was lost while it ran.
    let mut reading = std::pin::pin!(unanswered_read(&rig));
    // The first poll starts the job, which its worker then runs.
    let started =
        std::future::poll_fn(|cx| std::task::Poll::Ready(reading.as_mut().poll(cx).is_pending()));
    assert!(started.await);
    low_power(&rig);
    reading.await;
    rig.custody.live.store(true, Ordering::Release);
    assert_eq!(refreshed(&rig)[0]["observationReason"], 0);
}

/// An adapter sample is owed only for a verified device, and not while the
/// Fan Stop guardian owns the hardware or thermal reads pause.
#[cfg(feature = "service-power-observation-v1")]
#[tokio::test]
async fn an_adapter_sample_needs_a_verified_device_and_undelegated_hardware() {
    use openblade_domain::fan_stop::reservation::StartupDisposition;
    struct Ac;
    impl fan_stop_supply::Power for Ac {
        fn on_battery(&self) -> Option<bool> {
            Some(false)
        }
        fn generation(&self) -> Option<u64> {
            Some(1)
        }
    }
    let rig = Rig::new();
    assert!(
        rig.source
            .power_observer()
            .power_for_tests(std::sync::Arc::new(Ac))
    );
    let due = || rig.source.power_class_due(Instant::now());
    assert_eq!(due(), None);
    read(&rig).await;
    assert_eq!(due(), Some(1));
    let startup = rig.source.fan_stop_startup();
    startup.set(StartupDisposition::Unresolved);
    assert_eq!(due(), None);
    startup.set(StartupDisposition::Clear);
    assert_eq!(due(), Some(1));
    rig.source.pause_thermal_reads_for_tests();
    assert_eq!(due(), None);
    rig.source.end_thermal_pause_for_tests();
    assert_eq!(due(), Some(1));
    for _ in 0..MISSES {
        probed(&rig, false);
    }
    assert_eq!(due(), None);
}

/// An observation cut while it waits for a stuck worker counts as a reading
/// that started and failed, so the source's own next read keeps its pace. One
/// whose admission changed meanwhile counts nothing.
#[cfg(feature = "service-thermal-mutation-v1")]
#[tokio::test(start_paused = true)]
async fn a_cut_wait_for_a_stuck_worker_keeps_the_pace_of_the_owed_reads() {
    use super::device_verification::{Cadence, STUCK};
    let [first, next] = [1, 2].map(|lifecycle| ReadAdmission {
        generation: [1; 32],
        lifecycle,
    });
    for (after, reason) in [(first, Some(2)), (next, None)] {
        let cadence = Cadence::default();
        cadence.probed(true);
        cadence.started(first, Instant::now());
        cadence.confirmed(first);
        tokio::time::advance(RETRY * 2).await;
        let current = std::cell::Cell::new(first);
        let waiting = cadence.draining(Instant::now() + STUCK, || Some(current.get()));
        tokio::time::advance(STUCK).await;
        current.set(after);
        drop(waiting);
        assert_eq!(cadence.transient(), reason);
        assert!(!cadence.due(first, Instant::now()));
        tokio::time::advance(RETRY).await;
        assert_eq!(cadence.due(first, Instant::now()), reason.is_some());
    }
}
