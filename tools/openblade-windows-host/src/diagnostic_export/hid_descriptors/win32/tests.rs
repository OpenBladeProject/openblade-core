//! The Win32 edge's pure parts: managed `HidDescriptorCapsParser` over the
//! typed `hidpi.h` entries, the bounded caps read and the failure causes.
//! Nothing here opens a device.

use windows_sys::Win32::Devices::HumanInterfaceDevice::{HIDP_BUTTON_CAPS, HIDP_VALUE_CAPS};

use super::*;

#[test]
fn the_hidpi_layouts_are_the_ones_managed_parses_by_offset() {
    // sizeof(HIDP_BUTTON_CAPS) and sizeof(HIDP_VALUE_CAPS) are 72 in hidpi.h,
    // with managed's report count at 16 (button) and 20 (value), and its
    // value-only members at 16, 18, 40 and 44.
    assert_eq!(size_of::<HIDP_BUTTON_CAPS>(), 72);
    assert_eq!(size_of::<HIDP_VALUE_CAPS>(), 72);
    for (name, offset, expected) in [
        (
            "UsagePage",
            std::mem::offset_of!(HIDP_BUTTON_CAPS, UsagePage),
            0,
        ),
        (
            "ReportID",
            std::mem::offset_of!(HIDP_BUTTON_CAPS, ReportID),
            2,
        ),
        (
            "IsAlias",
            std::mem::offset_of!(HIDP_BUTTON_CAPS, IsAlias),
            3,
        ),
        (
            "BitField",
            std::mem::offset_of!(HIDP_BUTTON_CAPS, BitField),
            4,
        ),
        (
            "LinkCollection",
            std::mem::offset_of!(HIDP_BUTTON_CAPS, LinkCollection),
            6,
        ),
        (
            "IsRange",
            std::mem::offset_of!(HIDP_BUTTON_CAPS, IsRange),
            12,
        ),
        (
            "IsAbsolute",
            std::mem::offset_of!(HIDP_BUTTON_CAPS, IsAbsolute),
            15,
        ),
        (
            "UsagePage",
            std::mem::offset_of!(HIDP_VALUE_CAPS, UsagePage),
            0,
        ),
        (
            "ReportID",
            std::mem::offset_of!(HIDP_VALUE_CAPS, ReportID),
            2,
        ),
        ("IsAlias", std::mem::offset_of!(HIDP_VALUE_CAPS, IsAlias), 3),
        (
            "BitField",
            std::mem::offset_of!(HIDP_VALUE_CAPS, BitField),
            4,
        ),
        (
            "LinkCollection",
            std::mem::offset_of!(HIDP_VALUE_CAPS, LinkCollection),
            6,
        ),
        (
            "IsRange",
            std::mem::offset_of!(HIDP_VALUE_CAPS, IsRange),
            12,
        ),
        (
            "IsAbsolute",
            std::mem::offset_of!(HIDP_VALUE_CAPS, IsAbsolute),
            15,
        ),
    ] {
        assert_eq!(offset, expected, "{name}");
    }
    assert_eq!(std::mem::offset_of!(HIDP_BUTTON_CAPS, ReportCount), 16);
    assert_eq!(std::mem::offset_of!(HIDP_BUTTON_CAPS, Anonymous), 56);
    assert_eq!(std::mem::offset_of!(HIDP_VALUE_CAPS, HasNull), 16);
    assert_eq!(std::mem::offset_of!(HIDP_VALUE_CAPS, BitSize), 18);
    assert_eq!(std::mem::offset_of!(HIDP_VALUE_CAPS, ReportCount), 20);
    assert_eq!(std::mem::offset_of!(HIDP_VALUE_CAPS, LogicalMin), 40);
    assert_eq!(std::mem::offset_of!(HIDP_VALUE_CAPS, LogicalMax), 44);
    assert_eq!(std::mem::offset_of!(HIDP_VALUE_CAPS, Anonymous), 56);
}

fn button(is_range: bool, alias: bool, first: u16, second: u16) -> HIDP_BUTTON_CAPS {
    let mut caps = HIDP_BUTTON_CAPS {
        UsagePage: if is_range { 0x07 } else { 0x0C },
        ReportID: if is_range { 0 } else { 2 },
        IsAlias: alias,
        BitField: if is_range { 0x02 } else { 0x00 },
        IsRange: is_range,
        IsAbsolute: true,
        ReportCount: if is_range { 8 } else { 1 },
        ..Default::default()
    };
    caps.Anonymous.Range.UsageMin = first;
    caps.Anonymous.Range.UsageMax = second;
    caps
}

#[test]
fn button_caps_decode_ranges_and_single_usages() {
    assert_eq!(
        button_cap(&button(true, false, 0xE0, 0xE7)),
        ReportCap {
            report_id: 0,
            usage_page: "0x0007".into(),
            usage: None,
            usage_minimum: Some("0x00E0".into()),
            usage_maximum: Some("0x00E7".into()),
            bit_field: "0x0002".into(),
            link_collection: 0,
            is_alias: false,
            is_absolute: true,
            report_count: 8,
            bit_size: None,
            logical_minimum: None,
            logical_maximum: None,
            has_null: None,
        }
    );
    // A single usage keeps its first word; the second is not a bound.
    assert_eq!(
        button_cap(&button(false, true, 0xE9, 0x1234)),
        ReportCap {
            report_id: 2,
            usage_page: "0x000C".into(),
            usage: Some("0x00E9".into()),
            usage_minimum: None,
            usage_maximum: None,
            bit_field: "0x0000".into(),
            link_collection: 0,
            is_alias: true,
            is_absolute: true,
            report_count: 1,
            bit_size: None,
            logical_minimum: None,
            logical_maximum: None,
            has_null: None,
        }
    );
}

#[test]
fn value_caps_decode_geometry_and_the_signed_logical_range() {
    let mut caps = HIDP_VALUE_CAPS {
        UsagePage: 0x07,
        ReportID: 4,
        LinkCollection: 3,
        IsRange: true,
        IsAbsolute: true,
        HasNull: true,
        BitSize: 8,
        ReportCount: 15,
        LogicalMin: -127,
        LogicalMax: 255,
        ..Default::default()
    };
    caps.Anonymous.Range.UsageMin = 0x00;
    caps.Anonymous.Range.UsageMax = 0xFF;

    assert_eq!(
        value_cap(&caps),
        ReportCap {
            report_id: 4,
            usage_page: "0x0007".into(),
            usage: None,
            usage_minimum: Some("0x0000".into()),
            usage_maximum: Some("0x00FF".into()),
            bit_field: "0x0000".into(),
            link_collection: 3,
            is_alias: false,
            is_absolute: true,
            report_count: 15,
            bit_size: Some(8),
            logical_minimum: Some(-127),
            logical_maximum: Some(255),
            has_null: Some(true),
        }
    );
}

/// The descriptor open must stay the one zero-access `CreateFileW` that
/// forwards the shared request; `WindowsNative::open` needs a live device,
/// so this pins the source.
#[test]
fn the_descriptor_open_is_one_create_file_that_forwards_the_request() {
    let source = include_str!("../win32.rs");
    let source = source.split("\n#[cfg(test)]").next().unwrap();
    assert_eq!(source.matches("CreateFileW(").count(), 1);
    assert!(source.contains(
        "CreateFileW(\n                path.as_ptr(),\n                parameters.desired_access,\n                parameters.share_mode,\n                null(),\n                parameters.creation_disposition,\n                parameters.flags,\n                null_mut(),\n            )"
    ));
    assert!(!source.contains("GENERIC_") && !source.contains("FILE_FLAG_"));
}

#[test]
fn nothing_is_read_for_zero_expected_caps() {
    let result = input_caps::<HIDP_BUTTON_CAPS>(0, |_, _| panic!("no read for zero entries"));
    let (entries, count) = result.ok().unwrap();
    assert!(entries.is_empty());
    assert_eq!(count, 0);
}

#[test]
fn the_caps_read_keeps_the_count_windows_returns() {
    let (entries, count) = input_caps::<HIDP_BUTTON_CAPS>(4, |buffer, length| {
        assert_eq!(*length, 4);
        // SAFETY: The buffer holds the four entries asked for.
        unsafe { (*buffer.add(1)).ReportID = 9 };
        *length = 2;
        HIDP_STATUS_SUCCESS
    })
    .ok()
    .unwrap();
    assert_eq!(count, 2);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].ReportID, 9);
}

#[test]
fn a_count_past_the_expected_entries_is_bounded_to_them() {
    let (entries, count) = input_caps::<HIDP_VALUE_CAPS>(2, |_, length| {
        *length = 7;
        HIDP_STATUS_SUCCESS
    })
    .ok()
    .unwrap();
    assert_eq!((entries.len(), count), (2, 2));
}

#[test]
fn a_failed_caps_read_is_the_nt_status() {
    let status = 0xC011_0001_u32 as i32;
    let result = input_caps::<HIDP_BUTTON_CAPS>(1, |_, _| status);
    let Err(failure) = result else {
        panic!("a failed read is an error")
    };
    assert_eq!(failure, ReadFailure::Parse(status));
}

#[test]
fn an_os_error_is_a_win32_exception_and_any_other_failure_an_io_exception() {
    assert_eq!(
        cause(&io::Error::from_raw_os_error(5)),
        Cause {
            failure_type: "Win32Exception",
            win32_error: Some(5),
        }
    );
    assert_eq!(
        cause(&io::Error::other("HID enumeration incomplete")),
        Cause {
            failure_type: "IOException",
            win32_error: None,
        }
    );
}
