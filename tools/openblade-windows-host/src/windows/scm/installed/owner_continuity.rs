//! Restart continuity: whether the process that finds this owner history may
//! open its next run.
//!
//! A native generation outlives its Service process: the process ends at
//! Stop or with Windows, and a later process of the same generation starts.
//! That process may write again only after a clean end of every process
//! before it: each left its drain record, the owner history is empty or ends
//! Retired, and the thermal journal holds nothing in doubt. An earlier
//! process that drained had already retired its owner run and its read run
//! (`ReadLease::confirm_drained`), so the drain record stands for both.
//!
//! Anything else is an unclean end, and the process stays recovery-only for
//! its whole life: it reads and never opens a run. Nothing here proves a
//! crash or admits one. A later stage that does would relax, without a new
//! record format: `Unclean::UndrainedLaunch` for a launch that has its exit
//! record (`attempts\exited-PID-CREATED.bin`, which the launcher refuses
//! today), `Unclean::UnretiredOwner` together with the phase check in
//! `native_owner_record::require_transition` for that process's run, and
//! `Unclean::ThermalUnsettled` and `Unclean::FanOwned` for rows of that run,
//! once a successor can classify them.
//!
//! The journal is part of the decision because its rows belong to the run
//! that wrote them. No other owner can settle a row or hand back a fan
//! (`thermal_history::rows`), and Setup classifies unsettled rows only for
//! the last, exited run of a history (WindowsNativeThermalHistory.cs). A run
//! opened only over a settled journal keeps every unsettled row and owned
//! fan in the last run, where both can still be resolved. The keyboard
//! Driver-mode record and the one-shot pending record are not part of it:
//! each names no run, pauses its own writers in every process, and is
//! resolved read-only by whichever process owns the writer
//! (`driver_mode_ledger`, `one_shot_mutation`).
//!
//! The decision is taken once, when read custody is acquired, under the
//! exclusive handles of a live process: this generation's attempt custody,
//! the managed handoff exclusion and the owner writer. No other process can
//! change the evidence between the decision and the activation it admits.
//! It writes nothing. A clean end is then the only thing that lets old
//! records be folded: each fold takes a proof of it (`Settled` for closed
//! runs, `CleanEnd` for the others, `fold_earlier`), so nothing in doubt is
//! ever folded.
use super::*;
use openblade_domain::thermal_mutation::settled;

/// Why a process may not open the next owner run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::installed) enum Unclean {
    /// An earlier process of this generation left no drain record.
    UndrainedLaunch,
    /// The last owner record is not Retired.
    UnretiredOwner,
    /// The owner history did not read as before once its old runs were
    /// sealed.
    OwnerSeal,
    /// The owner directory has no room for the record files of a whole run
    /// (`MAXIMUM_RECORDS`), old runs already sealed.
    OwnerBudget,
    /// A journal publication did not finish: its stage is still there, or
    /// cannot be read.
    ThermalStage,
    /// The journal or its history cannot be authenticated, a roll that did
    /// not finish included.
    ThermalHistory,
    /// The journal's last row is not settled: a setter may have been
    /// submitted and was never confirmed.
    ThermalUnsettled,
    /// A fan claim was never handed back to firmware Automatic.
    FanOwned,
}

/// Proof that a process found a clean end before it. Only `clean_end` makes
/// one. `Store::activate_first` and every fold of earlier records need one, so
/// nothing opens an owner run or folds a record without this decision.
#[derive(Debug)]
pub(crate) struct CleanEnd(());

/// Proof that nothing an earlier process left is in doubt: what
/// `Store::seal_closed_runs` needs.
pub(super) struct Settled(());

/// Whether the process holding `owner` may open the history's next run: the
/// proof that it may, or why it stays recovery-only. `launches_drained` is
/// whether every earlier process of this generation left its drain record
/// (`Origin::earlier_launches_drained`). Old closed runs are sealed once the
/// end is known to be clean, so that the next run always has room.
pub(in crate::installed) fn clean_end(
    launches_drained: bool,
    owner: &mut Store,
) -> Result<CleanEnd, Unclean> {
    let settled = settled_end(launches_drained, owner)?;
    owner.seal_closed_runs(&settled)?;
    if !owner.run_fits() {
        return Err(Unclean::OwnerBudget);
    }
    Ok(CleanEnd(()))
}

/// A fold of earlier records, and what a failure of it is called.
pub(in crate::installed) type Fold<'a> = (&'a str, &'a dyn Fn(&CleanEnd) -> io::Result<()>);

/// Runs `folds` after a clean end, and none after any other. A fold is
/// upkeep: what it could not fold stays as it was, and a later start tries
/// again. The failures, that of sealing `owner`'s runs included, are for the
/// diagnostics only.
pub(in crate::installed) fn fold_earlier(
    clean_end: &Result<CleanEnd, Unclean>,
    owner: &Store,
    folds: &[Fold<'_>],
) -> Vec<String> {
    let failed = |what: &str, error: &io::Error| format!("{what} failed: {error}");
    let mut failures: Vec<_> = owner
        .seal_failure
        .iter()
        .map(|error| failed("Sealing closed owner runs", error))
        .collect();
    if let Ok(clean) = clean_end {
        failures.extend(
            folds
                .iter()
                .filter_map(|(what, fold)| Some(failed(what, &fold(clean).err()?))),
        );
    }
    failures
}

fn settled_end(launches_drained: bool, owner: &Store) -> Result<Settled, Unclean> {
    if !launches_drained {
        return Err(Unclean::UndrainedLaunch);
    }
    if owner
        .last
        .as_ref()
        .is_some_and(|last| last.phase != Phase::Retired)
    {
        return Err(Unclean::UnretiredOwner);
    }
    owner.journal_in_doubt().map_or(Ok(Settled(())), Err)
}

impl Store {
    /// What the thermal journal holds in doubt, as Setup's retirement reads
    /// it (`WindowsNativeThermalHistory.Read` and `Rows` with
    /// `requireSettled`). Every failed read is doubt.
    fn journal_in_doubt(&self) -> Option<Unclean> {
        if !matches!(self.journal_read_release(true), Ok(None)) {
            return Some(Unclean::ThermalStage);
        }
        // The whole history is authenticated and nothing is published.
        let Ok(tail) = self.journal_read_release(false) else {
            return Some(Unclean::ThermalHistory);
        };
        // A roll closes only a settled segment with no owned fan
        // (`thermal_history::inspect_prefix`), so the tail decides.
        let Ok((_, last, owners)) =
            crate::thermal_history::rows_with_owners(&tail.unwrap_or_default(), |_, _| Ok(()))
        else {
            return Some(Unclean::ThermalHistory);
        };
        if last.is_some_and(|row| !settled(row.progress)) {
            return Some(Unclean::ThermalUnsettled);
        }
        owners.fan.map(|_| Unclean::FanOwned)
    }
}

#[cfg(test)]
#[path = "owner_continuity_tests.rs"]
mod tests;
