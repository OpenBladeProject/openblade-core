//! The Service's Windows guardian client: managed
//! `WindowsFanStopGuardianClient` (`OpenBlade.Service/
//! WindowsFanStopGuardianClient.cs`) and the Service's side of
//! `FanStopGuardianTransport`, behind [`GuardianClient`].
//!
//! The client reserves the run durably, serves one SYSTEM-only pipe for it,
//! launches the guardian proxy, authenticates the owner the proxy reports,
//! pumps heartbeats, and archives the reservation only after it has seen
//! the retained owner exit and read back the owner's durable result. Any
//! failure publishes an unresolved recovery status; nothing here ever
//! terminates the proxy or the owner, or retries a launch.
//!
//! # Layout
//!
//! - `client`: the trait's calls and the start ladder
//!   (`WindowsFanStopGuardianClient.cs` 57-142, 246-261), over the
//!   [`System`](client::System) seam.
//! - `run`: one operation's thread (`RunAsync`, 144-210) and its heartbeat
//!   pump (`PumpAsync`, 212-244), with the frame reads and the failure text.
//! - `failure`: the managed exception type each failure surfaces as.
//! - `system`: the seam's operating-system side: the reservation store, the
//!   pipe, the proxy launch with its captured standard output, and the
//!   retained owner process. Left to attended validation.
//! - `image`: the guardian image the Service's package custody holds, and the
//!   check of it.
//!
//! # Deviations from managed
//!
//! - The guardian image is the one the selected package epoch's custody holds
//!   ([`GuardianImage`]), by its path and recorded digest. Managed names the
//!   file beside the Service and checks its path and protection. An epoch
//!   without a guardian reports it unavailable with a message of its own,
//!   where managed reports none; no other file is looked for.
//! - A start checks the image again, before it reserves anything, and keeps
//!   it pinned until the proxy exists. Managed checks it once, at
//!   construction.
//! - The pipe is named for the operation (`OpenBlade.FanStop.{pid}.{N}`)
//!   rather than a fresh GUID; it is still created as the first and only
//!   instance, so a name in use refuses the run.
//! - The proxy's standard error is not redirected: managed redirects it and
//!   never reads it, so a chatty proxy could block on it. Its standard input
//!   and error are no handle at all.
//! - The pump sends Automatic once and then stops writing. Managed sends it
//!   on every beat, but the native owner stops reading after Automatic, so
//!   repeated beats would fill the pipe's 8 KB buffer, time out a write and
//!   close the pipe under a normal Auto return.
//! - The owner's image path is compared ignoring ASCII case; managed's
//!   `OrdinalIgnoreCase` also folds non-ASCII letters. The installed path is
//!   the client's own, so it compares against the same spelling.
//! - The owner's exit is awaited without a bound, as managed awaits it: the
//!   owner exits as soon as it has published its terminal status, and a
//!   bound would only turn a slow exit into a permanent recovery fence.
//! - Malformed settings are refused as `NotSubmitted` (the trait's rule)
//!   where managed throws.
//! - A start runs its reservation, pipe and launch outside the client's
//!   lock, where managed holds the lock throughout. An Auto request for the
//!   claimed operation during that window answers `Submitted` at once and
//!   is kept for the run's pump, as is a close; managed would have answered
//!   after the start, `Uncertain` if the start had become uncertain. A
//!   request for any other operation is `NotSubmitted`, as managed's would
//!   be once the start had replaced the snapshot.
//! - When a heartbeat write finds the owner's end gone, the pump ends
//!   without closing the pipe, and the reader drains what the owner wrote
//!   first: a queued terminal status is still read, verified and archived.
//!   Managed disposes the pipe on any failed write and can lose that status.
//!   A timed-out or otherwise failed write still closes the pipe.
//! - A panic in a run fails it as `Guardian channel failed (Panic).` and
//!   releases the run like any other failure.
//! - The pipe grants SYSTEM alone. Managed's `CurrentUserOnly` grants the
//!   token's owner SID, which for LocalSystem is Administrators.
//!
//! Kept as managed has them:
//!
//! - A reservation write that fails partway returns `NotSubmitted` but can
//!   leave `pending.json` behind. Every later reservation then refuses, and
//!   the next Service start reports the store unresolved.
//! - A start after a run has published its released status but before that
//!   run has released its pump and handles is refused as `NotSubmitted`, as
//!   managed's `running is { IsCompleted: false }` check refuses it; the
//!   caller can start again once the run has ended.

use super::{Continuation, GuardianClient, Unavailable};
use openblade_domain::fan_stop::reservation;

mod client;
mod failure;
mod image;
mod run;
mod system;
#[cfg(test)]
mod tests;

pub use client::Firmware;
pub use image::GuardianImage;

/// Managed's constructor (`WindowsFanStopGuardianClient.cs` 24-43): the
/// startup disposition the Service read from the store once
/// (`ReservationStore` through `reservation::inspect_startup`, shared with
/// its status and every writer), then the guardian checks
/// (LocalSystem in a 64-bit process, the protected guardian image and its
/// directory). When a check fails, the client reports the guardian
/// unavailable and can start nothing, as managed's does.
///
/// `image` is the guardian the Service's package custody holds. Without one
/// the client is unavailable for that reason, and nothing is checked, read or
/// looked for.
///
/// `firmware` is managed's `FanStopFirmwareAvailability` reader; the client
/// caches its answer for 5 s and reads it afresh before every start.
/// `continuation` is the pump's Service input.
pub fn installed(
    image: Option<GuardianImage>,
    startup: reservation::StartupDisposition,
    firmware: impl Firmware,
    continuation: impl Continuation,
) -> Box<dyn GuardianClient> {
    let Some(image) = image else {
        return Box::new(Unavailable::without_guardian(startup));
    };
    let store = crate::fan_stop_store::ReservationStore;
    match system::installation(image) {
        Ok(installation) => Box::new(client::Client::new(
            system::Os::new(store),
            installation,
            client::Timing::MANAGED,
            startup,
            firmware,
            continuation,
        )),
        Err(_) => Box::new(Unavailable::new(startup)),
    }
}
