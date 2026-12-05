//! The Service's lease source over the shared control HID transport
//! (`openblade_platform_windows::control_hid`).
use super::{Descriptor, LeaseSource};
use crate::discovery::windows::WindowsMetadata;
use openblade_platform_windows::control_hid::HidAccess;
pub(super) use openblade_platform_windows::control_hid::HidHandle as MetadataHandle;
use std::io;

impl LeaseSource for WindowsMetadata {
    type Handle = MetadataHandle;

    fn open_metadata(&self, path: &str) -> io::Result<MetadataHandle> {
        MetadataHandle::open(path, HidAccess::Metadata)
    }

    fn describe(&self, handle: &MetadataHandle) -> io::Result<Descriptor> {
        let descriptor = handle.describe()?;
        Ok(Descriptor {
            device: (descriptor.vendor_id, descriptor.product_id),
            usage: (descriptor.usage_page, descriptor.usage),
            feature_bytes: descriptor.feature_report_byte_length,
            version: descriptor.version_number,
        })
    }
}
