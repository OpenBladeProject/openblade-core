//! The composition over Windows: managed `WindowsThxAudioAdmissionSource`
//! with its registry, SCM, driver-store and catalog reads. Those go through
//! `driver_trust::windows`, which builds only outside tests; every
//! primitive this composes is in the parent and builds in tests too.
use super::super::driver_api::{MAXIMUM_DEVICES, Node, PackageFiles};
use super::super::{Admission, AdmissionSource, Fault, Host, HostNames, NativeComponent, Profile};
use super::*;
use crate::driver_trust::{
    MICROSOFT_HARDWARE_COMPATIBILITY_PUBLISHER,
    package::{Machine as _, Registry},
    paths,
    windows::{Machine, verify_catalog_members},
};
use windows_sys::Win32::{
    Devices::{
        DeviceAndDriverInstallation::CM_Get_DevNode_Status,
        Properties::{DEVPKEY_Device_DriverInfPath, DEVPKEY_Device_Parent},
    },
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, ERROR_UNSUPPORTED_TYPE},
    System::{
        Registry::{
            HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY,
            RegGetValueW,
        },
        Services::{GetServiceKeyNameW, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS},
    },
};

const BIOS_KEY: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
const SYSTEM_INFORMATION_KEY: &str = r"SYSTEM\CurrentControlSet\Control\SystemInformation";
/// The legacy APO class's in-process server (managed `GetLegacyApoPath`).
const LEGACY_APO_KEY: &str =
    r"SOFTWARE\Classes\CLSID\{68650828-CA0F-4196-9096-5F50931AF10A}\InProcServer32";
/// UTF-16 units read for the legacy APO path at most, after expansion.
const MAXIMUM_LEGACY_APO_PATH: usize = 32_768;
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

/// Managed `WindowsThxAudioAdmissionSource`.
pub(crate) struct Source;

impl AdmissionSource for Source {
    fn check(&self) -> Admission {
        super::super::check(&Windows)
    }
}

/// Managed `GetExactHostProfile`: the profile whose exact product name both
/// registry sources carry, if any.
pub(in crate::session_native::thx_audio) fn exact_host_profile()
-> Result<Option<&'static Profile>, Fault> {
    let names = Windows.host_names()?;
    Ok(super::super::PROFILES
        .iter()
        .find(|profile| super::super::matches_host(profile, &names)))
}

struct Windows;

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
                usb = super::super::matches_usb(profile, &set.instance_id(&device)?);
            }
            if !codec && let Some(ids) = set.hardware_ids(&device)? {
                codec = super::super::matches_codec(profile, ids.iter().map(String::as_str));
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

    fn legacy_apo_path(&self) -> Result<String, Fault> {
        // THXRTAPO.inf OUT_FX_MODE_HOST_CLSID, from HKLM only: a per-user
        // COM registration cannot supply the admitted audio effect.
        let key = wide(LEGACY_APO_KEY);
        let mut buffer = vec![0u16; 1024];
        loop {
            let mut bytes = (buffer.len() * 2) as u32;
            // SAFETY: the key is terminated, the default value is named by a
            // null pointer, and the buffer holds `bytes` bytes. Without
            // RRF_NOEXPAND an expandable string is expanded, as managed
            // `GetValue` does.
            let status = unsafe {
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    key.as_ptr(),
                    null(),
                    RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_SUBKEY_WOW6464KEY,
                    null_mut(),
                    buffer.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            match status {
                ERROR_SUCCESS => {
                    let end = buffer
                        .iter()
                        .position(|unit| *unit == 0)
                        .unwrap_or(buffer.len());
                    return Ok(String::from_utf16_lossy(&buffer[..end]));
                }
                // Managed `GetValue(null) as string`: an absent key or value,
                // or a value that is not a string, reads as empty.
                ERROR_FILE_NOT_FOUND | ERROR_UNSUPPORTED_TYPE => return Ok(String::new()),
                ERROR_MORE_DATA if buffer.len() < MAXIMUM_LEGACY_APO_PATH => {
                    buffer.resize(MAXIMUM_LEGACY_APO_PATH, 0);
                }
                error => return Err(Fault::Win32(error)),
            }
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
