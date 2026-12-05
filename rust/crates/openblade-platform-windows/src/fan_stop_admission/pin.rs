//! The reviewed InpOut driver file pin (managed
//! `So6120NativeAcquisition.PinDriverFile`).
//!
//! Managed checks the expected path and the leaf's reparse attribute, opens
//! the file share-read and hashes it. This pin also refuses a reparse point
//! at every component below the root, opens the leaf without following a
//! reparse point, and requires the held handle to be a regular file whose
//! normalized final path is the expected one, before measuring the held
//! file. While the pin is held, the file cannot be written, renamed or
//! deleted.
#![allow(unsafe_code)]

use super::{final_path_matches, io_error};
use openblade_domain::fan_stop::admission::{
    SourceError,
    driver::{DriverReview, HeldDriver, INPOUT_DRIVER, PinRefusal, pin_content, pin_path},
};
use std::{
    fs::File,
    io::Read,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    GetFinalPathNameByHandleW,
};

/// Why the pin was not taken.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinFailure {
    /// A reviewed rule refused the file (managed's
    /// `InvalidOperationException`, with [`PinRefusal::message`]).
    Refused(PinRefusal),
    /// A path component or the file could not be read.
    Read(SourceError),
}

/// The held share-read driver file. Dropping it releases the pin.
#[derive(Debug)]
pub struct PinnedDriver {
    file: File,
    path: String,
}

impl HeldDriver for PinnedDriver {
    fn is_held(&self) -> bool {
        // The handle is owned and lives exactly as long as this value.
        true
    }

    fn path(&self) -> &str {
        &self.path
    }

    fn bytes(&self) -> Result<u64, SourceError> {
        self.file
            .metadata()
            .map(|metadata| metadata.len())
            .map_err(|error| io_error(&error))
    }
}

/// Pins the reviewed InpOut driver at `windows_directory`'s expected path,
/// which the admitted metadata (`metadata_file_path`) must also name.
///
/// The caller passes a Windows directory read afresh for this pin, as
/// managed rereads it inside `PinDriverFile`; reusing the one the metadata
/// was captured with would let the two checks agree on a stale value.
pub fn pin_driver_file(
    windows_directory: &str,
    metadata_file_path: Option<&str>,
) -> Result<PinnedDriver, PinFailure> {
    pin_reviewed(windows_directory, metadata_file_path, &INPOUT_DRIVER)
}

/// The pin against `review`; tests pass a fixture review.
pub(super) fn pin_reviewed(
    windows_directory: &str,
    metadata_file_path: Option<&str>,
    review: &DriverReview,
) -> Result<PinnedDriver, PinFailure> {
    let read = |error: std::io::Error| PinFailure::Read(io_error(&error));
    let refused = PinFailure::Refused(PinRefusal::PathUnavailable);
    let expected = pin_path(windows_directory, metadata_file_path).map_err(PinFailure::Refused)?;
    if !components_admitted(Path::new(&expected)).map_err(PinFailure::Read)? {
        return Err(refused);
    }
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&expected)
        .map_err(read)?;
    if !held_file_admitted(&file, &expected).map_err(PinFailure::Read)? {
        return Err(refused);
    }
    // The read is bounded by the reviewed length; a longer file reads one
    // byte past it and is refused by its length.
    let bytes = file.metadata().map_err(read)?.len();
    let mut content = Vec::new();
    (&file)
        .take(review.bytes.saturating_add(1))
        .read_to_end(&mut content)
        .map_err(read)?;
    pin_content(review, bytes, &content).map_err(PinFailure::Refused)?;
    Ok(PinnedDriver {
        file,
        path: expected,
    })
}

/// Whether no component of `path` below its root is a reparse point, by
/// each component's own attributes.
pub(super) fn components_admitted(path: &Path) -> Result<bool, SourceError> {
    for component in path.ancestors().filter(|path| path.parent().is_some()) {
        let metadata = std::fs::symlink_metadata(component).map_err(|error| io_error(&error))?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether the held handle is a regular file, not itself a reparse point,
/// whose final path is `expected`. A component replaced after its check
/// leaves another final path.
pub(super) fn held_file_admitted(file: &File, expected: &str) -> Result<bool, SourceError> {
    let metadata = file.metadata().map_err(|error| io_error(&error))?;
    Ok(metadata.is_file()
        && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
        && final_path(file).is_some_and(|path| final_path_matches(&path, expected)))
}

/// The held handle's normalized DOS final path.
fn final_path(file: &File) -> Option<String> {
    let mut units = vec![0u16; 512];
    for _ in 0..2 {
        let capacity = u32::try_from(units.len()).ok()?;
        // SAFETY: live handle and a writable buffer of `capacity` units;
        // flags 0 request the normalized DOS name.
        let written = unsafe {
            GetFinalPathNameByHandleW(file.as_raw_handle(), units.as_mut_ptr(), capacity, 0)
        };
        if written == 0 {
            return None;
        }
        if written < capacity {
            return String::from_utf16(&units[..written as usize]).ok();
        }
        // `written` is the size needed, with its terminator.
        units = vec![0; usize::try_from(written).ok()?];
    }
    None
}
