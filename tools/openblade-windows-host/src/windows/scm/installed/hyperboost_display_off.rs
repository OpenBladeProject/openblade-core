//! The exit of owned HyperBoost at a console display-off (managed
//! `PrepareOwnedHyperBoostForDisplayOffAsync`, ServiceControlRuntime.cs
//! 13381, which `ServiceLifecycleRefreshLoop` awaits before it suppresses
//! the lighting). A Modern Standby display-off sends no suspend notice, so
//! without it owned HyperBoost would run on with the lid closed.
//!
//! - **Admission.** Display-off often follows a lock, and managed's exit reads
//!   no console session at all. This one is therefore the Service's own
//!   cleanup exit (`Runtime::exit_owned_hyperboost_held`) under a scope of its
//!   own, `CleanupScope::DisplayOff`: every fresh check of that admission
//!   (origin and package trust, known Windows power, competing-controller
//!   absence, the original custody) and none of the console user. The scope
//!   admits only this exit's fixed restore (`ReadSource::mutate_cleanup_in`)
//!   and ends at a suspend, until the exit's first setter
//!   (`CleanupScope::InFlight`).
//! - **Ownership.** Only an entry this process made is exited
//!   (`admits_entry`). Managed does not own a session its journal names after
//!   an ordinary start either (`ownsHyperBoost`).
//! - **Destination.** The Balanced restore pair, whatever mode HyperBoost was
//!   entered from, then the saved intent. Managed first writes that mode
//!   (`ownedHyperBoostBaseMode ?? Balanced`, 7101). Applying the saved intent
//!   needs the unlocked console user's own admission, which the cleanup
//!   admission does not prove, so one owed reconciliation applies it: the same
//!   tick's when the session is unlocked, else the first after the unlock
//!   (`Runtime::lifecycle_owes`). Until then the laptop stays in Balanced.
//! - **One attempt.** The tick consumes the display edge as it reads it. A
//!   refused or uncertain exit is not retried, as managed's is not: a refused
//!   one leaves HyperBoost owned for the next boundary, and a possible
//!   submission fences the store. The lighting suppression follows either.
use super::*;

/// Whether a cleanup under `scope` may exit the HyperBoost entry the journal
/// shows as owned. `entered` and `current` name Service processes (the digest
/// of the origin proof's generation, not the low-power gate generation the
/// scope carries): the one that journaled the entry and this one.
///
/// Stop, shutdown and suspend admit any entry the journal owns. A display-off
/// admits only this process's own. An earlier process's ownership can reach
/// this one only through a completed drain, so HyperBoost still on under it
/// was left on by that Stop, which managed never adopts at an ordinary start,
/// or was entered outside OpenBlade while the Service was down. Nothing
/// durable tells those apart, so the exit could undo the user's own choice.
pub(super) fn admits_entry(scope: CleanupScope, entered: &str, current: &str) -> bool {
    !matches!(scope, CleanupScope::DisplayOff { .. }) || entered == current
}

impl Runtime {
    /// The exit at the display-off the origin tick just read, under the
    /// mutation gate it holds and while the low-power gate reads clear
    /// (`observe_console_display`); a suspend since moved the generation,
    /// which refuses the scope. Only fatal admission evidence is an error.
    pub(in super::super::super) async fn exit_hyperboost_at_display_off(
        &self,
        mailbox: &MailboxSource,
    ) -> io::Result<()> {
        // A gate no one can read names no generation to admit the exit at.
        let Some(gate) = self.low_power.get().and_then(|read| read()) else {
            return Ok(());
        };
        let scope = CleanupScope::DisplayOff {
            generation: gate.generation,
        };
        let deadline = Instant::now() + crate::service_frame::RECONCILE_BUDGET;
        let exit = self
            .exit_owned_hyperboost_held(mailbox, scope, deadline)
            .await?;
        let (status, message) = match exit {
            CleanupExit::NotOwned | CleanupExit::Settled => return Ok(()),
            CleanupExit::Exited => {
                self.lifecycle_owes();
                (
                    "Applied",
                    "OpenBlade-owned HyperBoost exited before the display-off safety boundary.",
                )
            }
            CleanupExit::Exhausted | CleanupExit::Refused => (
                "Blocked",
                "OpenBlade-owned HyperBoost was not exited at the display-off safety boundary. OpenBlade will not retry it during this lifecycle boundary.",
            ),
            CleanupExit::Unresolved => (
                "Failed",
                "OpenBlade-owned HyperBoost was not confirmed off at the display-off safety boundary. OpenBlade will not retry it.",
            ),
        };
        #[cfg(feature = "service-diagnostics-export-v1")]
        self.diagnostic_history.record_summary(status, message);
        #[cfg(not(feature = "service-diagnostics-export-v1"))]
        let _ = (status, message);
        Ok(())
    }
}
