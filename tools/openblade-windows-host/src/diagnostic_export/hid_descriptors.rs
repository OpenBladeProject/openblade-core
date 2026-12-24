//! Managed `HidDescriptorDiagnostics` and `DiagnosticArchiveProvider.
//! CaptureHidDescriptors`: the static HID report-descriptor capabilities of
//! the recognized model's collections, exported as `hid-descriptors.json`.
//!
//! The capture is read-only. Each matching collection is opened with zero
//! access and read through its preparsed descriptor data
//! (`HidD_GetAttributes`, `HidD_GetPreparsedData`, `HidP_GetCaps`,
//! `HidP_GetButtonCaps` and `HidP_GetValueCaps`): no input report is read and
//! no report is sent. Only the recognized model's exact vendor and product
//! are opened, chosen from the hardware-ID segment of the interface path, and
//! the record carries no device path, instance ID or serial: collections are
//! named only by their `MI_xx` and `Colxx` tokens.
//!
//! [`HidDescriptors`] is the export's seam (managed
//! `IHidDescriptorDiagnosticSource`); [`Native`] is the collector's (managed
//! `IHidDescriptorNative`). Deviation from managed: the report has no
//! `Unsupported` status. That status is managed's non-Windows answer, and the
//! native Service exists only on Windows.

use serde_json::Value;

use super::{Cancel, Failure, json::Json, sections};

#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub(crate) use win32::WindowsHidDescriptors;

#[cfg(test)]
pub(crate) mod tests;

/// Managed `MaximumCollections`.
const MAXIMUM_COLLECTIONS: usize = 64;
/// Managed `MaximumCapsPerKind`.
const MAXIMUM_CAPS_PER_KIND: usize = 128;
/// Managed `HidDescriptorDiagnosticReport.ModelNotRecognized` IDs.
const UNAVAILABLE: &str = "Unavailable";

/// Managed `HidDescriptorDiagnosticStatus`, as `JsonStringEnumConverter`
/// writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub(crate) enum Status {
    Collected,
    NoMatchingCollections,
    ModelNotRecognized,
    EnumerationFailed,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Collected => "Collected",
            Self::NoMatchingCollections => "NoMatchingCollections",
            Self::ModelNotRecognized => "ModelNotRecognized",
            Self::EnumerationFailed => "EnumerationFailed",
        }
    }
}

/// Managed `HidDescriptorCollectionStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub(crate) enum CollectionStatus {
    Read,
    OpenFailed,
    ReadFailed,
}

impl CollectionStatus {
    fn name(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::OpenFailed => "OpenFailed",
            Self::ReadFailed => "ReadFailed",
        }
    }
}

/// Managed `HidDescriptorDiagnosticReport`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize))]
#[cfg_attr(test, serde(rename_all = "camelCase"))]
pub(crate) struct Report {
    pub(crate) status: Status,
    pub(crate) vendor_id: String,
    pub(crate) product_id: String,
    #[cfg_attr(test, serde(default))]
    pub(crate) collections: Vec<Collection>,
    #[cfg_attr(test, serde(default))]
    pub(crate) matched_path_count: u32,
    #[cfg_attr(test, serde(default))]
    pub(crate) identity_mismatch_count: u32,
    #[cfg_attr(test, serde(default))]
    pub(crate) collections_truncated: bool,
    pub(crate) failure_type: Option<String>,
    pub(crate) win32_error: Option<i32>,
}

impl Report {
    fn new(status: Status, vendor_id: String, product_id: String) -> Self {
        Self {
            status,
            vendor_id,
            product_id,
            collections: Vec::new(),
            matched_path_count: 0,
            identity_mismatch_count: 0,
            collections_truncated: false,
            failure_type: None,
            win32_error: None,
        }
    }

    /// Managed `ModelNotRecognized()`.
    pub(crate) fn model_not_recognized() -> Self {
        Self::new(
            Status::ModelNotRecognized,
            UNAVAILABLE.into(),
            UNAVAILABLE.into(),
        )
    }

    /// Managed `CollectionFailed`: the enumeration failed before any open.
    fn enumeration_failed(vendor_id: String, product_id: String, cause: &Cause) -> Self {
        Self {
            failure_type: Some(cause.failure_type.into()),
            win32_error: cause.win32_error,
            ..Self::new(Status::EnumerationFailed, vendor_id, product_id)
        }
    }

    /// The text managed `System.Text.Json` writes for the record: camelCase
    /// members in declaration order, nulls written, enums by name.
    pub(crate) fn to_json(&self) -> Json {
        Json::object([
            ("status", Json::str(self.status.name())),
            ("vendorId", Json::str(self.vendor_id.as_str())),
            ("productId", Json::str(self.product_id.as_str())),
            (
                "collections",
                Json::Array(self.collections.iter().map(Collection::to_json).collect()),
            ),
            (
                "matchedPathCount",
                Json::Int(self.matched_path_count.into()),
            ),
            (
                "identityMismatchCount",
                Json::Int(self.identity_mismatch_count.into()),
            ),
            (
                "collectionsTruncated",
                Json::Bool(self.collections_truncated),
            ),
            ("failureType", Json::nullable(self.failure_type.as_deref())),
            ("win32Error", optional_int(self.win32_error)),
        ])
    }
}

/// Managed `HidDescriptorCollectionDiagnostic`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize))]
#[cfg_attr(test, serde(rename_all = "camelCase"))]
pub(crate) struct Collection {
    pub(crate) interface: Option<String>,
    pub(crate) collection: Option<String>,
    pub(crate) status: CollectionStatus,
    pub(crate) win32_error: Option<i32>,
    pub(crate) failure_type: Option<String>,
    pub(crate) nt_status: Option<String>,
    pub(crate) usage_page: Option<String>,
    pub(crate) usage: Option<String>,
    pub(crate) input_report_byte_length: Option<u16>,
    pub(crate) output_report_byte_length: Option<u16>,
    pub(crate) feature_report_byte_length: Option<u16>,
    pub(crate) input_button_cap_count: Option<u16>,
    pub(crate) input_value_cap_count: Option<u16>,
    #[cfg_attr(test, serde(default))]
    pub(crate) input_button_caps: Vec<ReportCap>,
    #[cfg_attr(test, serde(default))]
    pub(crate) input_value_caps: Vec<ReportCap>,
}

impl Collection {
    fn new(
        interface: Option<String>,
        collection: Option<String>,
        status: CollectionStatus,
    ) -> Self {
        Self {
            interface,
            collection,
            status,
            win32_error: None,
            failure_type: None,
            nt_status: None,
            usage_page: None,
            usage: None,
            input_report_byte_length: None,
            output_report_byte_length: None,
            feature_report_byte_length: None,
            input_button_cap_count: None,
            input_value_cap_count: None,
            input_button_caps: Vec::new(),
            input_value_caps: Vec::new(),
        }
    }

    fn to_json(&self) -> Json {
        Json::object([
            ("interface", Json::nullable(self.interface.as_deref())),
            ("collection", Json::nullable(self.collection.as_deref())),
            ("status", Json::str(self.status.name())),
            ("win32Error", optional_int(self.win32_error)),
            ("failureType", Json::nullable(self.failure_type.as_deref())),
            ("ntStatus", Json::nullable(self.nt_status.as_deref())),
            ("usagePage", Json::nullable(self.usage_page.as_deref())),
            ("usage", Json::nullable(self.usage.as_deref())),
            (
                "inputReportByteLength",
                optional_int(self.input_report_byte_length),
            ),
            (
                "outputReportByteLength",
                optional_int(self.output_report_byte_length),
            ),
            (
                "featureReportByteLength",
                optional_int(self.feature_report_byte_length),
            ),
            (
                "inputButtonCapCount",
                optional_int(self.input_button_cap_count),
            ),
            (
                "inputValueCapCount",
                optional_int(self.input_value_cap_count),
            ),
            (
                "inputButtonCaps",
                Json::Array(
                    self.input_button_caps
                        .iter()
                        .map(ReportCap::to_json)
                        .collect(),
                ),
            ),
            (
                "inputValueCaps",
                Json::Array(
                    self.input_value_caps
                        .iter()
                        .map(ReportCap::to_json)
                        .collect(),
                ),
            ),
        ])
    }
}

/// Managed `HidDescriptorReportCap`: one `HIDP_BUTTON_CAPS` or
/// `HIDP_VALUE_CAPS` entry. The value-only members are `None` for a button.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize))]
#[cfg_attr(test, serde(rename_all = "camelCase"))]
pub(crate) struct ReportCap {
    pub(crate) report_id: u8,
    pub(crate) usage_page: String,
    pub(crate) usage: Option<String>,
    pub(crate) usage_minimum: Option<String>,
    pub(crate) usage_maximum: Option<String>,
    pub(crate) bit_field: String,
    pub(crate) link_collection: u16,
    pub(crate) is_alias: bool,
    pub(crate) is_absolute: bool,
    pub(crate) report_count: u16,
    pub(crate) bit_size: Option<u16>,
    pub(crate) logical_minimum: Option<i32>,
    pub(crate) logical_maximum: Option<i32>,
    pub(crate) has_null: Option<bool>,
}

impl ReportCap {
    fn to_json(&self) -> Json {
        Json::object([
            ("reportId", Json::Int(self.report_id.into())),
            ("usagePage", Json::str(self.usage_page.as_str())),
            ("usage", Json::nullable(self.usage.as_deref())),
            (
                "usageMinimum",
                Json::nullable(self.usage_minimum.as_deref()),
            ),
            (
                "usageMaximum",
                Json::nullable(self.usage_maximum.as_deref()),
            ),
            ("bitField", Json::str(self.bit_field.as_str())),
            ("linkCollection", Json::Int(self.link_collection.into())),
            ("isAlias", Json::Bool(self.is_alias)),
            ("isAbsolute", Json::Bool(self.is_absolute)),
            ("reportCount", Json::Int(self.report_count.into())),
            ("bitSize", optional_int(self.bit_size)),
            ("logicalMinimum", optional_int(self.logical_minimum)),
            ("logicalMaximum", optional_int(self.logical_maximum)),
            ("hasNull", self.has_null.map_or(Json::Null, Json::Bool)),
        ])
    }
}

/// Managed `HidDescriptorCapsParser.Hex`.
pub(crate) fn hex(value: u16) -> String {
    format!("0x{value:04X}")
}

fn optional_int(value: Option<impl Into<i64>>) -> Json {
    value.map_or(Json::Null, |value| Json::Int(value.into()))
}

/// Managed `HidDescriptorRead`: one collection's attributes and capabilities.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Read {
    pub(super) vendor_id: u16,
    pub(super) product_id: u16,
    pub(super) usage_page: u16,
    pub(super) usage: u16,
    pub(super) input_report_byte_length: u16,
    pub(super) output_report_byte_length: u16,
    pub(super) feature_report_byte_length: u16,
    /// The count `HidP_GetButtonCaps` returned, before the export's bound.
    pub(super) input_button_cap_count: u16,
    pub(super) input_button_caps: Vec<ReportCap>,
    pub(super) input_value_cap_count: u16,
    pub(super) input_value_caps: Vec<ReportCap>,
}

/// One `CreateFileW` request (managed `DescriptorOpenParameters`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OpenParameters {
    pub(super) desired_access: u32,
    pub(super) share_mode: u32,
    pub(super) creation_disposition: u32,
    pub(super) flags: u32,
}

/// The descriptor open: no access rights, so Windows skips the share-access
/// check and the open can read or write no report; share read and write
/// (`FILE_SHARE_READ | FILE_SHARE_WRITE`); `OPEN_EXISTING`; no flags. The
/// Win32 edge forwards these fields to its one `CreateFileW`; the tests pin
/// the values, every fake open and the call's source.
pub(super) const DESCRIPTOR_OPEN: OpenParameters = OpenParameters {
    desired_access: 0,
    share_mode: 0x0000_0003,
    creation_disposition: 3,
    flags: 0,
};

/// Why a descriptor read failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadFailure {
    /// A Win32 call failed (managed `Win32Exception`): its error.
    Win32(i32),
    /// An HIDP call returned a status other than success (managed
    /// `HidDescriptorParseException`): its `NTSTATUS`.
    Parse(i32),
}

/// The failure of an enumeration that does not stop the export: managed's
/// `CollectionFailed` exception type and Win32 code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cause {
    pub(super) failure_type: &'static str,
    pub(super) win32_error: Option<i32>,
}

/// Why the interface list could not be read.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Enumeration {
    /// The export was canceled: it fails, as managed's
    /// `OperationCanceledException` does.
    Canceled(Failure),
    Failed(Cause),
}

/// Managed `IHidDescriptorNative`. Implementations open with zero access and
/// read no input report and send no report. Dropping a handle closes it.
pub(super) trait Native {
    type Handle;

    /// The present HID interface paths.
    fn paths(&self, cancel: &Cancel) -> Result<Vec<String>, Enumeration>;
    /// Opens with `parameters`; the error is the Win32 last error.
    fn open(&self, path: &str, parameters: OpenParameters) -> Result<Self::Handle, i32>;
    fn read(&self, handle: &Self::Handle) -> Result<Read, ReadFailure>;
}

/// Managed `IHidDescriptorDiagnosticSource`: the export's descriptor source.
/// An error is the export's cancellation; every other failure is a report.
pub(crate) trait HidDescriptors: Send + Sync {
    fn capture(&self, vendor_id: u16, product_id: u16, cancel: &Cancel) -> Result<Report, Failure>;
}

/// Managed `CaptureHidDescriptors`: the section for the model the status
/// reports. Only a catalog model's exact vendor and product are asked for,
/// and nothing is read for an unrecognized model.
pub(crate) fn capture(
    source: &dyn HidDescriptors,
    status: &Value,
    cancel: &Cancel,
) -> Result<Report, Failure> {
    let Some(model) = sections::recognized_model(status) else {
        return Ok(Report::model_not_recognized());
    };
    let (Some(vendor_id), Some(product_id)) = (
        parse_hex_id(model.usb_vendor_id()),
        parse_hex_id(model.usb_product_id()),
    ) else {
        return Ok(Report::model_not_recognized());
    };
    source.capture(vendor_id, product_id, cancel)
}

/// Managed `ushort.TryParse(.., AllowHexSpecifier)`: hexadecimal digits only.
fn parse_hex_id(text: &str) -> Option<u16> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(text, 16).ok()
}

/// Managed `HidDescriptorDiagnosticsCollector.Collect`.
pub(super) fn collect<N: Native>(
    native: &N,
    vendor_id: u16,
    product_id: u16,
    cancel: &Cancel,
) -> Result<Report, Failure> {
    cancel.check()?;
    let vendor = format_id(vendor_id);
    let product = format_id(product_id);
    let paths = match native.paths(cancel) {
        Ok(paths) => paths,
        Err(Enumeration::Canceled(failure)) => return Err(failure),
        Err(Enumeration::Failed(cause)) => {
            return Ok(Report::enumeration_failed(vendor, product, &cause));
        }
    };
    let mut collections = Vec::new();
    let mut matched = 0u32;
    let mut mismatched = 0u32;
    let mut truncated = false;
    for path in &paths {
        cancel.check()?;
        // Filter on the hardware-ID segment before opening, so no other
        // vendor's or model's collection is opened at all.
        let Some(identity) = PathIdentity::parse(path) else {
            continue;
        };
        if identity.vendor_id != vendor_id || identity.product_id != product_id {
            continue;
        }
        matched += 1;
        if collections.len() >= MAXIMUM_COLLECTIONS {
            truncated = true;
            continue;
        }
        match read_collection(native, path, identity, vendor_id, product_id) {
            Some(collection) => collections.push(collection),
            None => mismatched += 1,
        }
    }
    // Managed `OrderBy(Interface).ThenBy(Collection)`, ordinal and stable.
    collections.sort_by(|left, right| {
        (left.interface.as_deref(), left.collection.as_deref())
            .cmp(&(right.interface.as_deref(), right.collection.as_deref()))
    });
    let status = if collections.is_empty() {
        Status::NoMatchingCollections
    } else {
        Status::Collected
    };
    Ok(Report {
        collections,
        matched_path_count: matched,
        identity_mismatch_count: mismatched,
        collections_truncated: truncated,
        ..Report::new(status, vendor, product)
    })
}

/// Managed `ReadCollection`. `None` is a collection that reports another
/// vendor or product than its path names.
fn read_collection<N: Native>(
    native: &N,
    path: &str,
    identity: PathIdentity,
    vendor_id: u16,
    product_id: u16,
) -> Option<Collection> {
    let PathIdentity {
        interface,
        collection,
        ..
    } = identity;
    let failed = Collection::new(interface, collection, CollectionStatus::OpenFailed);
    let handle = match native.open(path, DESCRIPTOR_OPEN) {
        Ok(handle) => handle,
        // The collection can disappear between enumeration and open.
        Err(error) => {
            return Some(Collection {
                win32_error: Some(error),
                ..failed
            });
        }
    };
    let read = match native.read(&handle) {
        Ok(read) => read,
        Err(failure) => return Some(with_failure(failed, failure)),
    };
    if read.vendor_id != vendor_id || read.product_id != product_id {
        return None;
    }
    let caps = |caps: Vec<ReportCap>| caps.into_iter().take(MAXIMUM_CAPS_PER_KIND).collect();
    Some(Collection {
        status: CollectionStatus::Read,
        usage_page: Some(hex(read.usage_page)),
        usage: Some(hex(read.usage)),
        input_report_byte_length: Some(read.input_report_byte_length),
        output_report_byte_length: Some(read.output_report_byte_length),
        feature_report_byte_length: Some(read.feature_report_byte_length),
        input_button_cap_count: Some(read.input_button_cap_count),
        input_value_cap_count: Some(read.input_value_cap_count),
        input_button_caps: caps(read.input_button_caps),
        input_value_caps: caps(read.input_value_caps),
        ..failed
    })
}

/// Managed `WithFailure` of a read that failed.
fn with_failure(collection: Collection, failure: ReadFailure) -> Collection {
    let collection = Collection {
        status: CollectionStatus::ReadFailed,
        ..collection
    };
    match failure {
        ReadFailure::Win32(error) => Collection {
            failure_type: Some("Win32Exception".into()),
            win32_error: Some(error),
            ..collection
        },
        ReadFailure::Parse(status) => Collection {
            failure_type: Some("HidDescriptorParseException".into()),
            nt_status: Some(format!("0x{:08X}", status as u32)),
            ..collection
        },
    }
}

/// Managed `HidDescriptorDiagnosticReport.FormatId`.
fn format_id(value: u16) -> String {
    format!("{value:04X}")
}

/// Managed `HidDevicePathIdentity`: only the hardware-ID segment of a path.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PathIdentity {
    vendor_id: u16,
    product_id: u16,
    interface: Option<String>,
    collection: Option<String>,
}

impl PathIdentity {
    /// Managed `HidDevicePathIdentityParser.TryParse`: parses only the
    /// hardware-ID segment of a HID interface path, for example
    /// `\\?\hid#vid_1532&pid_0270&mi_01&col02#instance#{guid}`. The instance
    /// segment, which can carry serial-derived data, is never read.
    fn parse(path: &str) -> Option<Self> {
        let mut segments = path.split('#');
        let class = segments.next()?;
        let hardware = segments.next()?;
        // Managed needs at least three segments.
        segments.next()?;
        if !class
            .get(class.len().checked_sub(3)?..)?
            .eq_ignore_ascii_case("hid")
        {
            return None;
        }
        // `^vid_xxxx&pid_xxxx(&rev_xxxx)?(&mi_xx)?(&colxx)?$`, any case.
        let rest = strip_prefix_ignore_case(hardware, "vid_")?;
        let (vendor, rest) = take_hex(rest, 4)?;
        let rest = strip_prefix_ignore_case(rest, "&pid_")?;
        let (product, mut rest) = take_hex(rest, 4)?;
        if let Some(after) = strip_prefix_ignore_case(rest, "&rev_") {
            rest = take_hex(after, 4)?.1;
        }
        let mut interface = None;
        if let Some(after) = strip_prefix_ignore_case(rest, "&mi_") {
            let (digits, after) = take_hex(after, 2)?;
            interface = Some(format!("MI_{}", digits.to_ascii_uppercase()));
            rest = after;
        }
        let mut collection = None;
        if let Some(after) = strip_prefix_ignore_case(rest, "&col") {
            let (digits, after) = take_hex(after, 2)?;
            collection = Some(format!("Col{}", digits.to_ascii_uppercase()));
            rest = after;
        }
        if !rest.is_empty() {
            return None;
        }
        Some(Self {
            vendor_id: u16::from_str_radix(vendor, 16).ok()?,
            product_id: u16::from_str_radix(product, 16).ok()?,
            interface,
            collection,
        })
    }
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// `count` hexadecimal digits and what follows them.
fn take_hex(text: &str, count: usize) -> Option<(&str, &str)> {
    let digits = text.get(..count)?;
    digits
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit())
        .then(|| (digits, &text[count..]))
}
