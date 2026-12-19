//! The function-row relay between a Razer-driver worker and its Agent.
//!
//! The worker cannot hold a Service authority: the only one,
//! `WindowsInstalledServiceAuthority::from_agent`, needs the Agent's
//! `Origin`, which a process started with arguments cannot acquire. So the
//! worker stays input-only and talks to no Service. Its function row's
//! Service requests and the status it admits on travel over this private
//! channel to the Agent, which owns the `Origin` and serves them through its
//! existing authority and admission.
//!
//! - **Topology.** The worker connects to the Agent directly. The supervisor
//!   between them holds no channel: one owner per end, and the worker's loss
//!   is the channel's loss.
//! - **Name.** One pipe per helper generation,
//!   `OpenBlade.FunctionRow.DriverRelay.v1.<agent>.<supervisor>`, a first
//!   instance under the current user's protected one-SID ACL, one client at
//!   a time. Each connection gets a fresh nonce in the Agent's hello, which
//!   every later frame carries (`wire`).
//! - **Peers.** Each side checks the other's process before any request
//!   (`peer`).
//! - **Messages.** A closed typed set (`wire`): the two Service operations
//!   managed's executor sends, their outcomes, and the Agent's status. There
//!   is no raw command and no other Service request.
//! - **Sides.** `endpoint` is the Agent's, with its ambiguity latch and the
//!   release it owes when a worker is lost, `server` its pipe on the
//!   relay's own thread and `fence` the bound on that thread after a stop;
//!   `client` is the worker's.
use std::time::Duration;

// The worker's end. Its readers, the function row's Windows observer and
// pump in the worker, are the next part of driver slice 7; until then the
// items only they read carry their own dead-code allowance.
pub(crate) mod client;
pub(crate) mod endpoint;
pub(crate) mod fence;
pub(crate) mod peer;
pub(crate) mod server;
#[cfg(not(test))]
pub(crate) mod windows;
pub(crate) mod wire;

/// How often the Agent pushes its status: half the worker's lease.
pub(crate) const PERIOD: Duration = Duration::from_millis(500);

/// The pipe of the helper `supervisor` that the Agent `agent` launched.
pub(crate) fn pipe_name(agent: u32, supervisor: u32) -> String {
    format!(r"\\.\pipe\OpenBlade.FunctionRow.DriverRelay.v1.{agent}.{supervisor}")
}

#[cfg(test)]
mod tests;
