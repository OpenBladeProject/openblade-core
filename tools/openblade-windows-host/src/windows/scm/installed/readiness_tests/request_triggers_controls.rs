//! The laptop-control step of a reconciliation (`controls_step`): the saved
//! function-key mode, Gaming Mode and startup animation follow the power
//! source, the application rules, the saved profiles and the user after every
//! other step. Each case drives the rig's reports, saves and lifecycle tick
//! over the in-memory store and scripted mailbox; no hardware or
//! operating-system supplier is reached.
use super::super::super::super::one_shot::{PAUSED, RECORD, drop_acknowledged_microphone};
use super::*;
use crate::discovery::performance::mutation_fixture::OneShotFault;

const APPLIED: &str = "The saved function key, Gaming Mode and startup animation settings were applied and confirmed by independent readback.";
const NOT_REAPPLIED: &str = "The previous laptop-control request was not confirmed and will not be reapplied automatically. Use the explicit laptop control to request it again.";
const TOO_LATE: &str =
    "The remaining request time cannot cover the laptop control; no setter was submitted.";
const UNSAFE: &str =
    "Laptop behavior was not applied because the preceding transition did not complete safely.";
const INDETERMINATE: &str =
    "The laptop-control write is unconfirmed: The battery write outcome is indeterminate.";
/// `WTS_SESSION_LOGON`.
const LOGON: u32 = 5;
const GAME: &str = r"C:\Games\Game.exe";
const OTHER: &str = r"C:\Tools\Other.exe";
/// The three setters, in managed's order.
const KEYS: (u8, u8) = (2, 0x06);
const GAMING: (u8, u8) = (0, 0x08);
const STARTUP: (u8, u8) = (0x0f, 0x18);

/// A saved behavior: function-key mode, Gaming Mode and startup animation.
fn behavior(keys: Option<i32>, gaming: Option<bool>, startup: Option<bool>) -> Value {
    json!({"startupAnimationEnabled":startup,"functionKeyPrimary":keys,"gamingModeEnabled":gaming,"gamingModeKeyPolicy":null})
}
fn synchronized(failures: &str) -> String {
    format!("Laptop behavior could not be synchronized: {failures}")
}
/// Game's Performance on AC over `ac` and `battery`, the laptop behavior of
/// external power and of Battery, and `game`, Game's Gaming Mode on AC.
fn files(ac: Value, battery: Value, game: Option<bool>) -> MemoryFiles {
    let files = files_with_game(json!({"pluggedIn":{"performance":2,"gamingModeEnabled":game}}));
    let mut document = files.document("profiles.json");
    let profiles = &mut document["profiles"];
    for (source, behavior) in [("pluggedIn", &ac), ("usbC", &ac), ("battery", &battery)] {
        profiles[source]["laptopBehavior"] = behavior.clone();
    }
    files.put("profiles.json", document);
    files.commit_configuration();
    files
}
/// All three controls set on both sources, each to another value on Battery.
fn both() -> MemoryFiles {
    files(
        behavior(Some(0), Some(false), Some(true)),
        behavior(Some(1), Some(true), Some(false)),
        None,
    )
}
/// `files` with the tick wired and `application` reported.
async fn running_with(files: MemoryFiles, application: &str) -> Rig {
    let rig = rig_at(files, 0);
    wired(&rig).await;
    let reported = report(&rig, 1, Some(application)).await;
    assert!(
        reported["result"]["status"].as_i64() < Some(2),
        "{reported}"
    );
    // The activation that waited for a status before the first report ends at
    // the next notice.
    power_notice(&rig);
    tick(&rig).await;
    assert_eq!(owed(&rig), None);
    rig
}
/// Startup animation on, function keys, Gaming Mode off; and each the other
/// way, as the firmware bytes read.
const AC: [u8; 3] = [0, 0, 0];
const BATTERY: [u8; 3] = [1, 1, 1];
fn firmware(rig: &Rig) -> [u8; 3] {
    let [startup, keys, gaming, _] = rig.port.state.lock().unwrap().one_shot;
    [startup, keys, gaming]
}
fn set_firmware(rig: &Rig, [startup, keys, gaming]: [u8; 3]) {
    rig.port.state.lock().unwrap().one_shot = [startup, keys, gaming, 0];
}
fn fault(rig: &Rig, fault: OneShotFault) {
    rig.port.state.lock().unwrap().one_shot_fault = Some(fault);
}
fn setters(rig: &Rig) -> Vec<(u8, u8)> {
    let s = rig.port.state.lock().unwrap();
    s.one_shot_sent
        .iter()
        .filter(|sent| sent.3)
        .map(|sent| (sent.0, sent.1))
        .collect()
}
fn traffic(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().one_shot_sent.len()
}
/// The pending record's entries: each control, and whether it pauses writes.
fn entries(rig: &Rig) -> Vec<(i64, bool)> {
    let Some(record) = rig.files.read(RECORD).unwrap() else {
        return Vec::new();
    };
    let record: Value = serde_json::from_slice(&record).unwrap();
    let entries = record["Entries"].as_array().unwrap();
    entries
        .iter()
        .map(|e| {
            (
                e["Requested"]["Control"].as_i64().unwrap(),
                e["ReconciliationRequired"].as_bool().unwrap(),
            )
        })
        .collect()
}
fn message(response: &Value) -> &str {
    response["result"]["message"].as_str().unwrap()
}
/// One origin tick's reading of a pending record.
async fn recover(rig: &Rig) {
    let reconcile = rig.source.lock().await.reconcile_paused_laptop_controls();
    if let Some(reconcile) = reconcile {
        reconcile.await.unwrap();
    }
}
/// Runs `act` once, when a job retires after `reads` getters and `writes`
/// setters of the laptop controls more than were sent before.
fn after_controls(
    rig: &Rig,
    (reads, writes): (usize, usize),
    act: impl Fn() + Send + Sync + 'static,
) {
    let state = rig.port.state.clone();
    let count = |s: &crate::discovery::performance::mutation_fixture::State| {
        let writes = s.one_shot_sent.iter().filter(|sent| sent.3).count();
        (s.one_shot_sent.len() - writes, writes)
    };
    let before = count(&state.lock().unwrap());
    let done = AtomicBool::new(false);
    let hook = Arc::new(move || {
        let now = count(&state.lock().unwrap());
        if now == (before.0 + reads, before.1 + writes) && !done.swap(true, Ordering::AcqRel) {
            act();
        }
    });
    rig.port.state.lock().unwrap().on_mutation_retired = Some(hook);
}
fn unhook(rig: &Rig) {
    rig.port.state.lock().unwrap().on_mutation_retired = None;
}

/// Each power change applies the new source's controls once, in managed's
/// order, and a source that already has them is only read.
#[tokio::test]
async fn a_power_change_applies_the_new_sources_controls_once() {
    let rig = running_with(both(), GAME).await;
    assert_eq!(setters(&rig), []);
    let ac = rig.port.state.lock().unwrap().actual;
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(firmware(&rig), BATTERY);
    assert_eq!(setters(&rig), [KEYS, GAMING, STARTUP]);
    assert_eq!(entries(&rig), []);
    assert_eq!(owed(&rig), None);
    let shown = rig.get().await["status"].clone();
    assert_eq!(shown["functionKeyPrimary"], 1, "{shown}");
    assert_eq!(shown["gamingModeEnabled"], true);
    assert_eq!(shown["startupAnimationEnabled"], false);
    tick(&rig).await;
    assert_eq!(setters(&rig).len(), 3);
    replug(&rig, ac);
    tick(&rig).await;
    assert_eq!(firmware(&rig), AC);
    assert_eq!(setters(&rig).len(), 6);
    rig.stop().await;
}

/// The controls come after every other step of the reconciliation.
#[tokio::test]
async fn the_controls_come_last() {
    let files = both();
    let mut document = files.document("profiles.json");
    for (source, protected) in [("pluggedIn", true), ("usbC", true), ("battery", false)] {
        document["profiles"][source]["batteryProtectionEnabled"] = json!(protected);
    }
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = running_with(files, GAME).await;
    rig.port.state.lock().unwrap().sent.clear();
    unplug(&rig);
    tick(&rig).await;
    let setters: Vec<_> = {
        let s = rig.port.state.lock().unwrap();
        let writes = s.sent.iter().filter(|s| s.1 & 0x80 == 0);
        writes.map(|s| (s.0, s.1)).collect()
    };
    assert!(setters.contains(&(7, 0x12)), "{setters:?}");
    assert!(setters.contains(&(13, 0x02)), "{setters:?}");
    assert!(setters.ends_with(&[KEYS, GAMING, STARTUP]), "{setters:?}");
    assert_eq!(firmware(&rig), BATTERY);
    rig.stop().await;
}

/// An application rule's control comes with its application and leaves with
/// it. A control no profile sets is neither read nor written.
#[tokio::test]
async fn an_application_rules_controls_follow_the_foreground() {
    let ac = behavior(None, Some(false), None);
    let rig = running_with(files(ac, Value::Null, Some(true)), OTHER).await;
    set_firmware(&rig, [1, 1, 0]);
    let entered = report(&rig, 2, Some(GAME)).await;
    assert_eq!(entered["result"]["status"], 1, "{entered}");
    assert!(message(&entered).ends_with(APPLIED), "{entered}");
    assert_eq!(firmware(&rig), [1, 1, 1]);
    let left = report(&rig, 3, Some(OTHER)).await;
    assert_eq!(left["result"]["status"], 1, "{left}");
    assert_eq!(firmware(&rig), [1, 1, 0]);
    assert_eq!(setters(&rig), [GAMING, GAMING]);
    {
        let s = rig.port.state.lock().unwrap();
        assert!(s.one_shot_sent.iter().all(|sent| sent.0 == GAMING.0));
    }
    // Without a saved control nothing is read at all.
    let read = traffic(&rig);
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(traffic(&rig), read);
    rig.stop().await;
}

/// Managed has no outside-change rule for these controls: a change made
/// elsewhere is written over at the next change, whatever caused it.
#[tokio::test]
async fn a_control_changed_elsewhere_is_applied_again() {
    let rig = running_with(both(), GAME).await;
    set_firmware(&rig, [0, 1, 0]);
    report(&rig, 2, Some(OTHER)).await;
    assert_eq!(firmware(&rig), AC);
    assert_eq!(setters(&rig), [KEYS]);
    rig.stop().await;
}

/// A user's activation applies the saved controls.
#[tokio::test]
async fn an_activation_applies_the_saved_controls() {
    const SECOND: &str = "S-1-5-21-111-222-333-1002";
    let rig = running_with(both(), GAME).await;
    *rig.custody.current_sid.lock().unwrap() = SECOND.to_owned();
    rig.custody.lifecycle.ingress(SESSION_CHANGE, LOGON);
    tick(&rig).await;
    set_firmware(&rig, [1, 0, 1]);
    *rig.custody.current_sid.lock().unwrap() = SID.to_owned();
    rig.custody.lifecycle.ingress(SESSION_CHANGE, LOGON);
    tick(&rig).await;
    assert_eq!(firmware(&rig), AC);
    assert_eq!(setters(&rig), [GAMING, STARTUP]);
    rig.stop().await;
}

/// A save that changes only a laptop control applies it while an application
/// profile is active. The Gaming Mode key policy is the Session Agent's, so a
/// save of nothing else applies nothing.
#[tokio::test]
async fn a_save_applies_a_changed_control() {
    let rig = running_with(both(), GAME).await;
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    for source in ["pluggedIn", "usbC"] {
        profiles[source]["laptopBehavior"]["gamingModeKeyPolicy"] =
            json!({"blockWindowsKey":true,"blockAltTab":false});
    }
    let read = traffic(&rig);
    let saved = rig.request(update(2, &profiles)).await;
    assert_eq!(
        (saved["result"]["status"].as_i64(), message(&saved)),
        (Some(0), STORED),
        "{saved}"
    );
    assert_eq!(traffic(&rig), read);
    for source in ["pluggedIn", "usbC"] {
        profiles[source]["laptopBehavior"]["startupAnimationEnabled"] = json!(false);
    }
    let saved = rig.request(update(3, &profiles)).await;
    assert_eq!(saved["result"]["status"], 1, "{saved}");
    assert!(message(&saved).ends_with(APPLIED), "{saved}");
    assert_eq!(firmware(&rig), [1, 0, 0]);
    assert_eq!(setters(&rig), [STARTUP]);
    rig.stop().await;
}

/// A setter whose result is uncertain ends the step and leaves its entry
/// pending. Nothing is sent again: later changes pause until the entry is
/// read, and a value that was not reached stays with the explicit control,
/// while the other controls go on.
#[tokio::test]
async fn an_uncertain_setter_stops_the_step_and_is_never_replayed() {
    let rig = running_with(both(), GAME).await;
    let ac = rig.port.state.lock().unwrap().actual;
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    for source in ["pluggedIn", "usbC"] {
        profiles[source]["laptopBehavior"] = behavior(Some(1), Some(true), None);
    }
    fault(&rig, OneShotFault::Fail);
    let saved = rig.request(update(2, &profiles)).await;
    // The save is stored; its hardware half is not claimed.
    assert_eq!(saved["result"]["status"], 0, "{saved}");
    assert!(message(&saved).ends_with(INDETERMINATE), "{saved}");
    assert_eq!(setters(&rig), [KEYS]);
    assert_eq!(entries(&rig), [(1, true)]);
    assert_eq!(owed(&rig), None);
    // The open entry pauses the next change whole.
    let paused = report(&rig, 2, Some(OTHER)).await;
    assert!(message(&paused).ends_with(PAUSED), "{paused}");
    assert_eq!(setters(&rig), [KEYS]);
    // The origin tick reads it back: the setter did not take effect.
    recover(&rig).await;
    assert_eq!(entries(&rig), [(1, false)]);
    let next = report(&rig, 3, Some(GAME)).await;
    assert_eq!(setters(&rig), [KEYS, GAMING]);
    assert!(
        message(&next).ends_with(&synchronized(NOT_REAPPLIED)),
        "{next}"
    );
    assert_eq!(next["result"]["status"], 3, "{next}");
    // Another saved value is another request, and it retires the entry.
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(setters(&rig)[2..], [STARTUP]);
    assert_eq!(entries(&rig), [(1, false)]);
    set_firmware(&rig, [1, 1, 1]);
    for source in ["pluggedIn", "usbC"] {
        profiles[source]["laptopBehavior"] = behavior(Some(0), None, None);
    }
    replug(&rig, ac);
    rig.request(update(4, &profiles)).await;
    tick(&rig).await;
    assert_eq!(firmware(&rig)[1], 0);
    assert_eq!(entries(&rig), []);
    rig.stop().await;
}

/// A change whose thermal step is still owed is retried, and its control
/// setter in doubt is not: the open entry holds the retry back, and once it
/// was read as not reached, the retry leaves that control alone and applies
/// the rest.
#[tokio::test]
async fn a_retry_never_sends_the_changes_own_unconfirmed_control_again() {
    let rig = running_with(both(), GAME).await;
    {
        let mut port = rig.port.state.lock().unwrap();
        port.power_timeout = Some(port.power_reads + 1);
    }
    fault(&rig, OneShotFault::Fail);
    unplug(&rig);
    tick(&rig).await;
    rig.port.state.lock().unwrap().power_timeout = None;
    assert_eq!(setters(&rig), [KEYS]);
    assert_eq!(entries(&rig), [(1, true)]);
    assert_eq!(owed(&rig), Some(1));
    report(&rig, 2, Some(GAME)).await;
    assert_eq!((setters(&rig), owed(&rig)), (vec![KEYS], Some(1)));
    recover(&rig).await;
    assert_eq!(entries(&rig), [(1, false)]);
    let retried = report(&rig, 3, Some(GAME)).await;
    assert!(
        message(&retried).ends_with(&synchronized(NOT_REAPPLIED)),
        "{retried}"
    );
    assert_eq!(setters(&rig), [KEYS, GAMING, STARTUP]);
    assert_eq!(owed(&rig), None);
    rig.stop().await;
}

/// A readback that differs from the setting is a known result: the setting is
/// kept as unconfirmed, never sent again, and the other controls are applied.
#[tokio::test]
async fn a_setter_that_did_not_take_effect_is_not_repeated() {
    let rig = running_with(both(), GAME).await;
    fault(&rig, OneShotFault::Ignore);
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(setters(&rig), [KEYS, GAMING, STARTUP]);
    assert_eq!(firmware(&rig), [1, 0, 1]);
    assert_eq!(entries(&rig), [(1, false)]);
    assert_eq!(owed(&rig), None);
    for n in 2..=4 {
        report(&rig, n, Some(if n % 2 == 0 { OTHER } else { GAME })).await;
        power_notice(&rig);
        age(&rig, pace());
        tick(&rig).await;
    }
    assert_eq!(setters(&rig).len(), 3);
    rig.stop().await;
}

/// A setter the firmware rejected left nothing: its record is restored, the
/// other controls are applied, and only a later change asks again.
#[tokio::test]
async fn a_rejected_setter_leaves_the_other_controls_alone() {
    let ac = behavior(Some(1), Some(true), None);
    let rig = running_with(files(Value::Null, Value::Null, None), GAME).await;
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    for source in ["pluggedIn", "usbC"] {
        profiles[source]["laptopBehavior"] = ac.clone();
    }
    fault(&rig, OneShotFault::Reject(3));
    let saved = rig.request(update(2, &profiles)).await;
    let expected = synchronized("The battery write was definitively not applied.");
    assert!(message(&saved).ends_with(&expected), "{saved}");
    assert_eq!(firmware(&rig), [0, 0, 1]);
    assert_eq!(setters(&rig), [KEYS, GAMING]);
    assert_eq!(entries(&rig), []);
    assert_eq!(owed(&rig), None);
    report(&rig, 2, Some(OTHER)).await;
    assert_eq!(firmware(&rig), [0, 1, 1]);
    rig.stop().await;
}

/// A control that could not be read is not written; the change stays owed and
/// the next report applies it.
#[tokio::test]
async fn an_unread_control_is_not_written() {
    let ac = behavior(Some(1), Some(true), None);
    let rig = rig_at(files(ac, Value::Null, None), 0);
    rig.port.state.lock().unwrap().one_shot_query_timeout = true;
    let first = report(&rig, 1, Some(GAME)).await;
    let unread = synchronized("This laptop control is unavailable right now.");
    assert!(message(&first).ends_with(&unread), "{first}");
    assert_eq!((setters(&rig), firmware(&rig)), (vec![], AC));
    assert_eq!(owed(&rig), Some(1));
    report(&rig, 2, Some(GAME)).await;
    assert_eq!(firmware(&rig), [0, 1, 1]);
    assert_eq!(owed(&rig), None);
    rig.stop().await;
}

/// Admission lost once the controls were read, or after the first setter was
/// confirmed: nothing more is sent, and the retry sends only what is left.
#[tokio::test]
async fn a_lost_admission_leaves_the_rest_for_the_retry() {
    let ac = behavior(Some(1), Some(true), Some(false));
    for done in 0..=2 {
        let rig = rig_at(files(ac.clone(), Value::Null, None), 0);
        let custody = rig.custody.clone();
        after_controls(&rig, (3 + done, done), move || {
            custody.controller.store(true, Ordering::Release)
        });
        let first = report(&rig, 1, Some(GAME)).await;
        unhook(&rig);
        rig.custody.controller.store(false, Ordering::Release);
        let order = [KEYS, GAMING, STARTUP];
        assert_eq!(setters(&rig), order[..done], "{first}");
        assert_eq!(entries(&rig), []);
        assert_eq!(owed(&rig), Some(1), "{done}: {first}");
        report(&rig, 2, Some(GAME)).await;
        assert_eq!(setters(&rig), order, "{done}");
        assert_eq!(firmware(&rig), BATTERY);
        assert_eq!(owed(&rig), None);
        rig.stop().await;
    }
}

/// Fresh admission lost at any one check of the step: no setter is sent
/// twice, and every control the record does not keep is applied by the next
/// changes.
#[tokio::test]
#[ignore = "long: run with --ignored"]
async fn admission_lost_at_any_check_sends_no_setter_twice() {
    let ac = behavior(Some(1), Some(true), None);
    let (mut left, mut kept, mut clean) = (0, 0, 0);
    for at in 1..=60 {
        let rig = rig_at(files(ac.clone(), Value::Null, None), 0);
        wired(&rig).await;
        let custody = rig.custody.clone();
        // Counted from the end of the step's own reading.
        after_controls(&rig, (2, 0), move || {
            custody.refuse_at.store(at, Ordering::Release)
        });
        let first = report(&rig, 1, Some(GAME)).await;
        unhook(&rig);
        let reached = rig.custody.controller.swap(false, Ordering::AcqRel)
            | rig.custody.fresh_refuse.swap(false, Ordering::AcqRel);
        rig.custody.refuse_at.store(0, Ordering::Release);
        let once = setters(&rig);
        assert!(once == [KEYS, GAMING][..once.len()], "{at}: {once:?}");
        let pending: Vec<_> = entries(&rig);
        if pending.iter().any(|(_, open)| *open) {
            kept += 1;
        } else {
            left += usize::from(once.len() < 2);
        }
        recover(&rig).await;
        for n in 2..=3 {
            report(&rig, n, Some(if n % 2 == 0 { OTHER } else { GAME })).await;
        }
        let all = setters(&rig);
        assert_eq!(all, [KEYS, GAMING], "{at}: {first}");
        assert_eq!(firmware(&rig), [0, 1, 1], "{at}");
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
        if !reached {
            clean += 1;
            break;
        }
    }
    assert!(left > 0 && kept > 0 && clean == 1, "{left} {kept} {clean}");
}

/// A suspend after the controls were read stops the step before a setter; the
/// debt spends no retry and the resume applies it.
#[tokio::test]
async fn a_suspend_defers_the_controls_to_the_resume() {
    let rig = running_with(both(), GAME).await;
    let custody = rig.custody.clone();
    after_controls(&rig, (3, 0), move || {
        custody.lifecycle.ingress(POWER, SUSPEND);
    });
    set_firmware(&rig, BATTERY);
    let deferred = report(&rig, 2, Some(OTHER)).await;
    unhook(&rig);
    assert_eq!(setters(&rig), [], "{deferred}");
    assert_eq!(entries(&rig), []);
    assert_eq!(owed(&rig), Some(0), "{deferred}");
    resume(&rig);
    tick(&rig).await;
    assert_eq!(firmware(&rig), AC);
    assert_eq!(setters(&rig), [KEYS, GAMING, STARTUP]);
    rig.stop().await;
}

/// A step the low-power gate deferred leaves the controls to the resume, also
/// when the gate cleared before their turn.
#[tokio::test]
async fn a_deferred_step_defers_the_controls_with_it() {
    let rig = rig_at(files(behavior(Some(1), None, None), Value::Null, None), 0);
    let calls = Rc::new(Cell::new(0u32));
    let custody = rig.custody.clone();
    let counted = calls.clone();
    rig.runtime.read_low_power(move || {
        counted.set(counted.get() + 1);
        // One check before each step: the battery step's finds the suspend.
        match counted.get() {
            3 => custody.lifecycle.ingress(POWER, SUSPEND),
            4 => custody.lifecycle.ingress(POWER, RESUME),
            _ => {}
        }
        custody.lifecycle.low_power()
    });
    let deferred = report(&rig, 1, Some(GAME)).await;
    assert!(message(&deferred).ends_with(LOW_POWER_STEP), "{deferred}");
    assert!(calls.get() >= 3);
    assert_eq!((traffic(&rig), owed(&rig)), (0, Some(0)));
    if calls.get() == 3 {
        resume(&rig);
    }
    report(&rig, 2, Some(GAME)).await;
    assert_eq!((setters(&rig), owed(&rig)), (vec![KEYS], None));
    rig.stop().await;
}

/// Windows reports another power source after the class was read: the controls
/// of the old one are not applied.
#[tokio::test]
async fn controls_of_a_source_that_is_gone_are_not_applied() {
    let ac = behavior(Some(1), None, None);
    let rig = rig_at(files(ac, Value::Null, None), 0);
    let state = rig.port.state.clone();
    after_controls(&rig, (1, 0), move || {
        state.lock().unwrap().windows_on_battery = Some(Some(true));
    });
    let reply = report(&rig, 1, Some(GAME)).await;
    unhook(&rig);
    assert_eq!(setters(&rig), [], "{reply}");
    rig.port.state.lock().unwrap().windows_on_battery = None;
    report(&rig, 2, Some(GAME)).await;
    assert_eq!(setters(&rig), [KEYS]);
    rig.stop().await;
}

/// A setter before them without a confirmed end leaves the controls alone: not
/// one is read, written or retried. A step that read the class says so with
/// managed's reason.
#[tokio::test]
async fn an_unsafe_step_before_them_leaves_the_controls_alone() {
    for battery in [false, true] {
        let ac = behavior(Some(1), None, None);
        let rig = rig_at(files(ac, Value::Null, None), 0);
        let custody = rig.custody.clone();
        {
            let mut s = rig.port.state.lock().unwrap();
            if battery {
                s.battery_raw = 0xbc;
                s.before_write = Some(Arc::new(move |_| {
                    custody.controller.store(true, Ordering::Release);
                }));
                s.selectors = [2; 2];
            } else {
                let retired = AtomicUsize::new(0);
                // A controller appears after the performance step's setters
                // settled and before its final authorization.
                s.on_mutation_retired = Some(Arc::new(move || {
                    if retired.fetch_add(1, Ordering::AcqRel) == 0 {
                        custody.controller.store(true, Ordering::Release);
                    }
                }));
            }
        }
        let reply = report(&rig, 1, Some(GAME)).await;
        unhook(&rig);
        rig.port.state.lock().unwrap().before_write = None;
        rig.custody.controller.store(false, Ordering::Release);
        assert_eq!(reply["result"]["status"], 3, "{reply}");
        assert_eq!(message(&reply).ends_with(UNSAFE), battery, "{reply}");
        assert_eq!(traffic(&rig), 0);
        assert_eq!(owed(&rig), None);
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
    }
}

/// A control with less than a second left before the deadline is not sent and
/// is left for the retry; the getters have answered by then.
#[tokio::test]
async fn a_setter_that_does_not_fit_is_left_for_the_retry() {
    use openblade_domain::profile_set::{FunctionKeyPrimaryMode, LaptopBehavior};
    let rig = running_with(files(Value::Null, Value::Null, None), GAME).await;
    let saved = LaptopBehavior {
        function_key_primary: Some(FunctionKeyPrimaryMode(1)),
        ..Default::default()
    };
    for (millis, expected) in [
        (900, (2, true, synchronized(TOO_LATE), vec![])),
        (5000, (1, false, APPLIED.to_owned(), vec![KEYS])),
    ] {
        let before = traffic(&rig);
        let step = async {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(millis);
            let user = (SID, USER.session);
            rig.runtime
                .follow_controls_for_tests(&rig.reader, user, &saved, deadline)
                .await
        };
        let (status, transient, message) = rig.held(HeldClock::Keep, Box::pin(step)).await;
        assert!(traffic(&rig) > before, "{millis}: no getter was sent");
        let found = (status, transient, message, setters(&rig));
        assert_eq!(found, expected, "{millis}");
    }
    assert_eq!(entries(&rig), []);
    rig.stop().await;
}

/// An explicit request dropped before its completion was saved is settled
/// first, as the explicit path does, not lost under the step's own record.
/// Until something retires the dropped request's job, every write pauses; any
/// mailbox read retires it without settling the request.
#[tokio::test]
async fn a_dropped_explicit_request_is_settled_first() {
    let ac = behavior(Some(1), None, None);
    let rig = rig_at(files(ac, Value::Null, None), 0);
    rig.get().await;
    observed(&rig, 1).await;
    drop_acknowledged_microphone(&rig).await;
    unhook(&rig);
    let paused = report(&rig, 1, Some(GAME)).await;
    assert!(message(&paused).ends_with(PAUSED), "{paused}");
    assert_eq!((setters(&rig), owed(&rig)), (vec![(0x18, 0x04)], Some(0)));
    rig.reader.settle_one_shot().await.unwrap();
    assert_eq!(entries(&rig), [(3, false)]);
    report(&rig, 2, Some(GAME)).await;
    assert_eq!(setters(&rig), [(0x18, 0x04), KEYS]);
    assert_eq!(entries(&rig), []);
    rig.stop().await;
}

/// A getter still held at the bound leaves nothing sent, and a setter held
/// there may have been: the change is not claimed or repeated, and the record
/// keeps it for the reading. Real time: a held transfer keeps the real clock.
#[tokio::test]
async fn a_step_cut_at_the_bound_is_never_repeated() {
    keep_real_clock();
    let ac = behavior(Some(1), Some(true), None);
    let rig = rig_at(files(ac, Value::Null, None), 0);
    let release = Arc::new(AtomicBool::new(false));
    let (state, held) = (rig.port.state.clone(), release.clone());
    after_controls(&rig, (2, 0), move || {
        state.lock().unwrap().one_shot_held = Some(held.clone());
    });
    let cut = report(&rig, 1, Some(GAME)).await;
    unhook(&rig);
    assert_eq!(cut["result"]["status"], 3, "{cut}");
    assert!(message(&cut).ends_with(UNFINISHED), "{cut}");
    assert_eq!(setters(&rig), [KEYS]);
    assert_eq!(owed(&rig), None);
    release.store(true, Ordering::Release);
    report(&rig, 2, Some(OTHER)).await;
    assert_eq!(setters(&rig), [KEYS]);
    rig.origin.stop();
    let _ = rig.source.lock().await.drain().await;
}

/// `both` with the keyboard lit on external power and Off on Battery.
#[cfg(feature = "service-lighting-restore-v1")]
async fn lit() -> Rig {
    lit_until(lighting::unlit()).await
}
/// `both` with the keyboard lit on external power and `lighting` on Battery.
#[cfg(feature = "service-lighting-restore-v1")]
async fn lit_until(lighting: Value) -> Rig {
    let files = both();
    let mut profiles = files.document("profiles.json")["profiles"].clone();
    profiles["battery"]["lighting"] = lighting;
    lighting::put_profiles(&files, profiles);
    let rig = running_with(files, GAME).await;
    rig.port.state.lock().unwrap().lighting[0] = 200;
    rig
}
/// The lighting queries or setters sent so far.
#[cfg(feature = "service-lighting-restore-v1")]
fn lighting_sent(rig: &Rig, setter: bool) -> usize {
    let s = rig.port.state.lock().unwrap();
    s.lighting_sent.iter().filter(|s| s.2 == setter).count()
}

/// A lighting setter that did not take effect ends the change unsafely, as
/// managed's transition does without its confirmation: the controls are left
/// alone, although the lighting itself is known again.
#[cfg(feature = "service-lighting-restore-v1")]
#[tokio::test]
async fn a_mismatched_lighting_change_leaves_the_controls_alone() {
    let rig = lit().await;
    let ignored = lighting_sent(&rig, true) + 1;
    rig.port.state.lock().unwrap().lighting_ignore = vec![ignored];
    let read = traffic(&rig);
    unplug(&rig);
    tick(&rig).await;
    assert!(lighting_sent(&rig, true) >= ignored);
    assert!(!rig.runtime.lighting_latched_for_tests());
    let last = rig.runtime.step_replies.borrow().last().cloned().unwrap();
    assert_eq!(last.message, UNSAFE);
    assert_eq!((traffic(&rig), owed(&rig)), (read, None));
    rig.stop().await;
}

/// While an earlier lighting write is still in doubt, a change writes no
/// control; the retry that ends the doubt applies them.
#[cfg(feature = "service-lighting-restore-v1")]
#[tokio::test]
async fn an_unresolved_lighting_doubt_holds_the_controls_back() {
    let rig = lit().await;
    let ac = rig.port.state.lock().unwrap().actual;
    let unconfirmed = lighting_sent(&rig, true) + 1;
    rig.port.state.lock().unwrap().lighting_timeout = Some(unconfirmed);
    unplug(&rig);
    tick(&rig).await;
    assert!(rig.runtime.lighting_latched_for_tests());
    assert_eq!((setters(&rig), owed(&rig)), (vec![], None));
    set_firmware(&rig, BATTERY);
    // The reading that would end the doubt fails.
    let unread = lighting_sent(&rig, false) + 1;
    rig.port.state.lock().unwrap().lighting_query_timeout = Some(unread);
    replug(&rig, ac);
    tick(&rig).await;
    assert!(rig.runtime.lighting_latched_for_tests());
    let last = rig.runtime.step_replies.borrow().last().cloned().unwrap();
    assert_eq!(last.message, UNSAFE);
    assert_eq!((setters(&rig), owed(&rig)), (vec![], Some(1)));
    report(&rig, 2, Some(GAME)).await;
    assert!(!rig.runtime.lighting_latched_for_tests());
    assert_eq!(setters(&rig), [KEYS, GAMING, STARTUP]);
    rig.stop().await;
}

/// A lighting write in doubt keeps the controls back also after it was read,
/// for as long as it holds automatic lighting back: managed's status blocks
/// writes until it is resolved. Another power source ends it.
#[cfg(feature = "service-lighting-restore-v1")]
#[tokio::test]
async fn a_held_lighting_doubt_keeps_the_controls_back() {
    let rig = lit_until(lighting::lighting(200)).await;
    let ac = rig.port.state.lock().unwrap().actual;
    let unconfirmed = lighting_sent(&rig, true) + 1;
    rig.port.state.lock().unwrap().lighting_timeout = Some(unconfirmed);
    unplug(&rig);
    tick(&rig).await;
    for (n, application) in [(2, OTHER), (3, GAME)] {
        report(&rig, n, Some(application)).await;
        assert!(!rig.runtime.lighting_latched_for_tests());
        let last = rig.runtime.step_replies.borrow().last().cloned().unwrap();
        assert_eq!(last.message, UNSAFE, "{application}");
        assert_eq!(setters(&rig), [], "{application}");
    }
    set_firmware(&rig, BATTERY);
    replug(&rig, ac);
    tick(&rig).await;
    assert_eq!(setters(&rig), [KEYS, GAMING, STARTUP]);
    rig.stop().await;
}

/// A lighting step that sent nothing would be retried by itself, but not with
/// a control setter in doubt after it.
#[cfg(feature = "service-lighting-restore-v1")]
#[tokio::test]
async fn an_uncertain_setter_ends_the_retry_of_the_lighting_before_it() {
    for uncertain in [false, true] {
        let rig = lit().await;
        let unread = lighting_sent(&rig, false) + 1;
        rig.port.state.lock().unwrap().lighting_query_timeout = Some(unread);
        if uncertain {
            fault(&rig, OneShotFault::Fail);
        }
        unplug(&rig);
        tick(&rig).await;
        let (sent, retry) = if uncertain {
            (vec![KEYS], None)
        } else {
            (vec![KEYS, GAMING, STARTUP], Some(1))
        };
        assert_eq!((setters(&rig), owed(&rig)), (sent, retry), "{uncertain}");
        rig.stop().await;
    }
}

/// The convergence of a thermal drift writes its own subsystems and no saved
/// laptop control.
#[cfg(feature = "service-thermal-convergence-v1")]
#[tokio::test]
async fn converging_a_thermal_drift_leaves_the_controls_alone() {
    let rig = running_with(both(), GAME).await;
    let _journal = convergence_loop::run_loop(&rig);
    convergence_loop::select(&rig, 0).await;
    set_firmware(&rig, BATTERY);
    let drifted = convergence_loop::drift(&rig, 1).await;
    assert_ne!(performance(&drifted), 2, "{drifted}");
    let read = traffic(&rig);
    tick(&rig).await;
    assert_eq!(performance(&rig.get().await), 2);
    assert_eq!((traffic(&rig), firmware(&rig)), (read, BATTERY));
    rig.stop().await;
}
