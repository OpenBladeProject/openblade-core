//! The journal's own rechecks, over a private temporary store and a
//! storage whose run-root verdicts are scripted in order. Nothing here
//! opens the real guardian store.
use super::*;
use crate::windows_protected_path::long_temp_dir;
use std::collections::VecDeque;
use std::fs;
use std::io::ErrorKind;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

const RUN: &str = "fedcba9876543210fedcba9876543210";

/// A private store directory, removed on drop.
struct Store(PathBuf);

impl Store {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = long_temp_dir().join(format!(
            "openblade-fan-stop-journal-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn run_root(&self) -> PathBuf {
        self.0.join(RUN)
    }

    fn journal(&self) -> PathBuf {
        self.run_root().join(FILE_NAME)
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The store, with each run-root check answered by the next scripted
/// verdict (then accepted). The journal's own checks still run.
struct Verdicts {
    store: PathBuf,
    run_root: StdMutex<VecDeque<Option<ErrorKind>>>,
    checks: Arc<AtomicUsize>,
    /// The existing journal's own check refuses with this.
    journal: Option<ErrorKind>,
}

impl Verdicts {
    fn new(store: &Store, run_root: &[Option<ErrorKind>]) -> Self {
        Self {
            store: store.0.clone(),
            run_root: StdMutex::new(run_root.iter().copied().collect()),
            checks: Arc::default(),
            journal: None,
        }
    }
}

impl Storage for Verdicts {
    fn store(&self) -> io::Result<Option<File>> {
        File::options()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&self.store)
            .map(Some)
    }

    fn verify_run_root(&self, _: &File) -> io::Result<()> {
        self.checks.fetch_add(1, Ordering::Relaxed);
        match self.run_root.lock().unwrap().pop_front().flatten() {
            Some(kind) => Err(kind.into()),
            None => Ok(()),
        }
    }

    fn verify_journal(&self, _: &File) -> io::Result<()> {
        self.journal.map_or(Ok(()), |kind| Err(kind.into()))
    }
}

#[test]
fn creation_rechecks_the_run_root_after_opening_the_file() {
    let store = Store::new();
    let storage = Verdicts::new(&store, &[None, Some(ErrorKind::PermissionDenied)]);
    let checks = storage.checks.clone();
    let journal = RunJournal::new(storage, RUN.into());
    assert_eq!(
        journal.create_new(b"header").unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(checks.load(Ordering::Relaxed), 2);
    // The file consumes the run root, and nothing was written or held.
    assert_eq!(fs::read(store.journal()).unwrap(), b"");
    assert!(journal.append(b"record").is_err());
}

#[test]
fn creation_rechecks_that_the_opened_file_has_one_link() {
    let store = Store::new();
    let second = store.0.join("second-link");
    let link = (store.journal(), second.clone());
    let journal = RunJournal::new(Verdicts::new(&store, &[]), RUN.into()).with_fault(Box::new(
        move |stage| {
            if stage == Stage::Created {
                fs::hard_link(&link.0, &link.1)?;
            }
            Ok(())
        },
    ));
    let error = journal.create_new(b"header").unwrap_err();
    assert!(second.exists(), "the link was not created: {error}");
    assert_eq!(fs::read(store.journal()).unwrap(), b"");
    assert!(journal.append(b"record").is_err());
}

#[test]
fn an_existing_journal_with_a_second_link_is_not_read() {
    let store = Store::new();
    fs::create_dir(store.run_root()).unwrap();
    fs::write(store.journal(), b"header").unwrap();
    let read = |store: &Store| RunJournal::new(Verdicts::new(store, &[]), RUN.into()).read(16);
    assert_eq!(read(&store).unwrap(), b"header");

    fs::hard_link(store.journal(), store.0.join("second-link")).unwrap();
    let error = read(&store).unwrap_err();
    assert_ne!(error.kind(), ErrorKind::NotFound, "{error}");
    assert!(PresentJournalUnreadable::marks(&error), "{error}");
}

#[test]
fn a_journal_another_owner_holds_is_present_but_unreadable() {
    let store = Store::new();
    fs::create_dir(store.run_root()).unwrap();
    fs::write(store.journal(), b"header").unwrap();
    // Held as a live owner holds its journal: sharing nothing.
    let _held = File::options()
        .read(true)
        .share_mode(0)
        .open(store.journal())
        .unwrap();
    let journal = RunJournal::new(Verdicts::new(&store, &[]), RUN.into());
    let error = journal.read(16).unwrap_err();
    assert!(PresentJournalUnreadable::marks(&error), "{error}");
    assert_ne!(error.kind(), ErrorKind::NotFound, "{error}");
}

#[test]
fn an_unverifiable_run_root_is_not_a_present_journal() {
    let store = Store::new();
    fs::create_dir(store.run_root()).unwrap();
    fs::write(store.journal(), b"header").unwrap();
    let storage = Verdicts::new(&store, &[Some(ErrorKind::PermissionDenied)]);
    let checks = storage.checks.clone();
    let error = RunJournal::new(storage, RUN.into()).read(16).unwrap_err();
    assert_eq!(checks.load(Ordering::Relaxed), 1);
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    assert!(!PresentJournalUnreadable::marks(&error), "{error}");
}

#[test]
fn a_journal_that_fails_its_check_is_present_but_unreadable() {
    let store = Store::new();
    fs::create_dir(store.run_root()).unwrap();
    fs::write(store.journal(), b"header").unwrap();
    // A refusal that reads as not found must not read as no journal.
    for kind in [ErrorKind::PermissionDenied, ErrorKind::NotFound] {
        let storage = Verdicts {
            journal: Some(kind),
            ..Verdicts::new(&store, &[])
        };
        let error = RunJournal::new(storage, RUN.into()).read(16).unwrap_err();
        assert!(PresentJournalUnreadable::marks(&error), "{error}");
        assert_ne!(error.kind(), ErrorKind::NotFound, "{error}");
    }
}
