//! The Hid stage's probe sequence and enumeration over scripted calls. No
//! test enumerates or opens a device.

use super::{Attributes, Caps, HidDevice, is_hid_interface_path, present_paths, probe};
use crate::fan_stop_admission::{COR_E_INVALIDOPERATION, E_FAIL};
use openblade_domain::fan_stop::admission::{
    SourceError,
    hid::{HidIdentity, HidProbe, MAX_HID_LIST_CHARACTERS},
};
use std::{cell::RefCell, rc::Rc};

type Log = Rc<RefCell<Vec<String>>>;

/// Logs its name when dropped: a closed handle or freed preparsed data.
struct Owned(Log, &'static str);

impl Drop for Owned {
    fn drop(&mut self) {
        self.0.borrow_mut().push(self.1.to_owned());
    }
}

/// A scripted device whose first failing step is `fails`.
struct Scripted {
    log: Log,
    fails: Option<&'static str>,
}

impl Scripted {
    fn new(fails: Option<&'static str>) -> Self {
        Self {
            log: Log::default(),
            fails,
        }
    }

    fn step(&self, name: &str) -> bool {
        self.log.borrow_mut().push(name.to_owned());
        self.fails != Some(name)
    }

    fn log(&self) -> Vec<String> {
        self.log.borrow().clone()
    }
}

impl HidDevice for Scripted {
    type Handle = Owned;
    type Preparsed = Owned;

    fn open(&self, path: &str) -> Result<Owned, u32> {
        assert_eq!(path, r"\\?\hid#vid_1532&pid_02e0#1");
        self.step("open")
            .then(|| Owned(self.log.clone(), "close"))
            .ok_or(5)
    }

    fn attributes(&self, _: &Owned) -> Result<Attributes, u32> {
        self.step("attributes")
            .then_some(Attributes {
                vendor_id: 0x1532,
                product_id: 0x02E0,
                version_number: 0x0200,
            })
            .ok_or(31)
    }

    fn preparsed(&self, _: &Owned) -> Result<Owned, u32> {
        self.step("preparsed")
            .then(|| Owned(self.log.clone(), "free"))
            .ok_or(87)
    }

    fn caps(&self, _: &Owned) -> Result<Caps, i32> {
        self.step("caps")
            .then_some(Caps {
                usage_page: 1,
                usage: 2,
                feature_report_byte_length: 91,
            })
            .ok_or(0xC011_0001_u32 as i32)
    }
}

const PATH: &str = r"\\?\hid#vid_1532&pid_02e0#1";

#[test]
fn a_probe_reads_attributes_and_caps_then_frees_and_closes() {
    let device = Scripted::new(None);
    assert_eq!(
        probe(&device, PATH),
        Ok(HidProbe::Identity(HidIdentity {
            vendor_id: 0x1532,
            product_id: 0x02E0,
            usage_page: 1,
            usage: 2,
            feature_report_byte_length: 91,
            version_number: 0x0200,
        }))
    );
    // Managed frees the preparsed data in its finally, inside the using
    // that closes the handle.
    assert_eq!(
        device.log(),
        ["open", "attributes", "preparsed", "caps", "free", "close"]
    );
}

#[test]
fn a_failed_open_is_the_candidates_and_reads_nothing() {
    let device = Scripted::new(Some("open"));
    // TryOpen returns the open's Win32 error; the candidate keeps it.
    assert_eq!(probe(&device, PATH), Ok(HidProbe::OpenFailed(5)));
    assert_eq!(device.log(), ["open"]);
}

#[test]
fn a_path_that_is_not_a_hid_interface_is_refused_unopened() {
    for path in [
        r"\\.\inpoutx64",
        r"\\?\hid#",
        r"\\?\hidclass#vid_1532",
        r"\\?\usb#vid_1532&pid_02e0#1",
        r"C:\Windows\System32\drivers\inpoutx64.sys",
        "",
    ] {
        let device = Scripted::new(None);
        // ERROR_INVALID_NAME, recorded on the candidate.
        assert_eq!(
            probe(&device, path),
            Ok(HidProbe::OpenFailed(123)),
            "{path}"
        );
        assert!(device.log().is_empty(), "{path}");
    }
}

#[test]
fn hid_interface_paths_match_in_any_case() {
    assert!(is_hid_interface_path(PATH));
    assert!(is_hid_interface_path(r"\\?\HID#VID_1532&PID_02E0#1"));
    assert!(is_hid_interface_path(r"\\?\Hid#x"));
    assert!(!is_hid_interface_path(r"\\?\hid#"));
    assert!(!is_hid_interface_path(r"\\.\hid#x"));
    // A non-ASCII path is compared by bytes and never panics.
    assert!(!is_hid_interface_path(
        "\u{00e9}\u{00e9}\u{00e9}\u{00e9}\u{00e9}"
    ));
}

#[test]
fn failed_identity_reads_fail_the_stage_and_release_what_was_taken() {
    // HidD_GetAttributes and HidD_GetPreparsedData raise Win32Exception,
    // whose HResult is E_FAIL whatever the native error.
    let device = Scripted::new(Some("attributes"));
    assert_eq!(probe(&device, PATH), Err(SourceError { code: E_FAIL }));
    assert_eq!(device.log(), ["open", "attributes", "close"]);

    let device = Scripted::new(Some("preparsed"));
    assert_eq!(probe(&device, PATH), Err(SourceError { code: E_FAIL }));
    assert_eq!(device.log(), ["open", "attributes", "preparsed", "close"]);

    // A negative HidP_GetCaps status raises InvalidOperationException.
    let device = Scripted::new(Some("caps"));
    assert_eq!(
        probe(&device, PATH),
        Err(SourceError {
            code: COR_E_INVALIDOPERATION
        })
    );
    assert_eq!(
        device.log(),
        ["open", "attributes", "preparsed", "caps", "free", "close"]
    );
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
fn the_interface_list_is_read_once_at_its_reported_size() {
    let list = units("\\\\?\\hid#a\0\\\\?\\hid#b\0\0");
    let mut lengths = Vec::new();
    let paths = present_paths(
        || (0, list.len() as u32),
        |buffer| {
            lengths.push(buffer.len());
            buffer.copy_from_slice(&list);
            0
        },
    );
    assert_eq!(
        paths,
        Ok(vec![r"\\?\hid#a".to_owned(), r"\\?\hid#b".to_owned()])
    );
    assert_eq!(lengths, [list.len()]);
}

#[test]
fn interface_list_failures_map_as_managed_raises_them() {
    // A failed query raises IOException with the CONFIGRET as its HResult.
    let read = |size: (u32, u32), list: u32| {
        present_paths(
            || size,
            |buffer| {
                buffer.fill(0);
                list
            },
        )
    };
    assert_eq!(read((0x1A, 0), 0), Err(SourceError { code: 0x1A }));
    assert_eq!(read((0, 4), 0x1A), Err(SourceError { code: 0x1A }));
    // A size outside (0, MaxHidListCharacters] raises it with COR_E_IO.
    assert_eq!(read((0, 0), 0), Err(SourceError::IO));
    let limit = MAX_HID_LIST_CHARACTERS as u32;
    assert_eq!(read((0, limit + 1), 0), Err(SourceError::IO));
    assert_eq!(read((0, limit), 0), Ok(Vec::new()));
    // An unterminated list fails parsing, with COR_E_IO.
    let unterminated = units("\\\\?\\hid#a");
    assert_eq!(
        present_paths(
            || (0, unterminated.len() as u32),
            |buffer| {
                buffer.copy_from_slice(&unterminated);
                0
            }
        ),
        Err(SourceError::IO)
    );
}

#[test]
fn stage_failures_carry_the_hresults_managed_records() {
    use crate::fan_stop_admission::vectors::{int, rows, text};
    for row in rows("hresults") {
        let hresult = int(&row, "hresult") as i32;
        let observed = match text(&row, "exception") {
            // The native error never reaches the HResult.
            "Win32Exception" => {
                let device = Scripted::new(Some("attributes"));
                probe(&device, PATH).unwrap_err().code
            }
            "InvalidOperationException" => {
                let device = Scripted::new(Some("caps"));
                probe(&device, PATH).unwrap_err().code
            }
            "IOException" if row.member("configret").is_some() => {
                let configret = int(&row, "configret") as u32;
                present_paths(|| (configret, 0), |_| 0).unwrap_err().code
            }
            "IOException" => present_paths(|| (0, 0), |_| 0).unwrap_err().code,
            other => panic!("unknown exception {other}"),
        };
        assert_eq!(observed, hresult, "{}", text(&row, "name"));
    }
}
