use super::*;
use std::{
    cell::Cell,
    path::Path,
    sync::atomic::{AtomicU32, Ordering},
};
use windows_sys::Win32::Security::GetSecurityDescriptorLength;

const CONTROL: &str = r"\\?\hid#vid_1532&pid_0f43&mi_00#8&1&0&0000#{4d1e55b2}";
const KEYS: &str = r"\\?\HID#VID_1532&PID_0F43&MI_00&Col02#8&1&0&0001#{4d1e55b2}";
const OTHER_INTERFACE: &str = r"\\?\hid#vid_1532&pid_0f43&mi_01#8&2&0&0000#{4d1e55b2}";
const LAPTOP: &str = r"\\?\hid#vid_1532&pid_02e0&mi_02#8&3&0&0000#{4d1e55b2}";

const INPUT: HidDescriptor = HidDescriptor {
    usage_page: 1,
    usage: 6,
    feature_report_byte_length: 0,
    ..EXACT
};

/// Paths with what a metadata read of each finds; None is unreadable.
struct Host(Option<Vec<(&'static str, Option<HidDescriptor>)>>);

impl Interfaces for Host {
    fn paths(&self) -> io::Result<Vec<String>> {
        let rows = self.0.as_ref().ok_or_else(|| io::Error::other("scan"))?;
        Ok(rows.iter().map(|(path, _)| (*path).to_owned()).collect())
    }

    fn describe(&self, path: &str) -> io::Result<HidDescriptor> {
        assert!(contains(path, PAD_PATH), "only the pad's paths are opened");
        let rows = self.0.as_ref().unwrap();
        let (_, found) = rows.iter().find(|(row, _)| *row == path).unwrap();
        found.ok_or_else(|| io::Error::other("unreadable"))
    }
}

fn host(rows: &[(&'static str, Option<HidDescriptor>)]) -> Host {
    Host(Some(rows.to_vec()))
}

/// Managed's exact descriptor with one field changed.
fn others() -> [HidDescriptor; 6] {
    [
        HidDescriptor {
            vendor_id: 0x1533,
            ..EXACT
        },
        HidDescriptor {
            product_id: 0x0F44,
            ..EXACT
        },
        HidDescriptor {
            usage_page: 1,
            ..EXACT
        },
        HidDescriptor { usage: 2, ..EXACT },
        HidDescriptor {
            feature_report_byte_length: 90,
            ..EXACT
        },
        HidDescriptor {
            version_number: 0x0201,
            ..EXACT
        },
    ]
}

#[test]
fn the_pad_is_present_only_as_its_exact_control_collection() {
    let laptop = (LAPTOP, None);
    for (rows, expected) in [
        (vec![laptop], Connection::Absent),
        (vec![], Connection::Absent),
        (
            vec![laptop, (CONTROL, Some(EXACT))],
            Connection::PresentExact,
        ),
        (
            vec![
                (CONTROL, Some(EXACT)),
                (KEYS, Some(INPUT)),
                (OTHER_INTERFACE, None),
            ],
            Connection::PresentExact,
        ),
        // Present, but not exactly readable, is never absent.
        (vec![(CONTROL, None)], Connection::ObservationFailed),
        (vec![(KEYS, Some(INPUT))], Connection::ObservationFailed),
        (vec![(OTHER_INTERFACE, None)], Connection::ObservationFailed),
        (
            vec![(CONTROL, Some(EXACT)), (KEYS, None)],
            Connection::ObservationFailed,
        ),
        (
            vec![(CONTROL, Some(EXACT)), (KEYS, Some(EXACT))],
            Connection::Ambiguous,
        ),
    ] {
        assert_eq!(observe(&host(&rows)), expected, "{rows:?}");
    }
    assert_eq!(observe(&Host(None)), Connection::ObservationFailed);
    for other in others() {
        assert_eq!(
            observe(&host(&[(CONTROL, Some(other))])),
            Connection::ObservationFailed,
            "{other:?}"
        );
    }
    // A sibling that is not the pad's leaves its collections unknown, also
    // beside the exact one.
    for other in others() {
        let foreign = (other.vendor_id, other.product_id, other.version_number)
            != (EXACT.vendor_id, EXACT.product_id, EXACT.version_number);
        let expected = if foreign {
            Connection::ObservationFailed
        } else {
            Connection::PresentExact
        };
        let rows = [(CONTROL, Some(EXACT)), (KEYS, Some(other))];
        assert_eq!(observe(&host(&rows)), expected, "{other:?}");
    }
}

#[test]
fn control_needs_the_one_exact_interface_zero_collection() {
    let exact = (CONTROL, Some(EXACT));
    let path = |rows: &[_]| exact_control_path(&host(rows));
    assert_eq!(path(&[exact]).as_deref(), Some(CONTROL));
    assert_eq!(
        path(&[exact, (KEYS, Some(INPUT))]).as_deref(),
        Some(CONTROL)
    );
    // Another interface is never the control channel, whatever it reports.
    assert_eq!(
        path(&[(OTHER_INTERFACE, Some(EXACT)), (LAPTOP, Some(EXACT))]),
        None
    );
    assert_eq!(path(&[exact, (KEYS, None)]), None);
    assert_eq!(path(&[exact, (KEYS, Some(EXACT))]), None);
    assert_eq!(exact_control_path(&Host(None)), None);
    for other in others() {
        assert_eq!(path(&[(CONTROL, Some(other))]), None, "{other:?}");
        assert_eq!(path(&[exact, (KEYS, Some(other))]), None, "{other:?}");
    }
}

#[test]
fn the_guard_needs_the_same_pad_and_a_complete_scan_without_controllers() {
    let present = host(&[(CONTROL, Some(EXACT))]);
    let upper = CONTROL.to_ascii_uppercase();
    for (found, expected) in [
        (Controllers::Absent, Guard::Clear),
        (Controllers::Present, Guard::Conflict),
        (Controllers::Unknown, Guard::DetectionFailed),
    ] {
        assert_eq!(check(&present, CONTROL, || found), expected);
        assert_eq!(check(&present, &upper, || found), expected);
        // Replaced, gone or unreadable: detection failed, never clear.
        for changed in [host(&[(KEYS, Some(EXACT))]), host(&[]), Host(None)] {
            let guard = check(&changed, CONTROL, || found);
            assert_eq!(guard, Guard::DetectionFailed);
        }
    }
}

#[test]
fn the_identity_is_the_hashed_upper_case_path() {
    let lower = identity(CONTROL);
    assert_eq!(lower, identity(&CONTROL.to_ascii_uppercase()));
    assert_ne!(lower, identity(KEYS));
    assert_eq!(lower.len(), 64);
    assert!(
        lower
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase())
    );
    // SHA-256 of "ABC", as managed's Convert.ToHexString writes it.
    assert_eq!(
        identity("abc"),
        "B5D4045C3F466FA91FE2CC6ABE79232A1A57CDF104F7A26E716E0A1E2789DF78"
    );
}

#[test]
fn a_report_is_the_zero_id_and_the_encoded_request() {
    let command = Command::target_query();
    let report = PadReport(command.request()).feature_report();
    assert_eq!(report[0], 0);
    assert_eq!(report[1..], command.request().encode());
}

fn descriptor(sddl: &str) -> Vec<u8> {
    let text: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
    let mut descriptor = null_mut();
    // SAFETY: The string is terminated and Windows writes a LocalAlloc descriptor.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    };
    assert_ne!(converted, 0, "{sddl}");
    let descriptor = paths::LocalDescriptor(descriptor);
    // SAFETY: Windows returned a live self-relative descriptor of that length.
    unsafe {
        let length = GetSecurityDescriptorLength(descriptor.0) as usize;
        std::slice::from_raw_parts(descriptor.0.cast::<u8>(), length).to_vec()
    }
}

#[test]
fn state_belongs_to_system_and_administrators_alone() {
    for accepted in [
        "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)",
        "O:SYD:(A;OICIID;FA;;;BA)(A;OICIID;FA;;;SY)",
        "O:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
    ] {
        assert_eq!(
            accepts_state(&descriptor(accepted)),
            Some(true),
            "{accepted}"
        );
    }
    for refused in [
        "O:BUD:P(A;;FA;;;SY)(A;;FA;;;BA)",
        "O:BAD:P(A;;FA;;;SY)",
        "O:BAD:P(A;;FA;;;BA)",
        "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;BU)",
        "O:BAD:P(A;;FA;;;SY)(A;;FA;;;SY)(A;;FA;;;BA)",
        "O:BAD:P(A;;FA;;;SY)(A;;FR;;;BA)",
        "O:BAD:P(D;;FA;;;SY)(A;;FA;;;BA)",
        "O:BAD:P(A;OICIIO;FA;;;SY)(A;;FA;;;BA)",
        "O:BAD:P",
    ] {
        assert_ne!(accepts_state(&descriptor(refused)), Some(true), "{refused}");
    }
    assert_eq!(accepts_state(&[]), None);
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "openblade-pad-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = paths::long_temp_dir().join(name);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn state(&self) -> PathBuf {
        self.0.join(DIRECTORY)
    }

    /// The real file operations below this folder; `refuse` fails the check of
    /// each object whose turn it names.
    fn files(&self, refuse: Option<u32>) -> StateFiles {
        let path = self.0.clone();
        let seen = Cell::new(0);
        StateFiles {
            root: Box::new(move || {
                let (directory, ancestors, _) = paths::pin_root(&path)?;
                Ok(Pinned {
                    directory,
                    _ancestors: ancestors,
                })
            }),
            verify: Box::new(move |_| {
                let turn = seen.replace(seen.get() + 1);
                if Some(turn) == refuse {
                    Err(io::Error::other("unprotected"))
                } else {
                    Ok(())
                }
            }),
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn names(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn files_are_replaced_whole_and_deleted() {
    let folder = Folder::new();
    let files = folder.files(None);
    // Reading and deleting never create the directory.
    assert_eq!(files.read("a.json").unwrap(), None);
    files.delete("a.json").unwrap();
    assert!(!folder.state().exists());
    files.write("a.json", b"first").unwrap();
    files.write("a.json", b"2").unwrap();
    assert_eq!(files.read("a.json").unwrap().as_deref(), Some(&b"2"[..]));
    assert_eq!(names(&folder.state()), ["a.json"]);
    // A stage left by an interrupted write is replaced too.
    std::fs::write(folder.state().join("a.json.tmp"), b"torn").unwrap();
    files.write("a.json", b"third").unwrap();
    assert_eq!(
        files.read("a.json").unwrap().as_deref(),
        Some(&b"third"[..])
    );
    files.delete("a.json").unwrap();
    files.delete("a.json").unwrap();
    assert!(names(&folder.state()).is_empty());
    std::fs::write(folder.state().join("big"), vec![1; MAXIMUM_BYTES + 100]).unwrap();
    let read = files.read("big").unwrap().unwrap();
    assert_eq!(read.len(), MAXIMUM_BYTES + 1);
}

#[test]
fn an_unprotected_object_is_refused_and_left_as_it_is() {
    let folder = Folder::new();
    folder.files(None).write("a.json", b"kept").unwrap();
    // The directory, then the file itself.
    for turn in [0, 1] {
        assert!(folder.files(Some(turn)).read("a.json").is_err(), "{turn}");
        assert!(folder.files(Some(turn)).write("a.json", b"new").is_err());
        assert!(folder.files(Some(turn)).delete("a.json").is_err());
    }
    let kept = folder.files(None).read("a.json").unwrap();
    assert_eq!(kept.as_deref(), Some(&b"kept"[..]));
    // A refused stage (its third check) leaves the target and no stage.
    assert!(folder.files(Some(2)).write("a.json", b"new").is_err());
    let kept = folder.files(None).read("a.json").unwrap();
    assert_eq!(kept.as_deref(), Some(&b"kept"[..]));
}

#[test]
fn a_directory_or_a_hard_link_in_place_of_a_file_is_refused() {
    let folder = Folder::new();
    let files = folder.files(None);
    files.write("a.json", b"kept").unwrap();
    std::fs::create_dir(folder.state().join("b.json")).unwrap();
    assert!(files.read("b.json").is_err());
    assert!(files.write("b.json", b"new").is_err());
    let link = folder.0.join("link");
    std::fs::hard_link(folder.state().join("a.json"), link).unwrap();
    assert!(files.read("a.json").is_err());
    assert!(files.write("a.json", b"new").is_err());
}

#[test]
fn only_an_account_sid_owns_settings() {
    for sid in ["S-1-5-21-1-2-3-1001", "S-1-5-21-1-2-3-500"] {
        assert!(is_account_sid(sid), "{sid}");
    }
    for other in [
        "",
        " ",
        "owner",
        "S-1-5-18",
        "S-1-5-32-544",
        "S-1-5-21-1-2-3-1001 ",
    ] {
        assert!(!is_account_sid(other), "{other}");
    }
}
