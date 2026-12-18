//! Startup ownership guard (managed `WindowsFunctionRowOwnershipGuard.InspectStartup`
//! over `DriverOwnershipJournalReader.AllowsWindowsBackend(FunctionRow)`): a
//! driver journal that is present or unobservable refuses installation
//! (`driver_journal`).
use std::path::PathBuf;

pub(crate) use crate::session_native::driver_journal::Journal;
use crate::session_native::driver_journal::{FUNCTION_ROW, SNAP_TAP, inspect};

pub(crate) trait Guard {
    fn inspect(&mut self) -> Journal;
}

pub(crate) struct JournalGuard(PathBuf);

impl JournalGuard {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self(directory)
    }
}

impl Guard for JournalGuard {
    fn inspect(&mut self) -> Journal {
        inspect(&self.0, &[FUNCTION_ROW, SNAP_TAP])
    }
}
