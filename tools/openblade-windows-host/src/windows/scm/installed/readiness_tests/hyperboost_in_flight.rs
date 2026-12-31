//! A display-off HyperBoost exit that a suspend or Stop overtakes
//! (`CleanupScope::InFlight`). Before its first setter's intent the boundary
//! ends it with nothing submitted and makes its own exit; from that intent on
//! the boundary waits, and the same job finishes its fixed Balanced restore
//! and readback. A suspend exit that Stop overtakes is beside the keyboard
//! owner's tests, which compose the suspend preparation.
use super::*;

/// A hook on the custody of the rig whose exit it runs inside.
type Act = Arc<CustodyHook>;
/// Installs an `Act` at one point of the next exit.
type Arm = fn(&Rig, Act);

/// Where a boundary reaches the exit once its first setter is admitted, in
/// order: between that admission and the setter's intent row, as setter 1 is
/// sent, at setter 2's own adapter reading, and as setter 2 is sent, before
/// the exit's readback.
const IN_FLIGHT: [(&str, Arm); 4] = [
    ("before setter 1's intent row", |rig, act| {
        *rig.custody.before_cleanup_row.lock().unwrap() = Some((1, act));
    }),
    ("setter 1", |rig, act| {
        at_setter(rig, 1, move |custody| act(custody));
    }),
    ("between the setters", |rig, act| {
        at_power_read(rig, 3, move |custody| act(custody));
    }),
    ("setter 2", |rig, act| {
        at_setter(rig, 2, move |custody| act(custody));
    }),
];
fn clear_hooks(rig: &Rig) {
    let mut state = rig.port.state.lock().unwrap();
    state.before_write = None;
    state.on_power = None;
}
/// `owned_with_display`, whose custody reads the origin's lifetime as
/// `ReadLease` does. Beside the keyboard owner, the owner claimed Driver.
async fn overtaken_rig() -> Rig {
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    let rig = beside_the_keyboard::owned_with_keyboard().await;
    #[cfg(not(feature = "service-keyboard-driver-mode-v1"))]
    let rig = owned_with_cleanup().await;
    lit(&rig).await;
    *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
    rig
}
/// The exit wrote its two setters once each, settled and left nothing owed
/// to the journal.
fn assert_finished(rig: &Rig, rows: usize, from: usize, case: &str) {
    assert_eq!(
        mode_setters(rig, from),
        BALANCED_PAIR.map(|pair| pair.to_vec()),
        "{case}"
    );
    assert_eq!(rows_after(rig, rows), EXIT_ROWS, "{case}");
    assert_eq!(selectors(rig), [SELECTOR_BALANCED; 2], "{case}");
    assert!(!owns(rig) && !pending(rig), "{case}");
}
#[cfg(feature = "service-keyboard-driver-mode-v1")]
fn assert_released_at_stop(rig: &Rig, case: &str) {
    use crate::installed::readiness::thermal_mutation::Release;
    assert_eq!(
        rig.runtime.driver_mode_release(),
        Some(Release::Restored),
        "{case}"
    );
    assert_eq!(beside_the_keyboard::keyboard(rig), 0, "{case}");
}
#[cfg(not(feature = "service-keyboard-driver-mode-v1"))]
fn assert_released_at_stop(_: &Rig, _: &str) {}

/// Managed's running exit keeps its admission across the low-power gate
/// (`ownedLifecycleRestore`, ServiceControlRuntime.cs 6458 and 6967-6971).
/// Wherever the suspend lands once setter 1 is admitted, the same job
/// finishes: each setter once, the readback, the settled row. The suspend
/// preparation that waited for it then releases the keyboard and finds no
/// HyperBoost to exit, and the resume applies the saved Performance.
#[tokio::test]
async fn a_suspend_waits_for_an_exit_in_flight() {
    for (point, arm) in IN_FLIGHT {
        let rig = overtaken_rig().await;
        let (rows, from) = (journal(&rig).len(), sent(&rig));
        arm(
            &rig,
            Arc::new(|custody| {
                custody.lifecycle.ingress(POWER, SUSPEND);
            }),
        );
        display(&rig, 0);
        lighting_tick(&rig).await;
        assert!(rig.custody.lifecycle.low_power_or_unknown(), "{point}");
        assert_finished(&rig, rows, from, point);
        clear_hooks(&rig);
        #[cfg(feature = "service-keyboard-driver-mode-v1")]
        {
            use crate::installed::readiness::thermal_mutation::{HyperBoostCleanupExit, Release};
            beside_the_keyboard::keyboard_tick(&rig).await;
            assert_eq!(
                beside_the_keyboard::prepared(&rig),
                (
                    Some(Release::Restored),
                    Some(HyperBoostCleanupExit::NotOwned)
                ),
                "{point}"
            );
            assert_eq!(beside_the_keyboard::keyboard(&rig), 0, "{point}");
        }
        // Nothing is written while the gate is set; the resume's tick is
        // the first thermal write after it.
        tick(&rig).await;
        assert_finished(&rig, rows, from, point);
        resume(&rig);
        tick(&rig).await;
        assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2], "{point}");
        assert!(!pending(&rig), "{point}");
        rig.stop().await;
    }
}

/// A Stop that lands before setter 1's intent ends the exit with nothing
/// submitted, and the drain makes its own; one that lands after it leaves
/// the exit to finish on the owned-Stop trust. Either way the zones end in
/// Balanced by two setters, nothing stays unsettled, the keyboard is
/// released and the Stop succeeds.
#[tokio::test]
async fn a_stop_waits_for_an_exit_in_flight() {
    let baseline: Arm = |rig, act| at_power_read(rig, 1, move |custody| act(custody));
    let before: Arm = |rig, act| at_power_read(rig, 2, move |custody| act(custody));
    let points = [("baseline", 0, baseline), ("before setter 1", 2, before)]
        .into_iter()
        .chain(IN_FLIGHT.map(|(point, arm)| (point, 0, arm)));
    for (point, refused_rows, arm) in points {
        let rig = overtaken_rig().await;
        let (rows, from) = (journal(&rig).len(), sent(&rig));
        let origin = rig.origin.clone();
        arm(&rig, Arc::new(move |_| origin.stop()));
        display(&rig, 0);
        lighting_tick(&rig).await;
        clear_hooks(&rig);
        // The exit Stop ended retired its Prepared row as known not
        // submitted; the drain's own follows it.
        let ended = &rows_after(&rig, rows)[..refused_rows];
        assert!(
            ended.is_empty() || ended == [(BALANCED, 0), (BALANCED, 6)],
            "{point}"
        );
        rig.drain().await.unwrap();
        assert_finished(&rig, rows + refused_rows, from, point);
        assert_released_at_stop(&rig, point);
    }
}

/// How long a held setter outlasts the start of the drain: more than the
/// keyboard release's own wait for the lane (`ENTRY_BUDGET`, 0.15 s).
const HELD: Duration = Duration::from_millis(250);

/// Moves the frozen clock by `time` in the Service's own poll steps, letting
/// the tasks of this runtime run between them.
async fn pass(time: Duration) {
    const STEP: Duration = Duration::from_millis(5);
    let end = tokio::time::Instant::now() + time;
    while tokio::time::Instant::now() < end {
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(STEP).await;
    }
}

/// The exit's `nth` setter is held in flight while the serving loop drops the
/// tick that awaits it, as `serve_connections` does at Stop, and is released
/// once the Service's clock has moved `after` from the drain's start, a clock
/// that a loaded host does not move. The drain's result.
async fn stopped_while_held(rig: &Rig, nth: usize, after: Duration) -> io::Result<()> {
    let release = Arc::new(AtomicBool::new(false));
    let holding = {
        let mut state = rig.port.state.lock().unwrap();
        state.held_write = Some((state.writes + nth, release.clone()));
        state.holding.clone()
    };
    display(rig, 0);
    tokio::select! {
        biased;
        () = lighting_tick(rig) => panic!("the exit finished before its held setter"),
        () = holding.notified() => {}
    }
    // The tick that waited for the exit has gone, so the exit's row is in
    // doubt until the drain has waited for its job.
    let doubt = rig.get().await["status"].clone();
    assert_eq!(doubt["unconfirmedWrites"], json!([0]), "{doubt}");
    assert_eq!(doubt["writesBlocked"], true, "{doubt}");
    rig.origin.stop();
    frozen(&rig.port, async {
        let drain = async { rig.source.lock().await.drain().await };
        let (drained, ()) = tokio::join!(drain, async {
            pass(after).await;
            release.store(true, Ordering::Release);
        });
        drained
    })
    .await
}

/// SCM STOP drops the tick that awaits the exit, which cancels its job. An
/// exit in flight goes on all the same, and the drain waits for it before
/// the keyboard's release, whose own wait for the lane is shorter than the
/// setter is held here.
#[tokio::test]
async fn a_stop_that_drops_the_tick_still_waits_for_the_exit() {
    for nth in [1, 2] {
        let case = format!("setter {nth}");
        let rig = overtaken_rig().await;
        let (rows, from) = (journal(&rig).len(), sent(&rig));
        stopped_while_held(&rig, nth, HELD).await.unwrap();
        assert_finished(&rig, rows, from, &case);
        assert_released_at_stop(&rig, &case);
    }
}

/// The drain's share for the exit ends it: a setter still in flight then is
/// the last, its row stays unsettled, and the Stop reports it.
#[tokio::test]
async fn an_exit_that_outlasts_its_share_of_the_drain_ends_there() {
    use crate::installed::readiness::drain_plan::EXIT_IN_FLIGHT;
    let rig = overtaken_rig().await;
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    let late = EXIT_IN_FLIGHT + Duration::from_millis(100);
    let error = stopped_while_held(&rig, 1, late).await.unwrap_err();
    assert!(error.to_string().contains("unresolved"), "{error}");
    assert_eq!(writes(&rig), before + 1);
    assert_eq!(rows_after(&rig, rows), EXIT_ROWS[..2]);
    assert!(pending(&rig) && owns(&rig));
}

/// The exit's own deadline still ends it in flight: once the first setter's
/// acknowledgement row lands past it, the second setter is not sent, and the
/// first one's row stays unsettled.
#[tokio::test]
async fn an_exit_in_flight_ends_at_its_own_deadline() {
    let rig = overtaken_rig().await;
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    let paced = rig.files.paced_replace.clone();
    at_setter(&rig, 1, move |_| {
        // On the job's own paused clock.
        let late = crate::service_frame::RECONCILE_BUDGET + Duration::from_millis(1);
        *paced.lock().unwrap() = Some(("thermal-mutation.journal", late));
    });
    display(&rig, 0);
    lighting_tick(&rig).await;
    assert_eq!(writes(&rig), before + 1);
    assert_eq!(rows_after(&rig, rows), EXIT_ROWS[..3]);
    assert!(pending(&rig) && owns(&rig));
}

/// An exit in flight outlives a suspend for the suspend window, 1.5 s from
/// its notice.
#[test]
fn an_exit_in_flight_has_the_suspend_window_from_the_notice() {
    use crate::loaded_origin::lifetime::{Lifecycle, qpc};
    let lifecycle = Lifecycle::default();
    let generation = lifecycle.low_power().unwrap().generation;
    let fence = || CleanupScope::InFlight { generation }.fence(&lifecycle);
    lifecycle.ingress(POWER, SUSPEND);
    qpc::advance(Duration::from_millis(1499));
    assert!(fence().is_some());
    qpc::advance(Duration::from_millis(1));
    assert_eq!(fence(), None);
}

/// Only the notice is waited out. Everything else in the admission still
/// ends an exit in flight at its next step, between the setters here: a
/// competing controller, unknown Windows power and lost origin trust, beside
/// a suspend or a Stop; and a resume, which ends the suspend the exit was
/// waited for in. The first setter's row stays unsettled and fences the
/// store, and nothing replays it.
#[tokio::test]
async fn an_exit_in_flight_keeps_every_other_check() {
    type Loss = (&'static str, fn(&Custody));
    let boundaries: [Loss; 2] = [
        ("suspend", |custody| {
            custody.lifecycle.ingress(POWER, SUSPEND);
        }),
        ("stop", |custody| {
            custody
                .origin_for_fan
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .stop();
        }),
    ];
    let losses: [Loss; 3] = [
        ("controller", |custody| {
            custody.controller.store(true, Ordering::Release);
        }),
        ("Windows supplier", |custody| {
            custody.fresh_refuse.store(true, Ordering::Release);
        }),
        ("origin trust", |custody| {
            let origin = custody.origin_for_fan.lock().unwrap();
            origin.as_ref().unwrap().lose_trust();
        }),
    ];
    let mut cases = Vec::new();
    for (boundary, notice) in boundaries {
        for (loss, lose) in losses {
            cases.push((format!("{boundary}, {loss}"), notice, lose));
        }
    }
    cases.push((
        "suspend, resume".into(),
        boundaries[0].1,
        (|custody| {
            custody.lifecycle.ingress(POWER, 18);
        }) as fn(&Custody),
    ));
    for (case, notice, lose) in cases {
        let rig = overtaken_rig().await;
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        at_power_read(&rig, 3, move |custody| {
            notice(custody);
            lose(custody);
        });
        display(&rig, 0);
        lighting_tick(&rig).await;
        clear_hooks(&rig);
        assert_eq!(writes(&rig), before + 1, "{case}");
        assert_eq!(rows_after(&rig, rows), EXIT_ROWS[..3], "{case}");
        assert!(pending(&rig) && owns(&rig), "{case}");
        if case == "suspend, resume" {
            assert_quiet(&rig, &case).await;
        }
    }
}
