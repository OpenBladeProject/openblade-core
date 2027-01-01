//! The Windows reads of the PawnIO admission. Every call only reads: the SCM
//! is opened for Connect and the service for QueryConfig and QueryStatus,
//! registry keys for Read in the 64-bit view, as managed's
//! `Registry.LocalMachine` in the 64-bit Service, and device nodes are
//! located without the phantom flag. No test build compiles this module:
//! the decoding it shares with its tests is `registry`'s.
#![allow(unsafe_code)]

use super::registry::{multi_text, text};
use super::{Binding, Configuration, DEVICES, Machine, SERVICE, Service, UNINSTALL};
use std::{
    io,
    mem::{MaybeUninit, size_of},
    os::windows::fs::MetadataExt,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_Status, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW,
    },
    Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
        ERROR_PATH_NOT_FOUND, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SUCCESS, GetLastError,
    },
    Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY,
    System::{
        Registry::{
            HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, RegCloseKey, RegEnumKeyExW,
            RegOpenKeyExW, RegQueryValueExW,
        },
        Services::{
            CloseServiceHandle, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW,
            QueryServiceConfigW, QueryServiceStatus, SC_HANDLE, SC_MANAGER_CONNECT,
            SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_STATUS,
        },
    },
    UI::Shell::{FOLDERID_ProgramFiles, FOLDERID_Windows},
};

/// `QueryServiceConfigW`'s documented maximum response.
const MAXIMUM_CONFIGURATION: u32 = 8 * 1024;
/// The largest registry value read, in bytes.
const MAXIMUM_VALUE: u32 = 64 * 1024;
/// A registry key name's maximum length, with its terminator.
const MAXIMUM_KEY_NAME: usize = 256;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn win32(error: u32) -> io::Error {
    io::Error::from_raw_os_error(error as i32)
}

struct Handle(SC_HANDLE);

impl Handle {
    fn new(raw: SC_HANDLE) -> io::Result<Self> {
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns an SCM database or service handle.
        unsafe { CloseServiceHandle(self.0) };
    }
}

/// The opened `PawnIO` service and the SCM handle it was opened from.
pub(crate) struct OpenedService {
    service: Handle,
    _manager: Handle,
}

impl Service for OpenedService {
    /// Managed `ReadServiceConfigurationBuffer`: the documented size probe,
    /// independently bounded, then the read.
    fn configuration(&self) -> io::Result<Configuration> {
        let mut needed = 0;
        // SAFETY: a null buffer of size zero asks only for the size.
        let succeeded =
            unsafe { QueryServiceConfigW(self.service.0, null_mut(), 0, &mut needed) } != 0;
        // SAFETY: no call intervenes since the probe.
        let error = unsafe { GetLastError() };
        if succeeded || error != ERROR_INSUFFICIENT_BUFFER {
            return Err(win32(if succeeded { 13 } else { error }));
        }
        if (needed as usize) < size_of::<QUERY_SERVICE_CONFIGW>() || needed > MAXIMUM_CONFIGURATION
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "PawnIO service configuration size is outside the Windows API contract.",
            ));
        }
        #[repr(align(8))]
        struct Buffer([u8; MAXIMUM_CONFIGURATION as usize]);
        let mut buffer = Box::new(Buffer([0; MAXIMUM_CONFIGURATION as usize]));
        let mut written = 0;
        // SAFETY: the aligned buffer is writable for `needed` bytes.
        if unsafe {
            QueryServiceConfigW(
                self.service.0,
                buffer.0.as_mut_ptr().cast(),
                needed,
                &mut written,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the successful query initialized the aligned structure.
        let config = unsafe { &*buffer.0.as_ptr().cast::<QUERY_SERVICE_CONFIGW>() };
        let range = buffer.0.as_ptr_range();
        Ok(Configuration {
            service_type: config.dwServiceType,
            start_type: config.dwStartType,
            image_path: string_in(range, needed as usize, config.lpBinaryPathName)
                .unwrap_or_default(),
        })
    }

    fn state(&self) -> io::Result<u32> {
        let mut status = MaybeUninit::<SERVICE_STATUS>::uninit();
        // SAFETY: status points to writable storage for one SERVICE_STATUS.
        if unsafe { QueryServiceStatus(self.service.0, status.as_mut_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the successful query initialized status.
        Ok(unsafe { status.assume_init() }.dwCurrentState)
    }
}

/// A NUL-terminated string the configuration points to, read only within
/// the bytes the query returned.
fn string_in(
    range: std::ops::Range<*const u8>,
    length: usize,
    value: *const u16,
) -> Option<String> {
    let offset = (value as usize).checked_sub(range.start as usize)?;
    if value.is_null() || offset % size_of::<u16>() != 0 || offset >= length {
        return None;
    }
    let units = (length - offset) / size_of::<u16>();
    // SAFETY: the units lie within the initialized, returned buffer.
    let slice = unsafe { std::slice::from_raw_parts(value, units) };
    let end = slice.iter().position(|unit| *unit == 0)?;
    Some(String::from_utf16_lossy(&slice[..end]))
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns an opened registry key.
        unsafe { RegCloseKey(self.0) };
    }
}

/// HKLM\`path` for Read in the 64-bit view, or None when it does not exist.
fn open(path: &str) -> io::Result<Option<Key>> {
    let mut raw: HKEY = null_mut();
    // SAFETY: the path is terminated and the output is writable.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            wide(path).as_ptr(),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut raw,
        )
    };
    match status {
        ERROR_SUCCESS => Ok(Some(Key(raw))),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        error => Err(win32(error)),
    }
}

/// A value's type and bytes, or None when it does not exist.
fn value(key: &Key, name: &str) -> io::Result<Option<(u32, Vec<u8>)>> {
    let name = wide(name);
    let mut kind = 0;
    let mut size = 0u32;
    // SAFETY: a null buffer asks only for the type and size.
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            name.as_ptr(),
            null(),
            &mut kind,
            null_mut(),
            &mut size,
        )
    };
    match status {
        ERROR_SUCCESS => {}
        ERROR_FILE_NOT_FOUND => return Ok(None),
        error => return Err(win32(error)),
    }
    if size > MAXIMUM_VALUE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "A PawnIO registry value exceeds its size bound.",
        ));
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: the buffer has the advertised size.
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            name.as_ptr(),
            null(),
            &mut kind,
            data.as_mut_ptr(),
            &mut size,
        )
    };
    match status {
        ERROR_SUCCESS => {}
        ERROR_FILE_NOT_FOUND => return Ok(None),
        ERROR_MORE_DATA => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "A PawnIO registry value changed while it was read.",
            ));
        }
        error => return Err(win32(error)),
    }
    data.truncate(size as usize);
    Ok(Some((kind, data)))
}

/// A known folder, resolved without process environment variables.
fn folder(id: &windows_sys::core::GUID) -> io::Result<String> {
    crate::service_install_identity::known_folder(id)?
        .into_os_string()
        .into_string()
        .map_err(|_| io::Error::other("A Windows known folder is not valid Unicode."))
}

/// The production reads.
pub(crate) struct Windows;

impl Machine for Windows {
    type Service = OpenedService;

    fn windows(&self) -> io::Result<String> {
        folder(&FOLDERID_Windows)
    }

    fn program_files(&self) -> io::Result<String> {
        folder(&FOLDERID_ProgramFiles)
    }

    fn service(&self) -> io::Result<Option<OpenedService>> {
        // SAFETY: null names select the local active SCM database.
        let manager = Handle::new(unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) })?;
        let name = wide(SERVICE);
        // SAFETY: a live SCM handle and a terminated name.
        let raw = unsafe {
            OpenServiceW(
                manager.0,
                name.as_ptr(),
                SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS,
            )
        };
        if raw.is_null() {
            // SAFETY: no call intervenes since OpenServiceW.
            return match unsafe { GetLastError() } {
                ERROR_SERVICE_DOES_NOT_EXIST => Ok(None),
                error => Err(win32(error)),
            };
        }
        Ok(Some(OpenedService {
            service: Handle(raw),
            _manager: manager,
        }))
    }

    fn uninstall_registered(&self) -> io::Result<bool> {
        Ok(open(UNINSTALL)?.is_some())
    }

    fn instances(&self) -> io::Result<Vec<String>> {
        let Some(key) = open(DEVICES)? else {
            return Ok(Vec::new());
        };
        let mut names = Vec::new();
        for index in 0.. {
            let mut name = [0u16; MAXIMUM_KEY_NAME];
            let mut length = name.len() as u32;
            // SAFETY: the name buffer holds `length` units; no class or time.
            let status = unsafe {
                RegEnumKeyExW(
                    key.0,
                    index,
                    name.as_mut_ptr(),
                    &mut length,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            match status {
                ERROR_SUCCESS => {
                    names.push(String::from_utf16_lossy(&name[..length as usize]));
                }
                ERROR_NO_MORE_ITEMS => break,
                error => return Err(win32(error)),
            }
        }
        Ok(names)
    }

    fn locate(&self, id: &str) -> (u32, u32) {
        let id = wide(id);
        let mut node = 0;
        // SAFETY: a terminated instance ID and writable node storage.
        let result =
            unsafe { CM_Locate_DevNodeW(&mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
        (result, node)
    }

    fn binding(&self, instance: &str) -> io::Result<Option<Binding>> {
        let Some(key) = open(&format!(r"{DEVICES}\{instance}"))? else {
            return Ok(None);
        };
        Ok(Some(Binding {
            service: value(&key, "Service")?.and_then(|(kind, data)| text(kind, &data)),
            hardware_ids: value(&key, "HardwareID")?
                .and_then(|(kind, data)| multi_text(kind, &data)),
        }))
    }

    fn device_status(&self, node: u32) -> u32 {
        let mut status = 0;
        let mut problem = 0;
        // SAFETY: writable status and problem storage for a located node.
        unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, node, 0) }
    }

    fn verify_catalog(&self, catalog: &str, driver: &str) -> io::Result<String> {
        crate::driver_trust::windows::verify_catalog_members(
            catalog,
            &[driver],
            &[crate::driver_trust::MICROSOFT_HARDWARE_COMPATIBILITY_PUBLISHER],
        )
    }

    fn file_exists(&self, path: &str) -> bool {
        std::fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY == 0)
    }

    fn verify_embedded_signature(&self, driver: &str) -> io::Result<String> {
        crate::driver_trust::windows::verify_embedded_signature(
            driver,
            &[crate::driver_trust::MICROSOFT_HARDWARE_COMPATIBILITY_PUBLISHER],
        )
    }
}
