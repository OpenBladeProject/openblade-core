//! `controlsOffReason`: why the controls stay off until this process ends, on
//! the status a client reads. Only a cause that lasts for the whole run gives
//! one, and each comes with `writesBlocked`.
use super::super::super::Publication;
use super::*;
use crate::installed::readiness::ownership::durable::continuity::{Lasting, rows_in_doubt};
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

/// The first observation of a Service with every control. Each is a new one,
/// so its revision does not depend on how long the other statuses take: a read
/// expires in between (`RETENTION_WINDOW`).
async fn healthy() -> Snapshot {
    let rig = Rig::new(MemoryFiles::default());
    let status = answered(&rig).await;
    rig.stop().await;
    status
}

/// One status per reason, in the contract's order after one that has none.
async fn statuses() -> Vec<(&'static str, Snapshot)> {
    let mut all = Vec::new();
    all.push(("controls available", healthy().await));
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
    all.push(("the laptop could not be read", unread(healthy().await)));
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
    // This rig reads the RZ09-0581, which has a writer, so the mapping is
    // projected on a healthy status. `reviewed_model_tests` derives the reason
    // from a reading of each laptop without one (`derive_writes_blocked`).
    let no_writer = Lasting {
        no_writer: true,
        ..Lasting::default()
    };
    all.push((
        "the laptop has no writer",
        healthy()
            .await
            .with_controls_off(no_writer.reason())
            .with_derived_writes_blocked(true),
    ));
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
/// store that refuses this session.
#[tokio::test]
async fn a_passing_refusal_gives_no_reason() {
    let rig = Rig::new(MemoryFiles::default());
    assert_eq!(rig.set(91, value(1, 1)).await["result"]["status"], 1);
    rig.custody.write_denied.store(true, Ordering::Release);
    assert_eq!(rig.set(92, value(2, 1)).await["result"]["status"], 2);
    assert_eq!(reason(&answered(&rig).await), 0);
    rig.custody.write_denied.store(false, Ordering::Release);
    assert_eq!(rig.set(93, value(2, 1)).await["result"]["status"], 1);
    assert_eq!(reason(&answered(&rig).await), 0);
    rig.stop().await;
}

/// The first change opens the owner run. When its record may not have been
/// stored, this process never writes and never reads the laptop again, so the
/// same reason holds. A run that was certainly not opened can be opened by the
/// next change.
#[tokio::test]
async fn an_owner_run_that_may_not_be_recorded_is_named_until_the_process_ends() {
    for (refusal, expected) in [(1, 0), (2, ControlsOff::ChangeNotRecorded as i32)] {
        let rig = Rig::new(MemoryFiles::default());
        rig.custody
            .activation_refusal
            .store(refusal, Ordering::Release);
        assert_eq!(rig.set(91, value(1, 1)).await["result"]["status"], 2);
        rig.custody.activation_refusal.store(0, Ordering::Release);
        for _ in 0..2 {
            let status = answered(&rig).await;
            assert_eq!(reason(&status), expected);
            assert_eq!(blocked(&status), expected != 0);
        }
        let next = rig.set(92, value(1, 1)).await;
        assert_eq!(next["result"]["status"], if expected == 0 { 1 } else { 2 });
        let writes = rig.port.state.lock().unwrap().writes;
        assert_eq!(writes == 0, expected != 0);
    }
}

/// Another program that has the owner run's files open for a moment delays
/// the first change and turns nothing off: no status names a reason before,
/// during or after. `writesBlocked` is set beside every change under way.
#[tokio::test]
async fn an_owner_run_that_was_held_for_a_moment_is_opened_by_the_same_change() {
    let rig = Rig::new(MemoryFiles::default());
    rig.custody.activation_held.store(4, Ordering::Release);
    assert_eq!(reason(&answered(&rig).await), 0);
    let during = async {
        let started = std::time::Instant::now();
        while rig.custody.activation_tries.load(Ordering::Acquire) < 2 {
            assert!(started.elapsed() < HANG_GUARD, "nothing tried again");
            tokio::task::yield_now().await;
        }
        rig.get().await["status"].clone()
    };
    let (reply, during) = tokio::join!(rig.set(91, value(1, 1)), during);
    assert_eq!(during["controlsOffReason"], 0, "{during}");
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(rig.custody.activation_tries.load(Ordering::Acquire), 5);
    let after = answered(&rig).await;
    assert_eq!(reason(&after), 0);
    assert!(!blocked(&after));
    rig.stop().await;
}

/// One that keeps them costs the change it was asked for, which sends nothing.
/// The next change tries again, so there is no lasting reason to name.
#[tokio::test]
async fn an_owner_run_that_stays_held_refuses_only_the_change() {
    let rig = Rig::new(MemoryFiles::default());
    rig.custody
        .activation_held
        .store(usize::MAX, Ordering::Release);
    let started = tokio::time::Instant::now();
    assert_eq!(rig.set(91, value(1, 1)).await["result"]["status"], 2);
    let took = started.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert!(rig.custody.activation_tries.load(Ordering::Acquire) > 2);
    assert_eq!(rig.port.state.lock().unwrap().writes, 0);
    let after = answered(&rig).await;
    assert_eq!(reason(&after), 0);
    assert!(!blocked(&after));
    rig.custody.activation_held.store(0, Ordering::Release);
    assert_eq!(rig.set(92, value(1, 1)).await["result"]["status"], 1);
    rig.stop().await;
}

/// A battery change that is confirmed and recorded, and whose saved settings
/// then cannot be read, is no missing record and leaves nothing unconfirmed.
#[cfg(feature = "service-battery-policy-v1")]
#[tokio::test]
async fn settings_unread_after_a_recorded_change_are_named_as_settings() {
    let rig = Rig::new(MemoryFiles::default());
    rig.files.fail_settings_after.store(62, Ordering::Release);
    let limit = json!({"chargeLimitPercent": 70});
    let request = |id| battery_request(id, "setBatteryPolicy", limit.clone());
    let refused = rig.request(request(91)).await;
    assert_eq!(refused["result"]["status"], 2);
    let message = refused["result"]["message"].as_str().unwrap();
    assert!(message.starts_with("A change was made"), "{message}");
    for _ in 0..2 {
        let held = answered(&rig).await;
        assert_eq!(reason(&held), ControlsOff::SavedSettingsUnreadable as i32);
        assert!(blocked(&held));
        let held = serde_json::to_value(&held).unwrap();
        assert_eq!(held["unconfirmedWrites"], json!([]));
    }
    assert_eq!(rig.request(request(92)).await["result"]["status"], 2);
    let writes = rig.port.state.lock().unwrap().writes;
    rig.stop().await;
    let restarted = Rig::restarted(rig.files.clone());
    assert_eq!(reason(&answered(&restarted).await), 0);
    assert_eq!(rig.port.state.lock().unwrap().writes, writes);
    restarted.stop().await;
}

/// Another user's request opens another store, and this user's next one a
/// third: each reads the files afresh. A reason ends there only with its cause.
/// Unstored settings and records end and writes are admitted again. An unsettled
/// row is in the journal of every user, and a settlement that failed holds this
/// process whatever its row reads now.
#[tokio::test]
async fn a_reason_outlives_its_store_only_with_its_cause() {
    use ControlsOff::{ChangeNotRecorded, ChangeUnconfirmed, SavedSettingsUnreadable};
    type Fault = fn(&Rig, bool);
    let settings: Fault = |rig, on| rig.files.fail.store(on, Ordering::Release);
    let prepared: Fault = |rig, on| rig.files.fail_prepared.store(on.into(), Ordering::Release);
    let confirmed: Fault = |rig, on| {
        let row = if on { 5 } else { 0 };
        rig.files.fail_row.store(row, Ordering::Release);
    };
    // The power class changes under the job, which then sends nothing.
    let retirement: Fault = |rig, on| {
        rig.port.state.lock().unwrap().change_power = on.then_some((2, 0));
        let row = if on { ROW_PUBLISHED + 6 } else { 0 };
        rig.files.fail_row.store(row, Ordering::Release);
    };
    for (name, fault, before, after) in [
        ("settings", settings, SavedSettingsUnreadable, None),
        ("record", prepared, ChangeNotRecorded, None),
        ("row", confirmed, ChangeUnconfirmed, Some(ChangeUnconfirmed)),
        (
            "settlement",
            retirement,
            ChangeUnconfirmed,
            Some(ChangeNotRecorded),
        ),
    ] {
        let rig = Rig::new(MemoryFiles::default());
        fault(&rig, true);
        assert_eq!(
            rig.set(91, value(1, 1)).await["result"]["status"],
            2,
            "{name}"
        );
        fault(&rig, false);
        let held = answered(&rig).await;
        assert_eq!(reason(&held), before as i32, "{name}");
        assert!(blocked(&held), "{name}");

        rig.custody.other_storage.store(true, Ordering::Release);
        for _ in 0..2 {
            let reopened = answered(&rig).await;
            assert_eq!(
                reason(&reopened),
                after.map_or(0, |after| after as i32),
                "{name}"
            );
            assert_eq!(blocked(&reopened), after.is_some(), "{name}");
        }
        if after.is_none() {
            assert_eq!(
                rig.set(92, value(1, 1)).await["result"]["status"],
                1,
                "{name}"
            );
        }
    }
}

/// How a change of the test below ends.
#[derive(Clone, Copy, Debug)]
enum Ends {
    /// Its Prepared row is not published, in this way (`fail_prepared`).
    Prepared(u8),
    /// Its first intent row is not published, in this way
    /// (`fail_first_intent`).
    Intent(u8),
    /// The row of this progress is not published and leaves nothing.
    Row(u8),
    /// The laptop reads another state back.
    Doubted,
}

/// A change this process cannot finish holds its every write, and no later
/// read ends that. One that left an unsettled row reads as the next start
/// will name it, whether or not the row after it failed; only one that left
/// nothing known is a record that was not stored. What a failed publication
/// left behind unseen is for the next start to find.
#[tokio::test]
async fn an_unfinished_change_is_named_as_the_next_start_names_it() {
    use ControlsOff::{ChangeNotRecorded, ChangeUnconfirmed, SessionRecordUnreadable};
    for (ends, writes, now, next) in [
        (Ends::Prepared(1), 0, ChangeNotRecorded, None),
        (
            Ends::Prepared(2),
            0,
            ChangeNotRecorded,
            Some(SessionRecordUnreadable),
        ),
        (
            Ends::Prepared(4),
            0,
            ChangeNotRecorded,
            Some(ChangeUnconfirmed),
        ),
        (
            Ends::Intent(1),
            0,
            ChangeUnconfirmed,
            Some(SessionRecordUnreadable),
        ),
        (
            Ends::Intent(3),
            0,
            ChangeUnconfirmed,
            Some(ChangeUnconfirmed),
        ),
        (Ends::Row(2), 1, ChangeUnconfirmed, Some(ChangeUnconfirmed)),
        (Ends::Row(5), 2, ChangeUnconfirmed, Some(ChangeUnconfirmed)),
        (Ends::Doubted, 2, ChangeUnconfirmed, Some(ChangeUnconfirmed)),
    ] {
        let rig = Rig::new(MemoryFiles::default());
        let files = &rig.files;
        match ends {
            Ends::Prepared(cut) => files.fail_prepared.store(cut, Ordering::Release),
            Ends::Intent(cut) => files.fail_first_intent.store(cut, Ordering::Release),
            Ends::Row(progress) => files.fail_row.store(progress, Ordering::Release),
            Ends::Doubted => rig.port.state.lock().unwrap().mismatch_after = Some(2),
        }
        assert_eq!(rig.set(91, value(1, 1)).await["result"]["status"], 2);
        for fault in [
            &files.fail_prepared,
            &files.fail_first_intent,
            &files.fail_row,
        ] {
            fault.store(0, Ordering::Release);
        }
        for _ in 0..2 {
            let held = answered(&rig).await;
            assert_eq!(reason(&held), now as i32, "{ends:?}");
            assert!(blocked(&held), "{ends:?}");
        }
        assert_eq!(rig.set(92, value(1, 1)).await["result"]["status"], 2);
        assert_eq!(rig.port.state.lock().unwrap().writes, writes, "{ends:?}");
        rig.stop().await;

        // What production's custody finds at the next start
        // (`Store::journal_in_doubt`).
        let unclean = if files
            .read("thermal-mutation.journal.pending")
            .unwrap()
            .is_some()
        {
            Some(Unclean::ThermalStage)
        } else {
            let journal = files.read("thermal-mutation.journal").unwrap();
            rows_in_doubt(&journal.unwrap_or_default())
        };
        let named = Lasting {
            unclean,
            ..Lasting::default()
        };
        assert_eq!(named.reason(), next, "{ends:?}");
        if unclean == Some(Unclean::ThermalStage) {
            continue;
        }
        let restarted = Rig::restarted(files.clone());
        *restarted.custody.unclean.lock().unwrap() = unclean;
        let status = answered(&restarted).await;
        assert_eq!(
            reason(&status),
            next.map_or(0, |next| next as i32),
            "{ends:?}"
        );
        assert_eq!(blocked(&status), next.is_some(), "{ends:?}");
        restarted.stop().await;
    }
}

/// The reason a client reads and the one the next start finds, after a change
/// whose row was certainly not stored. Both name an unconfirmed change exactly
/// when `doubted`.
async fn ends_with(rig: Rig, doubted: bool, name: &str) {
    let expected = if doubted {
        ControlsOff::ChangeUnconfirmed as i32
    } else {
        0
    };
    let rows = rig.files.read("thermal-mutation.journal").unwrap();
    let unclean = rows_in_doubt(&rows.unwrap_or_default());
    assert_eq!(unclean.is_some(), doubted, "{name}");
    for _ in 0..2 {
        let status = answered(&rig).await;
        assert_eq!(reason(&status), expected, "{name}");
        assert_eq!(blocked(&status), doubted, "{name}");
    }
    rig.stop().await;
    let restarted = Rig::restarted(rig.files.clone());
    *restarted.custody.unclean.lock().unwrap() = unclean;
    let status = answered(&restarted).await;
    assert_eq!(reason(&status), expected, "{name}");
    assert_eq!(blocked(&status), doubted, "{name}");
    restarted.stop().await;
}
const NOT_APPLIED: &str = "so it was not applied. Try again.";

/// A row that was certainly not stored costs its change alone while no setter
/// was sent: the next change works, here and after a restart. After a setter
/// the laptop is in doubt as ever, and no text says that nothing was sent.
#[tokio::test]
async fn a_row_certainly_not_stored_blocks_only_after_a_setter() {
    for (row, sent) in [(0, 0), (1, 0), (2, 1), (3, 1), (4, 2), (5, 2)] {
        let name = format!("row {row}");
        let rig = Rig::new(MemoryFiles::default());
        rig.files.stores_all_rows_but(Some(row));
        let refused = rig.set(91, value(1, 1)).await;
        rig.files.stores_all_rows_but(None);
        assert_eq!(refused["result"]["status"], 2, "{name}");
        assert_eq!(rig.port.state.lock().unwrap().writes, sent, "{name}");
        let message = refused["result"]["message"].as_str().unwrap();
        let unsent = if cfg!(feature = "service-hyperboost-v1") {
            NOT_APPLIED
        } else {
            "its earlier content is unchanged"
        };
        assert_eq!(message.contains(unsent), sent == 0, "{name}: {message}");
        let next = rig.set(92, value(2, 1)).await;
        assert_eq!(
            next["result"]["status"],
            if sent == 0 { 1 } else { 2 },
            "{name}"
        );
        if sent != 0 {
            assert_eq!(rig.port.state.lock().unwrap().writes, sent, "{name}");
        }
        ends_with(rig, sent != 0, &name).await;
    }
}

/// The row that says a prepared change sent nothing is the only proof of that
/// for the next start. Without it this process gives its store up as before.
#[tokio::test]
async fn a_change_whose_end_was_not_stored_stays_unconfirmed() {
    let rig = Rig::new(MemoryFiles::default());
    rig.port.state.lock().unwrap().change_power = Some((2, 0));
    rig.files.stores_all_rows_but(Some(6));
    assert_eq!(rig.set(91, value(1, 1)).await["result"]["status"], 2);
    rig.files.stores_all_rows_but(None);
    rig.port.state.lock().unwrap().change_power = None;
    assert_eq!(rig.set(92, value(1, 1)).await["result"]["status"], 2);
    assert_eq!(rig.port.state.lock().unwrap().writes, 0);
    ends_with(rig, true, "row 6").await;
}

/// The battery's rows are its own (`battery_storage`).
#[cfg(feature = "service-battery-policy-v1")]
#[tokio::test]
async fn a_battery_row_certainly_not_stored_blocks_only_after_a_setter() {
    let request = |id, percent: i32| {
        battery_request(
            id,
            "setBatteryPolicy",
            json!({"chargeLimitPercent": percent}),
        )
    };
    for (row, sent) in [(0, 0), (60, 0), (61, 1), (62, 1)] {
        let name = format!("row {row}");
        let rig = Rig::new(MemoryFiles::default());
        rig.files.stores_all_rows_but(Some(row));
        let refused = rig.request(request(91, 70)).await;
        rig.files.stores_all_rows_but(None);
        assert_eq!(refused["result"]["status"], 2, "{name}: {refused}");
        assert_eq!(rig.port.state.lock().unwrap().writes, sent, "{name}");
        let message = refused["result"]["message"].as_str().unwrap();
        assert_eq!(
            message.contains(NOT_APPLIED),
            sent == 0,
            "{name}: {message}"
        );
        let next = rig.request(request(92, 75)).await;
        assert_eq!(
            next["result"]["status"],
            if sent == 0 { 1 } else { 2 },
            "{name}: {next}"
        );
        if sent != 0 {
            assert_eq!(rig.port.state.lock().unwrap().writes, sent, "{name}");
        }
        ends_with(rig, sent != 0, &name).await;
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
