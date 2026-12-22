//! Owned HyperBoost with the cooling pad (`hyperboost::pad`): the path the
//! pad selects, its check before each setter, and the one exit after it left.
//! The laptop's fixture and a model pad on its own thread run side by side.
use super::*;
use crate::{
    cooling_pad::{
        mirror::Tap,
        pad_model::{Disk, Handle},
        runtime::Connection,
    },
    installed::readiness::{
        cooling_pad::tests::{World, composed},
        thermal_mutation::Pad,
    },
};

const ENTERED: &str = "HyperBoost is active. Keep the supported cooling pad connected.";
const CONNECT: &str = "Connect the supported cooling pad before enabling HyperBoost.";

/// A rig whose user's startup reconciliation ran, with a pad connected.
async fn with_pad() -> (Rig, Handle) {
    let rig = applied_game().await;
    let pad = Handle::default();
    let world = World::new(SID, USER.session);
    let composed = composed(&world, &pad, &Disk::default(), Tap::default());
    rig.runtime
        .compose_cooling_pad(composed, &MailboxSource::Reader(rig.reader.clone()));
    observe(&rig, Pad::Present);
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

/// The pad's own backend finds it in `connection`.
async fn report_pad(rig: &Rig, pad: &Handle, connection: Connection) {
    pad.pad().connection = connection;
    rig.request(json!({"operation":"readCoolingPadStatus","version":93,"requestId":"aaaaaaaa-bbbb-cccc-dddd-0000000000aa"}))
        .await;
    let shared = rig.runtime.cooling_pad().unwrap().shared().status();
    assert_eq!(shared.connection, connection);
}

/// The next tick after the pause between two attempts.
async fn retried(rig: &Rig) {
    rig.runtime.retry_leave_without_pad();
    tick(rig).await;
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
/// absence exits once, to the saved intent.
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
    for found in [Pad::ObservationFailed, Pad::Present] {
        report_pad(&rig, &pad, Connection::Absent).await;
        observe(&rig, found);
        retried(&rig).await;
        assert_eq!(writes(&rig), before, "{found:?}");
        assert!(owns(&rig));
    }
    observe(&rig, Pad::Absent);
    // Not before the pause after the last attempt ended.
    tick(&rig).await;
    assert_eq!(writes(&rig), before);
    retried(&rig).await;
    assert_eq!(writes(&rig), before + 2);
    assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2]);
    assert!(hyperboost_off(&rig.get().await));
    let exit = rows_after(&rig, rows);
    assert_eq!(exit.last().map(|row| row.1), Some(5), "{exit:?}");
    assert!(!owns(&rig) && !pending(&rig));
    retried(&rig).await;
    assert_eq!(writes(&rig), before + 2);
    rig.stop().await;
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

/// An exit that cannot be admitted now is not lost, and asking for an
/// active HyperBoost again keeps the session's path.
#[tokio::test]
async fn a_refused_exit_is_tried_again() {
    let (rig, pad) = owned_with_pad().await;
    let before = writes(&rig);
    let again = hyperboost(&rig, 2, true).await;
    assert_eq!(again["result"]["status"], 1, "{again}");
    report_pad(&rig, &pad, Connection::Absent).await;
    observe(&rig, Pad::Absent);
    let journal = std::mem::replace(
        &mut *rig.hyperboost.journal.lock().unwrap(),
        Some(Some(managed_journal(1))),
    );
    retried(&rig).await;
    assert_eq!(writes(&rig), before);
    *rig.hyperboost.journal.lock().unwrap() = journal;
    retried(&rig).await;
    assert_eq!(writes(&rig), before + 2);
    assert!(!owns(&rig));
    rig.stop().await;
}

/// Low power belongs to its own cleanup: no attempt is made or spent.
#[tokio::test]
async fn low_power_makes_no_attempt() {
    let (rig, pad) = owned_with_pad().await;
    report_pad(&rig, &pad, Connection::Absent).await;
    observe(&rig, Pad::Absent);
    const POWER: u32 = windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT;
    const SUSPEND: u32 = 4;
    rig.custody.lifecycle.ingress(POWER, SUSPEND);
    assert!(
        rig.custody
            .lifecycle
            .low_power()
            .is_some_and(|transition| transition.suspending())
    );
    let (due, before) = (rig.runtime.leave_without_pad_due(), writes(&rig));
    assert!(due.is_some());
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    let left = rig
        .runtime
        .leave_without_pad(&mailbox, || unreachable!())
        .await;
    assert!(left.unwrap().is_none());
    assert_eq!(rig.runtime.leave_without_pad_due(), due);
    assert_eq!(writes(&rig), before);
}

/// An exit whose setter may have been submitted is the one attempt.
#[tokio::test]
async fn an_uncertain_exit_is_not_tried_again() {
    let (rig, pad) = owned_with_pad().await;
    let before = writes(&rig);
    rig.port.state.lock().unwrap().fail_write = Some(before + 1);
    report_pad(&rig, &pad, Connection::Absent).await;
    observe(&rig, Pad::Absent);
    retried(&rig).await;
    assert_eq!(writes(&rig), before + 1);
    assert!(pending(&rig));
    assert_eq!(rig.runtime.leave_without_pad_due(), None);
    retried(&rig).await;
    assert_eq!(writes(&rig), before + 1);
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
    report_pad(&rig, &pad, Connection::Absent).await;
    observe(&rig, Pad::Absent);
    retried(&rig).await;
    assert_eq!(writes(&rig), before);
    rig.stop().await;
}
