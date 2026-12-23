//! The guardian image the client launches: the one the Service's package
//! custody holds.
//!
//! The custody opens each role image of its epoch for reading with
//! `FILE_SHARE_READ` alone, hashes it through that handle and compares the
//! digest with the package's records. While the handle stays open:
//!
//! - an open for writing or deleting fails, so the file cannot be changed,
//!   deleted, renamed or replaced;
//! - an open for reading or executing that shares reading succeeds, so the
//!   loader's (execute, sharing read and delete), the guardian's check of its
//!   own image and this module's check all work.
//!
//! Share modes do not cover byte-range locks, so [`GuardianImage`] also holds
//! a shared one ([`GuardianImage::new`]).
//!
//! [`GuardianImage`] shares that handle, so the image stays held from the
//! Service's admission until the client's last run has ended, also when the
//! custody goes first. [`GuardianImage::pin`] checks that the path still leads
//! to the held file. The result pins the path as well, and the client keeps
//! it across the launch, so nothing can change between the check and
//! `CreateProcessW`.

use crate::guardian_installation::{InstalledImage, pin_installed_image};
use crate::windows_protected_path::{check_regular_file, denied};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The guardian image of the Service's own package epoch, held open.
#[derive(Clone, Debug)]
pub struct GuardianImage {
    path: PathBuf,
    digest: [u8; 32],
    held: Arc<File>,
}

impl GuardianImage {
    /// The image at `path` that the custody holds as `held`, opened without
    /// write or delete sharing, whose SHA-256 its package records as `digest`.
    /// An image that another process has locked is refused.
    pub fn new(path: PathBuf, digest: [u8; 32], held: File) -> io::Result<Self> {
        // Users may read the image, and read access is enough for an exclusive
        // byte-range lock, which fails every other handle's reads. One taken
        // after the reservation would fail the owner's check and strand the
        // run. This shared lock refuses it, lets everyone read, and ends with
        // the last duplicate of `held`.
        held.try_lock_shared()?;
        Ok(Self {
            path,
            digest,
            held: Arc::new(held),
        })
    }

    /// Where the epoch keeps the image, and the only path it is launched from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The SHA-256 the package records for the image.
    pub const fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    /// Managed `VerifyProtectedPath` on the image and its directory, then that
    /// the path names the held file and its bytes have the recorded digest.
    pub(super) fn pin(&self) -> io::Result<PinnedImage> {
        self.require_held(pin_installed_image(&self.path)?)
    }

    /// `installed`, which the path named when it was pinned, as the held image.
    fn require_held(&self, installed: InstalledImage) -> io::Result<PinnedImage> {
        if check_regular_file(installed.file())? != check_regular_file(&self.held)? {
            return Err(denied("The guardian path does not name the held image."));
        }
        // Read through the new handle: the held one shares its file position
        // with the custody.
        let mut hash = Sha256::new();
        io::copy(&mut installed.file(), &mut hash)?;
        if hash.finalize()[..] != self.digest {
            return Err(denied(
                "The guardian image differs from its package record.",
            ));
        }
        Ok(PinnedImage {
            path: self.path.clone(),
            _installed: installed,
        })
    }
}

/// The checked image. Its path names the held file until this drops.
pub(super) struct PinnedImage {
    path: PathBuf,
    _installed: InstalledImage,
}

impl PinnedImage {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
#[path = "image_tests.rs"]
pub(super) mod tests;
