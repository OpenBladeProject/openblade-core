//! The owner composition over offline fakes: a scripted EC controller
//! behind the byte port, scripted admission readers, an in-memory journal,
//! a stepped clock and a scripted safety sampler. Nothing here opens a
//! device, a driver, a file, a registry key or a service.
//!
//! No managed test drives this composition (managed builds it only inside
//! the live guardian process), so the orderings are pinned against the
//! managed source at base 47385a96:
//! - `OpenBlade.FanStop.Guardian/Program.cs`: identity then `Acquire`
//!   (210-212), the USB-C read (216), `EnterStopped` (225),
//!   `BeginOwnedStop` and the coast (236-253), the held loop (259-292),
//!   `ReturningToAutomatic` before `ReturnToAutomatic` (299-301), the port
//!   before the pin (306-307), and the catch's Refused/RecoveryRequired
//!   split with retention (324-359), after the caller's stop first (202);
//! - `OpenBlade.FanStop.Core/So6120DirectDutySession.cs`: `FreshAdmission`
//!   and `Reassess` (181-214), `Fence` with `deferredFence` (225-233), the
//!   transfer record before I/O (244), the operation fence (293),
//!   `ClaimEntry`/`ClaimExit` (387-395), `RecordIntent` before
//!   `WriteAndConfirm` (400-412), `Prepare` and `AdmitPublication`
//!   (465-480);
//! - `OpenBlade.FanStop.Core/So6120OwnedStopSession.cs`: the stop-aware
//!   coast wait (92, 97) and `VerifyOwnedStop` (115-150);
//! - `OpenBlade.FanStop.Guardian/So6120ServiceDutyPlatform.cs`: `Acquire`'s
//!   stop check (76) and its admission between the pin and the port (154).

use super::platform::{MAILBOX_OPTIONS, truncated};
use super::stop::DutyRead;
use super::*;
use openblade_domain::fan_stop::admission::SourceError;
use openblade_domain::fan_stop::admission::capture::{
    ControllerSource, Controllers, SessionSource, SmbiosSource, SmbiosUnavailable, Stage,
};
use openblade_domain::fan_stop::admission::driver::{
    DRIVER_TARGET, DriverContent, DriverSource, HeldDriver, INPOUT_DRIVER, SERVICE_KERNEL_DRIVER,
    SERVICE_RUNNING, ServiceState,
};
use openblade_domain::fan_stop::admission::hid::{self, HidProbe, HidSource};
use openblade_domain::fan_stop::admission::host::{
    Architecture, HostKey, HostSource, PlatformEvidence,
};
use openblade_domain::fan_stop::admission::service::ADMISSION_REFUSED;
use openblade_domain::fan_stop::contract::Contract;
use openblade_domain::fan_stop::duty::OWNED_STOP_AUTO_LIMIT;
use openblade_domain::fan_stop::journal::{
    self, Entry, Files, PortResult, Recovery as JournalRecovery, port_effect,
};
use openblade_domain::fan_stop::mailbox::{
    BytePort, Mailbox, MailboxField, Options, PortRaised, Release,
};
use openblade_domain::fan_stop::reservation::OperationId;
use openblade_domain::fan_stop::sampler::{Reading, SafetySnapshot, SessionMetadata};
use openblade_domain::fan_stop::{EndReason, FanStopSettings};
use std::cell::{Cell, RefCell};
use std::io;
use std::rc::Rc;
use std::time::Duration;

const SERVICE_PID: i32 = 42;
/// The console session every capture reports.
const CONSOLE: u32 = 7;
/// `DateTime.UnixEpoch.Ticks`.
const SERVICE_START: i64 = 621_355_968_000_000_000;
const SECOND: i64 = 10_000_000;
const DRIVER_PATH: &str = r"C:\Windows\System32\Drivers\inpoutx64.sys";
/// `AdapterPowerState` wire values (`sampler::classify`).
const ADAPTER_USB_C: i32 = 1;
const ADAPTER_PLUGGED_IN: i32 = 2;
pub(crate) const ADAPTER_BATTERY: i32 = 9;
/// Managed record kinds (`Entry::kind`).
const INTENT_KIND: i32 = 4;
const TRANSFER_BEGIN_KIND: i32 = 5;
const REQUEST_PREPARED_KIND: i32 = 6;
const PUBLICATION_KIND: i32 = 7;
/// The managed owned-Stop entry writes, in order: zero staging, the bit 6
/// override, then FE last (`So6120DirectDutyCoordinator.EnterCore`).
const STOP_WRITES: [&str; 4] = [
    "ec:write B8=00",
    "ec:write B9=00",
    "ec:write F0=51",
    "ec:write 1A=FE",
];

fn contract() -> &'static Contract {
    &Contract::ALL[0]
}

// ------------------------------------------------------------------ world

/// The simulated EC: actual duty follows staging while the direct-duty
/// selector is active, and the tachometers stop with zero actual duty.
struct Controller {
    mailbox: [u8; 256],
    registers: [u8; 256],
    index: u8,
    /// A write to this register is acknowledged but not applied.
    ignored_write: Option<u8>,
    /// A write publish to this register performs, then returns a lost
    /// result.
    ambiguous_write: Option<u8>,
    /// Reads of the command byte each command needs before it clears (0
    /// or 1: at once). Every further poll waits the poll interval.
    polls: usize,
    /// The next commands each need this many polls instead, once.
    slow_once: Vec<usize>,
    /// Polls the published command still needs.
    pending: usize,
    /// Reads of the first tachometer that still report a coasting fan
    /// under zero actual direct duty.
    coasting_reads: usize,
}

impl Controller {
    fn baseline() -> Self {
        let mut controller = Self {
            mailbox: [0; 256],
            registers: [0; 256],
            index: 0,
            ignored_write: None,
            ambiguous_write: None,
            polls: 0,
            slow_once: Vec::new(),
            pending: 0,
            coasting_reads: 0,
        };
        for (register, value) in [
            (0xF0, 0x11),
            (0xB8, 10),
            (0xB9, 20),
            (0xB2, 183),
            (0xB0, 50),
            (0xB1, 60),
            (0x08, 21),
            (0x09, 22),
            (0x06, 1),
        ] {
            controller.registers[register] = value;
        }
        controller
    }

    /// Completes one command and returns the event it logs.
    fn publish(&mut self, command: u8) -> String {
        let target = self.mailbox[0x91];
        let event = if command == 0xA1 {
            let value = self.mailbox[0xA0];
            if self.ignored_write != Some(target) {
                self.registers[usize::from(target)] = value;
            }
            format!("ec:write {target:02X}={value:02X}")
        } else {
            format!("ec:read {target:02X}")
        };
        if command == 0xA1 {
            self.settle();
        }
        if command == 0xA0 {
            self.mailbox[0xA0] = self.registers[usize::from(target)];
            if target == 0x08
                && self.coasting_reads > 0
                && self.registers[0x1A] == 0xFE
                && self.registers[0xB0] == 0
            {
                self.coasting_reads -= 1;
                self.mailbox[0xA0] = 12;
            }
        }
        self.mailbox[0x94] = 0x80;
        let polls = if self.slow_once.is_empty() {
            self.polls
        } else {
            self.slow_once.remove(0)
        };
        self.pending = polls.saturating_sub(1);
        self.mailbox[0x93] = if self.pending > 0 { command } else { 0 };
        event
    }

    fn settle(&mut self) {
        let direct = self.registers[0x1A] == 0xFE;
        self.registers[0xB0] = if direct { self.registers[0xB8] } else { 50 };
        self.registers[0xB1] = if direct { self.registers[0xB9] } else { 60 };
        self.registers[0x08] = if self.registers[0xB0] == 0 { 0 } else { 21 };
        self.registers[0x09] = if self.registers[0xB1] == 0 { 0 } else { 22 };
    }
}

/// A scripted change the world applies once.
#[derive(Clone, Debug)]
enum Effect {
    /// The caller is lost.
    Stop,
    /// The clock jumps ahead by these ticks.
    Advance(i64),
    /// A competing controller is reported from now on.
    Competing,
    /// The adapter query answers this and the AC line reads this.
    Power {
        adapter: Result<i32, ()>,
        ac_line: u8,
    },
    /// The next append of this record kind fails.
    FailAppend(i32),
}

/// An [`Effect`] applied once its events have been logged, in this order.
struct Trigger {
    events: Vec<&'static str>,
    seen: usize,
    effect: Effect,
}

/// Every effect the fakes perform or refuse, in one ordered log.
pub(crate) struct World {
    pub(crate) log: Vec<String>,
    now: Rc<Cell<i64>>,
    triggers: Vec<Trigger>,
    controller: Controller,
    /// Captures started (managed `ReadMetadata`), counted at the Host stage.
    captures: usize,
    /// This stage fails from this capture on.
    fail_stage: Option<(Stage, usize)>,
    /// A competing controller is reported from this capture on.
    competing_from: Option<usize>,
    competing: bool,
    pub(crate) delegated: bool,
    pub(crate) service_running: bool,
    pub(crate) developer_marker: Option<String>,
    /// The host's GUID source fails on these calls (1-based).
    empty_guids: Vec<u64>,
    /// The SYSTEM session reads so far, and the first (1-based) that fails.
    system_session_reads: usize,
    pub(crate) system_session_fails_at: Option<usize>,
    safety_start: Result<(), String>,
    safety_admitted: bool,
    safety_owned: bool,
    safety_end: Option<EndReason>,
    /// The detail of the first `Safety::end`.
    safety_end_detail: Option<String>,
    pub(crate) adapter: Result<i32, ()>,
    /// The channel's detail of a failed adapter query.
    adapter_detail: Option<String>,
    ac_line: u8,
    /// The mailbox open refuses: another owner is active in the process.
    owner_active: bool,
    pin_held: bool,
    pin_alive: bool,
    pub(crate) port_calls: usize,
    /// Port calls made while no held pin existed: must stay zero.
    port_calls_unpinned: usize,
    pub(crate) release: Release,
    pub(crate) stop: bool,
    /// The stop signal is raised on this clock wait.
    stop_on_wait: Option<usize>,
    waits: usize,
    /// The run whose root the host keeps its journal in.
    pub(crate) run: OperationId,
    pub(crate) journal: Option<Vec<u8>>,
    /// The journal read fails, before or after finding the file.
    pub(crate) journal_unreadable: Option<Unreadable>,
    /// Journal reads, found or not.
    pub(crate) journal_reads: usize,
    /// The first append of this record kind fails.
    fail_append: Option<i32>,
    /// Port calls made before the scripted append failure.
    port_calls_at_failure: Option<usize>,
}

/// A journal read that fails with a Win32 error: verifying the store or
/// run root, or opening or reading the file found there.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Unreadable {
    Root(i32),
    File(i32),
}

impl World {
    pub(crate) fn admitted() -> Self {
        Self {
            log: Vec::new(),
            now: Rc::new(Cell::new(1_000 * SECOND)),
            triggers: Vec::new(),
            controller: Controller::baseline(),
            captures: 0,
            fail_stage: None,
            competing_from: None,
            competing: false,
            delegated: true,
            service_running: true,
            developer_marker: None,
            empty_guids: Vec::new(),
            system_session_reads: 0,
            system_session_fails_at: None,
            safety_start: Ok(()),
            safety_admitted: true,
            safety_owned: false,
            safety_end: None,
            safety_end_detail: None,
            adapter: Ok(ADAPTER_USB_C),
            adapter_detail: None,
            ac_line: 1,
            owner_active: false,
            pin_held: true,
            pin_alive: false,
            port_calls: 0,
            port_calls_unpinned: 0,
            release: Release::Closed,
            stop: false,
            stop_on_wait: None,
            waits: 0,
            run: request().operation,
            journal: None,
            journal_unreadable: None,
            journal_reads: 0,
            fail_append: None,
            port_calls_at_failure: None,
        }
    }

    /// Scripts `effect` for once `events` have been logged in order.
    fn after(mut self, events: &[&'static str], effect: Effect) -> Self {
        self.triggers.push(Trigger {
            events: events.to_vec(),
            seen: 0,
            effect,
        });
        self
    }

    /// Logs `event`, then applies every trigger it completes.
    fn push(&mut self, event: impl Into<String>) {
        let event = event.into();
        let mut fired = Vec::new();
        for trigger in &mut self.triggers {
            if trigger.events.get(trigger.seen) == Some(&event.as_str()) {
                trigger.seen += 1;
                if trigger.seen == trigger.events.len() {
                    fired.push(trigger.effect.clone());
                }
            }
        }
        self.log.push(event);
        for effect in fired {
            match effect {
                Effect::Stop => {
                    self.stop = true;
                    self.log.push("caller:lost".into());
                }
                Effect::Advance(ticks) => self.now.set(self.now.get() + ticks),
                Effect::Competing => self.competing = true,
                Effect::Power { adapter, ac_line } => {
                    self.adapter = adapter;
                    self.ac_line = ac_line;
                }
                Effect::FailAppend(kind) => self.fail_append = Some(kind),
            }
        }
    }

    fn fails(&self, stage: Stage) -> bool {
        self.fail_stage
            .is_some_and(|(failing, from)| failing == stage && self.captures >= from)
    }

    pub(crate) fn events(&self, prefix: &str) -> Vec<String> {
        self.log
            .iter()
            .filter(|event| event.starts_with(prefix))
            .cloned()
            .collect()
    }

    fn position(&self, event: &str) -> Option<usize> {
        self.log.iter().position(|logged| logged == event)
    }
}

pub(crate) type Shared = Rc<RefCell<World>>;

// ------------------------------------------------------------------ clock

#[derive(Clone)]
pub(crate) struct TestClock {
    now: Rc<Cell<i64>>,
    world: Shared,
}

impl Clock for TestClock {
    fn now(&self) -> i64 {
        self.now.get()
    }

    fn wait(&self, duration: Duration) {
        let ticks = i64::try_from(duration.as_nanos() / 100).unwrap();
        self.now.set(self.now.get() + ticks);
        let mut world = self.world.borrow_mut();
        world.waits += 1;
        if world.stop_on_wait == Some(world.waits) {
            world.stop = true;
            world.log.push("caller:lost".into());
        }
    }
}

// --------------------------------------------------------------- port, pin

pub(crate) struct TestPort {
    world: Shared,
}

impl TestPort {
    fn call(&self) {
        let mut world = self.world.borrow_mut();
        world.port_calls += 1;
        if !world.pin_alive || !world.pin_held {
            world.port_calls_unpinned += 1;
        }
    }
}

const fn performed(value: u8, bytes_returned: u32) -> PortResult {
    PortResult {
        succeeded: true,
        bytes_returned,
        value,
        native_error: 0,
        effect: port_effect::PERFORMED,
    }
}

impl BytePort for TestPort {
    fn select(&mut self, field: MailboxField, _: Duration) -> Result<PortResult, PortRaised> {
        self.call();
        self.world.borrow_mut().controller.index = field.index();
        Ok(performed(0, 10))
    }

    fn read(&mut self, _: Duration) -> Result<PortResult, PortRaised> {
        self.call();
        let mut world = self.world.borrow_mut();
        let controller = &mut world.controller;
        let index = usize::from(controller.index);
        let value = controller.mailbox[index];
        if index == 0x93 && controller.pending > 0 {
            controller.pending -= 1;
            if controller.pending == 0 {
                controller.mailbox[0x93] = 0;
            }
        }
        Ok(performed(value, 1))
    }

    fn write(&mut self, value: u8, _: Duration) -> Result<PortResult, PortRaised> {
        self.call();
        let mut world = self.world.borrow_mut();
        let controller = &mut world.controller;
        let index = usize::from(controller.index);
        controller.mailbox[index] = value;
        if index != 0x93 {
            return Ok(performed(0, 10));
        }
        let ambiguous =
            value == 0xA1 && controller.ambiguous_write == Some(controller.mailbox[0x91]);
        let event = controller.publish(value);
        world.push(event);
        if ambiguous {
            return Ok(PortResult {
                succeeded: false,
                bytes_returned: 0,
                value: 0,
                native_error: 1167,
                effect: port_effect::MAY_HAVE_PERFORMED,
            });
        }
        Ok(performed(0, 10))
    }

    fn release(self) -> Release {
        let mut world = self.world.borrow_mut();
        world.push("port:release");
        world.release
    }
}

pub(crate) struct TestPin {
    world: Shared,
}

impl HeldDriver for TestPin {
    fn is_held(&self) -> bool {
        let world = self.world.borrow();
        world.pin_alive && world.pin_held
    }
    fn path(&self) -> &str {
        DRIVER_PATH
    }
    fn bytes(&self) -> Result<u64, SourceError> {
        Ok(INPOUT_DRIVER.bytes)
    }
}

impl Drop for TestPin {
    fn drop(&mut self) {
        let mut world = self.world.borrow_mut();
        world.pin_alive = false;
        world.push("pin:release");
    }
}

// ----------------------------------------------------------------- files

pub(crate) struct TestFiles {
    world: Shared,
}

fn record_event(entry: &Entry) -> String {
    match entry {
        Entry::Intent { mutation, .. } => {
            format!(
                "journal:intent {:02X}={:02X}",
                mutation.register.0, mutation.value
            )
        }
        Entry::TransferBegin(transfer) => match transfer.write_value {
            Some(value) => format!("journal:begin {:02X}={value:02X}", transfer.register.0),
            None => format!("journal:begin {:02X}", transfer.register.0),
        },
        Entry::Fence { reason, .. } => format!("journal:fence {reason}"),
        other => format!("journal:kind{}", other.kind()),
    }
}

impl Files for TestFiles {
    fn create_new(&self, header: &[u8]) -> io::Result<()> {
        let mut world = self.world.borrow_mut();
        if world.journal.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        world.journal = Some(header.to_vec());
        world.push("journal:create");
        Ok(())
    }

    fn append(&self, bytes: &[u8]) -> io::Result<()> {
        let body = &bytes[4..bytes.len() - 32];
        let (_, entry) = journal::json::decode(body).unwrap();
        let mut world = self.world.borrow_mut();
        if world.fail_append == Some(entry.kind()) {
            world.fail_append = None;
            world.port_calls_at_failure = Some(world.port_calls);
            world
                .log
                .push(format!("journal:failed kind{}", entry.kind()));
            return Err(io::Error::other("scripted append failure"));
        }
        world.push(record_event(&entry));
        world.journal.as_mut().unwrap().extend_from_slice(bytes);
        Ok(())
    }

    fn read(&self, _: usize) -> io::Result<Vec<u8>> {
        let mut world = self.world.borrow_mut();
        world.journal_reads += 1;
        if let Some(unreadable) = world.journal_unreadable {
            return Err(match unreadable {
                Unreadable::Root(code) => io::Error::from_raw_os_error(code),
                Unreadable::File(code) => {
                    PresentJournalUnreadable::wrap(io::Error::from_raw_os_error(code))
                }
            });
        }
        world
            .journal
            .clone()
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

// ---------------------------------------------------------------- safety

pub(crate) struct TestSafety {
    world: Shared,
}

impl TestSafety {
    fn snapshot(&self) -> SafetySnapshot {
        let world = self.world.borrow();
        SafetySnapshot {
            revision: 1,
            admission_started: 0,
            temperature_started: 0,
            completed: 0,
            owned: world.safety_owned,
            admitted: world.safety_admitted && world.safety_end.is_none(),
            reading: Reading {
                cpu: Some(40),
                gpu: Some(40),
                gpu_inactive: false,
                gpu_powered_down: false,
            },
            sample_age: 0,
            canceled: false,
            end_reason: world.safety_end.unwrap_or(EndReason::None),
            thermal_decision: None,
            detail: None,
        }
    }
}

impl Safety for TestSafety {
    fn wait_initial(&mut self) -> SafetySnapshot {
        self.snapshot()
    }
    fn begin_owned_stop(&mut self) -> SafetySnapshot {
        self.world.borrow_mut().safety_owned = true;
        self.snapshot()
    }
    fn read_fresh(&mut self) -> SafetySnapshot {
        self.snapshot()
    }
    fn current(&self) -> SafetySnapshot {
        self.snapshot()
    }
    fn end(&mut self, reason: EndReason, detail: &str) {
        let mut world = self.world.borrow_mut();
        world.safety_end.get_or_insert(reason);
        world
            .safety_end_detail
            .get_or_insert_with(|| detail.to_owned());
    }
    fn stop(&mut self) {
        self.world.borrow_mut().push("safety:stop");
    }
}

// ------------------------------------------------------------------ host

pub(crate) struct TestHost {
    world: Shared,
    ids: u64,
}

impl TestHost {
    fn step(&self, stage: Stage) -> Result<(), SourceError> {
        if self.world.borrow().fails(stage) {
            Err(SourceError::win32(5))
        } else {
            Ok(())
        }
    }
}

fn smbios_table(major: u8, minor: u8) -> Vec<u8> {
    let mut structures = vec![0u8; 0x18];
    structures[1] = 0x18;
    structures[0x16] = major;
    structures[0x17] = minor;
    structures.extend([0, 0, 0x7F, 4, 0, 0, 0, 0]);
    let mut raw = vec![0, 3, 4, 0];
    raw.extend(u32::try_from(structures.len()).unwrap().to_le_bytes());
    raw.extend(structures);
    raw
}

impl HostSource for TestHost {
    fn platform(&self) -> Result<PlatformEvidence, SourceError> {
        {
            let mut world = self.world.borrow_mut();
            world.captures += 1;
            world.push("capture");
        }
        self.step(Stage::Host)?;
        Ok(PlatformEvidence {
            is_windows: true,
            is_workstation: true,
            version: (10, 0, 26100, 0),
            architecture: Architecture::X64,
        })
    }

    fn registry(&self, _: HostKey, value: &str) -> Result<Option<String>, SourceError> {
        Ok(Some(
            match value {
                "SystemManufacturer" => contract().manufacturer(),
                "SystemProductName" => contract().product_name(),
                _ => "diagnostic",
            }
            .into(),
        ))
    }
}

impl SmbiosSource for TestHost {
    fn raw_table(&self) -> Result<Vec<u8>, SmbiosUnavailable> {
        if self.world.borrow().fails(Stage::Smbios) {
            return Err(SmbiosUnavailable { error: Some(87) });
        }
        let (major, minor) = contract().ec_version();
        Ok(smbios_table(
            u8::try_from(major).unwrap(),
            u8::try_from(minor).unwrap(),
        ))
    }
}

impl HidSource for TestHost {
    fn present_paths(&self) -> Result<Vec<String>, SourceError> {
        self.step(Stage::Hid)?;
        Ok(vec![format!(
            r"\\?\hid#vid_{:04x}&pid_{:04x}&mi_03&col01#fixture",
            contract().vendor_id(),
            contract().product_id()
        )])
    }

    fn probe(&self, _: &str) -> Result<HidProbe, SourceError> {
        Ok(HidProbe::Identity(hid::control_hid(contract())))
    }
}

impl SessionSource for TestHost {
    fn session(&self) -> Result<SessionMetadata, SourceError> {
        self.step(Stage::ConsoleAndPower)?;
        Ok(SessionMetadata {
            interactive: false,
            process_session: 0,
            console_session: CONSOLE,
            ac_line_status: self.world.borrow().ac_line,
        })
    }
}

impl DriverSource for TestHost {
    fn windows_directory(&self) -> Result<String, SourceError> {
        self.step(Stage::Driver)?;
        Ok(r"C:\Windows".into())
    }
    fn configured_image_path(&self) -> Result<Option<String>, SourceError> {
        Ok(Some(r"\SystemRoot\System32\drivers\inpoutx64.sys".into()))
    }
    fn service(&self) -> Result<ServiceState, SourceError> {
        Ok(ServiceState {
            service_type: SERVICE_KERNEL_DRIVER,
            status: SERVICE_RUNNING,
        })
    }
    fn is_reparse_point(&self, _: &str) -> Result<bool, SourceError> {
        Ok(false)
    }
    fn content(&self, _: &str) -> Result<DriverContent, SourceError> {
        Ok(DriverContent {
            bytes: INPOUT_DRIVER.bytes,
            sha256: Some(INPOUT_DRIVER.sha256.into()),
        })
    }
    fn dos_target(&self) -> Option<String> {
        Some(DRIVER_TARGET.into())
    }
}

impl ControllerSource for TestHost {
    fn controllers(&self) -> Result<Controllers, SourceError> {
        self.step(Stage::Controllers)?;
        let world = self.world.borrow();
        let competing = world.competing
            || world
                .competing_from
                .is_some_and(|from| world.captures >= from);
        Ok(Controllers {
            detected: if competing {
                vec!["RazerAppEngine".into()]
            } else {
                Vec::new()
            },
            open_blade_status: Some(SERVICE_RUNNING),
            writer_pids: vec![SERVICE_PID],
        })
    }
}

impl Host for TestHost {
    type Pin = TestPin;
    type Port = TestPort;
    type Files = TestFiles;
    type Safety = TestSafety;

    fn process_windows(&self) -> bool {
        true
    }
    fn process_x64(&self) -> bool {
        true
    }
    fn host_source(&self) -> &dyn HostSource {
        self
    }
    fn smbios_source(&self) -> &dyn SmbiosSource {
        self
    }
    fn hid_source(&self) -> &dyn HidSource {
        self
    }
    fn session_source(&self) -> &dyn SessionSource {
        self
    }
    fn driver_source(&self) -> &dyn DriverSource {
        self
    }
    fn controller_source(&self) -> &dyn ControllerSource {
        self
    }
    fn system_session(&self) -> bool {
        let mut world = self.world.borrow_mut();
        world.system_session_reads += 1;
        world
            .system_session_fails_at
            .is_none_or(|first| world.system_session_reads < first)
    }
    fn ownership_still_delegated(&mut self) -> bool {
        self.world.borrow().delegated
    }
    fn original_service_running(&mut self) -> bool {
        self.world.borrow().service_running
    }
    fn new_guid(&mut self) -> OperationId {
        self.ids += 1;
        if self.world.borrow().empty_guids.contains(&self.ids) {
            return OperationId::EMPTY;
        }
        OperationId::parse(&format!("00000000-0000-4000-8000-{:012x}", self.ids)).unwrap()
    }
    fn stop_requested(&self) -> bool {
        self.world.borrow().stop
    }
    fn developer_attempt_refusal(&mut self) -> Option<String> {
        self.world.borrow().developer_marker.clone()
    }
    fn pin_driver(
        &mut self,
        windows_directory: &str,
        metadata_file_path: Option<&str>,
    ) -> Result<TestPin, String> {
        assert_eq!(windows_directory, r"C:\Windows");
        assert_eq!(metadata_file_path, Some(DRIVER_PATH));
        let mut world = self.world.borrow_mut();
        world.pin_alive = true;
        world.push("pin:acquire");
        Ok(TestPin {
            world: self.world.clone(),
        })
    }
    fn open_mailbox(
        &mut self,
        pin: &TestPin,
        contract: &'static Contract,
        options: Options,
    ) -> Result<Mailbox<TestPort>, OpenRefused> {
        assert!(pin.is_held(), "the port opens only from a held pin");
        if self.world.borrow().owner_active {
            return Err(OpenRefused {
                kind: "InvalidOperationException",
                message: "An SO6120 owner is already active.".into(),
            });
        }
        self.world.borrow_mut().push("port:open");
        let port = TestPort {
            world: self.world.clone(),
        };
        Ok(Mailbox::new(contract, port, options))
    }
    fn query_adapter_power(&mut self, _: &'static Contract) -> Result<i32, PowerQueryFailed> {
        let mut world = self.world.borrow_mut();
        world.push("power:query");
        world.adapter.map_err(|()| PowerQueryFailed {
            error: "TimeoutException".into(),
            detail: world.adapter_detail.clone(),
        })
    }
    fn run(&self) -> OperationId {
        self.world.borrow().run
    }
    fn journal_files(&mut self) -> TestFiles {
        TestFiles {
            world: self.world.clone(),
        }
    }
    fn start_safety(
        &mut self,
        _: FanStopSettings,
        binding: SafetyBinding,
    ) -> Result<TestSafety, String> {
        assert_eq!(binding.service_pid, SERVICE_PID);
        // The first admitted capture's console session binds the sampler.
        assert_eq!(binding.console, CONSOLE);
        let mut world = self.world.borrow_mut();
        world.push("safety:start");
        world.safety_start.clone()?;
        Ok(TestSafety {
            world: self.world.clone(),
        })
    }
    fn returning_to_automatic(&mut self, returning: &Returning) {
        self.world.borrow_mut().push(format!(
            "publish:returning stopped={}; {}",
            returning.stopped_observed, returning.reason
        ));
    }
}

// --------------------------------------------------------------- harness

type Outcome = Started<TestHost, TestClock>;
type End = Terminal<TestHost, TestClock>;

pub(crate) fn request() -> StopRequest {
    StopRequest {
        operation: OperationId::parse("6f1c2b6e-1d2a-4c55-9a3e-0f3c5a7b9d10").unwrap(),
        service_pid: SERVICE_PID,
        service_start_utc_ticks: SERVICE_START,
        settings: FanStopSettings::default(),
    }
}

fn run(world: World) -> (Shared, Outcome, Rc<Cell<i64>>) {
    let now = world.now.clone();
    let world = Rc::new(RefCell::new(world));
    let host = TestHost {
        world: world.clone(),
        ids: 0,
    };
    let clock = TestClock {
        now: now.clone(),
        world: world.clone(),
    };
    let started = stop(request(), host, clock);
    (world, started, now)
}

fn holding(started: Outcome) -> StopOwner<TestHost, TestClock> {
    match started {
        Started::Holding { owner, .. } => *owner,
        Started::Ended(end) => panic!("Stop was not held: {}", describe(&end)),
    }
}

fn ended(started: Outcome) -> End {
    match started {
        Started::Holding { .. } => panic!("Stop is still held"),
        Started::Ended(end) => end,
    }
}

fn describe(end: &End) -> String {
    match end {
        Terminal::Completed {
            stop_confirmed,
            end_reason,
            reason,
        } => format!("Completed(stop_confirmed={stop_confirmed}; {end_reason:?}; {reason:?})"),
        Terminal::Refused { detail, end_reason } => format!("Refused({end_reason:?}; {detail})"),
        Terminal::RecoveryRequired(recovery) => format!("RecoveryRequired({})", recovery.failure),
    }
}

fn refused_detail(end: &End) -> &str {
    match end {
        Terminal::Refused { detail, .. } => detail,
        other => panic!("expected Refused: {}", describe(other)),
    }
}

fn recovery(end: &End) -> &Recovery<TestHost, TestClock> {
    match end {
        Terminal::RecoveryRequired(recovery) => recovery,
        other => panic!("expected RecoveryRequired: {}", describe(other)),
    }
}

fn ec_writes(world: &Shared) -> Vec<String> {
    world.borrow().events("ec:write")
}

/// Auto's selector handback (`AutoStep::Selector`): a non-FE selector.
pub(crate) fn auto_handbacks(world: &Shared) -> usize {
    ec_writes(world)
        .iter()
        .filter(|event| event.starts_with("ec:write 1A=") && !event.ends_with("=FE"))
        .count()
}

/// Refused before acquisition: nothing opened, written or journaled.
fn assert_untouched(world: &Shared) {
    let world = world.borrow();
    assert_eq!(world.port_calls, 0);
    assert!(world.position("port:open").is_none());
    assert!(world.journal.is_none());
}

/// Refused after acquisition: no EC command, the port then the pin
/// released (managed `session.Dispose()` before `acquisition.Dispose()`).
fn assert_released_without_command(world: &Shared) {
    let world = world.borrow();
    assert!(world.events("ec:").is_empty(), "{:?}", world.log);
    let port = world.position("port:release").expect("port released");
    let pin = world.position("pin:release").expect("pin released");
    assert!(port < pin, "the port closes before the pin is released");
    assert!(!world.pin_alive);
}

/// Before every EC write, its durable intent and then its durable transfer
/// record (managed `RecordIntent` before `WriteAndConfirm`, and
/// `BeginTransfer` before port I/O).
fn assert_intent_before_every_write(world: &Shared) {
    let world = world.borrow();
    let mut intent: Option<String> = None;
    let mut begin: Option<String> = None;
    for event in &world.log {
        if let Some(write) = event.strip_prefix("ec:write ") {
            assert_eq!(intent.as_deref(), Some(write), "{:?}", world.log);
            assert_eq!(begin.as_deref(), Some(write), "{:?}", world.log);
            intent = None;
            begin = None;
        } else if let Some(recorded) = event.strip_prefix("journal:intent ") {
            assert!(
                begin.is_none(),
                "intent after its transfer: {:?}",
                world.log
            );
            intent = Some(recorded.into());
        } else if let Some(recorded) = event
            .strip_prefix("journal:begin ")
            .filter(|recorded| recorded.contains('='))
        {
            begin = Some(recorded.into());
        }
    }
}

/// Every EC command (read or write) follows a capture taken after the
/// previous command (managed `FreshAdmission` in `Prepare` and
/// `AdmitPublication`).
fn assert_fresh_capture_before_every_command(world: &Shared) {
    let world = world.borrow();
    let mut captured = false;
    for event in &world.log {
        if event == "capture" {
            captured = true;
        } else if event.starts_with("ec:") {
            assert!(captured, "{event} reused an admission: {:?}", world.log);
            captured = false;
        }
    }
}

// ----------------------------------------------------------------- tests

#[test]
fn stop_holds_and_auto_completes_through_the_typed_mailbox() {
    let (world, started, now) = run(World::admitted());
    let mut owner = holding(started);
    {
        let world = world.borrow();
        // Program.cs `ExecuteOwner`: Acquire (sampler, pin, admitted again
        // with the pin, port), the USB-C read, then the journal.
        let order = [
            "safety:start",
            "pin:acquire",
            "port:open",
            "power:query",
            "journal:create",
        ]
        .map(|event| world.position(event).unwrap());
        assert!(order.is_sorted(), "{:?}", world.log);
        assert!(world.safety_owned, "BeginOwnedStop precedes held Stop");
    }
    assert_eq!(ec_writes(&world), STOP_WRITES);
    assert_intent_before_every_write(&world);
    assert_fresh_capture_before_every_command(&world);

    let DutyRead::Confirmed(snapshot) = owner.read_duty() else {
        panic!("the held Stop verifies");
    };
    assert_eq!((snapshot.actual1, snapshot.actual2), (0, 0));
    assert_eq!((snapshot.tach1, snapshot.tach2), (0, 0));

    // A held step past the two-second power age reads power again
    // (`PowerObservationDue`, `BeforeHeldStop`).
    now.set(now.get() + 3 * SECOND);
    let queries = world.borrow().events("power:query").len();
    let owner = holding(owner.hold());
    assert_eq!(world.borrow().events("power:query").len(), queries + 1);

    let end = owner.auto();
    let Terminal::Completed {
        stop_confirmed,
        end_reason,
        reason,
    } = &end
    else {
        panic!("{}", describe(&end));
    };
    assert!(*stop_confirmed);
    assert_eq!(*end_reason, EndReason::CallerRequest);
    assert_eq!(*reason, None);
    // Auto restores the captured controls selector-first.
    assert_eq!(
        ec_writes(&world)[4..],
        [
            "ec:write 1A=00",
            "ec:write F0=11",
            "ec:write B8=0A",
            "ec:write B9=14"
        ]
    );
    assert_eq!(auto_handbacks(&world), 1);
    assert_intent_before_every_write(&world);
    assert_fresh_capture_before_every_command(&world);
    let world = world.borrow();
    assert_eq!(world.port_calls_unpinned, 0);
    assert!(world.position("port:release").unwrap() < world.position("pin:release").unwrap());
    let inspection = journal::inspect_bytes(world.journal.as_deref().unwrap());
    assert_eq!(inspection.recovery(), JournalRecovery::Complete);
}

#[test]
fn every_capture_stage_refuses_before_acquisition() {
    for stage in [
        Stage::Host,
        Stage::Smbios,
        Stage::Hid,
        Stage::ConsoleAndPower,
        Stage::Driver,
        Stage::Controllers,
    ] {
        let mut world = World::admitted();
        world.fail_stage = Some((stage, 1));
        let (world, started, _) = run(world);
        let end = ended(started);
        refused_detail(&end);
        assert_untouched(&world);
        assert!(
            world.borrow().position("pin:acquire").is_none(),
            "{stage:?}"
        );
    }
}

#[test]
fn refusals_after_the_port_opens_send_no_command() {
    // Firmware selection reads the platform twice and acquisition captures
    // twice; the fifth capture is the USB-C read's admission, which
    // refuses without a query (`ReadPowerSource`). The Smbios stage is not
    // read again once the pin exists.
    for stage in [
        Stage::Host,
        Stage::Hid,
        Stage::ConsoleAndPower,
        Stage::Driver,
        Stage::Controllers,
    ] {
        let mut world = World::admitted();
        world.fail_stage = Some((stage, 5));
        let (world, started, _) = run(world);
        let end = ended(started);
        assert!(
            refused_detail(&end).contains("requires a resolved USB-C power source"),
            "{stage:?}: {}",
            describe(&end)
        );
        assert_eq!(
            world.borrow().safety_end_detail.as_deref(),
            Some(
                "Adapter-query admission refused before native submission (InvalidOperationException)."
            ),
            "{stage:?}"
        );
        assert!(world.borrow().position("power:query").is_none());
        assert_released_without_command(&world);
    }
    // A refused assessment at that capture names managed's
    // `RequireAdmission` exception.
    let mut world = World::admitted();
    world.competing_from = Some(5);
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(
        refused_detail(&end).contains("requires a resolved USB-C power source"),
        "{}",
        describe(&end)
    );
    assert_eq!(
        world.borrow().safety_end_detail.as_deref(),
        Some(
            "Adapter-query admission refused before native submission (InvalidOperationException)."
        )
    );
    assert!(world.borrow().position("power:query").is_none());
    // An assessment refusal (a competing controller) at the entry claim:
    // the session fences before its first transfer (`ClaimEntry`).
    let mut world = World::admitted();
    world.competing_from = Some(6);
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(
        refused_detail(&end).contains("cleanup checkpoint"),
        "{}",
        describe(&end)
    );
    assert_released_without_command(&world);
    let world = world.borrow();
    assert_eq!(world.events("journal:fence").len(), 1);
    // Refused at the claim's fresh admission: no claim and no transfer.
    assert!(world.events("journal:kind1").is_empty(), "{:?}", world.log);
    assert!(world.events("journal:begin").is_empty(), "{:?}", world.log);
}

#[test]
fn acquisition_refusals_open_nothing() {
    type Script = fn(&mut World);
    let handoff = format!("(InvalidOperationException): {ADMISSION_REFUSED}");
    // The script, the refusal, and whether the sampler had started.
    let cases: [(Script, &str, bool); 5] = [
        (|world| world.delegated = false, &handoff, false),
        (|world| world.service_running = false, &handoff, false),
        (
            |world| world.developer_marker = Some("developer attempt".into()),
            "(IOException): developer attempt",
            false,
        ),
        (
            |world| world.safety_start = Err("Unavailable".into()),
            "stage=CpuReaderPreparation; outcome=Unavailable",
            true,
        ),
        (
            |world| world.safety_admitted = false,
            "stage=ThermalEntry",
            true,
        ),
    ];
    for (script, expected, sampler_started) in cases {
        let mut world = World::admitted();
        script(&mut world);
        let (world, started, _) = run(world);
        let end = ended(started);
        assert!(
            refused_detail(&end).contains(expected),
            "{}",
            describe(&end)
        );
        assert_untouched(&world);
        assert_eq!(
            world.borrow().position("safety:start").is_some(),
            sampler_started,
            "{expected}"
        );
    }
}

#[test]
fn every_capture_first_requires_the_system_session() {
    // Each capture reads the identity once, before its sources. Firmware
    // selection reads the platform twice first, outside any capture.
    let (world, started, _) = run(World::admitted());
    assert!(matches!(started, Started::Holding { .. }));
    let reads = world.borrow().system_session_reads;
    assert_eq!(reads + 2, world.borrow().events("capture").len());
    assert!(reads >= 5, "{reads}");

    // Refused at the first capture: nothing is pinned, opened or recorded.
    let mut world = World::admitted();
    world.system_session_fails_at = Some(1);
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(
        refused_detail(&end).contains("(UnauthorizedAccessException): The fan guardian requires"),
        "{}",
        describe(&end)
    );
    assert_eq!(world.borrow().events("capture").len(), 2);
    assert!(world.borrow().events("pin:").is_empty());
    assert_untouched(&world);

    // Lost at the USB-C read's capture, the third, after acquisition's two
    // and the port's open: the read
    // is refused unsent and no command follows.
    let mut world = World::admitted();
    world.system_session_fails_at = Some(3);
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(
        refused_detail(&end).contains("requires a resolved USB-C power source"),
        "{}",
        describe(&end)
    );
    assert_eq!(
        world.borrow().safety_end_detail.as_deref(),
        Some(
            "Adapter-query admission refused before native submission (UnauthorizedAccessException)."
        )
    );
    assert_eq!(world.borrow().events("capture").len(), 2 + 2);
    assert!(world.borrow().position("power:query").is_none());
    assert_released_without_command(&world);
}

#[test]
fn an_empty_identifier_is_never_used() {
    // The controller session, before acquisition.
    let mut world = World::admitted();
    world.empty_guids = vec![1];
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(
        refused_detail(&end).contains("controller session identifier was unavailable"),
        "{}",
        describe(&end)
    );
    assert_untouched(&world);
    assert!(
        world.borrow().events("pin:").is_empty(),
        "{:?}",
        world.borrow().log
    );
    assert!(world.borrow().position("safety:start").is_none());

    // The first transfer's identifier, then its first request's: the
    // journal refuses to record either (`journal::apply`), so nothing is
    // submitted.
    for (call, records) in [(2, 0), (3, 1)] {
        let mut world = World::admitted();
        world.empty_guids = vec![call];
        let (world, started, _) = run(world);
        let end = ended(started);
        let world = world.borrow();
        assert!(
            world.events("ec:").is_empty(),
            "{call}: {}: {:?}",
            describe(&end),
            world.log
        );
        assert_eq!(
            world.events("journal:begin").len(),
            records,
            "{:?}",
            world.log
        );
    }
}

#[test]
fn entry_power_must_be_resolved_usb_c() {
    for adapter in [ADAPTER_PLUGGED_IN, ADAPTER_BATTERY] {
        let mut world = World::admitted();
        world.adapter = Ok(adapter);
        let (world, started, _) = run(world);
        let end = ended(started);
        assert!(refused_detail(&end).contains("USB-C"), "{}", describe(&end));
        assert_released_without_command(&world);
    }
    // An adapter query without a typed reply is unresolved: managed keeps
    // every resource for reconciliation (`NativeOperationUnresolved`).
    // The channel's open evidence reaches the failure.
    let mut world = World::admitted();
    world.adapter = Err(());
    world.adapter_detail = Some("control HID opened as ReadyWithAccessFallback".into());
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(
        describe(&end).contains(
            "native operation (TimeoutException: control HID opened as ReadyWithAccessFallback)."
        ),
        "{}",
        describe(&end)
    );
    let recovery = recovery(&end);
    assert!(recovery.retains_port() && recovery.retains_pin());
    let world = world.borrow();
    assert!(world.events("ec:").is_empty());
    assert!(world.position("port:release").is_none());
    assert!(world.pin_alive);
}

#[test]
fn a_failed_intent_record_submits_nothing() {
    let mut world = World::admitted();
    world.fail_append = Some(INTENT_KIND);
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(ec_writes(&world).is_empty(), "{:?}", world.borrow().log);
    assert!(!world.borrow().events("ec:read").is_empty());
    // No mutation was possible, so the release is confirmed and refused.
    assert!(
        refused_detail(&end).contains("cleanup checkpoint"),
        "{}",
        describe(&end)
    );
    assert_eq!(auto_handbacks(&world), 0);
}

#[test]
fn an_ambiguous_submission_fences_without_replay_or_auto() {
    let mut world = World::admitted();
    world.controller.ambiguous_write = Some(0xB9);
    let (world, started, _) = run(world);
    let end = ended(started);
    let recovery = recovery(&end);
    assert!(recovery.retains_port() && recovery.retains_pin());
    let world = world.borrow();
    // The ambiguous publish is the last EC command: no replay, no
    // alternate sequence and no Auto.
    let ambiguous = world.position("ec:write B9=00").unwrap();
    assert!(
        world.log[ambiguous + 1..]
            .iter()
            .all(|event| !event.starts_with("ec:"))
    );
    assert_eq!(
        world.events("ec:write"),
        ["ec:write B8=00", "ec:write B9=00"]
    );
    assert!(world.position("port:release").is_none());
    assert!(world.pin_alive);
    let inspection = journal::inspect_bytes(world.journal.as_deref().unwrap());
    assert_eq!(
        inspection.recovery(),
        JournalRecovery::ReadOnlyReconciliation
    );
    assert!(inspection.fenced);
}

#[test]
fn a_readback_mismatch_is_never_confirmed() {
    let mut world = World::admitted();
    world.controller.ignored_write = Some(0xB9);
    let (world, started, _) = run(world);
    let end = ended(started);
    // The performed write whose readback disagrees is unresolved: the
    // mailbox fences `CommandUnresolved`, entry stops before the selector,
    // and no Auto is attempted over an unexplained state.
    let recovery = recovery(&end);
    assert!(
        recovery.failure.contains("CommandUnresolved"),
        "{}",
        recovery.failure
    );
    assert!(recovery.retains_port() && recovery.retains_pin());
    assert_eq!(ec_writes(&world), ["ec:write B8=00", "ec:write B9=00"]);
    assert_eq!(auto_handbacks(&world), 0);
}

#[test]
fn caller_loss_while_held_reaches_auto_exactly_once() {
    let (world, started, _) = run(World::admitted());
    let owner = holding(started);
    world.borrow_mut().stop = true;
    let end = owner.caller_lost();
    assert!(
        matches!(
            end,
            Terminal::Completed {
                stop_confirmed: true,
                end_reason: EndReason::CallerRequest,
                ..
            }
        ),
        "{}",
        describe(&end)
    );
    assert_eq!(auto_handbacks(&world), 1);
    assert_eq!(ec_writes(&world).len(), 8);
    // Program.cs publishes `ReturningToAutomatic` with the confirmed state
    // before `ReturnToAutomatic` sends anything.
    let world = world.borrow();
    let published = world
        .position("publish:returning stopped=true; Auto requested or continuation admission ended.")
        .unwrap();
    assert!(published < world.position("ec:write 1A=00").unwrap());
}

#[test]
fn caller_loss_during_coast_reaches_auto_exactly_once() {
    let mut world = World::admitted();
    // The first clock wait is the coast's first one-second interval.
    world.stop_on_wait = Some(1);
    let (world, started, _) = run(world);
    let end = ended(started);
    let Terminal::Completed {
        stop_confirmed,
        end_reason,
        reason,
    } = &end
    else {
        panic!("{}", describe(&end));
    };
    assert!(!stop_confirmed);
    assert_eq!(*end_reason, EndReason::CallerRequest);
    assert!(reason.as_deref().unwrap().contains("AutomaticRequired"));
    assert_eq!(auto_handbacks(&world), 1);
    let world = world.borrow();
    let lost = world.position("caller:lost").unwrap();
    assert_eq!(
        world.log[..lost]
            .iter()
            .filter(|event| event.starts_with("ec:write"))
            .count(),
        4
    );
}

#[test]
fn a_fenced_session_never_hands_back_auto() {
    let (world, started, _) = run(World::admitted());
    let mut owner = holding(started);
    // The fans restart behind the owner: verification fences StateChanged.
    world.borrow_mut().controller.registers[0xB0] = 30;
    assert_eq!(owner.read_duty(), DutyRead::Unresolved);
    let calls = world.borrow().port_calls;
    let end = owner.auto();
    let recovery = recovery(&end);
    assert!(recovery.retains_port() && recovery.retains_pin());
    assert_eq!(
        world.borrow().port_calls,
        calls,
        "no command after the fence"
    );
    assert_eq!(auto_handbacks(&world), 0);
}

#[test]
fn a_lost_pin_stops_all_port_use() {
    let (world, started, _) = run(World::admitted());
    let mut owner = holding(started);
    world.borrow_mut().pin_held = false;
    let calls = world.borrow().port_calls;
    // The duty read's fresh admission fails at the Driver stage.
    assert_eq!(owner.read_duty(), DutyRead::Unresolved);
    let end = owner.auto();
    recovery(&end);
    let world = world.borrow();
    assert_eq!(world.port_calls, calls);
    assert_eq!(world.port_calls_unpinned, 0);
}

#[test]
fn a_pin_that_is_not_held_never_opens_the_port() {
    let mut world = World::admitted();
    world.pin_held = false;
    let (world, started, _) = run(world);
    let end = ended(started);
    refused_detail(&end);
    let world = world.borrow();
    assert!(world.position("port:open").is_none());
    assert_eq!(world.port_calls, 0);
    assert!(!world.pin_alive, "the refused pin is released");
}

#[test]
fn a_pending_journal_resolves_to_recovery_without_a_write() {
    // An earlier owner of this run fenced after an ambiguous submission.
    let mut first = World::admitted();
    first.controller.ambiguous_write = Some(0xB8);
    let (first, started, _) = run(first);
    recovery(&ended(started));
    let pending = first.borrow().journal.clone().unwrap();

    let mut world = World::admitted();
    world.journal = Some(pending.clone());
    let (world, started, _) = run(world);
    let end = ended(started);
    let recovery = recovery(&end);
    assert!(
        recovery.failure.contains("unresolved"),
        "{}",
        recovery.failure
    );
    assert!(!recovery.retains_port() && !recovery.retains_pin());
    {
        let world = world.borrow();
        assert_eq!(world.captures, 0);
        assert!(world.position("pin:acquire").is_none());
        assert_eq!(world.journal.as_deref(), Some(pending.as_slice()));
    }
}

#[test]
fn a_present_journal_that_cannot_be_read_needs_recovery_without_acquisition() {
    // A sharing violation on a file a live owner holds, or a denied open:
    // the journal may record a submission, so it is reconciled read-only.
    for code in [32, 5] {
        let mut world = World::admitted();
        world.journal = Some(Vec::new());
        world.journal_unreadable = Some(Unreadable::File(code));
        let (world, started, _) = run(world);
        let end = ended(started);
        let recovery = recovery(&end);
        assert!(
            recovery
                .failure
                .contains("The run's journal exists but could not be read (")
                && recovery
                    .failure
                    .contains(&io::Error::from_raw_os_error(code).to_string()),
            "{}",
            recovery.failure
        );
        assert!(!recovery.retains_port() && !recovery.retains_pin());
        let world = world.borrow();
        assert_eq!(world.captures, 0);
        assert!(world.position("pin:acquire").is_none());
    }
}

#[test]
fn a_journal_root_that_cannot_be_read_is_refused_without_acquisition() {
    // Before any file is found, managed's owner refuses with the cause
    // (`Program.cs` 219, 322-345); nothing is open here either.
    for (code, kind) in [
        (
            32,
            "(IOException): The run's journal could not be inspected: ",
        ),
        (
            5,
            "(UnauthorizedAccessException): The run's journal could not be inspected: ",
        ),
    ] {
        let mut world = World::admitted();
        world.journal_unreadable = Some(Unreadable::Root(code));
        let (world, started, _) = run(world);
        let end = ended(started);
        let detail = refused_detail(&end);
        assert!(detail.contains(kind), "{detail}");
        assert!(
            detail.contains(&io::Error::from_raw_os_error(code).to_string()),
            "{detail}"
        );
        let world = world.borrow();
        assert_eq!(world.captures, 0);
        assert!(world.position("pin:acquire").is_none());
    }
}

/// The run check comes before the journal: an earlier journal in the
/// host's root, complete or unreadable, is never read, and nothing is
/// acquired.
#[test]
fn a_host_for_another_run_is_refused_before_its_journal() {
    let (first, started, _) = run(World::admitted());
    assert!(matches!(
        holding(started).auto(),
        Terminal::Completed { .. }
    ));
    let complete = first.borrow().journal.clone().unwrap();
    for unreadable in [None, Some(Unreadable::File(32))] {
        let mut world = World::admitted();
        world.run = OperationId::parse("00112233-4455-6677-8899-aabbccddeeff").unwrap();
        world.journal = Some(complete.clone());
        world.journal_unreadable = unreadable;
        let (world, started, _) = run(world);
        let end = ended(started);
        assert!(
            refused_detail(&end).ends_with(
                "(InvalidOperationException): The guardian host's run root is not this run's."
            ),
            "{}",
            refused_detail(&end)
        );
        let world = world.borrow();
        assert_eq!(world.journal_reads, 0, "{unreadable:?}");
        assert!(world.log.is_empty(), "{:?}", world.log);
        assert_eq!(world.journal.as_deref(), Some(&complete[..]));
        assert_eq!(world.captures, 0);
    }
}

#[test]
fn a_completed_journal_is_refused_without_acquisition() {
    let (first, started, _) = run(World::admitted());
    assert!(matches!(
        holding(started).auto(),
        Terminal::Completed { .. }
    ));
    let complete = first.borrow().journal.clone().unwrap();
    let mut world = World::admitted();
    world.journal = Some(complete);
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(refused_detail(&end).contains("already complete"));
    assert_eq!(world.borrow().captures, 0);
}

#[test]
fn a_power_change_while_held_hands_back_auto() {
    let (world, started, now) = run(World::admitted());
    let owner = holding(started);
    world.borrow_mut().adapter = Ok(ADAPTER_PLUGGED_IN);
    now.set(now.get() + 3 * SECOND);
    let end = ended(owner.hold());
    assert!(
        matches!(
            end,
            Terminal::Completed {
                end_reason: EndReason::PowerChanged,
                ..
            }
        ),
        "{}",
        describe(&end)
    );
    assert_eq!(auto_handbacks(&world), 1);
}

#[test]
fn a_sampler_end_while_held_hands_back_auto() {
    let (world, started, _) = run(World::admitted());
    let owner = holding(started);
    world.borrow_mut().safety_end = Some(EndReason::ThermalThreshold);
    let end = ended(owner.hold());
    assert!(
        matches!(
            end,
            Terminal::Completed {
                end_reason: EndReason::ThermalThreshold,
                ..
            }
        ),
        "{}",
        describe(&end)
    );
    assert_eq!(auto_handbacks(&world), 1);
}

#[test]
fn an_unconfirmed_native_release_retains_the_pin() {
    let mut world = World::admitted();
    world.release = Release::Failed { native_error: 6 };
    let (world, started, _) = run(world);
    let end = holding(started).auto();
    let recovery = recovery(&end);
    assert!(recovery.failure.contains("Native release is unresolved"));
    assert!(recovery.retains_pin() && !recovery.retains_port());
    assert!(world.borrow().pin_alive);
}

// ------------------------------------------------- review gates (P1-P11)

fn journal_bytes(world: &Shared) -> usize {
    world.borrow().journal.as_ref().map_or(0, Vec::len)
}

fn ec_commands(world: &Shared) -> usize {
    world.borrow().events("ec:").len()
}

/// Reads a held Stop's duty until the reserve declines: how many it
/// confirmed, and how the last one ended.
fn read_until_declined(owner: &mut StopOwner<TestHost, TestClock>) -> (usize, DutyRead) {
    let mut confirmed = 0;
    loop {
        match owner.read_duty() {
            DutyRead::Confirmed(_) => confirmed += 1,
            other => return (confirmed, other),
        }
        assert!(confirmed < 200, "the reserve never declined a read");
    }
}

/// A USB-C to battery downgrade: managed's power monitor verifies the held
/// Stop at its next refresh.
fn downgrade_to_battery(world: &Shared, now: &Cell<i64>) {
    let mut world = world.borrow_mut();
    world.adapter = Ok(ADAPTER_BATTERY);
    world.ac_line = 0;
    now.set(now.get() + 3 * SECOND);
}

/// Caller reads stop, unsent and with Stop still held, while the held
/// Stop's remaining verifications and Auto still fit the journal: any
/// number of reads leaves both journaled. The admitted count is pinned per
/// EC speed, since it moves with every priced cost (snapshot, write and
/// record).
#[test]
fn verification_reads_never_cost_auto_its_journal() {
    for (polls, admitted) in [(1, 10), (4, 3)] {
        let mut world = World::admitted();
        world.controller.polls = polls;
        let (world, started, now) = run(world);
        let mut owner = holding(started);
        let (confirmed, declined) = read_until_declined(&mut owner);
        assert_eq!(
            (confirmed, declined),
            (admitted, DutyRead::Declined),
            "{polls}"
        );
        // A declined read sends and records nothing, however often it is
        // asked.
        let (commands, bytes, calls) = (
            ec_commands(&world),
            journal_bytes(&world),
            world.borrow().port_calls,
        );
        assert_eq!(owner.read_duty(), DutyRead::Declined);
        assert_eq!(
            (
                ec_commands(&world),
                journal_bytes(&world),
                world.borrow().port_calls
            ),
            (commands, bytes, calls)
        );
        // The held Stop's own verification still runs after the refusal.
        downgrade_to_battery(&world, &now);
        let owner = holding(owner.hold());
        assert!(ec_commands(&world) > commands, "{polls}");
        let end = owner.auto();
        assert!(
            matches!(end, Terminal::Completed { .. }),
            "{polls}: {}",
            describe(&end)
        );
        assert_eq!(auto_handbacks(&world), 1);
        let inspection = journal::inspect_bytes(world.borrow().journal.as_deref().unwrap());
        assert_eq!(inspection.recovery(), JournalRecovery::Complete);
    }
}

/// One owned Stop over a slow EC: entry with every command needing `polls`
/// polls (the first commands `slow_once` instead) and a coast that needs
/// all four observations, then a USB-C to battery downgrade while held, then
/// Auto. The world when Stop held through both and Auto completed;
/// otherwise how it ended.
fn slow_ec_cycle(polls: usize, slow_once: &[usize], zero_staging: bool) -> Result<Shared, String> {
    let mut world = World::admitted();
    world.controller.polls = polls;
    world.controller.slow_once = slow_once.to_vec();
    // One coasting tachometer read belongs to entry's PWM observation;
    // three more keep the coast observing to its fourth attempt.
    world.controller.coasting_reads = 4;
    if zero_staging {
        world.controller.registers[0xB8] = 0;
        world.controller.registers[0xB9] = 0;
    }
    let (world, started, now) = run(world);
    let owner = match started {
        Started::Holding { owner, .. } => owner,
        Started::Ended(end) => return Err(describe(&end)),
    };
    assert_eq!(world.borrow().controller.coasting_reads, 0);
    downgrade_to_battery(&world, &now);
    let before = ec_commands(&world);
    let owner = match owner.hold() {
        Started::Holding { owner, .. } => owner,
        Started::Ended(end) => return Err(describe(&end)),
    };
    assert!(ec_commands(&world) > before, "the downgrade was verified");
    match owner.auto() {
        Terminal::Completed {
            stop_confirmed: true,
            ..
        } => Ok(world),
        end => Err(describe(&end)),
    }
}

/// Managed's own verifications are never reserve-gated: at the slowest EC
/// whose entry and Auto still fit their budgets, Stop holds through all four
/// coast observations and the downgrade verification, and Auto completes
/// with its journal. One more poll per command and a budget, not the
/// journal, ends the run. The shapes are the delta review's D2/D8 (every
/// command slow), D14 (the zero-staging baseline the attended RZ09-0581
/// trials recorded, whose entry writes only F0 and 1A) and D9 (one very
/// slow command in the baseline snapshot).
#[test]
fn managed_verifications_hold_stop_at_the_slowest_in_budget_ec() {
    for (polls, slow_once, zero_staging, one_more) in [
        // One more poll and entry's 45 s budget declines a Stop write.
        (18, &[][..], false, Some("Stop entry did not complete")),
        // One more poll and Auto's 60 s budget declines its handback.
        (32, &[][..], true, Some("Auto handback is unresolved")),
        (1, &[120][..], false, None),
    ] {
        let case = format!("{polls} polls, slow {slow_once:?}, zero staging {zero_staging}");
        let world = slow_ec_cycle(polls, slow_once, zero_staging)
            .unwrap_or_else(|end| panic!("{case}: {end}"));
        assert_eq!(auto_handbacks(&world), 1, "{case}");
        let inspection = journal::inspect_bytes(world.borrow().journal.as_deref().unwrap());
        assert_eq!(inspection.recovery(), JournalRecovery::Complete, "{case}");
        if let Some(budget) = one_more {
            let end = slow_ec_cycle(polls + 1, slow_once, zero_staging).err();
            assert!(
                end.as_deref().is_some_and(|end| end.contains(budget)),
                "{case}: {end:?}"
            );
        }
    }
}

/// The bytes one caller read journals when every command needs `polls`
/// polls, and the commands it publishes.
fn read_cost(polls: usize) -> (usize, usize) {
    let (world, started, _) = run(World::admitted());
    let mut owner = holding(started);
    world.borrow_mut().controller.polls = polls;
    let (bytes, commands) = (journal_bytes(&world), ec_commands(&world));
    assert!(
        matches!(owner.read_duty(), DutyRead::Confirmed(_)),
        "{polls}"
    );
    (
        journal_bytes(&world) - bytes,
        ec_commands(&world) - commands,
    )
}

/// `capacity::BYTE_MARGIN`'s justification, from the constants it rests on.
///
/// Auto's journal grows over the fastest EC's only through polls, and each
/// further poll first waits the poll interval. Auto's transfers are
/// declined once `OWNED_STOP_AUTO_LIMIT` has elapsed, and the last one
/// admitted runs to its transaction deadline, so at most
/// `(limit + transaction timeout) / poll interval` full-interval polls fit,
/// plus one shorter final wait per command. The reserve, priced from the
/// fastest EC's costs (the least it ever is), must cover that Auto: a
/// longer budget or a shorter poll interval fails here.
#[test]
fn the_byte_margin_covers_the_slowest_auto_its_budget_allows() {
    let (world, started, _) = run(World::admitted());
    let owner = holding(started);
    let reserved = owner.auto_price().bytes;
    let (bytes, commands) = (journal_bytes(&world), ec_commands(&world));
    let end = owner.auto();
    assert!(
        matches!(end, Terminal::Completed { .. }),
        "{}",
        describe(&end)
    );
    let fastest_auto = journal_bytes(&world) - bytes;
    let auto_commands = ec_commands(&world) - commands;
    // One further poll's journal bytes, measured where poll ledgers are long.
    let (shorter, read_commands) = read_cost(99);
    let (longer, _) = read_cost(100);
    let per_poll = (longer - shorter).div_ceil(read_commands);
    let window = Duration::from_nanos(OWNED_STOP_AUTO_LIMIT.unsigned_abs() * 100)
        + MAILBOX_OPTIONS.transaction_timeout();
    let polls = usize::try_from(window.as_nanos() / MAILBOX_OPTIONS.poll_interval().as_nanos())
        .unwrap()
        + auto_commands;
    let slowest_auto = fastest_auto + polls * per_poll;
    assert!(
        reserved >= slowest_auto,
        "reserved {reserved} < {slowest_auto} ({fastest_auto} + {polls} polls x {per_poll})"
    );
}
/// Dropping a held owner (or unwinding through it) releases neither its
/// port nor its pin, and sends nothing: FE stays owned (P2).
#[test]
fn dropping_a_held_owner_releases_nothing() {
    let (world, started, _) = run(World::admitted());
    let owner = holding(started);
    let mark = world.borrow().log.len();
    drop(owner);
    let world = world.borrow();
    assert!(world.log[mark..].is_empty(), "{:?}", &world.log[mark..]);
    assert!(world.pin_alive);
    assert_eq!(world.controller.registers[0x1A], 0xFE);
}

/// Dropping an unresolved owner's recovery retains its port and pin (P2b).
#[test]
fn dropping_a_recovery_releases_nothing() {
    let mut world = World::admitted();
    world.controller.ambiguous_write = Some(0xB9);
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(recovery(&end).retains_port() && recovery(&end).retains_pin());
    let mark = world.borrow().log.len();
    drop(end);
    let world = world.borrow();
    assert!(world.log[mark..].is_empty(), "{:?}", &world.log[mark..]);
    assert!(world.pin_alive);
}

/// A failed durable record of a write's transfer start, prepared request or
/// publication submits nothing (P3 for entry, P4 for Auto's selector): no
/// port call follows it, as managed `Store` throws before any staging.
#[test]
fn a_failed_transfer_record_submits_nothing() {
    for (intent, begin, write, entry) in [
        (
            "journal:intent B8=00",
            "journal:begin B8=00",
            "ec:write B8=00",
            true,
        ),
        (
            "journal:intent 1A=00",
            "journal:begin 1A=00",
            "ec:write 1A=00",
            false,
        ),
    ] {
        // The write's own transfer start follows its pre-write snapshot's
        // observation record (kind 3), not the intent directly.
        let observed = "journal:kind3";
        let prepared = "journal:kind6";
        for (after, kind, preceding) in [
            (&[intent, observed][..], TRANSFER_BEGIN_KIND, observed),
            (&[begin][..], REQUEST_PREPARED_KIND, begin),
            (&[begin][..], PUBLICATION_KIND, prepared),
        ] {
            let world = World::admitted().after(after, Effect::FailAppend(kind));
            let (world, started, _) = run(world);
            let end = if entry {
                ended(started)
            } else {
                holding(started).auto()
            };
            let failed = world.borrow().events("journal:failed");
            assert_eq!(failed, [format!("journal:failed kind{kind}")], "{write}");
            {
                let world = world.borrow();
                let at = world.position(&failed[0]).unwrap();
                let last = world.log[..at]
                    .iter()
                    .rev()
                    .find(|event| *event != "capture");
                assert_eq!(last.map(String::as_str), Some(preceding), "{write} {kind}");
                assert_eq!(
                    world.port_calls_at_failure,
                    Some(world.port_calls),
                    "{write} {kind}"
                );
            }
            assert!(world.borrow().position(write).is_none(), "{write} {kind}");
            assert_eq!(auto_handbacks(&world), 0, "{write} {kind}");
            if !entry {
                recovery(&end);
            }
        }
    }
}

/// A competing controller that appears after the first write's prepared
/// record refuses its publication: managed `AdmitPublication`'s fresh
/// admission (P10).
#[test]
fn a_controller_appearing_before_publication_blocks_the_write() {
    let world =
        World::admitted().after(&["journal:begin B8=00", "journal:kind6"], Effect::Competing);
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(ec_writes(&world).is_empty(), "{}", describe(&end));
    assert_eq!(auto_handbacks(&world), 0);
}

/// An adapter query without a typed reply during entry leaves the power
/// path unresolved: every later admission refuses, so nothing is sent after
/// it, not even Auto (P7).
#[test]
fn an_unresolved_power_read_during_entry_sends_nothing_more() {
    let world = World::admitted().after(
        &["journal:intent B8=00"],
        Effect::Power {
            adapter: Err(()),
            ac_line: 0,
        },
    );
    let (world, started, _) = run(world);
    let end = ended(started);
    let recovery = recovery(&end);
    assert!(recovery.retains_port() && recovery.retains_pin());
    let world = world.borrow();
    let query = world
        .log
        .iter()
        .rposition(|event| event == "power:query")
        .unwrap();
    let after: Vec<&String> = world.log[query..]
        .iter()
        .filter(|event| event.starts_with("ec:"))
        .collect();
    assert!(after.is_empty(), "{after:?}");
}

/// A competing controller seen by the capture after the pin refuses before
/// the port opens, and the pin is released (managed
/// `So6120ServiceDutyPlatform.cs:154`, P9).
#[test]
fn an_assessment_refusal_after_the_pin_opens_no_port() {
    let mut world = World::admitted();
    // Two firmware reads, the first acquisition capture, then the pinned one.
    world.competing_from = Some(4);
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(
        refused_detail(&end).contains(ADMISSION_REFUSED),
        "{}",
        describe(&end)
    );
    let world = world.borrow();
    assert!(world.position("pin:acquire").is_some());
    assert!(world.position("port:open").is_none());
    assert!(!world.pin_alive);
}

/// Entry's refreshed hook refuses a source that is not USB-C before any
/// EC command, even when the cached power read was USB-C.
#[test]
fn the_entry_hook_refuses_a_power_source_that_is_not_usb_c() {
    let world = World::admitted().after(
        &["journal:create"],
        Effect::Power {
            adapter: Ok(ADAPTER_PLUGGED_IN),
            ac_line: 0,
        },
    );
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(
        refused_detail(&end).contains("stage=EntryPower"),
        "{}",
        describe(&end)
    );
    assert_released_without_command(&world);
}

/// The 45 s entry budget refuses a write once it has passed.
#[test]
fn the_entry_budget_refuses_a_late_write() {
    let world = World::admitted().after(&["journal:intent B8=00"], Effect::Advance(46 * SECOND));
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(
        matches!(
            end,
            Terminal::Completed {
                stop_confirmed: false,
                ..
            }
        ),
        "{}",
        describe(&end)
    );
    assert!(ec_writes(&world).is_empty(), "{:?}", world.borrow().log);
}

/// The 60 s Auto budget refuses a transfer once it has passed: the
/// handback stays unresolved rather than late.
#[test]
fn the_auto_budget_refuses_a_late_transfer() {
    let world = World::admitted().after(&["journal:intent 1A=00"], Effect::Advance(61 * SECOND));
    let (world, started, _) = run(world);
    let end = holding(started).auto();
    recovery(&end);
    assert_eq!(ec_writes(&world).len(), 4);
    assert_eq!(auto_handbacks(&world), 0);
}

/// The caller's stop is read before every stage of acquisition and entry:
/// before any capture, before the pin, before the power read and before
/// the entry claim (managed `Program.cs` 202 and 215, `Acquire` 76, and
/// the stop check after the sampler's first proof).
#[test]
fn a_lost_caller_ends_acquisition_at_the_next_stage() {
    // Lost before the owner starts: no capture and no sampler (P8).
    let mut world = World::admitted();
    world.stop = true;
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(
        refused_detail(&end).contains("canceled"),
        "{}",
        describe(&end)
    );
    assert_eq!(world.borrow().captures, 0);
    assert_untouched(&world);

    type Check = fn(&World);
    let cases: [(&[&'static str], Check); 4] = [
        // After firmware selection: `Acquire` captures nothing more.
        (&["capture", "capture"], |world| {
            assert_eq!(world.captures, 2);
            assert!(world.position("safety:start").is_none());
        }),
        // After the sampler's first proof: no pin.
        (&["safety:start"], |world| {
            assert!(world.position("pin:acquire").is_none());
        }),
        // After the port opens: no power query.
        (&["port:open"], |world| {
            assert!(world.position("power:query").is_none());
            assert!(world.position("port:release").is_some());
        }),
        // After the journal exists: no entry claim and no command.
        (&["journal:create"], |world| {
            assert!(world.events("journal:kind1").is_empty());
            assert!(world.events("ec:").is_empty());
            assert!(world.position("port:release").is_some());
        }),
    ];
    for (events, check) in cases {
        let world = World::admitted().after(events, Effect::Stop);
        let (world, started, _) = run(world);
        let end = ended(started);
        assert!(
            refused_detail(&end)
                .contains("(OperationCanceledException): The operation was canceled."),
            "{events:?}: {}",
            describe(&end)
        );
        check(&world.borrow());
        assert!(!world.borrow().pin_alive);
    }
}

/// A caller lost inside a coast interval is honoured at the next stop
/// step, not after the whole second (managed's stop-aware wait).
#[test]
fn caller_loss_mid_coast_is_honoured_within_a_step() {
    let mut world = World::admitted();
    world.stop_on_wait = Some(3);
    let start = world.now.get();
    let (world, started, now) = run(world);
    let end = ended(started);
    assert!(
        matches!(
            end,
            Terminal::Completed {
                end_reason: EndReason::CallerRequest,
                ..
            }
        ),
        "{}",
        describe(&end)
    );
    // Three 100 ms steps, and no coast observation after the loss.
    assert_eq!(now.get() - start, 3 * SECOND / 10);
    let world = world.borrow();
    assert_eq!(world.waits, 3);
    let lost = world.position("caller:lost").unwrap();
    let returning = world
        .log
        .iter()
        .position(|event| event.starts_with("publish:returning"))
        .unwrap();
    assert!(
        world.log[lost..returning]
            .iter()
            .all(|event| !event.starts_with("ec:")),
        "{:?}",
        &world.log[lost..returning]
    );
}

/// The mailbox open refuses a second owner in the process cleanly: the
/// pin is released and nothing was sent.
#[test]
fn an_owner_already_active_is_refused_cleanly() {
    let mut world = World::admitted();
    world.owner_active = true;
    let (world, started, _) = run(world);
    let end = ended(started);
    assert!(
        refused_detail(&end)
            .contains("(InvalidOperationException): An SO6120 owner is already active."),
        "{}",
        describe(&end)
    );
    let world = world.borrow();
    assert!(world.position("port:open").is_none());
    assert!(!world.pin_alive);
}

/// Terminal texts are cut by UTF-16 code units, as managed and the
/// Service count them, without splitting a character.
#[test]
fn terminal_texts_are_cut_by_utf16_units() {
    assert_eq!(truncated("abc", 2), "ab");
    assert_eq!(truncated("a\u{1F600}b", 2), "a");
    assert_eq!(truncated("a\u{1F600}b", 3), "a\u{1F600}");
    assert_eq!(truncated("a\u{1F600}b", 4), "a\u{1F600}b");
    assert_eq!(truncated("\u{e9}t\u{e9}", 3), "\u{e9}t\u{e9}");
}

/// The guardian process shell's view of this world: a host and a clock
/// over `world`, as [`stop`] receives them.
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) fn fixture(world: World) -> (Shared, TestHost, TestClock) {
    let now = world.now.clone();
    let world = Rc::new(RefCell::new(world));
    let host = TestHost {
        world: world.clone(),
        ids: 0,
    };
    let clock = TestClock {
        now,
        world: world.clone(),
    };
    (world, host, clock)
}
