use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::sync_channel,
    },
    time::{Duration, Instant},
};

use openblade_domain::function_row::{
    Action, Actions, Backend, Device, Lifecycle, Observation, Phase, PrimaryMode, Status, Stroke,
    WindowsHook,
};
use openblade_platform_windows::{
    agent_diagnostics::{Event, FunctionRowNotice},
    function_row_hook::{HookError, LayerObservation, MessageLoopError, StartupAdmission},
};
use serde_json::{Value, json};
use tokio::sync::watch;

use super::{
    Retire, Signals, Timing,
    admission::{Admission, DriverMode, LEASE, Projection, Sink, publish_status},
    effects,
    host::{
        Hooks, RETRY, Retirement, Running, Settle, Supervisor, after_prime, note_input,
        prime_signal,
    },
    ownership::{Guard, JournalGuard, Ownership},
    preference::{FilePreference, Preference, Unreadable, parse},
    serve,
};
use crate::{
    service_status::Snapshot,
    session_native::{
        function_key::{FunctionKey, Reader},
        input_owner::RowHooks,
        service_client::{StatusUpdate, SubscriptionInitial},
    },
};

mod effect_tests;
mod handoff;
#[cfg(openblade_function_row_refresh)]
mod refresh;
mod status;
mod vectors;

const FRAMES: &[u8] = include_bytes!("../../../tests/fixtures/get-status-v94.frames");

/// The managed v94 fixture status with the given members replaced (`None`
/// removes one).
pub(super) fn status(members: &[(&str, Option<Value>)]) -> Value {
    let request = i32::from_le_bytes(FRAMES[..4].try_into().unwrap()) as usize;
    let mut frame: Value = serde_json::from_slice(&FRAMES[4 + request + 4..]).unwrap();
    let status = frame["status"].as_object_mut().unwrap();
    for (name, value) in members {
        match value {
            Some(value) => status.insert((*name).into(), value.clone()),
            None => status.remove(*name),
        };
    }
    frame["status"].take()
}

pub(super) fn snapshot(members: &[(&str, Option<Value>)]) -> Snapshot {
    serde_json::from_value(status(members)).unwrap()
}

fn verified(model: &str, driver: Value, primary: Value) -> Snapshot {
    snapshot(&[
        ("deviceVerified", Some(json!(true))),
        ("firmware", Some(firmware(model))),
        ("keyboardDriverModeActive", Some(driver)),
        ("functionKeyPrimary", Some(primary)),
    ])
}

fn firmware(model: &str) -> Value {
    json!({"biosVersion": "4.00", "ecVersion": "1", "mcuVersion": "1", "vbiosVersion": "1",
        "modelNumber": model, "vbiosGpuName": "Unavailable",
        "thunderboltFirmwareVersion": "Unavailable", "touchpadFirmwareVersion": "Unavailable",
        "thunderboltFirmwareAccess": null, "touchpadFirmwareAccess": null})
}

fn initial() -> SubscriptionInitial {
    crate::session_native::service_client::tests::fixture_initial()
        .unwrap()
        .1
}

fn event(snapshot: Snapshot) -> StatusUpdate {
    let mut observation = initial().into_observation();
    observation.snapshot = snapshot;
    StatusUpdate::Event(observation)
}

// ---- Status projection ----

#[test]
fn driver_mode_primary_and_device_are_parsed_strictly() {
    for (value, expected) in [
        (Some(json!(true)), DriverMode::Active),
        (Some(json!(false)), DriverMode::Inactive),
        (Some(Value::Null), DriverMode::Unknown),
        (None, DriverMode::Unknown),
        (Some(json!("true")), DriverMode::Unknown),
        (Some(json!(1)), DriverMode::Unknown),
        (Some(json!({})), DriverMode::Unknown),
    ] {
        let members = [
            ("deviceVerified", Some(json!(true))),
            ("keyboardDriverModeActive", value.clone()),
        ];
        assert_eq!(
            Projection::of(&snapshot(&members)).driver_mode,
            expected,
            "{value:?}"
        );
    }
    for (value, expected) in [
        (Some(json!(0)), Some(PrimaryMode::FunctionKeys)),
        (Some(json!(1)), Some(PrimaryMode::MultimediaKeys)),
        (Some(json!(2)), None),
        (Some(json!(-1)), None),
        (Some(json!(1.5)), None),
        (Some(json!("1")), None),
        (Some(json!("MultimediaKeys")), None),
        (Some(Value::Null), None),
        (None, None),
    ] {
        let members = [
            ("deviceVerified", Some(json!(true))),
            ("functionKeyPrimary", value.clone()),
        ];
        assert_eq!(
            Projection::of(&snapshot(&members)).primary,
            expected,
            "{value:?}"
        );
    }
    // Managed resets both while the laptop is unverified.
    let unverified = Projection::of(&snapshot(&[
        ("deviceVerified", Some(json!(false))),
        ("firmware", Some(firmware("RZ09-0581"))),
        ("keyboardDriverModeActive", Some(json!(true))),
        ("functionKeyPrimary", Some(json!(1))),
    ]));
    assert_eq!(
        unverified,
        Projection {
            device: None,
            driver_mode: DriverMode::Unknown,
            primary: None,
            layer: None,
            #[cfg(feature = "agent-snap-tap-driver-v1")]
            host_row: None,
            service: effects::Served::default(),
        }
    );
    let device = |members: &[(&str, Option<Value>)]| Projection::of(&snapshot(members)).device;
    for (model, expected) in [
        ("RZ09-0581", Device::Rz09_0581),
        ("RZ09-0528", Device::Rz09_0528),
    ] {
        assert_eq!(
            device(&[
                ("deviceVerified", Some(json!(true))),
                ("firmware", Some(firmware(model)))
            ]),
            Some(expected)
        );
    }
    for members in [
        // Unverified: managed classifies no input device.
        vec![
            ("deviceVerified", Some(json!(false))),
            ("firmware", Some(firmware("RZ09-0581"))),
        ],
        vec![
            ("deviceVerified", Some(json!(false))),
            ("firmware", Some(firmware("RZ09-0528"))),
        ],
        // RZ09-0484's Windows-hook function row reads its own Fn reports
        // (managed `Blade18DefaultFnInputState`), which is not ported.
        vec![
            ("deviceVerified", Some(json!(true))),
            ("firmware", Some(firmware("RZ09-0484"))),
        ],
        vec![
            ("deviceVerified", Some(json!(true))),
            ("firmware", Some(firmware("rz09-0581"))),
        ],
        vec![("deviceVerified", Some(json!(true))), ("firmware", None)],
        vec![
            ("deviceVerified", Some(json!(true))),
            ("firmware", Some(Value::Null)),
        ],
        vec![
            ("deviceVerified", Some(json!(true))),
            ("firmware", Some(json!({"modelNumber": 581}))),
        ],
    ] {
        assert_eq!(device(&members), None, "{members:?}");
    }
}

// ---- Admission ----

#[derive(Clone, Debug, PartialEq)]
enum Published {
    Observation(Observation, Instant),
    Invalidated,
}

/// What the layer's half of the sink received.
#[derive(Clone, Debug, PartialEq)]
enum Layer {
    Observation(LayerObservation, Instant),
    FnReset,
}

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<Published>>>, Arc<Mutex<Vec<Layer>>>);

impl Recorder {
    fn layer(&self) -> Vec<Layer> {
        std::mem::take(&mut self.1.lock().unwrap())
    }
    fn take(&self) -> Vec<Published> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
    fn last(&self) -> Option<Published> {
        self.0.lock().unwrap().last().cloned()
    }
}

impl Sink for Recorder {
    fn publish(&self, observation: Observation, valid_until: Instant) {
        self.0
            .lock()
            .unwrap()
            .push(Published::Observation(observation, valid_until));
    }
    fn invalidate(&self) {
        self.0.lock().unwrap().push(Published::Invalidated);
    }
    fn publish_layer(&self, observation: LayerObservation, valid_until: Instant) {
        self.1
            .lock()
            .unwrap()
            .push(Layer::Observation(observation, valid_until));
    }
    fn reset_layer_fn(&self) {
        self.1.lock().unwrap().push(Layer::FnReset);
    }
}

/// An attached admission whose effects can perform every action, so the
/// policy's other conditions decide.
fn attached() -> (Admission, Recorder) {
    let (admission, recorder) = attached_performing(Actions::ALL);
    (Arc::into_inner(admission).unwrap(), recorder)
}

fn attached_performing(performable: Actions) -> (Arc<Admission>, Recorder) {
    let admission = Arc::new(Admission::default());
    let recorder = Recorder::default();
    admission.set_performable(performable);
    admission.attach(Box::new(recorder.clone()));
    recorder.take();
    (admission, recorder)
}

const MEDIA_ROW: [u16; 12] = [
    0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58,
];

/// Every fresh press under this observation passes through.
fn passes_every_key(observation: Observation) -> bool {
    MEDIA_ROW.iter().all(|&scan_code| {
        let mut policy = WindowsHook::default();
        let decision = policy.handle(
            Stroke {
                scan_code,
                down: true,
            },
            false,
            observation,
        );
        !decision.suppress && decision.event.is_none()
    })
}

#[test]
fn unknown_inactive_or_unselected_admission_passes_every_key_through() {
    let now = Instant::now();
    for driver in [json!(null), json!(false), json!("true")] {
        let (admission, recorder) = attached();
        admission.select(Some(Backend::WindowsHook));
        admission.observe_fn(Some(false));
        admission.observe(
            &verified("RZ09-0581", driver.clone(), json!(1)),
            now + LEASE,
        );
        let Some(Published::Observation(observation, _)) = recorder.last() else {
            panic!("published");
        };
        assert!(passes_every_key(observation), "{driver}");
    }
    // Confirmed Driver mode without the selected backend, Fn or primary mode.
    let (admission, recorder) = attached();
    admission.observe_fn(Some(false));
    admission.observe(&verified("RZ09-0581", json!(true), json!(1)), now + LEASE);
    let Some(Published::Observation(observation, _)) = recorder.last() else {
        panic!("published");
    };
    assert!(passes_every_key(observation));
    admission.select(Some(Backend::WindowsHook));
    admission.observe_fn(None);
    let Some(Published::Observation(observation, _)) = recorder.last() else {
        panic!("published");
    };
    assert!(passes_every_key(observation));
    admission.observe_fn(Some(false));
    admission.observe(
        &verified("RZ09-0581", json!(true), Value::Null),
        now + LEASE,
    );
    let Some(Published::Observation(observation, _)) = recorder.last() else {
        panic!("published");
    };
    assert!(passes_every_key(observation));
}

#[test]
fn no_press_is_admitted_while_fn_is_unknown() {
    // Fn is unknown until the observer reports it, whatever the status says.
    let now = Instant::now();
    for model in ["RZ09-0581", "RZ09-0528", "RZ09-0484"] {
        for driver in [json!(true), json!(false), json!(null)] {
            for primary in [json!(0), json!(1), json!(null)] {
                let (admission, recorder) = attached();
                admission.select(Some(Backend::WindowsHook));
                admission.observe(
                    &verified(model, driver.clone(), primary.clone()),
                    now + LEASE,
                );
                let Some(Published::Observation(observation, _)) = recorder.last() else {
                    panic!("published");
                };
                assert_eq!(observation.fn_pressed, None);
                assert!(passes_every_key(observation));
            }
        }
    }
}

#[test]
fn active_driver_mode_admits_the_rz09_0581_and_rz09_0528_decisions() {
    for (model, device) in [
        ("RZ09-0581", Device::Rz09_0581),
        ("RZ09-0528", Device::Rz09_0528),
    ] {
        active_driver_mode_admits(model, device);
    }
}

fn active_driver_mode_admits(model: &str, device: Device) {
    let now = Instant::now();
    let (admission, recorder) = attached();
    admission.select(Some(Backend::WindowsHook));
    admission.observe_fn(Some(false));
    admission.observe(&verified(model, json!(true), json!(1)), now + LEASE);
    assert!(admission.admits_install(now));
    let Some(Published::Observation(observation, until)) = recorder.last() else {
        panic!("published");
    };
    assert_eq!(until, now + LEASE);
    assert_eq!(
        observation,
        Observation {
            exact_device: Some(device),
            selected_backend: Some(Backend::WindowsHook),
            status: Status::FirmwareDriverMode { active: true },
            fn_pressed: Some(false),
            primary_mode: Some(PrimaryMode::MultimediaKeys),
            lifecycle: Lifecycle::Active,
            performable: Actions::ALL,
        }
    );
    let mut policy = WindowsHook::default();
    let down = policy.handle(
        Stroke {
            scan_code: 0x3c,
            down: true,
        },
        false,
        observation,
    );
    assert!(down.suppress);
    assert_eq!(down.event.unwrap().action, Action::VolumeDown);
    assert_eq!(down.event.unwrap().phase, Phase::Down);
    // Fn held in multimedia mode is the F-key layer.
    admission.observe_fn(Some(true));
    let Some(Published::Observation(observation, _)) = recorder.last() else {
        panic!("published");
    };
    assert!(passes_every_key(observation));

    // The same status from RZ09-0484 names no admitted device.
    admission.observe_fn(Some(false));
    admission.observe(&verified("RZ09-0484", json!(true), json!(1)), now + LEASE);
    let Some(Published::Observation(observation, _)) = recorder.last() else {
        panic!("published");
    };
    assert_eq!(observation.exact_device, None);
    assert!(passes_every_key(observation));
    assert!(!admission.admits_install(now));
}

#[test]
fn reconnect_origin_loss_and_stale_status_invalidate() {
    let (admission, recorder) = attached();
    let current = event(verified("RZ09-0581", json!(true), json!(1)));
    publish_status(&admission, &current, || Ok(())).unwrap();
    assert!(matches!(recorder.last(), Some(Published::Observation(..))));
    assert!(admission.admits_install(Instant::now()));

    publish_status(&admission, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    assert_eq!(recorder.last(), Some(Published::Invalidated));
    assert!(!admission.admits_install(Instant::now()));
    // A renewal cannot revive what a reconnect made unknown.
    admission.renew(Instant::now());
    assert_eq!(recorder.last(), Some(Published::Invalidated));

    publish_status(&admission, &current, || Ok(())).unwrap();
    let error = publish_status(&admission, &current, || {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "origin lost",
        ))
    })
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(recorder.last(), Some(Published::Invalidated));

    // A new subscription's initial status is admitted again on its own.
    let mut opened = initial();
    publish_status(&admission, &StatusUpdate::Opened(opened), || Ok(())).unwrap();
    // The fixture status is unverified: published, but names no device.
    let Some(Published::Observation(observation, _)) = recorder.last() else {
        panic!("published");
    };
    assert_eq!(observation.exact_device, None);

    opened = initial();
    // Real time: the observation clock is not paused outside a runtime.
    std::thread::sleep(Duration::from_millis(2100));
    let error = publish_status(&admission, &StatusUpdate::Opened(opened), || Ok(())).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    assert_eq!(recorder.last(), Some(Published::Invalidated));
}

#[test]
fn freshness_bounds_the_admission_and_renewal_extends_only_a_known_status() {
    let start = Instant::now();
    let (admission, recorder) = attached();
    let projection = verified("RZ09-0581", json!(true), json!(1));
    admission.observe(&projection, start + Duration::from_millis(10));
    assert!(admission.admits_install(start));
    // Expired: the hook reads UNKNOWN after this instant, and no install starts.
    assert!(!admission.admits_install(start + Duration::from_millis(10)));
    admission.renew(start + Duration::from_millis(5));
    assert_eq!(
        recorder.last(),
        Some(Published::Observation(
            Projection::of(&projection).observation(None, None, Actions::ALL),
            start + Duration::from_millis(5) + LEASE
        ))
    );
    // A renewal never shortens the lease.
    recorder.take();
    admission.renew(start);
    assert!(recorder.take().is_empty());
    // Absent status: nothing to renew, and a detached admission publishes nothing.
    admission.invalidate();
    admission.detach();
    recorder.take();
    admission.observe(&projection, start + LEASE);
    assert!(recorder.take().is_empty());
}

// ---- Supervisor ----

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
}

fn record(event: Event) {
    EVENTS.with(|events| events.borrow_mut().push(event));
}

fn events() -> Vec<Event> {
    EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()))
}

fn ignore(_: Event) {}

#[derive(Default)]
struct HookState {
    starts: Vec<StartupAdmission>,
    stops: usize,
    finished: bool,
    retirement: Option<Retirement>,
    start_error: bool,
    /// The run's hook is not installed yet, or takes no new press.
    not_serving: bool,
    /// What the hook last received when it was asked to stop.
    at_stop: Vec<Option<Published>>,
    /// The run's hook is gone with no key held, and what settling it returns.
    settle: Option<bool>,
    settled: usize,
    /// An input is still down, or another desktop has the input.
    down: bool,
}

#[derive(Clone, Default)]
struct FakeHooks(Arc<Mutex<HookState>>, Recorder);

struct FakeRunning(Arc<Mutex<HookState>>, Recorder);

impl Hooks for FakeHooks {
    type Running = FakeRunning;
    fn start(
        &mut self,
        startup: StartupAdmission,
        admission: &Admission,
    ) -> std::io::Result<FakeRunning> {
        let mut state = self.0.lock().unwrap();
        if state.start_error {
            return Err(std::io::Error::other("spawn failed"));
        }
        state.starts.push(startup);
        state.finished = false;
        admission.attach(Box::new(self.1.clone()));
        Ok(FakeRunning(Arc::clone(&self.0), self.1.clone()))
    }
    fn inputs_released(&self) -> bool {
        !self.0.lock().unwrap().down
    }
}

impl Running for FakeRunning {
    fn stop(&self) {
        let mut state = self.0.lock().unwrap();
        state.stops += 1;
        state.at_stop.push(self.1.last());
    }
    fn serving(&self) -> bool {
        !self.0.lock().unwrap().not_serving
    }
    fn finished(&self) -> bool {
        self.0.lock().unwrap().finished
    }
    fn join(self) -> (Retirement, Option<Settle>) {
        let mut state = self.0.lock().unwrap();
        let retirement = state.retirement.take().unwrap_or(Retirement {
            clean: true,
            error: None,
        });
        let settle = state.settle.map(|result| {
            let hooks = Arc::clone(&self.0);
            Box::new(move || {
                hooks.lock().unwrap().settled += 1;
                result
            }) as Settle
        });
        (retirement, settle)
    }
}

#[derive(Clone)]
struct Scripted<T>(Arc<Mutex<T>>);

impl Preference for Scripted<Option<Backend>> {
    fn poll(&mut self, _: Instant) -> Option<Backend> {
        *self.0.lock().unwrap()
    }
}

impl Guard for Scripted<Ownership> {
    fn inspect(&mut self) -> Ownership {
        *self.0.lock().unwrap()
    }
}

struct Rig {
    hooks: FakeHooks,
    preference: Scripted<Option<Backend>>,
    journal: Scripted<Ownership>,
    admission: Arc<Admission>,
    rows: &'static RowHooks,
}

type FakeSupervisor =
    Supervisor<FakeHooks, Scripted<Option<Backend>>, Scripted<Ownership>, fn() -> bool>;

impl Rig {
    fn new() -> Self {
        Self {
            hooks: FakeHooks::default(),
            preference: Scripted(Arc::new(Mutex::new(Some(Backend::WindowsHook)))),
            journal: Scripted(Arc::new(Mutex::new(Ownership::Clear))),
            admission: Arc::new(Admission::default()),
            rows: Box::leak(Box::default()),
        }
    }
    fn supervisor(&self, local: fn() -> bool, record: fn(Event)) -> FakeSupervisor {
        Supervisor::new(
            self.hooks.clone(),
            self.preference.clone(),
            self.journal.clone(),
            local,
            Arc::clone(&self.admission),
            record,
            self.rows,
        )
    }
    fn status(&self, model: &str, now: Instant) {
        self.admission.observe(
            &verified(model, json!(true), json!(1)),
            now + Duration::from_secs(60),
        );
    }
    fn starts(&self) -> usize {
        self.hooks.0.lock().unwrap().starts.len()
    }
    fn finish(&self, retirement: Retirement) {
        let mut state = self.hooks.0.lock().unwrap();
        state.finished = true;
        state.retirement = Some(retirement);
    }
}

fn local() -> bool {
    true
}

fn remote() -> bool {
    false
}

#[test]
fn installs_only_for_a_fresh_admitted_status_with_the_hook_selected() {
    events();
    let now = Instant::now();
    let rig = Rig::new();
    let mut supervisor = rig.supervisor(local, record);
    // No status yet, then a model with neither the function row nor a
    // default Fn layer.
    supervisor.step(now, false).unwrap();
    rig.status("RZ09-9999", now);
    supervisor.step(now, false).unwrap();
    assert_eq!(rig.starts(), 0);
    // A stale status admits nothing either.
    rig.status("RZ09-0581", now);
    supervisor
        .step(now + Duration::from_secs(61), false)
        .unwrap();
    assert_eq!(rig.starts(), 0);
    // Not the active console.
    let mut away = rig.supervisor(remote, record);
    away.step(now, false).unwrap();
    assert_eq!(rig.starts(), 0);

    supervisor.step(now, false).unwrap();
    let state = rig.hooks.0.lock().unwrap();
    assert_eq!(state.starts.len(), 1);
    let startup = state.starts[0];
    assert_eq!(startup.requested_backend, Some(Backend::WindowsHook));
    assert!(startup.local_session_confirmed && startup.startup_recovery_clear);
    assert!(startup.driver_can_transfer && startup.previous_windows_hook_retired);
    drop(state);
    // The hook's observation carries the selected backend.
    let Some(Published::Observation(observation, _)) = rig.hooks.1.last() else {
        panic!("published");
    };
    assert_eq!(observation.selected_backend, Some(Backend::WindowsHook));
    assert!(events().is_empty());
}

/// Managed installs its one hook for the shared default Fn layer too: on a
/// catalogued model without the function-row backend, or with the Windows
/// hook not selected, the run serves the layer alone and owns no Fn+F1-F12.
#[test]
fn a_layer_only_run_starts_without_the_hook_selected_or_an_admitted_row() {
    let now = Instant::now();
    for (model, backend) in [
        ("RZ09-0484", Some(Backend::WindowsHook)),
        ("RZ09-0484", None),
        ("RZ09-0581", None),
        ("RZ09-0528", Some(Backend::RazerDriver)),
    ] {
        let rig = Rig::new();
        *rig.preference.0.lock().unwrap() = backend;
        rig.status(model, now);
        let mut supervisor = rig.supervisor(local, ignore);
        supervisor.step(now, false).unwrap();
        let [startup] = rig.hooks.0.lock().unwrap().starts[..] else {
            panic!("{model}: one start");
        };
        let row = backend == Some(Backend::WindowsHook);
        assert_eq!(
            startup.requested_backend,
            backend.filter(|_| row),
            "{model}"
        );
        assert_eq!(startup.startup_recovery_clear, row, "{model}");
        assert_eq!(startup.driver_can_transfer, row, "{model}");
        assert!(startup.local_session_confirmed, "{model}");
        // The layer's observation names the model and whether it may take
        // Fn+F1-F12.
        let Some(Layer::Observation(layer, _)) = rig.hooks.1.layer().pop() else {
            panic!("{model}: layer published");
        };
        assert_eq!(
            layer.profile.map(|p| p.model_number),
            Some(model),
            "{model}"
        );
        assert_eq!(layer.windows_hook, row, "{model}");
    }
}

/// The layer's admission follows managed `ReadBlade18Admission`: the status
/// admits Fn input, and Driver mode is confirmed where it owns the row.
#[test]
fn the_layer_is_admitted_as_managed_reads_its_admission() {
    let now = Instant::now();
    let admitted_with = |model: &str, driver: Value, writes_blocked: bool| {
        let rig = Rig::new();
        rig.admission.attach(Box::new(rig.hooks.1.clone()));
        rig.admission.observe(
            &snapshot(&[
                ("deviceVerified", Some(json!(true))),
                ("firmware", Some(firmware(model))),
                ("keyboardDriverModeActive", Some(driver)),
                ("writesBlocked", Some(json!(writes_blocked))),
            ]),
            now + Duration::from_secs(60),
        );
        // The first status is also a reset, published after the observation.
        let published = rig.hooks.1.layer();
        match published[..] {
            [Layer::Observation(layer, _), Layer::FnReset] => layer.admitted,
            _ => panic!("{model}: {published:?}"),
        }
    };
    let admitted = |model: &str, driver: Value| admitted_with(model, driver, false);
    // Driver mode owns the row on the RZ09-0581 and RZ09-0528 only.
    assert!(admitted("RZ09-0581", json!(true)));
    assert!(!admitted("RZ09-0581", json!(false)));
    assert!(!admitted("RZ09-0528", Value::Null));
    assert!(admitted("RZ09-0484", json!(false)));
    assert!(admitted("RZ09-0484", Value::Null));
    // The status must admit Fn input (`IsBlade18FnInputAdmitted`): blocked
    // writes withdraw it on every model.
    assert!(!admitted_with("RZ09-0484", Value::Null, true));
    assert!(!admitted_with("RZ09-0581", json!(true), true));
}

/// What the installed hook decides for a fresh press of `scan_code`.
fn hook_decides(rig: &Rig, scan_code: u16) -> (bool, Option<Action>) {
    let Some(Published::Observation(observation, _)) = rig.hooks.1.last() else {
        panic!("published");
    };
    let decision = WindowsHook::default().handle(
        Stroke {
            scan_code,
            down: true,
        },
        false,
        observation,
    );
    (decision.suppress, decision.event.map(|event| event.action))
}

#[test]
fn the_installed_hook_admits_a_brightness_key_only_while_the_shared_observer_knows_fn() {
    // Effects that perform every action show what Fn decides; this build's
    // own effects show what it decides here. A build without the brightness
    // write cannot step the panel, so it passes the key through.
    fn_decides_the_brightness_key(Actions::ALL, true);
    fn_decides_the_brightness_key(
        effects::performable(true),
        cfg!(openblade_function_row_brightness),
    );
}

fn fn_decides_the_brightness_key(performable: Actions, performed: bool) {
    use openblade_platform_windows::reactive_input::{Event as Input, Hid, Report, Reset};
    const DISPLAY_BRIGHTNESS_UP: u16 = 0x43;
    let report = |bytes: &[u8]| {
        Input::Hid(Hid {
            device: Device::Rz09_0528,
            handle: 1,
            report: Report::new(bytes),
        })
    };
    events();
    let now = Instant::now();
    let function_key = Arc::new(FunctionKey::default());
    let rig = Rig {
        admission: Admission::observing(Arc::clone(&function_key)),
        ..Rig::new()
    };
    rig.admission.set_performable(performable);
    rig.status("RZ09-0528", now);
    assert!(!function_key.wanted_by(Reader::FunctionRow));
    let mut supervisor = rig.supervisor(local, record);
    supervisor.step(now, false).unwrap();
    assert_eq!(rig.starts(), 1);
    // The selected hook asks the observer for Fn; until it reports, nothing
    // is admitted.
    assert!(function_key.wanted_by(Reader::FunctionRow));
    assert_eq!(hook_decides(&rig, DISPLAY_BRIGHTNESS_UP), (false, None));

    // The observer starts with Fn released: multimedia mode admits the key.
    let generation = function_key.started();
    let admitted = if performed {
        (true, Some(Action::DisplayBrightnessUp))
    } else {
        (false, None)
    };
    assert_eq!(hook_decides(&rig, DISPLAY_BRIGHTNESS_UP), admitted);
    // Fn held is the F-key layer.
    function_key.observe(generation, &report(&[0x04, 0x0A, 0x00]));
    assert_eq!(hook_decides(&rig, DISPLAY_BRIGHTNESS_UP), (false, None));
    // A short function report leaves Fn unknown: nothing is admitted until a
    // readable one.
    function_key.observe(generation, &report(&[0x04, 0x0A]));
    assert_eq!(hook_decides(&rig, DISPLAY_BRIGHTNESS_UP), (false, None));
    function_key.observe(generation, &report(&[0x04, 0x00, 0x00]));
    assert_eq!(hook_decides(&rig, DISPLAY_BRIGHTNESS_UP), admitted);
    // So does a failed packet, and a source reset releases Fn again.
    function_key.observe(generation, &Input::Reset(Reset::PacketFailed));
    assert_eq!(hook_decides(&rig, DISPLAY_BRIGHTNESS_UP), (false, None));
    function_key.observe(generation, &Input::Reset(Reset::DeviceChanged));
    assert_eq!(hook_decides(&rig, DISPLAY_BRIGHTNESS_UP), admitted);
    // Fn is assumed released where managed resets the Fn input: leaving
    // confirmed Driver mode (and the next status, which admits the layer's
    // input again) and a reconnect. The same status again and later statuses
    // without Driver mode keep it.
    let observe = |driver: Value| {
        rig.admission
            .observe(&verified("RZ09-0528", driver, json!(1)), now + LEASE);
    };
    let held = |expected: Option<bool>, driver: Value| {
        function_key.observe(generation, &report(&[0x04, 0x0A, 0x00]));
        observe(driver.clone());
        assert_eq!(function_key.read(), expected, "{driver}");
    };
    held(Some(true), json!(true));
    held(Some(false), json!(false));
    assert_eq!(hook_decides(&rig, DISPLAY_BRIGHTNESS_UP), (false, None));
    held(Some(false), json!(false));
    held(Some(true), json!(null));
    held(Some(true), json!(false));
    publish_status(&rig.admission, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    assert_eq!(function_key.read(), Some(false));
    held(Some(false), json!(true));
    // An invalidation keeps Fn.
    function_key.observe(generation, &report(&[0x04]));
    rig.admission.invalidate();
    assert_eq!(function_key.read(), None);
    observe(json!(true));
    assert_eq!(function_key.read(), None);
    function_key.observe(generation, &report(&[0x04, 0x00, 0x00]));
    assert_eq!(hook_decides(&rig, DISPLAY_BRIGHTNESS_UP), admitted);
    // The observer ends: unknown again, and a reset cannot assume otherwise.
    function_key.gone();
    assert_eq!(hook_decides(&rig, DISPLAY_BRIGHTNESS_UP), (false, None));
    publish_status(&rig.admission, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    observe(json!(true));
    assert_eq!(function_key.read(), None);
    assert_eq!(hook_decides(&rig, DISPLAY_BRIGHTNESS_UP), (false, None));

    // Deselecting the hook no longer asks for Fn.
    rig.admission.select(None);
    assert!(!function_key.wanted_by(Reader::FunctionRow));
}

/// The shared Fn observation is released exactly where the recorded managed
/// loop runs `ResetFunctionPInput`, through the role's own status handling:
/// statuses, reconnects and a status that fails its checks.
#[test]
fn the_managed_loop_s_recorded_fn_resets_match() {
    use openblade_platform_windows::reactive_input::{Event as Input, Hid, Report};
    let held = Input::Hid(Hid {
        device: Device::Rz09_0581,
        handle: 1,
        report: Report::new(&[0x04, 0x0A, 0x00]),
    });
    for (name, steps) in crate::session_native::service_client::tests::fn_input_reset_updates() {
        let function_key = Arc::new(FunctionKey::default());
        let admission = Admission::observing(Arc::clone(&function_key));
        let generation = function_key.started();
        for (index, step) in steps.iter().enumerate() {
            function_key.observe(generation, &held);
            let published = publish_status(&admission, &step.update, || {
                if step.verified {
                    Ok(())
                } else {
                    Err(std::io::Error::other("origin lost"))
                }
            });
            assert_eq!(published.is_ok(), step.verified, "{name} step {index}");
            assert_eq!(
                function_key.read(),
                Some(!step.reset),
                "{name} step {index}"
            );
        }
    }
}

const ROW: [(u16, Action); 12] = [
    (0x3b, Action::VolumeMute),
    (0x3c, Action::VolumeDown),
    (0x3d, Action::VolumeUp),
    (0x3e, Action::Project),
    (0x3f, Action::PreviousTrack),
    (0x40, Action::PlayPause),
    (0x41, Action::NextTrack),
    (0x42, Action::DisplayBrightnessDown),
    (0x43, Action::DisplayBrightnessUp),
    (0x44, Action::KeyboardBrightnessDown),
    (0x57, Action::KeyboardBrightnessUp),
    (0x58, Action::PrintScreen),
];

/// Every key of the row in every Fn layer of both primary modes, with Driver
/// mode active and the hook selected: a key is suppressed exactly when it is
/// on its media layer and `expected` can perform its action.
fn only_performable_keys_suppress(admission: &Admission, recorder: &Recorder, expected: Actions) {
    only_performable_keys_suppress_serving(admission, recorder, &[], expected);
}

/// As `only_performable_keys_suppress`, under a status with `served`
/// members too.
fn only_performable_keys_suppress_serving(
    admission: &Admission,
    recorder: &Recorder,
    served: &[(&str, Option<Value>)],
    expected: Actions,
) {
    let now = Instant::now();
    for (primary, multimedia) in [(json!(0), false), (json!(1), true)] {
        for fn_held in [false, true] {
            admission.observe_fn(Some(fn_held));
            let mut members = vec![
                ("deviceVerified", Some(json!(true))),
                ("firmware", Some(firmware("RZ09-0581"))),
                ("keyboardDriverModeActive", Some(json!(true))),
                ("functionKeyPrimary", Some(primary.clone())),
            ];
            members.extend_from_slice(served);
            admission.observe(&snapshot(&members), now + LEASE);
            let Some(Published::Observation(observation, _)) = recorder.last() else {
                panic!("published");
            };
            let media_layer = multimedia != fn_held;
            for (scan_code, action) in ROW {
                let mut policy = WindowsHook::default();
                let decision = policy.handle(
                    Stroke {
                        scan_code,
                        down: true,
                    },
                    false,
                    observation,
                );
                let suppress = media_layer && expected.contains(action);
                assert_eq!(
                    decision.suppress, suppress,
                    "{action:?} {primary} {fn_held}"
                );
                assert_eq!(
                    decision.event.map(|event| event.action),
                    suppress.then_some(action),
                    "{action:?}"
                );
            }
        }
    }
}

const MEDIA_ACTIONS: Actions = Actions::NONE
    .with(Action::VolumeMute)
    .with(Action::VolumeDown)
    .with(Action::VolumeUp)
    .with(Action::Project)
    .with(Action::PreviousTrack)
    .with(Action::PlayPause)
    .with(Action::NextTrack)
    .with(Action::PrintScreen);
const DISPLAY_ACTIONS: Actions = Actions::NONE
    .with(Action::DisplayBrightnessDown)
    .with(Action::DisplayBrightnessUp);
const KEYBOARD_ACTIONS: Actions = Actions::NONE
    .with(Action::KeyboardBrightnessDown)
    .with(Action::KeyboardBrightnessUp);

fn union(sets: &[Actions]) -> Actions {
    Actions::from_bits(sets.iter().fold(0, |bits, set| bits | set.bits()))
}

/// The fixture's capabilities with `supportsKeyboardBrightness` replaced.
fn capabilities(keyboard_brightness: Value) -> Value {
    let mut capabilities = status(&[])["capabilities"].take();
    capabilities["supportsKeyboardBrightness"] = keyboard_brightness;
    capabilities
}

#[test]
fn only_keys_this_build_can_perform_are_suppressed() {
    // Before the effects say anything, nothing is performable.
    let (admission, recorder) = attached_performing(Actions::NONE);
    admission.select(Some(Backend::WindowsHook));
    only_performable_keys_suppress(&admission, &recorder, Actions::NONE);
    // The injected keys always; the display keys only with the brightness
    // write built, while the Display endpoint publishes its route.
    #[cfg(not(openblade_function_row_brightness))]
    for routed in [false, true] {
        effects::admit(&admission, false, routed);
        only_performable_keys_suppress(&admission, &recorder, MEDIA_ACTIONS);
    }
    #[cfg(openblade_function_row_brightness)]
    {
        use crate::session_native::display_query::DisplayPort;
        let routed = union(&[MEDIA_ACTIONS, DISPLAY_ACTIONS]);
        let port = Arc::new(DisplayPort::<()>::default());
        effects::watch(&admission, false, &port);
        only_performable_keys_suppress(&admission, &recorder, MEDIA_ACTIONS);
        let publication = port.publish(());
        only_performable_keys_suppress(&admission, &recorder, routed);
        drop(publication);
        only_performable_keys_suppress(&admission, &recorder, MEDIA_ACTIONS);
        // A route published before the watch counts at once.
        let port = Arc::new(DisplayPort::<()>::default());
        let publication = port.publish(());
        effects::watch(&admission, false, &port);
        only_performable_keys_suppress(&admission, &recorder, routed);
        drop(publication);
        only_performable_keys_suppress(&admission, &recorder, MEDIA_ACTIONS);
    }
}

#[test]
fn the_service_keys_suppress_only_while_the_status_offers_their_requests() {
    let (admission, recorder) = attached_performing(Actions::NONE);
    admission.select(Some(Backend::WindowsHook));
    admission.set_performable(effects::performable(false));
    let usage = admission.display_usage();
    let keyboard = ("capabilities", Some(capabilities(json!(true))));
    for (served, expected, offered) in [
        (vec![], MEDIA_ACTIONS, false),
        (
            vec![keyboard.clone()],
            union(&[MEDIA_ACTIONS, KEYBOARD_ACTIONS]),
            false,
        ),
        (
            vec![("displayBrightnessHidAvailability", Some(json!(1)))],
            union(&[MEDIA_ACTIONS, DISPLAY_ACTIONS]),
            true,
        ),
        (
            vec![
                keyboard,
                ("displayBrightnessHidAvailability", Some(json!(1))),
            ],
            union(&[MEDIA_ACTIONS, KEYBOARD_ACTIONS, DISPLAY_ACTIONS]),
            true,
        ),
    ] {
        only_performable_keys_suppress_serving(&admission, &recorder, &served, expected);
        assert_eq!(usage.load(SeqCst), offered, "{served:?}");
    }
    // An invalidated status offers nothing to the effects either.
    admission.invalidate();
    assert!(!usage.load(SeqCst));
}

#[test]
fn the_service_requests_are_read_strictly_from_a_verified_status() {
    let served = |members: &[(&str, Option<Value>)]| {
        let mut all = vec![("deviceVerified", Some(json!(true)))];
        all.extend_from_slice(members);
        Projection::of(&snapshot(&all)).service
    };
    let offered = |keyboard_brightness, display_usage| effects::Served {
        keyboard_brightness,
        display_usage,
    };
    assert_eq!(served(&[]), offered(false, false));
    for (value, expected) in [
        (json!(true), true),
        (json!(false), false),
        (json!("true"), false),
        (json!(1), false),
        (Value::Null, false),
    ] {
        assert_eq!(
            served(&[("capabilities", Some(capabilities(value.clone())))]),
            offered(expected, false),
            "{value}"
        );
    }
    // Managed `DisplayBrightnessHidAvailability`: only Available (1).
    for (value, expected) in [
        (Some(json!(1)), true),
        (Some(json!(0)), false),
        (Some(json!(2)), false),
        (Some(json!(1.0)), false),
        (Some(json!("1")), false),
        (Some(Value::Null), false),
        (None, false),
    ] {
        assert_eq!(
            served(&[("displayBrightnessHidAvailability", value.clone())]),
            offered(false, expected),
            "{value:?}"
        );
    }
    // An unverified status offers neither.
    assert_eq!(
        Projection::of(&snapshot(&[
            ("deviceVerified", Some(json!(false))),
            ("capabilities", Some(capabilities(json!(true)))),
            ("displayBrightnessHidAvailability", Some(json!(1))),
        ]))
        .service,
        offered(false, false)
    );
}

/// The recorded managed layer catalog, replayed through a verified Service
/// status: the model string the Service reports finds the layer managed's
/// `SynapseDefaultFnLayerCatalog.Find` finds, and the layer is admitted where
/// managed's `ReadBlade18Admission` admits it with Driver mode inactive.
#[test]
fn the_recorded_layer_catalog_reaches_the_hook_through_the_status() {
    const VECTORS: &str = include_str!("../../../tests/data/default-fn-layer-vectors.json");
    let root: Value = serde_json::from_str(VECTORS).unwrap();
    let now = Instant::now();
    let published = |model: &Value| {
        let rig = Rig::new();
        rig.admission.attach(Box::new(rig.hooks.1.clone()));
        rig.admission.observe(
            &snapshot(&[
                ("deviceVerified", Some(json!(true))),
                ("firmware", Some(json!({ "modelNumber": model }))),
                ("keyboardDriverModeActive", Some(json!(false))),
            ]),
            now + Duration::from_secs(60),
        );
        let layer = rig.hooks.1.layer();
        let [Layer::Observation(layer, _), Layer::FnReset] = layer[..] else {
            panic!("{model}: {layer:?}");
        };
        layer
    };
    let finds = root["find"].as_array().unwrap();
    assert!(finds.len() >= 10);
    for row in finds {
        let layer = published(&row["input"]);
        assert_eq!(
            layer.profile.map(|profile| profile.model_number),
            row["expect"].as_str(),
            "{row}"
        );
    }
    let profiles = root["profiles"].as_array().unwrap();
    assert_eq!(profiles.len(), 40);
    let model = |row: &Value| row["expect"]["model"].clone();
    let mut shared = 0;
    for row in profiles {
        let layer = published(&model(row));
        let owned = row["expect"]["driverModeOwnsFunctionRow"]
            .as_bool()
            .unwrap();
        // A number two USB products share names neither, so it gets no layer.
        let unique = profiles
            .iter()
            .filter(|other| model(other) == model(row))
            .count()
            == 1;
        shared += usize::from(!unique);
        assert_eq!(layer.admitted, unique && !owned, "{row}");
    }
    assert_eq!(shared, 2);
}

#[test]
fn a_driver_journal_refuses_the_row_until_it_is_gone() {
    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    events();
    let mut supervisor = rig.supervisor(local, record);
    *rig.journal.0.lock().unwrap() = Ownership::JournalOwned;
    // The layer's other keys need no row ownership: a layer-only run starts.
    supervisor.step(now, false).unwrap();
    assert_eq!(
        events(),
        [Event::FunctionRow(
            FunctionRowNotice::DriverOwnershipJournalPresent
        )]
    );
    assert_eq!(rig.starts(), 1);
    assert_eq!(
        rig.hooks.0.lock().unwrap().starts[0].requested_backend,
        None
    );
    // The layer-only run's admission selects no row backend.
    let Some(Published::Observation(observation, _)) = rig.hooks.1.last() else {
        panic!("published at the start");
    };
    assert_eq!(observation.selected_backend, None);
    // While the journal stays, the run is kept and checked once per retry.
    let mut at = now;
    for journal in [Ownership::JournalOwned, Ownership::Unobservable] {
        *rig.journal.0.lock().unwrap() = journal;
        for _ in 0..3 {
            at += RETRY;
            supervisor.step(at, false).unwrap();
        }
    }
    assert_eq!(rig.hooks.0.lock().unwrap().stops, 0);
    // A clear journal hands the run over to one that owns the row.
    *rig.journal.0.lock().unwrap() = Ownership::Clear;
    at += RETRY;
    supervisor.step(at, false).unwrap();
    assert_eq!(rig.hooks.0.lock().unwrap().stops, 1);
    rig.finish(Retirement {
        clean: true,
        error: None,
    });
    supervisor.step(at, false).unwrap();
    supervisor.step(at + RETRY, false).unwrap();
    let state = rig.hooks.0.lock().unwrap();
    assert_eq!(state.starts.len(), 2);
    assert_eq!(
        state.starts[1].requested_backend,
        Some(Backend::WindowsHook)
    );
}

#[test]
fn a_driver_owner_holding_the_row_leaves_a_layer_only_run_and_is_noted() {
    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    events();
    let mut supervisor = rig.supervisor(local, record);
    *rig.journal.0.lock().unwrap() = Ownership::DriverHolds;
    supervisor.step(now, false).unwrap();
    assert_eq!(rig.starts(), 1);
    assert_eq!(
        rig.hooks.0.lock().unwrap().starts[0].requested_backend,
        None
    );
    assert_eq!(
        events(),
        [Event::FunctionRow(FunctionRowNotice::DriverOwnerHoldsRow {
            recovery_required: false
        })]
    );
    // The handoff check keeps the layer-only run while the owner holds the
    // row or its recovery stands.
    let mut at = now;
    for ownership in [Ownership::DriverHolds, Ownership::DriverRecoveryRequired] {
        *rig.journal.0.lock().unwrap() = ownership;
        at += RETRY;
        supervisor.step(at, false).unwrap();
    }
    assert_eq!(rig.hooks.0.lock().unwrap().stops, 0);
    // Once the owner transfers, the layer-only run hands over; a run that
    // starts while a recovery stands notes it and stays layer-only.
    *rig.journal.0.lock().unwrap() = Ownership::Clear;
    at += RETRY;
    supervisor.step(at, false).unwrap();
    assert_eq!(rig.hooks.0.lock().unwrap().stops, 1);
    rig.finish(Retirement {
        clean: true,
        error: None,
    });
    *rig.journal.0.lock().unwrap() = Ownership::DriverRecoveryRequired;
    supervisor.step(at, false).unwrap();
    supervisor.step(at + RETRY, false).unwrap();
    let state = rig.hooks.0.lock().unwrap();
    assert_eq!(state.starts.len(), 2);
    assert_eq!(state.starts[1].requested_backend, None);
    drop(state);
    assert_eq!(
        events().last(),
        Some(&Event::FunctionRow(
            FunctionRowNotice::DriverOwnerHoldsRow {
                recovery_required: true
            }
        ))
    );
}

#[test]
fn a_backend_change_retires_the_hook_and_reinstalls_only_after_clean_release() {
    events();
    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    let mut supervisor = rig.supervisor(local, record);
    supervisor.step(now, false).unwrap();
    assert_eq!(rig.starts(), 1);

    *rig.preference.0.lock().unwrap() = Some(Backend::RazerDriver);
    supervisor.step(now, false).unwrap();
    supervisor.step(now, false).unwrap();
    assert_eq!(rig.hooks.0.lock().unwrap().stops, 1);
    // Pass-through before the drain: the hook already held no backend when it
    // was asked to stop.
    let [Some(Published::Observation(observation, _))] = rig.hooks.0.lock().unwrap().at_stop[..]
    else {
        panic!("published before the stop");
    };
    assert_eq!(observation.selected_backend, None);
    // Still running: the selection returning must not start a second hook.
    *rig.preference.0.lock().unwrap() = Some(Backend::WindowsHook);
    supervisor.step(now, false).unwrap();
    assert_eq!(rig.starts(), 1);

    rig.finish(Retirement {
        clean: true,
        error: None,
    });
    supervisor.step(now, false).unwrap();
    assert_eq!(
        events(),
        [Event::FunctionRow(FunctionRowNotice::HookRetired {
            clean: true,
            error: None
        })]
    );
    assert_eq!(rig.hooks.1.last(), Some(Published::Invalidated));
    // Reinstalled only after the retry delay, with the clean release proved.
    supervisor.step(now + RETRY / 2, false).unwrap();
    assert_eq!(rig.starts(), 1);
    supervisor.step(now + RETRY, false).unwrap();
    let state = rig.hooks.0.lock().unwrap();
    assert_eq!(state.starts.len(), 2);
    assert!(state.starts[1].previous_windows_hook_retired);
}

#[test]
fn a_run_that_may_keep_its_hook_or_a_key_is_never_replaced() {
    let unclean = |error| Retirement {
        clean: false,
        error,
    };
    let unhook = Some(HookError::Unhook {
        code: 5,
        message_loop: None,
    });
    for (retirement, settle) in [
        // Not settled: a held key, an unconfirmed unhook or a panicked hook
        // thread (managed `WindowsFunctionRowOwnershipTracker` state 3).
        (unclean(None), None),
        (unclean(Some(HookError::Install(5))), None),
        (unclean(Some(HookError::HookLost)), None),
        (
            unclean(Some(HookError::MessageLoop(MessageLoopError::Native(5)))),
            None,
        ),
        (unclean(unhook), None),
        // An unhook that failed blocks whatever else is known.
        (unclean(unhook), Some(true)),
        (
            Retirement {
                clean: true,
                error: unhook,
            },
            Some(true),
        ),
        // Another run holds the slot.
        (
            Retirement {
                clean: true,
                error: Some(HookError::AlreadyOwned),
            },
            Some(true),
        ),
        // The run could not be settled after all.
        (unclean(None), Some(false)),
    ] {
        let now = Instant::now();
        let rig = Rig::new();
        rig.status("RZ09-0581", now);
        rig.hooks.0.lock().unwrap().settle = settle;
        let mut supervisor = rig.supervisor(local, ignore);
        supervisor.step(now, false).unwrap();
        rig.finish(retirement);
        for tick in 1..5 {
            supervisor.step(now + RETRY * tick, false).unwrap();
        }
        assert_eq!(rig.starts(), 1, "{retirement:?}");
        assert_eq!(rig.rows.none_outstanding(), retirement.clean);
        let settled = rig.hooks.0.lock().unwrap().settled;
        assert_eq!(settled, usize::from(settle == Some(false)));
        // Stopping needs nothing more.
        assert!(supervisor.step(now + RETRY * 6, true).unwrap());
    }
    // A refused start retired cleanly may be retried.
    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    let mut supervisor = rig.supervisor(local, ignore);
    supervisor.step(now, false).unwrap();
    rig.finish(Retirement {
        clean: true,
        error: Some(HookError::StartupRefused),
    });
    supervisor.step(now, false).unwrap();
    supervisor.step(now + RETRY, false).unwrap();
    assert_eq!(rig.starts(), 2);
}

/// A run whose hook is gone but whose output stayed uncertain keeps the row
/// and installs nothing until Windows reports every input released on the
/// user's desktop. Then the row is freed and a fresh run starts, which owns no
/// earlier request.
#[test]
fn uncertain_output_blocks_the_row_only_until_the_inputs_are_released() {
    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    {
        let mut state = rig.hooks.0.lock().unwrap();
        state.settle = Some(true);
        state.down = true;
    }
    let mut supervisor = rig.supervisor(local, ignore);
    supervisor.step(now, false).unwrap();
    rig.finish(Retirement {
        clean: false,
        error: None,
    });
    let settled = || rig.hooks.0.lock().unwrap().settled;
    for tick in 0..40 {
        supervisor.step(now + RETRY * tick, false).unwrap();
        assert_eq!((settled(), rig.starts()), (0, 1));
        assert!(!rig.rows.none_outstanding(), "the row stays registered");
    }
    rig.hooks.0.lock().unwrap().down = false;
    let at = now + RETRY * 40;
    supervisor.step(at, false).unwrap();
    let state = rig.hooks.0.lock().unwrap();
    assert_eq!((state.settled, state.starts.len()), (1, 2));
    assert!(state.starts[1].previous_windows_hook_retired);
    assert_eq!(
        state.starts[1].requested_backend,
        Some(Backend::WindowsHook)
    );
}

/// Released inputs are read only after the backoff, never while stopping, and
/// whatever the preference: the Razer driver waits for the row too.
#[test]
fn an_unsettled_run_frees_the_row_for_the_driver_but_not_while_stopping() {
    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    rig.hooks.0.lock().unwrap().settle = Some(true);
    let mut supervisor = rig.supervisor(local, ignore);
    supervisor.step(now, false).unwrap();
    rig.finish(Retirement {
        clean: false,
        error: None,
    });
    *rig.preference.0.lock().unwrap() = Some(Backend::RazerDriver);
    supervisor.step(now, false).unwrap();
    supervisor.step(now + RETRY / 2, false).unwrap();
    // The Agent's stop does not wait for it.
    assert!(supervisor.step(now + RETRY, true).unwrap());
    assert_eq!(rig.hooks.0.lock().unwrap().settled, 0);
    assert!(!rig.rows.none_outstanding());
    supervisor.step(now + RETRY, false).unwrap();
    assert_eq!(rig.hooks.0.lock().unwrap().settled, 1);
    assert!(rig.rows.none_outstanding());
    // Only the Fn layer comes back: the driver has the row.
    supervisor.step(now + RETRY * 2, false).unwrap();
    assert_eq!(rig.starts(), 2);
    let state = rig.hooks.0.lock().unwrap();
    assert_eq!(state.starts[1].requested_backend, None);
    assert!(rig.rows.none_outstanding());
}

#[test]
fn stop_retires_the_running_hook_before_reporting_done() {
    let now = Instant::now();
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    let mut supervisor = rig.supervisor(local, ignore);
    supervisor.step(now, false).unwrap();
    assert!(!supervisor.step(now, true).unwrap());
    assert!(!supervisor.step(now, true).unwrap());
    assert_eq!(rig.hooks.0.lock().unwrap().stops, 1);
    let [Some(Published::Observation(observation, _))] = rig.hooks.0.lock().unwrap().at_stop[..]
    else {
        panic!("published before the stop");
    };
    assert_eq!(observation.selected_backend, None);
    rig.finish(Retirement {
        clean: true,
        error: None,
    });
    assert!(supervisor.step(now, true).unwrap());
    // Nothing new starts while stopping.
    assert!(supervisor.step(now + RETRY * 3, true).unwrap());
    assert_eq!(rig.starts(), 1);

    // A start failure is the role's failure and leaves nothing attached.
    let rig = Rig::new();
    rig.status("RZ09-0581", now);
    rig.hooks.0.lock().unwrap().start_error = true;
    let mut supervisor = rig.supervisor(local, ignore);
    assert!(supervisor.step(now, false).is_err());
    assert!(rig.hooks.1.take().is_empty());
}

// ---- The async role ----

/// Reads the supervisor's stop flag whenever the hook is invalidated.
struct StopWitness(Arc<Signals>, Arc<Mutex<Vec<bool>>>);

impl Sink for StopWitness {
    fn publish(&self, _: Observation, _: Instant) {}
    fn publish_layer(&self, _: LayerObservation, _: Instant) {}
    fn reset_layer_fn(&self) {}
    fn invalidate(&self) {
        self.1.lock().unwrap().push(self.0.stop.load(SeqCst));
    }
}

#[test]
fn stop_passes_every_key_through_before_the_supervisor_can_see_it() {
    for dropped in [false, true] {
        let (wake, wakes) = sync_channel(1);
        let signals = Arc::new(Signals {
            stop: AtomicBool::new(false),
            wake,
        });
        let admission = Arc::new(Admission::default());
        let seen = Arc::new(Mutex::new(Vec::new()));
        admission.observe(
            &verified("RZ09-0581", json!(true), json!(1)),
            Instant::now() + Duration::from_secs(60),
        );
        admission.attach(Box::new(StopWitness(
            Arc::clone(&signals),
            Arc::clone(&seen),
        )));
        if dropped {
            // A dropped role future keeps the same order.
            drop(Retire(Arc::clone(&signals), Arc::clone(&admission)));
        } else {
            signals.retire(&admission);
        }
        assert_eq!(*seen.lock().unwrap(), [false], "dropped: {dropped}");
        assert!(signals.stop.load(SeqCst));
        assert!(wakes.try_recv().is_ok());
        assert!(!admission.admits_install(Instant::now()));
    }
}

const FAST: Timing = Timing {
    renew: Duration::from_millis(10),
    tick: Duration::from_millis(5),
    retire: Duration::from_millis(500),
};

async fn until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "condition not reached");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn the_role_renews_while_running_and_invalidates_then_retires_on_stop() {
    let rig = Rig::new();
    // Short enough that every renewal extends it.
    rig.admission.observe(
        &verified("RZ09-0581", json!(true), json!(1)),
        Instant::now() + Duration::from_millis(500),
    );
    let (stop_tx, stop) = watch::channel(false);
    let hooks = rig.hooks.clone();
    let role = tokio::spawn({
        let supervisor = rig.supervisor(local, ignore);
        let admission = Arc::clone(&rig.admission);
        async move { serve(supervisor, admission, stop, || Ok(()), FAST).await }
    });
    until(|| rig.starts() == 1).await;
    // Renewal republishes with a lease from now.
    hooks.1.take();
    until(|| !hooks.1.0.lock().unwrap().is_empty()).await;
    let Some(Published::Observation(_, lease)) = hooks.1.last() else {
        panic!("renewed");
    };
    assert!(lease > Instant::now());

    stop_tx.send(true).unwrap();
    until(|| hooks.0.lock().unwrap().stops == 1).await;
    // The admission is already unknown before the hook drains.
    assert!(!rig.admission.admits_install(Instant::now()));
    assert!(!role.is_finished());
    rig.finish(Retirement {
        clean: true,
        error: None,
    });
    role.await.unwrap().unwrap();
}

#[tokio::test]
async fn origin_loss_invalidates_and_a_stuck_hook_bounds_the_stop() {
    let rig = Rig::new();
    rig.status("RZ09-0581", Instant::now());
    let (_stop_tx, stop) = watch::channel(false);
    let lost = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let role = tokio::spawn({
        let supervisor = rig.supervisor(local, ignore);
        let admission = Arc::clone(&rig.admission);
        let lost = Arc::clone(&lost);
        async move {
            serve(
                supervisor,
                admission,
                stop,
                move || {
                    if lost.load(std::sync::atomic::Ordering::SeqCst) {
                        Err(std::io::Error::other("origin lost"))
                    } else {
                        Ok(())
                    }
                },
                FAST,
            )
            .await
        }
    });
    until(|| rig.starts() == 1).await;
    lost.store(true, std::sync::atomic::Ordering::SeqCst);
    // The hook never finishes: the stop gives up after the retire bound.
    let error = role.await.unwrap().unwrap_err();
    assert_eq!(error.to_string(), "origin lost");
    assert!(!rig.admission.admits_install(Instant::now()));
    assert_eq!(rig.hooks.0.lock().unwrap().stops, 1);
    assert_eq!(rig.hooks.1.last(), Some(Published::Invalidated));
    // Let the abandoned supervisor thread end.
    rig.finish(Retirement {
        clean: true,
        error: None,
    });
}

#[tokio::test(start_paused = true)]
async fn a_suspend_is_followed_by_one_renewal_not_a_burst() {
    use std::sync::atomic::AtomicUsize;
    let rig = Rig::new();
    rig.status("RZ09-0581", Instant::now());
    let (_stop_tx, stop) = watch::channel(false);
    let verifies = Arc::new(AtomicUsize::new(0));
    let role = tokio::spawn({
        let supervisor = rig.supervisor(local, ignore);
        let admission = Arc::clone(&rig.admission);
        let verifies = Arc::clone(&verifies);
        async move {
            let verify = move || {
                verifies.fetch_add(1, SeqCst);
                Ok(())
            };
            serve(supervisor, admission, stop, verify, Timing::INSTALLED).await
        }
    });
    let settle = || async {
        for _ in 0..1_000 {
            tokio::task::yield_now().await;
        }
    };
    settle().await;
    assert_eq!(verifies.load(SeqCst), 1, "the first tick is immediate");
    // Windows `Instant` keeps counting through sleep, so the clock jumps.
    for suspended in [Duration::from_secs(600), Duration::from_secs(8 * 3600)] {
        let before = verifies.load(SeqCst);
        tokio::time::advance(suspended).await;
        settle().await;
        assert_eq!(verifies.load(SeqCst) - before, 1, "{suspended:?}");
    }
    // The next renewal is a full period after the resumed one.
    let before = verifies.load(SeqCst);
    tokio::time::advance(Timing::INSTALLED.renew - Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(verifies.load(SeqCst), before);
    tokio::time::advance(Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(verifies.load(SeqCst), before + 1);
    role.abort();
    let _ = role.await;
    rig.finish(Retirement {
        clean: true,
        error: None,
    });
}

// ---- Preference, ownership and effects ----

#[test]
fn the_preference_follows_the_managed_converter() {
    use Backend::{RazerDriver, WindowsHook};
    type Parsed = Result<Option<Backend>, Unreadable>;
    let cases: &[(&[u8], Parsed)] = &[
        (b"{}", Ok(Some(WindowsHook))),
        (
            br#"{"functionRowBackend":"WindowsHook"}"#,
            Ok(Some(WindowsHook)),
        ),
        (
            br#"{"functionRowBackend":"razerdriver"}"#,
            Ok(Some(RazerDriver)),
        ),
        (
            br#"{"FunctionRowBackend":"RazerDriver"}"#,
            Ok(Some(RazerDriver)),
        ),
        (
            br#"{"functionRowBackend":" WindowsHook "}"#,
            Ok(Some(WindowsHook)),
        ),
        (br#"{"functionRowBackend":"1"}"#, Ok(Some(WindowsHook))),
        (
            br#"{"functionRowBackend":"WindowsHook,Unknown"}"#,
            Ok(Some(WindowsHook)),
        ),
        (
            br#"{"functionRowBackend":"WindowsHook,RazerDriver"}"#,
            Ok(None),
        ),
        (br#"{"functionRowBackend":"Unknown"}"#, Ok(None)),
        (br#"{"functionRowBackend":"Future"}"#, Ok(None)),
        (br#"{"functionRowBackend":""}"#, Ok(None)),
        (br#"{"functionRowBackend":2}"#, Ok(Some(RazerDriver))),
        (br#"{"functionRowBackend":1}"#, Ok(Some(WindowsHook))),
        (br#"{"functionRowBackend":3}"#, Ok(None)),
        (br#"{"functionRowBackend":1.0}"#, Ok(None)),
        (br#"{"functionRowBackend":4294967297}"#, Ok(None)),
        (br#"{"functionRowBackend":null}"#, Ok(None)),
        (br#"{"functionRowBackend":true}"#, Err(Unreadable)),
        (br#"{"functionRowBackend":[]}"#, Err(Unreadable)),
        // Of members that differ only in case the last one stands.
        (
            br#"{"functionRowBackend":"WindowsHook","functionrowbackend":2}"#,
            Ok(Some(RazerDriver)),
        ),
        // Every input member must bind, and only those.
        (
            br#"{"functionRowBackend":2,"snapTapEnabled":"yes"}"#,
            Err(Unreadable),
        ),
        (
            br#"{"functionRowBackend":2,"specialKeyBindings":[{"slot":"M9"}]}"#,
            Err(Unreadable),
        ),
        (
            br#"{"functionRowBackend":2,"specialKeyBindings":[null]}"#,
            Err(Unreadable),
        ),
        (
            br#"{"functionRowBackend":2,"theme":"Purple","x":"\ud800"}"#,
            Ok(Some(RazerDriver)),
        ),
        (
            b"\xEF\xBB\xBF{\"functionRowBackend\":2}",
            Ok(Some(RazerDriver)),
        ),
        (b"[]", Err(Unreadable)),
        (b"{", Err(Unreadable)),
        (b"", Err(Unreadable)),
    ];
    for (content, expected) in cases {
        assert_eq!(
            &parse(Some(content)),
            expected,
            "{}",
            String::from_utf8_lossy(content)
        );
    }
    assert_eq!(parse(None), Ok(Some(WindowsHook)));
    let oversized = vec![b' '; 1024 * 1024 + 1];
    assert_eq!(parse(Some(&oversized)), Err(Unreadable));
}

fn scratch(name: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "openblade-function-row-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

#[test]
fn the_file_preference_keeps_the_last_value_through_a_failed_read() {
    events();
    let directory = scratch("preference");
    let path = directory.join("preferences.json");
    let mut preference = FilePreference::new(path.clone(), record);
    let start = Instant::now();
    // Missing file: the managed default.
    assert_eq!(preference.poll(start), Some(Backend::WindowsHook));
    std::fs::write(&path, br#"{"functionRowBackend":"RazerDriver"}"#).unwrap();
    // Polled once a second, not on every step.
    assert_eq!(preference.poll(start), Some(Backend::WindowsHook));
    let mut now = start + Duration::from_secs(1);
    assert_eq!(preference.poll(now), Some(Backend::RazerDriver));
    std::fs::write(&path, b"{ not json").unwrap();
    for _ in 0..2 {
        now += Duration::from_secs(1);
        assert_eq!(preference.poll(now), Some(Backend::RazerDriver));
    }
    assert_eq!(
        events(),
        [Event::FunctionRow(FunctionRowNotice::PreferencesUnreadable)]
    );
    std::fs::write(&path, br#"{"functionRowBackend":"WindowsHook"}"#).unwrap();
    now += Duration::from_secs(1);
    assert_eq!(preference.poll(now), Some(Backend::WindowsHook));

    // Unreadable before any successful read: nothing is selected.
    std::fs::write(&path, b"[]").unwrap();
    let mut fresh = FilePreference::new(path, ignore);
    assert_eq!(fresh.poll(start), None);
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn a_journal_of_this_boot_that_names_the_row_refuses_the_windows_hook() {
    let directory = scratch("journal");
    let mut guard = JournalGuard::new(directory.clone(), None);
    assert_eq!(guard.inspect(), Ownership::Clear);
    let boot = crate::session_native::time::boot_identity().unwrap();
    let journal = |boot: &str, features: u8| {
        format!(r#"{{"BootIdentity":"{boot}","BaselineHooks":[],"Features":{features}}}"#)
    };
    for (name, features, owns) in [
        ("function-row-driver-ownership.json", 2, true),
        ("snaptap-driver-ownership.json", 3, true),
        // A SnapTap-only session never owns the row.
        ("snaptap-driver-ownership.json", 1, false),
    ] {
        let path = directory.join(name);
        std::fs::write(&path, journal(&boot, features)).unwrap();
        let expected = if owns {
            Ownership::JournalOwned
        } else {
            Ownership::Clear
        };
        assert_eq!(guard.inspect(), expected, "{name} {features}");
        // A strictly earlier boot's subscription cannot have survived.
        std::fs::write(&path, journal("2020-01-01T00:00:00.0000000Z", features)).unwrap();
        assert_eq!(guard.inspect(), Ownership::Clear, "{name} {features}");
        // A journal that cannot be read may own the row.
        std::fs::write(&path, b"").unwrap();
        assert_eq!(guard.inspect(), Ownership::Unobservable, "{name}");
        std::fs::remove_file(path).unwrap();
    }
    assert_eq!(guard.inspect(), Ownership::Clear);
    let mut missing = JournalGuard::new(directory.join("absent"), None);
    assert_eq!(missing.inspect(), Ownership::Clear);
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn the_driver_owner_holds_the_row_before_any_journal_is_read() {
    use crate::session_native::input_owner::InputOwner;
    let directory = scratch("driver-owner");
    let driver = Arc::new(InputOwner::default());
    let mut guard = JournalGuard::new(directory.clone(), Some(Arc::clone(&driver)));
    assert_eq!(guard.inspect(), Ownership::Clear);
    // An unreadable journal is not read while the owner holds the row.
    std::fs::write(directory.join("function-row-driver-ownership.json"), b"").unwrap();
    driver.launching(true, true);
    driver.started();
    assert_eq!(guard.inspect(), Ownership::DriverHolds);
    driver.latch_recovery();
    driver.retired();
    assert_eq!(guard.inspect(), Ownership::DriverRecoveryRequired);
    driver.launching(true, true);
    driver.clear_recovery();
    assert_eq!(guard.inspect(), Ownership::Unobservable);
    // An owner of A/D alone leaves the row to the journals.
    driver.launching(true, false);
    driver.started();
    std::fs::remove_file(directory.join("function-row-driver-ownership.json")).unwrap();
    assert_eq!(guard.inspect(), Ownership::Clear);
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn the_stop_bound_covers_the_service_exchanges_a_stop_cannot_withdraw() {
    use super::service::STOP_REPLY_GRACE;
    use crate::session_native::service_client::REPORT_CONNECT_BUDGET;
    // A written press is cut, the neutralizing release and the key's release
    // are not sent, and the reset's release is written and cut, then the
    // hook's own retirement.
    let chain = 3 * REPORT_CONNECT_BUDGET + 2 * STOP_REPLY_GRACE;
    assert!(super::Timing::INSTALLED.retire >= chain + Duration::from_secs(2));
    // The installed relaunch waits ten seconds for the Agent to exit.
    assert_eq!(super::Timing::INSTALLED.retire, Duration::from_millis(8500));
    assert!(super::Timing::INSTALLED.retire < Duration::from_secs(10));
}

#[test]
fn the_hook_installs_only_after_the_worker_signals_that_it_is_primed() {
    let (primed, ready) = prime_signal();
    let installed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hook = std::thread::spawn({
        let installed = Arc::clone(&installed);
        move || {
            after_prime(&ready, Duration::from_secs(60), || {
                installed.store(true, SeqCst);
            });
        }
    });
    // The pass-through window lasts as long as the worker is not primed: no
    // hook exists, so no key is suppressed, and nothing else waits for it.
    std::thread::sleep(Duration::from_millis(100));
    assert!(!installed.load(SeqCst));
    primed();
    hook.join().unwrap();
    assert!(installed.load(SeqCst));
}

#[test]
fn the_hook_installs_after_the_prime_wait_without_a_signal_or_with_a_lost_worker() {
    // No signal: the wait is the bound of the pass-through window.
    let (primed, ready) = prime_signal();
    let started = Instant::now();
    let wait = Duration::from_millis(150);
    assert!(after_prime(&ready, wait, || true));
    assert!(started.elapsed() >= wait);
    drop(primed);
    // A worker that ended without signaling does not hold the hook for the wait.
    let (primed, ready) = prime_signal();
    drop(primed);
    let started = Instant::now();
    assert!(after_prime(&ready, Duration::from_secs(60), || true));
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// Managed re-creates a source whose hook could not be kept after one second
/// (`ObserveSourceCompletionAsync`): a run that retired cleanly because
/// Windows kept removing its hook, or because a new one could not be
/// installed, starts again after the backoff. It left nothing to settle, so it
/// waits for no input.
#[test]
fn a_run_that_lost_its_hook_is_recreated_after_the_backoff() {
    for error in [HookError::HookLost, HookError::Replace(5)] {
        let now = Instant::now();
        let rig = Rig::new();
        rig.status("RZ09-0581", now);
        {
            let mut state = rig.hooks.0.lock().unwrap();
            state.settle = Some(true);
            state.down = true;
        }
        let mut supervisor = rig.supervisor(local, ignore);
        supervisor.step(now, false).unwrap();
        rig.finish(Retirement {
            clean: true,
            error: Some(error),
        });
        supervisor.step(now, false).unwrap();
        supervisor.step(now + RETRY / 2, false).unwrap();
        assert_eq!(rig.starts(), 1, "{error:?}");
        supervisor.step(now + RETRY, false).unwrap();
        let state = rig.hooks.0.lock().unwrap();
        assert_eq!(state.starts.len(), 2, "{error:?}");
        assert!(state.starts[1].previous_windows_hook_retired);
        assert_eq!(state.settled, 0, "{error:?}");
    }
}

/// A failed install, a message loop that failed with its hook removed, and a
/// run settled after uncertain output start again after the backoff, as
/// managed re-creates a failed source after one second. A persistent failure
/// retries no more often than a run reinstalls its hook: three times within
/// ten seconds.
#[test]
fn a_failed_run_is_retried_within_the_reinstall_bound() {
    for (clean, error) in [
        (true, Some(HookError::Install(5))),
        (true, Some(HookError::WakeEvent(8))),
        (
            true,
            Some(HookError::MessageLoop(MessageLoopError::Native(5))),
        ),
        (
            true,
            Some(HookError::MessageLoop(MessageLoopError::UnexpectedQuit)),
        ),
        (
            false,
            Some(HookError::MessageLoop(MessageLoopError::Native(5))),
        ),
        (false, None),
    ] {
        events();
        let now = Instant::now();
        let rig = Rig::new();
        rig.status("RZ09-0581", now);
        rig.hooks.0.lock().unwrap().settle = Some(true);
        let mut supervisor = rig.supervisor(local, record);
        let mut starts = Vec::new();
        for tick in 0..=40 {
            let at = now + RETRY / 2 * tick;
            supervisor.step(at, false).unwrap();
            if rig.hooks.0.lock().unwrap().finished {
                continue;
            }
            starts.push(tick);
            rig.finish(Retirement { clean, error });
            supervisor.step(at, false).unwrap();
        }
        // Retries at one-second backoffs until three were spent within ten
        // seconds, then whenever the window has room again.
        assert_eq!(starts, [0, 2, 4, 6, 22, 24, 26], "{error:?}");
        assert_eq!(
            events().len(),
            starts.len(),
            "one retirement recorded per attempt: {error:?}"
        );
        let state = rig.hooks.0.lock().unwrap();
        assert!(
            state
                .starts
                .iter()
                .all(|startup| startup.previous_windows_hook_retired),
            "{error:?}"
        );
    }
}

/// A layer feed that cannot start is recorded with its Win32 error, whether
/// the sink refused it at once or its registration failed later.
#[test]
fn a_feed_that_cannot_start_is_recorded() {
    events();
    note_input(record, Ok(()));
    assert_eq!(events(), []);
    note_input(record, Err(5));
    assert_eq!(
        events(),
        [Event::FunctionRow(
            FunctionRowNotice::LayerInputUnavailable(5)
        )]
    );
}

/// The layer shortcuts this build performs: the touchpad toggle always, Fn+P
/// only with the performance shortcut role's queue, and Fn+R only with the
/// refresh-rate write built, while the Display endpoint publishes its route.
/// A shortcut it cannot perform passes through.
#[test]
fn the_layer_shortcuts_follow_what_this_build_performs() {
    let now = Instant::now();
    let refresh = cfg!(openblade_function_row_refresh);
    for (performance, routed) in [(false, false), (true, false), (false, true), (true, true)] {
        let rig = Rig::new();
        rig.admission.attach(Box::new(rig.hooks.1.clone()));
        rig.status("RZ09-0484", now);
        // What the hook holds: the last published, as nothing is published
        // without a change.
        let held = std::cell::Cell::new((false, false, false));
        let performed = || {
            for published in rig.hooks.1.layer() {
                if let Layer::Observation(layer, _) = published {
                    held.set((layer.performance, layer.refresh_rate, layer.touchpad));
                }
            }
            held.get()
        };
        effects::admit(&rig.admission, performance, routed);
        assert_eq!(performed(), (performance, refresh && routed, true));
        // The endpoint's publication and withdrawal are followed as they
        // happen, with Fn+P unchanged.
        #[cfg(openblade_function_row_display)]
        {
            use crate::session_native::display_query::DisplayPort;
            let port = Arc::new(DisplayPort::<()>::default());
            effects::watch(&rig.admission, performance, &port);
            assert_eq!(performed(), (performance, false, true));
            let publication = port.publish(());
            assert_eq!(performed(), (performance, refresh, true));
            drop(publication);
            assert_eq!(performed(), (performance, false, true));
        }
    }
}

/// The capabilities with these host-managed laptop controls.
#[cfg(feature = "agent-snap-tap-driver-v1")]
fn hosting(controls: Value) -> (&'static str, Option<Value>) {
    let mut capabilities = capabilities(json!(true));
    capabilities["hostManagedLaptopControls"] = controls;
    ("capabilities", Some(capabilities))
}

/// The recorded managed loop on a RZ09-0484: its row admission, its primary
/// mode and its Fn resets, as the relay publishes them after each step.
#[cfg(feature = "agent-snap-tap-driver-v1")]
#[test]
fn the_managed_loop_s_recorded_driver_rows_are_relayed() {
    use crate::{
        service_status::driver_row_vectors, session_native::service_client::tests::recorded_update,
    };
    let rows = driver_row_vectors();
    assert_eq!(rows.len(), 8);
    for (name, steps) in rows {
        let admission = Admission::observing(Arc::new(FunctionKey::default()));
        let mut resets = admission.published(Instant::now()).resets;
        assert_eq!(resets, 0);
        let mut pending = admission.fn_resets();
        for (index, (step, expect)) in steps.into_iter().enumerate() {
            let (update, verified) = recorded_update(step);
            let published = publish_status(&admission, &update, || {
                if verified {
                    Ok(())
                } else {
                    Err(std::io::Error::other("origin lost"))
                }
            });
            assert_eq!(published.is_ok(), verified, "{name} step {index}");
            let relayed = admission.published(Instant::now());
            let row = relayed.status.filter(|status| status.host_row);
            assert_eq!(row.is_some(), expect.admitted, "{name} step {index}");
            if let Some(row) = row {
                assert_eq!(row.device, Device::Rz09_0484, "{name} step {index}");
                assert_eq!(row.primary, expect.primary, "{name} step {index}");
            }
            assert_eq!(
                relayed.resets != resets,
                expect.reset,
                "{name} step {index}"
            );
            // What the prompt push waits for, once per reset.
            assert_eq!(
                pending.has_changed().unwrap(),
                expect.reset,
                "{name} step {index}"
            );
            pending.mark_unchanged();
            resets = relayed.resets;
        }
    }
}

/// A lapsed status is not relayed, but the count it leaves behind is: the
/// worker still learns of every reset.
#[cfg(feature = "agent-snap-tap-driver-v1")]
#[test]
fn the_reset_count_outlives_the_status_it_came_with() {
    let now = Instant::now();
    let admission = Admission::default();
    let host = snapshot(&[
        ("deviceVerified", Some(json!(true))),
        ("firmware", Some(firmware("RZ09-0484"))),
        hosting(json!([1, 2])),
    ]);
    admission.observe(&host, now + LEASE);
    let first = admission.published(now);
    assert!(first.status.is_some_and(|status| status.host_row));
    let lapsed = admission.published(now + LEASE);
    assert_eq!((lapsed.resets, lapsed.status), (first.resets, None));
    // The same status again resets nothing.
    admission.observe(&host, now + LEASE);
    assert_eq!(admission.published(now), first);
}

/// The display-brightness keys on a RZ09-0484: the managed Service offers no
/// HID usage there (`WindowsRazerDisplayBrightnessHidTransport` admits only
/// the RZ09-0581's and RZ09-0528's driver stacks), so its keys take the
/// relayed panel step, which follows this Agent's own route alone.
#[cfg(feature = "agent-snap-tap-driver-v1")]
#[test]
fn the_rz09_0484_s_display_keys_take_the_panel_step() {
    let now = Instant::now();
    let admission = Admission::default();
    admission.observe(
        &snapshot(&[
            ("deviceVerified", Some(json!(true))),
            ("firmware", Some(firmware("RZ09-0484"))),
            ("displayBrightnessHidAvailability", Some(json!(0))),
            hosting(json!([1, 2])),
        ]),
        now + LEASE,
    );
    for route in [true, false] {
        admission.set_performable(super::effects::performable(route));
        let status = admission.relay_status(now).unwrap();
        assert!(status.host_row && !status.display_usage);
        assert_eq!(
            status.panel_step,
            route && cfg!(openblade_function_row_brightness)
        );
    }
}

/// What the Razer-driver worker's relay forwards: the fresh status of an
/// admitted model, with its own device, mode and offered operations.
#[cfg(feature = "agent-snap-tap-driver-v1")]
#[test]
fn the_driver_relay_status_projects_the_admission_exactly() {
    use crate::session_native::keyboard_driver::relay::wire::{DriverMode as Relayed, RowStatus};
    let now = Instant::now();
    let admission = Admission::default();
    assert_eq!(admission.relay_status(now), None, "nothing known");
    let keyboard = ("capabilities", Some(capabilities(json!(true))));
    let usage = ("displayBrightnessHidAvailability", Some(json!(1)));
    let with = |model: &str, driver: Value, primary: Value, extra: &[(&str, Option<Value>)]| {
        let mut members = vec![
            ("deviceVerified", Some(json!(true))),
            ("firmware", Some(firmware(model))),
            ("keyboardDriverModeActive", Some(driver)),
            ("functionKeyPrimary", Some(primary)),
        ];
        members.extend_from_slice(extra);
        snapshot(&members)
    };
    let status = |model: &str, driver: Value, extra: &[(&str, Option<Value>)]| {
        with(model, driver, json!(1), extra)
    };
    admission.observe(
        &status("RZ09-0581", json!(true), std::slice::from_ref(&keyboard)),
        now + LEASE,
    );
    assert_eq!(
        admission.relay_status(now),
        Some(RowStatus {
            device: Device::Rz09_0581,
            primary: Some(PrimaryMode::MultimediaKeys),
            driver_mode: Relayed::Active,
            keyboard_brightness: true,
            display_usage: false,
            panel_step: false,
            host_row: false,
        })
    );
    // The panel step follows what the hook performs itself: the display
    // keys only with its route published (`effects::performable`).
    admission.set_performable(super::effects::performable(true));
    assert_eq!(
        admission.relay_status(now).map(|status| status.panel_step),
        Some(cfg!(openblade_function_row_brightness))
    );
    admission.set_performable(super::effects::performable(false));
    assert_eq!(
        admission.relay_status(now).map(|status| status.panel_step),
        Some(false)
    );
    admission.observe(
        &status("RZ09-0528", json!(null), std::slice::from_ref(&usage)),
        now + LEASE,
    );
    let offered = admission.relay_status(now).unwrap();
    assert_eq!(
        (
            offered.device,
            offered.driver_mode,
            offered.keyboard_brightness,
            offered.display_usage
        ),
        (Device::Rz09_0528, Relayed::Unknown, false, true)
    );
    assert_eq!(admission.relay_status(now + LEASE), None);
    assert!(
        admission
            .relay_status(now + LEASE - Duration::from_millis(1))
            .is_some()
    );
    // The RZ09-0484's row is not the hook's: it names the model, but admits
    // the row only with `FunctionKeyPrimary` left to the host.
    admission.observe(
        &status("RZ09-0484", json!(true), &[keyboard, usage.clone()]),
        now + LEASE,
    );
    assert_eq!(
        admission.relay_status(now),
        Some(RowStatus {
            device: Device::Rz09_0484,
            primary: None,
            driver_mode: Relayed::Active,
            keyboard_brightness: true,
            display_usage: true,
            panel_step: false,
            host_row: false,
        })
    );
    // Any other model, one of the layer's among them, is not relayed, whatever
    // the host manages.
    for model in ["RZ09-0483", "RZ09-0530", "RZ09-048", "rz09-0484"] {
        admission.observe(
            &status(model, json!(true), &[hosting(json!([1, 2]))]),
            now + LEASE,
        );
        assert_eq!(admission.relay_status(now), None, "{model}");
    }
    // Nor does the host's control give the other two models that row.
    for model in ["RZ09-0581", "RZ09-0528"] {
        admission.observe(
            &status(model, json!(true), &[hosting(json!([1, 2]))]),
            now + LEASE,
        );
        assert!(!admission.relay_status(now).unwrap().host_row, "{model}");
    }
    admission.observe(&status("RZ09-0581", json!(true), &[]), now + LEASE);
    assert!(admission.relay_status(now).is_some());
    admission.invalidate();
    assert_eq!(admission.relay_status(now), None);
    // Each driver mode and primary mode as the Service reports it; an
    // inactive driver is never relayed as active or unknown.
    for (driver, relayed) in [
        (json!(true), Relayed::Active),
        (json!(false), Relayed::Inactive),
        (json!(null), Relayed::Unknown),
    ] {
        for (primary, mode) in [
            (json!(0), Some(PrimaryMode::FunctionKeys)),
            (json!(1), Some(PrimaryMode::MultimediaKeys)),
            (json!(2), None),
        ] {
            admission.observe(
                &with("RZ09-0581", driver.clone(), primary.clone(), &[]),
                now + LEASE,
            );
            let relay = admission.relay_status(now).unwrap();
            assert_eq!(
                (relay.driver_mode, relay.primary),
                (relayed, mode),
                "{driver} {primary}"
            );
        }
    }
}
