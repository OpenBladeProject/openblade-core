//! The journal's JSON: the exact bytes managed's `System.Text.Json` writes
//! (no naming policy, members in declaration order, enums as numbers, the
//! default encoder's escaping) and its strict reader (exact names, no
//! unknown or repeated member, constructor members required, init members
//! optional, integers only).

use super::super::reservation::OperationId as Guid;
use super::model::{
    Approval, Checkpoint, Controls, Entry, Identity, MailboxRequest, MailboxResult, Mutation,
    Observation, Owner, Plan, PortObservation, PortResult, Register, Snapshot, Transfer,
};
use serde::de::{self, Deserialize, Deserializer, IgnoredAny};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt::{self, Write as _};
use std::string::String;
use std::vec::Vec;

// ---------------------------------------------------------------- writing

/// One JSON object under construction.
struct Object<'a> {
    out: &'a mut String,
    first: bool,
}

impl<'a> Object<'a> {
    fn new(out: &'a mut String) -> Self {
        out.push('{');
        Self { out, first: true }
    }

    fn key(&mut self, name: &str) -> &mut String {
        if !self.first {
            self.out.push(',');
        }
        self.first = false;
        self.out.push('"');
        self.out.push_str(name);
        self.out.push_str("\":");
        self.out
    }

    fn number(&mut self, name: &str, value: impl fmt::Display) {
        let _ = write!(self.key(name), "{value}");
    }

    fn optional(&mut self, name: &str, value: Option<u8>) {
        match value {
            Some(value) => self.number(name, value),
            None => self.key(name).push_str("null"),
        }
    }

    /// `JsonIgnoreCondition.WhenWritingNull`.
    fn unless_null(&mut self, name: &str, value: Option<u8>) {
        if let Some(value) = value {
            self.number(name, value);
        }
    }

    fn boolean(&mut self, name: &str, value: bool) {
        self.key(name)
            .push_str(if value { "true" } else { "false" });
    }

    fn string(&mut self, name: &str, value: &str) {
        string(self.key(name), value);
    }

    fn guid(&mut self, name: &str, value: Guid) {
        guid(self.key(name), value);
    }

    fn with(&mut self, name: &str, write: impl FnOnce(&mut String)) {
        write(self.key(name));
    }

    fn close(self) {
        self.out.push('}');
    }
}

/// `JavaScriptEncoder.Default`: printable ASCII passes except the HTML and
/// JavaScript sensitive characters; the short escapes stay short and
/// everything else, non-ASCII included, becomes uppercase `\uXXXX` per
/// UTF-16 unit.
fn string(out: &mut String, text: &str) {
    out.push('"');
    for unit in text.encode_utf16() {
        match unit {
            0x08 => out.push_str("\\b"),
            0x09 => out.push_str("\\t"),
            0x0A => out.push_str("\\n"),
            0x0C => out.push_str("\\f"),
            0x0D => out.push_str("\\r"),
            0x5C => out.push_str("\\\\"),
            0x20..=0x7E if !matches!(unit, 0x22 | 0x26 | 0x27 | 0x2B | 0x3C | 0x3E | 0x60) => {
                out.push(char::from(unit as u8));
            }
            _ => {
                let _ = write!(out, "\\u{unit:04X}");
            }
        }
    }
    out.push('"');
}

fn guid(out: &mut String, value: Guid) {
    out.push('"');
    out.push_str(&value.hyphenated());
    out.push('"');
}

fn owner(out: &mut String, value: &Owner) {
    let mut o = Object::new(out);
    o.guid("OperationId", value.operation_id);
    o.string("DeviceIdentity", &value.device_identity);
    o.string("FirmwareEvidence", &value.firmware_evidence);
    o.guid("ControllerSession", value.controller_session);
    o.close();
}

fn identity(out: &mut String, value: &Identity) {
    let mut o = Object::new(out);
    o.with("Owner", |out| owner(out, &value.owner));
    o.number("CapturedProfile", value.captured_profile);
    o.optional("RequestedDuty1", value.requested_duty1);
    o.optional("RequestedDuty2", value.requested_duty2);
    o.string("DeviceEvidenceSha256", &value.device_evidence_sha256);
    o.string("FirmwareEvidenceSha256", &value.firmware_evidence_sha256);
    o.guid("ConsentId", value.consent_id);
    o.string("ConsentSha256", &value.consent_sha256);
    o.string("BootIdentity", &value.boot_identity);
    o.unless_null("RequestedDuty3", value.requested_duty3);
    o.close();
}

fn controls(out: &mut String, value: &Controls) {
    let mut o = Object::new(out);
    o.number("Selector", value.selector);
    o.number("Manual", value.manual);
    o.number("Override", value.override_flags);
    o.number("Staged1", value.staged1);
    o.number("Staged2", value.staged2);
    o.number("Cycle", value.cycle);
    o.number("PolicyCommand", value.policy_command);
    o.unless_null("Staged3", value.staged3);
    o.close();
}

fn snapshot(out: &mut String, value: &Snapshot) {
    let mut o = Object::new(out);
    o.with("Controls", |out| controls(out, &value.controls));
    o.number("Actual1", value.actual1);
    o.number("Actual2", value.actual2);
    o.number("Tach1", value.tach1);
    o.number("Tach2", value.tach2);
    o.number("PolicyStatus", value.policy_status);
    o.number("ActiveState", value.active_state);
    o.unless_null("Actual3", value.actual3);
    o.unless_null("Tach3", value.tach3);
    o.close();
}

fn observation(out: &mut String, value: &Observation) {
    let mut o = Object::new(out);
    o.with("Owner", |out| owner(out, &value.owner));
    o.number("Sequence", value.sequence);
    o.number("StartedTimestamp", value.started_timestamp);
    o.number("CompletedTimestamp", value.completed_timestamp);
    o.with("Snapshot", |out| snapshot(out, &value.snapshot));
    o.close();
}

fn mutation(out: &mut String, value: &Mutation) {
    let mut o = Object::new(out);
    o.number("Register", value.register.0);
    o.number("Value", value.value);
    o.with("Expected", |out| controls(out, &value.expected));
    o.close();
}

fn checkpoint(out: &mut String, value: &Checkpoint) {
    let mut o = Object::new(out);
    o.with("Owner", |out| owner(out, &value.owner));
    o.number("Generation", value.generation);
    o.number("Profile", value.profile);
    o.with("Baseline", |out| controls(out, &value.baseline));
    o.with("Expected", |out| controls(out, &value.expected));
    o.number("Owned", value.owned);
    o.with("Observation", |out| observation(out, &value.observation));
    o.close();
}

fn transfer(out: &mut String, id: Guid, register: Register, write_value: Option<u8>) {
    let mut o = Object::new(out);
    o.guid("Id", id);
    o.number("Register", register.0);
    o.optional("WriteValue", write_value);
    o.close();
}

fn port_result(out: &mut String, value: &PortResult) {
    let mut o = Object::new(out);
    o.boolean("Succeeded", value.succeeded);
    o.number("BytesReturned", value.bytes_returned);
    o.number("Value", value.value);
    o.number("NativeError", value.native_error);
    o.number("Effect", value.effect);
    o.close();
}

fn port_observation(out: &mut String, value: &PortObservation) {
    let mut o = Object::new(out);
    o.guid("RequestId", value.request_id);
    o.string("Phase", &value.phase);
    o.number("Operation", value.operation);
    o.optional("Argument", value.argument);
    o.with("Result", |out| match &value.result {
        Some(result) => port_result(out, result),
        None => out.push_str("null"),
    });
    o.with("ExceptionType", |out| match &value.exception_type {
        Some(text) => string(out, text),
        None => out.push_str("null"),
    });
    o.close();
}

fn mailbox_result(out: &mut String, value: &MailboxResult) {
    let mut o = Object::new(out);
    o.number("Failure", value.failure);
    o.optional("Value", value.value);
    o.number(
        "CommandsPossiblySubmitted",
        value.commands_possibly_submitted,
    );
    o.number("CommandsCompleted", value.commands_completed);
    o.boolean("WriteHandlerCompleted", value.write_handler_completed);
    o.with("Operations", |out| {
        out.push('[');
        for (index, item) in value.operations.iter().enumerate() {
            if index != 0 {
                out.push(',');
            }
            port_observation(out, item);
        }
        out.push(']');
    });
    o.close();
}

fn plan_into(out: &mut String, value: &Plan) {
    let mut o = Object::new(out);
    o.guid("PlanId", value.plan_id);
    o.with("Baseline", |out| observation(out, &value.baseline));
    o.number("RequestedDuty1", value.requested_duty1);
    o.number("RequestedDuty2", value.requested_duty2);
    o.number("PreparedTimestamp", value.prepared_timestamp);
    // JsonIgnoreCondition.WhenWritingDefault keeps older plans' digests.
    if value.allow_bounded_pwm_drift {
        o.boolean("AllowBoundedPwmDrift", true);
    }
    if value.target_policy != 0 {
        o.number("TargetPolicy", value.target_policy);
    }
    o.close();
}

/// A plan's own JSON, which its approval digest covers.
pub(super) fn plan(value: &Plan) -> String {
    let mut out = String::new();
    plan_into(&mut out, value);
    out
}

fn approval(out: &mut String, value: &Approval) {
    let mut o = Object::new(out);
    o.guid("PlanId", value.plan_id);
    o.string("PlanSha256", &value.plan_sha256);
    o.guid("ConsentId", value.consent_id);
    o.string("ConsentSha256", &value.consent_sha256);
    o.close();
}

fn data(out: &mut String, entry: &Entry) {
    match entry {
        Entry::Binding(value) => identity(out, value),
        Entry::PreparationClaim(value) => owner(out, value),
        Entry::EntryClaim {
            owner: who,
            profile,
        } => {
            let mut o = Object::new(out);
            o.with("Owner", |out| owner(out, who));
            o.number("Profile", profile);
            o.close();
        }
        Entry::ExitClaim(value) | Entry::Checkpoint(value) => checkpoint(out, value),
        Entry::Observation(value) => observation(out, value),
        Entry::Intent {
            owner: who,
            mutation: change,
            observation: seen,
        } => {
            let mut o = Object::new(out);
            o.with("Owner", |out| owner(out, who));
            o.with("Mutation", |out| mutation(out, change));
            o.with("Observation", |out| observation(out, seen));
            o.close();
        }
        Entry::TransferBegin(value) => transfer(out, value.id, value.register, value.write_value),
        Entry::RequestPrepared(value) => transfer(out, value.id, value.register, value.write_value),
        Entry::Publication(id) => guid(out, *id),
        Entry::TransferResult(value) | Entry::TransferNotSubmitted(value) => {
            mailbox_result(out, value);
        }
        Entry::IntentNotSubmitted {
            owner: who,
            mutation: change,
            reason,
        } => {
            let mut o = Object::new(out);
            o.with("Owner", |out| owner(out, who));
            o.with("Mutation", |out| mutation(out, change));
            o.number("Reason", reason);
            o.close();
        }
        Entry::Fence { owner: who, reason } => {
            let mut o = Object::new(out);
            o.with("Owner", |out| owner(out, who));
            o.number("Reason", reason);
            o.close();
        }
        Entry::Complete {
            owner: who,
            generation,
            observation_sequence,
        } => {
            let mut o = Object::new(out);
            o.with("Owner", |out| owner(out, who));
            o.number("Generation", generation);
            o.number("ObservationSequence", observation_sequence);
            o.close();
        }
        Entry::ApprovedPlan {
            plan: value,
            approval: approved,
        } => {
            let mut o = Object::new(out);
            o.with("Plan", |out| plan_into(out, value));
            o.with("Approval", |out| approval(out, approved));
            o.close();
        }
        Entry::StopClaim {
            checkpoint: claim,
            observation: seen,
        } => {
            let mut o = Object::new(out);
            o.with("Checkpoint", |out| checkpoint(out, claim));
            o.with("Observation", |out| observation(out, seen));
            o.close();
        }
    }
}

/// One record's body: `{"Sequence":n,"Kind":k,"Data":...}`.
pub fn encode(sequence: i64, entry: &Entry) -> String {
    let mut out = String::new();
    let mut o = Object::new(&mut out);
    o.number("Sequence", sequence);
    o.number("Kind", entry.kind());
    o.with("Data", |out| data(out, entry));
    o.close();
    out
}

// ---------------------------------------------------------------- reading

/// A required constructor member that may be `null`.
fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(deserializer)
}

fn guid_member<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Guid, D::Error> {
    let text = String::deserialize(deserializer)?;
    Guid::parse(&text).ok_or_else(|| de::Error::custom("guid"))
}

/// The record's members with its payload skipped: enough to choose the
/// payload's type. Its duplicate and unknown members are refused here.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    #[serde(rename = "Sequence")]
    sequence: i64,
    #[serde(rename = "Kind")]
    kind: i32,
    #[serde(rename = "Data")]
    _data: IgnoredAny,
}

/// The record again with its payload typed by kind, read from the same
/// bytes so the payload's own members are as strict as the record's.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Typed<T> {
    #[serde(rename = "Sequence")]
    _sequence: i64,
    #[serde(rename = "Kind")]
    _kind: i32,
    #[serde(rename = "Data")]
    data: T,
}

/// A bare GUID payload (`Publication`).
#[derive(serde::Deserialize)]
struct GuidText(#[serde(deserialize_with = "guid_member")] Guid);

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireOwner {
    #[serde(deserialize_with = "guid_member")]
    operation_id: Guid,
    device_identity: String,
    firmware_evidence: String,
    #[serde(deserialize_with = "guid_member")]
    controller_session: Guid,
}

impl From<WireOwner> for Owner {
    fn from(w: WireOwner) -> Self {
        Self {
            operation_id: w.operation_id,
            device_identity: w.device_identity,
            firmware_evidence: w.firmware_evidence,
            controller_session: w.controller_session,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireIdentity {
    owner: WireOwner,
    captured_profile: i32,
    #[serde(deserialize_with = "nullable")]
    requested_duty1: Option<u8>,
    #[serde(deserialize_with = "nullable")]
    requested_duty2: Option<u8>,
    device_evidence_sha256: String,
    firmware_evidence_sha256: String,
    #[serde(deserialize_with = "guid_member")]
    consent_id: Guid,
    consent_sha256: String,
    boot_identity: String,
    #[serde(default)]
    requested_duty3: Option<u8>,
}

impl From<WireIdentity> for Identity {
    fn from(w: WireIdentity) -> Self {
        Self {
            owner: w.owner.into(),
            captured_profile: w.captured_profile,
            requested_duty1: w.requested_duty1,
            requested_duty2: w.requested_duty2,
            device_evidence_sha256: w.device_evidence_sha256,
            firmware_evidence_sha256: w.firmware_evidence_sha256,
            consent_id: w.consent_id,
            consent_sha256: w.consent_sha256,
            boot_identity: w.boot_identity,
            requested_duty3: w.requested_duty3,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireControls {
    selector: u8,
    manual: u8,
    #[serde(rename = "Override")]
    override_flags: u8,
    staged1: u8,
    staged2: u8,
    cycle: u8,
    policy_command: u8,
    #[serde(default)]
    staged3: Option<u8>,
}

impl From<WireControls> for Controls {
    fn from(w: WireControls) -> Self {
        Self {
            selector: w.selector,
            manual: w.manual,
            override_flags: w.override_flags,
            staged1: w.staged1,
            staged2: w.staged2,
            cycle: w.cycle,
            policy_command: w.policy_command,
            staged3: w.staged3,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireSnapshot {
    controls: WireControls,
    actual1: u8,
    actual2: u8,
    tach1: u8,
    tach2: u8,
    policy_status: u8,
    active_state: u8,
    #[serde(default)]
    actual3: Option<u8>,
    #[serde(default)]
    tach3: Option<u8>,
}

impl From<WireSnapshot> for Snapshot {
    fn from(w: WireSnapshot) -> Self {
        Self {
            controls: w.controls.into(),
            actual1: w.actual1,
            actual2: w.actual2,
            tach1: w.tach1,
            tach2: w.tach2,
            policy_status: w.policy_status,
            active_state: w.active_state,
            actual3: w.actual3,
            tach3: w.tach3,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireObservation {
    owner: WireOwner,
    sequence: i64,
    started_timestamp: i64,
    completed_timestamp: i64,
    snapshot: WireSnapshot,
}

impl From<WireObservation> for Observation {
    fn from(w: WireObservation) -> Self {
        Self {
            owner: w.owner.into(),
            sequence: w.sequence,
            started_timestamp: w.started_timestamp,
            completed_timestamp: w.completed_timestamp,
            snapshot: w.snapshot.into(),
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireMutation {
    register: u8,
    value: u8,
    expected: WireControls,
}

impl From<WireMutation> for Mutation {
    fn from(w: WireMutation) -> Self {
        Self {
            register: Register(w.register),
            value: w.value,
            expected: w.expected.into(),
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireCheckpoint {
    owner: WireOwner,
    generation: i64,
    profile: i32,
    baseline: WireControls,
    expected: WireControls,
    owned: i32,
    observation: WireObservation,
}

impl From<WireCheckpoint> for Checkpoint {
    fn from(w: WireCheckpoint) -> Self {
        Self {
            owner: w.owner.into(),
            generation: w.generation,
            profile: w.profile,
            baseline: w.baseline.into(),
            expected: w.expected.into(),
            owned: w.owned,
            observation: w.observation.into(),
        }
    }
}

/// A member the managed type declares but never reads: a computed
/// read-only property under `IgnoreReadOnlyProperties`, or a `[JsonIgnore]`
/// one. STJ maps its name, so the member is not unknown, and skips its value
/// without binding it. A repeated member, a repeated name or too deep a
/// nesting inside the value is still refused, by [`check_structure`].
/// Encoding never writes one.
type Skipped = Option<IgnoredAny>;

/// `So6120JournalTransfer`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireTransfer {
    #[serde(deserialize_with = "guid_member")]
    id: Guid,
    register: u8,
    #[serde(deserialize_with = "nullable")]
    write_value: Option<u8>,
}

/// `So6120MailboxRequest`: the transfer's members plus its computed
/// `Bank`, `Count` and `Command`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireRequest {
    #[serde(deserialize_with = "guid_member")]
    id: Guid,
    register: u8,
    #[serde(deserialize_with = "nullable")]
    write_value: Option<u8>,
    #[serde(default, rename = "Bank")]
    _bank: Skipped,
    #[serde(default, rename = "Count")]
    _count: Skipped,
    #[serde(default, rename = "Command")]
    _command: Skipped,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WirePortResult {
    succeeded: bool,
    bytes_returned: u32,
    value: u8,
    native_error: i32,
    effect: i32,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WirePortObservation {
    #[serde(deserialize_with = "guid_member")]
    request_id: Guid,
    phase: String,
    operation: i32,
    #[serde(deserialize_with = "nullable")]
    argument: Option<u8>,
    #[serde(deserialize_with = "nullable")]
    result: Option<WirePortResult>,
    #[serde(deserialize_with = "nullable")]
    exception_type: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireMailboxResult {
    failure: i32,
    #[serde(deserialize_with = "nullable")]
    value: Option<u8>,
    commands_possibly_submitted: i32,
    commands_completed: i32,
    write_handler_completed: bool,
    operations: Vec<WirePortObservation>,
    #[serde(default, rename = "Success")]
    _success: Skipped,
    #[serde(default, rename = "WriteConfirmed")]
    _write_confirmed: Skipped,
    #[serde(default, rename = "RequiresReadOnlyReconciliation")]
    _requires_read_only_reconciliation: Skipped,
}

impl From<WireMailboxResult> for MailboxResult {
    fn from(w: WireMailboxResult) -> Self {
        Self {
            failure: w.failure,
            value: w.value,
            commands_possibly_submitted: w.commands_possibly_submitted,
            commands_completed: w.commands_completed,
            write_handler_completed: w.write_handler_completed,
            operations: w
                .operations
                .into_iter()
                .map(|o| PortObservation {
                    request_id: o.request_id,
                    phase: o.phase,
                    operation: o.operation,
                    argument: o.argument,
                    result: o.result.map(|r| PortResult {
                        succeeded: r.succeeded,
                        bytes_returned: r.bytes_returned,
                        value: r.value,
                        native_error: r.native_error,
                        effect: r.effect,
                    }),
                    exception_type: o.exception_type,
                })
                .collect(),
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WirePlan {
    #[serde(deserialize_with = "guid_member")]
    plan_id: Guid,
    baseline: WireObservation,
    requested_duty1: u8,
    requested_duty2: u8,
    prepared_timestamp: i64,
    #[serde(default)]
    allow_bounded_pwm_drift: bool,
    #[serde(default)]
    target_policy: i32,
    #[serde(default, rename = "PlanSha256")]
    _plan_sha256: Skipped,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireApproval {
    #[serde(deserialize_with = "guid_member")]
    plan_id: Guid,
    plan_sha256: String,
    #[serde(deserialize_with = "guid_member")]
    consent_id: Guid,
    consent_sha256: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireClaim {
    owner: WireOwner,
    profile: i32,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireIntent {
    owner: WireOwner,
    mutation: WireMutation,
    observation: WireObservation,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireResolution {
    owner: WireOwner,
    mutation: WireMutation,
    reason: i32,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireFence {
    owner: WireOwner,
    reason: i32,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireCompletion {
    owner: WireOwner,
    generation: i64,
    observation_sequence: i64,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireApprovedPlan {
    plan: WirePlan,
    approval: WireApproval,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct WireStopClaim {
    checkpoint: WireCheckpoint,
    observation: WireObservation,
}

/// Refused bytes: malformed JSON, a wrong shape or an unknown kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Malformed;

fn payload<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Malformed> {
    serde_json::from_slice::<Typed<T>>(body)
        .map(|typed| typed.data)
        .map_err(|_| Malformed)
}

/// Managed `MaxDepth`: the record object itself is depth 1.
const MAXIMUM_DEPTH: usize = 32;

/// What STJ refuses while it reads a record, wherever it is, even inside a
/// value it then skips: a container nested deeper than [`MAXIMUM_DEPTH`],
/// or an object that repeats a name after unescaping. Serde checks neither
/// inside a [`Skipped`] value, so this scans the bytes once. It runs only
/// after serde parsed them, so it needs no JSON validation of its own.
fn check_structure(body: &[u8]) -> Result<(), Malformed> {
    // One entry per open container: an object's names so far, or `None`
    // for an array.
    let mut open: Vec<Option<BTreeSet<Cow<'_, str>>>> = Vec::new();
    let mut expect_name = false;
    let mut index = 0;
    while let Some(&byte) = body.get(index) {
        match byte {
            b'"' => {
                let end = string_end(body, index)?;
                if expect_name {
                    let name = object_name(body.get(index..end).ok_or(Malformed)?)?;
                    let names = open.last_mut().and_then(Option::as_mut).ok_or(Malformed)?;
                    if !names.insert(name) {
                        return Err(Malformed);
                    }
                    expect_name = false;
                }
                index = end;
                continue;
            }
            b'{' | b'[' => {
                if open.len() == MAXIMUM_DEPTH {
                    return Err(Malformed);
                }
                expect_name = byte == b'{';
                open.push(expect_name.then(BTreeSet::new));
            }
            b'}' | b']' => {
                open.pop();
            }
            b',' => expect_name = matches!(open.last(), Some(Some(_))),
            _ => {}
        }
        index += 1;
    }
    Ok(())
}

/// The index just past the string that opens at `start`.
fn string_end(body: &[u8], start: usize) -> Result<usize, Malformed> {
    let mut index = start + 1;
    loop {
        match body.get(index) {
            Some(b'"') => return Ok(index + 1),
            Some(b'\\') => index += 2,
            Some(_) => index += 1,
            None => return Err(Malformed),
        }
    }
}

/// An object name as STJ compares it: unescaped. A name with an escape that
/// does not decode, such as a lone surrogate, is refused, as STJ does.
fn object_name(quoted: &[u8]) -> Result<Cow<'_, str>, Malformed> {
    if !quoted.contains(&b'\\') {
        let text = quoted
            .get(1..quoted.len().saturating_sub(1))
            .ok_or(Malformed)?;
        return std::str::from_utf8(text)
            .map(Cow::Borrowed)
            .map_err(|_| Malformed);
    }
    serde_json::from_slice::<String>(quoted)
        .map(Cow::Owned)
        .map_err(|_| Malformed)
}

/// Managed `Decode` and `Payload<T>`: one record body's sequence and entry.
pub fn decode(body: &[u8]) -> Result<(i64, Entry), Malformed> {
    let record: Head = serde_json::from_slice(body).map_err(|_| Malformed)?;
    check_structure(body)?;
    let data = body;
    let entry = match record.kind {
        0 => Entry::Binding(payload::<WireIdentity>(data)?.into()),
        1 => {
            let claim: WireClaim = payload(data)?;
            Entry::EntryClaim {
                owner: claim.owner.into(),
                profile: claim.profile,
            }
        }
        2 => Entry::ExitClaim(payload::<WireCheckpoint>(data)?.into()),
        3 => Entry::Observation(payload::<WireObservation>(data)?.into()),
        4 => {
            let intent: WireIntent = payload(data)?;
            Entry::Intent {
                owner: intent.owner.into(),
                mutation: intent.mutation.into(),
                observation: intent.observation.into(),
            }
        }
        5 => {
            let w: WireTransfer = payload(data)?;
            Entry::TransferBegin(Transfer {
                id: w.id,
                register: Register(w.register),
                write_value: w.write_value,
            })
        }
        6 => {
            let w: WireRequest = payload(data)?;
            Entry::RequestPrepared(MailboxRequest {
                id: w.id,
                register: Register(w.register),
                write_value: w.write_value,
            })
        }
        7 => Entry::Publication(payload::<GuidText>(data)?.0),
        8 => Entry::TransferResult(payload::<WireMailboxResult>(data)?.into()),
        9 => Entry::TransferNotSubmitted(payload::<WireMailboxResult>(data)?.into()),
        10 => {
            let w: WireResolution = payload(data)?;
            Entry::IntentNotSubmitted {
                owner: w.owner.into(),
                mutation: w.mutation.into(),
                reason: w.reason,
            }
        }
        11 => Entry::Checkpoint(payload::<WireCheckpoint>(data)?.into()),
        12 => {
            let w: WireFence = payload(data)?;
            Entry::Fence {
                owner: w.owner.into(),
                reason: w.reason,
            }
        }
        13 => {
            let w: WireCompletion = payload(data)?;
            Entry::Complete {
                owner: w.owner.into(),
                generation: w.generation,
                observation_sequence: w.observation_sequence,
            }
        }
        14 => Entry::PreparationClaim(payload::<WireOwner>(data)?.into()),
        15 => {
            let w: WireApprovedPlan = payload(data)?;
            Entry::ApprovedPlan {
                plan: Plan {
                    plan_id: w.plan.plan_id,
                    baseline: w.plan.baseline.into(),
                    requested_duty1: w.plan.requested_duty1,
                    requested_duty2: w.plan.requested_duty2,
                    prepared_timestamp: w.plan.prepared_timestamp,
                    allow_bounded_pwm_drift: w.plan.allow_bounded_pwm_drift,
                    target_policy: w.plan.target_policy,
                },
                approval: Approval {
                    plan_id: w.approval.plan_id,
                    plan_sha256: w.approval.plan_sha256,
                    consent_id: w.approval.consent_id,
                    consent_sha256: w.approval.consent_sha256,
                },
            }
        }
        16 => {
            let w: WireStopClaim = payload(data)?;
            Entry::StopClaim {
                checkpoint: w.checkpoint.into(),
                observation: w.observation.into(),
            }
        }
        _ => return Err(Malformed),
    };
    Ok((record.sequence, entry))
}
