//! What the Tray receives while nothing blocks writes and for each block, as
//! recorded status events for its own test
//! (`NativeWriteBlockFrames_TurnTheControlsOnAndOff`). The rows the installed
//! source reaches here are its own publications; a block another test drives
//! through its owner is set on the healthy one.
use super::gpu_clock_tuning::{doubted_submission, rig_at};
use super::late_refresh::{observed, stall, windows};
use super::*;
use crate::installed::readiness::gpu_clock_offsets::fake::Fake;
use crate::service_status::{Snapshot, WriteBlocks};

const FRAMES: &str = "write-block-native-frames.json";
const REGENERATE: &str = "OPENBLADE_REGENERATE_NATIVE_WRITE_BLOCK_FRAMES";

/// What a subscriber of the controlling session, or of another one, is sent
/// after a status refresh.
async fn refreshed(rig: &Rig, active: bool) -> Snapshot {
    assert_eq!(rig.get().await["success"], true);
    let source = rig.source.lock().await;
    let publication = source.publications().unwrap().borrow().clone();
    if active {
        publication.active.clone()
    } else {
        publication.inactive.project_private(None)
    }
}

/// The blocks that a change or its worker leaves, and the third reading in a
/// row that the laptop leaves unanswered.
async fn left_behind() -> Vec<(&'static str, bool, Snapshot)> {
    let read = async || {
        let rig = Rig::new(MemoryFiles::default());
        fresh_observe(&rig).await;
        rig
    };
    let mut rows = Vec::new();
    let rig = read().await;
    rig.port.state.lock().unwrap().fail_write = Some(1);
    assert_eq!(rig.set(1, value(1, 1)).await["result"]["status"], 2);
    let status = refreshed(&rig, true).await;
    rows.push(("a change that was not confirmed", false, status));

    let rig = read().await;
    let release = write_doubts::cut(&rig, 1, rig.set(1, value(1, 1))).await;
    let status = refreshed(&rig, true).await;
    rows.push(("a change nobody waits for any more", false, status));
    release.store(true, Ordering::Release);
    let _ = rig.drain().await;

    let rig = read().await;
    rig.port.state.lock().unwrap().mutation_worker_error =
        Some(Arc::new(|| io::Error::other("injected")));
    rig.set(1, value(1, 1)).await;
    let status = refreshed(&rig, true).await;
    rows.push(("a change worker that did not stop", false, status));

    let fake = Fake::new(0, 0);
    let (rig, _, _) = rig_at(0, &fake);
    fresh_observe(&rig).await;
    doubted_submission(&rig, &fake).await;
    let status = refreshed(&rig, true).await;
    rows.push(("a GPU clock change in doubt", false, status));
    rig.stop().await;

    let rig = read().await;
    rig.port.state.lock().unwrap().silent = vec![write_doubts::THERMAL];
    for n in 1..=3 {
        rig.set(n, value(1, 1)).await;
    }
    let status = refreshed(&rig, true).await;
    rows.push(("a third failed reading", false, status));
    rig.stop().await;
    rows
}

/// The status a minute after the last reading, whose confirmed state has gone.
async fn between_readings(battery: bool) -> (Rig, Snapshot) {
    let rig = observed(battery).await;
    rig.reader.age_retained_for_tests(Duration::from_secs(60));
    let status = refreshed(&rig, true).await;
    assert!(!status.has_fresh_mailbox_read());
    (rig, status)
}

#[tokio::test]
async fn native_write_block_frames_match_the_recorded_tray_input() {
    let mut rows = Vec::new();
    let (rig, on_battery) = between_readings(true).await;
    rows.push(("between readings on battery", true, on_battery));
    rig.stop().await;

    let (rig, healthy) = between_readings(false).await;
    rows.push((
        "between readings on an unnamed charger",
        true,
        healthy.clone(),
    ));
    rows.push(("another session", false, refreshed(&rig, false).await));
    stall(&rig);
    rows.push(("a late status refresh", true, refreshed(&rig, true).await));
    windows(&rig, None);
    let unconfirmed = refreshed(&rig, true).await;
    rows.push(("a charger Windows does not confirm", false, unconfirmed));
    rig.stop().await;

    let rig = Rig::new(MemoryFiles::default());
    let unread = refreshed(&rig, true).await;
    rows.push(("a laptop not read yet", false, unread));
    rows.extend(left_behind().await);

    type Block = fn(&mut WriteBlocks);
    let owned: [(&str, Block); 3] = [
        ("a paused laptop control", |b| b.one_shot_paused = true),
        ("a Fan Stop recovery", |b| b.fan_stop_recovery = true),
        ("HyperBoost on an unnamed charger", |b| {
            b.owns_hyperboost = true;
        }),
    ];
    for (name, set) in owned {
        let mut blocks = WriteBlocks::default();
        set(&mut blocks);
        rows.push((name, false, healthy.clone().with_write_blocks(blocks)));
    }

    let frames: Vec<String> = rows
        .into_iter()
        .map(|(name, usable, mut status)| {
            // How often the source published on the way there says nothing.
            status.set_observation_revision(1);
            serde_json::to_string(&json!({
                "name": name,
                "usable": usable,
                "frame": crate::service_status::recorded_status_event(&status),
            }))
            .unwrap()
        })
        .collect();
    let text = format!("{{\"frames\":[\n{}\n]}}\n", frames.join(",\n"));
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(FRAMES);
    if std::env::var_os(REGENERATE).is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
}
