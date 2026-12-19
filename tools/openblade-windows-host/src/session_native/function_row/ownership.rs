//! Startup ownership guard (managed `WindowsFunctionRowOwnershipGuard` with
//! `SelectBackend`): the Windows hook owns the function row only while no
//! Razer-driver owner can hold it.
//!
//! - The driver coordinator's flags come first: while its worker holds the
//!   row, or its uncertain exit left the row in recovery, the row stays with
//!   it (managed `CanTransferFunctionRowOwnership`).
//! - Then the journals (`AllowsWindowsBackend(FunctionRow)`, read fresh for
//!   every install): one that may own the row, or that cannot be read,
//!   refuses it.
//! - The driver coordinator's ownership changes (managed `OwnershipChanged`)
//!   tell the supervisor when to look again.
use std::{path::PathBuf, sync::Arc};

use crate::session_native::{
    driver_journal::{self, Feature, Journal},
    input_owner::{Changes, InputOwner},
    time,
};

/// Who else may own the function row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ownership {
    Clear,
    /// A journal of this boot may own the row.
    JournalOwned,
    /// A journal or the boot identity could not be read.
    Unobservable,
    /// The driver coordinator's worker holds the row; it transfers once the
    /// worker retires cleanly.
    DriverHolds,
    /// The driver coordinator's exit left the row in recovery, which only its
    /// own retry clears (managed `FunctionRowRecoveryRequired`).
    DriverRecoveryRequired,
}

pub(crate) trait Guard {
    fn inspect(&mut self) -> Ownership;
    /// Whether the driver coordinator announced an ownership change since the
    /// last call, and if so whether any of them confirmed its cleanup.
    fn ownership_changed(&mut self) -> Option<bool> {
        None
    }
}

pub(crate) struct JournalGuard {
    directory: PathBuf,
    /// The Razer-driver coordinator's flags; none while this Agent runs none.
    driver: Option<Arc<InputOwner>>,
    /// The coordinator's ownership changes last seen.
    seen: Changes,
}

impl JournalGuard {
    pub(crate) fn new(directory: PathBuf, driver: Option<Arc<InputOwner>>) -> Self {
        let seen = driver
            .as_ref()
            .map(|driver| driver.changes())
            .unwrap_or_default();
        Self {
            directory,
            driver,
            seen,
        }
    }
}

impl Guard for JournalGuard {
    fn inspect(&mut self) -> Ownership {
        if let Some(driver) = &self.driver
            && !driver.can_transfer_function_row_ownership()
        {
            return if driver.function_row_recovery_required() {
                Ownership::DriverRecoveryRequired
            } else {
                Ownership::DriverHolds
            };
        }
        match driver_journal::inspect(
            &self.directory,
            Feature::FunctionRow,
            time::boot_identity,
            time::now(),
        ) {
            Journal::Clear => Ownership::Clear,
            Journal::Owned => Ownership::JournalOwned,
            Journal::Unobservable => Ownership::Unobservable,
        }
    }

    fn ownership_changed(&mut self) -> Option<bool> {
        let changes = self.driver.as_ref()?.changes();
        if changes.any == self.seen.any {
            return None;
        }
        let confirmed = changes.confirmed != self.seen.confirmed;
        self.seen = changes;
        Some(confirmed)
    }
}
