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
//! The **proxy** is the Service's client in `fan_stop_guardian.rs`: it
//! reserves the run, delegates the hardware lease and relays commands and
//! status. It never holds InpOut, the pin or the duty session, and it never
//! opens the laptop control HID handle on the owner's behalf; the owner's
//! one HID use, the 07/8C adapter-power query, runs under that delegated
//! lease through the [`Host`] seam.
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
//! offers exactly [`StopOwner::read_duty`] (the owned-Stop verification
//! read), [`StopOwner::hold`] (one held-Stop admission step),
//! [`StopOwner::auto`] (the caller's Auto) and [`StopOwner::caller_lost`].
//! Auto and caller loss consume the owner, so Auto is attempted at most once.
//! There is no register, port or mailbox field API.
//!
//! The seams the guardian process supplies ([`Host`], [`Clock`], [`Safety`])
//! carry every operating-system effect: the admission readers, the driver
//! pin, the byte-port factory, the adapter-power query, the journal files,
//! the safety sampler worker, the stop signal and the `ReturningToAutomatic`
//! publication. Nothing here opens a device, a file or a process on its own.

mod platform;
mod seams;
mod session;
mod stop;
#[cfg(test)]
mod tests;

pub use seams::{Clock, Host, PowerQueryFailed, Safety};
pub use stop::{DutyRead, Held, Recovery, Started, StopOwner, StopRequest, Terminal, stop};
