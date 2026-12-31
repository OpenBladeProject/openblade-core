//! Durable ownership history outside replaceable epochs. Process exit, reboot,
//! lock abandonment and SCM STOPPED never create a Retired record.
#![allow(dead_code)]
use super::{Authority, AuthorityEpoch, OwnerLease, Ownership};
use crate::discovery::performance::Admission;
use crate::native_owner_record::{
    MAXIMUM_RECORDS, Phase, RUN_RECORDS, Record, Runs, deny, digest, hex, require_transition,
};
use crate::{
    loaded_origin::Origin,
    sealed_files::{Folder, Unpublished, record_end},
    windows_protected_path::{self as paths, Policy},
};
#[cfg(feature = "service-thermal-mutation-v1")]
use std::io::{Seek, Write};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use windows_sys::{
    Wdk::Storage::FileSystem::{
        FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT,
    },
    Win32::Storage::FileSystem::{FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ},
};

#[path = "owner_custody.rs"]
mod custody;
#[path = "owner_history.rs"]
mod history;
#[cfg(feature = "service-thermal-mutation-v1")]
#[path = "owner_retirement.rs"]
mod retirement;
#[cfg(feature = "service-thermal-mutation-v1")]
#[path = "owner_seal.rs"]
mod seal;

#[cfg(feature = "service-thermal-mutation-v1")]
#[path = "thermal_history_store.rs"]
mod thermal_history_store;
#[cfg(feature = "service-thermal-mutation-v1")]
pub(in crate::installed) use thermal_history_store::{SegmentCount, held_elsewhere};

#[cfg(feature = "service-thermal-mutation-v1")]
#[path = "owner_continuity.rs"]
pub(in crate::installed) mod continuity;

#[cfg(feature = "service-keyboard-driver-mode-v1")]
#[path = "driver_mode_record_store.rs"]
mod driver_mode_record_store;

#[cfg(all(
    test,
    feature = "service-thermal-mutation-v1",
    not(feature = "service-one-shot-laptop-controls-v1")
))]
#[path = "laptop_pending_absent_tests.rs"]
mod laptop_pending_absent_tests;
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[path = "laptop_pending_store.rs"]
mod laptop_pending_store;

#[cfg(all(
    test,
    feature = "service-thermal-mutation-v1",
    not(feature = "service-keyboard-driver-mode-v1")
))]
#[path = "driver_mode_record_absent_tests.rs"]
mod driver_mode_record_absent_tests;
#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
#[path = "durable_owner_fixture.rs"]
pub(in crate::installed) mod fixture;

#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
type OwnerCheck =
    Arc<dyn Fn(&crate::native_owner_record::Owner<'_>, bool) -> io::Result<()> + Send + Sync>;
#[cfg(test)]
type BoundaryCheck = Arc<dyn Fn(&str) -> io::Result<()> + Send + Sync>;

/// What the publication of an owner record does about a program that holds
/// its stages.
#[derive(Clone, Copy)]
enum Holder {
    /// Waits for it (`Folder::publish_record`).
    Await,
    /// Leaves the wait to the caller, whom others are waiting for
    /// (`Folder::publish_once`).
    Leave,
}

/// Where `Store::replace_staged` publishes.
#[cfg(feature = "service-thermal-mutation-v1")]
struct Staged {
    stage: &'static str,
    target: &'static str,
    /// The `history_boundary` label of its crash points.
    boundary: &'static str,
    /// The fatal admission a stage of the wrong identity or protection is.
    protection: &'static str,
}

pub(in crate::installed) struct Store {
    /// Declared before `lock`, so an orderly end closes its files before
    /// another process can take the owner writer and open them.
    #[cfg(feature = "service-thermal-mutation-v1")]
    kept: std::cell::Cell<Option<thermal_history_store::Kept>>,
    #[cfg(feature = "service-thermal-mutation-v1")]
    segments: SegmentCount,
    /// The change whose files this process created and has not finished.
    #[cfg(feature = "service-thermal-mutation-v1")]
    rolling: std::cell::Cell<Option<crate::thermal_history::Change>>,
    /// How long this process last took to authenticate every sealed segment.
    #[cfg(feature = "service-thermal-mutation-v1")]
    authenticated: std::cell::Cell<std::time::Duration>,
    last_file: custody::LastRecord,
    root: File,
    _ancestors: Vec<File>,
    lock: File,
    path: PathBuf,
    last: Option<Record>,
    runs: Runs,
    files: history::Files,
    /// Why this process could not finish sealing old runs (`owner_seal`).
    #[cfg(feature = "service-thermal-mutation-v1")]
    seal_failure: Option<io::Error>,
    /// How long a start seals them (`sealed_files::FOLD_TIME`).
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(in crate::installed) fold_time: std::time::Duration,
    activated_here: bool,
    /// The owner record that this process tried to publish and that may be in
    /// place or not. Nothing is published after it.
    in_doubt: Option<Record>,
    #[cfg(feature = "service-thermal-mutation-v1")]
    battery_producers:
        Mutex<std::collections::BTreeMap<String, crate::native_package::HistoricalBatteryProducer>>,
    #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
    pub(in crate::installed) battery_producer_fixture: Option<OwnerCheck>,
    #[cfg(test)]
    verifier: Option<crate::installed::FileVerifier>,
    #[cfg(test)]
    pub(in crate::installed) history_boundary: Option<BoundaryCheck>,
}
impl Store {
    fn open() -> io::Result<Self> {
        let path = crate::service_install_identity::known_folder(
            &windows_sys::Win32::UI::Shell::FOLDERID_ProgramData,
        )?
        .join("OpenBlade.NativeEpochs")
        .join("owner");
        let (root, ancestors, _) = paths::pin_root(&path)?;
        paths::require_ntfs(&root)?;
        for (i, a) in ancestors.iter().enumerate() {
            if i + 1 == ancestors.len() {
                paths::verify_descriptor(a, paths::accepts_public_native_root)?;
            } else {
                paths::verify_security(
                    a,
                    if i + 2 == ancestors.len() {
                        Policy::PROGRAM_DATA
                    } else {
                        Policy::ANCESTOR
                    },
                )?;
            }
        }
        paths::verify_security(&root, Policy::ROOT)?;
        let lock = open(&root, "writer.lock", false)?;
        let mut result = Self {
            #[cfg(feature = "service-thermal-mutation-v1")]
            kept: Default::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            segments: Default::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            rolling: Default::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            authenticated: Default::default(),
            root,
            _ancestors: ancestors,
            lock,
            path,
            last: None,
            last_file: Default::default(),
            runs: Runs::default(),
            files: Default::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            seal_failure: None,
            #[cfg(feature = "service-thermal-mutation-v1")]
            fold_time: crate::sealed_files::FOLD_TIME,
            activated_here: false,
            in_doubt: None,
            #[cfg(feature = "service-thermal-mutation-v1")]
            battery_producers: Default::default(),
            #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
            battery_producer_fixture: None,
            #[cfg(test)]
            verifier: None,
            #[cfg(test)]
            history_boundary: None,
        };
        result.load_history()?;
        Ok(result)
    }
    #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
    pub(in crate::installed) fn injected(
        root: File,
        path: PathBuf,
        verify: crate::installed::FileVerifier,
    ) -> io::Result<Self> {
        verify(&root)?;
        let lock = paths::open_relative(
            &root,
            OsStr::new("writer.lock"),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            0,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        paths::check_regular_file(&lock)?;
        verify(&lock)?;
        let mut store = Self {
            #[cfg(feature = "service-thermal-mutation-v1")]
            kept: Default::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            segments: Default::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            rolling: Default::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            authenticated: Default::default(),
            root,
            _ancestors: vec![],
            lock,
            path,
            last: None,
            last_file: Default::default(),
            runs: Runs::default(),
            files: Default::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            seal_failure: None,
            #[cfg(feature = "service-thermal-mutation-v1")]
            fold_time: std::time::Duration::from_secs(60),
            activated_here: false,
            in_doubt: None,
            #[cfg(feature = "service-thermal-mutation-v1")]
            battery_producers: Default::default(),
            #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
            battery_producer_fixture: None,
            verifier: Some(verify),
            history_boundary: None,
        };
        store.load_history()?;
        Ok(store)
    }
    #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
    pub(in crate::installed) fn activate_injected(
        &mut self,
        record: Record,
    ) -> Result<(), Unpublished> {
        self.activate_bound(record)
    }
    /// Opens the owner run of this process, or goes on opening it. Only
    /// authenticated ReadLease custody calls this after actual reader drain.
    /// It needs the proof of a clean end before this process. A failure that
    /// leaves nothing in doubt may be tried again.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(in crate::installed) fn activate_first(
        &mut self,
        origin: &Origin,
        nonce: String,
        _clean: &continuity::CleanEnd,
    ) -> Result<(), Unpublished> {
        let artifact = origin
            .verify()
            .and_then(|()| origin.mutation_artifact())
            .and_then(|artifact| origin.committed()?.then_some(artifact).ok_or_else(deny))
            .map_err(Unpublished::certainly)?;
        self.activate_bound(Record {
            phase: Phase::Reserved,
            sequence: 1,
            predecessor: "0".repeat(64),
            installation: origin.installation.clone(),
            epoch: origin.epoch.clone(),
            artifact,
            process: format!("{}:{}", origin.pid, origin.created),
            nonce,
        })
    }
    /// Takes the steps of an activation that this process has not taken yet:
    /// Reserved, Active, and the proof of that last record. Each waits for no
    /// holder longer than one try does, and a step that certainly changed
    /// nothing may be taken again. None follows a record in doubt. The thread
    /// that waits has requests to answer, so both records share one time.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn activate_bound(&mut self, reservation: Record) -> Result<(), Unpublished> {
        if self.in_doubt.is_some() {
            return Err(Unpublished::perhaps(deny()));
        }
        let until = record_end();
        if !self.continues(&reservation) {
            let reservation = self
                .admit_reservation(reservation)
                .map_err(Unpublished::certainly)?;
            self.publish(reservation, until, Holder::Leave)?;
        }
        if !self.activated_here {
            self.advance(Phase::Active, until, Holder::Leave)?;
            self.activated_here = true;
        }
        self.hold_last().map_err(Unpublished::certainly)
    }
    /// Whether the history ends in the run that `reservation` opens and this
    /// process is still activating it.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn continues(&self, reservation: &Record) -> bool {
        self.last.as_ref().is_some_and(|last| {
            let reached = if self.activated_here {
                Phase::Active
            } else {
                Phase::Reserved
            };
            last.phase == reached
                && reservation.phase == Phase::Reserved
                && *last
                    == Record {
                        phase: reached,
                        sequence: last.sequence,
                        predecessor: last.predecessor.clone(),
                        ..reservation.clone()
                    }
        })
    }
    /// `reservation` as the next record of the history, if it may be one.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn admit_reservation(&self, mut reservation: Record) -> io::Result<Record> {
        if self.activated_here
            || reservation.phase != Phase::Reserved
            || !hex(&reservation.nonce, 64)
        {
            return Err(deny());
        }
        if let Some(prior) = &self.last {
            reservation.sequence = prior.sequence.checked_add(1).ok_or_else(deny)?;
            reservation.predecessor = digest(&prior.bytes());
            require_transition(prior, &reservation)?;
        }
        if !self.run_fits() || self.reserved_before(&reservation) {
            return Err(deny());
        }
        Record::parse(&reservation.bytes())?;
        Ok(reservation)
    }
    /// Ends the runs of this process at Stop, by `until`: its owner run, then
    /// its read run, whose record `publish` writes. An owner run left in doubt
    /// therefore keeps the read run open.
    pub(in crate::installed) fn retire_runs(
        &mut self,
        until: Instant,
        publish: impl FnOnce(Instant) -> io::Result<()>,
    ) -> io::Result<()> {
        #[cfg(feature = "service-thermal-mutation-v1")]
        self.retire_active(until)?;
        publish(until)
    }
    /// Whether the record files of a whole run still fit in their bound. A
    /// run that did not would leave a history neither reader could load or
    /// retire.
    fn run_fits(&self) -> bool {
        self.files.records + RUN_RECORDS <= MAXIMUM_RECORDS
    }
    /// Whether `reservation` names a run or an owner this history already
    /// holds: a process opens one run of a generation, and a nonce names one
    /// Active owner.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn reserved_before(&self, reservation: &Record) -> bool {
        self.runs.opened(reservation) || self.runs.owner(&reservation.nonce).is_some()
    }
    fn reserve(&mut self, origin: &Origin, artifact: String, nonce: String) -> io::Result<()> {
        origin.verify()?;
        if !origin.committed()? || !hex(&nonce, 64) {
            return Err(deny());
        }
        let prior = self.last.as_ref().ok_or_else(deny)?;
        // The first native generation has no predecessor certificate: actual
        // coordinated managed handoff is still required and cannot be guessed.
        // This path carries no proof of a clean end (`continuity`), so it keeps
        // one run for each generation.
        if prior.phase != Phase::Retired || prior.epoch == origin.epoch {
            return Err(deny());
        }
        let next = Record {
            phase: Phase::Reserved,
            sequence: prior.sequence.checked_add(1).ok_or_else(deny)?,
            predecessor: digest(&prior.bytes()),
            installation: origin.installation.clone(),
            epoch: origin.epoch.clone(),
            artifact,
            process: format!("{}:{}", origin.pid, origin.created),
            nonce,
        };
        self.publish(next, record_end(), Holder::Await)
            .map_err(Into::into)
    }
    fn advance(&mut self, phase: Phase, until: Instant, holder: Holder) -> Result<(), Unpublished> {
        let next = self.next(phase).map_err(Unpublished::certainly)?;
        self.publish(next, until, holder)
    }
    /// The record that takes the last run to `phase`.
    fn next(&self, phase: Phase) -> io::Result<Record> {
        let prior = self.last.as_ref().ok_or_else(deny)?;
        Ok(Record {
            phase,
            sequence: prior.sequence.checked_add(1).ok_or_else(deny)?,
            predecessor: digest(&prior.bytes()),
            ..prior.clone()
        })
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(in crate::installed) fn verify_journal_custody(&self) -> io::Result<()> {
        self.owner_custody().map_err(|cause| {
            crate::installed::readiness::thermal_mutation::fatal_admission_over(
                "Original protected thermal owner custody changed or cannot be authenticated.",
                cause,
            )
        })
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(in crate::installed) fn journal_read(&self, pending: bool) -> io::Result<Option<Vec<u8>>> {
        use crate::thermal_history::Backend;
        let files = thermal_history_store::History::new(self);
        if pending {
            return files.read(
                crate::thermal_history::PENDING,
                crate::thermal_history::SEGMENT + 2048,
            );
        }
        // Only the process that began a roll finishes it.
        let (view, kept) = if self.may_finish_roll().is_some() {
            let (view, kept) = self.journal_view(&files)?;
            (view, Some(kept))
        } else {
            self.journal_observed(&files)?
        };
        if let Some(kept) = kept {
            self.keep(kept, files);
        }
        Ok(view.physical.map(|_| view.tail))
    }
    /// The unfinished roll or compaction that is this process's own. A run whose
    /// retirement may have been published writes nothing any more.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn may_finish_roll(&self) -> Option<crate::thermal_history::Change> {
        self.rolling.get().filter(|_| self.in_doubt.is_none())
    }
    #[cfg(all(
        feature = "service-thermal-mutation-v1",
        feature = "service-diagnostics-export-v1"
    ))]
    pub(in crate::installed) fn segments(&self) -> SegmentCount {
        self.segments.clone()
    }
    /// Appends rows: `bytes` is the whole new tail, over the `expected` one.
    ///
    /// Its reads are the active journal three times, the sealed names once
    /// (`journal_head`) and the stage it wrote. The first proves that the rows
    /// extend what is on disk, after the segments this process authenticated;
    /// the second, right before the rename, that this is still what the rename
    /// replaces; the third, through a new open, that the name now holds the
    /// rows. Each first proves the owner custody (`History::read`).
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(in crate::installed) fn journal_replace(
        &self,
        expected: Option<&[u8]>,
        bytes: &[u8],
    ) -> io::Result<()> {
        use crate::thermal_history::{ACTIVE, Backend, PENDING, SEGMENT};
        self.verify_journal_custody()?;
        self.validate_journal_owners(bytes).map_err(|_| {
            crate::installed::readiness::thermal_mutation::fatal_admission(
                "Thermal settlement original owner binding is invalid.",
            )
        })?;
        let files = thermal_history_store::History::new(self);
        let (view, kept) = self.journal_head(&files)?;
        // The rows on disk are validated as the head of the ones that replace
        // them, so a replacement that is not an append is refused, and so is
        // one that would complete a torn last row.
        if bytes.len() > SEGMENT
            || view.tail.last().is_some_and(|end| *end != b'\n')
            || view.physical.as_ref().map(|_| view.tail.as_slice()) != expected
            || !bytes.starts_with(&view.tail)
        {
            return Err(deny());
        }
        kept.sealed
            .continues(bytes, &view.dropped, |e, r| self.join_row(e, r))?;
        let physical = kept.sealed.active(&view.dropped, bytes);
        self.replace_staged(
            Staged {
                stage: PENDING,
                target: ACTIVE,
                boundary: "journal",
                protection: "Thermal settlement staging protection is invalid.",
            },
            &physical,
            &|| Ok(files.read(ACTIVE, SEGMENT + 2048)? == view.physical),
            &|| Ok(files.read(ACTIVE, SEGMENT + 2048)?.as_ref() == Some(&physical)),
        )?;
        self.keep(kept, files);
        Ok(())
    }
    /// `ReadCustody::journal_settle_hyperboost`, as this process's own Active
    /// owner.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(in crate::installed) fn journal_settle_hyperboost(
        &self,
        expected: &[u8],
        request: &str,
        limit: usize,
    ) -> io::Result<Vec<u8>> {
        let owner = &self.active_here()?.nonce;
        // Nothing is written yet, so a file that somebody has open for a moment
        // is read again, as before a request's rows (`Storage::reserve_rows`).
        let until = Instant::now() + super::super::thermal_storage::RESERVE_AGAIN;
        let read = |pending| {
            crate::held_file::while_held(until, held_elsewhere, || self.journal_read(pending))
        };
        if read(true)?.is_some() || read(false)?.as_deref() != Some(expected) {
            return Err(deny());
        }
        let settled = crate::thermal_history::settle_hyperboost(expected, request, owner, limit)?;
        self.journal_replace(Some(expected), &settled)?;
        Ok(settled)
    }
    /// The owner record of the generation that may write: the last one,
    /// Active, made by this process.
    #[cfg(any(
        feature = "service-keyboard-driver-mode-v1",
        all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        )
    ))]
    fn active_here(&self) -> io::Result<&Record> {
        self.last
            .as_ref()
            .filter(|last| self.activated_here && last.phase == Phase::Active)
            .ok_or_else(deny)
    }
    /// Publishes `physical` as `names.target` through its same-directory
    /// stage: created new (a stage left behind refuses), its identity and
    /// protection checked, written, flushed and read back, then renamed over
    /// the target only while `unchanged` still holds, waiting for a holder no
    /// longer than `held_file` allows, and flushed again. It succeeds only when
    /// `published` then confirms the result. A failure at any point leaves the
    /// stage, or the renamed target, as evidence: nothing is cleaned up.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn replace_staged(
        &self,
        names: Staged,
        physical: &[u8],
        unchanged: &dyn Fn() -> io::Result<bool>,
        published: &dyn Fn() -> io::Result<bool>,
    ) -> io::Result<()> {
        let mut file = paths::open_relative(
            &self.root,
            OsStr::new(names.stage),
            FILE_GENERIC_READ
                | FILE_GENERIC_WRITE
                | windows_sys::Win32::Storage::FileSystem::DELETE,
            0,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        paths::check_regular_file(&file)
            .and_then(|_| self.check(&file, Policy::Record))
            .map_err(|_| {
                crate::installed::readiness::thermal_mutation::fatal_admission(names.protection)
            })?;
        self.boundary(names.boundary, "created")?;
        file.write_all(physical)?;
        self.boundary(names.boundary, "written")?;
        file.sync_all()?;
        self.boundary(names.boundary, "flushed")?;
        file.rewind()?;
        let mut check = vec![];
        file.read_to_end(&mut check)?;
        if check != physical || !unchanged()? {
            return Err(deny());
        }
        self.boundary(names.boundary, "readback")?;
        crate::held_file::rename_over(&self.root, &file, names.target, record_end())?;
        self.boundary(names.boundary, "renamed")?;
        file.sync_all()?;
        drop(file);
        if !published()? {
            return Err(deny());
        }
        self.boundary(names.boundary, "verified")
    }
    /// Removes a stage that an earlier process's `replace_staged` left.
    ///
    /// It was never renamed, so the replace returned no `Ok`, and a setter is
    /// sent only after one: `run_one_shot_write` and `run_device_mode` claim
    /// before `SendMutation`. The record beside the stage, or its absence,
    /// therefore says everything, once the caller has read it. Only the
    /// ordinary protected file that a replace creates is removed. Setup ignores
    /// the same stages (NativeOwnerStagedRecord.cs).
    #[cfg(any(
        feature = "service-keyboard-driver-mode-v1",
        feature = "service-one-shot-laptop-controls-v1"
    ))]
    fn remove_leftover(&self, stage: &str) -> io::Result<()> {
        let file = paths::open_relative(
            &self.root,
            OsStr::new(stage),
            FILE_GENERIC_READ | windows_sys::Win32::Storage::FileSystem::DELETE,
            0,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        paths::check_regular_file(&file)?;
        self.check(&file, Policy::Record)?;
        crate::held_file::delete(file, record_end())
    }
    /// The test-only crash point `history_boundary` at `label:stage`.
    fn boundary(&self, _label: &str, _stage: &str) -> io::Result<()> {
        #[cfg(test)]
        if let Some(hook) = &self.history_boundary {
            hook(&format!("{_label}:{_stage}"))?;
        }
        Ok(())
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn validate_journal_owners(&self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() || !bytes.ends_with(b"\n") {
            return Err(deny());
        }
        #[derive(serde::Deserialize)]
        struct OwnerBinding {
            owner: String,
        }
        for line in bytes[..bytes.len() - 1].split(|b| *b == b'\n') {
            let entry: OwnerBinding = serde_json::from_slice(line).map_err(|_| deny())?;
            if self.runs.owner(&entry.owner).is_none() {
                return Err(deny());
            }
        }
        Ok(())
    }
    fn check(&self, file: &File, policy: Policy) -> io::Result<()> {
        #[cfg(test)]
        if let Some(verify) = &self.verifier {
            return verify(file);
        }
        paths::verify_security(file, policy)
    }
    /// The record `name`, open while nobody can write, rename or delete it.
    /// Others may read it, so a program that only does that is in nobody's
    /// way.
    fn open_record(&self, name: &str) -> io::Result<File> {
        let file = paths::open_relative(
            &self.root,
            OsStr::new(name),
            FILE_GENERIC_READ,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        self.check_record(&file)?;
        Ok(file)
    }
    fn check_record(&self, file: &File) -> io::Result<()> {
        let protection =
            paths::check_regular_file(file).and_then(|_| self.check(file, Policy::Record));
        #[cfg(feature = "service-thermal-mutation-v1")]
        let protection = protection.map_err(|_| {
            crate::installed::readiness::thermal_mutation::fatal_admission(
                "Protected owner record identity or protection changed.",
            )
        });
        protection
    }
    fn publish(&mut self, next: Record, until: Instant, holder: Holder) -> Result<(), Unpublished> {
        self.admit_next(&next).map_err(Unpublished::certainly)?;
        let folder = Folder {
            directory: &self.root,
            check: &|file| self.check_record(file),
            until,
            boundary: &|stage| self.boundary("owner", stage),
        };
        let (stages, name) = (history::RECORD_STAGES, history::record_name(next.sequence));
        let published = match holder {
            Holder::Await => folder.publish_record(stages, &name, &next.bytes()),
            Holder::Leave => folder.publish_once(stages, &name, &next.bytes()),
        };
        if published.as_ref().is_err_and(|failure| !failure.in_doubt) {
            // The history is what it was.
            return published;
        }
        // The record may be in place, so it counts, and its phase with it.
        self.files.records += 1;
        self.in_doubt = Some(next.clone());
        published?;
        self.runs.admit(&next).map_err(Unpublished::perhaps)?;
        self.last = Some(next);
        self.last_file.published();
        self.in_doubt = None;
        Ok(())
    }
    /// Whether the history may go on with `next`.
    fn admit_next(&self, next: &Record) -> io::Result<()> {
        // Nothing follows a record that may be in place or not: the history
        // is read again first (`retire_active`).
        if self.in_doubt.is_some() {
            return Err(deny());
        }
        // Nothing is written that the loader would then refuse: a nonce of an
        // earlier owner, or a run an earlier reservation opened.
        // `admit_reservation` refuses both first, so no caller reaches this
        // today.
        if next.phase == Phase::Active && self.runs.owner(&next.nonce).is_some()
            || next.phase == Phase::Reserved && self.runs.opened(next)
        {
            return Err(deny());
        }
        self.check(&self.root, Policy::ROOT)?;
        self.last
            .as_ref()
            .map_or(Ok(()), |prior| require_transition(prior, next))
    }
}

/// Whether `name` in the owner directory belongs to a family this
/// composition validates on its own: the thermal submission log and, with
/// keyboard Driver-mode ownership, its record. Older compositions must
/// retain their complete-set refusal, so a family they cannot honour is read
/// as an owner record and refused.
fn separately_validated(name: &str) -> bool {
    #[cfg(feature = "service-thermal-mutation-v1")]
    if matches!(
        name,
        "thermal-mutation.journal"
            | "thermal-mutation.journal.pending"
            | "thermal-mutation.journal.rollover"
            | "thermal-history"
    ) {
        return true;
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    if driver_mode_record_store::NAMES.contains(&name) {
        return true;
    }
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    if laptop_pending_store::NAMES.contains(&name) {
        return true;
    }
    let _ = name;
    false
}

// Observation retains the real global owner serialization boundary. Empty
// history is admitted only with the separate authenticated managed handoff;
// the mutation composition also admits valid history for read-only recovery.
// An unresolved predecessor cannot reserve or be retired by this new process;
// it is never converted into a firmware Retired record or write reservation.
pub(in crate::installed) fn acquire_empty_read_history() -> io::Result<Store> {
    let store = Store::open()?;
    #[cfg(not(feature = "service-thermal-mutation-v1"))]
    if store.last.is_some() {
        return Err(deny());
    }
    Ok(store)
}
fn open(root: &File, name: &str, create: bool) -> io::Result<File> {
    let file = paths::open_relative(
        root,
        OsStr::new(name),
        FILE_GENERIC_READ | FILE_GENERIC_WRITE,
        0,
        if create { FILE_CREATE } else { FILE_OPEN },
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )?;
    paths::check_regular_file(&file)?;
    paths::verify_security(&file, Policy::Record)?;
    Ok(file)
}
/// The bytes of an owner record that is held without write sharing, whatever
/// somebody has locked.
fn bounded(file: &File) -> io::Result<Vec<u8>> {
    let n = file.metadata()?.len();
    if n == 0 || n > 4096 {
        return Err(deny());
    }
    let mut value = vec![0; n as usize];
    paths::Unlocked::new(file).read_exact(&mut value)?;
    Ok(value)
}
pub(in crate::installed) struct NativeAuthority {
    origin: Arc<Origin>,
    epoch: AuthorityEpoch,
    revoked: AtomicBool,
    store: Mutex<Option<Store>>,
}
impl NativeAuthority {
    pub(in crate::installed) fn from_origin(origin: Arc<Origin>) -> io::Result<Self> {
        origin.verify()?;
        Ok(Self {
            epoch: AuthorityEpoch {
                instance: Arc::new(()),
                launch_pid: origin.pid,
            },
            origin,
            revoked: AtomicBool::new(false),
            store: Mutex::new(Store::open().ok()),
        })
    }
    pub(in crate::installed) fn admission_denial(&self) -> &'static str {
        "full-adapter/activity/managed-drain suppliers unavailable"
    }
}
impl Authority for NativeAuthority {
    fn loaded_generation(&self) -> io::Result<AuthorityEpoch> {
        self.origin.verify()?;
        if self.revoked.load(Ordering::Acquire) || !self.origin.committed()? {
            return Err(deny());
        }
        Ok(self.epoch.clone())
    }
    fn acquire(&self, epoch: &AuthorityEpoch) -> io::Result<Arc<dyn OwnerLease>> {
        self.loaded_generation()?;
        if *epoch != self.epoch {
            return Err(deny());
        }
        // Concrete durable custody checks precede any future reservation. Missing
        // legacy handoff never becomes a fabricated first Retired record.
        let held = self.store.lock().map_err(|_| deny())?;
        let store = held.as_ref().ok_or_else(deny)?;
        if store
            .last
            .as_ref()
            .is_none_or(|r| r.phase != Phase::Retired)
        {
            return Err(deny());
        }
        // There is no reachable worker construction while the required actual
        // adapter/activity/handoff sources are missing. Never fill Admission.
        self.revoked.store(true, Ordering::Release);
        Err(deny())
    }
}
// Retain concrete storage and origin through an active worker's confirmed drain.
// Construction is private and currently unreachable because admission denies.
struct DurableLease {
    origin: Arc<Origin>,
    epoch: AuthorityEpoch,
    store: Mutex<Option<Store>>,
    revoked: AtomicBool,
    admission: Admission,
}
impl DurableLease {
    fn activate(
        origin: Arc<Origin>,
        epoch: AuthorityEpoch,
        mut store: Store,
        admission: Admission,
    ) -> io::Result<Arc<Self>> {
        origin.verify()?;
        if !origin.committed()?
            || !admission.is_clear()
            || epoch.launch_pid != origin.pid
            || store
                .last
                .as_ref()
                .is_none_or(|r| r.phase != Phase::Reserved || r.epoch != origin.epoch)
        {
            return Err(deny());
        }
        store.advance(Phase::Active, record_end(), Holder::Await)?; // flush+readback before any worker can be reached
        Ok(Arc::new(Self {
            origin,
            epoch,
            store: Mutex::new(Some(store)),
            revoked: AtomicBool::new(false),
            admission,
        }))
    }
}
impl OwnerLease for DurableLease {
    fn observe(&self) -> Ownership {
        // Future suppliers must replace this denial with independently maintained
        // fresh evidence; neither ACLineStatus nor console ID can supply it.
        self.revoked.store(true, Ordering::Release);
        Ownership::Lost
    }
    fn release(&self) -> io::Result<Ownership> {
        // Binding calls this only after the actual firmware worker/callback drain.
        // Do not require active selection: guarded cleanup survives revocation.
        self.revoked.store(true, Ordering::Release);
        let mut held = self.store.lock().map_err(|_| deny())?;
        let store = held.as_mut().ok_or_else(deny)?;
        let prior = store.last.as_ref().ok_or_else(deny)?;
        if prior.epoch != self.origin.epoch
            || prior.process != format!("{}:{}", self.origin.pid, self.origin.created)
        {
            return Err(deny());
        }
        match prior.phase {
            Phase::Active => {
                store.advance(Phase::Retiring, record_end(), Holder::Await)?;
                store.advance(Phase::Retired, record_end(), Holder::Await)?;
            }
            Phase::Retiring => {
                store.advance(Phase::Retired, record_end(), Holder::Await)?;
            }
            Phase::Retired => (),
            Phase::Reserved => return Err(deny()), // never-started reservation retirement stays private
        }
        Ok(Ownership::Retired(self.epoch.clone()))
    }
}
impl Drop for DurableLease {
    fn drop(&mut self) {
        // Unconfirmed retirement quarantines lock, immutable origin and package.
        std::mem::forget(
            self.store
                .get_mut()
                .unwrap_or_else(|e| e.into_inner())
                .take(),
        );
        std::mem::forget(self.origin.clone());
    }
}
