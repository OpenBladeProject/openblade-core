//! Replays managed `HidDescriptorDiagnosticsTests` and the provider's
//! `CaptureHidDescriptors` tests over the collector, the path identity parser,
//! the report's JSON text and the capture of a status's model.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Mutex,
};

use serde_json::{Value, json};

use super::*;

const KEYBOARD: &str =
    r"\\?\HID#VID_1532&PID_0270&MI_00#8&1f2e3d4c&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
const CONSUMER: &str = r"\\?\hid#vid_1532&pid_0270&mi_01&col02#8&serialish99&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}";
const CONTROL: &str =
    r"\\?\hid#vid_1532&pid_0270&mi_02#8&abcdef01&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
const OTHER_MODEL: &str =
    r"\\?\hid#vid_1532&pid_02e0&mi_00#8&11111111&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
/// Another vendor's collection of the model's own product ID: only the
/// vendor half of the filter rejects it.
const VENDOR_MISMATCH: &str =
    r"\\?\hid#vid_046d&pid_0270&mi_00#8&33333333&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
const OTHER_VENDOR: &str = r"\\?\hid#vid_046d&pid_c52b&mi_02&col01#8&22222222&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";

/// A source that answers every capture with a recorded report, or with the
/// no-collections report of the IDs asked for, and records what it was asked.
#[derive(Default)]
pub(crate) struct Recorded {
    report: Option<Report>,
    calls: Mutex<Vec<(u16, u16)>>,
}

impl Recorded {
    pub(crate) fn of(report: Option<Report>) -> Self {
        Self {
            report,
            calls: Mutex::default(),
        }
    }

    fn calls(&self) -> Vec<(u16, u16)> {
        self.calls.lock().unwrap().clone()
    }
}

impl HidDescriptors for Recorded {
    fn capture(
        &self,
        vendor_id: u16,
        product_id: u16,
        _cancel: &Cancel,
    ) -> Result<Report, Failure> {
        self.calls.lock().unwrap().push((vendor_id, product_id));
        Ok(self.report.clone().unwrap_or_else(|| {
            Report::new(
                Status::NoMatchingCollections,
                format_id(vendor_id),
                format_id(product_id),
            )
        }))
    }
}

/// A scripted native: the interface paths, each path's read or failure, and
/// every open and close it saw.
#[derive(Default)]
struct Fake {
    paths: Vec<String>,
    reads: HashMap<String, Result<Read, ReadFailure>>,
    open_errors: HashMap<String, i32>,
    enumeration: Option<Cause>,
    opened: RefCell<Vec<String>>,
    closed: Rc<Cell<usize>>,
    on_read: Option<Box<dyn Fn()>>,
}

struct Handle {
    path: String,
    closed: Rc<Cell<usize>>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.closed.set(self.closed.get() + 1);
    }
}

impl Native for Fake {
    type Handle = Handle;

    fn paths(&self, _cancel: &Cancel) -> Result<Vec<String>, Enumeration> {
        match self.enumeration {
            Some(cause) => Err(Enumeration::Failed(cause)),
            None => Ok(self.paths.clone()),
        }
    }

    fn open(&self, path: &str, parameters: OpenParameters) -> Result<Handle, i32> {
        assert_eq!(parameters, DESCRIPTOR_OPEN);
        self.opened.borrow_mut().push(path.to_owned());
        if let Some(error) = self.open_errors.get(path) {
            return Err(*error);
        }
        Ok(Handle {
            path: path.to_owned(),
            closed: self.closed.clone(),
        })
    }

    fn read(&self, handle: &Handle) -> Result<Read, ReadFailure> {
        if let Some(on_read) = &self.on_read {
            on_read();
        }
        self.reads
            .get(handle.path.as_str())
            .cloned()
            .unwrap_or(Err(ReadFailure::Win32(1167)))
    }
}

fn names(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

fn map<V, const N: usize>(items: [(&str, V); N]) -> HashMap<String, V> {
    items
        .into_iter()
        .map(|(path, value)| (path.to_owned(), value))
        .collect()
}

fn read(usage_page: u16, usage: u16, input: u16, output: u16, feature: u16) -> Read {
    Read {
        vendor_id: 0x1532,
        product_id: 0x0270,
        usage_page,
        usage,
        input_report_byte_length: input,
        output_report_byte_length: output,
        feature_report_byte_length: feature,
        input_button_cap_count: 1,
        input_button_caps: vec![ReportCap {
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
        }],
        input_value_cap_count: 0,
        input_value_caps: Vec::new(),
    }
}

fn collect_fake(fake: &Fake) -> Report {
    collect(fake, 0x1532, 0x0270, &Cancel::default()).unwrap()
}

#[test]
fn the_path_parser_returns_only_hardware_id_tokens() {
    let parse = |path| PathIdentity::parse(path).unwrap();
    assert_eq!(
        parse(KEYBOARD),
        PathIdentity {
            vendor_id: 0x1532,
            product_id: 0x0270,
            interface: Some("MI_00".into()),
            collection: None,
        }
    );
    assert_eq!(
        parse(CONSUMER),
        PathIdentity {
            vendor_id: 0x1532,
            product_id: 0x0270,
            interface: Some("MI_01".into()),
            collection: Some("Col02".into()),
        }
    );
    let bare = parse(r"\\?\hid#vid_1532&pid_0270#7&deadbeef&0&0000#{guid}");
    assert_eq!((bare.interface, bare.collection), (None, None));
    let collection_only = parse(r"\\?\hid#vid_1532&pid_0270&col0a#7&deadbeef&0&0000#{guid}");
    assert_eq!(collection_only.collection.as_deref(), Some("Col0A"));
    let revision = parse(r"\\?\hid#vid_1532&pid_0270&rev_0100&mi_03#7&x&0&0000#{guid}");
    assert_eq!(revision.interface.as_deref(), Some("MI_03"));
}

#[test]
fn the_path_parser_rejects_other_shapes() {
    for path in [
        "",
        r"\\?\usb#vid_1532&pid_0270#serial#{guid}",
        r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&00021532_pid&0270#9&x#{guid}",
        r"\\?\hid#vid_1532&pid_0270&mi_00&secret_value#8&x#{guid}",
        r"\\?\hid#vid_1532&pid_0270",
        r"\\?\hid#vid_1532&pid_0270&mi_0#8&x#{guid}",
        r"\\?\hid#vid_153g&pid_0270#8&x#{guid}",
        // A multi-byte character at a prefix boundary is not a panic.
        "\u{e9}\u{e9}\u{e9}#vid_1532&pid_0270#8&x#{guid}",
        "\\\\?\\hid#vid_1532&pid_02\u{e9}\u{e9}#8&x#{guid}",
    ] {
        assert_eq!(PathIdentity::parse(path), None, "{path}");
    }
}

/// Managed `HidDescriptorDiagnosticsTests.DescriptorOpenParameters`: no
/// access, share read and write (1 | 2), OPEN_EXISTING (3), no flags.
#[test]
fn the_descriptor_open_is_zero_access_shared_existing_only_and_flagless() {
    assert_eq!(
        DESCRIPTOR_OPEN,
        OpenParameters {
            desired_access: 0,
            share_mode: 1 | 2,
            creation_disposition: 3,
            flags: 0,
        }
    );
}

#[test]
fn collection_reads_only_the_exact_model_with_zero_access_and_no_path_data() {
    let fake = Fake {
        paths: names(&[
            OTHER_VENDOR,
            CONSUMER,
            OTHER_MODEL,
            VENDOR_MISMATCH,
            KEYBOARD,
        ]),
        reads: map([
            (KEYBOARD, Ok(read(0x01, 0x06, 9, 2, 0))),
            (CONSUMER, Ok(read(0x0C, 0x01, 3, 0, 0))),
        ]),
        ..Fake::default()
    };

    let report = collect_fake(&fake);

    assert_eq!(report.status, Status::Collected);
    assert_eq!(
        (report.vendor_id.as_str(), report.product_id.as_str()),
        ("1532", "0270")
    );
    assert_eq!(report.matched_path_count, 2);
    assert_eq!(*fake.opened.borrow(), [CONSUMER, KEYBOARD]);
    assert_eq!(fake.closed.get(), 2);
    let [keyboard, consumer] = report.collections.as_slice() else {
        panic!("{report:?}")
    };
    assert_eq!(
        (
            keyboard.interface.as_deref(),
            keyboard.collection.as_deref()
        ),
        (Some("MI_00"), None)
    );
    assert_eq!(keyboard.status, CollectionStatus::Read);
    assert_eq!(
        (keyboard.usage_page.as_deref(), keyboard.usage.as_deref()),
        (Some("0x0001"), Some("0x0006"))
    );
    assert_eq!(
        (
            keyboard.input_report_byte_length,
            keyboard.output_report_byte_length,
            keyboard.feature_report_byte_length
        ),
        (Some(9), Some(2), Some(0))
    );
    assert_eq!(keyboard.input_button_caps.len(), 1);
    assert_eq!(
        (
            consumer.interface.as_deref(),
            consumer.collection.as_deref()
        ),
        (Some("MI_01"), Some("Col02"))
    );
    assert_eq!(consumer.input_report_byte_length, Some(3));

    let text = report.to_json().write(true);
    for fragment in ["1f2e3d4c", "serialish99", "4d1e55b2", r"\\?", "hid#", "8&"] {
        assert!(
            !text
                .to_ascii_lowercase()
                .contains(&fragment.to_ascii_lowercase()),
            "{fragment}"
        );
    }
}

#[test]
fn an_enumeration_failure_is_reported_without_opening() {
    let fake = Fake {
        enumeration: Some(Cause {
            failure_type: "Win32Exception",
            win32_error: Some(5),
        }),
        ..Fake::default()
    };

    let report = collect_fake(&fake);

    assert_eq!(report.status, Status::EnumerationFailed);
    assert_eq!(report.win32_error, Some(5));
    assert_eq!(report.failure_type.as_deref(), Some("Win32Exception"));
    assert!(report.collections.is_empty());
    assert!(fake.opened.borrow().is_empty());
}

#[test]
fn a_canceled_enumeration_fails_the_export() {
    struct Canceled;
    impl Native for Canceled {
        type Handle = ();
        fn paths(&self, _: &Cancel) -> Result<Vec<String>, Enumeration> {
            Err(Enumeration::Canceled(Failure::new("canceled")))
        }
        fn open(&self, _: &str, parameters: OpenParameters) -> Result<(), i32> {
            assert_eq!(parameters, DESCRIPTOR_OPEN);
            unreachable!()
        }
        fn read(&self, (): &()) -> Result<Read, ReadFailure> {
            unreachable!()
        }
    }
    assert_eq!(
        collect(&Canceled, 0x1532, 0x0270, &Cancel::default()),
        Err(Failure::new("canceled"))
    );
}

#[test]
fn collections_that_disappear_keep_their_status_and_the_rest_is_kept() {
    let fake = Fake {
        paths: names(&[KEYBOARD, CONSUMER, CONTROL]),
        reads: map([
            (CONSUMER, Err(ReadFailure::Win32(1167))),
            (CONTROL, Ok(read(0xFF00, 0x02, 0, 0, 91))),
        ]),
        open_errors: map([(KEYBOARD, 2)]),
        ..Fake::default()
    };

    let report = collect_fake(&fake);

    assert_eq!(report.status, Status::Collected);
    let [before_open, during_read, control] = report.collections.as_slice() else {
        panic!("{report:?}")
    };
    assert_eq!(before_open.interface.as_deref(), Some("MI_00"));
    assert_eq!(before_open.status, CollectionStatus::OpenFailed);
    assert_eq!(before_open.win32_error, Some(2));
    assert_eq!(before_open.failure_type, None);
    assert_eq!(before_open.usage_page, None);
    assert_eq!(during_read.collection.as_deref(), Some("Col02"));
    assert_eq!(during_read.status, CollectionStatus::ReadFailed);
    assert_eq!(during_read.win32_error, Some(1167));
    assert_eq!(during_read.failure_type.as_deref(), Some("Win32Exception"));
    assert_eq!(during_read.input_report_byte_length, None);
    assert_eq!(control.status, CollectionStatus::Read);
    assert_eq!(control.feature_report_byte_length, Some(91));
    // The failed open has no handle; the two opened ones are closed.
    assert_eq!(fake.closed.get(), 2);
}

#[test]
fn a_descriptor_parse_failure_records_the_nt_status_only() {
    let fake = Fake {
        paths: names(&[CONSUMER]),
        reads: map([(CONSUMER, Err(ReadFailure::Parse(0xC011_0001_u32 as i32)))]),
        ..Fake::default()
    };

    let report = collect_fake(&fake);

    let [collection] = report.collections.as_slice() else {
        panic!("{report:?}")
    };
    assert_eq!(collection.status, CollectionStatus::ReadFailed);
    assert_eq!(
        collection.failure_type.as_deref(),
        Some("HidDescriptorParseException")
    );
    assert_eq!(collection.nt_status.as_deref(), Some("0xC0110001"));
    assert_eq!(collection.win32_error, None);
}

#[test]
fn an_identity_mismatch_is_dropped_and_counted() {
    let fake = Fake {
        paths: names(&[KEYBOARD, CONSUMER, OTHER_MODEL]),
        reads: map([
            (
                KEYBOARD,
                Ok(Read {
                    product_id: 0x02E0,
                    ..read(0x01, 0x06, 9, 2, 0)
                }),
            ),
            (
                CONSUMER,
                Ok(Read {
                    vendor_id: 0x046D,
                    ..read(0x0C, 0x01, 3, 0, 0)
                }),
            ),
        ]),
        ..Fake::default()
    };

    let report = collect_fake(&fake);

    assert_eq!(report.status, Status::NoMatchingCollections);
    assert_eq!(report.identity_mismatch_count, 2);
    assert_eq!(report.matched_path_count, 2);
    assert!(report.collections.is_empty());
    assert_eq!(*fake.opened.borrow(), [KEYBOARD, CONSUMER]);
    assert_eq!(fake.closed.get(), 2);
}

#[test]
fn collections_and_caps_are_bounded() {
    let count = MAXIMUM_COLLECTIONS + 3;
    let paths: Vec<String> = (0..count)
        .map(|index| {
            format!(r"\\?\hid#vid_1532&pid_0270&mi_00&col{index:02x}#8&x{index}&0&0000#{{guid}}")
        })
        .collect();
    let cap = read(0x01, 0x06, 9, 0, 0).input_button_caps[0].clone();
    let many = Read {
        input_button_cap_count: 500,
        input_button_caps: vec![cap; 200],
        ..read(0x01, 0x06, 9, 0, 0)
    };
    let fake = Fake {
        reads: paths
            .iter()
            .map(|path| (path.clone(), Ok(many.clone())))
            .collect(),
        paths,
        ..Fake::default()
    };

    let report = collect_fake(&fake);

    assert!(report.collections_truncated);
    assert_eq!(report.matched_path_count as usize, count);
    assert_eq!(report.collections.len(), MAXIMUM_COLLECTIONS);
    assert_eq!(fake.opened.borrow().len(), MAXIMUM_COLLECTIONS);
    for collection in &report.collections {
        assert_eq!(collection.input_button_cap_count, Some(500));
        assert_eq!(collection.input_button_caps.len(), MAXIMUM_CAPS_PER_KIND);
    }
}

#[test]
fn collections_sort_by_interface_then_collection_ordinally() {
    let fake = Fake {
        paths: names(&[CONSUMER, CONTROL, KEYBOARD]),
        reads: map([
            (KEYBOARD, Ok(read(0x01, 0x06, 9, 2, 0))),
            (CONSUMER, Ok(read(0x0C, 0x01, 3, 0, 0))),
            (CONTROL, Ok(read(0xFF00, 0x02, 0, 0, 91))),
        ]),
        ..Fake::default()
    };

    let report = collect_fake(&fake);

    let order: Vec<_> = report
        .collections
        .iter()
        .map(|collection| collection.interface.as_deref().unwrap())
        .collect();
    assert_eq!(order, ["MI_00", "MI_01", "MI_02"]);
}

#[test]
fn cancellation_between_collections_stops_the_capture() {
    let cancel = Cancel::default();
    let fake = Fake {
        paths: names(&[KEYBOARD, CONSUMER]),
        reads: map([(KEYBOARD, Ok(read(0x01, 0x06, 9, 2, 0)))]),
        on_read: Some(Box::new({
            let cancel = cancel.clone();
            move || cancel.cancel()
        })),
        ..Fake::default()
    };

    let result = collect(&fake, 0x1532, 0x0270, &cancel);

    assert_eq!(
        result,
        Err(Failure::new("The diagnostic export was canceled."))
    );
    assert_eq!(*fake.opened.borrow(), [KEYBOARD]);
    assert_eq!(fake.closed.get(), 1);
}

fn status_of(model: Option<&str>) -> Value {
    match model {
        Some(model) => json!({ "firmware": { "modelNumber": model } }),
        None => json!({ "firmware": null }),
    }
}

#[test]
fn an_unrecognized_model_reads_no_descriptor() {
    for status in [
        status_of(Some("RZ09-9999")),
        // Two USB products share this number, so it asks for neither.
        status_of(Some("RZ09-0238")),
        status_of(Some("Unavailable")),
        status_of(None),
        json!({}),
    ] {
        let source = Recorded::of(None);
        let report = capture(&source, &status, &Cancel::default()).unwrap();
        assert_eq!(report, Report::model_not_recognized(), "{status}");
        assert!(source.calls().is_empty());
    }
}

#[test]
fn a_recognized_model_asks_for_its_exact_vendor_and_product() {
    // The catalog's RZ09-0528 is 1532:02C6; a firmware suffix is the same model.
    for reported in ["RZ09-0528", " rz09-0528X "] {
        let source = Recorded::of(None);
        let report = capture(&source, &status_of(Some(reported)), &Cancel::default()).unwrap();
        assert_eq!(source.calls(), [(0x1532, 0x02C6)], "{reported}");
        assert_eq!(report.status, Status::NoMatchingCollections);
        assert_eq!(report.product_id, "02C6");
    }
}

#[test]
fn a_hex_id_is_unsigned_hexadecimal_only() {
    assert_eq!(parse_hex_id("02C6"), Some(0x02C6));
    assert_eq!(parse_hex_id("+2C6"), None);
    assert_eq!(parse_hex_id(" 2C6"), None);
    assert_eq!(parse_hex_id(""), None);
    assert_eq!(parse_hex_id("10000"), None);
}

/// A recognized model's collected report: button and value caps, an open
/// failure, a parse failure and the collection bound.
pub(crate) fn collected() -> Report {
    let button = ReportCap {
        report_id: 2,
        usage_page: "0x000C".into(),
        usage: None,
        usage_minimum: Some("0x0000".into()),
        usage_maximum: Some("0x02AB".into()),
        bit_field: "0x0000".into(),
        link_collection: 0,
        is_alias: false,
        is_absolute: true,
        report_count: 1,
        bit_size: None,
        logical_minimum: None,
        logical_maximum: None,
        has_null: None,
    };
    let value = ReportCap {
        report_id: 4,
        usage_page: "0x0001".into(),
        usage: Some("0x0030".into()),
        usage_minimum: None,
        usage_maximum: None,
        bit_field: "0x0002".into(),
        link_collection: 1,
        is_alias: true,
        is_absolute: false,
        report_count: 15,
        bit_size: Some(8),
        logical_minimum: Some(-127),
        logical_maximum: Some(255),
        has_null: Some(true),
    };
    Report {
        status: Status::Collected,
        vendor_id: "1532".into(),
        product_id: "02C6".into(),
        collections: vec![
            Collection {
                usage_page: Some("0xFFAB".into()),
                usage: Some("0x0001".into()),
                input_report_byte_length: Some(16),
                output_report_byte_length: Some(0),
                feature_report_byte_length: Some(0),
                input_button_cap_count: Some(1),
                input_value_cap_count: Some(1),
                input_button_caps: vec![button],
                input_value_caps: vec![value],
                ..Collection::new(
                    Some("MI_01".into()),
                    Some("Col02".into()),
                    CollectionStatus::Read,
                )
            },
            Collection {
                win32_error: Some(2),
                ..Collection::new(Some("MI_02".into()), None, CollectionStatus::OpenFailed)
            },
            Collection {
                failure_type: Some("HidDescriptorParseException".into()),
                nt_status: Some("0xC0110001".into()),
                ..Collection::new(None, None, CollectionStatus::ReadFailed)
            },
        ],
        matched_path_count: 70,
        identity_mismatch_count: 1,
        collections_truncated: true,
        failure_type: None,
        win32_error: None,
    }
}

/// An enumeration that failed.
pub(crate) fn failed() -> Report {
    Report::enumeration_failed(
        "1532".into(),
        "02C6".into(),
        &Cause {
            failure_type: "Win32Exception",
            win32_error: Some(5),
        },
    )
}

#[test]
fn the_json_has_managed_member_order_nulls_and_enum_names() {
    // Managed writes every member, nulls included, in declaration order.
    let json = collected().to_json();
    let Json::Object(members) = &json else {
        panic!("{json:?}")
    };
    let names: Vec<&str> = members.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "status",
            "vendorId",
            "productId",
            "collections",
            "matchedPathCount",
            "identityMismatchCount",
            "collectionsTruncated",
            "failureType",
            "win32Error"
        ]
    );
    let text = json.write(false);
    assert!(text.starts_with(r#"{"status":"Collected","vendorId":"1532","productId":"02C6","collections":[{"interface":"MI_01","collection":"Col02","status":"Read","win32Error":null,"failureType":null,"ntStatus":null,"usagePage":"0xFFAB","usage":"0x0001","inputReportByteLength":16,"outputReportByteLength":0,"featureReportByteLength":0,"inputButtonCapCount":1,"inputValueCapCount":1,"inputButtonCaps":[{"reportId":2,"usagePage":"0x000C","usage":null,"usageMinimum":"0x0000","usageMaximum":"0x02AB","bitField":"0x0000","linkCollection":0,"isAlias":false,"isAbsolute":true,"reportCount":1,"bitSize":null,"logicalMinimum":null,"logicalMaximum":null,"hasNull":null}],"inputValueCaps":[{"reportId":4,"usagePage":"0x0001","usage":"0x0030","usageMinimum":null,"usageMaximum":null,"bitField":"0x0002","linkCollection":1,"isAlias":true,"isAbsolute":false,"reportCount":15,"bitSize":8,"logicalMinimum":-127,"logicalMaximum":255,"hasNull":true}]}"#), "{text}");
    assert!(text.ends_with(r#""matchedPathCount":70,"identityMismatchCount":1,"collectionsTruncated":true,"failureType":null,"win32Error":null}"#), "{text}");
}

#[test]
fn a_report_reads_back_from_its_own_json() {
    // The recorded vectors feed native and managed the same report text.
    let report = collected();
    let text = report.to_json().write(false);
    assert_eq!(serde_json::from_str::<Report>(&text).unwrap(), report);
    let failed = Report::enumeration_failed(
        "1532".into(),
        "02C6".into(),
        &Cause {
            failure_type: "IOException",
            win32_error: None,
        },
    );
    assert_eq!(
        serde_json::from_str::<Report>(&failed.to_json().write(false)).unwrap(),
        failed
    );
    assert_eq!(
        failed.to_json().write(false),
        r#"{"status":"EnumerationFailed","vendorId":"1532","productId":"02C6","collections":[],"matchedPathCount":0,"identityMismatchCount":0,"collectionsTruncated":false,"failureType":"IOException","win32Error":null}"#
    );
}
