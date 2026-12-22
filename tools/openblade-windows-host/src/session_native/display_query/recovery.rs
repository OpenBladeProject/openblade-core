//! Manual-operation subset of the managed display automation recovery state.
//!
//! The file is the managed `%LOCALAPPDATA%\OpenBlade\display-automation.json`
//! read by `DisplayAutomationCheckpointStore`. Loading follows its two typed
//! readers (recovery schema 4, then legacy schema 1); any other existing file
//! is invalid and pauses automation with every field uncertain. Writes encode
//! the complete schema-4 record with the same atomic temporary-file replace.
//! Begin/Complete/Resume mirror `DisplayAutomationCoordinator`. Its automatic
//! half (Observe, MarkUnavailable and the transition) is `automatic`, selected
//! with `agent-display-automation-v1`; without it no transition is scheduled
//! after a resume.
use super::observation::Snapshot;
use crate::session_native::power_admission::EXTERNAL_UNKNOWN;
use openblade_windows_host::json_object::scan;
use serde_json::{Map, Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::PathBuf,
};

#[cfg(feature = "agent-display-automation-v1")]
mod automatic;
#[cfg(feature = "agent-display-automation-v1")]
pub(super) use automatic::{Cancel, Target, Transition, baseline};
#[cfg(all(test, feature = "agent-display-automation-v1"))]
pub(super) use automatic::{DURABILITY, Observation};

const SCHEMA: i64 = 1;
const RECOVERY_SCHEMA: i64 = 4;
pub(super) const MAXIMUM_BYTES: usize = 4096;

/// Durable storage boundary. Tests inject failures and restarts here. Named
/// in `Automation`, which the status watcher holds.
pub(in crate::session_native) trait CheckpointFile: Send {
    /// `Ok(None)` only when the file does not exist.
    fn read(&mut self) -> io::Result<Option<Vec<u8>>>;
    /// Replace the file atomically after a flushed temporary write.
    fn replace(&mut self, bytes: &[u8]) -> io::Result<()>;
}

pub(in crate::session_native) struct WindowsCheckpointFile(Option<PathBuf>);

impl WindowsCheckpointFile {
    pub(super) fn current_user() -> Self {
        Self(
            super::super::user_environment::local_app_data()
                .ok()
                .map(|root| root.join("OpenBlade").join("display-automation.json")),
        )
    }

    fn path(&self) -> io::Result<&PathBuf> {
        self.0
            .as_ref()
            .ok_or_else(|| io::Error::other("local application data is unavailable"))
    }
}

impl CheckpointFile for WindowsCheckpointFile {
    fn read(&mut self) -> io::Result<Option<Vec<u8>>> {
        let file = match File::open(self.path()?) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAXIMUM_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    fn replace(&mut self, bytes: &[u8]) -> io::Result<()> {
        let path = self.path()?;
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        let mut temporary = path.clone().into_os_string();
        temporary.push(".tmp");
        let temporary = PathBuf::from(temporary);
        {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&temporary)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        // Windows std rename replaces an existing destination (MoveFileExW).
        fs::rename(&temporary, path)
    }
}

/// Refresh rate, HDR, color profile and brightness, in managed field order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Fields {
    pub(super) refresh: bool,
    pub(super) hdr: bool,
    pub(super) color: bool,
    pub(super) brightness: bool,
}

impl Fields {
    const ALL: Self = Self {
        refresh: true,
        hdr: true,
        color: true,
        brightness: true,
    };
    #[cfg(any(test, feature = "agent-display-brightness-write-v1"))]
    pub(super) const BRIGHTNESS: Self = Self {
        refresh: false,
        hdr: false,
        color: false,
        brightness: true,
    };
    #[cfg(any(test, feature = "agent-display-hdr-write-v1"))]
    pub(super) const HDR: Self = Self {
        refresh: false,
        hdr: true,
        color: false,
        brightness: false,
    };
    #[cfg(any(test, feature = "agent-display-refresh-write-v1"))]
    pub(super) const REFRESH: Self = Self {
        refresh: true,
        hdr: false,
        color: false,
        brightness: false,
    };
    #[cfg(any(test, feature = "agent-display-color-write-v1"))]
    pub(super) const COLOR: Self = Self {
        refresh: false,
        hdr: false,
        color: true,
        brightness: false,
    };

    /// Whether any field is set on both.
    pub(super) fn overlaps(self, other: Self) -> bool {
        (self.refresh && other.refresh)
            || (self.hdr && other.hdr)
            || (self.color && other.color)
            || (self.brightness && other.brightness)
    }

    /// Managed `DisplayOwnedSettings.Include`.
    pub(super) fn include(self, other: Self) -> Self {
        Self {
            refresh: self.refresh || other.refresh,
            hdr: self.hdr || other.hdr,
            color: self.color || other.color,
            brightness: self.brightness || other.brightness,
        }
    }

    /// Each field set on `self` whose current state this snapshot observed:
    /// the native write gate's reopening rule (`Snapshot::observes`).
    fn observed_by(self, state: &Snapshot) -> Self {
        let read = |selected: bool, field: Self| selected && state.observes(field);
        Self {
            refresh: read(
                self.refresh,
                Self {
                    refresh: true,
                    ..Self::default()
                },
            ),
            hdr: read(
                self.hdr,
                Self {
                    hdr: true,
                    ..Self::default()
                },
            ),
            color: read(
                self.color,
                Self {
                    color: true,
                    ..Self::default()
                },
            ),
            brightness: read(
                self.brightness,
                Self {
                    brightness: true,
                    ..Self::default()
                },
            ),
        }
    }

    fn within(self, other: Self) -> Self {
        Self {
            refresh: self.refresh && other.refresh,
            hdr: self.hdr && other.hdr,
            color: self.color && other.color,
            brightness: self.brightness && other.brightness,
        }
    }

    fn without(self, other: Self) -> Self {
        Self {
            refresh: self.refresh && !other.refresh,
            hdr: self.hdr && !other.hdr,
            color: self.color && !other.color,
            brightness: self.brightness && !other.brightness,
        }
    }
}

/// Counts additions to the unresolved fields: a submission that may not have
/// resolved (an unconfirmed step, manual write or transition). A manual
/// completion and an explicit read compare it with the count they started
/// from, so neither clears or confirms over such an addition made after it
/// began. Pauses and holds that only latch for safety (a cancellation, a
/// pending manual operation, a failed checkpoint) are not counted: managed
/// orders those against a manual operation the same way, and a confirmed
/// manual write still resolves them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Epoch(u64);

/// A function-row step between `begin_step` and `complete_step`.
#[cfg(openblade_function_row_display)]
#[derive(Clone, Copy, Debug)]
struct Step {
    /// The field the step writes.
    fields: Fields,
    /// The source the step recorded because none was on record.
    recorded: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Succeeded = 0,
    Blocked = 1,
    Failed = 2,
    Indeterminate = 3,
}

pub(super) struct Recovery<F> {
    file: F,
    last: Option<u8>,
    application_profile_id: Option<String>,
    baseline: Option<Value>,
    owned: Fields,
    manual_hold: bool,
    paused: bool,
    uncertain: Fields,
    inherited_pause: bool,
    inherited: Fields,
    /// Fields of the manual operation between begin and complete.
    operation: Fields,
    /// Native-only per-field manual write gate. A field is set while a
    /// submission to it may be unresolved, including after restart; each is
    /// cleared only by a read that observed its current state
    /// (`Snapshot::observes`): an explicit one, or a later function-row
    /// step's for what a step left. The durable managed pause is separate.
    unresolved: Fields,
    /// A function-row step is between `begin_step` and `complete_step`. It
    /// marks only the durable record, never the pause or hold that automation
    /// schedules by.
    #[cfg(openblade_function_row_display)]
    step: Option<Step>,
    /// The unresolved fields that only an unconfirmed function-row step left:
    /// the write gate refuses every other write of such a field. The record
    /// names them, so a later step's own read resolves them after a restart
    /// too (`resolve_steps`).
    stepped: Fields,
    /// While paused: only unconfirmed steps added the pause, over an unpaused
    /// state, which the read that resolves them restores, so a manual hold
    /// they found stays held. Any other unresolved addition or a latch makes
    /// the pause no longer the steps' alone.
    step_pause: bool,
    epoch: Epoch,
    /// The epoch after the running manual operation's `begin`.
    began: Epoch,
    /// The in-memory automatic state of managed `DisplayAutomationCoordinator`.
    #[cfg(feature = "agent-display-automation-v1")]
    automatic: automatic::Automatic,
}

impl<F: CheckpointFile> Recovery<F> {
    pub(super) fn load(mut file: F) -> Self {
        let loaded = match file.read() {
            Ok(None) => Loaded::Absent,
            Ok(Some(bytes)) => parse(&bytes),
            Err(_) => Loaded::Invalid,
        };
        let mut state = Self {
            file,
            last: None,
            application_profile_id: None,
            baseline: None,
            owned: Fields::default(),
            manual_hold: false,
            paused: false,
            uncertain: Fields::default(),
            inherited_pause: false,
            inherited: Fields::default(),
            operation: Fields::default(),
            unresolved: Fields::default(),
            #[cfg(openblade_function_row_display)]
            step: None,
            stepped: Fields::default(),
            step_pause: false,
            epoch: Epoch::default(),
            began: Epoch::default(),
            #[cfg(feature = "agent-display-automation-v1")]
            automatic: automatic::Automatic::default(),
        };
        let mut stepped = Fields::default();
        match loaded {
            Loaded::Absent => {}
            Loaded::Legacy(source) => state.last = Some(source),
            Loaded::Invalid => {
                state.paused = true;
                state.uncertain = Fields::ALL;
            }
            Loaded::Recovery(record) => {
                state.last = record.last;
                state.manual_hold = record.manual_hold;
                state.paused = record.paused;
                state.uncertain = record.uncertain;
                stepped = record.stepped;
                state.step_pause = record.paused && record.step_pause;
                // Managed only restores ownership alongside a baseline.
                if record.baseline.is_some() {
                    state.baseline = record.baseline;
                    state.owned = record.owned;
                    state.application_profile_id = record.application_profile_id;
                }
            }
        }
        if state.paused {
            state.unresolved = state.uncertain;
            state.stepped = stepped.within(state.uncertain);
        }
        state
    }

    pub(super) fn unresolved(&self) -> Fields {
        self.unresolved
    }

    /// `BeginManualOperation` for a manual request affecting `fields`. `source`
    /// is the current trusted power source; a confirmed one is what managed
    /// observation would already have recorded, and a manual-external one
    /// (ExternalUnknown) never replaces the last confirmed source. Returns
    /// false when the checkpoint could not be saved.
    pub(super) fn begin(&mut self, fields: Fields, source: Option<u8>) -> bool {
        if let Some(source @ 0..=2) = source {
            self.last = Some(source);
        }
        self.inherited_pause = self.paused || self.in_flight();
        self.inherited = self.uncertain;
        #[cfg(feature = "agent-display-automation-v1")]
        self.begin_manual();
        self.manual_hold = true;
        self.paused = true;
        self.uncertain = self.uncertain.include(fields);
        self.operation = fields;
        self.baseline = None;
        self.owned = Fields::default();
        self.application_profile_id = None;
        self.began = self.epoch;
        if !self.persist() {
            self.inherited_pause = false;
            self.uncertain = self.inherited;
            self.inherited = Fields::default();
            self.operation = Fields::default();
            #[cfg(feature = "agent-display-automation-v1")]
            self.complete_manual(false);
            self.latch();
            return false;
        }
        true
    }

    /// `CompleteManualOperation` for a single-field write: an Indeterminate
    /// result leaves the operation's field unresolved.
    pub(super) fn complete(&mut self, status: Status, state: &Snapshot) {
        let unresolved = if status == Status::Indeterminate {
            self.operation
        } else {
            Fields::default()
        };
        self.complete_with(status, state, unresolved);
    }

    /// `CompleteManualOperation`, adding exactly `unresolved` (fields of this
    /// operation whose submission may be unresolved) to the native write
    /// gate. The durable managed record does not depend on it.
    ///
    /// The display operation gate serializes every operation. Should a
    /// possibly unresolved submission still be added after this operation's
    /// `begin`, the operation is overtaken: it keeps the pause and every
    /// uncertain field, never restoring or confirming over that addition.
    pub(super) fn complete_with(&mut self, status: Status, state: &Snapshot, unresolved: Fields) {
        debug_assert_eq!(unresolved.without(self.operation), Fields::default());
        let overtaken = self.epoch != self.began;
        self.unresolve(unresolved);
        let affected = self.uncertain;
        let confirmed = !overtaken && status == Status::Succeeded && state.confirms(self.uncertain);
        #[cfg(feature = "agent-display-automation-v1")]
        self.complete_manual(
            confirmed
                || (!overtaken
                    && !matches!(status, Status::Indeterminate | Status::Succeeded)
                    && !self.inherited_pause),
        );
        if confirmed {
            self.unpause();
            self.uncertain = Fields::default();
        } else if overtaken || matches!(status, Status::Indeterminate | Status::Succeeded) {
            // Managed keeps the durable pause until every affected field reads
            // back. The native write gate tracks only a possible unconfirmed
            // submission: a Succeeded write already showed its level (or
            // submitted nothing), so unrelated inherited fields must not gate it.
            self.pause();
        } else {
            self.paused = self.inherited_pause;
            self.uncertain = if self.paused {
                self.inherited
            } else {
                Fields::default()
            };
        }
        self.inherited_pause = false;
        self.inherited = Fields::default();
        self.operation = Fields::default();
        if !self.persist() {
            self.uncertain = affected;
            self.latch();
            self.unresolve(affected);
        }
        // Its own additions overtake nothing of its own.
        self.began = self.epoch;
    }

    /// A function-row step writing `fields`: a display brightness key or
    /// Fn+R. Managed `FunctionRowActionExecutor` steps the brightness through
    /// `WmiDisplayBrightnessController` and `Blade18FnActionExecutor` the
    /// refresh rate through the `DisplayProfileApplier`, both outside
    /// `DisplayAutomationCoordinator`: a step records no manual operation, so
    /// the manual hold, the pause, automation's baseline, ownership and last
    /// source stay as they are, no transition is canceled, and the next
    /// transition applies its own target over the step as managed does.
    ///
    /// Native still journals the step so it stays recoverable: while it may
    /// submit, the durable record also carries `AutomaticWritesPaused` and
    /// the uncertain `fields`, so a restart after a crash mid-step loads
    /// paused with them unresolved, as after a manual write, and names them as
    /// a step's, so the next step's own read resolves them (`resolve_step`).
    ///
    /// `source` is the current trusted power source. With no source on record,
    /// a confirmed one becomes the record's source, as managed observation of
    /// that status would record it; otherwise (manual external power) only a
    /// held record is admitted, and the step is refused without changing
    /// anything. An unwritable checkpoint latches, as every failed checkpoint
    /// does. Returns false when the step may not start.
    #[cfg(openblade_function_row_display)]
    pub(super) fn begin_step(&mut self, fields: Fields, source: Option<u8>) -> bool {
        let previous = self.last;
        let recorded = source
            .filter(|source| (0..=2).contains(source))
            .filter(|_| previous.is_none());
        let last = previous.or(recorded);
        if !recovery_source_admitted(
            last.unwrap_or(EXTERNAL_UNKNOWN),
            self.manual_hold,
            self.application_profile_id.is_some(),
            self.baseline.is_some(),
            self.owned,
        ) {
            return false;
        }
        self.last = last;
        self.step = Some(Step { fields, recorded });
        if self.persist() {
            return true;
        }
        self.step = None;
        self.last = previous;
        self.latch();
        false
    }

    /// The step's result. Only an Indeterminate step changes recovery state:
    /// as an unconfirmed manual write does, it pauses automatic writes and
    /// leaves its fields unresolved, and the pending transition is canceled so
    /// none can clear that pause first. Unlike one, a later step's own read
    /// resolves it, and a step that found automation unpaused restores that
    /// state then instead of ending a manual hold (`resolve_steps`).
    ///
    /// `source` is the trusted power source now. A source the step recorded
    /// that it no longer matches, because the power context moved during the
    /// step, is not kept where a record without one is admitted (a hold that
    /// owns nothing); otherwise the record keeps the source the step was
    /// admitted under.
    #[cfg(openblade_function_row_display)]
    pub(super) fn complete_step(&mut self, status: Status, source: Option<u8>) {
        debug_assert!(self.step.is_some());
        let Some(Step { fields, recorded }) = self.step.take() else {
            return;
        };
        if recorded.is_some()
            && self.last == recorded
            && source != recorded
            && recovery_source_admitted(
                EXTERNAL_UNKNOWN,
                self.manual_hold,
                self.application_profile_id.is_some(),
                self.baseline.is_some(),
                self.owned,
            )
        {
            self.last = None;
        }
        // A field already in doubt stays that doubt's.
        let own = fields.without(self.uncertain);
        if status == Status::Indeterminate {
            let alone = self.paused_by_steps();
            self.paused = true;
            self.leave_doubt(fields, own);
            #[cfg(feature = "agent-display-automation-v1")]
            self.cancel_for_step();
            self.step_pause = alone;
        }
        if !self.persist() {
            // The durable record still shows the step in flight.
            self.latch();
            self.leave_doubt(fields, own);
        }
    }

    /// A step may have changed `fields`, of which `own` had no other doubt.
    #[cfg(openblade_function_row_display)]
    fn leave_doubt(&mut self, fields: Fields, own: Fields) {
        self.uncertain = self.uncertain.include(fields);
        self.unresolve(fields);
        self.stepped = self.stepped.include(own);
    }

    /// The current epoch, while an unconfirmed step left any of `fields` in
    /// doubt: what a read that may resolve it takes first.
    #[cfg(openblade_function_row_display)]
    pub(super) fn step_doubt(&self, fields: Fields) -> Option<Epoch> {
        self.stepped.overlaps(fields).then_some(self.epoch)
    }

    /// `resolve_steps` for the read of a function-row step of `fields`, taken
    /// at epoch `taken`. True when it resolved a doubt: automation may then
    /// run again, which the caller lets it with `resume_after_step` once its
    /// own write is done, because scheduling a transition moves the power
    /// context that write was admitted under.
    #[cfg(openblade_function_row_display)]
    pub(super) fn resolve_step(&mut self, fields: Fields, state: &Snapshot, taken: Epoch) -> bool {
        let doubted = self.stepped;
        taken == self.epoch && self.resolve_steps(fields, state) && self.stepped != doubted
    }

    /// Schedule the target that a resolved step's pause withheld, if any.
    #[cfg(openblade_function_row_display)]
    pub(super) fn resume_after_step(&mut self) {
        #[cfg(feature = "agent-display-automation-v1")]
        self.resume_gated();
    }

    /// Resolve what unconfirmed function-row steps left in those `fields`
    /// whose state this read observed, and the pause once it was only theirs
    /// and no doubt is left. Every other doubt keeps its field and the pause,
    /// and a manual hold stays. Nothing is submitted.
    ///
    /// A step's doubt needs only `Snapshot::observes`, as the write gate
    /// does: managed pauses nothing for a step, so its complete readback
    /// decides only the pauses it has itself. False when the checkpoint could
    /// not be saved, which latches and resolves nothing.
    fn resolve_steps(&mut self, fields: Fields, state: &Snapshot) -> bool {
        let resolved = self.stepped.within(fields).observed_by(state);
        if resolved == Fields::default() {
            return true;
        }
        let doubts = (self.stepped, self.unresolved, self.uncertain);
        self.stepped = self.stepped.without(resolved);
        self.unresolved = self.unresolved.without(resolved);
        self.uncertain = self.uncertain.without(resolved);
        if self.step_pause && self.uncertain == Fields::default() {
            self.unpause();
        }
        if self.persist() {
            return true;
        }
        (self.stepped, self.unresolved, self.uncertain) = doubts;
        self.latch();
        false
    }

    /// Whether the pause that a step's doubt needs is only steps': it finds
    /// automation unpaused, or paused by other steps alone.
    fn paused_by_steps(&self) -> bool {
        if self.paused {
            self.step_pause
        } else {
            !self.in_flight()
        }
    }

    /// The current epoch. An explicit read takes it before reading.
    pub(super) fn epoch(&self) -> Epoch {
        self.epoch
    }

    /// `explicit_read_from` for a state read just now.
    #[cfg(test)]
    pub(super) fn explicit_read(&mut self, state: &Snapshot) -> bool {
        self.explicit_read_from(state, self.epoch)
    }

    /// `ResumeAfterSuccessfulExplicitRead`, plus the native per-field gate:
    /// the read clears exactly the unresolved fields whose state it observed,
    /// and a target that gate refused is then scheduled again. The managed
    /// pause still resumes only on a complete readback.
    ///
    /// `taken` is the epoch from before the read began. A read that predates
    /// an unresolved addition resolves nothing: neither the pause nor the
    /// per-field gate, and it schedules nothing. Only the gate serializing
    /// every operation makes this unreachable in production; were it reached,
    /// the next explicit query would resolve both.
    ///
    /// What unconfirmed function-row steps left resolves first and on its own
    /// (`resolve_steps`), so a pause that was only theirs ends without ending
    /// a manual hold, and only a target it withheld is scheduled.
    pub(super) fn explicit_read_from(&mut self, state: &Snapshot, taken: Epoch) -> bool {
        if taken != self.epoch {
            return false;
        }
        let paused = self.paused;
        #[cfg(feature = "agent-display-automation-v1")]
        let unresolved = self.unresolved;
        if !self.resolve_steps(Fields::ALL, state) {
            return false;
        }
        self.unresolved = self.unresolved.without(self.unresolved.observed_by(state));
        if !self.paused || self.last.is_none() || !state.confirms(self.uncertain) {
            #[cfg(feature = "agent-display-automation-v1")]
            if self.unresolved != unresolved {
                self.resume_gated();
            }
            return paused && !self.paused;
        }
        let reconciled = self.uncertain;
        self.unpause();
        self.manual_hold = false;
        self.uncertain = Fields::default();
        if !self.persist() {
            self.uncertain = reconciled;
            self.latch();
            return false;
        }
        #[cfg(feature = "agent-display-automation-v1")]
        self.resume_latest();
        true
    }

    /// Managed `automaticWriteInFlight`; never without display automation.
    #[cfg(not(feature = "agent-display-automation-v1"))]
    fn in_flight(&self) -> bool {
        false
    }

    /// The fields of a function-row step between `begin_step` and
    /// `complete_step`.
    fn stepping(&self) -> Option<Fields> {
        #[cfg(openblade_function_row_display)]
        return self.step.map(|step| step.fields);
        #[cfg(not(openblade_function_row_display))]
        None
    }

    fn latch(&mut self) {
        self.pause();
        self.manual_hold = true;
    }

    /// A pause that is not, or no longer, only function-row steps'.
    fn pause(&mut self) {
        self.paused = true;
        self.step_pause = false;
    }

    fn unpause(&mut self) {
        self.paused = false;
        self.step_pause = false;
    }

    /// Add `fields` to the unresolved fields, counting the addition. No doubt
    /// about them is then a step's alone.
    fn unresolve(&mut self, fields: Fields) {
        if fields != Fields::default() {
            self.unresolved = self.unresolved.include(fields);
            self.stepped = self.stepped.without(fields);
            self.epoch.0 = self.epoch.0.wrapping_add(1);
        }
    }

    /// Managed `TryRecordRecoveryState(lastConfirmedPowerSource ?? ExternalUnknown)`
    /// through `SaveRecovery`, which admits ExternalUnknown only as a durable
    /// manual hold that owns nothing.
    fn persist(&mut self) -> bool {
        let source = self.last.unwrap_or(EXTERNAL_UNKNOWN);
        if !recovery_source_admitted(
            source,
            self.manual_hold,
            self.application_profile_id.is_some(),
            self.baseline.is_some(),
            self.owned,
        ) {
            return false;
        }
        let stepping = self.stepping();
        let step = stepping.unwrap_or_default();
        let uncertain = self.uncertain.include(step);
        let paused = self.paused || self.in_flight() || stepping.is_some();
        let mut record = json!({
            "SchemaVersion": RECOVERY_SCHEMA,
            "LastReconciledPowerSource": source,
            "ApplicationProfileId": self.application_profile_id,
            "Baseline": self.baseline,
            "OwnedRefreshRate": self.owned.refresh,
            "OwnedHdr": self.owned.hdr,
            "OwnedColorProfile": self.owned.color,
            "OwnedBrightness": self.owned.brightness,
            "ManualHold": self.manual_hold,
            "AutomaticWritesPaused": paused,
            "UncertainRefreshRate": uncertain.refresh,
            "UncertainHdr": uncertain.hdr,
            "UncertainColorProfile": uncertain.color,
            "UncertainBrightness": uncertain.brightness,
        });
        // Native members, only while there is such a doubt. Managed ignores
        // them, and its next checkpoint drops them.
        let stepped = self
            .stepped
            .within(uncertain)
            .include(step.without(self.uncertain));
        if paused && stepped != Fields::default() {
            record[STEP_REFRESH] = stepped.refresh.into();
            record[STEP_BRIGHTNESS] = stepped.brightness.into();
            record[STEP_PAUSE] = self.paused_by_steps().into();
        }
        match serde_json::to_vec(&record) {
            Ok(bytes) if bytes.len() <= MAXIMUM_BYTES => self.file.replace(&bytes).is_ok(),
            _ => false,
        }
    }

    #[cfg(test)]
    pub(super) fn file(&mut self) -> &mut F {
        &mut self.file
    }

    #[cfg(test)]
    pub(super) fn flags(&self) -> (bool, bool, Fields) {
        (self.manual_hold, self.paused, self.uncertain)
    }
}

enum Loaded {
    Absent,
    Legacy(u8),
    Recovery(Record),
    Invalid,
}

struct Record {
    /// The last confirmed source; None for an admitted ExternalUnknown hold.
    last: Option<u8>,
    application_profile_id: Option<String>,
    baseline: Option<Value>,
    owned: Fields,
    manual_hold: bool,
    paused: bool,
    uncertain: Fields,
    /// The doubts and the pause the record names as a function-row step's.
    stepped: Fields,
    step_pause: bool,
}

/// Native members of the record: which uncertain fields only an unconfirmed
/// function-row step left, and whether the pause is only for them. A record
/// without them, from managed or an earlier build, leaves both to an explicit
/// read; so does one whose member is not `true`, which no reader refuses.
const STEP_REFRESH: &str = "FunctionRowStepRefreshRate";
const STEP_BRIGHTNESS: &str = "FunctionRowStepBrightness";
const STEP_PAUSE: &str = "FunctionRowStepPause";

fn parse(bytes: &[u8]) -> Loaded {
    if bytes.is_empty() || bytes.len() > MAXIMUM_BYTES {
        return Loaded::Invalid;
    }
    // System.Text.Json's default MaxDepth rejects deeper documents, including
    // nesting inside members neither reader binds or a shadowed duplicate. The
    // scan runs on the raw tokens because a parsed map keeps only the last one.
    // It also refuses serde_json's private number/raw-value tokens, which this
    // crate's arbitrary_precision/raw_value features would read as typed values,
    // and an integer "-0": serde_json reads it as 0, System.Text.Json refuses it
    // for the unsigned Byte member, so refuse it anywhere (stricter).
    if !scan(bytes).is_some_and(|scan| !scan.negative_zero && scan.depth <= MAXIMUM_DEPTH) {
        return Loaded::Invalid;
    }
    // The managed readers type-check every occurrence of a bound member, so a
    // shadowed duplicate can make them refuse a document whose last value is
    // valid. Refuse duplicate members at every depth (stricter, never weaker).
    if openblade_domain::thermal_history::validate_json_members(bytes).is_err() {
        return Loaded::Invalid;
    }
    let Ok(Value::Object(object)) = serde_json::from_slice::<Value>(bytes) else {
        return Loaded::Invalid;
    };
    if let Some(record) = recovery(&object) {
        return Loaded::Recovery(record);
    }
    // The legacy reader binds only these two members of the same document; a
    // missing source defaults to PluggedIn (0), as in the typed managed record.
    match (
        integer(&object, "SchemaVersion"),
        integer(&object, "LastReconciledPowerSource"),
    ) {
        (Some(Some(SCHEMA)), Some(source)) => match source.unwrap_or(0) {
            source @ 0..=2 => Loaded::Legacy(source as u8),
            _ => Loaded::Invalid,
        },
        _ => Loaded::Invalid,
    }
}

const MAXIMUM_DEPTH: usize = 64;

/// Typed System.Text.Json default semantics: case-sensitive names, missing
/// members default, unknown members ignored, and a wrong type rejects the
/// whole document. `Some(None)` is a missing member.
fn recovery(object: &Map<String, Value>) -> Option<Record> {
    let schema = integer(object, "SchemaVersion")?.unwrap_or(0);
    let last = integer(object, "LastReconciledPowerSource")?.unwrap_or(0);
    let application_profile_id = match object.get("ApplicationProfileId") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if guid(id) => Some(id.clone()),
        Some(_) => return None,
    };
    let baseline = match object.get("Baseline") {
        None | Some(Value::Null) => None,
        Some(value @ Value::Object(settings)) if valid_settings(settings) => Some(value.clone()),
        Some(_) => return None,
    };
    let flag = |name| boolean(object, name);
    let step = |name| object.get(name) == Some(&Value::Bool(true));
    let record = Record {
        last: None,
        application_profile_id,
        baseline,
        owned: Fields {
            refresh: flag("OwnedRefreshRate")?,
            hdr: flag("OwnedHdr")?,
            color: flag("OwnedColorProfile")?,
            brightness: flag("OwnedBrightness")?,
        },
        manual_hold: flag("ManualHold")?,
        paused: flag("AutomaticWritesPaused")?,
        uncertain: Fields {
            refresh: flag("UncertainRefreshRate")?,
            hdr: flag("UncertainHdr")?,
            color: flag("UncertainColorProfile")?,
            brightness: flag("UncertainBrightness")?,
        },
        stepped: Fields {
            refresh: step(STEP_REFRESH),
            brightness: step(STEP_BRIGHTNESS),
            ..Fields::default()
        },
        step_pause: step(STEP_PAUSE),
    };
    let admitted = recovery_source_admitted(
        last,
        record.manual_hold,
        record.application_profile_id.is_some(),
        record.baseline.is_some(),
        record.owned,
    );
    (schema == RECOVERY_SCHEMA && admitted).then_some(Record {
        last: (0..=2).contains(&last).then_some(last as u8),
        ..record
    })
}

/// Managed `IsRecoverySourceAdmitted`: a confirmed source, or ExternalUnknown
/// as a durable manual hold that owns no application, baseline or field.
fn recovery_source_admitted(
    source: impl Into<i64>,
    manual_hold: bool,
    application: bool,
    baseline: bool,
    owned: Fields,
) -> bool {
    match source.into() {
        0..=2 => true,
        source => {
            source == i64::from(EXTERNAL_UNKNOWN)
                && manual_hold
                && !application
                && !baseline
                && owned == Fields::default()
        }
    }
}

/// A present member must be a JSON integer representable as Int32.
fn integer(object: &Map<String, Value>, name: &str) -> Option<Option<i64>> {
    match object.get(name) {
        None => Some(None),
        Some(Value::Number(number)) => number
            .as_i64()
            .filter(|value| i32::try_from(*value).is_ok())
            .map(Some),
        Some(_) => None,
    }
}

fn boolean(object: &Map<String, Value>, name: &str) -> Option<bool> {
    match object.get(name) {
        None => Some(false),
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => None,
    }
}

pub(super) fn guid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn valid_settings(settings: &Map<String, Value>) -> bool {
    let text = |name| {
        matches!(
            settings.get(name),
            None | Some(Value::Null | Value::String(_))
        )
    };
    text("RefreshRateKey")
        && text("ColorProfileKey")
        && matches!(
            settings.get("HdrEnabled"),
            None | Some(Value::Null | Value::Bool(_))
        )
        && match settings.get("BrightnessPercent") {
            None | Some(Value::Null) => true,
            Some(Value::Number(number)) => number.as_u64().is_some_and(|value| value <= 255),
            Some(_) => false,
        }
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
