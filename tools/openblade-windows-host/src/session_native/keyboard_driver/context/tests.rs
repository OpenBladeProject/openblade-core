//! Replays `function-row-driver-context-vectors.txt`, recorded by
//! `FunctionRowDriverContextNativeVectorTests` from the managed
//! `FunctionRowDriverContext`, its action guard and stop outcome, and the
//! driver Fn reads of `WindowsReactiveKeyboardSource`; then runs the context
//! over simulated parts.
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use openblade_domain::function_row::Action;

use super::*;

const VECTORS: &str =
    include_str!("../../../../tests/data/function-row-driver-context-vectors.txt");

/// The rows of one kind: their input code, and the rest of the line.
fn rows(kind: &str) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
    VECTORS.lines().filter_map(move |line| {
        let mut fields = line.splitn(3, ' ');
        (fields.next() == Some(kind)).then(|| (fields.next().unwrap(), fields.next().unwrap()))
    })
}

fn bit(value: bool) -> char {
    if value { '1' } else { '0' }
}

fn on(code: u8) -> bool {
    code == b'1'
}

fn device(code: u8) -> Option<Device> {
    match code {
        b'a' => Some(Device::Rz09_0581),
        b'b' => Some(Device::Rz09_0528),
        b'c' => Some(Device::Rz09_0484),
        _ => None,
    }
}

fn tristate(code: u8) -> Option<bool> {
    (code != b'-').then(|| on(code))
}

fn tristate_code(value: Option<bool>) -> char {
    value.map_or('-', bit)
}

const ACTION_FAILED: Cause = Cause::new("InvalidOperationException", Some("TimeoutException"));
const RESET_FAILED: Cause = Cause::new("IOException", None);
const STEP_FAILED: Cause = Cause::new("InvalidOperationException", Some("IOException"));
const OBSERVATION_FAILED: Cause = Cause::new("InvalidDataException", Some("IOException"));
const SOURCE_FAILED: Cause = Cause::new("IOException", Some("TimeoutException"));

#[test]
fn the_action_guard_latches_as_managed() {
    let mut count = 0;
    for (ops, rest) in rows("guard") {
        let (trace, described) = rest.split_once(' ').unwrap();
        let guard = ActionGuard::default();
        let mut steps = Vec::new();
        for op in ops.bytes() {
            let ran = Cell::new(false);
            let fails = op.is_ascii_lowercase() && op != b's';
            if op == b's' || op == b'f' {
                let _ = guard.reset(|| {
                    ran.set(true);
                    if fails { Err(RESET_FAILED) } else { Ok(()) }
                });
            } else {
                let phase = match op.to_ascii_uppercase() {
                    b'D' => Phase::Down,
                    b'R' => Phase::Repeat,
                    _ => Phase::Up,
                };
                let _ = guard.execute(phase, || {
                    ran.set(true);
                    if fails { Err(ACTION_FAILED) } else { Ok(()) }
                });
            }
            steps.push(format!(
                "{}{}{}",
                bit(ran.get()),
                bit(guard.failed()),
                bit(guard.reset_uncertain())
            ));
        }
        assert_eq!(steps.join(","), trace, "{ops}");
        assert_eq!(describe(guard.failure()), described, "{ops}");
        count += 1;
    }
    assert_eq!(count, 399);
}

fn outcome(code: u8) -> Outcome {
    match code {
        b'c' => Outcome::Completed,
        b't' => Outcome::TimedOut,
        b'f' => Outcome::Faulted(STEP_FAILED),
        b'x' => Outcome::Canceled,
        _ => panic!("outcome {code}"),
    }
}

/// Scripted stop steps.
struct Steps {
    outcomes: [Outcome; 5],
    action_client_ran: bool,
}

impl Steps {
    fn of(code: &str) -> Self {
        let code = code.as_bytes();
        Self {
            outcomes: std::array::from_fn(|index| outcome(code[index])),
            action_client_ran: false,
        }
    }
}

impl StopSteps for Steps {
    fn pump(&mut self) -> Outcome {
        self.outcomes[0]
    }
    fn observation(&mut self) -> Outcome {
        self.outcomes[1]
    }
    fn observer(&mut self) -> Outcome {
        self.outcomes[2]
    }
    fn action_client(&mut self) -> Outcome {
        self.action_client_ran = true;
        self.outcomes[3]
    }
    fn status_client(&mut self) -> Outcome {
        self.outcomes[4]
    }
}

#[test]
fn the_stop_runs_its_steps_as_managed() {
    let mut count = 0;
    for (code, expected) in rows("stop") {
        let mut steps = Steps::of(code);
        let outcome = run_stop(&mut steps);
        let actual = format!(
            "{} {} {} {} {} {}",
            bit(outcome.output_certain()),
            bit(outcome.failed()),
            bit(steps.action_client_ran),
            bit(stop_completed(&outcome, false)),
            bit(stop_completed(&outcome, true)),
            outcome.describe().unwrap_or_else(|| "-".to_owned())
        );
        assert_eq!(actual, expected, "{code}");
        count += 1;
    }
    assert_eq!(count, 1024);
}

#[test]
fn failure_readiness_and_fn_reads_decide_as_managed() {
    let mut count = 0;
    for (code, expected) in rows("failed") {
        let c = code.as_bytes();
        let actual = failed(on(c[0]), on(c[1]), on(c[2]), on(c[3]));
        assert_eq!(bit(actual).to_string(), expected, "{code}");
        count += 1;
    }
    for (code, expected) in rows("ready") {
        let c = code.as_bytes();
        let primary = match c[5] {
            b'-' => None,
            b'F' => Some(PrimaryMode::FunctionKeys),
            _ => Some(PrimaryMode::MultimediaKeys),
        };
        // A native context always has its source.
        let actual = on(c[1])
            && ready(
                device(c[0]).unwrap(),
                &Readiness {
                    failed: &|| on(c[2]),
                    blade18_admitted: &|| on(c[3]),
                    driver_mode_allows: &|| c[4] == b'A',
                    primary_mode: &|| primary,
                    verified: &|| device(c[6]),
                },
            );
        assert_eq!(bit(actual).to_string(), expected, "{code}");
        count += 1;
    }
    for (code, expected) in rows("canread") {
        let c = code.as_bytes();
        let actual = can_read(
            device(c[0]).unwrap(),
            on(c[1]),
            on(c[2]),
            || on(c[3]),
            || device(c[4]),
        );
        assert_eq!(bit(actual).to_string(), expected, "{code}");
        count += 1;
    }
    for (code, expected) in rows("known") {
        let c = code.as_bytes();
        let actual = function_key_known(
            device(c[0]).unwrap(),
            on(c[1]),
            || on(c[2]),
            || on(c[3]),
            || on(c[4]),
        );
        assert_eq!(bit(actual).to_string(), expected, "{code}");
        count += 1;
    }
    for (code, expected) in rows("fnstate") {
        let c = code.as_bytes();
        let actual = function_key(
            device(c[0]).unwrap(),
            on(c[1]),
            || tristate(c[2]),
            || tristate(c[3]),
        );
        assert_eq!(tristate_code(actual).to_string(), expected, "{code}");
        count += 1;
    }
    assert_eq!(count, 16 + 864 + 96 + 48 + 54);
}

/// An action guard in state n (never failed), a (an action failed), r (a
/// reset failed) or b (an action, then a reset).
fn guard(state: u8) -> ActionGuard {
    let guard = ActionGuard::default();
    if matches!(state, b'a' | b'b') {
        let _ = guard.execute(Phase::Down, || Err(ACTION_FAILED));
    }
    if matches!(state, b'r' | b'b') {
        let _ = guard.reset(|| Err(RESET_FAILED));
    }
    guard
}

fn stop_outcome(code: u8) -> Option<StopOutcome> {
    let steps = match code {
        b'-' => return None,
        b'n' => "ccccc",
        b't' => "tcccc",
        _ => "ccfcc",
    };
    Some(run_stop(&mut Steps::of(steps)))
}

#[test]
fn failures_are_described_as_managed() {
    let mut count = 0;
    for (code, expected) in rows("describe") {
        let c = code.as_bytes();
        let source = match c[3] {
            b'n' | b'r' => None,
            b'c' => Some(None),
            _ => Some(Some(SOURCE_FAILED)),
        };
        let actual = describe_failure(
            on(c[0]),
            &guard(c[1]),
            (c[2] == b'f').then_some(OBSERVATION_FAILED),
            source,
        );
        assert_eq!(actual.as_deref().unwrap_or("-"), expected, "{code}");
        count += 1;
    }
    for (code, expected) in rows("stopdescribe") {
        let c = code.as_bytes();
        let actual = describe_stop_failure(stop_outcome(c[0]).as_ref(), &guard(c[1]), on(c[2]));
        assert_eq!(actual, expected, "{code}");
        count += 1;
    }
    for (code, expected) in rows("stopped") {
        let c = code.as_bytes();
        let actual = stopped(on(c[2]), guard(c[1]).failed(), stop_outcome(c[0]).as_ref());
        assert_eq!(bit(actual).to_string(), expected, "{code}");
        count += 1;
    }
    assert_eq!(count, 64 + 32 + 32);
}

#[test]
fn each_stop_step_is_bounded_as_managed() {
    // Managed `StopStepBound`.
    assert_eq!(STOP_STEP_BOUND, std::time::Duration::from_secs(1));
}

/// The parts one simulated context reads and drives.
#[derive(Default)]
pub(crate) struct World {
    pub(crate) verified: Cell<Option<Device>>,
    pub(crate) primary: Cell<Option<PrimaryMode>>,
    pub(crate) driver_mode_allows: Cell<bool>,
    pub(crate) blade18_admitted: Cell<bool>,
    pub(crate) observation_fault: Cell<Option<Cause>>,
    pub(crate) source_end: Cell<Option<Option<Cause>>>,
    pub(crate) blade18_reset_requested: Cell<bool>,
    pub(crate) function_key: Cell<Option<bool>>,
    pub(crate) blade18_function_key: Cell<Option<bool>>,
    pub(crate) queue_full: Cell<bool>,
    pub(crate) events: RefCell<Vec<Event>>,
    pub(crate) resets: Cell<usize>,
    pub(crate) guard: ActionGuard,
    pub(crate) leftover: Cell<Leftover>,
    /// How each stop step ends, in managed's order; each completes when
    /// unset.
    pub(crate) stop: Cell<Option<[Outcome; 5]>>,
    pub(crate) steps: RefCell<Vec<&'static str>>,
    pub(crate) canceled: Cell<bool>,
}

impl World {
    /// A ready context's world for `device`.
    pub(crate) fn ready(device: Device) -> Rc<Self> {
        let world = Self::default();
        world.verified.set(Some(device));
        world.primary.set(Some(PrimaryMode::MultimediaKeys));
        world.driver_mode_allows.set(true);
        world.blade18_admitted.set(true);
        world.function_key.set(Some(false));
        world.blade18_function_key.set(Some(false));
        Rc::new(world)
    }
}

pub(crate) struct SimObserver(pub(crate) Rc<World>);
pub(crate) struct SimPump(pub(crate) Rc<World>);

/// A context over a simulated world.
pub(crate) fn context(device: Device, world: &Rc<World>) -> Context<SimObserver, SimPump> {
    Context::new(
        device,
        SimObserver(Rc::clone(world)),
        SimPump(Rc::clone(world)),
    )
}

fn step(world: &World, name: &'static str, index: usize) -> Outcome {
    world.steps.borrow_mut().push(name);
    world
        .stop
        .get()
        .map_or(Outcome::Completed, |stop| stop[index])
}

impl SimObserver {
    fn step(&self, name: &'static str, index: usize) -> Outcome {
        step(&self.0, name, index)
    }
}

impl Observer for SimObserver {
    fn verified_device(&self) -> Option<Device> {
        self.0.verified.get()
    }
    fn primary_mode(&self) -> Option<PrimaryMode> {
        self.0.primary.get()
    }
    fn driver_mode_allows(&self) -> bool {
        self.0.driver_mode_allows.get()
    }
    fn blade18_admitted(&self) -> bool {
        self.0.blade18_admitted.get()
    }
    fn observation_fault(&self) -> Option<Cause> {
        self.0.observation_fault.get()
    }
    fn source_end(&self) -> Option<Option<Cause>> {
        self.0.source_end.get()
    }
    fn blade18_reset_requested(&self) -> bool {
        self.0.blade18_reset_requested.get()
    }
    fn function_key(&self) -> Option<bool> {
        self.0.function_key.get()
    }
    fn blade18_function_key(&self) -> Option<bool> {
        self.0.blade18_function_key.get()
    }
    fn blade18_known(&self) -> bool {
        self.0.blade18_function_key.get().is_some()
    }
    fn take_delivery_feed(&mut self) -> Option<Feed> {
        None
    }
    fn cancel(&mut self) {
        self.0.canceled.set(true);
    }
    fn stop_observation(&mut self) -> Outcome {
        self.step("Observation", 1)
    }
    fn stop_observer(&mut self) -> Outcome {
        self.step("Observer", 2)
    }
    fn stop_status_client(&mut self) -> Outcome {
        self.step("StatusClient", 4)
    }
}

impl Pump for SimPump {
    fn try_enqueue(&mut self, event: Event) -> bool {
        if self.0.queue_full.get() {
            return false;
        }
        self.0.events.borrow_mut().push(event);
        true
    }
    fn reset(&mut self) {
        self.0.resets.set(self.0.resets.get() + 1);
    }
    fn performable(&self) -> Actions {
        Actions::ALL
    }
    fn guard(&self) -> &ActionGuard {
        &self.0.guard
    }
    fn leftover(&self) -> Leftover {
        self.0.leftover.get()
    }
    fn stop(&mut self) -> Outcome {
        step(&self.0, "Pump", 0)
    }
    fn stop_action_client(&mut self) -> Outcome {
        step(&self.0, "ActionClient", 3)
    }
}

fn press() -> Event {
    Event {
        scan_code: 0x30,
        action: Action::VolumeUp,
        phase: Phase::Down,
    }
}

#[test]
fn a_context_is_ready_only_for_its_own_verified_device() {
    for device in [Device::Rz09_0581, Device::Rz09_0528, Device::Rz09_0484] {
        let world = World::ready(device);
        let row = context(device, &world);
        assert!(row.ready(), "{device:?}");
        assert_eq!(row.function_key(), Some(false));
        assert!(row.function_key_known());
        // Another verified device, or none, is never ready and reads no Fn.
        for other in [
            None,
            Some(Device::Rz09_0581),
            Some(Device::Rz09_0528),
            Some(Device::Rz09_0484),
        ]
        .into_iter()
        .filter(|other| *other != Some(device))
        {
            world.verified.set(other);
            assert!(!row.ready(), "{device:?} {other:?}");
            assert_eq!(row.function_key(), None);
            assert!(!row.function_key_known());
            assert_eq!(row.device(), other);
        }
    }
}

#[test]
fn the_rz09_0484_reads_its_own_fn_source_and_admission() {
    let world = World::ready(Device::Rz09_0484);
    let row = context(Device::Rz09_0484, &world);
    world.function_key.set(None);
    world.blade18_function_key.set(Some(true));
    assert_eq!(row.function_key(), Some(true));
    // Its admission stands in for Driver mode.
    world.driver_mode_allows.set(false);
    assert!(row.ready());
    world.blade18_admitted.set(false);
    assert!(!row.ready());
    assert!(!row.function_key_known());
    // A pending Fn reset reads nothing.
    world.blade18_admitted.set(true);
    world.blade18_reset_requested.set(true);
    assert_eq!(row.function_key(), None);
}

#[test]
fn a_failed_part_fails_the_context_and_is_described() {
    let world = World::ready(Device::Rz09_0581);
    let mut row = context(Device::Rz09_0581, &world);
    assert!(!row.failed());
    assert_eq!(row.describe_failure(), None);
    world.source_end.set(Some(Some(SOURCE_FAILED)));
    assert!(row.failed());
    assert!(!row.ready());
    assert_eq!(row.function_key(), None);
    assert_eq!(
        row.describe_failure().as_deref(),
        Some(
            "Condition=SourceCompleted; ExceptionType=IOException; InnerExceptionType=TimeoutException"
        )
    );
    world.observation_fault.set(Some(OBSERVATION_FAILED));
    assert!(
        row.describe_failure()
            .unwrap()
            .starts_with("Condition=ObservationFaulted")
    );
    // A refused edge latches the queue's rejection first.
    world.queue_full.set(true);
    assert_eq!(row.publish(press()), Err(Rejected));
    assert_eq!(
        row.describe_failure().as_deref(),
        Some("Condition=QueueRejected")
    );
    world.queue_full.set(false);
    assert_eq!(row.publish(press()), Ok(()));
    assert!(row.failed());
    assert!(!row.stop());
    assert_eq!(row.describe_stop_failure(), "Condition=QueueRejected");
}

#[test]
fn a_stop_runs_once_pump_first_and_keeps_the_client_of_a_pump_still_running() {
    let world = World::ready(Device::Rz09_0581);
    let mut row = context(Device::Rz09_0581, &world);
    world.stop.set(Some([
        Outcome::TimedOut,
        Outcome::Canceled,
        Outcome::Completed,
        Outcome::Completed,
        Outcome::Completed,
    ]));
    assert!(!row.stop());
    assert!(world.canceled.get());
    // The pump's final reset may still be in flight: output is uncertain.
    assert!(!row.stop_completed());
    assert_eq!(
        *world.steps.borrow(),
        ["Pump", "Observation", "Observer", "StatusClient"]
    );
    assert_eq!(
        row.describe_stop_failure(),
        "Condition=StopFailed; Step=Pump; Outcome=TimedOut; FailedSteps=1; \
         ExceptionType=TimeoutException; InnerExceptionType=None"
    );
    // A second stop repeats nothing.
    assert!(!row.stop());
    assert_eq!(world.steps.borrow().len(), 4);
    // A stopped context reads no Fn.
    assert_eq!(row.function_key(), None);
}

#[test]
fn an_uncertain_reset_leaves_the_stop_incomplete() {
    let world = World::ready(Device::Rz09_0528);
    let mut row = context(Device::Rz09_0528, &world);
    let _ = world.guard.reset(|| Err(RESET_FAILED));
    assert!(row.failed());
    assert!(!row.stop());
    assert!(!row.stop_completed());
    assert_eq!(
        row.describe_stop_failure(),
        "Condition=ResetFailed; ExceptionType=IOException; InnerExceptionType=None"
    );
    // A clean stop with a certain reset completes.
    let world = World::ready(Device::Rz09_0528);
    let mut row = context(Device::Rz09_0528, &world);
    assert!(row.stop());
    assert!(row.stop_completed());
    assert_eq!(
        *world.steps.borrow(),
        [
            "Pump",
            "Observation",
            "Observer",
            "ActionClient",
            "StatusClient"
        ]
    );
}

#[test]
fn a_hold_the_actions_could_not_release_leaves_the_stop_incomplete_and_is_named() {
    for (leftover, suffix) in [
        (
            Leftover {
                release_lost: true,
                output_uncertain: false,
            },
            "; ReleaseLost",
        ),
        (
            Leftover {
                release_lost: true,
                output_uncertain: true,
            },
            "; ReleaseLost; OutputUncertain",
        ),
        (
            Leftover {
                release_lost: false,
                output_uncertain: true,
            },
            "; OutputUncertain",
        ),
    ] {
        let world = World::ready(Device::Rz09_0581);
        let mut row = context(Device::Rz09_0581, &world);
        let _ = world.guard.execute(Phase::Up, || Err(RESET_FAILED));
        world.leftover.set(leftover);
        // The failure names a hold only after the stop's final reset.
        assert_eq!(
            row.describe_failure().unwrap(),
            "Condition=ActionFailed; ExceptionType=IOException; InnerExceptionType=None"
        );
        assert!(!row.stop());
        // Every step completed, yet the hold is left.
        assert!(!row.stop_completed(), "{leftover:?}");
        assert_eq!(
            row.describe_stop_failure(),
            format!(
                "Condition=ActionFailed; ExceptionType=IOException; InnerExceptionType=None{suffix}"
            )
        );
    }
}
