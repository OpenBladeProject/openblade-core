//! The look at a fan change that stopped between its setters
//! (`fan::settlement`), through the installed runtime: what each reading
//! closes, what it leaves open and says, when it runs, and that no look ever
//! sends a setter.
use super::*;
use crate::installed::readiness::thermal_mutation::FAN_LOOK_PACE as PACE;
use crate::service_status::observation::ControlsOff;

const BALANCED: u8 = 0;
const BATTERY_SAVER: u8 = 3;
const HELD: &str =
    "Until both fans read Automatic, OpenBlade sends no performance, fan or battery commands.";
const DEFAULT: &str = "Read-only reconciliation is required and no mutation will be replayed.";

fn sent(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().sent.len()
}
fn writes(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().writes
}
fn fans(rig: &Rig, selectors: [u8; 2], fans: [u8; 2]) {
    let mut s = rig.port.state.lock().unwrap();
    (s.selectors, s.fans) = (selectors, fans);
}
fn chain(rig: &Rig, n: u32) -> Vec<u64> {
    request_rows(rig, n)
        .iter()
        .map(|row| row["progress"].as_u64().unwrap())
        .collect()
}
fn reason(rig: &Rig) -> &'static str {
    rig.storage.pending_reason().unwrap()
}
/// The IDs that a later job may not be given.
fn pinned(rig: &Rig) -> Vec<u8> {
    rig.port
        .pinned_transactions(&(1..=254).collect::<Vec<u8>>())
}
/// The origin tick's look.
async fn look(rig: &Rig) {
    let settle = rig.source.lock().await.settle_fans().unwrap();
    rig.held(HeldClock::Keep, settle).await.unwrap();
}
/// The latest publication.
async fn published(rig: &Rig) -> Arc<super::super::super::Publication> {
    let source = rig.source.lock().await;
    source.publications().unwrap().borrow().clone()
}
/// `controlsOffReason` as the latest publication gives it, always beside
/// `writesBlocked`.
async fn controls_off(rig: &Rig) -> Value {
    let status = serde_json::to_value(&published(rig).await.active).unwrap();
    let reason = &status["controlsOffReason"];
    assert!(*reason == 0 || status["writesBlocked"] == true, "{reason}");
    reason.clone()
}
const UNCONFIRMED: i32 = ControlsOff::ChangeUnconfirmed as i32;
/// A look past the pace of the last one.
async fn look_again(rig: &Rig) {
    rig.runtime.age_fan_look(PACE);
    look(rig).await;
}
/// Request 1, Fixed at 3700, cut before setter `cut + 1`: the adapter reads
/// battery there, so the `cut` setters before it are acknowledged. Firmware
/// keeps one manual flag for both fans.
async fn interrupted(selector: u8, cut: usize) -> Rig {
    let rig = fan_rig(selector, 0);
    interrupt(&rig, 1, Some(1), cut).await;
    rig
}
async fn interrupt(rig: &Rig, n: u32, mode: Option<u8>, cut: usize) {
    let (before, actual) = {
        let mut s = rig.port.state.lock().unwrap();
        s.shared_flag = true;
        s.change_power = Some((s.power_reads + 2 + cut, 0));
        (s.writes, s.actual)
    };
    let out = rig.request(fan_request(n, mode, 3700)).await;
    assert_eq!(out["result"]["status"], 2, "{out}");
    assert_eq!(writes(rig), before + cut);
    let rows: Vec<u64> = std::iter::once(0).chain(10..10 + 2 * cut as u64).collect();
    assert_eq!(chain(rig, n), rows);
    assert!(rig.storage.pending());
    // The laptop is plugged in again.
    let mut s = rig.port.state.lock().unwrap();
    (s.change_power, s.actual) = (None, actual);
}
/// Request 1 whose setter `n` got no acknowledgement.
async fn unacknowledged(n: usize) -> Rig {
    let rig = fan_rig(BALANCED, 0);
    {
        let mut s = rig.port.state.lock().unwrap();
        s.shared_flag = true;
        s.corrupt_ack = Some(n);
    }
    let out = rig.request(fan_request(1, Some(1), 3700)).await;
    assert_eq!(out["result"]["status"], 2, "{out}");
    assert_eq!(writes(&rig), n);
    assert_eq!(*chain(&rig, 1).last().unwrap(), 8 + 2 * n as u64);
    rig
}
fn cleanup(rig: &Rig) {
    let custody = rig.custody.clone();
    rig.runtime
        .read_cleanup(move |passed, scope| capture_cleanup(custody.clone(), passed, scope));
}
fn reading(of: u8, observed: [[u8; 2]; 2]) -> Value {
    json!({"of": of, "observed": observed})
}

/// Every cut of a manual change whose sent setters were acknowledged closes
/// with a row that repeats the open one and says what was read. OpenBlade
/// then owns the fans: Stop hands them back, and no look sent a setter.
#[tokio::test]
async fn acknowledged_manual_fans_are_owned_and_handed_back() {
    for cut in 1..=3 {
        for selector in [BALANCED, 2, 5] {
            let rig = interrupted(selector, cut).await;
            let (from, written) = (sent(&rig), writes(&rig));
            look(&rig).await;
            assert_eq!(writes(&rig), written, "{cut}");
            // Getters only: both fans, twice.
            let looked: Vec<(u8, u8)> = rig.port.state.lock().unwrap().sent[from..]
                .iter()
                .map(|sent| (sent.0, sent.1))
                .collect();
            assert_eq!(looked, [(13, 0x82); 4], "{cut}");
            // The second reading waits as long as a fan setter is given.
            {
                let state = rig.port.state.lock().unwrap();
                let gap = state.sent_at[from + 2] - state.sent_at[from + 1];
                assert!(gap >= std::time::Duration::from_millis(210), "{gap:?}");
            }
            let rows = request_rows(&rig, 1);
            let [.., open, closed] = rows.as_slice() else {
                panic!("{rows:?}")
            };
            let mut expected = open.clone();
            expected["progress"] = json!(90);
            expected["reconciled"] = reading(9 + 2 * cut as u8, [[selector, 1]; 2]);
            assert_eq!(*closed, expected, "{cut}");
            // Prepared reserved the change and its hand-back at this width.
            let widest = closed.to_string().len() + 1;
            let reserved = rig.files.last_reservation.load(Ordering::Acquire);
            assert!(reserved >= widest * 16, "{reserved} {widest}");
            assert!(!rig.storage.pending() && rig.storage.outstanding_fan());
            // The journal reads the same to a process started from it.
            let reopened = Storage::open(Box::new(rig.files.clone()), SID).unwrap();
            assert!(!reopened.pending() && reopened.outstanding_fan());
            rig.origin.stop();
            rig.stop().await;
            assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2], "{cut}");
            assert_eq!(
                rig.port.state.lock().unwrap().selectors,
                [selector; 2],
                "{cut}"
            );
            assert_eq!(chain(&rig, 1)[2 * cut + 2..], [31, 40, 41, 42, 43, 50]);
            assert!(!rig.storage.outstanding_fan());
        }
    }
}

/// A row that was certainly not stored leaves the last one on disk to decide.
/// Before the first setter that costs the change alone. After one the fans are
/// in doubt until a look reads them, as when the job had stopped there.
#[tokio::test]
async fn a_row_certainly_not_stored_leaves_the_last_row_to_the_look() {
    for (row, sent, closes) in [(0, 0, false), (10, 0, false), (11, 1, false), (12, 1, true)] {
        let rig = fan_rig(BALANCED, 0);
        rig.port.state.lock().unwrap().shared_flag = true;
        rig.files.stores_all_rows_but(Some(row));
        let out = rig.request(fan_request(1, Some(1), 3700)).await;
        rig.files.stores_all_rows_but(None);
        assert_eq!(out["result"]["status"], 2, "{row}: {out}");
        assert_eq!(writes(&rig), sent, "{row}");
        let message = out["result"]["message"].as_str().unwrap();
        assert_eq!(
            message.contains("so it was not applied. Try again."),
            sent == 0,
            "{row}: {message}"
        );
        assert_eq!(rig.storage.pending(), sent != 0, "{row}");
        if sent != 0 {
            look(&rig).await;
            assert_eq!(writes(&rig), sent, "{row}");
            assert_eq!(rig.storage.pending(), !closes, "{row}");
            if !closes {
                assert!(reason(&rig).contains(HELD), "{row}: {}", reason(&rig));
                fans(&rig, [BALANCED; 2], [0; 2]);
                look_again(&rig).await;
            }
        }
        assert!(!rig.storage.pending(), "{row}");
        let next = rig.request(fan_request(2, Some(1), 3700)).await;
        assert_eq!(next["result"]["status"], 1, "{row}: {next}");
        rig.origin.stop();
        rig.stop().await;
    }
}

/// The charger's class does not matter: no look reads the adapter.
#[tokio::test]
async fn a_look_runs_on_every_power_source() {
    for (actual, status) in [(0, 0), (10, 0), (15, 0), (15, 3)] {
        let rig = interrupted(BALANCED, 1).await;
        let reads = {
            let mut s = rig.port.state.lock().unwrap();
            (s.actual, s.power_status) = (actual, status);
            s.power_reads
        };
        look(&rig).await;
        assert!(!rig.storage.pending(), "{actual} {status}");
        assert_eq!(rig.port.state.lock().unwrap().power_reads, reads);
        rig.origin.stop();
        rig.stop().await;
        assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
    }
}

/// Fans that read Automatic end the change whatever its last setter did, and
/// whatever mode they are under. Nothing is left to hand back.
#[tokio::test]
async fn automatic_fans_close_a_change_without_an_owner() {
    for setter in 1..=4 {
        for selector in [BALANCED, 5] {
            let rig = unacknowledged(setter).await;
            fans(&rig, [selector; 2], [0; 2]);
            look(&rig).await;
            let last = fan_rows(&rig).pop().unwrap();
            assert_eq!(last["progress"], 90);
            assert_eq!(
                last["reconciled"],
                reading(8 + 2 * setter as u8, [[selector, 0]; 2])
            );
            assert!(!rig.storage.pending() && !rig.storage.outstanding_fan());
            assert_eq!(writes(&rig), setter);
            // The record's IDs are back in the pool.
            assert!(pinned(&rig).is_empty());
            rig.origin.stop();
            rig.stop().await;
            assert_eq!(writes(&rig), setter);
        }
    }
}

/// A reading that proves no state leaves the row as it is, says what it
/// found, and refuses every later write with those words. The controls say
/// that they stay off from that look on, not before it. A later reading of
/// Automatic fans closes the row and ends that too.
#[tokio::test]
async fn an_unproven_state_stays_open_and_says_why() {
    let cases: [(&str, bool, [u8; 2], [u8; 2]); 6] = [
        ("did not confirm the last fan command", true, [0; 2], [1; 2]),
        ("report different states", false, [0; 2], [1, 0]),
        ("report different states", false, [0, 2], [0; 2]),
        ("did not use", false, [2; 2], [1; 2]),
        ("could not be read reliably", false, [1; 2], [0; 2]),
        ("could not be read reliably", false, [8; 2], [0; 2]),
    ];
    for (says, unacked, selectors, manual) in cases {
        let rig = if unacked {
            unacknowledged(2).await
        } else {
            interrupted(BALANCED, 2).await
        };
        fans(&rig, selectors, manual);
        let (rows, written) = (fan_rows(&rig), writes(&rig));
        assert!(reason(&rig).ends_with(DEFAULT));
        assert_eq!(controls_off(&rig).await, 0, "{says}");
        // A finding is published once.
        let before = published(&rig).await;
        look(&rig).await;
        assert!(reason(&rig).contains(says), "{says}: {}", reason(&rig));
        let found = published(&rig).await;
        assert!(!Arc::ptr_eq(&before, &found), "{says}");
        assert_eq!(controls_off(&rig).await, UNCONFIRMED, "{says}");
        look_again(&rig).await;
        assert!(Arc::ptr_eq(&found, &published(&rig).await), "{says}");
        for refused in [
            rig.request(fan_request(2, Some(0), 3700)).await,
            rig.set(3, value(1, 1)).await,
        ] {
            assert_eq!(refused["result"]["status"], 2, "{says} {refused}");
            let message = refused["result"]["message"].as_str().unwrap();
            assert!(message.contains(says), "{message}");
        }
        assert_eq!((fan_rows(&rig), writes(&rig)), (rows, written), "{says}");
        assert!(rig.storage.pending());
        fans(&rig, [0; 2], [0; 2]);
        look_again(&rig).await;
        assert!(!rig.storage.pending(), "{says}");
        assert!(!Arc::ptr_eq(&found, &published(&rig).await), "{says}");
        assert_eq!(controls_off(&rig).await, 0, "{says}");
        rig.origin.stop();
        rig.stop().await;
        assert_eq!(writes(&rig), written, "{says}");
    }
}

/// Fans that move between the two readings of one look, or do not answer,
/// conclude nothing.
#[tokio::test]
async fn a_reading_that_changes_or_fails_concludes_nothing() {
    // Either fan of the first reading differs, or neither answers.
    for replies in [
        Some([[0, 0], [0, 1], [0, 1], [0, 1]]),
        Some([[0, 1], [0, 0], [0, 1], [0, 1]]),
        None,
    ] {
        let answers = replies.is_some();
        let rig = interrupted(BALANCED, 2).await;
        let rows = fan_rows(&rig);
        {
            let mut s = rig.port.state.lock().unwrap();
            match replies {
                Some(replies) => s.zone_replies = replies.into(),
                None => s.final_read_timeout = true,
            }
        }
        look(&rig).await;
        assert_eq!(fan_rows(&rig), rows, "{answers}");
        assert!(
            reason(&rig).contains("could not be read reliably"),
            "{answers} {}",
            reason(&rig)
        );
        rig.port.state.lock().unwrap().final_read_timeout = false;
        look_again(&rig).await;
        assert!(!rig.storage.pending(), "{answers}");
    }
}

/// Manual fans under Custom are read with their two levels, as every Custom
/// state is, and levels that cannot be read conclude nothing.
#[tokio::test]
async fn custom_fans_are_read_with_their_levels() {
    for (levels, closes) in [([1, 1], true), ([9, 1], false)] {
        let rig = unacknowledged(1).await;
        fans(&rig, [4; 2], [0; 2]);
        rig.port.state.lock().unwrap().custom_levels = levels;
        let from = sent(&rig);
        look(&rig).await;
        assert_eq!(rig.storage.pending(), !closes, "{levels:?}");
        let levels_read = rig.port.state.lock().unwrap().sent[from..]
            .iter()
            .filter(|sent| sent.1 == 0x87)
            .count();
        assert_eq!(levels_read, if closes { 2 } else { 1 });
    }
}

/// A notice at any check of a look ends it: either the row was already
/// written, or nothing is, no reason is given, and the next look closes it.
/// No setter is sent either way.
#[tokio::test]
async fn a_notice_during_a_look_writes_and_says_nothing() {
    let (mut before, mut after) = (0, 0);
    for skip in 0.. {
        let rig = interrupted(BALANCED, 1).await;
        let (rows, written) = (fan_rows(&rig), writes(&rig));
        rig.custody.notice_skip.store(skip, Ordering::Release);
        *rig.custody.notice_during_authorize.lock().unwrap() = Some((14, 8, None));
        look(&rig).await;
        let reached = rig
            .custody
            .notice_during_authorize
            .lock()
            .unwrap()
            .is_none();
        *rig.custody.notice_during_authorize.lock().unwrap() = None;
        assert_eq!(writes(&rig), written, "{skip}");
        if rig.storage.pending() {
            before += 1;
            assert!(reached);
            assert_eq!(fan_rows(&rig), rows, "{skip}");
            assert!(reason(&rig).ends_with(DEFAULT), "{skip} {}", reason(&rig));
            look_again(&rig).await;
        } else if reached {
            after += 1;
        }
        assert!(
            !rig.storage.pending() && rig.storage.outstanding_fan(),
            "{skip}"
        );
        assert_eq!(fan_rows(&rig).len(), rows.len() + 1);
        if !reached {
            break;
        }
    }
    // Every exchange has its own check, and the row's comes last.
    assert!(before > 8, "{before} {after}");
}

/// A competing controller that a look meets, before it or during it, may have
/// set the fans: from then on manual fans prove no owner, and the row closes
/// only on Automatic ones. A later process finds the row open, and settles
/// none.
#[tokio::test]
async fn a_change_a_competing_controller_met_closes_only_as_automatic() {
    for during in [false, true] {
        let rig = interrupted(BALANCED, 1).await;
        let (rows, written) = (fan_rows(&rig), writes(&rig));
        if during {
            // The controller appears at the look's fourth admission check.
            rig.custody.refuse_at.store(4, Ordering::Release);
            let settle = rig.source.lock().await.settle_fans().unwrap();
            let appear = std::future::poll_fn(|_| {
                if rig.custody.fresh_refuse.load(Ordering::Acquire) {
                    rig.custody.controller.store(true, Ordering::Release);
                }
                std::task::Poll::<()>::Pending
            });
            tokio::select! {
                biased;
                () = appear => unreachable!(),
                looked = rig.held(HeldClock::Keep, settle) => looked.unwrap(),
            }
            rig.custody.fresh_refuse.store(false, Ordering::Release);
        } else {
            rig.custody.controller.store(true, Ordering::Release);
            look(&rig).await;
        }
        assert!(rig.custody.controller.load(Ordering::Acquire), "{during}");
        assert!(reason(&rig).ends_with(DEFAULT), "{during}");
        assert_eq!(controls_off(&rig).await, 0, "{during}");
        // It is gone, and both fans read manual under the change's mode.
        rig.custody.controller.store(false, Ordering::Release);
        look_again(&rig).await;
        assert_eq!(fan_rows(&rig), rows, "{during}");
        assert!(reason(&rig).contains("another Razer controller"));
        assert!(reason(&rig).ends_with(HELD));
        assert_eq!(controls_off(&rig).await, UNCONFIRMED, "{during}");
        let refused = rig.request(fan_request(2, Some(0), 3700)).await;
        assert_eq!(refused["result"]["status"], 2, "{refused}");
        let later = Storage::open(Box::new(rig.files.clone()), SID).unwrap();
        assert!(later.pending() && later.row_left_open(), "{during}");
        fans(&rig, [BALANCED; 2], [0; 2]);
        look_again(&rig).await;
        assert!(!rig.storage.pending() && !rig.storage.outstanding_fan());
        assert_eq!(controls_off(&rig).await, 0, "{during}");
        rig.origin.stop();
        rig.stop().await;
        assert_eq!(writes(&rig), written, "{during}");
    }
}

/// Controller detection that names no controller delays the look only.
#[cfg(feature = "service-lighting-restore-v1")]
#[tokio::test]
async fn incomplete_controller_detection_only_delays_the_look() {
    let rig = interrupted(BALANCED, 1).await;
    rig.custody
        .controller_warning
        .store(true, Ordering::Release);
    rig.custody.controller.store(true, Ordering::Release);
    let from = sent(&rig);
    look(&rig).await;
    assert_eq!(sent(&rig), from);
    rig.custody.controller.store(false, Ordering::Release);
    look_again(&rig).await;
    assert!(!rig.storage.pending() && rig.storage.outstanding_fan());
}

/// A store, user or device custody that is not the interrupted change's own
/// gets no look. None of them comes back while the process runs, so the
/// controls say at once that they stay off, and publish it once.
#[tokio::test]
async fn a_look_needs_the_admission_and_custody_of_the_change() {
    for changed in ["authentication", "generation", "store"] {
        let rig = interrupted(BALANCED, 1).await;
        let (rows, from) = (fan_rows(&rig), sent(&rig));
        let generation = rig.custody.generation.load(Ordering::Acquire);
        let (own, other) = match changed {
            "authentication" => ((1, generation, false), (99, generation, false)),
            "generation" => ((1, generation, false), (1, generation + 1, false)),
            _ => ((1, generation, false), (1, generation, true)),
        };
        let set = |(authentication, generation, store)| {
            rig.custody
                .authentication
                .store(authentication, Ordering::Release);
            rig.custody.generation.store(generation, Ordering::Release);
            rig.custody.other_storage.store(store, Ordering::Release);
        };
        assert_eq!(controls_off(&rig).await, 0, "{changed}");
        set(other);
        look(&rig).await;
        assert_eq!(controls_off(&rig).await, UNCONFIRMED, "{changed}");
        let said = published(&rig).await;
        look_again(&rig).await;
        assert!(Arc::ptr_eq(&said, &published(&rig).await), "{changed}");
        set(own);
        assert_eq!((fan_rows(&rig), sent(&rig)), (rows, from), "{changed}");
        assert!(reason(&rig).ends_with(DEFAULT), "{changed}");
        look_again(&rig).await;
        assert!(!rig.storage.pending(), "{changed}");
        assert_eq!(controls_off(&rig).await, 0, "{changed}");
    }
}

/// A look runs at once, and again only after the pace. Without an open row
/// nothing is read or published.
#[tokio::test]
async fn looks_are_paced_and_need_an_open_row() {
    let rig = unacknowledged(2).await;
    let from = sent(&rig);
    look(&rig).await;
    assert_eq!(sent(&rig), from + 4);
    look(&rig).await;
    assert_eq!(sent(&rig), from + 4);
    look_again(&rig).await;
    assert_eq!(sent(&rig), from + 8);
    fans(&rig, [0; 2], [0; 2]);
    look_again(&rig).await;
    assert!(!rig.storage.pending());
    let (from, closed) = (sent(&rig), published(&rig).await);
    look_again(&rig).await;
    assert_eq!(sent(&rig), from);
    assert!(Arc::ptr_eq(&closed, &published(&rig).await));
}

/// A look dropped after its job closed the row, as at its bound, leaves the
/// owner to the next tick, which reads nothing more.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn a_look_dropped_after_its_row_still_makes_the_owner() {
    // Where a completed change reads back after its last setter.
    let rig = fan_rig(BALANCED, 0);
    let out = rig.request(fan_request(1, Some(1), 3700)).await;
    assert_eq!(out["result"]["status"], 1, "{out}");
    let last = {
        let s = rig.port.state.lock().unwrap();
        s.sent.iter().rposition(|sent| (sent.0, sent.1) == (13, 1))
    };
    rig.stop().await;
    let rig = fan_rig(BALANCED, 0);
    let past = crate::service_frame::RECONCILE_BUDGET * 2;
    rig.port.state.lock().unwrap().exchange_stall = vec![(last.unwrap() + 2, past)];
    let out = rig.request(fan_request(1, Some(1), 3700)).await;
    assert_eq!(out["result"]["status"], 2, "{out}");
    assert_eq!(*chain(&rig, 1).last().unwrap(), 17);
    let owns = || {
        let desired = saved_fan(&rig.storage, 0).unwrap();
        rig.runtime.owns_exact_fans(SID, 7, 0, desired.as_ref())
    };
    let settle = rig.source.lock().await.settle_fans().unwrap();
    let closed = std::future::poll_fn(|_| {
        if rig.storage.pending() {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    });
    tokio::select! {
        biased;
        () = closed => {}
        looked = rig.held(HeldClock::Keep, settle) => panic!("{looked:?}"),
    }
    assert_eq!(*chain(&rig, 1).last().unwrap(), 90);
    super::thermal_policy::observed(&rig, 1).await;
    assert!(!owns());
    let from = sent(&rig);
    look(&rig).await;
    assert!(owns());
    look(&rig).await;
    assert_eq!(sent(&rig), from);
    rig.origin.stop();
    rig.stop().await;
    assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
}

/// A change over fans OpenBlade already owned replaces that owner: the row
/// closes under the new request, and Stop hands back under it alone.
#[tokio::test]
async fn an_interrupted_change_over_an_owner_takes_its_place() {
    let rig = fan_rig(BALANCED, 0);
    rig.port.state.lock().unwrap().shared_flag = true;
    let owner = rig.request(fan_request(1, Some(1), 3000)).await;
    assert_eq!(owner["result"]["status"], 1, "{owner}");
    let owners = pinned(&rig);
    assert!(!owners.is_empty());
    interrupt(&rig, 2, Some(1), 1).await;
    look(&rig).await;
    assert_eq!(chain(&rig, 2), [0, 10, 11, 90]);
    // The new change's rows, and the replaced owner's own hand-back.
    let width = |mut row: Value| {
        row["reconciled"] = reading(11, [[0, 1]; 2]);
        row.to_string().len() + 1
    };
    let [new, old] = [2, 1].map(|n| width(request_rows(&rig, n).pop().unwrap()));
    let reserved = rig.files.last_reservation.load(Ordering::Acquire);
    assert!(reserved >= new * 12 + old * 6, "{reserved} {new} {old}");
    assert!(rig.storage.outstanding_fan());
    // Only the new owner's IDs are held.
    let held = pinned(&rig);
    assert!(owners.iter().all(|id| !held.contains(id)) && !held.is_empty());
    rig.origin.stop();
    rig.stop().await;
    assert_eq!(chain(&rig, 2), [0, 10, 11, 90, 31, 40, 41, 42, 43, 50]);
    assert_eq!(*chain(&rig, 1).last().unwrap(), 30);
}

/// A return to Automatic cut after its first setter: one flag for both fans
/// means they are back, and the earlier owner ends with it. Fans still
/// manual stay open, since the return began.
#[tokio::test]
async fn an_interrupted_return_ends_the_owner_only_on_automatic_fans() {
    for returned in [true, false] {
        let rig = fan_rig(BALANCED, 0);
        rig.port.state.lock().unwrap().shared_flag = true;
        let owner = rig.request(fan_request(1, Some(1), 3000)).await;
        assert_eq!(owner["result"]["status"], 1, "{owner}");
        interrupt(&rig, 2, Some(0), 1).await;
        if !returned {
            fans(&rig, [0; 2], [1; 2]);
        }
        look(&rig).await;
        assert_eq!(rig.storage.pending(), !returned);
        if returned {
            assert!(!rig.storage.outstanding_fan());
            let written = writes(&rig);
            rig.origin.stop();
            rig.stop().await;
            assert_eq!(writes(&rig), written);
        } else {
            assert!(reason(&rig).contains("did not finish returning to Automatic"));
            assert!(reason(&rig).ends_with(HELD));
        }
    }
}

/// The owner a look proves takes the next requests as any owner does.
#[tokio::test]
async fn a_settled_owner_is_replaced_and_returned_by_later_requests() {
    for (mode, rows) in [(Some(1), 30), (Some(0), 50), (None, 50)] {
        let rig = interrupted(BALANCED, 1).await;
        look(&rig).await;
        let out = rig.request(fan_request(2, mode, 4000)).await;
        assert_eq!(out["result"]["status"], 1, "{mode:?} {out}");
        assert_eq!(*chain(&rig, 2).last().unwrap(), rows, "{mode:?}");
        assert_eq!(rig.storage.outstanding_fan(), rows == 30);
        rig.origin.stop();
        rig.stop().await;
        assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
    }
}

/// Saved overrides that something else changed quarantine the store, which
/// then closes nothing.
#[tokio::test]
async fn a_quarantined_store_closes_nothing() {
    let rig = interrupted(BALANCED, 1).await;
    let rows = fan_rows(&rig);
    let mut document = rig.files.document("manual-overrides.json");
    document["overrides"]["fans"] = Value::Null;
    rig.files.put("manual-overrides.json", document);
    look(&rig).await;
    let from = sent(&rig);
    look_again(&rig).await;
    assert_eq!((fan_rows(&rig), sent(&rig)), (rows, from));
    assert!(rig.storage.pending());
    assert_eq!(controls_off(&rig).await, UNCONFIRMED);
}

/// A row that cannot be appended fences the store as any row does: nothing
/// is claimed, no later look runs over it, and the controls say that they stay
/// off.
#[tokio::test]
async fn a_row_that_cannot_be_written_claims_nothing() {
    let rig = interrupted(BALANCED, 1).await;
    let rows = fan_rows(&rig);
    rig.files.fail.store(true, Ordering::Release);
    look(&rig).await;
    assert_eq!(fan_rows(&rig), rows);
    assert!(rig.storage.pending());
    assert_eq!(controls_off(&rig).await, UNCONFIRMED);
    let from = sent(&rig);
    look_again(&rig).await;
    assert_eq!(sent(&rig), from);
    rig.origin.stop();
    assert!(rig.drain().await.is_err());
    assert_eq!(rig.port.state.lock().unwrap().fans, [1; 2]);
}

/// Stop with no tick before it looks once itself, under the Service's own
/// cleanup admission, and then hands back what it proved. Without that
/// admission, or without a proof, the row stays and Stop says so.
#[tokio::test]
async fn stop_looks_before_it_refuses() {
    for (composed, user) in [(true, true), (true, false), (false, true)] {
        let rig = interrupted(BALANCED, 1).await;
        if composed {
            cleanup(&rig);
        }
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        rig.custody.current_console.store(user, Ordering::Release);
        rig.origin.stop();
        let stopped = rig.drain().await;
        assert_eq!(stopped.is_ok(), composed, "{stopped:?}");
        if composed {
            assert_eq!(
                chain(&rig, 1),
                [0, 10, 11, 90, 31, 40, 41, 42, 43, 50],
                "{user}"
            );
            assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
        } else {
            assert_eq!(chain(&rig, 1), [0, 10, 11]);
        }
    }
    let rig = unacknowledged(1).await;
    cleanup(&rig);
    rig.origin.stop();
    assert_eq!(
        rig.drain().await.unwrap_err().to_string(),
        "Fan submission remains unresolved at Stop."
    );
    assert_eq!((chain(&rig, 1), writes(&rig)), (vec![0, 10], 1));
}

/// A hand-back whose setter got no acknowledgement is looked at once more:
/// Automatic fans finish Stop, and any other state keeps the row and the
/// refusal. The setter is not sent again.
#[tokio::test]
async fn stop_confirms_an_interrupted_hand_back_by_reading() {
    for shared in [true, false] {
        let rig = fan_rig(BATTERY_SAVER, 0);
        cleanup(&rig);
        let owner = rig.request(fan_request(1, Some(1), 3700)).await;
        assert_eq!(owner["result"]["status"], 1, "{owner}");
        let written = writes(&rig);
        {
            let mut s = rig.port.state.lock().unwrap();
            s.shared_flag = shared;
            s.corrupt_ack = Some(written + 1);
        }
        rig.origin.stop();
        let stopped = rig.drain().await;
        assert_eq!(stopped.is_ok(), shared, "{stopped:?}");
        assert_eq!(writes(&rig), written + 1);
        let last = fan_rows(&rig).pop().unwrap();
        if shared {
            assert_eq!(last["reconciled"], reading(40, [[BATTERY_SAVER, 0]; 2]));
            assert!(!rig.storage.outstanding_fan());
        } else {
            assert_eq!(last["progress"], 40);
            assert!(reason(&rig).contains("report different states"));
        }
    }
}
