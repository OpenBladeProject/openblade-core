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
//! settled rows (`thermal_history::Sealed`), and authenticating the
//! whole history does not fit the time a Stop has. The one exception is a roll
//! that failed in this process. Nothing after the failure reads the journal
//! again, and beside the files of a cut roll no run can retire, so the Stop
//! finishes that roll first, in the same time (`Store::finish_roll`).
//!
//! A process has one Stop, and a run it leaves open keeps every later process
//! from writing. What another program holds for a moment is therefore tried
//! again for as long as the Stop's records have time: the look at the rows,
//! and a record that was certainly not published. A record that may be in
//! place is never published again. It counts only once the history, read
//! again, ends in exactly that record.
use super::*;

impl Store {
    /// Retires the run this process activated. It succeeds only when no
    /// owner record of this process is left between Active and Retired, so a
    /// caller that drains afterwards tells the truth. A process that never
    /// activated has nothing to retire: a reservation alone never started.
    /// Nothing is begun after `until`.
    pub(in crate::installed) fn retire_active(&mut self, until: Instant) -> io::Result<()> {
        self.find_record_in_doubt(until)?;
        let phase = self.last.as_ref().map(|last| last.phase.clone());
        if !self.activated_here || phase == Some(Phase::Retired) {
            return Ok(());
        }
        let unfinished = self.finish_roll(until).err();
        let doubt = self
            .journal_tail(until)
            .map_or(Some(continuity::Unclean::ThermalHistory), |tail| {
                continuity::rows_in_doubt(&tail)
            });
        if let Some(doubt) = doubt {
            let roll = unfinished
                .map(|error| format!(", as a roll of the journal was not finished: {error}"))
                .unwrap_or_default();
            return Err(unretired(&format!("{doubt:?}{roll}")));
        }
        if phase != Some(Phase::Retiring) {
            self.advance(Phase::Retiring, until, Holder::Await)?;
        }
        self.advance(Phase::Retired, until, Holder::Await)
            .map_err(Into::into)
    }

    /// Goes on from the record whose publication ended in doubt, if there is
    /// one and the history now ends in it. It names this process, so when it
    /// is Active the process owns the run, although it never wrote: an
    /// activation that did not succeed admits no write. Anything else on the
    /// disk stays in doubt, since the record may still appear (`held_file`).
    fn find_record_in_doubt(&mut self, until: Instant) -> io::Result<()> {
        let Some(record) = &self.in_doubt else {
            return Ok(());
        };
        // A reservation alone opened nothing, in place or not.
        if record.phase == Phase::Reserved {
            return Ok(());
        }
        self.reload(Some(record.clone()), until)
            .map_err(|_| unretired("an owner record may not have been published"))?;
        self.in_doubt = None;
        self.activated_here = true;
        Ok(())
    }
}

fn unretired(reason: &str) -> io::Error {
    io::Error::other(format!("native owner run left unretired: {reason}"))
}

#[cfg(test)]
#[path = "owner_retirement_tests.rs"]
mod tests;
