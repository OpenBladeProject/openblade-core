//! Managed `DeviceVerified` on every installed publication
//! (`ReadSource::project_device`), over the real ReadSource, Worker and
//! Reader with a fake keyboard behind the Port. A subscription refresh and
//! `getStatus` publish the metadata projection (`decorate`), which never read
//! the device: only a confirmed read whose admission still holds, while its
//! verification holds (`device_verification`), verifies it. The read the
//! source owes itself (`ReadSource::verification_read`) keeps it verified
//! with no client observing.
use super::device_verification::{INTERVAL, MISSES, WINDOW};
use super::driver_mode_rig::{DRIVER, Rig, status};
use super::*;
use serde_json::Value;
use std::time::Duration;

/// Both caller projections of a subscription refresh or `getStatus`.
fn refreshed(rig: &Rig) -> [Value; 2] {
    rig.source.decorate(&rig.publisher, None).unwrap();
    rig.published()
}

fn verified(statuses: &[Value; 2]) -> [&Value; 2] {
    statuses.each_ref().map(|status| &status["deviceVerified"])
}

/// An event that ends the read admission.
type End = fn(&Rig);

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
    assert!(deadline <= Instant::now() + super::device_verification::BUDGET);
    observe.await.unwrap();
    true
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

#[tokio::test]
async fn a_confirmed_read_verifies_every_refresh_and_never_opens_writes() {
    let rig = Rig::new();
    let unread = refreshed(&rig);
    assert_eq!(verified(&unread), [&Value::Bool(false); 2]);
    read(&rig).await;
    // The read's own publication and every refresh after it, in the active
    // and the inactive view, as managed's verified status is in each.
    for statuses in [rig.published(), refreshed(&rig), refreshed(&rig)] {
        for status in &statuses {
            assert_eq!(status["deviceVerified"], true, "{status}");
            assert!(!status["confirmedState"].is_null(), "{status}");
            // A refresh carries no fresh read, so its writes stay blocked.
            assert_eq!(status["writesBlocked"], true, "{status}");
        }
    }
    rig.assert_reads_only();
}

/// Every event that ends the read's admission withdraws the verification at
/// the next refresh, and only a new confirmed read under the new admission
/// restores it: device loss or revocation and low power (no admission), a
/// re-acquired device (a new proof) and a session, power or suspend notice
/// (a new lifecycle epoch).
#[tokio::test]
async fn the_end_of_the_read_admission_withdraws_the_verification() {
    let rig = Rig::new();
    let lost: [(&str, End); 3] = [
        ("device loss or low power", |rig| {
            rig.custody.live.store(false, Ordering::Release)
        }),
        ("re-acquired device", |rig| {
            rig.custody.generation.fetch_add(1, Ordering::AcqRel);
        }),
        ("lifecycle notice", |rig| {
            rig.custody.lifecycle.fetch_add(1, Ordering::AcqRel);
        }),
    ];
    for (name, end) in lost {
        rig.custody.live.store(true, Ordering::Release);
        read(&rig).await;
        assert_eq!(
            verified(&refreshed(&rig)),
            [&Value::Bool(true); 2],
            "{name}"
        );
        end(&rig);
        let statuses = refreshed(&rig);
        assert_eq!(verified(&statuses), [&Value::Bool(false); 2], "{name}");
        for status in &statuses {
            assert_eq!(status["writesBlocked"], true, "{name}");
            assert_eq!(status["keyboardDriverModeActive"], Value::Null, "{name}");
        }
    }
    // A read under the new admission verifies again.
    rig.custody.live.store(true, Ordering::Release);
    read(&rig).await;
    assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(true); 2]);
    rig.assert_reads_only();
}

/// With no client observing, the read the source owes every interval keeps
/// the device verified, as managed's periodic observation does: the
/// verification outlives the read's published confirmed state, and only the
/// source's own read jobs run.
#[tokio::test]
async fn the_owed_read_keeps_the_device_verified_with_no_client() {
    let rig = Rig::new();
    // The first tick owes a read, and none again within the interval.
    assert!(owed_read(&rig).await);
    assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(true); 2]);
    assert!(rig.source.verification_read(&rig.publisher).is_none());
    for interval in 0..4 {
        let read = rig.source.last_completed_for_tests();
        rig.source.age_verification_for_tests(INTERVAL);
        // Past the thermal retention: no confirmed state, still verified.
        for status in &refreshed(&rig) {
            assert_eq!(status["deviceVerified"], true, "{interval}: {status}");
            assert!(status["confirmedState"].is_null(), "{interval}: {status}");
            assert_eq!(status["writesBlocked"], true, "{interval}: {status}");
        }
        assert!(owed_read(&rig).await, "{interval}");
        assert!(rig.source.last_completed_for_tests() > read, "{interval}");
        assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(true); 2]);
    }
    rig.assert_reads_only();
}

/// A client's read defers the one the source owes, and a new read admission
/// (a session, power or suspend notice, or a re-acquired device) owes one at
/// once, which verifies the device again.
#[tokio::test]
async fn a_new_read_admission_owes_a_read_at_once() {
    let rig = Rig::new();
    read(&rig).await;
    assert!(rig.source.verification_read(&rig.publisher).is_none());
    let ends: [(&str, End); 2] = [
        ("lifecycle notice", |rig| {
            rig.custody.lifecycle.fetch_add(1, Ordering::AcqRel);
        }),
        ("re-acquired device", |rig| {
            rig.custody.generation.fetch_add(1, Ordering::AcqRel);
        }),
    ];
    for (name, end) in ends {
        end(&rig);
        assert_eq!(
            verified(&refreshed(&rig)),
            [&Value::Bool(false); 2],
            "{name}"
        );
        assert!(owed_read(&rig).await, "{name}");
        assert_eq!(
            verified(&refreshed(&rig)),
            [&Value::Bool(true); 2],
            "{name}"
        );
        assert!(
            rig.source.verification_read(&rig.publisher).is_none(),
            "{name}"
        );
    }
    rig.assert_reads_only();
}

/// In low power the source owes no read, whatever the interval, and the
/// verification is withdrawn; the first tick after it reads again.
#[tokio::test]
async fn low_power_owes_no_read() {
    let rig = Rig::new();
    read(&rig).await;
    rig.custody.live.store(false, Ordering::Release);
    for _ in 0..3 {
        rig.source.age_verification_for_tests(INTERVAL);
        assert!(rig.source.verification_read(&rig.publisher).is_none());
        assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(false); 2]);
    }
    rig.custody.live.store(true, Ordering::Release);
    assert!(owed_read(&rig).await);
    assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(true); 2]);
}

/// A failed read retains nothing and never verifies. Misses one and two
/// keep the last confirmed read's verification, as managed keeps its status
/// across them; the third in a row withdraws it at once, and the next
/// confirmed read restores it (`ObservationFailureThreshold`).
#[tokio::test]
async fn two_misses_keep_the_verification_and_the_third_withdraws_it() {
    assert_eq!(MISSES, 3);
    let rig = Rig::new();
    failed_read(&rig).await;
    assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(false); 2]);
    read(&rig).await;
    for _ in 1..MISSES {
        failed_read(&rig).await;
        assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(true); 2]);
    }
    let revision = rig.publisher.borrow().active.revision();
    failed_read(&rig).await;
    // Published by the miss itself, before any refresh.
    assert!(rig.publisher.borrow().active.revision() > revision);
    for status in &rig.published() {
        assert_eq!(status["deviceVerified"], false, "{status}");
        assert_eq!(status["writesBlocked"], true, "{status}");
        assert_eq!(status["keyboardDriverModeActive"], Value::Null, "{status}");
    }
    read(&rig).await;
    assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(true); 2]);
    // A confirmed read starts the count again.
    failed_read(&rig).await;
    assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(true); 2]);
    rig.assert_reads_only();
}

/// Where no owed read could run, the window withdraws the verification once
/// the third owed read's deadline has passed, and a stale read is never
/// verified.
#[tokio::test]
async fn the_window_withdraws_a_read_no_job_renewed() {
    assert_eq!(WINDOW, INTERVAL * 3 + super::device_verification::BUDGET);
    let rig = Rig::new();
    read(&rig).await;
    rig.source
        .age_verification_for_tests(WINDOW - Duration::from_millis(50));
    assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(true); 2]);
    rig.source
        .age_verification_for_tests(Duration::from_millis(50));
    let statuses = refreshed(&rig);
    for status in &statuses {
        assert_eq!(status["deviceVerified"], false, "{status}");
        assert!(status["confirmedState"].is_null(), "{status}");
        assert_eq!(status["writesBlocked"], true, "{status}");
    }
    // A projection of the latest status after the window, as a publisher
    // that copies it does, is not verified either.
    let copied = rig
        .source
        .project_device(rig.publisher.borrow().active.clone());
    assert_eq!(
        serde_json::to_value(copied).unwrap()["deviceVerified"],
        false
    );
    rig.assert_reads_only();
}

/// A copy of a verified status, taken while the read held, is withdrawn once
/// the read's admission ends: a publisher that copies the latest status
/// cannot carry a stale verification.
#[tokio::test]
async fn a_copied_verified_status_is_withdrawn_with_the_admission() {
    let rig = Rig::new();
    read(&rig).await;
    let latest = rig.publisher.borrow().active.clone();
    let kept = serde_json::to_value(rig.source.project_device(latest.clone())).unwrap();
    assert_eq!(kept["deviceVerified"], true);
    rig.custody.lifecycle.fetch_add(1, Ordering::AcqRel);
    let withdrawn = serde_json::to_value(rig.source.project_device(latest)).unwrap();
    assert_eq!(withdrawn["deviceVerified"], false);
    assert_eq!(withdrawn["writesBlocked"], true);
}
