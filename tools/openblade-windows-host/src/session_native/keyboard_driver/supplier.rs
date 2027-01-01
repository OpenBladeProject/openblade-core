//! The production snapshot supplier (managed
//! `WindowsRazerSnapTapDriverDiscovery.Capture`): read-only registry,
//! process, SetupAPI and configuration-manager reads, and each package's
//! trust through `driver_trust::package`. It opens no device and sends no
//! request; no role calls it yet.
//!
//! As managed, the devices are read only when an exact profile matched, and
//! a package is bound only to the single matching control or keyboard
//! instance; any other count leaves the package unbound, which admission
//! then refuses. Package trust follows API-based driver compatibility: the
//! installed binding, catalog trust and the signer from successful
//! trust-provider state, never a file hash or build allowlist.
#![allow(unsafe_code)]

use std::{
    ptr::{null, null_mut},
    time::Instant,
};

use openblade_domain::ordinal_case::starts_with_ordinal_ignoring_case;
use openblade_platform_windows::snap_tap::profile::{self, Profile};
use windows_sys::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_Get_Device_ID_Size, CM_Get_Device_IDW, CM_Get_Parent, CR_SUCCESS,
                DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
                SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA, SPDRP_SERVICE,
                SPDRP_UPPERFILTERS, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
                SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
                SetupDiGetDeviceInterfaceDetailW, SetupDiGetDevicePropertyW,
                SetupDiGetDeviceRegistryPropertyW,
            },
            Properties::{DEVPKEY_Device_ContainerId, DEVPROP_TYPE_GUID},
        },
        Foundation::{
            ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATA, ERROR_NO_MORE_ITEMS, GetLastError,
            INVALID_HANDLE_VALUE,
        },
    },
    core::GUID,
};

use super::admission::{Container, Control, Evidence, Keyboard, Snapshot, Supplier, Undiscovered};
use crate::{
    driver_trust::{
        package::{self, Package},
        windows::Machine,
    },
    session_native::snap_tap::system,
};

/// Managed `ControlInterfaceGuid`.
const CONTROL_INTERFACE: GUID = GUID::from_u128(0xE3BE005D_D130_4910_88FF_09AE02F680E9);
/// The keyboard setup class: the reviewed model INFs install MI_01/COL01
/// there, and the generic HID class does not enumerate it.
const KEYBOARD_CLASS: GUID = GUID::from_u128(0x4D36E96B_E325_11CE_BFC1_08002BE10318);
const BIOS: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
const SYSTEM_INFORMATION: &str = r"SYSTEM\CurrentControlSet\Control\SystemInformation";
const CONTROL_SERVICE: &str = "RzCommon";
const CONTROL_HARDWARE_ID: &str = r"RAZER\DeviceContol";
const ANCESTOR_DEPTH: usize = 16;

/// The Windows capture.
pub(crate) struct WindowsSupplier;

impl Supplier for WindowsSupplier {
    fn capture(&mut self) -> Result<Snapshot, Undiscovered> {
        capture().map_err(|_| Undiscovered)
    }
}

/// A failed read; the capture reports only that discovery failed.
#[derive(Clone, Copy, Debug)]
struct Win32(u32);

fn last_error() -> Win32 {
    // SAFETY: reads this thread's last-error value.
    Win32(unsafe { GetLastError() })
}

fn text(value: String) -> Option<String> {
    // Managed reads an absent value as null; this reader returns it empty,
    // which no profile matches either.
    (!value.is_empty()).then_some(value)
}

fn capture() -> Result<Snapshot, Win32> {
    let (competing_controller, controllers_complete) = system::controllers();
    let bios_manufacturer = text(system::machine_string(BIOS, "SystemManufacturer"));
    let bios_product = text(system::machine_string(BIOS, "SystemProductName"));
    let system_manufacturer = text(system::machine_string(
        SYSTEM_INFORMATION,
        "SystemManufacturer",
    ));
    let system_product = text(system::machine_string(
        SYSTEM_INFORMATION,
        "SystemProductName",
    ));
    let found = profile::find(
        bios_manufacturer.as_deref(),
        bios_product.as_deref(),
        system_manufacturer.as_deref(),
        system_product.as_deref(),
    );
    let (controls, keyboards, common, device) = match found {
        None => (
            Vec::new(),
            Vec::new(),
            Evidence::default(),
            Evidence::default(),
        ),
        Some(profile) => {
            let controls = controls()?;
            let keyboards = keyboards(profile)?;
            let (common, device) = packages(profile, &controls, &keyboards);
            (controls, keyboards, common, device)
        }
    };
    Ok(Snapshot {
        bios_manufacturer,
        bios_product,
        system_manufacturer,
        system_product,
        common,
        device,
        controls,
        keyboards,
        competing_controller,
        controllers_complete,
        active_console: system::active_console(),
    })
}

/// Each package bound to its single matching instance, as managed.
fn packages(
    profile: &Profile,
    controls: &[Control],
    keyboards: &[Keyboard],
) -> (Evidence, Evidence) {
    let prefix = profile.control_instance_prefix();
    let matching: Vec<&Control> = controls
        .iter()
        .filter(|control| {
            starts_with_ordinal_ignoring_case(&control.instance, &prefix)
                && control.service == CONTROL_SERVICE
        })
        .collect();
    let control = match matching[..] {
        [control] => Some(control.instance.as_str()),
        _ => None,
    };
    let keyboard = match keyboards {
        [keyboard] => Some(keyboard.instance.as_str()),
        _ => None,
    };
    let now = Instant::now();
    let cache = package::trust_cache();
    let common = package::capture(
        &Machine,
        cache,
        now,
        control,
        CONTROL_SERVICE,
        CONTROL_HARDWARE_ID,
    );
    let device = package::capture(
        &Machine,
        cache,
        now,
        keyboard,
        &profile.device_service(),
        &profile.keyboard_hardware_id(),
    );
    (evidence(common), evidence(device))
}

fn evidence(package: Package) -> Evidence {
    match package {
        Package::Trusted { identity } => Evidence {
            installed: true,
            trusted: true,
            identity: Some(identity),
        },
        Package::Rejected { installed, .. } => Evidence {
            installed,
            trusted: false,
            identity: None,
        },
    }
}

/// One SetupAPI device set, destroyed on drop.
struct DeviceSet(HDEVINFO);

impl DeviceSet {
    fn present(class: &GUID, interfaces: bool) -> Result<Self, Win32> {
        let flags = if interfaces {
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE
        } else {
            DIGCF_PRESENT
        };
        // SAFETY: the class outlives the call; no enumerator or window.
        let set = unsafe { SetupDiGetClassDevsW(class, null(), null_mut(), flags) };
        if set == INVALID_HANDLE_VALUE as HDEVINFO {
            return Err(last_error());
        }
        Ok(Self(set))
    }

    /// The registry property's strings; with `allow_missing`, an absent
    /// value is none, as managed's upper-filter read.
    fn strings(
        &self,
        device: &SP_DEVINFO_DATA,
        property: u32,
        allow_missing: bool,
    ) -> Result<Vec<String>, Win32> {
        let mut required = 0;
        // SAFETY: a null buffer asks for the size.
        unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                self.0,
                device,
                property,
                null_mut(),
                null_mut(),
                0,
                &mut required,
            )
        };
        let error = last_error();
        if allow_missing && required == 0 && error.0 == ERROR_INVALID_DATA {
            return Ok(Vec::new());
        }
        if required == 0 || error.0 != ERROR_INSUFFICIENT_BUFFER {
            return Err(error);
        }
        let mut buffer = vec![0u8; required as usize];
        // SAFETY: the buffer has the advertised capacity.
        if unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                self.0,
                device,
                property,
                null_mut(),
                buffer.as_mut_ptr(),
                required,
                null_mut(),
            )
        } == 0
        {
            return Err(last_error());
        }
        Ok(utf16(&buffer)
            .split(|unit| *unit == 0)
            .filter(|part| !part.is_empty())
            .map(String::from_utf16_lossy)
            .collect())
    }

    fn container(&self, device: &SP_DEVINFO_DATA) -> Result<Container, Win32> {
        let mut buffer = [0u8; 16];
        let (mut kind, mut required) = (0, 0);
        // SAFETY: the buffer has the advertised capacity.
        let read = unsafe {
            SetupDiGetDevicePropertyW(
                self.0,
                device,
                &DEVPKEY_Device_ContainerId,
                &mut kind,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut required,
                0,
            )
        };
        if read == 0 || kind != DEVPROP_TYPE_GUID || required != 16 {
            return Err(last_error());
        }
        Ok(Container(guid_value(&buffer)))
    }

    fn interface_path(
        &self,
        interface: &SP_DEVICE_INTERFACE_DATA,
        device: &mut SP_DEVINFO_DATA,
    ) -> Result<String, Win32> {
        let mut required = 0;
        // SAFETY: a null buffer asks for the size.
        unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                self.0,
                interface,
                null_mut(),
                0,
                &mut required,
                null_mut(),
            )
        };
        if required as usize <= size_of::<u32>() {
            return Err(last_error());
        }
        // u32-aligned storage for the variable-length detail record.
        let mut storage = vec![0u32; (required as usize).div_ceil(4)];
        let detail = storage
            .as_mut_ptr()
            .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        // SAFETY: the storage holds `required` bytes and is aligned for the
        // record's u32 size field.
        unsafe { (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 };
        // SAFETY: the record has the advertised capacity.
        if unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                self.0,
                interface,
                detail,
                required,
                null_mut(),
                device,
            )
        } == 0
        {
            return Err(last_error());
        }
        // The path follows the size field, NUL-terminated within the record.
        let bytes: Vec<u8> = storage.iter().flat_map(|word| word.to_le_bytes()).collect();
        let units = utf16(&bytes[size_of::<u32>()..]);
        let end = units
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(units.len());
        Ok(String::from_utf16_lossy(&units[..end]))
    }
}

impl Drop for DeviceSet {
    fn drop(&mut self) {
        // SAFETY: the set was returned by SetupDiGetClassDevsW.
        unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// Little-endian UTF-16 units; an odd final byte is dropped.
fn utf16(bytes: &[u8]) -> Vec<u16> {
    let (pairs, _) = bytes.as_chunks::<2>();
    pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect()
}

/// `new Guid(bytes)`: the first three fields little-endian.
fn guid_value(bytes: &[u8; 16]) -> u128 {
    let data1 = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let data2 = u16::from_le_bytes([bytes[4], bytes[5]]);
    let data3 = u16::from_le_bytes([bytes[6], bytes[7]]);
    let mut value = u128::from(data1) << 96 | u128::from(data2) << 80 | u128::from(data3) << 64;
    for (index, byte) in bytes[8..].iter().enumerate() {
        value |= u128::from(*byte) << (56 - 8 * index);
    }
    value
}

fn new_device() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    }
}

/// Managed `ReadControls`: every present RzCommon control interface.
fn controls() -> Result<Vec<Control>, Win32> {
    let set = DeviceSet::present(&CONTROL_INTERFACE, true)?;
    let mut result = Vec::new();
    for index in 0.. {
        let mut interface = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: the set is open and the record's size is set.
        if unsafe {
            SetupDiEnumDeviceInterfaces(set.0, null(), &CONTROL_INTERFACE, index, &mut interface)
        } == 0
        {
            let error = last_error();
            if error.0 == ERROR_NO_MORE_ITEMS {
                break;
            }
            return Err(error);
        }
        let mut device = new_device();
        let path = set.interface_path(&interface, &mut device)?;
        let mut services = set.strings(&device, SPDRP_SERVICE, false)?;
        // Managed `.Single()`.
        let service = match (services.pop(), services.is_empty()) {
            (Some(service), true) => service,
            _ => return Err(Win32(ERROR_INVALID_DATA)),
        };
        result.push(Control {
            path,
            instance: device_id(device.DevInst)?,
            service,
            container: set.container(&device)?,
            ancestors: ancestors(device.DevInst)?,
        });
    }
    Ok(result)
}

/// Managed `ReadKeyboards`: the model's present keyboard collections.
fn keyboards(profile: &Profile) -> Result<Vec<Keyboard>, Win32> {
    let set = DeviceSet::present(&KEYBOARD_CLASS, false)?;
    let prefix = profile.keyboard_instance_prefix();
    let mut result = Vec::new();
    for index in 0.. {
        let mut device = new_device();
        // SAFETY: the set is open and the record's size is set.
        if unsafe { SetupDiEnumDeviceInfo(set.0, index, &mut device) } == 0 {
            let error = last_error();
            if error.0 == ERROR_NO_MORE_ITEMS {
                break;
            }
            return Err(error);
        }
        let instance = device_id(device.DevInst)?;
        if !starts_with_ordinal_ignoring_case(&instance, &prefix) {
            continue;
        }
        result.push(Keyboard {
            instance,
            upper_filters: set.strings(&device, SPDRP_UPPERFILTERS, true)?,
            container: set.container(&device)?,
            ancestors: ancestors(device.DevInst)?,
        });
    }
    Ok(result)
}

/// Managed `GetAncestors`: the device and up to 15 parents.
fn ancestors(instance: u32) -> Result<Vec<String>, Win32> {
    let mut result = Vec::new();
    let mut current = instance;
    for _ in 0..ANCESTOR_DEPTH {
        result.push(device_id(current)?);
        let mut parent = 0;
        // SAFETY: a writable parent slot.
        if unsafe { CM_Get_Parent(&mut parent, current, 0) } != CR_SUCCESS {
            break;
        }
        current = parent;
    }
    Ok(result)
}

fn device_id(instance: u32) -> Result<String, Win32> {
    let mut size = 0;
    // SAFETY: a writable size slot.
    let status = unsafe { CM_Get_Device_ID_Size(&mut size, instance, 0) };
    if status != CR_SUCCESS {
        return Err(Win32(status));
    }
    let mut buffer = vec![0u16; size as usize + 1];
    // SAFETY: the buffer has the advertised capacity.
    let status =
        unsafe { CM_Get_Device_IDW(instance, buffer.as_mut_ptr(), buffer.len() as u32, 0) };
    if status != CR_SUCCESS {
        return Err(Win32(status));
    }
    let end = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    Ok(String::from_utf16_lossy(&buffer[..end]))
}
