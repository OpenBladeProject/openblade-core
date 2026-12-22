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
//!   managed's executor sends and their outcomes, the panel step its WMI
//!   fallback takes, which the Agent runs on its own brightness route, and
//!   its answer, and the Agent's status. There is no raw command and no
//!   other Service request.
//! - **Sides.** `endpoint` is the Agent's, with its ambiguity latch and the
//!   release it owes when a worker is lost, `server` its pipe on the
//!   relay's own thread and `fence` the bound on that thread after a stop;
//!   `client` is the worker's.
use std::{io, time::Duration};

use crate::session_native::function_row::Reply;

// The worker's end, which the function row's observer and pump read
// (`keyboard_driver::row`).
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

/// The Service reply a relayed outcome stands for, so that both ends
/// classify it as the Windows hook's executor classifies the same reply
/// (`function_row::service`). A request the Agent denied never reached the
/// Service. A panel answer never answers a Service request (the worker's
/// client ends the connection on one), so it counts as a refusal, which
/// leaves the submission in doubt.
pub(crate) fn reply(outcome: wire::Outcome) -> Reply {
    use wire::Outcome;
    match outcome {
        Outcome::Answered(status) => Reply::Answered(status),
        Outcome::Refused | Outcome::Panel(_) => Reply::Refused,
        Outcome::NotSent | Outcome::Denied => Reply::NotSent(io::ErrorKind::Other),
        Outcome::Uncertain => Reply::Uncertain(io::ErrorKind::Other),
    }
}

/// The pipe of the helper `supervisor` that the Agent `agent` launched.
pub(crate) fn pipe_name(agent: u32, supervisor: u32) -> String {
    format!(r"\\.\pipe\OpenBlade.FunctionRow.DriverRelay.v1.{agent}.{supervisor}")
}

#[cfg(test)]
mod tests;
