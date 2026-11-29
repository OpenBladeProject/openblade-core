//! The Windows side of the NVML gate: the package reads and trust checks of
//! `driver_trust::windows`, a stamp and directory listing over the file
//! system, and the loader calls. Only `load` and `free` change the process.

use super::{Machine, Stamp};
use crate::driver_trust::{
    MICROSOFT_HARDWARE_COMPATIBILITY_PUBLISHER, Reject,
    package::{Machine as _, Registry},
    paths::ends_with_ci,
    windows::{self as trust, HeldFile},
};
use std::{io, os::windows::fs::MetadataExt, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetModuleFileNameW, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

/// The most directory entries a package listing reads.
const MAXIMUM_ENTRIES: usize = 16_384;
/// `GetModuleFileNameW`'s buffer, in UTF-16 units.
const MODULE_PATH: usize = 32_768;

/// The production reads and loader calls.
pub(super) struct Windows;

impl Machine for Windows {
    type Hold = HeldFile;
    type Library = HMODULE;

    fn windows(&self) -> io::Result<String> {
        trust::Machine.windows()
    }

    fn registry(&self, key: &str, name: &str) -> io::Result<Registry> {
        trust::Machine.registry(key, name)
    }

    fn stamp(&self, path: &str) -> io::Result<Option<Stamp>> {
        match std::fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => Ok(Some(Stamp {
                length: metadata.file_size(),
                created: metadata.creation_time(),
                written: metadata.last_write_time(),
            })),
            Ok(_) => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn catalogs(&self, directory: &str) -> io::Result<Vec<String>> {
        let mut catalogs = Vec::new();
        for (index, entry) in std::fs::read_dir(directory)?.enumerate() {
            if index >= MAXIMUM_ENTRIES {
                return Err(io::Error::other(
                    "The driver package directory exceeds the inspection bound.",
                ));
            }
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            // A name that is not valid Unicode is no catalog the gate can
            // name; it still counts towards an ambiguous package.
            let name = entry.file_name().to_string_lossy().into_owned();
            if ends_with_ci(&name, ".cat") {
                catalogs.push(name);
            }
        }
        Ok(catalogs)
    }

    fn hold(&self, path: &str, publisher: &dyn Fn(&str) -> bool) -> Result<HeldFile, Reject> {
        trust::hold_authenticode_file(path, publisher)
    }

    fn verify_catalog(&self, catalog: &str, member: &str) -> io::Result<()> {
        trust::verify_catalog_members(
            catalog,
            &[member],
            &[MICROSOFT_HARDWARE_COMPATIBILITY_PUBLISHER],
        )
        .map(drop)
    }

    fn load(&self, path: &str) -> io::Result<HMODULE> {
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: A terminated full path. LOAD_LIBRARY_SEARCH_SYSTEM32
        // searches only System32 for the library's dependencies.
        let module =
            unsafe { LoadLibraryExW(path.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(module)
        }
    }

    fn module_path(&self, library: &HMODULE) -> io::Result<String> {
        let mut buffer = vec![0u16; MODULE_PATH];
        // SAFETY: The module is loaded and the buffer has the advertised
        // capacity.
        let length =
            unsafe { GetModuleFileNameW(*library, buffer.as_mut_ptr(), buffer.len() as u32) }
                as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length >= buffer.len() {
            return Err(io::Error::other("The loaded module path is too long."));
        }
        Ok(String::from_utf16_lossy(&buffer[..length]))
    }

    fn free(&self, library: HMODULE) {
        // SAFETY: The load took this reference and nothing in the module ran.
        unsafe { FreeLibrary(library) };
    }
}
