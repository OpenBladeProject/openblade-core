//! Restart continuity: whether the process that finds this owner history may
//! open its next run.
//!
//! A native generation outlives its Service process: the process ends at
//! Stop or with Windows, and a later process of the same generation starts.
//! That process may write again only after a clean end before it: the thermal
//! journal holds nothing in doubt, the last owner run is over (Retired, or
//! only reserved, or there is none), and a whole run still fits its bound. A
//! run that was only reserved wrote nothing and has nothing to retire. A
//! launch without a drain record is not an unclean end: a process that opened
//! no run sent no setter to the laptop's control device, and one whose run is
//! Retired had let go of the laptop. It is no guard either. It decides
//! nothing here and only names the reason while its own run is open
//! (`Unclean::UndrainedLaunch` in place of `Unclean::UnretiredOwner`), so a
//! run whose owner records and journal rows are all lost is not noticed.
//!
//! Anything else is an unclean end, and the process stays recovery-only for
//! its whole life: it reads, never opens a run, and its status says why
//! (`Unclean::message`). Nothing here proves a crash or admits one: Setup
//! does that, once it holds the attempt custody
//! (WindowsNativeAttemptHistory.cs). A later stage that lets a Service go on
//! after one would relax, without a new record format:
//! `Unclean::UndrainedLaunch` for a launch that has its exit record
//! (`attempts\exited-PID-CREATED.bin`, which the launcher refuses today),
//! `Unclean::UnretiredOwner` together with the phase check in
//! `native_owner_record::require_transition` for that process's run, and
//! `Unclean::ThermalUnsettled` and `Unclean::FanOwned` for rows of that run,
//! once a successor can classify them.
//!
//! The journal is part of the decision because its rows belong to the run
//! that wrote them. No other owner can settle a row or hand back a fan
//! (`thermal_history::rows`), and Setup classifies unsettled rows only for
//! the last run of a history, and only while that run is not Retired
//! (WindowsNativeThermalHistory.cs). A run opened only over a settled
//! journal keeps every unsettled row and owned fan in the run that wrote
//! it. Stop retires no run over one (`owner_retirement`), so that run stays
//! open and Setup can hand it back. The keyboard Driver-mode record and the
//! one-shot pending record are not part of it: each names no run, pauses
//! its own writers in every process, and is resolved read-only by whichever
//! process owns the writer (`driver_mode_ledger`, `one_shot_mutation`).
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
use crate::{
    held_file::while_held, native_package::Undrained, sealed_files::START_TIME,
    service_status::observation::ControlsOff,
};
use openblade_domain::thermal_mutation::settled;

/// Why a process may not open the next owner run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::installed) enum Unclean {
    /// The last owner run became Active and was not Retired, and its process
    /// left no drain record: it ended while it could write.
    UndrainedLaunch,
    /// The last owner run became Active and was not Retired, and its process
    /// is no undrained launch of this generation.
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

/// The status text of one reason, for the laptop's owner: what is off, why,
/// and what to do. `lasting` is a reason no restart removes. `read` is one
/// that a file which could not be read for a moment gives as well. No
/// admitted package serves the diagnostics export
/// (`service-diagnostics-export-v1`), so the text asks for itself: it names
/// the reason.
macro_rules! controls_off {
    (lasting $why:literal) => {
        controls_off!(
            $why,
            "Restarting the laptop will not turn them back on. Report"
        )
    };
    (read $why:literal) => {
        controls_off!($why, "Restart the laptop. If they stay off, report")
    };
    ($why:literal, $action:literal) => {
        concat!(
            "Laptop controls are off because ",
            $why,
            " ",
            $action,
            " this message to the OpenBlade project."
        )
    };
}

impl Unclean {
    /// What the status says while this keeps the process from writing
    /// (`Snapshot::with_recovery_only`).
    pub(in crate::installed) fn message(self) -> &'static str {
        match self {
            Self::UndrainedLaunch => {
                controls_off!(lasting "an earlier OpenBlade session closed unexpectedly.")
            }
            Self::UnretiredOwner => {
                controls_off!(lasting "an earlier OpenBlade session did not shut down completely.")
            }
            Self::OwnerSeal => {
                controls_off!(read "OpenBlade could not read its record of earlier sessions.")
            }
            Self::OwnerBudget => {
                controls_off!(lasting "OpenBlade's record of earlier sessions on this laptop is full.")
            }
            Self::ThermalStage => {
                controls_off!(read "OpenBlade was interrupted while it saved a change.")
            }
            Self::ThermalHistory => {
                controls_off!(read "OpenBlade could not read its record of earlier changes.")
            }
            Self::ThermalUnsettled => {
                controls_off!(lasting "OpenBlade never confirmed whether an earlier change took effect.")
            }
            Self::FanOwned => {
                controls_off!(lasting "OpenBlade closed without returning the fans to automatic control.")
            }
        }
    }
}

/// What keeps every control off until this process ends, for the typed
/// `controlsOffReason` beside the message, which the read source projects.
/// `row_open`, `settings_held` and part of `record_unstored` belong to the
/// open store. Another user's first request opens another one, which reads the
/// files afresh as the next start does: `settings_held` and an unstored record
/// end there, together with the refusal of writes, and `row_open` does not,
/// because the row is in the journal all users share. A refusal that a later
/// request, read or wake-up can end is not here: the status names it otherwise
/// (`unconfirmedWrites`, `observationReason`) or not at all.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::installed) struct Lasting {
    /// The custody lost the package it was admitted by
    /// (`ReadCustody::installation_lost`).
    pub(in crate::installed) installation_lost: bool,
    /// A read job ended in an error and the reader was given up.
    pub(in crate::installed) reader_lost: bool,
    /// The process found an unclean end before it.
    pub(in crate::installed) unclean: Option<Unclean>,
    /// This process left the journal's last row unsettled and runs no write
    /// (`Storage::row_left_open`): what the next start calls
    /// `Unclean::ThermalUnsettled`.
    pub(in crate::installed) row_open: bool,
    /// The saved settings were refused at open, were not stored, or changed
    /// outside this process (`Storage::configuration_held`).
    pub(in crate::installed) settings_held: bool,
    /// A record of a change was not stored (`Storage::journal_held`) or not
    /// settled (`ReadSource::unsettled`, which no other store replaces),
    /// or the owner run's own, which the first change opens
    /// (`ActivationFailure::Uncertain`): no command was sent, and Stop closes
    /// that run where it can.
    /// It stays set beside `row_open` and `settings_held`, which name the cause
    /// then. Alone it means that nothing known was left behind.
    pub(in crate::installed) record_unstored: bool,
    /// The laptop was read and no writer serves it.
    pub(in crate::installed) no_writer: bool,
}
impl Lasting {
    /// The one mapping to the contract's reasons. What went wrong in this
    /// process comes first where it says what to do now. A row it left open
    /// comes with what the last process left: a restart does not close it. A
    /// laptop without a writer comes last, because nothing went wrong there.
    pub(in crate::installed) fn reason(self) -> Option<ControlsOff> {
        if self.installation_lost {
            return Some(ControlsOff::InstallationUnverified);
        }
        if self.reader_lost {
            return Some(ControlsOff::LaptopReadUnavailable);
        }
        match self.unclean {
            Some(Unclean::UndrainedLaunch | Unclean::UnretiredOwner) => {
                Some(ControlsOff::SessionInterrupted)
            }
            Some(Unclean::OwnerSeal | Unclean::ThermalStage | Unclean::ThermalHistory) => {
                Some(ControlsOff::SessionRecordUnreadable)
            }
            Some(Unclean::OwnerBudget) => Some(ControlsOff::SessionRecordFull),
            Some(Unclean::ThermalUnsettled) => Some(ControlsOff::ChangeUnconfirmed),
            Some(Unclean::FanOwned) => Some(ControlsOff::FansNotReturned),
            None if self.row_open => Some(ControlsOff::ChangeUnconfirmed),
            None if self.settings_held => Some(ControlsOff::SavedSettingsUnreadable),
            None if self.record_unstored => Some(ControlsOff::ChangeNotRecorded),
            None => self.no_writer.then_some(ControlsOff::ChangesNotSupported),
        }
    }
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
/// proof that it may, or why it stays recovery-only. `undrained` names the
/// earlier processes of this generation that left no drain record
/// (`Origin::undrained_launches`). It chooses between two reasons and never
/// changes whether the process may write. Old closed runs are sealed once the
/// end is known to be clean, so that the next run always has room.
pub(in crate::installed) fn clean_end(
    undrained: &Undrained,
    owner: &mut Store,
) -> Result<CleanEnd, Unclean> {
    let settled = settled_end(undrained, owner)?;
    owner.seal_closed_runs(&settled)?;
    if !owner.run_fits() {
        return Err(Unclean::OwnerBudget);
    }
    Ok(CleanEnd(()))
}

/// Whether the journal names a HyperBoost entry the process holding `owner`
/// must not take over after a clean end: any, unless the process right before
/// it in this generation `epoch`, whose launch is `latest`
/// (`InstalledPackage::latest_launch`), held the write lease, retired it and
/// is among the `undrained`.
///
/// Its Stop then failed, and a Stop that leaves OpenBlade's own HyperBoost on
/// always does (`Runtime::stop_hyperboost`). A Stop that succeeded left none
/// on. If the entry is still in the journal, a reading had shown firmware out
/// of HyperBoost and the settlement was not recorded
/// (`Runtime::settle_ownership`): a full segment, a store in doubt, a file
/// somebody held. A process that never got the lease leaves the entry whatever
/// it read, and nothing durable says what that was. In each of these a
/// HyperBoost seen now may have been entered outside OpenBlade, so this process
/// leaves it alone and settles the entry. Another generation's entry is left
/// alone too, since that generation's launches are not read. A journal that
/// cannot be read passes nothing on. After an end that was not clean this
/// process writes nothing, and its Stop names the HyperBoost it cannot exit.
#[cfg(all(
    feature = "service-hyperboost-v1",
    feature = "service-profile-triggers-v1"
))]
pub(in crate::installed) fn hyperboost_disowned(
    clean_end: &Result<CleanEnd, Unclean>,
    (latest, undrained): (Option<&str>, &Undrained),
    epoch: &str,
    owner: &Store,
) -> bool {
    if clean_end.is_err() {
        return false;
    }
    let entry = owner.journal_at_start(false).and_then(|tail| {
        crate::thermal_history::hyperboost_owner(tail.as_deref().unwrap_or_default())
    });
    match entry {
        Ok(None) => false,
        Ok(Some(_)) => !owner.last.as_ref().is_some_and(|last| {
            last.phase == Phase::Retired
                && last.epoch == epoch
                && Some(last.process.as_str()) == latest
                && undrained.holds(&last.process)
        }),
        Err(_) => true,
    }
}

/// A fold of earlier records, and what a failure of it is called.
pub(in crate::installed) type Fold<'a> = (&'a str, &'a dyn Fn(&CleanEnd) -> io::Result<()>);

/// Runs `folds` after a clean end, and none after any other, once `owner` has
/// removed the stages that earlier replaces of its own records left. A fold is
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
        let stages: &[Fold<'_>] = &[
            #[cfg(feature = "service-keyboard-driver-mode-v1")]
            (
                "Removing an unfinished keyboard Driver-mode record",
                &|clean| owner.driver_mode_remove_leftover_stage(clean),
            ),
            #[cfg(feature = "service-one-shot-laptop-controls-v1")]
            ("Removing an unfinished laptop-control record", &|clean| {
                owner.laptop_remove_leftover_stage(clean)
            }),
        ];
        failures.extend(
            stages
                .iter()
                .chain(folds)
                .filter_map(|(what, fold)| Some(failed(what, &fold(clean).err()?))),
        );
    }
    failures
}

fn settled_end(undrained: &Undrained, owner: &Store) -> Result<Settled, Unclean> {
    // The journal first: its doubt tells more than that a run is open.
    if let Some(doubt) = owner.journal_in_doubt() {
        return Err(doubt);
    }
    // A run that was only reserved never started.
    let last = owner.last.as_ref();
    if let Some(open) = last.filter(|last| matches!(last.phase, Phase::Active | Phase::Retiring)) {
        return Err(if undrained.holds(&open.process) {
            Unclean::UndrainedLaunch
        } else {
            Unclean::UnretiredOwner
        });
    }
    Ok(Settled(()))
}

impl Store {
    /// What the thermal journal holds in doubt, as Setup's retirement reads
    /// it (`WindowsNativeThermalHistory.Read` and `Rows` with
    /// `requireSettled`). Every failed read is doubt.
    fn journal_in_doubt(&self) -> Option<Unclean> {
        if !matches!(self.journal_at_start(true), Ok(None)) {
            return Some(Unclean::ThermalStage);
        }
        // The whole history is authenticated and nothing is published.
        let Ok(tail) = self.journal_at_start(false) else {
            return Some(Unclean::ThermalHistory);
        };
        rows_in_doubt(&tail.unwrap_or_default())
    }

    /// The journal, or its stage, for a decision the process makes only once:
    /// a file that somebody has open for a moment is read again until the
    /// start's time is over.
    fn journal_at_start(&self, pending: bool) -> io::Result<Option<Vec<u8>>> {
        while_held(
            Instant::now() + START_TIME,
            thermal_history_store::held_elsewhere,
            || self.journal_read_release(pending),
        )
    }
}

/// What the rows after the last roll leave in doubt. A roll closes only a
/// settled segment with no owned fan (`thermal_history::Sealed`), so
/// they decide for the whole journal.
pub(in crate::installed) fn rows_in_doubt(tail: &[u8]) -> Option<Unclean> {
    let Ok((_, last, owners)) = crate::thermal_history::rows_with_owners(tail, |_, _| Ok(()))
    else {
        return Some(Unclean::ThermalHistory);
    };
    if last.is_some_and(|row| !settled(row.progress)) {
        return Some(Unclean::ThermalUnsettled);
    }
    owners.fan.map(|_| Unclean::FanOwned)
}

#[cfg(test)]
#[path = "owner_continuity_tests.rs"]
mod tests;
