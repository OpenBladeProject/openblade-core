//! The saved fans an explicit HyperBoost exit returns
//! (`Runtime::return_saved_fans`), as managed `RestoreHyperBoostIntentAsync`
//! returns them in the same request: the exit's own rows settle first, then
//! one fan step enters the saved manual fans through its reviewed recipe
//! under rows of its own. Whatever stops the fan step, the exit stays
//! confirmed and the reply says what was not restored. The curve's hand-over
//! to its loop is in `fan_curve_loop`, a failed GPU half in
//! `hyperboost_gpu_exit` and the exit without its cooling pad in
//! `hyperboost_pad`.
use super::*;

const FULL: u8 = 15;
const LIMITED: u8 = 10;
const BATTERY: u8 = 0;
/// An adapter level the reviewed table does not classify.
const UNCLASSIFIED: u8 = 0x10;
const FIXED: u8 = 1;
const CURVE: u8 = 2;
const MAXIMUM: u8 = 3;
const HYPERBOOST_ROW: i64 = 100;
const CLASS_CHANGED: &str = "The power source changed before the saved fan setting could be applied; no fan setter was submitted.";
const LOST_ADMISSION: &str =
    "Thermal result lost caller or owner admission; submission evidence is retained.";
const UNREADABLE: &str = "Saved configuration could not be read after the hardware result, so no applied state is claimed.";
const STILL_OWNED: &str = "OpenBlade still owns a fan change that has not been handed back to firmware Automatic; no thermal setter was submitted.";

/// Managed's not-fully-restored reply with `reason`.
fn not_restored(reason: &str) -> Value {
    json!({"status":3,"message":format!("HyperBoost is off, but the prior performance or fan intent was not fully restored. {reason} OpenBlade will not retry an indeterminate write.")})
}
fn restored(label: &str) -> Value {
    json!({"status":1,"message":format!("HyperBoost is off and the prior {label} performance and fan intent is restored.")})
}
/// Saved profiles with `performance` and `fans` on battery for a battery
/// preset, and otherwise on both external adapters.
fn files_with(performance: i32, fans: u8) -> MemoryFiles {
    let files = MemoryFiles::default();
    let battery = matches!(performance, 3 | 4);
    files.profiles(if battery { 1 } else { performance });
    let mut document = files.document("profiles.json");
    let classes: &[&str] = if battery {
        &["battery"]
    } else {
        &["pluggedIn", "usbC"]
    };
    for class in classes {
        let profile = &mut document["profiles"][class];
        profile["performance"] = json!(performance);
        profile["fans"] = json!(fans);
        profile["fanControl"] = crate::installed::readiness::thermal_storage::legacy_fan(fans);
        profile["fanControl"]["fixedSpeedRpm"] = json!(if fans == MAXIMUM { 5400 } else { 3700 });
    }
    files.put("profiles.json", document);
    files.commit_configuration();
    files
}
/// A rig whose firmware reports HyperBoost on the `actual` adapter over
/// `files`, with the low-power gate wired.
fn in_hyperboost(files: MemoryFiles, actual: u8) -> Rig {
    let rig = ungated(files, actual);
    gated(&rig);
    rig
}
fn ungated(files: MemoryFiles, actual: u8) -> Rig {
    let rig = rig_at(files, SELECTOR_HYPERBOOST);
    rig.port.state.lock().unwrap().actual = actual;
    if actual == BATTERY {
        rig.metadata.store(1, Ordering::Release);
    }
    rig
}
fn pair(selector: u8, manual: u8) -> Vec<(u8, Vec<u8>)> {
    vec![
        (2, vec![1, 1, selector, manual]),
        (2, vec![1, 2, selector, manual]),
    ]
}
fn targets(rpm: u16) -> Vec<(u8, Vec<u8>)> {
    let target = (rpm / 100) as u8;
    vec![(1, vec![1, 1, target]), (1, vec![1, 2, target])]
}
/// Every 0D/01 and 0D/02 setter sent, as (command, payload).
fn setters(rig: &Rig) -> Vec<(u8, Vec<u8>)> {
    let state = rig.port.state.lock().unwrap();
    let sent = state.sent.iter();
    sent.filter(|(class, command, _, _)| *class == 13 && matches!(command, 1 | 2))
        .map(|(_, command, payload, _)| (*command, payload.clone()))
        .collect()
}
/// The journal as (rows of the exit, rows of the fan step), by progress, each
/// under one request id of its own.
fn split(rig: &Rig) -> (Vec<u64>, Vec<u64>) {
    let (mut exit, mut fans) = (Vec::new(), Vec::new());
    let mut ids: [Vec<String>; 2] = Default::default();
    for row in journal(rig) {
        let progress = row["progress"].as_u64().unwrap();
        let fan = !row["fan"].is_null();
        assert!(fan || fans.is_empty(), "an exit row after a fan row: {row}");
        assert_ne!(row["destination"], HYPERBOOST_ROW, "{row}");
        let id = row["request"].as_str().unwrap().to_owned();
        let ids = &mut ids[usize::from(fan)];
        if !ids.contains(&id) {
            ids.push(id);
        }
        if fan { &mut fans } else { &mut exit }.push(progress);
    }
    assert!(ids.iter().all(|ids| ids.len() <= 1), "{ids:?}");
    assert!(ids[0] != ids[1]);
    (exit, fans)
}
/// Runs `change` on the lifecycle as setter `nth` of the rig is sent, after the
/// rig's own row check. The next admission sees it.
fn at_setter(
    rig: &Rig,
    nth: usize,
    change: impl Fn(&crate::origin_lifetime::Lifecycle) + Send + Sync + 'static,
) {
    let custody = Arc::downgrade(&rig.custody);
    let mut state = rig.port.state.lock().unwrap();
    let previous = state.before_write.take();
    state.before_write = Some(Arc::new(move |number| {
        if let Some(previous) = &previous {
            previous(number);
        }
        if number == nth {
            change(&custody.upgrade().unwrap().lifecycle);
        }
    }));
}
/// Whether an exit's six rows have joined the journal since this call.
fn exited_since(rig: &Rig) -> impl Fn() -> bool + Send + Sync + 'static {
    let files = rig.files.clone();
    let rows = move || {
        let journal = files.read("thermal-mutation.journal").unwrap();
        let journal = journal.unwrap_or_default();
        journal.iter().filter(|byte| **byte == b'\n').count()
    };
    let exited = rows() + EXIT.len();
    move || rows() == exited
}
/// So a debt seen later is the exit's.
fn owes_nothing_yet(rig: &Rig) {
    rig.runtime.settle_debt_for_tests(SID, 7);
    assert_eq!(owed(rig), None);
}
/// A status read that finds HyperBoost on, which an exit must not leave
/// published.
async fn read_in_hyperboost(rig: &Rig) {
    let status = observe(rig, 9).await;
    assert_eq!(
        status["status"]["confirmedState"]["hyperBoostActive"], true,
        "{status}"
    );
}
/// Owned HyperBoost over the Game rule's Performance, whose plugged-in fans
/// became `fans` while it was on.
async fn owned_with_game_fans(fans: u8) -> Rig {
    let rig = owned().await;
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    profiles["applicationProfiles"][0]["overrides"]["pluggedIn"]["fans"] = json!(fans);
    let saved = rig.request(update(4, &profiles)).await;
    assert_eq!(saved["success"], true, "{saved}");
    assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);
    rig
}
const EXIT: [u64; 6] = [0, 1, 2, 3, 4, 5];
const BATTERY_EXIT: [u64; 10] = [0, 80, 81, 82, 83, 1, 2, 3, 4, 5];

/// Every preset with a reviewed manual entry: the exit's pair, or managed's
/// restore pair and the battery preset's, and only then the fan recipe under
/// the restored selector. The reply is managed's, nothing is saved, the
/// status shows the manual fans under the restored preset, and Stop hands
/// them back.
#[tokio::test]
async fn an_exit_returns_the_saved_manual_fans_under_every_preset() {
    for (actual, preset, selector, label) in [
        (FULL, 0, 5, "Quiet"),
        (FULL, 1, 0, "Balanced"),
        (FULL, 2, 2, "Performance"),
        (LIMITED, 0, 5, "Quiet"),
        (LIMITED, 1, 0, "Balanced"),
        (LIMITED, 2, 2, "Performance"),
        (BATTERY, 3, 3, "Battery Saver"),
        (BATTERY, 4, 6, "Battery Balanced"),
    ] {
        for (mode, rpm) in [(FIXED, 3700), (MAXIMUM, 5400)] {
            let rig = in_hyperboost(files_with(preset, mode), actual);
            let saved = rig.files.read("manual-overrides.json").unwrap();
            let reply = hyperboost(&rig, 1, false).await;
            let case = format!("{label} {mode} at {actual}: {reply}");
            assert_eq!(reply["result"], restored(label), "{case}");
            let exit = if actual == BATTERY {
                [pair(0, 0), pair(selector, 0)].concat()
            } else {
                pair(selector, 0)
            };
            assert_eq!(
                setters(&rig),
                [exit, pair(selector, 1), targets(rpm)].concat(),
                "{case}"
            );
            let (exit, fans) = split(&rig);
            if actual == BATTERY {
                assert_eq!(exit, BATTERY_EXIT, "{case}");
            } else {
                assert_eq!(exit, EXIT, "{case}");
            }
            assert_eq!((fans[0], fans.last()), (0, Some(&30)), "{case}");
            assert_eq!(rig.files.read("manual-overrides.json").unwrap(), saved);
            let status = rig.get().await;
            assert!(hyperboost_off(&status), "{case}: {status}");
            // Manual fans under Balanced read as no preset (`FixedMaximum`).
            let reported = if preset == 1 {
                Value::Null
            } else {
                json!(preset)
            };
            assert_eq!(performance(&status), &reported, "{case}");
            assert_eq!(status["status"]["confirmedState"]["fans"], 3, "{case}");
            assert!(!pending(&rig), "{case}");
            let before = setters(&rig).len();
            rig.origin.stop();
            rig.stop().await;
            assert_eq!(setters(&rig)[before..], pair(selector, 0), "{case}");
        }
    }
}

/// Saved Automatic fans need no fan step: the exit's own readback confirms
/// them, so managed's full reply stands and no fan row is written.
#[tokio::test]
async fn saved_automatic_fans_are_confirmed_by_the_exit_itself() {
    let rig = in_hyperboost(files_with(2, 0), FULL);
    let reply = hyperboost(&rig, 1, false).await;
    assert_eq!(reply["result"], restored("Performance"));
    assert_eq!(setters(&rig), pair(2, 0));
    assert_eq!(split(&rig), (EXIT.to_vec(), Vec::new()));
    rig.stop().await;
}

/// The saved fans are the ones managed's desired intent names: a fan override
/// before the application rule, and that before the power profile.
#[tokio::test]
async fn an_exit_returns_the_fans_of_the_layer_that_decides() {
    for (profile, saved, manual) in [(0, FIXED, true), (FIXED, 0, false)] {
        let files = files_with(1, profile);
        let mut settings = crate::installed::readiness::thermal_storage::legacy_fan(saved);
        settings["fixedSpeedRpm"] = json!(3700);
        files.put("manual-overrides.json", json!({"schemaVersion":8,"overrides":{"performance":null,"fans":saved,"fanControl":settings,"lighting":null,"customPerformance":null,"gpuClockTuning":null}}));
        let rig = in_hyperboost(files, FULL);
        let reply = hyperboost(&rig, 1, false).await;
        assert_eq!(reply["result"], restored("Balanced"), "override {saved}");
        let fans = [pair(0, 1), targets(3700)].concat();
        let expected = [pair(0, 0), if manual { fans } else { Vec::new() }].concat();
        assert_eq!(setters(&rig), expected, "override {saved}");
        rig.origin.stop();
        rig.stop().await;
    }

    let rig = owned_with_game_fans(FIXED).await;
    let sent = setters(&rig).len();
    let reply = hyperboost(&rig, 5, false).await;
    assert_eq!(reply["result"], restored("Performance"));
    assert_eq!(
        setters(&rig)[sent..],
        [pair(2, 0), pair(2, 1), targets(3700)].concat()
    );
    rig.origin.stop();
    rig.stop().await;
}

/// The fan step is a fan recipe like any other to a Windows notice (see
/// `thermal_notices`): a power status between its setters changes nothing. A
/// suspend there, resumed or not, ends it before its next setter. Its row stays
/// unsettled and fences the store, nothing is owed and nothing is replayed.
#[tokio::test]
async fn a_suspend_between_its_setters_ends_the_fan_step_and_a_power_status_does_not() {
    // The exit sends setters 1 and 2, and the fan entry 3 to 6.
    const POWER_STATUS: u32 = 10;
    let fan_step = || {
        let rig = in_hyperboost(files_with(1, FIXED), FULL);
        rig.custody.pinned_fresh.store(true, Ordering::Release);
        rig
    };
    for setter in 3..=6 {
        let rig = fan_step();
        at_setter(&rig, setter, |lifecycle| {
            lifecycle.observe_power_kind(Some(2));
            lifecycle.ingress(POWER, POWER_STATUS);
        });
        let reply = hyperboost(&rig, 1, false).await;
        assert_eq!(reply["result"], restored("Balanced"), "{setter}");
        let (exit, fans) = split(&rig);
        assert_eq!((exit, fans.last()), (EXIT.to_vec(), Some(&30)), "{setter}");
        assert_eq!(setters(&rig).len(), 6, "{setter}");
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
    }
    for (setter, resumed) in [(3, false), (3, true), (4, true), (5, true)] {
        let case = format!("setter {setter}, resumed {resumed}");
        let rig = fan_step();
        read_in_hyperboost(&rig).await;
        owes_nothing_yet(&rig);
        at_setter(&rig, setter, move |lifecycle| {
            lifecycle.ingress(POWER, SUSPEND);
            if resumed {
                lifecycle.ingress(POWER, RESUME);
            }
        });
        let reply = hyperboost(&rig, 1, false).await;
        let reason = Storage::open(Box::new(rig.files.clone()), SID)
            .unwrap()
            .pending_reason()
            .unwrap()
            .to_owned();
        assert_eq!(reply["result"], not_restored(&reason), "{case}");
        assert_eq!(setters(&rig).len(), setter, "{case}");
        let (exit, fans) = split(&rig);
        assert_eq!(exit, EXIT, "{case}");
        // An even row is a setter's intent; its acknowledgement may follow.
        assert!((10..30).contains(fans.last().unwrap()), "{case}: {fans:?}");
        assert!(pending(&rig), "{case}");
        assert_eq!(owed(&rig), None, "{case}");
        let status = rig.get().await;
        assert!(
            status["status"]["confirmedState"].is_null(),
            "{case}: {status}"
        );
        if !resumed {
            resume(&rig);
        }
        let again = hyperboost(&rig, 2, false).await;
        assert_ne!(again["result"]["status"], 1, "{case}: {again}");
        assert_eq!(setters(&rig).len(), setter, "{case}");
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
    }
}

/// The fans OpenBlade returned are its own, so another entry is refused until
/// they are handed back, as over any fan change it still owns.
#[tokio::test]
async fn the_returned_fans_are_owned_until_they_are_handed_back() {
    let rig = in_hyperboost(files_with(1, FIXED), FULL);
    assert_eq!(
        hyperboost(&rig, 1, false).await["result"],
        restored("Balanced")
    );
    let sent = setters(&rig).len();
    let entry = hyperboost(&rig, 2, true).await;
    assert_eq!(entry["result"], json!({"status":2,"message":STILL_OWNED}));
    assert_eq!(setters(&rig).len(), sent);
    let automatic = rig.request(fan_request(3, Some(0), 3700)).await;
    assert_eq!(automatic["result"]["status"], 1, "{automatic}");
    let entry = hyperboost(&rig, 4, true).await;
    assert_eq!(entry["result"]["status"], 1, "{entry}");
    rig.stop_in_hyperboost().await;
}

/// Saved fans without a reviewed recipe: manual fans under Custom, and a
/// curve on battery. The exit is written and confirmed, no fan row or setter
/// follows, and the reply names the reason.
#[tokio::test]
async fn saved_fans_without_a_recipe_leave_the_exit_confirmed() {
    let custom = files_with(5, FIXED);
    for (files, actual, preset) in [(custom, FULL, 5), (files_with(3, CURVE), BATTERY, 3)] {
        let rig = in_hyperboost(files, actual);
        let reply = hyperboost(&rig, 1, false).await;
        assert_eq!(reply["result"], not_restored(NO_RECIPE), "{preset}");
        let (exit, fans) = split(&rig);
        assert_eq!(exit.last(), Some(&5), "{preset}");
        assert!(fans.is_empty(), "{preset}: {fans:?}");
        assert!(
            setters(&rig)
                .iter()
                .all(|(_, sent)| sent.get(3) == Some(&0))
        );
        let status = rig.get().await;
        assert!(hyperboost_off(&status), "{preset}: {status}");
        assert_eq!(performance(&status), preset);
        assert_eq!(status["status"]["confirmedState"]["fans"], 0);
        assert!(!pending(&rig), "{preset}");
        rig.stop().await;
    }
}

/// Requests that restore no saved intent touch no fans either: HyperBoost
/// already off (managed 6965-6994), an exit managed skips the restore for
/// (`restoreIntentSkipped`), and one refused on an adapter nothing
/// classified, which writes nothing at all.
#[tokio::test]
async fn an_exit_that_restores_nothing_leaves_the_fans() {
    let off = in_hyperboost(files_with(1, FIXED), FULL);
    set_selectors(&off, SELECTOR_BALANCED);
    let reply = hyperboost(&off, 1, false).await;
    assert_eq!(
        reply["result"],
        json!({"status":1,"message":ALREADY_OFF}),
        "{reply}"
    );
    assert!(setters(&off).is_empty());
    off.stop().await;

    let skipped = in_hyperboost(MemoryFiles::default(), FULL);
    let reply = hyperboost(&skipped, 1, false).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("HyperBoost is off and the laptop stays in Balanced"),
        "{message}"
    );
    assert_eq!(setters(&skipped), pair(0, 0));
    assert!(split(&skipped).1.is_empty());
    skipped.stop().await;

    let unread = in_hyperboost(files_with(1, FIXED), UNCLASSIFIED);
    let reply = hyperboost(&unread, 1, false).await;
    assert_eq!(
        reply["result"],
        json!({"status":2,"message":UNCLASSIFIED_BLOCKED})
    );
    assert!(setters(&unread).is_empty() && journal(&unread).is_empty());
    unread.stop_in_hyperboost().await;
}

/// The adapter changes once the exit is confirmed. The saved fans belong to
/// the class the exit restored, so a fan step that reads another class, or an
/// adapter it cannot classify, writes nothing and says so.
#[tokio::test]
async fn a_power_change_after_the_exit_stops_the_fan_step() {
    for (after, reason) in [
        (LIMITED, CLASS_CHANGED),
        (UNCLASSIFIED, UNCLASSIFIED_BLOCKED),
    ] {
        let rig = in_hyperboost(files_with(1, FIXED), FULL);
        once_exited(&rig, move |state| state.actual = after);
        let reply = hyperboost(&rig, 1, false).await;
        assert_eq!(reply["result"], not_restored(reason), "{after}");
        assert_eq!(setters(&rig), pair(0, 0), "{after}");
        assert_eq!(split(&rig), (EXIT.to_vec(), Vec::new()), "{after}");
        assert!(!pending(&rig), "{after}");
        rig.stop().await;
    }
}
/// Runs `change` on the fixture once, when the exit's job has retired.
fn once_exited(
    rig: &Rig,
    change: impl Fn(&mut crate::discovery::performance::mutation_fixture::State) + Send + Sync + 'static,
) {
    let port = rig.port.state.clone();
    let done = AtomicBool::new(false);
    rig.port.state.lock().unwrap().on_mutation_retired = Some(Arc::new(move || {
        if !done.swap(true, Ordering::AcqRel) {
            change(&mut port.lock().unwrap());
        }
    }));
}

/// Fans confirmed by a step whose saved configuration then cannot be read claim
/// nothing: the step has no status of its own, and the one published drops the
/// reading from before the exit.
#[tokio::test]
async fn a_fan_step_without_a_status_leaves_no_earlier_reading() {
    let mut unreadable = 0;
    // The reads that pass between the fan job and the one that fails.
    for passing in 0..6 {
        let rig = in_hyperboost(files_with(1, FIXED), FULL);
        read_in_hyperboost(&rig).await;
        let (jobs, failure) = (AtomicUsize::new(0), rig.files.fail_preferences_read.clone());
        // The second job to retire is the fan step's.
        rig.port.state.lock().unwrap().on_mutation_retired = Some(Arc::new(move || {
            if jobs.fetch_add(1, Ordering::AcqRel) == 1 {
                failure.store(
                    if passing == 0 { 1 } else { passing + 2 },
                    Ordering::Release,
                );
            }
        }));
        let reply = hyperboost(&rig, 1, false).await;
        rig.files.fail_preferences_read.store(0, Ordering::Release);
        assert_eq!(setters(&rig).len(), 6, "{passing}");
        assert_eq!(split(&rig).1.last(), Some(&30), "{passing}");
        let status = rig.get().await;
        assert_ne!(
            status["status"]["confirmedState"]["hyperBoostActive"], true,
            "{passing}: {status}"
        );
        if reply["result"] == not_restored(UNREADABLE) {
            unreadable += 1;
            assert!(status["status"]["confirmedState"].is_null(), "{status}");
        }
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
    }
    assert!(unreadable > 0);
}

/// A fan setter that may have landed and was not confirmed: HyperBoost is
/// off, the reply carries the store's reconciliation reason, the row fences
/// every later write and nothing is replayed or owed.
#[tokio::test]
async fn an_unconfirmed_fan_write_is_reported_and_fences_without_replay() {
    let rig = in_hyperboost(files_with(1, FIXED), FULL);
    read_in_hyperboost(&rig).await;
    owes_nothing_yet(&rig);
    // The third setter is the fan entry's first.
    rig.port.state.lock().unwrap().fail_write = Some(3);
    let reply = hyperboost(&rig, 1, false).await;
    assert_eq!(reply["result"]["status"], 3, "{reply}");
    let reason = Storage::open(Box::new(rig.files.clone()), SID)
        .unwrap()
        .pending_reason()
        .unwrap()
        .to_owned();
    assert_eq!(reply["result"], not_restored(&reason));
    let sent = setters(&rig).len();
    assert_eq!(sent, 3);
    let (exit, fans) = split(&rig);
    assert_eq!(exit, EXIT);
    assert_eq!(fans, [0, 10]);
    assert!(pending(&rig));
    assert_eq!(owed(&rig), None);
    // The reading before the exit shows HyperBoost on, and the exit's own is
    // stale once a fan setter may have landed.
    let status = rig.get().await;
    assert!(status["status"]["confirmedState"].is_null(), "{status}");
    assert_eq!(status["status"]["writesBlocked"], true, "{status}");
    for (n, enabled) in [(2, false), (3, true)] {
        let again = hyperboost(&rig, n, enabled).await;
        assert_ne!(again["result"]["message"], reply["result"]["message"]);
        assert_eq!(setters(&rig).len(), sent, "{again}");
    }
    let fan = rig.request(fan_request(4, Some(1), 3700)).await;
    assert_eq!(fan["result"]["status"], 2, "{fan}");
    assert_eq!(setters(&rig).len(), sent);
    rig.origin.stop();
    let _ = rig.source.lock().await.drain().await;
}

/// The low-power gate sets after the exit confirmed: before the fan step, or
/// inside it before its first setter. Nothing of the fans is submitted, and
/// the reply gives managed's per-write low-power reason, the saved intent is
/// owed, and no reading from before the exit stays published.
#[tokio::test]
async fn low_power_after_the_exit_stops_the_fan_step() {
    for inside in [false, true] {
        let rig = ungated(files_with(1, FIXED), FULL);
        read_in_hyperboost(&rig).await;
        owes_nothing_yet(&rig);
        let custody = rig.custody.clone();
        let exited = exited_since(&rig);
        if inside {
            gated(&rig);
            rig.port.state.lock().unwrap().on_power = Some(Arc::new(move |_| {
                if exited() && !custody.lifecycle.low_power_or_unknown() {
                    custody.lifecycle.ingress(POWER, SUSPEND);
                }
            }));
        } else {
            rig.runtime.read_low_power(move || {
                if exited() && !custody.lifecycle.low_power_or_unknown() {
                    custody.lifecycle.ingress(POWER, SUSPEND);
                }
                custody.lifecycle.low_power()
            });
        }
        let reads = rig.port.state.clone();
        let reply = hyperboost(&rig, 1, false).await;
        assert_eq!(reply["result"], not_restored(LOW_POWER_STEP), "{inside}");
        assert_eq!(setters(&rig), pair(0, 0), "{inside}");
        assert!(rig.custody.lifecycle.low_power_or_unknown());
        assert!(!pending(&rig), "{inside}");
        // A gate already set lets the fan step read nothing at all.
        let last = reads.lock().unwrap().sent.last().unwrap().clone();
        assert_eq!((last.0, last.1) == (13, 0x82), !inside, "{last:?}");
        assert_eq!(owed(&rig), Some(0), "{inside}");
        let status = rig.get().await;
        assert_ne!(
            status["status"]["confirmedState"]["hyperBoostActive"], true,
            "{inside}: {status}"
        );
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
    }
}

/// A suspend between the confirmed exit and the first fan setter leaves the
/// fans to the reconciliation after the resume: inside the fan step, and
/// before the exit's own reply could be admitted, whose rows confirmed it.
/// They return once, and no later tick writes again.
#[tokio::test]
async fn fans_a_suspend_kept_from_returning_return_after_the_resume() {
    for inside in [false, true] {
        let rig = owned_with_game_fans(FIXED).await;
        read_in_hyperboost(&rig).await;
        assert_eq!(owed(&rig), None, "{inside}");
        let sent = setters(&rig).len();
        let custody = rig.custody.clone();
        if inside {
            let exited = exited_since(&rig);
            rig.port.state.lock().unwrap().on_power = Some(Arc::new(move |_| {
                if exited() && !custody.lifecycle.low_power_or_unknown() {
                    custody.lifecycle.ingress(POWER, SUSPEND);
                }
            }));
        } else {
            once_exited(&rig, move |_| custody.lifecycle.ingress(POWER, SUSPEND));
        }
        let reply = hyperboost(&rig, 5, false).await;
        let expected = if inside {
            not_restored(LOW_POWER_STEP)
        } else {
            json!({"status":2,"message":LOST_ADMISSION})
        };
        assert_eq!(reply["result"], expected, "{inside}");
        assert_eq!(setters(&rig)[sent..], pair(2, 0), "{inside}");
        assert!(!pending(&rig) && !owns(&rig), "{inside}");
        assert_eq!(owed(&rig), Some(0), "{inside}");
        let status = rig.get().await;
        assert_ne!(
            status["status"]["confirmedState"]["hyperBoostActive"], true,
            "{inside}: {status}"
        );
        rig.port.state.lock().unwrap().on_power = None;
        age(&rig, pace());
        tick(&rig).await;
        assert_eq!(setters(&rig)[sent..], pair(2, 0), "{inside}: still asleep");
        resume(&rig);
        for _ in 0..3 {
            age(&rig, pace());
            tick(&rig).await;
            assert_eq!(
                setters(&rig)[sent..],
                [pair(2, 0), pair(2, 1), targets(3700)].concat(),
                "{inside}"
            );
            assert_eq!(owed(&rig), None, "{inside}");
        }
        rig.origin.stop();
        rig.stop().await;
    }
}

/// Both steps of a slow device need more than one recipe's budget. The
/// request has a reconciliation's, so the fans still return and the reply
/// still arrives (`readiness::reconciles`).
#[tokio::test]
async fn a_slow_device_still_returns_the_fans_and_answers() {
    let rig = in_hyperboost(files_with(1, FIXED), FULL);
    rig.port.state.lock().unwrap().latency = Some(Duration::from_millis(180));
    let reply = hyperboost(&rig, 1, false).await;
    rig.port.state.lock().unwrap().latency = None;
    assert_eq!(reply["result"], restored("Balanced"));
    rig.origin.stop();
    rig.stop().await;
}

/// A fan step that has not finished at the bound is dropped as a
/// reconciliation's is. The request still answers, with the confirmed exit
/// and the unfinished fans, and the row it left fences the store. Real time.
#[tokio::test]
async fn a_fan_step_dropped_at_its_bound_keeps_the_exit_reply() {
    keep_real_clock();
    let rig = in_hyperboost(files_with(1, FIXED), FULL);
    read_in_hyperboost(&rig).await;
    let bound = crate::service_frame::RECONCILE_BUDGET + crate::service_frame::RECONCILE_MARGIN;
    rig.port.state.lock().unwrap().before_write = Some(Arc::new(move |number| {
        if number == 3 {
            std::thread::sleep(bound + std::time::Duration::from_secs(3));
        }
    }));
    let reply = hyperboost(&rig, 1, false).await;
    assert_eq!(reply["result"]["status"], 3, "{reply}");
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("HyperBoost is off, but the prior performance or fan intent was not fully restored. The fan step did not finish within its budget. A "),
        "{message}"
    );
    rig.reader.drain_active().await.unwrap();
    rig.port.state.lock().unwrap().before_write = None;
    assert!(pending(&rig));
    assert_eq!(setters(&rig).len(), 3);
    let status = rig.get().await;
    assert!(status["status"]["confirmedState"].is_null(), "{status}");
    rig.origin.stop();
    let _ = rig.source.lock().await.drain().await;
}

/// The same bound on the exit itself: its reply is Failed, the row fences the
/// store and no fan step starts. Real time.
#[tokio::test]
async fn an_exit_dropped_at_its_bound_starts_no_fan_step() {
    keep_real_clock();
    let rig = in_hyperboost(files_with(1, FIXED), FULL);
    let bound = crate::service_frame::RECONCILE_BUDGET + crate::service_frame::RECONCILE_MARGIN;
    rig.port.state.lock().unwrap().before_write = Some(Arc::new(move |number| {
        if number == 1 {
            std::thread::sleep(bound + std::time::Duration::from_secs(3));
        }
    }));
    let reply = hyperboost(&rig, 1, false).await;
    assert_eq!(reply["result"]["status"], 3, "{reply}");
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("The HyperBoost exit did not finish within its budget. "),
        "{message}"
    );
    rig.reader.drain_active().await.unwrap();
    rig.port.state.lock().unwrap().before_write = None;
    assert!(pending(&rig));
    assert_eq!(setters(&rig).len(), 1);
    assert!(split(&rig).1.is_empty());
    rig.origin.stop();
    let _ = rig.source.lock().await.drain().await;
}

/// The fan step submits nothing the request's own deadline does not cover. The
/// second it may run over is for a step already waiting on a transfer.
#[tokio::test]
async fn a_fan_step_that_does_not_fit_the_deadline_sends_nothing() {
    let rig = in_hyperboost(files_with(1, FIXED), FULL);
    let gate = rig.runtime.operation_gate_for_tests();
    let held = gate.lock().await;
    // The fixture gives a request's first job its whole budget and the second
    // what the request has left: less than the fan entry's exchanges and
    // spacing take, and with the extra second enough.
    let left = Duration::from_millis(450);
    let release = async {
        tokio::time::sleep(crate::service_frame::RECONCILE_BUDGET - left).await;
        drop(held);
    };
    let (reply, ()) = tokio::join!(hyperboost(&rig, 1, false), release);
    assert_eq!(setters(&rig), pair(0, 0), "{reply}");
    // Its row settles as known not submitted; a host slow enough to spend the
    // rest before the step's job plans it leaves none.
    let (exit, fans) = split(&rig);
    assert_eq!(exit, EXIT);
    if fans == [0, 6] {
        assert_eq!(reply["result"], not_restored(FAN_DEADLINE));
    } else {
        assert!(fans.is_empty(), "{fans:?}");
        assert_eq!(reply["result"]["status"], 3, "{reply}");
    }
    assert!(!pending(&rig));
    let status = rig.get().await;
    assert!(hyperboost_off(&status), "{status}");
    rig.stop().await;
}

/// An exit has the reconciliation budget and bounds itself. An entry is one
/// step: it keeps a recipe's 6 s, which the connection holds it to.
#[test]
fn only_the_exit_has_the_reconciliation_budget() {
    use crate::installed::readiness::{RECIPE_BUDGET, mutation_budget, reconciles};
    let request = |enabled| crate::service_status::StatusRequest::SetHyperBoost {
        version: crate::service_status::PROTOCOL_VERSION,
        request_id: String::new(),
        enabled,
    };
    assert_eq!(mutation_budget(&request(true)), RECIPE_BUDGET);
    assert!(!reconciles(&request(true)));
    assert_eq!(
        mutation_budget(&request(false)),
        crate::service_frame::RECONCILE_BUDGET
    );
    assert!(reconciles(&request(false)));
}

/// An exit that waited for the gate past its deadline starts nothing.
#[tokio::test]
async fn an_exit_past_its_deadline_starts_nothing() {
    let rig = in_hyperboost(files_with(1, FIXED), FULL);
    let gate = rig.runtime.operation_gate_for_tests();
    let held = gate.lock().await;
    let release = async {
        tokio::time::sleep(crate::service_frame::RECONCILE_BUDGET + Duration::from_millis(1)).await;
        drop(held);
    };
    let (reply, ()) = tokio::join!(hyperboost(&rig, 1, false), release);
    assert_eq!(
        reply["result"],
        json!({"status":2,"message":"The request deadline passed before it was admitted; nothing was recorded, stored or submitted."})
    );
    assert!(setters(&rig).is_empty() && journal(&rig).is_empty());
    rig.stop_in_hyperboost().await;
}
