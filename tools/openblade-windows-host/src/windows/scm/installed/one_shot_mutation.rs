//! Managed `ApplyOneShotLaptopControlAsync` on exact RZ09-0581
//! (ServiceControlRuntime.cs 5690-5727 and 10981-11095) with managed
//! `LaptopControlExecutor` (LaptopControlExecutor.cs) and its pending store
//! (LaptopControlPendingStore.cs), under the operation gate.
//!
//! The order is managed's:
//!
//! | Managed | Native reply |
//! |---|---|
//! | codec `IsWellFormed` | decode error (`StatusRequest::validate`) |
//! | operation gate | `Runtime::gate` |
//! | `RequiresReconciliation` | Blocked, after a read-only reconciliation (see below), with the pending message the record then holds, or `UNAVAILABLE` once it holds none |
//! | `RequiresReconciliation`: a job whose worker is not confirmed stopped | Blocked, the pending message (`ReadSource::laptop_control_pause`) |
//! | `DeviceVerified`, `Capabilities` | Blocked, `UNAVAILABLE` |
//! | `WritesBlocked`: an unsettled journal row or fan write | Blocked, `UNAVAILABLE` |
//! | `HasFreshDirectControlPowerContext` | Blocked, `UNAVAILABLE`: a fresh write capture and its admission |
//! | executor: identity binding | Blocked, `IDENTITY_MISMATCH`, unless the record holds only write-only entries, which are dropped |
//! | executor: first `writeAllowed` | Blocked, `AUTHORITY_CHANGED`: the Reader's authorization or the job's first checkpoint; `UNAVAILABLE` when the Reader fails otherwise before the job |
//! | executor: pending save returns false | Blocked, the pending message: the job's claim found the record changed |
//! | executor: pending save fails | Blocked, why the record could not be saved |
//! | executor: second `writeAllowed` | Blocked, `AUTHORITY_CHANGED`: the checkpoint before the setter |
//! | setter `KnownNotApplied` | Blocked, `NOT_APPLIED`: a correlated FAILED or NOT_SUPPORTED reply |
//! | setter indeterminate | Failed, `UNCONFIRMED` and its reason; the entry stays pending, or advisory for the indicator (`MICROPHONE_UNCONFIRMED`) |
//! | readback unknown | Failed, the pending message; the entry stays pending |
//! | readback differs | Failed, `MISMATCH`; a tombstone is kept |
//! | readback matches, or the write-only indicator acknowledged | Applied, managed `CreateOneShotLaptopControlResult` |
//!
//! The write-only microphone indicator has no getter, so no readback can
//! resolve an uncertain submission of it. As managed's, its intent is saved
//! as an advisory entry (`ReconciliationRequired` false), and an entry
//! earlier releases saved as blocking for it is read the same way
//! (`Entry::blocks_writes`): it stays visible but pauses no write, is never
//! read back, and the next indicator request supersedes it. Its setter is
//! idempotent, and every job takes fresh exact-device admission before each
//! exchange (`OneShotPermit`).
//!
//! A client that disconnects does not cancel its request, as it cancels no
//! mutation request (`readiness::serve_mutation`): the request saves its
//! completion itself, so an acknowledged indicator leaves no entry. A job
//! whose worker is not confirmed stopped at its deadline may still save its
//! claim and send its setter: the reply is Failed with the pending message,
//! and every write pauses until the worker retires and the record is read
//! again. A request dropped past its deadline while its job runs leaves its
//! job (`State::orphan`) to be read once its worker retires, saving what its
//! reply would have: a claim that never reached the setter restores the
//! prior record, and an acknowledged indicator or a value the job read back
//! saves the completion. A drop cancels the job, so a setter still in
//! flight stays unconfirmed: a readable control is then read back, and the
//! indicator keeps its advisory entry. A Stop aborts a running request with
//! the Service and nothing reads its job, so its entry stays for the next
//! start: the first origin tick reads a readable control back, and an
//! indicator's advisory entry pauses nothing.
//!
//! With the profile triggers, a reconciliation's laptop-control step
//! (`step`) runs the same operation for a saved value (managed
//! `explicitRequest: false`). It never asks again for a setting the record
//! keeps as unconfirmed (`NOT_REAPPLIED`); only the user's own request does.
//!
//! While the record requires reconciliation, every native counterpart of a
//! managed `RequiresReconciliation` or `WritesBlocked` site refuses or
//! waits, through one predicate (`ReadSource::laptop_control_pause`), each
//! citing its managed line: thermal, HyperBoost, fan and battery requests and
//! the profile triggers (`write_pause`), keyboard lighting requests,
//! brightness steps and refresh-rate changes, display-brightness presses,
//! the lighting keepalive and stream frames, the keyboard Driver-mode
//! owner's maintenance and its release at shutdown and low power, the owned
//! HyperBoost exit at Stop, a suspend and a display-off, and the
//! temporary-charge cancel on Battery. Work a pause parks is retried once it
//! clears, which moves no write epoch: a report's debt stays owed for the
//! next report, a lifecycle cause is re-armed (`Pending::paused`) and the
//! temporary-charge cancel is not needed while paused
//! (`temporary_event_needed`). Read-only reconciliations, the lighting
//! doubt's resolution among them, are not paused. Managed's reactive-key
//! pulse and lighting recovery writes have no native counterpart.
//!
//! An observation reconciles the record read-only before its own read, as
//! managed's does (ServiceControlRuntime.cs 11277-11290, 17919-17922 and
//! 16207-16233): only the three admitted getters, under the active-user,
//! exact-device, power, session and custody admission a one-shot request's
//! reconciliation takes, and never while a one-shot job's worker is not
//! confirmed stopped (`Runtime::reconcile_observed`). Such an observation
//! ends with managed's recovery message, or the record's pending message
//! while it stays unresolved (17938-17942). Managed also reconciles at
//! startup and after device arrival and removal with no client asking
//! (ServiceStartupCoordinator.cs 85, ServiceLifecycleRefreshLoop.cs 170 and
//! 185): the origin tick reconciles a paused record for the console user
//! at its first tick and after a lifecycle notice moves the write epoch, at
//! most every `TICK_PACE` (`Runtime::reconcile_paused`). A readable control
//! left pending therefore pauses control writers only until it is read
//! back, also after a restart and with the tray closed.
//!
//! A known non-submission restores the prior record (managed
//! `RememberNonSubmissionAsync`), bound to the exact intent bytes; if the
//! restore fails, a later request retries it before anything else, storage
//! only, as managed's `ReconcileAsync` does first. A blocking intent pauses
//! writes until then. An advisory one pauses nothing and so owes no
//! recovery: ordinary observation and the origin tick retry its restore
//! instead, storage only (managed `RetryAdvisoryCleanupAsync`,
//! `Runtime::retry_advisory_cleanup`).
//!
//! Declared differences:
//!
//! - The caller must control the active interactive session, as every
//!   native mutation requires (`ACTIVE_USER`).
//! - The record is the owner custody's `laptop-control-pending.json`
//!   (`laptop_pending_store`), not managed's `ProgramData\OpenBlade` file. Its
//!   document is managed's with one more member: each entry names the owner
//!   run that made the request, so that what a handback gave to managed is
//!   never given again after a later native version was installed. Packaging
//!   refuses the feature (`native_package`).
//! - A one-shot request also reconciles the record read-only before its
//!   refusal, as the lighting doubt latch does; managed's request replies
//!   the pending message without reading.
//! - The owned-Stop fan handback runs while the record is pending. Managed
//!   pauses it: it reaches `ApplyScopedIntentAsync` (ServiceControlRuntime.cs
//!   13997-14001 and 14029), which refuses at 15176-15179. Native reaches
//!   that firmware handoff directly, as the repository's transition rules
//!   require: its writes restore firmware Automatic through their own
//!   journal, exact-device and competing-controller admission, touch none of
//!   the three one-shot controls, and strand nothing for the next start to
//!   recover.
//! - A setter reply with another non-success status, which managed's
//!   session may map to `KnownNotApplied`, is unconfirmed here.
//! - The recovery message omits managed's note that a new power profile is
//!   waiting to apply (ServiceControlRuntime.cs 17943-17946); with profile
//!   triggers, the lifecycle tick applies a power change the pause parked
//!   once it clears (`Pending::paused`).
//!
//! The three getters are also read by the ordinary observation
//! (`mailbox_read::control_readings`), which publishes their values and
//! settles no record.
//!
//! A paused write is refused before its intent is stored, in managed's
//! order: `ApplyScopedIntentAsync` refuses at ServiceControlRuntime.cs 15176
//! before it commits the request's intent (`CommitScopedIntentAsync`,
//! 15372), so a refused request stores nothing there either.
use super::{
    Caller, Fresh, Logon, MailboxSource, Outcome, Runtime, is_fatal_admission, remember_failure,
    verify_retained_failure,
};
use crate::{
    discovery::performance::{
        ObservedPerformance, OneShotJob, OneShotStep, ReadAdmission,
        mutation::{Permit, Settlement},
    },
    native_owner_record::hex,
    service_status::Snapshot,
};
use openblade_domain::thermal_mutation::{Destination, Progress};
use openblade_protocol::laptop_control::{FunctionKeyMode, Readable, Setting};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    io,
    sync::{Arc, Mutex, atomic::AtomicBool},
};
use tokio::time::Instant;

/// The laptop-control step of an automatic reconciliation (`triggers`).
#[cfg(feature = "service-profile-triggers-v1")]
#[path = "controls_step.rs"]
pub(super) mod step;

const APPLIED: u8 = 1;
const BLOCKED: u8 = 2;
const FAILED: u8 = 3;

const ACTIVE_USER: &str = "The active interactive Windows user is required.";
const UNAVAILABLE: &str = "This laptop control is unavailable right now.";
const IDENTITY_MISMATCH: &str =
    "The laptop identity does not match the retained laptop-control recovery record.";
const AUTHORITY_CHANGED: &str = "Laptop-control write authority changed before submission.";
/// `ProductionBatteryPort.MapWriteFailure`'s `KnownNotApplied`, which there
/// says "battery write" also for a laptop control.
const NOT_APPLIED: &str = "The laptop control was not applied.";
const UNCONFIRMED: &str = "The laptop-control write is unconfirmed: ";
/// Managed `ExecuteAsync`'s reply to an uncertain write-only indicator
/// submission, which pauses nothing.
const MICROPHONE_UNCONFIRMED: &str = "The microphone mute indicator update is unconfirmed: ";
/// `MapWriteFailure`'s indeterminate reason, reworded as `NOT_APPLIED` is.
const INDETERMINATE: &str = "The laptop control may or may not have been applied.";
/// Managed `ExecuteSetterAsync`'s reason for a differing acknowledgement.
const MISACKNOWLEDGED: &str =
    "The acknowledged payload did not match the admitted command response.";
const MISMATCH: &str = "The laptop control did not match the requested setting.";
pub(in super::super) const PENDING: &str =
    "OpenBlade must read the pending laptop-control state before further control writes.";
/// Managed `ExecuteAsync`'s reply to an automatic request the record keeps as
/// unconfirmed.
const NOT_REAPPLIED: &str = "The previous laptop-control request was not confirmed and will not be reapplied automatically. Use the explicit laptop control to request it again.";
/// Managed `ReconcilePendingLaptopControlsAsync`'s published message.
const RECONCILED: &str = "Laptop-control state was read. An unconfirmed request will not be replayed automatically; use its explicit control to request it again.";
/// Managed's final message of a laptop-recovery observation that leaves
/// nothing pending (ServiceControlRuntime.cs 17942).
const RECOVERED: &str = "Laptop-control recovery was read and reconciled without writes. Unconfirmed intent will not be replayed automatically; use the explicit laptop control to request it again.";
const INVALID_SIZE: &str = "The laptop-control recovery record has an invalid size.";
const INVALID: &str = "The laptop-control recovery record is unsupported or invalid.";

/// Managed `LaptopControlRecoveryIdentity` for the one admitted device:
/// `$"{Model}|{VendorId:X4}:{ProductId:X4}"`.
const IDENTITY: &str = "RZ09-0581|1532:02E0";
/// Managed `LaptopControlPendingStore.Load`'s size bound.
const MAX_BYTES: usize = 8192;

/// Managed `ApplyOneShotLaptopControl` as `JsonSerializer`'s default
/// options write it: PascalCase, numeric enums, nulls written.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Requested {
    control: i32,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    function_key_mode: Option<i32>,
}

impl Requested {
    fn of(setting: Setting) -> Self {
        let value = crate::service_status::OneShotLaptopControl::of(setting);
        Self {
            control: value.control,
            enabled: value.enabled,
            function_key_mode: value.function_key_mode,
        }
    }
    fn setting(&self) -> Option<Setting> {
        crate::service_status::OneShotLaptopControl {
            control: self.control,
            enabled: self.enabled,
            function_key_mode: self.function_key_mode,
        }
        .setting()
    }
}

/// Managed `LaptopControlPendingEntry` and the run that made the request.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Entry {
    requested: Requested,
    #[serde(default)]
    reconciliation_required: bool,
    /// The Active owner nonce of that run. An answer or a restore keeps it.
    owner: String,
}

impl Entry {
    /// The intent saved before the setter. Managed saves a write-only
    /// control's as advisory: no readback can ever resolve it.
    fn write_ahead(setting: Setting, owner: String) -> Self {
        Self {
            requested: Requested::of(setting),
            reconciliation_required: setting.readable().is_some(),
            owner,
        }
    }
    /// The tombstone of a request whose reading differed.
    fn answered(self) -> Self {
        Self {
            reconciliation_required: false,
            ..self
        }
    }
    /// Managed `LaptopControlPendingEntry.IsWriteOnly`: no getter reads the
    /// control back. `parse` admits only well-formed requests.
    fn write_only(&self) -> bool {
        readable_of(self).is_none()
    }
    /// Managed `BlocksWrites`: a write-only entry never pauses writes,
    /// including the blocking form earlier releases saved for it.
    fn blocks_writes(&self) -> bool {
        self.reconciliation_required && !self.write_only()
    }
}

/// The version of a document whose entries name their owner. Managed's own
/// is 1. A later format takes a new version and a new
/// `laptop-control-record-v*` feature, by which Setup knows what a build reads.
const VERSION: i32 = 2;

/// Managed `LaptopControlPendingDocument`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Document {
    version: i32,
    machine: String,
    identity: String,
    entries: Vec<Entry>,
}

impl Document {
    fn new(entries: Vec<Entry>) -> Self {
        Self {
            version: VERSION,
            machine: machine(),
            identity: IDENTITY.into(),
            entries,
        }
    }
    fn bytes(&self) -> io::Result<Vec<u8>> {
        Ok(serde_json::to_vec(self)?)
    }
}

/// Managed `Environment.MachineName`: provenance only, never compared.
fn machine() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.trim().is_empty() && name.encode_utf16().count() <= 256)
        .unwrap_or_else(|| "OpenBlade".into())
}

/// Managed `LaptopControlPendingLoad`: the document and its exact bytes, or
/// why the record is paused.
#[derive(Clone, Debug, Default)]
struct Load {
    document: Option<Document>,
    bytes: Option<Vec<u8>>,
    failure: Option<String>,
}

impl Load {
    /// Managed `LaptopControlPendingStore.Load` over `read`. Fatal custody
    /// evidence is an error; every other failure pauses.
    fn from(read: io::Result<Option<Vec<u8>>>) -> io::Result<Self> {
        let bytes = match read {
            Ok(None) => return Ok(Self::default()),
            Ok(Some(bytes)) => bytes,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => return Ok(Self::paused(&error.to_string())),
        };
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return Ok(Self::paused(INVALID_SIZE));
        }
        match parse(&bytes) {
            Some(document) => Ok(Self {
                document: Some(document),
                bytes: Some(bytes),
                failure: None,
            }),
            None => Ok(Self::paused(INVALID)),
        }
    }
    fn paused(reason: &str) -> Self {
        Self {
            failure: Some(format!("Laptop-control recovery is paused: {reason}")),
            ..Self::default()
        }
    }
    /// Managed `RequiresReconciliation`.
    fn requires_reconciliation(&self) -> bool {
        self.failure.is_some()
            || self
                .document
                .as_ref()
                .is_some_and(|document| document.entries.iter().any(Entry::blocks_writes))
    }
    /// Managed `PendingMessage`.
    fn pending_message(&self) -> String {
        self.failure.clone().unwrap_or_else(|| PENDING.into())
    }
}

/// Managed `Load`'s validation, stricter in two ways: a duplicate member and
/// an absent `Control` pause instead of binding a default.
fn parse(bytes: &[u8]) -> Option<Document> {
    openblade_domain::thermal_history::validate_json_members(bytes).ok()?;
    let document: Document = serde_json::from_slice(bytes).ok()?;
    let bounded = |text: &str| !text.trim().is_empty() && text.encode_utf16().count() <= 256;
    let mut controls: Vec<i32> = document
        .entries
        .iter()
        .map(|e| e.requested.control)
        .collect();
    controls.sort_unstable();
    controls.dedup();
    (document.version == VERSION
        && bounded(&document.machine)
        && bounded(&document.identity)
        && document.entries.len() <= 4
        && document
            .entries
            .iter()
            .all(|e| e.requested.setting().is_some() && hex(&e.owner, 64))
        && controls.len() == document.entries.len())
    .then_some(document)
}

/// The owner of each entry of the record `bytes` hold, `None` when this
/// Service does not read them as one.
pub(in super::super) fn owners(bytes: &[u8]) -> Option<Vec<String>> {
    let entries = parse(bytes)?.entries;
    Some(entries.into_iter().map(|entry| entry.owner).collect())
}

/// Why the record `read` returned pauses control writes: managed
/// `PendingMessage` while `RequiresReconciliation` holds, for every writer
/// and the status projection (`ReadSource::laptop_control_pause`). A paused
/// record pauses, and so does fatal evidence.
pub(in super::super) fn pause(read: io::Result<Option<Vec<u8>>>) -> Option<String> {
    match Load::from(read) {
        Ok(load) => load
            .requires_reconciliation()
            .then(|| load.pending_message()),
        Err(error) => Load::paused(&error.to_string()).failure,
    }
}

/// Managed `knownNonSubmission`: the exact intent bytes this process saved
/// and the prior document they replaced, and whether the intent blocks
/// writes until its restore commits; an advisory one does not.
#[derive(Clone)]
struct Known {
    intent: Vec<u8>,
    prior: Vec<u8>,
    blocks_writes: bool,
}

/// The job of a request dropped while it ran, with what its reply would
/// have saved: its claim (`known`), and the entries its completion keeps.
struct Orphan {
    known: Known,
    permit: Arc<OneShotPermit>,
    claim: Entry,
    retained: Vec<Entry>,
}

/// The runtime's one-shot state.
#[derive(Default)]
pub(super) struct State {
    known: RefCell<Option<Known>>,
    /// A dropped request's job, whose step is read once its worker retires
    /// (`Runtime::settle_orphan`).
    orphan: RefCell<Option<Orphan>>,
    /// The origin tick's last reconciliation while the record paused
    /// (`Runtime::reconcile_paused`).
    ticked: std::cell::Cell<Option<Ticked>>,
    /// When the origin tick last retried an advisory restore that left it
    /// owed (`Runtime::retry_advisory_cleanup`).
    advisory_retried: std::cell::Cell<Option<Instant>>,
}

/// When the origin tick last reconciled a paused record, at which write
/// epoch, and whether a job still in flight left it to retry at its pace.
#[derive(Clone, Copy)]
struct Ticked {
    epoch: Option<u64>,
    at: Instant,
    retry: bool,
}

/// The least time between two of the origin tick's reconciliations of a
/// paused record: managed's periodic observation interval
/// (ServicePeriodicObservationLoop.cs 7). A burst of lifecycle notices, such
/// as battery-level ones, therefore takes one.
const TICK_PACE: std::time::Duration = std::time::Duration::from_secs(15);

/// What a reconciliation's deadline keeps after its getters' job for the
/// reader to retire it (`ReadSource::drain_mutation`), as the keyboard
/// release keeps its own (`driver_mode_owner`). Its caller bounds the whole
/// reconciliation by the same deadline, the origin tick and an observation
/// alike, so a job that ran to it would be cut inside its own drain and stay
/// in flight, pausing every writer until a later tick, though its thread
/// exits at once.
const RETIRE_SLACK: std::time::Duration = std::time::Duration::from_millis(100);

/// The request as `apply_one_shot` reads it.
pub(in super::super) struct OneShotRequest {
    pub(in super::super) caller: Caller,
    pub(in super::super) sid: String,
    pub(in super::super) setting: Setting,
    pub(in super::super) deadline: Instant,
    /// The latest published status, read after the gate.
    pub(in super::super) current: Box<dyn Fn() -> Snapshot>,
}

/// A laptop-recovery reconciliation that ran (`Runtime::reconcile_observed`,
/// `Runtime::reconcile_paused`).
pub(in super::super) struct Recovery {
    read: bool,
    in_flight: bool,
    settled: bool,
}

impl Recovery {
    /// Managed's message to publish with what the reconciliation read, if it
    /// read a control (`PublishLaptopControlReadback`).
    pub(in super::super) fn read_message(&self) -> Option<&'static str> {
        self.read.then_some(RECONCILED)
    }
    /// Whether it read a control or left nothing pending, so a status
    /// without an observation of its own has something new to publish.
    pub(in super::super) fn changed(&self) -> bool {
        self.read || self.settled
    }
}

/// The reply, and the message managed publishes with it, if any.
pub(in super::super) struct OneShotReply {
    pub(in super::super) outcome: Outcome,
    pub(in super::super) published: Option<String>,
}

impl OneShotReply {
    fn refused(message: &str) -> Self {
        Self {
            outcome: Outcome::blocked(message),
            published: None,
        }
    }
}

/// What the executor returned: managed `LaptopControlApplyOutcome`'s result
/// and readback.
struct Executed {
    outcome: Outcome,
    readback: Option<Setting>,
    /// Nothing was sent, for a cause that may clear by itself.
    #[cfg_attr(not(feature = "service-profile-triggers-v1"), allow(dead_code))]
    transient: bool,
}

impl Executed {
    fn blocked(message: impl Into<String>) -> Self {
        Self {
            outcome: Outcome::blocked(message),
            readback: None,
            transient: false,
        }
    }
    fn unsent(message: &str) -> Self {
        Self {
            transient: true,
            ..Self::blocked(message)
        }
    }
    fn failed(message: impl Into<String>, readback: Option<Setting>) -> Self {
        Self {
            outcome: Outcome {
                status: FAILED,
                message: message.into(),
            },
            readback,
            transient: false,
        }
    }
}

/// One job's permit: its request's fresh admission before every exchange.
/// It keeps no journal row.
struct OneShotPermit {
    fresh: Arc<dyn Fresh>,
    job: OneShotJob,
    fatal: Arc<Mutex<Option<&'static str>>>,
}

impl Permit for OneShotPermit {
    fn one_shot(&self) -> Option<&OneShotJob> {
        Some(&self.job)
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        self.fresh.authorize()
    }
    fn windows_on_battery(&self) -> Option<bool> {
        self.fresh.on_battery()
    }
    fn resolve(
        &self,
        _: i32,
        _: ObservedPerformance,
        _: &AtomicBool,
    ) -> io::Result<Option<Destination>> {
        Ok(None)
    }
    fn failed(&self, error: &io::Error) {
        remember_failure(&self.fatal, error)
    }
    fn retired(&self) -> io::Result<Settlement> {
        verify_retained_failure(&self.fatal)?;
        self.fresh.verify_health()?;
        Ok(Settlement::Complete)
    }
    fn record(&self, _: Progress) -> io::Result<()> {
        Err(io::Error::other(
            "A one-shot laptop-control write keeps no thermal journal row.",
        ))
    }
}

/// Managed `CreateOneShotLaptopControlResult`.
fn applied(setting: Setting) -> Outcome {
    let on_off =
        |label: &str, enabled: bool| format!("{label} is {}.", if enabled { "on" } else { "off" });
    let message = match setting {
        Setting::StartupAnimation(enabled) => on_off("Startup animation", enabled),
        Setting::GamingMode(enabled) => on_off("Gaming Mode", enabled),
        Setting::FunctionKeyPrimary(FunctionKeyMode::FunctionKeys) => {
            "Function key behavior is Function keys.".into()
        }
        Setting::FunctionKeyPrimary(FunctionKeyMode::MultimediaKeys) => {
            "Function key behavior is Media keys.".into()
        }
        Setting::MicrophoneMuteIndicator(_) => "Microphone mute indicator was applied. OpenBlade cannot read its current firmware value.".into(),
    };
    Outcome {
        status: APPLIED,
        message,
    }
}

/// Managed `LaptopControlReadback.Matches`, which no write-only control has.
fn readable_of(entry: &Entry) -> Option<Readable> {
    entry.requested.setting().and_then(Setting::readable)
}

/// Managed `ExecuteAsync`'s completion save after an acknowledged setter:
/// the claimed `intent` is replaced by the entries `retained` beside it,
/// with a tombstone when `readback` differs from `claim`, and no entry
/// when it matches or the write-only indicator was acknowledged. Returns
/// why the completion could not be saved; only fatal admission evidence is
/// an error. `claim` is the entry of `setting` in `intent`.
fn complete(
    custody: &Arc<dyn super::ReadCustody>,
    intent: &[u8],
    mut retained: Vec<Entry>,
    claim: Entry,
    readback: Option<Setting>,
) -> io::Result<Result<(), String>> {
    if readback.is_some() && readback != claim.requested.setting() {
        retained.push(claim.answered());
    }
    let next = Document::new(retained).bytes()?;
    Ok(match custody.laptop_pending_replace(Some(intent), &next) {
        Ok(()) => Ok(()),
        Err(error) if is_fatal_admission(&error) => return Err(error),
        // A replace that failed after publishing `next` saved the
        // completion (`Store::laptop_pending_replace`).
        Err(error) => {
            let load = Load::from(custody.laptop_pending_read())?;
            match load.failure {
                Some(failure) => Err(failure),
                None if load.bytes.as_deref() == Some(next.as_slice()) => Ok(()),
                None if load.requires_reconciliation() => Err(load.pending_message()),
                None => Err(format!(
                    "Laptop-control recovery could not be saved: {error}"
                )),
            }
        }
    })
}

/// Managed `ExecuteAsync`'s reply to a setter that may have been applied.
/// A write-only control's names the indicator: its entry is advisory, so
/// the reply is the only trace and nothing pauses.
fn unconfirmed(setting: Setting, reason: &str) -> String {
    let prefix = if setting.readable().is_some() {
        UNCONFIRMED
    } else {
        MICROPHONE_UNCONFIRMED
    };
    format!("{prefix}{reason}")
}

/// The managed `ControlOperationStatus` name history records.
fn status_name(status: u8) -> &'static str {
    match status {
        0 => "Stored",
        APPLIED => "Applied",
        BLOCKED => "Blocked",
        _ => "Failed",
    }
}

impl Runtime {
    /// Managed `ApplyOneShotLaptopControlAsync`, in the order the module
    /// documents. Only fatal admission evidence is an error.
    pub(in super::super) async fn apply_one_shot(
        &self,
        mailbox: MailboxSource,
        request: OneShotRequest,
    ) -> io::Result<OneShotReply> {
        let OneShotRequest {
            caller,
            sid,
            setting,
            deadline,
            current,
        } = request;
        let _serial = self.gate.lock().await;
        verify_retained_failure(&self.fatal)?;
        if caller.logon != Logon::Interactive || caller.control_session != Some(caller.session) {
            return Ok(OneShotReply::refused(ACTIVE_USER));
        }
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(OneShotReply::refused(UNAVAILABLE));
        };
        let custody = reader.custody();
        custody.verify_integrity()?;
        // While the guardian startup requires recovery, managed replies
        // before it reads anything: the record's pending message while it
        // requires reconciliation (ServiceControlRuntime.cs 5709-5712), else
        // `WritesBlocked`'s unavailable reply (5713-5721), since `GetStatus`
        // projects the fence into `WritesBlocked`. Nothing is reconciled, so
        // no getter reaches the device. The record is a local file read.
        if reader.fan_stop_fenced() {
            let pause = reader.one_shot_control_pause();
            return Ok(OneShotReply::refused(
                pause.as_deref().unwrap_or(UNAVAILABLE),
            ));
        }
        self.settle_orphan(&reader).await?;
        let load = Load::from(custody.laptop_pending_read())?;
        if load.requires_reconciliation() || self.one_shot.known.borrow().is_some() {
            // The reconciliation only reads, so the write fences below do
            // not hold it back.
            let readings = self
                .reconcile_as(&reader, &sid, caller.session, deadline)
                .await?;
            let pause = self.publish_one_shot(&reader, &readings)?;
            // A record that no longer requires reconciliation once the known
            // non-submission is restored admits this request. Otherwise the
            // request is refused with the record as the reconciliation left
            // it: its pending message, or none once nothing is pending.
            if load.requires_reconciliation() || !readings.is_empty() {
                return Ok(OneShotReply {
                    outcome: Outcome::blocked(pause.unwrap_or_else(|| UNAVAILABLE.into())),
                    published: (!readings.is_empty()).then(|| RECONCILED.into()),
                });
            }
        }
        // A job whose worker is not confirmed stopped may still save its
        // claim, so the record is not known to be settled: managed's
        // `RequiresReconciliation` reply (`ReadSource::laptop_control_pause`).
        if let Some(pause) = reader.laptop_control_pause() {
            return Ok(OneShotReply::refused(&pause));
        }
        let status = current();
        if !status.one_shot_admitted(setting) {
            return Ok(OneShotReply::refused(UNAVAILABLE));
        }
        let Some(fresh) = self.admit(&reader, &sid, caller.session, true)? else {
            return Ok(OneShotReply::refused(UNAVAILABLE));
        };
        let executed = self
            .execute(&reader, fresh, setting, true, deadline)
            .await?;
        let readings: Vec<Setting> = executed.readback.into_iter().collect();
        self.publish_one_shot(&reader, &readings)?;
        let outcome = if executed.outcome.status == APPLIED {
            applied(setting)
        } else {
            executed.outcome
        };
        #[cfg(feature = "service-diagnostics-export-v1")]
        self.diagnostic_history
            .record_summary(status_name(outcome.status), &outcome.message);
        #[cfg(not(feature = "service-diagnostics-export-v1"))]
        let _ = status_name;
        Ok(OneShotReply {
            published: Some(outcome.message.clone()),
            outcome,
        })
    }

    /// The fresh write capture of `sid` in `session` and its admission, or
    /// `None` when either is refused or control writes are blocked. `explicit` is
    /// the user's own request, which alone ends another user's wait for a
    /// full-charge cancel (`capture_request`).
    fn admit(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        sid: &str,
        session: u32,
        explicit: bool,
    ) -> io::Result<Option<Arc<dyn Fresh>>> {
        let captured = if explicit {
            self.capture_request(sid, session, reader.custody())
        } else {
            self.capture(sid, session, reader.custody())
        };
        let (storage, fresh) = match captured {
            Ok(captured) => captured,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => return Ok(None),
        };
        fresh.verify_health()?;
        // Managed `WritesBlocked` (ServiceControlRuntime.cs 5713-5721, and
        // `LaptopControlWriteAllowed`, 11008-11011, before the setter)
        // refuses with managed's reply: an unsettled journal row, HyperBoost's
        // included (`write_pause`, whose record pause every caller answers
        // first), a GPU clock submission in doubt (managed's pending
        // confirmation), and an unsettled fan write (managed
        // `FanStopController.BlocksOrdinaryHardware`, which `GetStatus`
        // projects into `WritesBlocked`). The guardian startup fence, the
        // other part of `BlocksOrdinaryHardware`, is answered before the
        // record is reconciled; native enters no Fan Stop, so nothing else
        // blocks.
        let blocked = super::write_pause(reader, &storage)?.is_some()
            || self.fan_unsettled()
            || self.gpu_in_doubt();
        Ok((!blocked && fresh.authorize().is_some()).then_some(fresh))
    }

    /// Managed `LaptopControlExecutor.ExecuteAsync`: `explicit` is the user's
    /// own request, which alone may ask again for a setting the record keeps
    /// as unconfirmed.
    async fn execute(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        fresh: Arc<dyn Fresh>,
        setting: Setting,
        explicit: bool,
        deadline: Instant,
    ) -> io::Result<Executed> {
        let custody = reader.custody();
        let load = Load::from(custody.laptop_pending_read())?;
        if load.requires_reconciliation() {
            return Ok(Executed::blocked(load.pending_message()));
        }
        let loaded = load
            .document
            .clone()
            .unwrap_or_else(|| Document::new(Vec::new()));
        // A known non-submission restores the record as it was loaded.
        let prior = loaded.bytes()?;
        let document = if !loaded.entries.is_empty() && loaded.identity != IDENTITY {
            if !loaded.entries.iter().all(Entry::write_only) {
                return Ok(Executed::blocked(IDENTITY_MISMATCH));
            }
            // Advisory write-only entries carry no recovery or replay
            // meaning, so they must not lock out this laptop: the intent
            // starts from an empty record for it.
            Document::new(Vec::new())
        } else {
            loaded
        };
        // The nonce of the run that this request opens or finds open: the
        // owner Store refuses the claim if it is not.
        let claim = Entry::write_ahead(setting, custody.laptop_pending_owner()?);
        if !explicit
            && document
                .entries
                .iter()
                .any(|e| e.requested == claim.requested)
        {
            return Ok(Executed::blocked(NOT_REAPPLIED));
        }
        let retained: Vec<Entry> = document
            .entries
            .iter()
            .filter(|e| e.requested.control != claim.requested.control)
            .cloned()
            .collect();
        let blocks_writes = claim.blocks_writes();
        let mut entries = retained.clone();
        entries.push(claim.clone());
        let intent = Document::new(entries).bytes()?;
        if intent.len() > MAX_BYTES {
            return Ok(Executed::blocked(load.pending_message()));
        }
        let saved = Arc::new(Mutex::new(None::<String>));
        let job = {
            let (custody, expected, intent, saved) = (
                custody.clone(),
                load.bytes.clone(),
                intent.clone(),
                saved.clone(),
            );
            OneShotJob::write(setting, move || {
                let result = custody.laptop_pending_replace(expected.as_deref(), &intent);
                if let Err(error) = &result
                    && let Ok(mut slot) = saved.lock()
                {
                    *slot = Some(error.to_string());
                }
                result
            })
        };
        let permit = Arc::new(OneShotPermit {
            fresh,
            job,
            fatal: self.fatal.clone(),
        });
        // A request dropped while its job runs leaves the job to be read
        // once its worker retires, so a claim that never reached the setter
        // is still a known non-submission (`settle_orphan`).
        let known = Known {
            intent: intent.clone(),
            prior,
            blocks_writes,
        };
        *self.one_shot.orphan.borrow_mut() = Some(Orphan {
            known: known.clone(),
            permit: permit.clone(),
            claim: claim.clone(),
            retained: retained.clone(),
        });
        let result = reader.mutate(permit.clone(), deadline).await;
        // A worker not confirmed stopped keeps its job for the same reading.
        if !reader.one_shot_in_flight() {
            self.one_shot.orphan.borrow_mut().take();
        }
        verify_retained_failure(&self.fatal)?;
        // The Reader's refusal before the job: its authorization's denial
        // (`ErrorKind::PermissionDenied`), or another failure.
        let refused = match result {
            Ok(_) => None,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => Some(error.kind()),
        };
        let step = permit.job.step();
        Ok(match step {
            // A worker not confirmed stopped may still save the claim and
            // send the setter: writes pause until the record is read again
            // (`ReadSource::laptop_control_pause`).
            OneShotStep::Pending if reader.one_shot_in_flight() => Executed::failed(PENDING, None),
            // Nothing was recorded or sent. An authorization refused the
            // job, the Reader's or the first checkpoint's (managed's first
            // `writeAllowed`), or the Reader failed before the job ran.
            OneShotStep::Pending
                if refused.is_none_or(|kind| kind == io::ErrorKind::PermissionDenied) =>
            {
                Executed::unsent(AUTHORITY_CHANGED)
            }
            OneShotStep::Pending => Executed::unsent(UNAVAILABLE),
            OneShotStep::Unrecorded => {
                // Managed `TrySaveAsync` returns false when the record no
                // longer holds what this request read, and its reply is then
                // the record's pending message; any other failure is the
                // reason it could not be saved.
                let now = Load::from(custody.laptop_pending_read())?;
                let message = if now.failure.is_some() || now.bytes != load.bytes {
                    now.pending_message()
                } else {
                    let reason = saved
                        .lock()
                        .ok()
                        .and_then(|slot| slot.clone())
                        .unwrap_or_else(|| "The reason is not known.".into());
                    format!("Laptop-control recovery could not be saved: {reason}")
                };
                self.remember_non_submission(&custody, known)?;
                Executed::blocked(message)
            }
            OneShotStep::Claimed => {
                self.remember_non_submission(&custody, known)?;
                Executed::unsent(AUTHORITY_CHANGED)
            }
            OneShotStep::Rejected => {
                self.remember_non_submission(&custody, known)?;
                Executed::blocked(NOT_APPLIED)
            }
            OneShotStep::Submitted => Executed::failed(unconfirmed(setting, INDETERMINATE), None),
            OneShotStep::Misacknowledged => {
                Executed::failed(unconfirmed(setting, MISACKNOWLEDGED), None)
            }
            OneShotStep::Acknowledged if setting.readable().is_some() => {
                let load = Load::from(custody.laptop_pending_read())?;
                Executed::failed(load.pending_message(), None)
            }
            OneShotStep::Acknowledged | OneShotStep::Read(_) => {
                let readback = match step {
                    OneShotStep::Read(value) => Some(value),
                    _ => None,
                };
                let matches = readback.is_none_or(|value| value == setting);
                match complete(&custody, &intent, retained, claim, readback)? {
                    Ok(()) if matches => Executed {
                        outcome: Outcome {
                            status: APPLIED,
                            message: "The laptop control was applied.".into(),
                        },
                        readback,
                        transient: false,
                    },
                    Ok(()) => Executed::failed(MISMATCH, readback),
                    Err(failure) => Executed::failed(failure, readback),
                }
            }
        })
    }

    /// Managed `ReconcilePendingLaptopControlsAsync` at an observation
    /// (ServiceControlRuntime.cs 17919-17922 and 16207-16233), before the
    /// observation's own read: while the record pauses control writes, the
    /// read-only reconciliation a one-shot request runs (`reconcile_as`),
    /// under the same active-user, exact-device, power, session and custody
    /// admission (`reconcile_paused_locked`). Nothing runs for a caller that
    /// does not control the active session. Returns whether this is managed's
    /// laptop-recovery observation, whose final message is
    /// `recovery_message`. Only fatal admission evidence is an error.
    pub(in super::super) async fn reconcile_observed(
        &self,
        mailbox: &MailboxSource,
        caller: Caller,
        sid: &str,
        deadline: Instant,
    ) -> io::Result<Option<Recovery>> {
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(None);
        };
        if !self.recovery_owed(reader) {
            // Not a recovery observation, but managed's ordinary
            // observation still retries an advisory restore.
            if self.one_shot.known.borrow().is_some() {
                let _serial = self.gate.lock().await;
                self.retry_advisory_cleanup(reader)?;
            }
            return Ok(None);
        }
        if caller.logon != Logon::Interactive || caller.control_session != Some(caller.session) {
            return Ok(None);
        }
        let _serial = self.gate.lock().await;
        self.reconcile_paused_locked(reader, sid, caller.session, deadline)
            .await
    }

    /// Managed `RetryAdvisoryCleanupAsync`: with nothing pausing writes and
    /// no dropped job to read, a known non-submission whose restore failed
    /// is retried, storage only, under the operation gate. It reads no
    /// device, so it needs no caller or device admission, and it is no
    /// recovery observation. Only fatal admission evidence is an error.
    fn retry_advisory_cleanup(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
    ) -> io::Result<()> {
        if self.one_shot.known.borrow().is_none() || self.recovery_owed(reader) {
            return Ok(());
        }
        verify_retained_failure(&self.fatal)?;
        let custody = reader.custody();
        custody.verify_integrity()?;
        self.clear_known_non_submission(&custody)?;
        self.publish_one_shot(reader, &[])?;
        Ok(())
    }

    /// Managed's reconciliation at startup (ServiceStartupCoordinator.cs 85)
    /// and after device arrival and removal (ServiceLifecycleRefreshLoop.cs
    /// 170 and 185), on the origin tick: while the record pauses control
    /// writes, the observation's reconciliation (`reconcile_paused_locked`)
    /// for the console session's interactive user, the user a lifecycle
    /// attempt reconciles for when no report names it. It runs at the first
    /// tick, and then once the lifecycle's write epoch has moved, as a
    /// resume, a power change, a logon or an unlock moves it, at most every
    /// `TICK_PACE`; a job whose worker was not confirmed stopped, or a
    /// reconciliation that ran out of its budget, is retried at that pace
    /// without a move. A reconciliation that clears the pause leaves the next
    /// pause to the next tick. In low power the tick takes nothing and clears
    /// its pace, so the first tick after a resume reconciles. The pace is
    /// checked before the record, so a record that cannot be read is read
    /// again only at the pace. A tick that finds the operation gate held
    /// takes nothing: the request holding it reconciles first. Its capture
    /// checks the console session afresh. Only fatal admission evidence is an
    /// error.
    pub(in super::super) async fn reconcile_paused(
        &self,
        mailbox: &MailboxSource,
    ) -> io::Result<Option<Recovery>> {
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(None);
        };
        let epoch = match self.admission_epoch.get() {
            Some(read) => match read() {
                None => {
                    self.one_shot.ticked.set(None);
                    return Ok(None);
                }
                epoch => epoch,
            },
            None => None,
        };
        let now = Instant::now();
        if self.one_shot.ticked.get().is_some_and(|ticked| {
            now.saturating_duration_since(ticked.at) < TICK_PACE
                || (!ticked.retry && ticked.epoch == epoch)
        }) {
            return Ok(None);
        }
        if !self.recovery_owed(reader) {
            self.one_shot.ticked.set(None);
            // As managed's periodic observation retries an advisory restore,
            // at most every `TICK_PACE` while it keeps failing.
            let retried = self.one_shot.advisory_retried.get();
            if self.one_shot.known.borrow().is_some()
                && retried.is_none_or(|at| now.saturating_duration_since(at) >= TICK_PACE)
                && let Ok(_serial) = self.gate.try_lock()
            {
                self.retry_advisory_cleanup(reader)?;
                let pending = self.one_shot.known.borrow().is_some();
                self.one_shot.advisory_retried.set(pending.then_some(now));
            }
            return Ok(None);
        }
        let Ok(_serial) = self.gate.try_lock() else {
            return Ok(None);
        };
        let recovery = match self.console.get().and_then(|read| read()) {
            // As every other tick step bounds its waits, the whole
            // reconciliation, its operation-gate and worker-drain waits
            // included (`settle_orphan`), is bounded by an observation's
            // budget, which its getters share: a worker that has not retired
            // holds neither the tick nor the gate past it. A reconciliation
            // dropped there leaves its job in flight, which pauses, and the
            // next paced tick retires it first.
            Some((sid, session)) => {
                let deadline = now + crate::service_frame::FRAME_TIMEOUT;
                let reconciling = self.reconcile_paused_locked(reader, &sid, session, deadline);
                match tokio::time::timeout_at(deadline, reconciling).await {
                    Ok(recovery) => recovery?,
                    Err(_) => Some(Recovery {
                        read: false,
                        in_flight: true,
                        settled: false,
                    }),
                }
            }
            None => None,
        };
        let ticked = match &recovery {
            Some(recovery) if recovery.settled => None,
            recovery => Some(Ticked {
                epoch,
                at: Instant::now(),
                retry: recovery.as_ref().is_some_and(|r| r.in_flight),
            }),
        };
        self.one_shot.ticked.set(ticked);
        Ok(recovery)
    }

    /// Moves the origin tick's last reconciliation, and its last advisory
    /// restore retry, `by` into the past (`Runtime::reconcile_paused`).
    #[cfg(test)]
    pub(in super::super) fn age_one_shot_tick(&self, by: std::time::Duration) {
        if let Some(ticked) = self.one_shot.ticked.get() {
            self.one_shot.ticked.set(Some(Ticked {
                at: ticked.at.checked_sub(by).expect("an aged tick"),
                ..ticked
            }));
        }
        if let Some(at) = self.one_shot.advisory_retried.get() {
            self.one_shot
                .advisory_retried
                .set(Some(at.checked_sub(by).expect("an aged retry")));
        }
    }
    #[cfg(test)]
    pub(in super::super) fn one_shot_tick_pace() -> std::time::Duration {
        TICK_PACE
    }

    /// Whether a recovery is owed: the record pauses control writes, or a
    /// dropped request's job is still to be read (`State::orphan`). The
    /// pause is the cached record verdict, so this reads no file while that
    /// verdict is known. None is owed while the guardian startup requires
    /// recovery: managed reconciles in `ObserveCoreAsync`
    /// (ServiceControlRuntime.cs 17922), which `ObserveAsync` does not reach
    /// while the guardian blocks ordinary hardware (11260-11264), so the
    /// record's getters never reach the device under the fence.
    fn recovery_owed(&self, reader: &super::super::mailbox_read::ReadSource) -> bool {
        if reader.fan_stop_fenced() {
            return false;
        }
        self.one_shot.orphan.borrow().is_some() || reader.one_shot_control_pause().is_some()
    }

    /// The reconciliation an observation and the origin tick run under the
    /// operation gate: a dropped request's job is read first
    /// (`settle_orphan`), and then, unless a one-shot job's worker is still
    /// not confirmed stopped, the record is read back for `sid` in `session`
    /// (`reconcile_as`) and published with what it read.
    async fn reconcile_paused_locked(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        sid: &str,
        session: u32,
        deadline: Instant,
    ) -> io::Result<Option<Recovery>> {
        if !self.recovery_owed(reader) {
            return Ok(None);
        }
        verify_retained_failure(&self.fatal)?;
        let custody = reader.custody();
        custody.verify_integrity()?;
        self.settle_orphan(reader).await?;
        if reader.one_shot_in_flight() {
            return Ok(Some(Recovery {
                read: false,
                in_flight: true,
                settled: false,
            }));
        }
        let load = Load::from(custody.laptop_pending_read())?;
        let readings = if load.requires_reconciliation() || self.one_shot.known.borrow().is_some() {
            self.reconcile_as(reader, sid, session, deadline).await?
        } else {
            Vec::new()
        };
        let pause = self.publish_one_shot(reader, &readings)?;
        Ok(Some(Recovery {
            read: !readings.is_empty(),
            in_flight: false,
            settled: pause.is_none(),
        }))
    }

    /// Managed's final message of a laptop-recovery observation
    /// (ServiceControlRuntime.cs 17938-17942): the record's pending message
    /// while it still pauses control writes, else that it was read and
    /// reconciled without writes.
    pub(in super::super) fn recovery_message(&self, mailbox: &MailboxSource) -> String {
        match mailbox {
            MailboxSource::Reader(reader) => reader.one_shot_control_pause(),
            _ => None,
        }
        .unwrap_or_else(|| RECOVERED.into())
    }

    /// The read-only reconciliation (`reconcile`) under a fresh capture of
    /// `sid` in `session` and its admission; a refused capture or admission
    /// reads nothing.
    async fn reconcile_as(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        sid: &str,
        session: u32,
        deadline: Instant,
    ) -> io::Result<Vec<Setting>> {
        match self.capture(sid, session, reader.custody()) {
            Ok((_, fresh)) if fresh.authorize().is_some() => {
                fresh.verify_health()?;
                self.reconcile(reader, fresh, deadline).await
            }
            Ok(_) => Ok(Vec::new()),
            Err(error) if is_fatal_admission(&error) => Err(error),
            Err(_) => Ok(Vec::new()),
        }
    }

    /// Retires a one-shot job left in flight, a dropped request's or a
    /// dropped reconciliation's getter, and then reads the job of a request
    /// dropped past its deadline while it ran (`State::orphan`), saving what
    /// the request's own reply would have (`execute`): a claim that never
    /// reached the setter is a known non-submission, which restores the
    /// prior record; an acknowledged write-only indicator, or a readback the
    /// job read itself, saves the completion. A job that may have sent its
    /// setter without either leaves the record to the reconciliation, or an
    /// indicator's advisory entry in place. A worker that cannot be
    /// confirmed stopped keeps the job for a later reading.
    async fn settle_orphan(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
    ) -> io::Result<()> {
        match reader.settle_one_shot().await {
            Ok(()) => {}
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => return Ok(()),
        }
        if reader.one_shot_in_flight() {
            return Ok(());
        }
        let Some(orphan) = self.one_shot.orphan.borrow_mut().take() else {
            return Ok(());
        };
        let custody = reader.custody();
        let readback = match orphan.permit.job.step() {
            OneShotStep::Unrecorded | OneShotStep::Claimed | OneShotStep::Rejected => {
                self.remember_non_submission(&custody, orphan.known)?;
                self.publish_one_shot(reader, &[])?;
                return Ok(());
            }
            OneShotStep::Acknowledged if orphan.claim.write_only() => None,
            OneShotStep::Read(value) => Some(value),
            _ => return Ok(()),
        };
        // A completion that could not be saved leaves the entry pending, for
        // the reconciliation, as the request's reply would have said.
        let _ = complete(
            &custody,
            &orphan.known.intent,
            orphan.retained,
            orphan.claim,
            readback,
        )?;
        let readings: Vec<Setting> = readback.into_iter().collect();
        self.publish_one_shot(reader, &readings)?;
        Ok(())
    }

    /// Managed `RememberNonSubmissionAsync`: only this process knows that
    /// submission never began, bound to the exact intent bytes.
    fn remember_non_submission(
        &self,
        custody: &Arc<dyn super::ReadCustody>,
        known: Known,
    ) -> io::Result<()> {
        *self.one_shot.known.borrow_mut() = Some(known);
        self.clear_known_non_submission(custody)
    }

    /// Managed `ClearKnownNonSubmissionAsync`: the prior record replaces
    /// the intent only while the record still holds those exact bytes. A
    /// replacement record belongs to another operation and is never cleared.
    fn clear_known_non_submission(&self, custody: &Arc<dyn super::ReadCustody>) -> io::Result<()> {
        let Some(known) = self.one_shot.known.borrow().clone() else {
            return Ok(());
        };
        let load = Load::from(custody.laptop_pending_read())?;
        if load.failure.is_some() {
            return Ok(());
        }
        if load.bytes.as_deref() != Some(known.intent.as_slice()) {
            self.one_shot.known.borrow_mut().take();
            return Ok(());
        }
        match custody.laptop_pending_replace(Some(&known.intent), &known.prior) {
            Ok(()) => {
                self.one_shot.known.borrow_mut().take();
                Ok(())
            }
            Err(error) if is_fatal_admission(&error) => Err(error),
            Err(_) => Ok(()),
        }
    }

    /// Managed `ReconcileAsync`: a known non-submission is cleaned up,
    /// storage only, and nothing else runs; otherwise each pending readable
    /// control is read once, a definite value resolves its entry, and a
    /// differing one leaves a tombstone so it is never replayed. A
    /// write-only entry has no getter: it is advisory and never read.
    async fn reconcile(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        fresh: Arc<dyn Fresh>,
        deadline: Instant,
    ) -> io::Result<Vec<Setting>> {
        let custody = reader.custody();
        if self.one_shot.known.borrow().is_some() {
            self.clear_known_non_submission(&custody)?;
            return Ok(Vec::new());
        }
        let load = Load::from(custody.laptop_pending_read())?;
        let (Some(document), Some(bytes), None) = (&load.document, &load.bytes, &load.failure)
        else {
            return Ok(Vec::new());
        };
        if document.identity != IDENTITY {
            return Ok(Vec::new());
        }
        let readables: Vec<Readable> = document
            .entries
            .iter()
            .filter(|e| e.blocks_writes())
            .filter_map(readable_of)
            .collect();
        if readables.is_empty() {
            return Ok(Vec::new());
        }
        let readings = self
            .read_controls(reader, fresh, readables, deadline)
            .await?;
        let mut entries = document.entries.clone();
        for pending in document.entries.iter().filter(|e| e.blocks_writes()) {
            let Some(readable) = readable_of(pending) else {
                continue;
            };
            let Some(value) = readings.iter().find(|v| v.readable() == Some(readable)) else {
                continue;
            };
            entries.retain(|e| e != pending);
            if pending.requested.setting() != Some(*value) {
                entries.push(pending.clone().answered());
            }
        }
        if entries != document.entries {
            let next = Document {
                entries,
                ..document.clone()
            }
            .bytes()?;
            match custody.laptop_pending_replace(Some(bytes), &next) {
                Err(error) if is_fatal_admission(&error) => return Err(error),
                _ => {}
            }
        }
        Ok(readings)
    }

    /// One read-only job of `readables` under `fresh`: what it read, in order,
    /// up to the first getter that did not answer.
    async fn read_controls(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        fresh: Arc<dyn Fresh>,
        readables: Vec<Readable>,
        deadline: Instant,
    ) -> io::Result<Vec<Setting>> {
        let permit = Arc::new(OneShotPermit {
            fresh,
            job: OneShotJob::read(readables),
            fatal: self.fatal.clone(),
        });
        let job_deadline = deadline.checked_sub(RETIRE_SLACK).unwrap_or(deadline);
        let result = reader.mutate(permit.clone(), job_deadline).await;
        verify_retained_failure(&self.fatal)?;
        if let Err(error) = result
            && is_fatal_admission(&error)
        {
            return Err(error);
        }
        Ok(permit.job.readings())
    }

    /// Joins what this request read to every later status
    /// (`ReadSource::current_policy`), and the record's pause as it now
    /// stands to every later status and writer
    /// (`ReadSource::laptop_control_pause`), which it returns. A pause
    /// withdraws an animated renderer's clean reading, so no frame follows
    /// before an origin tick reads the record again. A record left with no
    /// pause lets the next pause be reconciled at the first origin tick
    /// (`Runtime::reconcile_paused`).
    fn publish_one_shot(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        readings: &[Setting],
    ) -> io::Result<Option<String>> {
        let pending = Load::from(reader.custody().laptop_pending_read())?;
        // A blocking intent known unsubmitted pauses until its restore
        // commits; an advisory one never pauses (`retry_advisory_cleanup`).
        let pause = if pending.requires_reconciliation() {
            Some(pending.pending_message())
        } else {
            self.one_shot
                .known
                .borrow()
                .as_ref()
                .is_some_and(|known| known.blocks_writes)
                .then(|| PENDING.into())
        };
        reader.update_one_shot(readings, pause.clone());
        if pause.is_none() {
            self.one_shot.ticked.set(None);
        }
        #[cfg(feature = "service-lighting-v1")]
        if pause.is_some() {
            self.withdraw_stream_clean();
        }
        Ok(pause)
    }
}

#[cfg(test)]
#[path = "one_shot_handback_tests.rs"]
mod handback_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner nonce that native-handback-record-v2.json lists.
    const OWNER: &str = "7777777777777777777777777777777777777777777777777777777777777777";

    pub(super) fn entry(
        control: i32,
        enabled: Option<bool>,
        mode: Option<i32>,
        pending: bool,
    ) -> Entry {
        Entry {
            requested: Requested {
                control,
                enabled,
                function_key_mode: mode,
            },
            reconciliation_required: pending,
            owner: OWNER.into(),
        }
    }

    /// Setup knows by the name alone which build reads the record
    /// (NativeOwnerStagedRecord.cs), so a new version needs a new name.
    #[test]
    fn the_format_feature_names_the_record_version() {
        let cargo = include_str!("../../../../Cargo.toml");
        let name = format!("laptop-control-record-v{VERSION} = []");
        assert!(cargo.lines().any(|line| line == name));
    }

    /// The document as managed `JsonSerializer.SerializeToUtf8Bytes` writes
    /// it, with each entry's owner, and managed's load validation.
    #[test]
    fn the_record_is_managed_document_with_owners_and_its_validation() {
        let document = Document {
            version: 2,
            machine: "PC".into(),
            identity: IDENTITY.into(),
            entries: vec![
                entry(0, Some(true), None, true),
                entry(1, None, Some(1), false),
            ],
        };
        let bytes = document.bytes().unwrap();
        assert_eq!(
            String::from_utf8(bytes.clone()).unwrap(),
            r#"{"Version":2,"Machine":"PC","Identity":"RZ09-0581|1532:02E0","Entries":[{"Requested":{"Control":0,"Enabled":true,"FunctionKeyMode":null},"ReconciliationRequired":true,"Owner":"OWNER"},{"Requested":{"Control":1,"Enabled":null,"FunctionKeyMode":1},"ReconciliationRequired":false,"Owner":"OWNER"}]}"#
                .replace("OWNER", OWNER)
        );
        let load = Load::from(Ok(Some(bytes))).unwrap();
        assert_eq!(load.document, Some(document));
        assert!(load.requires_reconciliation());
        assert_eq!(load.pending_message(), PENDING);
        for invalid in [
            r#"{"Version":1,"Machine":"PC","Identity":"x","Entries":[]}"#,
            r#"{"Version":3,"Machine":"PC","Identity":"x","Entries":[]}"#,
            r#"{"Version":2,"Machine":" ","Identity":"x","Entries":[]}"#,
            r#"{"Version":2,"Machine":"PC","Identity":"x","Entries":null}"#,
            r#"{"Version":2,"Machine":"PC","Identity":"x","Entries":[{"Requested":{"Control":0},"ReconciliationRequired":true,"Owner":"OWNER"}]}"#,
            r#"{"Version":2,"Machine":"PC","Identity":"x","Entries":[{"Requested":{"Control":2,"Enabled":true},"ReconciliationRequired":true,"Owner":"OWNER"},{"Requested":{"Control":2,"Enabled":false},"ReconciliationRequired":false,"Owner":"OWNER"}]}"#,
            r#"{"Version":2,"Version":2,"Machine":"PC","Identity":"x","Entries":[]}"#,
            r#"{"Version":2,"Machine":"PC","Identity":"x","Entries":[{"Requested":{"Control":2,"Enabled":true},"ReconciliationRequired":true}]}"#,
            r#"{"Version":2,"Machine":"PC","Identity":"x","Entries":[{"Requested":{"Control":2,"Enabled":true},"ReconciliationRequired":true,"Owner":"7777"}]}"#,
            "not json",
        ] {
            let invalid = invalid.replace("OWNER", OWNER);
            let load = Load::from(Ok(Some(invalid.as_bytes().to_vec()))).unwrap();
            assert_eq!(
                load.failure.as_deref(),
                Some(format!("Laptop-control recovery is paused: {INVALID}").as_str()),
                "{invalid}"
            );
            assert!(load.requires_reconciliation());
        }
        let empty = Load::from(Ok(Some(Vec::new()))).unwrap();
        assert_eq!(
            empty.failure.as_deref(),
            Some(format!("Laptop-control recovery is paused: {INVALID_SIZE}").as_str())
        );
        // A write-only indicator entry is advisory, in its saved form and in
        // the blocking form earlier releases saved, also beside a tombstone.
        for legacy in [false, true] {
            let microphone = Load::from(Ok(Some(
                Document::new(vec![
                    entry(3, Some(true), None, legacy),
                    entry(2, Some(true), None, false),
                ])
                .bytes()
                .unwrap(),
            )))
            .unwrap();
            assert!(!microphone.requires_reconciliation(), "{legacy}");
            assert_eq!(microphone.pending_message(), PENDING);
        }
        // A tombstone alone requires nothing.
        let tombstone = Load::from(Ok(Some(
            Document::new(vec![entry(2, Some(true), None, false)])
                .bytes()
                .unwrap(),
        )))
        .unwrap();
        assert!(!tombstone.requires_reconciliation());
        assert!(!Load::default().requires_reconciliation());
    }

    /// Managed `ExecuteAsync`'s write-ahead entry: blocking for each readable
    /// control, advisory for the write-only indicator; and the reply to an
    /// uncertain submission, which names the indicator.
    #[test]
    fn the_write_ahead_entry_is_advisory_only_for_the_indicator() {
        for (setting, blocking) in [
            (Setting::StartupAnimation(true), true),
            (
                Setting::FunctionKeyPrimary(FunctionKeyMode::MultimediaKeys),
                true,
            ),
            (Setting::GamingMode(false), true),
            (Setting::MicrophoneMuteIndicator(true), false),
        ] {
            let claim = Entry::write_ahead(setting, OWNER.into());
            assert_eq!(claim.requested, Requested::of(setting));
            assert_eq!(claim.owner, OWNER);
            assert_eq!(claim.reconciliation_required, blocking, "{setting:?}");
            assert_eq!(claim.blocks_writes(), blocking, "{setting:?}");
            assert_eq!(claim.write_only(), !blocking, "{setting:?}");
        }
        assert_eq!(
            unconfirmed(Setting::MicrophoneMuteIndicator(false), INDETERMINATE),
            "The microphone mute indicator update is unconfirmed: The laptop control may or may not have been applied."
        );
        assert_eq!(
            unconfirmed(Setting::GamingMode(true), INDETERMINATE),
            "The laptop-control write is unconfirmed: The laptop control may or may not have been applied."
        );
    }

    /// Managed `CreateOneShotLaptopControlResult`'s messages.
    #[test]
    fn applied_messages_are_managed() {
        for (setting, message) in [
            (Setting::StartupAnimation(true), "Startup animation is on."),
            (
                Setting::StartupAnimation(false),
                "Startup animation is off.",
            ),
            (Setting::GamingMode(true), "Gaming Mode is on."),
            (Setting::GamingMode(false), "Gaming Mode is off."),
            (
                Setting::FunctionKeyPrimary(FunctionKeyMode::FunctionKeys),
                "Function key behavior is Function keys.",
            ),
            (
                Setting::FunctionKeyPrimary(FunctionKeyMode::MultimediaKeys),
                "Function key behavior is Media keys.",
            ),
            (
                Setting::MicrophoneMuteIndicator(false),
                "Microphone mute indicator was applied. OpenBlade cannot read its current firmware value.",
            ),
        ] {
            let outcome = applied(setting);
            assert_eq!(
                (outcome.status, outcome.message.as_str()),
                (APPLIED, message)
            );
        }
    }
}
