//! Manual fans under Silent (selector 5), which run Performance's recipes
//! (`fan_recipe::Plan::select`): an entry reads the state pair back before it
//! writes the targets, an entry and a return hold their power class, and new
//! targets over manual fans hold none. The setters are checked against the
//! recorded managed ones (`fan-recipe-vectors.json`) in openblade-domain;
//! these tests pin the admission around them, the journal and what Stop does.
//! Battery cases are beside Performance's in `fan_battery`.
use super::fan_battery::{FULL, SILENT, progress, sent, setters, state_pair, target_pair, writes};
use super::*;

/// The Balanced and Performance selectors, for another controller's changes.
const BALANCED: u8 = 0;
const PERFORMANCE: u8 = 2;
/// The limited adapter, and a reading the reviewed table does not classify.
const LIMITED: u8 = 10;
const UNCLASSIFIED: u8 = 0x10;
/// Each external 07/8C reading with the source its rows record.
const EXTERNAL: [(u8, i32); 3] = [(FULL, 0), (LIMITED, 2), (UNCLASSIFIED, 3)];
/// `PerformancePreset` on the wire.
const SILENT_PRESET: i32 = 0;
const PERFORMANCE_PRESET: i32 = 2;

/// A rig on `actual` whose AC profiles save Silent, with firmware under it.
async fn silent_rig(actual: u8, manual: u8) -> Rig {
    let r = fan_rig_with(SILENT, manual, SILENT_PRESET);
    r.port.state.lock().unwrap().actual = actual;
    r.get().await;
    r
}
/// `silent_rig` with Fixed fans this Service entered as request 400.
async fn entered(actual: u8) -> Rig {
    let r = silent_rig(actual, 0).await;
    let out = r.request(fan_request(400, Some(1), 3700)).await;
    assert_eq!(out["result"]["status"], 1, "{actual}: {out}");
    r
}
fn device(r: &Rig) -> ([u8; 2], [u8; 2]) {
    let state = r.port.state.lock().unwrap();
    (state.selectors, state.fans)
}
/// The thermal commands sent from `from` on, readbacks included.
fn thermal(r: &Rig, from: usize) -> Vec<u8> {
    r.port.state.lock().unwrap().sent[from..]
        .iter()
        .filter(|(class, _, _, _)| *class == 13)
        .map(|(_, command, _, _)| *command)
        .collect()
}

/// Fixed and Maximum enter under Silent on every external class with the
/// state pair, its readback and the target pair; new targets write the target
/// pair alone; and Automatic returns under Silent.
#[tokio::test]
async fn manual_fans_start_retarget_and_return_under_silent_on_external_power() {
    for (actual, source) in EXTERNAL {
        for (mode, rpm) in [(1, 3700), (3, 5400)] {
            let case = format!("{actual} {mode}");
            let r = silent_rig(actual, 0).await;
            let from = sent(&r);
            let out = r.request(fan_request(401, Some(mode), 3700)).await;
            assert_eq!(out["result"]["status"], 1, "{case}: {out}");
            assert_eq!(
                setters(&r, from),
                [state_pair(SILENT, 1), target_pair(rpm)].concat()
            );
            // The baseline, then a readback between the two pairs and after
            // them.
            assert_eq!(
                thermal(&r, from),
                [0x82, 0x82, 2, 2, 0x82, 0x82, 1, 1, 0x82, 0x82],
                "{case}"
            );
            assert_eq!(progress(&r, 401), [0, 10, 11, 12, 13, 14, 15, 16, 17, 30]);
            let from = sent(&r);
            let out = r.request(fan_request(402, Some(1), 2000)).await;
            assert_eq!(out["result"]["status"], 1, "{case}: {out}");
            assert_eq!(setters(&r, from), target_pair(2000));
            let from = sent(&r);
            let out = r.request(fan_request(403, Some(0), 3700)).await;
            assert_eq!(out["result"]["status"], 1, "{case}: {out}");
            assert_eq!(setters(&r, from), state_pair(SILENT, 0));
            assert_eq!(device(&r), ([SILENT; 2], [0; 2]));
            assert!(
                fan_rows(&r)
                    .iter()
                    .all(|row| row["fan"]["source"] == source && row["fan"]["selector"] == SILENT),
                "{case}"
            );
            assert_eq!(fan_rows(&r).last().unwrap()["progress"], 50);
            assert!(!r.storage.outstanding_fan());
            let written = writes(&r);
            r.origin.stop();
            r.stop().await;
            assert_eq!(writes(&r), written);
        }
    }
}

/// Stop hands owned fans back under Silent on every external class.
#[tokio::test]
async fn stop_hands_silent_fans_back_on_every_external_class() {
    for (actual, _) in EXTERNAL {
        let r = entered(actual).await;
        let from = sent(&r);
        r.origin.stop();
        r.stop().await;
        assert_eq!(setters(&r, from), state_pair(SILENT, 0), "{actual}");
        assert_eq!(fan_rows(&r).last().unwrap()["progress"], 50);
        assert!(!r.storage.outstanding_fan());
    }
}

/// Automatic over manual fans no saved intent explains keeps Silent: no
/// preset is carried, so the fans' own pair is written.
#[tokio::test]
async fn an_automatic_request_over_foreign_silent_fans_keeps_the_selector() {
    for (actual, _) in EXTERNAL {
        let r = silent_rig(actual, 1).await;
        let from = sent(&r);
        let out = r.request(fan_request(404, Some(0), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{actual}: {out}");
        assert_eq!(setters(&r, from), state_pair(SILENT, 0));
        r.origin.stop();
        r.stop().await;
        assert_eq!(writes(&r), 2);
    }
}

/// A return reads its saved destination even where firmware already left
/// manual mode under Silent, as it does under Performance: a different saved
/// preset is applied in its own pair and the same one writes nothing.
#[tokio::test]
async fn automatic_fans_under_silent_take_the_saved_preset() {
    for saved in [SILENT_PRESET, PERFORMANCE_PRESET] {
        let r = entered(FULL).await;
        if saved != SILENT_PRESET {
            let out = r.set(231, value(saved, 1)).await;
            assert_eq!(out["result"]["message"], DEFERRED);
        }
        // Firmware returned the fans itself.
        r.port.state.lock().unwrap().fans = [0; 2];
        let from = sent(&r);
        let out = r.request(fan_request(405, Some(0), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{saved}: {out}");
        let selector = if saved == SILENT_PRESET {
            assert!(setters(&r, from).is_empty());
            assert_eq!(*progress(&r, 400).last().unwrap(), 51);
            SILENT
        } else {
            assert_eq!(setters(&r, from), state_pair(PERFORMANCE, 0));
            assert_eq!(*progress(&r, 405).last().unwrap(), 50);
            PERFORMANCE
        };
        assert_eq!(device(&r), ([selector; 2], [0; 2]));
        assert!(!r.storage.outstanding_fan());
        r.origin.stop();
        r.stop().await;
    }
}

/// Firmware that already shows Automatic fans settles a Silent owner without
/// a setter, under its own selector or another, and the reply names it.
#[tokio::test]
async fn an_automatic_reading_releases_a_silent_owner_without_a_setter() {
    for (observed, explicit) in [(SILENT, false), (BALANCED, false), (BALANCED, true)] {
        let r = entered(FULL).await;
        if explicit {
            assert_eq!(r.set(231, value(1, 1)).await["result"]["message"], DEFERRED);
        }
        {
            let mut state = r.port.state.lock().unwrap();
            (state.selectors, state.fans) = ([observed; 2], [0; 2]);
        }
        if explicit {
            let out = r.request(fan_request(406, Some(0), 3700)).await;
            assert_eq!(out["result"]["status"], 1, "{out}");
            let message = out["result"]["message"].as_str().unwrap();
            assert!(
                message.contains("OpenBlade's earlier fan change under Silent was released without a fan setter: firmware already reports Automatic fans under Balanced."),
                "{message}"
            );
        }
        r.origin.stop();
        r.stop().await;
        assert_eq!(writes(&r), 4, "{observed}");
        assert_eq!(*progress(&r, 400).last().unwrap(), 51);
        assert_eq!(device(&r), ([observed; 2], [0; 2]));
    }
}

/// Manual fans under a selector the owner did not record are another
/// controller's: Stop writes nothing over them and keeps the evidence, for a
/// Silent owner moved away and for another owner moved to Silent.
#[tokio::test]
async fn stop_keeps_the_evidence_of_an_owner_moved_from_or_to_silent() {
    for (owner, observed) in [
        (SILENT, PERFORMANCE),
        (SILENT, BALANCED),
        (PERFORMANCE, SILENT),
        (BALANCED, SILENT),
    ] {
        let r = fan_rig(owner, 0);
        r.get().await;
        let out = r.request(fan_request(407, Some(1), 3700)).await;
        assert_eq!(out["result"]["status"], 1, "{out}");
        r.port.state.lock().unwrap().selectors = [observed; 2];
        r.origin.stop();
        assert!(r.source.lock().await.drain().await.is_err());
        assert_eq!(writes(&r), 4, "{owner} {observed}");
        assert_eq!(fan_rows(&r).last().unwrap()["progress"], 30);
        assert!(r.storage.outstanding_fan());
    }
}

/// The readback between the pairs must show manual fans under Silent before
/// any target is written, and the final one must show them again. Another
/// state stops the recipe with its row unresolved.
#[tokio::test]
async fn a_readback_other_than_silent_manual_stops_the_entry() {
    for (selector, manual) in [
        (SILENT, 0),
        (PERFORMANCE, 1),
        (BALANCED, 1),
        (6, 1),
        (PERFORMANCE, 0),
    ] {
        for (at, last) in [(2, 13), (4, 17)] {
            let case = format!("{selector} {manual} after {at}");
            let r = silent_rig(FULL, 0).await;
            r.port.state.lock().unwrap().reads_after = Some((at, selector, manual));
            let out = r.request(fan_request(408, Some(1), 3700)).await;
            assert_eq!(out["result"]["status"], 2, "{case}: {out}");
            assert_eq!(writes(&r), at, "{case}");
            assert_eq!(*progress(&r, 408).last().unwrap(), last, "{case}");
            assert!(r.storage.pending(), "{case}");
            r.origin.stop();
            assert!(r.source.lock().await.drain().await.is_err());
            assert_eq!(writes(&r), at, "{case}");
        }
    }
}

/// A return must read back Automatic fans under Silent: another state leaves
/// its row unresolved, and Stop writes nothing after it.
#[tokio::test]
async fn a_readback_other_than_silent_automatic_leaves_the_return_unresolved() {
    for (selector, manual) in [(PERFORMANCE, 0), (BALANCED, 0), (SILENT, 1)] {
        let r = silent_rig(FULL, 1).await;
        r.port.state.lock().unwrap().reads_after = Some((2, selector, manual));
        let out = r.request(fan_request(414, Some(0), 3700)).await;
        assert_eq!(out["result"]["status"], 2, "{selector} {manual}: {out}");
        assert_eq!(*progress(&r, 414).last().unwrap(), 13);
        assert!(r.storage.pending(), "{selector} {manual}");
        r.origin.stop();
        assert!(r.source.lock().await.drain().await.is_err());
        assert_eq!(writes(&r), 2, "{selector} {manual}");
    }
}

/// Managed pins the class an entry and a return under Silent started on
/// (`EnsureThermalWritePowerAsync`): any other class before a setter stops
/// the recipe there, with nothing replayed.
#[tokio::test]
async fn an_entry_or_a_return_under_silent_holds_its_power_class() {
    for (start, now) in [
        (FULL, LIMITED),
        (LIMITED, FULL),
        (FULL, UNCLASSIFIED),
        (UNCLASSIFIED, FULL),
        (LIMITED, 0),
    ] {
        for (manual, mode, count) in [(0, 1, 4), (1, 0, 2)] {
            for setter in 1..=count {
                let case = format!("{start} to {now}, mode {mode}, before setter {setter}");
                let r = silent_rig(start, manual).await;
                {
                    let mut state = r.port.state.lock().unwrap();
                    // One read resolves the class, then one precedes each setter.
                    state.change_power = Some((state.power_reads + 1 + setter, now));
                }
                let out = r.request(fan_request(409, Some(mode), 3700)).await;
                assert_eq!(out["result"]["status"], 2, "{case}: {out}");
                assert_eq!(writes(&r), setter - 1, "{case}");
                let last = *progress(&r, 409).last().unwrap() as usize;
                assert_eq!(last, if setter == 1 { 6 } else { 7 + 2 * setter }, "{case}");
                assert_eq!(r.storage.pending(), setter > 1, "{case}");
                r.origin.stop();
                assert_eq!(r.source.lock().await.drain().await.is_err(), setter > 1);
                if setter > 1 {
                    assert_eq!(writes(&r), setter - 1, "{case}");
                }
            }
        }
    }
}

/// New targets over manual fans hold no class among the external ones, and
/// still never cross to battery.
#[tokio::test]
async fn silent_targets_continue_across_external_classes_only() {
    for (now, completes) in [(LIMITED, true), (UNCLASSIFIED, true), (0, false)] {
        for setter in 1..=2 {
            let r = entered(FULL).await;
            {
                let mut state = r.port.state.lock().unwrap();
                state.change_power = Some((state.power_reads + 1 + setter, now));
            }
            let from = sent(&r);
            let out = r.request(fan_request(410, Some(1), 4200)).await;
            let case = format!("{now} before setter {setter}: {out}");
            if completes {
                assert_eq!(out["result"]["status"], 1, "{case}");
                assert_eq!(setters(&r, from), target_pair(4200), "{case}");
            } else {
                assert_eq!(out["result"]["status"], 2, "{case}");
                assert_eq!(setters(&r, from), target_pair(4200)[..setter - 1], "{case}");
            }
            r.origin.stop();
            let _ = r.source.lock().await.drain().await;
        }
    }
}

/// Unclassified power is external only while Windows confirms AC: lost
/// presence stops the entry and the return before the next setter.
#[tokio::test]
async fn silent_fans_on_unclassified_power_need_windows_ac() {
    for (manual, mode) in [(0, 1), (1, 0)] {
        for windows in [Some(true), None] {
            let r = silent_rig(UNCLASSIFIED, manual).await;
            {
                let mut state = r.port.state.lock().unwrap();
                state.windows_on_battery = Some(Some(false));
                state.change_windows = Some((state.power_reads + 3, windows));
            }
            let out = r.request(fan_request(411, Some(mode), 3700)).await;
            assert_eq!(out["result"]["status"], 2, "{mode} {windows:?}: {out}");
            assert_eq!(writes(&r), 1);
            assert_eq!(*progress(&r, 411).last().unwrap(), 11);
            r.origin.stop();
            assert!(r.source.lock().await.drain().await.is_err());
            assert_eq!(writes(&r), 1);
        }
    }
}

/// An unanswered or wrongly answered setter may have been submitted, in an
/// entry, new targets or a return: every family is fenced, nothing is
/// replayed, and a restarted Service finds the same unresolved row.
#[tokio::test]
async fn an_ambiguous_silent_setter_fences_without_replay_across_a_restart() {
    for (owned, mode, count) in [(false, 1, 4), (true, 1, 2), (true, 0, 2)] {
        for cut in 1..=count {
            let case = format!("owned {owned}, mode {mode}, setter {cut}");
            let r = if owned {
                entered(FULL).await
            } else {
                silent_rig(FULL, 0).await
            };
            let before = writes(&r);
            r.port.state.lock().unwrap().corrupt_ack = Some(before + cut);
            let out = r.request(fan_request(412, Some(mode), 4200)).await;
            assert_eq!(out["result"]["status"], 2, "{case}: {out}");
            assert_eq!(writes(&r), before + cut, "{case}");
            assert_eq!(*progress(&r, 412).last().unwrap() as usize, 8 + 2 * cut);
            assert_eq!(r.set(210, value(1, 1)).await["result"]["status"], 2);
            r.origin.stop();
            assert!(r.source.lock().await.drain().await.is_err(), "{case}");
            assert_eq!(writes(&r), before + cut, "{case}");
            let restarted = Rig::restarted(r.files.clone());
            assert!(restarted.storage.pending(), "{case}");
            let out = restarted.request(fan_request(413, Some(0), 3700)).await;
            assert_eq!(out["result"]["status"], 2, "{case}: {out}");
            assert_eq!(writes(&restarted), 0, "{case}");
        }
    }
}

/// A hand-back at Stop whose reply is lost keeps its release row, and a
/// restart does not send it again.
#[tokio::test]
async fn an_ambiguous_silent_hand_back_is_not_replayed() {
    for cut in [5, 6] {
        let r = entered(FULL).await;
        r.port.state.lock().unwrap().corrupt_ack = Some(cut);
        r.origin.stop();
        // Frozen: a loaded host cannot spend the drain's deadline before the
        // hand-back reaches its lost reply.
        let drained = frozen(&r.port, async { r.source.lock().await.drain().await }).await;
        assert!(drained.is_err());
        assert_eq!(writes(&r), cut);
        let last = fan_rows(&r).last().unwrap()["progress"].as_u64().unwrap();
        assert_eq!(last as usize, 40 + 2 * (cut - 5));
        let restarted = Rig::restarted(r.files.clone());
        assert!(restarted.storage.pending(), "{cut}");
        restarted.origin.stop();
        let _ = frozen(&restarted.port, async {
            restarted.source.lock().await.drain().await
        })
        .await;
        assert_eq!(writes(&restarted), 0, "{cut}");
    }
}

/// A journal cut after any row, as a crash leaves it: every unsettled row
/// fences the restarted Service, the ownership a mode-proven entry took lasts
/// until a proven Automatic row, and the restart writes nothing. One journal
/// ends with Stop's hand-back, the other with new targets and an explicit
/// return.
#[tokio::test]
async fn a_restart_after_each_silent_row_fences_what_may_have_been_sent() {
    for (changes, length) in [(&[][..], 16), (&[(1, 4200), (0, 3700)][..], 22)] {
        let r = entered(FULL).await;
        for (n, (mode, rpm)) in (415..).zip(changes) {
            let out = r.request(fan_request(n, Some(*mode), *rpm)).await;
            assert_eq!(out["result"]["status"], 1, "{mode}: {out}");
        }
        r.origin.stop();
        r.stop().await;
        let journal = r.files.read("thermal-mutation.journal").unwrap().unwrap();
        let rows: Vec<&[u8]> = journal.split_inclusive(|b| *b == b'\n').collect();
        assert_eq!(rows.len(), length);
        let mut owned = false;
        for count in 1..=rows.len() {
            let files = MemoryFiles::default();
            let mut bytes = r.files.bytes.lock().unwrap().clone();
            bytes.insert("thermal-mutation.journal".into(), rows[..count].concat());
            *files.bytes.lock().unwrap() = bytes;
            let last: Value = serde_json::from_slice(rows[count - 1]).unwrap();
            let progress = last["progress"].as_u64().unwrap();
            let case = format!("row {count} of {length}, {progress}");
            owned = progress == 30 || owned && progress != 50;
            let restarted = Rig::restarted(files);
            let pending = !matches!(progress, 30 | 50);
            assert_eq!(restarted.storage.pending(), pending, "{case}");
            assert_eq!(restarted.storage.outstanding_fan(), owned, "{case}");
            if pending {
                let out = restarted.request(fan_request(417, Some(0), 3700)).await;
                assert_eq!(out["result"]["status"], 2, "{case}: {out}");
            }
            assert_eq!(writes(&restarted), 0, "{case}");
        }
    }
}

/// A saved GPU clock effect has no native pair, so an explicit return leaves
/// the fans under Silent and the reply says the saved preset was not applied.
#[tokio::test]
async fn a_return_beside_a_saved_gpu_clock_effect_keeps_silent() {
    let r = entered(FULL).await;
    let mut desired = value(PERFORMANCE_PRESET, 1);
    desired["gpuClockTuning"] =
        json!({"enabled":true,"offsets":{"coreMegahertz":10,"memoryMegahertz":20}});
    assert_eq!(r.set(231, desired).await["result"]["status"], 2);
    let from = sent(&r);
    let out = r.request(fan_request(418, None, 0)).await;
    assert_eq!(out["result"]["status"], 1, "{out}");
    assert_eq!(setters(&r, from), state_pair(SILENT, 0));
    assert!(
        out["result"]["message"].as_str().unwrap().ends_with(
            " The saved performance intent was not applied: GPU clock handling is incomplete."
        ),
        "{out}"
    );
    assert_eq!(*progress(&r, 418).last().unwrap(), 50);
    assert!(!r.storage.outstanding_fan());
    r.origin.stop();
    r.stop().await;
}
