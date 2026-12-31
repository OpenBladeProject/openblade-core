//! The Service's own battery and laptop-control readings
//! (`mailbox_read::control_readings`) through the installed source: a freshly
//! started Service publishes them before any request, a reading settles no
//! pending write, and a battery value another program changed is reported.
use super::one_shot::RECORD;
#[cfg(all(
    feature = "service-profile-triggers-v1",
    feature = "service-temporary-charge-v1"
))]
use super::tfc_release::{immediate_battery_view, source_battery};
use super::*;
use crate::discovery::performance::mutation_fixture::OneShotFault;
use crate::installed::readiness::mailbox_read::control_readings::{BATTERY_WINDOW, INTERVAL};

const OBSERVE: &str = "eeeeeeee-bbbb-cccc-3333-000000000001";

/// Protection on at 65 percent, full charge on, startup animation off, media
/// keys first and gaming mode on, on a port that answers the getters.
fn answering(rig: &Rig) {
    let mut s = rig.port.state.lock().unwrap();
    s.control_readings = true;
    s.battery_raw = 0x80 | 65;
    s.temporary_raw = 4;
    s.one_shot = [1, 1, 1, 0];
}

/// The Service's start: its first metadata observation, the origin tick's own
/// read (`verify_device`), and the refresh a subscriber then receives. No
/// request is served.
async fn started(rig: &Rig) -> Value {
    refreshed(rig).await;
    let verify = rig.source.lock().await.verify_device().unwrap();
    rig.held(HeldClock::CatchUp, verify).await.unwrap();
    refreshed(rig).await
}
async fn refreshed(rig: &Rig) -> Value {
    let mut source = rig.source.lock().await;
    source.refresh_publications().await.unwrap();
    let publications = source.publications().unwrap();
    serde_json::to_value(&publications.borrow().active).unwrap()
}

/// An ObserveState `after` the last exchange.
async fn observed(rig: &Rig, after: Duration) -> Value {
    let reply = rig
        .held(
            HeldClock::CatchUp,
            Box::pin(async {
                tokio::time::advance(after).await;
                assert_eq!(rig.get().await["success"], true);
                rig.request(json!({"operation":"observeState","version":PROTOCOL_VERSION,"requestId":OBSERVE,"includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0})).await
            }),
        )
        .await;
    assert_eq!(reply["success"], true, "{reply}");
    reply["status"].clone()
}

fn battery(status: &Value) -> &Value {
    &status["confirmedState"]["battery"]
}
fn controls(status: &Value) -> [&Value; 3] {
    [
        "startupAnimationEnabled",
        "functionKeyPrimary",
        "gamingModeEnabled",
    ]
    .map(|member| &status[member])
}
fn reads_only(rig: &Rig) {
    let s = rig.port.state.lock().unwrap();
    assert_eq!(s.writes, 0);
    assert!(s.one_shot_sent.iter().all(|sent| !sent.3), "a setter");
}
fn full() -> Value {
    json!({"protectionEnabled": true, "chargeLimitPercent": 65, "temporaryFullCharge": true})
}

/// The six values are published by a Service that has served no request, and
/// were read with getters alone.
#[tokio::test]
async fn a_fresh_service_publishes_every_value_before_any_request() {
    let rig = Rig::new(MemoryFiles::default());
    answering(&rig);
    let status = started(&rig).await;
    assert_eq!(battery(&status), &full(), "{status}");
    assert_eq!(
        controls(&status),
        [&json!(false), &json!(1), &json!(true)],
        "{status}"
    );
    assert_eq!(status["writesBlocked"], true, "a refresh opens no writes");
    reads_only(&rig);
    // Nothing is owed to the steady state.
    assert!(rig.source.lock().await.verify_device().is_none());
    assert_eq!(rig.port.state.lock().unwrap().battery_reads, 1);
    // The first ObserveState reuses them, and one an interval later reads the
    // device again.
    rig.port.state.lock().unwrap().battery_raw = 0x80 | 70;
    assert_eq!(battery(&observed(&rig, Duration::ZERO).await), &full());
    let later = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&later)["chargeLimitPercent"], 70, "{later}");
    reads_only(&rig);
    rig.stop().await;
}

/// A getter that gave no value leaves its member unknown, as managed's null.
/// The battery needs both of its getters: either one unknown drops it, also
/// while the policy is read again and the temporary charge still backs off. A
/// control that was read before loses its reading.
#[tokio::test]
async fn a_getter_without_a_value_leaves_its_member_unknown() {
    let rig = Rig::new(MemoryFiles::default());
    answering(&rig);
    assert_eq!(battery(&started(&rig).await), &full());
    {
        let mut s = rig.port.state.lock().unwrap();
        s.battery_raw = 0x80 | 51;
        s.one_shot_query_status = Some(3);
    }
    let status = observed(&rig, INTERVAL).await;
    assert!(battery(&status).is_null(), "{status}");
    assert_eq!(controls(&status), [&Value::Null; 3], "{status}");
    assert!(!status["confirmedState"].is_null(), "{status}");
    {
        let mut s = rig.port.state.lock().unwrap();
        s.battery_raw = 0x80 | 65;
        s.temporary_fail_read = true;
        s.one_shot_query_status = None;
    }
    // Its second unanswered 07/8F in a row waits two intervals.
    for _ in 0..2 {
        let status = observed(&rig, INTERVAL).await;
        assert!(battery(&status).is_null(), "{status}");
        assert!(!status["confirmedState"].is_null(), "{status}");
    }
    let reads = {
        let mut s = rig.port.state.lock().unwrap();
        s.temporary_fail_read = false;
        (s.battery_reads, s.temporary_reads)
    };
    let status = observed(&rig, INTERVAL).await;
    {
        let s = rig.port.state.lock().unwrap();
        assert_eq!((s.battery_reads, s.temporary_reads), (reads.0 + 1, reads.1));
    }
    assert!(battery(&status).is_null(), "{status}");
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status), &full());
    assert_eq!(controls(&status), [&json!(false), &json!(1), &json!(true)]);
    reads_only(&rig);
    rig.stop().await;
}

/// The battery is retired with the confirmed state it stands beside, and a
/// reading is not published past its own window.
#[tokio::test]
async fn the_battery_is_retired_with_the_confirmed_state() {
    let rig = Rig::new(MemoryFiles::default());
    answering(&rig);
    started(&rig).await;
    rig.held(HeldClock::CatchUp, async {
        tokio::time::advance(Duration::from_secs(6)).await;
    })
    .await;
    let status = refreshed(&rig).await;
    assert!(status["confirmedState"].is_null(), "{status}");
    // The window ends a reading that a job no longer renews.
    rig.port.state.lock().unwrap().control_readings = false;
    let status = observed(&rig, Duration::ZERO).await;
    assert_eq!(battery(&status), &full(), "{status}");
    let status = observed(&rig, BATTERY_WINDOW).await;
    assert!(!status["confirmedState"].is_null(), "{status}");
    assert!(battery(&status).is_null(), "{status}");
    rig.stop().await;
}

/// A reading that shows what an unresolved battery setter asked for settles
/// nothing: the row stays pending, and the next request is still refused.
#[tokio::test]
async fn a_reading_does_not_settle_a_pending_battery_write() {
    let rig = Rig::new(MemoryFiles::default());
    rig.port.state.lock().unwrap().control_readings = true;
    started(&rig).await;
    rig.port
        .state
        .lock()
        .unwrap()
        .battery_replies
        .extend([0xd0, 0xc1]);
    let request = |n| battery_request(n, "setBatteryPolicy", json!({"chargeLimitPercent":70}));
    assert_eq!(rig.request(request(601)).await["result"]["status"], 2);
    assert!(rig.storage.pending());
    let row = rig.files.read("thermal-mutation.journal").unwrap();
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status)["chargeLimitPercent"], 70, "{status}");
    // The setter landed: its value is OpenBlade's own, not an external change.
    assert_eq!(status["externalChanges"], json!([]), "{status}");
    assert!(rig.storage.pending());
    assert_eq!(rig.files.read("thermal-mutation.journal").unwrap(), row);
    assert_eq!(rig.request(request(602)).await["result"]["status"], 2);
    assert_eq!(rig.port.state.lock().unwrap().writes, 1);
    rig.stop().await;
}

/// A wanted full charge whose cancel was left unresolved keeps its intent
/// under a reading that shows it ended: that row's reconciliation decides.
#[cfg(feature = "service-temporary-charge-v1")]
#[tokio::test]
async fn a_reading_does_not_settle_a_pending_full_charge_cancel() {
    let rig = Rig::new(MemoryFiles::default());
    rig.port.state.lock().unwrap().control_readings = true;
    started(&rig).await;
    let on = battery_request(603, "setFullChargeOverride", json!(true));
    assert_eq!(rig.request(on).await["result"]["status"], 1);
    rig.port.state.lock().unwrap().fail_write = Some(2);
    let off = battery_request(604, "setFullChargeOverride", json!(false));
    assert_eq!(rig.request(off).await["result"]["status"], 2);
    assert!(rig.storage.pending() && rig.storage.temporary_desired());
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status)["temporaryFullCharge"], false, "{status}");
    assert_eq!(status["externalChanges"], json!([]), "{status}");
    assert!(rig.storage.pending() && rig.storage.temporary_desired());
    rig.stop().await;
}

/// A device the presence probe withdrew has no laptop-control values, and the read that
/// verifies it again reads them all, before their interval ends.
#[tokio::test]
async fn a_withdrawn_device_has_no_values_until_it_is_read_again() {
    let rig = Rig::new(MemoryFiles::default());
    answering(&rig);
    started(&rig).await;
    // One miss withdraws nothing.
    rig.reader.probed(false);
    let status = refreshed(&rig).await;
    assert_eq!(controls(&status), [&json!(false), &json!(1), &json!(true)]);
    for _ in 0..3 {
        rig.reader.probed(false);
    }
    let status = refreshed(&rig).await;
    assert_eq!(status["deviceVerified"], false, "{status}");
    assert_eq!(controls(&status), [&Value::Null; 3]);
    {
        let mut s = rig.port.state.lock().unwrap();
        s.battery_raw = 0x80 | 70;
        s.one_shot = [0, 1, 0, 0];
    }
    let status = observed(&rig, Duration::ZERO).await;
    assert_eq!(status["deviceVerified"], true, "{status}");
    assert_eq!(battery(&status)["chargeLimitPercent"], 70);
    assert_eq!(controls(&status), [&json!(true), &json!(1), &json!(false)]);
    rig.stop().await;
}

/// A write's own reading verifies a withdrawn device again without its
/// laptop controls: the values read before stay gone until they are read.
#[tokio::test]
async fn a_write_after_a_withdrawal_brings_no_old_value_back() {
    let rig = Rig::new(MemoryFiles::default());
    answering(&rig);
    started(&rig).await;
    for _ in 0..3 {
        rig.reader.probed(false);
    }
    // No job reads them until the write is done.
    rig.port.state.lock().unwrap().control_readings = false;
    let reply = rig.set(8, value(1, 1)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let status = rig.get().await["status"].clone();
    assert_eq!(status["deviceVerified"], true, "{status}");
    assert_eq!(controls(&status), [&Value::Null; 3], "{status}");
    rig.port.state.lock().unwrap().control_readings = true;
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(controls(&status), [&json!(false), &json!(1), &json!(true)]);
    rig.stop().await;
}

/// The laptop-control record keeps its pause under a reading of the control
/// it names: only its own reconciliation settles it.
#[tokio::test]
async fn a_reading_does_not_settle_a_pending_laptop_control() {
    let rig = Rig::new(MemoryFiles::default());
    rig.port.state.lock().unwrap().control_readings = true;
    started(&rig).await;
    rig.port.state.lock().unwrap().one_shot_fault = Some(OneShotFault::Ignore);
    let request = json!({
        "operation": "applyOneShotLaptopControl", "version": PROTOCOL_VERSION,
        "requestId": "aaaaaaaa-bbbb-cccc-3333-000000000001",
        "value": {"control": 2, "enabled": true, "functionKeyMode": null},
    });
    rig.port.state.lock().unwrap().one_shot_query_timeout = true;
    assert_eq!(rig.request(request).await["result"]["status"], 3);
    let record = rig.files.read(RECORD).unwrap().unwrap();
    // The Service's own read under a new admission, outside any ObserveState,
    // which would reconcile the record.
    // WTS_REMOTE_CONNECT ends the read admission without low power.
    rig.custody.lifecycle.ingress(14, 3);
    let status = started(&rig).await;
    assert_eq!(controls(&status)[2], &json!(false), "{status}");
    assert_eq!(rig.files.read(RECORD).unwrap().unwrap(), record);
    assert_eq!(
        rig.reader.one_shot_control_pause().as_deref(),
        Some(super::one_shot::PAUSED)
    );
    rig.stop().await;
}

/// A battery value another program changed is an external change; OpenBlade's
/// own is not, and confirming one clears it.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn a_battery_change_outside_openblade_is_an_external_change() {
    let rig = Rig::new(MemoryFiles::default());
    rig.port.state.lock().unwrap().control_readings = true;
    assert_eq!(started(&rig).await["externalChanges"], json!([]));
    let own = battery_request(611, "setBatteryPolicy", json!({"chargeLimitPercent":70}));
    assert_eq!(rig.request(own).await["result"]["status"], 1);
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status)["chargeLimitPercent"], 70, "{status}");
    assert_eq!(status["externalChanges"], json!([]), "{status}");
    rig.port.state.lock().unwrap().battery_raw = 0x50;
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status)["protectionEnabled"], false, "{status}");
    assert_eq!(status["externalChanges"], json!([2]), "{status}");
    // Reported until OpenBlade confirms its own value again.
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(status["externalChanges"], json!([2]), "{status}");

    #[cfg(feature = "service-thermal-convergence-v1")]
    {
        reapply_writes_the_saved_battery_policy(&rig).await;
        rig.port.state.lock().unwrap().battery_raw = 0x50;
        let status = observed(&rig, INTERVAL).await;
        assert_eq!(status["externalChanges"], json!([2]), "{status}");
    }
    let own = battery_request(612, "setBatteryPolicy", json!({"chargeLimitPercent":65}));
    assert_eq!(rig.request(own).await["result"]["status"], 1);
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(status["externalChanges"], json!([]), "{status}");
    rig.stop().await;
}

/// An unknown battery is compared with nothing: the policy another program
/// changed is reported once both getters answer, as managed's tracker observes
/// a known battery only.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn an_unknown_battery_is_no_external_change() {
    let rig = Rig::new(MemoryFiles::default());
    answering(&rig);
    started(&rig).await;
    {
        let mut s = rig.port.state.lock().unwrap();
        s.battery_raw = 0x80 | 70;
        s.temporary_fail_read = true;
    }
    let status = observed(&rig, INTERVAL).await;
    assert!(battery(&status).is_null(), "{status}");
    assert_eq!(status["externalChanges"], json!([]), "{status}");
    rig.port.state.lock().unwrap().temporary_fail_read = false;
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status)["chargeLimitPercent"], 70, "{status}");
    assert_eq!(status["externalChanges"], json!([2]), "{status}");
    rig.stop().await;
}

/// A full charge OpenBlade wanted that firmware ended is no external change
/// and ends the intent for it; one another program turned on is reported.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn a_finished_full_charge_ends_its_intent_and_is_not_external() {
    let rig = Rig::new(MemoryFiles::default());
    rig.port.state.lock().unwrap().control_readings = true;
    started(&rig).await;
    let on = battery_request(621, "setFullChargeOverride", json!(true));
    assert_eq!(rig.request(on).await["result"]["status"], 1);
    assert!(rig.storage.temporary_desired());
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status)["temporaryFullCharge"], true, "{status}");
    assert_eq!(status["externalChanges"], json!([]), "{status}");
    rig.port.state.lock().unwrap().temporary_raw = 0;
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status)["temporaryFullCharge"], false, "{status}");
    assert!(!rig.storage.temporary_desired(), "{status}");
    assert_eq!(status["externalChanges"], json!([]), "{status}");
    rig.port.state.lock().unwrap().temporary_raw = 4;
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(status["externalChanges"], json!([2]), "{status}");
    rig.stop().await;
}

/// The periodic reading and the look at an interrupted limit change judge it
/// alike, whichever comes first: the new and the earlier limit are no change
/// outside OpenBlade and close the row, another one is and keeps it open. The
/// reading alone settles no row, and neither sends a setter.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn an_interrupted_limit_is_judged_alike_by_the_reading_and_the_look() {
    for (limit, external) in [(70, json!([])), (65, json!([])), (60, json!([2]))] {
        for looks_first in [true, false] {
            let rig = Rig::new(MemoryFiles::default());
            answering(&rig);
            rig.port.state.lock().unwrap().temporary_raw = 0;
            started(&rig).await;
            rig.port.state.lock().unwrap().battery_bad_ack = true;
            let change = battery_request(671, "setBatteryPolicy", json!({"chargeLimitPercent":70}));
            assert_eq!(rig.request(change).await["result"]["status"], 2);
            {
                let mut s = rig.port.state.lock().unwrap();
                (s.battery_bad_ack, s.battery_raw) = (false, 0x80 | limit);
            }
            let written = rig.port.state.lock().unwrap().writes;
            if !looks_first {
                let status = observed(&rig, INTERVAL).await;
                assert_eq!(status["externalChanges"], external, "{limit}");
                assert!(rig.storage.pending(), "{limit}");
            }
            let read_at = rig.runtime.battery_clock_for_tests();
            let [policy, temporary] = read_at();
            // The earlier limit counts for a look once the laptop cannot
            // report it over a setter that landed.
            let window = std::time::Duration::from_millis(2250);
            rig.runtime.age_row_look(window);
            fan_settlement::look(&rig).await;
            assert_eq!(rig.storage.pending(), limit == 60, "{limit}");
            // What the look read counts as a reading of the limit alone.
            assert_ne!(read_at()[0], policy, "{limit}");
            assert_eq!(read_at()[1], temporary, "{limit}");
            let status = observed(&rig, INTERVAL).await;
            assert_eq!(battery(&status)["chargeLimitPercent"], limit);
            assert_eq!(status["externalChanges"], external, "{limit}");
            assert_eq!(rig.storage.pending(), limit == 60, "{limit}");
            assert_eq!(rig.port.state.lock().unwrap().writes, written);
            rig.stop().await;
        }
    }
}

/// The charge OpenBlade wanted ends while a write of another family is in
/// doubt: that row keeps the stored intent, but the end is still no change
/// outside OpenBlade, at this reading and every later one.
#[cfg(all(
    feature = "service-profile-triggers-v1",
    feature = "service-temporary-charge-v1"
))]
#[tokio::test]
async fn a_full_charge_that_ends_under_a_doubtful_write_is_not_external() {
    let rig = Rig::new(MemoryFiles::default());
    rig.port.state.lock().unwrap().control_readings = true;
    started(&rig).await;
    let on = battery_request(631, "setFullChargeOverride", json!(true));
    assert_eq!(rig.request(on).await["result"]["status"], 1);
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status)["temporaryFullCharge"], true, "{status}");
    {
        let mut s = rig.port.state.lock().unwrap();
        s.mismatch_after = Some(s.writes + 2);
    }
    assert_eq!(rig.set(7, value(1, 1)).await["result"]["status"], 2);
    assert!(rig.storage.pending());
    {
        let mut s = rig.port.state.lock().unwrap();
        s.mismatch_after = None;
        s.temporary_raw = 0;
    }
    for _ in 0..2 {
        let status = observed(&rig, INTERVAL).await;
        assert_eq!(battery(&status)["temporaryFullCharge"], false, "{status}");
        assert_eq!(status["externalChanges"], json!([]), "{status}");
        assert!(rig.storage.pending() && rig.storage.temporary_desired());
    }
    rig.stop().await;
}

/// A charge the Service's own reading finds off while its cancel waits: the
/// user who was told of the wait is no longer told so.
#[cfg(all(
    feature = "service-profile-triggers-v1",
    feature = "service-temporary-charge-v1"
))]
#[tokio::test]
async fn a_waiting_cancel_whose_charge_is_read_off_is_no_longer_announced() {
    const WAITS: &str = "OpenBlade will try again while the laptop stays on battery.";
    let rig = Rig::new(MemoryFiles::default());
    rig.port.state.lock().unwrap().control_readings = true;
    started(&rig).await;
    let on = battery_request(651, "setFullChargeOverride", json!(true));
    assert_eq!(rig.request(on).await["result"]["status"], 1);
    rig.custody.fresh_refuse.store(true, Ordering::Release);
    source_battery(&rig);
    origin_tick(&rig).await;
    rig.custody.fresh_refuse.store(false, Ordering::Release);
    let told = immediate_battery_view(&rig, Some(SID)).await;
    assert!(told["message"].as_str().unwrap().contains(WAITS), "{told}");
    rig.port.state.lock().unwrap().temporary_raw = 0;
    observed(&rig, INTERVAL).await;
    origin_tick(&rig).await;
    let told = immediate_battery_view(&rig, Some(SID)).await;
    assert!(!told["message"].as_str().unwrap().contains(WAITS), "{told}");
    assert!(!rig.runtime.temporary_owned_for_tests());
    rig.stop().await;
}

/// An automatic cancel that finds the charge ended beside another setting in
/// the same byte, here local dimming, writes and confirms nothing. The end it
/// read is still no change outside OpenBlade.
#[cfg(all(
    feature = "service-profile-triggers-v1",
    feature = "service-temporary-charge-v1"
))]
#[tokio::test]
async fn a_charge_an_automatic_cancel_finds_ended_is_not_external() {
    let rig = Rig::new(MemoryFiles::default());
    rig.port.state.lock().unwrap().control_readings = true;
    started(&rig).await;
    let on = battery_request(641, "setFullChargeOverride", json!(true));
    assert_eq!(rig.request(on).await["result"]["status"], 1);
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status)["temporaryFullCharge"], true, "{status}");
    let reads = {
        let mut s = rig.port.state.lock().unwrap();
        s.temporary_raw = 8;
        s.actual = 0;
        s.temporary_reads
    };
    unplugged(&rig).await;
    {
        let s = rig.port.state.lock().unwrap();
        assert_eq!((s.temporary_reads, s.writes), (reads + 1, 1));
    }
    assert!(!rig.storage.temporary_desired());
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status)["temporaryFullCharge"], false, "{status}");
    assert_eq!(status["externalChanges"], json!([]), "{status}");
    rig.stop().await;
}

/// A reading that finds the charge ended leaves nothing for the next unplug to
/// cancel.
#[cfg(feature = "service-temporary-charge-v1")]
#[tokio::test]
async fn a_charge_read_ended_needs_no_automatic_cancel() {
    let rig = Rig::new(MemoryFiles::default());
    rig.port.state.lock().unwrap().control_readings = true;
    started(&rig).await;
    let on = battery_request(651, "setFullChargeOverride", json!(true));
    assert_eq!(rig.request(on).await["result"]["status"], 1);
    rig.port.state.lock().unwrap().temporary_raw = 0;
    let status = observed(&rig, INTERVAL).await;
    assert_eq!(battery(&status)["temporaryFullCharge"], false, "{status}");
    let reads = rig.port.state.lock().unwrap().temporary_reads;
    rig.port.state.lock().unwrap().actual = 0;
    unplugged(&rig).await;
    {
        let s = rig.port.state.lock().unwrap();
        assert_eq!((s.temporary_reads, s.writes), (reads, 1));
    }
    rig.stop().await;
}

/// Windows reports battery after a power notice, and the Service runs its
/// automatic cancel for it.
#[cfg(feature = "service-temporary-charge-v1")]
async fn unplugged(rig: &Rig) {
    rig.metadata.store(1, Ordering::Release);
    rig.custody.lifecycle.ingress(
        windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT,
        10,
    );
    let mut source = rig.source.lock().await;
    source.process_power_source().await.unwrap();
}

/// The message keeps the battery as long as the status shows it, past the
/// state's own five seconds.
#[tokio::test]
async fn the_message_and_the_battery_end_together() {
    let rig = Rig::new(MemoryFiles::default());
    answering(&rig);
    rig.port.state.lock().unwrap().temporary_raw = 0;
    started(&rig).await;
    let own = battery_request(661, "setBatteryPolicy", json!({"chargeLimitPercent":70}));
    assert_eq!(rig.request(own).await["result"]["status"], 1);
    for (after, shown) in [(Duration::from_secs(6), true), (BATTERY_WINDOW, false)] {
        rig.port.state.lock().unwrap().control_readings = false;
        let status = observed(&rig, after).await;
        assert_eq!(!battery(&status).is_null(), shown, "{status}");
        let message = status["message"].as_str().unwrap();
        assert_eq!(message.contains("policy retained"), shown, "{message}");
    }
    rig.stop().await;
}

/// Reapply writes the saved battery policy alone and clears the change. Under
/// a temporary full charge OpenBlade did not start it writes nothing and names
/// the battery as still changed.
#[cfg(feature = "service-thermal-convergence-v1")]
async fn reapply_writes_the_saved_battery_policy(rig: &Rig) {
    let reapply = |n: u8| json!({"operation":"reapplyChangedSettings","version":PROTOCOL_VERSION,"requestId":format!("ffffffff-bbbb-cccc-3333-{n:012}")});
    let writes = || {
        let s = rig.port.state.lock().unwrap();
        (s.battery_raw, s.writes)
    };
    let (kept, before) = writes();
    rig.port.state.lock().unwrap().temporary_raw = 4;
    let reply = rig.request(reapply(1)).await;
    let message = reply["result"]["message"].as_str().unwrap();
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert!(
        message.contains("Still changed: Battery. Temporary full charge is active"),
        "{reply}"
    );
    assert_eq!(writes(), (kept, before));
    assert_eq!(rig.get().await["status"]["externalChanges"], json!([2]));
    rig.port.state.lock().unwrap().temporary_raw = 0;
    let reply = rig.request(reapply(2)).await;
    assert_eq!(
        reply["result"],
        json!({"status":1,"message":"OpenBlade reapplied Battery from the current settings."})
    );
    assert_eq!(writes(), (0x80 | 70, before + 1));
    assert_eq!(rig.get().await["status"]["externalChanges"], json!([]));
}

/// The recorded status carries every capability of the feature set the other
/// recorded subscription frames are for (`driver_mode_tests`).
#[cfg(all(
    feature = "service-special-key-bindings-v1",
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

    const FRAMES: &str = "control-reading-native-frames.json";
    const REGENERATE: &str = "OPENBLADE_REGENERATE_NATIVE_CONTROL_READING_FRAMES";

    /// Records what the Tray receives from a Service that has served no
    /// request that changes a setting, as status events for its admission
    /// test (`NativeControlReadingFramesEnableTheBatteryAndLaptopControls`):
    /// the subscription after start and the first observation's reply.
    #[tokio::test]
    async fn native_control_reading_frames_match_the_recorded_tray_input() {
        let rig = Rig::new(MemoryFiles::default());
        answering(&rig);
        rig.port.state.lock().unwrap().temporary_raw = 0;
        started(&rig).await;
        let subscription = {
            let publications = rig.source.lock().await.publications().unwrap();
            publications.borrow().active.clone()
        };
        let reply = rig.observe(Duration::from_secs(3)).await.unwrap().unwrap();
        reads_only(&rig);
        let frames = [
            ("subscription after start", subscription),
            ("first observation", reply),
        ]
        .map(|(name, status)| {
            serde_json::to_string(&json!({
                "name": name,
                "frame": crate::service_status::recorded_status_event(&status),
            }))
            .unwrap()
        });
        let text = format!("{{\"frames\":[\n{}\n]}}\n", frames.join(",\n"));
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(FRAMES);
        if std::env::var_os(REGENERATE).is_some() {
            std::fs::write(&path, &text).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        rig.stop().await;
    }
}
