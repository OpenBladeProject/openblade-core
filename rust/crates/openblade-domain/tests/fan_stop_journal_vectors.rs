//! The managed vectors for the direct-duty journal and coordinator.
//!
//! `FanStopJournalNativeVectorsTests` records managed
//! `So6120DirectDutyJournal` and `So6120DirectDutyCoordinator`. Here each
//! journal row replays its recorded bodies through the native journal over
//! a memory file with the same storage faults; body and frame rows inspect
//! the same damaged files; and coordinator rows drive the native operation
//! over this file's copy of the recorder's scripted boundary. The tests
//! below cover the crash points between a write's durable records.
#![cfg(feature = "fan-stop")]
use openblade_domain::fan_stop::duty::{
    self, Boundary, CommandEvidence, Disposition, Duties, DutyOperation, DutyResult, Raised,
    ReadResult, TransferOutcome, WriteResult,
};
use openblade_domain::fan_stop::journal::{
    self, Checkpoint, Controls, DutyFailure, Entry, Files, Identity, Inspection, Journal,
    MailboxResult, Mutation, Observation, Owner, Plan, PortObservation, PortResult, Recovery,
    Register, Snapshot, json as wire, mailbox_failure, port_effect, port_operation,
};
use openblade_domain::fan_stop::reservation::OperationId;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;

const VECTORS: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/fan-stop-journal-vectors.json"
);

/// Managed `So6120JournalWriteStage`, where the recorder's fault fires.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    BeforeWrite,
    BeforeFlush,
    AfterFlush,
    /// Only a prefix of the frame reaches the file.
    Torn(usize),
}

/// One journal file in memory: `None` until it is created.
#[derive(Default)]
struct Memory {
    file: RefCell<Option<Vec<u8>>>,
    fail: Cell<Option<Stage>>,
}

impl Memory {
    fn bytes(&self) -> Option<Vec<u8>> {
        self.file.borrow().clone()
    }
}

impl Files for Memory {
    fn create_new(&self, header: &[u8]) -> io::Result<()> {
        let mut file = self.file.borrow_mut();
        if file.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        *file = Some(header.to_vec());
        Ok(())
    }

    fn append(&self, bytes: &[u8]) -> io::Result<()> {
        let mut file = self.file.borrow_mut();
        let file = file.as_mut().ok_or(io::ErrorKind::NotFound)?;
        match self.fail.take() {
            None => {
                file.extend_from_slice(bytes);
                Ok(())
            }
            Some(Stage::BeforeWrite) => Err(io::Error::other("fault injected by the vector")),
            Some(Stage::BeforeFlush | Stage::AfterFlush) => {
                // The bytes were written; their durability is unknown.
                file.extend_from_slice(bytes);
                Err(io::Error::other("fault injected by the vector"))
            }
            Some(Stage::Torn(length)) => {
                file.extend_from_slice(&bytes[..length]);
                Err(io::Error::other("torn by the test"))
            }
        }
    }

    fn read(&self, limit: usize) -> io::Result<Vec<u8>> {
        let file = self.file.borrow();
        let bytes = file.as_ref().ok_or(io::ErrorKind::NotFound)?;
        Ok(bytes[..bytes.len().min(limit + 1)].to_vec())
    }
}

fn guid(value: u32) -> OperationId {
    OperationId::parse(&format!("00000000-0000-0000-0000-{value:012x}")).unwrap()
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Complete frames after the header, stopping at the first incomplete one,
/// as the recorder counts them.
fn frames(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut frames = Vec::new();
    let mut offset = 11;
    while bytes.len() >= 11 && offset + 4 <= bytes.len() {
        let count = i32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        if count <= 0 || offset + 4 + count as usize + 32 > bytes.len() {
            break;
        }
        frames.push((offset, offset + 4 + count as usize + 32));
        offset += 4 + count as usize + 32;
    }
    frames
}

/// Managed `Serialize(identity)`: the binding record's payload.
fn identity_text(identity: &Identity) -> String {
    let record = wire::encode(1, &Entry::Binding(identity.clone()));
    record
        .strip_prefix("{\"Sequence\":1,\"Kind\":0,\"Data\":")
        .and_then(|rest| rest.strip_suffix('}'))
        .unwrap()
        .to_owned()
}

fn controls_json(controls: &Controls) -> Value {
    json!([
        controls.selector,
        controls.manual,
        controls.override_flags,
        controls.staged1,
        controls.staged2,
        controls.cycle,
        controls.policy_command,
        controls.staged3
    ])
}

fn inspection_json(inspection: &Inspection) -> Value {
    json!({
        "complete": inspection.complete,
        "corrupt": inspection.corrupt,
        "fenced": inspection.fenced,
        "unresolvedWork": inspection.unresolved_work,
        "permissionPublicationPossible": inspection.permission_publication_possible,
        "permissionRestoredConfirmed": inspection.permission_restored_confirmed,
        "records": inspection.records,
        "checkpointGeneration": inspection.checkpoint_generation,
        "lastConfirmedControls": inspection.last_confirmed_controls.as_ref().map(controls_json),
        "identity": inspection.identity.as_ref().map(identity_text),
        "formatVersion": inspection.format_version,
    })
}

fn rows<'a>(vectors: &'a Value, section: &str) -> &'a Vec<Value> {
    vectors[section].as_array().unwrap()
}

/// Replays every journal row, checking it against the recording, and
/// returns each row's file.
fn replay_journals(vectors: &Value, failures: &mut Vec<String>) -> HashMap<String, Vec<u8>> {
    let mut files = HashMap::new();
    for row in rows(vectors, "journals") {
        let name = row["name"].as_str().unwrap();
        let fault = row["fault"].as_array().map(|fault| {
            let stage = match fault[1].as_i64().unwrap() {
                0 => Stage::BeforeWrite,
                1 => Stage::BeforeFlush,
                _ => Stage::AfterFlush,
            };
            (fault[0].as_u64().unwrap() as usize, stage)
        });
        let memory = Memory::default();
        let mut writer: Option<Journal<&Memory>> = None;
        for (index, record) in rows(row, "records").iter().enumerate() {
            let body = record["body"].as_str().unwrap();
            let (sequence, entry) = wire::decode(body.as_bytes()).unwrap_or_else(|_| {
                panic!("{name} record {index}: the native decoder refused {body}")
            });
            if wire::encode(sequence, &entry) != body {
                failures.push(format!(
                    "{name} record {index}: encoded {}",
                    wire::encode(sequence, &entry)
                ));
            }
            if let Some((attempt, stage)) = fault
                && attempt == index + 1
            {
                memory.fail.set(Some(stage));
            }
            let accepted = if index == 0 {
                let Entry::Binding(identity) = &entry else {
                    panic!("{name}: no binding")
                };
                match Journal::create(&memory, identity) {
                    Ok(journal) => {
                        writer = Some(journal);
                        true
                    }
                    Err(_) => false,
                }
            } else {
                writer
                    .as_mut()
                    .is_some_and(|journal| journal.append(entry).is_ok())
            };
            if accepted != record["accepted"].as_bool().unwrap() {
                failures.push(format!("{name} record {index}: accepted {accepted}"));
            }
        }
        let bytes = memory.bytes();
        let content = bytes.clone().unwrap_or_default();
        if json!(frames(&content).len()) != row["frames"] {
            failures.push(format!("{name}: {} frames", frames(&content).len()));
        }
        if json!(sha256(&content)) != row["sha256"] {
            failures.push(format!("{name}: file differs"));
        }
        let inspection = match &bytes {
            Some(_) => inspection_json(&journal::inspect(&memory).unwrap()),
            None => Value::Null,
        };
        if inspection != row["inspection"] {
            failures.push(format!("{name}: inspection {inspection}"));
        }
        files.insert(name.to_owned(), content);
    }
    files
}

fn check_inspection(row: &Value, bytes: &[u8], failures: &mut Vec<String>) {
    let inspection = inspection_json(&journal::inspect_bytes(bytes));
    if inspection != row["inspection"] {
        failures.push(format!("{}: inspection {inspection}", row["name"]));
    }
}

#[test]
fn journal_rows_match_the_managed_journal() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let mut failures = Vec::new();
    let files = replay_journals(&vectors, &mut failures);

    for row in rows(&vectors, "bodies") {
        let bytes = &files[row["base"].as_str().unwrap()];
        let keep = row["records"].as_u64().unwrap() as usize;
        let end = if keep == 0 {
            11
        } else {
            frames(bytes)[keep - 1].1
        };
        let previous: [u8; 32] = if keep == 0 {
            [0; 32]
        } else {
            bytes[end - 32..end].try_into().unwrap()
        };
        let (frame, _) = journal::frame(&previous, row["body"].as_str().unwrap().as_bytes());
        check_inspection(row, &[&bytes[..end], &frame[..]].concat(), &mut failures);
    }

    for row in rows(&vectors, "frames") {
        let mut bytes = files[row["base"].as_str().unwrap()].clone();
        let (kind, value) = row["damage"].as_object().unwrap().iter().next().unwrap();
        match kind.as_str() {
            "truncate" => bytes.truncate(bytes.len() - value.as_u64().unwrap() as usize),
            "flip" => {
                let offset = value.as_i64().unwrap();
                let index = if offset < 0 {
                    bytes.len() as i64 + offset
                } else {
                    offset
                };
                bytes[index as usize] ^= 1;
            }
            "header" => bytes[..11].copy_from_slice(value.as_str().unwrap().as_bytes()),
            "length" => {
                let (offset, _) = frames(&bytes)[value[0].as_u64().unwrap() as usize];
                let length = value[1].as_i64().unwrap() as i32;
                bytes[offset..offset + 4].copy_from_slice(&length.to_le_bytes());
            }
            "append" => {
                let text = value.as_str().unwrap();
                bytes.extend(
                    (0..text.len())
                        .step_by(2)
                        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()),
                );
            }
            other => panic!("unknown damage {other}"),
        }
        check_inspection(row, &bytes, &mut failures);
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ------------------------------------------------------------- coordinator

/// The recorder's `ScriptedBoundary`: a simulated controller whose fault
/// list overrides the call with that index.
struct Scripted {
    faults: Map<String, Value>,
    cancelled: bool,
    three: bool,
    pwm_follows: bool,
    owner: Owner,
    controls: Controls,
    actual: [u8; 3],
    current: [u8; 3],
    tach: [u8; 3],
    status: u8,
    active: u8,
    sequence: i64,
    clock: i64,
    index: usize,
    calls: Vec<Value>,
}

fn row_owner(row: &Value) -> Owner {
    Owner {
        operation_id: guid(1),
        device_identity: row["device"]
            .as_str()
            .unwrap_or("SO6120 synthetic device")
            .to_owned(),
        firmware_evidence: "EC1.04 synthetic evidence".to_owned(),
        controller_session: guid(2),
    }
}

fn bytes_of(value: &Value, default: &[u8]) -> Vec<u8> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item.as_u64().unwrap() as u8)
                .collect()
        })
        .unwrap_or_else(|| default.to_vec())
}

impl Scripted {
    fn new(row: &Value) -> Self {
        let three = row["three"].as_bool() == Some(true);
        let initial = bytes_of(&row["controls"], &[5, 0, 0x11, 10, 20, 183, 0]);
        let controls = Controls {
            selector: initial[0],
            manual: initial[1],
            override_flags: initial[2],
            staged1: initial[3],
            staged2: initial[4],
            cycle: initial[5],
            policy_command: initial[6],
            staged3: three.then(|| initial.get(7).copied().unwrap_or(30)),
        };
        let actual: [u8; 3] = bytes_of(&row["actual"], &[50, 60, 70]).try_into().unwrap();
        Self {
            faults: row["faults"].as_object().cloned().unwrap_or_default(),
            cancelled: false,
            three,
            pwm_follows: row["pwmFollows"].as_bool() != Some(false),
            owner: row_owner(row),
            controls,
            actual,
            current: actual,
            tach: bytes_of(&row["tach"], &[20, 20, 20]).try_into().unwrap(),
            status: row["status"].as_u64().unwrap_or(0) as u8,
            active: row["active"].as_u64().unwrap_or(1) as u8,
            sequence: 0,
            clock: 0,
            index: 0,
            calls: Vec::new(),
        }
    }

    fn call(&mut self, call: Value) -> Result<String, Raised> {
        let fault = self
            .faults
            .get(&self.index.to_string())
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        self.index += 1;
        self.calls.push(call);
        if fault == "cancel" {
            self.cancelled = true;
        }
        if fault == "throw" {
            return Err(Raised);
        }
        Ok(fault)
    }

    fn flag(&mut self, call: Value) -> Result<bool, Raised> {
        Ok(self.call(call)? != "false")
    }

    fn observation(&mut self, number: i64, active_state: u8) -> Observation {
        let started = self.clock;
        self.clock += 10;
        Observation {
            owner: self.owner.clone(),
            sequence: number,
            started_timestamp: started,
            completed_timestamp: self.clock,
            snapshot: Snapshot {
                controls: self.controls,
                actual1: self.current[0],
                actual2: self.current[1],
                tach1: self.tach[0],
                tach2: self.tach[1],
                policy_status: self.status,
                active_state,
                actual3: self.three.then_some(self.current[2]),
                tach3: self.three.then_some(self.tach[2]),
            },
        }
    }
}

impl Scripted {
    /// The recorder's `Plan`: a planned trial approved against this
    /// controller's current state unless the op moves its baseline.
    fn plan(&self, op: &Value) -> Plan {
        let duties = bytes_of(&op["duties"], &[]);
        let initial = bytes_of(&op["controls"], &[]);
        let controls = if initial.is_empty() {
            self.controls
        } else {
            Controls {
                selector: initial[0],
                manual: initial[1],
                override_flags: initial[2],
                staged1: initial[3],
                staged2: initial[4],
                cycle: initial[5],
                policy_command: initial[6],
                staged3: None,
            }
        };
        let actual = bytes_of(&op["actual"], &self.current[..2]);
        let mut owner = self.owner.clone();
        if op["otherOwner"].as_bool() == Some(true) {
            owner.controller_session = guid(9);
        }
        Plan {
            plan_id: guid(0x900),
            baseline: Observation {
                owner,
                sequence: 0,
                started_timestamp: 0,
                completed_timestamp: 0,
                snapshot: Snapshot {
                    controls,
                    actual1: actual[0],
                    actual2: actual[1],
                    tach1: self.tach[0],
                    tach2: self.tach[1],
                    policy_status: self.status,
                    active_state: self.active,
                    actual3: None,
                    tach3: None,
                },
            },
            requested_duty1: duties[0],
            requested_duty2: duties[1],
            prepared_timestamp: 0,
            allow_bounded_pwm_drift: op["drift"].as_bool() == Some(true),
            target_policy: op["policy"].as_i64().unwrap_or(0) as i32,
        }
    }
}

fn confirmed(observation: Observation) -> Result<ReadResult, Raised> {
    Ok(ReadResult {
        disposition: Disposition::Confirmed,
        observation: Some(observation),
    })
}

impl Boundary for Scripted {
    fn cancelled(&mut self) -> bool {
        self.cancelled
    }

    fn claim_entry(&mut self, _: &Owner, captured_profile: i32) -> Result<bool, Raised> {
        self.flag(json!(["claimEntry", captured_profile]))
    }

    fn claim_exit(&mut self, checkpoint: &Checkpoint) -> Result<bool, Raised> {
        self.flag(json!(["claimExit", checkpoint.generation]))
    }

    fn read_duty(&mut self) -> Result<ReadResult, Raised> {
        let empty = |disposition| {
            Ok(ReadResult {
                disposition,
                observation: None,
            })
        };
        match self.call(json!(["read"]))?.as_str() {
            "unsubmitted" => return empty(Disposition::DefinitelyUnsubmitted),
            "unresolved" => return empty(Disposition::Unresolved),
            "missing" => return empty(Disposition::Confirmed),
            "drift" => self.controls.selector = 7,
            "inactive" => {
                let observation = self.observation(self.sequence + 1, 0);
                return confirmed(observation);
            }
            "replay" => {
                let observation = self.observation(self.sequence, self.active);
                return confirmed(observation);
            }
            "tachStopped" => self.tach = [0; 3],
            _ => {}
        }
        self.sequence += 1;
        let observation = self.observation(self.sequence, self.active);
        confirmed(observation)
    }

    fn record_intent(
        &mut self,
        _: &Owner,
        mutation: &Mutation,
        observation: &Observation,
    ) -> Result<bool, Raised> {
        self.flag(json!([
            "intent",
            mutation.register.0,
            mutation.value,
            observation.sequence
        ]))
    }

    fn admit_write(&mut self, _: &Owner, mutation: &Mutation) -> Result<bool, Raised> {
        self.flag(json!(["admit", mutation.register.0, mutation.value]))
    }

    fn submit(&mut self, mutation: &Mutation, before: &Observation) -> Result<WriteResult, Raised> {
        let fault = self.call(json!([
            "write",
            mutation.register.0,
            mutation.value,
            before.sequence
        ]))?;
        let success = MailboxResult {
            failure: mailbox_failure::NONE,
            value: Some(mutation.value),
            commands_possibly_submitted: 2,
            commands_completed: 2,
            write_handler_completed: true,
            operations: Vec::new(),
        };
        let result = |disposition, transaction| {
            Ok(WriteResult {
                disposition,
                transaction,
            })
        };
        match fault.as_str() {
            "unsubmitted" => {
                return result(
                    Disposition::DefinitelyUnsubmitted,
                    Some(MailboxResult::unsubmitted(mailbox_failure::CANCELLED)),
                );
            }
            "unsubmittedHandler" => {
                let completed = MailboxResult {
                    write_handler_completed: true,
                    ..MailboxResult::unsubmitted(mailbox_failure::CANCELLED)
                };
                return result(Disposition::DefinitelyUnsubmitted, Some(completed));
            }
            "unsubmittedPossible" => {
                let possible = MailboxResult {
                    commands_possibly_submitted: 1,
                    ..MailboxResult::unsubmitted(mailbox_failure::CANCELLED)
                };
                return result(Disposition::DefinitelyUnsubmitted, Some(possible));
            }
            "unresolved" => return result(Disposition::Unresolved, None),
            "mismatch" => {
                let mismatch = MailboxResult {
                    value: Some(mutation.value ^ 1),
                    ..success
                };
                return result(Disposition::Confirmed, Some(mismatch));
            }
            "partial" => {
                return result(
                    Disposition::Confirmed,
                    Some(MailboxResult {
                        commands_completed: 1,
                        ..success
                    }),
                );
            }
            "ignored" => return result(Disposition::Confirmed, Some(success)),
            _ => {}
        }
        self.controls = self
            .controls
            .with(mutation.register, mutation.value)
            .unwrap();
        if self.pwm_follows {
            self.current = if self.controls.selector == 0xFE {
                [
                    self.controls.staged1,
                    self.controls.staged2,
                    self.controls.staged3.unwrap_or(0),
                ]
            } else {
                self.actual
            };
        }
        result(Disposition::Confirmed, Some(success))
    }

    fn record_not_submitted(
        &mut self,
        _: &Owner,
        mutation: &Mutation,
        reason: DutyFailure,
    ) -> Result<bool, Raised> {
        self.flag(json!([
            "notSubmitted",
            mutation.register.0,
            mutation.value,
            reason.wire()
        ]))
    }

    fn record_checkpoint(&mut self, checkpoint: &Checkpoint) -> Result<bool, Raised> {
        self.flag(json!([
            "checkpoint",
            checkpoint.generation,
            checkpoint.owned,
            controls_json(&checkpoint.expected),
            checkpoint.observation.sequence
        ]))
    }

    fn record_fence(&mut self, _: &Owner, reason: DutyFailure) -> Result<bool, Raised> {
        self.flag(json!(["fence", reason.wire()]))
    }
}

fn checkpoint_json(checkpoint: &Checkpoint) -> Value {
    json!({
        "generation": checkpoint.generation,
        "owned": checkpoint.owned,
        "expected": controls_json(&checkpoint.expected),
        "observation": checkpoint.observation.sequence,
    })
}

fn disposition_wire(disposition: Disposition) -> i32 {
    match disposition {
        Disposition::Confirmed => 0,
        Disposition::DefinitelyUnsubmitted => 1,
        Disposition::Unresolved => 2,
    }
}

fn result_json(result: &DutyResult) -> Value {
    json!({
        "failure": result.failure.wire(),
        "cleanup": result.cleanup_checkpoint.as_ref().map(checkpoint_json),
        "directEntryConfirmed": result.direct_entry_confirmed,
        "normalModeObserved": result.normal_mode_observed,
        "cleanupConfirmed": result.cleanup_confirmed,
        "commandsFenced": result.commands_fenced,
        "durableFenceConfirmed": result.durable_fence_confirmed,
        "permissionPublicationPossible": result.permission_publication_possible,
        "permissionEnabledConfirmed": result.permission_enabled_confirmed,
        "permissionRestoredConfirmed": result.permission_restored_confirmed,
        "observations": result.observations.iter().map(|item| item.sequence).collect::<Vec<_>>(),
        "writes": result.writes.iter().map(|item| disposition_wire(item.disposition)).collect::<Vec<_>>(),
    })
}

#[test]
fn coordinator_rows_match_the_managed_coordinator() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let mut failures = Vec::new();
    for row in rows(&vectors, "coordinator") {
        let name = row["name"].as_str().unwrap();
        let boundary = Scripted::new(row);
        let three = boundary.three;
        let mut operation = DutyOperation::new(row_owner(row), boundary, three);
        let mut results = Vec::new();
        for op in rows(row, "ops") {
            let (kind, value) = op.as_object().unwrap().iter().next().unwrap();
            let result = match kind.as_str() {
                "enter" => {
                    let byte = |index: usize| value[index].as_u64().map(|v| v as u8);
                    let duties = Duties {
                        first: byte(1).unwrap(),
                        second: byte(2).unwrap(),
                        third: byte(3),
                    };
                    operation.enter(
                        value[0].as_i64().unwrap() as i32,
                        duties,
                        value[4].as_i64().unwrap() as i32,
                    )
                }
                "enterPrepared" => {
                    let plan = operation.boundary().plan(value);
                    operation.enter_prepared(value["profile"].as_i64().unwrap() as i32, &plan)
                }
                "restore" => operation.restore(),
                other => panic!("{name}: unknown op {other}"),
            };
            results.push(result_json(&result));
        }
        let observed = [
            ("calls", Value::Array(operation.boundary().calls.clone())),
            ("results", Value::Array(results)),
            (
                "final",
                json!({
                    "latest": operation.latest().map(checkpoint_json),
                    "fenced": operation.fenced(),
                }),
            ),
        ];
        for (member, value) in observed {
            if value != row[member] {
                failures.push(format!("{name} {member}: {value}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ------------------------------------------------------------ crash points

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// The Service's owned Stop identity: Balanced, zero duty, format 1.
fn owned_stop_identity() -> Identity {
    Identity::for_service(
        &journal::ContractEvidence {
            device_identity: "SO6120 synthetic device".into(),
            firmware_identity: "EC synthetic evidence".into(),
            contract_sha256: A.into(),
            firmware_sha256: A.replace('a', "b"),
        },
        guid(1),
        guid(2),
        4242,
        638_000_000_000_000_000,
    )
}

/// Builds an owned Stop journal one durable record at a time, as the
/// session records a confirmed write.
struct Writer {
    journal: Journal<Memory>,
    owner: Owner,
    controls: Controls,
    baseline: Controls,
    checkpoint: Option<Checkpoint>,
    latest: Option<Observation>,
    next_id: u32,
}

impl Writer {
    fn new() -> Self {
        let identity = owned_stop_identity();
        let baseline = Controls {
            selector: 0,
            manual: 0,
            override_flags: 0x11,
            staged1: 10,
            staged2: 20,
            cycle: 183,
            policy_command: 0,
            staged3: None,
        };
        Self {
            owner: identity.owner.clone(),
            journal: Journal::create(Memory::default(), &identity).unwrap(),
            controls: baseline,
            baseline,
            checkpoint: None,
            latest: None,
            next_id: 0x100,
        }
    }

    fn id(&mut self) -> OperationId {
        self.next_id += 1;
        guid(self.next_id)
    }

    fn append(&mut self, entry: Entry) {
        self.journal.append(entry).unwrap();
    }

    fn observe(&mut self) {
        let sequence = self.latest.as_ref().map_or(0, |seen| seen.sequence) + 1;
        let observation = Observation {
            owner: self.owner.clone(),
            sequence,
            started_timestamp: sequence * 10,
            completed_timestamp: sequence * 10 + 1,
            snapshot: Snapshot {
                controls: self.controls,
                actual1: 50,
                actual2: 60,
                tach1: 20,
                tach2: 20,
                policy_status: 0,
                active_state: 1,
                actual3: None,
                tach3: None,
            },
        };
        self.latest = Some(observation.clone());
        self.append(Entry::Observation(observation));
    }

    fn commit(&mut self, checkpoint: Checkpoint) {
        self.checkpoint = Some(checkpoint.clone());
        self.append(Entry::Checkpoint(checkpoint));
    }

    fn initialize(&mut self) {
        self.append(Entry::EntryClaim {
            owner: self.owner.clone(),
            profile: journal::profile::BALANCED,
        });
        self.observe();
        self.commit(Checkpoint {
            owner: self.owner.clone(),
            generation: 1,
            profile: journal::profile::BALANCED,
            baseline: self.baseline,
            expected: self.controls,
            owned: journal::owned::NONE,
            observation: self.latest.clone().unwrap(),
        });
    }

    /// Intent, transfer and its prepared request: everything before the
    /// write's publication. Returns the request id.
    fn prepare(&mut self, register: Register, value: u8) -> OperationId {
        self.observe();
        self.append(Entry::Intent {
            owner: self.owner.clone(),
            mutation: Mutation {
                register,
                value,
                expected: self.controls,
            },
            observation: self.latest.clone().unwrap(),
        });
        let transfer = self.id();
        self.append(Entry::TransferBegin(journal::Transfer {
            id: transfer,
            register,
            write_value: Some(value),
        }));
        let request = self.id();
        self.append(Entry::RequestPrepared(journal::MailboxRequest {
            id: request,
            register,
            write_value: Some(value),
        }));
        request
    }

    /// Publication, the confirming read and the transfer's result.
    fn submit(&mut self, request: OperationId, register: Register, value: u8) {
        self.append(Entry::Publication(request));
        let confirmation = self.id();
        self.append(Entry::RequestPrepared(journal::MailboxRequest {
            id: confirmation,
            register,
            write_value: None,
        }));
        self.append(Entry::Publication(confirmation));
        let port = |id, phase: &str, operation, argument, value, bytes| PortObservation {
            request_id: id,
            phase: phase.into(),
            operation,
            argument,
            result: Some(PortResult {
                succeeded: true,
                bytes_returned: bytes,
                value,
                native_error: 0,
                effect: port_effect::PERFORMED,
            }),
            exception_type: None,
        };
        self.append(Entry::TransferResult(MailboxResult {
            failure: mailbox_failure::NONE,
            value: Some(value),
            commands_possibly_submitted: 2,
            commands_completed: 2,
            write_handler_completed: true,
            operations: vec![
                port(
                    request,
                    "publish",
                    port_operation::WRITE_DATA,
                    Some(0xA1),
                    0,
                    10,
                ),
                port(
                    confirmation,
                    "publish",
                    port_operation::WRITE_DATA,
                    Some(0xA0),
                    0,
                    10,
                ),
                port(
                    confirmation,
                    "completion",
                    port_operation::SELECT_INDEX,
                    Some(0xA0),
                    0,
                    10,
                ),
                port(
                    confirmation,
                    "completion",
                    port_operation::READ_DATA,
                    None,
                    value,
                    1,
                ),
            ],
        }));
    }

    /// The readback observation, then the checkpoint.
    fn confirm(&mut self, register: Register, value: u8, restoring: bool) {
        self.controls = self.controls.with(register, value).unwrap();
        self.observe();
        let current = self.checkpoint.clone().unwrap();
        let field = Controls::owned_field(register).unwrap();
        self.commit(Checkpoint {
            generation: current.generation + 1,
            expected: self.controls,
            owned: if restoring {
                current.owned & !field
            } else {
                current.owned | field
            },
            observation: self.latest.clone().unwrap(),
            ..current
        });
    }

    fn change(&mut self, register: Register, value: u8, restoring: bool) {
        let request = self.prepare(register, value);
        self.submit(request, register, value);
        self.confirm(register, value, restoring);
    }

    fn inspection(&self) -> Inspection {
        journal::inspect(self.journal.files()).unwrap()
    }
}

/// Entry to Stop's staged duties, then the permission write prepared.
fn stop_entry_to_override() -> Writer {
    let mut writer = Writer::new();
    writer.initialize();
    writer.change(Register::STAGED_DUTY1, 0, false);
    writer.change(Register::STAGED_DUTY2, 0, false);
    writer
}

#[test]
fn a_record_before_submission_leaves_reconciliation_without_permission_exposure() {
    let mut writer = stop_entry_to_override();
    writer.prepare(Register::OVERRIDE, 0x51);
    let inspection = writer.inspection();
    assert!(!inspection.corrupt && !inspection.fenced && inspection.unresolved_work);
    assert_eq!(inspection.recovery(), Recovery::ReadOnlyReconciliation);
    assert!(!inspection.permission_exposure_may_remain());
    assert_eq!(inspection.checkpoint_generation, Some(3));
}

#[test]
fn a_published_permission_write_keeps_its_exposure_until_restored() {
    let mut writer = stop_entry_to_override();
    let request = writer.prepare(Register::OVERRIDE, 0x51);
    writer.append(Entry::Publication(request));
    let inspection = writer.inspection();
    assert_eq!(inspection.recovery(), Recovery::ReadOnlyReconciliation);
    assert!(inspection.permission_exposure_may_remain());
    assert_eq!(
        inspection.last_confirmed_controls.unwrap().override_flags,
        0x11
    );
}

#[test]
fn a_readback_without_its_checkpoint_does_not_advance_the_confirmed_state() {
    let mut writer = stop_entry_to_override();
    let request = writer.prepare(Register::OVERRIDE, 0x51);
    writer.submit(request, Register::OVERRIDE, 0x51);
    writer.controls = writer.controls.with(Register::OVERRIDE, 0x51).unwrap();
    writer.observe();
    let inspection = writer.inspection();
    assert_eq!(inspection.recovery(), Recovery::ReadOnlyReconciliation);
    assert!(inspection.permission_exposure_may_remain());
    assert_eq!(inspection.checkpoint_generation, Some(3));
    assert_eq!(
        inspection.last_confirmed_controls.unwrap().override_flags,
        0x11
    );
}

#[test]
fn a_torn_record_is_corrupt_and_keeps_the_state_before_it() {
    let mut writer = stop_entry_to_override();
    let before = writer.inspection();
    let before_length = writer.journal.files().bytes().unwrap().len();
    writer.journal.files().fail.set(Some(Stage::Torn(7)));
    let mut next = writer.latest.clone().unwrap();
    next.sequence += 1;
    next.started_timestamp += 10;
    next.completed_timestamp += 10;
    assert!(writer.journal.append(Entry::Observation(next)).is_err());
    assert_eq!(
        writer.journal.files().bytes().unwrap().len(),
        before_length + 7
    );
    assert!(writer.journal.faulted());
    // No later record, fence or completion is admitted after a failure.
    assert!(
        writer
            .journal
            .append(Entry::Fence {
                owner: writer.owner.clone(),
                reason: 8
            })
            .is_err()
    );
    let inspection = writer.inspection();
    assert!(
        inspection.corrupt
            && inspection.unresolved_work
            && inspection.permission_publication_possible
    );
    assert_eq!(inspection.recovery(), Recovery::ReadOnlyReconciliation);
    assert_eq!(inspection.records, before.records);
    assert_eq!(
        inspection.checkpoint_generation,
        before.checkpoint_generation
    );
}

#[test]
fn a_failed_append_whose_bytes_landed_is_still_never_authority() {
    let mut writer = stop_entry_to_override();
    writer.journal.files().fail.set(Some(Stage::AfterFlush));
    let request = writer.id();
    let entry = Entry::TransferBegin(journal::Transfer {
        id: request,
        register: Register::ACTUAL_DUTY1,
        write_value: None,
    });
    assert!(writer.journal.append(entry).is_err());
    assert!(writer.journal.faulted());
    let inspection = writer.inspection();
    // The record is intact on disk; the writer still treats it as unknown.
    assert!(!inspection.corrupt && inspection.unresolved_work);
    assert_eq!(inspection.records, writer.journal.records() + 1);
    assert_eq!(inspection.recovery(), Recovery::ReadOnlyReconciliation);
}

#[test]
fn only_a_complete_handback_is_a_complete_recovery() {
    let mut writer = stop_entry_to_override();
    writer.change(Register::OVERRIDE, 0x51, false);
    writer.change(Register::SELECTOR, 0xFE, false);
    let entered = writer.inspection();
    assert_eq!(entered.recovery(), Recovery::ReadOnlyReconciliation);
    assert!(entered.permission_exposure_may_remain());
    let checkpoint = writer.checkpoint.clone().unwrap();
    writer.append(Entry::ExitClaim(checkpoint));
    writer.change(Register::SELECTOR, 0, true);
    writer.change(Register::OVERRIDE, 0x11, true);
    writer.change(Register::STAGED_DUTY1, 10, true);
    writer.change(Register::STAGED_DUTY2, 20, true);
    writer.observe();
    let generation = writer.checkpoint.as_ref().unwrap().generation;
    let sequence = writer.latest.as_ref().unwrap().sequence;
    writer.append(Entry::Complete {
        owner: writer.owner.clone(),
        generation,
        observation_sequence: sequence,
    });
    let inspection = writer.inspection();
    assert_eq!(inspection.recovery(), Recovery::Complete);
    assert!(!inspection.permission_exposure_may_remain());
    assert!(inspection.identity.as_ref().unwrap().is_owned_stop());
    assert!(inspection.identity.unwrap().matches_service(
        &journal::ContractEvidence {
            device_identity: "SO6120 synthetic device".into(),
            firmware_identity: "EC synthetic evidence".into(),
            contract_sha256: A.into(),
            firmware_sha256: A.replace('a', "b"),
        },
        4242,
        638_000_000_000_000_000
    ));
    // The finished journal admits nothing more.
    assert!(
        writer
            .journal
            .append(Entry::Fence {
                owner: writer.owner.clone(),
                reason: 8
            })
            .is_err()
    );
}

#[test]
fn a_fenced_journal_is_never_a_complete_recovery() {
    let mut writer = stop_entry_to_override();
    let request = writer.prepare(Register::OVERRIDE, 0x51);
    writer.append(Entry::Publication(request));
    writer.append(Entry::TransferResult(MailboxResult {
        failure: mailbox_failure::DEADLINE,
        value: None,
        commands_possibly_submitted: 1,
        commands_completed: 0,
        write_handler_completed: false,
        operations: Vec::new(),
    }));
    writer.append(Entry::Fence {
        owner: writer.owner.clone(),
        reason: DutyFailure::CommandUnresolved.wire(),
    });
    let inspection = writer.inspection();
    assert!(inspection.fenced);
    assert_eq!(inspection.recovery(), Recovery::ReadOnlyReconciliation);
    assert!(inspection.permission_exposure_may_remain());
}

#[test]
fn a_failed_reservation_rename_keeps_the_startup_unresolved_after_a_complete_journal() {
    use openblade_domain::fan_stop::reservation::{self, StartupDisposition};
    // The guardian finishes its reservation only after the journal is
    // complete. A rename that fails leaves pending.json in place, which a
    // later start reports as Unresolved however clean the journal is.
    struct Store(RefCell<Vec<String>>);
    impl reservation::Inspect for Store {
        fn verify_store(&self) -> io::Result<bool> {
            Ok(true)
        }
        fn contains(&self, name: &str) -> io::Result<bool> {
            Ok(self
                .0
                .borrow()
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(name)))
        }
    }
    let store = Store(RefCell::new(vec![reservation::PENDING.to_owned()]));
    assert_eq!(
        reservation::inspect_startup(&store),
        StartupDisposition::Unresolved
    );
    store.0.borrow_mut().clear();
    assert_eq!(
        reservation::inspect_startup(&store),
        StartupDisposition::Clear
    );
}

// --------------------------------------------------------- session rules

fn result(
    failure: i32,
    possibly: i32,
    completed: i32,
    handler: bool,
    operations: Vec<PortObservation>,
) -> MailboxResult {
    MailboxResult {
        failure,
        value: None,
        commands_possibly_submitted: possibly,
        commands_completed: completed,
        write_handler_completed: handler,
        operations,
    }
}

fn row(operation: i32, succeeded: bool, effect: i32, bytes: u32) -> PortObservation {
    PortObservation {
        request_id: guid(9),
        phase: "publish".into(),
        operation,
        argument: None,
        result: Some(PortResult {
            succeeded,
            bytes_returned: bytes,
            value: 0,
            native_error: 0,
            effect,
        }),
        exception_type: None,
    }
}

#[test]
fn known_unsubmitted_needs_a_clean_failure_and_certain_rows() {
    let clean = row(
        port_operation::WRITE_DATA,
        false,
        port_effect::NOT_PERFORMED,
        0,
    );
    let performed_read = row(port_operation::READ_DATA, true, port_effect::PERFORMED, 1);
    for failure in [
        mailbox_failure::CANCELLED,
        mailbox_failure::DEADLINE,
        mailbox_failure::PORT_FAILURE,
    ] {
        assert!(duty::known_unsubmitted(&result(
            failure,
            0,
            0,
            false,
            vec![clean.clone(), performed_read.clone()]
        )));
    }
    assert!(!duty::known_unsubmitted(&result(
        mailbox_failure::ADMISSION_REFUSED,
        0,
        0,
        false,
        vec![]
    )));
    assert!(!duty::known_unsubmitted(&result(
        mailbox_failure::DEADLINE,
        1,
        0,
        false,
        vec![]
    )));
    assert!(!duty::known_unsubmitted(&result(
        mailbox_failure::DEADLINE,
        0,
        1,
        false,
        vec![]
    )));
    assert!(!duty::known_unsubmitted(&result(
        mailbox_failure::DEADLINE,
        0,
        0,
        true,
        vec![]
    )));
    for ambiguous in [
        row(
            port_operation::WRITE_DATA,
            false,
            port_effect::MAY_HAVE_PERFORMED,
            0,
        ),
        row(
            port_operation::WRITE_DATA,
            true,
            port_effect::NOT_PERFORMED,
            0,
        ),
        row(port_operation::READ_DATA, true, port_effect::PERFORMED, 0),
        PortObservation {
            result: None,
            ..clean.clone()
        },
        PortObservation {
            exception_type: Some("IOException".into()),
            ..clean.clone()
        },
    ] {
        let failed = result(
            mailbox_failure::DEADLINE,
            0,
            0,
            false,
            vec![ambiguous.clone()],
        );
        assert!(!duty::known_unsubmitted(&failed), "{ambiguous:?}");
        assert!(duty::native_ambiguity(&failed), "{ambiguous:?}");
        assert_eq!(
            duty::transfer_outcome(&failed, false, false),
            TransferOutcome::Unresolved
        );
    }
    let failed = result(mailbox_failure::DEADLINE, 0, 0, false, vec![clean.clone()]);
    assert!(!duty::native_ambiguity(&failed));
    assert_eq!(
        duty::transfer_outcome(&failed, false, false),
        TransferOutcome::NotSubmitted
    );
    // A fenced session never records a clean non-submission.
    assert_eq!(
        duty::transfer_outcome(&failed, true, false),
        TransferOutcome::Unresolved
    );
    let refused = result(mailbox_failure::ADMISSION_REFUSED, 0, 0, false, vec![]);
    assert_eq!(
        duty::transfer_outcome(&refused, false, false),
        TransferOutcome::Unresolved
    );
    assert_eq!(
        duty::transfer_outcome(&refused, false, true),
        TransferOutcome::NotSubmitted
    );
    let started = result(mailbox_failure::ADMISSION_REFUSED, 1, 0, false, vec![]);
    assert_eq!(
        duty::transfer_outcome(&started, false, true),
        TransferOutcome::Unresolved
    );
    assert_eq!(
        duty::transfer_outcome(
            &MailboxResult {
                failure: 0,
                ..started
            },
            true,
            false
        ),
        TransferOutcome::Completed
    );
}

#[test]
fn command_evidence_is_clean_only_without_any_possible_mutation() {
    let mut evidence = CommandEvidence::default();
    assert!(evidence.clean_no_mutation());
    let read = result(
        0,
        1,
        1,
        false,
        vec![row(
            port_operation::READ_DATA,
            true,
            port_effect::PERFORMED,
            1,
        )],
    );
    evidence.record(&read, false);
    assert!(evidence.clean_no_mutation());
    let mut written = evidence;
    written.record(&result(0, 2, 2, true, vec![]), true);
    assert!(!written.clean_no_mutation());
    let mut pending = evidence;
    pending.record(
        &result(mailbox_failure::DEADLINE, 1, 0, false, vec![]),
        false,
    );
    assert!(!pending.clean_no_mutation());
    let mut in_flight = evidence;
    in_flight.transfer_in_flight = true;
    assert!(!in_flight.clean_no_mutation());
}

#[test]
fn owned_stop_budgets_bound_entry_and_auto_but_never_block_auto_entry() {
    let second = openblade_domain::fan_stop::TICKS_PER_SECOND;
    assert!(duty::owned_stop_entry_allowed(
        true,
        true,
        i64::MAX,
        true,
        || false
    ));
    assert!(duty::owned_stop_entry_allowed(
        false,
        false,
        45 * second - 1,
        true,
        || true
    ));
    assert!(!duty::owned_stop_entry_allowed(
        false,
        false,
        45 * second,
        true,
        || true
    ));
    assert!(!duty::owned_stop_entry_allowed(
        false,
        true,
        0,
        false,
        || true
    ));
    assert!(!duty::owned_stop_entry_allowed(
        false,
        false,
        0,
        true,
        || false
    ));
    assert!(duty::owned_stop_entry_allowed(
        false,
        false,
        0,
        false,
        || false
    ));
    assert!(duty::owned_stop_transaction_allowed(false, None));
    assert!(!duty::owned_stop_transaction_allowed(true, None));
    assert!(duty::owned_stop_transaction_allowed(
        true,
        Some(60 * second - 1)
    ));
    assert!(!duty::owned_stop_transaction_allowed(
        true,
        Some(60 * second)
    ));
}

#[test]
fn an_owned_stop_is_verified_only_at_zero_duty_while_active() {
    let mut boundary = Scripted::new(&json!({}));
    boundary.current = [0, 0, 0];
    let ReadResult {
        observation: Some(stopped),
        ..
    } = boundary.read_duty().unwrap()
    else {
        unreachable!()
    };
    assert!(duty::owned_stop_verified(&stopped, false));
    let mut inactive = stopped.clone();
    inactive.snapshot.active_state = 0;
    assert!(!duty::owned_stop_verified(&inactive, false));
    let mut spinning = stopped.clone();
    spinning.snapshot.actual2 = 1;
    assert!(!duty::owned_stop_verified(&spinning, false));
    assert!(!duty::owned_stop_verified(&stopped, true));
    let tach = ReadResult {
        disposition: Disposition::Confirmed,
        observation: Some(stopped.clone()),
    };
    assert_eq!(duty::coast_step(&tach, false), None);
    let mut coasted = stopped;
    coasted.snapshot.tach1 = 0;
    coasted.snapshot.tach2 = 0;
    let tach = ReadResult {
        disposition: Disposition::Confirmed,
        observation: Some(coasted),
    };
    assert_eq!(
        duty::coast_step(&tach, false),
        Some(duty::CoastResult::Stopped)
    );
    let unresolved = ReadResult {
        disposition: Disposition::Unresolved,
        observation: None,
    };
    assert_eq!(
        duty::coast_step(&unresolved, false),
        Some(duty::CoastResult::Unresolved)
    );
}

/// `recovery` admits `Complete` only when every inspected fact agrees, so a
/// later change to how inspection derives one of them cannot widen it.
#[test]
fn recovery_is_complete_only_when_every_fact_agrees() {
    let base = stop_entry_to_override().inspection();
    let done = Inspection {
        complete: true,
        corrupt: false,
        fenced: false,
        unresolved_work: false,
        ..base
    };
    assert_eq!(done.recovery(), Recovery::Complete);
    for broken in [
        Inspection {
            complete: false,
            ..done.clone()
        },
        Inspection {
            corrupt: true,
            ..done.clone()
        },
        Inspection {
            fenced: true,
            ..done.clone()
        },
        Inspection {
            unresolved_work: true,
            ..done.clone()
        },
    ] {
        assert_eq!(
            broken.recovery(),
            Recovery::ReadOnlyReconciliation,
            "{broken:?}"
        );
    }
}
