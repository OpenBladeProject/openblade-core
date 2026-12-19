//! The guardian's typed EC host mailbox: managed `So6120HostMailboxTransaction`
//! (`OpenBlade.FanStop.Core/So6120HostMailboxTransaction.cs`) with the
//! transfer and snapshot rules of `So6120DirectDutySession`, over an
//! injected one-byte port.
//!
//! A [`Mailbox`] owns its [`BytePort`] and offers only three operations of
//! its reviewed [`Contract`]: [`Mailbox::read_duty`], one owned write of the
//! Stop entry ([`Mailbox::stop`]) and one owned write of the Auto handback
//! ([`Mailbox::auto`]). No raw field, register or port entry point exists:
//! the port trait addresses only the six one-byte mailbox fields, and the
//! transaction behind it stays private.
//!
//! Every transfer reports exactly what may have reached the controller
//! (`commands_possibly_submitted`, `write_handler_completed`, each port
//! call's effect). A transfer that is neither completed nor known
//! unsubmitted fences the mailbox: no later command is admitted, and only a
//! fresh owner may reconcile read-only. Durable intent before submission
//! is the session's [`Ledger`]; the mailbox never retries, cleans up or
//! picks an alternate command.
//!
//! An unwind out of any transfer step leaves the mailbox fenced. The
//! port is released exactly once on every path, including an unwind: by
//! [`Mailbox::close`], which returns the release evidence, or by `Drop`,
//! which discards it.

#[cfg(test)]
mod tests;
mod transaction;

use super::TICKS_PER_SECOND;
use super::contract::Contract;
use super::duty::{self, CommandEvidence, Disposition, Raised, TransferOutcome, WriteResult};
use super::journal::{
    Controls, DutyFailure, MailboxRequest, MailboxResult, Observation, Owner, PortResult, Register,
    Snapshot, mailbox_failure, profile,
};
use super::reservation::OperationId;
use core::time::Duration;
use std::string::String;
use transaction::Bounds;

/// One of the six one-byte host-mailbox fields the transaction uses. This
/// is the whole address space a [`BytePort`] can name; it is not an EC
/// register or port API.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum MailboxField {
    Bank = 0x90,
    Register = 0x91,
    Count = 0x92,
    Command = 0x93,
    Status = 0x94,
    Data = 0xA0,
}

impl MailboxField {
    /// The field's mailbox index, as the port's index register takes it.
    pub const fn index(self) -> u8 {
        self as u8
    }
}

/// A port call that raised instead of returning a [`PortResult`]: it was
/// entered, so whether its byte reached the device is unknown.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortRaised {
    /// The adapter raised cancellation (managed `OperationCanceledException`).
    pub cancellation: bool,
    /// The raised error's type, as the journal records it.
    pub type_name: String,
}

/// How a port's owned device handle was closed (managed
/// `So6120NativeCloseEvidence`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Release {
    Closed,
    Failed { native_error: i32 },
}

/// The fixed index/data port pair of one exact model's EC host mailbox
/// (managed `ISo6120MailboxBytePort`).
///
/// Each call returns its [`PortResult`]: `succeeded`, the driver's returned
/// byte count, the native error and its effect, `PERFORMED` only when the
/// byte certainly reached the device, `NOT_PERFORMED` only when it
/// certainly did not, and `MAY_HAVE_PERFORMED` otherwise. A call that
/// cannot return one raises [`PortRaised`]. `budget` is the transaction's
/// remaining deadline: a call must return promptly, and one that cannot
/// finish in time reports `MAY_HAVE_PERFORMED` rather than block.
///
/// This is a raw byte channel by necessity: the transaction must select,
/// read and write mailbox fields itself. Its typed fields keep it off EC
/// registers and other ports, but not off the mailbox's command byte, so an
/// implementation must not be reachable as a port API. The future InpOut
/// adapter must stay private to its crate, and its callers must be able
/// only to construct a [`Mailbox`] from it.
pub trait BytePort {
    fn select(&mut self, field: MailboxField, budget: Duration) -> Result<PortResult, PortRaised>;
    fn read(&mut self, budget: Duration) -> Result<PortResult, PortRaised>;
    fn write(&mut self, value: u8, budget: Duration) -> Result<PortResult, PortRaised>;
    /// Closes the owned device handle. The owning [`Mailbox`] calls it
    /// exactly once, on every path.
    fn release(self) -> Release
    where
        Self: Sized;
}

/// An injected call that raised instead of returning.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Interrupt {
    /// Cancellation: the call recorded and changed nothing.
    Cancelled,
    /// Anything else: its effect is unknown.
    Raised,
}

/// The transaction's clock, cancellation and poll pacing (managed
/// `TimeProvider`, `CancellationToken` and `waitForNextPoll`).
pub trait Pacing {
    /// A monotonic timestamp in 100 ns ticks.
    fn now(&mut self) -> i64;
    /// Whether the caller asked to stop; checked around every call.
    fn cancelled(&mut self) -> bool;
    /// Waits up to `duration` before the next poll, returning early once
    /// cancelled.
    fn wait(&mut self, duration: Duration) -> Result<(), Interrupt>;
}

/// The outer owner's admission around each mailbox request (managed
/// `ISo6120MailboxPrerequisites`). The owner holds the reviewed field
/// ownership and lifecycle admission across the whole operation, including
/// the fresh confirming read.
///
/// The owner also admits only bit-preserving, policy-safe values: a mapped
/// write stores the whole byte, with every side effect of the `F0` override
/// byte. [`StopStep`] and [`AutoStep`] bound which bits may change, but the
/// remaining bits are preserved only because `DutyOperation` computes each
/// value from its confirmed checkpoint.
///
/// `Err(Interrupt::Cancelled)` before any publication ends the transfer as
/// cancelled and known unsubmitted without fencing the mailbox; managed
/// `FreshAdmission` fences `AdmissionRefused` instead, a session reason the
/// mailbox cannot hold yet. Once a write's command may have been published,
/// a cancelled confirming read is unresolved and fences `CommandUnresolved`.
pub trait Prerequisites {
    /// A fresh identifier for the next request.
    fn request_id(&mut self) -> OperationId;
    /// Durably records this request's intent and checks exact-device,
    /// controller, power, session, ownership and readback admission.
    /// `Ok(false)` refuses before recording or submitting anything.
    fn prepare(&mut self, request: &MailboxRequest) -> Result<bool, Interrupt>;
    /// Fresh admission after staging; records publication intent durably
    /// before returning `true`. `Ok(false)` refuses with nothing submitted,
    /// possibly after recording that intent (managed `AdmitPublication`'s
    /// second session check follows `RecordPublication`).
    fn admit_publication(&mut self, request: &MailboxRequest) -> Result<bool, Interrupt>;
}

/// The session's journal around each transfer (managed `Transfer`'s
/// `BeginTransfer` and `RecordTransfer*`).
pub trait Ledger: Prerequisites {
    /// Admits and durably records the start of one transfer. `Ok(false)`
    /// declines it before any record or I/O (managed
    /// `SessionTransactionAllowed`); `Err` or an unwind fences the mailbox.
    fn begin(&mut self, transfer: &MailboxRequest) -> Result<bool, Raised>;
    /// Records the finished transfer as its outcome classifies it. `Err`
    /// fences the mailbox and the result is still reported; an unwind
    /// fences it too.
    fn finish(&mut self, result: &MailboxResult, outcome: TransferOutcome) -> Result<(), Raised>;
}

/// The commands one ledgered transfer publishes: an A0 read, or an A1 write
/// and its distinct confirming A0. Each is prepared and admitted for
/// publication through the [`Prerequisites`].
pub const fn published_commands(write: bool) -> usize {
    if write { 2 } else { 1 }
}

/// A mailbox's bounds (managed `So6120SessionOptions`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Options {
    bounds: Bounds,
    snapshot_timeout: i64,
}

impl Options {
    /// Managed `So6120SessionOptions.Default`: a 2 s transaction, a 30 s
    /// snapshot and 128 polls.
    pub const DEFAULT: Self =
        match Self::from_ticks(2 * TICKS_PER_SECOND, 30 * TICKS_PER_SECOND, 128) {
            Some(options) => options,
            None => panic!("the managed default is valid"),
        };

    /// One transaction's deadline.
    pub const fn transaction_timeout(&self) -> Duration {
        self.bounds.timeout()
    }

    /// The wait between two polls of a pending command: the transaction
    /// timeout spread over its polls, rounded up to a millisecond (managed
    /// `So6120HostMailboxTransaction.pollIntervalMilliseconds`).
    pub const fn poll_interval(&self) -> Duration {
        self.bounds.poll_interval()
    }

    /// Managed `CreateInjected`'s bounds: a transaction timeout in (0, 5 s],
    /// a snapshot timeout from it to one minute, and 1..=1000 polls.
    pub fn new(
        transaction_timeout: Duration,
        snapshot_timeout: Duration,
        max_polls: i32,
    ) -> Option<Self> {
        Self::from_ticks(
            ticks(transaction_timeout)?,
            ticks(snapshot_timeout)?,
            max_polls,
        )
    }

    const fn from_ticks(transaction: i64, snapshot: i64, max_polls: i32) -> Option<Self> {
        if snapshot < transaction || snapshot > 60 * TICKS_PER_SECOND {
            return None;
        }
        match Bounds::new(transaction, max_polls) {
            Some(bounds) => Some(Self {
                bounds,
                snapshot_timeout: snapshot,
            }),
            None => None,
        }
    }
}

/// A `TimeSpan`'s whole 100 ns ticks.
fn ticks(duration: Duration) -> Option<i64> {
    i64::try_from(duration.as_nanos() / 100).ok()
}

/// One owned write of the Stop entry (`Controls::entry_order`), each
/// confirmed by a distinct fresh read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopStep {
    /// Zero staged duty on the first fan.
    Staged1,
    /// Zero staged duty on the second fan.
    Staged2,
    /// The captured override byte with the direct-duty permission bit 6
    /// set; sensor-suppressing bit 5 must stay clear.
    Override(u8),
    /// The direct-duty selector FE, published last.
    Selector,
}

impl StopStep {
    /// The Stop step a duty mutation names, if it is one.
    pub fn for_mutation(register: Register, value: u8) -> Option<Self> {
        match (register, value) {
            (Register::STAGED_DUTY1, 0) => Some(Self::Staged1),
            (Register::STAGED_DUTY2, 0) => Some(Self::Staged2),
            (Register::OVERRIDE, value) => Some(Self::Override(value)),
            (Register::SELECTOR, 0xFE) => Some(Self::Selector),
            _ => None,
        }
    }

    const fn field(self) -> Option<(Register, u8)> {
        match self {
            Self::Staged1 => Some((Register::STAGED_DUTY1, 0)),
            Self::Staged2 => Some((Register::STAGED_DUTY2, 0)),
            Self::Override(value) if value & 0x60 == 0x40 => Some((Register::OVERRIDE, value)),
            Self::Override(_) => None,
            Self::Selector => Some((Register::SELECTOR, 0xFE)),
        }
    }
}

/// One owned write of the Auto handback (`Controls::handback_order`): a
/// checkpoint baseline byte restored, each confirmed by a distinct read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutoStep {
    /// A captured profile's normal selector, restored first.
    Selector(u8),
    /// The captured override byte, with bits 5 and 6 clear.
    Override(u8),
    /// The captured staging byte of the first fan.
    Staged1(u8),
    /// The captured staging byte of the second fan.
    Staged2(u8),
}

impl AutoStep {
    /// The Auto step a duty mutation names, if it is one.
    pub fn for_mutation(register: Register, value: u8) -> Option<Self> {
        match register {
            Register::SELECTOR => Some(Self::Selector(value)),
            Register::OVERRIDE => Some(Self::Override(value)),
            Register::STAGED_DUTY1 => Some(Self::Staged1(value)),
            Register::STAGED_DUTY2 => Some(Self::Staged2(value)),
            _ => None,
        }
    }

    const fn field(self) -> Option<(Register, u8)> {
        match self {
            Self::Selector(value) if normal_selector(value) => Some((Register::SELECTOR, value)),
            Self::Selector(_) => None,
            Self::Override(value) if value & 0x60 == 0 => Some((Register::OVERRIDE, value)),
            Self::Override(_) => None,
            Self::Staged1(value) => Some((Register::STAGED_DUTY1, value)),
            Self::Staged2(value) => Some((Register::STAGED_DUTY2, value)),
        }
    }
}

/// Whether `value` is an admitted profile's normal selector.
const fn normal_selector(value: u8) -> bool {
    let mut candidate = 0;
    while candidate <= profile::BATTERY_BALANCED {
        if let Some(selector) = profile::selector(candidate)
            && selector == value
        {
            return true;
        }
        candidate += 1;
    }
    false
}

/// A confirmed duty snapshot and the clock interval of its reads. The
/// reads are sequential: no atomic snapshot or field-stability claim.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimedSnapshot {
    pub started_timestamp: i64,
    pub completed_timestamp: i64,
    pub snapshot: Snapshot,
}

impl TimedSnapshot {
    /// The session's numbered observation of this snapshot.
    pub fn observe(self, owner: Owner, sequence: i64) -> Observation {
        Observation {
            owner,
            sequence,
            started_timestamp: self.started_timestamp,
            completed_timestamp: self.completed_timestamp,
            snapshot: self.snapshot,
        }
    }
}

/// Managed `ReadSnapshot`'s outcome before the session numbers it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DutyRead {
    pub disposition: Disposition,
    /// Present exactly when `disposition` is `Confirmed`.
    pub snapshot: Option<TimedSnapshot>,
    /// The reported board identifier when it differs from the contract's.
    pub board_ssid_mismatch: Option<u16>,
}

impl DutyRead {
    const fn without_snapshot(disposition: Disposition) -> Self {
        Self {
            disposition,
            snapshot: None,
            board_ssid_mismatch: None,
        }
    }
}

/// Managed `SnapshotOrder`: the fixed sequential read order.
const SNAPSHOT_ORDER: [Register; 13] = [
    Register::SELECTOR,
    Register::MANUAL,
    Register::OVERRIDE,
    Register::STAGED_DUTY1,
    Register::STAGED_DUTY2,
    Register::CYCLE,
    Register::POLICY_COMMAND,
    Register::ACTUAL_DUTY1,
    Register::ACTUAL_DUTY2,
    Register::TACHOMETER1,
    Register::TACHOMETER2,
    Register::POLICY_STATUS,
    Register::ACTIVE_STATE,
];

/// The typed host mailbox of one reviewed contract over its owned port.
#[derive(Debug)]
pub struct Mailbox<P: BytePort> {
    contract: &'static Contract,
    options: Options,
    port: Option<P>,
    evidence: CommandEvidence,
    fence: Option<DutyFailure>,
    /// The fence an unwind out of the running transfer leaves: set before
    /// its start record, the transaction and its result record, and cleared
    /// once the transfer has applied its own fences.
    unwind_fence: Option<DutyFailure>,
}

impl<P: BytePort> Mailbox<P> {
    /// Takes ownership of `port`; it is released when the mailbox closes or
    /// drops. Only two-fan contracts exist: the live transport has no
    /// independent third-channel readback.
    pub fn new(contract: &'static Contract, port: P, options: Options) -> Self {
        Self {
            contract,
            options,
            port: Some(port),
            evidence: CommandEvidence::default(),
            fence: None,
            unwind_fence: None,
        }
    }

    pub fn contract(&self) -> &'static Contract {
        self.contract
    }

    /// The read commands one [`Mailbox::read_duty`] sends: the board identity
    /// pair when the contract has one, then every snapshot field.
    pub fn snapshot_commands(&self) -> usize {
        let board = if self.contract.board_ssid().is_some() {
            2
        } else {
            0
        };
        board + SNAPSHOT_ORDER.len()
    }

    /// The mailbox's positive command ledger (managed `CommandEvidence`).
    pub fn evidence(&self) -> CommandEvidence {
        self.evidence
    }

    /// Why no further command is admitted, if any. A transfer that never
    /// returned leaves the mailbox fenced: `JournalUnresolved` for an unwind
    /// out of the ledger's `request_id`, `begin` or `finish` around the
    /// transaction, and `CommandUnresolved` for one inside it, from the
    /// port, the prerequisites or the pacing.
    pub fn fence(&self) -> Option<DutyFailure> {
        self.fence.or(self.unwind_fence)
    }

    /// Managed `ReadSnapshot`: the contract's board identity first when it
    /// has one, then the thirteen snapshot fields in their fixed order, all
    /// within the snapshot timeout. A known-unsubmitted stop leaves the
    /// mailbox usable; anything unresolved fences it.
    pub fn read_duty(&mut self, ledger: &mut impl Ledger, pacing: &mut impl Pacing) -> DutyRead {
        let started = pacing.now();
        let snapshot_timeout = self.options.snapshot_timeout;
        let expired = |pacing: &mut dyn Pacing| pacing.now() - started >= snapshot_timeout;
        if let Some(expected) = self.contract.board_ssid() {
            // The reported EC family must match before any baseline or
            // pre-write snapshot can be accepted.
            let low = match self.read_field(Register::BOARD_SSID_LOW, ledger, pacing) {
                Ok(low) => low,
                Err(disposition) => return DutyRead::without_snapshot(disposition),
            };
            if expired(pacing) {
                return DutyRead::without_snapshot(Disposition::DefinitelyUnsubmitted);
            }
            let high = match self.read_field(Register::BOARD_SSID_HIGH, ledger, pacing) {
                Ok(high) => high,
                Err(disposition) => return DutyRead::without_snapshot(disposition),
            };
            let observed = u16::from(low) | u16::from(high) << 8;
            if observed != expected {
                // A changed family after any possible publication invalidates
                // ownership, including a confirmed pre-FE staging prefix.
                let disposition = if self.evidence.mutations_possibly_submitted != 0 {
                    self.set_fence(DutyFailure::StateChanged);
                    Disposition::Unresolved
                } else {
                    Disposition::DefinitelyUnsubmitted
                };
                return DutyRead {
                    board_ssid_mismatch: Some(observed),
                    ..DutyRead::without_snapshot(disposition)
                };
            }
        }
        let mut values = [0u8; SNAPSHOT_ORDER.len()];
        for (slot, register) in values.iter_mut().zip(SNAPSHOT_ORDER) {
            if expired(pacing) {
                return DutyRead::without_snapshot(Disposition::DefinitelyUnsubmitted);
            }
            match self.read_field(register, ledger, pacing) {
                Ok(value) => *slot = value,
                Err(disposition) => return DutyRead::without_snapshot(disposition),
            }
        }
        if expired(pacing) {
            return DutyRead::without_snapshot(Disposition::DefinitelyUnsubmitted);
        }
        let [
            selector,
            manual,
            override_flags,
            staged1,
            staged2,
            cycle,
            policy_command,
            actual1,
            actual2,
            tach1,
            tach2,
            policy_status,
            active_state,
        ] = values;
        let snapshot = Snapshot {
            controls: Controls {
                selector,
                manual,
                override_flags,
                staged1,
                staged2,
                cycle,
                policy_command,
                staged3: None,
            },
            actual1,
            actual2,
            tach1,
            tach2,
            policy_status,
            active_state,
            actual3: None,
            tach3: None,
        };
        DutyRead {
            disposition: Disposition::Confirmed,
            snapshot: Some(TimedSnapshot {
                started_timestamp: started,
                completed_timestamp: pacing.now(),
                snapshot,
            }),
            board_ssid_mismatch: None,
        }
    }

    /// One owned write of the Stop entry and its confirming read. The step
    /// bounds the changed bits; the caller computes an override byte from
    /// its confirmed checkpoint so every other bit is preserved.
    pub fn stop(
        &mut self,
        step: StopStep,
        ledger: &mut impl Ledger,
        pacing: &mut impl Pacing,
    ) -> WriteResult {
        self.write(step.field(), ledger, pacing)
    }

    /// One owned write of the Auto handback and its confirming read. Each
    /// byte is the caller's confirmed checkpoint value; the step only
    /// refuses a selector or override that would not hand back to Auto.
    pub fn auto(
        &mut self,
        step: AutoStep,
        ledger: &mut impl Ledger,
        pacing: &mut impl Pacing,
    ) -> WriteResult {
        self.write(step.field(), ledger, pacing)
    }

    /// Releases the port and returns how its handle closed. Dropping the
    /// mailbox instead releases it and discards that evidence.
    pub fn close(mut self) -> Release {
        match self.port.take() {
            Some(port) => port.release(),
            None => Release::Closed,
        }
    }

    /// Managed `WriteAndConfirm`'s disposition: unresolved once fenced,
    /// confirmed on success, otherwise known unsubmitted. An inadmissible
    /// step is refused before any record or I/O.
    fn write(
        &mut self,
        field: Option<(Register, u8)>,
        ledger: &mut impl Ledger,
        pacing: &mut impl Pacing,
    ) -> WriteResult {
        let Some((register, value)) = field else {
            return WriteResult {
                disposition: if self.fence().is_some() {
                    Disposition::Unresolved
                } else {
                    Disposition::DefinitelyUnsubmitted
                },
                transaction: Some(MailboxResult::unsubmitted(mailbox_failure::INVALID_REQUEST)),
            };
        };
        let transaction = self.transfer(register, Some(value), ledger, pacing);
        let disposition = match &transaction {
            _ if self.fence().is_some() => Disposition::Unresolved,
            Some(result) if result.success() => Disposition::Confirmed,
            _ => Disposition::DefinitelyUnsubmitted,
        };
        WriteResult {
            disposition,
            transaction,
        }
    }

    fn read_field(
        &mut self,
        register: Register,
        ledger: &mut impl Ledger,
        pacing: &mut impl Pacing,
    ) -> Result<u8, Disposition> {
        let result = self.transfer(register, None, ledger, pacing);
        if self.fence().is_some() {
            return Err(Disposition::Unresolved);
        }
        match result {
            Some(MailboxResult {
                failure: mailbox_failure::NONE,
                value: Some(value),
                ..
            }) => Ok(value),
            _ => Err(Disposition::DefinitelyUnsubmitted),
        }
    }

    /// Managed `Transfer`: one ledgered transaction. `None` when the
    /// mailbox is fenced or the ledger could not record its start.
    fn transfer(
        &mut self,
        register: Register,
        value: Option<u8>,
        ledger: &mut impl Ledger,
        pacing: &mut impl Pacing,
    ) -> Option<MailboxResult> {
        if self.fence().is_some() {
            return None;
        }
        let port = self.port.as_mut()?;
        // An unwind out of `request_id` or `begin` is a failed start record,
        // possibly a dangling one: managed draws the identifier inside its
        // `BeginTransfer` store.
        self.unwind_fence = Some(DutyFailure::JournalUnresolved);
        let start = MailboxRequest {
            id: ledger.request_id(),
            register,
            write_value: value,
        };
        match ledger.begin(&start) {
            Ok(true) => {}
            Ok(false) => {
                self.unwind_fence = None;
                return Some(MailboxResult::unsubmitted(mailbox_failure::DEADLINE));
            }
            Err(Raised) => {
                self.set_fence(DutyFailure::JournalUnresolved);
                self.unwind_fence = None;
                return None;
            }
        }
        // Managed `transferActive`: set until the result is recorded. Any
        // unwind inside the transaction (port, prerequisites or pacing)
        // leaves the command's outcome unknown.
        self.unwind_fence = Some(DutyFailure::CommandUnresolved);
        self.evidence.transfer_in_flight = true;
        let result = transaction::run(
            port,
            ledger,
            pacing,
            self.options.bounds,
            self.contract.board_ssid().is_some(),
            register,
            value,
        );
        self.evidence.record(&result, value.is_some());
        // Prerequisites refuse only with nothing submitted, so every
        // admission refusal is the session's soft refusal.
        let soft_refusal = result.failure == mailbox_failure::ADMISSION_REFUSED;
        let outcome = duty::transfer_outcome(&result, false, soft_refusal);
        // A failed result record is the first reason whatever the outcome,
        // as managed's `Store` fences before the deferred command fence; an
        // unwind out of `finish` is the same failure.
        self.unwind_fence = Some(DutyFailure::JournalUnresolved);
        if ledger.finish(&result, outcome).is_err() {
            self.set_fence(DutyFailure::JournalUnresolved);
        }
        if outcome == TransferOutcome::Unresolved {
            self.set_fence(DutyFailure::CommandUnresolved);
        }
        self.evidence.transfer_in_flight = false;
        self.unwind_fence = None;
        Some(result)
    }

    /// The first reason fences; later ones keep it.
    fn set_fence(&mut self, reason: DutyFailure) {
        self.fence.get_or_insert(reason);
    }
}

impl<P: BytePort> Drop for Mailbox<P> {
    fn drop(&mut self) {
        if let Some(port) = self.port.take() {
            // Implicit release discards the close evidence; `close` returns it.
            let _ = port.release();
        }
    }
}
