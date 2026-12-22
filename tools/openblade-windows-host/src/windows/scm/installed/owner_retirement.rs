//! Ending this process's owner run at Stop.
//!
//! Retired says that the run is over and left nothing in doubt, so the next
//! process may write and Setup may retire the generation. A run whose last
//! journal row is unsettled, whose fan claim was never handed back, or whose
//! journal cannot be read, is therefore not retired: Stop fails, the process
//! leaves neither Retired nor its drain record, and Setup classifies that end
//! exactly as it classifies a crash (NativeOwnerCustody.cs). Retiring such a
//! run would hide the one owner Setup can resolve the doubt for.
//!
//! Only the rows after the last roll are read. A roll closes nothing but
//! settled rows (`thermal_history::inspect_prefix`), and authenticating the
//! whole history does not fit the time a Stop has.
use super::*;

impl Store {
    /// Retires the run this process activated. It succeeds only when no
    /// owner record of this process is left between Active and Retired, so a
    /// caller that drains afterwards tells the truth. A process that never
    /// activated has nothing to retire: a reservation alone never started.
    pub(in crate::installed) fn retire_active(&mut self) -> io::Result<()> {
        if self.phase_unknown {
            return Err(unretired("an owner record may not have been published"));
        }
        if !self.activated_here
            || self
                .last
                .as_ref()
                .is_some_and(|last| last.phase == Phase::Retired)
        {
            return Ok(());
        }
        let doubt = self
            .journal_tail()
            .map_or(Some(continuity::Unclean::ThermalHistory), |tail| {
                continuity::rows_in_doubt(&tail)
            });
        if let Some(doubt) = doubt {
            return Err(unretired(&format!("{doubt:?}")));
        }
        self.advance(Phase::Retiring)?;
        self.advance(Phase::Retired)
    }
}

fn unretired(reason: &str) -> io::Error {
    io::Error::other(format!("native owner run left unretired: {reason}"))
}

#[cfg(test)]
#[path = "owner_retirement_tests.rs"]
mod tests;
