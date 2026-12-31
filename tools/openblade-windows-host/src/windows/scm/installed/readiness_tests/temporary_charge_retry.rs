//! An automatic cancel of a temporary full charge that sent no setter is
//! tried again (`cancel_retry`), whether nothing was sent or a request was.
use super::tfc_release::{
    assert_canceled_once, immediate_battery_view, policy_and_enable, requests, scoped_rig,
    scoped_rig_with, source_battery, writes,
};
use super::*;

const WAITING: &str = "OpenBlade will try again while the laptop stays on battery.";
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
pub(super) async fn refused_unplug(r: &Rig) {
    r.custody.fresh_refuse.store(true, Ordering::Release);
    source_battery(r);
    origin_tick(r).await;
}
/// One tick once the pause of the waiting cancel is over.
async fn paced_tick(r: &Rig) {
    r.runtime.end_cancel_pace_for_tests();
    origin_tick(r).await;
}
pub(super) fn plug_in(r: &Rig) {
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
        text.contains("turn off temporary full charge yourself"),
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
/// The advice to close other control apps comes only with one that was found.
#[tokio::test]
async fn a_waiting_cancel_names_a_controller_only_where_one_refused_it() {
    const ADVICE: &str = "Close other laptop control apps";
    let r = scoped_rig();
    policy_and_enable(&r, 1005).await;
    let before = writes(&r);
    r.custody.controller.store(true, Ordering::Release);
    source_battery(&r);
    origin_tick(&r).await;
    let text = message(&r).await;
    assert!(text.contains(WAITING) && text.contains(ADVICE), "{text}");
    r.custody.controller.store(false, Ordering::Release);
    r.custody.fresh_refuse.store(true, Ordering::Release);
    paced_tick(&r).await;
    let text = message(&r).await;
    assert!(text.contains(WAITING) && !text.contains(ADVICE), "{text}");
    r.custody.fresh_refuse.store(false, Ordering::Release);
    source_battery(&r);
    assert_canceled_once(&r, before).await;
    r.stop().await;
}
/// A cancel without journal space says so, and what makes space.
#[tokio::test]
async fn a_cancel_without_journal_space_names_the_full_record() {
    let r = scoped_rig();
    policy_and_enable(&r, 1076).await;
    let before = writes(&r);
    r.files.capacity_refuse.store(true, Ordering::Release);
    source_battery(&r);
    origin_tick(&r).await;
    let text = message(&r).await;
    assert!(
        text.contains("does not have enough room to record the change. Set the fans to Automatic"),
        "{text}"
    );
    assert!(
        text.contains(WAITING) && !text.contains("Close other laptop control apps"),
        "{text}"
    );
    assert_eq!(writes(&r), before);
    assert!(r.runtime.temporary_owned_for_tests());
    r.files.capacity_refuse.store(false, Ordering::Release);
    source_battery(&r);
    assert_canceled_once(&r, before).await;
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

/// Puts `sid` in `session` at the console, with a logon of its own.
pub(super) fn console(r: &Rig, session: u32, sid: &str) {
    r.custody
        .current_session
        .store(session as usize, Ordering::Release);
    let logon = if session == 7 { 1 } else { 2 };
    r.custody.authentication.store(logon, Ordering::Release);
    *r.custody.current_sid.lock().unwrap() = sid.into();
}
pub(super) fn caller(session: u32) -> Caller {
    Caller {
        pid: Some(43),
        session,
        control_session: Some(session),
        ..USER
    }
}
/// A charge limit of `sid`, at the console in session 8 for the second user.
pub(super) async fn limit(r: &Rig, n: u32, sid: &str, percent: u8) -> Value {
    let session = if sid == SID { 7 } else { 8 };
    console(r, session, sid);
    let policy = battery_request(n, "setBatteryPolicy", json!({"chargeLimitPercent":percent}));
    r.request_as(policy, caller(session), sid).await["result"].clone()
}
async fn own_off(r: &Rig, n: u32) -> Value {
    console(r, 7, SID);
    let off = battery_request(n, "setFullChargeOverride", json!(false));
    r.request(off).await["result"].clone()
}
pub(super) fn opens(r: &Rig) -> Vec<String> {
    r.custody.store_opens.lock().unwrap().clone()
}
/// A rig that also serves `SECOND_SID` from the returned documents, whose
/// first user's cancel waits.
async fn second_user_beside_a_waiting_cancel(n: u32) -> (Rig, MemoryFiles) {
    let r = scoped_rig();
    let second = MemoryFiles::default();
    *r.custody.second_user.lock().unwrap() = Some(second.clone());
    policy_and_enable(&r, n).await;
    refused_unplug(&r).await;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    assert!(r.runtime.temporary_owned_for_tests());
    (r, second)
}
/// Every user's store reads one journal, so a store that something still acts
/// through is never dropped for one that does not open.
#[tokio::test]
async fn another_users_store_that_does_not_open_leaves_the_first_users_in_use() {
    const RECOVERY: &str = "manual-overrides.json.pending";
    let (r, second) = second_user_beside_a_waiting_cancel(1044).await;
    let before = writes(&r);
    second.put(RECOVERY, json!({}));
    let refused = limit(&r, 1046, SECOND_SID, 60).await;
    assert_eq!(refused["status"], 2, "{refused}");
    assert_eq!(opens(&r), [SECOND_SID]);
    assert!(!r.runtime.temporary_owned_for_tests(), "the wait is over");
    assert_eq!(r.storage.temporary_capacity_for_tests(), (0, None));
    for _ in 0..3 {
        source_battery(&r);
        paced_tick(&r).await;
    }
    assert_eq!(writes(&r), before);
    // What the warning asks for works, in the same store.
    assert_eq!(own_off(&r, 1048).await["status"], 1);
    assert_eq!(writes(&r) - before, 1);
    assert_eq!(opens(&r), [SECOND_SID]);
    // Both users write over the journal the other one left.
    second.bytes.lock().unwrap().remove(RECOVERY);
    assert_eq!(limit(&r, 1050, SECOND_SID, 60).await["status"], 1);
    assert_eq!(limit(&r, 1052, SID, 75).await["status"], 1);
    // The test holds the first user's store, so they get that one back.
    assert_eq!(opens(&r), [SECOND_SID, SECOND_SID]);
    origin_tick(&r).await;
    r.stop().await;
}
/// The charge is one of the laptop, so another user may turn it off. Theirs is
/// the one setter: the first user's cancel is given up before it.
#[tokio::test]
async fn another_users_off_ends_the_charge_and_the_wait() {
    let (r, _second) = second_user_beside_a_waiting_cancel(1070).await;
    let before = writes(&r);
    console(&r, 8, SECOND_SID);
    let off = battery_request(1072, "setFullChargeOverride", json!(false));
    let reply = r.request_as(off, caller(8), SECOND_SID).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(opens(&r), [SECOND_SID]);
    assert!(!r.runtime.temporary_owned_for_tests());
    console(&r, 7, SID);
    for _ in 0..3 {
        source_battery(&r);
        paced_tick(&r).await;
    }
    assert_eq!(writes(&r) - before, 1);
    assert_eq!(r.port.state.lock().unwrap().temporary_raw, 0);
    r.stop().await;
}
/// The wait's journal room is released through its own user's store, before
/// that store can be replaced.
#[tokio::test]
async fn a_wait_that_cannot_be_released_keeps_its_users_store() {
    let (r, _second) = second_user_beside_a_waiting_cancel(1054).await;
    let before = writes(&r);
    r.files.release_fault.store(1, Ordering::Release);
    let refused = limit(&r, 1056, SECOND_SID, 60).await;
    assert_eq!(refused["status"], 2, "{refused}");
    assert!(opens(&r).is_empty());
    for _ in 0..3 {
        source_battery(&r);
        paced_tick(&r).await;
    }
    r.files.release_fault.store(0, Ordering::Release);
    assert_eq!(own_off(&r, 1058).await["status"], 1);
    assert_eq!(writes(&r) - before, 1);
    assert!(opens(&r).is_empty());
    assert_eq!(limit(&r, 1060, SECOND_SID, 60).await["status"], 1);
    r.stop().await;
}
/// A laptop control saved by another user waits for the first user's cancel:
/// the step that follows the profile sends nothing and leaves the wait, which
/// is written once its user is back on battery. The other user's own request
/// for the same control is applied and ends the wait.
#[cfg(all(
    feature = "service-one-shot-laptop-controls-v1",
    feature = "service-profile-triggers-v1"
))]
#[tokio::test]
async fn only_another_users_own_laptop_control_request_ends_the_wait() {
    use openblade_domain::profile_set::LaptopBehavior;
    for (own, n) in [(false, 1086), (true, 1090)] {
        let (r, _second) = second_user_beside_a_waiting_cancel(n).await;
        plug_in(&r);
        console(&r, 8, SECOND_SID);
        // The other user's status names the control, so nothing but the wait
        // refuses it.
        let (_, rest) = classified("observeState");
        let observe = sent_by_the_other("observeState", rest);
        let observed = r.request_as(observe, caller(8), SECOND_SID).await;
        let status = &observed["status"];
        let controls = status["capabilities"]["oneShotLaptopControls"].as_array();
        assert!(controls.unwrap().contains(&json!(2)), "{observed}");
        assert!(r.runtime.temporary_owned_for_tests());
        let status = serde_json::from_value(status.clone()).unwrap();
        let gaming_mode = || r.port.state.lock().unwrap().one_shot[2];
        assert_eq!(gaming_mode(), 0);
        if own {
            let request = sent_by_the_other(
                "applyOneShotLaptopControl",
                json!({"value": {"control": 2, "enabled": true, "functionKeyMode": null}}),
            );
            let reply = r.request_as(request, caller(8), SECOND_SID).await;
            assert_eq!(reply["result"]["status"], 1, "{reply}");
        } else {
            let saved = LaptopBehavior {
                gaming_mode_enabled: Some(true),
                ..Default::default()
            };
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            let step = r.runtime.follow_controls_for_tests(
                &r.reader,
                (SECOND_SID, 8),
                &saved,
                &status,
                deadline,
            );
            let (status, transient, message) = step.await;
            // Refused with nothing sent, so the change stays owed.
            assert_eq!((status, transient), (2, true), "{message}");
            assert!(r.port.state.lock().unwrap().one_shot_sent.is_empty());
        }
        assert_eq!(gaming_mode(), u8::from(own));
        assert_eq!(r.runtime.temporary_owned_for_tests(), !own);
        // The first user returns on battery.
        console(&r, 7, SID);
        let before = writes(&r);
        source_battery(&r);
        if own {
            for _ in 0..3 {
                paced_tick(&r).await;
            }
            assert_eq!(writes(&r), before);
        } else {
            assert_canceled_once(&r, before).await;
        }
        r.stop().await;
    }
}
/// A write in doubt refuses every user, so the wait is not given up for one.
#[tokio::test]
async fn a_wait_beside_a_write_in_doubt_yields_to_nobody() {
    for quarantined in [false, true] {
        let (r, _second) = second_user_beside_a_waiting_cancel(1062).await;
        if quarantined {
            r.storage.quarantine_settlement().unwrap();
        } else {
            {
                let mut port = r.port.state.lock().unwrap();
                port.mismatch_after = Some(port.writes + 2);
            }
            r.set(38, value(4, 1)).await;
        }
        assert!(r.storage.pending(), "{quarantined}");
        let before = writes(&r);
        let refused = limit(&r, 1064, SECOND_SID, 60).await;
        assert_eq!(refused["status"], 2, "{refused}");
        assert!(opens(&r).is_empty(), "{quarantined}");
        assert!(r.runtime.temporary_owned_for_tests(), "{quarantined}");
        assert!(!r.runtime.release_only_for_tests(), "{quarantined}");
        assert_eq!(own_off(&r, 1066).await["status"], 2, "{quarantined}");
        for _ in 0..3 {
            source_battery(&r);
            paced_tick(&r).await;
        }
        assert_eq!(writes(&r), before, "{quarantined}");
        assert!(r.runtime.temporary_owned_for_tests(), "{quarantined}");
        let reason = r.storage.pending_reason().unwrap();
        assert!(message(&r).await.contains(reason), "{quarantined}");
        r.stop().await;
    }
}

const ID: &str = "aaaaaaaa-bbbb-cccc-eeee-000000001100";
/// `operation` with the members `rest` adds.
fn sent_by_the_other(operation: &str, rest: Value) -> Value {
    let mut request = json!({
        "operation": operation,
        "version": PROTOCOL_VERSION,
        "requestId": ID,
    });
    let members = request.as_object_mut().unwrap();
    members.extend(rest.as_object().unwrap().clone());
    request
}
/// A waiting cancel on external power, with another session at the console.
async fn other_session_beside_a_waiting_cancel(n: u32) -> Rig {
    let files = MemoryFiles::default();
    files.profiles(1);
    files.commit_configuration();
    let r = scoped_rig_with(files);
    // The other session's saved settings are the ones a status shows.
    r.get().await;
    console(&r, 8, SID);
    let performance = sent_by_the_other("setPerformanceOverride", json!({"value": value(1, 1)}));
    r.request_as(performance, caller(8), SID).await;
    console(&r, 7, SID);
    policy_and_enable(&r, n).await;
    refused_unplug(&r).await;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    plug_in(&r);
    console(&r, 8, SID);
    r
}
/// What a request of another session does to the wait.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wait {
    /// It writes to the laptop, so it ends the wait (`Purpose::Request`).
    Ends,
    /// It reads, stores or reports, so the wait goes on.
    Keeps,
    /// Not sent here, for this reason.
    Unsent(&'static str),
}
/// Every operation this Service serves, with the members a request of it adds.
/// A new operation belongs to one of the three before it is served.
fn classified(operation: &str) -> (Wait, Value) {
    use Wait::{Ends, Keeps, Unsent};
    const PAD: Wait =
        Unsent("the cooling pad is not the laptop, and its requests capture no store");
    let black = "A".repeat(408);
    match operation {
        "setPerformanceOverride" => (Ends, json!({"value": value(1, 1)})),
        "setFanOverride" => (Ends, json!({"value": null, "settings": null})),
        "setFullChargeOverride" => (Ends, json!({"enabled": false})),
        "setBatteryPolicy" => (Ends, json!({"value": {"chargeLimitPercent": 60}})),
        "setBatteryProtection" => (Ends, json!({"enabled": true})),
        "updateProfiles" => {
            let files = MemoryFiles::default();
            files.profiles(1);
            (
                Ends,
                json!({"profiles": files.document("profiles.json")["profiles"]}),
            )
        }
        "reapplyChangedSettings" => (Ends, json!({})),
        "setFanStopMode" => (Ends, json!({"mode": 0})),
        "cyclePerformanceShortcut" => (Ends, json!({"source": 1})),
        "setHyperBoost" => (Ends, json!({"enabled": false})),
        "setLightingOverride" => (Ends, json!({"value": null})),
        "stepKeyboardBrightness" => (Ends, json!({"direction": 1, "lifetime": 1})),
        "applyOneShotLaptopControl" => (
            Ends,
            json!({"value": {"control": 0, "enabled": true, "functionKeyMode": null}}),
        ),
        "setGpuClockTuning" => (
            Unsent(
                "without a GPU it is refused before its capture, the one of the performance request",
            ),
            Value::Null,
        ),
        "getStatus" | "subscribeStatus" => (Keeps, json!({})),
        "observeState" => (
            Keeps,
            json!({"includeLiveReadings": false, "requestedLiveReadings": 0, "effectiveLiveReadings": 0}),
        ),
        "reportApplicationContext" => (
            Keeps,
            json!({"instanceId": "cccccccc-bbbb-cccc-dddd-000000000003", "sequence": 1, "executablePath": null}),
        ),
        "setThermalControlPolicy" => (Keeps, json!({"policy": 0})),
        "acknowledgeThermalPolicyUpgradeDisclosure" => (Keeps, json!({})),
        "setFanStopSettings" => (
            Keeps,
            json!({"settings": {"automaticEnabled": false, "endMode": 1, "secondsBelowLimits": 3}}),
        ),
        "resumeAutomaticFanStop" => (Keeps, json!({})),
        "setBatterySaverFanStop" => (Keeps, json!({"enabled": false})),
        "setPerformanceShortcutPreview" => (
            Keeps,
            json!({"sessionId": "cccccccc-bbbb-cccc-dddd-000000000004", "generation": 1, "preset": 1}),
        ),
        "recoverHyperBoostRestore" => (Keeps, json!({})),
        "setDisplayBrightnessHidUsage" => (Keeps, json!({"usage": 0x6f})),
        "setLightingRefreshRate" => (Keeps, json!({"refreshRate": 1})),
        "setFirmwareCompatibilityOverride" => (Keeps, json!({"enabled": true})),
        "setExternalLightingOverridePolicy" => (Keeps, json!({"enabled": true})),
        // Refused before its capture: this model has no independent lighting.
        "setIndependentLightingOverride" => (Keeps, json!({"value": null})),
        "setKeyboardLightingControlMode" => (Keeps, json!({"mode": 0})),
        "setLightingSuppression" => (Keeps, json!({"reason": 1, "suppressed": true})),
        "pulseReactiveKey" => (Keeps, json!({"pulse": {"matrixSlot": 5}})),
        "pushAmbientLightingFrame" => (Keeps, json!({"rgbBytes": black})),
        "pushUniformLightingFrame" => (
            Keeps,
            json!({"frame": {"color": {"red": 1, "green": 2, "blue": 3}}}),
        ),
        "setPlaybackMuteIndicator" => (Keeps, json!({"muted": true})),
        "reportWindowsDynamicLightingAdvisory" => {
            (Keeps, json!({"modelNumber": "RZ09-0528", "advisory": 2}))
        }
        "exportDiagnostics" => (
            Unsent("it reads the files of the Service alone"),
            Value::Null,
        ),
        "shutdownOpenBlade" => (Unsent("the Stop it asks for ends every wait"), Value::Null),
        "reportSessionPowerTransition" => (Unsent("it reports a suspend or a resume"), Value::Null),
        "setCoolingPadSettings"
        | "setCoolingPadDemandLease"
        | "removeCoolingPadDemandLease"
        | "readCoolingPadStatus"
        | "releaseCoolingPadControl" => (PAD, Value::Null),
        _ => panic!("say what {operation} does to another session's waiting cancel"),
    }
}
#[tokio::test]
async fn only_a_request_that_writes_ends_another_sessions_wait() {
    use crate::service_status::StatusRequest;
    let served = StatusRequest::OPERATIONS.into_iter();
    for operation in served.filter(|operation| StatusRequest::serves(operation)) {
        let (wait, rest) = classified(operation);
        if let Wait::Unsent(_) = wait {
            continue;
        }
        let r = other_session_beside_a_waiting_cancel(1068).await;
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if operation == "setFanStopMode" {
            fan_stop_guardian::compose(&r);
        }
        let before = r.port.state.lock().unwrap().temporary_raw;
        assert_eq!(before, 4);
        let reply = r
            .request_as(sent_by_the_other(operation, rest), caller(8), SID)
            .await;
        assert_eq!(
            r.runtime.temporary_owned_for_tests(),
            wait == Wait::Keeps,
            "{operation}: {reply}"
        );
        if wait == Wait::Keeps {
            // The session that enabled the charge returns on battery.
            console(&r, 7, SID);
            let before = writes(&r);
            source_battery(&r);
            assert_canceled_once(&r, before).await;
        }
        r.stop().await;
    }
}
/// The Service leaves HyperBoost on its own, so that ends no wait either.
#[cfg(all(
    feature = "service-hyperboost-v1",
    feature = "service-profile-triggers-v1"
))]
#[tokio::test]
async fn a_lifecycle_exit_leaves_another_sessions_wait() {
    let files = MemoryFiles::default();
    files.profiles(1);
    files.commit_configuration();
    let r = scoped_rig_with(files);
    r.port.state.lock().unwrap().selectors = [0; 2];
    r.get().await;
    let entry = json!({"operation":"setHyperBoost","version":95,"requestId":ID,"enabled":true});
    let entered = r.request(entry).await;
    assert_eq!(entered["result"]["status"], 1, "{entered}");
    policy_and_enable(&r, 1080).await;
    refused_unplug(&r).await;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    assert!(r.runtime.temporary_owned_for_tests() && r.storage.owns_hyperboost());
    console(&r, 8, SID);
    let mut source = r.source.lock().await;
    let status = source.snapshot(caller(8), Instant::now()).await.unwrap();
    drop(source);
    let before = writes(&r);
    let mailbox = MailboxSource::Reader(r.reader.clone());
    let exit = r
        .runtime
        .lifecycle_exit_for_tests(&mailbox, (caller(8), SID), &r.storage, status)
        .await
        .unwrap();
    assert_eq!(exit.status, 2, "{}", exit.message);
    assert_eq!(writes(&r), before);
    assert!(r.runtime.temporary_owned_for_tests());
    r.stop_in_hyperboost().await;
}
/// A request in low power only stores its value (`capture_intent_for`), so it
/// ends no wait either.
#[tokio::test]
async fn a_request_in_low_power_leaves_the_wait() {
    let r = other_session_beside_a_waiting_cancel(1074).await;
    #[cfg(feature = "service-profile-triggers-v1")]
    {
        let custody = r.custody.clone();
        r.runtime
            .read_low_power(move || custody.lifecycle.low_power());
    }
    notice(&r, openblade_domain::power_setting::PBT_APMSUSPEND);
    let performance = sent_by_the_other("setPerformanceOverride", json!({"value": value(1, 1)}));
    let reply = r.request_as(performance, caller(8), SID).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert!(r.runtime.temporary_owned_for_tests());
    notice(&r, openblade_domain::power_setting::PBT_APMRESUMEAUTOMATIC);
    console(&r, 7, SID);
    let before = writes(&r);
    source_battery(&r);
    assert_canceled_once(&r, before).await;
    r.stop().await;
}
