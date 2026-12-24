//! `controlsOffReason`: why the controls stay off until this process ends, on
//! the status a client reads. Only a cause that lasts for the whole run gives
//! one, and each comes with `writesBlocked`.
use super::super::super::Publication;
use super::*;
use crate::service_status::{Snapshot, observation::ControlsOff};
use tokio::sync::watch;

/// The status a client reads after an observation, which may be refused.
async fn answered(rig: &Rig) -> Snapshot {
    let observed = fresh_observe(rig).await;
    let status = if observed["success"] == true {
        observed["status"].clone()
    } else {
        rig.get().await["status"].clone()
    };
    serde_json::from_value(status).unwrap()
}
fn reason(status: &Snapshot) -> Value {
    serde_json::to_value(status).unwrap()["controlsOffReason"].clone()
}
fn blocked(status: &Snapshot) -> bool {
    serde_json::to_value(status).unwrap()["writesBlocked"] == true
}
fn reader_failure() -> Arc<dyn Fn() -> io::Error + Send + Sync> {
    Arc::new(|| io::Error::other("injected reader failure"))
}
/// The status of a process that has no reader.
fn unread(metadata: Snapshot) -> Snapshot {
    let origin = Rig::new(MemoryFiles::default());
    let origin = Arc::new(Origin(origin.origin.clone(), origin.custody.clone()));
    let mailbox = MailboxSource::compose(origin, || Err(io::ErrorKind::Other.into())).unwrap();
    let metadata = Arc::new(Publication {
        active: metadata.clone(),
        inactive: metadata,
    });
    let publisher = watch::channel(metadata.clone()).0;
    mailbox.decorate(&publisher, metadata).unwrap();
    let next = publisher.borrow().clone();
    assert_eq!(reason(&next.active), reason(&next.inactive));
    next.active.clone()
}

/// One status per reason, in the contract's order after one that has none.
async fn statuses() -> Vec<(&'static str, Snapshot)> {
    let mut all = Vec::new();
    let healthy = Rig::new(MemoryFiles::default());
    all.push(("controls available", answered(&healthy).await));
    for (name, unclean) in [
        (
            "an earlier session was interrupted",
            Unclean::UndrainedLaunch,
        ),
        ("the session record is unreadable", Unclean::ThermalHistory),
        ("the session record is full", Unclean::OwnerBudget),
        (
            "an earlier change is unconfirmed",
            Unclean::ThermalUnsettled,
        ),
        ("the fans were not returned", Unclean::FanOwned),
    ] {
        let rig = Rig::new(MemoryFiles::default());
        *rig.custody.unclean.lock().unwrap() = Some(unclean);
        all.push((name, answered(&rig).await));
        rig.stop().await;
    }
    all.push((
        "the laptop could not be read",
        unread(answered(&healthy).await),
    ));
    let rig = Rig::new(MemoryFiles::default());
    rig.files.fail.store(true, Ordering::Release);
    assert_eq!(rig.set(91, value(1, 1)).await["result"]["status"], 2);
    all.push(("the saved settings were not stored", answered(&rig).await));
    rig.stop().await;
    let rig = Rig::new(MemoryFiles::default());
    rig.custody.installation_lost.store(true, Ordering::Release);
    rig.custody.live.store(false, Ordering::Release);
    all.push(("the installation is unverified", answered(&rig).await));
    rig.stop().await;
    let rig = Rig::new(MemoryFiles::default());
    rig.files.fail_prepared.store(1, Ordering::Release);
    assert_eq!(rig.set(91, value(1, 1)).await["result"]["status"], 2);
    all.push(("a change was not recorded", answered(&rig).await));
    rig.stop().await;
    healthy.stop().await;
    all
}

#[tokio::test]
async fn every_lasting_reason_is_named_beside_blocked_writes() {
    for (at, (name, status)) in statuses().await.iter().enumerate() {
        assert_eq!(reason(status), at, "{name}");
        assert_eq!(blocked(status), at != 0, "{name}");
        // Another caller reads the reason too, unless it is about the saved
        // settings, which are the user's.
        let hidden = at == ControlsOff::SavedSettingsUnreadable as usize;
        let expected = if hidden { 0 } else { at };
        assert_eq!(reason(&status.redact_private()), expected, "{name}");
    }
}

/// A reader given up after a failed job stays given up.
#[tokio::test]
async fn a_lost_reader_is_named_until_the_process_ends() {
    let rig = Rig::new(MemoryFiles::default());
    assert_eq!(reason(&answered(&rig).await), 0);
    rig.port.state.lock().unwrap().read_worker_error = Some(reader_failure());
    let lost = answered(&rig).await;
    assert_eq!(reason(&lost), ControlsOff::LaptopReadUnavailable as i32);
    assert!(blocked(&lost));
    rig.port.state.lock().unwrap().read_worker_error = None;
    let still = answered(&rig).await;
    assert_eq!(reason(&still), ControlsOff::LaptopReadUnavailable as i32);
    assert_eq!(rig.set(91, value(1, 1)).await["result"]["status"], 2);
    assert_eq!(rig.port.state.lock().unwrap().writes, 0);
}

/// A configuration another program changed holds every write of this process
/// and none of the next, which reads it afresh.
#[tokio::test]
async fn changed_settings_are_named_until_the_next_start() {
    let rig = Rig::new(MemoryFiles::default());
    assert_eq!(rig.set(91, value(1, 1)).await["result"]["status"], 1);
    let mut foreign = rig.files.document("manual-overrides.json");
    foreign["overrides"]["performance"] = json!(2);
    rig.files.put("manual-overrides.json", foreign);
    for _ in 0..2 {
        let changed = answered(&rig).await;
        assert_eq!(
            reason(&changed),
            ControlsOff::SavedSettingsUnreadable as i32
        );
        assert!(blocked(&changed));
    }
    let restarted = Rig::restarted(rig.files.clone());
    assert_eq!(reason(&answered(&restarted).await), 0);
    rig.stop().await;
    restarted.stop().await;
}

/// A refusal a later request can end blocks writes and gives no reason: a
/// store that refuses this session, and a write in doubt, which
/// `unconfirmedWrites` names.
#[tokio::test]
async fn a_passing_refusal_gives_no_reason() {
    let rig = Rig::new(MemoryFiles::default());
    assert_eq!(rig.set(91, value(1, 1)).await["result"]["status"], 1);
    rig.custody.write_denied.store(true, Ordering::Release);
    assert_eq!(rig.set(92, value(2, 1)).await["result"]["status"], 2);
    assert_eq!(reason(&answered(&rig).await), 0);
    rig.custody.write_denied.store(false, Ordering::Release);
    {
        let mut port = rig.port.state.lock().unwrap();
        port.mismatch_after = Some(port.writes + 2);
    }
    assert_eq!(rig.set(93, value(2, 1)).await["result"]["status"], 2);
    let doubted = answered(&rig).await;
    assert!(blocked(&doubted));
    assert_eq!(reason(&doubted), 0);
}

/// A journal row that was not stored, Prepared or intent, holds every write of
/// this process, and no later read ends that. The next start is free when
/// nothing was left behind.
#[tokio::test]
async fn an_unstored_journal_row_is_named_until_the_next_start() {
    for intent in [false, true] {
        let rig = Rig::new(MemoryFiles::default());
        if intent {
            rig.files.fail_first_intent.store(1, Ordering::Release);
        } else {
            rig.files.fail_prepared.store(1, Ordering::Release);
        }
        assert_eq!(rig.set(91, value(1, 1)).await["result"]["status"], 2);
        rig.files.fail_first_intent.store(0, Ordering::Release);
        rig.files.fail_prepared.store(0, Ordering::Release);
        for _ in 0..2 {
            let held = answered(&rig).await;
            assert_eq!(reason(&held), ControlsOff::ChangeNotRecorded as i32);
            assert!(blocked(&held));
        }
        assert_eq!(rig.set(92, value(1, 1)).await["result"]["status"], 2);
        assert_eq!(rig.port.state.lock().unwrap().writes, 0);
        if !intent {
            let restarted = Rig::restarted(rig.files.clone());
            let status = answered(&restarted).await;
            assert_eq!(reason(&status), 0);
            assert!(!blocked(&status));
            restarted.stop().await;
        }
        rig.stop().await;
    }
}

#[cfg(not(any(
    feature = "service-hyperboost-v1",
    feature = "service-lighting-v1",
    feature = "service-lighting-policy-v1",
    feature = "service-fan-mutation-v2",
    feature = "service-live-readings-v1",
    feature = "service-keyboard-driver-mode-read-v1",
    feature = "service-profile-triggers-v1",
    feature = "service-diagnostics-export-v1",
    feature = "service-power-observation-v1",
    feature = "service-gpu-clock-tuning-v1"
)))]
mod recorded {
    use super::*;

    const FRAMES: &str = "controls-off-native-frames.json";
    const REGENERATE: &str = "OPENBLADE_REGENERATE_NATIVE_CONTROLS_OFF_FRAMES";

    /// Records one status event per reason for the Tray's test
    /// (`NativeControlsOffFrames_ShowTheirReason`), from the composition with the
    /// writer alone: another feature adds its own members to the status.
    #[tokio::test]
    async fn native_frames_match_the_recorded_tray_input() {
        let frames: Vec<String> = statuses()
            .await
            .iter()
            .enumerate()
            .map(|(at, (name, status))| {
                serde_json::to_string(&json!({
                    "name": name,
                    "frame": crate::service_status::recorded_status_event(status),
                    "reason": at,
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
}
