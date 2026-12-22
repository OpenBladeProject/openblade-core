//! One pad exchange, C# `WindowsRazerHidSession` as the pad's provider
//! composes it: a fresh Strict guard check, the caller's admission as the last
//! step before the setter, the set, a 30 ms settle, the get, and the typed
//! reply rule. Anything that goes wrong from the set on poisons the session,
//! so nothing is ever sent over a handle whose last exchange is unknown.
use super::Cancel;
use openblade_protocol::{
    RazerReport, ReportPayload,
    cooling_pad::{Command, ProtocolValidationFailure},
};
use std::{
    fmt::Write as _,
    time::{Duration, Instant},
};

/// Managed's exchange deadline, the guard check included.
const EXCHANGE_BUDGET: Duration = Duration::from_secs(3);
/// The reviewed settle time between the set and the get.
const SETTLE: Duration = Duration::from_millis(30);
/// `DeviceStateContentRejection.MaximumRejectedPayloadBytes`.
const MAXIMUM_REJECTED_BYTES: usize = 16;

/// `HidSessionFailureKind`, whose names are part of the message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    IdentityBlocked,
    ConflictBlocked,
    ConflictDetectionFailed,
    Canceled,
    Poisoned,
    Disposed,
    Timeout,
    NativeIoFailure,
    ProtocolFailure,
}

/// A failed exchange with the diagnostics its message names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Refusal {
    pub(crate) kind: Kind,
    details: Vec<String>,
}

impl Refusal {
    pub(crate) fn new(kind: Kind) -> Self {
        Self {
            kind,
            details: Vec::new(),
        }
    }

    fn at(kind: Kind, phase: &str) -> Self {
        Self {
            kind,
            details: vec![phase.to_owned()],
        }
    }

    fn win32(mut self, error: Option<i32>) -> Self {
        self.details
            .extend(error.map(|error| format!("Win32 {error}")));
        self
    }

    /// `SourceBackedCoolingPadDevice.DescribeFailure`: the failing command
    /// and the session's own classification. Only a correlated reply whose
    /// content the reviewed decoder rejected keeps its bounded bytes.
    pub(crate) fn describe(&self, command: &Command) -> String {
        let (class, id) = command.code();
        let mut text = format!(
            "Cooling-pad operation failed: {:?} ({class:02X}/{id:02X}",
            self.kind
        );
        for detail in &self.details {
            let _ = write!(text, ", {detail}");
        }
        text.push_str(").");
        text
    }
}

/// `CoolingPadAccessGuard.Check` over fresh process, service and identity
/// scans.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Guard {
    Clear,
    Conflict,
    DetectionFailed,
}

/// How one feature IOCTL ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum End<T> {
    Done(T),
    /// Windows or the driver refused it, with whether the request was already
    /// pending then.
    Failed {
        pending: bool,
        error: Option<i32>,
    },
    /// The deadline passed. The request may still complete.
    Expired,
}

/// The pad's 91-byte feature reports, report ID zero first.
pub(crate) trait FeatureIo {
    fn set(&mut self, report: &RazerReport, deadline: Instant) -> End<()>;
    /// The transferred length and the buffer.
    fn get(&mut self, deadline: Instant) -> End<(usize, [u8; REPORT])>;
    fn settle(&mut self, duration: Duration);
}

/// Report ID and the 90-byte report.
pub(crate) const REPORT: usize = openblade_protocol::REPORT_LENGTH + 1;

pub(crate) trait Session {
    /// False once the session retired itself. Its later exchanges fail
    /// without reaching the pad.
    fn healthy(&self) -> bool;

    /// One exchange. `admission` is a setter's own, checked after the guard
    /// and directly before the set; false submits nothing. With `set_only` the
    /// completed set is the result.
    fn execute(
        &mut self,
        command: &Command,
        admission: Option<&dyn Fn() -> bool>,
        set_only: bool,
        cancel: &Cancel,
    ) -> Result<Option<ReportPayload>, Refusal>;
}

pub(crate) struct Exchange<I, G> {
    io: I,
    guard: G,
    poisoned: bool,
}

impl<I: FeatureIo, G: FnMut() -> Guard> Exchange<I, G> {
    pub(crate) fn new(io: I, guard: G) -> Self {
        Self {
            io,
            guard,
            poisoned: false,
        }
    }

    fn poison<T>(&mut self, refusal: Refusal) -> Result<T, Refusal> {
        self.poisoned = true;
        Err(refusal)
    }
}

/// `ClassifyCancellation`.
fn ended(cancel: &Cancel, deadline: Instant) -> Option<Kind> {
    if cancel.requested() {
        Some(Kind::Canceled)
    } else {
        (Instant::now() >= deadline).then_some(Kind::Timeout)
    }
}

impl<I: FeatureIo, G: FnMut() -> Guard> Session for Exchange<I, G> {
    fn healthy(&self) -> bool {
        !self.poisoned
    }

    fn execute(
        &mut self,
        command: &Command,
        admission: Option<&dyn Fn() -> bool>,
        set_only: bool,
        cancel: &Cancel,
    ) -> Result<Option<ReportPayload>, Refusal> {
        if self.poisoned {
            return Err(Refusal::new(Kind::Poisoned));
        }
        let deadline = Instant::now() + EXCHANGE_BUDGET;
        if let Some(kind) = ended(cancel, deadline) {
            return Err(Refusal::new(kind));
        }
        match (self.guard)() {
            Guard::Clear => {}
            Guard::Conflict => return Err(Refusal::at(Kind::ConflictBlocked, "Guard")),
            Guard::DetectionFailed => {
                return Err(Refusal::at(Kind::ConflictDetectionFailed, "Guard"));
            }
        }
        if let Some(kind) = ended(cancel, deadline) {
            return Err(Refusal::new(kind));
        }
        if admission.is_some_and(|admitted| !admitted()) {
            return Err(Refusal::at(Kind::ConflictBlocked, "Guard"));
        }

        // From here on the pad may have the request.
        match self.io.set(command.request(), deadline) {
            End::Done(()) => {}
            End::Failed { pending, error } => {
                let phase = if pending {
                    "SetCompletion"
                } else {
                    "SetSubmit"
                };
                return self.poison(Refusal::at(Kind::NativeIoFailure, phase).win32(error));
            }
            End::Expired => return self.poison(Refusal::at(Kind::Timeout, "SetCompletion")),
        }
        if let Some(kind) = ended(cancel, deadline) {
            return self.poison(Refusal::at(kind, "SetCompletion"));
        }
        if set_only {
            return Ok(None);
        }
        self.io.settle(SETTLE);
        if let Some(kind) = ended(cancel, deadline) {
            return self.poison(Refusal::at(kind, "SetCompletion"));
        }
        let (transferred, buffer) = match self.io.get(deadline) {
            End::Done(reply) => reply,
            End::Failed { pending, error } => {
                let phase = if pending {
                    "GetCompletion"
                } else {
                    "GetSubmit"
                };
                return self.poison(Refusal::at(Kind::NativeIoFailure, phase).win32(error));
            }
            End::Expired => return self.poison(Refusal::at(Kind::Timeout, "GetCompletion")),
        };
        // `IsCompleteGetFeatureReport`: Windows may leave the zero report ID
        // out of the transferred length.
        if transferred != REPORT && !(transferred == REPORT - 1 && buffer[0] == 0) {
            return self.poison(Refusal::at(Kind::NativeIoFailure, "GetCompletion"));
        }
        if cancel.requested() {
            return self.poison(Refusal::at(Kind::Canceled, "GetCompletion"));
        }
        let mut refusal = Refusal::at(Kind::ProtocolFailure, "ProtocolValidation");
        if buffer[0] != 0 {
            refusal.details.push("ReportId".to_owned());
            return self.poison(refusal);
        }
        let reply = &buffer[1..];
        match command.validate(reply) {
            Ok(payload) => Ok(Some(payload)),
            Err(fault) => {
                refusal.details.push(format!("{:?}", fault.failure));
                if let Some(rejected) = fault.rejected {
                    refusal
                        .details
                        .push(format!("payload {}", hex(rejected.as_slice())));
                }
                // Managed records the raw status of its reviewed queries only;
                // of the pad's that is 00/84.
                if fault.failure == ProtocolValidationFailure::Status
                    && command.code() == (0x00, 0x84)
                {
                    refusal.details.push(format!("status 0x{:02X}", reply[0]));
                }
                self.poison(refusal)
            }
        }
    }
}

/// `DeviceStateContentRejection.FormatPayload`.
fn hex(payload: &[u8]) -> String {
    if payload.is_empty() {
        return "(empty)".to_owned();
    }
    let mut text = payload
        .iter()
        .take(MAXIMUM_REJECTED_BYTES)
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(" ");
    if payload.len() > MAXIMUM_REJECTED_BYTES {
        text.push_str(" ...");
    }
    text
}

#[cfg(test)]
mod tests;
