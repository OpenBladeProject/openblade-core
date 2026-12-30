//! Owned HyperBoost with the cooling pad (`hyperboost::pad`): the path the
//! pad selects, its check before each setter, and the one exit after it left.
//! The laptop's fixture and a model pad on its own thread run side by side,
//! and the origin tick drives the exit.
use super::*;
use crate::{
    cooling_pad::{
        mirror::Tap,
        pad_model::{Disk, Handle},
        runtime::Connection,
    },
    installed::readiness::{
        cooling_pad::tests::{World, composed},
        thermal_mutation::{HyperBoostCleanupExit as Exit, Pad, PadSession as Session},
    },
};
use beside_the_keyboard::{keyboard_tick, prepared};

const ENTERED: &str = "HyperBoost is active. Keep the supported cooling pad connected.";
const CONNECT: &str = "Connect the supported cooling pad before enabling HyperBoost.";

/// Composes a model pad over `rig`, connected.
fn compose_pad(rig: &Rig) -> Handle {
    let pad = Handle::default();
    let world = World::new(SID, USER.session);
    let composed = composed(&world, &pad, &Disk::default(), Tap::default());
    rig.runtime
        .compose_cooling_pad(composed, &MailboxSource::Reader(rig.reader.clone()));
    observe(rig, Pad::Present);
    pad
}
/// A rig whose user's startup reconciliation ran, with the cleanup admission
/// wired and a pad connected.
async fn with_pad() -> (Rig, Handle) {
    let rig = applied_game().await;
    cleanup(&rig);
    let pad = compose_pad(&rig);
    (rig, pad)
}

/// What HyperBoost's own observation finds.
fn observe(rig: &Rig, pad: Pad) {
    *rig.hyperboost.pad.lock().unwrap() = pad;
}

async fn owned_with_pad() -> (Rig, Handle) {
    let (rig, pad) = with_pad().await;
    let entered = hyperboost(&rig, 1, true).await;
    assert_eq!(
        entered["result"],
        json!({"status":1,"message":ENTERED}),
        "{entered}"
    );
    assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);
    assert!(owns(&rig));
    (rig, pad)
}
/// `owned_with_pad` once both observations find the pad gone.
async fn owned_without_pad() -> (Rig, Handle) {
    let (rig, pad) = owned_with_pad().await;
    pad_leaves(&rig, &pad).await;
    (rig, pad)
}

/// The pad's own backend finds it in `connection`.
async fn report_pad(rig: &Rig, pad: &Handle, connection: Connection) {
    pad.pad().connection = connection;
    rig.request(json!({"operation":"readCoolingPadStatus","version":95,"requestId":"aaaaaaaa-bbbb-cccc-dddd-0000000000aa"}))
        .await;
    let shared = rig.runtime.cooling_pad().unwrap().shared().status();
    assert_eq!(shared.connection, connection);
}
async fn pad_leaves(rig: &Rig, pad: &Handle) {
    report_pad(rig, pad, Connection::Absent).await;
    observe(rig, Pad::Absent);
}

fn due(rig: &Rig) -> Option<Instant> {
    let session = rig.runtime.pad_session_for_tests().borrow();
    session.as_ref().map(|session| session.due)
}
/// Ends the pause between two attempts, where there is a session to end, but
/// not the wait after one the device did not answer.
fn end_retry_pause(rig: &Rig) {
    if let Some(session) = &mut *rig.runtime.pad_session_for_tests().borrow_mut() {
        session.due = Instant::now();
    }
}
/// Ends both.
fn make_due(rig: &Rig) {
    end_retry_pause(rig);
    if let Some(session) = &mut *rig.runtime.pad_session_for_tests().borrow_mut() {
        session.spacing = Default::default();
    }
}
/// The next tick after the pause between two attempts.
async fn retried(rig: &Rig) {
    make_due(rig);
    tick(rig).await;
}
/// Later ticks write nothing more.
async fn assert_done(rig: &Rig, case: &str) {
    let (rows, before) = (journal(rig).len(), writes(rig));
    for _ in 0..3 {
        rig.custody.lifecycle.ingress(SESSION_CHANGE, UNLOCK);
        age(rig, pace());
        retried(rig).await;
    }
    assert_eq!(due(rig), None, "{case}");
    assert_eq!(writes(rig), before, "{case}");
    assert_eq!(journal(rig).len(), rows, "{case}");
}
fn clear_hooks(rig: &Rig) {
    let mut state = rig.port.state.lock().unwrap();
    state.before_write = None;
    state.on_power = None;
    drop(state);
    *rig.hyperboost.on_gate_scan.lock().unwrap() = None;
}
/// The latest publication, as no request has asked for a newer one.
async fn published(rig: &Rig) -> Value {
    let publications = rig.source.lock().await.publications().unwrap();
    let active = publications.borrow().active.clone();
    json!({"status": active})
}
/// The diagnostics lines about a pad that left, as (status, exited).
#[cfg(feature = "service-diagnostics-export-v1")]
fn history(rig: &Rig) -> Vec<(String, bool)> {
    let results = rig.runtime.diagnostic_history().snapshot().unwrap().results;
    results
        .iter()
        .filter_map(|result| {
            let detail = result.detail.as_deref()?;
            detail
                .contains("cooling pad was disconnected")
                .then(|| (result.status.clone(), detail.contains("exited")))
        })
        .collect()
}

#[tokio::test]
async fn an_entry_on_the_pad_path_needs_the_pad_at_every_setter() {
    for (later, sent) in [(vec![Pad::Absent], 0), (vec![Pad::Present, Pad::Absent], 1)] {
        let (rig, _pad) = with_pad().await;
        let before = writes(&rig);
        {
            let mut script = rig.hyperboost.script.lock().unwrap();
            // The request's own observation, then one for each setter.
            script.push_back(Pad::Present);
            script.extend(later);
        }
        let result = hyperboost(&rig, 1, true).await;
        assert_eq!(result["result"]["status"], 2, "{result}");
        assert_eq!(writes(&rig) - before, sent, "{result}");
        assert_eq!(pending(&rig), sent > 0);
        assert_eq!(due(&rig), None, "an entry that failed left a session");
        if sent == 0 {
            assert_eq!(result["result"]["message"], CONNECT);
        }
        // Stop reports the entry the second setter's refusal left open.
        let drained = rig.drain().await;
        assert_eq!(drained.is_err(), sent > 0, "{drained:?}");
        rig.source.lock().await.confirm_drained().unwrap();
    }
}

/// Managed `ObserveAsync` (`coolingPadExitAttemptGeneration`): a confirmed
/// absence exits once. A pad that is back, or a scan that failed, writes
/// nothing. The Balanced step before the saved Performance is needed: the
/// cleanup admission names no console user, so it may resolve no saved
/// intent. The same tick's reconciliation applies it.
#[tokio::test]
async fn a_pad_that_left_ends_the_session_it_was_needed_for() {
    let (rig, pad) = owned_with_pad().await;
    let rows = journal(&rig).len();
    let before = writes(&rig);
    // Both observations must find it gone.
    retried(&rig).await;
    observe(&rig, Pad::Absent);
    retried(&rig).await;
    assert_eq!(writes(&rig), before);
    report_pad(&rig, &pad, Connection::Absent).await;
    for found in [Pad::ObservationFailed, Pad::Present] {
        observe(&rig, found);
        retried(&rig).await;
        assert_left_owned(&rig, before, rows);
        assert!(due(&rig).is_some_and(|due| due > Instant::now()));
    }
    observe(&rig, Pad::Absent);
    // Not before the pause after the last attempt ended.
    tick(&rig).await;
    assert_left_owned(&rig, before, rows);
    let from = sent(&rig);
    retried(&rig).await;
    assert_eq!(
        mode_setters(&rig, from)[..2],
        BALANCED_PAIR.map(|p| p.to_vec())
    );
    let exit = rows_after(&rig, rows);
    assert_eq!(exit[..6], EXIT_ROWS);
    assert_eq!(exit.last(), Some(&(2, 5)), "{exit:?}");
    assert_eq!(writes(&rig), before + 4);
    assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2]);
    let status = published(&rig).await;
    assert!(hyperboost_off(&status), "{status}");
    assert_eq!(performance(&status), 2);
    #[cfg(feature = "service-diagnostics-export-v1")]
    assert_eq!(history(&rig), [("Applied".into(), true)]);
    assert!(!owns(&rig) && !pending(&rig));
    assert_eq!(owed(&rig), None);
    assert_done(&rig, "applied").await;
    rig.stop().await;
}

/// The exit to Balanced names no console user, so the fans are returned as the
/// preset is: by the same tick's reconciliation, saved manual fans included.
#[tokio::test]
async fn a_pad_that_left_returns_the_saved_manual_fans() {
    let (rig, pad) = owned_with_pad().await;
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    profiles["applicationProfiles"][0]["overrides"]["pluggedIn"]["fans"] = json!(1);
    let saved = rig.request(update(4, &profiles)).await;
    assert_eq!(saved["success"], true, "{saved}");
    assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);
    pad_leaves(&rig, &pad).await;
    let (rows, from) = (journal(&rig).len(), sent(&rig));
    retried(&rig).await;
    assert_eq!(
        mode_setters(&rig, from),
        [
            BALANCED_PAIR.map(|p| p.to_vec()).to_vec(),
            vec![vec![1, 1, 2, 0], vec![1, 2, 2, 0]],
            vec![vec![1, 1, 2, 1], vec![1, 2, 2, 1]],
        ]
        .concat()
    );
    assert_eq!(rows_after(&rig, rows)[..6], EXIT_ROWS);
    assert_eq!(journal(&rig).last().unwrap()["progress"], 30);
    assert_eq!(rig.port.state.lock().unwrap().fans, [1; 2]);
    assert!(!owns(&rig) && !pending(&rig));
    assert_eq!(owed(&rig), None);
    rig.origin.stop();
    let _ = rig.source.lock().await.drain().await;
}

/// Managed's exit reads no console session, so a locked one exits too, where
/// no capture of the console user would authorize. The status shows it at
/// once. The laptop stays in Balanced, since the saved intent needs that
/// user's own admission, and the unlock applies it once.
#[tokio::test]
async fn a_locked_session_exits_and_the_unlock_reapplies_once() {
    let (rig, pad) = owned_with_pad().await;
    report_pad(&rig, &pad, Connection::Absent).await;
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    session(&rig, LOCK);
    tick(&rig).await;
    observe(&rig, Pad::Absent);
    let (rows, from) = (journal(&rig).len(), sent(&rig));
    retried(&rig).await;
    assert_eq!(mode_setters(&rig, from), BALANCED_PAIR.map(|p| p.to_vec()));
    assert_eq!(rows_after(&rig, rows), EXIT_ROWS);
    assert!(!owns(&rig));
    let status = published(&rig).await;
    assert!(hyperboost_off(&status), "{status}");
    assert_eq!(performance(&status), 1);
    let locked = writes(&rig);
    for _ in 0..3 {
        age(&rig, pace());
        retried(&rig).await;
    }
    assert_eq!(writes(&rig), locked);
    assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
    assert!(owed(&rig).is_some());
    session(&rig, UNLOCK);
    tick(&rig).await;
    assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2]);
    assert_eq!(owed(&rig), None);
    assert_done(&rig, "unlocked").await;
    rig.stop().await;
}

/// A lock inside the exit moves only the lifecycle epoch, which fences every
/// ordinary write and leaves the exit admitted, at any of its adapter readings.
#[tokio::test]
async fn a_lock_inside_the_exit_leaves_it_admitted() {
    for at in 1..=3 {
        let (rig, _pad) = owned_without_pad().await;
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        let rows = journal(&rig).len();
        at_power_read(&rig, at, |custody| {
            custody.console_locked.store(true, Ordering::Release);
            custody.lifecycle.ingress(SESSION_CHANGE, LOCK);
        });
        retried(&rig).await;
        clear_hooks(&rig);
        assert_eq!(rows_after(&rig, rows), EXIT_ROWS, "{at}");
        assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2], "{at}");
        rig.stop().await;
    }
}

/// Only the exit for a pad that left depends on the pad: Stop and a suspend
/// exit with it connected, and scan nothing.
#[tokio::test]
async fn the_other_boundaries_observe_no_pad() {
    for suspended in [true, false] {
        let (rig, _pad) = owned_with_pad().await;
        let (rows, scans) = (
            journal(&rig).len(),
            rig.hyperboost.observations.load(Ordering::Acquire),
        );
        if suspended {
            suspend(&rig);
            keyboard_tick(&rig).await;
        } else {
            stop(&rig).await.unwrap();
        }
        assert_eq!(rows_after(&rig, rows), EXIT_ROWS, "{suspended}");
        let scanned = rig.hyperboost.observations.load(Ordering::Acquire) - scans;
        assert_eq!(scanned, 0, "{suspended}");
    }
}

/// Managed: absence is a pre-write condition of a pad-less entry, not a
/// dependency of its session, and nothing else needs the pad.
#[tokio::test]
async fn a_session_without_the_pad_does_not_end_when_the_pad_is_absent() {
    let (rig, pad) = owned_with_pad().await;
    assert_eq!(hyperboost(&rig, 2, false).await["result"]["status"], 1);
    observe(&rig, Pad::Absent);
    assert_eq!(hyperboost(&rig, 3, true).await["result"]["status"], 1);
    let before = writes(&rig);
    report_pad(&rig, &pad, Connection::Absent).await;
    retried(&rig).await;
    assert_eq!(writes(&rig), before);
    assert!(owns(&rig));
    assert_eq!(hyperboost(&rig, 4, false).await["result"]["status"], 1);
    rig.stop().await;
}

/// The path is this process's memory, and the exit admits only this process's
/// entry whatever that memory says, as a display-off's does. An earlier one's
/// stays on, and its Stop still ends it.
#[tokio::test]
async fn an_entry_of_an_earlier_process_is_left_on() {
    // Without a cleanup admission its Stop leaves HyperBoost on.
    let entered = applied_game().await;
    let _pad = compose_pad(&entered);
    let entry = hyperboost(&entered, 1, true).await;
    assert_eq!(entry["result"]["message"], ENTERED, "{entry}");
    let files = entered.files.clone();
    entered.stop_in_hyperboost().await;
    let rig = restarted_at(files, SELECTOR_HYPERBOOST).await;
    rig.custody.generation.store(8, Ordering::Release);
    let pad = compose_pad(&rig);
    pad_leaves(&rig, &pad).await;
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    assert_eq!(due(&rig), None);
    tick(&rig).await;
    assert_left_owned(&rig, before, rows);
    rig.runtime.pad_session_for_tests().replace(Some(Session {
        entry: rig.storage.hyperboost_owner().unwrap().request,
        due: Instant::now(),
        spacing: Default::default(),
    }));
    tick(&rig).await;
    assert_eq!(due(&rig), None);
    assert_left_owned(&rig, before, rows);
    stop(&rig).await.unwrap();
    assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
}

/// A refusal sent nothing, so the attempt is not spent: once its cause is gone
/// the exit runs. Asking for an active HyperBoost again keeps the session's
/// path.
#[tokio::test]
async fn a_refused_exit_is_tried_again() {
    let cases: [(&str, Arrange); 6] = [
        ("unclassified power", NO_EXIT_CLASS[0].1),
        ("battery under Windows AC", NO_EXIT_CLASS[1].1),
        ("competing controller", |rig| {
            rig.custody.controller.store(true, Ordering::Release);
        }),
        ("managed journal pending", |rig| {
            *rig.hyperboost.journal.lock().unwrap() = Some(Some(managed_journal(1)));
        }),
        ("managed journal unreadable", |rig| {
            *rig.hyperboost.journal.lock().unwrap() = None;
        }),
        ("a device too slow for the window", |rig| {
            rig.port.state.lock().unwrap().latency = Some(Duration::from_millis(900));
        }),
    ];
    for (case, arrange) in cases {
        let (rig, pad) = owned_with_pad().await;
        let again = hyperboost(&rig, 2, true).await;
        assert_eq!(again["result"]["status"], 1, "{again}");
        pad_leaves(&rig, &pad).await;
        arrange(&rig);
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        retried(&rig).await;
        assert_left_owned(&rig, before, rows);
        assert!(due(&rig).is_some_and(|due| due > Instant::now()), "{case}");
        {
            let mut state = rig.port.state.lock().unwrap();
            state.actual = 15;
            state.windows_on_battery = None;
            state.latency = None;
        }
        rig.custody.controller.store(false, Ordering::Release);
        *rig.hyperboost.journal.lock().unwrap() = Some(None);
        retried(&rig).await;
        assert_eq!(rows_after(&rig, rows)[..6], EXIT_ROWS, "{case}");
        assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2], "{case}");
        assert!(!owns(&rig), "{case}");
        assert_eq!(due(&rig), None, "{case}");
        rig.stop().await;
    }
}

/// A pending GPU clock confirmation fences the exit before its first row, and
/// the attempt is not spent.
#[cfg(feature = "service-gpu-clock-tuning-v1")]
#[tokio::test]
async fn a_pending_gpu_confirmation_holds_the_exit() {
    use crate::installed::readiness::tests::mutation::gpu_clock_tuning::{
        compose, leave_uncertain,
    };
    let (rig, pad) = owned_with_pad().await;
    let fake = crate::installed::readiness::gpu_clock_offsets::fake::Fake::new(0, 0);
    let lane = compose(&rig, &fake, Arc::default());
    leave_uncertain(&rig, &lane, &fake);
    fake.with(|d| d.queries_fail = true);
    pad_leaves(&rig, &pad).await;
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    retried(&rig).await;
    assert_left_owned(&rig, before, rows);
    assert!(due(&rig).is_some());
    rig.stop_in_hyperboost().await;
}

/// The laptop and the pad often lose power together. Whichever is noticed
/// first, HyperBoost is exited once: by the pad's exit, after which the
/// battery's saved intent is applied, or by the battery boundary's.
#[tokio::test]
async fn an_unplug_beside_the_pad_exits_once() {
    for pad_first in [true, false] {
        let case = format!("pad first: {pad_first}");
        let (rig, pad) = owned_with_pad().await;
        let (rows, from) = (journal(&rig).len(), sent(&rig));
        if pad_first {
            pad_leaves(&rig, &pad).await;
        }
        unplug(&rig);
        retried(&rig).await;
        assert!(!owns(&rig) && !pending(&rig), "{case}");
        let exit = mode_setters(&rig, from);
        assert_eq!(exit[..2], BALANCED_PAIR.map(|p| p.to_vec()), "{case}");
        if pad_first {
            assert_eq!(rows_after(&rig, rows)[..6], EXIT_ROWS, "{case}");
        } else {
            pad_leaves(&rig, &pad).await;
        }
        assert_eq!(
            performance(&rig.get().await),
            &saved_battery_performance(&rig),
            "{case}"
        );
        assert_done(&rig, &case).await;
        rig.stop().await;
    }
}

/// Active work that outlasts the exit's own deadline leaves nothing sent, so the
/// exit is tried again as after a refusal.
#[tokio::test]
async fn an_exit_without_time_is_tried_again() {
    let (rig, _pad) = owned_without_pad().await;
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    let active = rig.reader.hold_operations();
    tokio::time::pause();
    assert!(!rig.runtime.leave_without_pad(&mailbox).await.unwrap());
    assert!(due(&rig).is_some_and(|due| due > Instant::now()));
    tokio::time::resume();
    drop(active);
    assert_left_owned(&rig, before, rows);
    retried(&rig).await;
    assert_eq!(rows_after(&rig, rows)[..6], EXIT_ROWS);
    assert!(!owns(&rig));
    rig.stop().await;
}

/// An exit is time the Service ran: one that takes most of the gap a sleep is
/// told by, after a tick that already did, still lets the application lease
/// expire.
#[tokio::test]
async fn a_slow_exit_is_no_sleep() {
    let short = crate::installed::readiness::thermal_mutation::Runtime::lifecycle_sleep_gap()
        - std::time::Duration::from_secs(1);
    let (rig, _pad) = owned_without_pad().await;
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    age(&rig, short);
    rig.runtime.expire_application_lease();
    assert!(rig.runtime.leave_without_pad(&mailbox).await.unwrap());
    age(&rig, short);
    tick(&rig).await;
    assert_eq!(performance(&rig.get().await), 1);
    rig.stop().await;
}

/// A request that holds the mutation gate defers the attempt: the session and
/// its due time stay as they are, and the next tick exits.
#[tokio::test]
async fn a_busy_mutation_gate_defers_the_attempt() {
    let (rig, _pad) = owned_without_pad().await;
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    let session = rig.runtime.pad_session_for_tests().borrow().clone();
    assert!(session.is_some());
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    let request = rig.runtime.hold_mutation_gate();
    assert!(!rig.runtime.leave_without_pad(&mailbox).await.unwrap());
    drop(request);
    assert_eq!(*rig.runtime.pad_session_for_tests().borrow(), session);
    assert_left_owned(&rig, before, rows);
    tick(&rig).await;
    assert_eq!(rows_after(&rig, rows)[..6], EXIT_ROWS);
    assert!(!owns(&rig));
    rig.stop().await;
}

/// Low power belongs to its own cleanup: no attempt is made or spent.
#[tokio::test]
async fn low_power_makes_no_attempt() {
    let (rig, _pad) = owned_without_pad().await;
    suspend(&rig);
    let (attempt, before) = (due(&rig), writes(&rig));
    assert!(attempt.is_some());
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    assert!(!rig.runtime.leave_without_pad(&mailbox).await.unwrap());
    assert_eq!(due(&rig), attempt);
    assert_eq!(writes(&rig), before);
}

/// Installs a hook at one point of the next exit.
type Arm = fn(&Rig, Arc<CustodyHook>);
/// A point of the exit, and the rows an exit that ends there leaves.
type Point = (&'static str, &'static [(i64, u64)], Arm);
/// Where a boundary can end the exit with nothing submitted: at the baseline's
/// adapter reading, in the pad scan, and at the first setter's own adapter
/// reading.
const BEFORE_INTENT: [Point; 3] = [
    ("baseline", &[], |rig, act| {
        at_power_read(rig, 1, move |custody| act(custody));
    }),
    ("pad scan", &[], |rig, act| {
        let custody = Arc::downgrade(&rig.custody);
        *rig.hyperboost.on_gate_scan.lock().unwrap() =
            Some(Arc::new(move || act(&custody.upgrade().unwrap())));
    }),
    ("setter 1", &[(BALANCED, 0), (BALANCED, 6)], |rig, act| {
        at_power_read(rig, 2, move |custody| act(custody));
    }),
];

/// A suspend before the first setter's intent ends the exit with nothing
/// submitted, and its own preparation makes the one exit in its window. The
/// resume applies the saved Performance, and the pad's exit finds nothing.
#[tokio::test]
async fn a_suspend_before_the_first_intent_makes_its_own_exit() {
    for (point, left, arm) in BEFORE_INTENT {
        let (rig, _pad) = owned_without_pad().await;
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        arm(
            &rig,
            Arc::new(|custody| {
                custody.lifecycle.ingress(POWER, SUSPEND);
            }),
        );
        retried(&rig).await;
        clear_hooks(&rig);
        assert_eq!(writes(&rig), before, "{point}");
        assert_eq!(rows_after(&rig, rows), left, "{point}");
        assert!(owns(&rig), "{point}");
        keyboard_tick(&rig).await;
        assert_eq!(prepared(&rig).1, Some(Exit::Exited), "{point}");
        assert_eq!(rows_after(&rig, rows + left.len()), EXIT_ROWS, "{point}");
        assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2], "{point}");
        resume(&rig);
        retried(&rig).await;
        assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2], "{point}");
        assert_eq!(writes(&rig), before + 4, "{point}");
        assert_done(&rig, point).await;
        rig.stop().await;
    }
}

/// Once the first setter's intent is journaled a suspend waits for the exit
/// (`CleanupScope::InFlight`): each setter once, the readback, the settled
/// row. The tick asks for no read then, since the preparation is waiting for
/// it. That finds nothing owned, and the resume applies the saved Performance.
#[tokio::test]
async fn a_suspend_waits_for_an_exit_in_flight() {
    for nth in [1, 2] {
        let (rig, _pad) = owned_without_pad().await;
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        at_setter(&rig, nth, |custody| {
            custody.lifecycle.ingress(POWER, SUSPEND);
        });
        let mailbox = MailboxSource::Reader(rig.reader.clone());
        assert!(!rig.runtime.leave_without_pad(&mailbox).await.unwrap());
        clear_hooks(&rig);
        assert_eq!(rows_after(&rig, rows), EXIT_ROWS, "{nth}");
        assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2], "{nth}");
        assert_eq!(due(&rig), None, "{nth}");
        keyboard_tick(&rig).await;
        assert_eq!(prepared(&rig).1, Some(Exit::NotOwned), "{nth}");
        assert_eq!(writes(&rig), before + 2, "{nth}");
        resume(&rig);
        tick(&rig).await;
        assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2], "{nth}");
        assert_done(&rig, "resumed").await;
        rig.stop().await;
    }
}

/// A Stop, likewise: before the first intent the drain makes its own exit,
/// and after it the exit finishes on the owned-Stop trust. Either way two
/// setters end in Balanced and the Stop succeeds.
#[tokio::test]
async fn a_stop_at_any_point_of_the_exit_leaves_balanced_once() {
    let in_flight: Arm = |rig, act| at_setter(rig, 1, move |custody| act(custody));
    let points = BEFORE_INTENT
        .into_iter()
        .chain([("in flight", &[][..], in_flight)]);
    for (point, left, arm) in points {
        let (rig, _pad) = owned_without_pad().await;
        *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        let origin = rig.origin.clone();
        arm(&rig, Arc::new(move |_| origin.stop()));
        make_due(&rig);
        let mailbox = MailboxSource::Reader(rig.reader.clone());
        rig.runtime.leave_without_pad(&mailbox).await.unwrap();
        clear_hooks(&rig);
        assert_eq!(rows_after(&rig, rows)[..left.len()], *left, "{point}");
        rig.drain().await.unwrap();
        assert_eq!(rows_after(&rig, rows + left.len()), EXIT_ROWS, "{point}");
        assert_eq!(writes(&rig), before + 2, "{point}");
        assert!(!owns(&rig) && !pending(&rig), "{point}");
    }
}

/// SCM STOP drops the tick that awaits the exit. Its job's cancellation ends a
/// pad scan that would go on, so the drain has its time for its own exit.
#[tokio::test]
async fn a_stop_ends_the_pad_scan() {
    let (rig, _pad) = owned_without_pad().await;
    let rows = journal(&rig).len();
    let scans = rig.hyperboost.observations.load(Ordering::Acquire);
    rig.hyperboost
        .gate_stall_from
        .store(scans + 1, Ordering::Release);
    make_due(&rig);
    tokio::select! {
        biased;
        () = tick(&rig) => panic!("the exit finished before its held scan"),
        () = async {
            while rig.hyperboost.observations.load(Ordering::Acquire) == scans {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        } => {}
    }
    rig.origin.stop();
    rig.drain().await.unwrap();
    assert_eq!(rig.hyperboost.gate_cancellations.load(Ordering::Acquire), 1);
    assert_eq!(rows_after(&rig, rows), EXIT_ROWS);
    assert!(!owns(&rig));
}

/// An exit whose setter may have been submitted is the only attempt.
#[tokio::test]
async fn an_uncertain_exit_is_not_tried_again() {
    let (rig, _pad) = owned_without_pad().await;
    let before = writes(&rig);
    rig.port.state.lock().unwrap().fail_write = Some(before + 1);
    retried(&rig).await;
    assert_eq!(writes(&rig), before + 1);
    assert!(pending(&rig));
    #[cfg(feature = "service-diagnostics-export-v1")]
    assert_eq!(history(&rig), [("Failed".into(), false)]);
    assert_done(&rig, "uncertain").await;
    assert!(rig.drain().await.is_err());
    rig.source.lock().await.confirm_drained().unwrap();
}

/// Ownership that ended another way leaves nothing to exit.
#[tokio::test]
async fn an_ended_session_is_forgotten() {
    let (rig, pad) = owned_with_pad().await;
    assert_eq!(hyperboost(&rig, 2, false).await["result"]["status"], 1);
    // Another tool enters it again.
    rig.port.state.lock().unwrap().selectors = [SELECTOR_HYPERBOOST; 2];
    let before = writes(&rig);
    pad_leaves(&rig, &pad).await;
    retried(&rig).await;
    assert_eq!(due(&rig), None);
    assert_eq!(writes(&rig), before);
    rig.stop().await;
}

/// The session names its own entry. After an explicit exit, an entry without the
/// pad whose caller went away before the reply reports no path of its own, and
/// the pad's absence does not end it.
#[tokio::test]
async fn a_session_is_not_passed_on_to_a_later_entry() {
    let (rig, pad) = owned_with_pad().await;
    assert_eq!(hyperboost(&rig, 2, false).await["result"]["status"], 1);
    let ended = rig.runtime.pad_session_for_tests().borrow().clone();
    assert!(ended.is_some());
    pad_leaves(&rig, &pad).await;
    assert_eq!(hyperboost(&rig, 3, true).await["result"]["status"], 1);
    // As when that request was dropped and its job finished on the worker.
    rig.runtime.pad_session_for_tests().replace(ended);
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    retried(&rig).await;
    assert_left_owned(&rig, before, rows);
    assert_eq!(due(&rig), None);
    rig.stop().await;
}

/// The left-pad scope admits the exit and nothing else.
#[tokio::test]
async fn the_left_pad_scope_admits_only_the_restore() {
    let (rig, _pad) = owned_with_pad().await;
    let generation = rig.custody.lifecycle.low_power().unwrap().generation;
    let from = sent(&rig);
    let scope = CleanupScope::PadLeft { generation };
    assert!(!reaches_the_lane(&rig, scope, false).await);
    assert!(reaches_the_lane(&rig, scope, true).await);
    assert_eq!(sent(&rig), from);
}

/// While its preread gets no reply, the exit waits up to 15 s between two
/// tries, whatever its own pause says. An answered read ends the wait.
#[tokio::test]
async fn an_exit_the_device_does_not_answer_waits_up_to_fifteen_seconds() {
    let (rig, pad) = owned_with_pad().await;
    pad_leaves(&rig, &pad).await;
    let silence = |getters| rig.port.state.lock().unwrap().silent = getters;
    // A try, and no waiting tick, sets when the next one is due.
    let tried = || due(&rig).is_some_and(|due| due > Instant::now());
    let run = async || {
        end_retry_pause(&rig);
        tick(&rig).await;
    };
    let before = writes(&rig);
    silence(vec![(13, 0x82, 0)]);
    frozen(&rig.port, async {
        for wait in [1, 2, 4, 8, 15, 15] {
            run().await;
            assert!(tried(), "{wait}");
            tokio::time::advance(Duration::from_millis(wait * 500)).await;
            run().await;
            assert!(!tried(), "{wait}");
            tokio::time::advance(Duration::from_millis(wait * 500)).await;
        }
        run().await;
        run().await;
        assert!(!tried());
    })
    .await;
    assert!(owns(&rig));
    assert_eq!(writes(&rig), before);
    silence(vec![]);
    let answered = rig.observe(Duration::from_secs(4)).await.unwrap();
    assert!(answered.is_some());
    run().await;
    assert!(!owns(&rig));
    assert_eq!(due(&rig), None);
    rig.stop().await;
}
