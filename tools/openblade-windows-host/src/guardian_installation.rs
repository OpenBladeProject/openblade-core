//! The Fan Stop guardian's installation checks, shared by the guardian and
//! the Service's client: managed `FanStopGuardianTransport.RequireSystem`
//! and `VerifyProtectedPath` on an installed image and its directory.
//!
//! The image rule itself is the store's descriptor check over the rules
//! that apply to the object ([`trusted_image`]); this module pins the path
//! and opens the image without following a reparse point.

use crate::fan_stop_store::trusted_image;
use crate::windows_protected_path as paths;
use crate::windows_token::{Identity, process_token};
use std::fs::File;
use std::io;
use std::path::Path;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_READ, FILE_SHARE_READ};

/// Managed `RequireSystem`'s identity: LocalSystem in a 64-bit process.
pub(crate) fn local_system(identity: &Identity) -> bool {
    cfg!(target_pointer_width = "64") && identity.sid == "S-1-5-18"
}

/// Managed `FanStopGuardianTransport.RequireSystem`: LocalSystem in a
/// 64-bit process. The Service's client and the guardian both require it.
pub(crate) fn require_local_system() -> io::Result<()> {
    if local_system(&Identity::read(&process_token()?)?) {
        return Ok(());
    }
    Err(paths::denied(
        "The fan guardian requires the installed LocalSystem service.",
    ))
}

/// Managed `VerifyProtectedPath` on the guardian's installed image or its
/// directory: a trusted owner and no effective untrusted mutation right.
fn verify_trusted_image(file: &File) -> io::Result<()> {
    paths::verify_descriptor(file, trusted_image)
}

/// Managed `VerifyProtectedPath` on an installed image and its directory
/// (`WindowsFanStopGuardianClient.cs` 38-39, `RetainPeer` 76, and the
/// guardian's own image and the Service's): the directory pinned from the
/// drive and verified, then the image opened below it without following a
/// reparse point, a plain file, and verified.
pub(crate) fn verify_installed_image(image: &Path) -> io::Result<()> {
    let local = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Guardian paths must be local absolute paths.",
        )
    };
    let parent = image.parent().ok_or_else(local)?;
    let name = image.file_name().ok_or_else(local)?;
    let (directory, _ancestors, _) = paths::pin_root(parent)?;
    verify_trusted_image(&directory)?;
    let file = paths::open_relative(
        &directory,
        name,
        FILE_GENERIC_READ,
        FILE_SHARE_READ,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )?;
    paths::check_regular_file(&file)?;
    verify_trusted_image(&file)
}
