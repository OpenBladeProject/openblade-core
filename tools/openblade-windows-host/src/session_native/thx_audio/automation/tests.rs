//! Failure and recovery around the automation, over the scripted helper and
//! session: foreground churn, the output, preference or status changing
//! during an application, a lost helper, the role stopping, and the pure
//! sources. The managed-recorded parity rows are in `vectors`.
use super::{
    super::{
        Cancel,
        dispatcher::{Dispatcher, Worker},
        helper::{HelperRequest, WorkerResult},
        operations::Operations,
        serve_endpoint,
        tests::{ScriptedAdmission, admission_from, helper_line, result_from},
        wire::{Request, Status},
    },
    vectors::{named, vectors},
    *,
};
use crate::session_native::service_client::{StatusObservation, StatusUpdate, SubscriptionInitial};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::pending,
    rc::Rc,
    time::Duration,
};
use tokio::time::sleep;

const ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
const UNCERTAIN: &str =
    "The THX helper timed out after a possible mutation. Read state before retrying.";
const HELPER_LOST: &str = "The THX helper exit could not be confirmed. THX audio remains blocked.";

/// The speakers as the helper reads them; `movie` once the movie preset is
/// selected and `spatial` with spatial audio on.
fn speakers(movie: bool, spatial: bool) -> Value {
    let gain = if movie { 2 } else { 0 };
    let bands: Vec<_> = [250, 500, 1000, 2000, 4000, 8000, 16000]
        .into_iter()
        .map(|frequency| json!({"frequencyHz": frequency, "gainDb": gain}))
        .collect();
    let presets: Vec<_> = ["game", "movie", "music", "voice", "custom"]
        .into_iter()
        .map(|id| json!({"id": id, "name": id}))
        .collect();
    json!({
        "endpoint": 0, "spatialEnabled": spatial, "equalizerEnabled": true,
        "selectedPresetId": if movie { "movie" } else { "music" }, "presets": presets,
        "equalizer": 0, "selectedNativeProfileId": null, "equalizerBands": bands,
        "factoryPresetCurves": [], "soundNormalization": {"enabled": false, "levelPercent": 55},
        "voiceClarity": {"enabled": true, "levelPercent": 35}, "applicationProfiles": 0,
        "applicationProfileCatalog": [], "applicationAutomationPaused": false,
        "systemEffectsDisabled": null
    })
}

fn confirmed(state: Value) -> WorkerResult {
    result_from(&json!({"status": 0, "availability": 4, "error": null, "state": state}))
}

fn failed(status: u8, availability: u8, error: &str) -> WorkerResult {
    result_from(
        &json!({"status": status, "availability": availability, "error": error, "state": null}),
    )
}

/// Game.exe's movie rule from the music preset: read, select, spatial.
fn movie_application() -> [WorkerResult; 3] {
    [
        confirmed(speakers(false, false)),
        confirmed(speakers(true, false)),
        confirmed(speakers(true, true)),
    ]
}

/// The helper client: scripted results, holding the `hold`-th request
/// (counting from zero) until its dispatch is canceled.
#[derive(Default)]
struct Helper {
    results: VecDeque<WorkerResult>,
    hold: Option<usize>,
    requests: Rc<RefCell<Vec<HelperRequest>>>,
}

impl Worker for Helper {
    async fn execute(&mut self, request: HelperRequest, cancel: &Cancel) -> WorkerResult {
        let index = {
            let mut requests = self.requests.borrow_mut();
            requests.push(request);
            requests.len() - 1
        };
        if self.hold == Some(index) {
            cancel.cancelled().await;
        }
        self.results
            .pop_front()
            .expect("the helper was not scripted")
    }
}

/// A change run on a numbered output check.
type Hook = (usize, Box<dyn FnOnce(&Session)>);

/// The session the controller checks before each request. `hooks` run on the
/// numbered output check (counting from one), as the active output, the
/// preference or the Service status change while an application runs.
#[derive(Default)]
struct Session {
    integration: Cell<bool>,
    output: Cell<Option<Endpoint>>,
    checks: Cell<usize>,
    hooks: RefCell<VecDeque<Hook>>,
}

impl Session {
    fn ready() -> Self {
        let session = Self::default();
        session.integration.set(true);
        session.output.set(Some(Endpoint::Speakers));
        session
    }

    fn on_check(&self, check: usize, hook: impl FnOnce(&Self) + 'static) {
        self.hooks.borrow_mut().push_back((check, Box::new(hook)));
    }
}

impl Environment for Session {
    fn active_session(&self) -> bool {
        true
    }

    async fn integration_enabled(&self) -> bool {
        self.integration.get()
    }

    async fn active_output(&self) -> Result<Option<Endpoint>, ()> {
        let check = self.checks.get() + 1;
        self.checks.set(check);
        let due = {
            let mut hooks = self.hooks.borrow_mut();
            let (due, rest): (VecDeque<_>, VecDeque<_>) =
                hooks.drain(..).partition(|(at, _)| *at == check);
            *hooks = rest;
            due
        };
        for (_, hook) in due {
            hook(self);
        }
        Ok(self.output.get())
    }
}

/// The automation over one dispatcher and the scripted helper, as `run`
/// wires them.
struct Rig {
    coordinator: Arc<Coordinator>,
    operations: Operations<ScriptedAdmission, Helper>,
    requests: Rc<RefCell<Vec<HelperRequest>>>,
    settings: Arc<ThxAudioProfile>,
}

impl Rig {
    fn new(results: impl IntoIterator<Item = WorkerResult>, hold: Option<usize>) -> Self {
        let admission = Arc::new(ScriptedAdmission::default());
        admission.set(Some(admission_from(
            &json!({"availability": 4, "error": null, "model": "RZ09-0581"}),
        )));
        let helper = Helper {
            results: results.into_iter().collect(),
            hold,
            requests: Rc::default(),
        };
        let requests = helper.requests.clone();
        let coordinator = Arc::new(Coordinator::default());
        let vectors = vectors();
        Self {
            operations: Operations::new(Dispatcher::new(admission, helper), coordinator.clone()),
            coordinator,
            requests,
            settings: named(&vectors, &json!("base")),
        }
    }

    /// Both opt-ins with the base settings, and `executable` on the speakers.
    fn ready(&self, executable: &str) {
        self.coordinator.set_integration_enabled(true);
        self.coordinator.observe(Some(self.settings.clone()));
        self.coordinator
            .observe_foreground(Some(executable), Some(Endpoint::Speakers));
    }

    /// Runs the due applications on this task to their end.
    async fn settle(&self, session: &Session) {
        self.coordinator
            .settle(async |target, cancel| {
                self.operations.automate(&target, session, &cancel).await
            })
            .await;
    }

    /// The helper requests so far, by operation.
    fn operations(&self) -> Vec<String> {
        self.requests
            .borrow()
            .iter()
            .map(|request| {
                let line: Value = serde_json::from_str(&helper_line(request)).unwrap();
                line["operation"].as_str().unwrap().to_owned()
            })
            .collect()
    }

    async fn explicit_read(&self) -> Status {
        let body = format!(r#"{{"operation":"read","version":2,"requestId":"{ID}","endpoint":0}}"#);
        let request = Request::parse(body.as_bytes()).unwrap();
        let (_sender, cancel) = Cancel::new();
        self.operations
            .dispatch(&request, &cancel)
            .await
            .unwrap()
            .status
    }
}

/// Polls `done` on the paused clock until it holds.
async fn until(done: impl Fn() -> bool) {
    for _ in 0..10_000 {
        if done() {
            return;
        }
        sleep(Duration::from_millis(1)).await;
    }
    panic!("the condition never held");
}

#[tokio::test]
async fn foreground_churn_applies_only_the_newest_destination_after_the_running_one() {
    let rig = Rig::new(
        [confirmed(speakers(false, false))]
            .into_iter()
            .chain(movie_application()),
        None,
    );
    let session = Session::ready();
    let coordinator = rig.coordinator.clone();
    // While notepad's read is checked, the foreground moves three times.
    session.on_check(1, move |_| {
        for executable in ["a.exe", "r5apex.exe", "game.exe"] {
            coordinator.observe_foreground(Some(executable), Some(Endpoint::Speakers));
        }
    });
    rig.ready("notepad.exe");
    rig.settle(&session).await;
    // Notepad's application finished uncanceled; then only game.exe applied.
    assert_eq!(
        rig.operations(),
        ["read", "read", "selectPreset", "setProperty"]
    );
    assert!(!rig.coordinator.is_paused());
}

#[tokio::test]
async fn an_output_change_before_a_write_submits_nothing_and_does_not_pause() {
    let rig = Rig::new([confirmed(speakers(false, false))], None);
    let session = Session::ready();
    session.on_check(2, |session| session.output.set(Some(Endpoint::Headphones)));
    rig.ready("game.exe");
    rig.settle(&session).await;
    assert_eq!(rig.operations(), ["read"]);
    assert!(!rig.coordinator.is_paused());
}

#[tokio::test]
async fn an_output_change_after_a_write_pauses_without_replay() {
    let rig = Rig::new(movie_application().into_iter().take(2), None);
    let session = Session::ready();
    session.on_check(3, |session| session.output.set(Some(Endpoint::Headphones)));
    rig.ready("game.exe");
    rig.settle(&session).await;
    assert_eq!(rig.operations(), ["read", "selectPreset"]);
    assert!(rig.coordinator.is_paused());
    // Later destinations wait for an explicit read.
    session.output.set(Some(Endpoint::Speakers));
    rig.coordinator
        .observe_foreground(Some("notepad.exe"), Some(Endpoint::Speakers));
    rig.settle(&session).await;
    assert_eq!(rig.operations().len(), 2);
}

#[tokio::test]
async fn a_preference_withdrawn_before_a_write_submits_nothing() {
    let rig = Rig::new([confirmed(speakers(false, false))], None);
    let session = Session::ready();
    // The fresh preference read before the write finds it off.
    session.on_check(1, |session| session.integration.set(false));
    rig.ready("game.exe");
    rig.settle(&session).await;
    assert_eq!(rig.operations(), ["read"]);
    assert!(!rig.coordinator.is_paused());
}

#[tokio::test]
async fn a_withdrawn_opt_in_cancels_the_application_and_a_new_one_applies_again() {
    let rig = Rig::new(
        [confirmed(speakers(false, false))]
            .into_iter()
            .chain(movie_application()),
        None,
    );
    let session = Session::ready();
    let coordinator = rig.coordinator.clone();
    // The integration preference turns off between the read and the write:
    // the destination is withdrawn and the application canceled.
    session.on_check(2, move |_| coordinator.set_integration_enabled(false));
    rig.ready("game.exe");
    rig.settle(&session).await;
    assert_eq!(rig.operations(), ["read"]);
    assert!(!rig.coordinator.is_paused());
    // A withdrawn destination is not an attempted one: turning it back on
    // applies it.
    rig.coordinator.set_integration_enabled(true);
    rig.settle(&session).await;
    assert_eq!(
        rig.operations(),
        ["read", "read", "selectPreset", "setProperty"]
    );
}

#[tokio::test(start_paused = true)]
async fn status_loss_during_an_automatic_write_pauses_and_nothing_is_replayed() {
    // The helper client reports a canceled write it may have submitted as
    // uncertain.
    let rig = Rig::new(
        [confirmed(speakers(false, false)), failed(3, 4, UNCERTAIN)],
        Some(1),
    );
    let session = Session::ready();
    rig.ready("game.exe");
    let script = async {
        until(|| rig.requests.borrow().len() == 2).await;
        // The Service status is lost (a reconnect) while the write runs.
        rig.coordinator.mark_unavailable();
        until(|| !rig.coordinator.snapshot().1).await;
        assert!(rig.coordinator.is_paused());
        // The status returns; the destination is not replayed while paused.
        rig.coordinator.observe(Some(rig.settings.clone()));
        rig.coordinator
            .observe_foreground(Some("game.exe"), Some(Endpoint::Speakers));
        sleep(Duration::from_secs(1)).await;
        rig.coordinator.retire();
    };
    let runner = rig
        .coordinator
        .run(async |target, cancel| rig.operations.automate(&target, &session, &cancel).await);
    tokio::join!(runner, script);
    assert_eq!(rig.operations(), ["read", "selectPreset"]);
}

#[tokio::test(start_paused = true)]
async fn status_loss_during_the_automatic_read_does_not_pause() {
    let rig = Rig::new(
        [failed(
            2,
            4,
            "The THX helper timed out while reading state.",
        )],
        Some(0),
    );
    let session = Session::ready();
    rig.ready("game.exe");
    let script = async {
        until(|| rig.requests.borrow().len() == 1).await;
        rig.coordinator.mark_unavailable();
        until(|| !rig.coordinator.snapshot().1).await;
        rig.coordinator.retire();
    };
    let runner = rig
        .coordinator
        .run(async |target, cancel| rig.operations.automate(&target, &session, &cancel).await);
    tokio::join!(runner, script);
    assert_eq!(rig.operations(), ["read"]);
    assert!(!rig.coordinator.is_paused());
}

#[tokio::test]
async fn a_lost_helper_during_an_automatic_write_pauses_until_a_confirmed_read() {
    let rig = Rig::new(
        [
            confirmed(speakers(false, false)),
            failed(3, 2, HELPER_LOST),
            failed(
                1,
                2,
                "A previous THX helper has not exited. THX audio remains blocked.",
            ),
            confirmed(speakers(false, false)),
        ],
        None,
    );
    let session = Session::ready();
    rig.ready("game.exe");
    rig.settle(&session).await;
    assert_eq!(rig.operations(), ["read", "selectPreset"]);
    assert!(rig.coordinator.is_paused());
    // Nothing applies while paused, and a refused explicit read keeps it.
    rig.coordinator
        .observe_foreground(Some("notepad.exe"), Some(Endpoint::Speakers));
    rig.settle(&session).await;
    assert_eq!(rig.explicit_read().await, Status::Unavailable);
    assert!(rig.coordinator.is_paused());
    // A confirmed explicit read resumes without replaying notepad.
    assert_eq!(rig.explicit_read().await, Status::Succeeded);
    assert!(!rig.coordinator.is_paused());
    rig.settle(&session).await;
    assert_eq!(rig.operations(), ["read", "selectPreset", "read", "read"]);
}

#[tokio::test(start_paused = true)]
async fn an_explicit_read_cancels_the_running_application_and_resolves_it() {
    let rig = Rig::new(
        [
            confirmed(speakers(false, false)),
            failed(3, 4, UNCERTAIN),
            confirmed(speakers(true, false)),
        ],
        Some(1),
    );
    let session = Session::ready();
    rig.ready("game.exe");
    let script = async {
        until(|| rig.requests.borrow().len() == 2).await;
        // The Tray's read waits for the application, which it canceled.
        assert_eq!(rig.explicit_read().await, Status::Succeeded);
        // The explicit read resolved the uncertainty the canceled write left.
        assert!(!rig.coordinator.is_paused());
        rig.coordinator.retire();
    };
    let runner = rig
        .coordinator
        .run(async |target, cancel| rig.operations.automate(&target, &session, &cancel).await);
    tokio::join!(runner, script);
    assert_eq!(rig.operations(), ["read", "selectPreset", "read"]);
}

#[tokio::test(start_paused = true)]
async fn stop_cancels_the_running_application_and_applies_nothing_after() {
    let rig = Rig::new(
        [confirmed(speakers(false, false)), failed(3, 4, UNCERTAIN)],
        Some(1),
    );
    let session = Session::ready();
    rig.ready("game.exe");
    let (signal, mut stop) = tokio::sync::watch::channel(false);
    let script = async {
        until(|| rig.requests.borrow().len() == 2).await;
        signal.send_replace(true);
    };
    let (result, ()) = tokio::join!(
        serve_endpoint(
            &mut stop,
            &rig.operations,
            &session,
            pending(),
            pending::<io::Result<tokio::io::DuplexStream>>,
            |_| Ok(()),
            || Ok(()),
        ),
        script,
    );
    result.unwrap();
    // Retired: a new destination is never applied.
    rig.coordinator
        .observe_foreground(Some("notepad.exe"), Some(Endpoint::Speakers));
    rig.settle(&session).await;
    assert_eq!(rig.operations(), ["read", "selectPreset"]);
}

#[tokio::test(start_paused = true)]
async fn a_source_failure_ends_the_role_and_retires_the_automation() {
    let rig = Rig::new([], None);
    let session = Session::ready();
    let (_signal, mut stop) = tokio::sync::watch::channel(false);
    let error = serve_endpoint(
        &mut stop,
        &rig.operations,
        &session,
        async { io::Error::other("the foreground hook failed") },
        pending::<io::Result<tokio::io::DuplexStream>>,
        |_| Ok(()),
        || Ok(()),
    )
    .await
    .unwrap_err();
    assert_eq!(error.to_string(), "the foreground hook failed");
    rig.ready("game.exe");
    rig.settle(&session).await;
    assert!(rig.operations().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_changed_destination_waits_for_the_running_application() {
    let coordinator = Coordinator::default();
    let rig = Rig::new([], None);
    coordinator.set_integration_enabled(true);
    coordinator.observe(Some(rig.settings.clone()));
    coordinator.observe_foreground(Some("game.exe"), Some(Endpoint::Speakers));
    let applied = RefCell::new(Vec::new());
    let canceled = Cell::new(false);
    let script = async {
        until(|| applied.borrow().len() == 1).await;
        coordinator.observe_foreground(Some("notepad.exe"), Some(Endpoint::Speakers));
        sleep(Duration::from_millis(10)).await;
        assert!(!canceled.get());
        until(|| applied.borrow().len() == 2).await;
        coordinator.retire();
    };
    let runner = coordinator.run(async |target: Arc<Target>, cancel: Cancel| {
        applied.borrow_mut().push(target.executable.clone());
        if applied.borrow().len() == 1 {
            tokio::select! {
                () = cancel.cancelled() => canceled.set(true),
                () = sleep(Duration::from_millis(100)) => {}
            }
        }
        Status::Succeeded
    });
    tokio::join!(runner, script);
    assert_eq!(*applied.borrow(), ["game.exe", "notepad.exe"]);
}

#[tokio::test(start_paused = true)]
async fn a_reset_waits_for_the_running_application_so_its_late_result_cannot_pause() {
    let coordinator = Coordinator::default();
    let rig = Rig::new([], None);
    coordinator.set_integration_enabled(true);
    coordinator.observe(Some(rig.settings.clone()));
    coordinator.observe_foreground(Some("game.exe"), Some(Endpoint::Speakers));
    let applied = Cell::new(0);
    let script = async {
        until(|| applied.get() == 1).await;
        coordinator.pause_for_manual_operation();
        // The explicit read succeeded while the canceled application is
        // still finishing; its late Indeterminate must not survive the reset,
        // which waits for it.
        coordinator.reset_after_explicit_read().await;
        sleep(Duration::from_millis(100)).await;
        assert!(!coordinator.is_paused());
        coordinator.retire();
    };
    let runner = coordinator.run(async |_, cancel: Cancel| {
        applied.set(applied.get() + 1);
        cancel.cancelled().await;
        sleep(Duration::from_millis(50)).await;
        Status::Indeterminate
    });
    tokio::join!(runner, script);
    // Reading is reconciliation, not consent to replay.
    assert_eq!(applied.get(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_reset_overtaken_by_another_manual_operation_stays_paused() {
    let coordinator = Coordinator::default();
    let rig = Rig::new([], None);
    coordinator.set_integration_enabled(true);
    coordinator.observe(Some(rig.settings.clone()));
    coordinator.observe_foreground(Some("game.exe"), Some(Endpoint::Speakers));
    let applied = Cell::new(0);
    let script = async {
        until(|| applied.get() == 1).await;
        coordinator.pause_for_manual_operation();
        let reset = coordinator.reset_after_explicit_read();
        let overtake = async {
            sleep(Duration::from_millis(10)).await;
            coordinator.pause_for_manual_operation();
        };
        tokio::join!(reset, overtake);
        assert!(coordinator.is_paused());
        coordinator.retire();
    };
    let runner = coordinator.run(async |_, cancel: Cancel| {
        applied.set(applied.get() + 1);
        cancel.cancelled().await;
        sleep(Duration::from_millis(50)).await;
        Status::Failed
    });
    tokio::join!(runner, script);
    assert_eq!(applied.get(), 1);
}

#[test]
fn published_statuses_follow_the_managed_loop() {
    use crate::session_native::service_client::tests::fixture_initial;
    let automation = Automation::new();
    let (_streams, initial) = fixture_initial().unwrap();
    // The fixture's unverified status applies nothing, and is accepted.
    publish_status(&automation, &StatusUpdate::Opened(initial), || Ok(())).unwrap();
    publish_status(&automation, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    // A lost Origin refuses the status.
    let error = publish_status(
        &automation,
        &StatusUpdate::Opened(fixture_initial().unwrap().1),
        || Err(io::Error::from(io::ErrorKind::PermissionDenied)),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn a_refused_status_withdraws_the_destination() {
    use crate::session_native::service_client::tests::fixture_initial;
    let automation = Automation::new();
    let coordinator = automation.coordinator().clone();
    let settings = named(&vectors(), &json!("base"));
    coordinator.set_integration_enabled(true);
    coordinator.observe(Some(settings));
    coordinator.observe_foreground(Some("game.exe"), Some(Endpoint::Speakers));
    let error = publish_status(
        &automation,
        &StatusUpdate::Opened(fixture_initial().unwrap().1),
        || Err(io::Error::from(io::ErrorKind::PermissionDenied)),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    let applied = Cell::new(0);
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(coordinator.settle(async |_, _| {
            applied.set(applied.get() + 1);
            Status::Succeeded
        }));
    assert_eq!(applied.get(), 0);
}

#[test]
fn repeated_statuses_keep_one_decoded_settings_value() {
    let vectors = vectors();
    let wire = &vectors["statuses"][0]["wire"];
    let mut projection = Projection::default();
    let first = projection.settings(snapshot_of(wire).thx_audio_automation());
    let second = projection.settings(snapshot_of(wire).thx_audio_automation());
    assert!(Arc::ptr_eq(&first.unwrap(), &second.unwrap()));
}

fn snapshot_of(wire: &Value) -> crate::service_status::Snapshot {
    super::vectors::snapshot(wire)
}

#[test]
fn the_foreground_executable_is_the_path_s_file_name() {
    assert_eq!(
        output::executable_name(r"C:\Games\Apex\r5apex.exe"),
        Some("r5apex.exe")
    );
    assert_eq!(
        output::executable_name("C:/Games/game.exe"),
        Some("game.exe")
    );
    assert_eq!(output::executable_name("game.exe"), Some("game.exe"));
    assert_eq!(
        output::executable_name(r"C:\Windows\System32\applicationframehost.EXE"),
        None
    );
    assert_eq!(output::executable_name(r"C:\Games\"), None);
    assert_eq!(output::executable_name(r"C:\Games\ "), None);
}

#[test]
fn the_preference_watch_reports_changes_and_failed_reads() {
    let directory =
        std::env::temp_dir().join(format!("openblade-thx-preference-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("preferences.json");
    let _ = std::fs::remove_file(&path);
    let mut watch = preference::Watch::default();
    // A missing file is the default, reported once.
    assert_eq!(watch.poll(&path), Some(false));
    assert_eq!(watch.poll(&path), None);
    std::fs::write(&path, br#"{"thxAudioIntegrationEnabled":true}"#).unwrap();
    assert_eq!(watch.poll(&path), Some(true));
    assert_eq!(watch.poll(&path), None);
    assert!(preference::read(&path));
    std::fs::write(&path, br#"{"thxAudioIntegrationEnabled":false,"x":1}"#).unwrap();
    assert_eq!(watch.poll(&path), Some(false));
    std::fs::remove_file(&path).unwrap();
    assert_eq!(watch.poll(&path), Some(false));
    // A path that cannot be read as a file is reported off on every poll.
    std::fs::create_dir(&path).unwrap();
    assert_eq!(watch.poll(&path), Some(false));
    assert_eq!(watch.poll(&path), Some(false));
    assert!(!preference::read(&path));
    std::fs::remove_dir_all(&directory).unwrap();
}

/// What the controller's fresh read and a first watch poll report for a
/// preference file holding `content` (`None` removes it).
fn read_and_poll(path: &std::path::Path, content: Option<&[u8]>) -> (bool, Option<bool>) {
    match content {
        Some(content) => std::fs::write(path, content).unwrap(),
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
    (
        preference::read(path),
        preference::Watch::default().poll(path),
    )
}

fn preference_scratch(name: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "openblade-thx-preference-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

/// The controller binds the whole record (`LoadAsync`) and the watch only
/// the input members (`PreferencesObserved`), as their managed reads do.
#[test]
fn a_member_that_does_not_bind_turns_the_preference_off_where_managed_does() {
    let directory = preference_scratch("bind");
    let path = directory.join("preferences.json");
    for (content, expected) in [
        (r#"{"thxAudioIntegrationEnabled":true}"#, (true, Some(true))),
        (
            r#"{"thxAudioIntegrationEnabled":true,"theme":"Purple"}"#,
            (false, Some(true)),
        ),
        (
            r#"{"thxAudioIntegrationEnabled":true,"notifications":{"x":1,"AppUpdatesEnabled":1}}"#,
            (false, Some(true)),
        ),
        (
            r#"{"thxAudioIntegrationEnabled":true,"snapTapEnabled":"yes"}"#,
            (false, Some(false)),
        ),
        (
            r#"{"thxAudioIntegrationEnabled":true,"specialKeyBindings":[null],"x":1}"#,
            (true, Some(false)),
        ),
        (
            r#"{"thxAudioIntegrationEnabled":true,"trayDashboard":{"schemaVersion":3,"controls":5}}"#,
            (true, Some(true)),
        ),
    ] {
        assert_eq!(
            read_and_poll(&path, Some(content.as_bytes())),
            expected,
            "{content}"
        );
    }
    std::fs::remove_dir_all(&directory).unwrap();
}

/// Every row of the shared preference vectors through the controller's read,
/// which managed makes with `LoadAsync`, and the watch, which follows
/// `SpecialKeyBindingSource.PreferencesObserved`: the observed integration,
/// or off for a failed read.
#[test]
fn the_controller_and_the_watch_read_every_shared_vector_as_managed_does() {
    let directory = preference_scratch("vectors");
    let path = directory.join("preferences.json");
    let mut differences = Vec::new();
    for (row, content) in crate::session_native::ui_preferences::tests::rows() {
        let observed = row["source"] == "read" && row["observedThx"] == true;
        let expected = (row["thx"].as_bool().unwrap(), Some(observed));
        let actual = read_and_poll(&path, content.as_deref());
        if actual != expected {
            differences.push(format!("{}: {expected:?}, read {actual:?}", row["case"]));
        }
    }
    std::fs::remove_dir_all(&directory).unwrap();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[tokio::test]
async fn a_destination_changed_during_an_uncertain_application_waits_for_an_explicit_read() {
    let coordinator = Coordinator::default();
    let rig = Rig::new([], None);
    coordinator.set_integration_enabled(true);
    coordinator.observe(Some(rig.settings.clone()));
    coordinator.observe_foreground(Some("game.exe"), Some(Endpoint::Speakers));
    let applied = RefCell::new(Vec::new());
    coordinator
        .settle(async |target: Arc<Target>, _| {
            applied.borrow_mut().push(target.executable.clone());
            // The foreground moves on while this application is uncertain.
            coordinator.observe_foreground(Some("notepad.exe"), Some(Endpoint::Speakers));
            Status::Indeterminate
        })
        .await;
    assert_eq!(*applied.borrow(), ["game.exe"]);
    assert!(coordinator.is_paused());
}

#[tokio::test(start_paused = true)]
async fn an_application_canceled_while_it_waits_for_the_dispatcher_is_uncertain() {
    // An explicit Connect holds the dispatcher in the helper until released.
    let rig = Rig::new(
        [failed(
            2,
            4,
            "The THX helper timed out while reading state.",
        )],
        Some(0),
    );
    let session = Session::ready();
    let (release, cancel) = Cancel::new();
    let connect = async {
        let body =
            format!(r#"{{"operation":"connect","version":2,"requestId":"{ID}","endpoint":0}}"#);
        let request = Request::parse(body.as_bytes()).unwrap();
        rig.operations.dispatch(&request, &cancel).await.unwrap()
    };
    let script = async {
        until(|| rig.requests.borrow().len() == 1).await;
        rig.ready("game.exe");
        until(|| rig.coordinator.snapshot().1).await;
        sleep(Duration::from_millis(10)).await;
        // The status is lost while the application waits for the dispatcher:
        // it is canceled at once, and managed reads the canceled gate wait as
        // Indeterminate.
        rig.coordinator.mark_unavailable();
        until(|| !rig.coordinator.snapshot().1).await;
        assert!(rig.coordinator.is_paused());
        assert_eq!(rig.operations(), ["read"]);
        release.send_replace(true);
    };
    let runner = async {
        rig.coordinator
            .run(async |target, cancel| rig.operations.automate(&target, &session, &cancel).await)
            .await;
    };
    let retire = async {
        script.await;
        rig.coordinator.retire();
    };
    let (response, (), ()) = tokio::join!(connect, retire, runner);
    assert_eq!(response.status, Status::Failed);
}

#[tokio::test(start_paused = true)]
async fn a_fatal_endpoint_error_ends_the_role_and_retires_the_automation() {
    let rig = Rig::new([], None);
    let session = Session::ready();
    let (_signal, mut stop) = tokio::sync::watch::channel(false);
    let served = serve_endpoint(
        &mut stop,
        &rig.operations,
        &session,
        pending(),
        || async { Err::<tokio::io::DuplexStream, _>(io::Error::other("the listener failed")) },
        |_| Ok(()),
        || Ok(()),
    );
    let result = tokio::time::timeout(Duration::from_secs(60), served)
        .await
        .expect("the role did not end");
    assert!(result.is_err());
    rig.ready("game.exe");
    rig.settle(&session).await;
    assert!(rig.operations().is_empty());
}

#[tokio::test(start_paused = true)]
async fn sources_that_end_without_reporting_a_failure_fail_the_role() {
    // A panicking sources thread drops its report unsent.
    let (report, ended) = tokio::sync::oneshot::channel::<io::Error>();
    drop(report);
    let ended = tokio::time::timeout(Duration::from_secs(60), sources_failure(ended))
        .await
        .expect("the role waited for sources that had ended");
    assert_eq!(ended.kind(), io::ErrorKind::Other);
    let (report, failed) = tokio::sync::oneshot::channel();
    report
        .send(io::Error::from(io::ErrorKind::BrokenPipe))
        .unwrap();
    assert_eq!(
        sources_failure(failed).await.kind(),
        io::ErrorKind::BrokenPipe
    );
}

/// The admitted status of the managed vectors, received at `received_at`.
fn admitted(received_at: tokio::time::Instant) -> StatusObservation {
    StatusObservation::received(snapshot_of(&vectors()["statuses"][0]["wire"]), received_at)
}

fn stale() -> tokio::time::Instant {
    tokio::time::Instant::now()
        .checked_sub(Duration::from_secs(3))
        .unwrap()
}

/// Whether game.exe on the speakers, with the preference on, is applied.
fn applies(automation: &Automation) -> bool {
    let coordinator = automation.coordinator();
    coordinator.set_integration_enabled(true);
    coordinator.observe_foreground(Some("game.exe"), Some(Endpoint::Speakers));
    let applied = Cell::new(false);
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(coordinator.settle(async |_, _| {
            applied.set(true);
            Status::Succeeded
        }));
    applied.get()
}

#[test]
fn fresh_verified_statuses_apply_and_a_reconnect_withdraws_them() {
    let now = tokio::time::Instant::now;
    let opened = Automation::new();
    let initial = StatusUpdate::Opened(SubscriptionInitial::of(admitted(now())));
    publish_status(&opened, &initial, || Ok(())).unwrap();
    assert!(applies(&opened));
    let event = Automation::new();
    publish_status(&event, &StatusUpdate::Event(admitted(now())), || Ok(())).unwrap();
    assert!(applies(&event));
    let reconnected = Automation::new();
    publish_status(&reconnected, &StatusUpdate::Event(admitted(now())), || {
        Ok(())
    })
    .unwrap();
    publish_status(&reconnected, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    assert!(!applies(&reconnected));
}

#[test]
fn stale_or_unverified_statuses_are_refused() {
    let updates = [
        (
            StatusUpdate::Opened(SubscriptionInitial::of(admitted(stale()))),
            io::ErrorKind::TimedOut,
            true,
        ),
        (
            StatusUpdate::Event(admitted(stale())),
            io::ErrorKind::TimedOut,
            true,
        ),
        (
            StatusUpdate::Event(admitted(tokio::time::Instant::now())),
            io::ErrorKind::PermissionDenied,
            false,
        ),
    ];
    for (update, kind, origin) in updates {
        let automation = Automation::new();
        let verify = || {
            if origin {
                Ok(())
            } else {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            }
        };
        let error = publish_status(&automation, &update, verify).unwrap_err();
        assert_eq!(error.kind(), kind);
        assert!(!applies(&automation));
    }
}

#[tokio::test]
async fn an_application_sends_nothing_while_an_explicit_write_is_uncertain() {
    let rig = Rig::new(
        [confirmed(speakers(false, false)), failed(3, 4, UNCERTAIN)],
        None,
    );
    assert_eq!(rig.explicit_read().await, Status::Succeeded);
    let body = format!(
        r#"{{"operation":"setSpatial","version":2,"requestId":"{ID}","endpoint":0,"enabled":true}}"#
    );
    let write = Request::parse(body.as_bytes()).unwrap();
    let (_sender, cancel) = Cancel::new();
    let response = rig.operations.dispatch(&write, &cancel).await.unwrap();
    assert_eq!(response.status, Status::Indeterminate);
    assert_eq!(rig.operations(), ["read", "setProperty"]);
    // An application due elsewhere reaches the paused dispatcher through the
    // production path: its read is automatic, so the dispatcher refuses it
    // where an explicit read would have resolved the pause.
    let coordinator = Coordinator::default();
    coordinator.set_integration_enabled(true);
    coordinator.observe(Some(rig.settings.clone()));
    coordinator.observe_foreground(Some("game.exe"), Some(Endpoint::Speakers));
    let session = Session::ready();
    let status = RefCell::new(None);
    coordinator
        .settle(async |target, cancel| {
            let applied = rig.operations.automate(&target, &session, &cancel).await;
            *status.borrow_mut() = Some(applied);
            applied
        })
        .await;
    assert_eq!(*status.borrow(), Some(Status::Unavailable));
    assert_eq!(rig.operations(), ["read", "setProperty"]);
}
