//! The operating-system reads behind [`WindowsAdmissionReaders`]. Each is a
//! query; failures carry `HRESULT_FROM_WIN32` of the call's error.
#![allow(unsafe_code)]

use super::{
    DOS_TARGET_CAPACITY, E_FAIL, MAX_REGISTRY_STRING_BYTES, architecture, controllers,
    decode_registry_string, first_dos_target, hid, io_error, read_firmware_table, user_interactive,
    wide,
};
use openblade_domain::fan_stop::{
    admission::{
        ControllerSource, SessionSource, SmbiosSource, SourceError,
        capture::{Controllers, SmbiosUnavailable},
        driver::{
            DRIVER_NAME, DRIVER_SERVICE_KEY, DriverContent, DriverSource, INPOUT_DRIVER,
            ServiceState, sha256_hex,
        },
        hid::{HidProbe, HidSource},
        host::{HostKey, HostSource, PlatformEvidence},
        smbios::RAW_SMBIOS_PROVIDER,
    },
    sampler::SessionMetadata,
};
use std::{
    ffi::c_void,
    fs::File,
    io::Read,
    mem::size_of,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    ptr::{null, null_mut},
};
use windows_sys::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, ERROR_UNSUPPORTED_TYPE,
            GetLastError,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            QueryDosDeviceW,
        },
        System::{
            Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
            Registry::{
                HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
                RRF_SUBKEY_WOW6464KEY, RegGetValueW,
            },
            RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId},
            Services::{
                CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE,
                SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_STATUS,
            },
            StationsAndDesktops::{
                GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
            },
            SystemInformation::{
                GetSystemFirmwareTable, GetSystemWindowsDirectoryW, OSVERSIONINFOEXW,
                OSVERSIONINFOW,
            },
            Threading::{GetCurrentProcess, GetCurrentProcessId, IsWow64Process2},
        },
    },
};

/// The key whose `InstallationType` managed reads for `IsWorkstation`.
const CURRENT_VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
/// The longest Windows directory read, in UTF-16 units.
const MAX_DIRECTORY_UNITS: u32 = 32_768;

/// The Windows admission readers. It holds nothing; each call reads afresh.
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsAdmissionReaders;

fn last_error() -> SourceError {
    // SAFETY: reads the calling thread's last-error value.
    SourceError::win32(unsafe { GetLastError() })
}

/// A string value under `HKLM\subkey` in the 64-bit view, left unexpanded;
/// `None` when the key or value is missing or not `REG_SZ`/`REG_EXPAND_SZ`.
fn read_registry_string(subkey: &str, value: &str) -> Result<Option<String>, SourceError> {
    let subkey = wide(subkey);
    let value = wide(value);
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND | RRF_SUBKEY_WOW6464KEY;
    let mut needed = 0u32;
    // A value that grows between the size query and the read is read again,
    // a bounded number of times.
    for _ in 0..3 {
        // SAFETY: NUL-terminated names; a null buffer queries the size only.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                value.as_ptr(),
                flags,
                null_mut(),
                null_mut(),
                &mut needed,
            )
        };
        match status {
            ERROR_SUCCESS => {}
            ERROR_FILE_NOT_FOUND | ERROR_UNSUPPORTED_TYPE => return Ok(None),
            error => return Err(SourceError::win32(error)),
        }
        if needed > MAX_REGISTRY_STRING_BYTES {
            return Err(SourceError::IO);
        }
        let mut units = vec![0u16; needed.div_ceil(2) as usize];
        let mut bytes = u32::try_from(units.len() * 2).map_err(|_| SourceError::IO)?;
        // SAFETY: the buffer holds `bytes` writable bytes.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                value.as_ptr(),
                flags,
                null_mut(),
                units.as_mut_ptr().cast::<c_void>(),
                &mut bytes,
            )
        };
        match status {
            ERROR_SUCCESS => {
                let written = (bytes / 2) as usize;
                return Ok(Some(decode_registry_string(
                    units.get(..written).ok_or(SourceError::IO)?,
                )));
            }
            ERROR_MORE_DATA => needed = bytes,
            ERROR_FILE_NOT_FOUND | ERROR_UNSUPPORTED_TYPE => return Ok(None),
            error => return Err(SourceError::win32(error)),
        }
    }
    Err(SourceError::IO)
}

impl HostSource for WindowsAdmissionReaders {
    fn platform(&self) -> Result<PlatformEvidence, SourceError> {
        let installation = read_registry_string(CURRENT_VERSION_KEY, "InstallationType")?;
        let mut version = OSVERSIONINFOEXW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOEXW>() as u32,
            ..Default::default()
        };
        // SAFETY: an extended structure whose size field names it, as
        // RtlGetVersion accepts.
        let status = unsafe { RtlGetVersion((&raw mut version).cast::<OSVERSIONINFOW>()) };
        if status != 0 {
            return Err(SourceError {
                code: status | 0x1000_0000,
            });
        }
        // The native machine, not GetNativeSystemInfo: that reports AMD64 to
        // an emulated x64 process on Arm64, where managed reports Arm64.
        let (mut process_machine, mut native_machine) = (0, 0);
        // SAFETY: the current-process pseudo handle and two valid outputs.
        if unsafe {
            IsWow64Process2(
                GetCurrentProcess(),
                &mut process_machine,
                &mut native_machine,
            )
        } == 0
        {
            return Err(last_error());
        }
        Ok(PlatformEvidence {
            is_windows: true,
            is_workstation: installation.as_deref() == Some("Client"),
            version: (
                version.dwMajorVersion,
                version.dwMinorVersion,
                version.dwBuildNumber,
                (u32::from(version.wServicePackMajor) << 16) | u32::from(version.wServicePackMinor),
            ),
            architecture: architecture(native_machine).ok_or(SourceError::IO)?,
        })
    }

    fn registry(&self, key: HostKey, value: &str) -> Result<Option<String>, SourceError> {
        read_registry_string(key.path(), value)
    }
}

impl SmbiosSource for WindowsAdmissionReaders {
    fn raw_table(&self) -> Result<Vec<u8>, SmbiosUnavailable> {
        read_firmware_table(|buffer| {
            let pointer = if buffer.is_empty() {
                null_mut()
            } else {
                buffer.as_mut_ptr()
            };
            let length = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
            // SAFETY: the buffer holds `length` writable bytes, or is null
            // with length zero for the size query.
            let result = unsafe { GetSystemFirmwareTable(RAW_SMBIOS_PROVIDER, 0, pointer, length) };
            // SAFETY: reads the calling thread's last-error value.
            (result, unsafe { GetLastError() })
        })
    }
}

impl SessionSource for WindowsAdmissionReaders {
    fn session(&self) -> Result<SessionMetadata, SourceError> {
        let mut power = SYSTEM_POWER_STATUS::default();
        // SAFETY: valid output structure.
        if unsafe { GetSystemPowerStatus(&mut power) } == 0 {
            // Managed raises IOException with the raw Win32 error as HResult.
            // SAFETY: reads the calling thread's last-error value.
            return Err(SourceError {
                code: unsafe { GetLastError() } as i32,
            });
        }
        let mut process_session = 0u32;
        // SAFETY: the current process id and a valid output.
        if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut process_session) } == 0 {
            return Err(SourceError { code: E_FAIL });
        }
        let mut flags = USEROBJECTFLAGS::default();
        let mut needed = 0u32;
        // SAFETY: the process window station is not owned and is not closed;
        // the output is one USEROBJECTFLAGS of the stated size.
        let station_flags = unsafe {
            let station = GetProcessWindowStation();
            (!station.is_null()
                && GetUserObjectInformationW(
                    station,
                    UOI_FLAGS,
                    (&raw mut flags).cast::<c_void>(),
                    size_of::<USEROBJECTFLAGS>() as u32,
                    &mut needed,
                ) != 0)
                .then_some(flags.dwFlags)
        };
        Ok(SessionMetadata {
            interactive: user_interactive(station_flags),
            process_session: process_session as i32,
            // SAFETY: no arguments.
            console_session: unsafe { WTSGetActiveConsoleSessionId() },
            ac_line_status: power.ACLineStatus,
        })
    }
}

struct ScHandle(SC_HANDLE);

impl ScHandle {
    fn open(handle: SC_HANDLE) -> Result<Self, SourceError> {
        if handle.is_null() {
            Err(last_error())
        } else {
            Ok(Self(handle))
        }
    }
}

impl Drop for ScHandle {
    fn drop(&mut self) {
        // SAFETY: only a successfully opened, uniquely owned handle is wrapped.
        unsafe { CloseServiceHandle(self.0) };
    }
}

impl DriverSource for WindowsAdmissionReaders {
    fn windows_directory(&self) -> Result<String, SourceError> {
        let mut units = vec![0u16; 260];
        loop {
            let capacity = u32::try_from(units.len()).map_err(|_| SourceError::IO)?;
            // SAFETY: the buffer holds `capacity` writable units.
            let written = unsafe { GetSystemWindowsDirectoryW(units.as_mut_ptr(), capacity) };
            if written == 0 {
                return Err(last_error());
            }
            if written < capacity {
                return String::from_utf16(&units[..written as usize]).map_err(|_| SourceError::IO);
            }
            // `written` is the size needed, with its terminator.
            if written > MAX_DIRECTORY_UNITS {
                return Err(SourceError::IO);
            }
            units = vec![0; written as usize];
        }
    }

    fn configured_image_path(&self) -> Result<Option<String>, SourceError> {
        read_registry_string(DRIVER_SERVICE_KEY, "ImagePath")
    }

    fn service(&self) -> Result<ServiceState, SourceError> {
        let name = wide(DRIVER_NAME);
        // SAFETY: null names select the local active database; connect only.
        let manager =
            ScHandle::open(unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) })?;
        // SAFETY: open manager handle, NUL-terminated name, query-status only.
        let service = ScHandle::open(unsafe {
            OpenServiceW(manager.0, name.as_ptr(), SERVICE_QUERY_STATUS)
        })?;
        let mut status = SERVICE_STATUS::default();
        // SAFETY: open service handle and a valid output structure.
        if unsafe { QueryServiceStatus(service.0, &mut status) } == 0 {
            return Err(last_error());
        }
        Ok(ServiceState {
            service_type: status.dwServiceType,
            status: status.dwCurrentState,
        })
    }

    fn is_reparse_point(&self, path: &str) -> Result<bool, SourceError> {
        let metadata = std::fs::symlink_metadata(path).map_err(|error| io_error(&error))?;
        Ok(metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }

    fn content(&self, path: &str) -> Result<DriverContent, SourceError> {
        // Share-read, as managed's FileStream; a leaf replaced by a reparse
        // point after the attribute check is opened as itself, not followed.
        let file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|error| io_error(&error))?;
        let bytes = file.metadata().map_err(|error| io_error(&error))?.len();
        let sha256 = if bytes == INPOUT_DRIVER.bytes {
            let mut content = Vec::new();
            (&file)
                .take(INPOUT_DRIVER.bytes + 1)
                .read_to_end(&mut content)
                .map_err(|error| io_error(&error))?;
            Some(sha256_hex(&content))
        } else {
            None
        };
        Ok(DriverContent { bytes, sha256 })
    }

    fn dos_target(&self) -> Option<String> {
        let name = wide(DRIVER_NAME);
        let mut target = vec![0u16; DOS_TARGET_CAPACITY];
        // SAFETY: NUL-terminated name; the buffer holds its stated units.
        let chars = unsafe {
            QueryDosDeviceW(
                name.as_ptr(),
                target.as_mut_ptr(),
                DOS_TARGET_CAPACITY as u32,
            )
        };
        first_dos_target(&target, chars)
    }
}

impl HidSource for WindowsAdmissionReaders {
    fn present_paths(&self) -> Result<Vec<String>, SourceError> {
        hid::read_present_paths()
    }

    fn probe(&self, path: &str) -> Result<HidProbe, SourceError> {
        hid::probe(&hid::WindowsHid, path)
    }
}

impl ControllerSource for WindowsAdmissionReaders {
    fn controllers(&self) -> Result<Controllers, SourceError> {
        controllers::read()
    }
}
