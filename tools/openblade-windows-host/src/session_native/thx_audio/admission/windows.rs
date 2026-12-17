//! The production admission observations: managed
//! `WindowsThxAudioAdmissionSource`, `WindowsThxAdmissionQueries` and
//! `WindowsThxDriverApiDiscovery.ReadInventory`. Every call takes a fresh
//! Windows snapshot and none opens the audio backend or loads native code.
#![allow(unsafe_code)]

use super::driver_api::{MAXIMUM_DEVICES, Node, PackageFiles};
use super::{Admission, AdmissionSource, Fault, Host, HostNames, NativeComponent, Profile};
use crate::driver_trust::{
    MICROSOFT_HARDWARE_COMPATIBILITY_PUBLISHER,
    package::{Machine as _, Registry},
    paths::{self, eq_ci, starts_with_ci},
    windows::{Machine, verify_catalog_members},
};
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
            CM_Get_DevNode_PropertyW, CM_Get_DevNode_Status, CR_NO_SUCH_VALUE, CR_SUCCESS,
            DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA,
            SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
            SetupDiGetDeviceInstanceIdW, SetupDiGetDevicePropertyW,
        },
        Properties::{
            DEVPKEY_Device_DriverInfPath, DEVPKEY_Device_HardwareIds, DEVPKEY_Device_Parent,
        },
    },
    Foundation::{
        CloseHandle, DEVPROPKEY, ERROR_ACCESS_DENIED, ERROR_NO_MORE_ITEMS, ERROR_NOT_FOUND,
        ERROR_SERVICE_DOES_NOT_EXIST, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Services::{
            CloseServiceHandle, GetServiceKeyNameW, OpenSCManagerW, OpenServiceW,
            QUERY_SERVICE_CONFIGW, QueryServiceConfigW, QueryServiceStatus, QueryServiceStatusEx,
            SC_HANDLE, SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_QUERY_CONFIG,
            SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STATUS_PROCESS,
        },
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
    UI::Shell::FOLDERID_LocalAppData,
};

/// `ThxNativeComponentPackage`: the reviewed user-mode client pin.
pub(crate) const COMPONENT_NAME: &str = "ThxV4Native_v1.1.1.0.dll";
const COMPONENT_LENGTH: u64 = 13_684_872;
const COMPONENT_SHA256: &str = "8E8F6923624762935D70B72F58BEC00808DB84DF740340047919B53331130A0A";
const BIOS_KEY: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
const SYSTEM_INFORMATION_KEY: &str = r"SYSTEM\CurrentControlSet\Control\SystemInformation";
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
const MAXIMUM_DEVICE_ID: usize = 200;
const MAXIMUM_PROPERTY: usize = 65_536;
const MAXIMUM_SERVICE_CONFIGURATION: u32 = 8192;
const STRING_LIST: u32 = 0x2012;
const STRING: u32 = 0x12;

/// Managed `WindowsThxAudioAdmissionSource`.
pub(crate) struct Source;

impl AdmissionSource for Source {
    fn check(&self) -> Admission {
        super::check(&Windows)
    }
}

struct Windows;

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
fn hardware_ids(value: &[u8], kind: u32) -> Result<Vec<String>, Fault> {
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
    starts_with_ci(instance_id, r"SWC\VEN_THX&")
        || ids.iter().any(|id| {
            [r"SWC\VEN_THX&", r"HDAUDIO\", r"INTELAUDIO\", r"SOUNDWIRE\"]
                .iter()
                .any(|prefix| starts_with_ci(id, prefix))
        })
}

/// Managed `WindowsThxBaseAudioAdmission.ResolveStoreInf`.
fn resolve_store_inf(published: &str) -> Result<String, Fault> {
    if paths::file_name(published) != published || !paths::ends_with_ci(published, ".inf") {
        return Err(invalid());
    }
    let machine = Machine;
    let windows = machine.windows().map_err(|error| io_fault(&error))?;
    let path = machine
        .store_location(&paths::combine(&paths::combine(&windows, "INF"), published))
        .map_err(|error| io_fault(&error))?;
    let store = format!(
        r"{}\System32\DriverStore\FileRepository\",
        windows.trim_end_matches('\\')
    );
    let full = paths::full_path(&path).ok_or_else(invalid)?;
    if !starts_with_ci(&full, &store) {
        return Err(invalid());
    }
    paths::ensure_no_reparse_points(&path, is_reparse_point).map_err(|error| io_fault(&error))?;
    Ok(path)
}

struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns an SCM database or service handle.
        unsafe { CloseServiceHandle(self.0) };
    }
}

impl Service {
    fn manager() -> Result<Self, Fault> {
        // SAFETY: the local active database with connect access only.
        let manager = unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) };
        if manager.is_null() {
            return Err(last_win32());
        }
        Ok(Self(manager))
    }

    /// The service, or `None` only for SCM's definitive absence result.
    fn open(&self, name: &str, access: u32) -> Result<Option<Self>, Fault> {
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

    fn process(&self) -> Result<SERVICE_STATUS_PROCESS, Fault> {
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
        Some(image) => {
            stable
                && eq_ci(
                    &super::driver_api::full_or_self(&image),
                    &super::driver_api::full_or_self(binary),
                )
        }
    })
}

/// Toolhelp's process names, each without a final `.exe`.
fn process_names() -> Result<Vec<String>, Fault> {
    // SAFETY: a process snapshot of the whole system.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(last_win32());
    }
    let _owned = OwnedHandle(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut names = Vec::new();
    // SAFETY: the snapshot is open and the entry's size is set.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while more {
        let end = entry
            .szExeFile
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
        names.push(match paths::ends_with_ci(&name, ".exe") {
            true => name[..name.len() - 4].to_owned(),
            false => name,
        });
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    // SAFETY: reads this thread's last-error value.
    match unsafe { GetLastError() } {
        ERROR_NO_MORE_ITEMS => Ok(names),
        error => Err(Fault::Win32(error)),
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

/// Managed `OpenVerifiedRead`: no reparse point before or after the open,
/// read sharing only, and the exact pinned length and SHA-256. The caller
/// keeps the returned file open through loading so it cannot be replaced.
pub(crate) fn open_verified_component(path: &Path) -> io::Result<File> {
    let text = path
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "non-Unicode component path"))?;
    paths::ensure_no_reparse_points(text, is_reparse_point)?;
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    paths::ensure_no_reparse_points(text, is_reparse_point)?;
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

impl Host for Windows {
    fn interactive_user(&self) -> Result<bool, Fault> {
        let token = crate::session_native::token::process_token_evidence()
            .map_err(|error| io_fault(&error))?;
        Ok(token.sid != "S-1-5-18" && token.process_session > 0)
    }

    fn host_names(&self) -> Result<HostNames, Fault> {
        let read = |key: &str, name: &str| -> Result<Option<String>, Fault> {
            match Machine
                .registry(key, name)
                .map_err(|error| io_fault(&error))?
            {
                Registry::Text(value) => Ok(Some(value)),
                _ => Ok(None),
            }
        };
        Ok(HostNames {
            bios_manufacturer: read(BIOS_KEY, "SystemManufacturer")?,
            bios_product: read(BIOS_KEY, "SystemProductName")?,
            system_manufacturer: read(SYSTEM_INFORMATION_KEY, "SystemManufacturer")?,
            system_product: read(SYSTEM_INFORMATION_KEY, "SystemProductName")?,
        })
    }

    fn device_identities(&self, profile: &Profile) -> Result<bool, Fault> {
        let set = DeviceSet::present()?;
        let (mut usb, mut codec) = (false, false);
        for index in 0..MAXIMUM_DEVICES as u32 {
            let Some(device) = set.device(index)? else {
                return Ok(false);
            };
            if !usb {
                usb = super::matches_usb(profile, &set.instance_id(&device)?);
            }
            if !codec && let Some(ids) = set.hardware_ids(&device)? {
                codec = super::matches_codec(profile, ids.iter().map(String::as_str));
            }
            if usb && codec {
                return Ok(true);
            }
        }
        Err(invalid())
    }

    fn competing_controller(&self) -> Result<bool, Fault> {
        let names = process_names()?;
        if COMPETING_PROCESSES
            .iter()
            .any(|competing| names.iter().any(|name| eq_ci(name, competing)))
        {
            return Ok(true);
        }
        // Managed `HasCompetingService`, with its display-name alias.
        let manager = Service::manager()?;
        if let Some(service) = manager.open("RazerSynapseService", SERVICE_QUERY_STATUS)?
            && service.running()?
        {
            return Ok(true);
        }
        let mut name = vec![0u16; 2048];
        let mut length = name.len() as u32;
        // SAFETY: the display name is terminated and the buffer is writable.
        if unsafe {
            GetServiceKeyNameW(
                manager.0,
                wide("Razer Synapse Service").as_ptr(),
                name.as_mut_ptr(),
                &mut length,
            )
        } == 0
        {
            // SAFETY: reads this thread's last-error value.
            return match unsafe { GetLastError() } {
                ERROR_SERVICE_DOES_NOT_EXIST => Ok(false),
                error => Err(Fault::Win32(error)),
            };
        }
        let key = terminated(name.get(..length as usize + 1).ok_or_else(invalid)?)?;
        Ok(manager
            .open(&key, SERVICE_QUERY_STATUS)?
            .map(|service| service.running())
            .transpose()?
            .unwrap_or(false))
    }

    fn native_component(&self) -> NativeComponent {
        match component_path().map(|path| open_verified_component(&path)) {
            Ok(Ok(_)) => NativeComponent::Verified,
            Ok(Err(error)) if error.kind() == io::ErrorKind::NotFound => NativeComponent::Missing,
            _ => NativeComponent::Incompatible,
        }
    }

    fn running_service_binary(&self, service: &str) -> Result<Option<String>, Fault> {
        let manager = Service::manager()?;
        let Some(service) = manager.open(service, SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS)?
        else {
            return Ok(None);
        };
        let binary = normalize_service_binary(&service.image_path()?);
        Ok((!binary.is_empty() && running_from(&service, &binary)?).then_some(binary))
    }

    fn driver_inventory(&self) -> Result<Vec<Node>, Fault> {
        let set = DeviceSet::present()?;
        let mut nodes = Vec::new();
        for index in 0..MAXIMUM_DEVICES as u32 {
            let Some(device) = set.device(index)? else {
                return Ok(nodes);
            };
            let id = set.instance_id(&device)?;
            let ids = devnode_hardware_ids(device.DevInst)?;
            if !relevant(&id, &ids) {
                continue;
            }
            let (mut status, mut problem) = (0, 0);
            // SAFETY: both outputs are writable.
            if unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, device.DevInst, 0) }
                != CR_SUCCESS
            {
                return Err(invalid());
            }
            let published = devnode_string(device.DevInst, &DEVPKEY_Device_DriverInfPath)?;
            nodes.push(Node {
                id,
                parent: devnode_string(device.DevInst, &DEVPKEY_Device_Parent)?,
                hardware_ids: ids,
                status,
                problem,
                store_inf: if published.is_empty() {
                    String::new()
                } else {
                    resolve_store_inf(&published)?
                },
            });
        }
        Err(invalid())
    }
}

impl PackageFiles for Windows {
    fn file_exists(&self, path: &str) -> bool {
        std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
    }

    fn catalogs(&self, root: &str) -> Result<Vec<String>, Fault> {
        paths::ensure_protected_components(root, is_reparse_point).map_err(|_| invalid())?;
        let mut catalogs = Vec::new();
        for entry in std::fs::read_dir(root).map_err(|error| io_fault(&error))? {
            let entry = entry.map_err(|error| io_fault(&error))?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if paths::ends_with_ci(name, ".cat")
                && entry
                    .file_type()
                    .map_err(|error| io_fault(&error))?
                    .is_file()
            {
                catalogs.push(paths::combine(root, name));
            }
        }
        Ok(catalogs)
    }

    fn verify_catalog_members(&self, catalog: &str, members: &[&str]) -> Result<String, Fault> {
        verify_catalog_members(
            catalog,
            members,
            &[MICROSOFT_HARDWARE_COMPATIBILITY_PUBLISHER],
        )
        .map_err(|error| io_fault(&error))
    }
}

/// The Toolhelp parent of a process (managed `ReadCurrentParentId`).
pub(crate) fn parent_of(process_id: u32) -> Option<u32> {
    // SAFETY: a process snapshot of the whole system.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return None;
    }
    let _owned = OwnedHandle(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the snapshot is open and the entry's size is set.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    let mut examined = 0;
    while more && examined < 65_536 {
        examined += 1;
        if entry.th32ProcessID == process_id {
            return (entry.th32ParentProcessID != 0).then_some(entry.th32ParentProcessID);
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    None
}

/// The full image path of a process, when it can be queried.
pub(crate) fn image_of(process_id: u32) -> Option<String> {
    process_image(process_id).ok().flatten()
}
