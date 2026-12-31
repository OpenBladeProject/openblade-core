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
//!
//! A roll that was cut off leaves the first of its files beside the journal it
//! was sealing, which stays the authority (`thermal_history::Roll`). Only the
//! process that began it finishes it, as the change it began: for the request
//! whose roll failed (`journal_reserve_again`), or else at its Stop
//! (`finish_roll`), because `Storage` gives the journal up when both tries fail
//! and no later request reads it. A split roll and a compaction (`journal_room`)
//! are begun, cut off and finished the same way. A later process reads the old
//! journal, where the run that rolled is still open, and changes nothing. Setup
//! reads the same after that run's process is proven to have ended.
use super::*;
use crate::thermal_history::{
    self as history, ACTIVE, Backend, Change, Entry, Left, PENDING, Roll, Room, SEGMENT, STAGING,
    Sealed, View,
};
use std::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use windows_sys::{
    Wdk::Storage::FileSystem::FILE_DIRECTORY_FILE,
    Win32::Storage::FileSystem::{DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE},
};
/// How long the roll of a request waits for a holder when it renames the new
/// journal: with the second try's own bound (`Storage::reserve_rows`), it stays
/// within the 2 s that a Stop has for its whole drain.
const HELD_RENAME: Duration = Duration::from_millis(500);
pub(super) struct History<'a> {
    store: &'a Store,
    /// The sealed files this operation read or wrote, still open.
    held: RefCell<Vec<(String, File)>>,
    /// When this operation has to end: it opens and writes no file later. A
    /// roll that renamed its new journal is done, so it clears this.
    until: Cell<Option<Instant>>,
    /// The only rows whose unfinished change may be finished here, when the
    /// caller knows them.
    rows: Option<Vec<Vec<u8>>>,
}
/// The authenticated segments and their files, each held without sharing.
pub(super) struct Kept {
    pub(super) sealed: Sealed,
    files: Vec<File>,
}
/// The sealed segments of the last history a process read, for its exported
/// diagnostics: reading it waits for no roll or row.
#[derive(Clone, Default)]
pub(in crate::installed) struct SegmentCount(Arc<AtomicU64>);
impl SegmentCount {
    // One more than the count, so nothing read yet stays apart from none.
    pub(in crate::installed) fn record(&self, sequence: u64) {
        self.0.store(sequence.saturating_add(1), Ordering::Relaxed);
    }
    #[cfg(any(test, feature = "service-diagnostics-export-v1"))]
    pub(in crate::installed) fn get(&self) -> Option<u64> {
        self.0.load(Ordering::Relaxed).checked_sub(1)
    }
}
// Inspection cannot publish recovered metadata or mutate a journal. Ordinary
// read/recovery and write paths retain their existing error semantics.
struct ReleaseHistory<'a>(History<'a>);
impl Backend for ReleaseHistory<'_> {
    fn read(&self, name: &str, max: usize) -> io::Result<Option<Vec<u8>>> {
        self.0.read_checked(name, max, true)
    }
    fn once(&self, _: Change, _: &str, _: &[u8], _: bool) -> io::Result<()> {
        Err(deny())
    }
    fn publish_active(&self, _: Change, _: Option<&[u8]>, _: &[u8], _: bool) -> io::Result<()> {
        Err(deny())
    }
    fn namespace(&self, sequence: u64) -> io::Result<Left> {
        self.0.namespace_checked(sequence, true)
    }
}
impl<'a> History<'a> {
    pub(super) fn new(store: &'a Store) -> Self {
        Self {
            store,
            held: RefCell::default(),
            until: Cell::new(None),
            rows: None,
        }
    }
    fn in_time(&self) -> io::Result<()> {
        self.until
            .get()
            .map_or(Ok(()), |until| crate::held_file::left(until).map(drop))
    }
    /// The rows of the sealed segment `sequence`, where this operation opened
    /// it.
    fn sealed_rows(&self, sequence: u64) -> io::Result<Option<Vec<u8>>> {
        let (held, name) = (self.held.borrow(), history::name("segment", sequence));
        let Some((_, file)) = held.iter().find(|(held, _)| *held == name) else {
            return Ok(None);
        };
        let mut file = file;
        let mut bytes = Vec::new();
        file.rewind()?;
        file.read_to_end(&mut bytes)?;
        Ok(Some(bytes))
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
        self.in_time()?;
        self.store.verify_journal_custody()?;
        let dir;
        let sealed = !matches!(name, ACTIVE | STAGING | PENDING);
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
            self.held.borrow_mut().push((name.to_owned(), f));
        }
        Ok(Some(b))
    }
    /// Writes and flushes `bytes` as the whole of `f`, and reads them back
    /// through the same handle. Nothing else can open the file until that
    /// handle closes, so no other program can come between a file this roll
    /// made and its readback.
    fn write(&self, mut f: File, name: &str, bytes: &[u8]) -> io::Result<File> {
        self.boundary(name, "created")?;
        f.rewind()?;
        f.write_all(bytes)?;
        self.boundary(name, "written")?;
        f.sync_all()?;
        self.boundary(name, "flushed")?;
        f.rewind()?;
        let mut check = Vec::with_capacity(bytes.len());
        f.read_to_end(&mut check)?;
        if check != bytes {
            return Err(deny());
        }
        self.boundary(name, "readback")?;
        Ok(f)
    }
    /// That the directory holds the three files of each segment up to
    /// `sequence`, and the files an operation that was cut off left after them.
    fn namespace_checked(&self, sequence: u64, release: bool) -> io::Result<Left> {
        let stage = self.read_checked(STAGING, SEGMENT + 2048, release)?;
        let mut next = [false, false, false, stage.is_some()];
        let Some(_dir) = self.directory(false)? else {
            return if sequence == 0 {
                history::left_files(next)
            } else {
                Err(deny())
            };
        };
        let mut count = 0u64;
        for entry in std::fs::read_dir(self.store.path.join("thermal-history"))? {
            let name = entry?.file_name();
            let name = name.to_str().ok_or_else(deny)?;
            let (kind, rest) = name.split_once('-').ok_or_else(deny)?;
            let kinds = ["segment", "checkpoint", "roll"];
            let index = kinds.iter().position(|k| *k == kind).ok_or_else(deny)?;
            if rest.len() != 24 || !rest.ends_with(".bin") {
                return Err(deny());
            }
            let n: u64 = rest[..20].parse().map_err(|_| deny())?;
            if n == 0 || name != history::name(kind, n) {
                return Err(deny());
            }
            if n <= sequence {
                count = count.checked_add(1).ok_or_else(deny)?;
            } else if n - sequence == 1 {
                next[index] = true;
            } else {
                return Err(history::deny_roll());
            }
        }
        if count != sequence.checked_mul(3).ok_or_else(deny)? {
            return Err(deny());
        }
        history::left_files(next)
    }
}
impl Backend for History<'_> {
    fn read(&self, name: &str, max: usize) -> io::Result<Option<Vec<u8>>> {
        self.read_checked(name, max, false)
    }
    fn once(&self, change: Change, name: &str, bytes: &[u8], cut: bool) -> io::Result<()> {
        self.in_time()?;
        self.store.verify_journal_custody()?;
        let f = if cut {
            // `Roll::unfinished` read it, and it stayed open since.
            let mut held = self.held.borrow_mut();
            let index = held.iter().position(|(held, _)| held == name);
            held.remove(index.ok_or_else(deny)?).1
        } else {
            let dir = self.directory(true)?.ok_or_else(deny)?;
            let f = self.open(&dir, name, true, false)?;
            self.store.rolling.set(Some(change));
            f
        };
        let f = self.write(f, name, bytes)?;
        self.held.borrow_mut().push((name.to_owned(), f));
        Ok(())
    }
    fn publish_active(
        &self,
        change: Change,
        expected: Option<&[u8]>,
        bytes: &[u8],
        cut: bool,
    ) -> io::Result<()> {
        self.store.verify_journal_custody()?;
        if self.read(PENDING, SEGMENT + 2048)?.is_some()
            || self.read(ACTIVE, SEGMENT + 2048)?.as_deref() != expected
        {
            return Err(deny());
        }
        let f = self.open(&self.store.root, STAGING, !cut, true)?;
        // A compaction has no file before this one.
        self.store.rolling.set(Some(change));
        let f = self.write(f, "active", bytes)?;
        if self.read(ACTIVE, SEGMENT + 2048)?.as_deref() != expected {
            return Err(deny());
        }
        let until = self.until.get();
        let until = until.unwrap_or_else(|| Instant::now() + HELD_RENAME);
        crate::held_file::rename_over(&self.store.root, &f, ACTIVE, until)?;
        self.until.set(None);
        self.boundary("active", "renamed")?;
        f.sync_all()?;
        drop(f);
        if self.read(ACTIVE, SEGMENT + 2048)?.as_deref() != Some(bytes) {
            return Err(deny());
        }
        self.boundary("active", "verified")?;
        Ok(())
    }
    fn namespace(&self, sequence: u64) -> io::Result<Left> {
        self.namespace_checked(sequence, false)
    }
}
/// Whether a read of the history failed only because another program has open
/// what it reads: the journal or the directory of the sealed files. The proof of
/// the last owner record that comes first (`verify_journal_custody`) reads the
/// handle that this process keeps, so a holder of that record is one of these
/// only after a start that could not read the history back (`Store::reload`).
pub(in crate::installed) fn held_elsewhere(error: &io::Error) -> bool {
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
            return b.read(PENDING, SEGMENT + 2048);
        }
        let (view, kept) = self.journal_observed(&b)?;
        if let Some(kept) = kept {
            self.keep(kept, b.0);
        }
        Ok(view.physical.map(|_| view.tail))
    }
    /// The active journal, authenticated without changing a file, and the
    /// segments before it for the process to keep. Beside an unfinished roll
    /// it is the old journal, and nothing is kept.
    pub(super) fn journal_observed(&self, b: &impl Backend) -> io::Result<(View, Option<Kept>)> {
        let (view, kept) = self.journal_sealed(b)?;
        let left = b.namespace(view.sequence)?;
        if left == Left::Nothing {
            kept.sealed
                .continues(&view.tail, &view.dropped, |e, r| self.join_row(e, r))?;
            return Ok((view, Some(kept)));
        }
        // The process that rolls holds a run, which a later one finds open.
        // With no open run, or beside this process's own, the files have no
        // such origin: a roll it began itself is for `journal_head`.
        let last = self.last.as_ref().map(|last| &last.phase);
        if self.activated_here || !matches!(last, Some(Phase::Active | Phase::Retiring)) {
            return Err(history::deny_roll());
        }
        Roll::explained(b, &view, &kept.sealed, left, |e, r| self.join_row(e, r))?;
        self.segments.record(view.sequence);
        Ok((view, None))
    }
    /// Finishes the roll this process began and did not finish, if there is
    /// one, for the end of its run. It starts nothing after `until`, and
    /// tries again until then while another program has a file open. What it
    /// could not finish is a cut roll as before.
    ///
    /// It authenticates the whole history again, since the roll that failed
    /// dropped the head. No other Stop pays for that.
    pub(super) fn finish_roll(&self, until: Instant) -> io::Result<()> {
        let mut held = None;
        while self.may_finish_roll().is_some() {
            let b = History {
                until: Cell::new(Some(until)),
                ..History::new(self)
            };
            match self.journal_view(&b) {
                Ok((_, kept)) => self.keep(kept, b),
                Err(error) if crate::held_file::left(until).is_ok() && held_elsewhere(&error) => {
                    held = Some(error);
                    std::thread::sleep(crate::sealed_files::HELD_RETRY);
                }
                // Whoever held the file is why the time ran out.
                Err(error) => {
                    let late = crate::held_file::outlasted(&error);
                    return Err(held.filter(|_| late).unwrap_or(error));
                }
            }
        }
        Ok(())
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
        if b.read(PENDING, SEGMENT + 2048)?.is_some() {
            return Err(deny());
        }
        let view = history::active(b.read(ACTIVE, SEGMENT + 2048)?)?;
        if b.namespace(view.sequence)? != Left::Nothing {
            return Err(history::deny_roll());
        }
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
        let files = files.held.into_inner().into_iter().map(|(_, file)| file);
        kept.files.extend(files);
        self.segments.record(kept.sealed.sequence());
        self.kept.set(Some(kept));
    }
    /// The active journal, and the segments it names as sealed before it.
    fn journal_sealed(&self, b: &impl Backend) -> io::Result<(View, Kept)> {
        let kept = self.kept.take();
        let view = history::active(b.read(ACTIVE, SEGMENT + 2048)?)?;
        let kept = match kept {
            Some(kept) => kept,
            None => {
                let started = Instant::now();
                let sealed = Sealed::authenticate(b, view.sequence, |e, r| self.join_row(e, r))?;
                self.authenticated.set(started.elapsed());
                Kept {
                    sealed,
                    files: Vec::new(),
                }
            }
        };
        kept.sealed.precedes(&view)?;
        Ok((view, kept))
    }
    /// `journal_sealed` for the operations that write. A roll that this
    /// process began and did not finish is finished first; any other refuses.
    /// The rows of the tail are the caller's to check.
    pub(super) fn journal_head(&self, b: &History<'_>) -> io::Result<(View, Kept)> {
        let (view, mut kept) = self.journal_sealed(b)?;
        let left = b.namespace(view.sequence)?;
        if left == Left::Nothing {
            self.rolling.set(None);
            return Ok((view, kept));
        }
        let change = self.may_finish_roll().ok_or_else(history::deny_roll)?;
        if b.rows
            .as_ref()
            .is_some_and(|rows| !rows.contains(&view.tail))
        {
            return Err(history::deny_roll());
        }
        let join = |e: &Entry, r: &[u8]| self.join_row(e, r);
        kept.sealed =
            Roll::unfinished(b, &view, &kept.sealed, left, change, join)?.finish(b, &view)?;
        self.rolling.set(None);
        let view = history::active(b.read(ACTIVE, SEGMENT + 2048)?)?;
        kept.sealed.precedes(&view)?;
        if b.namespace(view.sequence)? != Left::Nothing {
            return Err(history::deny_roll());
        }
        Ok((view, kept))
    }
    /// `journal_head` with the tail's rows checked.
    pub(super) fn journal_view(&self, b: &History<'_>) -> io::Result<(View, Kept)> {
        let (view, kept) = self.journal_head(b)?;
        kept.sealed
            .continues(&view.tail, &view.dropped, |e, r| self.join_row(e, r))?;
        Ok((view, kept))
    }
    pub(in crate::installed) fn journal_reserve(
        &self,
        expected: Option<&[u8]>,
        needed: usize,
    ) -> io::Result<Option<Vec<u8>>> {
        self.reserve_in(History::new(self), expected, needed)
    }
    /// `journal_reserve` once more, after it failed for `expected` and
    /// `needed`, before the request has written a row. It reads the journal
    /// again. If the roll of these rows is what failed, that read finishes it,
    /// and the new journal has the room. It finishes no other roll, and accepts
    /// a new journal only where its last segment, with the rows a split roll
    /// carried, holds exactly these.
    ///
    /// The failure dropped the head, so the whole history is authenticated
    /// again. It does not begin when the last time that took is longer than
    /// what is left until `until`, and it opens and writes no file later, except that a
    /// roll whose journal is renamed is still read back.
    pub(in crate::installed) fn journal_reserve_again(
        &self,
        expected: Option<&[u8]>,
        needed: usize,
        until: Instant,
    ) -> io::Result<Option<Vec<u8>>> {
        self.time_to_read(until)?;
        let b = History {
            until: Cell::new(Some(until)),
            rows: Some(vec![expected.unwrap_or_default().to_vec()]),
            ..History::new(self)
        };
        if self.may_finish_roll().is_none() {
            return self.reserve_in(b, expected, needed);
        }
        let (view, kept) = self.journal_view(&b)?;
        // An older journal can have no rows either, and the request's rows
        // are nowhere then: they are what the last segment sealed and, after a
        // split roll, what it carried.
        let mut rows = b.sealed_rows(kept.sealed.sequence())?.ok_or_else(deny)?;
        rows.extend_from_slice(&view.tail);
        if rows != expected.unwrap_or_default() {
            return Err(deny());
        }
        self.keep(kept, b);
        if view.tail.is_empty() {
            return Ok(Some(view.tail));
        }
        // A split roll leaves less room than a full one.
        let b = History {
            until: Cell::new(Some(until)),
            ..History::new(self)
        };
        self.reserve_in(b, Some(&view.tail), needed)
    }
    /// Refuses a second try whose read of the whole history would not end by
    /// `until`.
    fn time_to_read(&self, until: Instant) -> io::Result<()> {
        let ends = until.checked_sub(self.authenticated.get());
        crate::held_file::left(ends.ok_or_else(deny)?).map(drop)
    }
    /// Makes room in the journal of the rows `expected` by the changes that
    /// keep whatever is live in it (`history::make_room`), and returns its rows
    /// then: the same ones where no change helps. It refuses no lack of room.
    ///
    /// `again` is the second try's end, as `journal_reserve_again`'s. That try
    /// finishes a change of exactly these rows, and takes a journal that such a
    /// change already replaced.
    pub(in crate::installed) fn journal_room(
        &self,
        expected: Option<&[u8]>,
        want: Room,
        again: Option<Instant>,
    ) -> io::Result<Option<Vec<u8>>> {
        if let Some(until) = again {
            self.time_to_read(until)?;
        }
        let mut known = vec![expected.unwrap_or_default().to_vec()];
        if again.is_some() {
            known.extend(history::made(&known[0], want)?);
        }
        loop {
            let b = History {
                until: Cell::new(again),
                rows: again.map(|_| known.clone()),
                ..History::new(self)
            };
            let (view, mut kept) = self.journal_view(&b)?;
            if !known.contains(&view.tail) {
                return Err(deny());
            }
            let join = |e: &Entry, r: &[u8]| self.join_row(e, r);
            let Some((sealed, after)) = history::make_room(&b, &view, &kept.sealed, want, join)?
            else {
                self.keep(kept, b);
                return Ok(view.physical.map(|_| view.tail));
            };
            if b.namespace(sealed.sequence())? != Left::Nothing {
                return Err(history::deny_roll());
            }
            kept.sealed = sealed;
            self.keep(kept, b);
            // The next read finds no unfinished change and forgets this one.
            known = vec![after];
        }
    }
    fn reserve_in(
        &self,
        b: History<'_>,
        expected: Option<&[u8]>,
        needed: usize,
    ) -> io::Result<Option<Vec<u8>>> {
        let (view, mut kept) = self.journal_view(&b)?;
        if view.tail != expected.unwrap_or_default() {
            return Err(deny());
        }
        let rolled = history::reserve(&b, &view, &kept.sealed, needed, |e, r| self.join_row(e, r));
        let tail = match rolled {
            Ok(None) => view.physical.map(|_| view.tail),
            Ok(Some(sealed)) => {
                if b.namespace(sealed.sequence())? != Left::Nothing {
                    return Err(history::deny_roll());
                }
                self.rolling.set(None);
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
#[path = "thermal_history_room_tests.rs"]
mod room_tests;
#[cfg(test)]
#[path = "thermal_history_store_tests.rs"]
mod tests;
