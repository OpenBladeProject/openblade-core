//! The owner's side of managed `FanStopGuardianStore`
//! (`OpenBlade.Service/FanStopGuardianTransport.cs` 126-224): the run's
//! reservation, read afresh, and its one terminal result,
//! `<store>\{N}\owner-result.json`, created new.
//!
//! The Service alone archives the reservation, after it independently
//! observes the owner's exit and reads this result back.
//! Its [`exception`] names are the Service client's too.
#![cfg_attr(
    not(feature = "service-fan-stop-guardian-host-v1"),
    allow(dead_code, reason = "the client shares the exception names only")
)]

use openblade_domain::fan_stop::guardian::Snapshot;
use openblade_domain::fan_stop::reservation::{MAXIMUM_BYTES, OperationId, Reservation};
use std::io;

/// The result's name in the run root.
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub use openblade_domain::fan_stop::reservation::OWNER_RESULT;

/// The store's files the owner touches. The host pins and verifies each
/// path (managed `VerifyProtectedPath`).
pub trait RunFiles {
    /// Verifies and reads `pending.json`, at most `limit + 1` bytes.
    fn read_pending(&self, limit: usize) -> io::Result<Vec<u8>>;
    /// Creates `operation`'s run root when it is missing, then verifies it.
    fn create_run_root(&self, operation: OperationId) -> io::Result<()>;
    /// Creates [`OWNER_RESULT`] in the run root with `bytes`, durably,
    /// refusing an existing entry (`FileMode.CreateNew`, write-through).
    fn create_owner_result(&self, operation: OperationId, bytes: &[u8]) -> io::Result<()>;
}

/// Managed `ReadReservation`.
pub fn read_reservation(files: &impl RunFiles, operation: OperationId) -> io::Result<Reservation> {
    Reservation::decode(&files.read_pending(MAXIMUM_BYTES)?, operation)
}

/// Managed `RecordOwnerResult`: the reservation must still name this run,
/// and only a terminal result the owner has not claimed to exit is
/// recorded, once. A second record collides with the first.
pub fn record_owner_result(files: &impl RunFiles, result: &Snapshot) -> io::Result<()> {
    read_reservation(files, result.operation)?;
    if result.owner_exited || !result.terminal() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Only the owner's terminal result may be recorded here.",
        ));
    }
    files.create_run_root(result.operation)?;
    files.create_owner_result(result.operation, &result.encode())
}

/// The managed exception type a store failure surfaces as, for the
/// owner's failure text.
pub fn exception(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::InvalidData => "InvalidDataException",
        io::ErrorKind::NotFound => "FileNotFoundException",
        io::ErrorKind::PermissionDenied => "UnauthorizedAccessException",
        _ => "IOException",
    }
}

/// The owner records through the same store its host re-reads the
/// reservation from.
impl<T: RunFiles + ?Sized> RunFiles for std::rc::Rc<T> {
    fn read_pending(&self, limit: usize) -> io::Result<Vec<u8>> {
        (**self).read_pending(limit)
    }
    fn create_run_root(&self, operation: OperationId) -> io::Result<()> {
        (**self).create_run_root(operation)
    }
    fn create_owner_result(&self, operation: OperationId, bytes: &[u8]) -> io::Result<()> {
        (**self).create_owner_result(operation, bytes)
    }
}
