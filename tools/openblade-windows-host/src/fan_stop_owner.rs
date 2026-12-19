//! The Fan Stop guardian owner: the in-process engine the separate guardian
//! process hosts for one owned Stop (plan slice 5b).
//!
//! # Owner and proxy
//!
//! Two processes take part in a guardian Stop. The **owner** is the
//! guardian process that hosts this module: it alone holds the pinned InpOut
//! driver file, the EC host-mailbox byte port opened from that pin, the
//! direct-duty journal and the duty session, and it runs every Stop, Auto
//! and duty read. It breaks away from the Service's job and outlives the
//! Service (managed `So6120GuardianProcess.cs:12,106`), so losing its caller
//! still ends in Auto from this process (`So6120GuardianCallerLifetime.cs:9`).
//! The **proxy** is the same image's `--proxy` role, the Service's direct
//! child (`fan_stop_process`): with the Service's client
//! (`fan_stop_guardian.rs`), which reserves the run, delegates the hardware
//! lease and relays commands and status, it only starts the owner and
//! relays the Service's liveness. Neither holds InpOut, the pin or the duty
//! session, and neither opens the laptop control HID handle on the owner's
//! behalf; the owner's one HID use, the 07/8C adapter-power query, runs
//! under that delegated lease through the [`Host`] seam.
//!
//! # What is ported
//!
//! The composition managed runs inside the guardian for one owned Stop:
//! `So6120ServiceDutyPlatform` (acquisition, per-command admission, entry and
//! continuation hooks, power reads), the `So6120ServiceSafetySampler` wiring,
//! `So6120ServiceAdmissionPolicies` (`So6120ServiceStopProgress`,
//! `So6120ServiceOwnedPowerMonitor` use, the power read policy),
//! `So6120DirectDutySession` with `So6120OwnedStopSession` (the duty boundary,
//! the mailbox prerequisites and ledger, the attempt latches), and
//! `Program.ExecuteOwner`'s Stop, hold and Auto sequence. The decisions stay
//! in `openblade_domain::fan_stop`, which this module only composes:
//! `duty::DutyOperation` (managed `So6120DirectDutyCoordinator`),
//! `mailbox::Mailbox` (managed `So6120HostMailboxTransaction` and the session's
//! transfer and snapshot rules), `journal::Journal`, `admission` (capture and
//! assessment) and `sampler` (power, volatile and continuation rules).
//!
//! # Surface
//!
//! [`stop`] runs one owned Stop and returns [`Started::Holding`] with a
//! [`StopOwner`] while Stop is held, or a [`Terminal`] result. A held owner
//! offers exactly [`StopOwner::hold`] (one held-Stop admission step),
//! [`StopOwner::auto`] (the caller's Auto) and [`StopOwner::caller_lost`].
//! Auto and caller loss consume the owner, so Auto is attempted at most once,
//! and dropping a held owner releases nothing. There is no register, port or
//! mailbox field API. The owned-Stop verification read stays crate-private:
//! [`StopOwner::hold`] already runs managed's power-transition verification,
//! so the process shell has no caller for it. Unlike
//! managed's own, bounded verifications, a caller's read is refused unsent
//! once it would leave the journal too little room for the held Stop's
//! remaining verifications and Auto.
//!
//! The seams the guardian process supplies ([`Host`], [`Clock`], [`Safety`])
//! carry every operating-system effect: the admission readers, the driver
//! pin, the typed mailbox factory (`fan_stop_port::open_mailbox`, which never
//! hands out its byte port), the adapter-power query, the journal files, the
//! safety sampler worker, the stop signal and the `ReturningToAutomatic`
//! publication. Nothing here opens a device, a file or a process on its own.
//!
//! Every capture first reads [`Host::system_session`] and refuses as
//! managed's `RequireSystemSession` does (`So6120ServiceDutyPlatform.cs`
//! 204, 400-405) unless the process token is LocalSystem's in session 0;
//! firmware selection's platform reads precede acquisition and are not
//! captures. An empty controller session identifier is refused before
//! acquisition; the journal refuses an empty request or transfer identifier
//! before it is recorded or submitted.
//!
//! # The process shell and the Windows host
//!
//! `fan_stop_process` (slice 5c-1) hosts this engine: it holds the
//! cross-process owner exclusion and runs the session-zero and SYSTEM
//! checks before [`stop`], refusing a duplicate launch as managed's "An
//! SO6120 owner is already active."; it runs the held loop and publishes
//! [`Host::returning_to_automatic`] itself. The owner cannot tell a live
//! owner's journal from an earlier one's without new I/O, and racing
//! duplicates before journal creation are the shell's. A complete journal
//! implies an earlier owner's `owner-result.json`: recording this owner's
//! `Refused` for it collides with managed's `CreateNew` `RecordOwnerResult`
//! (`FanStopGuardianTransport.cs:151`), and the shell then leaves the run
//! for read-only reconciliation.
//!
//! The Windows [`Host`] (slice 5c-2) is `crate::fan_stop_host`; its
//! [`Host::Pin`] shares slice 5a's `PinnedDriver` with `open_mailbox`.

mod capacity;
mod kept;
mod platform;
mod seams;
mod session;
mod stop;
#[cfg(test)]
pub(crate) mod tests;

// The process shell's refusals before the engine runs.
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) use platform::Failure;
pub use seams::{
    Clock, Host, OpenRefused, PowerQueryFailed, PresentJournalUnreadable, Returning, Safety,
    SafetyBinding, VolatileSources, observe_volatile_admission,
};
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) use stop::refused;
pub use stop::{Held, Recovery, Started, StopOwner, StopRequest, Terminal, stop};
