//! Managed `DeviceVerified` on every installed publication
//! (`ReadSource::project_device`), over the real ReadSource, Worker and
//! Reader with a fake keyboard behind the Port. A subscription refresh and
//! `getStatus` publish the metadata projection (`decorate`), which never read
//! the device: only a confirmed read whose admission still holds, within the
//! retention window, verifies it.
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

/// A failed read retains nothing: the last confirmed read keeps the device
/// verified within its window, as managed keeps its last verified status
/// across a transient failure, and a stale read is never verified.
#[tokio::test]
async fn a_failed_read_keeps_the_window_and_a_stale_read_is_not_verified() {
    let rig = Rig::new();
    read(&rig).await;
    failed_read(&rig).await;
    assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(true); 2]);
    rig.source
        .age_retained_for_tests(RETENTION_WINDOW - Duration::from_millis(50));
    assert_eq!(verified(&refreshed(&rig)), [&Value::Bool(true); 2]);
    rig.source.expire_for_tests();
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
