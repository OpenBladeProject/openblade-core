//! The interface layout, construction order and interface calls against
//! managed's recorded COM contract, over scripted objects that log every
//! call. No COM class is activated.
use super::*;
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::CString,
    mem::{offset_of, size_of},
    ptr::null_mut,
    rc::Rc,
};

const VECTORS: &str = include_str!("../../../../../../tests/data/thx-helper-legacy-vectors.json");
const S_OK: i32 = 0;
const E_FAIL: i32 = 0x8000_4005_u32 as i32;
const PROCESS: u32 = 4321;
const SERVICE: u32 = 77;

fn adapter() -> Value {
    serde_json::from_str::<Value>(VECTORS).unwrap()["adapter"].clone()
}

type Log = Rc<RefCell<Vec<String>>>;

/// What a scripted object answers.
#[derive(Clone)]
struct Answers {
    init: i32,
    output: [u16; 80],
    spatial: i32,
    listening: i32,
    set: i32,
    size: u64,
}

impl Default for Answers {
    fn default() -> Self {
        let mut output = [0u16; 80];
        for (unit, byte) in output.iter_mut().zip(b"{0.0.0.00000000}.{a}") {
            *unit = u16::from(*byte);
        }
        Self {
            init: S_OK,
            output,
            spatial: 1,
            listening: 0,
            set: S_OK,
            size: 0,
        }
    }
}

/// The part of every scripted object its functions read, whatever its
/// vtable layout: it precedes the table in [`Object`].
#[repr(C)]
struct Header {
    vtable: *const c_void,
    name: &'static str,
    log: Log,
    releases: Cell<u32>,
    answers: Answers,
}

#[repr(C)]
struct Object<T> {
    header: Header,
    table: T,
}

/// # Safety
/// `raw` is a scripted [`Object`].
unsafe fn header<'a>(raw: Raw) -> &'a Header {
    unsafe { &*raw.cast::<Header>() }
}

unsafe extern "system" fn release(raw: Raw) -> u32 {
    let header = unsafe { header(raw) };
    header.releases.set(header.releases.get() + 1);
    header
        .log
        .borrow_mut()
        .push(format!("release {}", header.name));
    0
}

unsafe extern "system" fn init(raw: Raw, process_id: u32) -> i32 {
    let header = unsafe { header(raw) };
    header
        .log
        .borrow_mut()
        .push(format!("init {} {process_id}", header.name));
    header.answers.init
}

unsafe extern "system" fn get_output_device(raw: Raw, output: *mut u16) -> i32 {
    let header = unsafe { header(raw) };
    header.log.borrow_mut().push("getOutputDevice".into());
    unsafe { output.copy_from_nonoverlapping(header.answers.output.as_ptr(), 80) };
    S_OK
}

unsafe extern "system" fn get_spatial(raw: Raw, value: *mut i32) -> i32 {
    let header = unsafe { header(raw) };
    header.log.borrow_mut().push("getSpatial".into());
    unsafe { *value = header.answers.spatial };
    S_OK
}

unsafe extern "system" fn get_listening_mode(raw: Raw, value: *mut i32) -> i32 {
    let header = unsafe { header(raw) };
    header.log.borrow_mut().push("getListeningMode".into());
    unsafe { *value = header.answers.listening };
    S_OK
}

unsafe extern "system" fn set_spatial(
    raw: Raw,
    originator: *const c_char,
    enabled: i32,
    size: *mut u64,
    notification: *mut u8,
) -> i32 {
    let header = unsafe { header(raw) };
    let originator = unsafe { CStr::from_ptr(originator) }.to_string_lossy();
    // The whole fixed buffer is writable.
    unsafe { notification.add(NOTIFICATION - 1).write(0) };
    header
        .log
        .borrow_mut()
        .push(format!("setSpatial {originator} {enabled}"));
    unsafe { *size = header.answers.size };
    header.answers.set
}

fn unknown() -> UnknownVtable {
    UnknownVtable {
        query_interface: std::ptr::null(),
        add_ref: std::ptr::null(),
        release,
    }
}

/// A scripted object: leaked, so a test that releases it can still read
/// its header.
fn object<T: 'static>(
    name: &'static str,
    log: &Log,
    answers: Answers,
    table: T,
) -> &'static Object<T> {
    let object = Box::leak(Box::new(Object {
        header: Header {
            vtable: std::ptr::null(),
            name,
            log: log.clone(),
            releases: Cell::new(0),
            answers,
        },
        table,
    }));
    object.header.vtable = (&raw const object.table).cast();
    object
}

fn settings(log: &Log, answers: Answers) -> &'static Object<SettingsVtable> {
    object(
        "settings",
        log,
        answers,
        SettingsVtable {
            unknown: unknown(),
            init,
            unused: [std::ptr::null(); 9],
            get_output_device,
        },
    )
}

fn thx(log: &Log, answers: Answers) -> &'static Object<ThxVtable> {
    object(
        "thx",
        log,
        answers,
        ThxVtable {
            unknown: unknown(),
            init,
            get_spatial_processing_state: get_spatial,
            set_spatial_processing_state: set_spatial,
            unused: [std::ptr::null(); 7],
            get_listening_mode,
        },
    )
}

fn raw<T>(object: &'static Object<T>) -> Raw {
    (&raw const *object).cast_mut().cast()
}

/// Logs `event` when dropped: a scripted apartment or server pin.
struct Logged {
    log: Log,
    event: &'static str,
}

impl Drop for Logged {
    fn drop(&mut self) {
        self.log.borrow_mut().push(self.event.into());
    }
}

fn pin(log: &Log) -> Logged {
    Logged {
        log: log.clone(),
        event: "unpin",
    }
}

/// The checks and activations of one construction.
struct Script {
    log: Log,
    /// The call (counted from 1) at which the registration check fails.
    registration_fails_at: Option<usize>,
    registrations: Cell<usize>,
    apartment: Result<(), &'static str>,
    services: RefCell<VecDeque<Result<u32, &'static str>>>,
    created: VecDeque<(i32, Raw)>,
}

impl Script {
    fn new(log: &Log, created: impl IntoIterator<Item = (i32, Raw)>) -> Self {
        Self {
            log: log.clone(),
            registration_fails_at: None,
            registrations: Cell::new(0),
            apartment: Ok(()),
            services: RefCell::new(VecDeque::new()),
            created: created.into_iter().collect(),
        }
    }
}

/// The scripted apartment's and the create calls' log entries.
fn enter(
    log: &Log,
    concurrency: u32,
    result: Result<(), &'static str>,
) -> Result<Logged, &'static str> {
    log.borrow_mut().push(format!("apartment {concurrency}"));
    result.map(|()| Logged {
        log: log.clone(),
        event: "leave apartment",
    })
}

fn create_entry(class: u128, context: u32, interface: u128) -> String {
    format!("create {class:032x} {context:#x} {interface:032x}")
}

// SAFETY: every scripted pointer is null or a scripted object of the
// requested interface's layout, which the tests hand over once.
unsafe impl Activator for Script {
    type Apartment = Logged;

    fn verify_registration(&self) -> Result<(), &'static str> {
        self.log.borrow_mut().push("registration".into());
        let call = self.registrations.get() + 1;
        self.registrations.set(call);
        match self.registration_fails_at {
            Some(at) if at == call => Err("InvalidDataException"),
            _ => Ok(()),
        }
    }

    fn running_service(&self) -> Result<u32, &'static str> {
        self.log.borrow_mut().push("service".into());
        self.services
            .borrow_mut()
            .pop_front()
            .unwrap_or(Ok(SERVICE))
    }

    fn enter_apartment(&mut self, concurrency: u32) -> Result<Logged, &'static str> {
        enter(&self.log, concurrency, self.apartment)
    }

    fn create_instance(&mut self, class: u128, context: u32, interface: u128) -> (i32, Raw) {
        self.log
            .borrow_mut()
            .push(create_entry(class, context, interface));
        self.created.pop_front().unwrap()
    }
}

type ScriptedAdapter = Adapter<Script, Logged>;

fn adapter_for(script: Script, originator: &str) -> Result<ScriptedAdapter, &'static str> {
    let log = script.log.clone();
    let originator = CString::new(originator).unwrap();
    Adapter::connect(script, pin(&log), originator, PROCESS)
}

/// The create call managed makes for a class and interface named in the
/// recorded adapter.
fn create(class: &str, interface: &str) -> String {
    let adapter = adapter();
    create_entry(
        guid(adapter[class].as_str().unwrap()),
        adapter["activationContext"].as_u64().unwrap() as u32,
        guid(adapter[interface].as_str().unwrap()),
    )
}

fn taken(log: &Log) -> Vec<String> {
    std::mem::take(&mut *log.borrow_mut())
}

#[test]
fn the_activation_constants_are_managed_s() {
    let adapter = adapter();
    assert_eq!(adapter["activationContext"], ACTIVATION_CONTEXT);
    assert_eq!(adapter["nullObject"], NO_OBJECT);
    // Managed passes 0, `COINIT_MULTITHREADED`, as a literal.
    assert_eq!(
        MULTITHREADED,
        windows_sys::Win32::System::Com::COINIT_MULTITHREADED as u32
    );
}

#[test]
fn each_called_method_sits_at_managed_s_slot() {
    let adapter = adapter();
    let slot = |offset: usize| offset / size_of::<Slot>();
    assert_eq!(slot(offset_of!(UnknownVtable, release)), 2);
    for (method, offset) in [
        ("Init", offset_of!(SettingsVtable, init)),
        (
            "GetOutputDevice",
            offset_of!(SettingsVtable, get_output_device),
        ),
    ] {
        assert_eq!(
            adapter["slots"]["settings"][method],
            slot(offset),
            "{method}"
        );
    }
    for (method, offset) in [
        ("Init", offset_of!(ThxVtable, init)),
        (
            "GetSpatialProcessingState",
            offset_of!(ThxVtable, get_spatial_processing_state),
        ),
        (
            "SetSpatialProcessingState",
            offset_of!(ThxVtable, set_spatial_processing_state),
        ),
        (
            "GetListeningMode",
            offset_of!(ThxVtable, get_listening_mode),
        ),
    ] {
        assert_eq!(adapter["slots"]["thx"][method], slot(offset), "{method}");
    }
    // Each table ends at its last called method.
    assert_eq!(size_of::<SettingsVtable>(), 14 * size_of::<Slot>());
    assert_eq!(size_of::<ThxVtable>(), 14 * size_of::<Slot>());
}

#[test]
fn a_null_pointer_is_never_owned() {
    // SAFETY: a null pointer owns nothing.
    assert!(unsafe { Com::<ThxVtable>::adopt(null_mut()) }.is_none());
    let log = Log::default();
    // A failed activation without an object fails as managed's HRESULT
    // does; a successful one without an object as managed's
    // `GetObjectForIUnknown` does. Neither releases anything.
    let mut script = Script::new(&log, [(E_FAIL, null_mut()), (S_OK, null_mut())]);
    assert_eq!(
        activate::<ThxVtable>(&mut script, THX_CLASS, THX_INTERFACE).err(),
        Some("COMException")
    );
    assert_eq!(
        activate::<ThxVtable>(&mut script, THX_CLASS, THX_INTERFACE).err(),
        Some("ArgumentNullException")
    );
    assert!(taken(&log).iter().all(|call| call.starts_with("create")));
}

#[test]
fn an_object_returned_by_a_failed_activation_is_released_once() {
    let log = Log::default();
    let failed = thx(&log, Answers::default());
    let kept = thx(&log, Answers::default());
    let mut script = Script::new(&log, [(E_FAIL, raw(failed)), (S_OK, raw(kept))]);
    assert_eq!(
        activate::<ThxVtable>(&mut script, THX_CLASS, THX_INTERFACE).err(),
        Some("COMException")
    );
    assert_eq!(failed.header.releases.get(), 1);
    let owned = activate::<ThxVtable>(&mut script, THX_CLASS, THX_INTERFACE).unwrap();
    assert_eq!(kept.header.releases.get(), 0);
    drop(owned);
    assert_eq!(kept.header.releases.get(), 1);
}

#[test]
fn construction_and_disposal_follow_managed_order() {
    let log = Log::default();
    let settings = settings(&log, Answers::default());
    let thx = thx(&log, Answers::default());
    let script = Script::new(&log, [(S_OK, raw(settings)), (S_OK, raw(thx))]);
    let adapter = adapter_for(script, "OpenBlade-originator").unwrap();
    let recheck = ["registration", "service"].map(String::from);
    let mut expected: Vec<String> = ["registration", "apartment 0", "service"]
        .map(String::from)
        .to_vec();
    expected.push(create("settingsClass", "settingsInterface"));
    expected.extend(recheck.clone());
    expected.push(format!("init settings {PROCESS}"));
    expected.extend(recheck.clone());
    expected.push(create("thxClass", "thxInterface"));
    expected.extend(recheck);
    expected.push(format!("init thx {PROCESS}"));
    assert_eq!(taken(&log), expected);
    // Managed `Dispose`: THX, then the settings, once each, then the
    // apartment, then the server pin.
    drop(adapter);
    assert_eq!(
        taken(&log),
        [
            "release thx",
            "release settings",
            "leave apartment",
            "unpin"
        ]
    );
}

#[test]
fn nothing_is_activated_before_the_registration_and_service_pass() {
    let log = Log::default();
    let mut script = Script::new(&log, []);
    script.registration_fails_at = Some(1);
    assert_eq!(adapter_for(script, "o").err(), Some("InvalidDataException"));
    assert_eq!(taken(&log), ["registration", "unpin"]);

    let mut script = Script::new(&log, []);
    script.apartment = Err("COMException");
    assert_eq!(adapter_for(script, "o").err(), Some("COMException"));
    assert_eq!(taken(&log), ["registration", "apartment 0", "unpin"]);

    let script = Script::new(&log, []);
    script
        .services
        .borrow_mut()
        .push_back(Err("InvalidOperationException"));
    assert_eq!(
        adapter_for(script, "o").err(),
        Some("InvalidOperationException")
    );
    assert_eq!(
        taken(&log),
        [
            "registration",
            "apartment 0",
            "service",
            "leave apartment",
            "unpin"
        ]
    );
}

/// A change to a construction's script.
type Setup = fn(&mut Script);

/// The service's process ID as each of `count` calls reads it, the last
/// one changed.
fn service_changes_at(script: &mut Script, count: usize) {
    let mut services: VecDeque<_> = std::iter::repeat_n(Ok(SERVICE), count - 1).collect();
    services.push_back(Ok(SERVICE + 1));
    script.services = RefCell::new(services);
}

#[test]
fn a_fault_after_an_activation_releases_what_was_activated() {
    // Each fault after the settings activation ends the construction with
    // every activated interface released once, THX first, then the
    // apartment left and the pin dropped, and nothing activated after it.
    struct Case {
        name: &'static str,
        setup: Setup,
        settings_init: i32,
        thx_created: (i32, bool),
        thx_init: i32,
        error: &'static str,
        /// Whether THX was activated before the fault.
        thx_activated: bool,
    }
    let case = |name, setup: Setup, error, thx_activated| Case {
        name,
        setup,
        settings_init: S_OK,
        thx_created: (S_OK, true),
        thx_init: S_OK,
        error,
        thx_activated,
    };
    let cases = [
        case(
            "service changed after the settings activation",
            |script| service_changes_at(script, 2),
            "InvalidOperationException",
            false,
        ),
        case(
            "registration changed after the settings activation",
            |script| script.registration_fails_at = Some(2),
            "InvalidDataException",
            false,
        ),
        Case {
            settings_init: E_FAIL,
            ..case("settings Init failed", |_| (), "COMException", false)
        },
        case(
            "service changed before the THX activation",
            |script| service_changes_at(script, 3),
            "InvalidOperationException",
            false,
        ),
        case(
            "registration changed before the THX activation",
            |script| script.registration_fails_at = Some(3),
            "InvalidDataException",
            false,
        ),
        Case {
            thx_created: (E_FAIL, false),
            ..case("THX activation failed", |_| (), "COMException", false)
        },
        Case {
            thx_created: (S_OK, false),
            ..case("THX activation returned nothing", |_| (), NO_OBJECT, false)
        },
        case(
            "service changed after the THX activation",
            |script| service_changes_at(script, 4),
            "InvalidOperationException",
            true,
        ),
        case(
            "registration changed after the THX activation",
            |script| script.registration_fails_at = Some(4),
            "InvalidDataException",
            true,
        ),
        Case {
            thx_init: E_FAIL,
            ..case("THX Init failed", |_| (), "COMException", true)
        },
    ];
    let log = Log::default();
    for case in cases {
        let name = case.name;
        let settings = settings(
            &log,
            Answers {
                init: case.settings_init,
                ..Answers::default()
            },
        );
        let thx = thx(
            &log,
            Answers {
                init: case.thx_init,
                ..Answers::default()
            },
        );
        let (status, object) = case.thx_created;
        let created = if object { raw(thx) } else { null_mut() };
        let mut script = Script::new(&log, [(S_OK, raw(settings)), (status, created)]);
        (case.setup)(&mut script);
        assert_eq!(adapter_for(script, "o").err(), Some(case.error), "{name}");
        let log = taken(&log);
        let creates = log.iter().filter(|call| call.starts_with("create")).count();
        let thx_attempted = case.thx_activated || case.thx_created != (S_OK, true);
        assert_eq!(
            creates,
            if thx_attempted { 2 } else { 1 },
            "{name}: {log:?}"
        );
        assert_eq!(settings.header.releases.get(), 1, "{name}");
        assert_eq!(
            thx.header.releases.get(),
            u32::from(case.thx_activated),
            "{name}"
        );
        let inits = log
            .iter()
            .filter(|call| call.starts_with("init thx"))
            .count();
        assert_eq!(inits, usize::from(case.thx_init != S_OK), "{name}");
        let release = log
            .iter()
            .position(|call| call.starts_with("release"))
            .unwrap();
        let mut tail = Vec::new();
        if case.thx_activated {
            tail.push("release thx");
        }
        tail.extend(["release settings", "leave apartment", "unpin"]);
        assert_eq!(log[release..], tail, "{name}");
    }
}

fn connected(log: &Log, answers: Answers, originator: &str) -> ScriptedAdapter {
    let settings = settings(log, answers.clone());
    let thx = thx(log, answers);
    let script = Script::new(log, [(S_OK, raw(settings)), (S_OK, raw(thx))]);
    let adapter = adapter_for(script, originator).unwrap();
    taken(log);
    adapter
}

#[test]
fn a_read_parses_the_three_getters() {
    let log = Log::default();
    let mut adapter = connected(&log, Answers::default(), "o");
    assert_eq!(
        adapter.read(),
        Ok(NativeState {
            output_device_id: "{0.0.0.00000000}.{a}".into(),
            spatial_enabled: true,
            listening_mode_is_headphones: false,
        })
    );
    assert_eq!(
        taken(&log),
        ["getOutputDevice", "getSpatial", "getListeningMode"]
    );
    let mut invalid = connected(
        &log,
        Answers {
            listening: 2,
            ..Answers::default()
        },
        "o",
    );
    assert_eq!(invalid.read(), Err("InvalidDataException"));
}

#[test]
fn set_spatial_passes_managed_s_arguments() {
    let log = Log::default();
    for row in adapter()["setSpatial"].as_array().unwrap() {
        let originator = row["originator"].as_str().unwrap();
        let mut adapter = connected(&log, Answers::default(), originator);
        assert_eq!(row["notification"], NOTIFICATION);
        assert_eq!(
            adapter.set_spatial(row["enabled"].as_bool().unwrap()),
            Ok(())
        );
        assert_eq!(
            taken(&log),
            [format!("setSpatial {originator} {}", row["argument"])]
        );
    }
    // A failed result or an oversized notification fails after the call.
    for (answers, error) in [
        (
            Answers {
                set: E_FAIL,
                ..Answers::default()
            },
            "COMException",
        ),
        (
            Answers {
                size: 4097,
                ..Answers::default()
            },
            "InvalidDataException",
        ),
    ] {
        let mut adapter = connected(&log, answers, "o");
        assert_eq!(adapter.set_spatial(true), Err(error));
        assert_eq!(taken(&log).len(), 1);
    }
}

/// The two COM calls over scripted objects.
struct ScriptedRuntime {
    log: Log,
    created: VecDeque<(i32, Raw)>,
}

// SAFETY: as `Script`'s.
unsafe impl Runtime for ScriptedRuntime {
    type Apartment = Logged;

    fn enter_apartment(&mut self, concurrency: u32) -> Result<Logged, &'static str> {
        enter(&self.log, concurrency, Ok(()))
    }

    fn create_instance(&mut self, class: u128, context: u32, interface: u128) -> (i32, Raw) {
        self.log
            .borrow_mut()
            .push(create_entry(class, context, interface));
        self.created.pop_front().unwrap()
    }
}

#[test]
fn the_production_activator_checks_the_pinned_server_in_system32() {
    use super::super::server::tests::{SERVER_PATH, SYSTEM, pinned};
    let log = Log::default();
    let runtime = |log: &Log| {
        let settings = settings(log, Answers::default());
        let thx = thx(log, Answers::default());
        ScriptedRuntime {
            log: log.clone(),
            created: [(S_OK, raw(settings)), (S_OK, raw(thx))].into(),
        }
    };
    let activator = Pinned::new(pinned(), runtime(&log), SYSTEM.into());
    assert_eq!(activator.server(), SERVER_PATH);
    let originator = CString::new("o").unwrap();
    let adapter = Adapter::connect(activator, pin(&log), originator, PROCESS).unwrap();
    let calls = taken(&log);
    assert_eq!(calls[0], "apartment 0");
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.starts_with("create"))
            .count(),
        2
    );
    drop(adapter);
    taken(&log);

    // A per-user override fails the registration check before any
    // activation, and a service running another image fails the service
    // check after the apartment.
    let mut overridden = pinned();
    overridden
        .user
        .push(format!(r"Software\Classes\CLSID\{SETTINGS_CLASS}"));
    let activator = Pinned::new(overridden, runtime(&log), SYSTEM.into());
    let originator = CString::new("o").unwrap();
    assert_eq!(
        Adapter::connect(activator, pin(&log), originator, PROCESS).err(),
        Some("InvalidDataException")
    );
    assert_eq!(taken(&log), ["unpin"]);
    let mut moved = pinned();
    moved.image = Some(r"C:\Temp\VSSrv.exe".into());
    let activator = Pinned::new(moved, runtime(&log), SYSTEM.into());
    let originator = CString::new("o").unwrap();
    assert_eq!(
        Adapter::connect(activator, pin(&log), originator, PROCESS).err(),
        Some("InvalidDataException")
    );
    assert_eq!(taken(&log), ["apartment 0", "leave apartment", "unpin"]);
}
