//! What an exit of owned HyperBoost at a suspend or a Stop keeps free of its
//! time (`hyperboost::cleanup::EXIT_MARGIN`). On the job's paused clock every
//! exchange takes 100 ms and a row takes nothing unless a case slows it,
//! so the windows are exact to the millisecond.
use super::*;
use crate::installed::readiness::{
    mailbox_read::MailboxSource,
    thermal_mutation::{HyperBoostCleanupExit as Exit, Release},
};

/// One way of an exchange, which takes 100 ms with its return and the 30 ms
/// settle.
const LATENCY: Duration = Duration::from_millis(35);
/// The exit's nine exchanges: the reading of the mode and of the adapter,
/// two setters each behind an adapter reading, and the readback.
const NEEDED: Duration = Duration::from_millis(900);
/// A 50 ms transfer, its 30 ms settle and a 25 ms journal row.
const MARGIN: Duration = Duration::from_millis(105);
const TICK: Duration = Duration::from_millis(1);

/// A rig that owns HyperBoost, whose exit's row `slow` takes that much longer.
async fn slowed(slow: Option<(u64, Duration)>) -> Rig {
    let rig = owned_with_cleanup().await;
    assert_eq!(rig.storage.append_pace(), Some(Duration::ZERO));
    rig.port.state.lock().unwrap().latency = Some(LATENCY);
    *rig.files.paced_row.lock().unwrap() = slow;
    rig
}
/// The exit under `scope` with exactly `window` left of its boundary.
async fn exit_within(rig: &Rig, scope: CleanupScope, window: Duration) -> Exit {
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    let work = Box::pin(async {
        let now = Instant::now();
        rig.port.arrive(Some(now), None);
        rig.runtime
            .exit_owned_hyperboost_for(&mailbox, scope, now + window)
            .await
            .unwrap()
    });
    crate::installed::readiness::tests::mutation::frozen(&rig.port, work).await
}
fn generation(rig: &Rig) -> u64 {
    rig.custody.lifecycle.low_power().unwrap().generation
}
async fn suspended_exit(rig: &Rig, window: Duration) -> Exit {
    suspend(rig);
    let generation = generation(rig);
    exit_within(rig, CleanupScope::LowPower { generation }, window).await
}
fn assert_exited(rig: &Rig, rows: usize, case: &str) {
    assert_eq!(
        rows_after(rig, rows),
        [0, 1, 2, 3, 4, 5].map(|progress| (BALANCED, progress)),
        "{case}"
    );
    assert_eq!(selectors(rig), [SELECTOR_BALANCED; 2], "{case}");
    assert!(!owns(rig) && !pending(rig), "{case}");
}

/// An exit that fits with the margin to spare runs, and any one of its rows
/// from the first setter's intent on may then take the whole margin longer
/// than the pace check could know. A millisecond less of the window refuses
/// it with no row and no setter. One that overruns the margin still ends at
/// the deadline, unsettled.
#[tokio::test]
async fn a_suspend_exit_can_afford_one_slow_row_after_its_pace_check() {
    let fits = NEEDED + MARGIN + TICK;
    let rig = slowed(None).await;
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    assert_eq!(suspended_exit(&rig, fits - TICK).await, Exit::Refused);
    assert_left_owned(&rig, before, rows);

    let rig = slowed(None).await;
    let rows = journal(&rig).len();
    assert_eq!(suspended_exit(&rig, fits).await, Exit::Exited);
    assert_exited(&rig, rows, "no slow row");
    for row in 1..=5 {
        let case = format!("row {row}");
        let rig = slowed(Some((row, MARGIN))).await;
        let rows = journal(&rig).len();
        assert_eq!(suspended_exit(&rig, fits).await, Exit::Exited, "{case}");
        assert!(rig.files.paced_row.lock().unwrap().is_none(), "{case}");
        assert_exited(&rig, rows, &case);
    }
    for row in 1..=4 {
        let rig = slowed(Some((row, MARGIN + TICK))).await;
        assert_eq!(suspended_exit(&rig, fits).await, Exit::Unresolved, "{row}");
        assert!(pending(&rig), "{row}");
    }
}

/// The second check, after the exit's Prepared row, keeps the margin too: it
/// charges the five rows left at what that one took. A refusal there retires
/// the row as not submitted and leaves HyperBoost owned.
#[tokio::test]
async fn a_suspend_exit_whose_first_row_is_slow_keeps_the_margin() {
    let row = Duration::from_millis(50);
    let fits = NEEDED + row * 6 + MARGIN + TICK;
    let rig = slowed(Some((0, row))).await;
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    assert_eq!(suspended_exit(&rig, fits - TICK).await, Exit::Refused);
    assert_eq!(rows_after(&rig, rows), [(BALANCED, 0), (BALANCED, 6)]);
    assert_eq!(writes(&rig), before);
    assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);
    assert!(owns(&rig) && !pending(&rig));

    let rig = slowed(Some((0, row))).await;
    let rows = journal(&rig).len();
    assert_eq!(suspended_exit(&rig, fits).await, Exit::Exited);
    assert_exited(&rig, rows, "slow Prepared row");
}

/// A Stop keeps the margin too: an unsettled row leaves the next process
/// recovery-only, and a refused exit leaves the journal settled. A
/// display-off, which has seconds, runs in all of the time it has. Each is
/// refused with a millisecond less.
#[tokio::test]
async fn a_stop_keeps_the_margin_and_a_display_off_does_not() {
    type Boundary = (&'static str, Duration, fn(&Rig) -> CleanupScope);
    let boundaries: &[Boundary] = &[
        ("Stop", MARGIN, |rig| {
            rig.origin.stop();
            CleanupScope::OwnedStop
        }),
        #[cfg(feature = "service-lighting-policy-v1")]
        ("display-off", Duration::ZERO, |rig| {
            CleanupScope::DisplayOff {
                generation: generation(rig),
            }
        }),
    ];
    for (boundary, margin, scope) in boundaries {
        let fits = NEEDED + *margin + TICK;
        let rig = slowed(None).await;
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        let scope_now = scope(&rig);
        let exit = exit_within(&rig, scope_now, fits - TICK).await;
        assert_eq!(exit, Exit::Refused, "{boundary}");
        assert_left_owned(&rig, before, rows);

        let rig = slowed(None).await;
        let rows = journal(&rig).len();
        let scope_now = scope(&rig);
        let exit = exit_within(&rig, scope_now, fits).await;
        assert_eq!(exit, Exit::Exited, "{boundary}");
        assert_exited(&rig, rows, boundary);
    }
}

/// Through the suspend preparation itself, on a device whose exit fits the
/// 1.5 s window but not with the margin: the keyboard is released first, in
/// its own share, and the exit is refused before its first row. A little
/// faster the same preparation makes both.
#[tokio::test]
async fn the_margin_never_costs_the_keyboard_its_release() {
    use super::beside_the_keyboard::{keyboard, keyboard_tick, owned_with_keyboard, prepared};
    // Nine exchanges of 160 ms are 1440 ms, and of 130 ms 1170 ms.
    for (latency, expected) in [(65, Exit::Refused), (50, Exit::Exited)] {
        let rig = owned_with_keyboard().await;
        rig.port.state.lock().unwrap().latency = Some(Duration::from_millis(latency));
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        suspend(&rig);
        keyboard_tick(&rig).await;
        assert_eq!(
            prepared(&rig),
            (Some(Release::Restored), Some(expected)),
            "{latency}"
        );
        assert_eq!(keyboard(&rig), 0, "{latency}");
        if expected == Exit::Refused {
            assert_left_owned(&rig, before, rows);
        } else {
            assert_exited(&rig, rows, "beside the keyboard");
        }
    }
}
