//! Protected adapter for the portable thermal grammar. Never resolves a new root.
//!
//! The sealed segments are read and authenticated once in a process, by its
//! first read of the journal under the owner writer it holds. `Kept` is what
//! remains of that: the head a tail is checked against, and every sealed file
//! open without sharing. Later reads and rows then read only the active
//! journal, and list the sealed names.
//!
//! What keeps the head true while the process runs: Windows refuses every
//! other data open, rename and deletion of a file held without sharing, so no
//! sealed file can change or go. One that appears beside them fails the
//! count of names every operation starts with (`namespace`), as does a stage
//! or a roll that did not finish. What this cannot see is a change below the
//! file system, or of a file's access list, links or reparse point, which
//! need no data access. The next process's own authentication finds those.
//!
//! Every operation takes the kept head out of the Store before it reads the
//! journal and puts it back only where it succeeded, so an error, an
//! unconfirmed write or a panic on the way drops it, and the next read
//! authenticates everything again or refuses.
use super::*;
use crate::thermal_history::{
    self as history, ACTIVE, Backend, Entry, SEGMENT, STAGING, Sealed, View,
};
use std::{cell::RefCell, time::Instant};
use windows_sys::{
    Wdk::Storage::FileSystem::FILE_DIRECTORY_FILE,
    Win32::Storage::FileSystem::{DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE},
};
pub(super) struct History<'a> {
    store: &'a Store,
    /// The sealed files this operation read, still open.
    held: RefCell<Vec<File>>,
}
/// The authenticated segments and their files, each held without sharing.
pub(super) struct Kept {
    pub(super) sealed: Sealed,
    files: Vec<File>,
}
// Inspection cannot publish recovered metadata or mutate a journal. Ordinary
// read/recovery and write paths retain their existing error semantics.
struct ReleaseHistory<'a>(History<'a>);
impl Backend for ReleaseHistory<'_> {
    fn read(&self, name: &str, max: usize) -> io::Result<Option<Vec<u8>>> {
        self.0.read_checked(name, max, true)
    }
    fn once(&self, _: &str, _: &[u8]) -> io::Result<()> {
        Err(deny())
    }
    fn publish_active(&self, _: Option<&[u8]>, _: &[u8]) -> io::Result<()> {
        Err(deny())
    }
    fn namespace(&self, sequence: u64) -> io::Result<()> {
        self.0.namespace_checked(sequence, true)
    }
}
impl<'a> History<'a> {
    pub(super) fn new(store: &'a Store) -> Self {
        Self {
            store,
            held: RefCell::default(),
        }
    }
    fn boundary(&self, name: &str, stage: &str) -> io::Result<()> {
        self.store
            .boundary(name.split('-').next().unwrap_or_default(), stage)
    }
    fn directory(&self, create: bool) -> io::Result<Option<File>> {
        let file = match paths::open_directory(&self.store.root, OsStr::new("thermal-history")) {
            Ok(f) => f,
            Err(e) if paths::missing_leaf(&e) && !create => return Ok(None),
            Err(e) if paths::missing_leaf(&e) => {
                let security = paths::retain_descriptor(&self.store.root)?;
                paths::open_relative_with_security(
                    &self.store.root,
                    OsStr::new("thermal-history"),
                    FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    FILE_CREATE,
                    FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
                    Some(&security),
                )?
            }
            Err(e) => return Err(e),
        };
        paths::directory_info(&file)?;
        self.store.check(&file, Policy::ROOT)?;
        Ok(Some(file))
    }
    fn open(&self, parent: &File, name: &str, create: bool, delete: bool) -> io::Result<File> {
        self.open_checked(parent, name, create, delete, false)
    }
    fn open_checked(
        &self,
        parent: &File,
        name: &str,
        create: bool,
        delete: bool,
        release: bool,
    ) -> io::Result<File> {
        let f = paths::open_relative(
            parent,
            OsStr::new(name),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | if delete { DELETE } else { 0 },
            0,
            if create { FILE_CREATE } else { FILE_OPEN },
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )
        .map_err(|e| {
            if release {
                crate::installed::readiness::thermal_storage::release_open_error(e)
            } else {
                e
            }
        })?;
        paths::check_regular_file(&f)?;
        self.store.check(&f, Policy::Record)?;
        Ok(f)
    }
    fn read_checked(&self, name: &str, max: usize, release: bool) -> io::Result<Option<Vec<u8>>> {
        self.store.verify_journal_custody()?;
        let dir;
        let sealed = !matches!(name, ACTIVE | STAGING | "thermal-mutation.journal.pending");
        let parent = if !sealed {
            &self.store.root
        } else {
            dir = match self.directory(false)? {
                Some(d) => d,
                None => return Ok(None),
            };
            &dir
        };
        let mut f = match self.open_checked(parent, name, false, false, release) {
            Ok(f) => f,
            Err(e) if paths::missing_leaf(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        let n = usize::try_from(f.metadata()?.len()).map_err(|_| deny())?;
        if n > max {
            return Err(deny());
        }
        let mut b = vec![0; n];
        f.read_exact(&mut b).map_err(|e| {
            if release {
                crate::installed::readiness::thermal_storage::release_bytes_error(e)
            } else {
                e
            }
        })?;
        if f.metadata()?.len() != n as u64 {
            return Err(deny());
        }
        if sealed {
            self.held.borrow_mut().push(f);
        }
        Ok(Some(b))
    }
    /// That no roll is unfinished and the directory holds exactly the three
    /// files of each segment up to `sequence`.
    fn namespace_checked(&self, sequence: u64, release: bool) -> io::Result<()> {
        if self
            .read_checked(STAGING, SEGMENT + 2048, release)?
            .is_some()
        {
            return Err(deny());
        }
        let Some(_dir) = self.directory(false)? else {
            return if sequence == 0 { Ok(()) } else { Err(deny()) };
        };
        let mut count = 0u64;
        for entry in std::fs::read_dir(self.store.path.join("thermal-history"))? {
            let name = entry?.file_name();
            let name = name.to_str().ok_or_else(deny)?;
            let (kind, rest) = name.split_once('-').ok_or_else(deny)?;
            if !matches!(kind, "segment" | "checkpoint" | "roll")
                || rest.len() != 24
                || !rest.ends_with(".bin")
            {
                return Err(deny());
            }
            let n: u64 = rest[..20].parse().map_err(|_| deny())?;
            if n == 0 || n > sequence || name != history::name(kind, n) {
                return Err(deny());
            }
            count = count.checked_add(1).ok_or_else(deny)?;
        }
        if count != sequence.checked_mul(3).ok_or_else(deny)? {
            return Err(deny());
        }
        Ok(())
    }
}
impl Backend for History<'_> {
    fn read(&self, name: &str, max: usize) -> io::Result<Option<Vec<u8>>> {
        self.read_checked(name, max, false)
    }
    fn once(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.store.verify_journal_custody()?;
        let dir = self.directory(true)?.ok_or_else(deny)?;
        let mut f = self.open(&dir, name, true, false)?;
        self.boundary(name, "created")?;
        f.write_all(bytes)?;
        self.boundary(name, "written")?;
        f.sync_all()?;
        self.boundary(name, "flushed")?;
        drop(f);
        if self.read(name, bytes.len())?.as_deref() != Some(bytes) {
            return Err(deny());
        }
        self.boundary(name, "readback")?;
        Ok(())
    }
    fn publish_active(&self, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        self.store.verify_journal_custody()?;
        if self
            .read("thermal-mutation.journal.pending", SEGMENT + 2048)?
            .is_some()
            || self.read(ACTIVE, SEGMENT + 2048)?.as_deref() != expected
        {
            return Err(deny());
        }
        match self.read(STAGING, SEGMENT + 2048)? {
            Some(old) if old == bytes => (),
            Some(_) => return Err(deny()),
            None => {
                let mut f = self.open(&self.store.root, STAGING, true, false)?;
                self.boundary("active", "created")?;
                f.write_all(bytes)?;
                self.boundary("active", "written")?;
                f.sync_all()?;
                self.boundary("active", "flushed")?;
            }
        }
        if self.read(STAGING, SEGMENT + 2048)?.as_deref() != Some(bytes)
            || self.read(ACTIVE, SEGMENT + 2048)?.as_deref() != expected
        {
            return Err(deny());
        }
        self.boundary("active", "readback")?;
        let f = self.open(&self.store.root, STAGING, false, true)?;
        paths::rename_same_directory(&f, ACTIVE, true)?;
        self.boundary("active", "renamed")?;
        f.sync_all()?;
        drop(f);
        if self.read(ACTIVE, SEGMENT + 2048)?.as_deref() != Some(bytes) {
            return Err(deny());
        }
        self.boundary("active", "verified")?;
        Ok(())
    }
    fn namespace(&self, sequence: u64) -> io::Result<()> {
        self.namespace_checked(sequence, false)
    }
}
/// Whether a read of the history failed only because another program has open
/// what it reads: the journal, the directory of the sealed files, or the owner
/// record that each read proves first (`verify_journal_custody`).
fn held_elsewhere(error: &io::Error) -> bool {
    use crate::installed::readiness::{thermal_mutation, thermal_storage};
    thermal_storage::is_release_read_unavailable(error)
        || crate::held_file::is_held(thermal_mutation::fatal_cause(error).unwrap_or(error))
}
impl Store {
    pub(in crate::installed) fn journal_read_release(
        &self,
        pending: bool,
    ) -> io::Result<Option<Vec<u8>>> {
        let b = ReleaseHistory(History::new(self));
        if pending {
            return b.read("thermal-mutation.journal.pending", SEGMENT + 2048);
        }
        let kept = self.kept.take();
        let view = history::active(b.read(ACTIVE, SEGMENT + 2048)?)?;
        // Authenticate all existing evidence without invoking recover/publish.
        let kept = match kept {
            Some(kept) => kept,
            None => Kept {
                sealed: Sealed::authenticate(&b, view.sequence, |e, r| self.join_row(e, r))?,
                files: Vec::new(),
            },
        };
        kept.sealed.precedes(&view)?;
        kept.sealed
            .continues(&view.tail, |e, r| self.join_row(e, r))?;
        b.namespace(view.sequence)?;
        self.keep(kept, b.0);
        Ok(view.physical.map(|_| view.tail))
    }
    /// The rows after the last roll, for an end that has no time to
    /// authenticate the history. It publishes nothing and refuses a stage or
    /// a roll that did not finish.
    ///
    /// A file that another program has open says nothing about the rows, and
    /// the process that ends looks only once, so it looks again until `until`
    /// while that is why it failed (`held_elsewhere`).
    pub(super) fn journal_tail(&self, until: Instant) -> io::Result<Vec<u8>> {
        loop {
            let looked = self.look_at_tail();
            let held = looked.as_ref().is_err_and(held_elsewhere);
            if !held || crate::held_file::left(until).is_err() {
                return looked;
            }
            std::thread::sleep(crate::sealed_files::HELD_RETRY);
        }
    }
    fn look_at_tail(&self) -> io::Result<Vec<u8>> {
        let b = ReleaseHistory(History::new(self));
        if b.read("thermal-mutation.journal.pending", SEGMENT + 2048)?
            .is_some()
        {
            return Err(deny());
        }
        let view = history::active(b.read(ACTIVE, SEGMENT + 2048)?)?;
        b.namespace(view.sequence)?;
        Ok(view.tail)
    }
    pub(super) fn join_row(&self, entry: &Entry, _raw: &[u8]) -> io::Result<()> {
        let original = self.runs.owner(&entry.owner).ok_or_else(|| {
            crate::installed::readiness::thermal_mutation::fatal_admission(
                "Thermal journal original owner binding changed.",
            )
        })?;
        if entry.tfc.is_some()
            || entry.battery.is_some()
            || entry
                .fan
                .as_ref()
                .is_some_and(|f| openblade_domain::fan_history::coexists(&f.contract))
        {
            #[cfg(test)]
            if self.verifier.is_some() {
                return self.battery_producer_fixture.as_ref().ok_or_else(deny)?(
                    &original,
                    entry.tfc.is_some(),
                );
            }
            let mut cache = self.battery_producers.lock().map_err(|_| deny())?;
            if !cache.contains_key(original.epoch) {
                let proof = crate::native_package::historical_battery_producer(
                    self.path.parent().ok_or_else(deny)?,
                    original.installation,
                    original.epoch,
                    original.artifact,
                )?;
                cache.insert(original.epoch.to_owned(), proof);
            }
            if entry.tfc.is_some() {
                cache
                    .get(original.epoch)
                    .ok_or_else(deny)?
                    .verify_temporary()?;
            }
            cache.get(original.epoch).ok_or_else(deny)?.verify(
                original.installation,
                original.epoch,
                original.artifact,
            )?;
        }
        Ok(())
    }
    /// Keeps what an operation proved, once all of it succeeded.
    pub(super) fn keep(&self, mut kept: Kept, files: History<'_>) {
        kept.files.append(&mut files.held.into_inner());
        self.kept.set(Some(kept));
    }
    /// The active journal, and the segments it names as sealed before it. It
    /// finishes an interrupted roll, which only a process that keeps no
    /// segments yet can find. The rows of the tail are the caller's to check.
    pub(super) fn journal_head(&self, b: &History<'_>) -> io::Result<(View, Kept)> {
        let kept = self.kept.take();
        let view = history::active(b.read(ACTIVE, SEGMENT + 2048)?)?;
        let (view, kept) = match kept {
            Some(kept) => {
                kept.sealed.precedes(&view)?;
                (view, kept)
            }
            None => {
                let sealed = Sealed::authenticate(b, view.sequence, |e, r| self.join_row(e, r))?;
                sealed.precedes(&view)?;
                let (view, sealed) = history::recover(b, view, sealed, |e, r| self.join_row(e, r))?;
                let files = Vec::new();
                (view, Kept { sealed, files })
            }
        };
        b.namespace(kept.sealed.sequence())?;
        Ok((view, kept))
    }
    /// `journal_head` with the tail's rows checked.
    pub(super) fn journal_view(&self, b: &History<'_>) -> io::Result<(View, Kept)> {
        let (view, kept) = self.journal_head(b)?;
        kept.sealed
            .continues(&view.tail, |e, r| self.join_row(e, r))?;
        Ok((view, kept))
    }
    pub(in crate::installed) fn journal_reserve(
        &self,
        expected: Option<&[u8]>,
        needed: usize,
    ) -> io::Result<Option<Vec<u8>>> {
        let b = History::new(self);
        let (view, mut kept) = self.journal_view(&b)?;
        if view.tail != expected.unwrap_or_default() {
            return Err(deny());
        }
        let rolled = history::reserve(&b, &view, &kept.sealed, needed, |e, r| self.join_row(e, r));
        let tail = match rolled {
            Ok(None) => view.physical.map(|_| view.tail),
            Ok(Some(sealed)) => {
                b.namespace(sealed.sequence())?;
                kept.sealed = sealed;
                Some(Vec::new())
            }
            Err(error) => {
                // Refused before anything was written, so nothing is in doubt.
                if history::known_capacity_refusal(&error) {
                    self.keep(kept, b);
                }
                return Err(error);
            }
        };
        self.keep(kept, b);
        Ok(tail)
    }
}

#[cfg(test)]
#[path = "thermal_history_cost_tests.rs"]
mod cost_tests;
#[cfg(test)]
#[path = "thermal_history_store_tests.rs"]
mod tests;
