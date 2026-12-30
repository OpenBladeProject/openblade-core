//! The selection over real files, with the handles any user may open on them:
//! an exclusive byte-range lock, or an open that shares nothing.
use super::super::{PROMOTION_BUDGET, Recipe, ZERO, encode};
use super::*;
use crate::windows_protected_path::oplock_tests::Fixture;
use std::{
    fs::{self, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::PathBuf,
    time::Duration,
};

const PROVISIONAL: &str = "selection-00000000000000000001-0.bin";
const COMMITTED: &str = "selection-00000000000000000001-1.bin";
const UNRESOLVED: &str = "selection-00000000000000000001-2.bin";
const RETIRED: &str = "selection-00000000000000000001-3.bin";
const NEXT: &str = "selection-00000000000000000002-0.bin";
const PHASE: &str = "epoch/Committed.bin";
const TICK: Duration = Duration::from_millis(1);

/// The record of the epoch at `phase`, of the package `package`.
fn record_of(phase: &str, package: &str) -> Vec<u8> {
    let readiness = if phase == "Committed" {
        "9".repeat(64)
    } else {
        ZERO.to_owned()
    };
    encode(
        Recipe::with_guardian(false).epoch_header,
        &[
            phase,
            &"1".repeat(32),
            ZERO,
            "1",
            &"2".repeat(32),
            &package.repeat(64),
            &"4".repeat(32),
            &format!("{}-service", "5".repeat(64)),
            &format!("{}-agent", "5".repeat(64)),
            &readiness,
            &"6".repeat(64),
        ],
    )
}
fn record(phase: &str) -> Vec<u8> {
    record_of(phase, "3")
}
/// The provisional record of the epoch after it.
fn next_record() -> Vec<u8> {
    let next = String::from_utf8(record("Provisional")).unwrap();
    let next = next.replace(&"1".repeat(32), &"8".repeat(32));
    next.replace("\n1\n", "\n2\n").into_bytes()
}

/// A store's root with one epoch, as a process that loaded it sees it.
struct Root {
    files: Fixture,
    epoch: Epoch,
    selected: Vec<u8>,
    selection: Option<Selection>,
    now: Instant,
}
impl Root {
    /// Selected at `phase` and not loaded yet.
    fn new(phase: &str) -> Self {
        let files = Fixture::new();
        let selected = record(phase);
        fs::create_dir(files.0.join("epoch")).unwrap();
        let root = Self {
            epoch: Epoch::parse(&selected).unwrap(),
            files,
            selected: Vec::new(),
            selection: None,
            now: Instant::now(),
        };
        let frontier = if phase == "Committed" {
            COMMITTED
        } else {
            PROVISIONAL
        };
        root.publish(frontier, &selected);
        root.publish(CURRENT, &selected);
        root
    }
    fn path(&self, name: &str) -> PathBuf {
        self.files.0.join(name)
    }
    /// Gives `name` a new file, as Setup's rename does, replacing the old one.
    fn publish(&self, name: &str, bytes: &[u8]) {
        let stage = self.path("receipt.tmp");
        fs::write(&stage, bytes).unwrap();
        fs::rename(&stage, self.path(name)).unwrap();
    }
    fn load(&mut self) -> io::Result<()> {
        let root = self.files.parent();
        let (selection, selected) = Selection::open(&Store {
            root: &root,
            path: &self.files.0,
            check: |_| Ok(()),
        })?;
        assert_eq!(selected, record(&self.epoch.phase));
        (self.selection, self.selected) = (Some(selection), selected);
        Ok(())
    }
    fn loaded(phase: &str) -> Self {
        let mut root = Self::new(phase);
        root.load().unwrap();
        root
    }
    fn publish_all(&self, names: &[&str], bytes: &[u8]) {
        for name in names {
            self.publish(name, bytes);
        }
    }
    fn verify_with(&mut self, check: fn(&File) -> io::Result<()>) -> io::Result<Verified> {
        let root = self.files.parent();
        let store = Store {
            root: &root,
            path: &self.files.0,
            check,
        };
        let generation = open_folder(&self.files.0.join("epoch"));
        self.selection.as_mut().unwrap().verify(
            &store,
            &generation,
            &mut self.epoch,
            &mut self.selected,
            self.now,
        )
    }
    fn verify(&mut self) -> io::Result<Verified> {
        self.verify_with(|_| Ok(()))
    }
    /// Stands in for a changed DACL, which another check reads.
    fn protect(&self, name: &str, readonly: bool) {
        let mut permissions = fs::metadata(self.path(name)).unwrap().permissions();
        permissions.set_readonly(readonly);
        fs::set_permissions(self.path(name), permissions).unwrap();
    }
    /// A user's exclusive lock on the whole of `name`.
    fn locked(&self, name: &str) -> File {
        let reader = File::open(self.path(name)).unwrap();
        reader.try_lock().unwrap();
        reader
    }
    /// A user's handle on `name` that shares nothing.
    fn sharing_nothing(&self, name: &str) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(self.path(name))
    }
}
fn open_folder(path: &Path) -> File {
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap()
}

#[path = "require_current_tests.rs"]
mod require_current_tests;

#[test]
fn locks_taken_before_the_start_refuse_neither_it_nor_a_verification() {
    let mut root = Root::new("Committed");
    let _locks = [CURRENT, COMMITTED].map(|name| root.locked(name));
    assert!(fs::read(root.path(CURRENT)).is_err());
    root.load().unwrap();
    for _ in 0..3 {
        assert_eq!(root.verify().unwrap(), Verified::Unchanged);
    }
}

#[test]
fn a_loaded_selection_cannot_be_held_against_its_process() {
    let mut root = Root::loaded("Committed");
    for name in [CURRENT, COMMITTED] {
        assert!(root.sharing_nothing(name).is_err(), "{name}");
        // A lock does come, and is read past.
        let _lock = root.locked(name);
        assert_eq!(root.verify().unwrap(), Verified::Unchanged, "{name}");
    }
}

#[test]
fn a_changed_selection_is_refused_with_and_without_locks() {
    let other = record_of("Committed", "7");
    type Change<'a> = (&'a str, &'a dyn Fn(&Root));
    let changes: [Change; 6] = [
        ("replaced by its own bytes", &|root| {
            root.publish(CURRENT, &record("Committed"))
        }),
        ("replaced", &|root| root.publish(CURRENT, &other)),
        ("missing", &|root| {
            fs::rename(root.path(CURRENT), root.path("aside.bin")).unwrap()
        }),
        ("newer record", &|root| root.publish(NEXT, &next_record())),
        ("unresolved", &|root| {
            root.publish(UNRESOLVED, &record("Unresolved"))
        }),
        ("retired", &|root| root.publish(RETIRED, &record("Retired"))),
    ];
    for (change, apply) in changes {
        for lock in [false, true] {
            let mut root = Root::loaded("Committed");
            apply(&root);
            let _locks = lock.then(|| {
                fs::read_dir(&root.files.0)
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                    .filter(|name| name != "epoch")
                    .map(|name| root.locked(&name))
                    .collect::<Vec<_>>()
            });
            assert!(root.verify().is_err(), "{change}, locked: {lock}");
        }
    }
}

/// While the record is held nobody can write it, so only a start can find
/// other bytes under the same name.
#[test]
fn a_start_refuses_a_root_whose_two_records_differ() {
    let mut root = Root::new("Committed");
    root.publish(CURRENT, &record_of("Committed", "7"));
    assert!(root.load().is_err());
}

#[test]
fn a_record_that_loses_its_protection_is_refused() {
    fn writable(file: &File) -> io::Result<()> {
        if file.metadata()?.permissions().readonly() {
            return Err(deny());
        }
        Ok(())
    }
    let mut root = Root::loaded("Provisional");
    for name in [PHASE, COMMITTED, CURRENT] {
        root.publish(name, &record("Committed"));
    }
    assert_eq!(root.verify().unwrap(), Verified::Committed);
    for name in [PHASE, COMMITTED, CURRENT] {
        root.protect(name, true);
        assert!(root.verify_with(writable).is_err(), "{name}");
        root.protect(name, false);
        assert!(root.verify_with(writable).is_ok(), "{name}");
    }
}

#[test]
fn setups_commit_is_followed_past_a_lock_on_each_record() {
    let mut root = Root::loaded("Provisional");
    let committed = record("Committed");
    let mut locks = Vec::new();
    for name in [PHASE, COMMITTED] {
        root.publish(name, &committed);
        locks.push(root.locked(name));
        assert_eq!(root.verify().unwrap(), Verified::Unchanged, "{name}");
        assert_eq!(root.epoch.phase, "Provisional");
    }
    root.publish(CURRENT, &committed);
    locks.push(root.locked(CURRENT));
    assert_eq!(root.verify().unwrap(), Verified::Committed);
    assert_eq!(root.epoch.phase, "Committed");
    assert_eq!(root.selected, committed);
    // The new records are held from here on.
    drop(locks);
    for name in [PHASE, COMMITTED, CURRENT] {
        assert!(root.sharing_nothing(name).is_err(), "{name}");
    }
    assert_eq!(root.verify().unwrap(), Verified::Unchanged);
}

#[test]
fn a_record_of_the_commit_that_is_held_delays_it_for_a_bounded_time() {
    let committed = record("Committed");
    let publications = [PHASE, COMMITTED, CURRENT];
    // The phase record is not read before the frontier names the commit.
    for (name, published) in [(PHASE, 2), (COMMITTED, 2), (CURRENT, 3)] {
        let mut root = Root::loaded("Provisional");
        let (now, later) = publications.split_at(published);
        for name in now {
            root.publish(name, &committed);
        }
        let holder = root.sharing_nothing(name).unwrap();
        let start = root.now;
        for wait in [Duration::ZERO, PROMOTION_BUDGET - TICK] {
            root.now = start + wait;
            assert_eq!(root.verify().unwrap(), Verified::Held, "{name}");
            assert_eq!(root.epoch.phase, "Provisional", "{name}");
        }
        drop(holder);
        for name in later {
            root.publish(name, &committed);
        }
        assert_eq!(root.verify().unwrap(), Verified::Committed, "{name}");

        let mut root = Root::loaded("Provisional");
        for name in &publications {
            root.publish(name, &committed);
        }
        let _holder = root.sharing_nothing(name).unwrap();
        assert_eq!(root.verify().unwrap(), Verified::Held, "{name}");
        root.now += PROMOTION_BUDGET;
        assert!(root.verify().is_err(), "{name}");
    }
}

/// A committed epoch has no next record to wait for.
#[test]
fn a_new_record_held_against_a_committed_epoch_is_refused_at_once() {
    for (name, bytes) in [
        (CURRENT, record("Committed")),
        (UNRESOLVED, record("Unresolved")),
        (RETIRED, record("Retired")),
        (NEXT, next_record()),
    ] {
        let mut root = Root::loaded("Committed");
        root.publish(name, &bytes);
        let _holder = root.sharing_nothing(name).unwrap();
        assert!(root.verify().is_err(), "{name}");
    }
}

#[test]
fn a_provisional_epoch_refuses_at_once_what_is_not_its_commit() {
    let committed = record("Committed");
    let unresolved = record("Unresolved");
    type Change<'a> = (&'a str, &'a dyn Fn(&Root));
    let changes: [Change; 7] = [
        ("unresolved", &|root| root.publish(UNRESOLVED, &unresolved)),
        ("rolled back", &|root| {
            root.publish_all(&[UNRESOLVED, CURRENT], &unresolved)
        }),
        ("rolled back after its phase record", &|root| {
            root.publish(PHASE, &committed);
            root.publish_all(&[UNRESOLVED, CURRENT], &unresolved);
        }),
        ("retired", &|root| {
            root.publish_all(&[RETIRED, CURRENT], &record("Retired"))
        }),
        ("next epoch", &|root| {
            root.publish_all(&[NEXT, CURRENT], &next_record())
        }),
        ("another package", &|root| {
            root.publish_all(&[PHASE, COMMITTED, CURRENT], &record_of("Committed", "7"))
        }),
        ("no phase record", &|root| {
            root.publish_all(&[COMMITTED, CURRENT], &committed)
        }),
    ];
    for (change, apply) in changes {
        let mut root = Root::loaded("Provisional");
        apply(&root);
        assert!(root.verify().is_err(), "{change}");
        assert_eq!(root.epoch.phase, "Provisional", "{change}");
    }
}

/// Whoever hides a rollback delays the refusal and changes nothing else.
#[test]
fn a_held_rollback_is_refused_once_it_can_be_read() {
    for name in [UNRESOLVED, CURRENT, PHASE] {
        let mut root = Root::loaded("Provisional");
        root.publish(PHASE, &record("Committed"));
        root.publish_all(&[UNRESOLVED, CURRENT], &record("Unresolved"));
        let holder = root.sharing_nothing(name).unwrap();
        assert_eq!(root.verify().unwrap(), Verified::Held, "{name}");
        root.now += PROMOTION_BUDGET - TICK;
        assert_eq!(root.verify().unwrap(), Verified::Held, "{name}");
        drop(holder);
        assert!(root.verify().is_err(), "{name}");
        assert_eq!(root.epoch.phase, "Provisional", "{name}");
    }
}

/// The wait for the rest of the commit and the waits for holders are one, also
/// with a verification between them that nobody held up.
#[test]
fn an_attempt_has_one_wait_for_everything() {
    let committed = record("Committed");
    for held_first in [false, true] {
        let mut root = Root::loaded("Provisional");
        root.publish_all(&[PHASE, COMMITTED], &committed);
        let start = root.now;
        if held_first {
            let _holder = root.sharing_nothing(COMMITTED).unwrap();
            assert_eq!(root.verify().unwrap(), Verified::Held);
            root.now += TICK;
        }
        assert_eq!(root.verify().unwrap(), Verified::Unchanged);
        root.publish(CURRENT, &committed);
        let _holder = root.sharing_nothing(CURRENT).unwrap();
        root.now = start + PROMOTION_BUDGET - TICK;
        assert_eq!(root.verify().unwrap(), Verified::Held);
        root.now = start + PROMOTION_BUDGET;
        assert!(root.verify().is_err(), "held first: {held_first}");
    }
    // A commit first seen unfinished after a wait for a holder gets no other.
    let mut root = Root::loaded("Provisional");
    root.publish_all(&[PHASE, COMMITTED], &committed);
    let holder = root.sharing_nothing(COMMITTED).unwrap();
    assert_eq!(root.verify().unwrap(), Verified::Held);
    drop(holder);
    root.now += PROMOTION_BUDGET;
    assert!(root.verify().is_err());
}

#[test]
fn a_start_refuses_a_newest_record_under_another_name_than_its_own() {
    let mut root = Root::new("Committed");
    root.publish(RETIRED, &record("Committed"));
    assert!(root.load().is_err());
}

/// The records a process holds after a commit. Setup replaces `current.bin`
/// alone, and nobody writes any of them.
#[test]
fn held_records_keep_their_bytes_and_have_one_name() {
    for name in [PHASE, COMMITTED, CURRENT] {
        let mut root = Root::loaded("Provisional");
        root.publish_all(&[PHASE, COMMITTED, CURRENT], &record("Committed"));
        assert_eq!(root.verify().unwrap(), Verified::Committed);
        let path = root.path(name);
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        if name != CURRENT {
            assert!(fs::remove_file(&path).is_err(), "{name}");
            let stage = root.files.file("receipt.tmp");
            assert!(fs::rename(stage, &path).is_err(), "{name}");
        }
        assert_eq!(root.verify().unwrap(), Verified::Unchanged, "{name}");
        fs::hard_link(&path, root.path("epoch/alias.bin")).unwrap();
        assert!(root.verify().is_err(), "{name}");
    }
}

/// Setup replaces `current.bin` while the epoch is provisional, so there an
/// equal file is followed. `a_changed_selection_is_refused_with_and_without_locks`
/// has the committed epoch, which refuses it.
#[test]
fn a_provisional_epoch_follows_an_equal_current_record() {
    let mut root = Root::loaded("Provisional");
    root.publish(CURRENT, &record("Provisional"));
    assert_eq!(root.verify().unwrap(), Verified::Unchanged);
}

#[test]
fn the_wait_for_a_holder_belongs_to_a_provisional_epoch() {
    let now = Instant::now();
    let provisional = Epoch::parse(&record("Provisional")).unwrap();
    let committed = Epoch::parse(&record("Committed")).unwrap();
    assert!(Promotion::default().held(&provisional, now).is_ok());
    assert!(Promotion::default().held(&committed, now).is_err());
}

#[test]
fn a_kept_record_is_opened_once_and_read_past_a_lock() {
    let files = Fixture::new();
    let path = files.file("record.bin");
    let folder = files.parent();
    let kept = KeptRecord::new("record.bin");
    let read = || kept.read(&folder, 64, |_| Ok(()));
    let locked = File::open(&path).unwrap();
    locked.try_lock().unwrap();
    for _ in 0..2 {
        assert_eq!(read().unwrap(), b"record");
    }
    drop(locked);
    // It keeps its name and its bytes, and nobody can refuse it any more.
    assert!(fs::remove_file(&path).is_err());
    assert!(fs::write(&path, b"other").is_err());
    let refusing = OpenOptions::new().read(true).share_mode(0).open(&path);
    assert!(refusing.is_err());
    assert!(kept.read(&folder, 64, |_| Err(deny())).is_err());
    assert!(kept.verify(|_| Err(deny())).is_err());
}
