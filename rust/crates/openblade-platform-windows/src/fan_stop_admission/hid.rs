//! The Hid stage's Windows reads: managed
//! `So6120WindowsSupervisedMetadata.ReadPresentHidPaths` and, for each
//! target path, `WindowsHidNative.TryOpen` with `MetadataOnlyHid` and
//! `ReadIdentity` (`OpenBlade.Protocol/WindowsHidNative.cs`).
//!
//! A candidate is opened with no access rights, share read/write, existing
//! only and no flags, so the open cannot read or write a report; its
//! identity comes from `HidD_GetAttributes` and the preparsed data's
//! `HidP_GetCaps`. The preparsed data is freed and the handle closed on
//! every path. Only a HID interface path is ever opened. The probe's sequence and failure mapping are generic over
//! [`HidDevice`], which tests script; [`WindowsHid`] is the Win32 edge.
#![allow(unsafe_code)]

use super::{COR_E_INVALIDOPERATION, E_FAIL, wide};
use openblade_domain::fan_stop::admission::{
    SourceError,
    hid::{HidIdentity, HidProbe, list_size_admitted, parse_present_hid_paths},
};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Devices::{
        DeviceAndDriverInstallation::{
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
            CM_Get_Device_Interface_ListW, CONFIGRET, CR_SUCCESS,
        },
        HumanInterfaceDevice::{
            GUID_DEVINTERFACE_HID, HIDD_ATTRIBUTES, HIDP_CAPS, HidD_FreePreparsedData,
            HidD_GetAttributes, HidD_GetPreparsedData, HidP_GetCaps, PHIDP_PREPARSED_DATA,
        },
    },
    Foundation::{ERROR_INVALID_NAME, GetLastError, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
};

/// The prefix of every HID collection interface path, in any case (managed
/// and the domain's `is_target_hid_path` select candidates by it).
const HID_INTERFACE_PREFIX: &[u8] = br"\\?\hid#";

/// Whether `path` is a HID interface path: the prefix, then more.
fn is_hid_interface_path(path: &str) -> bool {
    path.len() > HID_INTERFACE_PREFIX.len()
        && path.as_bytes()[..HID_INTERFACE_PREFIX.len()].eq_ignore_ascii_case(HID_INTERFACE_PREFIX)
}

/// The usage page, usage and feature report length of one collection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Caps {
    pub usage_page: u16,
    pub usage: u16,
    pub feature_report_byte_length: u16,
}

/// The vendor, product and version `HidD_GetAttributes` reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Attributes {
    pub vendor_id: u16,
    pub product_id: u16,
    pub version_number: u16,
}

/// The calls one metadata-only identity probe makes. Dropping a handle
/// closes it; dropping preparsed data frees it.
pub(super) trait HidDevice {
    type Handle;
    type Preparsed;
    /// The zero-access open; the error is the Win32 last error.
    fn open(&self, path: &str) -> Result<Self::Handle, u32>;
    fn attributes(&self, handle: &Self::Handle) -> Result<Attributes, u32>;
    fn preparsed(&self, handle: &Self::Handle) -> Result<Self::Preparsed, u32>;
    /// `HidP_GetCaps`; the error is its negative `NTSTATUS`.
    fn caps(&self, data: &Self::Preparsed) -> Result<Caps, i32>;
}

/// Managed `TryOpen(path, MetadataOnlyHid)` then `ReadIdentity`. A failed
/// open is the candidate's, with its Win32 error. A failed attribute or
/// preparsed-data read raises managed's `Win32Exception` (`E_FAIL`) and a
/// failed `HidP_GetCaps` its `InvalidOperationException`; either fails
/// the stage. The preparsed data is freed before the handle closes, as
/// managed's `finally` runs inside its `using`.
///
/// Only a HID interface path is opened. Any other path, such as another
/// device's, is refused as the candidate's failure with
/// `ERROR_INVALID_NAME`, so this reader cannot open it.
pub(super) fn probe<D: HidDevice>(device: &D, path: &str) -> Result<HidProbe, SourceError> {
    if !is_hid_interface_path(path) {
        return Ok(HidProbe::OpenFailed(ERROR_INVALID_NAME as i32));
    }
    let handle = match device.open(path) {
        Ok(handle) => handle,
        Err(error) => return Ok(HidProbe::OpenFailed(error as i32)),
    };
    let win32_exception = |_| SourceError { code: E_FAIL };
    let attributes = device.attributes(&handle).map_err(win32_exception)?;
    let data = device.preparsed(&handle).map_err(win32_exception)?;
    let caps = device.caps(&data).map_err(|_| SourceError {
        code: COR_E_INVALIDOPERATION,
    })?;
    drop(data);
    drop(handle);
    Ok(HidProbe::Identity(HidIdentity {
        vendor_id: attributes.vendor_id,
        product_id: attributes.product_id,
        usage_page: caps.usage_page,
        usage: caps.usage,
        feature_report_byte_length: caps.feature_report_byte_length,
        version_number: attributes.version_number,
    }))
}

/// Managed `ReadPresentHidPaths` over `size` (the size query's result and
/// length in UTF-16 units) and `list` (the list query into its buffer). A
/// failed query raises `IOException` with the `CONFIGRET` as its HResult;
/// a size outside the bound, or a list that is not a well-formed
/// `MULTI_SZ`, raises it with `COR_E_IO`. A list that changed size between
/// the two queries is not read again: managed invalidates the snapshot.
pub(super) fn present_paths(
    size: impl FnOnce() -> (CONFIGRET, u32),
    list: impl FnOnce(&mut [u16]) -> CONFIGRET,
) -> Result<Vec<String>, SourceError> {
    let configret = |result: CONFIGRET| SourceError {
        code: result as i32,
    };
    let (result, length) = size();
    if result != CR_SUCCESS {
        return Err(configret(result));
    }
    let length = usize::try_from(length).map_err(|_| SourceError::IO)?;
    if !list_size_admitted(length) {
        return Err(SourceError::IO);
    }
    let mut buffer = vec![0u16; length];
    let result = list(&mut buffer);
    if result != CR_SUCCESS {
        return Err(configret(result));
    }
    parse_present_hid_paths(&buffer).ok_or(SourceError::IO)
}

/// The present HID interfaces, as `CM_Get_Device_Interface_List*W` with
/// `CM_GET_DEVICE_INTERFACE_LIST_PRESENT` reports them.
pub(super) fn read_present_paths() -> Result<Vec<String>, SourceError> {
    present_paths(
        || {
            let mut length = 0u32;
            // SAFETY: a valid output, the HID interface class and no device.
            let result = unsafe {
                CM_Get_Device_Interface_List_SizeW(
                    &mut length,
                    &GUID_DEVINTERFACE_HID,
                    null(),
                    CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
                )
            };
            (result, length)
        },
        |buffer| {
            let length = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
            // SAFETY: the buffer holds `length` writable units.
            unsafe {
                CM_Get_Device_Interface_ListW(
                    &GUID_DEVINTERFACE_HID,
                    null(),
                    buffer.as_mut_ptr(),
                    length,
                    CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
                )
            }
        },
    )
}

/// Preparsed data that `HidD_GetPreparsedData` returned; freed on drop.
pub(super) struct Preparsed(PHIDP_PREPARSED_DATA);

impl Drop for Preparsed {
    fn drop(&mut self) {
        // SAFETY: only data HidD_GetPreparsedData returned is wrapped, once.
        unsafe { HidD_FreePreparsedData(self.0) };
    }
}

/// The Win32 HID calls.
pub(super) struct WindowsHid;

impl HidDevice for WindowsHid {
    type Handle = OwnedHandle;
    type Preparsed = Preparsed;

    fn open(&self, path: &str) -> Result<OwnedHandle, u32> {
        let path = wide(path);
        // SAFETY: a NUL-terminated path; managed's MetadataOnlyHid: no
        // access, share read/write, no security attributes (not
        // inheritable), existing only, no flags and no template.
        let raw = unsafe {
            CreateFileW(
                path.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            // SAFETY: reads the calling thread's last-error value.
            return Err(unsafe { GetLastError() });
        }
        // SAFETY: a successful CreateFileW returned a uniquely owned handle.
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    fn attributes(&self, handle: &OwnedHandle) -> Result<Attributes, u32> {
        let mut attributes = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            VendorID: 0,
            ProductID: 0,
            VersionNumber: 0,
        };
        // SAFETY: a live handle and a sized output structure.
        if !unsafe { HidD_GetAttributes(handle.as_raw_handle(), &mut attributes) } {
            // SAFETY: reads the calling thread's last-error value.
            return Err(unsafe { GetLastError() });
        }
        Ok(Attributes {
            vendor_id: attributes.VendorID,
            product_id: attributes.ProductID,
            version_number: attributes.VersionNumber,
        })
    }

    fn preparsed(&self, handle: &OwnedHandle) -> Result<Preparsed, u32> {
        let mut data: PHIDP_PREPARSED_DATA = 0;
        // SAFETY: a live handle and a valid output.
        if !unsafe { HidD_GetPreparsedData(handle.as_raw_handle(), &mut data) } {
            // SAFETY: reads the calling thread's last-error value.
            return Err(unsafe { GetLastError() });
        }
        Ok(Preparsed(data))
    }

    fn caps(&self, data: &Preparsed) -> Result<Caps, i32> {
        let mut caps = HIDP_CAPS::default();
        // SAFETY: preparsed data that is still held and a valid output.
        let status = unsafe { HidP_GetCaps(data.0, &mut caps) };
        if status < 0 {
            return Err(status);
        }
        Ok(Caps {
            usage_page: caps.UsagePage,
            usage: caps.Usage,
            feature_report_byte_length: caps.FeatureReportByteLength,
        })
    }
}

#[cfg(test)]
mod tests;
