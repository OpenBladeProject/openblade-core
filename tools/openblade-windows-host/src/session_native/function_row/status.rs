//! The Windows-hook function-row status the Tray reads (managed
//! `ServiceReactiveLightingLoop.PublishWindowsFunctionRowStatus` with
//! `SnapTapProcessCoordinator.FunctionRowWindowsTransferStatus`), written to
//! `function-row-status-{session}.json` through the shared `keyboard_status`
//! format.
//!
//! - It is written only while the preference selects the Windows hook. With
//!   the Razer driver selected its coordinator writes the same file, and this
//!   publisher forgets what it wrote, so the next selection writes again.
//! - A Razer-driver owner that may still hold the row reads as
//!   `WaitingForRelease` or `RecoveryRequired`. Otherwise the row is `Armed`
//!   or, where the default Fn layer serves it, `Off`, while a hook run owns
//!   it, and `Paused` without one.
//! - It is evaluated where managed evaluates it: after each status, when a
//!   hook run starts or ends, and when the ownership changes. A reconnect
//!   alone changes nothing, and an unchanged status is not written again.
//!
//! The supervisor's thread writes it, never the hook's or the status
//! watcher's, so a slow disk delays no key and no other role.

use std::{io, time::Instant};

use openblade_platform_windows::agent_diagnostics::{Event, FunctionRowNotice};

use super::{admission::RowInput, host::RETRY, ownership::Ownership};
use crate::session_native::{
    keyboard_status::{Failure, State, Status},
    time::Ticks,
};

/// Managed `FunctionRowWindowsOwnership`, the component of every failure here.
const COMPONENT: &str = "FunctionRowWindowsOwnership";
const JOURNAL: &str = "OwnershipJournal";
const RECOVERY_REQUIRED: &str = "DriverFunctionRowOwnershipRecoveryRequired";

/// What decides the status while the preference selects the Windows hook.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Inputs {
    /// The hook's row input under the latest status, and how many statuses
    /// came before it.
    pub(crate) row: RowInput,
    pub(crate) statuses: u32,
    /// A hook run that owns the row runs, and was not asked to stop.
    pub(crate) live: bool,
    pub(crate) ownership: Ownership,
}

impl Inputs {
    /// The state and failure the Tray shows. The journal failures carry
    /// managed's names; an unreadable journal's exception is in the Agent's
    /// diagnostics, not here.
    pub(super) fn state(self) -> (State, Option<Failure>) {
        let recovery = |operation, reason| {
            (
                State::RecoveryRequired,
                Some(Failure::new(COMPONENT, operation, JOURNAL, reason, true)),
            )
        };
        match self.ownership {
            Ownership::DriverHolds => (State::WaitingForRelease, None),
            Ownership::DriverRecoveryRequired => recovery("TransferInput", RECOVERY_REQUIRED),
            Ownership::JournalOwned => recovery("InspectStartup", RECOVERY_REQUIRED),
            Ownership::Unobservable => {
                recovery("InspectStartup", "DriverOwnershipObservationFailed")
            }
            Ownership::Clear if !self.live => (State::Paused, None),
            Ownership::Clear => (
                match self.row {
                    RowInput::Paused => State::Paused,
                    RowInput::Row => State::Armed,
                    RowInput::Layer => State::Off,
                },
                None,
            ),
        }
    }

    /// Whether managed evaluates its status between `self` and `next`.
    fn triggers(self, next: Self) -> bool {
        (self.statuses, self.live, self.ownership) != (next.statuses, next.live, next.ownership)
    }
}

/// Writes one status file.
pub(crate) type Write = Box<dyn FnMut(&Status) -> io::Result<()> + Send>;

pub(crate) struct Publisher {
    write: Write,
    clock: fn() -> Ticks,
    record: fn(Event),
    /// The inputs last evaluated and the status last given to `write`.
    last: Option<(Inputs, Status)>,
    /// `write` failed on the last status: try again then, since managed's
    /// next evaluation may never come. The failure was recorded.
    retry_at: Option<Instant>,
}

impl Publisher {
    pub(crate) fn new(write: Write, clock: fn() -> Ticks, record: fn(Event)) -> Self {
        Self {
            write,
            clock,
            record,
            last: None,
            retry_at: None,
        }
    }

    /// Write the next status even if it is unchanged (managed
    /// `InvalidateFunctionRowBackendStatus`): the driver's owner may have
    /// written the file since.
    pub(crate) fn forget(&mut self) {
        self.last = None;
        self.retry_at = None;
    }

    /// Bring the file up to date with `inputs`.
    pub(crate) fn publish(&mut self, inputs: Inputs, now: Instant) {
        let retry = self.retry_at.is_some_and(|at| now >= at);
        if let Some((last, _)) = &self.last
            && !retry
            && !last.triggers(inputs)
        {
            return;
        }
        let (state, failure) = inputs.state();
        let status = Status {
            state,
            updated_at: (self.clock)(),
            process_id: std::process::id(),
            failure,
            driver: None,
        };
        let written = self.retry_at.is_none();
        if let Some((last, previous)) = &mut self.last
            && previous.same(&status)
            && (written || !retry)
        {
            *last = inputs;
            return;
        }
        let failed = (self.write)(&status).is_err();
        if failed && written {
            (self.record)(Event::FunctionRow(FunctionRowNotice::StatusNotWritten));
        }
        self.retry_at = failed.then(|| now + RETRY);
        self.last = Some((inputs, status));
    }
}
