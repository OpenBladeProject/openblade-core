//! The guardian process shell over the owner engine's own fakes: every
//! scenario runs the real `fan_stop_owner` engine, so an Auto counted here
//! is an EC selector handback the engine wrote.

use super::handles::{Handles, ServiceProcess};
use super::launch::{self, Role, Run};
use super::lease::{Caller, Cause, Lease, Signals, StopReason};
use super::owner::{Exit, HOLD_INTERVAL, NO_HOST, OWNER_ACTIVE, Owner, OwnerSystem, Publish};
use super::store::{self, RunFiles};
use crate::fan_stop_owner::tests::{
    Shared, TestClock, TestHost, World, auto_handbacks, fixture, request,
};
use crate::fan_stop_owner::{Clock, Failure, Host};
use core::cell::{Cell, RefCell};
use core::time::Duration;
use openblade_domain::fan_stop::guardian::{Phase, Snapshot, status};
use openblade_domain::fan_stop::mailbox::Release;
use openblade_domain::fan_stop::reservation::{OperationId, Reservation};
use openblade_domain::fan_stop::{EndReason, FanStopSettings};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io;
use std::rc::Rc;

const VECTORS: &str = include_str!("../../tests/data/fan-stop-guardian-shell-vectors.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn operation() -> OperationId {
    request().operation
}

// ------------------------------------------------------------------ fakes

/// The caller as the hold loop reads it, scripted by pause count.
#[derive(Clone)]
struct TestCaller(Rc<CallerState>);

struct CallerState {
    cause: Cell<Option<Cause>>,
    pauses: Cell<usize>,
    /// Raised once this many pauses have passed.
    script: Cell<Option<(usize, Cause)>>,
    clock: RefCell<Option<TestClock>>,
    world: Shared,
}

impl TestCaller {
    fn new(world: &Shared) -> Self {
        Self(Rc::new(CallerState {
            cause: Cell::new(None),
            pauses: Cell::new(0),
            script: Cell::new(None),
            clock: RefCell::new(None),
            world: world.clone(),
        }))
    }

    fn after_pauses(self, pauses: usize, cause: Cause) -> Self {
        self.0.script.set(Some((pauses, cause)));
        self
    }

    fn raise(&self, cause: Cause) {
        if self.0.cause.get().is_none() {
            self.0.cause.set(Some(cause));
            self.0
                .world
                .borrow_mut()
                .log
                .push(format!("caller:{cause:?}"));
        }
    }
}

impl Caller for TestCaller {
    fn stopped(&self) -> Option<Cause> {
        self.0.cause.get()
    }

    fn pause(&self, duration: Duration) {
        assert_eq!(duration, HOLD_INTERVAL);
        let pauses = self.0.pauses.get() + 1;
        assert!(pauses < 1_000, "the hold loop never ended");
        self.0.pauses.set(pauses);
        self.0.world.borrow_mut().log.push("shell:pause".into());
        if let Some(clock) = self.0.clock.borrow().as_ref() {
            clock.wait(duration);
        }
        if let Some((at, cause)) = self.0.script.get()
            && at == pauses
        {
            self.raise(cause);
        }
    }
}

/// The engine's clock, losing the shell's caller on its `at`-th wait.
#[derive(Clone)]
struct LosingClock {
    inner: TestClock,
    caller: TestCaller,
    at: usize,
    waits: Rc<Cell<usize>>,
}

impl Clock for LosingClock {
    fn now(&self) -> i64 {
        self.inner.now()
    }

    fn wait(&self, duration: Duration) {
        self.inner.wait(duration);
        let waits = self.waits.get() + 1;
        self.waits.set(waits);
        if waits == self.at {
            self.caller.raise(Cause::Lost);
        }
    }
}

/// The owner exclusion, shared by every owner of one test as the named
/// semaphore is shared by every process.
#[derive(Clone, Default)]
struct Machine(Rc<Cell<bool>>);

struct TestExclusion {
    machine: Machine,
    world: Shared,
}

impl Drop for TestExclusion {
    fn drop(&mut self) {
        self.machine.0.set(false);
        self.world.borrow_mut().log.push("exclusion:release".into());
    }
}

struct TestSystem {
    machine: Machine,
    world: Shared,
    session: Result<(), Failure>,
    /// The Service is seen exited from this `service_exited` call on.
    service_exits_at: Option<usize>,
    service_checks: usize,
}

impl TestSystem {
    fn new(machine: &Machine, world: &Shared) -> Self {
        Self {
            machine: machine.clone(),
            world: world.clone(),
            session: Ok(()),
            service_exits_at: None,
            service_checks: 0,
        }
    }
}

impl OwnerSystem for TestSystem {
    type Exclusion = TestExclusion;

    fn require_system_session(&mut self) -> Result<(), Failure> {
        self.world.borrow_mut().log.push("system:session".into());
        self.session.clone()
    }

    fn try_exclusion(&mut self) -> Result<Option<TestExclusion>, Failure> {
        if self.machine.0.replace(true) {
            self.world.borrow_mut().log.push("exclusion:held".into());
            return Ok(None);
        }
        self.world.borrow_mut().log.push("exclusion:take".into());
        Ok(Some(TestExclusion {
            machine: self.machine.clone(),
            world: self.world.clone(),
        }))
    }

    fn service_exited(&mut self) -> bool {
        self.service_checks += 1;
        self.service_exits_at
            .is_some_and(|at| self.service_checks >= at)
    }
}

/// The store in memory: the reservation and the run's entries.
#[derive(Default)]
struct MemoryFiles {
    pending: Option<Vec<u8>>,
    roots: RefCell<Vec<OperationId>>,
    results: RefCell<BTreeMap<String, Vec<u8>>>,
    creates: Cell<usize>,
    world: Option<Shared>,
}

impl MemoryFiles {
    fn reserved(world: Option<&Shared>) -> Self {
        let reservation = Reservation {
            operation_id: operation(),
            service_pid: 42,
            service_start_utc_ticks: 621_355_968_000_000_000,
            settings: FanStopSettings::default(),
        };
        Self {
            pending: Some(reservation.encode()),
            world: world.cloned(),
            ..Self::default()
        }
    }

    fn result(&self) -> Option<String> {
        self.results
            .borrow()
            .get(&operation().compact())
            .map(|bytes| String::from_utf8(bytes.clone()).unwrap())
    }
}

impl RunFiles for &MemoryFiles {
    fn read_pending(&self, limit: usize) -> io::Result<Vec<u8>> {
        let bytes = self
            .pending
            .clone()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        Ok(bytes.into_iter().take(limit + 1).collect())
    }

    fn create_run_root(&self, operation: OperationId) -> io::Result<()> {
        let mut roots = self.roots.borrow_mut();
        if !roots.contains(&operation) {
            roots.push(operation);
        }
        Ok(())
    }

    fn create_owner_result(&self, operation: OperationId, bytes: &[u8]) -> io::Result<()> {
        assert!(self.roots.borrow().contains(&operation));
        self.creates.set(self.creates.get() + 1);
        if let Some(world) = &self.world {
            world.borrow_mut().log.push("files:owner-result".into());
        }
        let mut results = self.results.borrow_mut();
        if results.contains_key(&operation.compact()) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "The file already exists.",
            ));
        }
        results.insert(operation.compact(), bytes.to_vec());
        Ok(())
    }
}

/// Every published status, also logged in the world's order.
#[derive(Clone)]
struct Statuses {
    sent: Rc<RefCell<Vec<Snapshot>>>,
    world: Shared,
}

impl Publish for Statuses {
    fn publish(&self, snapshot: Snapshot) {
        self.world
            .borrow_mut()
            .log
            .push(format!("status:{:?}", snapshot.phase));
        self.sent.borrow_mut().push(snapshot);
    }
}

impl Statuses {
    fn phases(&self) -> Vec<Phase> {
        self.sent
            .borrow()
            .iter()
            .map(|status| status.phase)
            .collect()
    }
}

// ---------------------------------------------------------------- harness

struct Shell {
    world: Shared,
    host: Option<(TestHost, TestClock)>,
    machine: Machine,
    system: TestSystem,
    files: MemoryFiles,
    statuses: Statuses,
    caller: TestCaller,
    made: Rc<Cell<bool>>,
}

impl Shell {
    fn new(world: World) -> Self {
        Self::on(world, &Machine::default())
    }

    fn on(world: World, machine: &Machine) -> Self {
        let (world, host, clock) = fixture(world);
        let caller = TestCaller::new(&world);
        *caller.0.clock.borrow_mut() = Some(clock.clone());
        Self {
            system: TestSystem::new(machine, &world),
            files: MemoryFiles::reserved(Some(&world)),
            statuses: Statuses {
                sent: Rc::default(),
                world: world.clone(),
            },
            machine: machine.clone(),
            host: Some((host, clock)),
            caller,
            made: Rc::default(),
            world,
        }
    }

    fn run(&mut self) -> Exit<TestExclusion, TestHost, TestCaller, Statuses, TestClock> {
        let host = self.host.take();
        let made = self.made.clone();
        self.run_with(move || {
            made.set(true);
            Ok(host.unwrap())
        })
    }

    fn run_with<H: Host, C: Clock>(
        &mut self,
        make: impl FnOnce() -> Result<(H, C), Failure>,
    ) -> Exit<TestExclusion, H, TestCaller, Statuses, C> {
        let system = std::mem::replace(
            &mut self.system,
            TestSystem::new(&self.machine, &self.world),
        );
        Owner {
            request: request(),
            system,
            files: &self.files,
            publish: self.statuses.clone(),
            caller: self.caller.clone(),
        }
        .execute(make)
    }

    fn position(&self, event: &str) -> usize {
        let world = self.world.borrow();
        world
            .log
            .iter()
            .position(|logged| logged == event)
            .unwrap_or_else(|| panic!("{event} missing: {:?}", world.log))
    }
}

fn ended<X, H: Host, K: Caller, P: Publish, C: Clock>(exit: Exit<X, H, K, P, C>) -> Snapshot {
    match exit {
        Exit::Ended(result) => result,
        Exit::Parked(parked) => panic!("parked: {:?}", parked.status),
    }
}

// ------------------------------------------------------------- scenarios

/// Program.cs 259-321: held, the caller lost, one Auto, Completed recorded
/// and then published.
#[test]
fn losing_the_caller_while_held_hands_back_once() {
    let mut shell = Shell::new(World::admitted());
    shell.caller = shell.caller.clone().after_pauses(2, Cause::Lost);
    let result = ended(shell.run());
    assert_eq!(result.phase, Phase::Completed);
    assert_eq!(result.end_reason, EndReason::CallerRequest);
    assert!(result.stop_confirmed && result.auto_confirmed);
    assert_eq!(auto_handbacks(&shell.world), 1);
    assert_eq!(
        shell.statuses.phases(),
        [
            Phase::Starting,
            Phase::Stopped,
            Phase::ReturningToAutomatic,
            Phase::Completed
        ]
    );
    // Revisions count every publication.
    let revisions: Vec<i64> = shell
        .statuses
        .sent
        .borrow()
        .iter()
        .map(|s| s.revision)
        .collect();
    assert_eq!(revisions, [1, 2, 3, 4]);
    // ReturningToAutomatic precedes the first Auto write (299-301); the
    // exclusion goes with the native release, before the result is
    // recorded, and the result is durable before it is published.
    let returning = shell.position("status:ReturningToAutomatic");
    assert!(returning < shell.position("ec:write 1A=00"));
    assert!(shell.position("exclusion:release") < shell.position("files:owner-result"));
    assert!(shell.position("files:owner-result") < shell.position("status:Completed"));
    assert_eq!(shell.files.creates.get(), 1);
    assert_eq!(shell.files.result().unwrap().as_bytes(), result.encode());
    assert!(!shell.machine.0.get());
}

/// A caller lost during the coast, before Stop is held, ends in the same
/// single Auto (the engine reads the shell's caller between coast steps).
#[test]
fn losing_the_caller_during_the_coast_hands_back_once() {
    let mut shell = Shell::new(World::admitted());
    let (host, clock) = shell.host.take().unwrap();
    let clock = LosingClock {
        inner: clock,
        caller: shell.caller.clone(),
        at: 1,
        waits: Rc::default(),
    };
    let result = ended(shell.run_with(move || Ok((host, clock))));
    assert_eq!(
        result.phase,
        Phase::Completed,
        "{:?}",
        shell.world.borrow().log
    );
    assert_eq!(auto_handbacks(&shell.world), 1);
    assert!(
        !shell.world.borrow().stop,
        "the engine's own stop was never raised"
    );
    assert_eq!(
        shell.statuses.phases(),
        [
            Phase::Starting,
            Phase::ReturningToAutomatic,
            Phase::Completed
        ]
    );
    assert_eq!(shell.files.creates.get(), 1);
}

/// The Service's own exit ends a held Stop even with both channels still
/// renewing (Program.cs 270, 295).
#[test]
fn the_services_exit_ends_the_hold() {
    let mut shell = Shell::new(World::admitted());
    shell.system.service_exits_at = Some(3);
    let result = ended(shell.run());
    assert_eq!(result.phase, Phase::Completed);
    assert_eq!(result.end_reason, EndReason::CallerRequest);
    assert_eq!(auto_handbacks(&shell.world), 1);
    assert_eq!(shell.caller.stopped(), None);
    assert_eq!(
        shell.world.borrow().events("shell:pause").len(),
        2,
        "checked before every hold step"
    );
}

/// An Automatic command (or the proxy's byte 2) is the caller's Auto.
#[test]
fn the_callers_auto_completes() {
    let mut shell = Shell::new(World::admitted());
    shell.caller = shell.caller.clone().after_pauses(1, Cause::Auto);
    let result = ended(shell.run());
    assert_eq!(result.phase, Phase::Completed);
    assert_eq!(result.end_reason, EndReason::CallerRequest);
    assert_eq!(auto_handbacks(&shell.world), 1);
}

/// Managed checks the caller's stop before Starting, and LocalSystem in
/// session zero before the exclusion and before any host exists.
#[test]
fn refusals_before_acquisition_take_nothing() {
    let mut canceled = Shell::new(World::admitted());
    canceled.caller.raise(Cause::Lost);
    let result = ended(canceled.run());
    assert_eq!(result.phase, Phase::Refused);
    assert!(
        result
            .reason
            .as_deref()
            .unwrap()
            .ends_with("(OperationCanceledException): The operation was canceled.")
    );
    assert_eq!(canceled.statuses.phases(), [Phase::Refused]);
    assert!(!canceled.made.get());
    assert!(canceled.world.borrow().events("system:").is_empty());

    let mut session = Shell::new(World::admitted());
    session.system.session = Err(Failure::new(
        "UnauthorizedAccessException",
        "The guardian requires service session zero.",
    ));
    let result = ended(session.run());
    assert_eq!(result.phase, Phase::Refused);
    assert!(result.known_not_submitted && result.native_released);
    assert!(
        result.reason.as_deref().unwrap().ends_with(
            "(UnauthorizedAccessException): The guardian requires service session zero."
        )
    );
    assert_eq!(session.statuses.phases(), [Phase::Starting, Phase::Refused]);
    assert!(!session.made.get(), "no host before the session check");
    assert!(session.world.borrow().events("exclusion:").is_empty());
    assert_eq!(session.world.borrow().port_calls, 0);
    assert_eq!(session.files.creates.get(), 1);
}

/// A second owner, managed or native, is refused cleanly before its host is
/// made, while the first holds the exclusion.
#[test]
fn a_second_owner_is_refused_by_the_exclusion() {
    let machine = Machine::default();
    let mut first = Shell::on(World::admitted(), &machine);
    first.world.borrow_mut().release = Release::Failed { native_error: 6 };
    first.caller = first.caller.clone().after_pauses(1, Cause::Auto);
    let Exit::Parked(parked) = first.run() else {
        panic!("an unconfirmed release parks");
    };
    // The unresolved owner keeps the exclusion, its pin and its status.
    assert!(parked.exclusion.is_some() && machine.0.get());
    assert!(parked.recovery.as_ref().unwrap().retains_pin());
    assert_eq!(parked.status.phase, Phase::RecoveryRequired);
    assert!(parked.status.unresolved);
    assert_eq!(
        first.files.creates.get(),
        0,
        "recovery is published, never recorded"
    );
    assert!(first.world.borrow().events("exclusion:release").is_empty());

    let mut second = Shell::on(World::admitted(), &machine);
    let result = ended(second.run());
    assert_eq!(result.phase, Phase::Refused);
    assert!(
        result
            .reason
            .as_deref()
            .unwrap()
            .ends_with(&format!("(InvalidOperationException): {OWNER_ACTIVE}"))
    );
    assert!(!second.made.get());
    assert_eq!(second.world.borrow().port_calls, 0);
    assert!(
        machine.0.get(),
        "the refusal leaves the first owner's exclusion"
    );
    drop(parked);
}

/// `RecordOwnerResult` creates the result new: an earlier result makes this
/// owner's recording fail, and the run is left for read-only
/// reconciliation instead of a second record (Program.cs 324-361).
#[test]
fn the_result_is_recorded_once() {
    let mut shell = Shell::new(World::admitted());
    shell.caller = shell.caller.clone().after_pauses(1, Cause::Auto);
    let earlier = status::refused(operation(), 2, EndReason::None, "first".into());
    (&shell.files).create_run_root(operation()).unwrap();
    (&shell.files)
        .create_owner_result(operation(), &earlier.encode())
        .unwrap();
    let Exit::Parked(parked) = shell.run() else {
        panic!("a colliding record parks");
    };
    assert_eq!(parked.status.phase, Phase::RecoveryRequired);
    assert_eq!(
        parked.status.failure.as_deref(),
        Some(
            "Owned fan session needs read-only reconciliation (IOException): The file already exists."
        )
    );
    assert!(parked.status.stop_confirmed);
    assert_eq!(parked.status.end_reason, EndReason::CallerRequest);
    // Auto completed and released, so the exclusion went with it.
    assert!(parked.exclusion.is_none() && !shell.machine.0.get());
    assert_eq!(auto_handbacks(&shell.world), 1);
    assert_eq!(shell.files.creates.get(), 2);
    assert_eq!(shell.files.result().unwrap().as_bytes(), earlier.encode());
    assert_eq!(
        shell.statuses.phases().last(),
        Some(&Phase::RecoveryRequired),
        "the colliding Completed is never published"
    );
    assert!(!shell.statuses.phases().contains(&Phase::Completed));
}

/// This build's owner role, with no Windows host, refuses after the
/// exclusion and records it, and the exclusion goes with the refusal.
#[test]
fn the_unavailable_host_refuses_after_the_exclusion() {
    let mut shell = Shell::new(World::admitted());
    let result = ended(shell.run_with(|| {
        super::unavailable::make(Handles {
            stop_requested: std::sync::Arc::new(|| false),
            ownership_still_delegated: Box::new(|| true),
            original_service_running: std::sync::Arc::new(|| true),
        })
    }));
    assert_eq!(result.phase, Phase::Refused);
    assert!(
        result
            .reason
            .as_deref()
            .unwrap()
            .ends_with(&format!("(InvalidOperationException): {NO_HOST}"))
    );
    assert!(shell.position("exclusion:take") < shell.position("exclusion:release"));
    assert!(!shell.machine.0.get());
    assert_eq!(shell.files.creates.get(), 1);
}

// ---------------------------------------------------------------- vectors

fn reason(value: i64) -> StopReason {
    match value {
        0 => StopReason::None,
        1 => StopReason::ExplicitAuto,
        2 => StopReason::CallerDisconnected,
        3 => StopReason::LeaseExpired,
        other => panic!("reason {other}"),
    }
}

/// `So6120GuardianSignals` over managed's manual clock.
#[test]
fn leases_replay_managed_signals() {
    const MS: i64 = 10_000;
    let vectors = vectors();
    for row in vectors["signals"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let millis = |key: &str| Duration::from_millis(row[key].as_u64().unwrap());
        let mut now = 0i64;
        let mut lease = Lease::new(now, millis("leaseMs"), millis("startupLeaseMs")).unwrap();
        let steps = row["steps"].as_array().unwrap();
        let expect = row["expect"].as_array().unwrap();
        assert_eq!(steps.len(), expect.len(), "{name}");
        for (index, (step, expected)) in steps.iter().zip(expect).enumerate() {
            let mut returned = None;
            if let Some(advance) = step.get("advanceMs") {
                now += advance.as_i64().unwrap() * MS;
            } else if step.get("check").is_some() {
                lease.check(now);
            } else if let Some(byte) = step.get("receive") {
                returned = Some(lease.receive(u8::try_from(byte.as_u64().unwrap()).unwrap(), now));
            } else if step.get("disconnect").is_some() {
                lease.disconnected();
            } else {
                panic!("{name}: step {step}");
            }
            assert_eq!(returned, expected["returned"].as_bool(), "{name} {index}");
            assert_eq!(
                lease.reason(),
                reason(expected["reason"].as_i64().unwrap()),
                "{name} {index}"
            );
            assert_eq!(
                lease.first_heartbeat(),
                expected["first"].as_bool().unwrap(),
                "{name} {index}"
            );
        }
    }
}

#[test]
fn leases_keep_managed_bounds() {
    let ms = Duration::from_millis;
    assert!(Lease::new(0, ms(100), ms(100)).is_some());
    assert!(Lease::new(0, ms(30_000), ms(30_000)).is_some());
    assert!(Lease::new(0, ms(99), ms(100)).is_none());
    assert!(Lease::new(0, ms(30_001), ms(30_001)).is_none());
    assert!(Lease::new(0, ms(5_000), ms(4_999)).is_none());
    assert!(Lease::new(0, ms(5_000), ms(30_001)).is_none());
}

/// A row's status, built as `Program.cs` builds it for its kind.
fn row_snapshot(step: &Value) -> Snapshot {
    let operation = step["operation"]
        .as_str()
        .map_or_else(operation, |text| OperationId::parse(text).unwrap());
    let revision = step["revision"].as_i64().unwrap_or(1);
    let end = match step["endReason"].as_i64().unwrap_or(0) {
        0 => EndReason::None,
        5 => EndReason::CallerRequest,
        other => panic!("end reason {other}"),
    };
    let text = |key: &str| step[key].as_str().map(str::to_owned);
    let stop_confirmed = step["stopConfirmed"].as_bool().unwrap_or(false);
    let built = match step["kind"].as_str().unwrap() {
        "starting" => status::starting(operation, revision),
        "stopped" => status::stopped(
            operation,
            revision,
            i32::try_from(step["power"].as_i64().unwrap()).unwrap(),
        ),
        "returning" => status::returning(
            operation,
            revision,
            stop_confirmed,
            step["stoppedObserved"].as_bool().unwrap(),
            end,
            text("reason").unwrap(),
        ),
        "completed" => status::completed(operation, revision, stop_confirmed, end, text("reason")),
        "refused" => status::refused(operation, revision, end, text("reason").unwrap()),
        "recovery" => status::recovery(
            operation,
            revision,
            stop_confirmed,
            end,
            text("reason"),
            text("failure").unwrap(),
        ),
        "startupRefused" => status::startup_refused(operation, step["error"].as_str().unwrap()),
        kind => panic!("kind {kind}"),
    };
    Snapshot {
        owner_exited: step["ownerExited"].as_bool().unwrap_or(false),
        ..built
    }
}

/// `FanStopGuardianStore.RecordOwnerResult` over a store in memory: each
/// outcome and the file left behind. Managed's missing store directory is
/// `DirectoryNotFoundException`; the owner's reservation read reports any
/// missing entry as `NotFound`.
#[test]
fn owner_results_replay_managed_records() {
    let vectors = vectors();
    for row in vectors["ownerResult"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let files = if row["reserved"].as_bool().unwrap() {
            MemoryFiles::reserved(None)
        } else {
            MemoryFiles::default()
        };
        let steps = row["steps"].as_array().unwrap();
        let outcomes = row["outcomes"].as_array().unwrap();
        for (step, outcome) in steps.iter().zip(outcomes) {
            let outcome = outcome.as_str().unwrap();
            let snapshot = row_snapshot(step);
            match store::record_owner_result(&&files, &snapshot) {
                Ok(()) => assert_eq!(outcome, "accepted", "{name}"),
                Err(error) if outcome == "DirectoryNotFoundException" => {
                    assert_eq!(error.kind(), io::ErrorKind::NotFound, "{name}");
                }
                Err(error) => assert_eq!(store::exception(&error), outcome, "{name}"),
            }
        }
        assert_eq!(files.result().as_deref(), row["file"].as_str(), "{name}");
    }
}

#[test]
fn the_startup_refusal_is_recorded_before_acquisition() {
    let files = MemoryFiles::reserved(None);
    super::owner::record_startup_refusal(&&files, operation(), "IOException").unwrap();
    let vectors = vectors();
    let row = vectors["ownerResult"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "result/startup-refusal")
        .unwrap();
    assert_eq!(files.result().as_deref(), row["file"].as_str());
}

// ----------------------------------------------------------------- launch

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

const STORE: &str = r"C:\ProgramData\OpenBlade\FanStopGuardian";
const COMPACT: &str = "6f1c2b6e1d2a4c559a3e0f3c5a7b9d10";

#[test]
fn launch_admits_managed_roles() {
    let run = Run {
        pipe: "OpenBlade.FanStop.abc".into(),
        operation: operation(),
        store: STORE.into(),
    };
    assert_eq!(
        launch::parse(&strings(&[
            "--proxy",
            "OpenBlade.FanStop.abc",
            COMPACT,
            STORE
        ])),
        Some(Role::Proxy(run.clone()))
    );
    let owner = launch::owner_arguments(&run, 12, 34, 56);
    assert_eq!(
        launch::parse(&owner),
        Some(Role::Owner {
            run,
            control: 12,
            job: 34,
            caller: 56
        })
    );
    // Managed's case-insensitive store comparison and upper-case N format.
    assert!(
        launch::parse(&strings(&[
            "--proxy",
            "OpenBlade.FanStop.abc",
            &COMPACT.to_uppercase(),
            r"D:\data\fanstopguardian"
        ]))
        .is_some()
    );
}

#[test]
fn launch_refuses_everything_else() {
    let long = format!("OpenBlade.FanStop.{}", "x".repeat(111));
    let refused: &[&[&str]] = &[
        &["--proxy", "OpenBlade.FanStop.a", COMPACT],
        &["--owner", "OpenBlade.FanStop.a", COMPACT, STORE],
        &["--proxy", "OpenBlade.Other.a", COMPACT, STORE],
        &["--proxy", &long, COMPACT, STORE],
        &[
            "--proxy",
            "OpenBlade.FanStop.a",
            "00000000000000000000000000000000",
            STORE,
        ],
        &[
            "--proxy",
            "OpenBlade.FanStop.a",
            "6f1c2b6e-1d2a-4c55-9a3e-0f3c5a7b9d10",
            STORE,
        ],
        &[
            "--proxy",
            "OpenBlade.FanStop.a",
            COMPACT,
            r"C:\ProgramData\OpenBlade\Other",
        ],
        &[
            "--proxy",
            "OpenBlade.FanStop.a",
            COMPACT,
            r"C:\ProgramData\..\FanStopGuardian",
        ],
        &[
            "--proxy",
            "OpenBlade.FanStop.a",
            COMPACT,
            r"C:\ProgramData\OpenBlade\FanStopGuardian\",
        ],
        &[
            "--proxy",
            "OpenBlade.FanStop.a",
            COMPACT,
            r"\\server\share\FanStopGuardian",
        ],
        &[
            "--proxy",
            "OpenBlade.FanStop.a",
            COMPACT,
            r"C:FanStopGuardian",
        ],
        &[
            "--proxy",
            "OpenBlade.FanStop.a",
            COMPACT,
            r"C:/ProgramData/FanStopGuardian",
        ],
        &[
            "--proxy",
            "OpenBlade.FanStop.a",
            COMPACT,
            r"C:\ProgramData. \FanStopGuardian",
        ],
        &["--Proxy", "OpenBlade.FanStop.a", COMPACT, STORE],
        &[
            "--owner",
            "OpenBlade.FanStop.a",
            COMPACT,
            STORE,
            "--control",
            "1",
            "--job",
            "0",
            "--caller",
            "3",
        ],
        &[
            "--owner",
            "OpenBlade.FanStop.a",
            COMPACT,
            STORE,
            "--control",
            "1",
            "--job",
            "+2",
            "--caller",
            "3",
        ],
        &[
            "--owner",
            "OpenBlade.FanStop.a",
            COMPACT,
            STORE,
            "--control",
            "1",
            "--job",
            "2",
            "--caller",
            " 3",
        ],
        &[
            "--owner",
            "OpenBlade.FanStop.a",
            COMPACT,
            STORE,
            "--job",
            "1",
            "--control",
            "2",
            "--caller",
            "3",
        ],
        &[
            "--proxy",
            "OpenBlade.FanStop.a",
            COMPACT,
            STORE,
            "--control",
            "1",
            "--job",
            "2",
            "--caller",
            "3",
        ],
    ];
    for args in refused {
        assert_eq!(launch::parse(&strings(args)), None, "{args:?}");
    }
    // Exactly 128 UTF-16 units is admitted.
    let bounded = format!("OpenBlade.FanStop.{}", "x".repeat(110));
    assert!(launch::parse(&strings(&["--proxy", &bounded, COMPACT, STORE])).is_some());
}

/// Managed `AppendArgument`'s quoting, which the CRT reads back verbatim.
#[test]
fn command_lines_quote_like_managed() {
    assert_eq!(
        launch::command_line(&[
            r"C:\Program Files\OpenBlade\OpenBlade.FanStop.Guardian.exe",
            "--owner"
        ])
        .unwrap(),
        r#""C:\Program Files\OpenBlade\OpenBlade.FanStop.Guardian.exe" "--owner""#
    );
    assert_eq!(launch::command_line(&[r"a\"]).unwrap(), r#""a\\""#);
    assert_eq!(launch::command_line(&[r#"a\"b"#]).unwrap(), r#""a\\\"b""#);
    assert_eq!(launch::command_line(&[r"a\\b"]).unwrap(), r#""a\\b""#);
    assert_eq!(launch::command_line(&[""]).unwrap(), r#""""#);
    assert_eq!(launch::command_line(&["a\0b"]), None);
}

#[test]
fn the_proxy_signals_and_identity_ticks_match_managed() {
    assert_eq!(launch::proxy_signal(false), 1);
    assert_eq!(launch::proxy_signal(true), 2);
    // FILETIME 0 is 1601-01-01, .NET tick 504911232000000000.
    assert_eq!(launch::utc_ticks(0), Some(504_911_232_000_000_000));
    assert_eq!(launch::utc_ticks(u64::MAX), None);
}

// ---------------------------------------------------------------- handles

/// A store whose reservation the test replaces or removes.
struct PendingFile(RefCell<Option<Vec<u8>>>);

impl RunFiles for PendingFile {
    fn read_pending(&self, _: usize) -> io::Result<Vec<u8>> {
        self.0
            .borrow()
            .clone()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
    fn create_run_root(&self, _: OperationId) -> io::Result<()> {
        unreachable!("the host's signals never write the store")
    }
    fn create_owner_result(&self, _: OperationId, _: &[u8]) -> io::Result<()> {
        unreachable!("the host's signals never write the store")
    }
}

struct TestService(std::sync::atomic::AtomicBool);

impl ServiceProcess for TestService {
    fn running(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[test]
fn the_host_signals_come_from_the_caller_store_and_service() {
    let reservation = Reservation {
        operation_id: operation(),
        service_pid: 42,
        service_start_utc_ticks: 621_355_968_000_000_000,
        settings: FanStopSettings::default(),
    };
    let signals = std::sync::Arc::new(Signals::new());
    let service = std::sync::Arc::new(TestService(true.into()));
    let files = Rc::new(PendingFile(RefCell::new(Some(reservation.encode()))));
    let Handles {
        stop_requested,
        mut ownership_still_delegated,
        original_service_running,
    } = Handles::new(signals.clone(), service.clone(), files.clone(), reservation);

    assert!(!stop_requested());
    assert!(ownership_still_delegated());
    assert!(original_service_running());
    // The sampler's reader thread asks for the Service from its own thread.
    let elsewhere = original_service_running.clone();
    assert!(std::thread::spawn(move || elsewhere()).join().unwrap());

    // A changed reservation, then a missing one, is no longer delegated.
    let changed = Reservation {
        service_pid: 43,
        ..reservation
    };
    *files.0.borrow_mut() = Some(changed.encode());
    assert!(!ownership_still_delegated());
    *files.0.borrow_mut() = None;
    assert!(!ownership_still_delegated());
    *files.0.borrow_mut() = Some(reservation.encode());
    assert!(ownership_still_delegated());

    service.0.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(!original_service_running());

    signals.cancel();
    assert!(stop_requested());
}
