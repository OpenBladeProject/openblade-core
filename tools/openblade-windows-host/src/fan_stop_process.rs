//! The Fan Stop guardian process shell (plan slice 5c-1): managed
//! `OpenBlade.FanStop.Guardian`'s `Program` around the owner engine
//! ([`crate::fan_stop_owner`]), with `So6120GuardianProcess`,
//! `So6120GuardianCallerLifetime`, `So6120GuardianSignals` and the owner's
//! side of `FanStopGuardianTransport` and `FanStopGuardianStore`.
//!
//! # Owner and proxy
//!
//! The Service starts one guardian image twice over. The **proxy**
//! (`--proxy`) is the Service's direct child: it puts itself in a private
//! job that kills its members when its last handle closes, starts the owner
//! in its own hidden console broken away from that job, reports the owner's
//! identity on standard output and relays the Service's liveness (byte 1,
//! or 2 once the Service has exited) every 500 ms until the owner exits. It
//! never holds InpOut, the driver pin, the journal or the duty session.
//!
//! The **owner** (`--owner`) holds all of them. It verifies its isolation
//! (its own console, a live original caller inside the proxy's
//! kill-on-close job, itself outside it), connects to the Service's pipe
//! and checks that its server is the reserved Service process, then takes
//! the cross-process owner exclusion and runs the engine. Because it broke
//! away, it outlives both the proxy and the Service: losing either caller
//! channel, or the Service's own exit, ends Stop in exactly one Auto from
//! this process. An unresolved outcome parks the process with the
//! exclusion, port, pin and journal still held.
//!
//! # Layout
//!
//! - [`lease`]: managed `So6120GuardianSignals`, both channels' leases and
//!   the caller's stop as the hold loop reads it.
//! - [`owner`]: `ExecuteOwner`'s surroundings: cancellation and policy
//!   checks, session zero and LocalSystem, the exclusion, the held loop,
//!   statuses, the terminal result recorded before it is published, and a
//!   panic after acquisition parked as unresolved.
//! - [`store`]: the reservation read and the one `owner-result.json`.
//! - [`launch`]: the command line both roles admit and the owner's quoting.
//! - [`handles`]: the three signals the Windows host takes into its
//!   `Shell`, built from the caller lifetime, the retained Service and the
//!   store. Also what one observation of the Service means.
//! - [`host`]: the Windows host (`crate::fan_stop_host::WindowsHost`) for
//!   the request the engine runs, on the clock the engine reads.
//! - [`outbox`]: the one-slot statuses channel to the Service.
//! - `windows`: the operating-system calls and the checks that need live
//!   handles, and the production composition: the installed temperature
//!   source, which no test build composes, and the 07/8C channel on the
//!   control collection.
//!
//! # Seams for slice 6
//!
//! The Service's launcher passes `--proxy <pipe> <operation N> <store>`
//! after it reserves the run, where `<store>` is the fixed guardian store
//! under machine data: the shell refuses any other. It reads the
//! [`OwnerIdentity`] frame from the proxy's standard output, serves the
//! named pipe the owner connects to (Heartbeat and Automatic commands in,
//! statuses out), and archives the reservation only after it observes the
//! owner's exit and reads `owner-result.json` back.
//!
//! [`OwnerIdentity`]: openblade_domain::fan_stop::guardian::OwnerIdentity

// The Service's guardian client (`crate::fan_stop_client::windows`) shares
// `launch` and `store`; the rest is the guardian process's alone.
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) mod handles;
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) mod host;
pub(crate) mod launch;
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) mod lease;
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) mod outbox;
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) mod owner;
pub(crate) mod store;
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
mod windows;

#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub use windows::main;

#[cfg(all(test, feature = "service-fan-stop-guardian-host-v1"))]
mod tests;
