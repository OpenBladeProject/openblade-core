//! The managed transaction vectors, replayed through the mailbox's own
//! transfer path over a copy of the recorder's scripted controller, and the
//! facade's snapshot, Stop and Auto steps, fence and port lifetime.
//!
//! `FanStopMailboxNativeVectorsTests` records managed
//! `So6120HostMailboxTransaction`; its comment describes the controller.
//! The Rust copy adds three test-only fault kinds the managed transaction
//! has no counterpart for: `begin` and `finish` (the ledger) and `panic`.

use super::{
    AutoStep, BytePort, DutyRead, Interrupt, Ledger, Mailbox, MailboxField, Options, Pacing,
    PortRaised, Prerequisites, Release, StopStep,
};
use crate::fan_stop::contract::Contract;
use crate::fan_stop::duty::{self, Disposition, Raised, TransferOutcome, WriteResult};
use crate::fan_stop::journal::{
    DutyFailure, MailboxRequest, MailboxResult, PortResult, Register, mailbox_failure, port_effect,
};
use crate::fan_stop::reservation::OperationId;
use core::cell::RefCell;
use core::time::Duration;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::format;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::string::String;
use std::vec::Vec;

const VECTORS: &str = include_str!(
    "../../../../../../tools/openblade-windows-host/tests/data/fan-stop-mailbox-vectors.json"
);

const OPERATION_CANCELED: &str = "System.OperationCanceledException";

/// The recorder's controller, clock and admission in one shared state.
struct State {
    mailbox: [u8; 256],
    registers: [u8; 256],
    faults: HashMap<String, Value>,
    publications: HashMap<u64, Value>,
    frozen: bool,
    cancelled: bool,
    ticks: i64,
    counts: HashMap<&'static str, u64>,
    requests: Vec<OperationId>,
    next_id: u64,
    pending_reads: u64,
    clear_to: u8,
    published: u64,
    index: u8,
    trace: Vec<Value>,
    outcomes: Vec<TransferOutcome>,
    begins: usize,
    releases: usize,
    release: Release,
}

#[derive(Clone)]
struct Fake(Rc<RefCell<State>>);

/// The port's handle on the shared controller.
struct Port(Fake);

fn byte(value: &Value) -> u8 {
    u8::try_from(value.as_u64().unwrap()).unwrap()
}

fn pairs(value: &Value) -> impl Iterator<Item = (usize, u8)> + '_ {
    value.as_array().into_iter().flatten().map(|pair| {
        (
            usize::try_from(pair[0].as_u64().unwrap()).unwrap(),
            byte(&pair[1]),
        )
    })
}

impl Fake {
    fn new(row: &Value) -> Self {
        let mut state = State {
            mailbox: [0; 256],
            registers: [0; 256],
            faults: HashMap::new(),
            publications: HashMap::new(),
            frozen: row["frozenClock"] == true,
            cancelled: false,
            ticks: 0,
            counts: HashMap::new(),
            requests: Vec::new(),
            next_id: 0x100,
            pending_reads: 0,
            clear_to: 0,
            published: 0,
            index: 0,
            trace: Vec::new(),
            outcomes: Vec::new(),
            begins: 0,
            releases: 0,
            release: Release::Closed,
        };
        for (index, value) in pairs(&row["registers"]) {
            state.registers[index] = value;
        }
        for (index, value) in pairs(&row["mailbox"]) {
            state.mailbox[index] = value;
        }
        for publication in row["publications"].as_array().into_iter().flatten() {
            state
                .publications
                .insert(publication["n"].as_u64().unwrap(), publication.clone());
        }
        for fault in row["faults"].as_array().into_iter().flatten() {
            let key = format!("{}:{}", fault["at"][0].as_str().unwrap(), fault["at"][1]);
            assert!(
                state.faults.insert(key, fault.clone()).is_none(),
                "{}",
                row["name"]
            );
        }
        Self(Rc::new(RefCell::new(state)))
    }

    fn port(&self) -> Port {
        Port(self.clone())
    }

    fn state(&self) -> core::cell::RefMut<'_, State> {
        self.0.borrow_mut()
    }

    fn trace_len(&self) -> usize {
        self.0.borrow().trace.len()
    }
}

impl State {
    fn fault(&mut self, kind: &'static str) -> Option<Value> {
        let count = self.counts.entry(kind).or_insert(0);
        *count += 1;
        let key = format!("{kind}:{count}");
        self.faults.get(&key).cloned()
    }

    fn after(&mut self, fault: &Value) {
        if let Some(advance) = fault["advanceMs"].as_i64() {
            self.ticks += advance * 10_000;
        }
        if let Some(advance) = fault["advanceTicks"].as_i64() {
            self.ticks += advance;
        }
        for (index, value) in pairs(&fault["mailbox"]) {
            self.mailbox[index] = value;
        }
        if fault["cancel"] == true {
            self.cancelled = true;
        }
        assert!(fault["panic"] != true, "port unwinds as the test asked");
    }

    fn read_mailbox(&mut self) -> u8 {
        let value = self.mailbox[usize::from(self.index)];
        if self.index == 0x93 && self.pending_reads > 0 {
            self.pending_reads -= 1;
            if self.pending_reads == 0 {
                self.mailbox[0x93] = self.clear_to;
            }
        }
        value
    }

    fn write_mailbox(&mut self, value: u8) {
        self.mailbox[usize::from(self.index)] = value;
        if self.index != 0x93 {
            return;
        }
        self.published += 1;
        let publication = self
            .publications
            .get(&self.published)
            .cloned()
            .unwrap_or(Value::Null);
        let target = usize::from(self.mailbox[0x91]);
        if value == 0xA1 && publication["skipWrite"] != true {
            self.registers[target] = self.mailbox[0xA0];
        }
        if value == 0xA0 {
            self.mailbox[0xA0] = self.registers[target];
        }
        self.mailbox[0x94] = publication["status"]
            .as_u64()
            .map_or(0x80, |status| u8::try_from(status).unwrap());
        self.clear_to = publication["replacement"]
            .as_u64()
            .map_or(0, |command| u8::try_from(command).unwrap());
        self.pending_reads = publication["busy"].as_u64().unwrap_or(0);
        if self.pending_reads == 0 {
            self.mailbox[0x93] = self.clear_to;
        }
        if let Some(field) = publication["corrupt"].as_u64() {
            let field = usize::try_from(field).unwrap();
            self.mailbox[field] = self.mailbox[field].wrapping_add(1);
        }
    }

    fn port(
        &mut self,
        read: bool,
        operation: impl FnOnce(&mut Self) -> u8,
    ) -> Result<PortResult, PortRaised> {
        let fault = self.fault("call");
        let perform = fault.as_ref().is_none_or(|fault| fault["perform"] != false);
        let value = if perform { operation(self) } else { 0 };
        let success = PortResult {
            succeeded: true,
            bytes_returned: if read { 1 } else { 10 },
            value,
            native_error: 0,
            effect: port_effect::PERFORMED,
        };
        let Some(fault) = fault else {
            return Ok(success);
        };
        self.after(&fault);
        if let Some(name) = fault["throw"].as_str() {
            return Err(PortRaised {
                cancellation: name == OPERATION_CANCELED,
                type_name: name.into(),
            });
        }
        let Some(result) = fault["result"].as_array() else {
            return Ok(success);
        };
        Ok(PortResult {
            succeeded: result[0].as_bool().unwrap(),
            bytes_returned: u32::try_from(result[1].as_u64().unwrap()).unwrap(),
            value,
            native_error: i32::try_from(result[2].as_i64().unwrap()).unwrap(),
            effect: i32::try_from(result[3].as_i64().unwrap()).unwrap(),
        })
    }

    /// Managed `Callback`: after-actions, then a throw, then a refusal.
    fn callback(&mut self, kind: &'static str) -> Result<bool, Interrupt> {
        let Some(fault) = self.fault(kind) else {
            return Ok(true);
        };
        self.after(&fault);
        if let Some(name) = fault["throw"].as_str() {
            return Err(if name == OPERATION_CANCELED {
                Interrupt::Cancelled
            } else {
                Interrupt::Raised
            });
        }
        Ok(fault["refuse"] != true)
    }

    fn ordinal(&self, id: OperationId) -> i64 {
        self.requests
            .iter()
            .position(|request| *request == id)
            .map_or(-1, |index| i64::try_from(index).unwrap())
    }
}

impl BytePort for Port {
    fn select(&mut self, field: MailboxField, _: Duration) -> Result<PortResult, PortRaised> {
        let mut state = self.0.state();
        state.trace.push(json!(["select", field.index()]));
        state.port(false, |state| {
            state.index = field.index();
            0
        })
    }

    fn read(&mut self, _: Duration) -> Result<PortResult, PortRaised> {
        let mut state = self.0.state();
        state.trace.push(json!(["read"]));
        state.port(true, State::read_mailbox)
    }

    fn write(&mut self, value: u8, _: Duration) -> Result<PortResult, PortRaised> {
        let mut state = self.0.state();
        state.trace.push(json!(["write", value]));
        state.port(false, |state| {
            state.write_mailbox(value);
            0
        })
    }

    fn release(self) -> Release {
        let mut state = self.0.state();
        state.releases += 1;
        state.release
    }
}

impl Prerequisites for Fake {
    fn request_id(&mut self) -> OperationId {
        let mut state = self.state();
        if let Some(fault) = state.fault("id") {
            state.after(&fault);
        }
        state.next_id += 1;
        OperationId::parse(&format!("00000000-0000-0000-0000-{:012x}", state.next_id)).unwrap()
    }

    fn prepare(&mut self, request: &MailboxRequest) -> Result<bool, Interrupt> {
        let mut state = self.state();
        state.requests.push(request.id);
        let ordinal = state.requests.len() - 1;
        state.trace.push(json!([
            "prepare",
            ordinal,
            request.register.0,
            request.write_value
        ]));
        state.callback("prepare")
    }

    fn admit_publication(&mut self, request: &MailboxRequest) -> Result<bool, Interrupt> {
        let mut state = self.state();
        let ordinal = state.ordinal(request.id);
        state.trace.push(json!(["admit", ordinal]));
        state.callback("admit")
    }
}

impl Ledger for Fake {
    fn begin(&mut self, _: &MailboxRequest) -> Result<bool, Raised> {
        let mut state = self.state();
        state.begins += 1;
        state.callback("begin").map_err(|_| Raised)
    }

    fn finish(&mut self, _: &MailboxResult, outcome: TransferOutcome) -> Result<(), Raised> {
        let mut state = self.state();
        state.outcomes.push(outcome);
        match state.callback("finish") {
            Ok(_) => Ok(()),
            Err(_) => Err(Raised),
        }
    }
}

impl Pacing for Fake {
    fn now(&mut self) -> i64 {
        self.state().ticks
    }

    fn cancelled(&mut self) -> bool {
        self.state().cancelled
    }

    fn wait(&mut self, duration: Duration) -> Result<(), Interrupt> {
        let mut state = self.state();
        let milliseconds = i64::try_from(duration.as_millis()).unwrap();
        assert_eq!(Duration::from_millis(milliseconds.unsigned_abs()), duration);
        state.trace.push(json!(["wait", milliseconds]));
        if !state.frozen {
            state.ticks += milliseconds * 10_000;
        }
        state.callback("wait").map(|_| ())
    }
}

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn contract(model: &str, firmware: &str) -> &'static Contract {
    Contract::ALL
        .iter()
        .find(|contract| contract.model() == model && contract.firmware_identity() == firmware)
        .unwrap()
}

fn rz09_0581() -> &'static Contract {
    contract("RZ09-0581", "SO6120-EC1.04")
}

/// The standard RZ09-0483 entry: the only family with board-identity reads.
fn rz09_0483() -> &'static Contract {
    contract("RZ09-0483", "SO690-EC2.01")
}

fn open(fake: &Fake, contract: &'static Contract, options: Options) -> Mailbox<Port> {
    Mailbox::new(contract, fake.port(), options)
}

fn recorded(fake: &Fake, result: &MailboxResult) -> (Value, Value) {
    let state = fake.0.borrow();
    let operations = result
        .operations
        .iter()
        .map(|row| {
            json!([
                state.ordinal(row.request_id),
                row.phase,
                row.operation,
                row.argument,
                row.result.map(|native| json!([
                    native.succeeded,
                    native.bytes_returned,
                    native.value,
                    native.native_error,
                    native.effect
                ])),
                row.exception_type
            ])
        })
        .collect();
    let summary = json!({
        "failure": result.failure,
        "value": result.value,
        "possiblySubmitted": result.commands_possibly_submitted,
        "completed": result.commands_completed,
        "writeHandlerCompleted": result.write_handler_completed,
    });
    (summary, Value::Array(operations))
}

#[test]
fn managed_transaction_vectors_replay_through_the_mailbox() {
    let vectors = vectors();
    let rows = vectors["transactions"].as_array().unwrap();
    assert!(rows.len() > 100);
    let mut failures = Vec::new();
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let fake = Fake::new(row);
        let timeout = Duration::from_millis(row["timeoutMs"].as_u64().unwrap_or(2000));
        let polls = row["maxPolls"]
            .as_i64()
            .map_or(128, |polls| i32::try_from(polls).unwrap());
        let options = Options::new(timeout, Duration::from_secs(30), polls).unwrap();
        let contract = if row["boardIdentity"] == true {
            rz09_0483()
        } else {
            rz09_0581()
        };
        let register = Register(byte(&row["op"][1]));
        let value = (row["op"][0] == "write").then(|| byte(&row["op"][2]));
        let mut mailbox = open(&fake, contract, options);
        let result = mailbox
            .transfer(register, value, &mut fake.clone(), &mut fake.clone())
            .unwrap();
        let (summary, operations) = recorded(&fake, &result);
        let state = fake.0.borrow();
        for (member, observed) in [
            ("result", summary),
            ("operations", operations),
            ("trace", Value::Array(state.trace.clone())),
            ("elapsedTicks", json!(state.ticks)),
        ] {
            if row[member] != observed {
                failures.push(format!("{name} {member}: {observed}"));
            }
        }
        // The facade's ledger and fence follow the session's classification.
        let outcome = duty::transfer_outcome(
            &result,
            false,
            result.failure == mailbox_failure::ADMISSION_REFUSED,
        );
        assert_eq!(state.outcomes, [outcome], "{name}");
        let fenced =
            (outcome == TransferOutcome::Unresolved).then_some(DutyFailure::CommandUnresolved);
        assert_eq!(mailbox.fence(), fenced, "{name}");
        let evidence = mailbox.evidence();
        assert_eq!(
            evidence.commands_possibly_submitted, result.commands_possibly_submitted,
            "{name}"
        );
        assert_eq!(
            evidence.commands_completed, result.commands_completed,
            "{name}"
        );
        let mutations = if value.is_some() {
            result.commands_possibly_submitted
        } else {
            0
        };
        assert_eq!(evidence.mutations_possibly_submitted, mutations, "{name}");
        assert_eq!(
            evidence.native_ambiguity,
            duty::native_ambiguity(&result),
            "{name}"
        );
        assert!(!evidence.transfer_in_flight, "{name}");
        drop(state);
        // The port is released exactly once, whichever way the row ended.
        assert_eq!(fake.0.borrow().releases, 0, "{name}");
        drop(mailbox);
        assert_eq!(fake.0.borrow().releases, 1, "{name}");
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn vectors_cover_every_failure_and_both_submission_certainties() {
    let vectors = vectors();
    let rows = vectors["transactions"].as_array().unwrap();
    for failure in mailbox_failure::NONE..=mailbox_failure::LAST {
        if failure == mailbox_failure::ALREADY_USED {
            continue; // A consumed transaction cannot be reused in Rust.
        }
        assert!(
            rows.iter().any(|row| row["result"]["failure"] == failure),
            "no row ends in failure {failure}"
        );
    }
    for possibly in 0..=2 {
        assert!(
            rows.iter()
                .any(|row| row["result"]["possiblySubmitted"] == possibly
                    && row["result"]["failure"] != 0)
        );
    }
}

/// A fake whose registers answer a duty snapshot with distinct bytes.
fn duty_row(extra: Value) -> Value {
    let mut row = json!({
        "registers": [[0x1A, 0], [0x36, 0], [0xF0, 0x11], [0xB8, 10], [0xB9, 20], [0xB2, 183],
            [0x0A, 0], [0xB0, 50], [0xB1, 60], [0x08, 21], [0x09, 22], [0x0B, 3], [0x06, 1]]
    });
    let Value::Object(extra) = extra else {
        unreachable!()
    };
    for (key, value) in extra {
        match (key.as_str(), &mut row[key.as_str()]) {
            ("registers", Value::Array(base)) => {
                base.extend(value.as_array().unwrap().iter().cloned())
            }
            _ => row[key.as_str()] = value,
        }
    }
    row
}

fn prepared(fake: &Fake) -> Vec<(u8, Option<u8>)> {
    fake.0
        .borrow()
        .trace
        .iter()
        .filter(|entry| entry[0] == "prepare")
        .map(|entry| {
            (
                byte(&entry[2]),
                entry[3].as_u64().map(|value| u8::try_from(value).unwrap()),
            )
        })
        .collect()
}

fn read(mailbox: &mut Mailbox<Port>, fake: &Fake) -> DutyRead {
    mailbox.read_duty(&mut fake.clone(), &mut fake.clone())
}

fn stop(mailbox: &mut Mailbox<Port>, fake: &Fake, step: StopStep) -> WriteResult {
    mailbox.stop(step, &mut fake.clone(), &mut fake.clone())
}

fn auto(mailbox: &mut Mailbox<Port>, fake: &Fake, step: AutoStep) -> WriteResult {
    mailbox.auto(step, &mut fake.clone(), &mut fake.clone())
}

const SNAPSHOT_FIELDS: [u8; 13] = [
    0x1A, 0x36, 0xF0, 0xB8, 0xB9, 0xB2, 0x0A, 0xB0, 0xB1, 0x08, 0x09, 0x0B, 0x06,
];

#[test]
fn read_duty_reads_the_snapshot_in_managed_order() {
    let fake = Fake::new(&duty_row(json!({})));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    let read = read(&mut mailbox, &fake);
    assert_eq!(read.disposition, Disposition::Confirmed);
    let timed = read.snapshot.unwrap();
    let snapshot = timed.snapshot;
    let controls = snapshot.controls;
    assert_eq!(
        [
            controls.selector,
            controls.manual,
            controls.override_flags,
            controls.staged1,
            controls.staged2,
            controls.cycle,
            controls.policy_command
        ],
        [0, 0, 0x11, 10, 20, 183, 0]
    );
    assert_eq!(controls.staged3, None);
    assert_eq!(
        [
            snapshot.actual1,
            snapshot.actual2,
            snapshot.tach1,
            snapshot.tach2,
            snapshot.policy_status,
            snapshot.active_state
        ],
        [50, 60, 21, 22, 3, 1]
    );
    assert_eq!((snapshot.actual3, snapshot.tach3), (None, None));
    assert_eq!(prepared(&fake), SNAPSHOT_FIELDS.map(|field| (field, None)));
    assert_eq!(fake.0.borrow().outcomes, [TransferOutcome::Completed; 13]);
    let evidence = mailbox.evidence();
    assert_eq!(
        (
            evidence.commands_possibly_submitted,
            evidence.commands_completed
        ),
        (13, 13)
    );
    assert!(evidence.clean_no_mutation());
    assert_eq!(read.board_ssid_mismatch, None);
}

#[test]
fn board_identity_precedes_the_snapshot_only_for_its_contract() {
    let fake = Fake::new(&duty_row(
        json!({"registers": [[0xE3, 0x06], [0xE4, 0x30]]}),
    ));
    let mut mailbox = open(&fake, rz09_0483(), Options::DEFAULT);
    assert_eq!(
        read(&mut mailbox, &fake).disposition,
        Disposition::Confirmed
    );
    let reads = prepared(&fake);
    assert_eq!(reads[..2], [(0xE3, None), (0xE4, None)]);
    assert_eq!(reads.len(), 15);

    let fake = Fake::new(&duty_row(json!({})));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    read(&mut mailbox, &fake);
    assert!(
        prepared(&fake)
            .iter()
            .all(|(field, _)| *field != 0xE3 && *field != 0xE4)
    );
}

#[test]
fn board_identity_mismatch_refuses_and_fences_only_after_a_possible_write() {
    // The Lamborghini identifier on the standard contract.
    let row = duty_row(json!({"registers": [[0xE3, 0x09], [0xE4, 0x30]]}));
    let fake = Fake::new(&row);
    let mut mailbox = open(&fake, rz09_0483(), Options::DEFAULT);
    let refused = read(&mut mailbox, &fake);
    assert_eq!(refused.disposition, Disposition::DefinitelyUnsubmitted);
    assert_eq!(refused.board_ssid_mismatch, Some(0x3009));
    assert_eq!(refused.snapshot, None);
    assert_eq!(mailbox.fence(), None);
    assert_eq!(prepared(&fake).len(), 2);

    let fake = Fake::new(&row);
    let mut mailbox = open(&fake, rz09_0483(), Options::DEFAULT);
    assert_eq!(
        stop(&mut mailbox, &fake, StopStep::Staged1).disposition,
        Disposition::Confirmed
    );
    let changed = read(&mut mailbox, &fake);
    assert_eq!(changed.disposition, Disposition::Unresolved);
    assert_eq!(changed.board_ssid_mismatch, Some(0x3009));
    assert_eq!(mailbox.fence(), Some(DutyFailure::StateChanged));
}

#[test]
fn snapshot_timeout_is_checked_between_reads_without_a_fence() {
    let options = Options::new(Duration::from_secs(2), Duration::from_secs(10), 128).unwrap();
    for (after, advance, expected, reads) in [
        (3, 10_000, Disposition::DefinitelyUnsubmitted, 3),
        (13, 10_000, Disposition::DefinitelyUnsubmitted, 13),
        (13, 9_999, Disposition::Confirmed, 13),
        (12, 9_999, Disposition::Confirmed, 13),
    ] {
        let fake = Fake::new(&duty_row(
            json!({"faults": [{"at": ["finish", after], "advanceMs": advance}]}),
        ));
        let mut mailbox = open(&fake, rz09_0581(), options);
        let read = read(&mut mailbox, &fake);
        assert_eq!(read.disposition, expected, "{after} {advance}");
        assert_eq!(read.snapshot.is_some(), expected == Disposition::Confirmed);
        assert_eq!(prepared(&fake).len(), reads, "{after} {advance}");
        assert_eq!(mailbox.fence(), None);
    }
    // Between the two board-identity reads as well.
    let fake = Fake::new(&duty_row(json!({
        "registers": [[0xE3, 0x06], [0xE4, 0x30]],
        "faults": [{"at": ["finish", 1], "advanceMs": 10_000}]
    })));
    let mut mailbox = open(&fake, rz09_0483(), options);
    assert_eq!(
        read(&mut mailbox, &fake).disposition,
        Disposition::DefinitelyUnsubmitted
    );
    assert_eq!(prepared(&fake), [(0xE3, None)]);
}

#[test]
fn read_failures_resolve_as_their_transfer_does() {
    // A known-unsubmitted port failure on the fourth read stops cleanly.
    let fake = Fake::new(&duty_row(
        json!({"faults": [{"at": ["call", 4 + 3 * 44], "perform": false, "result": [false, 0, 1, 0]}]}),
    ));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    assert_eq!(
        read(&mut mailbox, &fake).disposition,
        Disposition::DefinitelyUnsubmitted
    );
    assert_eq!(mailbox.fence(), None);
    assert_eq!(
        read(&mut mailbox, &fake).disposition,
        Disposition::Confirmed
    );
    // A possibly published read fences.
    let fake = Fake::new(&duty_row(
        json!({"faults": [{"at": ["call", 32], "perform": false, "result": [false, 0, 1, 1]}]}),
    ));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    assert_eq!(
        read(&mut mailbox, &fake).disposition,
        Disposition::Unresolved
    );
    assert_eq!(mailbox.fence(), Some(DutyFailure::CommandUnresolved));
}

#[test]
fn stop_and_auto_steps_write_only_their_owned_bytes() {
    let fake = Fake::new(&duty_row(json!({})));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    for step in [
        StopStep::Staged1,
        StopStep::Staged2,
        StopStep::Override(0x51),
        StopStep::Selector,
    ] {
        let result = stop(&mut mailbox, &fake, step);
        assert_eq!(result.disposition, Disposition::Confirmed, "{step:?}");
        assert!(result.transaction.unwrap().write_confirmed());
    }
    for step in [
        AutoStep::Selector(0),
        AutoStep::Override(0x11),
        AutoStep::Staged1(10),
        AutoStep::Staged2(20),
    ] {
        assert_eq!(
            auto(&mut mailbox, &fake, step).disposition,
            Disposition::Confirmed,
            "{step:?}"
        );
    }
    let writes: Vec<_> = prepared(&fake)
        .into_iter()
        .filter(|(_, value)| value.is_some())
        .collect();
    assert_eq!(
        writes,
        [
            (0xB8, Some(0)),
            (0xB9, Some(0)),
            (0xF0, Some(0x51)),
            (0x1A, Some(0xFE)),
            (0x1A, Some(0)),
            (0xF0, Some(0x11)),
            (0xB8, Some(10)),
            (0xB9, Some(20))
        ]
    );
    // Each write is confirmed by a distinct read of the same field.
    let all = prepared(&fake);
    for pair in all.chunks(2) {
        assert!(pair[0].1.is_some());
        assert_eq!(pair[1], (pair[0].0, None));
    }
    assert_eq!(mailbox.evidence().mutations_possibly_submitted, 16);
    for selector in [2, 3, 5, 6] {
        assert_eq!(
            auto(&mut mailbox, &fake, AutoStep::Selector(selector)).disposition,
            Disposition::Confirmed
        );
    }
}

#[test]
fn inadmissible_steps_are_refused_before_any_record_or_io() {
    let fake = Fake::new(&duty_row(json!({})));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    let stops = [
        StopStep::Override(0x11),
        StopStep::Override(0x71),
        StopStep::Override(0x20),
        StopStep::Override(0x60),
    ];
    let autos = [
        AutoStep::Selector(0xFE),
        AutoStep::Selector(1),
        AutoStep::Selector(4),
        AutoStep::Selector(7),
        AutoStep::Override(0x40),
        AutoStep::Override(0x20),
        AutoStep::Override(0x51),
    ];
    let results = stops
        .map(|step| stop(&mut mailbox, &fake, step))
        .into_iter()
        .chain(autos.map(|step| auto(&mut mailbox, &fake, step)));
    for result in results {
        assert_eq!(result.disposition, Disposition::DefinitelyUnsubmitted);
        assert_eq!(
            result.transaction,
            Some(MailboxResult::unsubmitted(mailbox_failure::INVALID_REQUEST))
        );
    }
    assert_eq!(fake.trace_len(), 0);
    assert_eq!(fake.0.borrow().begins, 0);
    assert_eq!(mailbox.fence(), None);
}

#[test]
fn duty_mutations_map_to_their_steps() {
    assert_eq!(
        StopStep::for_mutation(Register::STAGED_DUTY1, 0),
        Some(StopStep::Staged1)
    );
    assert_eq!(
        StopStep::for_mutation(Register::STAGED_DUTY2, 0),
        Some(StopStep::Staged2)
    );
    assert_eq!(StopStep::for_mutation(Register::STAGED_DUTY1, 30), None);
    assert_eq!(
        StopStep::for_mutation(Register::OVERRIDE, 0x51),
        Some(StopStep::Override(0x51))
    );
    assert_eq!(
        StopStep::for_mutation(Register::SELECTOR, 0xFE),
        Some(StopStep::Selector)
    );
    assert_eq!(StopStep::for_mutation(Register::SELECTOR, 0), None);
    assert_eq!(StopStep::for_mutation(Register::STAGED_DUTY3, 0), None);
    assert_eq!(StopStep::for_mutation(Register::MANUAL, 0), None);
    assert_eq!(
        AutoStep::for_mutation(Register::SELECTOR, 5),
        Some(AutoStep::Selector(5))
    );
    assert_eq!(
        AutoStep::for_mutation(Register::OVERRIDE, 0x11),
        Some(AutoStep::Override(0x11))
    );
    assert_eq!(
        AutoStep::for_mutation(Register::STAGED_DUTY1, 9),
        Some(AutoStep::Staged1(9))
    );
    assert_eq!(
        AutoStep::for_mutation(Register::STAGED_DUTY2, 8),
        Some(AutoStep::Staged2(8))
    );
    assert_eq!(AutoStep::for_mutation(Register::STAGED_DUTY3, 0), None);
    assert_eq!(AutoStep::for_mutation(Register::MANUAL, 0), None);
}

#[test]
fn an_unresolved_write_fences_every_later_operation() {
    // The A1 publish byte may have reached the controller.
    let fake = Fake::new(&duty_row(
        json!({"faults": [{"at": ["call", 36], "perform": false, "result": [false, 0, 1, 1]}]}),
    ));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    let result = stop(&mut mailbox, &fake, StopStep::Selector);
    assert_eq!(result.disposition, Disposition::Unresolved);
    assert_eq!(result.transaction.unwrap().commands_possibly_submitted, 1);
    assert_eq!(mailbox.fence(), Some(DutyFailure::CommandUnresolved));
    assert_eq!(fake.0.borrow().outcomes, [TransferOutcome::Unresolved]);
    let calls = fake.trace_len();
    assert_eq!(
        read(&mut mailbox, &fake),
        DutyRead {
            disposition: Disposition::Unresolved,
            snapshot: None,
            board_ssid_mismatch: None,
        }
    );
    assert_eq!(
        auto(&mut mailbox, &fake, AutoStep::Selector(0)),
        WriteResult {
            disposition: Disposition::Unresolved,
            transaction: None
        }
    );
    assert_eq!(
        stop(&mut mailbox, &fake, StopStep::Staged1).disposition,
        Disposition::Unresolved
    );
    assert_eq!(
        auto(&mut mailbox, &fake, AutoStep::Selector(0xFE)).disposition,
        Disposition::Unresolved
    );
    assert_eq!(fake.trace_len(), calls);
    assert_eq!(fake.0.borrow().begins, 1);
}

#[test]
fn a_known_unsubmitted_write_keeps_the_mailbox_usable() {
    let fake = Fake::new(&duty_row(
        json!({"faults": [{"at": ["call", 4], "perform": false, "result": [false, 0, 1, 0]}]}),
    ));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    let result = stop(&mut mailbox, &fake, StopStep::Staged1);
    assert_eq!(result.disposition, Disposition::DefinitelyUnsubmitted);
    assert_eq!(
        result.transaction.unwrap().failure,
        mailbox_failure::PORT_FAILURE
    );
    assert_eq!(mailbox.fence(), None);
    assert_eq!(
        stop(&mut mailbox, &fake, StopStep::Staged1).disposition,
        Disposition::Confirmed
    );
    assert_eq!(
        fake.0.borrow().outcomes,
        [TransferOutcome::NotSubmitted, TransferOutcome::Completed]
    );
}

#[test]
fn a_publication_refusal_is_soft_only_before_the_write_completes() {
    let fake = Fake::new(&duty_row(
        json!({"faults": [{"at": ["admit", 1], "refuse": true}]}),
    ));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    assert_eq!(
        stop(&mut mailbox, &fake, StopStep::Staged1).disposition,
        Disposition::DefinitelyUnsubmitted
    );
    assert_eq!(mailbox.fence(), None);
    assert_eq!(fake.0.borrow().outcomes, [TransferOutcome::NotSubmitted]);

    let fake = Fake::new(&duty_row(
        json!({"faults": [{"at": ["admit", 2], "refuse": true}]}),
    ));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    let result = stop(&mut mailbox, &fake, StopStep::Staged1);
    assert_eq!(result.disposition, Disposition::Unresolved);
    assert!(result.transaction.unwrap().write_handler_completed);
    assert_eq!(mailbox.fence(), Some(DutyFailure::CommandUnresolved));

    // A raised admission is never soft, even with nothing published.
    let fake = Fake::new(&duty_row(
        json!({"faults": [{"at": ["prepare", 1], "throw": "System.IO.IOException"}]}),
    ));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    assert_eq!(
        stop(&mut mailbox, &fake, StopStep::Staged1).disposition,
        Disposition::Unresolved
    );
}

#[test]
fn the_ledger_declines_or_fences_before_any_io() {
    let fake = Fake::new(&duty_row(
        json!({"faults": [{"at": ["begin", 1], "refuse": true}]}),
    ));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    let declined = stop(&mut mailbox, &fake, StopStep::Staged1);
    assert_eq!(
        declined,
        WriteResult {
            disposition: Disposition::DefinitelyUnsubmitted,
            transaction: Some(MailboxResult::unsubmitted(mailbox_failure::DEADLINE)),
        }
    );
    assert_eq!(fake.trace_len(), 0);
    assert!(fake.0.borrow().outcomes.is_empty());
    assert_eq!(mailbox.fence(), None);
    assert_eq!(mailbox.evidence(), duty::CommandEvidence::default());

    let fake = Fake::new(&duty_row(
        json!({"faults": [{"at": ["begin", 2], "throw": "System.IO.IOException"}]}),
    ));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    let read = read(&mut mailbox, &fake);
    assert_eq!(read.disposition, Disposition::Unresolved);
    assert_eq!(prepared(&fake).len(), 1);
    assert_eq!(mailbox.fence(), Some(DutyFailure::JournalUnresolved));
}

#[test]
fn a_failed_result_record_fences_even_a_completed_write() {
    let fake = Fake::new(&duty_row(
        json!({"faults": [{"at": ["finish", 1], "throw": "System.IO.IOException"}]}),
    ));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    let result = stop(&mut mailbox, &fake, StopStep::Staged1);
    assert_eq!(result.disposition, Disposition::Unresolved);
    assert!(result.transaction.unwrap().write_confirmed());
    assert_eq!(mailbox.fence(), Some(DutyFailure::JournalUnresolved));
    // The record failure is the first reason, ahead of the unresolved command.
    let fake = Fake::new(&duty_row(json!({"faults": [
        {"at": ["call", 36], "perform": false, "result": [false, 0, 1, 1]},
        {"at": ["finish", 1], "throw": "System.IO.IOException"}
    ]})));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    stop(&mut mailbox, &fake, StopStep::Staged1);
    assert_eq!(mailbox.fence(), Some(DutyFailure::JournalUnresolved));
}

#[test]
fn the_port_is_released_once_on_close_or_drop() {
    let fake = Fake::new(&duty_row(json!({})));
    fake.state().release = Release::Failed { native_error: 6 };
    let mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    assert_eq!(mailbox.close(), Release::Failed { native_error: 6 });
    assert_eq!(fake.0.borrow().releases, 1);

    let fake = Fake::new(&duty_row(json!({})));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    read(&mut mailbox, &fake);
    assert_eq!(fake.0.borrow().releases, 0);
    drop(mailbox);
    assert_eq!(fake.0.borrow().releases, 1);
}

#[test]
fn an_unwinding_port_leaves_the_mailbox_fenced_and_still_releases_it() {
    let row = duty_row(json!({"faults": [{"at": ["call", 36], "panic": true}]}));
    let fake = Fake::new(&row);
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        stop(&mut mailbox, &fake, StopStep::Selector)
    }));
    assert!(unwound.is_err());
    assert_eq!(mailbox.fence(), Some(DutyFailure::CommandUnresolved));
    assert!(mailbox.evidence().transfer_in_flight);
    assert!(!mailbox.evidence().clean_no_mutation());
    let calls = fake.trace_len();
    assert_eq!(
        stop(&mut mailbox, &fake, StopStep::Staged1).disposition,
        Disposition::Unresolved
    );
    assert_eq!(fake.trace_len(), calls);
    drop(mailbox);
    assert_eq!(fake.0.borrow().releases, 1);

    // The mailbox dropped by the unwind itself.
    let fake = Fake::new(&row);
    let owned = Mailbox::new(rz09_0581(), fake.port(), Options::DEFAULT);
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let mut owned = owned;
        stop(&mut owned, &fake, StopStep::Selector);
    }));
    assert!(unwound.is_err());
    assert_eq!(fake.0.borrow().releases, 1);
}

/// Every later operation reports `Unresolved` without a ledger or port call.
fn assert_no_further_transfer(mailbox: &mut Mailbox<Port>, fake: &Fake) {
    let before = (fake.trace_len(), fake.0.borrow().begins);
    assert_eq!(
        stop(mailbox, fake, StopStep::Staged1).disposition,
        Disposition::Unresolved
    );
    assert_eq!(
        auto(mailbox, fake, AutoStep::Selector(0)).disposition,
        Disposition::Unresolved
    );
    assert_eq!(read(mailbox, fake).disposition, Disposition::Unresolved);
    assert_eq!((fake.trace_len(), fake.0.borrow().begins), before);
}

#[test]
fn an_unwinding_start_record_leaves_the_mailbox_fenced() {
    // Managed draws the request identifier inside its start-record store.
    for (kind, begins) in [("id", 0), ("begin", 1)] {
        let fake = Fake::new(&duty_row(
            json!({"faults": [{"at": [kind, 1], "panic": true}]}),
        ));
        let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
        let unwound = catch_unwind(AssertUnwindSafe(|| {
            stop(&mut mailbox, &fake, StopStep::Staged1)
        }));
        assert!(unwound.is_err());
        // Nothing reached the port, but the start record may dangle.
        assert_eq!((fake.trace_len(), fake.0.borrow().begins), (0, begins));
        assert_eq!(mailbox.fence(), Some(DutyFailure::JournalUnresolved));
        assert!(mailbox.evidence().clean_no_mutation());
        assert_no_further_transfer(&mut mailbox, &fake);
        drop(mailbox);
        assert_eq!(fake.0.borrow().releases, 1);
    }
}

#[test]
fn an_unwind_inside_the_transaction_leaves_the_command_unresolved() {
    // Prerequisite and pacing callbacks run inside the transaction, so an
    // unwind there cannot establish whether the command ran.
    for faults in [
        json!([{"at": ["prepare", 1], "panic": true}]),
        json!([{"at": ["admit", 1], "panic": true}]),
        json!([{"at": ["wait", 1], "panic": true}]),
    ] {
        let fake = Fake::new(&duty_row(json!({
            "publications": [{"n": 1, "busy": 1}],
            "faults": faults
        })));
        let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
        let unwound = catch_unwind(AssertUnwindSafe(|| {
            stop(&mut mailbox, &fake, StopStep::Staged1)
        }));
        assert!(unwound.is_err());
        assert_eq!(mailbox.fence(), Some(DutyFailure::CommandUnresolved));
        assert!(mailbox.evidence().transfer_in_flight);
        assert!(fake.0.borrow().outcomes.is_empty());
        assert_no_further_transfer(&mut mailbox, &fake);
    }
}

#[test]
fn an_unwinding_finish_leaves_the_mailbox_fenced() {
    // After an ambiguous FE publish, and after a confirmed write and its
    // confirming read (two commands).
    for (faults, step, outcome, possibly_submitted) in [
        (
            json!([
                {"at": ["call", 36], "perform": false, "result": [false, 0, 1, 1]},
                {"at": ["finish", 1], "panic": true}
            ]),
            StopStep::Selector,
            TransferOutcome::Unresolved,
            1,
        ),
        (
            json!([{"at": ["finish", 1], "panic": true}]),
            StopStep::Staged1,
            TransferOutcome::Completed,
            2,
        ),
    ] {
        let fake = Fake::new(&duty_row(json!({ "faults": faults })));
        let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
        let unwound = catch_unwind(AssertUnwindSafe(|| stop(&mut mailbox, &fake, step)));
        assert!(unwound.is_err());
        assert_eq!(fake.0.borrow().outcomes, [outcome]);
        // As a failed record: the journal reason first, whatever the outcome.
        assert_eq!(mailbox.fence(), Some(DutyFailure::JournalUnresolved));
        let evidence = mailbox.evidence();
        assert!(evidence.transfer_in_flight);
        assert_eq!(evidence.mutations_possibly_submitted, possibly_submitted);
        assert!(!evidence.clean_no_mutation());
        assert_no_further_transfer(&mut mailbox, &fake);
        drop(mailbox);
        assert_eq!(fake.0.borrow().releases, 1);
    }
}

#[test]
fn a_returning_transfer_leaves_no_unwind_fence() {
    let fake = Fake::new(&duty_row(json!({})));
    let mut mailbox = open(&fake, rz09_0581(), Options::DEFAULT);
    assert_eq!(
        stop(&mut mailbox, &fake, StopStep::Staged1).disposition,
        Disposition::Confirmed
    );
    assert_eq!(
        read(&mut mailbox, &fake).disposition,
        Disposition::Confirmed
    );
    assert_eq!(mailbox.fence(), None);
    assert!(!mailbox.evidence().transfer_in_flight);
}

#[test]
fn options_keep_managed_bounds() {
    let ms = Duration::from_millis;
    let tick = Duration::from_nanos(100);
    assert_eq!(
        Options::new(ms(2000), ms(30_000), 128),
        Some(Options::DEFAULT)
    );
    assert!(Options::new(Duration::ZERO, ms(30_000), 128).is_none());
    assert!(Options::new(Duration::from_nanos(99), ms(30_000), 128).is_none());
    assert!(Options::new(tick, ms(30_000), 128).is_some());
    assert!(Options::new(ms(5000), ms(30_000), 128).is_some());
    assert!(Options::new(ms(5000) + tick, ms(30_000), 128).is_none());
    assert!(Options::new(ms(2000), ms(2000), 128).is_some());
    assert!(Options::new(ms(2000), ms(2000) - tick, 128).is_none());
    assert!(Options::new(ms(2000), ms(60_000), 128).is_some());
    assert!(Options::new(ms(2000), ms(60_000) + tick, 128).is_none());
    assert!(Options::new(ms(2000), Duration::MAX, 128).is_none());
    assert!(Options::new(ms(2000), ms(30_000), 0).is_none());
    assert!(Options::new(ms(2000), ms(30_000), 1).is_some());
    assert!(Options::new(ms(2000), ms(30_000), 1000).is_some());
    assert!(Options::new(ms(2000), ms(30_000), 1001).is_none());
}

#[test]
fn the_port_receives_the_remaining_deadline() {
    struct Budgets(Fake, Rc<RefCell<Vec<Duration>>>);
    impl BytePort for Budgets {
        fn select(
            &mut self,
            field: MailboxField,
            budget: Duration,
        ) -> Result<PortResult, PortRaised> {
            self.1.borrow_mut().push(budget);
            self.0.port().select(field, budget)
        }
        fn read(&mut self, budget: Duration) -> Result<PortResult, PortRaised> {
            self.1.borrow_mut().push(budget);
            self.0.port().read(budget)
        }
        fn write(&mut self, value: u8, budget: Duration) -> Result<PortResult, PortRaised> {
            self.1.borrow_mut().push(budget);
            self.0.port().write(value, budget)
        }
        fn release(self) -> Release {
            self.0.port().release()
        }
    }
    let fake = Fake::new(&duty_row(
        json!({"faults": [{"at": ["call", 2], "advanceMs": 500}]}),
    ));
    let budgets = Rc::new(RefCell::new(Vec::new()));
    let mut mailbox = Mailbox::new(
        rz09_0581(),
        Budgets(fake.clone(), budgets.clone()),
        Options::DEFAULT,
    );
    assert!(
        mailbox
            .stop(StopStep::Staged1, &mut fake.clone(), &mut fake.clone())
            .disposition
            == Disposition::Confirmed
    );
    let budgets = budgets.borrow();
    assert_eq!(
        budgets[..3],
        [
            Duration::from_secs(2),
            Duration::from_secs(2),
            Duration::from_millis(1500)
        ]
    );
    assert!(
        budgets[3..]
            .iter()
            .all(|budget| *budget == Duration::from_millis(1500))
    );
}

#[test]
fn polls_are_paced_across_the_transaction_deadline() {
    let default = Options::DEFAULT;
    assert_eq!(default.transaction_timeout(), Duration::from_secs(2));
    // 2,000 ms over 128 polls, rounded up.
    assert_eq!(default.poll_interval(), Duration::from_millis(16));
    let options = Options::new(Duration::from_secs(5), Duration::from_secs(30), 1000).unwrap();
    assert_eq!(options.transaction_timeout(), Duration::from_secs(5));
    assert_eq!(options.poll_interval(), Duration::from_millis(5));
}
