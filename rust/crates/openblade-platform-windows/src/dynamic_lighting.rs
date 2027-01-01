//! What the signed-in user's session can say about Windows Dynamic Lighting:
//! the LampArray HID interfaces Windows has present, and the user's saved
//! switch "Use Dynamic Lighting on my devices".
//!
//! Both reads are queries. The arrays are enumerated from the HID interface
//! properties Windows publishes, so no device is opened and no report is sent,
//! and the switch is one registry value of the current user.
//!
//! Managed's Agent asks WinRT for the same arrays. The device selector of
//! `Windows.Devices.Lights.LampArray` is enabled interfaces of the HID
//! interface class with usage page 0x59 and usage 0x01, which is what this
//! module and managed `WindowsLampArrayInterfaceSource` read through SetupAPI.
#![allow(unsafe_code)]
use std::{
    io,
    mem::size_of,
    ptr::{null, null_mut},
};

use openblade_domain::dynamic_lighting::{Endpoint, UserSetting};
use windows_sys::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
                SPINT_ACTIVE, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
                SetupDiGetClassDevsW, SetupDiGetDeviceInterfacePropertyW,
            },
            HumanInterfaceDevice::{
                DEVPKEY_DeviceInterface_HID_ProductId, DEVPKEY_DeviceInterface_HID_UsageId,
                DEVPKEY_DeviceInterface_HID_UsagePage, DEVPKEY_DeviceInterface_HID_VendorId,
                GUID_DEVINTERFACE_HID,
            },
            Properties::{DEVPROP_TYPE_UINT16, DEVPROPTYPE},
        },
        Foundation::{
            DEVPROPKEY, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
            ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, INVALID_HANDLE_VALUE,
        },
        System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RRF_NOEXPAND, RRF_RT_ANY, RegGetValueW},
    },
    w,
};

/// The HID Lighting And Illumination page and its LampArray usage.
const LIGHTING_PAGE: u16 = 0x59;
const LAMP_ARRAY_USAGE: u16 = 0x01;
/// More present HID interfaces than any laptop has: past it the enumeration
/// is not believed.
const MAXIMUM_INTERFACES: u32 = 4096;

/// The interface properties one enumeration reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Property {
    UsagePage,
    UsageId,
    VendorId,
    ProductId,
}

/// One property as Windows returned it.
#[derive(Clone, Copy, Debug)]
struct Raw {
    kind: DEVPROPTYPE,
    size: u32,
    value: u16,
}

impl Raw {
    /// The value, when Windows returned exactly one unsigned 16-bit value.
    fn uint16(self) -> Option<u16> {
        (self.kind == DEVPROP_TYPE_UINT16 && self.size == size_of::<u16>() as u32)
            .then_some(self.value)
    }
}

/// The present HID interfaces, one at a time.
trait Interfaces {
    /// Select interface `index`: whether it is active, or `None` after the
    /// last one.
    fn select(&mut self, index: u32) -> io::Result<Option<bool>>;
    /// Read one property of the selected interface.
    fn read(&mut self, property: Property) -> io::Result<Raw>;
}

/// The present LampArray interfaces of every vendor. Any failure that could
/// hide an array fails the whole read, so a missing array is never inferred
/// from an incomplete one.
pub fn lamp_arrays() -> io::Result<Vec<Endpoint>> {
    let mut devices = Devices::open()?;
    observe(&mut devices)
}

/// Managed `WindowsLampArrayInterfaceSource.Observe`: an interface that is not
/// active is skipped, the two usage properties must read, and the identity of
/// an array may be missing, which the caller judges.
fn observe(interfaces: &mut impl Interfaces) -> io::Result<Vec<Endpoint>> {
    let mut endpoints = Vec::new();
    for index in 0..MAXIMUM_INTERFACES {
        match interfaces.select(index)? {
            None => return Ok(endpoints),
            Some(false) => continue,
            Some(true) => (),
        }
        let mut usage = |property| {
            interfaces
                .read(property)?
                .uint16()
                .ok_or_else(|| invalid("a HID usage property is not a 16-bit value"))
        };
        if (usage(Property::UsagePage)?, usage(Property::UsageId)?)
            != (LIGHTING_PAGE, LAMP_ARRAY_USAGE)
        {
            continue;
        }
        let mut identity = |property| interfaces.read(property).ok().and_then(Raw::uint16);
        endpoints.push(Endpoint {
            vendor_id: identity(Property::VendorId),
            product_id: identity(Property::ProductId),
        });
    }
    Err(invalid("the HID interface enumeration did not end"))
}

/// The user's Dynamic Lighting switch, managed
/// `WindowsDynamicLightingUserSettingSource`. A missing key or value is the
/// Windows default; a value of another type is an error, never a guess.
pub fn user_setting() -> io::Result<UserSetting> {
    let mut kind = 0;
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: NUL-terminated literals, and an output buffer of `size` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Lighting"),
            w!("AmbientLightingEnabled"),
            RRF_RT_ANY | RRF_NOEXPAND,
            &mut kind,
            (&raw mut value).cast(),
            &mut size,
        )
    };
    decode_setting(status, kind, size, value)
}

fn decode_setting(status: u32, kind: u32, size: u32, value: u32) -> io::Result<UserSetting> {
    match status {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(UserSetting::NotConfigured),
        ERROR_SUCCESS if kind == REG_DWORD && size == size_of::<u32>() as u32 => {
            Ok(UserSetting::from_saved(value))
        }
        // A longer value than a DWORD is another type.
        ERROR_SUCCESS | ERROR_MORE_DATA => Err(invalid(
            "the Dynamic Lighting setting has an unexpected type",
        )),
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// One SetupAPI set of the present HID interfaces.
struct Devices {
    set: HDEVINFO,
    selected: SP_DEVICE_INTERFACE_DATA,
}

impl Devices {
    fn open() -> io::Result<Self> {
        // SAFETY: a static class GUID and two optional null inputs.
        let set = unsafe {
            SetupDiGetClassDevsW(
                &GUID_DEVINTERFACE_HID,
                null(),
                null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        };
        if set == INVALID_HANDLE_VALUE as HDEVINFO {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            set,
            selected: SP_DEVICE_INTERFACE_DATA::default(),
        })
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        // SAFETY: the set is owned and released once.
        unsafe { SetupDiDestroyDeviceInfoList(self.set) };
    }
}

impl Interfaces for Devices {
    fn select(&mut self, index: u32) -> io::Result<Option<bool>> {
        self.selected = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: the set is live and the output names its own size.
        if unsafe {
            SetupDiEnumDeviceInterfaces(
                self.set,
                null(),
                &GUID_DEVINTERFACE_HID,
                index,
                &mut self.selected,
            )
        } != 0
        {
            return Ok(Some(self.selected.Flags & SPINT_ACTIVE != 0));
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NO_MORE_ITEMS as i32) {
            Ok(None)
        } else {
            Err(error)
        }
    }

    fn read(&mut self, property: Property) -> io::Result<Raw> {
        let key: DEVPROPKEY = match property {
            Property::UsagePage => DEVPKEY_DeviceInterface_HID_UsagePage,
            Property::UsageId => DEVPKEY_DeviceInterface_HID_UsageId,
            Property::VendorId => DEVPKEY_DeviceInterface_HID_VendorId,
            Property::ProductId => DEVPKEY_DeviceInterface_HID_ProductId,
        };
        let mut raw = Raw {
            kind: 0,
            size: 0,
            value: 0,
        };
        // SAFETY: the selected interface belongs to the live set, and every
        // output is exactly as large as the size passed with it.
        if unsafe {
            SetupDiGetDeviceInterfacePropertyW(
                self.set,
                &self.selected,
                &key,
                &mut raw.kind,
                (&raw mut raw.value).cast(),
                size_of::<u16>() as u32,
                &mut raw.size,
                0,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(raw)
    }
}

#[cfg(test)]
mod tests;
