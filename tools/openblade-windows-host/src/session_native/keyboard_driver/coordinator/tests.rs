//! Replays `snap-tap-driver-coordinator-vectors.txt`, recorded by
//! `SnapTapDriverCoordinatorNativeVectorTests` from the managed
//! `SnapTapProcessCoordinator` as Program wires it for the Razer driver: the
//! union, its Off generation, the terminal status match, the helper's
//! arguments, and whole scripted runs, whose published statuses, launches,
//! stop requests, ownership changes and transfer flags must match managed's
//! in order.
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    fmt::Write as _,
    rc::Rc,
    time::Duration,
};

use super::*;
use crate::session_native::{
    keyboard_driver::{arguments, preference::select},
    ui_preferences::KeyboardBackend,
};

const VECTORS: &str =
    include_str!("../../../../tests/data/snap-tap-driver-coordinator-vectors.txt");
const CHILD: u32 = 123;
const SELF: u32 = 4242;

fn rows(kind: &str) -> impl Iterator<Item = Vec<&'static str>> + '_ {
    VECTORS
        .lines()
        .filter(move |line| line.split(' ').next() == Some(kind))
        .map(|line| line.split(' ').skip(1).collect())
}

fn backend(code: &str) -> Option<KeyboardBackend> {
    match code {
        "W" => Some(KeyboardBackend::WindowsHook),
        "R" => Some(KeyboardBackend::RazerDriver),
        "U" => None,
        _ => panic!("backend {code}"),
    }
}

fn selection(enabled: &str, snap: &str, row: &str) -> Selection {
    Selection {
        snap_tap_enabled: enabled == "1",
        snap_tap_backend: backend(snap),
        function_row_backend: backend(row),
    }
}

fn bit(value: bool) -> char {
    if value { '1' } else { '0' }
}

#[test]
fn the_union_selects_as_managed() {
    let mut count = 0;
    for row in rows("select") {
        let expected: i32 = row[3].parse().unwrap();
        assert_eq!(
            select(row[0] == "1", backend(row[1]), backend(row[2])),
            Features(expected),
            "{row:?}"
        );
        assert_eq!(
            selection(row[0], row[1], row[2]).features(),
            Features(expected)
        );
        count += 1;
    }
    assert_eq!(count, 18);
}

/// A selection whose union is `features`.
fn of(features: i32) -> Selection {
    Selection {
        snap_tap_enabled: features & 1 != 0,
        snap_tap_backend: Some(KeyboardBackend::RazerDriver),
        function_row_backend: Some(if features & 2 != 0 {
            KeyboardBackend::RazerDriver
        } else {
            KeyboardBackend::WindowsHook
        }),
    }
}

#[test]
fn every_union_change_is_one_off_generation() {
    let mut count = 0;
    for row in rows("generation") {
        let (from, to): (i32, i32) = (row[0].parse().unwrap(), row[1].parse().unwrap());
        let mut coordinator = Coordinator::new(
            Script::helpers(&Shared::default()),
            Script::surroundings(&Shared::default()),
            SELF,
            Duration::ZERO,
            of(from),
        );
        let before = coordinator.off_generation;
        coordinator.observe(of(to));
        let off = coordinator.off_generation - before;
        // Managed raises false for any change, then true when the new union
        // is not empty; the coordinator counts every false as a generation.
        let events = match (off, coordinator.requested != Features(0)) {
            (0, _) => "-",
            (1, true) => "F,T",
            (1, false) => "F",
            _ => panic!("{row:?}"),
        };
        assert_eq!(events, row[2], "{row:?}");
        assert_eq!(
            bit(coordinator.requested != Features(0)).to_string(),
            row[3]
        );
        count += 1;
    }
    assert_eq!(count, 16);
}

fn failure(reason: &'static str, submitted: bool) -> Failure {
    Failure::new("SnapTapSupervisor", "Run", "Stage", reason, submitted)
}

#[test]
fn a_terminal_status_matches_only_its_own_helper_since_its_launch() {
    let started = Ticks(1_000_000);
    let mut count = 0;
    for row in rows("match") {
        let matched = if row[0] == "-" {
            matching_terminal_status(None, CHILD, started)
        } else {
            let status = Status {
                state: State::number(row[0].parse().unwrap()).unwrap(),
                updated_at: started.plus(row[2].parse().unwrap()),
                process_id: if row[1] == "1" { CHILD } else { CHILD + 1 },
                failure: (row[3] == "1").then(|| failure("R", false)),
                driver: None,
            };
            matching_terminal_status(Some(status), CHILD, started)
        };
        assert_eq!(bit(matched.is_some()).to_string(), row[4], "{row:?}");
        count += 1;
    }
    assert_eq!(count, 1 + 13 * 2 * 3 * 2);
}

#[test]
fn the_helper_arguments_parse_as_managed() {
    let mut count = 0;
    for row in rows("args") {
        let arguments: Vec<OsString> = row[0].split('^').map(OsString::from).collect();
        let outcome = arguments::parse(&arguments).map_or_else(
            || "-".to_owned(),
            |parsed| {
                format!(
                    "{}:{}:{}:{}:{}",
                    match parsed.mode {
                        arguments::Mode::Input => "input",
                        arguments::Mode::Worker => "worker",
                    },
                    parsed.parent,
                    match parsed.backend {
                        arguments::Backend::WindowsHook => "windows-hook",
                        arguments::Backend::RazerDriver => "razer-driver",
                    },
                    parsed.features.0,
                    bit(parsed.retry),
                )
            },
        );
        assert_eq!(outcome, row[1], "{}", row[0]);
        count += 1;
    }
    assert_eq!(count, 31);
}

#[test]
fn launch_arguments_round_trip_through_the_parser() {
    for features in [Features::SNAP_TAP, Features::FUNCTION_ROW, Features::BOTH] {
        for retry in [false, true] {
            let helper: Vec<OsString> = arguments::helper(77, features, retry)
                .unwrap()
                .into_iter()
                .map(OsString::from)
                .collect();
            let parsed = arguments::parse(&helper).unwrap();
            assert_eq!(
                (
                    parsed.mode,
                    parsed.parent,
                    parsed.backend,
                    parsed.features,
                    parsed.retry
                ),
                (
                    arguments::Mode::Input,
                    77,
                    arguments::Backend::RazerDriver,
                    features,
                    retry
                )
            );
        }
        let worker: Vec<OsString> = arguments::worker(78, features)
            .unwrap()
            .into_iter()
            .map(OsString::from)
            .collect();
        let parsed = arguments::parse(&worker).unwrap();
        assert_eq!(
            (parsed.mode, parsed.parent, parsed.features),
            (arguments::Mode::Worker, 78, features)
        );
    }
    assert!(arguments::helper(77, Features(0), false).is_none());
    assert!(arguments::worker(77, Features(4)).is_none());
}

/// The scripted world one trace runs in.
#[derive(Default)]
struct World {
    events: String,
    clock: i64,
    row_gate: bool,
    snap_gate: bool,
    start_fails: bool,
    publish_fails: bool,
    stop_code: i32,
    stop_terminal: String,
    stop_hangs: bool,
    file: Option<Status>,
    /// The running helper's exit, shared with its handle.
    current: Option<Rc<Cell<Option<i32>>>>,
    /// The Agent is stopping.
    retiring: bool,
    /// Exit waits so far.
    waits: usize,
    /// The running helper exits cleanly, with no status, at this exit wait.
    exit_at_wait: Option<usize>,
    /// The coordinator's flags, which each announced change must already
    /// show.
    owner: Option<Arc<InputOwner>>,
}

type Shared = Rc<RefCell<World>>;

struct Script;

impl Script {
    fn helpers(world: &Shared) -> SimHelpers {
        SimHelpers(Rc::clone(world))
    }

    fn surroundings(world: &Shared) -> SimSurroundings {
        SimSurroundings(Rc::clone(world))
    }
}

struct SimHelpers(Shared);

struct SimRunning {
    world: Shared,
    exit: Rc<Cell<Option<i32>>>,
}

fn terminal_state(code: i32) -> State {
    match code {
        3 => State::Unavailable,
        4 => State::RecoveryRequired,
        5 => State::DriverMissing,
        6 => State::UnsupportedModel,
        7 => State::ManualDriverSetupRequired,
        _ => State::Failed,
    }
}

/// Managed's scripted `Child.ExitWith`: the helper's last status, then its
/// exit.
fn exit_with(world: &mut World, code: i32, terminal: &str) {
    let Some(exit) = world.current.clone() else {
        return;
    };
    if exit.get().is_some() {
        return;
    }
    world.clock += 1;
    world.file = (terminal != "-").then(|| Status {
        state: terminal_state(code),
        updated_at: if terminal == "s" {
            Ticks(0)
        } else {
            Ticks(world.clock)
        },
        process_id: if terminal == "p" { CHILD + 1 } else { CHILD },
        failure: Some(failure(
            Box::leak(format!("Exit{code}").into_boxed_str()),
            terminal == "y",
        )),
        driver: Some(Driver::default()),
    });
    exit.set(Some(code));
}

impl Helpers for SimHelpers {
    type Running = SimRunning;

    fn start(&mut self, features: Features, retry: bool) -> std::io::Result<SimRunning> {
        let mut world = self.0.borrow_mut();
        let _ = write!(world.events, "L{}/{},", features.0, bit(retry));
        if world.start_fails {
            world.start_fails = false;
            return Err(std::io::Error::other("scripted start failure"));
        }
        let exit = Rc::new(Cell::new(None));
        world.current = Some(Rc::clone(&exit));
        Ok(SimRunning {
            world: Rc::clone(&self.0),
            exit,
        })
    }
}

impl Running for SimRunning {
    fn id(&self) -> u32 {
        CHILD
    }

    fn request_stop(&mut self) {
        let mut world = self.world.borrow_mut();
        world.events.push_str("S,");
        if !world.stop_hangs && Rc::ptr_eq(world.current.as_ref().unwrap(), &self.exit) {
            let (code, terminal) = (world.stop_code, world.stop_terminal.clone());
            exit_with(&mut world, code, &terminal);
        }
    }

    fn wait(&mut self, _timeout: Duration) -> Option<i32> {
        let mut world = self.world.borrow_mut();
        world.waits += 1;
        if world.exit_at_wait == Some(world.waits) {
            exit_with(&mut world, 0, "-");
        }
        self.exit.get()
    }
}

struct SimSurroundings(Shared);

fn describe(failure: Option<&Failure>) -> String {
    failure.map_or_else(
        || "-".to_owned(),
        |failure| {
            format!(
                "{}.{}.{}.{}.{}.{}",
                failure.component,
                failure.operation,
                failure.stage,
                failure.reason,
                bit(failure.may_have_submitted),
                failure
                    .process_exit_code
                    .map_or_else(|| "~".to_owned(), |code| code.to_string())
            )
        },
    )
}

impl Surroundings for SimSurroundings {
    fn now(&self) -> Ticks {
        let mut world = self.0.borrow_mut();
        world.clock += 1;
        Ticks(world.clock)
    }

    fn publish(&mut self, status: &Status, features: Features) -> bool {
        let mut world = self.0.borrow_mut();
        if world.publish_fails {
            return false;
        }
        // Every coordinator status carries the RazerDriver backend.
        assert!(status.driver.is_some());
        let process = if status.process_id == SELF {
            "self".to_owned()
        } else {
            status.process_id.to_string()
        };
        let _ = write!(
            world.events,
            "P{}/{process}/{}/{},",
            status.state as i32,
            features.0,
            describe(status.failure.as_ref())
        );
        true
    }

    fn read_status(&mut self) -> Option<Status> {
        self.0.borrow().file.clone()
    }

    fn can_start(&mut self, features: Features) -> bool {
        let world = self.0.borrow();
        (!features.intersects(Features::FUNCTION_ROW) || world.row_gate)
            && (!features.intersects(Features::SNAP_TAP) || world.snap_gate)
    }

    fn ownership_changed(&mut self, cleanup_confirmed: bool) {
        let mut world = self.0.borrow_mut();
        if let Some(owner) = &world.owner {
            // A change is announced once the flags show it, so the guard the
            // function row refreshes reads a started helper's keys as held
            // and an exited one's as released.
            let running = world
                .current
                .as_ref()
                .is_some_and(|exit| exit.get().is_none());
            assert_eq!(owner.has_child(), running, "announced before the flags");
        }
        let _ = write!(world.events, "O{},", bit(cleanup_confirmed));
    }

    fn retiring(&self) -> bool {
        self.0.borrow().retiring
    }
}

type Sim = Coordinator<SimHelpers, SimSurroundings>;

/// A coordinator in `world`, whose announcements are checked against its
/// flags.
fn sim(world: &Shared, selection: Selection) -> Sim {
    let coordinator = Coordinator::new(
        Script::helpers(world),
        Script::surroundings(world),
        SELF,
        STOP_TIMEOUT,
        selection,
    );
    world.borrow_mut().owner = Some(coordinator.owner());
    coordinator
}

fn flags(coordinator: &Sim, trace: &mut String) {
    let owner = coordinator.owner();
    let _ = write!(
        trace,
        "F{}{}{}{}",
        bit(owner.has_child()),
        bit(owner.can_transfer_ownership()),
        bit(owner.can_transfer_function_row_ownership()),
        bit(owner.function_row_recovery_required())
    );
}

/// Runs the coordinator until it settles: a pass that changed nothing, as
/// managed's loop then waits for the next event.
fn settle(coordinator: &mut Sim, world: &Shared) {
    for _ in 0..8 {
        let before = world.borrow().events.len();
        coordinator.step();
        if world.borrow().events.len() == before {
            return;
        }
    }
    panic!("the coordinator did not settle");
}

fn drain(world: &Shared, trace: &mut String) {
    trace.push_str(&std::mem::take(&mut world.borrow_mut().events));
}

fn trace(script: &str) -> String {
    let mut actions = script.split(';');
    let init: Vec<&str> = actions.next().unwrap().split(':').collect();
    assert_eq!(init[0], "init");
    let world: Shared = Rc::new(RefCell::new(World {
        row_gate: init[4] == "1",
        snap_gate: init[5] == "1",
        stop_terminal: "-".to_owned(),
        ..World::default()
    }));
    let mut coordinator = sim(&world, selection(init[1], init[2], init[3]));
    let mut trace = String::new();
    settle(&mut coordinator, &world);
    drain(&world, &mut trace);
    flags(&coordinator, &mut trace);
    for action in actions {
        let parts: Vec<&str> = action.split(':').collect();
        trace.push('|');
        match parts[0] {
            "pref" => coordinator.observe(selection(parts[1], parts[2], parts[3])),
            "gate" => {
                let mut world = world.borrow_mut();
                world.row_gate = parts[1] == "1";
                world.snap_gate = parts[2] == "1";
            }
            "exit" => exit_with(&mut world.borrow_mut(), parts[1].parse().unwrap(), parts[2]),
            "stop" => {
                let mut world = world.borrow_mut();
                world.stop_hangs = parts[1] == "hang";
                if !world.stop_hangs {
                    world.stop_code = parts[1].parse().unwrap();
                    world.stop_terminal = parts[2].to_owned();
                }
            }
            "release" => exit_with(&mut world.borrow_mut(), 0, "-"),
            "startfail" => world.borrow_mut().start_fails = true,
            "publishfail" => world.borrow_mut().publish_fails = true,
            "publishok" => world.borrow_mut().publish_fails = false,
            "cancel" => {
                coordinator.shutdown(None);
                drain(&world, &mut trace);
                flags(&coordinator, &mut trace);
                continue;
            }
            other => panic!("action {other}"),
        }
        settle(&mut coordinator, &world);
        drain(&world, &mut trace);
        flags(&coordinator, &mut trace);
    }
    trace
}

#[test]
fn scripted_runs_match_the_managed_coordinator() {
    let mut count = 0;
    for row in rows("trace") {
        assert_eq!(trace(row[0]), row[1], "{}", row[0]);
        count += 1;
    }
    assert!(count >= 84, "{count}");
}

/// While the gate is asked the launch has claimed its keys, and a refusal
/// withdraws the claim: a function-row hook run that registers before it
/// reads the flags sees one side or the other.
#[test]
fn a_launch_claims_its_keys_before_it_asks_the_gate() {
    struct Claim {
        owner: Option<std::sync::Arc<InputOwner>>,
        seen: Vec<(bool, bool)>,
        open: bool,
    }
    struct Gate(Rc<RefCell<Claim>>);
    impl Surroundings for Gate {
        fn now(&self) -> Ticks {
            Ticks(1)
        }
        fn publish(&mut self, _status: &Status, _features: Features) -> bool {
            true
        }
        fn read_status(&mut self) -> Option<Status> {
            None
        }
        fn can_start(&mut self, _features: Features) -> bool {
            let mut claim = self.0.borrow_mut();
            let owner = claim.owner.clone().unwrap();
            claim.seen.push((
                owner.has_child(),
                owner.can_transfer_function_row_ownership(),
            ));
            claim.open
        }
        fn ownership_changed(&mut self, _cleanup_confirmed: bool) {}
        fn retiring(&self) -> bool {
            false
        }
    }
    let world: Shared = Rc::new(RefCell::new(World {
        stop_terminal: "-".to_owned(),
        ..World::default()
    }));
    let claim = Rc::new(RefCell::new(Claim {
        owner: None,
        seen: Vec::new(),
        open: false,
    }));
    let mut coordinator = Coordinator::new(
        Script::helpers(&world),
        Gate(Rc::clone(&claim)),
        SELF,
        STOP_TIMEOUT,
        of(2),
    );
    let owner = coordinator.owner.clone();
    claim.borrow_mut().owner = Some(std::sync::Arc::clone(&owner));
    assert!(coordinator.step());
    assert!(!owner.has_child());
    assert!(owner.can_transfer_function_row_ownership());
    claim.borrow_mut().open = true;
    assert!(!coordinator.step());
    assert!(!owner.can_transfer_function_row_ownership());
    assert_eq!(claim.borrow().seen, [(true, false), (true, false)]);
}

/// A panic between the launch's claim and its child, here in the gate, fails
/// the supervision: the shutdown that follows withdraws the claim, so no key
/// stays held for a helper that never started.
#[test]
fn a_failed_supervision_before_the_start_withdraws_the_claim() {
    struct Panics;
    impl Surroundings for Panics {
        fn now(&self) -> Ticks {
            Ticks(1)
        }
        fn publish(&mut self, _status: &Status, _features: Features) -> bool {
            true
        }
        fn read_status(&mut self) -> Option<Status> {
            None
        }
        fn can_start(&mut self, _features: Features) -> bool {
            panic!("scripted gate failure")
        }
        fn ownership_changed(&mut self, _cleanup_confirmed: bool) {}
        fn retiring(&self) -> bool {
            false
        }
    }
    let world = Shared::default();
    let mut coordinator =
        Coordinator::new(Script::helpers(&world), Panics, SELF, STOP_TIMEOUT, of(3));
    let owner = coordinator.owner();
    let pass = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| coordinator.step()));
    assert!(pass.is_err());
    // The launch had claimed its keys.
    assert!(owner.has_child());
    let failure = coordinator.supervision_failed();
    assert!(coordinator.shutdown(Some(failure)));
    assert!(!owner.has_child());
    assert!(owner.can_transfer_ownership());
    assert!(owner.can_transfer_function_row_ownership());
    assert!(!world.borrow().events.contains('L'));
}

/// Program's driver `canStartChild`: each key waits for its own other owner.
#[test]
fn the_transfer_gate_waits_for_each_key_s_other_owner() {
    use crate::session_native::input_owner::RowHooks;
    let hook = InputOwner::default();
    let rows = RowHooks::new();
    for features in [Features::SNAP_TAP, Features::FUNCTION_ROW, Features::BOTH] {
        assert!(transfer_gate(features, &hook, &rows, true), "{features:?}");
    }
    // A Windows function-row run that may own the row holds only the row.
    let run = rows.begin();
    assert!(transfer_gate(Features::SNAP_TAP, &hook, &rows, true));
    assert!(!transfer_gate(Features::FUNCTION_ROW, &hook, &rows, true));
    assert!(!transfer_gate(Features::BOTH, &hook, &rows, true));
    run.confirm_active();
    assert!(!transfer_gate(Features::FUNCTION_ROW, &hook, &rows, true));
    run.complete(false, false);
    assert!(!transfer_gate(Features::FUNCTION_ROW, &hook, &rows, true));
    let rows = RowHooks::new();
    let run = rows.begin();
    run.complete(true, false);
    assert!(transfer_gate(Features::FUNCTION_ROW, &hook, &rows, true));
    // Without a worker context the row is never taken.
    assert!(!transfer_gate(Features::FUNCTION_ROW, &hook, &rows, false));
    assert!(transfer_gate(Features::SNAP_TAP, &hook, &rows, false));
    // The Windows-hook SnapTap holds only A/D.
    hook.launching(true, false);
    hook.started();
    assert!(!transfer_gate(Features::SNAP_TAP, &hook, &rows, true));
    assert!(transfer_gate(Features::FUNCTION_ROW, &hook, &rows, true));
    assert!(!transfer_gate(Features::BOTH, &hook, &rows, true));
}

/// The known limit kept for an unclean hook run (managed's tracker): a
/// Windows function-row run that retired without confirmed cleanup keeps
/// the row from the driver for the Agent's life, whatever later runs do.
#[test]
fn an_unclean_hook_run_keeps_the_row_from_the_driver_until_the_agent_restarts() {
    use crate::session_native::input_owner::RowHooks;
    let hook = InputOwner::default();
    let rows = RowHooks::new();
    let unclean = rows.begin();
    unclean.confirm_active();
    // Cleanup confirmed but a key still held is unclean too.
    unclean.complete(true, true);
    for _ in 0..3 {
        let clean = rows.begin();
        clean.confirm_active();
        clean.complete(true, false);
    }
    assert!(!transfer_gate(Features::FUNCTION_ROW, &hook, &rows, true));
    assert!(!transfer_gate(Features::BOTH, &hook, &rows, true));
    // A/D alone are not the row's.
    assert!(transfer_gate(Features::SNAP_TAP, &hook, &rows, true));
    // A later completion of the same run cannot settle it.
    unclean.complete(true, false);
    assert!(!transfer_gate(Features::FUNCTION_ROW, &hook, &rows, true));
}

#[test]
fn a_supervision_failure_is_the_cause_of_a_failed_stop() {
    let world: Shared = Rc::new(RefCell::new(World {
        row_gate: true,
        snap_gate: true,
        stop_code: 1,
        stop_terminal: "-".to_owned(),
        ..World::default()
    }));
    let mut coordinator = sim(&world, of(3));
    coordinator.step();
    let failure = coordinator.supervision_failed();
    assert_eq!(failure.reason, "SupervisionFailed");
    assert!(coordinator.shutdown(Some(failure)));
    let mut trace = String::new();
    drain(&world, &mut trace);
    flags(&coordinator, &mut trace);
    assert_eq!(
        trace,
        "P1/self/3/-,L3/0,O0,P5/0/3/SnapTapCoordinator.Run.Supervision.SupervisionFailed.0.~,S,\
         P5/0/3/SnapTapCoordinator.StopChild.ProcessExit.StopFailed.0.1,O0,F0001"
    );
}

fn backend_number(backend: Option<KeyboardBackend>) -> i64 {
    match backend {
        None => 0,
        Some(KeyboardBackend::WindowsHook) => 1,
        Some(KeyboardBackend::RazerDriver) => 2,
    }
}

/// The union reads the three members where managed `SpecialKeyBindingSource`
/// does (`ui-preference-vectors.json`), and a failed read is an error the
/// polled file keeps the last selection over.
#[test]
fn the_union_reads_its_preferences_where_managed_does() {
    let mut differences = Vec::new();
    let mut read = 0;
    for (row, content) in crate::session_native::ui_preferences::tests::rows() {
        let expected = (row["source"] == "read").then(|| {
            (
                row["snapTapEnabled"].as_bool().unwrap(),
                row["snapTapBackend"].as_i64().unwrap(),
                row["functionRowBackend"].as_i64().unwrap(),
            )
        });
        let actual = super::super::preference::parse(content.as_deref())
            .ok()
            .map(|selection| {
                (
                    selection.snap_tap_enabled,
                    backend_number(selection.snap_tap_backend),
                    backend_number(selection.function_row_backend),
                )
            });
        read += usize::from(expected.is_some());
        if actual != expected {
            differences.push(format!("{}: {expected:?}, read {actual:?}", row["case"]));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    assert!(read > 20, "{read}");
    assert_eq!(
        super::super::preference::parse(None),
        Ok(Selection::default())
    );
    assert_eq!(Selection::default().features(), Features(0));
    assert_eq!(Selection::default().idle_features(), Features::SNAP_TAP);
}

/// A world whose helper ignores its stop, with a running SnapTap helper.
fn hung_helper() -> (Shared, Sim) {
    let world: Shared = Rc::new(RefCell::new(World {
        row_gate: true,
        snap_gate: true,
        stop_hangs: true,
        stop_terminal: "-".to_owned(),
        ..World::default()
    }));
    let mut coordinator = sim(&world, of(1));
    coordinator.step();
    assert!(world.borrow().events.contains("L1/0,"));
    (world, coordinator)
}

/// The Agent's stop ends a union change's stop wait at the next slice,
/// without a timeout of its own: `shutdown` waits and reports instead.
#[test]
fn the_agent_stop_cuts_a_union_change_stop_wait_short() {
    let (world, mut coordinator) = hung_helper();
    world.borrow_mut().retiring = true;
    coordinator.observe(of(3));
    coordinator.step();
    let (waits, events) = {
        let world = world.borrow();
        (world.waits, world.events.clone())
    };
    // One slice, then the pass's own exit check.
    assert_eq!(waits, 2, "{events}");
    assert!(!events.contains("StopTimedOut"), "{events}");
    assert!(!coordinator.latched);
    exit_with(&mut world.borrow_mut(), 0, "-");
    assert!(coordinator.shutdown(None));
    assert!(!world.borrow().events.contains("L3/"));
}

/// A helper that ends after the cut wait, in the same pass, ended at its
/// requested stop: its clean exit publishes Off and the next union starts.
#[test]
fn a_helper_ending_after_the_cut_wait_ended_at_its_stop() {
    let (world, mut coordinator) = hung_helper();
    {
        let mut world = world.borrow_mut();
        world.retiring = true;
        world.exit_at_wait = Some(world.waits + 2);
    }
    coordinator.observe(of(3));
    coordinator.step();
    let events = world.borrow().events.clone();
    assert!(!coordinator.latched, "{events}");
    assert!(!events.contains("TerminalStatusUnavailable"), "{events}");
    assert!(events.contains("P0/"), "{events}");
    assert!(events.contains("L3/"), "{events}");
}

/// Without the Agent's stop the wait runs the whole stop timeout, and a
/// timeout whose status cannot be written latches the restart: the next
/// union is not launched once the helper ends.
#[test]
fn an_unwritten_stop_timeout_latches_the_restart() {
    let (world, mut coordinator) = hung_helper();
    world.borrow_mut().publish_fails = true;
    coordinator.observe(of(3));
    coordinator.step();
    assert!(world.borrow().waits > 2);
    world.borrow_mut().publish_fails = false;
    exit_with(&mut world.borrow_mut(), 0, "-");
    coordinator.step();
    let events = world.borrow().events.clone();
    assert!(!events.contains("L3/"), "{events}");
    assert!(coordinator.latched);
}
