//! The Win32 edge of the HID descriptor capture: managed
//! `WindowsHidNative.EnumerateDevicePaths`, `TryOpen` with the zero-access
//! `DescriptorOpenParameters` and `ReadDescriptor`.
//!
//! Interface enumeration is the discovery scan's
//! (`discovery::windows::hid_interfaces`), which reads each interface's path
//! and devnode hardware IDs without opening it. Each collection that the
//! collector selects is opened with no access rights, so Windows skips its
//! share-access check and the open cannot contend with the Service's control
//! handle, the keyboard class driver or the Session Agent's raw input. The
//! calls on the handle are `HidD_GetAttributes`, `HidD_GetPreparsedData` and
//! the `HidP_Get*` readers of the preparsed data: none reads or writes a
//! report.
//!
//! The Fan Stop admission and firmware-version readers open the same way but
//! are private to their lanes and read only the top-level caps, so this
//! module owns the input button and value caps reads.
#![allow(unsafe_code)]

use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Devices::HumanInterfaceDevice::{
        HIDD_ATTRIBUTES, HIDP_BUTTON_CAPS, HIDP_CAPS, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS,
        HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetPreparsedData, HidP_GetButtonCaps,
        HidP_GetCaps, HidP_GetValueCaps, HidP_Input, PHIDP_PREPARSED_DATA,
    },
    Foundation::{GetLastError, INVALID_HANDLE_VALUE, NTSTATUS},
    Storage::FileSystem::CreateFileW,
};

use super::{
    Cause, Enumeration, MAXIMUM_CAPS_PER_KIND, Native, OpenParameters, Read, ReadFailure, Report,
    ReportCap, collect, hex,
};
use crate::{
    diagnostic_export::{Cancel, Failure},
    discovery::windows::hid_interfaces,
};

/// The Service's descriptor source: the present HID interfaces of the
/// recognized model, read through zero-access handles.
pub(crate) struct WindowsHidDescriptors;

impl super::HidDescriptors for WindowsHidDescriptors {
    fn capture(&self, vendor_id: u16, product_id: u16, cancel: &Cancel) -> Result<Report, Failure> {
        collect(&WindowsNative, vendor_id, product_id, cancel)
    }
}

struct WindowsNative;

impl Native for WindowsNative {
    type Handle = OwnedHandle;

    fn paths(&self, cancel: &Cancel) -> Result<Vec<String>, Enumeration> {
        hid_interfaces(cancel.flag())
            .map(|interfaces| interfaces.into_iter().map(|(path, _)| path).collect())
            .map_err(|error| match cancel.check() {
                Err(failure) => Enumeration::Canceled(failure),
                Ok(()) => Enumeration::Failed(cause(&error)),
            })
    }

    fn open(&self, path: &str, parameters: OpenParameters) -> Result<OwnedHandle, i32> {
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: The path is NUL-terminated. No security attributes (so not
        // inheritable) and no template; the rest is the caller's request.
        let raw = unsafe {
            CreateFileW(
                path.as_ptr(),
                parameters.desired_access,
                parameters.share_mode,
                null(),
                parameters.creation_disposition,
                parameters.flags,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            // SAFETY: Reads the calling thread's last-error value.
            return Err(unsafe { GetLastError() } as i32);
        }
        // SAFETY: A successful CreateFileW returned a uniquely owned handle.
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    fn read(&self, handle: &OwnedHandle) -> Result<Read, ReadFailure> {
        let raw = handle.as_raw_handle();
        let mut attributes = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // SAFETY: The handle is open for the call and the output is sized.
        if !unsafe { HidD_GetAttributes(raw, &mut attributes) } {
            return Err(last_error());
        }
        let mut data: PHIDP_PREPARSED_DATA = 0;
        // SAFETY: The handle is open and the output is writable.
        if !unsafe { HidD_GetPreparsedData(raw, &mut data) } {
            return Err(last_error());
        }
        let data = Preparsed(data);
        let mut caps = HIDP_CAPS::default();
        // SAFETY: `data` owns the preparsed data through the call.
        let status = unsafe { HidP_GetCaps(data.0, &mut caps) };
        if status != HIDP_STATUS_SUCCESS {
            return Err(ReadFailure::Parse(status));
        }
        let (buttons, button_count) = input_caps(caps.NumberInputButtonCaps, |buffer, length| {
            // SAFETY: `buffer` holds `length` entries and `data` is live.
            unsafe { HidP_GetButtonCaps(HidP_Input, buffer, length, data.0) }
        })?;
        let (values, value_count) = input_caps(caps.NumberInputValueCaps, |buffer, length| {
            // SAFETY: `buffer` holds `length` entries and `data` is live.
            unsafe { HidP_GetValueCaps(HidP_Input, buffer, length, data.0) }
        })?;
        Ok(Read {
            vendor_id: attributes.VendorID,
            product_id: attributes.ProductID,
            usage_page: caps.UsagePage,
            usage: caps.Usage,
            input_report_byte_length: caps.InputReportByteLength,
            output_report_byte_length: caps.OutputReportByteLength,
            feature_report_byte_length: caps.FeatureReportByteLength,
            input_button_cap_count: button_count,
            input_button_caps: buttons
                .iter()
                .take(MAXIMUM_CAPS_PER_KIND)
                .map(button_cap)
                .collect(),
            input_value_cap_count: value_count,
            input_value_caps: values
                .iter()
                .take(MAXIMUM_CAPS_PER_KIND)
                .map(value_cap)
                .collect(),
        })
    }
}

/// Preparsed data that `HidD_GetPreparsedData` returned; freed on drop.
struct Preparsed(PHIDP_PREPARSED_DATA);

impl Drop for Preparsed {
    fn drop(&mut self) {
        // SAFETY: Only data HidD_GetPreparsedData returned is wrapped, once.
        unsafe { HidD_FreePreparsedData(self.0) };
    }
}

fn last_error() -> ReadFailure {
    // SAFETY: Reads the calling thread's last-error value.
    ReadFailure::Win32(unsafe { GetLastError() } as i32)
}

/// Managed `ReadInputCaps`: the `expected` entries of one caps kind, as many
/// as Windows returns, and that count. Nothing is read for zero.
fn input_caps<T: Default + Clone>(
    expected: u16,
    read: impl FnOnce(*mut T, &mut u16) -> NTSTATUS,
) -> Result<(Vec<T>, u16), ReadFailure> {
    if expected == 0 {
        return Ok((Vec::new(), 0));
    }
    let mut entries = vec![T::default(); usize::from(expected)];
    let mut length = expected;
    let status = read(entries.as_mut_ptr(), &mut length);
    if status != HIDP_STATUS_SUCCESS {
        return Err(ReadFailure::Parse(status));
    }
    let count = length.min(expected);
    entries.truncate(usize::from(count));
    Ok((entries, count))
}

/// Managed `HidDescriptorCapsParser.ParseButtonCaps` of one entry.
fn button_cap(caps: &HIDP_BUTTON_CAPS) -> ReportCap {
    // SAFETY: The union's members are plain integers over the same bytes, so
    // both reads are valid; `IsRange` says which meaning Windows gave them.
    let (first, second) = unsafe { (caps.Anonymous.Range.UsageMin, caps.Anonymous.Range.UsageMax) };
    let (usage, usage_minimum, usage_maximum) = usage_fields(caps.IsRange, first, second);
    ReportCap {
        report_id: caps.ReportID,
        usage_page: hex(caps.UsagePage),
        usage,
        usage_minimum,
        usage_maximum,
        bit_field: hex(caps.BitField),
        link_collection: caps.LinkCollection,
        is_alias: caps.IsAlias,
        is_absolute: caps.IsAbsolute,
        report_count: caps.ReportCount,
        bit_size: None,
        logical_minimum: None,
        logical_maximum: None,
        has_null: None,
    }
}

/// Managed `HidDescriptorCapsParser.ParseValueCaps` of one entry.
fn value_cap(caps: &HIDP_VALUE_CAPS) -> ReportCap {
    // SAFETY: As in `button_cap`.
    let (first, second) = unsafe { (caps.Anonymous.Range.UsageMin, caps.Anonymous.Range.UsageMax) };
    let (usage, usage_minimum, usage_maximum) = usage_fields(caps.IsRange, first, second);
    ReportCap {
        report_id: caps.ReportID,
        usage_page: hex(caps.UsagePage),
        usage,
        usage_minimum,
        usage_maximum,
        bit_field: hex(caps.BitField),
        link_collection: caps.LinkCollection,
        is_alias: caps.IsAlias,
        is_absolute: caps.IsAbsolute,
        report_count: caps.ReportCount,
        bit_size: Some(caps.BitSize),
        logical_minimum: Some(caps.LogicalMin),
        logical_maximum: Some(caps.LogicalMax),
        has_null: Some(caps.HasNull),
    }
}

/// The usage, minimum and maximum members of an entry: a range reports its
/// bounds and a single usage only itself.
fn usage_fields(
    is_range: bool,
    first: u16,
    second: u16,
) -> (Option<String>, Option<String>, Option<String>) {
    if is_range {
        (None, Some(hex(first)), Some(hex(second)))
    } else {
        (Some(hex(first)), None, None)
    }
}

/// Managed `CollectionFailed`'s exception type and Win32 code: a Win32 error
/// is a `Win32Exception`, and any other failure an `IOException`. The
/// `hid_interfaces` scan reports incomplete enumeration without an OS code
/// today, so the first arm is defensive: it keeps the report faithful if the
/// shared scan starts to surface one.
fn cause(error: &io::Error) -> Cause {
    match error.raw_os_error() {
        Some(code) => Cause {
            failure_type: "Win32Exception",
            win32_error: Some(code),
        },
        None => Cause {
            failure_type: "IOException",
            win32_error: None,
        },
    }
}

#[cfg(test)]
mod tests;
