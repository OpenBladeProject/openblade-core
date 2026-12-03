//! Offline tests of the guardian host. Nothing here opens InpOut, a HID
//! device, PawnIO, NVML, the SCM or the real guardian store: the journal
//! runs in a temporary directory, the sampler over a scripted source and
//! clock, and the pin adapter over a fake pin.

use super::journal::{RunJournal, Stage, Storage};
use super::safety::{SamplerWorker, TemperatureSource};
use super::*;
use crate::fan_stop_owner::Safety;
use crate::windows_protected_path::long_temp_dir;
use openblade_domain::fan_stop::EndReason;
use openblade_domain::fan_stop::admission::driver::SERVICE_RUNNING;
use openblade_domain::fan_stop::journal::{FILE_NAME, Files};
use openblade_domain::fan_stop::sampler::{MAXIMUM_SAMPLE_AGE, Reading, SafetySnapshot};
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

// ------------------------------------------------------------------ journal

const RUN: &str = "0123456789abcdef0123456789abcdef";

/// A private temporary store.
struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = long_temp_dir().join(format!(
            "openblade-fan-stop-host-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("store")).unwrap();
        Self { root }
    }

    fn store(&self) -> PathBuf {
        self.root.join("store")
    }

    fn run_root(&self) -> PathBuf {
        self.store().join(RUN)
    }

    fn journal(&self) -> PathBuf {
        self.run_root().join(FILE_NAME)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn open_directory(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

/// The store at a path, with a scripted run-root verdict. The journal's own
/// plain-directory and regular-file checks still run.
struct TestStorage {
    store: PathBuf,
    root_refusal: Option<ErrorKind>,
    journal_refusal: Option<ErrorKind>,
}

impl TestStorage {
    fn at(store: PathBuf) -> Self {
        Self {
            store,
            root_refusal: None,
            journal_refusal: None,
        }
    }
}

impl Storage for TestStorage {
    fn store(&self) -> io::Result<Option<File>> {
        match open_directory(&self.store) {
            Ok(store) => Ok(Some(store)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn verify_run_root(&self, _: &File) -> io::Result<()> {
        self.root_refusal.map_or(Ok(()), |kind| Err(kind.into()))
    }

    fn verify_journal(&self, _: &File) -> io::Result<()> {
        self.journal_refusal.map_or(Ok(()), |kind| Err(kind.into()))
    }
}

fn journal(fixture: &Fixture) -> RunJournal<TestStorage> {
    RunJournal::new(TestStorage::at(fixture.store()), RUN.into())
}

fn with_stages(
    journal: RunJournal<TestStorage>,
    stages: &Arc<Mutex<Vec<Stage>>>,
    fail: Option<Stage>,
) -> RunJournal<TestStorage> {
    let stages = stages.clone();
    journal.with_fault(Box::new(move |stage| {
        stages.lock().unwrap().push(stage);
        if fail == Some(stage) {
            Err(io::Error::other("injected"))
        } else {
            Ok(())
        }
    }))
}

#[test]
fn an_absent_store_run_root_or_file_reads_not_found() {
    let fixture = Fixture::new();
    // The file.
    fs::create_dir(fixture.run_root()).unwrap();
    assert_eq!(
        journal(&fixture).read(16).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    // The run root; the read creates nothing.
    fs::remove_dir(fixture.run_root()).unwrap();
    assert_eq!(
        journal(&fixture).read(16).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(!fixture.run_root().exists());
    // The store.
    fs::remove_dir(fixture.store()).unwrap();
    assert_eq!(
        journal(&fixture).read(16).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn an_absent_store_refuses_creation_and_creates_nothing() {
    let fixture = Fixture::new();
    fs::remove_dir(fixture.store()).unwrap();
    let journal = journal(&fixture);
    assert_eq!(
        journal.create_new(b"header").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(!fixture.store().exists());
    assert!(journal.append(b"record").is_err());
}

#[test]
fn a_refused_check_on_a_present_journal_never_reads_as_not_found() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.run_root()).unwrap();
    fs::write(fixture.journal(), b"header").unwrap();
    for (root, file) in [
        (Some(ErrorKind::NotFound), None),
        (Some(ErrorKind::PermissionDenied), None),
        (None, Some(ErrorKind::NotFound)),
    ] {
        let journal = RunJournal::new(
            TestStorage {
                root_refusal: root,
                journal_refusal: file,
                ..TestStorage::at(fixture.store())
            },
            RUN.into(),
        );
        let error = journal.read(16).unwrap_err();
        assert_ne!(error.kind(), ErrorKind::NotFound, "{root:?} {file:?}");
    }
    assert_eq!(journal(&fixture).read(16).unwrap(), b"header");
}

#[test]
fn a_refused_run_root_creates_no_journal() {
    let fixture = Fixture::new();
    let journal = RunJournal::new(
        TestStorage {
            root_refusal: Some(ErrorKind::PermissionDenied),
            ..TestStorage::at(fixture.store())
        },
        RUN.into(),
    );
    assert_eq!(
        journal.create_new(b"header").unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert!(!fixture.journal().exists());
}

#[test]
fn writes_are_flushed_before_they_return_and_reads_use_the_held_writer() {
    let fixture = Fixture::new();
    let stages = Arc::new(Mutex::new(Vec::new()));
    let journal = with_stages(journal(&fixture), &stages, None);
    journal.create_new(b"header").unwrap();
    assert_eq!(
        *stages.lock().unwrap(),
        [
            Stage::Created,
            Stage::BeforeWrite,
            Stage::BeforeFlush,
            Stage::AfterFlush
        ]
    );
    stages.lock().unwrap().clear();
    journal.append(b"-record").unwrap();
    assert_eq!(
        *stages.lock().unwrap(),
        [Stage::BeforeWrite, Stage::BeforeFlush, Stage::AfterFlush]
    );
    // Bounded reads by position through the held handle: at most limit + 1.
    assert_eq!(journal.read(100).unwrap(), b"header-record");
    assert_eq!(journal.read(3).unwrap(), b"head");
    journal.append(b"!").unwrap();
    assert_eq!(journal.read(100).unwrap(), b"header-record!");
    // The writer shares nothing while it is held.
    assert!(File::open(fixture.journal()).is_err());
    drop(journal);
    assert_eq!(fs::read(fixture.journal()).unwrap(), b"header-record!");
    // A later owner reads the earlier journal, and cannot create it again.
    let later = self::journal(&fixture);
    assert_eq!(later.read(100).unwrap(), b"header-record!");
    assert_eq!(
        later.create_new(b"header").unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert!(later.append(b"x").is_err());
}

#[test]
fn a_failed_header_flush_keeps_the_file_and_no_writer() {
    let fixture = Fixture::new();
    let stages = Arc::new(Mutex::new(Vec::new()));
    let journal = with_stages(journal(&fixture), &stages, Some(Stage::BeforeFlush));
    assert!(journal.create_new(b"header").is_err());
    assert_eq!(
        *stages.lock().unwrap(),
        [Stage::Created, Stage::BeforeWrite, Stage::BeforeFlush]
    );
    assert!(journal.append(b"record").is_err());
    // The partial file consumes the run root; a retry cannot replace it.
    assert!(fixture.journal().exists());
    assert_eq!(
        journal.create_new(b"header").unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
}

#[test]
fn a_failure_after_the_create_leaves_the_file_in_place() {
    let fixture = Fixture::new();
    let stages = Arc::new(Mutex::new(Vec::new()));
    let journal = with_stages(journal(&fixture), &stages, Some(Stage::Created));
    assert!(journal.create_new(b"header").is_err());
    assert_eq!(*stages.lock().unwrap(), [Stage::Created]);
    assert_eq!(fs::read(fixture.journal()).unwrap(), b"");
}

fn junction(link: &Path, target: &Path) {
    let status = Command::new("cmd")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(status.status.success(), "{status:?}");
}

#[test]
fn a_reparse_point_run_root_or_journal_is_refused() {
    let fixture = Fixture::new();
    let elsewhere = fixture.root.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join(FILE_NAME), b"header").unwrap();
    junction(&fixture.run_root(), &elsewhere);
    // The link itself is opened, never followed, and refused as no plain
    // directory, before the storage's own checks.
    let plain = |error: io::Error| {
        assert_eq!(error.kind(), ErrorKind::PermissionDenied, "{error}");
        assert!(
            error.to_string().contains("not a plain disk directory"),
            "{error}"
        );
    };
    let journal = journal(&fixture);
    plain(journal.read(16).unwrap_err());
    plain(journal.create_new(b"header").unwrap_err());
    assert_eq!(fs::read(elsewhere.join(FILE_NAME)).unwrap(), b"header");
    fs::remove_dir(fixture.run_root()).unwrap();

    // A journal that is itself a link is refused, not followed.
    fs::create_dir(fixture.run_root()).unwrap();
    junction(&fixture.journal(), &elsewhere);
    let error = self::journal(&fixture).read(16).unwrap_err();
    assert_ne!(error.kind(), ErrorKind::NotFound);
}

// ------------------------------------------------------------- pin and port

#[derive(Debug)]
struct FakePin {
    held: bool,
    bytes: Result<u64, SourceError>,
}

impl HeldDriver for FakePin {
    fn is_held(&self) -> bool {
        self.held
    }

    fn path(&self) -> &str {
        r"C:\Windows\System32\drivers\inpoutx64.sys"
    }

    fn bytes(&self) -> Result<u64, SourceError> {
        self.bytes
    }
}

#[test]
fn the_shared_pin_answers_with_the_pin_itself() {
    for (held, bytes) in [(true, Ok(13_368)), (false, Err(SourceError::IO))] {
        let pin = SharedPin::new(FakePin { held, bytes });
        assert_eq!(pin.is_held(), held);
        assert_eq!(pin.path(), r"C:\Windows\System32\drivers\inpoutx64.sys");
        assert_eq!(pin.bytes(), bytes);
        // A second share keeps the same pin.
        let share = pin.0.clone();
        drop(pin);
        assert_eq!(share.is_held(), held);
    }
}

#[test]
fn open_and_pin_failures_keep_managed_types_and_messages() {
    assert_eq!(
        open_refused(OpenFailure::OwnerActive),
        OpenRefused {
            kind: "InvalidOperationException",
            message: "An SO6120 owner is already active.".into(),
        }
    );
    assert_eq!(
        open_refused(OpenFailure::Device { native_error: 5 }),
        OpenRefused {
            kind: "Win32Exception",
            message: "The fixed zero-access InpOut open failed.".into(),
        }
    );
    use openblade_domain::fan_stop::admission::driver::PinRefusal;
    assert_eq!(
        pin_refusal(PinFailure::Refused(PinRefusal::PathUnavailable)),
        PinRefusal::PathUnavailable.message()
    );
    assert_eq!(
        pin_refusal(PinFailure::Read(SourceError { code: 5 })),
        "The InpOut driver file could not be read (hresult=0x00000005)."
    );
}

#[test]
fn only_local_systems_primary_token_in_session_zero_is_the_system_session() {
    let identity = |sid: &str, session: u32, primary: bool| crate::windows_token::Identity {
        sid: sid.to_owned(),
        authentication: windows_sys::Win32::Foundation::LUID::default(),
        session,
        primary,
    };
    assert!(local_system_session_zero(&identity("S-1-5-18", 0, true)));
    for refused in [
        identity("S-1-5-19", 0, true),
        identity("S-1-5-20", 0, true),
        identity("S-1-5-21-1-2-3-1001", 0, true),
        identity("S-1-5-18", 1, true),
        identity("S-1-5-18", 0, false),
    ] {
        assert!(!local_system_session_zero(&refused), "{}", refused.sid);
    }
}

#[test]
fn guids_keep_their_text_order() {
    let id = windows_sys::core::GUID::from_u128(0x0011_2233_4455_6677_8899_aabb_ccdd_eeff);
    assert_eq!(
        guid_operation_id(&id).hyphenated(),
        "00112233-4455-6677-8899-aabbccddeeff"
    );
    let first = random_operation_id();
    assert_ne!(first, OperationId::EMPTY);
    assert_ne!(first, random_operation_id());
}

#[test]
fn the_clock_is_monotonic_and_never_unset() {
    let clock = MonotonicClock::new();
    let first = clock.now();
    assert!(first >= 1);
    clock.wait(Duration::from_millis(2));
    let copy = clock;
    assert!(copy.now() >= first + 10_000);
}

// ------------------------------------------------------------------ sampler

pub(super) const CONSOLE: u32 = 1;
const SERVICE_PID: i32 = 42;
pub(super) const BINDING: SafetyBinding = SafetyBinding {
    console: CONSOLE,
    service_pid: SERVICE_PID,
};
const START: i64 = 1_000_000;

#[derive(Clone)]
struct FakeClock(Arc<AtomicI64>);

impl Clock for FakeClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }

    fn wait(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

#[derive(Clone, Copy)]
enum Answer {
    Reading(Reading),
    /// The reading, the first one after the clock advanced by this many
    /// ticks. Only the first read moves the clock: a later cycle's read
    /// would otherwise age the first proof under the owner's own reads.
    Slow(Reading, i64),
    Fail,
    /// Blocks until the cycle is cancelled.
    Hang,
}

#[derive(Default)]
struct Log {
    reads: usize,
    cancelled: bool,
    dropped: bool,
}

struct Source {
    prepared: Result<bool, String>,
    answer: Answer,
    clock: FakeClock,
    log: Arc<Mutex<Log>>,
}

impl TemperatureSource for Source {
    fn prepare(&mut self) -> Result<bool, String> {
        self.prepared.clone()
    }

    fn read(&mut self, _: bool, cancel: &Arc<AtomicBool>) -> Result<Reading, String> {
        let first = {
            let mut log = self.log.lock().unwrap();
            log.reads += 1;
            log.reads == 1
        };
        match self.answer {
            Answer::Reading(reading) => Ok(reading),
            Answer::Slow(reading, ticks) => {
                if first {
                    self.clock.0.fetch_add(ticks, Ordering::SeqCst);
                }
                Ok(reading)
            }
            Answer::Fail => Err("Win32Exception".into()),
            Answer::Hang => {
                while !cancel.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                self.log.lock().unwrap().cancelled = true;
                Ok(COOL)
            }
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.log.lock().unwrap().dropped = true;
    }
}

const COOL: Reading = Reading {
    cpu: Some(40),
    gpu: Some(40),
    gpu_inactive: true,
    gpu_powered_down: false,
};

/// Volatile reads: the bound console unless `console` says otherwise.
pub(super) struct Volatile {
    pub(super) console: u32,
}

impl SessionSource for Volatile {
    fn session(&self) -> Result<SessionMetadata, SourceError> {
        Ok(SessionMetadata {
            interactive: false,
            process_session: 0,
            console_session: self.console,
            ac_line_status: 1,
        })
    }
}

impl ControllerSource for Volatile {
    fn controllers(&self) -> Result<Controllers, SourceError> {
        Ok(Controllers {
            detected: Vec::new(),
            open_blade_status: Some(SERVICE_RUNNING),
            writer_pids: vec![SERVICE_PID],
        })
    }
}

type Started = (Result<SamplerWorker<FakeClock>, String>, Arc<Mutex<Log>>);

fn start(answer: Answer, console: u32) -> Started {
    start_with(FanStopSettings::default(), Ok(true), answer, console)
}

fn start_with(
    settings: FanStopSettings,
    prepared: Result<bool, String>,
    answer: Answer,
    console: u32,
) -> Started {
    let clock = FakeClock(Arc::new(AtomicI64::new(START)));
    let log = Arc::new(Mutex::new(Log::default()));
    let source = Source {
        prepared,
        answer,
        clock: clock.clone(),
        log: log.clone(),
    };
    let sources = SamplerSources::new(Volatile { console }, Arc::new(|| true));
    let worker = SamplerWorker::start(settings, BINDING, clock, source, sources, &|| false);
    (worker, log)
}

pub(super) fn eventually(mut done: impl FnMut() -> bool) {
    for _ in 0..400 {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("condition not reached");
}

pub(super) fn ended(snapshot: &SafetySnapshot, reason: EndReason) -> bool {
    !snapshot.admitted && snapshot.end_reason == reason
}

#[test]
fn a_fresh_complete_reading_admits_and_stop_drops_the_source() {
    let (worker, log) = start(Answer::Reading(COOL), CONSOLE);
    let mut worker = worker.unwrap();
    let initial = worker.wait_initial();
    assert!(initial.admitted, "{initial:?}");
    assert_eq!(initial.revision, 1);
    assert_eq!(initial.reading, COOL);
    assert!(!initial.owned);
    assert!(worker.read_fresh().admitted);
    worker.stop();
    assert!(!worker.read_fresh().admitted);
    eventually(|| log.lock().unwrap().dropped);
    assert_eq!(log.lock().unwrap().reads, 1);
}

#[test]
fn an_owned_handoff_samples_the_owned_stop_at_once() {
    let (worker, log) = start(Answer::Reading(COOL), CONSOLE);
    let mut worker = worker.unwrap();
    assert!(worker.wait_initial().admitted);
    let owned = worker.begin_owned_stop();
    assert!(owned.owned, "{owned:?}");
    assert!(owned.admitted, "{owned:?}");
    assert_eq!(log.lock().unwrap().reads, 2);
    drop(worker);
    eventually(|| log.lock().unwrap().dropped);
}

#[test]
fn a_stale_reading_is_unavailable() {
    let (worker, _) = start(Answer::Slow(COOL, MAXIMUM_SAMPLE_AGE + 1), CONSOLE);
    let initial = worker.unwrap().wait_initial();
    assert!(ended(&initial, EndReason::SafetyCondition), "{initial:?}");
    assert!(initial.canceled);
}

#[test]
fn a_reading_at_the_age_bound_is_still_fresh() {
    let (worker, _) = start(Answer::Slow(COOL, MAXIMUM_SAMPLE_AGE), CONSOLE);
    let mut worker = worker.unwrap();
    let initial = worker.wait_initial();
    assert!(initial.admitted, "{initial:?}");
    // The proof ages with the owner's clock, not the worker's next cycle.
    assert!(worker.read_fresh().admitted);
}

#[test]
fn an_incomplete_or_implausible_reading_is_unavailable() {
    let custom = FanStopSettings {
        end_mode: openblade_domain::fan_stop::end_mode::CUSTOM,
        ..FanStopSettings::default()
    };
    for (settings, reading) in [
        (FanStopSettings::default(), Reading { cpu: None, ..COOL }),
        (
            FanStopSettings::default(),
            Reading {
                cpu: Some(5),
                ..COOL
            },
        ),
        // Automatic mode needs a GPU it knows to be inactive.
        (
            FanStopSettings::default(),
            Reading {
                gpu_inactive: false,
                ..COOL
            },
        ),
        (custom, Reading { cpu: None, ..COOL }),
        (custom, Reading { gpu: None, ..COOL }),
    ] {
        let (worker, _) = start_with(settings, Ok(true), Answer::Reading(reading), CONSOLE);
        let initial = worker.unwrap().wait_initial();
        assert!(
            ended(&initial, EndReason::SafetyCondition),
            "{reading:?} {initial:?}"
        );
    }
    let (worker, _) = start_with(custom, Ok(true), Answer::Reading(COOL), CONSOLE);
    assert!(worker.unwrap().wait_initial().admitted);
}

#[test]
fn a_failed_read_ends_stop_as_a_safety_condition() {
    let (worker, log) = start(Answer::Fail, CONSOLE);
    let initial = worker.unwrap().wait_initial();
    assert!(ended(&initial, EndReason::SafetyCondition), "{initial:?}");
    assert_eq!(
        initial.detail.as_deref(),
        Some("Safety observation failed (Win32Exception).")
    );
    eventually(|| log.lock().unwrap().dropped);
    assert_eq!(log.lock().unwrap().reads, 1);
}

#[test]
fn an_unbounded_read_times_out_is_cancelled_and_never_retried() {
    let (worker, log) = start(Answer::Hang, CONSOLE);
    let mut worker = worker.unwrap();
    let initial = worker.wait_initial();
    assert!(ended(&initial, EndReason::SafetyCondition), "{initial:?}");
    // The owner's initial wait and the worker's cycle share one bound;
    // whichever expires first ends Stop.
    assert!(
        [
            "Safety observation failed (TimeoutException).",
            openblade_domain::fan_stop::sampler::detail::INITIAL_UNBOUNDED,
        ]
        .contains(&initial.detail.as_deref().unwrap_or_default()),
        "{initial:?}"
    );
    // The worker's own bound cancels the read while the sampler is still
    // held, and the source goes only once that read has returned.
    eventually(|| log.lock().unwrap().dropped);
    let log = log.lock().unwrap();
    assert!(log.cancelled);
    assert_eq!(log.reads, 1);
    drop(worker);
}

#[test]
fn a_changed_session_ends_stop_before_any_temperature_read() {
    let (worker, log) = start(Answer::Reading(COOL), CONSOLE + 1);
    let initial = worker.unwrap().wait_initial();
    assert!(ended(&initial, EndReason::SessionChanged), "{initial:?}");
    eventually(|| log.lock().unwrap().dropped);
    assert_eq!(log.lock().unwrap().reads, 0);
}

#[test]
fn a_reader_that_is_not_ready_starts_no_cycle() {
    for (prepared, expected) in [
        (Ok(false), "NotReady"),
        // Managed names a failed preparation's exception and whether the
        // caller had asked to stop.
        (
            Err("UnauthorizedAccessException".to_owned()),
            "UnauthorizedAccessException; canceled=False",
        ),
    ] {
        let (worker, log) = start_with(
            FanStopSettings::default(),
            prepared,
            Answer::Reading(COOL),
            CONSOLE,
        );
        assert_eq!(worker.err().as_deref(), Some(expected));
        eventually(|| log.lock().unwrap().dropped);
        assert_eq!(log.lock().unwrap().reads, 0);
    }
}

/// Settings the thermal policy refuses are reported in the same form as
/// any other failed preparation, and nothing is prepared. The owner refuses
/// them before it acquires anything, as managed's does.
#[test]
fn malformed_settings_prepare_nothing() {
    let malformed = FanStopSettings {
        seconds_above_limit: 0,
        ..FanStopSettings::default()
    };
    let (worker, log) = start_with(malformed, Ok(true), Answer::Reading(COOL), CONSOLE);
    assert_eq!(
        worker.err().as_deref(),
        Some("ArgumentException; canceled=False")
    );
    assert!(log.lock().unwrap().dropped);
    assert_eq!(log.lock().unwrap().reads, 0);
}

/// A source whose preparation reports that it began and then blocks until
/// the test releases it.
struct SlowPreparation {
    began: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
    log: Arc<Mutex<Log>>,
}

impl TemperatureSource for SlowPreparation {
    fn prepare(&mut self) -> Result<bool, String> {
        let _ = self.began.send(());
        let _ = self.release.recv();
        Ok(true)
    }

    fn read(&mut self, _: bool, _: &Arc<AtomicBool>) -> Result<Reading, String> {
        self.log.lock().unwrap().reads += 1;
        Ok(COOL)
    }
}

impl Drop for SlowPreparation {
    fn drop(&mut self) {
        self.log.lock().unwrap().dropped = true;
    }
}

/// A caller's stop ends a running preparation at once, far inside its 10 s
/// bound, with managed's cancelled outcome. No cycle starts and nothing is
/// read; the preparation is left to finish on its own thread, and its
/// source goes when it returns.
#[test]
fn a_stop_requested_during_preparation_ends_it_at_once_and_reads_nothing() {
    let (began, begun) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel::<()>();
    let log = Arc::new(Mutex::new(Log::default()));
    let source = SlowPreparation {
        began,
        release: held,
        log: log.clone(),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let caller = stop.clone();
    let stopping = std::thread::spawn(move || {
        begun.recv().unwrap();
        caller.store(true, Ordering::SeqCst);
    });
    let started = std::time::Instant::now();
    let worker = SamplerWorker::start(
        FanStopSettings::default(),
        BINDING,
        FakeClock(Arc::new(AtomicI64::new(START))),
        source,
        SamplerSources::new(Volatile { console: CONSOLE }, Arc::new(|| true)),
        &|| stop.load(Ordering::SeqCst),
    );
    assert_eq!(
        worker.err().as_deref(),
        Some("TaskCanceledException; canceled=True")
    );
    assert!(started.elapsed() < safety::PREPARATION / 4);
    stopping.join().unwrap();
    assert!(!log.lock().unwrap().dropped);
    drop(release);
    eventually(|| log.lock().unwrap().dropped);
    assert_eq!(log.lock().unwrap().reads, 0);
}

/// A stop requested before the sampler starts prepares nothing.
#[test]
fn a_stop_requested_before_preparation_prepares_nothing() {
    let (began, begun) = std::sync::mpsc::channel();
    let (_release, held) = std::sync::mpsc::channel::<()>();
    let log = Arc::new(Mutex::new(Log::default()));
    let source = SlowPreparation {
        began,
        release: held,
        log: log.clone(),
    };
    let worker = SamplerWorker::start(
        FanStopSettings::default(),
        BINDING,
        FakeClock(Arc::new(AtomicI64::new(START))),
        source,
        SamplerSources::new(Volatile { console: CONSOLE }, Arc::new(|| true)),
        &|| true,
    );
    assert_eq!(
        worker.err().as_deref(),
        Some("TaskCanceledException; canceled=True")
    );
    assert!(log.lock().unwrap().dropped);
    assert!(begun.try_recv().is_err());
    assert_eq!(log.lock().unwrap().reads, 0);
}

#[test]
fn the_sampler_sources_delegate_to_their_readers_and_the_shell() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let mut sources = SamplerSources::new(
        Volatile { console: 7 },
        Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            false
        }),
    );
    assert_eq!(sources.session().unwrap().console_session, 7);
    assert_eq!(sources.controllers().unwrap().writer_pids, [SERVICE_PID]);
    assert!(!sources.original_service_running());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

// --------------------------------------------------------------- the host

struct NoChannel;

impl AdapterChannel for NoChannel {
    fn exchange(
        &mut self,
        _: &'static Contract,
        _: &QueryReport,
        _: std::time::Instant,
        _: &mut dyn FnMut() -> bool,
    ) -> Result<[u8; 90], ChannelFailure> {
        panic!("no exchange in this test")
    }
}

#[test]
fn the_host_answers_its_signals_from_the_shell_without_io() {
    let published = Arc::new(Mutex::new(Vec::new()));
    let record = published.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let requested = stop.clone();
    let shell = Shell {
        stop_requested: Arc::new(move || requested.load(Ordering::SeqCst)),
        ownership_still_delegated: Box::new(|| true),
        original_service_running: Arc::new(|| false),
        returning_to_automatic: Box::new(move |returning: &Returning| {
            record.lock().unwrap().push(returning.clone());
        }),
    };
    let operation = OperationId::parse("00112233-4455-6677-8899-aabbccddeeff").unwrap();
    let mut host = WindowsHost::new(
        operation,
        MonotonicClock::new(),
        shell,
        NoChannel,
        || -> Source { panic!("no sampler in this test") },
    );
    assert!(host.process_windows());
    assert!(!host.stop_requested());
    stop.store(true, Ordering::SeqCst);
    assert!(host.stop_requested());
    assert!(host.ownership_still_delegated());
    assert!(!host.original_service_running());
    let returning = Returning {
        stopped_observed: true,
        stop_confirmed: true,
        end_reason: EndReason::CallerRequest,
        reason: "Caller requested Auto.".to_owned(),
    };
    host.returning_to_automatic(&returning);
    assert_eq!(*published.lock().unwrap(), [returning]);
    // Binding the journal performs no I/O.
    let _files = host.journal_files();
    assert_ne!(host.new_guid(), host.new_guid());
}
