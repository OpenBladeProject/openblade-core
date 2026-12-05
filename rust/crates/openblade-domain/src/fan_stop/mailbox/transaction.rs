//! Managed `So6120HostMailboxTransaction`: one bank-zero, one-byte A0 read,
//! or an A1 write and its distinct confirming A0, over the typed byte port.
//!
//! Each transfer prepares under the session's admission, checks the mailbox
//! idle, stages a fresh status, the descriptor and any payload, rereads them
//! before and after the publication admission, publishes the command last,
//! polls for its clear within one shared deadline, and requires fresh success
//! status and an unchanged descriptor before it counts as completed. A
//! failure stops at once: no cleanup write, retry or alternate command. The
//! ledger counts a command as possibly submitted from the moment its publish
//! byte may have reached the device.

use super::{BytePort, Interrupt, MailboxField, Pacing, PortRaised, Prerequisites};
use crate::fan_stop::journal::{
    MailboxRequest, MailboxResult, PortObservation, PortResult, Register,
    mailbox_failure as failure, port_effect, port_operation,
};
use core::time::Duration;
use std::string::String;
use std::vec::Vec;

/// .NET `TimeSpan.TicksPerMillisecond`.
const TICKS_PER_MILLISECOND: i64 = 10_000;
/// The transaction's managed upper bound on its timeout: five seconds.
const MAX_TIMEOUT: i64 = 5_000 * TICKS_PER_MILLISECOND;
/// The command byte's success status after completion.
const COMPLETED: u8 = 0x80;

/// One transaction's validated deadline and poll ledger bound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Bounds {
    timeout: i64,
    max_polls: i32,
    poll_interval_ms: i64,
}

impl Bounds {
    /// Managed constructor checks: a timeout in (0, 5 s] and 1..=1000 polls.
    /// The poll interval budgets the poll ledger across the deadline.
    pub(super) const fn new(timeout: i64, max_polls: i32) -> Option<Self> {
        if timeout <= 0 || timeout > MAX_TIMEOUT || max_polls < 1 || max_polls > 1000 {
            return None;
        }
        let per_poll = TICKS_PER_MILLISECOND * max_polls as i64;
        Some(Self {
            timeout,
            max_polls,
            poll_interval_ms: (timeout + per_poll - 1) / per_poll,
        })
    }

    pub(super) const fn timeout(&self) -> Duration {
        Duration::from_nanos(self.timeout.unsigned_abs() * 100)
    }

    pub(super) const fn poll_interval(&self) -> Duration {
        Duration::from_millis(self.poll_interval_ms.unsigned_abs())
    }
}

/// Managed `Readable`: the typed fields a transaction may read.
const fn readable(register: Register) -> bool {
    matches!(
        register,
        Register::ACTIVE_STATE
            | Register::TACHOMETER1
            | Register::TACHOMETER2
            | Register::POLICY_COMMAND
            | Register::POLICY_STATUS
            | Register::SELECTOR
            | Register::MANUAL
            | Register::ACTUAL_DUTY1
            | Register::ACTUAL_DUTY2
            | Register::CYCLE
            | Register::STAGED_DUTY1
            | Register::STAGED_DUTY2
            | Register::OVERRIDE
            | Register::BOARD_SSID_LOW
            | Register::BOARD_SSID_HIGH
    )
}

/// Managed `Writable`. The facade narrows this to the owned Stop and Auto
/// fields; the transaction keeps managed's own allowlist as a second gate.
const fn writable(register: Register) -> bool {
    matches!(
        register,
        Register::SELECTOR
            | Register::MANUAL
            | Register::OVERRIDE
            | Register::STAGED_DUTY1
            | Register::STAGED_DUTY2
    )
}

/// Runs one transaction: a read when `value` is `None`, otherwise a write
/// and its confirming read. Board-identity reads need `allow_board_identity`.
pub(super) fn run(
    port: &mut impl BytePort,
    prerequisites: &mut impl Prerequisites,
    pacing: &mut impl Pacing,
    bounds: Bounds,
    allow_board_identity: bool,
    register: Register,
    value: Option<u8>,
) -> MailboxResult {
    let start = pacing.now();
    if !readable(register) || value.is_some() && !writable(register) {
        return MailboxResult::unsubmitted(failure::INVALID_REQUEST);
    }
    if !allow_board_identity
        && matches!(
            register,
            Register::BOARD_SSID_LOW | Register::BOARD_SSID_HIGH
        )
    {
        return MailboxResult::unsubmitted(failure::INVALID_REQUEST);
    }
    let id = prerequisites.request_id();
    let mut transaction = Transaction {
        port,
        prerequisites,
        pacing,
        bounds,
        start,
        request: MailboxRequest {
            id,
            register,
            write_value: value,
        },
        phase: "prepare",
        observations: Vec::new(),
        possibly_submitted: 0,
        completed: 0,
        write_completed: false,
    };
    let outcome = transaction.execute(register, value);
    let (failure, value) = match outcome {
        Ok(observed) => (failure::NONE, observed),
        Err(failure) => (failure, None),
    };
    MailboxResult {
        failure,
        value,
        commands_possibly_submitted: transaction.possibly_submitted,
        commands_completed: transaction.completed,
        write_handler_completed: transaction.write_completed,
        operations: transaction.observations,
    }
}

/// A stopped transaction's `So6120MailboxFailure` wire value.
type Stopped = i32;

enum Operation {
    Select(MailboxField),
    Read,
    Write(u8),
}

struct Transaction<'a, P, Q, T> {
    port: &'a mut P,
    prerequisites: &'a mut Q,
    pacing: &'a mut T,
    bounds: Bounds,
    start: i64,
    request: MailboxRequest,
    phase: &'static str,
    observations: Vec<PortObservation>,
    possibly_submitted: i32,
    completed: i32,
    write_completed: bool,
}

const fn interrupted(interrupt: Interrupt) -> Stopped {
    match interrupt {
        Interrupt::Cancelled => failure::CANCELLED,
        Interrupt::Raised => failure::BOUNDARY_FAILURE,
    }
}

impl<P: BytePort, Q: Prerequisites, T: Pacing> Transaction<'_, P, Q, T> {
    fn execute(&mut self, register: Register, value: Option<u8>) -> Result<Option<u8>, Stopped> {
        let mut observed = self.transfer()?;
        if let Some(value) = value {
            self.write_completed = true;
            // A distinct request, descriptor, status reset and command. Never
            // accept the staged payload or a cached value as confirmation.
            self.request = MailboxRequest {
                id: self.prerequisites.request_id(),
                register,
                write_value: None,
            };
            observed = self.transfer()?;
            if observed != Some(value) {
                return Err(failure::CONFIRMATION_MISMATCH);
            }
        }
        self.check()?;
        Ok(observed)
    }

    /// Managed `Check`: cancellation first, then the shared deadline.
    /// Returns the remaining budget in ticks.
    fn check(&mut self) -> Result<i64, Stopped> {
        if self.pacing.cancelled() {
            return Err(failure::CANCELLED);
        }
        let remaining = self.bounds.timeout - (self.pacing.now() - self.start);
        if remaining <= 0 {
            return Err(failure::DEADLINE);
        }
        Ok(remaining)
    }

    /// Managed `Operation`: one port call, recorded whatever it returned.
    fn operation(&mut self, operation: Operation, publishes: bool) -> Result<u8, Stopped> {
        let remaining = self.check()?;
        let budget = Duration::from_nanos(remaining.unsigned_abs() * 100);
        let (kind, argument, returned) = match operation {
            Operation::Select(field) => (
                port_operation::SELECT_INDEX,
                Some(field.index()),
                self.port.select(field, budget),
            ),
            Operation::Read => (port_operation::READ_DATA, None, self.port.read(budget)),
            Operation::Write(value) => (
                port_operation::WRITE_DATA,
                Some(value),
                self.port.write(value, budget),
            ),
        };
        let result = match returned {
            Ok(result) => result,
            Err(PortRaised {
                cancellation,
                type_name,
            }) => {
                // Once the boundary was entered, a raised call cannot prove
                // no execution, including cancellation raised by an adapter.
                if publishes {
                    self.possibly_submitted += 1;
                }
                self.record(kind, argument, None, Some(type_name));
                return Err(if cancellation {
                    failure::CANCELLED
                } else {
                    failure::PORT_FAILURE
                });
            }
        };
        self.record(kind, argument, Some(result), None);
        if publishes && (result.succeeded || result.effect != port_effect::NOT_PERFORMED) {
            self.possibly_submitted += 1;
        }
        self.check()?;
        if !result.succeeded
            || result.effect != port_effect::PERFORMED
            || kind == port_operation::READ_DATA && result.bytes_returned != 1
        {
            return Err(failure::PORT_FAILURE);
        }
        Ok(result.value)
    }

    fn record(
        &mut self,
        operation: i32,
        argument: Option<u8>,
        result: Option<PortResult>,
        exception_type: Option<String>,
    ) {
        self.observations.push(PortObservation {
            request_id: self.request.id,
            phase: self.phase.into(),
            operation,
            argument,
            result,
            exception_type,
        });
    }

    fn read_mailbox(&mut self, field: MailboxField) -> Result<u8, Stopped> {
        self.operation(Operation::Select(field), false)?;
        self.operation(Operation::Read, false)
    }

    fn write_mailbox(
        &mut self,
        field: MailboxField,
        data: u8,
        publishes: bool,
    ) -> Result<(), Stopped> {
        self.operation(Operation::Select(field), false)?;
        self.operation(Operation::Write(data), publishes)?;
        Ok(())
    }

    /// Managed `Descriptor`: bank zero, the request's field, one byte, read
    /// in that order and stopping at the first difference.
    fn descriptor(&mut self) -> Result<(), Stopped> {
        if self.read_mailbox(MailboxField::Bank)? != 0
            || self.read_mailbox(MailboxField::Register)? != self.request.register.0
            || self.read_mailbox(MailboxField::Count)? != 1
        {
            return Err(failure::DESCRIPTOR_CHANGED);
        }
        Ok(())
    }

    /// The fresh status and idle command byte required before publication.
    fn ready(&mut self) -> Result<(), Stopped> {
        if self.read_mailbox(MailboxField::Status)? != 0 {
            return Err(failure::STATUS_REJECTED);
        }
        if self.read_mailbox(MailboxField::Command)? != 0 {
            return Err(failure::BUSY);
        }
        Ok(())
    }

    /// Managed `Transfer` for the current request.
    fn transfer(&mut self) -> Result<Option<u8>, Stopped> {
        let command = self.request.command();
        let payload = self.request.write_value;
        self.phase = "prepare";
        self.check()?;
        if !self
            .prerequisites
            .prepare(&self.request)
            .map_err(interrupted)?
        {
            return Err(failure::ADMISSION_REFUSED);
        }
        self.check()?;
        self.phase = "idle";
        if self.read_mailbox(MailboxField::Command)? != 0 {
            return Err(failure::BUSY);
        }
        self.phase = "stage";
        // The shared result field is cleared before publication. This is
        // freshness, not an ownership token.
        self.write_mailbox(MailboxField::Status, 0, false)?;
        self.write_mailbox(MailboxField::Bank, 0, false)?;
        self.write_mailbox(MailboxField::Register, self.request.register.0, false)?;
        self.write_mailbox(MailboxField::Count, 1, false)?;
        if let Some(data) = payload {
            self.write_mailbox(MailboxField::Data, data, false)?;
        }
        self.phase = "pre-publication";
        self.descriptor()?;
        self.ready()?;
        self.check()?;
        if !self
            .prerequisites
            .admit_publication(&self.request)
            .map_err(interrupted)?
        {
            return Err(failure::ADMISSION_REFUSED);
        }
        self.check()?;
        // Admission can perform durable I/O and host checks. Revalidate the
        // live fields afterwards, including the payload the command samples.
        self.phase = "post-admission";
        self.descriptor()?;
        self.ready()?;
        if let Some(expected) = payload
            && self.read_mailbox(MailboxField::Data)? != expected
        {
            return Err(failure::DESCRIPTOR_CHANGED);
        }
        self.phase = "publish";
        self.write_mailbox(MailboxField::Command, command, true)?;
        self.phase = "poll";
        let mut finished = false;
        for _ in 0..self.bounds.max_polls {
            let observed = self.read_mailbox(MailboxField::Command)?;
            if observed == 0 {
                finished = true;
                break;
            }
            if observed != command {
                return Err(failure::COMMAND_CHANGED);
            }
            // Budget the poll ledger across the shared deadline, and pace
            // even the last pending poll so the cap cannot end a burst early.
            let remaining_ms = (self.check()? + TICKS_PER_MILLISECOND - 1) / TICKS_PER_MILLISECOND;
            let wait_ms = self.bounds.poll_interval_ms.min(remaining_ms);
            self.pacing
                .wait(Duration::from_millis(wait_ms.unsigned_abs()))
                .map_err(interrupted)?;
            self.check()?;
        }
        if !finished {
            return Err(failure::POLL_LIMIT);
        }
        self.phase = "completion";
        if self.read_mailbox(MailboxField::Status)? != COMPLETED {
            return Err(failure::STATUS_REJECTED);
        }
        self.descriptor()?;
        let response = match payload {
            Some(_) => None,
            None => Some(self.read_mailbox(MailboxField::Data)?),
        };
        self.completed += 1;
        Ok(response)
    }
}
