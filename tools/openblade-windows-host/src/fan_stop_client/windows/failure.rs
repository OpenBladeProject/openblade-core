//! The managed exception type a client failure surfaces as, for managed's
//! `Guardian channel failed ({type}).` (`WindowsFanStopGuardianClient.cs`
//! 203-208).

use openblade_domain::fan_stop::guardian::Refusal;
use std::io;

/// A failure that surfaces as a particular managed exception type.
#[derive(Debug)]
struct Named {
    exception: &'static str,
    message: &'static str,
}

impl core::fmt::Display for Named {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for Named {}

/// An error of `kind` that surfaces as `exception`.
pub(super) fn named(
    kind: io::ErrorKind,
    exception: &'static str,
    message: &'static str,
) -> io::Error {
    io::Error::new(kind, Named { exception, message })
}

/// The type an error surfaces as: a named one's own, a wire refusal's,
/// else its kind's.
pub(super) fn exception(error: &io::Error) -> &'static str {
    if let Some(inner) = error.get_ref() {
        if let Some(named) = inner.downcast_ref::<Named>() {
            return named.exception;
        }
        if let Some(refusal) = inner.downcast_ref::<Refusal>() {
            return refusal.exception();
        }
    }
    match error.kind() {
        // The startup token's cancellation.
        io::ErrorKind::TimedOut => "OperationCanceledException",
        // `ReadExactlyAsync` at the end of the stream.
        io::ErrorKind::UnexpectedEof => "EndOfStreamException",
        io::ErrorKind::InvalidData => "InvalidDataException",
        io::ErrorKind::NotFound => "FileNotFoundException",
        io::ErrorKind::PermissionDenied => "UnauthorizedAccessException",
        _ => "IOException",
    }
}
