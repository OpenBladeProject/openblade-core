//! The guardian process shell over the owner engine's own fakes: every
//! scenario runs the real `fan_stop_owner` engine, so an Auto counted here
//! is an EC selector handback the engine wrote.

use super::handles::{self, Observed, ServiceProcess};
use super::host;
use super::launch::{self, Role, Run};
use super::lease::Channel;
use super::lease::{Caller, Cause, Lease, Signals, StopReason};
use super::outbox::Outbox;
use super::owner::{Exit, HOLD_INTERVAL, OWNER_ACTIVE, Owner, OwnerSystem, PANIC, Publish};
use super::store::{self, RunFiles};
use crate::fan_stop_host::{
    AdapterChannel, ChannelFailure, QueryReport, Shell as HostShell, TemperatureSource,
};
use crate::fan_stop_owner::tests::{
    ADAPTER_BATTERY, Shared, TestClock, TestHost, Unreadable, World, auto_handbacks, fixture,
    request,
};
use crate::fan_stop_owner::{Clock, Failure, Host, SafetyBinding, StopRequest};
use core::cell::{Cell, RefCell};
use core::time::Duration;
use openblade_domain::fan_stop::admission::service::ADMISSION_REFUSED;
use openblade_domain::fan_stop::contract::Contract;
use openblade_domain::fan_stop::guardian::{Phase, Snapshot, status};
use openblade_domain::fan_stop::mailbox::Release;
use openblade_domain::fan_stop::reservation::{OperationId, Reservation};
use openblade_domain::fan_stop::sampler::Reading;
use openblade_domain::fan_stop::{EndReason, FanStopSettings};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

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
    /// The adapter answers this from this pause on.
    adapter: Cell<Option<(usize, i32)>>,
    /// This pause panics.
    panic_at: Cell<Option<usize>>,
    clock: RefCell<Option<TestClock>>,
    world: Shared,
}

impl TestCaller {
    fn new(world: &Shared) -> Self {
        Self(Rc::new(CallerState {
            cause: Cell::new(None),
            pauses: Cell::new(0),
            script: Cell::new(None),
            adapter: Cell::new(None),
            panic_at: Cell::new(None),
            clock: RefCell::new(None),
            world: world.clone(),
        }))
    }

    fn after_pauses(self, pauses: usize, cause: Cause) -> Self {
        self.0.script.set(Some((pauses, cause)));
        self
    }

    fn adapter_after(self, pauses: usize, adapter: i32) -> Self {
        self.0.adapter.set(Some((pauses, adapter)));
        self
    }

    fn panicking_at(self, pauses: usize) -> Self {
        self.0.panic_at.set(Some(pauses));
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
        if let Some((at, adapter)) = self.0.adapter.get()
            && at == pauses
        {
            self.0.world.borrow_mut().adapter = Ok(adapter);
        }
        assert_ne!(
            self.0.panic_at.get(),
            Some(pauses),
            "the caller fake panicked"
        );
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
    /// The Service is observed so from this observation on; running before.
    service_from: Option<(usize, Observed)>,
    service_checks: usize,
}

impl TestSystem {
    fn new(machine: &Machine, world: &Shared) -> Self {
        Self {
            machine: machine.clone(),
            world: world.clone(),
            session: Ok(()),
            service_from: None,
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

    fn service(&mut self) -> Observed {
        self.service_checks += 1;
        match self.service_from {
            Some((at, observed)) if self.service_checks >= at => observed,
            _ => Observed::Running,
        }
    }
}

/// The store in memory: the reservation and the run's entries.
#[derive(Default)]
struct MemoryFiles {
    pending: Option<Vec<u8>>,
    roots: RefCell<Vec<OperationId>>,
    results: RefCell<BTreeMap<String, Vec<u8>>>,
    creates: Cell<usize>,
    /// The run root fails its check, as `Store::create_run_root` refuses a
    /// root its verification rejects.
    run_root_rejected: bool,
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
        if self.run_root_rejected {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "untrusted configuration security descriptor",
            ));
        }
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
    request: StopRequest,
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
            request: request(),
            world,
        }
    }

    fn run(&mut self) -> Exit<TestExclusion, TestHost, TestCaller, Statuses, TestClock> {
        let host = self.host.take();
        let made = self.made.clone();
        self.run_with(move |_| {
            made.set(true);
            Ok(host.unwrap())
        })
    }

    fn run_with<H: Host, C: Clock>(
        &mut self,
        make: impl FnOnce(&StopRequest) -> Result<(H, C), Failure>,
    ) -> Exit<TestExclusion, H, TestCaller, Statuses, C> {
        let system = std::mem::replace(
            &mut self.system,
            TestSystem::new(&self.machine, &self.world),
        );
        Owner {
            request: self.request,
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

    fn last_position(&self, event: &str) -> usize {
        let world = self.world.borrow();
        world
            .log
            .iter()
            .rposition(|logged| logged == event)
            .unwrap_or_else(|| panic!("{event} missing: {:?}", world.log))
    }
}

/// A host factory's refusal.
const NOT_MADE: &str = "The guardian host could not be made.";

fn unmade(_: &StopRequest) -> Result<(TestHost, TestClock), Failure> {
    Err(Failure::new("InvalidOperationException", NOT_MADE))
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
    let result = ended(shell.run_with(move |_| Ok((host, clock))));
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
    shell.system.service_from = Some((3, Observed::Exited));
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

/// The journal a completed run leaves in its root.
fn complete_journal() -> Vec<u8> {
    let mut first = Shell::new(World::admitted());
    first.caller = first.caller.clone().after_pauses(1, Cause::Auto);
    assert_eq!(ended(first.run()).phase, Phase::Completed);
    first.world.borrow().journal.clone().unwrap()
}

/// Nothing was pinned or sent to the port.
fn nothing_acquired(shell: &Shell) {
    let world = shell.world.borrow();
    assert!(world.events("pin:").is_empty(), "{:?}", world.log);
    assert_eq!(world.port_calls, 0);
}

/// An earlier journal in this run's root, as the engine inspects it before
/// acquisition, reaches the Service as the engine decides, with nothing
/// acquired:
/// - a complete journal is refused and published, and recorded while no
///   earlier `owner-result.json` exists;
/// - a present journal it cannot read, or an unresolved one, is published
///   for read-only reconciliation, never recorded, and parks with the
///   exclusion;
/// - a store it cannot verify is refused, recorded and published;
/// - a run root it cannot verify cannot record that refusal either, since
///   recording creates and checks the same root: managed's recording
///   failure, `RecoveryRequired`, published and parked with the exclusion
///   released (`FanStopGuardianTransport.cs` 148-150, `Program.cs`
///   332-359).
#[test]
fn each_earlier_journal_is_published_as_the_engine_decides() {
    let complete = complete_journal();

    let mut refused = Shell::new(World::admitted());
    refused.world.borrow_mut().journal = Some(complete.clone());
    let result = ended(refused.run());
    assert_eq!(result.phase, Phase::Refused);
    assert!(
        result
            .reason
            .as_deref()
            .unwrap()
            .contains("already complete")
    );
    assert_eq!(refused.statuses.phases(), [Phase::Starting, Phase::Refused]);
    assert_eq!(refused.files.creates.get(), 1);
    assert!(
        !refused.machine.0.get(),
        "the refusal releases the exclusion"
    );
    nothing_acquired(&refused);

    let mut unresolved = World::admitted();
    unresolved.journal = Some(complete[..complete.len() - 1].to_vec());
    let mut unreadable = World::admitted();
    unreadable.journal = Some(complete.clone());
    unreadable.journal_unreadable = Some(Unreadable::File(32));
    for (world, failure) in [
        (unresolved, "unresolved"),
        (unreadable, "exists but could not be read"),
    ] {
        let mut shell = Shell::new(world);
        let Exit::Parked(parked) = shell.run() else {
            panic!("an earlier journal that needs reconciliation parks");
        };
        assert_eq!(parked.status.phase, Phase::RecoveryRequired);
        let published = parked.status.failure.as_deref().unwrap();
        assert!(published.contains(failure), "{published}");
        let recovery = parked.recovery.as_ref().unwrap();
        assert!(!recovery.retains_port() && !recovery.retains_pin());
        assert!(parked.exclusion.is_some() && shell.machine.0.get());
        assert_eq!(
            shell.statuses.phases(),
            [Phase::Starting, Phase::RecoveryRequired]
        );
        assert_eq!(shell.files.creates.get(), 0, "recovery is never recorded");
        nothing_acquired(&shell);
    }

    let unverifiable = || {
        let mut world = World::admitted();
        world.journal_unreadable = Some(Unreadable::Root(5));
        Shell::new(world)
    };
    let mut store = unverifiable();
    let result = ended(store.run());
    assert_eq!(result.phase, Phase::Refused);
    assert!(
        result
            .reason
            .as_deref()
            .unwrap()
            .contains("(UnauthorizedAccessException): The run's journal could not be inspected: ")
    );
    assert_eq!(store.statuses.phases(), [Phase::Starting, Phase::Refused]);
    assert_eq!(store.files.creates.get(), 1);
    nothing_acquired(&store);

    let mut root = unverifiable();
    root.files.run_root_rejected = true;
    let Exit::Parked(parked) = root.run() else {
        panic!("a refusal the run root cannot record parks");
    };
    assert_eq!(parked.status.phase, Phase::RecoveryRequired);
    let published = parked.status.failure.as_deref().unwrap();
    assert!(
        published.ends_with(
            "(UnauthorizedAccessException): untrusted configuration security descriptor"
        ),
        "{published}"
    );
    assert!(parked.exclusion.is_none() && !root.machine.0.get());
    assert_eq!(
        root.statuses.phases(),
        [Phase::Starting, Phase::RecoveryRequired]
    );
    assert_eq!(root.files.creates.get(), 0);
    nothing_acquired(&root);
}

/// A host that cannot be made is refused after the exclusion and recorded,
/// and the exclusion goes with the refusal.
#[test]
fn a_host_that_cannot_be_made_is_refused_after_the_exclusion() {
    let mut shell = Shell::new(World::admitted());
    let result = ended(shell.run_with(unmade));
    assert_eq!(result.phase, Phase::Refused);
    assert!(
        result
            .reason
            .as_deref()
            .unwrap()
            .ends_with(&format!("(InvalidOperationException): {NOT_MADE}"))
    );
    assert!(shell.position("exclusion:take") < shell.position("exclusion:release"));
    // A Refused lets the exclusion go before its result is recorded.
    assert!(shell.position("exclusion:release") < shell.position("files:owner-result"));
    assert!(!shell.machine.0.get());
    assert_eq!(shell.files.creates.get(), 1);
}

// ------------------------------------------------------- the composition

/// No 07/8C exchange in these tests.
struct NoChannel;

impl AdapterChannel for NoChannel {
    fn exchange(
        &mut self,
        _: &'static Contract,
        _: &QueryReport,
        _: Instant,
        _: &mut dyn FnMut() -> bool,
    ) -> Result<[u8; 90], ChannelFailure> {
        panic!("no adapter exchange in this test")
    }
}

/// A temperature source whose preparation reports that it began, then
/// blocks until the test releases it. It never reads.
struct HeldPreparation {
    began: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

impl TemperatureSource for HeldPreparation {
    fn prepare(&mut self) -> Result<bool, String> {
        let _ = self.began.send(());
        let _ = self.release.recv();
        Ok(true)
    }

    fn read(&mut self, _: bool, _: &Arc<AtomicBool>) -> Result<Reading, String> {
        panic!("no cycle starts in this test")
    }
}

fn reservation() -> Reservation {
    Reservation {
        operation_id: operation(),
        service_pid: 42,
        service_start_utc_ticks: 621_355_968_000_000_000,
        settings: FanStopSettings::default(),
    }
}

/// The host's signals over the production caller, a running Service and
/// the reservation.
fn host_shell(signals: &Arc<Signals>) -> HostShell {
    let reservation = reservation();
    handles::shell(
        signals.clone(),
        Arc::new(TestService(Observed::Running.into())),
        Rc::new(PendingFile(RefCell::new(Some(reservation.encode())))),
        reservation,
    )
}

/// The owner role makes the Windows host for the request `stop` runs, on
/// the one clock it hands `stop` too.
#[test]
fn the_owner_role_makes_the_windows_host_for_the_request_on_one_clock() {
    let request = request();
    let signals = Arc::new(Signals::new());
    let unused = || -> HeldPreparation { panic!("no sampler in this test") };
    let (host, clock) = host::windows_host(&request, host_shell(&signals), NoChannel, unused);
    assert_eq!(host.run(), request.operation);
    assert_eq!(host.clock(), clock);
}

/// The caller's stop reaches the composed host's sampler preparation and
/// ends it at once, far inside its 10 s bound. No cycle starts, so no
/// volatile admission or temperature is read.
#[test]
fn the_callers_stop_ends_the_composed_sampler_preparation() {
    let signals = Arc::new(Signals::new());
    let (began, begun) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel::<()>();
    let mut source = Some(HeldPreparation {
        began,
        release: held,
    });
    let (mut host, _) =
        host::windows_host(&request(), host_shell(&signals), NoChannel, move || {
            source.take().expect("one sampler")
        });
    let stopping = {
        let signals = signals.clone();
        std::thread::spawn(move || {
            begun.recv().unwrap();
            signals.cancel();
        })
    };
    let started = Instant::now();
    let binding = SafetyBinding {
        console: 1,
        service_pid: 42,
    };
    let worker = host.start_safety(FanStopSettings::default(), binding);
    assert_eq!(
        worker.err().as_deref(),
        Some("TaskCanceledException; canceled=True")
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    stopping.join().unwrap();
    drop(release);
}

/// A host made for another run is refused before its journal is read or
/// anything is acquired, whatever that root holds, and the refusal is
/// recorded and published.
#[test]
fn a_host_for_another_run_is_refused_before_acquisition() {
    let complete = complete_journal();
    for unreadable in [None, Some(Unreadable::File(32))] {
        let mut world = World::admitted();
        world.run = OperationId::parse("00112233-4455-6677-8899-aabbccddeeff").unwrap();
        world.journal = Some(complete.clone());
        world.journal_unreadable = unreadable;
        let mut shell = Shell::new(world);
        let result = ended(shell.run());
        assert_eq!(result.phase, Phase::Refused, "{unreadable:?}");
        assert!(result.reason.as_deref().unwrap().ends_with(
            "(InvalidOperationException): The guardian host's run root is not this run's."
        ));
        assert!(shell.made.get());
        assert_eq!(shell.statuses.phases(), [Phase::Starting, Phase::Refused]);
        assert_eq!(shell.files.creates.get(), 1);
        assert!(!shell.machine.0.get(), "the refusal releases the exclusion");
        assert_eq!(shell.world.borrow().journal_reads, 0);
        nothing_acquired(&shell);
    }
}

/// The shell's host forwards each acquisition gate of the host it wraps:
/// the SYSTEM session, the delegated ownership, the original Service and
/// the developer marker. Each refuses Stop before anything is acquired.
#[test]
fn the_shell_host_forwards_every_acquisition_gate() {
    type Script = fn(&mut World);
    let handoff = format!("(InvalidOperationException): {ADMISSION_REFUSED}");
    let cases: [(Script, &str); 4] = [
        (
            |world| world.system_session_fails_at = Some(1),
            "(UnauthorizedAccessException): The fan guardian requires",
        ),
        (|world| world.delegated = false, &handoff),
        (|world| world.service_running = false, &handoff),
        (
            |world| world.developer_marker = Some("developer attempt".into()),
            "(IOException): developer attempt",
        ),
    ];
    for (script, expected) in cases {
        let mut world = World::admitted();
        script(&mut world);
        let mut shell = Shell::new(world);
        // A gate that is not forwarded lets Stop start; end it at once.
        shell.caller = shell.caller.clone().after_pauses(1, Cause::Auto);
        let result = ended(shell.run());
        assert_eq!(result.phase, Phase::Refused, "{expected}");
        let reason = result.reason.as_deref().unwrap();
        assert!(reason.contains(expected), "{reason}");
        assert_eq!(shell.statuses.phases(), [Phase::Starting, Phase::Refused]);
        assert!(!shell.machine.0.get(), "the refusal releases the exclusion");
        nothing_acquired(&shell);
    }
}

/// Which protection rule guards which object in the production shell: the
/// effective image rule only for the images, the store's directory rule
/// for the store and each run root, managed's owner and DACL rule for
/// `pending.json`, and the guardian-store identity once, before the
/// reservation is read. Whether `same_directory` compares the volume is
/// not observable here: the tests have no second volume.
#[test]
fn each_store_object_is_checked_by_its_own_rule() {
    const SOURCE: &str = include_str!("windows.rs");
    // The store file rule and the installed image rule the Service's client
    // shares.
    const SHARED: &str = include_str!("../fan_stop_store.rs");
    const INSTALLATION: &str = include_str!("../guardian_installation.rs");
    fn body(source: &'static str, start: &str, end: &str) -> &'static str {
        let from = source.find(start).unwrap_or_else(|| panic!("{start}"));
        let length = source[from..].find(end).unwrap();
        &source[from..from + length]
    }
    let calls = |code: &str, name: &str| code.matches(&format!("{name}(")).count();
    // The guardian's own image and the Service's, each with its directory.
    assert_eq!(calls(SOURCE, "pin_installed_image"), 2);
    assert_eq!(calls(SOURCE, "pin_image_admitting"), 0);
    let image = body(INSTALLATION, "pub(crate) fn pin_installed_image(", "\n}\n");
    assert!(image.contains("pin_image_admitting(image, trusted_image)"));
    let image = body(INSTALLATION, "pub(crate) fn pin_image_admitting(", "\n}\n");
    assert!(image.contains("verify_descriptor(&directory, rule)"));
    assert!(image.contains("verify_descriptor(&file, rule)"));
    // The proxy holds its verified image until the owner exists.
    let proxy = body(SOURCE, "fn run_proxy(", "\n}\n");
    let started = proxy.find("start_owner(executable").unwrap();
    assert!(proxy.find("drop((read, lifetime, image))").unwrap() > started);
    assert_eq!(calls(SOURCE, "verify_protected_directory"), 2);
    let open = body(SOURCE, "    fn open(path: &Path)", "\n    }\n");
    let root = body(SOURCE, "    fn run_root(", "\n    }\n");
    assert_eq!(calls(open, "verify_protected_directory"), 1);
    assert_eq!(calls(root, "verify_protected_directory"), 1);
    // The reservation through the shared protected read, which verifies the
    // file on its own handle before reading it.
    assert_eq!(calls(SOURCE, "verify_protected_file"), 0);
    let pending = body(SOURCE, "    fn read_pending(", "\n    }\n");
    assert!(pending.contains("read_protected_file(&self.directory, PENDING, limit)"));
    assert_eq!(
        openblade_domain::fan_stop::reservation::PENDING,
        "pending.json"
    );
    let read = body(SHARED, "pub(crate) fn read_protected_file(", "\n}\n");
    assert_eq!(calls(read, "verify_protected_file"), 1);
    assert!(read.find("verify_protected_file(") < read.find("read_to_end("));
    assert_eq!(calls(SOURCE, "is_guardian_store"), 1);
    let run = body(SOURCE, "fn run() -> io::Result<i32> {", "\n}\n");
    assert_eq!(calls(run, "is_guardian_store"), 1);
    assert!(run.find("is_guardian_store(") < run.find("read_reservation("));
}

/// The production caller, bounded so that a hold loop that misses its loss
/// fails instead of running on. Its first pause while held loses the proxy
/// channel.
#[derive(Clone)]
struct LosingSignals {
    signals: Arc<Signals>,
    pauses: Rc<Cell<usize>>,
}

impl Caller for LosingSignals {
    fn stopped(&self) -> Option<Cause> {
        self.signals.stopped()
    }

    fn pause(&self, duration: Duration) {
        let pauses = self.pauses.get() + 1;
        assert!(pauses < 20, "the hold loop missed the caller's loss");
        self.pauses.set(pauses);
        if pauses == 1 {
            self.signals.disconnected(Channel::Proxy);
        }
        self.signals.pause(duration);
    }
}

/// Losing the proxy channel while held ends Stop in exactly one Auto
/// through the shell's composition: the production caller signals, the
/// shell's host and the engine, over the engine's fakes below the host.
#[test]
fn a_lost_caller_ends_in_one_auto_through_the_composition() {
    let (world, host, clock) = fixture(World::admitted());
    let signals = Arc::new(Signals::new());
    let caller = LosingSignals {
        signals: signals.clone(),
        pauses: Rc::default(),
    };
    let machine = Machine::default();
    let files = MemoryFiles::reserved(Some(&world));
    let statuses = Statuses {
        sent: Rc::default(),
        world: world.clone(),
    };
    let exit = Owner {
        request: request(),
        system: TestSystem::new(&machine, &world),
        files: &files,
        publish: statuses.clone(),
        caller: caller.clone(),
    }
    .execute(|request| {
        assert_eq!(request.operation, operation());
        Ok((host, clock))
    });
    let result = ended(exit);
    assert_eq!(result.phase, Phase::Completed);
    assert_eq!(caller.pauses.get(), 1);
    assert_eq!(signals.stopped(), Some(Cause::Lost));
    assert_eq!(auto_handbacks(&world), 1);
    assert_eq!(
        statuses.phases(),
        [
            Phase::Starting,
            Phase::Stopped,
            Phase::ReturningToAutomatic,
            Phase::Completed
        ]
    );
    assert_eq!(files.creates.get(), 1);
    assert!(!machine.0.get());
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

/// The package recipe puts both images beside each other in an epoch's app
/// folder under these names, so the guardian finds itself and its Service there
/// (`native_package::tests::guardian_role` pins the recipe's).
#[test]
fn the_guardian_and_its_service_have_their_package_names() {
    assert_eq!(launch::IMAGE_NAME, "OpenBlade.FanStop.Guardian.exe");
    assert_eq!(launch::SERVICE_IMAGE_NAME, "OpenBlade.Service.exe");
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
    assert_eq!(launch::proxy_signal(Observed::Running), Some(1));
    assert_eq!(launch::proxy_signal(Observed::Exited), Some(2));
    assert_eq!(launch::proxy_signal(Observed::Lost), None);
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

struct TestService(std::sync::Mutex<Observed>);

impl ServiceProcess for TestService {
    fn observe(&self) -> Observed {
        *self.0.lock().unwrap()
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
    let signals = Arc::new(Signals::new());
    let service = Arc::new(TestService(Observed::Running.into()));
    let files = Rc::new(PendingFile(RefCell::new(Some(reservation.encode()))));
    let HostShell {
        stop_requested,
        mut ownership_still_delegated,
        original_service_running,
    } = handles::shell(signals.clone(), service.clone(), files.clone(), reservation);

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

    // An exited Service, and one whose evidence was lost, are not running.
    for observed in [Observed::Exited, Observed::Lost] {
        *service.0.lock().unwrap() = observed;
        assert!(!original_service_running(), "{observed:?}");
    }

    signals.cancel();
    assert!(stop_requested());
}

/// Only a Service seen running is running: a lost observation ends Stop as
/// an exit does.
#[test]
fn a_lost_service_observation_ends_the_hold() {
    assert!(Observed::Running.running());
    assert!(!Observed::Exited.running());
    assert!(!Observed::Lost.running());

    let mut shell = Shell::new(World::admitted());
    shell.system.service_from = Some((2, Observed::Lost));
    let result = ended(shell.run());
    assert_eq!(result.phase, Phase::Completed);
    assert_eq!(result.end_reason, EndReason::CallerRequest);
    assert_eq!(auto_handbacks(&shell.world), 1);
    assert_eq!(shell.world.borrow().events("shell:pause").len(), 1);
}

// ------------------------------------------------------- the real caller

const SECOND: Duration = Duration::from_secs(1);

/// Both first heartbeats at the process's origin.
fn renewed() -> Signals {
    let signals = Signals::new();
    assert!(signals.receive_at(Channel::Service, 1, Duration::ZERO));
    assert!(signals.receive_at(Channel::Proxy, 1, Duration::ZERO));
    signals
}

/// A lost channel, or an undefined byte, is the caller's loss.
#[test]
fn a_lost_channel_stops_the_owner() {
    for channel in [Channel::Service, Channel::Proxy] {
        let signals = renewed();
        assert_eq!(signals.stopped(), None);
        signals.disconnected(channel);
        assert_eq!(signals.stopped(), Some(Cause::Lost), "{channel:?}");

        let signals = renewed();
        assert!(!signals.receive(channel, 7));
        assert_eq!(signals.stopped(), Some(Cause::Lost), "{channel:?}");
    }
}

/// An explicit Auto from either channel is the caller's Auto, and outranks
/// a loss on the other.
#[test]
fn an_explicit_auto_is_the_callers_auto() {
    for (auto, lost) in [
        (Channel::Service, Channel::Proxy),
        (Channel::Proxy, Channel::Service),
    ] {
        let signals = renewed();
        assert!(!signals.receive(auto, 2));
        assert_eq!(signals.stopped(), Some(Cause::Auto), "{auto:?}");

        let signals = renewed();
        signals.disconnected(lost);
        assert_eq!(signals.stopped(), Some(Cause::Lost));
        assert!(!signals.receive(auto, 2));
        assert_eq!(signals.stopped(), Some(Cause::Auto), "{auto:?}");
    }
}

/// Managed `WhenAll(FirstHeartbeat)`: both channels, in either order.
#[test]
fn the_handshake_needs_both_first_heartbeats() {
    for (first, second) in [
        (Channel::Service, Channel::Proxy),
        (Channel::Proxy, Channel::Service),
    ] {
        let signals = Signals::new();
        assert!(!signals.await_first_heartbeats(Duration::ZERO));
        assert!(signals.receive(first, 1));
        assert!(!signals.await_first_heartbeats(Duration::from_millis(20)));
        assert!(signals.receive(second, 1));
        assert!(signals.await_first_heartbeats(Duration::ZERO));
        assert_eq!(signals.stopped(), None);
    }
    // A stop ends the wait at once.
    let signals = Signals::new();
    signals.cancel();
    let started = Instant::now();
    assert!(!signals.await_first_heartbeats(10 * SECOND));
    assert!(started.elapsed() < 5 * SECOND);
    assert_eq!(signals.stopped(), Some(Cause::Lost));
}

/// The watchdog lapses each channel's lease on its own: five seconds after
/// its last renewal, ten before its first heartbeat.
#[test]
fn the_watchdog_lapses_either_lease() {
    for (lapsing, renewing) in [
        (Channel::Proxy, Channel::Service),
        (Channel::Service, Channel::Proxy),
    ] {
        let signals = renewed();
        assert!(signals.receive_at(renewing, 1, 4 * SECOND));
        signals.check_at(4 * SECOND);
        assert_eq!(signals.stopped(), None);
        signals.check_at(6 * SECOND);
        assert_eq!(signals.stopped(), Some(Cause::Lost), "{lapsing:?}");

        // The other channel renews every four seconds; this one never
        // sends its first heartbeat.
        let signals = Signals::new();
        for at in [0, 4, 8] {
            assert!(signals.receive_at(renewing, 1, at * SECOND));
        }
        signals.check_at(9 * SECOND);
        assert_eq!(signals.stopped(), None, "the startup lease");
        assert!(signals.receive_at(renewing, 1, 10 * SECOND));
        signals.check_at(11 * SECOND);
        assert_eq!(signals.stopped(), Some(Cause::Lost), "{lapsing:?}");
    }
}

/// A stop ends the hold loop's wait early; without one it runs out.
#[test]
fn a_stop_ends_the_pause() {
    let signals = Signals::new();
    signals.cancel();
    let started = Instant::now();
    signals.pause(10 * SECOND);
    assert!(started.elapsed() < 5 * SECOND);

    let signals = Arc::new(renewed());
    let lost = {
        let signals = signals.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            signals.disconnected(Channel::Service);
        })
    };
    let started = Instant::now();
    signals.pause(10 * SECOND);
    assert!(started.elapsed() < 5 * SECOND);
    lost.join().unwrap();
    assert_eq!(signals.stopped(), Some(Cause::Lost));

    let signals = renewed();
    let started = Instant::now();
    signals.pause(Duration::from_millis(50));
    assert!(started.elapsed() >= Duration::from_millis(50));
}

// --------------------------------------------------------------- statuses

fn snapshot(revision: i64) -> Snapshot {
    status::starting(operation(), revision)
}

/// The channel keeps the newest unsent status, and a close still drains
/// it: the terminal status is sent before the owner exits.
#[test]
fn the_outbox_keeps_the_newest_and_drains_before_it_ends() {
    let outbox = Outbox::default();
    outbox.publish(snapshot(1));
    outbox.publish(snapshot(2));
    outbox.close();
    outbox.publish(snapshot(3));
    assert_eq!(outbox.next().map(|sent| sent.revision), Some(2));
    assert_eq!(outbox.next(), None);

    // A writer waiting on an empty outbox takes the next status, and is
    // released by the close.
    let outbox = Outbox::default();
    let writer = {
        let outbox = outbox.clone();
        std::thread::spawn(move || (outbox.next(), outbox.next()))
    };
    std::thread::sleep(Duration::from_millis(50));
    outbox.publish(snapshot(4));
    std::thread::sleep(Duration::from_millis(50));
    outbox.close();
    let (first, second) = writer.join().unwrap();
    assert_eq!(first.map(|sent| sent.revision), Some(4));
    assert_eq!(second, None);
}

// ------------------------------------------------------------ the owner

/// A confirmed power source change while held is republished as Stopped
/// (Program.cs 280-289).
#[test]
fn a_power_change_while_held_is_republished() {
    let mut shell = Shell::new(World::admitted());
    shell.caller = shell
        .caller
        .clone()
        .adapter_after(1, ADAPTER_BATTERY)
        .after_pauses(12, Cause::Auto);
    let result = ended(shell.run());
    assert_eq!(
        result.phase,
        Phase::Completed,
        "{:?}",
        shell.world.borrow().log
    );
    let sent = shell.statuses.sent.borrow();
    let stopped: Vec<Option<i32>> = sent
        .iter()
        .filter(|status| status.phase == Phase::Stopped)
        .map(|status| status.observed_power)
        .collect();
    assert_eq!(stopped.len(), 2, "{stopped:?}");
    assert_ne!(stopped[0], stopped[1]);
    assert_eq!(auto_handbacks(&shell.world), 1);
}

/// Managed refuses an ill-formed Stop policy before any status, the
/// session check, the exclusion or a host (202-204).
#[test]
fn an_ill_formed_policy_is_refused_before_starting() {
    let mut shell = Shell::new(World::admitted());
    shell.request.settings.end_mode = 99;
    let result = ended(shell.run());
    assert_eq!(result.phase, Phase::Refused);
    assert!(
        result
            .reason
            .as_deref()
            .unwrap()
            .ends_with("(InvalidDataException): Guardian reservation has an invalid Stop policy.")
    );
    assert_eq!(shell.statuses.phases(), [Phase::Refused]);
    assert!(!shell.made.get());
    assert!(shell.world.borrow().events("system:").is_empty());
    assert!(shell.world.borrow().events("exclusion:").is_empty());
    assert_eq!(shell.files.creates.get(), 1);
}

/// A Refused whose recording fails reports the recording's failure and no
/// progress reason, after the exclusion has gone with the refusal.
#[test]
fn a_failed_refused_record_reports_the_recording_failure() {
    let mut shell = Shell::new(World::admitted());
    let earlier = status::refused(operation(), 2, EndReason::None, "first".into());
    (&shell.files).create_run_root(operation()).unwrap();
    (&shell.files)
        .create_owner_result(operation(), &earlier.encode())
        .unwrap();
    let Exit::Parked(parked) = shell.run_with(unmade) else {
        panic!("a colliding record parks");
    };
    assert_eq!(parked.status.phase, Phase::RecoveryRequired);
    assert_eq!(
        parked.status.failure.as_deref(),
        Some(
            "Owned fan session needs read-only reconciliation (IOException): The file already exists."
        )
    );
    assert_eq!(parked.status.reason, None);
    assert!(!parked.status.stop_confirmed);
    assert!(parked.exclusion.is_none() && !shell.machine.0.get());
    // The run's own attempt to record follows the release.
    assert!(shell.position("exclusion:release") < shell.last_position("files:owner-result"));
    assert_eq!(
        shell.statuses.phases(),
        [Phase::Starting, Phase::RecoveryRequired]
    );
}

fn assert_panic_parked<X, H: Host, C: Clock>(
    shell: &Shell,
    exit: Exit<X, H, TestCaller, Statuses, C>,
    message: &str,
) {
    let Exit::Parked(parked) = exit else {
        panic!("a panic after acquisition parks");
    };
    assert!(parked.exclusion.is_some() && shell.machine.0.get());
    assert!(shell.world.borrow().events("exclusion:release").is_empty());
    assert_eq!(parked.status.phase, Phase::RecoveryRequired);
    assert!(parked.status.unresolved);
    let failure = parked.status.failure.as_deref().unwrap();
    assert!(
        failure.starts_with(&format!(
            "Owned fan session needs read-only reconciliation ({PANIC}): "
        )) && failure.contains(message),
        "{failure}"
    );
    assert_eq!(
        shell.statuses.phases().last(),
        Some(&Phase::RecoveryRequired)
    );
    assert_eq!(shell.files.creates.get(), 0, "published, never recorded");
    assert_eq!(auto_handbacks(&shell.world), 0, "no speculative Auto");
}

/// A panic while Stop is held parks with the exclusion, the pin and the
/// port: nothing is released by the unwind (managed's catch, 324-361).
#[test]
fn a_panic_while_held_parks_holding_everything() {
    let mut shell = Shell::new(World::admitted());
    shell.caller = shell.caller.clone().panicking_at(2);
    let exit = shell.run();
    assert_panic_parked(&shell, exit, "the caller fake panicked");
    assert_eq!(
        shell.statuses.phases(),
        [Phase::Starting, Phase::Stopped, Phase::RecoveryRequired]
    );
    let world = shell.world.borrow();
    assert!(world.events("pin:release").is_empty());
    assert!(world.events("port:release").is_empty());
}

/// A panic building the host, after the exclusion, parks with it too.
#[test]
fn a_panic_making_the_host_parks_with_the_exclusion() {
    let mut shell = Shell::new(World::admitted());
    let exit = shell.run_with(|_| -> Result<(TestHost, TestClock), Failure> {
        panic!("the host fake panicked")
    });
    assert_panic_parked(&shell, exit, "the host fake panicked");
    assert_eq!(
        shell.statuses.phases(),
        [Phase::Starting, Phase::RecoveryRequired]
    );
}
