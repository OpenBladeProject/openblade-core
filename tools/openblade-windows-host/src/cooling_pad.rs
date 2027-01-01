//! The RC21-0230 laptop cooling pad, C# `CoolingPadControlRuntime` and the
//! classes below it: exact USB accessory `1532:0F43`, its own HID handle,
//! admission, controller lease, state files and serial owner. Nothing here
//! opens, reads or writes the laptop's control HID, and the laptop's owner
//! never sees the pad's handle. See docs/windows-native-cooling-pad.md.
//!
//! - `session`: one exchange with the pad, fresh admission included.
//! - `device`: the typed reads, writes and restoration over a session.
//! - `documents` and `store`: managed's state files.
//! - `runtime`: control, ownership and recovery.
//! - `mirror`: the keyboard frames the pad's strip can follow.
//! - `worker`: the one thread that owns the runtime and the pad's handle.
//! - `windows`: discovery, the exact handle, the controller guard and lease,
//!   and the protected state directory.
pub(crate) mod device;
pub(crate) mod documents;
pub(crate) mod mirror;
#[cfg(test)]
pub(crate) mod pad_model;
pub(crate) mod runtime;
pub(crate) mod session;
pub(crate) mod store;
pub(crate) mod windows;
pub(crate) mod worker;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

/// One operation's cancellation: its budget's end, and a flag only the tests
/// set, at an exact step.
#[derive(Clone, Default)]
pub(crate) struct Cancel {
    requested: Arc<AtomicBool>,
    deadline: Option<Instant>,
}

impl Cancel {
    pub(crate) fn until(deadline: Instant) -> Self {
        Self {
            requested: Arc::default(),
            deadline: Some(deadline),
        }
    }

    #[cfg(test)]
    pub(crate) fn request(&self) {
        self.requested.store(true, Ordering::SeqCst);
    }

    pub(crate) fn requested(&self) -> bool {
        self.requested.load(Ordering::SeqCst)
            || self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
    }

    pub(crate) fn check(&self) -> Result<(), Fault> {
        if self.requested() {
            Err(Fault::Canceled)
        } else {
            Ok(())
        }
    }
}

/// The exception classes managed's pad code tells apart.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Fault {
    /// `OperationCanceledException` of the operation's own token.
    Canceled,
    /// `TimeoutException`: a read that did not finish. It submitted nothing.
    Timeout,
    /// `CoolingPadOperationException`.
    Operation {
        message: String,
        /// `SubmissionUnknown`: a write may have reached the pad.
        unknown: bool,
        /// `LocalAdmissionDeferred`: only this service's own admission closed,
        /// before anything was submitted.
        deferred: bool,
    },
    /// Any other `IOException`.
    Io(String),
    /// Any other exception, such as `InvalidDataException`.
    Other(String),
}

impl Fault {
    pub(crate) fn refused(message: impl Into<String>) -> Self {
        Self::Operation {
            message: message.into(),
            unknown: false,
            deferred: false,
        }
    }

    pub(crate) fn uncertain(message: impl Into<String>) -> Self {
        Self::Operation {
            message: message.into(),
            unknown: true,
            deferred: false,
        }
    }

    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Canceled => "The operation was canceled.",
            Self::Timeout => "The operation has timed out.",
            Self::Operation { message, .. } | Self::Io(message) | Self::Other(message) => message,
        }
    }
}

impl From<std::io::Error> for Fault {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}
