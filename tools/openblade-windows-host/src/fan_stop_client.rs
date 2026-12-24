//! The Service's Fan Stop guardian client contract: managed
//! `IFanStopGuardianClient` and `FanStopGuardianSnapshot`
//! (`OpenBlade.Service/FanStopGuardianClient.cs`), with the types the Service
//! backend shares with it (`FanStopAdmission`, `FanStopSubmission`,
//! `FanStopController.cs:7-35`).
//!
//! The client owns everything between the Service and one guardian owner:
//! the durable reservation, the proxy launch, the authenticated pipe, the
//! heartbeat pump, the owner's exit and its terminal receipt. The backend
//! owns the operation identity, the hardware delegation and the evidence
//! rules, and reaches the guardian only through [`GuardianClient`].
//!
//! # Threading
//!
//! The Service runtime is one thread of `Rc`/`RefCell` state, so the client
//! is `Send + Sync` and keeps every wait on threads of its own:
//!
//! - [`GuardianClient::snapshot`], [`GuardianClient::startup_disposition`],
//!   [`GuardianClient::request_auto`] and [`GuardianClient::close`] take a
//!   short lock at most. The runtime calls them inline.
//! - [`GuardianClient::availability`] and [`GuardianClient::start`] do
//!   bounded local work (host metadata; the reservation's files, one pipe
//!   instance, one process launch) and never wait for the proxy, the owner or
//!   the pipe.
//! - [`GuardianClient::wait_closed`] blocks. The runtime calls it off its
//!   thread.
//! - The pump reads the Service through [`Continuation`] on its own thread,
//!   so that source must not depend on the runtime thread making progress.
//!
//! # Deviations from the managed interface
//!
//! - `ReadAdmissionAsync` is not here. Managed's client only forwards it to
//!   the runtime's own reader (`WindowsFanStopGuardianClient.cs:51`), so the
//!   native backend takes that reader directly.
//! - `UnavailableReason` and `UnavailableMessage` are one call
//!   ([`GuardianClient::availability`]), so a refresh between the two reads
//!   cannot pair one result's reason with another's message.
//! - `SnapshotChanged` is a `watch` count ([`GuardianClient::changes`]): the
//!   runtime awaits it instead of being called on a client thread.
//! - `DisposeAsync` is [`GuardianClient::close`], which latches, and
//!   [`GuardianClient::wait_closed`], which waits.
//! - Managed's `StartAsync` throws for malformed settings. Here the backend
//!   refuses them first and the client replies [`Submission::NotSubmitted`].

use std::time::Duration;

pub use openblade_domain::fan_stop::{
    FanStopSettings,
    guardian::{ObservedState, Phase, Snapshot},
    reservation::{OperationId, StartupDisposition},
};
use tokio::sync::watch;

// The scripted client, for this library's tests and, through the
// test-support feature a test build enables, the Service candidate's.
#[cfg(any(test, feature = "fan-stop-client-test-support"))]
pub mod fake;
pub mod windows;

/// Managed `FanStopUnavailableReason`, with its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum UnavailableReason {
    None = 0,
    UnsupportedDevice = 1,
    RecoveryNotValidated = 2,
    GuardianUnavailable = 3,
}

impl UnavailableReason {
    pub const fn wire(self) -> i32 {
        self as i32
    }
}

/// The message of a Service whose installed package has no guardian. Managed
/// has no such case: its payload always carries one.
const NO_GUARDIAN: &str =
    "Fan Stop is unavailable: the installed version does not include its safety guardian.";

/// Managed `UnavailableReason` with its `UnavailableMessage`. A client that
/// cannot verify the guardian reports `GuardianUnavailable` with no message;
/// one that has no guardian to verify and the firmware availability report
/// their own text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Availability {
    pub reason: UnavailableReason,
    pub message: Option<String>,
}

impl Availability {
    pub const AVAILABLE: Self = Self {
        reason: UnavailableReason::None,
        message: None,
    };
    /// Managed's client without a verified guardian image, account or path.
    pub const GUARDIAN_UNAVAILABLE: Self = Self {
        reason: UnavailableReason::GuardianUnavailable,
        message: None,
    };

    pub fn available(&self) -> bool {
        self.reason == UnavailableReason::None
    }
}

/// Managed `FanStopSubmission`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Submission {
    /// Nothing was dispatched and nothing remains reserved.
    NotSubmitted,
    Submitted,
    /// A dispatch may have happened. The snapshot is unresolved, and nothing
    /// is terminated or retried to find out.
    Uncertain,
}

/// Managed `FanStopAdmission`: backend evidence, never inferred from the
/// selected mode. `observed_power` is managed's `PowerSource` wire value
/// (`openblade_domain::fan_stop::eligibility::power`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Admission {
    pub exact_device_verified: bool,
    pub controllers_absent: bool,
    pub power_known: bool,
    pub session_admitted: bool,
    pub system_active: bool,
    pub profile_in_scope: bool,
    pub power_in_scope: bool,
    pub temperature_safe: bool,
    pub ownership_confirmed: bool,
    pub transaction_resolved: bool,
    pub observed_power: Option<i32>,
}

impl Admission {
    /// Managed's all-false admission, which the continuation reader returns
    /// before any status exists.
    pub const NONE: Self = Self {
        exact_device_verified: false,
        controllers_absent: false,
        power_known: false,
        session_admitted: false,
        system_active: false,
        profile_in_scope: false,
        power_in_scope: false,
        temperature_safe: false,
        ownership_confirmed: false,
        transaction_resolved: false,
        observed_power: None,
    };

    /// Managed `CanWrite`.
    pub const fn can_write(&self) -> bool {
        self.exact_device_verified
            && self.controllers_absent
            && self.power_known
            && self.session_admitted
            && self.transaction_resolved
    }

    /// Managed `CanStop`.
    pub const fn can_stop(&self) -> bool {
        self.can_write()
            && self.system_active
            && self.profile_in_scope
            && self.power_in_scope
            && self.temperature_safe
    }

    /// Managed `CanReturnToAutomatic`: independent of the profile, the
    /// temperature and the entry power conditions.
    pub const fn can_return_to_automatic(&self) -> bool {
        self.can_write() && self.ownership_confirmed
    }
}

/// The pump's only Service input: managed's `continuationSnapshot` callback
/// (`ServiceControlRuntime.ReadFanStopContinuationAdmission`, read at
/// `WindowsFanStopGuardianClient.cs:219-228`).
///
/// The pump calls it on its own thread before every beat, about every
/// 500 ms. `None`, or an admission whose [`Admission::can_stop`] is false,
/// turns that beat into the one Automatic frame, which is latched: nothing
/// later continues the Stop. Otherwise the beat is a heartbeat carrying
/// `observed_power`. Managed treats a throwing callback as `None`.
///
/// An implementation reads published values only: no device, mailbox or OS
/// query, no lock the runtime thread holds across an await, and no wait. It
/// must turn false when the Service stops publishing, not keep its last
/// answer.
pub trait Continuation: Send + Sync + 'static {
    fn admission(&self) -> Option<Admission>;
}

impl<F> Continuation for F
where
    F: Fn() -> Option<Admission> + Send + Sync + 'static,
{
    fn admission(&self) -> Option<Admission> {
        self()
    }
}

/// Managed `IFanStopGuardianClient`. One client serves the process; it runs
/// at most one guardian operation at a time.
pub trait GuardianClient: Send + Sync + 'static {
    /// Managed `UnavailableReason` and `UnavailableMessage`. It gates new
    /// operations only; the backend keeps an existing owner's status and
    /// Auto whatever this later reports. The firmware availability may be
    /// read again once its 5 s cache expires, without opening a device.
    fn availability(&self) -> Availability;

    /// Managed `StartupDisposition`: the reservation store as it was read
    /// once, before any device or mailbox read, when the client was built.
    /// It never changes for the process.
    fn startup_disposition(&self) -> StartupDisposition;

    /// Managed `Snapshot`: the latest status of the current operation, or
    /// the idle status (`OperationId::EMPTY`, revision 0, `Phase::Idle`)
    /// before the first one.
    ///
    /// `revision` is the client's own count for the operation: 1 when
    /// [`start`](Self::start) dispatches or becomes uncertain, then one more
    /// per published status. The owner's revisions are checked by the client
    /// and not passed on. `owner_exited` is set only by the client, after it
    /// has seen the retained owner exit; `released()` is therefore true only
    /// once the exit, the durable owner result and the archive all agree.
    fn snapshot(&self) -> Snapshot;

    /// Managed `SnapshotChanged`: a count that advances after each published
    /// status has replaced [`snapshot`](Self::snapshot). It carries no
    /// authority and may coalesce; a consumer re-reads the snapshot.
    fn changes(&self) -> watch::Receiver<u64>;

    /// Managed `StartAsync(operationId, settings)`.
    ///
    /// `NotSubmitted` when the client is closed, `operation` is empty,
    /// `settings` are malformed, the guardian or the firmware (read fresh)
    /// is unavailable, startup is not Clear, a run is still in progress or
    /// the previous operation is not released; and when the launch provably
    /// did not happen and its reservation was archived as not started.
    ///
    /// `Submitted` once the reservation is durable and the proxy is
    /// launched: the snapshot is `Starting` with a command pending, at
    /// revision 1, and the run continues on the client's threads.
    ///
    /// `Uncertain` when the proxy may have started, or an unlaunched
    /// reservation could not be archived: the snapshot is `RecoveryRequired`
    /// and unresolved, and nothing is terminated to make a retry possible.
    fn start(&self, operation: OperationId, settings: FanStopSettings) -> Submission;

    /// Managed `RequestAutoAsync`: latches Auto for `operation`, which the
    /// pump then sends once: the owner stops reading after it, so nothing
    /// more is written to its pipe. `NotSubmitted` for an empty operation
    /// or one that is not the snapshot's; `Uncertain` when the snapshot is
    /// unresolved; otherwise `Submitted`. Repeating it changes nothing, and
    /// no caller cancellation withdraws it.
    fn request_auto(&self, operation: OperationId) -> Submission;

    /// The first half of managed `DisposeAsync`: refuses every later
    /// [`start`](Self::start) and latches Auto for a running operation. It
    /// never terminates the proxy or the owner.
    fn close(&self);

    /// The second half of managed `DisposeAsync` (60 s there): blocks until
    /// the run has ended, its archive included, or `budget` elapses. True
    /// when no run remains. A surviving owner keeps its resources, so a
    /// timeout releases nothing.
    fn wait_closed(&self, budget: Duration) -> bool;
}

/// The idle status every client reports before its first operation.
pub const fn idle() -> Snapshot {
    Snapshot::new(OperationId::EMPTY, 0, Phase::Idle)
}

/// Managed's client when it cannot verify the guardian
/// (`WindowsFanStopGuardianClient.cs:35-47`, `guardianAvailable` false): the
/// startup disposition still comes from the store, the status stays idle,
/// and nothing can start.
#[derive(Debug)]
pub struct Unavailable {
    message: Option<&'static str>,
    startup: StartupDisposition,
    changes: watch::Sender<u64>,
}

impl Unavailable {
    pub fn new(startup: StartupDisposition) -> Self {
        Self {
            message: None,
            startup,
            changes: watch::Sender::new(0),
        }
    }

    /// The client of a Service whose package has no guardian image.
    pub fn without_guardian(startup: StartupDisposition) -> Self {
        Self {
            message: Some(NO_GUARDIAN),
            ..Self::new(startup)
        }
    }
}

impl GuardianClient for Unavailable {
    fn availability(&self) -> Availability {
        Availability {
            message: self.message.map(Into::into),
            ..Availability::GUARDIAN_UNAVAILABLE
        }
    }

    fn startup_disposition(&self) -> StartupDisposition {
        self.startup
    }

    fn snapshot(&self) -> Snapshot {
        idle()
    }

    fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn start(&self, _: OperationId, _: FanStopSettings) -> Submission {
        Submission::NotSubmitted
    }

    fn request_auto(&self, _: OperationId) -> Submission {
        Submission::NotSubmitted
    }

    fn close(&self) {}

    fn wait_closed(&self, _: Duration) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
