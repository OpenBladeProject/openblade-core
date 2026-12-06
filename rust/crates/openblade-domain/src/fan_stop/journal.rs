//! Managed `So6120DirectDutyJournal` (`OpenBlade.FanStop.Core/So6120DirectDutyJournal.cs`):
//! the durable record of one direct-duty operation.
//!
//! The file is `<store>\<operation N>\so6120-direct-duty.journal`: an
//! 11-byte header naming the format, then records, each its little-endian
//! length, its JSON body and the SHA-256 of the previous record's hash (32
//! zero bytes for the first) followed by the body. Format 1 is a fixed
//! two-fan target (the Service's owned Stop), format 2 an attended planned
//! trial and format 3 a fixed three-fan target.
//!
//! Every record must keep managed's order ([`apply`]): an intent before each
//! write, the write's transfer, its readback, then a checkpoint. A write
//! whose result is unresolved fences the journal, and a fenced journal
//! accepts only further fences. A journal is evidence, never authority:
//! inspection reports what the records establish and never resumes or
//! reconciles anything ([`Inspection::recovery`]).
//!
//! The host supplies the file through [`Files`]; this module holds the
//! format and the transitions.

mod apply;
pub mod json;
pub mod model;

pub use apply::{Phase, Refused, next_mutation, validate_result_bounds};
pub use model::*;

use super::reservation::OperationId as Guid;
use sha2::{Digest, Sha256};
use std::io;
use std::string::String;
use std::vec::Vec;

/// The journal's file name in its operation's run root.
pub const FILE_NAME: &str = "so6120-direct-duty.journal";
/// Managed `MaximumFileBytes`.
pub const MAXIMUM_FILE_BYTES: usize = 8 * 1024 * 1024;
/// Managed `MaximumRecordBytes`.
pub const MAXIMUM_RECORD_BYTES: usize = 256 * 1024;
/// Managed `MaximumRecords`.
pub const MAXIMUM_RECORDS: i64 = 4096;
/// The headers of formats 1, 2 and 3.
pub const HEADERS: [&[u8; 11]; 3] = [b"OBSO6120J1\n", b"OBSO6120J2\n", b"OBSO6120J3\n"];
const HEADER_BYTES: usize = 11;
const HASH_BYTES: usize = 32;

/// The header of `format`.
pub fn header(format: i32) -> &'static [u8; 11] {
    match format {
        1 => HEADERS[0],
        2 => HEADERS[1],
        _ => HEADERS[2],
    }
}

/// Managed `Hash`: SHA-256 over the previous hash and the body.
pub fn chain(previous: &[u8; 32], body: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(previous);
    hash.update(body);
    hash.finalize().into()
}

/// One framed record: its length, body and chained hash.
pub fn frame(previous: &[u8; 32], body: &[u8]) -> (Vec<u8>, [u8; 32]) {
    let hash = chain(previous, body);
    let mut bytes = Vec::with_capacity(body.len() + 4 + HASH_BYTES);
    bytes.extend_from_slice(&(body.len() as i32).to_le_bytes());
    bytes.extend_from_slice(body);
    bytes.extend_from_slice(&hash);
    (bytes, hash)
}

/// The journal file, as the host binds it to one operation's run root.
pub trait Files {
    /// Creates the file, refusing an existing one, with `header` durable.
    fn create_new(&self, header: &[u8]) -> io::Result<()>;
    /// Appends `bytes` durably. On an error any prefix of them may be
    /// durable.
    fn append(&self, bytes: &[u8]) -> io::Result<()>;
    /// Reads the file, at most `limit + 1` bytes of it.
    fn read(&self, limit: usize) -> io::Result<Vec<u8>>;
}

impl<T: Files + ?Sized> Files for &T {
    fn create_new(&self, header: &[u8]) -> io::Result<()> {
        (**self).create_new(header)
    }
    fn append(&self, bytes: &[u8]) -> io::Result<()> {
        (**self).append(bytes)
    }
    fn read(&self, limit: usize) -> io::Result<Vec<u8>> {
        (**self).read(limit)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Managed `So6120DirectDutyJournal` as a writer: one append at a time,
/// each durable before the state advances. Any failure, a refused record
/// included, leaves the journal unresolved: no later record is admitted,
/// and no fence or completion is invented for it.
#[derive(Debug)]
pub struct Journal<F: Files> {
    files: F,
    state: apply::State,
    digest: [u8; 32],
    length: usize,
    faulted: bool,
}

impl<F: Files> Journal<F> {
    /// Managed `Create`: a valid identity, the file created new with its
    /// header, then the binding record. A failure after creation keeps the
    /// file, which consumes its run root.
    pub fn create(files: F, identity: &Identity) -> io::Result<Self> {
        if !identity.is_valid() {
            return Err(invalid("Invalid or out-of-order SO6120 journal evidence."));
        }
        let format = identity.format();
        files.create_new(header(format))?;
        let mut journal = Self {
            files,
            state: apply::State {
                format,
                ..apply::State::default()
            },
            digest: [0; 32],
            length: HEADER_BYTES,
            faulted: false,
        };
        journal.append(Entry::Binding(identity.clone()))?;
        Ok(journal)
    }

    pub fn faulted(&self) -> bool {
        self.faulted
    }

    /// The records appended so far.
    pub fn records(&self) -> i64 {
        self.state.sequence
    }

    /// The file's durable length so far: its header and every framed record.
    /// An append is refused once it would pass [`MAXIMUM_FILE_BYTES`].
    pub fn bytes(&self) -> usize {
        self.length
    }

    pub fn files(&self) -> &F {
        &self.files
    }

    /// Managed `Append`: encode, decode a detached copy, apply, frame and
    /// write durably; only then does the state advance.
    pub fn append(&mut self, entry: Entry) -> io::Result<()> {
        if self.faulted {
            return Err(io::Error::other(
                "The journal outcome is unresolved; no further records are admitted.",
            ));
        }
        let result = self.append_core(&entry);
        if result.is_err() {
            self.faulted = true;
        }
        result
    }

    fn append_core(&mut self, entry: &Entry) -> io::Result<()> {
        if self.state.sequence >= MAXIMUM_RECORDS {
            return Err(invalid("Journal record limit reached."));
        }
        let sequence = self.state.sequence + 1;
        let body = json::encode(sequence, entry).into_bytes();
        if body.len() > MAXIMUM_RECORD_BYTES
            || self.length + body.len() + 4 + HASH_BYTES > MAXIMUM_FILE_BYTES
        {
            return Err(invalid("Journal size limit reached."));
        }
        let (decoded_sequence, decoded) =
            json::decode(&body).map_err(|_| invalid("Missing record payload."))?;
        let candidate = apply::apply(&self.state, decoded_sequence, &decoded)
            .map_err(|_| invalid("Invalid or out-of-order SO6120 journal evidence."))?;
        let (bytes, hash) = frame(&self.digest, &body);
        self.files.append(&bytes)?;
        self.state = candidate;
        self.digest = hash;
        self.length += bytes.len();
        Ok(())
    }
}

/// Managed `So6120JournalInspection`: diagnostic data, never a capability to
/// resume or reconcile.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Inspection {
    pub complete: bool,
    pub corrupt: bool,
    pub fenced: bool,
    pub unresolved_work: bool,
    pub permission_publication_possible: bool,
    pub permission_restored_confirmed: bool,
    pub records: i64,
    pub checkpoint_generation: Option<i64>,
    pub last_confirmed_controls: Option<Controls>,
    pub identity: Option<Identity>,
    pub format_version: i32,
}

/// What a later owner may conclude from a recorded journal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Recovery {
    /// Selector-first Auto, every owned field restored and completion all
    /// recorded: the guardian's completion check passes.
    Complete,
    /// Anything else. Only a person's read-only reconciliation resolves it;
    /// no record authorizes a resume, a replay or an alternate writer.
    ReadOnlyReconciliation,
}

impl Inspection {
    /// The guardian's completion check (`Program.cs`): complete, intact,
    /// unfenced and with no unresolved work.
    pub fn recovery(&self) -> Recovery {
        if self.complete && !self.corrupt && !self.fenced && !self.unresolved_work {
            Recovery::Complete
        } else {
            Recovery::ReadOnlyReconciliation
        }
    }

    /// Managed `PermissionExposureMayRemain`: the bit 6 permission may have
    /// been published and its restoration was not confirmed.
    pub fn permission_exposure_may_remain(&self) -> bool {
        self.permission_publication_possible && !self.permission_restored_confirmed
    }
}

/// Managed `Inspect` over the file's bytes.
pub fn inspect_bytes(bytes: &[u8]) -> Inspection {
    let mut recovered = apply::State::default();
    let corrupt = replay(bytes, &mut recovered).is_err();
    Inspection {
        complete: recovered.phase == Phase::Complete && !corrupt,
        corrupt,
        fenced: recovered.fenced,
        unresolved_work: corrupt || recovered.phase != Phase::Complete,
        permission_publication_possible: recovered.permission_possible || corrupt,
        permission_restored_confirmed: recovered.permission_restored && !corrupt,
        records: recovered.sequence,
        checkpoint_generation: recovered.checkpoint.as_ref().map(|c| c.generation),
        last_confirmed_controls: recovered.checkpoint.as_ref().map(|c| c.expected),
        identity: recovered.identity,
        format_version: recovered.format,
    }
}

/// Managed `Inspect`: a read failure is the host's error, as managed's
/// file errors escape its inspection.
pub fn inspect(files: &impl Files) -> io::Result<Inspection> {
    Ok(inspect_bytes(&files.read(MAXIMUM_FILE_BYTES)?))
}

/// Replays `bytes` into `recovered`, which keeps the last accepted state.
fn replay(bytes: &[u8], recovered: &mut apply::State) -> Result<(), Refused> {
    if bytes.len() < HEADER_BYTES || bytes.len() > MAXIMUM_FILE_BYTES {
        return Err(Refused);
    }
    let (head, mut rest) = bytes.split_at(HEADER_BYTES);
    recovered.format = match HEADERS.iter().position(|known| known.as_slice() == head) {
        Some(index) => index as i32 + 1,
        None => return Err(Refused),
    };
    let mut previous = [0u8; 32];
    while !rest.is_empty() {
        if recovered.sequence >= MAXIMUM_RECORDS || rest.len() < 4 {
            return Err(Refused);
        }
        let count = i32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]);
        rest = &rest[4..];
        let Ok(count) = usize::try_from(count) else {
            return Err(Refused);
        };
        if count == 0 || count > MAXIMUM_RECORD_BYTES || rest.len() < count + HASH_BYTES {
            return Err(Refused);
        }
        let (body, tail) = rest.split_at(count);
        let (expected, tail) = tail.split_at(HASH_BYTES);
        let actual = chain(&previous, body);
        if expected != actual {
            return Err(Refused);
        }
        let (sequence, entry) = json::decode(body).map_err(|_| Refused)?;
        *recovered = apply::apply(recovered, sequence, &entry)?;
        previous = actual;
        rest = tail;
    }
    if recovered.identity.is_none() || recovered.sequence == 0 {
        return Err(Refused);
    }
    Ok(())
}

/// The reviewed firmware contract evidence the Service's journal binds
/// (managed `FanStopModelContract`'s identities and digests).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractEvidence {
    pub device_identity: String,
    pub firmware_identity: String,
    pub contract_sha256: String,
    pub firmware_sha256: String,
}

fn service_boot_identity(service_pid: i32, service_start_utc_ticks: i64) -> String {
    std::format!("service:{service_pid}:{service_start_utc_ticks}")
}

impl Identity {
    /// Managed `So6120ServiceModelAdmission.CreateJournal`: the owned Stop's
    /// explicit Balanced zero-duty identity. `controller_session` is the
    /// fresh GUID managed generates for it.
    pub fn for_service(
        contract: &ContractEvidence,
        operation: Guid,
        controller_session: Guid,
        service_pid: i32,
        service_start_utc_ticks: i64,
    ) -> Self {
        Self {
            owner: Owner {
                operation_id: operation,
                device_identity: contract.device_identity.clone(),
                firmware_evidence: contract.firmware_identity.clone(),
                controller_session,
            },
            captured_profile: profile::BALANCED,
            requested_duty1: Some(0),
            requested_duty2: Some(0),
            device_evidence_sha256: contract.contract_sha256.clone(),
            firmware_evidence_sha256: contract.firmware_sha256.clone(),
            consent_id: operation,
            consent_sha256: contract.contract_sha256.clone(),
            boot_identity: service_boot_identity(service_pid, service_start_utc_ticks),
            requested_duty3: None,
        }
    }

    /// Managed `MatchesJournal` past its catalog check, which stays the
    /// host's: a journal is evidence for this owner, never a way to choose
    /// a model.
    pub fn matches_service(
        &self,
        contract: &ContractEvidence,
        service_pid: i32,
        service_start_utc_ticks: i64,
    ) -> bool {
        self.owner.operation_id != Guid::EMPTY
            && self.owner.controller_session != Guid::EMPTY
            && self.owner.device_identity == contract.device_identity
            && self.owner.firmware_evidence == contract.firmware_identity
            && self.device_evidence_sha256 == contract.contract_sha256
            && self.firmware_evidence_sha256 == contract.firmware_sha256
            && self.consent_id == self.owner.operation_id
            && self.consent_sha256 == contract.contract_sha256
            && self.boot_identity == service_boot_identity(service_pid, service_start_utc_ticks)
            && self.captured_profile == profile::BALANCED
            && self.requested_duty1 == Some(0)
            && self.requested_duty2 == Some(0)
            && self.requested_duty3.is_none()
    }

    /// Managed `CreateForOwnedStop`'s identity check: Balanced, zero duty.
    pub fn is_owned_stop(&self) -> bool {
        self.captured_profile == profile::BALANCED
            && self.requested_duty1 == Some(0)
            && self.requested_duty2 == Some(0)
    }
}
