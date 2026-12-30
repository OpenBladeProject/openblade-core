//! What the Tray receives while nothing blocks writes and for each block, as
//! recorded status events for its own test
//! (`NativeWriteBlockFrames_TurnTheControlsOnAndOff`). The rows the installed
//! source reaches here are its own publications; a block another test drives
//! through its owner is set on the healthy one.
use super::late_refresh::{observed, stall, windows};
use super::*;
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
    // Verified, so that only the change in doubt blocks.
    fresh_observe(&rig).await;
    rig.port.state.lock().unwrap().fail_write = Some(1);
    assert_eq!(rig.set(1, value(1, 1)).await["result"]["status"], 2);
    let in_doubt = refreshed(&rig, true).await;
    rows.push(("a change that was not confirmed", false, in_doubt));

    type Block = fn(&mut WriteBlocks);
    let owned: [(&str, Block); 4] = [
        ("a third failed reading", |b| b.reads_failed = true),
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
