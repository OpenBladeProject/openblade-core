//! The installed reader's keyboard Driver-mode status over the real ReadSource,
//! Worker, Reader and retirement, with a fake keyboard behind the Port.
use super::super::driver_mode_rig::{DRIVER, FAILED, NORMAL, Rig, status};
use super::super::*;
use super::{Cadence, INTERVAL, REQUERY_LEAD};

/// When a read job queries again: the interval less the requery lead.
const QUERY: Duration = INTERVAL.saturating_sub(REQUERY_LEAD);
use crate::discovery::performance::{DeviceModeRead, device_mode_tests::keyboard_io_worker};
use openblade_protocol::{REPORT_LENGTH, device_mode::DeviceMode};
use serde_json::Value;
use std::time::Duration;

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../../../tests/data/keyboard-driver-mode-vectors.json"
    ))
    .unwrap()
}

/// Each managed status row, one periodic observation per step: the verified
/// status carries the confirmed mode, and an unavailable read publishes no
/// mode. The subscription feed is verified and carries the same mode while the
/// read's admission holds (`ReadSource::project_device`), and is withdrawn
/// with it.
#[tokio::test]
async fn status_publishes_the_managed_driver_mode_true_false_and_null() {
    for row in vectors()["status"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let rig = Rig::new();
        let mut last = None;
        for step in row["steps"].as_array().unwrap() {
            // The next managed tick.
            rig.advance(INTERVAL);
            rig.custody.live.store(true, Ordering::Release);
            match step.as_str().unwrap() {
                "Driver" => rig.reply(DRIVER),
                "Normal" => rig.reply(NORMAL),
                "Failed" => rig.reply(FAILED),
                "Unavailable" => rig.custody.live.store(false, Ordering::Release),
                other => panic!("{name}: unknown step {other}"),
            }
            let observed = rig.observe().await;
            assert_eq!(
                observed.is_some(),
                step.as_str() != Some("Unavailable"),
                "{name}"
            );
            for published in rig.published() {
                assert_eq!(
                    published["deviceVerified"],
                    step.as_str() != Some("Unavailable"),
                    "{name}"
                );
                let mode = match step.as_str().unwrap() {
                    "Driver" => Value::Bool(true),
                    "Normal" => Value::Bool(false),
                    _ => Value::Null,
                };
                assert_eq!(published["keyboardDriverModeActive"], mode, "{name}");
            }
            last = Some(observed.unwrap_or_else(|| rig.published()[0].clone()));
        }
        let last = last.unwrap();
        let expect = &row["expect"];
        assert_eq!(
            last["keyboardDriverModeActive"], expect["keyboardDriverModeActive"],
            "{name}"
        );
        // Managed keeps its last verified presentation across a failed device
        // lookup (AGENTS.md architecture rule 4); this reader publishes the
        // unavailable read unverified. Both publish no mode.
        let unavailable = row["steps"].as_array().unwrap().last().unwrap() == "Unavailable";
        assert_eq!(expect["deviceVerified"], true, "{name}");
        assert_eq!(last["deviceVerified"], !unavailable, "{name}");
        rig.assert_reads_only();
    }
}

#[tokio::test]
async fn the_query_runs_once_per_interval_and_its_result_is_published_between() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    let first = rig.observe().await.unwrap();
    assert_eq!(first["keyboardDriverModeActive"], true);
    assert_eq!(rig.io.queries(), 1);
    // Within the interval a firmware change is not seen, as in managed.
    rig.reply(NORMAL);
    let second = rig.observe().await.unwrap();
    assert_eq!(second["keyboardDriverModeActive"], true);
    assert_eq!(rig.io.queries(), 1);
    rig.advance(QUERY - Duration::from_secs(1));
    assert_eq!(
        rig.observe().await.unwrap()["keyboardDriverModeActive"],
        true
    );
    assert_eq!(rig.io.queries(), 1);
    rig.advance(Duration::from_secs(1));
    assert_eq!(
        rig.observe().await.unwrap()["keyboardDriverModeActive"],
        false
    );
    assert_eq!(rig.io.queries(), 2);
    // Each observation sent its thermal pair; only two carried the query.
    assert_eq!(rig.io.sent.lock().unwrap().len(), 4 * 2 + 2);
    rig.assert_reads_only();
}

/// A job just inside the interval publishes the cached result and the next one
/// queries again; neither publishes null without a failed read.
#[tokio::test]
async fn a_job_at_the_interval_edge_never_drops_a_confirmed_mode() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    assert_eq!(
        rig.observe().await.unwrap()["keyboardDriverModeActive"],
        true
    );
    for _ in 0..5 {
        rig.advance(INTERVAL - Duration::from_millis(1));
        assert_eq!(
            rig.observe().await.unwrap()["keyboardDriverModeActive"],
            true
        );
    }
    rig.assert_reads_only();
}

/// The job's start instant, not the time it records or publishes, decides the
/// query, dates its result and selects the published value. The first job
/// starts in the past, so a result dated later than its start would not be due
/// a query interval after it. It is still held when the reply is projected.
#[tokio::test]
async fn the_job_start_dates_the_result_and_selects_the_published_mode() {
    let rig = Rig::new();
    let start = Instant::now() - (INTERVAL - Duration::from_secs(5));
    rig.clock.set(start);
    rig.reply(DRIVER);
    assert_eq!(
        rig.observe().await.unwrap()["keyboardDriverModeActive"],
        true
    );
    assert_eq!(rig.io.queries(), 1);
    // Just inside the query interval from that start, the cached mode is
    // published.
    rig.advance(QUERY - Duration::from_millis(1));
    assert_eq!(
        rig.observe().await.unwrap()["keyboardDriverModeActive"],
        true
    );
    assert_eq!(rig.io.queries(), 1);
    // An interval after that start it is due again.
    rig.advance(Duration::from_millis(1));
    rig.reply(NORMAL);
    assert_eq!(
        rig.observe().await.unwrap()["keyboardDriverModeActive"],
        false
    );
    assert_eq!(rig.io.queries(), 2);
    rig.assert_reads_only();
}

#[tokio::test]
async fn a_failed_query_is_unknown_until_the_next_interval_and_never_retried_in_between() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    assert_eq!(
        rig.observe().await.unwrap()["keyboardDriverModeActive"],
        true
    );
    rig.advance(INTERVAL);
    for (status, payload) in [FAILED, (2, [1, 0]), (2, [3, 1])] {
        rig.reply((status, payload));
        let failed = rig.observe().await.unwrap();
        // The thermal read stands; only the mode is unknown.
        assert_eq!(failed["deviceVerified"], true);
        assert_eq!(failed["keyboardDriverModeActive"], Value::Null);
        rig.reply(DRIVER);
        assert_eq!(
            rig.observe().await.unwrap()["keyboardDriverModeActive"],
            Value::Null
        );
        rig.advance(INTERVAL);
    }
    assert_eq!(rig.io.queries(), 4);
    // No reply at all is unknown too.
    *rig.io.mode.lock().unwrap() = None;
    assert_eq!(
        rig.observe().await.unwrap()["keyboardDriverModeActive"],
        Value::Null
    );
    assert_eq!(rig.io.queries(), 5);
    rig.assert_reads_only();
}

/// A query whose GET never completes ends at its own budget: the thermal read
/// is still published, through the production freshness check on the job
/// clock, and the stalled query is not sent again within the interval.
#[tokio::test]
async fn a_stalled_query_keeps_the_thermal_read_and_is_not_retried_in_between() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    assert_eq!(
        rig.observe().await.unwrap()["keyboardDriverModeActive"],
        true
    );
    rig.advance(INTERVAL);
    rig.io.stall.store(true, Ordering::Release);
    for _ in 0..3 {
        let observed = rig.observe().await.unwrap();
        assert_eq!(observed["deviceVerified"], true);
        assert_eq!(observed["keyboardDriverModeActive"], Value::Null);
    }
    assert_eq!(rig.io.queries(), 2);
    assert_eq!(rig.io.sent.lock().unwrap().len(), 4 * 2 + 2);
    rig.assert_reads_only();
}

/// A job asked to query that brings back nothing is unknown until the next
/// interval and is not asked again in between.
#[tokio::test]
async fn an_asked_job_that_returns_nothing_is_not_asked_again_in_between() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    // The first identity check of the thermal read fails.
    rig.io.fail_verify.store(1, Ordering::Release);
    assert!(rig.observe().await.is_none());
    rig.io.fail_verify.store(0, Ordering::Release);
    let next = rig.observe().await.unwrap();
    assert_eq!(next["deviceVerified"], true);
    assert_eq!(next["keyboardDriverModeActive"], Value::Null);
    assert_eq!(rig.io.queries(), 0);
    rig.advance(INTERVAL);
    assert_eq!(
        rig.observe().await.unwrap()["keyboardDriverModeActive"],
        true
    );
    assert_eq!(rig.io.queries(), 1);
    rig.assert_reads_only();
}

/// A valid report in a short read or under another report ID is unknown; the
/// 90-byte read without its report ID is accepted, as for the thermal getter.
#[tokio::test]
async fn a_query_reply_outside_the_hid_envelope_is_unknown() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    for (envelope, expect) in [
        ((REPORT_LENGTH - 1, 0), Value::Null),
        ((REPORT_LENGTH + 1, 1), Value::Null),
        ((REPORT_LENGTH, 0), Value::Bool(true)),
    ] {
        *rig.io.envelope.lock().unwrap() = envelope;
        rig.advance(INTERVAL);
        let observed = rig.observe().await.unwrap();
        assert_eq!(observed["deviceVerified"], true, "{envelope:?}");
        assert_eq!(observed["keyboardDriverModeActive"], expect, "{envelope:?}");
    }
    assert_eq!(rig.io.queries(), 3);
    rig.assert_reads_only();
}

/// Every status carries the member, null until a verified read confirms a
/// mode, and the builder never puts a mode on an unverified status.
#[test]
fn every_status_carries_the_member_and_an_unverified_one_carries_no_mode() {
    for access in [0, 1] {
        let initial = serde_json::to_value(status(access)).unwrap();
        assert_eq!(initial.get("keyboardDriverModeActive"), Some(&Value::Null));
    }
    for active in [Some(true), Some(false), None] {
        let unverified = serde_json::to_value(status(0).with_keyboard_driver_mode(active)).unwrap();
        assert_eq!(unverified["deviceVerified"], false);
        assert_eq!(unverified["keyboardDriverModeActive"], Value::Null);
    }
}

#[tokio::test]
async fn a_new_read_admission_reads_again_and_never_inherits_the_last_mode() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    assert_eq!(
        rig.observe().await.unwrap()["keyboardDriverModeActive"],
        true
    );
    rig.custody.generation.store(8, Ordering::Release);
    rig.reply(FAILED);
    let replaced = rig.observe().await.unwrap();
    assert_eq!(replaced["deviceVerified"], true);
    assert_eq!(replaced["keyboardDriverModeActive"], Value::Null);
    assert_eq!(rig.io.queries(), 2);
    // A revoked read publishes the unverified status and queries nothing.
    rig.custody.live.store(false, Ordering::Release);
    assert!(rig.observe().await.is_none());
    assert_eq!(rig.published()[0]["keyboardDriverModeActive"], Value::Null);
    assert_eq!(rig.io.queries(), 2);
    rig.assert_reads_only();
}

#[cfg(feature = "service-thermal-mutation-v1")]
#[tokio::test]
async fn a_mutation_rebase_carries_the_mode_its_publication_decides_again() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    let verified = rig.snapshot().await.unwrap();
    let latest = rig.publisher.borrow().active.clone();
    let rebased = serde_json::to_value(verified.rebase_thermal_mutation(&latest)).unwrap();
    assert_eq!(rebased["deviceVerified"], true);
    assert_eq!(rebased["keyboardDriverModeActive"], true);
    // Without a fresh read of its own, a rebase keeps what the latest status
    // was published with, the mode included.
    let stale = serde_json::to_value(latest.rebase_thermal_mutation(&latest)).unwrap();
    assert_eq!(stale["deviceVerified"], true);
    assert_eq!(stale["keyboardDriverModeActive"], true);
    // Its publication (`ReadSource::project_device`) decides both again: once
    // the admission is lost it is neither verified nor carries a mode.
    rig.custody.live.store(false, Ordering::Release);
    let expired = verified.rebase_thermal_mutation(&latest);
    let published = serde_json::to_value(rig.source.project_device(expired)).unwrap();
    assert_eq!(published["deviceVerified"], false);
    assert_eq!(published["keyboardDriverModeActive"], Value::Null);
    assert_eq!(published["writesBlocked"], true);
}

/// A mutation publishes its own fresh thermal read through `with_mailbox_read`
/// without a query. It confirms no mode itself, and its publication shows the
/// one the source holds now.
#[tokio::test]
async fn a_fresh_read_without_its_own_query_publishes_the_held_mode() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    let verified = rig.snapshot().await.unwrap();
    assert_eq!(
        serde_json::to_value(&verified).unwrap()["keyboardDriverModeActive"],
        true
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    let custody = rig.custody.clone();
    let reading = keyboard_io_worker(rig.io.clone(), move || custody.authorize())
        .observe(deadline, None)
        .await
        .unwrap()
        .unwrap();
    let reread = verified.with_mailbox_read(
        reading.performance,
        crate::service_status::ReadConfirmation::new(Instant::now(), deadline, || true),
    );
    let mode = |status: Snapshot| {
        let status = serde_json::to_value(status).unwrap();
        assert_eq!(status["deviceVerified"], true);
        status["keyboardDriverModeActive"].clone()
    };
    assert_eq!(mode(reread.clone()), Value::Null);
    assert_eq!(mode(rig.source.project_device(reread)), true);
    assert_eq!(rig.io.queries(), 1);
    rig.assert_reads_only();
}

/// Both views of a refresh that reads nothing itself (a subscription refresh
/// or `getStatus`).
fn refreshed_modes(rig: &Rig) -> [Value; 2] {
    rig.source.decorate(&rig.publisher, None).unwrap();
    rig.published()
        .map(|status| status["keyboardDriverModeActive"].clone())
}

async fn held(reply: (u8, [u8; 2])) -> Rig {
    let rig = Rig::new();
    rig.reply(reply);
    rig.observe().await.unwrap();
    rig
}

/// Managed keeps the last confirmed mode on every status of the verified
/// device (`PublishStatusUpdateWithPowerBlock`). So does every native refresh,
/// with no read of its own and past the thermal reading's retention.
#[tokio::test]
async fn a_refresh_without_a_read_keeps_the_confirmed_mode() {
    for (reply, active) in [(DRIVER, true), (NORMAL, false)] {
        let rig = held(reply).await;
        rig.source.expire_for_tests();
        for _ in 0..3 {
            assert_eq!(refreshed_modes(&rig), [active, active]);
        }
        assert_eq!(rig.published()[0]["confirmedState"], Value::Null);
        // Up to the interval's end.
        rig.source
            .driver_mode
            .age(INTERVAL - Duration::from_secs(5));
        assert_eq!(refreshed_modes(&rig), [active, active]);
        assert_eq!(rig.io.queries(), 1);
        rig.assert_reads_only();
    }
}

/// Every cause that ends the held confirmation makes the published mode
/// unknown at the next refresh, so the Session Agent passes keys through.
#[tokio::test]
async fn each_loss_of_the_confirmation_makes_the_published_mode_unknown() {
    const UNKNOWN: [Value; 2] = [Value::Null, Value::Null];
    type Loss = (&'static str, fn(&Rig));
    let losses: [Loss; 6] = [
        // A session or power notice, a suspend included.
        ("lifecycle", |rig| {
            rig.custody.lifecycle.fetch_add(1, Ordering::AcqRel);
        }),
        ("device proof", |rig| {
            rig.custody.generation.store(8, Ordering::Release);
        }),
        // Low power, lost read custody or the Stop: no admission.
        ("revoked", |rig| {
            rig.custody.live.store(false, Ordering::Release);
        }),
        // A failed read, an owner step that could not confirm the mode, and a
        // release in doubt all record this.
        ("unconfirmed", |rig| {
            let admission = rig.custody.authorize().unwrap();
            let read = DeviceModeRead::Unconfirmed;
            rig.source
                .driver_mode
                .record(admission, read, Instant::now());
        }),
        ("expired", |rig| rig.source.driver_mode.age(INTERVAL)),
        ("absent device", |rig| {
            for _ in 0..3 {
                rig.source.probed(false);
            }
        }),
    ];
    for (cause, lose) in losses {
        let rig = held(DRIVER).await;
        assert_eq!(refreshed_modes(&rig), [true, true], "{cause}");
        lose(&rig);
        assert_eq!(refreshed_modes(&rig), UNKNOWN, "{cause}");
    }
    // A failed query on the wire.
    let rig = held(DRIVER).await;
    rig.advance(INTERVAL);
    rig.reply(FAILED);
    rig.observe().await.unwrap();
    assert_eq!(refreshed_modes(&rig), UNKNOWN);
}

#[test]
fn the_cadence_binds_each_result_to_its_admission_and_interval() {
    let admission = |generation| ReadAdmission {
        lifecycle: 1,
        generation: [generation; 32],
    };
    let now = Instant::now();
    let cadence = Cadence::default();
    assert!(cadence.due(admission(1), now));
    cadence.record(admission(1), DeviceModeRead::NotRequested, now);
    assert!(cadence.due(admission(1), now));
    for (read, active) in [
        (DeviceModeRead::Confirmed(DeviceMode::Driver), Some(true)),
        (DeviceModeRead::Confirmed(DeviceMode::Normal), Some(false)),
        (DeviceModeRead::Unconfirmed, None),
    ] {
        cadence.record(admission(1), read, now);
        assert!(!cadence.due(admission(1), now));
        assert_eq!(cadence.active(admission(1), now), active);
        // Another lifecycle epoch or generation never sees it.
        assert!(cadence.due(admission(2), now));
        assert_eq!(cadence.active(admission(2), now), None);
        let other_epoch = ReadAdmission {
            lifecycle: 2,
            ..admission(1)
        };
        assert!(cadence.due(other_epoch, now));
        assert_eq!(cadence.active(other_epoch, now), None);
        // A job that did not query keeps the last result.
        cadence.record(admission(1), DeviceModeRead::NotRequested, now);
        assert_eq!(cadence.active(admission(1), now), active);
        let edge = now + INTERVAL - Duration::from_millis(1);
        assert_eq!(cadence.active(admission(1), edge), active);
        assert!(!cadence.due(admission(1), now + QUERY - Duration::from_millis(1)));
        // Only a confirmed mode is read again early, to keep it published.
        let early = !REQUERY_LEAD.is_zero() && active.is_some();
        assert_eq!(cadence.due(admission(1), edge), early);
        assert_eq!(cadence.active(admission(1), now + INTERVAL), None);
        assert!(cadence.due(admission(1), now + INTERVAL));
    }
    assert_eq!(INTERVAL, Duration::from_secs(15));
}

/// A reader that predates the feature refuses this image only because its
/// compiled capabilities end with the marker and so match no admitted
/// composition. This reader refuses it by name.
#[test]
fn the_compiled_identity_ends_with_the_refused_marker() {
    let identity = std::str::from_utf8(&crate::NATIVE_ARTIFACT_IDENTITY).unwrap();
    let fields: Vec<&str> = identity.split('\n').collect();
    assert_eq!(fields[2], "service");
    // Every later build.rs marker may follow it.
    assert!(
        crate::native_package::ends_with_marker_for_tests(
            fields[8],
            "service-keyboard-driver-mode-read-v1"
        ),
        "{}",
        fields[8]
    );
    assert!(
        crate::native_package::startup_policy_for_tests(&crate::NATIVE_ARTIFACT_IDENTITY).is_err()
    );
}

/// The special-key capability over the real ReadSource: it follows the
/// Service's own confirmed Driver mode, so every publication carries it, the
/// read reply and each subscription projection, and each withdrawal of the
/// confirmation withdraws it from the next one, with the published mode.
#[cfg(feature = "service-special-key-bindings-v1")]
mod special_keys {
    use super::*;

    fn pair(status: &Value) -> (Value, Value) {
        (
            status["capabilities"]["specialKeyBindingsAccess"].clone(),
            status["capabilities"]["writableSpecialKeySlots"].clone(),
        )
    }

    fn published() -> (Value, Value) {
        (Value::from(2), Value::from(31))
    }

    fn withheld() -> (Value, Value) {
        (Value::Null, Value::from(0))
    }

    /// A subscription refresh or `getStatus`: the metadata projection.
    fn refresh(rig: &Rig) -> [(Value, Value); 2] {
        rig.source.decorate(&rig.publisher, None).unwrap();
        rig.published().map(|status| pair(&status))
    }

    async fn confirmed_driver_mode() -> Rig {
        let rig = Rig::new();
        rig.reply(DRIVER);
        let reply = rig.observe().await.unwrap();
        assert_eq!(pair(&reply), published());
        rig
    }

    #[tokio::test]
    async fn a_driver_mode_read_publishes_the_pair_to_every_projection_and_refresh() {
        let rig = confirmed_driver_mode().await;
        for projection in rig.published() {
            assert_eq!(projection["deviceVerified"], true);
            assert_eq!(projection["keyboardDriverModeActive"], true);
            assert_eq!(pair(&projection), published());
        }
        assert_eq!(refresh(&rig), [published(), published()]);
        rig.assert_reads_only();
    }

    #[tokio::test]
    async fn a_read_that_does_not_confirm_driver_mode_publishes_no_pair() {
        for (reply, name) in [(NORMAL, "Normal"), (FAILED, "Failed")] {
            let rig = Rig::new();
            rig.reply(reply);
            let observed = rig.observe().await.unwrap();
            assert_eq!(pair(&observed), withheld(), "{name}");
            assert_eq!(refresh(&rig), [withheld(), withheld()], "{name}");
        }
        // A competing controller setting Normal after Driver is a read of
        // Normal at the next interval.
        let rig = confirmed_driver_mode().await;
        rig.advance(INTERVAL);
        rig.reply(NORMAL);
        let observed = rig.observe().await.unwrap();
        assert_eq!(pair(&observed), withheld());
        assert_eq!(refresh(&rig), [withheld(), withheld()]);
    }

    #[tokio::test]
    async fn each_loss_of_the_confirmation_withdraws_the_pair_from_the_next_projection() {
        // Low power or a session change: the lifecycle epoch advances.
        let rig = confirmed_driver_mode().await;
        rig.custody.lifecycle.store(2, Ordering::Release);
        assert_eq!(refresh(&rig), [withheld(), withheld()], "lifecycle");
        // A new device proof.
        let rig = confirmed_driver_mode().await;
        rig.custody.generation.store(8, Ordering::Release);
        assert_eq!(refresh(&rig), [withheld(), withheld()], "generation");
        // Shutdown drain or a revoked reader: no admission.
        let rig = confirmed_driver_mode().await;
        rig.custody.live.store(false, Ordering::Release);
        assert_eq!(refresh(&rig), [withheld(), withheld()], "revoked");
        // The owner could not confirm the mode (Indeterminate).
        let rig = confirmed_driver_mode().await;
        let admission = rig.custody.authorize().unwrap();
        rig.source.record_driver_mode(
            admission,
            DeviceModeRead::Unconfirmed,
            Instant::now() + Duration::from_millis(1),
        );
        assert_eq!(refresh(&rig), [withheld(), withheld()], "indeterminate");
        // The admission's interval expires.
        let rig = confirmed_driver_mode().await;
        rig.source.driver_mode.age(INTERVAL);
        assert_eq!(refresh(&rig), [withheld(), withheld()], "expired");
    }

    /// The Driver mode and the pair that follows it come from one sample, so
    /// an admission lost at any authorization of the projection withdraws both.
    #[tokio::test]
    async fn an_admission_lost_within_a_projection_never_splits_the_mode_from_the_pair() {
        let rig = confirmed_driver_mode().await;
        let latest = rig.publisher.borrow().active.clone();
        let mut seen = Vec::new();
        for admits in 0.. {
            rig.custody.admits.store(admits, Ordering::Release);
            let status = rig.source.project_device(latest.clone());
            let left = rig.custody.admits.load(Ordering::Acquire);
            let status = serde_json::to_value(status).unwrap();
            let active = status["keyboardDriverModeActive"] == true;
            let expected = if active { published() } else { withheld() };
            assert_eq!(pair(&status), expected, "{admits}");
            seen.push((status["deviceVerified"] == true, active));
            if left > 0 {
                break;
            }
        }
        // One of them refused the mode of a laptop still verified.
        assert!(seen.contains(&(true, false)), "{seen:?}");
        assert_eq!(seen.last(), Some(&(true, true)));
    }

    /// The recorded status carries every capability of the feature set the
    /// recording is for: rust.yml's `$specialKeysWide` without the Dynamic
    /// Lighting advisory, whose status field the recording lacks. The lane
    /// over `$specialKeysRecorded` runs it.
    #[cfg(all(
        feature = "service-lighting-restore-v1",
        feature = "service-fan-stop-v1",
        feature = "service-brightness-hid-usage-v1",
        feature = "service-hyperboost-v1",
        feature = "service-gpu-clock-tuning-v1",
        feature = "service-thermal-convergence-v1",
        feature = "service-fan-curve-v1",
        feature = "service-diagnostics-export-v1",
        not(feature = "service-dynamic-lighting-v1")
    ))]
    mod recorded_frames {
        use super::*;

        /// The firmware capture of a healthy RZ09-0581 whose only answer is its
        /// SKU: the record's `modelNumber`, which the Agents classify.
        struct Sku;
        impl firmware_versions::Capture for Sku {
            fn registry(&self, _: &str, name: &str) -> io::Result<firmware_versions::Value> {
                Ok(match name {
                    "SystemSKU" => firmware_versions::Value::Text("RZ09-0581EU".into()),
                    _ => firmware_versions::Value::Missing,
                })
            }
            fn video_adapters(&self) -> io::Result<Vec<Vec<firmware_versions::VideoInstance>>> {
                Ok(vec![])
            }
            fn thunderbolt_routers(&self) -> io::Result<Vec<firmware_versions::Router>> {
                Ok(vec![])
            }
            fn hid_paths(&self) -> io::Result<Vec<firmware_versions::HidPath>> {
                Ok(vec![])
            }
            fn hid_attributes(&self, _: &str) -> Option<firmware_versions::HidInterface> {
                None
            }
        }

        const FRAMES: &str = "special-key-native-subscription-frames.json";
        const REGENERATE: &str = "OPENBLADE_REGENERATE_NATIVE_SPECIAL_KEY_FRAMES";

        /// Records subscription refreshes as v95 status events for the managed
        /// Agent's admission test
        /// (`NativeSubscriptionFramesControlSpecialKeyInputAdmission`): after a
        /// Driver-mode read the refresh is verified, carries the record's model
        /// and the open capability, and the managed Agent admits a key; after a
        /// session notice the refresh stays verified but withholds the capability
        /// until the owner confirms the mode again, so it admits none; after the
        /// presence probe's third miss it is withdrawn too.
        #[tokio::test]
        async fn native_subscription_frames_match_the_recorded_managed_agent_input() {
            let rig = Rig::new().with_firmware(Arc::new(Sku));
            rig.reply(DRIVER);
            rig.observe().await.unwrap();
            let mut frames = Vec::new();
            let mut record = |name: &str, verified: bool, admitted: bool| {
                let status = rig.publisher.borrow().active.clone();
                let value = serde_json::to_value(&status).unwrap();
                assert_eq!(value["deviceVerified"], verified, "{name}");
                assert_eq!(pair(&value) == published(), admitted, "{name}");
                assert_eq!(
                    value["keyboardDriverModeActive"] == true,
                    admitted,
                    "{name}"
                );
                assert_eq!(value["firmware"]["modelNumber"], "RZ09-0581", "{name}");
                frames.push(serde_json::json!({
                    "name": name,
                    "frame": crate::service_status::recorded_status_event(&status),
                    "verified": verified,
                    "admitted": admitted,
                }));
            };
            // The capture runs on its own thread; each refresh publishes it once
            // it completed.
            for _ in 0..5_000 {
                rig.source.decorate(&rig.publisher, None).unwrap();
                if !rig.published()[0]["firmware"].is_null() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(pair(&rig.published()[0]), published());
            record("verified subscription after a Driver-mode read", true, true);
            rig.custody.lifecycle.fetch_add(1, Ordering::AcqRel);
            rig.source.decorate(&rig.publisher, None).unwrap();
            record("subscription after a session notice", true, false);
            for _ in 0..3 {
                rig.source.probed(false);
            }
            rig.source.decorate(&rig.publisher, None).unwrap();
            record(
                "subscription after three presence-probe misses",
                false,
                false,
            );

            let mut text = String::from("{\"frames\":[\n");
            text.push_str(
                &frames
                    .iter()
                    .map(|frame| serde_json::to_string(frame).unwrap())
                    .collect::<Vec<_>>()
                    .join(",\n"),
            );
            text.push_str("\n]}\n");
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data")
                .join(FRAMES);
            if std::env::var_os(REGENERATE).is_some() {
                std::fs::write(&path, &text).unwrap();
            }
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
}

/// The capability across the 15 s cadence and the publishers that copy the
/// latest status (`service-special-key-bindings-v1`).
#[cfg(feature = "service-special-key-bindings-v1")]
mod special_key_cadence {
    use super::*;
    use serde_json::json;

    fn pair(status: &Value) -> (Value, Value) {
        (
            status["capabilities"]["specialKeyBindingsAccess"].clone(),
            status["capabilities"]["writableSpecialKeySlots"].clone(),
        )
    }

    fn queries(rig: &Rig) -> usize {
        rig.io
            .sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(class, id, _)| (*class, *id) == (0x00, 0x84))
            .count()
    }

    /// The lead is the margin before expiry at which a job requeries: not
    /// earlier, and strictly before the result lapses, with margin over the
    /// 2 s status refresh and the 500 ms origin tick that runs the owner step.
    #[test]
    fn the_requery_lead_leaves_margin_over_the_refresh_and_the_tick() {
        use super::super::REQUERY_LEAD;
        assert!(REQUERY_LEAD >= Duration::from_secs(3));
        assert!(REQUERY_LEAD < INTERVAL);
    }

    /// A steady Driver mode never publishes a withdrawal: each period a job
    /// requeries inside the lead, before the held result lapses, and a job
    /// before the lead sends no query.
    #[tokio::test]
    async fn a_steady_driver_mode_is_never_withdrawn_across_cadence_periods() {
        use super::super::REQUERY_LEAD;
        let rig = Rig::new();
        rig.reply(DRIVER);
        rig.observe().await.unwrap();
        let start = queries(&rig);
        assert!(!rig.source.driver_mode_requery_due());
        for period in 0..6 {
            // Before the lead: no requery, and the pair stands.
            rig.source
                .driver_mode
                .age(INTERVAL - REQUERY_LEAD - Duration::from_secs(1));
            assert!(!rig.source.driver_mode_requery_due(), "{period}");
            rig.source.decorate(&rig.publisher, None).unwrap();
            assert_eq!(pair(&rig.published()[0]), (json!(2), json!(31)), "{period}");
            assert_eq!(queries(&rig), start + period, "{period}");
            // Inside the lead, before the lapse: due, and still published.
            rig.source.driver_mode.age(Duration::from_secs(1));
            assert!(rig.source.driver_mode_requery_due(), "{period}");
            assert_eq!(rig.source.driver_mode_confirmed(), Some(true), "{period}");
            rig.source.decorate(&rig.publisher, None).unwrap();
            assert_eq!(pair(&rig.published()[0]), (json!(2), json!(31)), "{period}");
            // The job requeries and publishes the pair again.
            let reply = rig.observe().await.unwrap();
            assert_eq!(pair(&reply), (json!(2), json!(31)), "{period}");
            assert_eq!(queries(&rig), start + period + 1, "{period}");
        }
    }

    /// A publisher that copies the latest status after the confirmation
    /// lapsed (a Fan Stop or fan-curve message) carries no stale pair.
    #[tokio::test]
    async fn a_copy_of_the_latest_status_after_the_lapse_carries_no_stale_pair() {
        let rig = Rig::new();
        rig.reply(DRIVER);
        rig.observe().await.unwrap();
        let latest = rig.publisher.borrow().active.clone();
        let live = rig
            .source
            .project_device(rig.source.project_public(latest.clone()));
        assert_eq!(
            pair(&serde_json::to_value(&live).unwrap()),
            (json!(2), json!(31))
        );
        rig.source.driver_mode.age(INTERVAL);
        let copied = rig.source.project_device(rig.source.project_public(latest));
        assert_eq!(
            pair(&serde_json::to_value(&copied).unwrap()),
            (Value::Null, json!(0))
        );
    }
}
