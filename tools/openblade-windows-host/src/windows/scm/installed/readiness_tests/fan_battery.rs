//! Fan recipes on battery (`fan_recipe::Plan::select` at power class 1):
//! managed `ProductionBatteryPort.ExecuteDynamicFanCommandsAsync` keeps the
//! Balanced and battery selectors there, enters no manual fans under another
//! ordinary one and hands manual fans under it back through Balanced. The
//! setters are checked against the recorded managed ones
//! (`fan-recipe-vectors.json`) in openblade-domain; these tests pin the
//! admission around them, the journal and what Stop does.
use super::*;

const BALANCED: u8 = 0;
const PERFORMANCE: u8 = 2;
const BATTERY_SAVER: u8 = 3;
const CUSTOM: u8 = 4;
pub(super) const SILENT: u8 = 5;
const BATTERY_BALANCED: u8 = 6;
/// Adapter readings: battery, and the full adapter.
const ON_BATTERY: u8 = 0;
pub(super) const FULL: u8 = 15;

/// A rig on battery, read as such by the adapter and by Windows, whose
/// battery profile's preset is Battery Saver.
async fn battery_rig(selector: u8, manual: u8) -> Rig {
    let r = fan_rig(selector, manual);
    // High/High, the fixture's default, reads as no Custom baseline.
    r.port.state.lock().unwrap().custom_levels = [1, 2];
    unplugged(&r);
    r.get().await;
    r
}
/// Battery without a power notice, so the owner's own permit still reads it.
fn unplugged(r: &Rig) {
    r.port.state.lock().unwrap().actual = ON_BATTERY;
    r.metadata.store(1, Ordering::Release);
}
/// Every fan setter sent from `from` on, as (command, payload).
pub(super) fn setters(r: &Rig, from: usize) -> Vec<(u8, Vec<u8>)> {
    r.port.state.lock().unwrap().sent[from..]
        .iter()
        .filter(|(class, command, _, _)| *class == 13 && matches!(command, 1 | 2))
        .map(|(_, command, payload, _)| (*command, payload.clone()))
        .collect()
}
pub(super) fn sent(r: &Rig) -> usize {
    r.port.state.lock().unwrap().sent.len()
}
pub(super) fn writes(r: &Rig) -> usize {
    r.port.state.lock().unwrap().writes
}
pub(super) fn state_pair(selector: u8, manual: u8) -> Vec<(u8, Vec<u8>)> {
    vec![
        (2, vec![1, 1, selector, manual]),
        (2, vec![1, 2, selector, manual]),
    ]
}
pub(super) fn target_pair(rpm: u16) -> Vec<(u8, Vec<u8>)> {
    let target = (rpm / 100) as u8;
    vec![(1, vec![1, 1, target]), (1, vec![1, 2, target])]
}
pub(super) fn progress(r: &Rig, n: u32) -> Vec<u64> {
    request_rows(r, n)
        .iter()
        .map(|row| row["progress"].as_u64().unwrap())
        .collect()
}

/// Fixed and Maximum enter under each selector battery keeps, new targets
/// write the target pair alone, and Stop hands the fans back under the
/// owner's selector. Every row records the battery source.
#[tokio::test]
async fn manual_fans_enter_change_targets_and_return_on_battery() {
    for selector in [BALANCED, BATTERY_SAVER, BATTERY_BALANCED] {
        for (mode, rpm) in [(1, 3700), (3, 5400)] {
            let r = battery_rig(selector, 0).await;
            let from = sent(&r);
            let out = r.request(fan_request(300, Some(mode), 3700)).await;
            assert_eq!(out["result"]["status"], 1, "{selector} {mode}: {out}");
            assert_eq!(
                setters(&r, from),
                [state_pair(selector, 1), target_pair(rpm)].concat()
            );
            assert_eq!(progress(&r, 300), [0, 10, 11, 12, 13, 14, 15, 16, 17, 30]);
            let from = sent(&r);
            let out = r.request(fan_request(301, Some(1), 2000)).await;
            assert_eq!(out["result"]["status"], 1, "{selector} {mode}: {out}");
            assert_eq!(setters(&r, from), target_pair(2000));
            let from = sent(&r);
            r.origin.stop();
            r.stop().await;
            assert_eq!(setters(&r, from), state_pair(selector, 0));
            assert!(
                fan_rows(&r)
                    .iter()
                    .all(|row| { row["fan"]["source"] == 1 && row["fan"]["selector"] == selector })
            );
            assert_eq!(fan_rows(&r).last().unwrap()["progress"], 50);
            assert!(!r.storage.outstanding_fan());
        }
    }
}

/// An explicit return to Automatic applies the battery profile's preset, as
/// managed's direct transition does on every source, from each selector
/// manual fans can hold there.
#[tokio::test]
async fn an_automatic_request_on_battery_applies_the_battery_preset() {
    for selector in [
        BALANCED,
        PERFORMANCE,
        SILENT,
        BATTERY_SAVER,
        BATTERY_BALANCED,
    ] {
        let r = fan_rig(selector, 0);
        r.get().await;
        let out = r.request(fan_request(299, Some(1), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{selector}: {out}");
        unplugged(&r);
        let from = sent(&r);
        let out = r.request(fan_request(302, Some(0), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{selector}: {out}");
        assert_eq!(
            out["result"]["message"],
            "Fans returned to Automatic with BatterySaver performance, confirmed by independent paired readback."
        );
        assert_eq!(setters(&r, from), state_pair(BATTERY_SAVER, 0));
        assert_eq!(progress(&r, 302), [0, 10, 11, 12, 13, 50]);
        r.origin.stop();
        r.stop().await;
        assert_eq!(writes(&r), 6);
    }
}

/// Manual fans no saved intent explains return under the selector they hold,
/// or Balanced from an ordinary one: managed carries a preset only when the
/// earlier intent was manual (`previousManual`).
#[tokio::test]
async fn an_automatic_request_over_foreign_manual_fans_keeps_the_battery_selector() {
    for (selector, returned) in [
        (BALANCED, BALANCED),
        (PERFORMANCE, BALANCED),
        (SILENT, BALANCED),
        (CUSTOM, BALANCED),
        (BATTERY_SAVER, BATTERY_SAVER),
        (BATTERY_BALANCED, BATTERY_BALANCED),
    ] {
        let r = battery_rig(selector, 1).await;
        let from = sent(&r);
        let out = r.request(fan_request(316, Some(0), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{selector}: {out}");
        assert_eq!(setters(&r, from), state_pair(returned, 0), "{selector}");
        r.origin.stop();
        r.stop().await;
        assert_eq!(writes(&r), 2);
    }
}

/// Firmware that already returned a battery owner's fans is closed without a
/// setter, and the reply names the owner's own preset.
#[tokio::test]
async fn an_automatic_battery_reading_releases_the_owner_without_a_setter() {
    for (selector, name, preset, saved) in [
        (BATTERY_BALANCED, "Battery Balanced", BATTERY_SAVER, None),
        (BATTERY_SAVER, "Battery Saver", BATTERY_BALANCED, Some(4)),
    ] {
        let r = battery_rig(selector, 0).await;
        if let Some(preset) = saved {
            let out = r.set(213, value(preset, 1)).await;
            assert_eq!(out["result"]["status"], 1, "{out}");
            r.port.state.lock().unwrap().selectors = [selector; 2];
        }
        let before = writes(&r);
        let out = r.request(fan_request(317, Some(1), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{out}");
        {
            let mut state = r.port.state.lock().unwrap();
            state.selectors = [preset; 2];
            state.fans = [0; 2];
        }
        let out = r.request(fan_request(318, Some(0), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{out}");
        let message = out["result"]["message"].as_str().unwrap();
        let returned = if preset == BATTERY_SAVER {
            "Battery Saver"
        } else {
            "Battery Balanced"
        };
        assert!(
            message.contains(&format!(
                "OpenBlade's earlier fan change under {name} was released without a fan setter: firmware already reports Automatic fans under {returned}."
            )),
            "{message}"
        );
        assert_eq!(writes(&r), before + 4);
        assert_eq!(*progress(&r, 317).last().unwrap(), 51);
        r.stop().await;
    }
}

/// Managed enters no manual fans on battery under an ordinary selector other
/// than Balanced: the intent is stored, the reply gives managed's reason and
/// nothing is journaled or sent.
#[tokio::test]
async fn an_ordinary_selector_enters_no_manual_fans_on_battery() {
    for selector in [PERFORMANCE, SILENT, CUSTOM] {
        let r = battery_rig(selector, 0).await;
        let out = r.request(fan_request(303, Some(1), 3700)).await;
        assert_eq!(
            out["result"],
            json!({"status":2,"message":"Fan override intent was stored. Hardware result: An AC performance selector cannot enter manual fans on battery."}),
            "{selector}"
        );
        assert_eq!(writes(&r), 0);
        assert!(fan_rows(&r).is_empty());
        assert_eq!(
            r.files.document("manual-overrides.json")["overrides"]["fans"],
            1
        );
        r.origin.stop();
        r.stop().await;
        assert_eq!(writes(&r), 0);
    }
}

/// Fans entered under Performance or Silent on AC keep their selector for new
/// targets on battery, and leave it through Balanced.
#[tokio::test]
async fn ordinary_fans_entered_on_ac_change_targets_and_leave_through_balanced() {
    for (selector, targets) in [
        (PERFORMANCE, false),
        (PERFORMANCE, true),
        (SILENT, false),
        (SILENT, true),
    ] {
        let r = fan_rig(selector, 0);
        r.get().await;
        let out = r.request(fan_request(304, Some(1), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{out}");
        unplugged(&r);
        if targets {
            let from = sent(&r);
            let out = r.request(fan_request(305, Some(1), 4200)).await;
            assert_eq!(out["result"]["status"], 1, "{out}");
            assert_eq!(setters(&r, from), target_pair(4200));
            let row = fan_rows(&r).last().unwrap().clone();
            assert_eq!(
                (&row["fan"]["source"], &row["fan"]["selector"]),
                (&json!(1), &json!(selector))
            );
        }
        let from = sent(&r);
        r.origin.stop();
        r.stop().await;
        assert_eq!(
            setters(&r, from),
            state_pair(BALANCED, 0),
            "{selector} {targets}"
        );
        // The release row keeps the owner's recorded selector.
        let row = fan_rows(&r).last().unwrap().clone();
        assert_eq!(
            (&row["progress"], &row["fan"]["selector"]),
            (&json!(50), &json!(selector))
        );
    }
}

/// A battery reading proves nothing while Windows reads AC or no known
/// power: Stop hands nothing back and keeps the owner's clean row.
#[tokio::test]
async fn stop_on_a_battery_reading_windows_does_not_confirm_keeps_the_owner() {
    for windows in [Some(false), None] {
        let r = battery_rig(BATTERY_SAVER, 0).await;
        let out = r.request(fan_request(306, Some(1), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{out}");
        r.port.state.lock().unwrap().windows_on_battery = Some(windows);
        r.origin.stop();
        assert!(r.source.lock().await.drain().await.is_err(), "{windows:?}");
        assert_eq!(writes(&r), 4);
        assert_eq!(fan_rows(&r).last().unwrap()["progress"], 30);
        assert!(!r.storage.pending());
        assert!(r.storage.outstanding_fan());
    }
}

/// A recipe never crosses between battery and external power: an adapter or
/// a Windows source that changes before a setter stops it there. Nothing is
/// replayed, and a possibly submitted recipe stays fenced for Stop too.
#[tokio::test]
async fn a_source_change_before_a_setter_stops_the_battery_recipe() {
    for selector in [BALANCED, BATTERY_SAVER] {
        for adapter in [true, false] {
            for setter in 1..=4 {
                let case = format!("{selector} {adapter} before setter {setter}");
                let r = battery_rig(selector, 0).await;
                {
                    let mut state = r.port.state.lock().unwrap();
                    // One read resolves the class, then one precedes each setter.
                    let read = state.power_reads + 1 + setter;
                    if adapter {
                        state.change_power = Some((read, FULL));
                    } else {
                        state.change_windows = Some((read, Some(false)));
                    }
                }
                let out = r.request(fan_request(307, Some(1), 3700)).await;
                assert_eq!(out["result"]["status"], 2, "{case}: {out}");
                assert_eq!(writes(&r), setter - 1, "{case}");
                let last = *progress(&r, 307).last().unwrap() as usize;
                assert_eq!(last, if setter == 1 { 6 } else { 7 + 2 * setter }, "{case}");
                assert_eq!(r.storage.pending(), setter > 1, "{case}");
                let again = r.request(fan_request(308, Some(0), 3700)).await;
                assert!(
                    setter == 1 || again["result"]["status"] == 2,
                    "{case}: {again}"
                );
                r.origin.stop();
                assert_eq!(r.source.lock().await.drain().await.is_err(), setter > 1);
                if setter > 1 {
                    assert_eq!(writes(&r), setter - 1, "{case}");
                }
            }
        }
    }
}

/// The adapter's class alone is enough, with Windows on battery throughout:
/// a recipe selected for one side never sends a setter on the other, even
/// where both sides save the same fans and hold the same selector.
#[tokio::test]
async fn a_class_change_windows_does_not_see_stops_the_recipe_either_way() {
    for (from, to) in [(ON_BATTERY, FULL), (FULL, ON_BATTERY)] {
        for setter in 1..=4 {
            let case = format!("{from} to {to} before setter {setter}");
            let r = battery_rig(BALANCED, 0).await;
            {
                let mut state = r.port.state.lock().unwrap();
                state.windows_on_battery = Some(Some(true));
                state.actual = from;
                state.change_power = Some((state.power_reads + 1 + setter, to));
            }
            let out = r.request(fan_request(319, Some(1), 3700)).await;
            assert_eq!(out["result"]["status"], 2, "{case}: {out}");
            assert_eq!(writes(&r), setter - 1, "{case}");
            assert_eq!(r.storage.pending(), setter > 1, "{case}");
            r.origin.stop();
            assert_eq!(r.source.lock().await.drain().await.is_err(), setter > 1);
        }
    }
}

/// An unanswered or wrongly answered setter may have been submitted: every
/// family is fenced, nothing is replayed, and a restarted Service finds the
/// same unresolved row.
#[tokio::test]
async fn an_ambiguous_battery_setter_fences_without_replay_across_a_restart() {
    for selector in [BALANCED, BATTERY_BALANCED] {
        for cut in 1..=4 {
            let case = format!("{selector} {cut}");
            let r = battery_rig(selector, 0).await;
            r.port.state.lock().unwrap().corrupt_ack = Some(cut);
            let out = r.request(fan_request(309, Some(1), 3700)).await;
            assert_eq!(out["result"]["status"], 2, "{case}: {out}");
            assert_eq!(writes(&r), cut, "{case}");
            assert_eq!(*progress(&r, 309).last().unwrap() as usize, 8 + 2 * cut);
            assert_eq!(r.set(210, value(3, 1)).await["result"]["status"], 2);
            r.origin.stop();
            assert!(r.source.lock().await.drain().await.is_err(), "{case}");
            assert_eq!(writes(&r), cut, "{case}");
            let restarted = Rig::restarted(r.files.clone());
            assert!(restarted.storage.pending(), "{case}");
            unplugged(&restarted);
            let out = restarted.request(fan_request(311, Some(0), 3700)).await;
            assert_eq!(out["result"]["status"], 2, "{case}: {out}");
            assert_eq!(writes(&restarted), 0, "{case}");
        }
    }
}

/// A battery hand-back whose reply is lost keeps its release row: Stop
/// reports it unconfirmed and a restart does not send it again.
#[tokio::test]
async fn an_ambiguous_battery_hand_back_is_not_replayed() {
    for cut in [5, 6] {
        let r = battery_rig(BATTERY_SAVER, 0).await;
        let out = r.request(fan_request(312, Some(1), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{out}");
        r.port.state.lock().unwrap().corrupt_ack = Some(cut);
        r.origin.stop();
        assert!(r.source.lock().await.drain().await.is_err());
        assert_eq!(writes(&r), cut);
        let last = fan_rows(&r).last().unwrap()["progress"].as_u64().unwrap();
        assert_eq!(last as usize, 40 + 2 * (cut - 5));
        let restarted = Rig::restarted(r.files.clone());
        assert!(restarted.storage.pending(), "{cut}");
        unplugged(&restarted);
        restarted.origin.stop();
        let _ = restarted.source.lock().await.drain().await;
        assert_eq!(writes(&restarted), 0, "{cut}");
    }
}

/// A journal cut after any row, as a crash leaves it: every unsettled row
/// fences the restarted Service, only a proven Automatic row ends the
/// ownership a mode-proven entry took, and the restart writes nothing.
#[tokio::test]
async fn a_restart_after_each_battery_row_fences_what_may_have_been_sent() {
    let r = battery_rig(BATTERY_SAVER, 0).await;
    r.request(fan_request(313, Some(1), 3700)).await;
    r.origin.stop();
    r.stop().await;
    let journal = r.files.read("thermal-mutation.journal").unwrap().unwrap();
    let rows: Vec<&[u8]> = journal.split_inclusive(|b| *b == b'\n').collect();
    assert_eq!(rows.len(), 16);
    for count in 1..=rows.len() {
        let files = MemoryFiles::default();
        let mut bytes = r.files.bytes.lock().unwrap().clone();
        bytes.insert("thermal-mutation.journal".into(), rows[..count].concat());
        *files.bytes.lock().unwrap() = bytes;
        let last: Value = serde_json::from_slice(rows[count - 1]).unwrap();
        let progress = last["progress"].as_u64().unwrap();
        let restarted = Rig::restarted(files);
        assert_eq!(
            restarted.storage.pending(),
            !matches!(progress, 30 | 50),
            "{progress}"
        );
        assert_eq!(
            restarted.storage.outstanding_fan(),
            (30..50).contains(&progress),
            "{progress}"
        );
        assert_eq!(writes(&restarted), 0);
    }
}

/// A client that leaves during the entry's second setter cancels nothing the
/// device may have received: the worker retires, the row stays unresolved
/// and nothing follows it.
#[tokio::test]
async fn a_canceled_battery_entry_retains_ambiguity() {
    let r = battery_rig(BATTERY_SAVER, 0).await;
    let held = Arc::new(AtomicBool::new(false));
    r.port.state.lock().unwrap().held_write = Some((2, held.clone()));
    let request = crate::service_status::StatusRequest::decode(
        &serde_json::to_vec(&fan_request(314, Some(1), 3700)).unwrap(),
    )
    .unwrap();
    let holding = r.port.state.lock().unwrap().holding.clone();
    // Frozen until the port holds the setter, so a loaded host cannot spend
    // the request's deadline on the way there and complete the entry early.
    let mut mutation = r.source.lock().await.mutate(
        USER,
        SID.into(),
        request,
        Instant::now() + Duration::from_secs(6),
    );
    frozen(&r.port, async {
        tokio::select! {
            biased;
            () = holding.notified() => {}
            result = &mut mutation => panic!("held entry completed early: {}", result.is_ok()),
        }
    })
    .await;
    drop(mutation);
    held.store(true, Ordering::Release);
    r.origin.stop();
    assert!(r.drain().await.is_err());
    assert_eq!(writes(&r), 2);
    assert_eq!(*progress(&r, 314).last().unwrap(), 12);
    assert!(r.storage.pending());
}

/// A preset an external source deferred under manual fans is not the battery
/// profile's: with Windows and the adapter agreeing on battery, the return
/// carries a deferred battery preset, and an ordinary one is refused before
/// anything is stored.
#[tokio::test]
async fn a_deferred_preset_returns_on_battery_only_when_battery_admits_it() {
    for (preset, status, pair) in [
        (3, 1, Some(BATTERY_SAVER)),
        (4, 1, Some(BATTERY_BALANCED)),
        (2, 3, None),
    ] {
        let r = handback_rig(BALANCED, FULL, preset).await;
        unplugged(&r);
        let from = sent(&r);
        let out = r.request(fan_request(315, None, 0)).await;
        assert_eq!(out["result"]["status"], status, "{preset}: {out}");
        assert_eq!(
            setters(&r, from),
            pair.map(|selector| state_pair(selector, 0))
                .unwrap_or_default(),
            "{preset}"
        );
        r.origin.stop();
        r.stop().await;
        assert_eq!(r.port.state.lock().unwrap().fans, [0; 2]);
    }
}

/// Answers one Windows sample with `windows`: the `place`th after the
/// `reads`th adapter read from now.
fn sample(r: &Rig, reads: usize, place: usize, windows: Option<bool>) {
    let mut state = r.port.state.lock().unwrap();
    let reads = state.power_reads + reads;
    state.windows_samples.insert((reads, place), windows);
}

/// The admission itself needs Windows on battery beside its battery reading:
/// one sample of AC or of no known power, with battery before and after it,
/// starts no recipe. Nothing is journaled or sent.
#[tokio::test]
async fn an_admission_windows_does_not_confirm_enters_no_battery_fans() {
    for selector in [BALANCED, BATTERY_SAVER] {
        for windows in [Some(false), None] {
            let case = format!("{selector} {windows:?}");
            let r = battery_rig(selector, 0).await;
            sample(&r, 1, 1, windows);
            let out = r.request(fan_request(320, Some(1), 3700)).await;
            assert_eq!(out["result"]["status"], 2, "{case}: {out}");
            assert!(r.port.state.lock().unwrap().windows_samples.is_empty());
            assert_eq!(writes(&r), 0, "{case}");
            assert!(fan_rows(&r).is_empty(), "{case}");
            assert!(!r.storage.pending(), "{case}");
            // The next request, with Windows on battery throughout, enters.
            let out = r.request(fan_request(321, Some(1), 3700)).await;
            assert_eq!(out["result"]["status"], 1, "{case}: {out}");
            r.origin.stop();
            r.stop().await;
        }
    }
}

/// The same for the recipes over manual fans: new targets and the return,
/// with and without a carried preset.
#[tokio::test]
async fn an_admission_windows_does_not_confirm_changes_no_battery_fans() {
    for owned in [true, false] {
        for mode in [0, 1] {
            let case = format!("owned {owned} mode {mode}");
            let r = battery_rig(BATTERY_SAVER, u8::from(!owned)).await;
            if owned {
                let out = r.request(fan_request(322, Some(1), 3700)).await;
                assert_eq!(out["result"]["status"], 1, "{case}: {out}");
            }
            let (written, rows) = (writes(&r), fan_rows(&r).len());
            sample(&r, 1, 1, Some(false));
            let out = r.request(fan_request(323, Some(mode), 4200)).await;
            assert_eq!(out["result"]["status"], 2, "{case}: {out}");
            assert!(r.port.state.lock().unwrap().windows_samples.is_empty());
            assert_eq!(writes(&r), written, "{case}");
            assert_eq!(fan_rows(&r).len(), rows, "{case}");
            assert_eq!(r.storage.outstanding_fan(), owned, "{case}");
            r.origin.stop();
            r.stop().await;
        }
    }
}

/// A battery setter needs Windows on battery, not only an unchanged Windows:
/// the samples before its query and after its reply both read AC, with
/// battery between them, and the recipe stops there. Whichever earlier sample
/// also read AC, no schedule sends the setter.
#[tokio::test]
async fn a_battery_setter_bracketed_by_windows_ac_is_not_sent() {
    for setter in 1..=4 {
        // The sample the setter's adapter read is compared with: alone, AC
        // there stops the recipe after that read. AC at a checkpoint stops it
        // before.
        let mut bracket = 0;
        for place in 1.. {
            let r = battery_rig(BATTERY_SAVER, 0).await;
            sample(&r, setter, place, Some(false));
            let read = r.port.state.lock().unwrap().power_reads + setter + 1;
            let out = r.request(fan_request(324, Some(1), 3700)).await;
            let (taken, reads) = {
                let state = r.port.state.lock().unwrap();
                (state.windows_samples.is_empty(), state.power_reads)
            };
            r.origin.stop();
            let _ = r.source.lock().await.drain().await;
            if !taken {
                break;
            }
            if out["result"]["status"] == 2 && reads == read {
                assert_eq!(bracket, 0, "setter {setter}, sample {place}");
                bracket = place;
            }
        }
        assert!(bracket > 0, "{setter}");
        // Each sample after the read, until the recipe stops before it.
        let mut reply = 1;
        loop {
            let case = format!("setter {setter}, samples {bracket} and {reply}");
            let r = battery_rig(BATTERY_SAVER, 0).await;
            sample(&r, setter, bracket, Some(false));
            sample(&r, setter + 1, reply, Some(false));
            let out = r.request(fan_request(324, Some(1), 3700)).await;
            assert_eq!(out["result"]["status"], 2, "{case}: {out}");
            let taken = r.port.state.lock().unwrap().windows_samples.is_empty();
            r.origin.stop();
            let _ = r.source.lock().await.drain().await;
            assert!(writes(&r) < setter, "{case}");
            if !taken {
                break;
            }
            reply += 1;
        }
        assert!(reply > 1, "{setter}");
    }
}

/// A battery preset is not a fan recipe: admitted on battery, it goes on
/// where both the adapter and Windows turn external before its first setter,
/// as managed admits each battery preset command on its own reading.
#[tokio::test]
async fn a_battery_preset_admitted_on_battery_completes_on_external_power() {
    let r = battery_rig(BATTERY_SAVER, 0).await;
    {
        let mut state = r.port.state.lock().unwrap();
        let admitted = state.power_reads + 1;
        // The adapter is full from the next read on. Windows reads AC from
        // the first checkpoint after the request resolved.
        state.change_power = Some((admitted + 1, FULL));
        for place in RESOLVED..=64 {
            state.windows_samples.insert((admitted, place), Some(false));
        }
    }
    let from = sent(&r);
    let out = r.set(220, value(4, 1)).await;
    assert_eq!(out["result"]["status"], 1, "{out}");
    assert_eq!(setters(&r, from), state_pair(BATTERY_BALANCED, 0));
    r.origin.stop();
    r.stop().await;
}
/// The place of the first Windows sample after a performance request resolved
/// its destination, counted from the adapter read that classified it.
const RESOLVED: usize = 5;

/// An explicit battery preset over manual fans OpenBlade owns there is applied
/// at once, as managed applies it: the owner's return writes the preset's own
/// pair, which returns the fans, in a fan row under the preset's request. The
/// saved manual fans stay saved.
#[tokio::test]
async fn a_preset_over_owned_battery_fans_returns_them_in_its_own_pair() {
    for (mode, rpm) in [(1, 3700), (3, 5400)] {
        for selector in [BALANCED, BATTERY_SAVER, BATTERY_BALANCED] {
            let case = format!("{mode} {selector}");
            let r = battery_rig(selector, 0).await;
            let out = r.request(fan_request(325, Some(mode), rpm)).await;
            assert_eq!(out["result"]["status"], 1, "{case}: {out}");
            let from = sent(&r);
            let out = r.set(221, value(4, 1)).await;
            assert_eq!(out["result"], applied(), "{case}");
            assert_eq!(setters(&r, from), state_pair(BATTERY_BALANCED, 0), "{case}");
            assert_eq!(progress(&r, 221), [0, 10, 11, 12, 13, 50], "{case}");
            let row = fan_rows(&r).last().unwrap().clone();
            assert_eq!(
                (&row["fan"]["source"], &row["fan"]["selector"]),
                (&json!(1), &json!(6)),
                "{case}"
            );
            assert!(!r.storage.outstanding_fan(), "{case}");
            let saved = r.files.document("manual-overrides.json");
            assert_eq!(saved["overrides"]["performance"], 4, "{case}");
            assert_eq!(saved["overrides"]["fans"], mode, "{case}");
            let status = r.get().await["status"].clone();
            assert_eq!(status["confirmedState"]["performance"], 4, "{case}");
            assert_eq!(status["confirmedState"]["fans"], 0, "{case}");
            assert_eq!(status["desiredState"]["fans"]["value"], mode, "{case}");
            r.origin.stop();
            r.stop().await;
            assert_eq!(setters(&r, from).len(), 2, "{case}");
        }
    }
}
fn applied() -> Value {
    json!({"status":1,"message":"Bounded thermal preset confirmed by independent paired readback. GPU clock handling remains unavailable."})
}

/// Fans entered under Performance on external power leave it the same way: a
/// clear of the preset writes the battery profile's own, without Balanced
/// first.
#[tokio::test]
async fn a_cleared_preset_over_performance_fans_applies_the_battery_profile_preset() {
    let r = fan_rig(PERFORMANCE, 0);
    r.get().await;
    let out = r.request(fan_request(332, Some(1), 3700)).await;
    assert_eq!(out["result"]["status"], 1, "{out}");
    unplugged(&r);
    let from = sent(&r);
    let out = r.set(227, Value::Null).await;
    assert_eq!(out["result"], applied());
    assert_eq!(setters(&r, from), state_pair(BATTERY_SAVER, 0));
    assert_eq!(progress(&r, 227), [0, 10, 11, 12, 13, 50]);
    r.origin.stop();
    r.stop().await;
    assert_eq!(writes(&r), 6);
}

/// Another controller returned the owned fans to Automatic. A preset closes
/// the open record too: with its own pair, or without a setter where firmware
/// already reports it.
#[tokio::test]
async fn a_preset_over_owned_fans_already_back_on_automatic_closes_the_open_record() {
    for (preset, pair) in [(3, None), (4, Some(BATTERY_BALANCED))] {
        let r = battery_rig(BATTERY_SAVER, 0).await;
        let out = r.request(fan_request(331, Some(1), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{out}");
        r.port.state.lock().unwrap().fans = [0; 2];
        let from = sent(&r);
        let out = r.set(226, value(preset, 1)).await;
        assert_eq!(out["result"], applied(), "{preset}");
        assert_eq!(
            setters(&r, from),
            pair.map(|selector| state_pair(selector, 0))
                .unwrap_or_default(),
            "{preset}"
        );
        let last = fan_rows(&r).last().unwrap()["progress"].clone();
        assert_eq!(last, if pair.is_some() { 50 } else { 51 }, "{preset}");
        assert!(!r.storage.outstanding_fan(), "{preset}");
        r.origin.stop();
        r.stop().await;
        assert_eq!(setters(&r, from).len(), if pair.is_some() { 2 } else { 0 });
    }
}

/// Stop after such a preset has no fans to hand back, and a restart writes
/// nothing and still holds both saved choices.
#[tokio::test]
async fn a_preset_that_returned_owned_fans_keeps_both_choices_across_a_restart() {
    let r = battery_rig(BATTERY_SAVER, 0).await;
    r.request(fan_request(327, Some(1), 3700)).await;
    let out = r.set(222, value(4, 1)).await;
    assert_eq!(out["result"]["status"], 1, "{out}");
    let written = writes(&r);
    r.origin.stop();
    r.stop().await;
    assert_eq!(writes(&r), written);
    let restarted = Rig::restarted(r.files.clone());
    unplugged(&restarted);
    restarted.get().await;
    assert_eq!(writes(&restarted), 0);
    assert!(!restarted.storage.outstanding_fan());
    let saved = restarted.files.document("manual-overrides.json");
    assert_eq!(saved["overrides"]["performance"], 4);
    assert_eq!(saved["overrides"]["fans"], 1);
    restarted.origin.stop();
    restarted.stop().await;
}

/// The return that carries the preset is fenced like any other: a lost reply
/// or a readback of another state leaves its row open, the next preset and
/// fan requests are refused, and neither Stop nor a restart sends anything.
#[tokio::test]
async fn an_ambiguous_preset_over_owned_fans_is_not_replayed() {
    for (cut, mismatch, row) in [(5, false, 10), (6, false, 12), (6, true, 13)] {
        let case = format!("{cut} {mismatch}");
        let r = battery_rig(BATTERY_SAVER, 0).await;
        r.request(fan_request(328, Some(1), 3700)).await;
        {
            let mut state = r.port.state.lock().unwrap();
            if mismatch {
                state.mismatch_after = Some(cut);
            } else {
                state.corrupt_ack = Some(cut);
            }
        }
        let out = r.set(224, value(4, 1)).await;
        assert_eq!(out["result"]["status"], 2, "{case}: {out}");
        assert_eq!(*progress(&r, 224).last().unwrap(), row, "{case}");
        assert!(r.storage.pending(), "{case}");
        let saved = r.files.document("manual-overrides.json");
        assert_eq!(saved["overrides"]["performance"], 4, "{case}");
        let out = r.set(225, value(3, 1)).await;
        assert_eq!(out["result"]["status"], 2, "{case}: {out}");
        let out = r.request(fan_request(329, Some(0), 3700)).await;
        assert_eq!(out["result"]["status"], 2, "{case}: {out}");
        r.origin.stop();
        assert!(r.source.lock().await.drain().await.is_err(), "{case}");
        assert_eq!(writes(&r), cut, "{case}");
        let restarted = Rig::restarted(r.files.clone());
        assert!(restarted.storage.pending(), "{case}");
        unplugged(&restarted);
        let out = restarted.set(228, value(4, 1)).await;
        assert_eq!(out["result"]["status"], 2, "{case}: {out}");
        assert_eq!(writes(&restarted), 0, "{case}");
    }
}

/// A request whose time runs out before its fan return is admitted keeps the
/// stored preset and the owned fans, and says that the fans stayed: it
/// carried no fan intent to accept.
#[tokio::test]
async fn a_preset_without_time_for_the_return_of_owned_fans_says_so() {
    let r = battery_rig(BATTERY_SAVER, 0).await;
    let out = r.request(fan_request(330, Some(1), 3700)).await;
    assert_eq!(out["result"]["status"], 1, "{out}");
    let before = writes(&r);
    let request = json!({"operation":"setPerformanceOverride","version":94,"requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000229","value":value(4,1)});
    let request =
        crate::service_status::StatusRequest::decode(&serde_json::to_vec(&request).unwrap())
            .unwrap();
    let (result, _) = frozen(&r.port, async {
        let deadline = Instant::now() + Duration::from_millis(100);
        let mutation = r
            .source
            .lock()
            .await
            .mutate(USER, SID.into(), request, deadline);
        mutation.await.unwrap()
    })
    .await;
    assert_eq!(
        (result.status, result.message.as_str()),
        (
            2,
            "Performance override intent was stored. Hardware result: The fans were not returned to Automatic, because fresh admission did not complete; no fan setter was submitted."
        )
    );
    assert_eq!(writes(&r), before);
    assert!(progress(&r, 229).is_empty());
    assert!(!r.storage.pending() && r.storage.outstanding_fan());
    r.origin.stop();
    r.stop().await;
}

/// The laptop is plugged in while such a preset runs: at the fan return's own
/// admission or before its first setter nothing is sent and OpenBlade still
/// owns the fans; after its first setter the row stays open.
#[tokio::test]
async fn a_plug_in_stops_a_preset_over_owned_battery_fans() {
    // The adapter reads of the preset's step, the return's step and each setter.
    for (read, sends, journaled, reason) in [
        (
            2,
            0,
            &[][..],
            "The independently observed power source changed or no longer admits this destination.",
        ),
        (3, 0, &[0, 6][..], "No applied target is claimed."),
        (4, 1, &[0, 10, 11][..], ""),
    ] {
        let r = battery_rig(BATTERY_SAVER, 0).await;
        r.request(fan_request(333, Some(1), 3700)).await;
        let from = sent(&r);
        {
            let mut state = r.port.state.lock().unwrap();
            state.change_power = Some((state.power_reads + read, FULL));
        }
        let out = r.set(229, value(4, 1)).await;
        assert_eq!(out["result"]["status"], 2, "{read}: {out}");
        let message = out["result"]["message"].as_str().unwrap();
        assert!(message.contains(reason), "{read}: {message}");
        if sends == 0 {
            assert!(
                message.starts_with("Performance override intent was stored. Hardware result: "),
                "{read}: {message}"
            );
        }
        assert_eq!(setters(&r, from).len(), sends, "{read}");
        assert_eq!(progress(&r, 229), journaled, "{read}");
        assert_eq!(r.storage.pending(), sends > 0, "{read}");
        assert!(r.storage.pending() || r.storage.outstanding_fan(), "{read}");
        let saved = r.files.document("manual-overrides.json");
        assert_eq!(saved["overrides"]["performance"], 4, "{read}");
        r.origin.stop();
        assert_eq!(r.source.lock().await.drain().await.is_err(), sends > 0);
        // Stop hands the fans back under the owner's selector only where
        // nothing is unresolved.
        assert_eq!(setters(&r, from).len(), if sends > 0 { 1 } else { 2 });
    }
}

/// The profile's battery preset changes on disk after a clear resolved it and
/// before the return's first setter: nothing is sent.
#[tokio::test]
async fn a_preset_changed_during_the_return_of_owned_fans_sends_nothing() {
    let r = battery_rig(BATTERY_SAVER, 0).await;
    r.request(fan_request(335, Some(1), 3700)).await;
    let from = sent(&r);
    {
        let files = r.files.clone();
        let mut state = r.port.state.lock().unwrap();
        let target = state.power_reads + 3;
        state.on_power = Some(Arc::new(move |read| {
            if read == target {
                let mut document = files.document("profiles.json");
                document["profiles"]["battery"]["performance"] = json!(4);
                files.put("profiles.json", document);
                files.commit_configuration();
            }
        }));
    }
    let out = r.set(231, Value::Null).await;
    r.port.state.lock().unwrap().on_power = None;
    assert_eq!(out["result"]["status"], 2, "{out}");
    assert_eq!(progress(&r, 231).first(), Some(&0));
    assert_eq!(setters(&r, from), []);
    r.origin.stop();
    let _ = r.source.lock().await.drain().await;
}

/// Another writer damages the saved configuration after such a preset is
/// stored and before the return resolves it. Both replies fit a return that
/// was never accepted, and the refusal is the one given: it is what the user
/// can act on, and time or a retry would not start the return.
#[tokio::test]
async fn a_return_refused_by_the_store_names_the_store_and_not_the_return() {
    let r = battery_rig(BATTERY_SAVER, 0).await;
    r.request(fan_request(339, Some(1), 3700)).await;
    let from = sent(&r);
    {
        let files = r.files.clone();
        let mut state = r.port.state.lock().unwrap();
        let target = state.power_reads + 2;
        state.on_power = Some(Arc::new(move |read| {
            if read == target {
                files.put(
                    "battery-configuration.commit.json.recovery-required",
                    json!({}),
                );
            }
        }));
    }
    let out = r.set(235, value(4, 1)).await;
    r.port.state.lock().unwrap().on_power = None;
    assert_eq!(out["result"]["status"], 2, "{out}");
    let refused = "OpenBlade preserved an unsupported or invalid configuration. Thermal settings are read-only until the service restarts with a valid configuration.";
    assert_eq!(
        out["result"]["message"],
        format!("Performance override intent was stored. Hardware result: {refused}")
    );
    assert!(progress(&r, 235).is_empty());
    assert_eq!(setters(&r, from), []);
    assert!(!r.storage.pending() && r.storage.outstanding_fan());
    // The reply's own status already names the refusal and shows defaults.
    let status = r.get().await;
    let message = status["status"]["message"].as_str().unwrap();
    assert!(message.starts_with(refused), "{message}");
    r.origin.stop();
    let _ = r.source.lock().await.drain().await;
}

/// No profiles are saved and the temporary Fixed override has ended, so no
/// saved fans remain. A reconciliation has no plan for that and refuses it,
/// but the return enters no saved fans, so the preset is applied.
#[tokio::test]
async fn a_preset_returns_owned_fans_with_no_fans_saved() {
    let r = fan_rig_files(BATTERY_SAVER, 0, MemoryFiles::default());
    unplugged(&r);
    r.get().await;
    let mut request = fan_request(337, Some(1), 3700);
    request["value"]["lifetime"] = json!(0);
    let out = r.request(request).await;
    assert_eq!(out["result"]["status"], 1, "{out}");
    // A read at another source ends the override.
    assert_eq!(r.storage.desired_fan(2, None).unwrap(), None);
    assert!(r.storage.outstanding_fan());
    let from = sent(&r);
    let out = r.set(233, value(4, 1)).await;
    assert_eq!(out["result"]["status"], 1, "{out}");
    assert_eq!(setters(&r, from), state_pair(BATTERY_BALANCED, 0));
    assert!(!r.storage.outstanding_fan());
    r.origin.stop();
    r.stop().await;
}

/// Firmware shows HyperBoost over fans OpenBlade still owns: no fan return is
/// admitted there, so the preset is stored and the reply names the open
/// record.
#[tokio::test]
async fn a_preset_over_owned_fans_under_hyperboost_writes_nothing() {
    let r = battery_rig(BATTERY_SAVER, 0).await;
    r.request(fan_request(336, Some(1), 3700)).await;
    {
        let mut state = r.port.state.lock().unwrap();
        state.selectors = [7; 2];
        state.fans = [0; 2];
    }
    let from = sent(&r);
    let out = r.set(232, value(4, 1)).await;
    assert_eq!(
        out["result"],
        json!({"status":2,"message":"Performance override intent was stored. Hardware result: OpenBlade still owns a fan change that has not been handed back to firmware Automatic; no thermal setter was submitted."})
    );
    assert_eq!(setters(&r, from), []);
    assert!(r.storage.outstanding_fan());
    r.origin.stop();
    let _ = r.source.lock().await.drain().await;
}

/// Fans an earlier Service process left owned are not this one's to return:
/// the preset is stored and the reply names the ownership.
#[tokio::test]
async fn a_preset_over_fans_an_earlier_service_owned_writes_nothing() {
    let r = battery_rig(BATTERY_SAVER, 0).await;
    r.request(fan_request(334, Some(1), 3700)).await;
    let restarted = Rig::restarted(r.files.clone());
    {
        let mut state = restarted.port.state.lock().unwrap();
        state.selectors = [BATTERY_SAVER; 2];
        state.fans = [1; 2];
    }
    unplugged(&restarted);
    let out = restarted.set(230, value(4, 1)).await;
    assert_eq!(
        out["result"],
        json!({"status":2,"message":"Performance override intent was stored. Hardware result: Fan ownership belongs to an earlier or invalid continuity; read-only reconciliation is required."})
    );
    assert_eq!(writes(&restarted), 0);
    assert!(restarted.storage.outstanding_fan());
    for rig in [restarted, r] {
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
    }
}
