//! Whole supervisor runs over a simulated machine, worker processes, hook
//! table and store, on a simulated clock.
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use openblade_platform_windows::snap_tap::{
    driver::{
        protocol::{self, CLEAR_HOOK_LENGTH, HookRecord, Purpose},
        restore::Guardian,
        transport::{Error, Fault},
    },
    profile::{PROFILES, Profile},
};

use super::{
    super::{
        evidence,
        files::Store,
        journal,
        policy::{EXTENDED_HEARTBEAT_MS, INPUT_HEARTBEAT_MS, POLL_MS},
        run::{Host, Machine, RECOVERY, Supervisor, Worker, Workers},
    },
    BOOT, Memory, STARTED, foreign, hook,
};
use crate::session_native::{
    driver_journal::{self, Features, OwnershipJournal},
    keyboard_driver::{
        admission::{Endpoint, Failure as AdmissionFailure},
        worker::{Publish, Unavailable},
    },
    snap_tap::status::{Driver, Failure, State, Status, WORKER},
    time::Ticks,
};

const SUPERVISOR: u32 = 9;
const STATUS: &str = "keyboard-driver-status-1.json";
const JOURNAL: &str = driver_journal::SNAP_TAP;
const A: u16 = 0x1E;
const D: u16 = 0x20;
/// `STATUS_ACCESS_VIOLATION`.
const CRASH: i32 = 0xC000_0005_u32.cast_signed();
/// `STATUS_STACK_BUFFER_OVERRUN`, a Rust abort.
const ABORT: i32 = 0xC000_0409_u32.cast_signed();
/// `ERROR_NO_SYSTEM_RESOURCES`.
const NO_RESOURCES: u32 = 1450;

fn profile() -> &'static Profile {
    PROFILES
        .iter()
        .find(|profile| profile.product_id == "02E0")
        .unwrap()
}

/// What a worker process does once ended.
#[derive(Clone, Copy, Debug)]
enum End {
    /// Exits with this code after its heartbeats.
    Exit(i32),
    /// Stops beating; exits with `on_stop` when asked, else with `on_kill`
    /// when killed, else never.
    Hang {
        on_stop: Option<i32>,
        on_kill: Option<i32>,
    },
    /// Beats until asked to stop, then exits with this code.
    Run(i32),
}

#[derive(Clone, Debug)]
struct Script {
    /// The hooks it sets and evidences at launch.
    hooks: Vec<u16>,
    /// Hooks it sets without evidence (an owner the evidence cannot name).
    unevidenced: Vec<u16>,
    beats: u32,
    end: End,
    /// The final status it writes at exit.
    status: Option<(State, Failure)>,
    /// It clears its own hooks and evidence before a 0 exit.
    restores: bool,
    /// The Agent asks for a stop as it exits.
    stop_agent: bool,
    /// Its evidence: dated this long after its launch, or unreadable.
    evidence_offset_ms: i64,
    unreadable_evidence: bool,
    /// Once its heartbeats are spent it hangs inside a device admission,
    /// with the progress window open.
    stalls_admitting: bool,
    /// The admission ends after this many heartbeat waits: its last
    /// heartbeat lands just after the last wait ran out, as it closes the
    /// window, and the worker then beats as its `end` says.
    admission_ends_after: Option<u32>,
    /// How long after its kill it exits: it was finishing a file flush.
    exits_after_kill_ms: i64,
}

impl Script {
    fn new(end: End) -> Self {
        Self {
            hooks: vec![A, D],
            unevidenced: Vec::new(),
            beats: 3,
            end,
            status: None,
            restores: true,
            stop_agent: false,
            evidence_offset_ms: 0,
            unreadable_evidence: false,
            stalls_admitting: false,
            admission_ends_after: None,
            exits_after_kill_ms: 0,
        }
    }
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
enum Launch {
    Fails,
    Runs(Script),
}

struct Running {
    id: u32,
    script: Script,
    beats: u32,
    stop_requested: bool,
    exit: Option<i32>,
    /// When a killed worker exits, and its code.
    dying: Option<(i64, i32)>,
    /// Heartbeat waits spent inside its stalled admission.
    stalled: u32,
    /// A heartbeat set and not yet consumed.
    beat_pending: bool,
}

impl Running {
    fn in_admission(&self) -> bool {
        self.exit.is_none()
            && self.beats == 0
            && self.script.stalls_admitting
            && self
                .script
                .admission_ends_after
                .is_none_or(|waits| self.stalled < waits)
    }
}

struct World {
    now_ms: i64,
    stop: bool,
    stop_at_ms: Option<i64>,
    admission: Result<(), AdmissionFailure>,
    table: Vec<(Option<u16>, HookRecord)>,
    clear_fails: bool,
    /// Clears are accepted but leave the record.
    clear_ignored: bool,
    store: Memory,
    /// The journal rewrites fail.
    journal_rewrite_fails: bool,
    /// Only the rewrites that clear the latch fail.
    journal_unlatch_fails: bool,
    /// After each launch, the supervisor's evidence can be neither
    /// rewritten nor deleted.
    evidence_stuck_after_launch: bool,
    guardians: u32,
    released: bool,
    console: bool,
    /// The session display states, each from its time on; Windows reports
    /// none before `None` ends.
    display: Vec<(i64, Option<bool>)>,
    /// The registration's Win32 error, and whether it was made.
    display_error: Option<u32>,
    display_watched: bool,
    live: Vec<i32>,
    launches: VecDeque<Launch>,
    launched: u32,
    current: Option<Running>,
    published: Vec<(State, Option<Failure>)>,
    events: Vec<String>,
    /// When each worker exited.
    exits: Vec<i64>,
    /// The last heartbeat the supervisor consumed, and how long before its
    /// first stop request that was.
    last_beat_ms: i64,
    silent_before_stop_ms: Option<i64>,
}

type Shared = Rc<RefCell<World>>;

impl World {
    fn new(launches: impl IntoIterator<Item = Launch>) -> Shared {
        Rc::new(RefCell::new(Self {
            now_ms: 0,
            stop: false,
            stop_at_ms: None,
            admission: Ok(()),
            table: Vec::new(),
            clear_fails: false,
            clear_ignored: false,
            store: Memory::default(),
            journal_rewrite_fails: false,
            journal_unlatch_fails: false,
            evidence_stuck_after_launch: false,
            guardians: 0,
            released: true,
            console: true,
            display: vec![(0, Some(true))],
            display_error: None,
            display_watched: false,
            live: Vec::new(),
            launches: launches.into_iter().collect(),
            launched: 0,
            current: None,
            published: Vec::new(),
            events: Vec::new(),
            exits: Vec::new(),
            last_beat_ms: 0,
            silent_before_stop_ms: None,
        }))
    }

    fn now(&self) -> Ticks {
        STARTED.plus(self.now_ms * 10_000)
    }

    fn set_hooks(&mut self, scans: &[u16]) {
        for &scan in scans {
            self.table.push((Some(scan), hook(scan, Purpose::SnapTap)));
        }
    }

    fn owned(&self) -> Vec<u16> {
        self.table.iter().filter_map(|(scan, _)| *scan).collect()
    }

    fn event(&mut self, event: impl Into<String>) {
        self.events.push(event.into());
    }

    fn display_on(&self) -> Option<bool> {
        self.display
            .iter()
            .take_while(|(from, _)| *from <= self.now_ms)
            .last()
            .filter(|_| self.display_watched)
            .and_then(|(_, state)| *state)
    }

    fn count(&self, event: &str) -> usize {
        self.events.iter().filter(|seen| *seen == event).count()
    }

    fn position(&self, event: &str) -> Option<usize> {
        self.events.iter().position(|seen| seen == event)
    }

    fn finish(&mut self, code: i32) {
        let now = self.now();
        let Some(running) = self.current.as_mut() else {
            return;
        };
        if running.exit.is_some() {
            return;
        }
        running.exit = Some(code);
        let (id, script) = (running.id, running.script.clone());
        self.events.push(format!("exit {id} {code}"));
        self.exits.push(self.now_ms);
        if code == 0 && script.restores {
            self.table
                .retain(|(scan, _)| scan.is_none_or(|scan| !script.hooks.contains(&scan)));
            let _ = self.store.replace(
                &evidence::name(SUPERVISOR),
                &evidence::encode(id.cast_signed(), now, &[]),
            );
        }
        if let Some((state, failure)) = script.status {
            let status = Status {
                state,
                updated_at: now,
                process_id: id,
                failure: Some(failure),
                driver: Some(Driver {
                    model: Some(profile().product_name),
                    experimental: false,
                }),
            };
            self.store
                .files
                .insert(STATUS.to_owned(), status.encode().into_bytes());
        }
        if script.stop_agent {
            self.stop = true;
        }
    }

    fn journal(&self) -> Option<OwnershipJournal> {
        self.store
            .files
            .get(JOURNAL)
            .map(|bytes| driver_journal::bind(JOURNAL, bytes, self.now()).unwrap())
    }

    /// The supervisor's records: every file but the worker's status.
    fn records(&self) -> Vec<&str> {
        self.store
            .files
            .keys()
            .map(String::as_str)
            .filter(|name| *name != STATUS)
            .collect()
    }

    fn terminal(&self) -> Option<&(State, Option<Failure>)> {
        self.published.last()
    }

    fn launch_times(&self) -> Vec<i64> {
        self.events
            .iter()
            .filter_map(|event| event.strip_prefix("launch "))
            .map(|rest| rest.split(' ').nth(1).unwrap().parse().unwrap())
            .collect()
    }
}

/// A device file of one purpose: it refuses, before submission, a clear
/// outside that purpose's fixed set, as the transport does.
struct SimGuardian(Shared, Purpose);

impl Guardian for SimGuardian {
    fn read_hooks(&mut self) -> Result<Vec<HookRecord>, Error> {
        Ok(self
            .0
            .borrow()
            .table
            .iter()
            .map(|(_, record)| *record)
            .collect())
    }

    fn clear_hook(&mut self, record: &[u8; CLEAR_HOOK_LENGTH]) -> Result<(), Error> {
        let purpose = self.1;
        if !purpose
            .scan_codes()
            .iter()
            .any(|&scan| protocol::encode_clear_hook(scan, purpose).as_ref() == Some(record))
        {
            return Err(Error::NotAdmitted);
        }
        let mut world = self.0.borrow_mut();
        let index = world.table.iter().position(|(scan, _)| {
            scan.is_some_and(|scan| {
                protocol::encode_clear_hook(scan, purpose).as_ref() == Some(record)
            })
        });
        world.event("clear");
        if world.clear_fails {
            return Err(Error::Io(Fault::Win32(31)));
        }
        if let Some(index) = index
            && !world.clear_ignored
        {
            world.table.remove(index);
        }
        Ok(())
    }
}

struct SimMachine(Shared);

impl Machine for SimMachine {
    type Guardian = SimGuardian;
    type Gate = ();

    fn endpoint(&mut self) -> Result<Endpoint, AdmissionFailure> {
        self.0.borrow().admission.map(|()| Endpoint {
            path: "sim".to_owned(),
            identity_token: "T".to_owned(),
            profile: profile(),
        })
    }

    fn guardian(&mut self, _: &Endpoint, purpose: Purpose) -> Result<SimGuardian, Unavailable> {
        self.0.borrow_mut().guardians += 1;
        Ok(SimGuardian(self.0.clone(), purpose))
    }

    fn watch_display(&mut self) -> Result<(), Unavailable> {
        let mut world = self.0.borrow_mut();
        if let Some(code) = world.display_error {
            return Err(Unavailable {
                native_error: Some(code),
            });
        }
        world.display_watched = true;
        Ok(())
    }

    fn display_on(&self) -> Option<bool> {
        self.0.borrow().display_on()
    }

    fn enter_gate(&mut self) -> Result<(), ()> {
        Ok(())
    }

    fn boot_identity(&mut self) -> Option<String> {
        Some(BOOT.to_owned())
    }

    fn is_live_since(&mut self, process_id: i32, _: Ticks) -> bool {
        self.0.borrow().live.contains(&process_id)
    }

    fn all_released(&mut self) -> bool {
        self.0.borrow().released
    }

    fn active_console(&mut self) -> bool {
        self.0.borrow().console
    }
}

struct SimWorkers(Shared);

impl Workers for SimWorkers {
    type Worker = SimWorker;

    fn prepare(&mut self) -> Result<(), Unavailable> {
        Ok(())
    }

    fn launch(&mut self) -> Result<SimWorker, Unavailable> {
        let mut world = self.0.borrow_mut();
        let launch = world.launches.pop_front().expect("an unexpected launch");
        world.launched += 1;
        let id = 1000 + world.launched;
        let now_ms = world.now_ms;
        let Launch::Runs(script) = launch else {
            world.event(format!("launch-failed {now_ms}"));
            return Err(Unavailable {
                native_error: Some(NO_RESOURCES),
            });
        };
        world.event(format!("launch {id} {now_ms}"));
        world.set_hooks(&script.hooks);
        world.set_hooks(&script.unevidenced);
        let records: Vec<HookRecord> = script
            .hooks
            .iter()
            .map(|&scan| hook(scan, Purpose::SnapTap))
            .collect();
        let dated = world.now().plus(script.evidence_offset_ms * 10_000);
        let bytes = if script.unreadable_evidence {
            b"{".to_vec()
        } else {
            evidence::encode(id.cast_signed(), dated, &records)
        };
        world
            .store
            .replace(&evidence::name(SUPERVISOR), &bytes)
            .unwrap();
        if world.evidence_stuck_after_launch {
            world.store.unwritable.insert(evidence::name(SUPERVISOR));
            world.store.undeletable.insert(evidence::name(SUPERVISOR));
        }
        let immediate = match script.end {
            End::Exit(code) if script.beats == 0 => Some(code),
            _ => None,
        };
        world.current = Some(Running {
            id,
            beats: script.beats,
            script,
            stop_requested: false,
            exit: None,
            dying: None,
            stalled: 0,
            beat_pending: false,
        });
        if let Some(code) = immediate {
            world.finish(code);
        }
        Ok(SimWorker {
            world: self.0.clone(),
            id,
        })
    }

    fn reset(&mut self) {}

    fn open_start_gate(&mut self) {}

    fn request_stop(&mut self) {
        let mut world = self.0.borrow_mut();
        world.event("request-stop");
        if world.silent_before_stop_ms.is_none() {
            world.silent_before_stop_ms = Some(world.now_ms - world.last_beat_ms);
        }
        if let Some(running) = world.current.as_mut() {
            running.stop_requested = true;
        }
    }

    fn progress_window(&mut self) -> bool {
        self.0
            .borrow()
            .current
            .as_ref()
            .is_some_and(Running::in_admission)
    }

    fn heartbeat(&mut self, wait_ms: u32) -> bool {
        let mut world = self.0.borrow_mut();
        let beat = world.current.as_mut().and_then(|running| {
            if running.exit.is_some() {
                return None;
            }
            if running.beat_pending {
                running.beat_pending = false;
                return Some(None);
            }
            if running.in_admission() {
                running.stalled += 1;
                running.beat_pending = !running.in_admission();
                return None;
            }
            match running.script.end {
                End::Run(_) => {
                    running.beats = running.beats.saturating_sub(1);
                    Some(None)
                }
                _ if running.beats > 0 => {
                    running.beats -= 1;
                    Some(match running.script.end {
                        End::Exit(code) if running.beats == 0 => Some(code),
                        _ => None,
                    })
                }
                _ => None,
            }
        });
        match beat {
            Some(exit) => {
                world.now_ms += 10;
                world.last_beat_ms = world.now_ms;
                if let Some(code) = exit {
                    world.finish(code);
                }
                true
            }
            None => {
                world.now_ms += i64::from(wait_ms);
                false
            }
        }
    }
}

struct SimWorker {
    world: Shared,
    id: u32,
}

impl SimWorker {
    fn with<T>(&self, action: impl FnOnce(&mut World, &mut Running) -> T) -> T {
        let mut world = self.world.borrow_mut();
        let mut running = world.current.take().unwrap();
        assert_eq!(running.id, self.id);
        let result = action(&mut world, &mut running);
        world.current = Some(running);
        result
    }
}

impl Worker for SimWorker {
    fn id(&self) -> u32 {
        self.id
    }

    fn exit_code(&mut self) -> Option<i32> {
        self.with(|_, running| running.exit)
    }

    fn wait(&mut self, milliseconds: u32) -> Option<i32> {
        let exit = self.with(|world, running| {
            if running.exit.is_some() {
                return running.exit;
            }
            let on_stop = match running.script.end {
                End::Run(code) => Some(code),
                End::Hang { on_stop, .. } => on_stop,
                End::Exit(_) => Some(0),
            };
            if running.stop_requested
                && let Some(code) = on_stop
            {
                return Some(code);
            }
            let end = world.now_ms + i64::from(milliseconds);
            if let Some((at, code)) = running.dying
                && at <= end
            {
                world.now_ms = world.now_ms.max(at);
                return Some(code);
            }
            world.now_ms = end;
            None
        });
        if let Some(code) = exit {
            self.world.borrow_mut().finish(code);
        }
        exit
    }

    fn kill(&mut self) {
        let code = self.with(|world, running| {
            world.event(format!("kill {}", running.id));
            let code = match running.script.end {
                End::Hang { on_kill, .. } => on_kill,
                _ => Some(1),
            }?;
            if running.script.exits_after_kill_ms == 0 {
                return Some(code);
            }
            running.dying = Some((world.now_ms + running.script.exits_after_kill_ms, code));
            None
        });
        if let Some(code) = code {
            self.world.borrow_mut().finish(code);
        }
    }
}

struct SimHost(Shared);

impl Host for SimHost {
    fn now_ms(&self) -> i64 {
        self.0.borrow().now_ms
    }

    fn now(&self) -> Ticks {
        self.0.borrow().now()
    }

    fn sleep(&mut self, milliseconds: u32) {
        self.0.borrow_mut().now_ms += i64::from(milliseconds);
    }

    fn should_stop(&self) -> bool {
        let world = self.0.borrow();
        world.stop || world.stop_at_ms.is_some_and(|at| world.now_ms >= at)
    }
}

struct SimStore(Shared);

impl Store for SimStore {
    fn read(&mut self, name: &str, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
        self.0.borrow_mut().store.read(name, limit)
    }

    fn create_new(&mut self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        let mut world = self.0.borrow_mut();
        world.store.create_new(name, bytes)?;
        world.event(format!("create {name}"));
        Ok(())
    }

    fn replace(&mut self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        let mut world = self.0.borrow_mut();
        if name == JOURNAL
            && (world.journal_rewrite_fails
                || world.journal_unlatch_fails
                    && !driver_journal::bind(name, bytes, world.now())
                        .unwrap()
                        .latched)
        {
            return Err(std::io::Error::from_raw_os_error(32));
        }
        world.store.replace(name, bytes)?;
        let event = if name == JOURNAL {
            let latched = driver_journal::bind(name, bytes, world.now())
                .unwrap()
                .latched;
            format!("journal latched={latched}")
        } else {
            format!("replace {name}")
        };
        world.event(event);
        Ok(())
    }

    fn delete(&mut self, name: &str) -> std::io::Result<()> {
        let mut world = self.0.borrow_mut();
        world.store.delete(name)?;
        world.event(format!("delete {name}"));
        Ok(())
    }
}

struct SimPublish(Shared);

impl Publish for SimPublish {
    fn configure(&mut self, _: Features) {}

    fn set_profile(&mut self, _: &'static Profile) {}

    fn function_row_unsupported(&mut self, _: &'static Profile) {}

    fn set_function_key_known(&mut self, _: bool) {}

    fn publish(&mut self, state: State, failure: Option<Failure>) {
        self.0.borrow_mut().published.push((state, failure));
    }

    fn failed(&self) -> bool {
        false
    }
}

/// One run, which may leave a worker that never exited.
fn supervise(world: &Shared, retry: bool) -> i32 {
    let mut machine = SimMachine(world.clone());
    let mut workers = SimWorkers(world.clone());
    let mut store = SimStore(world.clone());
    let mut host = SimHost(world.clone());
    let mut status = SimPublish(world.clone());
    Supervisor::new(
        &mut machine,
        &mut workers,
        &mut store,
        &mut host,
        &mut status,
        SUPERVISOR,
        STATUS,
    )
    .run(Features::SNAP_TAP, retry)
}

/// One run that ends with every worker exited.
fn run(world: &Shared, retry: bool) -> i32 {
    let code = supervise(world, retry);
    if let Some(running) = world.borrow().current.as_ref() {
        assert!(
            running.exit.is_some(),
            "the supervisor returned with worker {} running",
            running.id
        );
    }
    code
}

/// The run ends on a stop once every scripted launch was used.
fn stop_after(world: &Shared, milliseconds: i64) {
    world.borrow_mut().stop_at_ms = Some(milliseconds);
}

fn crash() -> Script {
    Script {
        restores: false,
        ..Script::new(End::Exit(CRASH))
    }
}

fn stopping() -> Script {
    Script::new(End::Run(0))
}

fn reason(failure: Option<&Failure>) -> Option<&str> {
    failure.map(|failure| failure.reason.as_ref())
}

#[test]
fn a_stop_closes_the_journal_after_a_clean_exit() {
    let world = World::new([Launch::Runs(stopping())]);
    stop_after(&world, 3_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    assert!(world.table.is_empty());
    assert!(world.records().is_empty(), "{:?}", world.records());
    assert!(
        !world
            .events
            .iter()
            .any(|event| event == "journal latched=true")
    );
    assert!(world.published.is_empty(), "{:?}", world.published);
}

#[test]
fn a_crash_latches_before_cleanup_and_rearms_only_after_its_exit() {
    let world = World::new([Launch::Runs(crash()), Launch::Runs(stopping())]);
    stop_after(&world, 60_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    let exit = world.position(&format!("exit 1001 {CRASH}")).unwrap();
    let latched = world.position("journal latched=true").unwrap();
    let clear = world.position("clear").unwrap();
    let reopened = world.position("journal latched=false").unwrap();
    let relaunch = world
        .events
        .iter()
        .position(|event| event.starts_with("launch 1002"))
        .unwrap();
    assert!(exit < latched && latched < clear && clear < reopened && reopened < relaunch);
    // Exactly the evidenced hooks, each after its evidence shrank.
    assert_eq!(
        world
            .events
            .iter()
            .filter(|event| *event == "clear")
            .count(),
        2
    );
    // The rule-6 backoff, then the second worker.
    let launches = world.launch_times();
    assert!(launches[1] - launches[0] >= 1_000, "{launches:?}");
    assert!(world.published.contains(&(State::Starting, None)));
    assert!(world.table.is_empty());
    assert!(world.records().is_empty(), "{:?}", world.records());
}

#[test]
fn an_abort_is_an_unexpected_exit_and_a_reported_submission_waits_longer() {
    // An abort writes no status: the supervisor's own UnexpectedExit, which
    // claims no submission, so the ordinary backoff applies.
    let abort = Script {
        restores: false,
        ..Script::new(End::Exit(ABORT))
    };
    let world = World::new([Launch::Runs(abort), Launch::Runs(stopping())]);
    stop_after(&world, 60_000);
    assert_eq!(run(&world, false), 0);
    let launches = world.borrow().launch_times();
    assert!(
        (1_000..5_000).contains(&(launches[1] - launches[0])),
        "{launches:?}"
    );

    // A worker that reported a possible submission leaves output uncertain:
    // five quiet seconds at least before the next worker.
    let failed = Script {
        restores: false,
        status: Some((
            State::Failed,
            Failure::new(WORKER, "Run", "InputLoop", "SendTimedOut", true),
        )),
        ..Script::new(End::Exit(1))
    };
    let world = World::new([Launch::Runs(failed), Launch::Runs(stopping())]);
    stop_after(&world, 60_000);
    assert_eq!(run(&world, false), 0);
    let launches = world.borrow().launch_times();
    assert!(launches[1] - launches[0] >= 5_000, "{launches:?}");
}

#[test]
fn a_hung_worker_is_stopped_then_killed_before_its_hooks_are_touched() {
    let hung = Script {
        restores: false,
        ..Script::new(End::Hang {
            on_stop: None,
            on_kill: Some(1),
        })
    };
    let world = World::new([Launch::Runs(hung), Launch::Runs(stopping())]);
    stop_after(&world, 120_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    let stop = world.position("request-stop").unwrap();
    let kill = world.position("kill 1001").unwrap();
    let clear = world.position("clear").unwrap();
    assert!(stop < kill && kill < clear, "{:?}", world.events);
    assert_eq!(world.launch_times().len(), 2);
    assert!(world.table.is_empty());
}

#[test]
fn a_stall_inside_a_device_admission_gets_the_admission_budget() {
    // How long after its last heartbeat a worker that stops beating, with
    // or without its progress window open, is asked to stop.
    let stalled = |admitting: bool| {
        let hung = Script {
            restores: false,
            stalls_admitting: admitting,
            ..Script::new(End::Hang {
                on_stop: Some(1),
                on_kill: None,
            })
        };
        let world = World::new([Launch::Runs(hung), Launch::Runs(stopping())]);
        stop_after(&world, 120_000);
        assert_eq!(run(&world, false), 0);
        let silent = world.borrow().silent_before_stop_ms;
        silent.unwrap()
    };
    let admitting = stalled(true);
    assert!(admitting >= EXTENDED_HEARTBEAT_MS, "{admitting}");
    let input = stalled(false);
    assert!(
        (INPUT_HEARTBEAT_MS..EXTENDED_HEARTBEAT_MS).contains(&input),
        "{input}"
    );
}

#[test]
fn an_admission_ending_as_a_heartbeat_wait_runs_out_keeps_its_budget() {
    // The worker's last admission heartbeat lands just after a wait ran
    // out, as it closes its window. The window read before that wait still
    // covers the silence: read after it, the finished admission would be
    // judged by the input budget.
    let waits = INPUT_HEARTBEAT_MS / i64::from(POLL_MS) + 2;
    let admitting = Script {
        stalls_admitting: true,
        admission_ends_after: Some(u32::try_from(waits).unwrap()),
        ..stopping()
    };
    let world = World::new([Launch::Runs(admitting)]);
    stop_after(&world, 5_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    assert_eq!(world.launched, 1, "{:?}", world.events);
    // The only stop is the Agent's, with the worker beating again.
    let silent = world.silent_before_stop_ms.unwrap();
    assert!(silent < INPUT_HEARTBEAT_MS, "{silent} {:?}", world.events);
}

#[test]
fn a_worker_that_survives_its_kill_leaves_its_hooks_and_a_latched_journal() {
    let undying = Script {
        restores: false,
        ..Script::new(End::Hang {
            on_stop: None,
            on_kill: None,
        })
    };
    let world = World::new([Launch::Runs(undying)]);
    assert_eq!(supervise(&world, false), 1);
    let world = world.borrow();
    assert!(
        !world.events.iter().any(|event| event == "clear"),
        "{:?}",
        world.events
    );
    assert_eq!(world.owned(), [A, D]);
    assert!(world.journal().unwrap().latched);
    assert_eq!(world.count("kill 1001"), 1, "{:?}", world.events);
    let (state, failure) = world.terminal().unwrap();
    assert_eq!(*state, State::Failed);
    // The stall that started the stop is the published cause.
    assert_eq!(reason(failure.as_ref()), Some("HeartbeatTimeout"));
}

#[test]
fn an_unrequested_exit_zero_is_a_failure_that_spends_the_budget() {
    let unrequested = || Launch::Runs(Script::new(End::Exit(0)));
    let world = World::new((0..6).map(|_| unrequested()));
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    assert_eq!(world.launch_times().len(), 6);
    let launches = world.launch_times();
    let gaps: Vec<i64> = launches.windows(2).map(|pair| pair[1] - pair[0]).collect();
    for (gap, minimum) in gaps.iter().zip([1_000, 2_000, 4_000, 8_000, 16_000]) {
        assert!(*gap >= minimum, "{gaps:?}");
    }
    let (state, failure) = world.terminal().unwrap();
    let failure = failure.as_ref().unwrap();
    assert_eq!(*state, State::Failed);
    assert_eq!(failure.reason, "UnrequestedExit");
    assert_eq!(failure.process_exit_code, Some(0));
    assert!(
        failure
            .context
            .as_deref()
            .is_some_and(|context| context.starts_with("Recovery=BudgetExhausted")),
        "{failure:?}"
    );
    // A clean exit's verified cleanup closes the journal even then.
    assert!(world.records().is_empty(), "{:?}", world.records());
}

#[test]
fn an_exhausted_budget_after_uncertain_exits_leaves_the_journal_latched() {
    let world = World::new((0..6).map(|_| Launch::Runs(crash())));
    assert_eq!(run(&world, false), RECOVERY);
    let world = world.borrow();
    assert_eq!(world.launch_times().len(), 6);
    assert!(world.journal().unwrap().latched);
    let (state, failure) = world.terminal().unwrap();
    let failure = failure.as_ref().unwrap();
    assert_eq!(*state, State::RecoveryRequired);
    assert_eq!(reason(failure.cause.as_deref()), Some("UnexpectedExit"));
    assert!(
        failure
            .context
            .as_deref()
            .is_some_and(|context| context.starts_with("Recovery=BudgetExhausted;")),
        "{failure:?}"
    );
    // Every worker's own hooks were still reconciled.
    assert!(world.table.is_empty());
}

#[test]
fn held_input_or_a_locked_console_holds_the_rearm_until_a_stop_latches() {
    let world = World::new([Launch::Runs(crash())]);
    {
        let mut world = world.borrow_mut();
        world.released = false;
    }
    stop_after(&world, 30_000);
    assert_eq!(run(&world, false), RECOVERY);
    let world = world.borrow();
    assert_eq!(world.launch_times().len(), 1);
    assert!(world.published.contains(&(State::WaitingForRelease, None)));
    assert!(world.journal().unwrap().latched);
    let (state, failure) = world.terminal().unwrap();
    assert_eq!(*state, State::RecoveryRequired);
    assert!(
        failure
            .as_ref()
            .and_then(|failure| failure.context.as_deref())
            .is_some_and(|context| context.starts_with("Recovery=Stopped;"))
    );
}

#[test]
fn a_stop_after_an_uncertain_exit_closes_once_input_is_released() {
    let crash_on_stop = Script {
        stop_agent: true,
        ..crash()
    };
    let world = World::new([Launch::Runs(crash_on_stop)]);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    assert!(world.records().is_empty(), "{:?}", world.records());
    assert!(world.table.is_empty());
}

#[test]
fn failed_launches_share_the_budget_and_backoff() {
    // One round tries three launches a second apart, then backs off.
    let world = World::new([
        Launch::Fails,
        Launch::Fails,
        Launch::Fails,
        Launch::Runs(stopping()),
    ]);
    stop_after(&world, 60_000);
    assert_eq!(run(&world, false), 0);
    {
        let world = world.borrow();
        let failed: Vec<i64> = world
            .events
            .iter()
            .filter_map(|event| event.strip_prefix("launch-failed "))
            .map(|at| at.parse().unwrap())
            .collect();
        assert_eq!(failed.len(), 3);
        assert!(failed[1] - failed[0] >= 1_000 && failed[2] - failed[1] >= 1_000);
        assert!(world.launch_times()[0] - failed[2] >= 1_000);
    }

    // Six rounds of failures exhaust it: the run fails and stays latched.
    let world = World::new((0..18).map(|_| Launch::Fails));
    assert_eq!(run(&world, false), 1);
    let world = world.borrow();
    assert!(world.launches.is_empty());
    assert!(world.journal().unwrap().latched);
    let (state, failure) = world.terminal().unwrap();
    let failure = failure.as_ref().unwrap();
    assert_eq!(*state, State::Failed);
    assert_eq!(
        (
            failure.reason.as_ref(),
            failure.stage.as_ref(),
            failure.native_error_code
        ),
        ("UnexpectedFailure", "WorkerLaunch", Some(NO_RESOURCES))
    );
}

#[test]
fn clean_pauses_rearm_at_once_without_spending_the_budget() {
    let pause = || {
        Launch::Runs(Script {
            status: Some((
                State::Paused,
                Failure::new(WORKER, "Run", "InputLoop", "InputDesktopUnavailable", false),
            )),
            ..Script::new(End::Exit(8))
        })
    };
    let world = World::new((0..8).map(|_| pause()).chain([Launch::Runs(stopping())]));
    stop_after(&world, 10_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    assert_eq!(world.launch_times().len(), 9);
    assert!(
        !world
            .events
            .iter()
            .any(|event| event == "journal latched=true")
    );
    assert!(world.records().is_empty());
}

#[test]
fn changed_hook_ownership_refuses_cleanup() {
    let foreign_owner = Script {
        hooks: vec![A],
        unevidenced: vec![D],
        ..crash()
    };
    let world = World::new([Launch::Runs(foreign_owner)]);
    assert_eq!(run(&world, false), 1);
    let world = world.borrow();
    assert!(!world.events.iter().any(|event| event == "clear"));
    assert_eq!(world.owned(), [A, D]);
    assert!(world.journal().unwrap().latched);
    let (state, failure) = world.terminal().unwrap();
    let failure = failure.as_ref().unwrap();
    assert_eq!(*state, State::Failed);
    assert_eq!(
        (failure.reason.as_ref(), failure.may_have_submitted),
        ("HookOwnershipChanged", true)
    );
    assert_eq!(reason(failure.cause.as_deref()), Some("UnexpectedExit"));
}

#[test]
fn a_failed_clear_fails_the_run_with_its_journal_latched() {
    let world = World::new([Launch::Runs(crash())]);
    world.borrow_mut().clear_fails = true;
    assert_eq!(run(&world, false), 1);
    let world = world.borrow();
    assert!(world.journal().unwrap().latched);
    let (state, failure) = world.terminal().unwrap();
    let failure = failure.as_ref().unwrap();
    assert_eq!(*state, State::Failed);
    assert_eq!(
        (
            failure.reason.as_ref(),
            failure.stage.as_ref(),
            failure.may_have_submitted
        ),
        ("UnexpectedFailure", "Reconciliation", true)
    );
    assert_eq!(failure.native_error_code, Some(31));
}

#[test]
fn a_journal_that_cannot_be_written_stops_before_any_worker() {
    let world = World::new([]);
    world
        .borrow_mut()
        .store
        .unwritable
        .insert(JOURNAL.to_owned());
    assert_eq!(run(&world, false), 1);
    let world = world.borrow();
    assert_eq!(world.launched, 0);
    let (state, failure) = world.terminal().unwrap();
    let failure = failure.as_ref().unwrap();
    assert_eq!(*state, State::Failed);
    assert_eq!(
        (failure.reason.as_ref(), failure.stage.as_ref()),
        ("UnexpectedFailure", "OwnershipJournal")
    );
}

#[test]
fn a_latch_that_cannot_be_written_leaves_refusal_evidence() {
    let undying = Script {
        restores: false,
        ..Script::new(End::Hang {
            on_stop: None,
            on_kill: None,
        })
    };
    let world = World::new([Launch::Runs(undying)]);
    world.borrow_mut().journal_rewrite_fails = true;
    assert_eq!(supervise(&world, false), 1);
    let world = world.borrow();
    assert!(!world.journal().unwrap().latched);
    let evidence = world.store.text(&evidence::name(SUPERVISOR)).unwrap();
    assert!(evidence.starts_with(r#"{"ProcessId":0,"#), "{evidence}");
    // A later start cannot take this owner for a terminated one.
    let previous = world.journal().unwrap();
    let mut store = Memory {
        files: world.store.files.clone(),
        ..Memory::default()
    };
    assert_eq!(
        journal::terminated_owner(&mut store, &previous, BOOT, 10, |_, _| false),
        None
    );
}

/// A journal another supervisor left this boot.
fn previous_owner(world: &Shared, latched: bool, evidenced: &[u16], set: &[u16]) {
    let mut world = world.borrow_mut();
    let journal = OwnershipJournal {
        boot_identity: BOOT.to_owned(),
        baseline_hooks: Vec::new(),
        features: Features::SNAP_TAP,
        supervisor_process_id: Some(50),
        created_at: Some(STARTED.plus(-10_000_000)),
        latched,
    };
    world
        .store
        .files
        .insert(JOURNAL.to_owned(), journal::encode(&journal));
    let records: Vec<HookRecord> = evidenced
        .iter()
        .map(|&scan| hook(scan, Purpose::SnapTap))
        .collect();
    world.store.files.insert(
        evidence::name(50),
        evidence::encode(77, STARTED.plus(-5_000_000), &records),
    );
    world.set_hooks(set);
}

#[test]
fn a_supervisor_terminated_mid_cleanup_is_finished_by_the_next_one() {
    let world = World::new([Launch::Runs(stopping())]);
    previous_owner(&world, false, &[A], &[A]);
    stop_after(&world, 10_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    let clear = world.position("clear").unwrap();
    let removed = world
        .position(&format!("delete {}", evidence::name(50)))
        .unwrap();
    let launch = world
        .events
        .iter()
        .position(|event| event.starts_with("launch "))
        .unwrap();
    assert!(clear < removed && removed < launch, "{:?}", world.events);
    // The previous owner had this purpose: its own guardian serves both.
    assert_eq!(world.guardians, 1);
    assert!(world.table.is_empty());
    assert!(world.records().is_empty(), "{:?}", world.records());
}

#[test]
fn a_terminated_owner_needs_its_own_evidence_and_released_input() {
    // A hook its evidence does not name: ownership changed.
    let world = World::new([]);
    previous_owner(&world, false, &[A], &[A, D]);
    assert_eq!(run(&world, false), RECOVERY);
    {
        let world = world.borrow();
        assert!(!world.events.iter().any(|event| event == "clear"));
        assert_eq!(world.owned(), [A, D]);
        let (_, failure) = world.terminal().unwrap();
        assert!(
            failure
                .as_ref()
                .and_then(|failure| failure.context.as_deref())
                .is_some_and(|context| context
                    .ends_with("OwnedHooks=True; InputReleased=False; TerminatedOwner=False")),
            "{failure:?}"
        );
    }

    // A latched journal is never a terminated owner's.
    let world = World::new([]);
    previous_owner(&world, true, &[A], &[A]);
    assert_eq!(run(&world, false), RECOVERY);
    assert_eq!(world.borrow().owned(), [A]);

    // A live owner is not terminated.
    let world = World::new([]);
    previous_owner(&world, false, &[A], &[A]);
    world.borrow_mut().live.push(50);
    assert_eq!(run(&world, false), RECOVERY);
    assert_eq!(world.borrow().owned(), [A]);

    // Reconciled, but a key is still down after the release wait.
    let world = World::new([]);
    previous_owner(&world, false, &[A], &[A]);
    world.borrow_mut().released = false;
    assert_eq!(run(&world, false), RECOVERY);
    let world = world.borrow();
    assert!(world.table.is_empty());
    let (_, failure) = world.terminal().unwrap();
    assert!(
        failure
            .as_ref()
            .and_then(|failure| failure.context.as_deref())
            .is_some_and(|context| context.ends_with("InputReleased=False; TerminatedOwner=True")),
        "{failure:?}"
    );
}

#[test]
fn only_an_explicit_retry_releases_a_latched_same_boot_journal() {
    let world = World::new([]);
    previous_owner(&world, true, &[], &[]);
    assert_eq!(run(&world, false), RECOVERY);
    {
        let world = world.borrow();
        assert_eq!(world.launched, 0);
        let (state, failure) = world.terminal().unwrap();
        assert_eq!(*state, State::RecoveryRequired);
        assert_eq!(
            failure
                .as_ref()
                .and_then(|failure| failure.context.as_deref()),
            Some(
                "RetryRequested=False; SameBoot=True; OwnedHooks=False; InputReleased=False; TerminatedOwner=False"
            )
        );
    }

    let world = World::new([Launch::Runs(stopping())]);
    previous_owner(&world, true, &[], &[]);
    stop_after(&world, 10_000);
    assert_eq!(run(&world, true), 0);
    let world = world.borrow();
    assert_eq!(world.launched, 1);
    assert!(world.records().is_empty(), "{:?}", world.records());

    // A retry never clears an OpenBlade hook it cannot attribute.
    let world = World::new([]);
    previous_owner(&world, true, &[A], &[A]);
    assert_eq!(run(&world, true), RECOVERY);
    assert_eq!(world.borrow().owned(), [A]);
}

#[test]
fn an_earlier_boot_journal_is_discarded_and_foreign_hooks_refuse_a_start() {
    let world = World::new([]);
    world
        .borrow_mut()
        .table
        .push((None, foreign().as_slice().try_into().unwrap()));
    assert_eq!(run(&world, false), 3);
    let world = world.borrow();
    let (state, failure) = world.terminal().unwrap();
    assert_eq!(*state, State::Unavailable);
    assert_eq!(reason(failure.as_ref()), Some("ExistingHooks"));
    assert!(world.records().is_empty());
}

#[test]
fn admission_failures_publish_their_state_without_touching_anything() {
    for (failure, code, state) in [
        (
            AdmissionFailure::UnsupportedModel,
            6,
            State::UnsupportedModel,
        ),
        (
            AdmissionFailure::ManualDriverSetupRequired,
            7,
            State::ManualDriverSetupRequired,
        ),
        (AdmissionFailure::CompetingController, 3, State::Unavailable),
    ] {
        let world = World::new([]);
        world.borrow_mut().admission = Err(failure);
        assert_eq!(run(&world, false), code);
        let world = world.borrow();
        assert_eq!(world.terminal().unwrap().0, state);
        assert!(world.records().is_empty());
        assert!(world.events.is_empty());
    }
}

fn context(world: &World) -> String {
    world
        .terminal()
        .and_then(|(_, failure)| failure.as_ref())
        .and_then(|failure| failure.context.clone())
        .unwrap_or_default()
}

#[test]
fn an_inactive_console_holds_the_rearm_even_with_input_released() {
    let world = World::new([Launch::Runs(crash())]);
    world.borrow_mut().console = false;
    stop_after(&world, 30_000);
    // Input was released, so the stop closes the journal; no worker started
    // in the meantime.
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    assert_eq!(world.launch_times().len(), 1);
    assert!(world.published.contains(&(State::WaitingForRelease, None)));
    assert!(world.records().is_empty(), "{:?}", world.records());
}

#[test]
fn evidence_that_can_be_neither_rewritten_nor_deleted_submits_no_clear() {
    let world = World::new([Launch::Runs(crash())]);
    world.borrow_mut().evidence_stuck_after_launch = true;
    assert_eq!(run(&world, false), 1);
    let world = world.borrow();
    assert!(
        !world.events.iter().any(|event| event == "clear"),
        "{:?}",
        world.events
    );
    assert_eq!(world.owned(), [A, D]);
    assert!(world.journal().unwrap().latched);
    let (state, failure) = world.terminal().unwrap();
    let failure = failure.as_ref().unwrap();
    assert_eq!(*state, State::Failed);
    assert_eq!(
        (failure.reason.as_ref(), failure.stage.as_ref()),
        ("UnexpectedFailure", "Reconciliation")
    );
}

#[test]
fn a_terminated_owners_failed_cleanup_latches_its_journal() {
    // Each clear is accepted but leaves its record: unconfirmed.
    let world = World::new([]);
    previous_owner(&world, false, &[A], &[A]);
    world.borrow_mut().clear_ignored = true;
    assert_eq!(run(&world, false), 1);
    {
        let world = world.borrow();
        assert!(world.journal().unwrap().latched);
        let (state, failure) = world.terminal().unwrap();
        let failure = failure.as_ref().unwrap();
        assert_eq!(*state, State::Failed);
        assert_eq!(
            (
                failure.operation.as_ref(),
                failure.reason.as_ref(),
                failure.may_have_submitted
            ),
            ("ReconcileTerminatedOwner", "HookCleanupUnconfirmed", true)
        );
    }

    // A clear whose submission is ambiguous.
    let world = World::new([]);
    previous_owner(&world, false, &[A], &[A]);
    world.borrow_mut().clear_fails = true;
    assert_eq!(run(&world, false), 1);
    let world = world.borrow();
    assert!(world.journal().unwrap().latched);
    let (state, failure) = world.terminal().unwrap();
    let failure = failure.as_ref().unwrap();
    assert_eq!(*state, State::Failed);
    assert_eq!(
        (
            failure.reason.as_ref(),
            failure.stage.as_ref(),
            failure.may_have_submitted
        ),
        ("UnexpectedFailure", "TerminatedOwnerReconciliation", true)
    );
}

#[test]
fn a_latch_that_cannot_be_cleared_refuses_the_rearm() {
    let world = World::new([Launch::Runs(crash())]);
    world.borrow_mut().journal_unlatch_fails = true;
    assert_eq!(run(&world, false), RECOVERY);
    let world = world.borrow();
    assert_eq!(world.launch_times().len(), 1);
    assert!(world.journal().unwrap().latched);
    assert!(
        context(&world).starts_with("Recovery=JournalUnavailable;"),
        "{}",
        context(&world)
    );
}

/// From the first worker's exit to the second worker's launch.
fn rearm_gap(world: &Shared) -> i64 {
    let world = world.borrow();
    world.launch_times()[1] - world.exits[0]
}

#[test]
fn a_reported_possible_submission_alone_waits_five_quiet_seconds() {
    // The supervisor observes only an UnexpectedExit; the worker's last,
    // non-terminal status reports the possible submission.
    let reported = Script {
        restores: false,
        status: Some((
            State::Active,
            Failure::new(WORKER, "Run", "InputLoop", "SendTimedOut", true),
        )),
        ..Script::new(End::Exit(CRASH))
    };
    let world = World::new([Launch::Runs(reported), Launch::Runs(stopping())]);
    stop_after(&world, 60_000);
    assert_eq!(run(&world, false), 0);
    assert!(rearm_gap(&world) >= 5_000, "{}", rearm_gap(&world));
}

#[test]
fn an_observed_possible_submission_alone_waits_five_quiet_seconds() {
    // An input-loop stall with no worker status.
    let stalled = Script {
        restores: false,
        ..Script::new(End::Hang {
            on_stop: Some(1),
            on_kill: None,
        })
    };
    let world = World::new([Launch::Runs(stalled), Launch::Runs(stopping())]);
    stop_after(&world, 60_000);
    assert_eq!(run(&world, false), 0);
    assert!(rearm_gap(&world) >= 5_000, "{}", rearm_gap(&world));
    // Without a possible submission the ordinary backoff applies.
    let world = World::new([Launch::Runs(crash()), Launch::Runs(stopping())]);
    stop_after(&world, 60_000);
    assert_eq!(run(&world, false), 0);
    assert!(
        (1_000..5_000).contains(&rearm_gap(&world)),
        "{}",
        rearm_gap(&world)
    );
}

#[test]
fn a_retry_waits_five_seconds_for_released_input() {
    let world = World::new([]);
    previous_owner(&world, true, &[], &[]);
    world.borrow_mut().released = false;
    assert_eq!(run(&world, true), RECOVERY);
    let world = world.borrow();
    assert!((5_000..5_100).contains(&world.now_ms), "{}", world.now_ms);
    assert!(context(&world).contains("InputReleased=False"));
}

#[test]
fn unreadable_or_stale_worker_evidence_fails_without_a_clear() {
    for script in [
        Script {
            unreadable_evidence: true,
            ..crash()
        },
        // Dated before its worker started: an earlier worker's record.
        Script {
            evidence_offset_ms: -1,
            ..crash()
        },
    ] {
        let world = World::new([Launch::Runs(script)]);
        assert_eq!(run(&world, false), 1);
        let world = world.borrow();
        assert!(!world.events.iter().any(|event| event == "clear"));
        assert_eq!(world.owned(), [A, D]);
        assert!(world.journal().unwrap().latched);
        let (_, failure) = world.terminal().unwrap();
        let failure = failure.as_ref().unwrap();
        assert_eq!(
            (failure.reason.as_ref(), failure.stage.as_ref()),
            ("UnexpectedFailure", "Reconciliation")
        );
    }
}

fn paused() -> Option<(State, Failure)> {
    Some((
        State::Paused,
        Failure::new(WORKER, "Run", "InputLoop", "InputDesktopUnavailable", false),
    ))
}

#[test]
fn a_clean_pause_after_a_stall_is_uncertain() {
    // The worker stalls, and exits with the clean-pause code and status
    // only when asked to stop.
    let stalled = Script {
        status: paused(),
        ..Script::new(End::Hang {
            on_stop: Some(8),
            on_kill: None,
        })
    };
    let world = World::new([Launch::Runs(stalled), Launch::Runs(stopping())]);
    stop_after(&world, 60_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    assert!(
        world
            .events
            .iter()
            .any(|event| event == "journal latched=true")
    );
    assert!(world.launch_times()[1] - world.exits[0] >= 5_000);
}

#[test]
fn a_clean_pause_during_a_stop_closes() {
    let pausing = Script {
        status: paused(),
        stop_agent: true,
        ..Script::new(End::Exit(8))
    };
    let world = World::new([Launch::Runs(pausing)]);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    assert_eq!(world.launch_times().len(), 1);
    assert!(world.records().is_empty(), "{:?}", world.records());
}

#[test]
fn stale_own_evidence_is_deleted_before_the_journal_is_created() {
    let world = World::new([Launch::Runs(stopping())]);
    world.borrow_mut().store.files.insert(
        evidence::name(SUPERVISOR),
        evidence::encode(4, STARTED, &[]),
    );
    stop_after(&world, 3_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    let deleted = world
        .position(&format!("delete {}", evidence::name(SUPERVISOR)))
        .unwrap();
    let created = world.position(&format!("create {JOURNAL}")).unwrap();
    assert!(deleted < created, "{:?}", world.events);
}

#[test]
fn a_terminated_owner_of_another_purpose_is_cleaned_through_its_own_guardian() {
    const F1: u16 = 0x3B;
    let world = World::new([Launch::Runs(stopping())]);
    {
        let mut world = world.borrow_mut();
        let journal = OwnershipJournal {
            boot_identity: BOOT.to_owned(),
            baseline_hooks: Vec::new(),
            features: Features::FUNCTION_ROW,
            supervisor_process_id: Some(50),
            created_at: Some(STARTED.plus(-10_000_000)),
            latched: false,
        };
        world.store.files.insert(
            driver_journal::FUNCTION_ROW.to_owned(),
            journal::encode(&journal),
        );
        let record = hook(F1, Purpose::FunctionRow);
        world.store.files.insert(
            evidence::name(50),
            evidence::encode(77, STARTED.plus(-5_000_000), &[record]),
        );
        world.table.push((Some(F1), record));
    }
    stop_after(&world, 10_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    // The SnapTap guardian would refuse an F1 clear.
    assert_eq!(world.guardians, 2);
    assert!(world.table.is_empty());
    assert!(world.records().is_empty(), "{:?}", world.records());
}

/// A worker that ignores its stop and exits this long after its kill.
fn killed_after(milliseconds: i64) -> Script {
    Script {
        restores: false,
        exits_after_kill_ms: milliseconds,
        ..Script::new(End::Hang {
            on_stop: None,
            on_kill: Some(1),
        })
    }
}

#[test]
fn a_killed_worker_that_stalled_gets_longer_to_prove_its_exit() {
    // It was still finishing an ownership record: the late exit is proof,
    // so its hooks are cleaned up and the next worker starts.
    let world = World::new([Launch::Runs(killed_after(7_000)), Launch::Runs(stopping())]);
    stop_after(&world, 120_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    assert_eq!(world.count("kill 1001"), 1, "{:?}", world.events);
    let exit = world.position("exit 1001 1").unwrap();
    assert!(exit < world.position("clear").unwrap());
    assert_eq!(world.launched, 2);
    assert!(world.table.is_empty());
}

#[test]
fn a_requested_stop_never_waits_longer_for_a_killed_worker() {
    let world = World::new([Launch::Runs(killed_after(4_000))]);
    stop_after(&world, 100);
    assert_eq!(supervise(&world, false), 1);
    let world = world.borrow();
    assert_eq!(world.count("kill 1001"), 1, "{:?}", world.events);
    // The stop wait and the kill wait, and nothing after them.
    assert!(
        world.now_ms <= 100 + 6_000 + 1_500 + 100,
        "{}",
        world.now_ms
    );
    assert_eq!(world.count("clear"), 0);
    assert!(world.journal().unwrap().latched);
    let (_, failure) = world.terminal().unwrap();
    assert_eq!(reason(failure.as_ref()), Some("WorkerDidNotExit"));
}

#[test]
fn a_launch_waits_for_the_display_outside_the_watchdog_and_the_budget() {
    // Off, or not reported yet: neither is on.
    for dark in [Some(false), None] {
        let world = World::new((0..6).map(|_| Launch::Runs(crash())));
        world.borrow_mut().display = vec![(0, dark), (120_000, Some(true))];
        assert_eq!(run(&world, false), RECOVERY);
        let world = world.borrow();
        let launches = world.launch_times();
        assert!((120_000..120_500).contains(&launches[0]), "{launches:?}");
        assert_eq!(world.published[0], (State::Paused, None));
        let paused = world
            .published
            .iter()
            .filter(|(state, _)| *state == State::Paused)
            .count();
        assert_eq!(paused, 1, "once for the whole wait");
        // All five rearms are left after the wait.
        assert_eq!(launches.len(), 6);
    }
}

#[test]
fn a_stop_while_the_display_is_off_ends_cleanly_without_a_worker() {
    let world = World::new([]);
    world.borrow_mut().display = vec![(0, Some(false))];
    stop_after(&world, 5_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    assert_eq!(world.launched, 0);
    assert!(world.now_ms <= 5_250, "{}", world.now_ms);
    assert!(world.position(&format!("create {JOURNAL}")).is_some());
    assert!(world.records().is_empty(), "{:?}", world.records());
    assert_eq!(world.published, [(State::Paused, None)]);
}

#[test]
fn a_display_that_turns_off_during_the_launch_backoff_holds_the_next_attempt() {
    let world = World::new([Launch::Fails, Launch::Runs(stopping())]);
    world.borrow_mut().display = vec![(0, Some(true)), (500, Some(false)), (30_000, Some(true))];
    stop_after(&world, 40_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    let launches = world.launch_times();
    assert!((30_000..30_500).contains(&launches[0]), "{launches:?}");
    assert_eq!(world.published, [(State::Paused, None)]);
}

#[test]
fn a_rearm_waits_for_the_display_before_it_spends_a_launch() {
    // Off, or no longer reported: neither is on.
    for dark in [Some(false), None] {
        let world = World::new([Launch::Runs(crash()), Launch::Runs(stopping())]);
        world.borrow_mut().display = vec![(0, Some(true)), (10, dark), (60_000, Some(true))];
        stop_after(&world, 90_000);
        assert_eq!(run(&world, false), 0);
        let world = world.borrow();
        let launches = world.launch_times();
        assert!((60_000..60_500).contains(&launches[1]), "{launches:?}");
        // The recovery wait held it, with the journal still latched: the
        // launch found the display on and published no Paused.
        assert_eq!(
            world.published,
            [(State::Starting, None), (State::WaitingForRelease, None)],
            "{dark:?}"
        );
    }
}

#[test]
fn a_display_that_turns_off_never_ends_a_working_subscription() {
    let world = World::new([Launch::Runs(stopping())]);
    world.borrow_mut().display = vec![(0, Some(true)), (1_000, Some(false))];
    stop_after(&world, 60_000);
    assert_eq!(run(&world, false), 0);
    let world = world.borrow();
    assert_eq!(world.launched, 1);
    assert!(world.exits[0] >= 60_000, "{:?}", world.exits);
    assert!(world.published.is_empty(), "{:?}", world.published);
}

#[test]
fn evidence_from_before_the_display_wait_ended_is_not_the_workers() {
    // The worker starts when it is launched, not when the wait began.
    let stale = Script {
        evidence_offset_ms: -1_000,
        ..crash()
    };
    let world = World::new([Launch::Runs(stale)]);
    world.borrow_mut().display = vec![(0, Some(false)), (5_000, Some(true))];
    assert_eq!(run(&world, false), 1);
    let world = world.borrow();
    assert_eq!(world.count("clear"), 0);
    assert_eq!(world.owned(), [A, D]);
    assert!(world.journal().unwrap().latched);
}

#[test]
fn a_refused_display_registration_owns_no_journal_and_starts_no_worker() {
    let world = World::new([]);
    world.borrow_mut().display_error = Some(5);
    assert_eq!(run(&world, false), 1);
    let world = world.borrow();
    assert_eq!(world.launched, 0);
    assert!(world.events.is_empty(), "{:?}", world.events);
    let (state, failure) = world.terminal().unwrap();
    let failure = failure.as_ref().unwrap();
    assert_eq!(*state, State::Failed);
    assert_eq!(
        (
            failure.reason.as_ref(),
            failure.stage.as_ref(),
            failure.native_error_code
        ),
        ("UnexpectedFailure", "SessionDisplay", Some(5))
    );
}
