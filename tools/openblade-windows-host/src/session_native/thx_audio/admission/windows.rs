//! The production admission observations: managed
//! `WindowsThxAudioAdmissionSource`, `WindowsThxAdmissionQueries` and
//! `WindowsThxDriverApiDiscovery.ReadInventory`. Every call takes a fresh
//! Windows snapshot and none opens the audio backend or loads native code.
//! This module holds the Win32 primitives, which also build in tests;
//! `host` composes them into the admission source.
#![allow(unsafe_code)]

#[cfg(not(test))]
mod base_audio;
#[cfg(not(test))]
mod host;
#[cfg(not(test))]
pub(crate) use host::Source;
#[cfg(not(test))]
pub(in crate::session_native::thx_audio) use host::exact_host_profile;

use super::{Fault, eq_ci};
use crate::driver_trust::paths;
use openblade_domain::ordinal_case::{
    ends_with_ordinal_ignoring_case, starts_with_ordinal_ignoring_case,
};
use openblade_platform_windows::process_snapshot::visit_processes;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    mem::{MaybeUninit, size_of},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Devices::{
        DeviceAndDriverInstallation::{
            CM_Get_DevNode_PropertyW, CR_NO_SUCH_VALUE, CR_SUCCESS, DIGCF_ALLCLASSES,
            DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA, SetupDiDestroyDeviceInfoList,
            SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW,
            SetupDiGetDevicePropertyW,
        },
        Properties::DEVPKEY_Device_HardwareIds,
    },
    Foundation::{
        CloseHandle, DEVPROPKEY, ERROR_ACCESS_DENIED, ERROR_NO_MORE_ITEMS, ERROR_NOT_FOUND,
        ERROR_SERVICE_DOES_NOT_EXIST, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ},
    System::{
        Services::{
            CloseServiceHandle, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW,
            QueryServiceConfigW, QueryServiceStatus, QueryServiceStatusEx, SC_HANDLE,
            SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_RUNNING, SERVICE_STATUS,
            SERVICE_STATUS_PROCESS,
        },
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
    UI::Shell::FOLDERID_LocalAppData,
};

/// `ThxNativeComponentPackage`: the reviewed user-mode client pin.
pub(crate) const COMPONENT_NAME: &str = "ThxV4Native_v1.1.1.0.dll";
const COMPONENT_LENGTH: u64 = 13_684_872;
const COMPONENT_SHA256: &str = "8E8F6923624762935D70B72F58BEC00808DB84DF740340047919B53331130A0A";
const MAXIMUM_DEVICE_ID: usize = 200;
const MAXIMUM_PROPERTY: usize = 65_536;
const MAXIMUM_SERVICE_CONFIGURATION: u32 = 8192;
const STRING_LIST: u32 = 0x2012;
const STRING: u32 = 0x12;

fn invalid() -> Fault {
    Fault::Other("InvalidDataException")
}

fn last_win32() -> Fault {
    // SAFETY: reads this thread's last-error value.
    Fault::Win32(unsafe { GetLastError() })
}

/// An `io::Error` as the managed exception it stands for.
fn io_fault(error: &io::Error) -> Fault {
    match error.raw_os_error() {
        Some(code) => Fault::Win32(code as u32),
        None if error.kind() == io::ErrorKind::InvalidData => invalid(),
        None => Fault::Cryptographic(error.to_string()),
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Managed `ReadTerminatedString`: exactly one terminator, at the end.
fn terminated(buffer: &[u16]) -> Result<String, Fault> {
    match buffer.split_last() {
        Some((0, text)) if !text.is_empty() && !text.contains(&0) => {
            String::from_utf16(text).map_err(|_| invalid())
        }
        _ => Err(invalid()),
    }
}

/// Managed `ParseHardwareIds`.
pub(in crate::session_native::thx_audio) fn hardware_ids(
    value: &[u8],
    kind: u32,
) -> Result<Vec<String>, Fault> {
    if kind != STRING_LIST
        || value.len() < 4
        || value.len() > MAXIMUM_PROPERTY
        || !value.len().is_multiple_of(2)
    {
        return Err(invalid());
    }
    let units: Vec<u16> = value
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let text = String::from_utf16(&units).map_err(|_| invalid())?;
    let Some(list) = text.strip_suffix("\0\0") else {
        return Err(invalid());
    };
    if list.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = list.split('\0').map(str::to_owned).collect();
    if ids.iter().any(String::is_empty) {
        return Err(invalid());
    }
    Ok(ids)
}

fn is_reparse_point(path: &str) -> io::Result<bool> {
    Ok(std::fs::symlink_metadata(path)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

struct DeviceSet(HDEVINFO);

impl DeviceSet {
    /// Every present device of every class.
    fn present() -> Result<Self, Fault> {
        // SAFETY: no class, enumerator or window is passed.
        let set = unsafe {
            SetupDiGetClassDevsW(null(), null(), null_mut(), DIGCF_PRESENT | DIGCF_ALLCLASSES)
        };
        if set == INVALID_HANDLE_VALUE as HDEVINFO {
            return Err(last_win32());
        }
        Ok(Self(set))
    }

    /// The device at `index`, or `None` after the last one.
    fn device(&self, index: u32) -> Result<Option<SP_DEVINFO_DATA>, Fault> {
        let mut device = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: the set is open and the record's size is set.
        if unsafe { SetupDiEnumDeviceInfo(self.0, index, &mut device) } == 0 {
            // SAFETY: reads this thread's last-error value.
            return match unsafe { GetLastError() } {
                ERROR_NO_MORE_ITEMS => Ok(None),
                error => Err(Fault::Win32(error)),
            };
        }
        Ok(Some(device))
    }

    fn instance_id(&self, device: &SP_DEVINFO_DATA) -> Result<String, Fault> {
        let mut buffer = [0u16; MAXIMUM_DEVICE_ID];
        let mut required = 0;
        // SAFETY: the buffer has the advertised capacity.
        if unsafe {
            SetupDiGetDeviceInstanceIdW(
                self.0,
                device,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut required,
            )
        } == 0
        {
            return Err(last_win32());
        }
        terminated(buffer.get(..required as usize).ok_or_else(invalid)?)
    }

    /// The device's hardware IDs; a devnode need not have any.
    fn hardware_ids(&self, device: &SP_DEVINFO_DATA) -> Result<Option<Vec<String>>, Fault> {
        let mut buffer = vec![0u8; MAXIMUM_PROPERTY];
        let (mut kind, mut required) = (0, 0);
        // SAFETY: the buffer has the advertised capacity.
        if unsafe {
            SetupDiGetDevicePropertyW(
                self.0,
                device,
                &DEVPKEY_Device_HardwareIds,
                &mut kind,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut required,
                0,
            )
        } == 0
        {
            // SAFETY: reads this thread's last-error value.
            return match unsafe { GetLastError() } {
                ERROR_NOT_FOUND => Ok(None),
                error => Err(Fault::Win32(error)),
            };
        }
        hardware_ids(buffer.get(..required as usize).ok_or_else(invalid)?, kind).map(Some)
    }
}

impl Drop for DeviceSet {
    fn drop(&mut self) {
        // SAFETY: the set was returned by SetupDiGetClassDevsW.
        unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// Managed `ReadProperty`: an absent value is empty with type 0.
fn devnode_property(node: u32, key: &DEVPROPKEY) -> Result<(u32, Vec<u8>), Fault> {
    let mut buffer = vec![0u8; MAXIMUM_PROPERTY];
    let mut length = buffer.len() as u32;
    let mut kind = 0;
    // SAFETY: the buffer has the advertised capacity.
    let status = unsafe {
        CM_Get_DevNode_PropertyW(node, key, &mut kind, buffer.as_mut_ptr(), &mut length, 0)
    };
    if status == CR_NO_SUCH_VALUE {
        return Ok((0, Vec::new()));
    }
    if status != CR_SUCCESS || length as usize > buffer.len() {
        return Err(invalid());
    }
    buffer.truncate(length as usize);
    Ok((kind, buffer))
}

/// Managed `ReadString`.
fn devnode_string(node: u32, key: &DEVPROPKEY) -> Result<String, Fault> {
    let (kind, value) = devnode_property(node, key)?;
    if kind == 0 {
        return Ok(String::new());
    }
    if kind != STRING || value.len() < 2 || !value.len().is_multiple_of(2) {
        return Err(invalid());
    }
    let units: Vec<u16> = value
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    terminated(&units)
}

/// Managed `WindowsThxDriverApiDiscovery.ParseHardwareIds`.
fn devnode_hardware_ids(node: u32) -> Result<Vec<String>, Fault> {
    let (kind, value) = devnode_property(node, &DEVPKEY_Device_HardwareIds)?;
    if kind == 0 || (kind == STRING_LIST && value == [0, 0]) {
        return Ok(Vec::new());
    }
    hardware_ids(&value, kind)
}

/// Managed `IsRelevant`.
fn relevant(instance_id: &str, ids: &[String]) -> bool {
    starts_with_ordinal_ignoring_case(instance_id, r"SWC\VEN_THX&")
        || ids.iter().any(|id| {
            [r"SWC\VEN_THX&", r"HDAUDIO\", r"INTELAUDIO\", r"SOUNDWIRE\"]
                .iter()
                .any(|prefix| starts_with_ordinal_ignoring_case(id, prefix))
        })
}

pub(in crate::session_native::thx_audio) struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns an SCM database or service handle.
        unsafe { CloseServiceHandle(self.0) };
    }
}

impl Service {
    pub(in crate::session_native::thx_audio) fn manager() -> Result<Self, Fault> {
        // SAFETY: the local active database with connect access only.
        let manager = unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) };
        if manager.is_null() {
            return Err(last_win32());
        }
        Ok(Self(manager))
    }

    /// The service, or `None` only for SCM's definitive absence result.
    pub(in crate::session_native::thx_audio) fn open(
        &self,
        name: &str,
        access: u32,
    ) -> Result<Option<Self>, Fault> {
        // SAFETY: the name is terminated.
        let service = unsafe { OpenServiceW(self.0, wide(name).as_ptr(), access) };
        if !service.is_null() {
            return Ok(Some(Self(service)));
        }
        // SAFETY: reads this thread's last-error value.
        match unsafe { GetLastError() } {
            ERROR_SERVICE_DOES_NOT_EXIST => Ok(None),
            error => Err(Fault::Win32(error)),
        }
    }

    fn running(&self) -> Result<bool, Fault> {
        let mut status = MaybeUninit::<SERVICE_STATUS>::uninit();
        // SAFETY: status is writable for one SERVICE_STATUS.
        if unsafe { QueryServiceStatus(self.0, status.as_mut_ptr()) } == 0 {
            return Err(last_win32());
        }
        // SAFETY: the successful query initialized it.
        Ok(unsafe { status.assume_init() }.dwCurrentState == SERVICE_RUNNING)
    }

    pub(in crate::session_native::thx_audio) fn process(
        &self,
    ) -> Result<SERVICE_STATUS_PROCESS, Fault> {
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut needed = 0;
        // SAFETY: the buffer is one SERVICE_STATUS_PROCESS.
        if unsafe {
            QueryServiceStatusEx(
                self.0,
                SC_STATUS_PROCESS_INFO,
                (&raw mut status).cast(),
                size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut needed,
            )
        } == 0
        {
            return Err(last_win32());
        }
        Ok(status)
    }

    /// The configured image path, bounded at QueryServiceConfig's 8 KiB.
    fn image_path(&self) -> Result<String, Fault> {
        #[repr(align(8))]
        struct Buffer([u8; MAXIMUM_SERVICE_CONFIGURATION as usize]);
        let mut buffer = Box::new(Buffer([0; MAXIMUM_SERVICE_CONFIGURATION as usize]));
        let mut needed = 0;
        // SAFETY: the aligned buffer is writable for its whole length.
        if unsafe {
            QueryServiceConfigW(
                self.0,
                buffer.0.as_mut_ptr().cast(),
                MAXIMUM_SERVICE_CONFIGURATION,
                &mut needed,
            )
        } == 0
        {
            return Err(last_win32());
        }
        // SAFETY: the successful query initialized the aligned structure.
        let config = unsafe { &*buffer.0.as_ptr().cast::<QUERY_SERVICE_CONFIGW>() };
        let start = buffer.0.as_ptr() as usize;
        let offset = (config.lpBinaryPathName as usize).wrapping_sub(start);
        if offset < size_of::<QUERY_SERVICE_CONFIGW>()
            || offset >= buffer.0.len()
            || !offset.is_multiple_of(2)
        {
            return Err(invalid());
        }
        let units: Vec<u16> = buffer.0[offset..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let end = units
            .iter()
            .position(|unit| *unit == 0)
            .ok_or_else(invalid)?;
        if end == 0 {
            return Err(invalid());
        }
        String::from_utf16(&units[..end]).map_err(|_| invalid())
    }
}

/// Managed `NormalizeServiceBinary`.
fn normalize_service_binary(command_line: &str) -> String {
    let value = command_line.trim();
    let path = if let Some(rest) = value.strip_prefix('"') {
        match rest.find('"') {
            Some(end) if end > 0 => &rest[..end],
            _ => return String::new(),
        }
    } else {
        value.split(' ').next().unwrap_or_default()
    };
    super::driver_api::full_or_self(path)
}

/// The image of a process by ID, or `None` when access is denied.
fn process_image(process_id: u32) -> Result<Option<String>, Fault> {
    // SAFETY: a query-only open of a process ID.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        // SAFETY: reads this thread's last-error value.
        return match unsafe { GetLastError() } {
            ERROR_ACCESS_DENIED => Ok(None),
            error => Err(Fault::Win32(error)),
        };
    }
    let _owned = OwnedHandle(process);
    let mut buffer = vec![0u16; 32_768];
    let mut length = buffer.len() as u32;
    // SAFETY: the buffer has the advertised capacity.
    if unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length) } == 0
        || length == 0
        || length as usize >= buffer.len()
    {
        return Err(last_win32());
    }
    String::from_utf16(&buffer[..length as usize])
        .map(Some)
        .map_err(|_| invalid())
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the handle.
        unsafe { CloseHandle(self.0) };
    }
}

/// Managed `IsRunningFromBinary`: an own-process service whose running PID
/// stays stable around the observation and, where its image is readable,
/// runs from the configured binary.
fn running_from(service: &Service, binary: &str) -> Result<bool, Fault> {
    let own_process = |status: &SERVICE_STATUS_PROCESS| {
        status.dwCurrentState == SERVICE_RUNNING && status.dwServiceType & 0x30 == 0x10
    };
    let before = service.process()?;
    if !own_process(&before) || before.dwProcessId == 0 {
        return Ok(false);
    }
    let image = process_image(before.dwProcessId)?;
    let after = service.process()?;
    let stable = own_process(&after) && after.dwProcessId == before.dwProcessId;
    Ok(match image {
        // Protected audio services may deny their interactive client a
        // query; SCM then supplies the configured binary and a stable PID.
        None => stable,
        Some(image) => stable && runs_from(&image, binary),
    })
}

/// Whether a service process's `image` is its configured `binary`, each as
/// `Path.GetFullPath` gives it, compared as `OrdinalIgnoreCase`.
pub(crate) fn runs_from(image: &str, binary: &str) -> bool {
    eq_ci(
        &super::driver_api::full_or_self(image),
        &super::driver_api::full_or_self(binary),
    )
}

/// Managed `IsCompetingControllerRunning`'s process names.
const COMPETING_PROCESSES: [&str; 8] = [
    "RazerAppEngine",
    "Razer Synapse Service",
    "RazerSynapseService",
    "THXSpatialAudioControl",
    "thxspatialaudiosrv",
    "thxsahelper",
    "thxsahelper-discovery",
    "THXSpatialAudioClient",
];

/// Whether a process named `name` is a competing controller, as managed
/// `Process.GetProcessesByName` matches it: `OrdinalIgnoreCase`.
fn is_competing(name: &str) -> bool {
    COMPETING_PROCESSES
        .iter()
        .any(|competing| eq_ci(name, competing))
}

/// A Toolhelp image name as managed `Process.ProcessName` gives it: up to
/// the first NUL, without a final `.exe`.
fn process_name(image: &[u16]) -> String {
    let end = image
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(image.len());
    let name = String::from_utf16_lossy(&image[..end]);
    match ends_with_ordinal_ignoring_case(&name, ".exe") {
        true => name[..name.len() - 4].to_owned(),
        false => name,
    }
}

/// Every running process's name, from one complete shared Toolhelp walk.
/// An incomplete walk is managed's process enumeration failure.
fn process_names() -> Result<Vec<String>, Fault> {
    let mut names = Vec::new();
    if visit_processes(|entry| {
        names.push(process_name(&entry.szExeFile));
        true
    }) {
        Ok(names)
    } else {
        Err(Fault::Other("InvalidOperationException"))
    }
}

/// `ThxNativeComponentPackage`'s two candidate paths, OpenBlade's first.
fn component_paths() -> Result<[PathBuf; 2], Fault> {
    let local = crate::service_install_identity::known_folder(&FOLDERID_LocalAppData)
        .map_err(|error| io_fault(&error))?;
    Ok([
        local
            .join(r"OpenBlade\Components\THX\1.1.1.0")
            .join(COMPONENT_NAME),
        local
            .join(r"Razer\RazerAppEngine\User Data\Apps\Common\thxv4common")
            .join(COMPONENT_NAME),
    ])
}

/// Managed `ThxNativeComponentPackage.EnsureNoReparsePoints`: the path and
/// every directory above it, the drive root included. A component that does
/// not exist is no link; opening the file then reports it missing.
fn ensure_component_unlinked(path: &str) -> io::Result<()> {
    paths::ensure_protected_components(path, |component| match is_reparse_point(component) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        other => other,
    })
    .map_err(|_| io::Error::other("THX component paths cannot contain links or reparse points."))
}

/// Managed `OpenVerifiedRead`: no reparse point before or after the open,
/// read sharing only, and the exact pinned length and SHA-256. The caller
/// keeps the returned file open through loading so it cannot be replaced.
pub(crate) fn open_verified_component(path: &Path) -> io::Result<File> {
    let text = path
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "non-Unicode component path"))?;
    ensure_component_unlinked(text)?;
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    ensure_component_unlinked(text)?;
    if file.metadata()?.len() != COMPONENT_LENGTH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "component length",
        ));
    }
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    let digest: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    if digest != COMPONENT_SHA256 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "component hash"));
    }
    Ok(file)
}

/// Managed `GetNativeDllPath`: the first verified candidate, else the
/// installed path when it exists, else the Synapse path.
pub(crate) fn component_path() -> Result<PathBuf, Fault> {
    let [installed, synapse] = component_paths()?;
    Ok(if open_verified_component(&installed).is_ok() {
        installed
    } else if open_verified_component(&synapse).is_ok() {
        synapse
    } else if installed.is_file() {
        installed
    } else {
        synapse
    })
}

/// The Toolhelp parent of a process (managed `ReadCurrentParentId`): the
/// first matching entry decides, and a walk that ends without one is `None`.
pub(crate) fn parent_of(process_id: u32) -> Option<u32> {
    let mut parent = None;
    visit_processes(|entry| {
        if entry.th32ProcessID != process_id {
            return true;
        }
        parent = Some(entry.th32ParentProcessID).filter(|id| (1..=i32::MAX as u32).contains(id));
        false
    });
    parent
}

/// The full image path of a process, when it can be queried.
pub(crate) fn image_of(process_id: u32) -> Option<String> {
    process_image(process_id).ok().flatten()
}

#[cfg(test)]
mod tests;
