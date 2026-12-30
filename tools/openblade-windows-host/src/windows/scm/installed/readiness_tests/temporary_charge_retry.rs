//! An automatic cancel of a temporary full charge that sent no setter is
//! tried again (`cancel_retry`), whether nothing was sent or a request was.
use super::tfc_release::{
    assert_canceled_once, immediate_battery_view, policy_and_enable, requests, scoped_rig,
    scoped_rig_with, source_battery, writes,
};
use super::*;

const WAITING: &str = "OpenBlade tries again while the laptop runs on battery.";
const GIVEN_UP: &str = "OpenBlade will not try again.";

/// Every cancel names the enable it ends. That is what tells it from the
/// user's own off, whose room the journal reserves differently.
fn assert_names_its_enable(r: &Rig) {
    let rows = fan_rows(r);
    let cancel = rows.last().unwrap();
    let enable = rows
        .iter()
        .find(|row| row["tfc"]["desired"]["temporary"] == true)
        .unwrap();
    assert_eq!(cancel["tfc"]["origin"]["request"], enable["request"]);
}
async fn message(r: &Rig) -> String {
    immediate_battery_view(r, Some(SID)).await["message"]
        .as_str()
        .unwrap()
        .into()
}
/// Unplugs beside a competing controller: the cancel is refused before
/// anything is sent.
async fn refused_unplug(r: &Rig) {
    r.custody.fresh_refuse.store(true, Ordering::Release);
    source_battery(r);
    origin_tick(r).await;
}
/// One tick once the pause of the waiting cancel is over.
async fn paced_tick(r: &Rig) {
    r.runtime.end_cancel_pace_for_tests();
    origin_tick(r).await;
}
fn plug_in(r: &Rig) {
    r.port.state.lock().unwrap().actual = 15;
    r.metadata.store(0, Ordering::Release);
    notice(r, 10);
}
fn notice(r: &Rig, event: u32) {
    r.custody.lifecycle.ingress(
        windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT,
        event,
    );
}
/// The adapter reading that Battery evidence meets before the laptop catches
/// up: still external, or no class at all.
const LAGGING: [u8; 2] = [15, 255];
fn lag(r: &Rig, adapter: u8) {
    let mut port = r.port.state.lock().unwrap();
    port.actual = adapter;
    port.windows_on_battery = Some(Some(true));
}

#[tokio::test]
async fn a_cancel_refused_before_anything_was_sent_is_written_once_admitted() {
    let r = scoped_rig();
    policy_and_enable(&r, 1000).await;
    let (before, sent) = (writes(&r), requests(&r));
    let reserved = r.storage.temporary_capacity_for_tests();
    refused_unplug(&r).await;
    assert_eq!(requests(&r), sent, "a refused cancel reads no firmware");
    let text = message(&r).await;
    assert!(
        !text.contains("journal release"),
        "nothing is released: {text}"
    );
    assert!(!r.storage.temporary_desired(), "battery ends the wish");
    assert!(r.runtime.temporary_owned_for_tests());
    assert_eq!(r.storage.temporary_capacity_for_tests(), reserved);
    // The controller closed; the next power change finds the cancel owed.
    r.custody.fresh_refuse.store(false, Ordering::Release);
    source_battery(&r);
    assert_canceled_once(&r, before).await;
    assert_names_its_enable(&r);
    // Its reserved IDs were never sent, so it bears them.
    let cancel = fan_rows(&r).last().unwrap().clone();
    assert!(cancel["tfc"]["superseded_ids"].is_null(), "{cancel}");
    assert!(!r.runtime.temporary_owned_for_tests());
    assert_eq!(r.storage.temporary_capacity_for_tests(), (0, None));
    r.stop().await;
}
#[tokio::test]
async fn a_cancel_refused_at_its_first_power_reading_is_written_once_the_adapter_catches_up() {
    for adapter in LAGGING {
        let r = scoped_rig();
        policy_and_enable(&r, 1002).await;
        let (before, sent) = (writes(&r), requests(&r));
        source_battery(&r);
        lag(&r, adapter);
        origin_tick(&r).await;
        assert!(requests(&r) > sent, "{adapter}: the adapter was read");
        assert_eq!(writes(&r), before, "{adapter}");
        assert!(!r.storage.temporary_desired(), "{adapter}");
        assert!(r.runtime.temporary_owned_for_tests(), "{adapter}");
        source_battery(&r);
        assert_canceled_once(&r, before).await;
        let cancel = fan_rows(&r).last().unwrap().clone();
        assert!(cancel["tfc"]["superseded_ids"].is_array(), "{cancel}");
        r.stop().await;
    }
}
#[tokio::test]
async fn a_waiting_cancel_is_repeated_at_its_pace_and_warns_once() {
    let r = scoped_rig();
    policy_and_enable(&r, 1004).await;
    let before = writes(&r);
    refused_unplug(&r).await;
    let sent = requests(&r);
    let view = immediate_battery_view(&r, Some(SID)).await;
    let text = view["message"].as_str().unwrap();
    assert!(text.contains(WAITING), "{view}");
    assert!(
        text.contains("Close other laptop control apps")
            && text.contains("turn off temporary full charge yourself"),
        "it says what the user can do: {view}"
    );
    assert_eq!(view["fullChargeOverride"], false);
    let publications = r.source.lock().await.publications().unwrap();
    let published = publications.borrow().active.revision();
    for _ in 0..4 {
        paced_tick(&r).await;
    }
    assert_eq!(requests(&r), sent, "a refused repeat reads no firmware");
    assert_eq!(
        publications.borrow().active.revision(),
        published,
        "the warning is already out"
    );
    // The controller closed at an unmoved epoch: the pause still holds.
    r.custody.fresh_refuse.store(false, Ordering::Release);
    for _ in 0..3 {
        origin_tick(&r).await;
    }
    assert_eq!(requests(&r), sent, "its pause is not over");
    paced_tick(&r).await;
    assert_canceled_once(&r, before).await;
    assert!(!message(&r).await.contains(WAITING));
    r.stop().await;
}
#[tokio::test]
async fn a_waiting_cancel_needs_battery_evidence() {
    let r = scoped_rig();
    policy_and_enable(&r, 1006).await;
    let before = writes(&r);
    refused_unplug(&r).await;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    plug_in(&r);
    let sent = requests(&r);
    for _ in 0..3 {
        paced_tick(&r).await;
    }
    assert_eq!(
        requests(&r),
        sent,
        "no cancel is attempted on external power"
    );
    // Nor is Windows asked again: only another notice can bring the evidence.
    r.runtime.end_cancel_pace_for_tests();
    let mailbox = MailboxSource::Reader(r.reader.clone());
    let epoch = r.custody.lifecycle.active().unwrap();
    assert!(!r.runtime.temporary_event_needed(&mailbox, epoch).unwrap());
    assert!(r.runtime.temporary_owned_for_tests());
    assert!(message(&r).await.contains(WAITING));
    source_battery(&r);
    assert_canceled_once(&r, before).await;
    r.stop().await;
}
#[tokio::test]
async fn a_charge_turned_on_again_is_not_canceled_by_the_old_wait() {
    let r = scoped_rig();
    policy_and_enable(&r, 1008).await;
    let before = writes(&r);
    refused_unplug(&r).await;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    plug_in(&r);
    let on = battery_request(1010, "setFullChargeOverride", json!(true));
    assert_eq!(r.request(on).await["result"]["status"], 1);
    let again = fan_rows(&r).last().unwrap().clone();
    for _ in 0..3 {
        paced_tick(&r).await;
    }
    assert_eq!(writes(&r), before, "the byte was still set");
    assert_eq!(r.port.state.lock().unwrap().temporary_raw, 4);
    assert!(r.storage.temporary_desired());
    assert!(!message(&r).await.contains(WAITING));
    // The next unplug ends the new charge, by the new enable's own IDs.
    source_battery(&r);
    assert_canceled_once(&r, before).await;
    let cancel = fan_rows(&r).last().unwrap().clone();
    assert_eq!(cancel["tfc"]["origin"]["request"], again["request"]);
    assert_eq!(cancel["tfc"]["ids"], again["tfc"]["cancel_ids"]);
    r.stop().await;
}
#[tokio::test]
async fn turning_the_charge_off_ends_the_wait_on_either_power_source() {
    for external in [false, true] {
        let r = scoped_rig();
        policy_and_enable(&r, 1012).await;
        let before = writes(&r);
        refused_unplug(&r).await;
        r.custody.fresh_refuse.store(false, Ordering::Release);
        if external {
            plug_in(&r);
            origin_tick(&r).await;
        }
        let off = battery_request(1014, "setFullChargeOverride", json!(false));
        assert_eq!(r.request(off).await["result"]["status"], 1, "{external}");
        let sent = requests(&r);
        assert!(!r.runtime.temporary_owned_for_tests(), "{external}");
        assert_eq!(r.storage.temporary_capacity_for_tests(), (0, None));
        source_battery(&r);
        for _ in 0..3 {
            paced_tick(&r).await;
        }
        assert_eq!(requests(&r), sent, "{external}: nothing is left to cancel");
        assert_eq!(writes(&r) - before, 1, "{external}");
        assert!(!message(&r).await.contains(WAITING), "{external}");
        r.stop().await;
    }
}
#[tokio::test]
async fn a_charge_read_off_ends_the_wait_and_its_warning() {
    // A policy request reads the byte, which the laptop has cleared.
    let r = scoped_rig();
    policy_and_enable(&r, 1016).await;
    refused_unplug(&r).await;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    r.port.state.lock().unwrap().temporary_raw = 0;
    let invalid = battery_request(1018, "setBatteryPolicy", json!({"chargeLimitPercent":72}));
    assert_ne!(r.request(invalid).await["result"]["status"], 1);
    let sent = requests(&r);
    for _ in 0..3 {
        paced_tick(&r).await;
    }
    assert_eq!(requests(&r), sent, "nothing is left to cancel");
    assert!(!r.runtime.temporary_owned_for_tests());
    assert_eq!(r.storage.temporary_capacity_for_tests(), (0, None));
    let text = message(&r).await;
    assert!(text.contains("Temporary full charge is off"), "{text}");
    assert!(!text.contains(WAITING), "{text}");
    r.stop().await;
}
#[tokio::test]
async fn a_suspend_holds_the_waiting_cancel_until_the_resume() {
    let r = scoped_rig();
    policy_and_enable(&r, 1020).await;
    let before = writes(&r);
    refused_unplug(&r).await;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    notice(&r, openblade_domain::power_setting::PBT_APMSUSPEND);
    let sent = requests(&r);
    for _ in 0..3 {
        paced_tick(&r).await;
    }
    assert_eq!(requests(&r), sent, "low power");
    assert!(r.runtime.temporary_owned_for_tests());
    notice(&r, openblade_domain::power_setting::PBT_APMRESUMEAUTOMATIC);
    assert_canceled_once(&r, before).await;
    r.stop().await;
}
#[tokio::test]
async fn a_return_to_the_session_that_enabled_the_charge_writes_the_waiting_cancel() {
    let r = scoped_rig();
    policy_and_enable(&r, 1022).await;
    let (before, sent) = (writes(&r), requests(&r));
    r.custody.current_session.store(8, Ordering::Release);
    source_battery(&r);
    for _ in 0..3 {
        paced_tick(&r).await;
    }
    assert_eq!(requests(&r), sent, "another session holds the console");
    assert!(r.runtime.temporary_owned_for_tests());
    r.custody.current_session.store(7, Ordering::Release);
    paced_tick(&r).await;
    assert_canceled_once(&r, before).await;
    r.stop().await;
}
#[tokio::test]
async fn an_admitted_caller_of_another_session_ends_the_wait_without_a_cancel() {
    let caller = |session| Caller {
        pid: Some(43),
        session,
        control_session: Some(session),
        ..USER
    };
    let policy = |n| battery_request(n, "setBatteryPolicy", json!({"chargeLimitPercent":60}));
    let r = scoped_rig();
    policy_and_enable(&r, 1024).await;
    let before = writes(&r);
    r.custody.current_session.store(8, Ordering::Release);
    r.custody.authentication.store(2, Ordering::Release);
    // A charge its user still wants does not yield.
    r.request_as(policy(1025), caller(8), SID).await;
    assert!(r.runtime.temporary_owned_for_tests() && r.storage.temporary_desired());
    source_battery(&r);
    origin_tick(&r).await;
    // A caller that is not at the console is refused and ends nothing.
    r.request_as(policy(1026), caller(9), SID).await;
    assert!(r.runtime.temporary_owned_for_tests());
    // The console session is not refused behind the waiting cancel. Its own
    // read still finds the charge on.
    let response = r.request_as(policy(1027), caller(8), SID).await;
    let reason = response["result"]["message"].as_str().unwrap();
    assert!(
        reason.contains("Temporary full charge is active"),
        "{response}"
    );
    assert!(!r.runtime.temporary_owned_for_tests());
    assert_eq!(r.storage.temporary_capacity_for_tests(), (0, None));
    origin_tick(&r).await;
    let text = message(&r).await;
    assert!(text.contains(GIVEN_UP) && !text.contains(WAITING), "{text}");
    r.custody.current_session.store(7, Ordering::Release);
    r.custody.authentication.store(1, Ordering::Release);
    let sent = requests(&r);
    source_battery(&r);
    paced_tick(&r).await;
    assert_eq!(requests(&r), sent);
    assert_eq!(writes(&r), before);
    r.stop().await;
}
#[tokio::test]
async fn cancels_that_sent_are_given_up_after_their_bound() {
    for adapter in LAGGING {
        let r = scoped_rig();
        policy_and_enable(&r, 1028).await;
        let (before, sent) = (writes(&r), requests(&r));
        source_battery(&r);
        lag(&r, adapter);
        for attempt in 1..=5 {
            let already = requests(&r);
            paced_tick(&r).await;
            assert!(requests(&r) > already, "{adapter}: attempt {attempt}");
            assert_eq!(
                r.runtime.temporary_owned_for_tests(),
                attempt < 5,
                "{adapter}: attempt {attempt}"
            );
        }
        let ids: Vec<u8> = r.port.state.lock().unwrap().sent[sent..]
            .iter()
            .map(|s| s.3)
            .collect();
        let distinct: std::collections::HashSet<u8> = ids.iter().copied().collect();
        assert_eq!(distinct.len(), ids.len(), "{adapter}: no ID is sent twice");
        assert!(message(&r).await.contains(GIVEN_UP), "{adapter}");
        assert_eq!(r.storage.temporary_capacity_for_tests(), (0, None));
        let sent = requests(&r);
        for _ in 0..3 {
            source_battery(&r);
            paced_tick(&r).await;
        }
        assert_eq!(requests(&r), sent, "{adapter}: given up");
        assert_eq!(writes(&r), before, "{adapter}");
        // The user's own change is not held back.
        r.port.state.lock().unwrap().windows_on_battery = None;
        let off = battery_request(1030, "setFullChargeOverride", json!(false));
        assert_eq!(r.request(off).await["result"]["status"], 1, "{adapter}");
        r.stop().await;
    }
}
/// Refuses a cancel once its Prepared row is journaled, before its setter.
async fn refused_after_prepared(r: &Rig) {
    let (custody, reads) = (r.custody.clone(), AtomicUsize::new(0));
    r.port.state.lock().unwrap().battery_getter_hook = Some(Arc::new(move |command, _| {
        if command == 0x8f && reads.fetch_add(1, Ordering::AcqRel) == 1 {
            custody.fresh_refuse.store(true, Ordering::Release);
        }
    }));
    paced_tick(r).await;
    r.port.state.lock().unwrap().battery_getter_hook = None;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    assert_eq!(fan_rows(r).last().unwrap()["progress"], 6);
}
#[tokio::test]
async fn a_cancel_that_journaled_its_intent_is_repeated_once_in_the_same_epoch() {
    for recovers in [true, false] {
        let r = scoped_rig();
        policy_and_enable(&r, 1032).await;
        let before = writes(&r);
        source_battery(&r);
        refused_after_prepared(&r).await;
        assert!(r.runtime.temporary_owned_for_tests());
        assert!(message(&r).await.contains(WAITING));
        if recovers {
            paced_tick(&r).await;
            assert_canceled_once(&r, before).await;
            assert_names_its_enable(&r);
        } else {
            // The journal admits one repeat of a cancel by row.
            refused_after_prepared(&r).await;
            assert!(message(&r).await.contains(GIVEN_UP));
            let sent = requests(&r);
            source_battery(&r);
            paced_tick(&r).await;
            assert_eq!(requests(&r), sent);
            assert_eq!(writes(&r), before);
            assert!(!r.storage.pending());
        }
        r.stop().await;
    }
}
#[tokio::test]
async fn the_wish_ends_although_the_saved_settings_cannot_be_read() {
    let r = scoped_rig();
    policy_and_enable(&r, 1040).await;
    source_battery(&r);
    let (custody, files) = (r.custody.clone(), r.files.clone());
    r.port.state.lock().unwrap().battery_getter_hook = Some(Arc::new(move |_, _| {
        custody.fresh_refuse.store(true, Ordering::Release);
        files.put("profiles.json", json!("unreadable"));
    }));
    paced_tick(&r).await;
    assert!(r.storage.desired_battery(1).is_err());
    assert!(r.runtime.temporary_owned_for_tests());
    assert!(!r.storage.temporary_desired());
    r.stop().await;
}
#[tokio::test]
async fn a_doubt_of_another_setting_holds_the_waiting_cancel() {
    let r = scoped_rig();
    policy_and_enable(&r, 1036).await;
    refused_unplug(&r).await;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    {
        let mut port = r.port.state.lock().unwrap();
        port.mismatch_after = Some(port.writes + 2);
    }
    r.set(38, value(4, 1)).await;
    assert!(r.storage.pending());
    let sent = requests(&r);
    for _ in 0..3 {
        paced_tick(&r).await;
    }
    assert_eq!(requests(&r), sent);
    assert!(r.runtime.temporary_owned_for_tests());
    let reason = r.storage.pending_reason().unwrap();
    assert!(message(&r).await.contains(reason));
    r.stop().await;
}
#[tokio::test]
async fn an_uncertain_setter_of_a_repeat_is_never_replayed() {
    let r = scoped_rig();
    policy_and_enable(&r, 1034).await;
    let before = writes(&r);
    refused_unplug(&r).await;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    r.port.state.lock().unwrap().temporary_bad_ack = true;
    paced_tick(&r).await;
    r.port.state.lock().unwrap().temporary_bad_ack = false;
    assert_eq!(writes(&r) - before, 1);
    assert!(r.storage.pending());
    let sent = requests(&r);
    for _ in 0..3 {
        source_battery(&r);
        paced_tick(&r).await;
    }
    assert_eq!(requests(&r), sent);
    let reason = r.storage.pending_reason().unwrap();
    assert!(message(&r).await.contains(reason));
    r.stop().await;
}
#[tokio::test]
async fn a_stop_or_a_restart_leaves_the_charge_of_a_waiting_cancel_to_the_user() {
    let files = MemoryFiles::default();
    let r = scoped_rig_with(files.clone());
    policy_and_enable(&r, 1036).await;
    let before = writes(&r);
    refused_unplug(&r).await;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    r.stop().await;
    assert_eq!(writes(&r), before, "a stop writes no cancel");
    let next = Rig::restarted(files);
    next.port.state.lock().unwrap().temporary_raw = 4;
    next.get().await;
    source_battery(&next);
    for _ in 0..2 {
        origin_tick(&next).await;
    }
    assert_eq!(
        writes(&next),
        0,
        "the reserved IDs are no restart authority"
    );
    let off = battery_request(1038, "setFullChargeOverride", json!(false));
    assert_eq!(next.request(off).await["result"]["status"], 1);
    assert_eq!(next.port.state.lock().unwrap().temporary_raw, 0);
    next.stop().await;
}
