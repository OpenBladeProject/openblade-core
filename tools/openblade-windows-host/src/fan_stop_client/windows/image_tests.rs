//! The held guardian image over real NTFS files in a private temporary
//! folder. The share, rename and identity rules are the system's; only the
//! fixture's own files are created or changed, and none is started.

use super::{GuardianImage, PinnedImage};
use crate::guardian_installation::pin_image_admitting;
use crate::windows_protected_path::long_temp_dir;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_EXECUTE, FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, SYNCHRONIZE,
};

const BYTES: &[u8] = b"inert guardian image";
const GUARDIAN: &str = "OpenBlade.FanStop.Guardian.exe";

/// [`GuardianImage::pin`] for files that belong to the user who runs the test.
pub(in super::super) fn pin(image: &GuardianImage) -> io::Result<PinnedImage> {
    image.require_held(pin_image_admitting(image.path(), |_| Some(true))?)
}

/// `<temp>\OpenBlade.GuardianImage-*\<epoch>\app` with a guardian file.
pub(in super::super) struct Epoch(PathBuf);

impl Epoch {
    pub(in super::super) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let epoch = Self(long_temp_dir().join(format!(
            "OpenBlade.GuardianImage-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        let _ = fs::remove_dir_all(&epoch.0);
        fs::create_dir_all(epoch.app()).unwrap();
        fs::write(epoch.image(), BYTES).unwrap();
        epoch
    }

    fn folder(&self) -> PathBuf {
        self.0.join("epoch")
    }

    fn app(&self) -> PathBuf {
        self.folder().join("app")
    }

    pub(in super::super) fn image(&self) -> PathBuf {
        self.app().join(GUARDIAN)
    }

    /// As the custody holds it, with its true digest.
    pub(in super::super) fn held(&self) -> GuardianImage {
        self.image_of(custody(&self.image()))
    }

    fn image_of(&self, held: File) -> GuardianImage {
        GuardianImage::new(self.image(), Sha256::digest(BYTES).into(), held).unwrap()
    }

    /// Any user's open: the image grants Users read.
    pub(in super::super) fn reader(&self) -> File {
        open(&self.image(), FILE_GENERIC_READ, FILE_SHARE_READ).unwrap()
    }

    pub(in super::super) fn held_with_another_digest(&self) -> GuardianImage {
        let digest = Sha256::digest(b"another image").into();
        GuardianImage::new(self.image(), digest, custody(&self.image())).unwrap()
    }

    /// The path names a new file with the same bytes. The custody's handle
    /// shares no deletion, so only a weaker one lets a test do this.
    pub(in super::super) fn held_then_replaced(&self) -> GuardianImage {
        let image = self.held_then_removed();
        fs::write(self.image(), BYTES).unwrap();
        image
    }

    pub(in super::super) fn held_then_removed(&self) -> GuardianImage {
        let held = open(
            &self.image(),
            FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_DELETE,
        )
        .unwrap();
        fs::rename(self.image(), self.app().join("aside.exe")).unwrap();
        self.image_of(held)
    }

    /// The image is held in the folder its epoch was moved to, and another
    /// epoch with the same bytes is at the recorded path.
    pub(in super::super) fn held_in_a_moved_epoch(&self) -> GuardianImage {
        let moved = self.0.join("moved");
        fs::rename(self.folder(), &moved).unwrap();
        fs::create_dir_all(self.app()).unwrap();
        fs::write(self.image(), BYTES).unwrap();
        self.image_of(custody(&moved.join("app").join(GUARDIAN)))
    }

    /// Whether something still keeps the image from being changed.
    pub(in super::super) fn locked(&self) -> bool {
        match OpenOptions::new().append(true).open(self.image()) {
            Ok(_) => false,
            Err(error) => {
                assert_eq!(code(&error), ERROR_SHARING_VIOLATION);
                true
            }
        }
    }
}

impl Drop for Epoch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open(path: &Path, access: u32, share: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(access)
        .share_mode(share)
        .open(path)
}

/// `native_package::open_file`'s access and sharing.
fn custody(path: &Path) -> File {
    open(path, FILE_GENERIC_READ, FILE_SHARE_READ).unwrap()
}

fn code(error: &io::Error) -> u32 {
    error.raw_os_error().unwrap().cast_unsigned()
}

#[test]
fn the_held_image_can_be_run_and_read_but_not_changed_moved_or_replaced() {
    let epoch = Epoch::new();
    let image = epoch.held();
    let path = epoch.image();
    // The loader's open, and every check's.
    open(
        &path,
        FILE_EXECUTE | SYNCHRONIZE,
        FILE_SHARE_READ | FILE_SHARE_DELETE,
    )
    .unwrap();
    open(&path, FILE_GENERIC_READ, FILE_SHARE_READ).unwrap();
    assert!(epoch.locked());
    let everything = FILE_SHARE_READ | FILE_SHARE_DELETE | 2;
    for result in [
        open(&path, DELETE, everything).map(drop),
        fs::remove_file(&path),
        fs::rename(&path, epoch.app().join("aside.exe")),
    ] {
        assert_eq!(code(&result.unwrap_err()), ERROR_SHARING_VIOLATION);
    }
    // NTFS moves no folder while a file below it is open.
    for folder in [epoch.app(), epoch.folder()] {
        let moved = fs::rename(&folder, epoch.0.join("moved")).unwrap_err();
        assert_eq!(code(&moved), ERROR_ACCESS_DENIED, "{}", folder.display());
    }
    // A clone is the same hold, and the last one ends it.
    let other = image.clone();
    drop(image);
    assert!(epoch.locked());
    drop(other);
    assert!(!epoch.locked());
}

#[test]
fn a_pin_names_the_held_file_and_holds_its_path_by_itself() {
    let epoch = Epoch::new();
    let image = epoch.held();
    let pinned = pin(&image).unwrap();
    assert_eq!(pinned.path(), epoch.image());
    // Two checks of one image do not disturb each other.
    pin(&image).unwrap();
    drop(image);
    assert!(epoch.locked());
    drop(pinned);
    assert!(!epoch.locked());
}

#[test]
fn a_path_or_digest_that_is_not_the_held_images_is_refused() {
    type Case = (
        fn(&Epoch) -> GuardianImage,
        io::ErrorKind,
        Option<&'static str>,
    );
    let other_file = Some("The guardian path does not name the held image.");
    let cases: [Case; 4] = [
        (
            Epoch::held_with_another_digest,
            io::ErrorKind::PermissionDenied,
            Some("The guardian image differs from its package record."),
        ),
        (
            Epoch::held_then_replaced,
            io::ErrorKind::PermissionDenied,
            other_file,
        ),
        (
            Epoch::held_in_a_moved_epoch,
            io::ErrorKind::PermissionDenied,
            other_file,
        ),
        (Epoch::held_then_removed, io::ErrorKind::NotFound, None),
    ];
    for (image, kind, message) in cases {
        let epoch = Epoch::new();
        let error = pin(&image(&epoch)).err().unwrap();
        assert_eq!(error.kind(), kind, "{error}");
        if let Some(message) = message {
            assert_eq!(error.to_string(), message);
        }
    }
}

/// Production's own check: the held image must also be protected from the
/// signed-in user, whom the temporary folder grants every right.
#[test]
fn an_image_that_a_user_can_change_is_refused() {
    let epoch = Epoch::new();
    let error = epoch.held().pin().err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
}

/// A reader's exclusive byte-range lock would fail every other handle's reads.
#[test]
fn the_held_image_keeps_every_reader_from_locking_it_until_its_last_duplicate_closes() {
    let epoch = Epoch::new();
    let reader = epoch.reader();
    let refused = || matches!(reader.try_lock(), Err(TryLockError::WouldBlock));
    let custody = custody(&epoch.image());
    let image = epoch.image_of(custody.try_clone().unwrap());
    assert!(refused());
    // A pin opens and closes the file through its own handle.
    drop(pin(&image).unwrap());
    assert!(refused());
    // The custody, a clone and the client each let go in turn.
    drop(custody);
    assert!(refused());
    let clone = image.clone();
    drop(image);
    assert!(refused());
    drop(clone);
    reader.try_lock().unwrap();
}

/// The Service that stops and the one that starts hold the image at once, and
/// Setup and the C# custody read it through handles of their own.
#[test]
fn two_services_hold_the_image_while_others_read_it() {
    let epoch = Epoch::new();
    let stopping = epoch.held();
    let starting = epoch.held();
    let mut bytes = Vec::new();
    epoch.reader().read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, BYTES);
    pin(&stopping).unwrap();
    drop(stopping);
    assert!(epoch.reader().try_lock().is_err());
    pin(&starting).unwrap();
}

#[test]
fn an_image_another_process_has_locked_is_refused() {
    let epoch = Epoch::new();
    let reader = epoch.reader();
    reader.try_lock().unwrap();
    let error = GuardianImage::new(epoch.image(), [0; 32], custody(&epoch.image())).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
}

thread_local! {
    /// How often [`counted`] was asked, and the call it refuses.
    static RULE: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

fn counted(_: &[u8]) -> Option<bool> {
    let (asked, refused) = RULE.get();
    RULE.set((asked + 1, refused));
    Some(asked + 1 != refused)
}

#[test]
fn the_protection_rule_covers_the_folder_and_then_the_file() {
    let epoch = Epoch::new();
    for (refused, asked) in [(0, 2), (1, 1), (2, 2)] {
        RULE.set((0, refused));
        let pinned = pin_image_admitting(&epoch.image(), counted);
        assert_eq!(pinned.is_ok(), refused == 0, "refused call {refused}");
        assert_eq!(RULE.get().0, asked, "refused call {refused}");
    }
}
