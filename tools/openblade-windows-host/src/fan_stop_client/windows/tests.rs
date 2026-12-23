//! The Windows client over scripted seams: no process, pipe or file is
//! touched. Each test drives one guardian run the way the proxy and the
//! owner would, and checks what the client published, wrote, archived and
//! released.

use super::client::{Channel, Client, Installation, Owner, OwnerFacts, Proxy, System, Timing};
use super::image::tests::{Epoch, pin};
use super::image::{GuardianImage, PinnedImage};
use super::{failure, installed, run};
use crate::fan_stop_client::{
    Admission, Availability, FanStopSettings, GuardianClient, OperationId, Phase, Snapshot,
    StartupDisposition, Submission, UnavailableReason, idle,
};
use crate::fan_stop_process::launch::{self, Role, Run};
use openblade_domain::fan_stop::EndReason;
use openblade_domain::fan_stop::guardian::{
    self as wire, Command, OwnerIdentity, Refusal, command_kind, status,
};
use openblade_domain::fan_stop::reservation::{self, Files, Inspect, OWNER_RESULT, PENDING};
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const SERVICE_PID: u32 = 4242;
const SERVICE_START: i64 = 638_700_000_000_000_000;
const OWNER_PID: u32 = 5150;
const OWNER_START: i64 = 638_700_000_123_456_789;
const IMAGE: &str = r"C:\ProgramData\OpenBlade.NativeEpochs\11111111111111111111111111111111\app\OpenBlade.FanStop.Guardian.exe";
/// The guardian of the epoch before this Service's.
const EARLIER_IMAGE: &str = r"C:\ProgramData\OpenBlade.NativeEpochs\00000000000000000000000000000001\app\OpenBlade.FanStop.Guardian.exe";
/// The managed app's guardian.
const MANAGED_IMAGE: &str = r"C:\Program Files\OpenBlade\OpenBlade.FanStop.Guardian.exe";
const STORE: &str = r"C:\ProgramData\OpenBlade\FanStopGuardian";
const PATIENCE: Duration = Duration::from_secs(10);

fn op() -> OperationId {
    OperationId::parse("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap()
}

fn other() -> OperationId {
    OperationId::parse("7c9e6679-7425-40de-944b-e07fc1f90ae7").unwrap()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Event {
    Firmware,
    Reserve,
    CreateChannel(String),
    Launch(Vec<String>),
    Spawn,
    Accept(Duration),
    ProxyRead(Duration),
    ClientPid,
    PinImage,
    ReleaseImage,
    OpenOwner(u32),
    WaitExit,
    ReadOwnerResult,
    Rename(String, String),
    Write(Command, Duration),
    Close,
    ProxyReleased,
    OwnerReleased,
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<Event>>>);

impl Log {
    fn push(&self, event: Event) {
        lock(&self.0).push(event);
    }

    fn events(&self) -> Vec<Event> {
        lock(&self.0).clone()
    }

    fn has(&self, event: &Event) -> bool {
        self.events().contains(event)
    }

    fn position(&self, event: &Event) -> usize {
        self.events()
            .iter()
            .position(|seen| seen == event)
            .unwrap_or_else(|| panic!("{event:?} never happened"))
    }

    fn count(&self, matches: impl Fn(&Event) -> bool) -> usize {
        self.events().iter().filter(|event| matches(event)).count()
    }

    fn writes(&self) -> Vec<Command> {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                Event::Write(command, _) => Some(command),
                _ => None,
            })
            .collect()
    }
}

/// The reservation store in memory.
#[derive(Default)]
struct Memory {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    fail_create: AtomicBool,
    fail_rename: AtomicBool,
    /// Reading the owner's result panics.
    panic_result: AtomicBool,
    log: Log,
}

fn owner_result_name(operation: OperationId) -> String {
    format!(r"{}\{OWNER_RESULT}", operation.compact())
}

impl Memory {
    fn names(&self) -> Vec<String> {
        lock(&self.files).keys().cloned().collect()
    }

    fn put_owner_result(&self, result: &Snapshot) {
        lock(&self.files).insert(owner_result_name(result.operation), result.encode());
    }
}

impl Inspect for Memory {
    fn verify_store(&self) -> io::Result<bool> {
        Ok(true)
    }

    fn contains(&self, name: &str) -> io::Result<bool> {
        Ok(lock(&self.files)
            .keys()
            .any(|key| key.eq_ignore_ascii_case(name)))
    }
}

impl Files for Memory {
    fn create_store(&self) -> io::Result<()> {
        Ok(())
    }

    fn create_new(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        if self.fail_create.load(Ordering::SeqCst) {
            return Err(io::Error::other("create"));
        }
        let mut files = lock(&self.files);
        if files.contains_key(name) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if name == PENDING {
            self.log.push(Event::Reserve);
        }
        files.insert(name.into(), bytes.to_vec());
        Ok(())
    }

    fn read(&self, name: &str, limit: usize) -> io::Result<Vec<u8>> {
        let mut bytes = lock(&self.files)
            .get(name)
            .cloned()
            .ok_or(io::ErrorKind::NotFound)?;
        bytes.truncate(limit + 1);
        Ok(bytes)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        if self.fail_rename.load(Ordering::SeqCst) {
            return Err(io::Error::other("rename"));
        }
        let mut files = lock(&self.files);
        if files.contains_key(to) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let bytes = files.remove(from).ok_or(io::ErrorKind::NotFound)?;
        files.insert(to.into(), bytes);
        self.log.push(Event::Rename(from.into(), to.into()));
        Ok(())
    }

    fn read_owner_result(&self, operation: OperationId, limit: usize) -> io::Result<Vec<u8>> {
        self.log.push(Event::ReadOwnerResult);
        assert!(
            !self.panic_result.load(Ordering::SeqCst),
            "the store failed unexpectedly"
        );
        let mut bytes = lock(&self.files)
            .get(&owner_result_name(operation))
            .cloned()
            .ok_or(io::ErrorKind::NotFound)?;
        bytes.truncate(limit + 1);
        Ok(bytes)
    }
}

/// The owner's end of the pipe as the test drives it.
#[derive(Default)]
struct Pipe {
    state: Mutex<PipeState>,
    changed: Condvar,
}

#[derive(Default)]
struct PipeState {
    inbound: VecDeque<u8>,
    ended: bool,
    closed: bool,
    writes: usize,
    /// Writes after this many fail, with `write_error` or else a timeout.
    write_limit: Option<usize>,
    write_error: Option<io::ErrorKind>,
    failed_writes: usize,
    /// The client's reader waits, whatever is queued.
    hold: bool,
}

impl Pipe {
    fn send_raw(&self, bytes: &[u8]) {
        lock(&self.state).inbound.extend(bytes);
        self.changed.notify_all();
    }

    fn send_payload(&self, payload: &[u8]) {
        self.send_raw(&wire::frame(payload).unwrap());
    }

    fn send(&self, status: &Snapshot) {
        self.send_payload(&status.encode());
    }

    /// The owner's end closes: the client reads the end of the stream.
    fn end(&self) {
        lock(&self.state).ended = true;
        self.changed.notify_all();
    }

    fn closed(&self) -> bool {
        lock(&self.state).closed
    }

    fn hold(&self, hold: bool) {
        lock(&self.state).hold = hold;
        self.changed.notify_all();
    }

    /// A fresh pipe for the next run.
    fn reopen(&self) {
        *lock(&self.state) = PipeState::default();
    }
}

struct FakeChannel {
    pipe: Arc<Pipe>,
    script: Arc<Script>,
    log: Log,
}

impl Channel for FakeChannel {
    fn accept(&self, deadline: Duration) -> io::Result<()> {
        self.log.push(Event::Accept(deadline));
        thread::sleep(self.script.accept_delay);
        self.script.accept.map_or(Ok(()), |kind| Err(kind.into()))
    }

    fn client_pid(&self) -> io::Result<u32> {
        self.log.push(Event::ClientPid);
        Ok(self.script.client_pid)
    }

    fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut state = self
            .pipe
            .changed
            .wait_while(lock(&self.pipe.state), |state| {
                state.hold || state.inbound.is_empty() && !state.ended && !state.closed
            })
            .unwrap_or_else(PoisonError::into_inner);
        if state.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let count = buffer.len().min(state.inbound.len());
        for (slot, byte) in buffer.iter_mut().zip(state.inbound.drain(..count)) {
            *slot = byte;
        }
        Ok(count)
    }

    fn write(&self, bytes: &[u8], deadline: Duration) -> io::Result<()> {
        let mut state = lock(&self.pipe.state);
        if state.closed {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if state.write_limit.is_some_and(|limit| state.writes >= limit) {
            state.failed_writes += 1;
            return Err(state.write_error.unwrap_or(io::ErrorKind::TimedOut).into());
        }
        state.writes += 1;
        let length = wire::frame_length(bytes[..4].try_into().unwrap()).unwrap();
        assert_eq!(length + 4, bytes.len(), "one whole frame per write");
        self.log.push(Event::Write(
            Command::decode(&bytes[4..]).unwrap(),
            deadline,
        ));
        Ok(())
    }

    fn close(&self) {
        self.log.push(Event::Close);
        lock(&self.pipe.state).closed = true;
        self.pipe.changed.notify_all();
    }
}

struct FakeProxy {
    output: VecDeque<u8>,
    error: Option<io::ErrorKind>,
    log: Log,
}

impl Proxy for FakeProxy {
    fn read(&mut self, buffer: &mut [u8], deadline: Duration) -> io::Result<usize> {
        self.log.push(Event::ProxyRead(deadline));
        if let Some(kind) = self.error {
            return Err(kind.into());
        }
        let count = buffer.len().min(self.output.len());
        for (slot, byte) in buffer.iter_mut().zip(self.output.drain(..count)) {
            *slot = byte;
        }
        Ok(count)
    }
}

impl Drop for FakeProxy {
    fn drop(&mut self) {
        self.log.push(Event::ProxyReleased);
    }
}

struct FakeOwner {
    facts: OwnerFacts,
    exit_code: u32,
    log: Log,
}

impl Owner for FakeOwner {
    fn facts(&self) -> io::Result<OwnerFacts> {
        Ok(self.facts.clone())
    }

    fn wait_exit(&self) -> io::Result<u32> {
        self.log.push(Event::WaitExit);
        Ok(self.exit_code)
    }
}

impl Drop for FakeOwner {
    fn drop(&mut self) {
        self.log.push(Event::OwnerReleased);
    }
}

/// Holds the first call of a seam until the test releases it; later calls
/// pass.
#[derive(Default)]
struct Gate {
    /// (calls, released)
    state: Mutex<(usize, bool)>,
    changed: Condvar,
}

impl Gate {
    fn pass(&self) {
        let mut state = lock(&self.state);
        state.0 += 1;
        if state.0 > 1 {
            return;
        }
        self.changed.notify_all();
        drop(
            self.changed
                .wait_while(state, |state| !state.1)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }

    fn wait_entered(&self) {
        drop(
            self.changed
                .wait_timeout_while(lock(&self.state), PATIENCE, |state| state.0 == 0)
                .unwrap_or_else(PoisonError::into_inner),
        );
        assert!(lock(&self.state).0 > 0, "the seam was never entered");
    }

    fn release(&self) {
        lock(&self.state).1 = true;
        self.changed.notify_all();
    }
}

/// Releases its gate when dropped, so a failed assertion cannot leave the
/// held call waiting.
struct Release<'a>(&'a Gate);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// What each seam answers.
#[derive(Clone)]
struct Script {
    channel_fails: bool,
    launch_fails: bool,
    /// The launch waits on this gate.
    launch_gate: Option<Arc<Gate>>,
    /// The owner takes this long to connect.
    accept_delay: Duration,
    /// The spawn (0: the run, 1: the pump) that fails.
    spawn_fails: Option<usize>,
    accept: Option<io::ErrorKind>,
    identity: Vec<u8>,
    proxy_error: Option<io::ErrorKind>,
    client_pid: u32,
    /// The image check (0: the start's, 1: the owner's) that fails.
    image_fails: Option<(usize, io::ErrorKind)>,
    /// The image check waits on this gate.
    image_gate: Option<Arc<Gate>>,
    facts: OwnerFacts,
    exit_code: u32,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            channel_fails: false,
            launch_fails: false,
            launch_gate: None,
            accept_delay: Duration::ZERO,
            spawn_fails: None,
            accept: None,
            identity: wire::frame(
                &OwnerIdentity {
                    pid: OWNER_PID.cast_signed(),
                    start_utc_ticks: OWNER_START,
                }
                .encode(),
            )
            .unwrap(),
            proxy_error: None,
            client_pid: OWNER_PID,
            image_fails: None,
            image_gate: None,
            facts: OwnerFacts {
                start_utc_ticks: OWNER_START,
                image: PathBuf::from(IMAGE),
                session: 0,
            },
            exit_code: 0,
        }
    }
}

struct Fake {
    /// The only image a launch may name.
    image: PathBuf,
    store: Memory,
    script: Arc<Script>,
    pipe: Arc<Pipe>,
    log: Log,
    spawns: AtomicUsize,
    pins: AtomicUsize,
}

/// The client's pinned image: a real file's, or a path no test opens.
struct FakeImage {
    path: PathBuf,
    _pinned: Option<PinnedImage>,
    log: Log,
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        self.log.push(Event::ReleaseImage);
    }
}

impl System for Fake {
    type Store = Memory;
    type Channel = FakeChannel;
    type Proxy = FakeProxy;
    type Owner = FakeOwner;
    type Image = FakeImage;

    fn store(&self) -> &Memory {
        &self.store
    }

    fn pin_image(&self, image: &GuardianImage) -> io::Result<FakeImage> {
        self.log.push(Event::PinImage);
        if let Some(gate) = &self.script.image_gate {
            gate.pass();
        }
        let call = self.pins.fetch_add(1, Ordering::SeqCst);
        if let Some((_, kind)) = self.script.image_fails.filter(|(fails, _)| *fails == call) {
            return Err(kind.into());
        }
        let path = image.path().to_path_buf();
        let real = path.as_os_str() != IMAGE;
        Ok(FakeImage {
            _pinned: real.then(|| pin(image)).transpose()?,
            path,
            log: self.log.clone(),
        })
    }

    fn create_channel(&self, name: &str) -> io::Result<FakeChannel> {
        self.log.push(Event::CreateChannel(name.into()));
        if self.script.channel_fails {
            return Err(io::Error::other("pipe"));
        }
        Ok(FakeChannel {
            pipe: self.pipe.clone(),
            script: self.script.clone(),
            log: self.log.clone(),
        })
    }

    fn launch(&self, image: &FakeImage, run: &Run) -> io::Result<FakeProxy> {
        // The owner's default image is the one this client was given.
        assert_eq!(image.path, self.image);
        self.log.push(Event::Launch(launch::proxy_arguments(run)));
        if let Some(gate) = &self.script.launch_gate {
            gate.pass();
        }
        if self.script.launch_fails {
            return Err(io::Error::other("launch"));
        }
        Ok(FakeProxy {
            output: self.script.identity.iter().copied().collect(),
            error: self.script.proxy_error,
            log: self.log.clone(),
        })
    }

    fn open_owner(&self, pid: u32) -> io::Result<FakeOwner> {
        self.log.push(Event::OpenOwner(pid));
        Ok(FakeOwner {
            facts: self.script.facts.clone(),
            exit_code: self.script.exit_code,
            log: self.log.clone(),
        })
    }

    fn spawn(&self, work: Box<dyn FnOnce() + Send>) -> io::Result<JoinHandle<()>> {
        self.log.push(Event::Spawn);
        if self.script.spawn_fails == Some(self.spawns.fetch_add(1, Ordering::SeqCst)) {
            return Err(io::Error::other("spawn"));
        }
        thread::Builder::new().spawn(work)
    }
}

/// The Service's continuation as the pump reads it.
#[derive(Clone, Copy)]
enum Continue {
    Admit(Admission),
    Nothing,
    Panic,
}

fn admitted(power: i32) -> Admission {
    Admission {
        exact_device_verified: true,
        controllers_absent: true,
        power_known: true,
        session_admitted: true,
        system_active: true,
        profile_in_scope: true,
        power_in_scope: true,
        temperature_safe: true,
        ownership_confirmed: true,
        transaction_resolved: true,
        observed_power: Some(power),
    }
}

struct Test {
    client: Client<Fake>,
    pipe: Arc<Pipe>,
    log: Log,
    firmware: Arc<Mutex<Availability>>,
    firmware_reads: Arc<AtomicUsize>,
    continuation: Arc<Mutex<Continue>>,
}

fn client_with(script: Script, startup: StartupDisposition, memory: Memory) -> Test {
    // The scripted pin never reads the held file; any that can be locked does.
    let any = File::open(std::env::current_exe().unwrap()).unwrap();
    client_of(
        GuardianImage::new(IMAGE.into(), [0; 32], any).unwrap(),
        script,
        startup,
        memory,
    )
}

fn client_of(
    image: GuardianImage,
    script: Script,
    startup: StartupDisposition,
    memory: Memory,
) -> Test {
    let log = Log::default();
    let pipe = Arc::new(Pipe::default());
    let firmware = Arc::new(Mutex::new(Availability::AVAILABLE));
    let firmware_reads = Arc::new(AtomicUsize::new(0));
    let continuation = Arc::new(Mutex::new(Continue::Admit(admitted(1))));
    let client = Client::new(
        Fake {
            image: image.path().to_path_buf(),
            store: Memory {
                log: log.clone(),
                ..memory
            },
            script: Arc::new(script),
            pipe: pipe.clone(),
            log: log.clone(),
            spawns: AtomicUsize::new(0),
            pins: AtomicUsize::new(0),
        },
        Installation {
            service_pid: SERVICE_PID,
            service_start_utc_ticks: SERVICE_START,
            image,
            store: STORE.into(),
        },
        Timing {
            beat: Duration::from_millis(2),
            ..Timing::MANAGED
        },
        startup,
        {
            let (firmware, reads, log) = (firmware.clone(), firmware_reads.clone(), log.clone());
            move || {
                reads.fetch_add(1, Ordering::SeqCst);
                log.push(Event::Firmware);
                lock(&firmware).clone()
            }
        },
        {
            let continuation = continuation.clone();
            move || match *lock(&continuation) {
                Continue::Admit(admission) => Some(admission),
                Continue::Nothing => None,
                Continue::Panic => panic!("the continuation reader failed"),
            }
        },
    );
    Test {
        client,
        pipe,
        log,
        firmware,
        firmware_reads,
        continuation,
    }
}

fn client(script: Script) -> Test {
    client_with(script, StartupDisposition::Clear, Memory::default())
}

impl Test {
    fn start(&self) -> Submission {
        self.client.start(op(), FanStopSettings::default())
    }

    fn store(&self) -> &Memory {
        &self.client.inner().system.store
    }

    fn snapshot(&self) -> Snapshot {
        self.client.snapshot()
    }

    fn pending(&self) -> bool {
        self.store().names().iter().any(|name| name == PENDING)
    }

    /// The run failed before it checked who its owner is.
    fn never_retained(&self) {
        let pins = self.log.count(|event| *event == Event::PinImage);
        assert_eq!(pins, 1, "only the start's check");
        let opened = self.log.count(|event| matches!(event, Event::OpenOwner(_)));
        assert_eq!(opened, 0);
    }

    /// Nothing was written, reserved or started.
    fn nothing_began(&self) {
        assert!(self.store().names().is_empty());
        for event in self.log.events() {
            assert!(
                matches!(
                    event,
                    Event::Firmware | Event::PinImage | Event::ReleaseImage
                ),
                "{event:?}"
            );
        }
        assert_eq!(self.snapshot(), idle());
    }

    fn receipt(&self, suffix: &str) -> bool {
        self.store()
            .names()
            .contains(&format!("{}.{suffix}.json", op().compact()))
    }

    /// The owner's end closes, as a lost owner's would.
    fn end(&self) {
        self.pipe.end();
        assert!(self.client.wait_closed(PATIENCE), "the run never ended");
    }

    /// The published failure of a run that failed after `prior`.
    fn failed(&self, exception: &str, prior: &Snapshot) {
        assert!(self.client.wait_closed(PATIENCE), "the run never ended");
        assert_eq!(
            self.snapshot(),
            Snapshot {
                revision: prior.revision + 1,
                phase: Phase::RecoveryRequired,
                unresolved: true,
                failure: Some(format!("Guardian channel failed ({exception}).")),
                command_pending: false,
                ..prior.clone()
            }
        );
        assert!(self.pending(), "a failed run keeps its reservation");
        assert!(!self.receipt("completed"));
        assert!(self.pipe.closed(), "a failed run closes its pipe");
    }

    /// Auto was written once, then nothing for many beats.
    fn one_automatic(&self, power: Option<i32>) {
        eventually("the automatic beat", || {
            self.log
                .writes()
                .iter()
                .any(|command| command.kind == command_kind::AUTOMATIC)
        });
        let written = self.log.writes().len();
        thread::sleep(Duration::from_millis(60));
        let writes = self.log.writes();
        assert_eq!(writes.len(), written, "Auto is written once");
        assert_eq!(
            writes.last(),
            Some(&Command {
                operation: op(),
                kind: command_kind::AUTOMATIC,
                observed_power: power,
                continue_stop: false,
            })
        );
        assert!(
            !self.pipe.closed(),
            "the latch keeps the owner's statuses coming"
        );
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        self.pipe.end();
        self.client.close();
        let _ = self.client.wait_closed(PATIENCE);
    }
}

fn eventually(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !condition() {
        assert!(Instant::now() < deadline, "never: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

/// A started run whose owner has connected and been retained: the pump is
/// beating.
fn connected(script: Script) -> Test {
    let test = client(script);
    assert_eq!(test.start(), Submission::Submitted);
    eventually("the pump's first beat", || !test.log.writes().is_empty());
    test
}

fn completed(revision: i64) -> Snapshot {
    status::completed(op(), revision, true, EndReason::CallerRequest, None)
}

// Managed's constants and failure names.

#[test]
fn the_bounds_are_managed_ones() {
    let managed = Timing::MANAGED;
    assert_eq!(managed.identity, Duration::from_secs(15));
    assert_eq!(managed.beat, Duration::from_millis(500));
    assert_eq!(managed.write, Duration::from_secs(2));
    assert_eq!(managed.firmware, Duration::from_secs(5));
}

#[test]
fn failures_surface_as_managed_exception_types() {
    let cases: [(io::Error, &str); 9] = [
        (
            failure::named(io::ErrorKind::NotFound, "ArgumentException", "gone"),
            "ArgumentException",
        ),
        (Refusal::Malformed.into(), "JsonException"),
        (Refusal::Invalid.into(), "InvalidDataException"),
        (
            io::Error::new(io::ErrorKind::InvalidData, "x"),
            "InvalidDataException",
        ),
        (io::ErrorKind::TimedOut.into(), "OperationCanceledException"),
        (io::ErrorKind::UnexpectedEof.into(), "EndOfStreamException"),
        (io::ErrorKind::NotFound.into(), "FileNotFoundException"),
        (
            io::ErrorKind::PermissionDenied.into(),
            "UnauthorizedAccessException",
        ),
        (io::ErrorKind::BrokenPipe.into(), "IOException"),
    ];
    for (error, exception) in cases {
        assert_eq!(failure::exception(&error), exception, "{error:?}");
    }
}

/// One byte per read, as a pipe may deliver it.
fn bytewise(bytes: &[u8]) -> impl FnMut(&mut [u8]) -> io::Result<usize> {
    let mut bytes: VecDeque<u8> = bytes.iter().copied().collect();
    move |buffer| {
        Ok(bytes.pop_front().map_or(0, |byte| {
            buffer[0] = byte;
            1
        }))
    }
}

#[test]
fn frames_are_read_whole_within_their_bound() {
    assert_eq!(
        run::read_frame(bytewise(&wire::frame(b"{}").unwrap())).unwrap(),
        b"{}"
    );
    for header in [0i32, -1, 8193] {
        let error = run::read_frame(bytewise(&header.to_le_bytes())).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid guardian frame length.",
            "{header}"
        );
    }
    let error = run::read_frame(bytewise(&[2, 0, 0, 0, b'{'])).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
}

// Availability.

#[test]
fn availability_is_cached_for_five_seconds_and_refreshed_by_a_start() {
    let test = client(Script::default());
    assert_eq!(test.client.availability(), Availability::AVAILABLE);
    *lock(&test.firmware) = Availability {
        reason: UnavailableReason::RecoveryNotValidated,
        message: Some("later".into()),
    };
    assert_eq!(test.client.availability(), Availability::AVAILABLE);
    assert_eq!(test.firmware_reads.load(Ordering::SeqCst), 1);
    // A start reads afresh, and an unavailable firmware reserves nothing.
    assert_eq!(test.start(), Submission::NotSubmitted);
    assert_eq!(test.firmware_reads.load(Ordering::SeqCst), 2);
    assert!(!test.log.has(&Event::Reserve));
    assert_eq!(test.client.availability().message.as_deref(), Some("later"));
    assert_eq!(test.snapshot(), idle());
}

// The start ladder.

#[test]
fn a_start_reserves_before_it_creates_the_pipe_or_launches_the_proxy() {
    let test = connected(Script::default());
    let name = format!("OpenBlade.FanStop.{SERVICE_PID}.{}", op().compact());
    let arguments = vec![
        "--proxy".to_owned(),
        name.clone(),
        op().compact(),
        STORE.to_owned(),
    ];
    let reserve = test.log.position(&Event::Reserve);
    assert!(test.log.position(&Event::Firmware) < reserve);
    assert!(reserve < test.log.position(&Event::CreateChannel(name.clone())));
    assert!(
        test.log.position(&Event::CreateChannel(name.clone()))
            < test.log.position(&Event::Launch(arguments.clone()))
    );
    // The guardian admits exactly what the Service passes.
    assert_eq!(
        launch::parse(&arguments),
        Some(Role::Proxy(Run {
            pipe: name,
            operation: op(),
            store: STORE.into(),
        }))
    );
    let reserved = reservation::read_reservation(test.store(), op()).unwrap();
    assert_eq!(
        (reserved.service_pid, reserved.service_start_utc_ticks),
        (SERVICE_PID.cast_signed(), SERVICE_START)
    );
    assert_eq!(reserved.settings, FanStopSettings::default());
}

// The held guardian image.

#[test]
fn a_service_without_a_packaged_guardian_says_so_and_starts_nothing() {
    for startup in [StartupDisposition::Clear, StartupDisposition::Unresolved] {
        let client = installed(
            None,
            startup,
            || -> Availability { panic!("the firmware is not read") },
            || -> Option<Admission> { panic!("no pump runs") },
        );
        assert_eq!(
            client.availability(),
            Availability {
                reason: UnavailableReason::GuardianUnavailable,
                message: Some(
                    "Fan Stop is unavailable: the installed version does not include its safety guardian."
                        .into()
                ),
            }
        );
        assert_eq!(client.startup_disposition(), startup);
        assert_eq!(
            client.start(op(), FanStopSettings::default()),
            Submission::NotSubmitted
        );
        assert_eq!(client.snapshot(), idle());
    }
}

/// The image is checked before the reservation and stays pinned until the
/// proxy exists.
#[test]
fn a_start_pins_the_image_from_before_the_reservation_until_the_proxy_exists() {
    let gate = Arc::new(Gate::default());
    let test = client(Script {
        launch_gate: Some(gate.clone()),
        ..Script::default()
    });
    thread::scope(|scope| {
        let started = scope.spawn(|| test.start());
        let release = Release(&gate);
        gate.wait_entered();
        assert!(test.log.position(&Event::PinImage) < test.log.position(&Event::Reserve));
        assert!(
            !test.log.has(&Event::ReleaseImage),
            "the launch has the pin"
        );
        drop(release);
        assert_eq!(started.join().unwrap(), Submission::Submitted);
    });
    assert!(test.log.has(&Event::ReleaseImage));
}

#[test]
fn an_image_that_fails_its_check_starts_nothing_and_can_be_tried_again() {
    let test = client(Script {
        image_fails: Some((0, io::ErrorKind::PermissionDenied)),
        ..Script::default()
    });
    assert_eq!(test.start(), Submission::NotSubmitted);
    test.nothing_began();
    // The refused start left no claim.
    assert_eq!(test.start(), Submission::Submitted);
}

/// The whole path over a real file: the client launches the image the custody
/// held, and keeps it from changing after the custody has let go, until its
/// last run has ended.
#[test]
fn the_held_image_is_launched_and_stays_held_until_the_last_run_ends() {
    let epoch = Epoch::new();
    let test = client_of(
        epoch.held(),
        Script {
            facts: OwnerFacts {
                image: epoch.image(),
                ..Script::default().facts
            },
            ..Script::default()
        },
        StartupDisposition::Clear,
        Memory::default(),
    );
    assert!(epoch.locked(), "the client alone holds the image");
    assert_eq!(test.start(), Submission::Submitted);
    eventually("the pump's first beat", || !test.log.writes().is_empty());
    assert!(epoch.locked(), "a run is active");
    // A run thread shares this state, so the image outlasts the client itself.
    let running = test.client.inner().clone();
    drop(test);
    assert!(epoch.locked());
    drop(running);
    eventually("the released image", || !epoch.locked());
}

/// A reader's exclusive lock, taken once the start's check has passed, would
/// fail the owner's check and strand the reservation.
#[test]
fn a_reader_cannot_lock_the_image_during_the_launch_and_strand_the_run() {
    let epoch = Epoch::new();
    let gate = Arc::new(Gate::default());
    let test = client_of(
        epoch.held(),
        Script {
            launch_gate: Some(gate.clone()),
            facts: OwnerFacts {
                image: epoch.image(),
                ..Script::default().facts
            },
            ..Script::default()
        },
        StartupDisposition::Clear,
        Memory::default(),
    );
    let reader = epoch.reader();
    thread::scope(|scope| {
        let started = scope.spawn(|| test.start());
        let release = Release(&gate);
        gate.wait_entered();
        assert!(reader.try_lock().is_err());
        drop(release);
        assert_eq!(started.join().unwrap(), Submission::Submitted);
    });
    let done = completed(1);
    test.store().put_owner_result(&done);
    test.pipe.send(&done);
    assert!(test.client.wait_closed(PATIENCE));
    assert!(test.snapshot().released());
    assert!(test.receipt("completed"));
    assert!(!test.pending());
}

#[test]
fn an_image_that_is_not_the_held_one_starts_nothing() {
    type Case = (&'static str, fn(&Epoch) -> GuardianImage);
    let cases: [Case; 4] = [
        ("wrong digest", Epoch::held_with_another_digest),
        ("replaced file", Epoch::held_then_replaced),
        ("missing file", Epoch::held_then_removed),
        ("moved epoch", Epoch::held_in_a_moved_epoch),
    ];
    for (case, image) in cases {
        let epoch = Epoch::new();
        let image = image(&epoch);
        let test = client_of(
            image,
            Script::default(),
            StartupDisposition::Clear,
            Memory::default(),
        );
        assert_eq!(test.start(), Submission::NotSubmitted, "{case}");
        test.nothing_began();
    }
}

/// The guardian of an earlier epoch still runs: its reservation fences this
/// Service whether it was read at start or appeared since. Nothing starts a
/// second owner, and nothing touches the first or its reservation.
#[test]
fn an_earlier_epochs_unresolved_guardian_is_never_joined_by_a_second() {
    let reserved = || {
        let memory = Memory::default();
        lock(&memory.files).insert(PENDING.into(), b"an earlier epoch's".to_vec());
        memory
    };
    for startup in [StartupDisposition::Unresolved, StartupDisposition::Clear] {
        let test = client_with(Script::default(), startup, reserved());
        assert_eq!(test.start(), Submission::NotSubmitted, "{startup:?}");
        assert_eq!(test.store().names(), [PENDING]);
        assert_eq!(
            lock(&test.store().files)[PENDING],
            b"an earlier epoch's".to_vec()
        );
        assert_eq!(
            test.log.count(|event| matches!(
                event,
                Event::CreateChannel(_) | Event::Launch(_) | Event::OpenOwner(_)
            )),
            0
        );
        assert_eq!(test.snapshot(), idle());
    }
}

/// An owner of an earlier epoch on this run's pipe is refused, and the run's
/// reservation then keeps every later start out.
#[test]
fn an_earlier_epochs_owner_on_the_pipe_fences_later_starts() {
    let test = client(Script {
        facts: OwnerFacts {
            image: PathBuf::from(EARLIER_IMAGE),
            ..Script::default().facts
        },
        ..Script::default()
    });
    assert_eq!(test.start(), Submission::Submitted);
    test.failed("UnauthorizedAccessException", &status::starting(op(), 1));
    assert_eq!(
        test.client.start(other(), FanStopSettings::default()),
        Submission::NotSubmitted
    );
    assert_eq!(test.log.count(|event| matches!(event, Event::Launch(_))), 1);
    assert!(test.pending());
}

#[test]
fn a_submitted_start_is_starting_at_revision_one_without_a_notification() {
    let test = client(Script::default());
    let changes = test.client.changes();
    assert_eq!(test.start(), Submission::Submitted);
    assert_eq!(test.snapshot(), status::starting(op(), 1));
    assert!(test.snapshot().command_pending);
    assert_eq!(*changes.borrow(), 0);
}

#[test]
fn a_reservation_failure_launches_nothing() {
    let memory = Memory::default();
    memory.fail_create.store(true, Ordering::SeqCst);
    let test = client_with(Script::default(), StartupDisposition::Clear, memory);
    assert_eq!(test.start(), Submission::NotSubmitted);
    assert_eq!(
        test.log
            .count(|event| matches!(event, Event::CreateChannel(_))),
        0
    );
    assert_eq!(test.log.count(|event| matches!(event, Event::Launch(_))), 0);
    assert_eq!(test.snapshot(), idle());
}

#[test]
fn a_failure_before_the_proxy_exists_archives_the_reservation_as_not_started() {
    for (script, launches) in [
        (
            Script {
                channel_fails: true,
                ..Script::default()
            },
            0,
        ),
        (
            Script {
                launch_fails: true,
                ..Script::default()
            },
            1,
        ),
    ] {
        let test = client(script);
        assert_eq!(test.start(), Submission::NotSubmitted);
        assert!(test.receipt("not-started"));
        assert!(!test.pending());
        assert_eq!(
            test.log.count(|event| matches!(event, Event::Launch(_))),
            launches
        );
        assert_eq!(test.log.count(|event| *event == Event::Spawn), 0);
        assert_eq!(test.snapshot(), idle());
        assert!(test.client.wait_closed(Duration::ZERO));
    }
}

#[test]
fn an_unarchivable_unlaunched_reservation_is_uncertain() {
    let test = client(Script {
        launch_fails: true,
        ..Script::default()
    });
    test.store().fail_rename.store(true, Ordering::SeqCst);
    assert_eq!(test.start(), Submission::Uncertain);
    assert_eq!(
        test.snapshot(),
        Snapshot {
            unresolved: true,
            failure: Some("Guardian startup reservation could not be resolved.".into()),
            ..Snapshot::new(op(), 1, Phase::RecoveryRequired)
        }
    );
    assert!(test.pending());
    assert!(test.client.wait_closed(Duration::ZERO));
    // Unresolved fences every later start.
    assert_eq!(
        test.client.start(other(), FanStopSettings::default()),
        Submission::NotSubmitted
    );
    assert_eq!(test.client.request_auto(op()), Submission::Uncertain);
}

#[test]
fn a_failure_once_the_proxy_exists_is_uncertain_and_terminates_nothing() {
    let test = client(Script {
        spawn_fails: Some(0),
        ..Script::default()
    });
    assert_eq!(test.start(), Submission::Uncertain);
    assert_eq!(
        test.snapshot(),
        Snapshot {
            unresolved: true,
            failure: Some("Guardian startup became uncertain.".into()),
            ..Snapshot::new(op(), 1, Phase::RecoveryRequired)
        }
    );
    // The reservation stays, the proxy's handle is released, and nothing is
    // launched again.
    assert!(test.pending());
    assert!(!test.receipt("not-started"));
    assert!(test.log.has(&Event::ProxyReleased));
    assert_eq!(test.log.count(|event| matches!(event, Event::Launch(_))), 1);
    assert!(test.client.wait_closed(Duration::ZERO));
    assert_eq!(
        test.client.start(other(), FanStopSettings::default()),
        Submission::NotSubmitted
    );
}

#[test]
fn a_start_is_refused_before_anything_is_reserved() {
    let test = client(Script::default());
    assert_eq!(
        test.client
            .start(OperationId::EMPTY, FanStopSettings::default()),
        Submission::NotSubmitted
    );
    let malformed = FanStopSettings {
        end_mode: 9,
        ..FanStopSettings::default()
    };
    assert_eq!(test.client.start(op(), malformed), Submission::NotSubmitted);
    assert!(!test.log.has(&Event::Firmware));
    for startup in [StartupDisposition::Unresolved, StartupDisposition::Unknown] {
        let fenced = client_with(Script::default(), startup, Memory::default());
        assert_eq!(fenced.client.startup_disposition(), startup);
        assert_eq!(fenced.start(), Submission::NotSubmitted);
        assert!(!fenced.log.has(&Event::Reserve));
    }
    let closed = client(Script::default());
    closed.client.close();
    assert_eq!(closed.start(), Submission::NotSubmitted);
    assert!(!closed.log.has(&Event::Reserve));
}

#[test]
fn one_run_at_a_time_and_only_after_the_last_was_released() {
    let test = connected(Script::default());
    assert_eq!(
        test.client.start(other(), FanStopSettings::default()),
        Submission::NotSubmitted
    );
    // The run ends unreleased: the next start stays refused.
    test.end();
    assert!(test.snapshot().unresolved);
    assert_eq!(
        test.client.start(other(), FanStopSettings::default()),
        Submission::NotSubmitted
    );
    assert_eq!(test.log.count(|event| *event == Event::Reserve), 1);
    // Without the reservation in the way, the unreleased status alone
    // refuses the next start.
    lock(&test.store().files).remove(PENDING);
    assert_eq!(
        test.client.start(other(), FanStopSettings::default()),
        Submission::NotSubmitted
    );
    assert_eq!(test.log.count(|event| *event == Event::Reserve), 1);
    assert_eq!(test.firmware_reads.load(Ordering::SeqCst), 1);
}

// The owner's identity.

#[test]
fn the_connection_and_the_identity_share_one_fifteen_second_budget() {
    // The owner connects late: the identity read has only what is left.
    let delay = Duration::from_millis(200);
    let test = connected(Script {
        accept_delay: delay,
        ..Script::default()
    });
    let accept = Event::Accept(Duration::from_secs(15));
    assert!(test.log.has(&accept));
    let reads: Vec<Duration> = test
        .log
        .events()
        .iter()
        .filter_map(|event| match event {
            Event::ProxyRead(left) => Some(*left),
            _ => None,
        })
        .collect();
    assert!(!reads.is_empty());
    assert!(
        reads
            .iter()
            .all(|left| *left <= Duration::from_secs(15) - delay && !left.is_zero())
    );
    assert!(test.log.position(&accept) < test.log.position(&Event::ClientPid));
}

#[test]
fn an_identity_that_is_late_missing_or_malformed_fails_the_run() {
    let cases = [
        (
            Script {
                accept: Some(io::ErrorKind::TimedOut),
                ..Script::default()
            },
            "OperationCanceledException",
        ),
        (
            Script {
                proxy_error: Some(io::ErrorKind::TimedOut),
                ..Script::default()
            },
            "OperationCanceledException",
        ),
        (
            Script {
                identity: Vec::new(),
                ..Script::default()
            },
            "EndOfStreamException",
        ),
        (
            Script {
                identity: wire::frame(br#"{"Pid":5150}"#).unwrap(),
                ..Script::default()
            },
            "JsonException",
        ),
        (
            Script {
                client_pid: 0,
                ..Script::default()
            },
            "IOException",
        ),
    ];
    for (script, exception) in cases {
        let test = client(script);
        assert_eq!(test.start(), Submission::Submitted);
        test.failed(exception, &status::starting(op(), 1));
        test.never_retained();
        assert!(test.log.writes().is_empty(), "{exception}");
        assert!(test.log.has(&Event::ProxyReleased), "{exception}");
    }
}

#[test]
fn a_pipe_client_that_is_not_the_reported_owner_is_refused() {
    let test = client(Script {
        client_pid: OWNER_PID + 1,
        ..Script::default()
    });
    assert_eq!(test.start(), Submission::Submitted);
    test.failed("UnauthorizedAccessException", &status::starting(op(), 1));
    assert_eq!(
        test.log.count(|event| matches!(event, Event::OpenOwner(_))),
        0
    );
    test.never_retained();
}

// The owner's retention.

#[test]
fn only_the_original_installed_owner_in_session_zero_is_retained() {
    let good = Script::default().facts;
    let cases = [
        OwnerFacts {
            session: 1,
            ..good.clone()
        },
        // A guardian another epoch or the managed app left running is
        // another image, whatever its bytes are.
        OwnerFacts {
            image: PathBuf::from(EARLIER_IMAGE),
            ..good.clone()
        },
        OwnerFacts {
            image: PathBuf::from(MANAGED_IMAGE),
            ..good.clone()
        },
        OwnerFacts {
            start_utc_ticks: OWNER_START + 1,
            ..good
        },
    ];
    for facts in cases {
        let test = client(Script {
            facts: facts.clone(),
            ..Script::default()
        });
        assert_eq!(test.start(), Submission::Submitted);
        test.failed("UnauthorizedAccessException", &status::starting(op(), 1));
        assert!(test.log.has(&Event::OpenOwner(OWNER_PID)), "{facts:?}");
        assert!(test.log.has(&Event::OwnerReleased), "{facts:?}");
        assert!(test.log.writes().is_empty(), "{facts:?}");
        // The second pin lasts while the owner is compared with the image.
        let events = test.log.events();
        let released = events
            .iter()
            .rposition(|event| *event == Event::ReleaseImage);
        assert!(released.unwrap() > test.log.position(&Event::OpenOwner(OWNER_PID)));
    }
}

#[test]
fn the_owner_image_is_compared_ignoring_ascii_case() {
    let test = connected(Script {
        facts: OwnerFacts {
            image: PathBuf::from(IMAGE.to_ascii_uppercase()),
            ..Script::default().facts
        },
        ..Script::default()
    });
    test.pipe.send(&status::stopped(op(), 1, 1));
    eventually("the stopped status", || {
        test.snapshot().phase == Phase::Stopped
    });
}

#[test]
fn an_unprotected_guardian_image_is_refused_before_the_owner_is_opened() {
    let test = client(Script {
        image_fails: Some((1, io::ErrorKind::PermissionDenied)),
        ..Script::default()
    });
    assert_eq!(test.start(), Submission::Submitted);
    test.failed("UnauthorizedAccessException", &status::starting(op(), 1));
    assert_eq!(
        test.log.count(|event| matches!(event, Event::OpenOwner(_))),
        0
    );
}

#[test]
fn a_pump_that_cannot_start_fails_the_run() {
    let test = client(Script {
        spawn_fails: Some(1),
        ..Script::default()
    });
    assert_eq!(test.start(), Submission::Submitted);
    test.failed("IOException", &status::starting(op(), 1));
    assert!(test.log.has(&Event::OwnerReleased));
}

// The owner's statuses.

fn stopped_with(change: impl Fn(&mut serde_json::Value)) -> Vec<u8> {
    let mut value: serde_json::Value =
        serde_json::from_slice(&status::stopped(op(), 2, 1).encode()).unwrap();
    change(&mut value);
    serde_json::to_vec(&value).unwrap()
}

#[test]
fn a_status_outside_its_shape_or_generation_fails_the_run() {
    let cases: [(&str, Vec<u8>, &str); 10] = [
        (
            "another operation",
            status::stopped(other(), 2, 1).encode(),
            "InvalidDataException",
        ),
        (
            "the same revision",
            status::stopped(op(), 1, 1).encode(),
            "InvalidDataException",
        ),
        (
            "an earlier revision",
            status::stopped(op(), 0, 1).encode(),
            "InvalidDataException",
        ),
        (
            "a claimed owner exit",
            stopped_with(|value| value["OwnerExited"] = true.into()),
            "InvalidDataException",
        ),
        (
            "an undefined phase",
            stopped_with(|value| value["Phase"] = 99.into()),
            "InvalidDataException",
        ),
        (
            "an undefined confirmed state",
            stopped_with(|value| value["ConfirmedState"] = 99.into()),
            "InvalidDataException",
        ),
        (
            "an undefined end reason",
            stopped_with(|value| value["EndReason"] = 99.into()),
            "InvalidDataException",
        ),
        (
            "an overlong reason",
            stopped_with(|value| value["Reason"] = "r".repeat(1025).into()),
            "InvalidDataException",
        ),
        (
            "an overlong failure",
            stopped_with(|value| value["Failure"] = "f".repeat(1025).into()),
            "InvalidDataException",
        ),
        (
            "an unknown member",
            stopped_with(|value| value["Extra"] = 1.into()),
            "JsonException",
        ),
    ];
    for (name, payload, exception) in cases {
        let test = connected(Script::default());
        test.pipe.send(&status::stopped(op(), 1, 1));
        eventually(name, || test.snapshot().revision == 2);
        let prior = test.snapshot();
        test.pipe.send_payload(&payload);
        test.failed(exception, &prior);
        assert!(!test.log.has(&Event::WaitExit), "{name}");
    }
}

#[test]
fn a_frame_outside_its_bound_fails_the_run() {
    for header in [0i32, -1, 8193] {
        let test = connected(Script::default());
        test.pipe.send_raw(&header.to_le_bytes());
        test.failed("InvalidDataException", &status::starting(op(), 1));
    }
}

#[test]
fn the_owner_closing_its_end_fails_the_run() {
    let test = connected(Script::default());
    test.end();
    test.failed("EndOfStreamException", &status::starting(op(), 1));
}

#[test]
fn statuses_are_published_under_the_clients_own_revision() {
    let test = connected(Script::default());
    let changes = test.client.changes();
    test.pipe.send(&status::stopped(op(), 5, 1));
    eventually("the first status", || test.snapshot().revision == 2);
    assert_eq!(test.snapshot(), status::stopped(op(), 2, 1));
    test.pipe.send(&status::stopped(op(), 9, 2));
    eventually("the second status", || test.snapshot().revision == 3);
    assert_eq!(test.snapshot(), status::stopped(op(), 3, 2));
    assert_eq!(*changes.borrow(), 2);
}

#[test]
fn a_recovery_or_unresolved_owner_status_ends_the_run_without_an_archive() {
    let recovery = status::recovery(
        op(),
        2,
        true,
        EndReason::SafetyCondition,
        None,
        "lost".into(),
    );
    for last in [
        recovery.clone(),
        Snapshot {
            unresolved: true,
            ..status::stopped(op(), 2, 1)
        },
        // A recovery phase ends the run on its own.
        Snapshot {
            unresolved: false,
            ..recovery.clone()
        },
    ] {
        let test = connected(Script::default());
        test.pipe.send(&status::stopped(op(), 1, 1));
        test.pipe.send(&last);
        assert!(test.client.wait_closed(PATIENCE));
        assert_eq!(
            test.snapshot(),
            Snapshot {
                revision: 3,
                ..last
            }
        );
        assert!(test.pending());
        assert!(!test.log.has(&Event::WaitExit));
        assert!(test.pipe.closed());
        assert!(test.log.has(&Event::OwnerReleased));
        assert!(test.log.has(&Event::ProxyReleased));
        let auto = if last.unresolved {
            Submission::Uncertain
        } else {
            Submission::Submitted
        };
        assert_eq!(test.client.request_auto(op()), auto);
    }
}

// Completion.

#[test]
fn a_completion_is_archived_after_the_exit_and_its_matching_durable_receipt() {
    let test = connected(Script::default());
    let changes = test.client.changes();
    test.pipe.send(&status::stopped(op(), 1, 1));
    let done = completed(2);
    test.store().put_owner_result(&done);
    test.pipe.send(&done);
    assert!(test.client.wait_closed(PATIENCE));
    let published = test.snapshot();
    assert_eq!(
        published,
        Snapshot {
            revision: 3,
            owner_exited: true,
            ..done
        }
    );
    assert!(published.released());
    assert!(test.receipt("completed"));
    assert!(!test.pending());
    let archived = Event::Rename(PENDING.into(), format!("{}.completed.json", op().compact()));
    assert!(test.log.position(&Event::WaitExit) < test.log.position(&Event::ReadOwnerResult));
    assert!(test.log.position(&Event::ReadOwnerResult) < test.log.position(&archived));
    assert_eq!(*changes.borrow(), 2);
    // Released: the next operation may reserve.
    assert_eq!(
        test.client.start(other(), FanStopSettings::default()),
        Submission::Submitted
    );
    assert_eq!(test.log.count(|event| *event == Event::Reserve), 2);
}

#[test]
fn a_released_refusal_is_archived_too() {
    let test = connected(Script::default());
    let refused = status::refused(op(), 1, EndReason::SafetyCondition, "no".into());
    test.store().put_owner_result(&refused);
    test.pipe.send(&refused);
    assert!(test.client.wait_closed(PATIENCE));
    assert!(test.snapshot().released());
    assert!(test.receipt("completed"));
}

#[test]
fn a_completion_the_exit_or_the_receipt_does_not_confirm_fails_the_run() {
    let unreleased = Snapshot {
        native_released: false,
        ..completed(1)
    };
    let cases: [(&str, Script, Option<Snapshot>, Snapshot, &str); 4] = [
        (
            "no receipt",
            Script::default(),
            None,
            completed(1),
            "FileNotFoundException",
        ),
        (
            "another receipt",
            Script::default(),
            Some(Snapshot {
                reason: Some("other".into()),
                ..completed(1)
            }),
            completed(1),
            "InvalidDataException",
        ),
        (
            "a failed exit",
            Script {
                exit_code: 1,
                ..Script::default()
            },
            Some(completed(1)),
            completed(1),
            "InvalidDataException",
        ),
        (
            "an unreleased completion",
            Script::default(),
            Some(unreleased.clone()),
            unreleased,
            "InvalidDataException",
        ),
    ];
    for (name, script, receipt, live, exception) in cases {
        let test = connected(script);
        if let Some(receipt) = &receipt {
            test.store().put_owner_result(receipt);
        }
        test.pipe.send(&live);
        test.failed(exception, &status::starting(op(), 1));
        assert!(test.log.has(&Event::WaitExit), "{name}");
    }
}

#[test]
fn an_archive_failure_fails_the_run() {
    let test = connected(Script::default());
    test.store().put_owner_result(&completed(1));
    test.store().fail_rename.store(true, Ordering::SeqCst);
    test.pipe.send(&completed(1));
    test.failed("IOException", &status::starting(op(), 1));
}

// The pump.

#[test]
fn heartbeats_carry_the_observed_power_while_stop_is_admitted() {
    let test = connected(Script::default());
    *lock(&test.continuation) = Continue::Admit(admitted(2));
    eventually("three beats at the new power", || {
        test.log
            .writes()
            .iter()
            .filter(|command| command.observed_power == Some(2))
            .count()
            >= 3
    });
    for command in test.log.writes() {
        assert_eq!(
            (command.operation, command.kind, command.continue_stop),
            (op(), command_kind::HEARTBEAT, true)
        );
    }
    assert!(test.log.events().iter().all(|event| match event {
        Event::Write(_, deadline) => *deadline == Duration::from_secs(2),
        _ => true,
    }));
}

#[test]
fn a_continuation_that_stops_admitting_turns_the_beat_into_one_automatic() {
    let mut refused = admitted(3);
    refused.temperature_safe = false;
    for (continuation, power) in [
        (Continue::Nothing, None),
        (Continue::Admit(refused), Some(3)),
        (Continue::Panic, None),
    ] {
        let test = connected(Script::default());
        *lock(&test.continuation) = continuation;
        test.one_automatic(power);
    }
}

#[test]
fn requested_auto_is_sent_once_and_latched() {
    let test = connected(Script::default());
    assert_eq!(
        test.client.request_auto(OperationId::EMPTY),
        Submission::NotSubmitted
    );
    assert_eq!(test.client.request_auto(other()), Submission::NotSubmitted);
    assert_eq!(test.client.request_auto(op()), Submission::Submitted);
    assert_eq!(test.client.request_auto(op()), Submission::Submitted);
    test.one_automatic(None);
    // An admitting continuation does not resume heartbeats.
    *lock(&test.continuation) = Continue::Admit(admitted(1));
    thread::sleep(Duration::from_millis(20));
    assert_eq!(
        test.log.writes().last().map(|command| command.kind),
        Some(command_kind::AUTOMATIC)
    );
}

#[test]
fn closing_latches_auto_and_waits_for_the_run() {
    let test = connected(Script::default());
    test.client.close();
    test.one_automatic(None);
    assert_eq!(
        test.client.start(other(), FanStopSettings::default()),
        Submission::NotSubmitted
    );
    assert!(!test.client.wait_closed(Duration::from_millis(20)));
    test.store().put_owner_result(&completed(1));
    test.pipe.send(&completed(1));
    assert!(test.client.wait_closed(PATIENCE));
    assert!(test.snapshot().released());
}

#[test]
fn a_failed_write_closes_the_pipe_and_the_pump_never_writes_again() {
    let test = client(Script::default());
    lock(&test.pipe.state).write_limit = Some(2);
    assert_eq!(test.start(), Submission::Submitted);
    test.failed("IOException", &status::starting(op(), 1));
    assert_eq!(test.log.writes().len(), 2);
    thread::sleep(Duration::from_millis(20));
    assert_eq!(test.log.writes().len(), 2);
}

#[test]
fn the_idle_client_has_nothing_to_return_to_automatic() {
    let test = client(Script::default());
    assert_eq!(test.client.request_auto(op()), Submission::NotSubmitted);
    assert_eq!(
        test.client.request_auto(OperationId::EMPTY),
        Submission::NotSubmitted
    );
    assert!(test.client.wait_closed(Duration::ZERO));
}

#[test]
fn a_write_to_an_owner_that_has_gone_still_reads_its_queued_completion() {
    let test = connected(Script::default());
    // The owner wrote its completion and ended its pipe before the reader
    // ran; the pump's next write finds the end gone.
    test.pipe.hold(true);
    test.store().put_owner_result(&completed(1));
    test.pipe.send(&completed(1));
    test.pipe.end();
    {
        let mut state = lock(&test.pipe.state);
        state.write_error = Some(io::ErrorKind::BrokenPipe);
        state.write_limit = Some(state.writes);
    }
    eventually("the failed write", || {
        lock(&test.pipe.state).failed_writes > 0
    });
    let written = test.log.writes().len();
    thread::sleep(Duration::from_millis(20));
    assert!(!test.pipe.closed(), "the pipe is left for the reader");
    assert_eq!(lock(&test.pipe.state).failed_writes, 1);
    test.pipe.hold(false);
    assert!(test.client.wait_closed(PATIENCE));
    assert_eq!(
        test.snapshot(),
        Snapshot {
            revision: 2,
            owner_exited: true,
            ..completed(1)
        }
    );
    assert!(test.receipt("completed"));
    assert!(!test.pending());
    assert_eq!(test.log.writes().len(), written);
}

#[test]
fn a_panic_in_the_run_fails_it_and_releases_the_client() {
    let test = connected(Script::default());
    test.store().panic_result.store(true, Ordering::SeqCst);
    test.pipe.send(&completed(1));
    test.failed("Panic", &status::starting(op(), 1));
    assert!(test.log.has(&Event::OwnerReleased));
    assert!(test.log.has(&Event::ProxyReleased));
    let written = test.log.writes().len();
    thread::sleep(Duration::from_millis(20));
    assert_eq!(test.log.writes().len(), written, "the pump has ended");
    assert_eq!(test.client.request_auto(op()), Submission::Uncertain);
}

/// Managed holds its lock across a start, so an Auto request or a close
/// made meanwhile reaches the run. Here the start runs outside the lock;
/// the claim keeps both for the pump.
#[test]
fn auto_or_a_close_during_the_start_reaches_its_pump() {
    for (close, checking) in [(false, false), (true, false), (false, true), (true, true)] {
        // While the image is checked, or while the proxy is launched.
        let gate = Arc::new(Gate::default());
        let held = |waits: bool| waits.then(|| gate.clone());
        let test = client(Script {
            image_gate: held(checking),
            launch_gate: held(!checking),
            ..Script::default()
        });
        thread::scope(|scope| {
            let started = scope.spawn(|| test.start());
            let release = Release(&gate);
            gate.wait_entered();
            // The claim alone refuses a second start: the snapshot is idle.
            assert_eq!(
                test.client.start(other(), FanStopSettings::default()),
                Submission::NotSubmitted
            );
            assert_eq!(test.firmware_reads.load(Ordering::SeqCst), 1);
            assert_eq!(test.client.request_auto(other()), Submission::NotSubmitted);
            if close {
                test.client.close();
            } else {
                assert_eq!(test.client.request_auto(op()), Submission::Submitted);
            }
            drop(release);
            assert_eq!(started.join().unwrap(), Submission::Submitted);
        });
        test.one_automatic(None);
        assert_eq!(test.log.writes().len(), 1, "no heartbeat before it");
    }
}

#[test]
fn auto_requested_for_one_run_does_not_carry_into_the_next() {
    let test = connected(Script::default());
    assert_eq!(test.client.request_auto(op()), Submission::Submitted);
    test.one_automatic(None);
    test.store().put_owner_result(&completed(1));
    test.pipe.send(&completed(1));
    assert!(test.client.wait_closed(PATIENCE));
    assert!(test.snapshot().released());
    test.pipe.reopen();
    let before = test.log.writes().len();
    assert_eq!(
        test.client.start(other(), FanStopSettings::default()),
        Submission::Submitted
    );
    eventually("the next run's heartbeats", || {
        test.log.writes().len() >= before + 3
    });
    for command in &test.log.writes()[before..] {
        assert_eq!(
            (command.operation, command.kind),
            (other(), command_kind::HEARTBEAT)
        );
    }
}

/// A change is announced only once its snapshot can be read.
#[test]
fn the_change_count_moves_only_after_the_snapshot_is_replaced() {
    let test = connected(Script::default());
    let mut changes = test.client.changes();
    thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            let deadline = Instant::now() + PATIENCE;
            let mut seen = 0;
            while seen < 2 {
                assert!(Instant::now() < deadline, "the statuses never came");
                if changes.has_changed().unwrap() {
                    seen = *changes.borrow_and_update();
                    // Revision 1 is the start's; each publish adds one.
                    assert!(
                        test.snapshot().revision > i64::try_from(seen).unwrap(),
                        "change {seen} announced before its snapshot"
                    );
                }
                std::hint::spin_loop();
            }
        });
        test.pipe.send(&status::stopped(op(), 1, 1));
        eventually("the first status", || test.snapshot().revision == 2);
        test.pipe.send(&status::stopped(op(), 2, 2));
        watcher.join().unwrap();
    });
}
