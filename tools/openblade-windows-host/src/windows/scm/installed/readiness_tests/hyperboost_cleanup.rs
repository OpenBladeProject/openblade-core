//! The Service's own exit of owned HyperBoost at the coordinated Stop and at
//! a confirmed suspend (`hyperboost::cleanup`), under its cleanup admission.
//! Every Stop here is delivered in production order: SCM STOP revokes the
//! loaded origin first (`scm_host::installed_notice`), so no ordinary write
//! capture authorizes, and then the source drains. Each case drives the
//! drain or the suspend preparation over the rig's lifecycle, store and
//! scripted mailbox; no hardware or operating-system supplier is reached.
use super::*;
use std::time::Duration;

/// Managed's unowned exit, the `hyperboost-restore-balanced` pair.
const BALANCED_PAIR: [[u8; 4]; 2] = [[1, 1, 0, 0], [1, 2, 0, 0]];
/// The Balanced destination's wire value, which the exit's rows carry.
const BALANCED: i64 = 1;
const NOT_EXITED: &str = "Owned HyperBoost was not exited at Stop";
/// The keyboard lighting class, which the standby lighting Off of the
/// restore composition writes before the thermal cleanup.
const LIGHTING: u8 = 3;
/// `WTS_SESSION_LOCK`.
#[cfg(any(
    feature = "service-lighting-policy-v1",
    feature = "service-cooling-pad-v1"
))]
const LOCK: u32 = 7;
/// What the exit's own rows are once it settled.
#[cfg(any(
    feature = "service-lighting-policy-v1",
    feature = "service-cooling-pad-v1"
))]
const EXIT_ROWS: [(i64, u64); 6] = [
    (BALANCED, 0),
    (BALANCED, 1),
    (BALANCED, 2),
    (BALANCED, 3),
    (BALANCED, 4),
    (BALANCED, 5),
];
/// What a case changes on its rig before the boundary.
type Arrange = fn(&Rig);

/// `owned` with the Service's cleanup admission wired over the rig custody,
/// as `Runtime::native` wires `CleanupGuard`.
async fn owned_with_cleanup() -> Rig {
    let rig = owned().await;
    cleanup(&rig);
    rig
}
/// A journal row this slow leaves no boundary the time for an exit's six,
/// whatever its exchanges take.
const SLOW_ROW: Duration = Duration::from_millis(450);
/// `owned_with_cleanup` whose entry journaled its rows at `append` each, so
/// that the exit charges its own at that (`Permit::append_pace`). The rows
/// that follow are fast again.
async fn owned_at_row_pace(append: Duration) -> Rig {
    let rig = applied_game().await;
    *rig.files.paced_replace.lock().unwrap() = Some(("thermal-mutation.journal", append));
    let entered = hyperboost(&rig, 1, true).await;
    *rig.files.paced_replace.lock().unwrap() = None;
    assert_eq!(entered["result"]["status"], 1, "{entered}");
    assert!(rig.storage.append_pace().unwrap() >= append);
    cleanup(&rig);
    rig
}
fn cleanup(rig: &Rig) {
    let custody = rig.custody.clone();
    rig.runtime
        .read_cleanup(move |passed, scope| capture_cleanup(custody.clone(), passed, scope));
}
/// What a table of cases does to its rig.
type Change = fn(&Rig);
/// SCM STOP as production delivers it: the origin is revoked, then the
/// source drains within its own bound.
async fn stop(rig: &Rig) -> io::Result<()> {
    rig.origin.stop();
    let drained = rig.drain().await;
    rig.source.lock().await.confirm_drained().unwrap();
    drained
}
/// A drain that has `window`, on a test clock held as `Rig::drain` holds it.
async fn drain_within(rig: &Rig, window: Duration) -> io::Result<()> {
    rig.held(HeldClock::CatchUp, async {
        let deadline = Instant::now() + window;
        rig.source.lock().await.drain_by(deadline).await
    })
    .await
}
fn sent(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().sent.len()
}
/// The frames sent from `from` that are not the keyboard's.
fn thermal_sent(rig: &Rig, from: usize) -> usize {
    rig.port.state.lock().unwrap().sent[from..]
        .iter()
        .filter(|(class, ..)| !matches!(*class, 0 | LIGHTING))
        .count()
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
/// Runs `act` as the exit's `nth` setter is sent, after its intent row and
/// before its acknowledgement.
#[cfg(any(
    feature = "service-keyboard-driver-mode-v1",
    feature = "service-lighting-policy-v1"
))]
fn at_setter(rig: &Rig, nth: usize, act: impl Fn(&Custody) + Send + Sync + 'static) {
    let custody = Arc::downgrade(&rig.custody);
    let mut state = rig.port.state.lock().unwrap();
    let setter = state.writes + nth;
    state.before_write = Some(Arc::new(move |number| {
        if number == setter {
            act(&custody.upgrade().unwrap());
        }
    }));
}
#[cfg(any(
    feature = "service-lighting-policy-v1",
    feature = "service-cooling-pad-v1"
))]
fn session(rig: &Rig, change: u32) {
    rig.custody
        .console_locked
        .store(change == LOCK, Ordering::Release);
    rig.custody.lifecycle.ingress(SESSION_CHANGE, change);
}
/// Whether the owned cleanup lane, asked for a job under `scope`, gets as far
/// as reading its permit's admission. It refuses a scope that does not admit a
/// permit of this kind (`Permit::restores_only`) before that.
#[cfg(any(
    feature = "service-lighting-policy-v1",
    feature = "service-cooling-pad-v1"
))]
async fn reaches_the_lane(rig: &Rig, scope: CleanupScope, restores: bool) -> bool {
    use crate::discovery::performance::{ObservedPerformance, mutation::Permit};
    use openblade_domain::thermal_mutation::{Destination, Progress};
    /// A cleanup permit that no lane may run.
    struct Probe {
        restores: bool,
        reached: AtomicBool,
    }
    impl Permit for Probe {
        fn authorize(&self) -> Option<ReadAdmission> {
            None
        }
        fn cleanup(&self) -> bool {
            self.reached.store(true, Ordering::Release);
            true
        }
        fn restores_only(&self) -> bool {
            self.restores
        }
        fn resolve(
            &self,
            _: i32,
            _: ObservedPerformance,
            _: &AtomicBool,
        ) -> io::Result<Option<Destination>> {
            Err(io::ErrorKind::PermissionDenied.into())
        }
        fn record(&self, _: Progress) -> io::Result<()> {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }
    let probe = Arc::new(Probe {
        restores,
        reached: AtomicBool::new(false),
    });
    // Not the subject: a loaded host must still let the job reach the lane.
    let deadline = Instant::now() + HANG_GUARD;
    let refused = rig
        .reader
        .mutate_cleanup_in(probe.clone(), scope, deadline)
        .await;
    assert!(refused.is_err(), "{scope:?}");
    probe.reached.load(Ordering::Acquire)
}
/// What a Stop that exited nothing left: no setter, no row, HyperBoost on
/// and still owned.
fn assert_left_owned(rig: &Rig, writes_before: usize, rows_before: usize) {
    assert_eq!(writes(rig), writes_before);
    assert_eq!(journal(rig).len(), rows_before);
    assert_eq!(selectors(rig), [SELECTOR_HYPERBOOST; 2]);
    assert!(owns(rig));
    assert!(!pending(rig));
}

/// Managed `PrepareForShutdownAsync` exits owned HyperBoost at shutdown.
/// Native does it under the Service's cleanup admission, with the origin
/// already revoked: managed's unowned exit, the Balanced restore pair, each
/// setter behind its own journal row, settled by the exit's own readback of
/// Balanced with Automatic fans. The rows are the entering session's. No
/// saved intent is resolved or applied: the saved Performance stays saved
/// for the next start, and the documents are unchanged.
#[tokio::test]
async fn stop_exits_owned_hyperboost_to_balanced_with_readback() {
    let rig = owned_with_cleanup().await;
    let entry = journal(&rig).last().unwrap().clone();
    assert_eq!(
        (&entry["destination"], &entry["progress"]),
        (&json!(100), &json!(5))
    );
    let saved = [
        rig.files.read("profiles.json").unwrap(),
        rig.files.read("manual-overrides.json").unwrap(),
    ];
    let (rows, from) = (journal(&rig).len(), sent(&rig));
    stop(&rig).await.unwrap();
    assert_eq!(mode_setters(&rig, from), BALANCED_PAIR.map(|p| p.to_vec()));
    assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
    assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
    assert_eq!(
        rows_after(&rig, rows),
        [0, 1, 2, 3, 4, 5].map(|progress| (BALANCED, progress))
    );
    let exit = &journal(&rig)[rows..];
    for row in exit {
        assert!(row["requested"].is_null(), "{row}");
        assert_eq!(row["request"], exit[0]["request"], "{row}");
        for member in ["user_sid", "session", "caller_pid"] {
            assert_eq!(row[member], entry[member], "{member}: {row}");
        }
    }
    let id = exit[0]["request"].as_str().unwrap();
    assert!(is_step_request(id) && id != entry["request"], "{id}");
    assert!(!owns(&rig));
    assert!(!pending(&rig));
    assert_eq!(
        [
            rig.files.read("profiles.json").unwrap(),
            rig.files.read("manual-overrides.json").unwrap(),
        ],
        saved
    );
    assert_eq!(saved_performance(&rig), json!(2));
}
/// The saved plugged-in performance of the rig's Game rule.
fn saved_performance(rig: &Rig) -> Value {
    rig.files.document("profiles.json")["profiles"]["applicationProfiles"][0]["overrides"]
        ["pluggedIn"]["performance"]
        .clone()
}

/// A HyperBoost reading native did not enter is external at Stop too:
/// nothing is exited, read from firmware or written, and the Stop succeeds.
#[tokio::test]
async fn stop_leaves_an_external_hyperboost_without_a_read_or_a_write() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = rig_at(files, SELECTOR_HYPERBOOST);
    wired(&rig).await;
    cleanup(&rig);
    assert!(!owns(&rig));
    let (rows, from) = (journal(&rig).len(), sent(&rig));
    stop(&rig).await.unwrap();
    assert_eq!(sent(&rig), from);
    assert_eq!(journal(&rig).len(), rows);
    assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);
}

/// A reading since the entry that showed firmware out of HyperBoost ends the
/// ownership for the Stop exit too (`Tracker::left_hyperboost`). A
/// HyperBoost that appeared afterwards was entered outside OpenBlade: the
/// Stop reads and exits nothing, settles the journal, which still named the
/// entry, and succeeds, with a cleanup admission or without one.
#[tokio::test]
async fn stop_leaves_a_hyperboost_entered_after_an_observed_exit() {
    for composed in [true, false] {
        let rig = owned().await;
        if composed {
            cleanup(&rig);
        }
        rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
        observed(&rig, 1).await;
        rig.port.state.lock().unwrap().selectors = [SELECTOR_HYPERBOOST; 2];
        observed(&rig, 2).await;
        let (rows, from) = (journal(&rig).len(), sent(&rig));
        stop(&rig).await.unwrap();
        // Beside the keyboard owner the Stop still queries the keyboard.
        assert_eq!(thermal_sent(&rig, from), 0, "{composed}");
        assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2], "{composed}");
        assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)], "{composed}");
        assert!(!owns(&rig) && !pending(&rig), "{composed}");
    }
}

/// Firmware that already left HyperBoost gets no exit write at Stop. The
/// cleanup admission admits the read, so ownership settles in the journal
/// with a HyperBoost row Prepared and KnownNotSubmitted, as at the battery
/// boundary.
#[tokio::test]
async fn stop_settles_ownership_read_only_when_firmware_already_left() {
    let rig = owned_with_cleanup().await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    stop(&rig).await.unwrap();
    assert_eq!(writes(&rig), before);
    assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)]);
    assert!(!owns(&rig));
    assert!(!pending(&rig));
}

/// Every refusal before a setter leaves HyperBoost on and owned, with no row
/// and no setter, and the Stop reports it: an adapter 07/8C cannot classify,
/// no cleanup admission composed, a competing controller, unknown Windows
/// power, a managed journal it has not relinquished or that cannot be read,
/// and a battery reading Windows does not agree with.
#[tokio::test]
async fn a_refused_stop_exit_writes_nothing_and_is_reported() {
    let cases: [(&str, bool, Arrange); 7] = [
        ("unclassified power", true, |rig| {
            rig.port.state.lock().unwrap().actual = UNMAPPED_LEVEL;
        }),
        ("no cleanup admission", false, |_| {}),
        ("competing controller", true, |rig| {
            rig.custody.controller.store(true, Ordering::Release);
        }),
        ("unknown Windows power", true, |rig| {
            rig.port.state.lock().unwrap().windows_on_battery = Some(None);
        }),
        ("managed journal pending", true, |rig| {
            *rig.hyperboost.journal.lock().unwrap() = Some(Some(managed_journal(1)));
        }),
        ("managed journal unreadable", true, |rig| {
            *rig.hyperboost.journal.lock().unwrap() = None;
        }),
        ("battery reading under Windows AC", true, |rig| {
            let mut state = rig.port.state.lock().unwrap();
            state.actual = 0;
            state.windows_on_battery = Some(Some(false));
        }),
    ];
    for (case, composed, arrange) in cases {
        let rig = owned().await;
        if composed {
            cleanup(&rig);
        }
        arrange(&rig);
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        let error = stop(&rig).await.unwrap_err().to_string();
        assert!(error.contains(NOT_EXITED), "{case}: {error}");
        assert!(!error.contains("unresolved"), "{case}: {error}");
        assert_left_owned(&rig, before, rows);
    }
}

/// Managed exits at Stop through `SetHyperBoostCoreAsync(enabled: false)`,
/// which returns Blocked while the guardian startup requires recovery
/// (ServiceControlRuntime.cs 6909). Under the fence native exits nothing:
/// no frame is sent, no row is written, HyperBoost stays on and the journal
/// keeps it owned for the next start, and the Stop reports it. The exit
/// refuses before it captures the Service's cleanup admission
/// (`exit_owned_hyperboost_for`), so the cleanup lane's own fence
/// (`mutate_cleanup_in`) is never what stops it.
#[cfg(feature = "service-fan-stop-v1")]
#[tokio::test]
async fn a_fenced_startup_exits_nothing_at_stop() {
    use crate::installed::readiness::tests::mutation::fan_stop::fence;
    use openblade_domain::fan_stop::reservation::StartupDisposition;
    for disposition in [StartupDisposition::Unresolved, StartupDisposition::Unknown] {
        let rig = owned().await;
        let (custody, captures) = (rig.custody.clone(), Arc::new(AtomicUsize::new(0)));
        let counted = captures.clone();
        rig.runtime.read_cleanup(move |passed, scope| {
            counted.fetch_add(1, Ordering::AcqRel);
            capture_cleanup(custody.clone(), passed, scope)
        });
        fence(&rig, disposition);
        let (rows, before, from) = (journal(&rig).len(), writes(&rig), sent(&rig));
        let error = stop(&rig).await.unwrap_err().to_string();
        assert!(error.contains(NOT_EXITED), "{disposition:?}: {error}");
        assert!(!error.contains("unresolved"), "{disposition:?}: {error}");
        assert_eq!(sent(&rig), from, "{disposition:?}");
        assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
        assert_eq!(captures.load(Ordering::Acquire), 0, "{disposition:?}");
        assert_left_owned(&rig, before, rows);
    }
}

/// Managed's exit at Stop is Blocked while a one-shot laptop-control write
/// is unconfirmed (ServiceControlRuntime.cs 6932), after the guardian's
/// check: nothing is read or sent, no row is written, the journal keeps the
/// ownership and the Stop reports it. The exit refuses before it captures
/// the Service's cleanup admission.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[tokio::test]
async fn a_pending_one_shot_record_exits_nothing_at_stop() {
    use crate::installed::readiness::tests::mutation::one_shot::pend;
    let rig = owned().await;
    let (custody, captures) = (rig.custody.clone(), Arc::new(AtomicUsize::new(0)));
    let counted = captures.clone();
    rig.runtime.read_cleanup(move |passed, scope| {
        counted.fetch_add(1, Ordering::AcqRel);
        capture_cleanup(custody.clone(), passed, scope)
    });
    pend(&rig).await;
    let (rows, before, from) = (journal(&rig).len(), writes(&rig), sent(&rig));
    let error = stop(&rig).await.unwrap_err().to_string();
    assert!(
        error.contains(NOT_EXITED) && !error.contains("unresolved"),
        "{error}"
    );
    assert_eq!(sent(&rig), from);
    assert_eq!(captures.load(Ordering::Acquire), 0);
    assert_left_owned(&rig, before, rows);
}

/// A refusal of the exit itself, and how it is arranged.
#[cfg(any(
    feature = "service-fan-stop-v1",
    feature = "service-one-shot-laptop-controls-v1"
))]
#[derive(Clone, Copy, Debug)]
enum Refusal {
    #[cfg(feature = "service-fan-stop-v1")]
    Guardian,
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    OneShot,
}
#[cfg(any(
    feature = "service-fan-stop-v1",
    feature = "service-one-shot-laptop-controls-v1"
))]
impl Refusal {
    const ALL: &[Self] = &[
        #[cfg(feature = "service-fan-stop-v1")]
        Self::Guardian,
        #[cfg(feature = "service-one-shot-laptop-controls-v1")]
        Self::OneShot,
    ];
    async fn arrange(self, rig: &Rig) {
        match self {
            #[cfg(feature = "service-fan-stop-v1")]
            Self::Guardian => crate::installed::readiness::tests::mutation::fan_stop::fence(
                rig,
                openblade_domain::fan_stop::reservation::StartupDisposition::Unresolved,
            ),
            #[cfg(feature = "service-one-shot-laptop-controls-v1")]
            Self::OneShot => {
                crate::installed::readiness::tests::mutation::one_shot::pend(rig).await;
            }
        }
    }
}
/// Takes a reading that shows firmware out of owned HyperBoost.
#[cfg(any(
    feature = "service-fan-stop-v1",
    feature = "service-one-shot-laptop-controls-v1"
))]
async fn seen_out(rig: &Rig) {
    rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
    observed(rig, 1).await;
}

/// Managed decides whether HyperBoost is still owned
/// (ServiceControlRuntime.cs 13257-13290) before the guardian's recovery
/// (6909) or an unconfirmed one-shot write (6932) can block the exit. A
/// reading that ended the ownership therefore leaves the Stop nothing to
/// report, whether firmware stayed out or a HyperBoost was entered outside
/// OpenBlade since. Nothing is read or sent, and the journal is settled with
/// or without a cleanup admission, as managed retires its own. The same refusals
/// still hold an owned HyperBoost
/// (`a_fenced_startup_exits_nothing_at_stop`,
/// `a_pending_one_shot_record_exits_nothing_at_stop`).
#[cfg(any(
    feature = "service-fan-stop-v1",
    feature = "service-one-shot-laptop-controls-v1"
))]
#[tokio::test]
async fn an_ended_ownership_precedes_the_exits_refusals_at_stop() {
    for refusal in Refusal::ALL {
        for (composed, selector) in [
            (true, SELECTOR_BALANCED),
            (true, SELECTOR_HYPERBOOST),
            (false, SELECTOR_HYPERBOOST),
        ] {
            let case = format!("{refusal:?} {composed} {selector}");
            let rig = owned().await;
            if composed {
                cleanup(&rig);
            }
            seen_out(&rig).await;
            rig.port.state.lock().unwrap().selectors = [selector; 2];
            refusal.arrange(&rig).await;
            let (rows, from) = (journal(&rig).len(), sent(&rig));
            stop(&rig).await.unwrap();
            assert_eq!(thermal_sent(&rig, from), 0, "{case}");
            assert_eq!(selectors(&rig), [selector; 2], "{case}");
            assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)], "{case}");
            assert!(!owns(&rig) && !pending(&rig), "{case}");
        }
    }
}

/// A competing controller that appears once the exit's job is running ends
/// it at its next authorization: every row and exchange is admitted afresh
/// under the cleanup admission, so nothing follows the lost admission. At
/// the exit's first power reading nothing was resolved. At the first
/// setter's own reading only the Prepared row exists, which retires as known
/// not submitted. At the second setter's, the first was acknowledged: its
/// row stays unsettled, fences the store and is reported unresolved.
#[tokio::test]
async fn a_cleanup_admission_lost_inside_the_exit_stops_before_the_next_setter() {
    type Rows = &'static [(i64, u64)];
    let cases: [(usize, Rows, usize); 3] = [
        (1, &[], 0),
        (2, &[(BALANCED, 0), (BALANCED, 6)], 0),
        (3, &[(BALANCED, 0), (BALANCED, 1), (BALANCED, 2)], 1),
    ];
    for (at, expected, submitted) in cases {
        let rig = owned_with_cleanup().await;
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        at_power_read(&rig, at, |custody| {
            custody.controller.store(true, Ordering::Release);
        });
        let error = stop(&rig).await.unwrap_err().to_string();
        assert!(error.contains(NOT_EXITED), "{at}: {error}");
        assert_eq!(error.contains("unresolved"), submitted > 0, "{at}: {error}");
        assert_eq!(rows_after(&rig, rows), expected, "{at}");
        assert_eq!(writes(&rig) - before, submitted, "{at}");
        assert_eq!(pending(&rig), submitted > 0, "{at}");
        assert!(owns(&rig), "{at}");
    }
}

/// A setter that may have been submitted is never replayed. The exit stops,
/// its intent row stays unsettled and fences the store, and the Stop reports
/// the submission unresolved. A restarted Service finds the fence: its Stop
/// reports it again and sends no setter.
#[tokio::test]
async fn an_ambiguous_stop_exit_fences_the_store_without_replay() {
    let rig = owned_with_cleanup().await;
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    rig.port.state.lock().unwrap().fail_write = Some(before + 1);
    let error = stop(&rig).await.unwrap_err().to_string();
    assert!(
        error.contains(NOT_EXITED) && error.contains("unresolved"),
        "{error}"
    );
    assert_eq!(writes(&rig), before + 1);
    assert_eq!(rows_after(&rig, rows), [(BALANCED, 0), (BALANCED, 1)]);
    assert!(pending(&rig));
    assert!(owns(&rig));
    // The next process reads the same fence once a capture gives it the
    // store: its reconciliation and its own Stop exit both send nothing.
    let restarted = Rig::restarted(rig.files.clone());
    *restarted.custody.origin_for_fan.lock().unwrap() = Some(restarted.origin.clone());
    restarted.port.state.lock().unwrap().selectors = [SELECTOR_HYPERBOOST; 2];
    wired(&restarted).await;
    cleanup(&restarted);
    report(&restarted, 1, Some(r"C:\Games\Game.exe")).await;
    let from = sent(&restarted);
    let error = stop(&restarted).await.unwrap_err().to_string();
    assert!(
        error.contains(NOT_EXITED) && error.contains("unresolved"),
        "{error}"
    );
    // The unsettled row stops the exit before any exchange, not only
    // before its setter.
    assert_eq!(thermal_sent(&restarted, from), 0);
    assert_eq!(writes(&restarted), 0);
    assert_eq!(rows_after(&restarted, rows), [(BALANCED, 0), (BALANCED, 1)]);
}

/// The exit is paced to what is left of the drain before its first row
/// (`Pace::covers_before_rows`): at a device pace that cannot finish the
/// recipe by the drain's deadline it writes no row and sends no setter, and
/// the Stop reports HyperBoost left on. With the time, the same pace exits.
#[tokio::test]
async fn the_stop_exit_is_paced_to_the_drain_and_writes_no_row_it_cannot_finish() {
    for (window, exited) in [(1000, false), (5000, true)] {
        let rig = owned_with_cleanup().await;
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        rig.origin.stop();
        // 150 ms an exchange, of which the exit needs nine: 1350 ms before
        // any row is charged.
        rig.port.state.lock().unwrap().latency = Some(Duration::from_millis(60));
        let stopped = drain_within(&rig, Duration::from_millis(window)).await;
        assert_eq!(stopped.is_ok(), exited, "{window}: {stopped:?}");
        if exited {
            assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
            assert_eq!(rows_after(&rig, rows).last(), Some(&(BALANCED, 5)));
            assert!(!owns(&rig));
        } else {
            assert!(stopped.unwrap_err().to_string().contains(NOT_EXITED));
            assert_left_owned(&rig, before, rows);
        }
    }
}

/// The exit charges its rows at the pace of the journal's last ones, here the
/// entry's own: a journal too slow for them in the drain's time writes no row, on a
/// device that answers at once.
#[tokio::test]
async fn the_stop_exit_charges_its_rows_at_the_journals_pace() {
    for (append, exited) in [(Duration::from_millis(100), true), (SLOW_ROW, false)] {
        let rig = owned_at_row_pace(append).await;
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        rig.origin.stop();
        let stopped = drain_within(&rig, Duration::from_secs(2)).await;
        assert_eq!(stopped.is_ok(), exited, "{append:?}: {stopped:?}");
        if exited {
            assert_eq!(rows_after(&rig, rows).last(), Some(&(BALANCED, 5)));
            assert!(!owns(&rig));
        } else {
            assert_left_owned(&rig, before, rows);
        }
    }
}

const JOURNAL: &str = "thermal-mutation.journal";

/// An exit the Service makes on its own journals its rows for the session
/// that entered, so only that user's store names an owner; another user's
/// store reads the ownership and writes nothing for it.
#[tokio::test]
async fn only_the_entering_users_store_names_the_owner() {
    let rig = owned().await;
    let entry = journal(&rig).last().unwrap().clone();
    let own = Storage::open(Box::new(rig.files.clone()), SID).unwrap();
    let owner = own.hyperboost_owner().unwrap();
    assert_eq!(
        json!([owner.sid, owner.caller_pid, owner.session]),
        json!([entry["user_sid"], entry["caller_pid"], entry["session"]])
    );
    let other = Storage::open(Box::new(rig.files.clone()), "S-1-5-21-111-222-333-1002").unwrap();
    assert!(other.owns_hyperboost());
    assert_eq!(other.hyperboost_owner(), None);
    cleanup(&rig);
    stop(&rig).await.unwrap();
    let after = Storage::open(Box::new(rig.files.clone()), SID).unwrap();
    assert_eq!(after.hyperboost_owner(), None);
}

/// The Stop order is the keyboard release, the fan handback, then the
/// HyperBoost exit (`GuardedStatus::drain_by`). The handback goes first
/// because the history admits no performance row behind an open fan owner,
/// which refuses the exit and its read-only settlement alike. Here firmware
/// left owned HyperBoost outside OpenBlade and the user then took manual
/// fans: the Stop hands the fans back and, with that owner closed, settles
/// the HyperBoost ownership in the same drain. In the other order the
/// settlement is refused, the Stop fails and the ownership is left behind.
#[tokio::test]
async fn stop_hands_the_fans_back_before_it_settles_owned_hyperboost() {
    let rig = owned_with_cleanup().await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
    let fan = rig.request(fan_request(180, Some(1), 3700)).await;
    assert_eq!(fan["result"]["status"], 1, "{fan}");
    assert_eq!(rig.port.state.lock().unwrap().fans, [1; 2]);
    assert!(rig.storage.outstanding_fan() && owns(&rig));
    let rows = journal(&rig).len();
    stop(&rig).await.unwrap();
    assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
    let after = &journal(&rig)[rows..];
    let handed_back = after
        .iter()
        .position(|row| row.get("fan").is_some() && row["progress"] == 50)
        .unwrap();
    let settled = after
        .iter()
        .position(|row| row["destination"] == 100 && row["progress"] == 0)
        .unwrap();
    assert!(handed_back < settled, "{after:?}");
    assert_eq!(after.last().unwrap()["progress"], 6, "{after:?}");
    assert!(!rig.storage.outstanding_fan());
    assert!(!owns(&rig));
    assert!(!pending(&rig));
}

/// A failed fan handback does not skip the HyperBoost exit's attempt, and
/// the exit never writes behind the fan owner it leaves open: the Stop keeps
/// the handback's error, HyperBoost's ownership stays, and no performance
/// row follows the unsettled fan rows.
#[tokio::test]
async fn a_failed_fan_handback_leaves_owned_hyperboost_without_a_row() {
    let rig = owned_with_cleanup().await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
    let fan = rig.request(fan_request(181, Some(1), 3700)).await;
    assert_eq!(fan["result"]["status"], 1, "{fan}");
    let (rows, before) = (journal(&rig).len(), writes(&rig));
    rig.port.state.lock().unwrap().fail_write = Some(before + 1);
    let error = stop(&rig).await.unwrap_err().to_string();
    assert!(!error.contains(NOT_EXITED), "{error}");
    let after = &journal(&rig)[rows..];
    assert!(
        after.iter().all(|row| row.get("fan").is_some()),
        "{after:?}"
    );
    assert!(owns(&rig));
}

/// An adapter level 07/8C maps to no class, which reads as unclassified
/// external power under Windows AC.
const UNMAPPED_LEVEL: u8 = 0x10;
/// The power readings that refuse the exit's setters: unclassified external
/// power, and a battery reading while Windows reports AC.
const NO_EXIT_CLASS: [(&str, Arrange); 2] = [
    ("unclassified", |rig| {
        rig.port.state.lock().unwrap().actual = UNMAPPED_LEVEL;
    }),
    ("battery under Windows AC", |rig| {
        let mut state = rig.port.state.lock().unwrap();
        state.actual = 0;
        state.windows_on_battery = Some(Some(false));
    }),
];
/// A Service restarted over `files`, wired as `owned_with_cleanup` wires its
/// rig, with firmware at `selector` and Automatic fans.
async fn restarted_at(files: MemoryFiles, selector: u8) -> Rig {
    restarted_as(files, selector, 8).await
}
/// `restarted_at` as the process `generation`, whose rows carry that owner: a
/// `Rig` starts as 7, so 8 is another process than the one that entered. The
/// lease binds the owner when it activates, so it is set before anything runs.
async fn restarted_as(files: MemoryFiles, selector: u8, generation: u8) -> Rig {
    started(files, selector, |rig| {
        rig.custody.generation.store(generation, Ordering::Release);
    })
    .await
}
/// `restarted_at` as the process `arrange` made of it before anything ran.
async fn started(files: MemoryFiles, selector: u8, arrange: impl FnOnce(&Rig)) -> Rig {
    let rig = Rig::restarted(files);
    arrange(&rig);
    *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
    {
        let mut state = rig.port.state.lock().unwrap();
        state.selectors = [selector; 2];
        state.fans = [0; 2];
    }
    rig.get().await;
    observed(&rig, 1).await;
    wired(&rig).await;
    cleanup(&rig);
    rig
}

/// Firmware already out of owned HyperBoost is settled read-only at Stop
/// whatever the adapter reads. The settlement sends no setter, so the power
/// class that would refuse the exit's setters has no part in it, and
/// managed ends its ownership at any observation with HyperBoost inactive.
/// Refused instead, the journal kept an entry firmware had left and the
/// Stop reported a HyperBoost that was not on.
#[tokio::test]
async fn stop_settles_firmware_already_out_whatever_the_power_reading() {
    for (case, arrange) in NO_EXIT_CLASS {
        let rig = owned_with_cleanup().await;
        rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
        arrange(&rig);
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        stop(&rig).await.unwrap();
        assert_eq!(writes(&rig), before, "{case}");
        assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)], "{case}");
        assert!(!owns(&rig) && !pending(&rig), "{case}");
    }
}

/// The settlement reaches the next start: a HyperBoost entered outside
/// OpenBlade while the Service was down is not owned, and the restarted
/// Stop sends no setter over it, whether the first Stop read an
/// unclassifiable adapter or a full one.
#[tokio::test]
async fn an_entry_settled_at_stop_is_not_owned_by_the_next_start() {
    for level in [UNMAPPED_LEVEL, 15] {
        let rig = owned_with_cleanup().await;
        {
            let mut state = rig.port.state.lock().unwrap();
            state.selectors = [SELECTOR_BALANCED; 2];
            state.actual = level;
        }
        stop(&rig).await.unwrap();
        let restarted = restarted_at(rig.files.clone(), SELECTOR_HYPERBOOST).await;
        assert!(!owns(&restarted), "{level}");
        let from = sent(&restarted);
        stop(&restarted).await.unwrap();
        assert_eq!(thermal_sent(&restarted, from), 0, "{level}");
        assert_eq!(selectors(&restarted), [SELECTOR_HYPERBOOST; 2], "{level}");
    }
}

/// The Stop exit leaves Balanced and records nothing as intent: the
/// restarted Service applies the saved Performance for the Game rule over
/// it, reports no change outside OpenBlade, owns nothing, and its own Stop
/// sends no thermal frame.
#[tokio::test]
async fn a_restart_after_the_stop_exit_applies_the_saved_intent() {
    let rig = owned_with_cleanup().await;
    stop(&rig).await.unwrap();
    assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
    let restarted = restarted_at(rig.files.clone(), SELECTOR_BALANCED).await;
    let applied = report(&restarted, 1, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(applied["result"]["status"], 1, "{applied}");
    assert_eq!(selectors(&restarted), [SELECTOR_PERFORMANCE; 2]);
    assert!(!owns(&restarted));
    let status = observed(&restarted, 2).await;
    assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
    let from = sent(&restarted);
    stop(&restarted).await.unwrap();
    assert_eq!(thermal_sent(&restarted, from), 0);
}

/// The exit journals its rows for the session that entered, through that
/// user's store. When the entry is another user's than the latest capture's,
/// the Stop reads the ownership but cannot write its rows: it sends nothing
/// and reports the HyperBoost it leaves on.
#[tokio::test]
async fn stop_refuses_an_entry_the_latest_captures_user_did_not_make() {
    const OTHER: &str = "S-1-5-21-111-222-333-1002";
    let entered = owned().await;
    let files = entered.files.clone();
    entered.stop_in_hyperboost().await;
    // The entry as another user made it: its rows name that user.
    let rows = files.read("thermal-mutation.journal").unwrap().unwrap();
    let rows: String = String::from_utf8(rows)
        .unwrap()
        .lines()
        .map(|row| {
            let row = if row.contains(r#""destination":100"#) {
                row.replace(SID, OTHER)
            } else {
                row.to_owned()
            };
            row + "\n"
        })
        .collect();
    files
        .bytes
        .lock()
        .unwrap()
        .insert("thermal-mutation.journal".into(), rows.into_bytes());
    let rig = restarted_at(files, SELECTOR_HYPERBOOST).await;
    // The rig's own user captures: its store is the latest.
    report(&rig, 1, Some(r"C:\Games\Game.exe")).await;
    assert!(owns(&rig));
    assert_eq!(rig.storage.hyperboost_owner(), None);
    let (rows, from) = (journal(&rig).len(), sent(&rig));
    let error = stop(&rig).await.unwrap_err().to_string();
    assert!(
        error.contains(NOT_EXITED) && !error.contains("unresolved"),
        "{error}"
    );
    assert_eq!(thermal_sent(&rig, from), 0);
    assert_eq!(journal(&rig).len(), rows);
    assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);
}

/// Beside the keyboard owner (`service-keyboard-driver-mode-v1`), whose
/// Normal release shares the Stop drain and is the suspend preparation the
/// HyperBoost exit follows (`low_power_cleanup`).
#[cfg(feature = "service-keyboard-driver-mode-v1")]
mod beside_the_keyboard {
    use super::*;
    use crate::installed::readiness::thermal_mutation::{HyperBoostCleanupExit as Exit, Release};

    const NORMAL: u8 = 0;
    const DRIVER: u8 = 3;

    /// The serving loop's keyboard step, which prepares a new suspend
    /// generation first (`GuardedStatus::maintain_driver_mode`).
    pub(super) async fn keyboard_tick(rig: &Rig) {
        let work = Box::pin(async {
            let maintain = rig.source.lock().await.maintain_driver_mode();
            if let Some(maintain) = maintain {
                maintain.await.unwrap();
            }
        });
        // The suspend's window is on this clock, and only the tick's own job
        // threads move it: a loaded host spends none of it.
        crate::installed::readiness::tests::mutation::frozen(&rig.port, work).await;
        rig.port.arrive(None, None);
    }
    pub(super) fn keyboard(rig: &Rig) -> u8 {
        rig.port.state.lock().unwrap().device_mode
    }
    /// `owned_with_cleanup` whose keyboard the owner then claimed.
    pub(super) async fn owned_with_keyboard() -> Rig {
        claimed(owned_with_cleanup().await).await
    }
    /// `rig` once the owner claimed its keyboard.
    async fn claimed(rig: Rig) -> Rig {
        let observed = rig
            .request(json!({"operation":"observeState","version":95,"requestId":"dddddddd-bbbb-cccc-dddd-000000000071","includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0}))
            .await;
        assert_eq!(observed["success"], true, "{observed}");
        keyboard_tick(&rig).await;
        assert_eq!(keyboard(&rig), DRIVER);
        rig
    }
    /// The positions, among the frames sent from `from`, of the keyboard's
    /// Normal setter and of the first 0D/02 mode setter.
    fn release_and_exit(rig: &Rig, from: usize) -> (Option<usize>, Option<usize>) {
        let state = rig.port.state.lock().unwrap();
        let sent = &state.sent[from..];
        (
            sent.iter().position(|(class, command, payload, _)| {
                (*class, *command, payload.as_slice()) == (0, 0x04, &[0, 0])
            }),
            sent.iter()
                .position(|(class, command, ..)| (*class, *command) == (13, 2)),
        )
    }
    pub(super) fn prepared(rig: &Rig) -> (Option<Release>, Option<Exit>) {
        (
            rig.runtime.low_power_outcome_for_tests(),
            rig.runtime.low_power_hyperboost_for_tests(),
        )
    }

    /// Stop releases the keyboard before it exits HyperBoost, and both
    /// complete inside the one drain.
    #[tokio::test]
    async fn stop_releases_the_keyboard_before_it_exits_owned_hyperboost() {
        let rig = owned_with_keyboard().await;
        let from = sent(&rig);
        stop(&rig).await.unwrap();
        let (release, exit) = release_and_exit(&rig, from);
        assert!(release.unwrap() < exit.unwrap(), "{release:?} {exit:?}");
        assert_eq!(keyboard(&rig), NORMAL);
        assert_eq!(rig.runtime.driver_mode_release(), Some(Release::Restored));
        assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
        assert!(!owns(&rig));
    }

    /// A pending one-shot record holds the keyboard in Driver mode at Stop,
    /// as managed's release refuses (ServiceControlRuntime.cs 13859), while
    /// the fan handback still reaches firmware's own state: native's
    /// declared difference from managed, which pauses it
    /// (`one_shot_mutation`), since its writes touch none of the one-shot
    /// controls and the handoff is reached directly. The fan request read
    /// firmware out of HyperBoost, which ended that ownership, so the record
    /// leaves the Stop no exit to refuse.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    #[tokio::test]
    async fn a_pending_one_shot_record_holds_the_keyboard_but_not_the_fans_at_stop() {
        use crate::installed::readiness::tests::mutation::one_shot::pend;
        let rig = owned_with_keyboard().await;
        rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
        let fan = rig.request(fan_request(182, Some(1), 3700)).await;
        assert_eq!(fan["result"]["status"], 1, "{fan}");
        pend(&rig).await;
        stop(&rig).await.unwrap();
        assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
        assert!(!rig.storage.outstanding_fan());
        assert!(!owns(&rig));
        assert_eq!(keyboard(&rig), DRIVER);
        assert_eq!(rig.runtime.driver_mode_release(), Some(Release::Unsettled));
    }

    /// Stops the origin the custody reads (`owned_for_stop`).
    fn stop_origin(custody: &Custody) {
        let origin = custody.origin_for_fan.lock().unwrap();
        origin.as_ref().unwrap().stop();
    }
    /// `owned_with_keyboard`, whose custody reads the origin's lifetime as
    /// `ReadLease` does.
    async fn owned_for_stop() -> Rig {
        let rig = owned_with_keyboard().await;
        *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
        rig
    }

    /// A suspend's own exit that Stop overtakes finishes too, on the
    /// revoked origin's owned-Stop trust: as setter 1 is sent, at setter 2's
    /// own adapter reading, and as setter 2 is sent. Each setter is sent once
    /// and the Stop succeeds. The keyboard was released before the exit
    /// began. The Stop that also drops the exit's caller is the same path for
    /// both scopes (`a_stop_that_drops_the_tick_still_waits_for_the_exit`).
    #[tokio::test]
    async fn a_stop_waits_for_a_suspend_exit_in_flight() {
        let points: [(&str, Arrange); 3] = [
            ("setter 1", |rig| at_setter(rig, 1, stop_origin)),
            ("between the setters", |rig| {
                at_power_read(rig, 3, stop_origin);
            }),
            ("setter 2", |rig| at_setter(rig, 2, stop_origin)),
        ];
        for (point, arrange) in points {
            let rig = owned_for_stop().await;
            let (rows, from) = (journal(&rig).len(), sent(&rig));
            arrange(&rig);
            suspend(&rig);
            keyboard_tick(&rig).await;
            assert!(rig.origin.verify().is_err(), "{point}");
            assert_eq!(keyboard(&rig), NORMAL, "{point}");
            rig.drain().await.unwrap();
            assert_eq!(
                mode_setters(&rig, from),
                BALANCED_PAIR.map(|p| p.to_vec()),
                "{point}"
            );
            assert_eq!(
                rows_after(&rig, rows),
                [0, 1, 2, 3, 4, 5].map(|progress| (BALANCED, progress)),
                "{point}"
            );
            assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2], "{point}");
            assert!(!owns(&rig) && !pending(&rig), "{point}");
        }
    }

    /// A Stop that overtakes a suspend's exit before its first setter's
    /// intent ends it with nothing submitted, and cannot make its own: the
    /// low-power gate refuses `CleanupScope::OwnedStop`. HyperBoost stays on
    /// and owned, and the Stop reports it.
    #[tokio::test]
    async fn a_stop_before_a_suspend_exits_first_setter_leaves_hyperboost_on() {
        let points: [(usize, &[(i64, u64)]); 2] = [(1, &[]), (2, &[(BALANCED, 0), (BALANCED, 6)])];
        for (at, expected) in points {
            let rig = owned_for_stop().await;
            let (rows, before) = (journal(&rig).len(), writes(&rig));
            at_power_read(&rig, at, stop_origin);
            suspend(&rig);
            keyboard_tick(&rig).await;
            assert!(rig.origin.verify().is_err(), "{at}");
            let error = rig.drain().await.unwrap_err().to_string();
            assert!(
                error.contains(NOT_EXITED) && !error.contains("unresolved"),
                "{at}: {error}"
            );
            assert_eq!(writes(&rig), before, "{at}");
            assert_eq!(rows_after(&rig, rows), expected, "{at}");
            assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2], "{at}");
            assert!(owns(&rig) && !pending(&rig), "{at}");
            assert_eq!(keyboard(&rig), NORMAL, "{at}");
        }
    }

    /// No HyperBoost failure skips the keyboard release at Stop: an exit
    /// that is refused, one whose setter may have been submitted and one the
    /// drain has no time for each leave the keyboard restored to Normal. An
    /// exit ahead of the release would have left its unsettled row, at
    /// which the release refuses (`Release::Unsettled`).
    #[tokio::test]
    async fn a_failed_stop_exit_never_skips_the_keyboard_release() {
        // The drain's bound from the Stop. The keyboard keeps its own share
        // from its start, so a drain with no time left still releases it.
        let cases: [(&str, Duration, Arrange); 3] = [
            ("refused", Duration::from_secs(60), |rig| {
                *rig.hyperboost.journal.lock().unwrap() = Some(Some(managed_journal(1)));
            }),
            ("ambiguous", Duration::from_secs(60), |rig| {
                let mut state = rig.port.state.lock().unwrap();
                state.fail_write = Some(state.writes + 1);
            }),
            ("no time", Duration::ZERO, |_| {}),
        ];
        for (case, window, arrange) in cases {
            let rig = owned_with_keyboard().await;
            arrange(&rig);
            let rows = journal(&rig).len();
            rig.origin.stop();
            let stopped = drain_within(&rig, window).await;
            let error = stopped.unwrap_err().to_string();
            assert!(error.contains(NOT_EXITED), "{case}: {error}");
            if case != "ambiguous" {
                assert_eq!(journal(&rig).len(), rows, "{case}");
            }
            assert_eq!(
                error.contains("unresolved"),
                case == "ambiguous",
                "{case}: {error}"
            );
            assert_eq!(keyboard(&rig), NORMAL, "{case}");
            assert_eq!(
                rig.runtime.driver_mode_release(),
                Some(Release::Restored),
                "{case}"
            );
            assert!(owns(&rig), "{case}");
            // The fixture applies the first channel of a setter whose reply
            // fails, so only an exit that sent nothing leaves both selectors.
            if case != "ambiguous" {
                assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2], "{case}");
            }
        }
    }

    /// A confirmed suspend releases the keyboard and then exits owned
    /// HyperBoost to Balanced under that generation's cleanup admission,
    /// once. Nothing is acquired or entered while the gate is set. After the
    /// resume the reconciliation applies the saved Performance from the
    /// Balanced the exit left as OpenBlade's own; HyperBoost is never
    /// entered again.
    #[tokio::test]
    async fn a_suspend_releases_the_keyboard_then_exits_owned_hyperboost() {
        let rig = owned_with_keyboard().await;
        let (rows, from) = (journal(&rig).len(), sent(&rig));
        suspend(&rig);
        keyboard_tick(&rig).await;
        assert_eq!(
            prepared(&rig),
            (Some(Release::Restored), Some(Exit::Exited))
        );
        let (release, exit) = release_and_exit(&rig, from);
        assert!(release.unwrap() < exit.unwrap(), "{release:?} {exit:?}");
        assert_eq!(mode_setters(&rig, from), BALANCED_PAIR.map(|p| p.to_vec()));
        assert_eq!(
            (keyboard(&rig), selectors(&rig)),
            (NORMAL, [SELECTOR_BALANCED; 2])
        );
        assert_eq!(rows_after(&rig, rows).last(), Some(&(BALANCED, 5)));
        assert!(!owns(&rig) && !pending(&rig));
        // The same generation is prepared once, and the gate admits nothing.
        let quiet = sent(&rig);
        for _ in 0..2 {
            keyboard_tick(&rig).await;
            tick(&rig).await;
        }
        assert_eq!(sent(&rig), quiet);
        assert_eq!(
            (keyboard(&rig), selectors(&rig)),
            (NORMAL, [SELECTOR_BALANCED; 2])
        );
        // Windows reports the system active again.
        resume(&rig);
        tick(&rig).await;
        assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2]);
        let setters = mode_setters(&rig, from);
        assert!(
            setters
                .iter()
                .all(|setter| setter[2] != SELECTOR_HYPERBOOST),
            "{setters:?}"
        );
        assert!(!owns(&rig));
        rig.origin.stop();
        rig.stop().await;
    }

    /// No HyperBoost failure skips the keyboard release at a suspend either,
    /// and each leaves HyperBoost owned: a refusal and an exit the window
    /// has no time for write nothing; a setter that may have been submitted
    /// fences the store, and the next suspend replays nothing.
    #[tokio::test]
    async fn a_failed_suspend_exit_never_skips_the_keyboard_release() {
        // Only the pace of the rows leaves no time: a latency that did would
        // have to leave the keyboard its own, and the rig's clock charges the
        // exit nothing of what the release before it took.
        let cases: [(&str, Exit, Arrange); 3] = [
            ("refused", Exit::Refused, |rig| {
                *rig.hyperboost.journal.lock().unwrap() = Some(Some(managed_journal(1)));
            }),
            ("ambiguous", Exit::Unresolved, |rig| {
                let mut state = rig.port.state.lock().unwrap();
                state.fail_write = Some(state.writes + 1);
            }),
            ("no time", Exit::Refused, |_| {}),
        ];
        for (case, expected, arrange) in cases {
            let rig = if case == "no time" {
                claimed(owned_at_row_pace(SLOW_ROW).await).await
            } else {
                owned_with_keyboard().await
            };
            arrange(&rig);
            let (rows, before) = (journal(&rig).len(), writes(&rig));
            suspend(&rig);
            keyboard_tick(&rig).await;
            assert_eq!(
                prepared(&rig),
                (Some(Release::Restored), Some(expected)),
                "{case}"
            );
            assert_eq!(keyboard(&rig), NORMAL, "{case}");
            assert!(owns(&rig), "{case}");
            let ambiguous = expected == Exit::Unresolved;
            assert_eq!(writes(&rig) - before, usize::from(ambiguous), "{case}");
            assert_eq!(pending(&rig), ambiguous, "{case}");
            if !ambiguous {
                assert_eq!(journal(&rig).len(), rows, "{case}");
                continue;
            }
            // The next suspend finds the fence and replays nothing.
            assert_eq!(rows_after(&rig, rows), [(BALANCED, 0), (BALANCED, 1)]);
            rig.port.state.lock().unwrap().fail_write = None;
            resume(&rig);
            tick(&rig).await;
            let from = sent(&rig);
            suspend(&rig);
            keyboard_tick(&rig).await;
            assert_eq!(prepared(&rig).1, Some(Exit::Unresolved), "{case}");
            assert_eq!(thermal_sent(&rig, from), 0, "{case}");
            assert_eq!(writes(&rig) - before, 1, "{case}");
            assert_eq!(rows_after(&rig, rows), [(BALANCED, 0), (BALANCED, 1)]);
        }
    }

    /// A low-power boundary exits through the same managed setter, which is
    /// Blocked while the guardian startup requires recovery
    /// (ServiceControlRuntime.cs 6909), as the keyboard release is (13854):
    /// the preparation refuses both, sends nothing and leaves HyperBoost on,
    /// owned in the journal, and the keyboard in Driver mode.
    #[cfg(feature = "service-fan-stop-v1")]
    #[tokio::test]
    async fn a_fenced_startup_exits_nothing_at_a_suspend() {
        use crate::installed::readiness::tests::mutation::fan_stop::fence;
        use openblade_domain::fan_stop::reservation::StartupDisposition;
        let rig = owned_with_keyboard().await;
        fence(&rig, StartupDisposition::Unresolved);
        let (rows, before, from) = (journal(&rig).len(), writes(&rig), sent(&rig));
        suspend(&rig);
        keyboard_tick(&rig).await;
        assert_eq!(prepared(&rig).1, Some(Exit::Refused));
        assert_eq!(sent(&rig), from);
        assert_eq!(
            (keyboard(&rig), selectors(&rig)),
            (DRIVER, [SELECTOR_HYPERBOOST; 2])
        );
        assert_left_owned(&rig, before, rows);
    }

    /// A low-power boundary's exit is Blocked while a one-shot
    /// laptop-control write is unconfirmed (ServiceControlRuntime.cs 6932),
    /// as the keyboard release is (13859): both are refused before anything
    /// is sent. Once the record is read back, the next suspend exits.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    #[tokio::test]
    async fn a_pending_one_shot_record_exits_nothing_at_a_suspend() {
        use crate::installed::readiness::tests::mutation::one_shot::{pend, reconcile};
        let rig = owned_with_keyboard().await;
        pend(&rig).await;
        let (rows, before, from) = (journal(&rig).len(), writes(&rig), sent(&rig));
        suspend(&rig);
        keyboard_tick(&rig).await;
        assert_eq!(
            prepared(&rig),
            (Some(Release::Unsettled), Some(Exit::Refused))
        );
        assert_eq!(thermal_sent(&rig, from), 0);
        assert_eq!(keyboard(&rig), DRIVER);
        assert_left_owned(&rig, before, rows);
        resume(&rig);
        reconcile(&rig).await;
        suspend(&rig);
        keyboard_tick(&rig).await;
        assert_eq!(
            prepared(&rig),
            (Some(Release::Restored), Some(Exit::Exited))
        );
        assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
    }

    /// An ended ownership precedes the exit's refusals at a suspend too: the
    /// journal is settled, while the keyboard's release keeps its own.
    #[cfg(any(
        feature = "service-fan-stop-v1",
        feature = "service-one-shot-laptop-controls-v1"
    ))]
    #[tokio::test]
    async fn an_ended_ownership_precedes_the_exits_refusals_at_a_suspend() {
        for refusal in Refusal::ALL {
            let rig = owned_with_keyboard().await;
            seen_out(&rig).await;
            refusal.arrange(&rig).await;
            let (rows, from) = (journal(&rig).len(), sent(&rig));
            suspend(&rig);
            keyboard_tick(&rig).await;
            assert_eq!(prepared(&rig).1, Some(Exit::Settled), "{refusal:?}");
            assert_eq!(keyboard(&rig), DRIVER, "{refusal:?}");
            assert_eq!(thermal_sent(&rig, from), 0, "{refusal:?}");
            assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)], "{refusal:?}");
            assert!(!owns(&rig) && !pending(&rig), "{refusal:?}");
        }
    }

    /// A HyperBoost entered after a reading showed firmware out of the
    /// owned one is not OpenBlade's at a suspend either: the keyboard is
    /// released, no thermal frame is sent, and only the journal is settled.
    #[tokio::test]
    async fn a_suspend_leaves_a_hyperboost_entered_after_an_observed_exit() {
        let rig = owned_with_keyboard().await;
        rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
        observed(&rig, 1).await;
        rig.port.state.lock().unwrap().selectors = [SELECTOR_HYPERBOOST; 2];
        observed(&rig, 2).await;
        let (rows, from) = (journal(&rig).len(), sent(&rig));
        suspend(&rig);
        keyboard_tick(&rig).await;
        assert_eq!(
            prepared(&rig),
            (Some(Release::Restored), Some(Exit::Settled))
        );
        assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)]);
        assert!(!owns(&rig));
        let state = rig.port.state.lock().unwrap();
        assert!(
            state.sent[from..]
                .iter()
                .all(|(class, ..)| matches!(*class, 0 | LIGHTING))
        );
        assert_eq!(state.selectors, [SELECTOR_HYPERBOOST; 2]);
    }

    /// Firmware already out of owned HyperBoost is settled read-only at a
    /// suspend too, whatever the adapter reads.
    #[tokio::test]
    async fn a_suspend_settles_firmware_already_out_whatever_the_power_reading() {
        for (case, arrange) in NO_EXIT_CLASS {
            let rig = owned_with_keyboard().await;
            rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
            arrange(&rig);
            let (rows, before) = (journal(&rig).len(), writes(&rig));
            suspend(&rig);
            keyboard_tick(&rig).await;
            assert_eq!(
                prepared(&rig),
                (Some(Release::Restored), Some(Exit::Settled)),
                "{case}"
            );
            assert_eq!(writes(&rig), before, "{case}");
            assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)], "{case}");
            assert!(!owns(&rig) && !pending(&rig), "{case}");
        }
    }

    /// A HyperBoost reading native did not enter stays external at a
    /// suspend: the keyboard is released and no thermal frame is sent.
    #[tokio::test]
    async fn a_suspend_leaves_an_external_hyperboost_untouched() {
        let files = MemoryFiles::default();
        files.profiles(1);
        let rig = rig_at(files, SELECTOR_HYPERBOOST);
        wired(&rig).await;
        cleanup(&rig);
        let from = sent(&rig);
        suspend(&rig);
        keyboard_tick(&rig).await;
        assert_eq!(prepared(&rig).1, Some(Exit::NotOwned));
        let state = rig.port.state.lock().unwrap();
        assert!(state.sent[from..].iter().all(|(class, ..)| *class == 0));
        assert_eq!(state.selectors, [SELECTOR_HYPERBOOST; 2]);
    }
}

/// The status observer's reply when its OS call outlived the drain.
const OBSERVER_RUNNING: &str = "The status observer did not stop before the drain deadline.";
/// How the rig's status pad scan is held (`HyperBoostProbes::status_stall`).
const UNTIL_CANCELLED: u8 = HyperBoostProbes::STALL_UNTIL_CANCELLED;
const THROUGH_CANCEL: u8 = HyperBoostProbes::STALL_THROUGH_CANCEL;

/// SCM STOP, in production order and under the production bound, while a
/// status observation is held in its pad scan. Returns the drain's own
/// result and how long it took; the outer bound only ends a drain that did
/// not return by its deadline.
async fn stop_under_a_held_observer(rig: &Rig, stall: u8) -> (io::Result<()>, Duration) {
    use crate::installed::readiness::SOURCE_DRAIN_TIMEOUT;
    struct Held<'a>(&'a AtomicU8);
    impl Drop for Held<'_> {
        fn drop(&mut self) {
            self.0.store(0, Ordering::Release);
        }
    }
    let scans = rig.hyperboost.status_reads.load(Ordering::Acquire);
    let held = Held(&rig.hyperboost.status_stall);
    held.0.store(stall, Ordering::Release);
    // A status request that gives up keeps its observer, which is now in
    // the pad scan.
    let waiting = std::time::Instant::now();
    let scanning = async {
        while rig.hyperboost.status_reads.load(Ordering::Acquire) == scans {
            assert!(waiting.elapsed() < HANG_GUARD, "no observer started");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    tokio::pin!(scanning);
    tokio::select! {
        biased;
        () = &mut scanning => {}
        _ = async {
            rig.source
                .lock()
                .await
                .snapshot(USER, tokio::time::Instant::now())
                .await
        } => scanning.await,
    }
    rig.origin.stop();
    // Measured on the clock that bounds the drain, frozen so that a loaded
    // host spends none of it.
    let finished = std::cell::Cell::new(false);
    let (drained, took) = crate::installed::readiness::tests::mutation::frozen(&rig.port, async {
        let began = tokio::time::Instant::now();
        let deadline = began + SOURCE_DRAIN_TIMEOUT;
        let drain = async {
            let bound = deadline + Duration::from_secs(2);
            let drained = tokio::time::timeout_at(bound, async {
                rig.source.lock().await.drain_by(deadline).await
            })
            .await
            .expect("the drain returns by its own deadline");
            finished.set(true);
            (drained, began.elapsed())
        };
        // `frozen` moves a clock no job thread needs only once a second, so
        // the test moves it as a held clock moves, beside the stalled scan's
        // thread, which is the one that may stay.
        let through = stall == THROUGH_CANCEL;
        let clock = async {
            let waiting = std::time::Instant::now();
            let mut moved = waiting;
            while !finished.get() {
                assert!(waiting.elapsed() < HANG_GUARD, "the drain did not end");
                if rig.port.running_threads() <= usize::from(through)
                    && moved.elapsed() >= Duration::from_millis(5)
                {
                    moved = std::time::Instant::now();
                    tokio::time::advance(Duration::from_millis(5)).await;
                }
                for _ in 0..64 {
                    tokio::task::yield_now().await;
                }
            }
        };
        tokio::join!(drain, clock).0
    })
    .await;
    assert!(
        took < SOURCE_DRAIN_TIMEOUT + Duration::from_secs(1),
        "{took:?}"
    );
    (drained, took)
}

/// A status observation stalled in an OS call takes no time from the Stop
/// cleanup: the observer is cancelled first and awaited last, so the fan
/// handback and the HyperBoost exit run as they do without it. A scan that
/// stops when cancelled, as the native pad scan does, leaves the Stop
/// successful. One that never returns is reported at the drain's deadline,
/// after the cleanup it used to prevent.
#[tokio::test]
async fn a_stalled_status_observer_takes_no_time_from_the_stop_cleanup() {
    for stall in [UNTIL_CANCELLED, THROUGH_CANCEL] {
        // Owned HyperBoost, active: the exit's own setters and readback.
        let rig = owned_with_cleanup().await;
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        let (stopped, took) = stop_under_a_held_observer(&rig, stall).await;
        assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2], "{stall}");
        assert_eq!(writes(&rig), before + 2, "{stall}");
        assert!(journal(&rig).len() > rows, "{stall}");
        assert!(!owns(&rig) && !pending(&rig), "{stall}");

        // An owned fan change: the handback, then the ownership's settlement.
        let fans = owned_with_cleanup().await;
        fans.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
        let fan = fans.request(fan_request(180, Some(1), 3700)).await;
        assert_eq!(fan["result"]["status"], 1, "{fan}");
        assert!(fans.storage.outstanding_fan() && owns(&fans));
        let (handed_back, _) = stop_under_a_held_observer(&fans, stall).await;
        assert_eq!(fans.port.state.lock().unwrap().fans, [0; 2], "{stall}");
        assert!(!fans.storage.outstanding_fan() && !owns(&fans), "{stall}");

        for (stopped, took) in [(stopped, Some(took)), (handed_back, None)] {
            if stall == UNTIL_CANCELLED {
                assert!(stopped.is_ok(), "{stopped:?}");
                // Nothing waited for the drain's deadline.
                assert!(
                    took.is_none_or(
                        |took| took < crate::installed::readiness::SOURCE_DRAIN_TIMEOUT / 2
                    ),
                    "{took:?}"
                );
            } else {
                let error = stopped.unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::TimedOut, "{error}");
                assert_eq!(error.to_string(), OBSERVER_RUNNING);
            }
        }
    }
}

#[cfg(feature = "service-keyboard-driver-mode-v1")]
mod under_a_stalled_observer {
    use super::*;
    use crate::installed::readiness::thermal_mutation::Release;

    /// A HyperBoost entry is in a pad scan, on the mutation job thread,
    /// when SCM STOP arrives: the request's own scan, or the one before its
    /// first enable setter. The scan takes the job's cancellation, which the
    /// keyboard release's `Worker::stop` sets, so it ends as a failed
    /// observation: the entry sends no setter (its Prepared row, if it had
    /// one, retires unsubmitted), the job thread is free, and the Stop
    /// releases the keyboard, hands the fans back and returns inside the
    /// production bound. With a scan nothing could cancel, the release gave
    /// up, the fan handback waited for the job thread, and retire's bound
    /// ended the drain with the rest not run.
    #[tokio::test]
    async fn stop_ends_a_requests_pad_scan_and_completes_its_cleanup() {
        // The request's own scan, with an owned fan change to hand back;
        // then the scan before the first setter, which that fan change
        // would have refused at the request.
        for (held_scan, fans_owned) in [(1, true), (2, false)] {
            stop_during_the_pad_scan(held_scan, fans_owned).await;
        }
    }
    async fn stop_during_the_pad_scan(held_scan: usize, fans_owned: bool) {
        use crate::installed::readiness::SOURCE_DRAIN_TIMEOUT;
        struct Released<'a>(&'a AtomicUsize);
        impl Drop for Released<'_> {
            fn drop(&mut self) {
                self.0.store(0, Ordering::Release);
            }
        }
        let case = format!("scan {held_scan}");
        let rig = applied_game().await;
        cleanup(&rig);
        let observed = rig
            .request(json!({"operation":"observeState","version":95,"requestId":"dddddddd-bbbb-cccc-dddd-000000000073","includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0}))
            .await;
        assert_eq!(observed["success"], true, "{observed}");
        rig.held(
            HeldClock::CatchUp,
            Box::pin(async {
                let maintain = rig.source.lock().await.maintain_driver_mode();
                if let Some(maintain) = maintain {
                    maintain.await.unwrap();
                }
            }),
        )
        .await;
        assert_eq!(rig.port.state.lock().unwrap().device_mode, 3);
        if fans_owned {
            let fan = rig.request(fan_request(180, Some(1), 3700)).await;
            assert_eq!(fan["result"]["status"], 1, "{fan}");
            assert!(rig.storage.outstanding_fan());
        }
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        // The bounds below are the Service's own on the real clock, which a
        // held test clock would stop while the job thread is in its scan.
        keep_real_clock();
        let scans = rig.hyperboost.observations.load(Ordering::Acquire);
        let held = Released(&rig.hyperboost.gate_stall_from);
        held.0.store(scans + held_scan, Ordering::Release);
        {
            // The entry reaches the held scan, and its caller then goes away.
            let request = hyperboost(&rig, 1, true);
            tokio::pin!(request);
            let waiting = std::time::Instant::now();
            while rig.hyperboost.observations.load(Ordering::Acquire) < scans + held_scan {
                assert!(waiting.elapsed() < HANG_GUARD, "{case}: no scan");
                tokio::select! {
                    reply = &mut request => panic!("{case}: replied before the scan: {reply}"),
                    () = tokio::time::sleep(Duration::from_millis(1)) => {}
                }
            }
        }
        // `Ports::retire`: the outer bound and the drain share one deadline.
        rig.origin.stop();
        let began = std::time::Instant::now();
        let deadline = tokio::time::Instant::now() + SOURCE_DRAIN_TIMEOUT;
        let stopped = tokio::time::timeout_at(deadline, async {
            rig.source.lock().await.drain_by(deadline).await
        })
        .await;
        let took = began.elapsed();
        assert!(
            matches!(stopped, Ok(Ok(()))),
            "{case}: {stopped:?} after {took:?}"
        );
        assert!(took < SOURCE_DRAIN_TIMEOUT, "{case}: {took:?}");
        // The held scan ended at the cancellation, as a failed observation,
        // and no scan followed it.
        assert_eq!(
            rig.hyperboost.observations.load(Ordering::Acquire),
            scans + held_scan,
            "{case}"
        );
        assert_eq!(
            rig.hyperboost.gate_cancellations.load(Ordering::Acquire),
            1,
            "{case}"
        );
        // The entry submitted nothing. Refused at the request it wrote no
        // row; refused before its first setter its Prepared row retired.
        let entry: Vec<_> = journal(&rig)[rows..]
            .iter()
            .filter(|row| row["destination"] == 100)
            .map(|row| row["progress"].as_u64().unwrap())
            .collect();
        assert_eq!(entry, [[].as_slice(), &[0, 6]][held_scan - 1], "{case}");
        assert!(selectors(&rig) != [SELECTOR_HYPERBOOST; 2], "{case}");
        assert!(!pending(&rig), "{case}");
        // The cleanup the stalled scan used to prevent.
        assert_eq!(rig.port.state.lock().unwrap().device_mode, 0, "{case}");
        assert_eq!(rig.runtime.driver_mode_release(), Some(Release::Restored));
        if fans_owned {
            assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
            assert!(!rig.storage.outstanding_fan());
            assert!(writes(&rig) > before);
        } else {
            // No thermal setter at all: the entry's were never sent.
            assert_eq!(writes(&rig), before);
        }
    }

    /// With the keyboard owner composed, the stalled observer takes no time
    /// from the keyboard release either: the keyboard returns to Normal
    /// before HyperBoost is exited, inside the one drain.
    #[tokio::test]
    async fn stop_still_releases_the_keyboard_and_exits_hyperboost() {
        for stall in [UNTIL_CANCELLED, THROUGH_CANCEL] {
            let rig = owned_with_cleanup().await;
            let observed = rig
                .request(json!({"operation":"observeState","version":95,"requestId":"dddddddd-bbbb-cccc-dddd-000000000072","includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0}))
                .await;
            assert_eq!(observed["success"], true, "{observed}");
            rig.held(
                HeldClock::CatchUp,
                Box::pin(async {
                    let maintain = rig.source.lock().await.maintain_driver_mode();
                    if let Some(maintain) = maintain {
                        maintain.await.unwrap();
                    }
                }),
            )
            .await;
            assert_eq!(rig.port.state.lock().unwrap().device_mode, 3);
            let (stopped, _) = stop_under_a_held_observer(&rig, stall).await;
            assert_eq!(rig.port.state.lock().unwrap().device_mode, 0, "{stall}");
            assert_eq!(rig.runtime.driver_mode_release(), Some(Release::Restored));
            assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2], "{stall}");
            assert!(!owns(&rig), "{stall}");
            assert_eq!(stopped.is_ok(), stall == UNTIL_CANCELLED, "{stopped:?}");
        }
    }
}

/// The exit a suspend's preparation makes, whatever comes of it.
#[cfg(all(
    feature = "service-fan-mutation-v2",
    feature = "service-keyboard-driver-mode-v1"
))]
async fn exit_for_suspend(rig: &Rig) {
    use crate::installed::readiness::mailbox_read::MailboxSource;
    let scope = CleanupScope::LowPower {
        generation: rig.custody.lifecycle.low_power().unwrap().generation,
    };
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    rig.runtime
        .exit_owned_hyperboost_for(&mailbox, scope, Instant::now() + HANG_GUARD)
        .await
        .unwrap();
}
/// A suspend's exit that stopped between its setters is looked at after the
/// resume, for the session that entered, though no user asked for it. Balanced
/// ends the ownership and owes that session its saved settings, as a confirmed
/// exit does; HyperBoost still on stays owned. No look sends a setter.
#[cfg(all(
    feature = "service-fan-mutation-v2",
    feature = "service-keyboard-driver-mode-v1"
))]
#[tokio::test]
async fn a_look_closes_a_suspend_exit_that_stopped() {
    for landed in [true, false] {
        let rig = owned_with_cleanup().await;
        let (rows, before) = (journal(&rig).len(), writes(&rig));
        assert_eq!(owed(&rig), None);
        {
            let mut state = rig.port.state.lock().unwrap();
            if landed {
                state.corrupt_ack = Some(before + 2);
            } else {
                state.fail_write = Some(before + 1);
            }
        }
        suspend(&rig);
        exit_for_suspend(&rig).await;
        if !landed {
            let mut state = rig.port.state.lock().unwrap();
            (state.fail_write, state.selectors) = (None, [SELECTOR_HYPERBOOST; 2]);
        }
        assert!(pending(&rig) && owns(&rig), "{landed}");
        let (open, written) = (journal(&rig).len(), writes(&rig));
        assert_eq!(written, before + if landed { 2 } else { 1 });
        let look = || async {
            let settle = rig.source.lock().await.settle_open_row().unwrap();
            rig.held(HeldClock::Keep, settle).await.unwrap();
        };
        look().await;
        assert!(pending(&rig), "nothing is read in low power");
        resume(&rig);
        look().await;
        let last = journal(&rig).pop().unwrap();
        assert_eq!(journal(&rig).len(), open + 1, "{landed}");
        assert_eq!(last["progress"], 90);
        assert_eq!(last["request"], journal(&rig)[rows]["request"]);
        assert_eq!(writes(&rig), written, "{landed}");
        assert!(!pending(&rig));
        assert_eq!(owns(&rig), !landed);
        assert_eq!(owed(&rig).is_some(), landed);
    }
}

#[path = "hyperboost_exit_reserve.rs"]
mod exit_reserve;

#[cfg(all(
    feature = "service-fan-mutation-v2",
    feature = "service-keyboard-driver-mode-v1"
))]
#[path = "hyperboost_look.rs"]
mod look;

#[cfg(feature = "service-lighting-policy-v1")]
#[path = "hyperboost_display_off.rs"]
mod display_off;

#[path = "hyperboost_dropped.rs"]
mod dropped;
#[cfg(feature = "service-fan-mutation-v2")]
#[path = "hyperboost_refused.rs"]
mod refused;
#[path = "hyperboost_settlement.rs"]
mod settlement;

#[cfg(feature = "service-cooling-pad-v1")]
#[path = "hyperboost_pad.rs"]
mod pad;

#[cfg(feature = "service-keyboard-driver-mode-v1")]
#[path = "hyperboost_suspend_margin.rs"]
mod suspend_margin;
