//! The exit of owned HyperBoost at a console display-off
//! (`hyperboost::cleanup::display_off`), driven as the serving loop drives
//! it: the display notice reaches the lifecycle, the origin tick's lighting
//! step reads the edge, and its lifecycle step follows. No hardware or
//! operating-system supplier is reached.
use super::*;
use crate::discovery::performance::mutation::Permit;

#[path = "hyperboost_in_flight.rs"]
mod in_flight;

/// `WTS_SESSION_LOCK`.
const LOCK: u32 = 7;
/// What the exit's own rows are once it settled.
const EXIT_ROWS: [(i64, u64); 6] = [
    (BALANCED, 0),
    (BALANCED, 1),
    (BALANCED, 2),
    (BALANCED, 3),
    (BALANCED, 4),
    (BALANCED, 5),
];

/// Every power class turns the keyboard off with the display.
fn suppress_with_the_display(files: &MemoryFiles) {
    let mut document = files.document("profiles.json");
    for source in ["pluggedIn", "battery", "usbC"] {
        document["profiles"][source]["lightingPowerPolicy"] =
            json!({"turnOffWhenDisplayTurnsOff": true, "idleTimeoutMinutes": null});
    }
    files.put("profiles.json", document);
    files.commit_configuration();
}
/// Wires the display reading and takes its first read, which is the baseline
/// and signals nothing.
async fn watched(rig: &Rig) {
    let custody = rig.custody.clone();
    rig.runtime
        .read_console_display(move || custody.lifecycle.console_display());
    display(rig, 1);
    lighting_tick(rig).await;
}
/// `owned_with_cleanup` with the display on, read once, a lit keyboard and
/// the policy that turns it off with the display.
async fn owned_with_display() -> Rig {
    let rig = owned_with_cleanup().await;
    lit(&rig).await;
    rig
}
async fn lit(rig: &Rig) {
    suppress_with_the_display(&rig.files);
    rig.start_static_renderer().await;
    watched(rig).await;
    assert_ne!(rig.port.state.lock().unwrap().lighting[0], 0);
}
/// The origin tick's lighting step, which reads the display first.
async fn lighting_tick(rig: &Rig) {
    let at = Instant::now();
    rig.held(
        HeldClock::Keep,
        Box::pin(async {
            let maintain = rig.source.lock().await.maintain_lighting(at);
            match maintain {
                Some(maintain) => maintain.await,
                None => Ok(()),
            }
        }),
    )
    .await
    .unwrap();
}
/// Both of the origin tick's steps, in its order.
async fn origin_tick(rig: &Rig) {
    lighting_tick(rig).await;
    tick(rig).await;
}
fn suppressed(rig: &Rig) -> bool {
    rig.runtime.suppressions_for_tests().any()
}
fn keyboard_off(rig: &Rig) -> bool {
    rig.port.state.lock().unwrap().lighting[0] == 0
}
fn session(rig: &Rig, change: u32) {
    rig.custody
        .console_locked
        .store(change == LOCK, Ordering::Release);
    rig.custody.lifecycle.ingress(SESSION_CHANGE, change);
}
/// Runs `act` inside the exit, at its `at`th adapter reading from now.
fn at_power_read(rig: &Rig, at: usize, act: impl Fn(&Custody) + Send + Sync + 'static) {
    let custody = Arc::downgrade(&rig.custody);
    let mut state = rig.port.state.lock().unwrap();
    let read = state.power_reads + at;
    state.on_power = Some(Arc::new(move |reads| {
        if reads == read {
            act(&custody.upgrade().unwrap());
        }
    }));
}
/// Later ticks, each after a notice that would run a waiting reconciliation,
/// send no thermal frame of the exit's kind and no setter.
async fn assert_quiet(rig: &Rig, case: &str) {
    let (rows, before) = (journal(rig).len(), writes(rig));
    for _ in 0..3 {
        rig.custody.lifecycle.ingress(SESSION_CHANGE, UNLOCK);
        age(rig, pace());
        origin_tick(rig).await;
    }
    assert_eq!(writes(rig), before, "{case}");
    assert_eq!(journal(rig).len(), rows, "{case}");
}

/// Managed ends owned HyperBoost at a display-off and then suppresses the
/// lighting (`ServiceLifecycleRefreshLoop` 139-141). Native writes managed's
/// Balanced restore pair with its journal rows and readback, before any
/// keyboard setter, and the same origin tick's reconciliation applies the
/// saved Performance once. The Balanced step between them is needed: the
/// cleanup admission names no console user, so it may resolve no saved
/// intent. Nothing repeats it, and the display's return enters no HyperBoost.
#[tokio::test]
async fn a_display_off_exits_then_suppresses_then_reapplies_the_saved_intent_once() {
    let rig = owned_with_display().await;
    let (rows, from) = (journal(&rig).len(), sent(&rig));
    display(&rig, 0);
    lighting_tick(&rig).await;
    assert_eq!(mode_setters(&rig, from), BALANCED_PAIR.map(|p| p.to_vec()));
    assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
    assert_eq!(rows_after(&rig, rows), EXIT_ROWS);
    assert!(!owns(&rig) && !pending(&rig));
    assert!(suppressed(&rig) && keyboard_off(&rig));
    {
        // The keyboard's setters all follow the exit's last one.
        let state = rig.port.state.lock().unwrap();
        let sent = &state.sent[from..];
        let last_exit = sent
            .iter()
            .rposition(|(class, command, ..)| (*class, *command) == (13, 2))
            .unwrap();
        let first_keyboard = sent
            .iter()
            .position(|(class, command, ..)| *class == LIGHTING && command & 0x80 == 0)
            .unwrap();
        assert!(last_exit < first_keyboard, "{last_exit} {first_keyboard}");
    }
    tick(&rig).await;
    assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2]);
    assert_eq!(performance(&rig.get().await), 2);
    assert_eq!(owed(&rig), None);
    assert_quiet(&rig, "applied").await;
    let from = sent(&rig);
    display(&rig, 1);
    origin_tick(&rig).await;
    assert!(!suppressed(&rig) && !keyboard_off(&rig));
    assert_eq!(mode_setters(&rig, from), Vec::<Vec<u8>>::new());
    assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2]);
    rig.stop().await;
}

/// A saved Balanced is what the exit left: the owed reconciliation finds it
/// in place and writes nothing more.
#[tokio::test]
async fn a_saved_balanced_needs_no_write_after_the_exit() {
    let rig = owned_with_display().await;
    let mut document = rig.files.document("profiles.json");
    document["profiles"]["applicationProfiles"][0]["overrides"]["pluggedIn"]["performance"] =
        json!(1);
    rig.files.put("profiles.json", document);
    rig.files.commit_configuration();
    let from = sent(&rig);
    display(&rig, 0);
    origin_tick(&rig).await;
    assert_eq!(mode_setters(&rig, from), BALANCED_PAIR.map(|p| p.to_vec()));
    assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
    assert_eq!(owed(&rig), None);
    rig.stop().await;
}

/// Managed's exit reads no console session, so a locked one exits too: the
/// scope admits it where no write capture of the console user would. The
/// saved intent waits for that user's own admission, which only the unlocked
/// session gives: later ticks write nothing, and the unlock applies it once.
#[tokio::test]
async fn a_display_off_while_locked_exits_and_the_unlock_reapplies_once() {
    let rig = owned_with_display().await;
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    session(&rig, LOCK);
    origin_tick(&rig).await;
    let (rows, from) = (journal(&rig).len(), sent(&rig));
    display(&rig, 0);
    origin_tick(&rig).await;
    assert_eq!(mode_setters(&rig, from), BALANCED_PAIR.map(|p| p.to_vec()));
    assert_eq!(rows_after(&rig, rows), EXIT_ROWS);
    assert!(!owns(&rig));
    let locked = writes(&rig);
    for _ in 0..3 {
        age(&rig, pace());
        origin_tick(&rig).await;
    }
    assert_eq!(writes(&rig), locked);
    assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
    assert!(owed(&rig).is_some());
    session(&rig, UNLOCK);
    origin_tick(&rig).await;
    assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2]);
    assert_eq!(owed(&rig), None);
    assert_quiet(&rig, "unlocked").await;
    rig.stop().await;
}

/// The exit names no console user, as managed's does not: with nobody at the
/// console it still leaves HyperBoost, and only the lighting, which needs
/// one, waits.
#[tokio::test]
async fn a_display_off_without_a_console_user_exits() {
    let rig = reported_game().await;
    let (named, _) = probed(&rig, true).await;
    let entered = hyperboost(&rig, 1, true).await;
    assert_eq!(entered["result"]["status"], 1, "{entered}");
    cleanup(&rig);
    lit(&rig).await;
    named.set(false);
    let (rows, from) = (journal(&rig).len(), sent(&rig));
    display(&rig, 0);
    origin_tick(&rig).await;
    assert_eq!(mode_setters(&rig, from), BALANCED_PAIR.map(|p| p.to_vec()));
    assert_eq!(rows_after(&rig, rows), EXIT_ROWS);
    assert!(!owns(&rig) && !suppressed(&rig));
    rig.stop().await;
}

/// An idle display-off and the lock arrive together, so the lock's notice
/// often lands inside the exit. It moves the lifecycle epoch, which fences
/// every ordinary write, and leaves the exit admitted at the gate generation
/// it pinned: fenced there, a submitted first setter would stay unresolved.
#[tokio::test]
async fn a_lock_inside_the_exit_leaves_it_admitted() {
    for at in 1..=3 {
        let rig = owned_with_display().await;
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        let rows = journal(&rig).len();
        at_power_read(&rig, at, |custody| {
            custody.console_locked.store(true, Ordering::Release);
            custody.lifecycle.ingress(SESSION_CHANGE, LOCK);
        });
        display(&rig, 0);
        lighting_tick(&rig).await;
        assert_eq!(rows_after(&rig, rows), EXIT_ROWS, "{at}");
        assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2], "{at}");
        assert!(!owns(&rig) && !pending(&rig), "{at}");
        rig.port.state.lock().unwrap().on_power = None;
        rig.stop().await;
    }
}

/// The admission is read again at every step, so what ends it inside the
/// exit stops the next setter: a competing controller, and before the first
/// setter a suspend, which sets the gate and moves its generation. At the
/// first adapter reading nothing was resolved; at the first setter's own
/// reading the Prepared row retires as known not submitted; at the second
/// setter's the first was acknowledged, so its row stays unsettled and fences
/// the store. A suspend there waits for the exit instead (`in_flight`).
/// Nothing retries any of them at a later tick or display-off.
#[tokio::test]
async fn an_admission_lost_inside_the_exit_stops_before_the_next_setter() {
    type Rows = &'static [(i64, u64)];
    type Loss = (&'static str, fn(&Custody));
    let points: [(usize, Rows, usize); 3] = [
        (1, &[], 0),
        (2, &[(BALANCED, 0), (BALANCED, 6)], 0),
        (3, &[(BALANCED, 0), (BALANCED, 1), (BALANCED, 2)], 1),
    ];
    let losses: [Loss; 2] = [
        ("controller", |custody| {
            custody.controller.store(true, Ordering::Release);
        }),
        ("suspend", |custody| {
            custody.lifecycle.ingress(POWER, SUSPEND);
        }),
    ];
    for (loss, act) in losses {
        for (at, expected, submitted) in points {
            if (loss, at) == ("suspend", 3) {
                continue;
            }
            let case = format!("{loss} {at}");
            let rig = owned_with_display().await;
            let (rows, before) = (journal(&rig).len(), writes(&rig));
            at_power_read(&rig, at, act);
            display(&rig, 0);
            lighting_tick(&rig).await;
            assert_eq!(rows_after(&rig, rows), expected, "{case}");
            assert_eq!(writes(&rig) - before, submitted, "{case}");
            assert_eq!(pending(&rig), submitted > 0, "{case}");
            assert!(owns(&rig), "{case}");
            rig.port.state.lock().unwrap().on_power = None;
            rig.custody.controller.store(false, Ordering::Release);
            if rig.custody.lifecycle.low_power_or_unknown() {
                resume(&rig);
            }
            assert_quiet(&rig, &case).await;
        }
    }
}

/// A setter that may have been submitted is never replayed: the exit stops,
/// its intent row stays unsettled and fences the store, and no later tick or
/// display-off sends another thermal setter. The keyboard still follows the
/// display, as managed suppresses it after a failed exit.
#[tokio::test]
async fn an_ambiguous_exit_fences_the_store_without_replay() {
    for nth in [1, 2] {
        let rig = owned_with_display().await;
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        rig.port.state.lock().unwrap().fail_write = Some(before + nth);
        display(&rig, 0);
        origin_tick(&rig).await;
        rig.port.state.lock().unwrap().fail_write = None;
        assert_eq!(writes(&rig), before + nth, "{nth}");
        assert_eq!(rows_after(&rig, rows), EXIT_ROWS[..2 * nth], "{nth}");
        assert!(pending(&rig) && owns(&rig), "{nth}");
        assert!(suppressed(&rig), "{nth}");
        for level in [1, 0] {
            display(&rig, level);
            origin_tick(&rig).await;
        }
        assert_eq!(writes(&rig), before + nth, "{nth}");
        assert_quiet(&rig, "ambiguous").await;
    }
}

/// What a refusal leaves: HyperBoost on and owned, no row and no setter, and
/// no retry at a later tick, since the tick consumed the edge as managed's
/// loop does. The keyboard still turns off where its own write is admitted.
/// The next boundary exits: here the next display-off, once the refusal's
/// cause is gone.
#[tokio::test]
async fn a_refused_exit_is_not_retried_and_the_lighting_still_follows() {
    let cases: [(&str, bool, bool, Arrange); 7] = [
        ("unclassified power", true, false, NO_EXIT_CLASS[0].1),
        ("battery under Windows AC", true, false, NO_EXIT_CLASS[1].1),
        ("unknown Windows power", true, false, |rig| {
            rig.port.state.lock().unwrap().windows_on_battery = Some(None);
        }),
        ("competing controller", true, false, |rig| {
            rig.custody.controller.store(true, Ordering::Release);
        }),
        ("managed journal pending", true, true, |rig| {
            *rig.hyperboost.journal.lock().unwrap() = Some(Some(managed_journal(1)));
        }),
        ("managed journal unreadable", true, true, |rig| {
            *rig.hyperboost.journal.lock().unwrap() = None;
        }),
        ("no cleanup admission", false, true, |_| {}),
    ];
    for (case, composed, follows, arrange) in cases {
        let rig = owned().await;
        if composed {
            cleanup(&rig);
        }
        lit(&rig).await;
        arrange(&rig);
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        display(&rig, 0);
        origin_tick(&rig).await;
        assert_left_owned(&rig, before, rows);
        if follows {
            assert!(suppressed(&rig) && keyboard_off(&rig), "{case}");
        }
        // The cause ends and later ticks still exit nothing.
        {
            let mut state = rig.port.state.lock().unwrap();
            state.actual = 15;
            state.windows_on_battery = None;
        }
        rig.custody.controller.store(false, Ordering::Release);
        *rig.hyperboost.journal.lock().unwrap() = Some(None);
        assert_quiet(&rig, case).await;
        assert_left_owned(&rig, before, rows);
        display(&rig, 1);
        origin_tick(&rig).await;
        assert_left_owned(&rig, before, rows);
        display(&rig, 0);
        lighting_tick(&rig).await;
        if composed {
            assert_eq!(rows_after(&rig, rows), EXIT_ROWS, "{case}");
            assert!(!owns(&rig), "{case}");
        } else {
            assert_left_owned(&rig, before, rows);
        }
    }
}

/// Managed's exit is Blocked while the guardian startup requires recovery
/// (ServiceControlRuntime.cs 6909).
#[cfg(feature = "service-fan-stop-v1")]
#[tokio::test]
async fn a_fenced_startup_exits_nothing_at_a_display_off() {
    use crate::installed::readiness::tests::mutation::fan_stop::fence;
    use openblade_domain::fan_stop::reservation::StartupDisposition;
    let rig = owned_with_display().await;
    fence(&rig, StartupDisposition::Unresolved);
    let (rows, before, from) = (journal(&rig).len(), writes(&rig), sent(&rig));
    display(&rig, 0);
    origin_tick(&rig).await;
    assert_eq!(thermal_sent(&rig, from), 0);
    assert_left_owned(&rig, before, rows);
}

/// Managed's exit is Blocked while a one-shot laptop-control write is
/// unconfirmed (ServiceControlRuntime.cs 6932), as an explicit exit is: the
/// display-off reads and writes no thermal state. Once the record is read
/// back, the next display-off exits.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[tokio::test]
async fn a_pending_one_shot_record_exits_nothing_at_a_display_off() {
    use crate::installed::readiness::tests::mutation::one_shot::{pend, reconcile};
    let rig = owned_with_display().await;
    pend(&rig).await;
    let (rows, before, from) = (journal(&rig).len(), writes(&rig), sent(&rig));
    display(&rig, 0);
    lighting_tick(&rig).await;
    assert_eq!(thermal_sent(&rig, from), 0);
    assert_left_owned(&rig, before, rows);
    reconcile(&rig).await;
    display(&rig, 1);
    lighting_tick(&rig).await;
    display(&rig, 0);
    lighting_tick(&rig).await;
    assert_eq!(rows_after(&rig, rows), EXIT_ROWS);
    assert!(!owns(&rig) && !pending(&rig));
    rig.stop().await;
}

/// The recipe is paced to the exit's window before its first row, as at the
/// other boundaries: at a device pace that cannot finish it, nothing is
/// written.
#[tokio::test]
async fn an_exit_its_window_cannot_finish_writes_no_row() {
    let rig = owned_with_display().await;
    rig.port.state.lock().unwrap().latency = Some(Duration::from_millis(900));
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    display(&rig, 0);
    lighting_tick(&rig).await;
    rig.port.state.lock().unwrap().latency = None;
    assert_left_owned(&rig, before, rows);
}

/// The gate decides first: while it is set, unreadable or not read at all, a
/// display-off exits nothing here. A suspend's own preparation exits then.
#[tokio::test]
async fn a_display_off_without_a_clear_gate_exits_nothing() {
    let rig = owned_with_display().await;
    suspend(&rig);
    let (rows, from) = (journal(&rig).len(), sent(&rig));
    display(&rig, 0);
    lighting_tick(&rig).await;
    assert_eq!(thermal_sent(&rig, from), 0);
    assert_eq!(journal(&rig).len(), rows);
    assert!(owns(&rig));
}

/// Only the console display's off edge exits: its first reading, a repeated
/// or dimmed one and its return send nothing.
#[tokio::test]
async fn only_the_off_edge_exits() {
    let rig = owned_with_cleanup().await;
    let custody = rig.custody.clone();
    rig.runtime
        .read_console_display(move || custody.lifecycle.console_display());
    let (rows, from) = (journal(&rig).len(), sent(&rig));
    // Off before the first reading: there is no edge to read.
    for level in [0, 0, 1, 1, 2, 1] {
        display(&rig, level);
        origin_tick(&rig).await;
        assert_eq!(mode_setters(&rig, from), Vec::<Vec<u8>>::new(), "{level}");
        assert_eq!(journal(&rig).len(), rows, "{level}");
    }
    assert!(owns(&rig));
    display(&rig, 0);
    lighting_tick(&rig).await;
    assert!(!owns(&rig));
    rig.stop().await;
}

/// HyperBoost native did not enter stays on: one that was already active,
/// and one entered after a reading showed firmware out of the owned one,
/// whose stale journal entry is only settled.
#[tokio::test]
async fn an_external_hyperboost_stays_on_at_a_display_off() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = rig_at(files, SELECTOR_HYPERBOOST);
    wired(&rig).await;
    cleanup(&rig);
    watched(&rig).await;
    let (rows, from) = (journal(&rig).len(), sent(&rig));
    display(&rig, 0);
    origin_tick(&rig).await;
    assert_eq!(mode_setters(&rig, from), Vec::<Vec<u8>>::new());
    assert_eq!(journal(&rig).len(), rows);
    assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);

    let rig = owned_with_display().await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
    observed(&rig, 1).await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_HYPERBOOST; 2];
    observed(&rig, 2).await;
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    display(&rig, 0);
    origin_tick(&rig).await;
    assert_eq!(writes(&rig), before);
    assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)]);
    assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);
    assert!(!owns(&rig));
}

/// Firmware already out of owned HyperBoost gets no exit write at a
/// display-off: the ownership settles on the reading.
#[tokio::test]
async fn firmware_already_out_settles_read_only_at_a_display_off() {
    let rig = owned_with_display().await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    display(&rig, 0);
    lighting_tick(&rig).await;
    assert_eq!(writes(&rig), before);
    assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)]);
    assert!(!owns(&rig) && !pending(&rig));
    rig.stop().await;
}

/// The Service of a later generation that Setup activated over `files`, whose
/// journal rows carry another owner than the entry's. The model's custody
/// always writes; a restart of the same installation keeps its consumed epoch
/// and gets a recovery-only custody, which writes nothing (`ReadLease`).
async fn next_generation(files: MemoryFiles, selector: u8) -> Rig {
    let rig = restarted_at(files, selector).await;
    rig.custody.generation.store(8, Ordering::Release);
    rig
}

/// An entry of an earlier generation is not this one's to exit at a
/// display-off, though its battery, suspend and Stop exits still end it.
/// That generation ended in a completed drain whose exit was refused, or
/// HyperBoost was entered outside OpenBlade since; nothing durable tells
/// them apart, and managed adopts neither at an ordinary start. An entry
/// this process makes itself is exited.
#[tokio::test]
async fn an_earlier_generations_entry_is_left_on_at_a_display_off() {
    let entered = owned().await;
    let files = entered.files.clone();
    entered.stop_in_hyperboost().await;
    let rig = next_generation(files, SELECTOR_HYPERBOOST).await;
    watched(&rig).await;
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    display(&rig, 0);
    origin_tick(&rig).await;
    assert_left_owned(&rig, before, rows);
    stop(&rig).await.unwrap();
    assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
    assert!(!owns(&rig));
}

/// Each point a process can end at inside the exit, as a process that may
/// write finds it in the journal: before its first row the entry is still an
/// earlier generation's; any unsettled row, the Prepared one with no setter
/// behind it included, fences the store; and the Confirmed row ended the
/// ownership. None of them sends a thermal setter at the next process's start, ticks or
/// display-off, whether firmware still shows HyperBoost or not.
#[tokio::test]
async fn no_point_the_exit_can_end_at_replays_a_setter() {
    let rig = owned_with_display().await;
    let entry = journal(&rig).len();
    display(&rig, 0);
    lighting_tick(&rig).await;
    assert_eq!(rows_after(&rig, entry), EXIT_ROWS);
    let bytes = rig.files.read("thermal-mutation.journal").unwrap().unwrap();
    let lines: Vec<&[u8]> = bytes.split_inclusive(|byte| *byte == b'\n').collect();
    for written in 0..=EXIT_ROWS.len() {
        for selector in [SELECTOR_HYPERBOOST, SELECTOR_BALANCED] {
            let case = format!("{written} {selector}");
            let files = MemoryFiles::default();
            *files.bytes.lock().unwrap() = rig.files.bytes.lock().unwrap().clone();
            files.bytes.lock().unwrap().insert(
                "thermal-mutation.journal".into(),
                lines[..entry + written].concat(),
            );
            let next = next_generation(files, selector).await;
            watched(&next).await;
            let confirmed = written == EXIT_ROWS.len();
            assert_eq!(
                pending(&next),
                (1..EXIT_ROWS.len()).contains(&written),
                "{case}"
            );
            if confirmed {
                assert!(!owns(&next), "{case}");
            }
            let from = sent(&next);
            display(&next, 0);
            origin_tick(&next).await;
            if selector == SELECTOR_HYPERBOOST || pending(&next) {
                assert_eq!(mode_setters(&next, from), Vec::<Vec<u8>>::new(), "{case}");
                assert_eq!(selectors(&next), [selector; 2], "{case}");
            } else {
                // Out of HyperBoost only the saved intent is applied.
                assert!(
                    mode_setters(&next, from)
                        .iter()
                        .all(|setter| setter[2] != SELECTOR_HYPERBOOST),
                    "{case}"
                );
            }
        }
    }
}

/// A Service that starts after a crash reads through a recovery-only lease,
/// whose journal and mutation lane stay closed for the process
/// (`ReadLease::activate_mutation`, `durable_owner::activate_bound`), because
/// its predecessor's owner chain never reached Retired. Managed's own start
/// exits HyperBoost there; native cannot without adopting that chain, so it
/// ends it at no boundary: a tick on AC, an unplug, a display-off and Stop
/// each send no setter and write no row.
#[tokio::test]
async fn a_recovery_only_service_ends_hyperboost_at_no_boundary() {
    let entered = owned().await;
    let files = entered.files.clone();
    let rig = Rig::restarted(files);
    rig.custody.activation_refusal.store(3, Ordering::Release);
    rig.custody.generation.store(8, Ordering::Release);
    *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
    {
        let mut state = rig.port.state.lock().unwrap();
        state.selectors = [SELECTOR_HYPERBOOST; 2];
        state.fans = [0; 2];
    }
    rig.get().await;
    observed(&rig, 1).await;
    wired(&rig).await;
    cleanup(&rig);
    watched(&rig).await;
    let rows = journal(&rig).len();
    assert!(owns(&rig));
    origin_tick(&rig).await;
    display(&rig, 0);
    origin_tick(&rig).await;
    unplug(&rig);
    origin_tick(&rig).await;
    assert_left_owned(&rig, 0, rows);
    let error = stop(&rig).await.unwrap_err().to_string();
    assert!(error.contains(NOT_EXITED), "{error}");
    assert_left_owned(&rig, 0, rows);
}

/// The display-off scope admits the HyperBoost exit and nothing else: the
/// owned cleanup lane refuses any other permit under it before it reads that
/// permit's admission.
#[tokio::test]
async fn the_display_off_scope_admits_only_the_restore() {
    /// A cleanup permit that counts how often the lane reads its admission.
    struct Probe {
        restores: bool,
        reached: AtomicUsize,
    }
    impl Permit for Probe {
        fn authorize(&self) -> Option<ReadAdmission> {
            None
        }
        fn cleanup(&self) -> bool {
            self.reached.fetch_add(1, Ordering::AcqRel);
            true
        }
        fn restores_only(&self) -> bool {
            self.restores
        }
        fn resolve(
            &self,
            _: i32,
            _: crate::discovery::performance::ObservedPerformance,
            _: &AtomicBool,
        ) -> io::Result<Option<openblade_domain::thermal_mutation::Destination>> {
            Err(io::ErrorKind::PermissionDenied.into())
        }
        fn record(&self, _: openblade_domain::thermal_mutation::Progress) -> io::Result<()> {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }
    let rig = owned_with_display().await;
    let generation = rig.custody.lifecycle.low_power().unwrap().generation;
    let from = sent(&rig);
    for (scope, restores, reached) in [
        (CleanupScope::DisplayOff { generation }, false, 0),
        (CleanupScope::DisplayOff { generation }, true, 1),
        // What an exit in flight holds starts no job, not even its own kind.
        (CleanupScope::InFlight { generation }, true, 0),
        (CleanupScope::OwnedStop, false, 1),
    ] {
        let probe = Arc::new(Probe {
            restores,
            reached: AtomicUsize::new(0),
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        assert!(
            rig.reader
                .mutate_cleanup_in(probe.clone(), scope, deadline)
                .await
                .is_err()
        );
        assert_eq!(
            probe.reached.load(Ordering::Acquire),
            reached,
            "{scope:?} {restores}"
        );
    }
    assert_eq!(sent(&rig), from);
}
