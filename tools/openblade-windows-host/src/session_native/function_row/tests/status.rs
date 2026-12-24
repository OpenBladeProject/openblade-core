//! The Windows-hook function-row status the Tray reads: managed's recorded
//! files, when the supervisor writes them, and a write that fails.
use openblade_platform_windows::agent_diagnostics::FunctionRowNotice;

use super::{
    super::{
        admission::RowInput,
        status::{Inputs, Publisher},
    },
    handoff::{announced, set},
    *,
};
use crate::{
    service_status::{patched_status, recorded_status},
    session_native::{
        keyboard_status::{FUNCTION_ROW, State, Status, StatusFile},
        time::Ticks,
    },
};

const VECTORS: &str = include_str!("../../../../tests/data/function-row-status-vectors.json");

/// 2026-01-02T03:04:05.678Z, the recorded files' time.
fn recorded_time() -> Ticks {
    Ticks::UNIX_EPOCH.plus(1_767_323_045_678 * 10_000)
}

/// Every status a publisher wrote, and whether its writes fail.
#[derive(Clone, Default)]
struct Written(Arc<Mutex<(Vec<Status>, bool)>>);

impl Written {
    fn publisher(&self, record: fn(Event)) -> Publisher {
        let written = self.clone();
        Publisher::new(
            Box::new(move |status| {
                let mut written = written.0.lock().unwrap();
                written.0.push(status.clone());
                if written.1 {
                    Err(std::io::Error::other("the disk is full"))
                } else {
                    Ok(())
                }
            }),
            recorded_time,
            record,
        )
    }

    fn fail(&self, fail: bool) {
        self.0.lock().unwrap().1 = fail;
    }

    /// The states written since the last call.
    fn take(&self) -> Vec<State> {
        std::mem::take(&mut self.0.lock().unwrap().0)
            .iter()
            .map(|status| status.state)
            .collect()
    }
}

/// The recorded managed loop's status file after each step, through the
/// supervisor. A run that was asked to stop retires at once, and each step
/// starts after any backoff.
#[test]
fn the_managed_loop_s_recorded_status_files_match() {
    let recorded: Value = serde_json::from_str(VECTORS).unwrap();
    let base = patched_status(recorded_status(), recorded["basePatch"].as_str().unwrap());
    let rows = recorded["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 16);
    for row in rows {
        let name = &row["name"];
        let steps = row["steps"].as_array().unwrap();
        let expect = row["expect"].as_array().unwrap();
        assert_eq!(expect.len(), steps.len() + 1, "{name}");
        let rig = Rig::new();
        let (guard, supervisor) = announced(&rig, Ownership::Clear);
        let file: Arc<Mutex<String>> = Arc::default();
        let written = Arc::clone(&file);
        let mut supervisor = supervisor.publishing(Publisher::new(
            Box::new(move |status| {
                *written.lock().unwrap() = status.encode();
                Ok(())
            }),
            recorded_time,
            ignore,
        ));
        let mut now = Instant::now();
        let mut settle = |stop: bool, end: bool| {
            now += 2 * RETRY;
            supervisor.step(now, stop).unwrap();
            if std::mem::take(&mut rig.hooks.0.lock().unwrap().stops) > 0 {
                // The run retires; its next one waits out the backoff.
                rig.hooks.0.lock().unwrap().finished = true;
                supervisor.step(now, stop).unwrap();
                now += 2 * RETRY;
                supervisor.step(now, stop).unwrap();
            }
            if end {
                rig.hooks.0.lock().unwrap().finished = true;
                supervisor.step(now, stop).unwrap();
            }
            file.lock().unwrap().replace(
                &format!("\"processId\":{}", std::process::id()),
                "\"processId\":4242",
            )
        };
        assert_eq!(
            settle(false, false),
            recorded["files"][expect[0].as_str().unwrap()]
        );
        for (index, step) in steps.iter().enumerate() {
            let step = step.as_str().unwrap();
            let own = |ownership| set(&guard, ownership, Some(ownership == Ownership::Clear));
            match step {
                "reconnect" => {
                    publish_status(&rig.admission, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
                }
                "hook" => *rig.preference.0.lock().unwrap() = Some(Backend::WindowsHook),
                "razer" => *rig.preference.0.lock().unwrap() = Some(Backend::RazerDriver),
                "owner-holds" => own(Ownership::DriverHolds),
                "owner-uncertain" => own(Ownership::DriverRecoveryRequired),
                "journal-owned" => own(Ownership::JournalOwned),
                "journal-unreadable" => own(Ownership::Unobservable),
                "owner-clear" | "journal-clear" => own(Ownership::Clear),
                "end" | "stop" => {}
                patch => {
                    let status = patched_status(base.clone(), patch);
                    let current = event(serde_json::from_value(status).unwrap());
                    publish_status(&rig.admission, &current, || Ok(())).unwrap();
                    // The test's clock runs ahead of the status's.
                    rig.admission
                        .renew(Instant::now() + Duration::from_secs(600));
                }
            }
            assert_eq!(
                settle(step == "stop", step == "end"),
                recorded["files"][expect[index + 1].as_str().unwrap()],
                "{name} step {index}: {step}"
            );
        }
    }
}

/// The service's status without a primary mode: managed keeps the last one it
/// read, and the native row passes its keys, which its status says.
#[test]
fn a_row_without_a_primary_mode_is_paused() {
    let now = Instant::now();
    let rig = Rig::new();
    let written = Written::default();
    let mut supervisor = rig
        .supervisor(local, ignore)
        .publishing(written.publisher(ignore));
    rig.status("RZ09-0581", now);
    supervisor.step(now, false).unwrap();
    rig.admission.observe(
        &verified("RZ09-0581", json!(true), Value::Null),
        now + LEASE,
    );
    supervisor.step(now, false).unwrap();
    assert_eq!(written.take(), [State::Armed, State::Paused]);
}

/// Managed evaluates the status after a status, a source change or an
/// ownership change, and writes it only when it changed.
#[test]
fn an_unchanged_status_is_written_once() {
    let now = Instant::now();
    let rig = Rig::new();
    let (guard, supervisor) = announced(&rig, Ownership::Clear);
    let written = Written::default();
    let mut supervisor = supervisor.publishing(written.publisher(ignore));
    for _ in 0..3 {
        supervisor.step(now, false).unwrap();
    }
    assert_eq!(written.take(), [State::Paused]);
    for _ in 0..3 {
        rig.status("RZ09-0581", now);
        supervisor.step(now, false).unwrap();
        supervisor.step(now, false).unwrap();
    }
    assert_eq!(written.take(), [State::Armed]);
    // The coordinator may have written the file, so the same status is
    // written again, once.
    for confirmed in [false, true] {
        set(&guard, Ownership::Clear, Some(confirmed));
        supervisor.step(now, false).unwrap();
        supervisor.step(now, false).unwrap();
        assert_eq!(written.take(), [State::Armed], "{confirmed}");
    }
    // A reconnect alone is no evaluation either; the next one reads Paused.
    publish_status(&rig.admission, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    supervisor.step(now, false).unwrap();
    assert_eq!(written.take(), []);
    set(&guard, Ownership::Clear, Some(true));
    supervisor.step(now, false).unwrap();
    assert_eq!(written.take(), [State::Paused]);
    // An expired status is no evaluation, as managed has no expiry here.
    supervisor
        .step(now + Duration::from_secs(120), false)
        .unwrap();
    assert_eq!(written.take(), []);
}

/// The handoff check of a run that does not own the row reads the guard again
/// after its backoff. What it finds is published without a new status.
#[test]
fn what_the_handoff_check_finds_is_published() {
    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    let (guard, supervisor) = announced(&rig, Ownership::DriverHolds);
    let written = Written::default();
    let mut supervisor = supervisor.publishing(written.publisher(ignore));
    supervisor.step(now, false).unwrap();
    supervisor.step(now, false).unwrap();
    assert_eq!(written.take(), [State::WaitingForRelease]);
    set(&guard, Ownership::DriverRecoveryRequired, None);
    supervisor.step(now + 2 * RETRY, false).unwrap();
    assert_eq!(written.take(), [State::RecoveryRequired]);
}

/// The Razer-driver owner writes the file while its backend is selected. The
/// hook's status returns with the backend, even unchanged.
#[test]
fn another_backend_leaves_the_file_to_the_driver_owner() {
    let mut now = Instant::now();
    let rig = Rig::new();
    let written = Written::default();
    let mut supervisor = rig
        .supervisor(local, ignore)
        .publishing(written.publisher(ignore));
    for backend in [None, Some(Backend::RazerDriver)] {
        *rig.preference.0.lock().unwrap() = backend;
        rig.status("RZ09-9999", now);
        supervisor.step(now, false).unwrap();
        assert_eq!(written.take(), []);
        *rig.preference.0.lock().unwrap() = Some(Backend::WindowsHook);
        supervisor.step(now, false).unwrap();
        assert_eq!(written.take(), [State::Paused]);
        now += RETRY;
    }
}

/// A hook run that ends or is asked to stop serves no key from then on.
#[test]
fn a_run_that_stops_reads_as_paused() {
    let now = Instant::now();
    for ends in [true, false] {
        let rig = Rig::new();
        rig.status("RZ09-0581", now);
        let written = Written::default();
        let mut supervisor = rig
            .supervisor(local, ignore)
            .publishing(written.publisher(ignore));
        supervisor.step(now, false).unwrap();
        assert_eq!(written.take(), [State::Armed]);
        if ends {
            // Uncertain ownership: no other run follows.
            rig.finish(Retirement {
                clean: false,
                error: None,
            });
            supervisor.step(now, false).unwrap();
            assert_eq!(written.take(), [State::Paused]);
        } else {
            assert!(!supervisor.step(now, true).unwrap());
            // Before the run retires, which may drain a held key.
            assert_eq!(written.take(), [State::Paused]);
        }
        rig.finish(Retirement {
            clean: true,
            error: None,
        });
        assert!(supervisor.step(now, true).unwrap());
        assert_eq!(written.take(), []);
    }
}

/// The hook thread installs the hook after the run started, so the row reads
/// `Armed` only once it did, as managed evaluates after its hook installed. An
/// install that fails and is retried never does. A run whose recovery only waits
/// for a held key passes every new press, so it reads as paused meanwhile.
#[test]
fn a_run_is_armed_only_while_its_hook_serves() {
    let mut now = Instant::now();
    let rig = Rig::new();
    let serving = |serving: bool| rig.hooks.0.lock().unwrap().not_serving = !serving;
    serving(false);
    rig.status("RZ09-0581", now);
    let written = Written::default();
    let mut supervisor = rig
        .supervisor(local, ignore)
        .publishing(written.publisher(ignore));
    for attempt in 1..=2 {
        supervisor.step(now, false).unwrap();
        supervisor.step(now, false).unwrap();
        assert_eq!(rig.starts(), attempt);
        rig.finish(Retirement {
            clean: true,
            error: Some(HookError::Install(5)),
        });
        supervisor.step(now, false).unwrap();
        now += 2 * RETRY;
    }
    supervisor.step(now, false).unwrap();
    assert_eq!(rig.starts(), 3);
    assert_eq!(written.take(), [State::Paused]);
    serving(true);
    supervisor.step(now, false).unwrap();
    assert_eq!(written.take(), [State::Armed]);
    serving(false);
    supervisor.step(now, false).unwrap();
    assert_eq!(rig.starts(), 3);
    assert_eq!(written.take(), [State::Paused]);
}

/// The driver's owner released the row, but the hook run that serves the layer
/// alone has not retired for one that owns the row: Fn+F1-F12 still pass.
#[test]
fn a_layer_only_run_never_reads_as_armed() {
    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    let (guard, supervisor) = announced(&rig, Ownership::DriverHolds);
    let written = Written::default();
    let mut supervisor = supervisor.publishing(written.publisher(ignore));
    supervisor.step(now, false).unwrap();
    supervisor.step(now, false).unwrap();
    assert_eq!(rig.starts(), 1);
    assert_eq!(written.take(), [State::WaitingForRelease]);
    // Published before the next handoff check is due.
    set(&guard, Ownership::Clear, Some(false));
    supervisor.step(now, false).unwrap();
    assert_eq!(rig.hooks.0.lock().unwrap().stops, 0);
    assert_eq!(written.take(), [State::Paused]);
    supervisor.step(now + 2 * RETRY, false).unwrap();
    assert_eq!(rig.hooks.0.lock().unwrap().stops, 1);
    rig.finish(Retirement {
        clean: true,
        error: None,
    });
    supervisor.step(now + 2 * RETRY, false).unwrap();
    assert_eq!(written.take(), []);
    supervisor.step(now + 4 * RETRY, false).unwrap();
    assert_eq!(rig.starts(), 2);
    assert_eq!(written.take(), [State::Armed]);
}

/// The guard is read for the status once, not on every step.
#[test]
fn the_status_reads_the_guard_only_after_a_change() {
    #[derive(Clone, Default)]
    struct Counting(Arc<Mutex<(usize, Option<bool>)>>);
    impl Guard for Counting {
        fn inspect(&mut self) -> Ownership {
            self.0.lock().unwrap().0 += 1;
            Ownership::JournalOwned
        }
        fn ownership_changed(&mut self) -> Option<bool> {
            self.0.lock().unwrap().1.take()
        }
    }
    let now = Instant::now();
    let rig = Rig::new();
    let guard = Counting::default();
    let written = Written::default();
    let mut supervisor = Supervisor::new(
        rig.hooks.clone(),
        rig.preference.clone(),
        guard.clone(),
        local as fn() -> bool,
        Arc::clone(&rig.admission),
        ignore,
        rig.rows,
    )
    .publishing(written.publisher(ignore));
    let reads = |guard: &Counting| std::mem::take(&mut guard.0.lock().unwrap().0);
    for _ in 0..3 {
        supervisor.step(now, false).unwrap();
    }
    assert_eq!(reads(&guard), 1);
    guard.0.lock().unwrap().1 = Some(false);
    supervisor.step(now, false).unwrap();
    supervisor.step(now, false).unwrap();
    assert_eq!(reads(&guard), 1);
    // A backend change reads it again too (`RefreshFunctionRowOwnershipGuard`).
    for (backend, expected) in [(Backend::RazerDriver, 0), (Backend::WindowsHook, 1)] {
        *rig.preference.0.lock().unwrap() = Some(backend);
        supervisor.step(now, false).unwrap();
        assert_eq!(reads(&guard), expected);
    }
    assert_eq!(written.take(), [State::RecoveryRequired; 3]);
}

fn inputs(statuses: u32, row: RowInput) -> Inputs {
    Inputs {
        row,
        statuses,
        live: true,
        ownership: Ownership::Clear,
    }
}

/// A failed write is recorded once and tried again until it succeeds; a
/// changed status does not wait for that.
#[test]
fn a_failed_write_is_tried_again() {
    events();
    let failed = [Event::FunctionRow(FunctionRowNotice::StatusNotWritten)];
    let now = Instant::now();
    let written = Written::default();
    let mut publisher = written.publisher(record);
    written.fail(true);
    publisher.publish(inputs(1, RowInput::Row), now);
    assert_eq!(written.take(), [State::Armed]);
    assert_eq!(events(), failed);
    // Not before the backoff, even for another status that says the same.
    let soon = now + RETRY - Duration::from_millis(1);
    publisher.publish(inputs(1, RowInput::Row), soon);
    publisher.publish(inputs(2, RowInput::Row), soon);
    assert_eq!(written.take(), []);
    publisher.publish(inputs(2, RowInput::Row), now + RETRY);
    assert_eq!(written.take(), [State::Armed]);
    publisher.publish(inputs(3, RowInput::Paused), now + RETRY);
    assert_eq!(written.take(), [State::Paused]);
    assert_eq!(events(), [], "one run of failures");
    written.fail(false);
    publisher.publish(inputs(3, RowInput::Paused), now + 2 * RETRY);
    publisher.publish(inputs(3, RowInput::Paused), now + 4 * RETRY);
    assert_eq!(written.take(), [State::Paused]);
    written.fail(true);
    publisher.publish(inputs(4, RowInput::Layer), now + 4 * RETRY);
    assert_eq!(written.take(), [State::Off]);
    assert_eq!(events(), failed, "the next run of failures");
}

/// The real file: created, replaced while a reader holds it, and left
/// without temporaries.
#[test]
fn the_status_file_is_replaced_whole() {
    let directory = std::env::temp_dir().join(format!(
        "openblade-function-row-status-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    let file = StatusFile::new(&directory, FUNCTION_ROW, 7);
    assert_eq!(
        file.path(),
        directory.join("function-row-status-7.json"),
        "the Tray reads this name"
    );
    let writer = StatusFile::new(&directory, FUNCTION_ROW, 7);
    let mut publisher = Publisher::new(
        Box::new(move |status| writer.write(status)),
        recorded_time,
        record,
    );
    events();
    let now = Instant::now();
    publisher.publish(inputs(1, RowInput::Row), now);
    let armed = std::fs::read_to_string(file.path()).unwrap();
    assert!(armed.contains("\"state\":6"), "{armed}");
    let reader = std::fs::File::open(file.path()).unwrap();
    publisher.publish(inputs(2, RowInput::Layer), now);
    drop(reader);
    let off = std::fs::read_to_string(file.path()).unwrap();
    assert!(off.contains("\"state\":0"), "{off}");
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
    assert_eq!(events(), []);
    std::fs::remove_dir_all(&directory).unwrap();
}
