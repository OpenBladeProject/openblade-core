//! Managed `FirmwareQueryDiagnostics`: the bounded, process-lifetime record of
//! the typed firmware getters this Service sends, which a diagnostic export
//! writes as `firmware-queries.json`.
//!
//! Observation only. A Reader reports each getter it was already sending
//! (`exchange::QueryLog`); recording sends nothing and changes no order,
//! timing, transaction ID, seal or result. An observation whose record is
//! held elsewhere is lost rather than waited for. Failures stay until the
//! Service restarts: neither a later success nor a retired Reader clears them.
//!
//! The record has one slot for each getter of the closed catalog (`getters`),
//! as managed's `CanRecord` bounds its own. A command outside it, such as the
//! 00/86 layout query or any setter, has no slot and leaves no trace.

use std::{
    sync::{Mutex, MutexGuard, PoisonError, TryLockError},
    time::SystemTime,
};

use openblade_protocol::ProtocolValidationFailure;

mod exchange;
mod getters;
#[cfg(test)]
pub(crate) mod tests;

pub(super) use exchange::QueryLog;
use getters::{GETTERS, Getter};

/// The most reply bytes a cataloged getter returns.
const MAXIMUM_PAYLOAD: usize = 4;

/// Managed `FirmwareQueryOutcome`. The variants of this and the next two
/// enums are named as managed writes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Succeeded,
    ExchangeFailed,
    UnrecognizedValue,
    ModelAdmissionRejected,
    ContentRejected,
}

/// The managed `HidSessionFailureKind` values a native exchange ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailureKind {
    Canceled,
    Timeout,
    NativeIoFailure,
    ProtocolFailure,
}

/// The managed `HidSessionFailurePhase` values a native exchange ends in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    SetSubmit,
    SetCompletion,
    GetSubmit,
    GetCompletion,
    ProtocolValidation,
}

/// The payload of a reply whose envelope, correlation, status and length
/// passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Payload {
    bytes: [u8; MAXIMUM_PAYLOAD],
    length: usize,
}

impl Payload {
    /// `None` for more bytes than a cataloged getter returns.
    fn new(payload: &[u8]) -> Option<Self> {
        let mut bytes = [0; MAXIMUM_PAYLOAD];
        bytes.get_mut(..payload.len())?.copy_from_slice(payload);
        Some(Self {
            bytes,
            length: payload.len(),
        })
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.length]
    }
}

/// How one getter exchange failed (managed `HidSessionFailureDiagnostic`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fault {
    pub(crate) kind: FailureKind,
    /// `None` when nothing was submitted.
    pub(crate) phase: Option<Phase>,
    pub(crate) validation: Option<ProtocolValidationFailure>,
    pub(crate) win32_error: Option<i32>,
    pub(crate) transferred: Option<usize>,
    /// The reply's status byte, only when that status is the fault.
    pub(crate) status: Option<u8>,
}

/// What one exchange ended with, before the record numbers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ended {
    outcome: Outcome,
    fault: Option<Fault>,
    payload: Option<Payload>,
}

/// Managed `FirmwareQueryObservation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Observation {
    pub(crate) id: u64,
    pub(crate) at: SystemTime,
    pub(crate) outcome: Outcome,
    pub(crate) fault: Option<Fault>,
    pub(crate) payload: Option<Payload>,
}

impl Observation {
    fn has_response(&self) -> bool {
        self.payload.is_some() || self.fault.is_some_and(|fault| fault.status.is_some())
    }
}

/// Managed `FirmwareQueryDiagnostic`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    pub(crate) class: u8,
    pub(crate) command: u8,
    pub(crate) request: &'static [u8],
    pub(crate) observations: u64,
    pub(crate) failures: u64,
    pub(crate) latest: Observation,
    pub(crate) first_failure: Option<Observation>,
    pub(crate) last_failure: Option<Observation>,
    pub(crate) last_response_failure: Option<Observation>,
}

impl Entry {
    fn new(getter: &Getter, latest: Observation) -> Self {
        Self {
            class: getter.class,
            command: getter.command,
            request: getter.request,
            observations: 0,
            failures: 0,
            latest,
            first_failure: None,
            last_failure: None,
            last_response_failure: None,
        }
    }

    /// Managed `AddFailure`. Only the latest observation is added, so the
    /// first failure stays first and `failure` is the last.
    fn add_failure(&mut self, failure: Observation) {
        self.failures += 1;
        self.first_failure.get_or_insert(failure);
        self.last_failure = Some(failure);
        if failure.has_response() {
            self.last_response_failure = Some(failure);
        }
    }
}

struct State {
    last_id: u64,
    // In `GETTERS` order.
    entries: [Option<Entry>; GETTERS.len()],
}

/// One record. The Service has one ([`PROCESS`]).
pub(crate) struct Record(Mutex<State>);

/// Managed `FirmwareQueryDiagnostics.Process`.
pub(crate) static PROCESS: Record = Record::new();

#[cfg(test)]
impl Default for Record {
    fn default() -> Self {
        Self::new()
    }
}

impl Record {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(State {
            last_id: 0,
            entries: [None; GETTERS.len()],
        }))
    }

    /// Every getter's entry, in managed's order: command, then request. It
    /// copies them, so an exchange loses at most what ends meanwhile.
    pub(crate) fn snapshot(&self) -> Vec<Entry> {
        let entries = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries;
        entries.into_iter().flatten().collect()
    }

    /// The state, unless another thread holds it now. A panic leaves nothing
    /// half written that matters more than the evidence, so a poisoned lock
    /// still records.
    fn state(&self) -> Option<MutexGuard<'_, State>> {
        match self.0.try_lock() {
            Ok(state) => Some(state),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// Managed `Record`: the observation's ID, or `None` when it was lost.
    fn add(&self, getter: usize, ended: Ended, at: SystemTime) -> Option<u64> {
        let mut state = self.state()?;
        state.last_id += 1;
        let observation = Observation {
            id: state.last_id,
            at,
            outcome: ended.outcome,
            fault: ended.fault,
            payload: ended.payload,
        };
        let entry =
            state.entries[getter].get_or_insert_with(|| Entry::new(&GETTERS[getter], observation));
        entry.observations += 1;
        entry.latest = observation;
        if observation.outcome != Outcome::Succeeded {
            entry.add_failure(observation);
        }
        Some(observation.id)
    }

    /// Managed `RecordRejection` for the replies one decision read together,
    /// as (getter, observation ID): each is its getter's latest observation.
    /// Unless every one succeeded and is still held, none is rejected.
    fn reject(&self, replies: &[(usize, Option<u64>)], outcome: Outcome) {
        let Some(mut state) = self.state() else {
            return;
        };
        let succeeded = replies.iter().all(|&(getter, id)| {
            state.entries[getter].is_some_and(|entry| {
                Some(entry.latest.id) == id && entry.latest.outcome == Outcome::Succeeded
            })
        });
        if !succeeded {
            return;
        }
        for &(getter, _) in replies {
            if let Some(entry) = &mut state.entries[getter] {
                entry.latest.outcome = outcome;
                entry.add_failure(entry.latest);
            }
        }
    }
}
