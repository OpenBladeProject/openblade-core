//! The look at a performance, HyperBoost or battery limit change that stopped
//! between its setters (`fan::settlement`), through the installed runtime:
//! which reading closes its row as what, and what stays open. When a look
//! runs, what refuses it and that it sends no setter is shared with the fan
//! rows (`fan_settlement`).
use super::fan_settlement::{
    UNCONFIRMED, chain, cleanup, controls_off, fans, look, look_again, reading, reason, sent,
    writes,
};
use super::*;
use crate::installed::readiness::thermal_mutation::ROW_LOOK_PACE as LOOK_PACE;

const BALANCED: u8 = 0;
const PERFORMANCE: u8 = 2;
const SILENT: u8 = 5;
const CUSTOM: u8 = 4;
const MODE_HELD: &str = "The laptop reports neither the new mode nor the earlier one with automatic fans. OpenBlade sends no performance, fan or battery commands until it reports one of them.";

/// Balanced over a saved Performance, whose request 1 (`value`) got no
/// acknowledgement of its setter `n`.
async fn cut(from: u8, value: Value, n: usize) -> Rig {
    let rig = fan_rig(from, 0);
    rig.port.state.lock().unwrap().corrupt_ack = Some(n);
    let out = rig.set(1, value).await;
    assert_eq!(out["result"]["status"], 2, "{out}");
    assert_eq!(writes(&rig), n);
    assert_eq!(*chain(&rig, 1).last().unwrap() as usize, 2 * n - 1);
    assert!(rig.storage.pending());
    rig
}
fn last(rig: &Rig) -> Value {
    fan_rows(rig).pop().unwrap()
}

/// Both fans Automatic under the new mode or the earlier one close the row,
/// whichever setter it stopped at, with a row that repeats the open one and
/// says what was read. Later changes are sent again.
#[tokio::test]
async fn a_performance_change_closes_on_its_new_or_its_old_mode() {
    for n in [1, 2] {
        for selector in [PERFORMANCE, BALANCED] {
            let rig = cut(BALANCED, value(2, 1), n).await;
            let open = last(&rig);
            assert_eq!(controls_off(&rig).await, 0);
            fans(&rig, [selector; 2], [0; 2]);
            let from = sent(&rig);
            look(&rig).await;
            let looked: Vec<(u8, u8)> = rig.port.state.lock().unwrap().sent[from..]
                .iter()
                .map(|sent| (sent.0, sent.1))
                .collect();
            assert_eq!(looked, [(13, 0x82); 4], "{n} {selector}");
            let mut expected = open;
            expected["progress"] = json!(90);
            expected["reconciled"] = reading(2 * n as u8 - 1, [[selector, 0]; 2]);
            assert_eq!(last(&rig), expected, "{n} {selector}");
            assert!(!rig.storage.pending() && !rig.storage.outstanding_fan());
            // Prepared reserved the recipe at this width.
            let widest = expected.to_string().len() + 1;
            let reserved = rig.files.last_reservation.load(Ordering::Acquire);
            assert!(reserved >= widest, "{reserved} {widest}");
            // The journal reads the same to a process started from it.
            let reopened = Storage::open(Box::new(rig.files.clone()), SID).unwrap();
            assert!(!reopened.pending());
            let next = rig.set(2, value(0, 1)).await;
            assert_eq!(next["result"]["status"], 1, "{next}");
            rig.stop().await;
        }
    }
}

/// Every other reading leaves the row open and says so. A later look can
/// still close it.
#[tokio::test]
async fn another_mode_leaves_a_performance_change_open_and_says_why() {
    for (selectors, manual) in [
        ([SILENT; 2], [0; 2]),
        ([PERFORMANCE, BALANCED], [0; 2]),
        ([PERFORMANCE; 2], [1; 2]),
        ([BALANCED; 2], [1; 2]),
        ([7; 2], [0; 2]),
    ] {
        let rig = cut(BALANCED, value(2, 1), 1).await;
        let (rows, written) = (fan_rows(&rig), writes(&rig));
        fans(&rig, selectors, manual);
        look(&rig).await;
        assert_eq!(fan_rows(&rig), rows, "{selectors:?}");
        assert!(reason(&rig).ends_with(MODE_HELD), "{}", reason(&rig));
        assert_eq!(controls_off(&rig).await, UNCONFIRMED);
        let refused = rig.set(2, value(0, 1)).await;
        assert_eq!(refused["result"]["status"], 2, "{refused}");
        assert_eq!(writes(&rig), written, "{selectors:?}");
        fans(&rig, [PERFORMANCE; 2], [0; 2]);
        look_again(&rig).await;
        assert!(!rig.storage.pending(), "{selectors:?}");
        assert_eq!(controls_off(&rig).await, 0);
        rig.stop().await;
    }
}

/// A mode that cannot be read says nothing about the change.
#[tokio::test]
async fn an_unread_mode_is_told_from_another_one() {
    let rig = cut(BALANCED, value(2, 1), 1).await;
    rig.port
        .state
        .lock()
        .unwrap()
        .zone_replies
        .extend([[2, 0], [2, 0], [0, 0], [0, 0]]);
    look(&rig).await;
    assert!(rig.storage.pending());
    assert!(reason(&rig).contains("could not be read reliably"));
    rig.stop().await;
}

/// While the laptop leaves ordinary thermal readings unanswered, a look waits
/// with them: it sends nothing and calls nothing unread. It runs once they do.
#[tokio::test]
async fn a_look_waits_while_thermal_readings_pause() {
    let rig = cut(BALANCED, value(2, 1), 1).await;
    fans(&rig, [PERFORMANCE; 2], [0; 2]);
    rig.reader.pause_thermal_reads_for_tests();
    let (from, said) = (sent(&rig), reason(&rig));
    look(&rig).await;
    assert_eq!((sent(&rig), reason(&rig)), (from, said));
    assert_eq!(controls_off(&rig).await, 0);
    rig.reader.end_thermal_pause_for_tests();
    look(&rig).await;
    assert_eq!(last(&rig)["progress"], 90);
    rig.stop().await;
}

/// A look that gets no reply is no unanswered thermal reading: it starts no
/// pause for them. Its own next try waits 15 s, then twice as long each time,
/// since every request without a reply costs a transaction ID.
#[tokio::test]
async fn an_unanswered_look_waits_longer_and_pauses_no_reading() {
    let rig = cut(BALANCED, value(2, 1), 1).await;
    fans(&rig, [PERFORMANCE; 2], [0; 2]);
    rig.port.state.lock().unwrap().silent = vec![(13, 0x82, 0)];
    let mut looks = vec![];
    for _ in 0..8 {
        let from = sent(&rig);
        look_again(&rig).await;
        looks.push(sent(&rig) - from);
        assert!(!rig.reader.thermal_read_unanswered_for_tests());
    }
    assert_eq!(looks, [1, 1, 0, 1, 0, 0, 0, 1]);
    assert!(rig.storage.pending());
    assert!(reason(&rig).contains("could not be read reliably"));
    // One reading that answers starts the waits over.
    rig.port.state.lock().unwrap().silent = vec![];
    fans(&rig, [SILENT; 2], [0; 2]);
    rig.runtime.age_row_look(8 * LOOK_PACE);
    look(&rig).await;
    assert!(reason(&rig).ends_with(MODE_HELD), "{}", reason(&rig));
    rig.port.state.lock().unwrap().silent = vec![(13, 0x82, 0)];
    for sends in [1, 1, 0] {
        let from = sent(&rig);
        look_again(&rig).await;
        assert_eq!(sent(&rig) - from, sends);
    }
    rig.port.state.lock().unwrap().silent = vec![];
    fans(&rig, [PERFORMANCE; 2], [0; 2]);
    look_again(&rig).await;
    assert!(!rig.storage.pending());
    rig.stop().await;
}

/// Custom is the new or the earlier state only with its levels: after a cut
/// between them, one level may be new and the other old.
#[tokio::test]
async fn custom_closes_only_with_both_levels() {
    let to = |cpu: u8, gpu: u8| {
        let mut custom = value(5, 1);
        custom["customPerformance"] =
            json!({"cpu":cpu,"gpu":gpu,"maximumFans":false,"gpuClockOffsets":null});
        custom
    };
    for (levels, closed) in [([2, 1], true), ([1, 0], true), ([2, 0], false)] {
        let rig = fan_rig(CUSTOM, 0);
        {
            let mut s = rig.port.state.lock().unwrap();
            s.custom_levels = [1, 0];
            s.corrupt_ack = Some(3);
        }
        let out = rig.set(1, to(2, 1)).await;
        assert_eq!(out["result"]["status"], 2, "{out}");
        assert!(rig.storage.pending(), "{out}");
        rig.port.state.lock().unwrap().custom_levels = levels;
        look(&rig).await;
        assert_eq!(!rig.storage.pending(), closed, "{levels:?}");
        rig.stop().await;
    }
    // A change away from Custom writes no level, so none has to match.
    let rig = cut(CUSTOM, value(2, 1), 1).await;
    fans(&rig, [CUSTOM; 2], [0; 2]);
    rig.port.state.lock().unwrap().custom_levels = [0, 1];
    look(&rig).await;
    assert_eq!(last(&rig)["progress"], 90);
    rig.stop().await;
}

/// The coordinated Stop looks once more, under the Service's own admission.
#[tokio::test]
async fn stop_looks_at_a_performance_change() {
    let rig = cut(BALANCED, value(2, 1), 2).await;
    cleanup(&rig);
    let written = writes(&rig);
    rig.origin.stop();
    rig.stop().await;
    assert_eq!(last(&rig)["progress"], 90);
    assert_eq!(writes(&rig), written);
}

/// Another logon, device custody or store than the change's own never closes
/// its row.
async fn needs_its_own_admission(rig: &Rig) {
    let rows = fan_rows(rig);
    let generation = rig.custody.generation.load(Ordering::Acquire);
    for (authentication, custody, store) in [
        (99, generation, false),
        (1, generation + 1, false),
        (1, generation, true),
        (1, generation, false),
    ] {
        let own = (authentication, custody, store) == (1, generation, false);
        rig.custody
            .authentication
            .store(authentication, Ordering::Release);
        rig.custody.generation.store(custody, Ordering::Release);
        rig.custody.other_storage.store(store, Ordering::Release);
        look_again(rig).await;
        assert_eq!(!rig.storage.pending(), own);
        assert_eq!(fan_rows(rig) == rows, !own);
        assert_eq!(controls_off(rig).await, if own { 0 } else { UNCONFIRMED });
    }
}
#[tokio::test]
async fn a_performance_look_needs_the_admission_of_the_change() {
    needs_its_own_admission(&cut(BALANCED, value(2, 1), 2).await).await;
}

/// A change from manual fans reads its starting state again: both readings
/// agree, but a performance row closes on Automatic fans only.
#[tokio::test]
async fn the_manual_fans_a_performance_change_started_from_leave_it_open() {
    let rig = fan_rig(BALANCED, 1);
    rig.port.state.lock().unwrap().corrupt_ack = Some(1);
    let out = rig.set(1, value(2, 1)).await;
    assert_eq!(out["result"]["status"], 2, "{out}");
    let rows = fan_rows(&rig);
    assert_eq!(chain(&rig, 1), [0, 1]);
    fans(&rig, [BALANCED; 2], [1; 2]);
    look(&rig).await;
    assert_eq!(fan_rows(&rig), rows);
    assert!(reason(&rig).ends_with(MODE_HELD), "{}", reason(&rig));
    fans(&rig, [PERFORMANCE; 2], [0; 2]);
    look_again(&rig).await;
    assert!(!rig.storage.pending());
    rig.stop().await;
}

/// The store writes only a row the journal's readers admit after the open one,
/// whatever its caller judged.
#[tokio::test]
async fn the_store_refuses_a_closing_row_its_readers_would() {
    use openblade_domain::fan_history::Reconciled;
    let rig = cut(BALANCED, value(2, 1), 2).await;
    let rows = fan_rows(&rig);
    let open = rig.storage.open_row().unwrap();
    assert_eq!(open.progress, 3);
    let closing = |of, observed| crate::thermal_history::Entry {
        progress: 90,
        reconciled: Some(Reconciled { of, observed }),
        ..open.clone()
    };
    // Another progress than the open row's, manual fans, two readings.
    for (of, observed) in [
        (1, [[PERFORMANCE, 0]; 2]),
        (4, [[PERFORMANCE, 0]; 2]),
        (3, [[PERFORMANCE, 1]; 2]),
        (3, [[PERFORMANCE, 0], [BALANCED, 0]]),
    ] {
        assert!(
            rig.storage
                .reconcile_row(closing(of, observed), None)
                .is_err(),
            "{of} {observed:?}"
        );
        assert_eq!(fan_rows(&rig), rows, "{of} {observed:?}");
    }
    let row = closing(3, [[PERFORMANCE, 0]; 2]);
    rig.storage.reconcile_row(row, None).unwrap();
    assert!(!rig.storage.pending());
    rig.stop().await;
}

/// A look joins the change's own job first. While the driver still holds its
/// setter nothing is read, written or said, though the setter may land later.
#[tokio::test]
async fn a_look_waits_for_the_setter_the_driver_still_holds() {
    let rig = fan_rig(BALANCED, 0);
    let release = Arc::new(AtomicBool::new(false));
    rig.port.state.lock().unwrap().held_write = Some((1, release.clone()));
    {
        let request = rig.set(1, value(2, 1));
        tokio::pin!(request);
        let entered = async {
            while rig.port.state.lock().unwrap().writes != 1 {
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            _ = &mut request => panic!("the held setter completed"),
            entered = tokio::time::timeout(HANG_GUARD, entered) => entered.unwrap(),
        }
    }
    let (rows, from, said) = (fan_rows(&rig), sent(&rig), reason(&rig));
    look(&rig).await;
    assert_eq!((fan_rows(&rig), sent(&rig)), (rows, from));
    assert_eq!(reason(&rig), said);
    release.store(true, Ordering::Release);
    rig.port.state.lock().unwrap().held_write = None;
    fans(&rig, [PERFORMANCE; 2], [0; 2]);
    look_again(&rig).await;
    assert_eq!(last(&rig)["progress"], 90);
    assert!(!rig.storage.pending());
    rig.stop().await;
}

/// A notice as the last reply of a look is read: nothing follows that reply
/// but the row, so the look's last check is what keeps it from being written
/// over the change.
async fn a_notice_at_the_last_reply_writes_nothing(rig: &Rig, requests: usize) {
    let (rows, said) = (fan_rows(rig), reason(rig));
    let last = sent(rig) + requests;
    let custody = Arc::downgrade(&rig.custody);
    rig.port.state.lock().unwrap().on_reply = Some(Arc::new(move |sent| {
        if sent == last {
            custody.upgrade().unwrap().lifecycle.notice(14, 8, None);
        }
    }));
    look(rig).await;
    rig.port.state.lock().unwrap().on_reply = None;
    assert_eq!(sent(rig), last);
    assert_eq!(fan_rows(rig), rows);
    assert_eq!(reason(rig), said);
    look_again(rig).await;
    assert_eq!(fan_rows(rig).len(), rows.len() + 1);
    assert!(!rig.storage.pending());
}
#[tokio::test]
async fn a_notice_at_the_last_reply_leaves_a_performance_change_open() {
    let rig = cut(BALANCED, value(2, 1), 2).await;
    a_notice_at_the_last_reply_writes_nothing(&rig, 4).await;
    rig.stop().await;
    // Custom is read with its two levels, after both fans.
    let rig = cut(CUSTOM, value(2, 1), 1).await;
    fans(&rig, [CUSTOM; 2], [0; 2]);
    a_notice_at_the_last_reply_writes_nothing(&rig, 6).await;
    rig.stop().await;
}

/// HyperBoost read after a change makes this process its owner only where
/// every setter of an entry was acknowledged. Read after an exit, the earlier
/// owner stays; read as another mode, no one owns it.
#[cfg(all(
    feature = "service-hyperboost-v1",
    feature = "service-profile-triggers-v1"
))]
mod hyperboost {
    use super::*;

    const HYPERBOOST: u8 = 7;

    async fn switch(rig: &Rig, n: u32, enabled: bool) -> Value {
        rig.request(json!({"operation":"setHyperBoost","version":crate::service_status::PROTOCOL_VERSION,"requestId":format!("aaaaaaaa-bbbb-cccc-eeee-{n:012}"),"enabled":enabled}))
            .await
    }
    /// An entry whose setters were all acknowledged and whose readback failed,
    /// or whose setter `n` got no acknowledgement.
    async fn entry(n: Option<usize>) -> Rig {
        let rig = fan_rig(BALANCED, 0);
        {
            let mut s = rig.port.state.lock().unwrap();
            s.corrupt_ack = n;
            s.final_read_timeout = n.is_none();
        }
        let out = switch(&rig, 1, true).await;
        assert_eq!(out["result"]["status"], 2, "{out}");
        let mut s = rig.port.state.lock().unwrap();
        (s.corrupt_ack, s.final_read_timeout) = (None, false);
        drop(s);
        assert!(rig.storage.pending());
        rig
    }

    #[tokio::test]
    async fn an_acknowledged_entry_read_as_hyperboost_is_owned() {
        for stops in [false, true] {
            let rig = entry(None).await;
            let progress = |row: &Value| row["progress"].as_u64().unwrap();
            let rows: Vec<u64> = fan_rows(&rig).iter().map(progress).collect();
            assert_eq!(rows, [0, 1, 2, 3, 4]);
            look(&rig).await;
            assert_eq!(last(&rig)["reconciled"], reading(4, [[HYPERBOOST, 0]; 2]));
            assert!(rig.storage.owns_hyperboost());
            // Both the user's exit and the Service's own apply to it, though
            // this process read another mode before the entry. The other
            // boundaries are in `hyperboost_look`.
            if stops {
                let custody = rig.custody.clone();
                rig.runtime.read_cleanup(move |passed, scope| {
                    capture_cleanup(custody.clone(), passed, scope)
                });
                rig.origin.stop();
            } else {
                let out = switch(&rig, 2, false).await;
                assert_eq!(out["result"]["status"], 1, "{out}");
            }
            rig.stop().await;
            assert!(!rig.storage.owns_hyperboost(), "{stops}");
            assert_eq!(rig.port.state.lock().unwrap().selectors, [BALANCED; 2]);
        }
    }

    /// A controller may have turned on what an acknowledged entry finds, so the
    /// row closes with an end of the ownership it names. After a setter without
    /// an acknowledgement it names none.
    #[tokio::test]
    async fn a_contested_entry_closes_without_an_owner() {
        contested(None, &[4, 90, 0, 6]).await;
        contested(Some(1), &[1, 90]).await;
        contested(Some(2), &[3, 90]).await;
    }
    async fn contested(n: Option<usize>, expected: &[u64]) {
        let rig = entry(n).await;
        let open = fan_rows(&rig).len() - 1;
        rig.custody.controller.store(true, Ordering::Release);
        look(&rig).await;
        rig.custody.controller.store(false, Ordering::Release);
        assert!(rig.storage.pending());
        fans(&rig, [HYPERBOOST; 2], [0; 2]);
        look_again(&rig).await;
        let rows: Vec<Value> = fan_rows(&rig)[open..].to_vec();
        let rows: Vec<u64> = rows
            .iter()
            .map(|r| r["progress"].as_u64().unwrap())
            .collect();
        assert_eq!(rows, expected);
        assert!(!rig.storage.pending() && !rig.storage.owns_hyperboost());
        let out = switch(&rig, 2, false).await;
        assert_eq!(out["result"]["status"], 1, "{out}");
        rig.stop().await;
    }

    #[tokio::test]
    async fn an_unacknowledged_entry_owns_nothing() {
        for (n, on) in [(1, true), (2, true), (1, false), (2, false)] {
            let rig = entry(Some(n)).await;
            let rows = fan_rows(&rig);
            // Nothing closes it but the earlier mode, or HyperBoost, on both fans
            // and both Automatic.
            for (selectors, manual) in [
                ([HYPERBOOST, BALANCED], [0; 2]),
                ([BALANCED, HYPERBOOST], [0; 2]),
                ([HYPERBOOST; 2], [1; 2]),
                ([HYPERBOOST; 2], [0, 1]),
                ([PERFORMANCE; 2], [0; 2]),
            ] {
                fans(&rig, selectors, manual);
                look_again(&rig).await;
                assert_eq!(fan_rows(&rig), rows, "{n} {selectors:?}");
                assert!(reason(&rig).ends_with(MODE_HELD), "{}", reason(&rig));
                assert_eq!(controls_off(&rig).await, UNCONFIRMED);
            }
            let selector = if on { HYPERBOOST } else { BALANCED };
            fans(&rig, [selector; 2], [0; 2]);
            // A look on a loaded host may run out of time and leave the row.
            for _ in 0..20 {
                look_again(&rig).await;
                if !rig.storage.pending() {
                    break;
                }
            }
            assert_eq!(fan_rows(&rig).len(), rows.len() + 1);
            let read = reading(2 * n as u8 - 1, [[selector, 0]; 2]);
            assert_eq!(last(&rig)["reconciled"], read, "{n}");
            assert!(!rig.storage.pending() && !rig.storage.owns_hyperboost());
            assert_eq!(controls_off(&rig).await, 0);
            rig.stop().await;
        }
    }

    #[tokio::test]
    async fn an_exit_keeps_or_ends_the_owner_as_it_reads() {
        for (selector, owned) in [(HYPERBOOST, true), (BALANCED, false)] {
            let rig = fan_rig(BALANCED, 0);
            assert_eq!(switch(&rig, 1, true).await["result"]["status"], 1);
            {
                let mut s = rig.port.state.lock().unwrap();
                s.corrupt_ack = Some(s.writes + 2);
            }
            let out = switch(&rig, 2, false).await;
            assert_eq!(out["result"]["status"], 2, "{out}");
            fans(&rig, [selector; 2], [0; 2]);
            look(&rig).await;
            assert_eq!(last(&rig)["reconciled"], reading(3, [[selector, 0]; 2]));
            assert_eq!(rig.storage.owns_hyperboost(), owned);
            rig.port.state.lock().unwrap().corrupt_ack = None;
            if owned {
                let out = switch(&rig, 3, false).await;
                assert_eq!(out["result"]["status"], 1, "{out}");
            }
            rig.stop().await;
        }
    }
}

/// The charge limit is one value, read twice: the new one is saved as after
/// an uninterrupted change, the earlier one changes nothing, and any other
/// leaves the row open.
#[cfg(feature = "service-battery-policy-v1")]
mod battery {
    use super::*;
    use openblade_domain::battery_history::Desired;

    const LIMIT_HELD: &str = "The laptop reports neither the new limit nor the earlier one. OpenBlade sends no performance, fan or battery commands until it reports one of them.";

    /// Request 2, a limit of 70 over 60, without an acknowledgement.
    async fn cut() -> (Rig, [u8; 2]) {
        cut_after(false).await
    }
    /// The same, or `acknowledged` and then read as a third limit.
    async fn cut_after(acknowledged: bool) -> (Rig, [u8; 2]) {
        let rig = fan_rig(BALANCED, 0);
        let limit = |n, limit: u8| {
            battery_request(n, "setBatteryPolicy", json!({"chargeLimitPercent":limit}))
        };
        assert_eq!(rig.request(limit(1, 60)).await["result"]["status"], 1);
        let old = rig.port.state.lock().unwrap().battery_raw;
        {
            let mut s = rig.port.state.lock().unwrap();
            s.battery_bad_ack = !acknowledged;
            if acknowledged {
                s.battery_replies = [old, 0xc1].into();
            }
        }
        let out = rig.request(limit(2, 70)).await;
        assert_eq!(out["result"]["status"], 2, "{out}");
        rig.port.state.lock().unwrap().battery_bad_ack = false;
        let rows: &[u64] = if acknowledged { &[0, 60, 61] } else { &[0, 60] };
        assert_eq!(chain(&rig, 2), rows);
        let new = request_rows(&rig, 2)[0]["battery"]["target"]
            .as_u64()
            .unwrap() as u8;
        assert!(rig.storage.pending() && new != old);
        (rig, [old, new])
    }
    /// As long as the change's own confirmation reads on: nine times, 250 ms
    /// apart.
    const WINDOW: std::time::Duration = std::time::Duration::from_millis(2250);
    fn saved(rig: &Rig) -> Desired {
        rig.storage.desired_battery(0).unwrap()
    }

    #[tokio::test]
    async fn a_charge_limit_closes_on_its_new_or_its_old_value() {
        for landed in [false, true] {
            let (rig, values) = cut().await;
            assert_eq!(saved(&rig).limit, 60);
            let read = values[usize::from(landed)];
            rig.port.state.lock().unwrap().battery_raw = read;
            let from = sent(&rig);
            // The new value counts at once.
            if !landed {
                rig.runtime.age_row_look(WINDOW);
            }
            look(&rig).await;
            let looked: Vec<(u8, u8)> = rig.port.state.lock().unwrap().sent[from..]
                .iter()
                .map(|sent| (sent.0, sent.1))
                .collect();
            assert_eq!(looked, [(7, 0x92); 2], "{landed}");
            {
                let s = rig.port.state.lock().unwrap();
                let gap = s.sent_at[from + 1] - s.sent_at[from];
                assert!(gap >= std::time::Duration::from_millis(250), "{gap:?}");
            }
            assert_eq!(last(&rig)["reconciled"], reading(60, [[read, 0]; 2]));
            // Prepared reserved each of the request's four rows at this width.
            let widest = last(&rig).to_string().len() + 1;
            let reserved = rig.files.last_reservation.load(Ordering::Acquire);
            assert_eq!(reserved, 4 * widest);
            assert!(!rig.storage.pending());
            assert_eq!(saved(&rig).limit, if landed { 70 } else { 60 });
            assert_eq!(controls_off(&rig).await, 0);
            let reopened = Storage::open(Box::new(rig.files.clone()), SID).unwrap();
            assert!(!reopened.pending());
            let out = rig.set(3, value(2, 1)).await;
            assert_eq!(out["result"]["status"], 1, "{out}");
            rig.stop().await;
        }
    }

    /// `cut_after`, once two looks within the window read the earlier limit: the
    /// first concludes and says nothing, and the second has to wait.
    async fn looked_early(acknowledged: bool) -> (Rig, [u8; 2]) {
        // A host too slow to look in time starts over.
        for _ in 0..20 {
            let before = Instant::now();
            let (rig, values) = cut_after(acknowledged).await;
            let (rows, said) = (fan_rows(&rig), reason(&rig));
            rig.port.state.lock().unwrap().battery_raw = values[0];
            look(&rig).await;
            let from = sent(&rig);
            look(&rig).await;
            if before.elapsed() < WINDOW {
                assert_eq!((fan_rows(&rig), reason(&rig)), (rows, said));
                assert_eq!(sent(&rig), from, "looked again at once");
                assert_eq!(controls_off(&rig).await, 0);
                assert_eq!(saved(&rig).limit, 60);
                return (rig, values);
            }
            let _ = rig.drain().await;
        }
        panic!("no look came within {WINDOW:?} of its change");
    }
    /// The laptop can report the earlier limit for up to two seconds after a
    /// setter that landed. A look counts it only when that time has passed, and
    /// then comes without the usual wait.
    #[tokio::test]
    async fn the_earlier_charge_limit_counts_only_after_the_confirmation_window() {
        for (acknowledged, landed) in [(true, true), (true, false), (false, true), (false, false)] {
            // A look that a slow host leaves too little time concludes nothing.
            let mut tries = 0..5;
            let (rig, read) = loop {
                tries.next().expect("no look had the time it needs");
                let (rig, values) = looked_early(acknowledged).await;
                let read = values[usize::from(landed)];
                rig.port.state.lock().unwrap().battery_raw = read;
                rig.runtime.age_row_look(WINDOW);
                look(&rig).await;
                if !rig.storage.pending() {
                    break (rig, read);
                }
                let _ = rig.drain().await;
            };
            let of = if acknowledged { 61 } else { 60 };
            assert_eq!(last(&rig)["reconciled"], reading(of, [[read, 0]; 2]));
            assert_eq!(saved(&rig).limit, if landed { 70 } else { 60 });
            rig.stop().await;
        }
    }

    #[tokio::test]
    async fn a_notice_at_the_last_reply_leaves_a_charge_limit_open() {
        let (rig, [_, new]) = cut().await;
        rig.port.state.lock().unwrap().battery_raw = new;
        a_notice_at_the_last_reply_writes_nothing(&rig, 2).await;
        rig.stop().await;
    }

    #[tokio::test]
    async fn another_charge_limit_stays_open_and_says_why() {
        let (rig, [_, new]) = cut().await;
        let rows = fan_rows(&rig);
        assert_eq!(controls_off(&rig).await, 0);
        // 80 percent is neither.
        rig.port.state.lock().unwrap().battery_raw = 0x80 | 80;
        look(&rig).await;
        assert_eq!(fan_rows(&rig), rows);
        assert!(reason(&rig).ends_with(LIMIT_HELD), "{}", reason(&rig));
        assert_eq!(controls_off(&rig).await, UNCONFIRMED);
        // Two readings that differ say nothing about it.
        rig.port
            .state
            .lock()
            .unwrap()
            .battery_replies
            .extend([new, 0x80 | 80]);
        look_again(&rig).await;
        assert_eq!(fan_rows(&rig), rows);
        assert!(reason(&rig).contains("could not be read reliably"));
        rig.port.state.lock().unwrap().battery_raw = new;
        look_again(&rig).await;
        assert!(!rig.storage.pending());
        rig.stop().await;
    }

    #[tokio::test]
    async fn a_charge_limit_look_needs_the_admission_of_the_change() {
        needs_its_own_admission(&cut().await.0).await;
    }

    /// A temporary full charge is not looked at: its row stays open, says so
    /// at once, and nothing is read.
    #[cfg(feature = "service-temporary-charge-v1")]
    #[tokio::test]
    async fn a_temporary_full_charge_is_left_to_the_next_start() {
        let rig = fan_rig(BALANCED, 0);
        let limit = battery_request(1, "setBatteryPolicy", json!({"chargeLimitPercent":70}));
        assert_eq!(rig.request(limit).await["result"]["status"], 1);
        rig.port.state.lock().unwrap().temporary_bad_ack = true;
        let full = battery_request(2, "setFullChargeOverride", json!(true));
        assert_eq!(rig.request(full).await["result"]["status"], 2);
        assert!(rig.storage.pending());
        assert_eq!(controls_off(&rig).await, UNCONFIRMED);
        let from = sent(&rig);
        look(&rig).await;
        assert_eq!(sent(&rig), from);
        assert!(rig.storage.pending());
    }
}
