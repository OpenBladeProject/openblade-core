//! The readers' pure decisions with scripted values, and the driver pin
//! and file reads against private temporary fixtures. No test reads the
//! registry, firmware tables, SCM, power or session state, or opens a
//! device.

use super::{PinFailure, pin_driver_file};
use super::{
    WindowsAdmissionReaders, architecture, decode_registry_string, final_path_matches,
    first_dos_target,
    pin::{components_admitted, held_file_admitted, pin_reviewed},
    read_firmware_table, user_interactive,
};
use openblade_domain::fan_stop::admission::{
    SourceError,
    capture::SmbiosUnavailable,
    driver::{
        DRIVER_RELATIVE_PATH, DriverReview, DriverSource, HeldDriver, INPOUT_DRIVER, PinRefusal,
        sha256_hex,
    },
    host::Architecture,
    smbios::MAX_SMBIOS_BYTES,
};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};

// ------------------------------------------------------------ pure reads

#[test]
fn registry_strings_drop_only_their_terminators() {
    let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
    assert_eq!(decode_registry_string(&units("Razer\0")), "Razer");
    assert_eq!(decode_registry_string(&units("Razer")), "Razer");
    assert_eq!(decode_registry_string(&[]), "");
    assert_eq!(decode_registry_string(&[0]), "");
    // Only one terminator goes, as managed's GetValue: a second stays, so
    // the value cannot equal the expected text.
    assert_eq!(decode_registry_string(&units("Razer\0\0")), "Razer\0");
    // An embedded NUL stays too.
    assert_eq!(decode_registry_string(&units("Raz\0er\0")), "Raz\0er");
    // A lone surrogate decodes to U+FFFD, which no expected text contains.
    assert_eq!(decode_registry_string(&[0x52, 0xD800, 0]), "R\u{FFFD}");
}

#[test]
fn native_machines_map_to_managed_architectures() {
    // IMAGE_FILE_MACHINE values, as IsWow64Process2 reports the native one.
    assert_eq!(architecture(0x8664), Some(Architecture::X64));
    assert_eq!(architecture(0x014C), Some(Architecture::X86));
    assert_eq!(architecture(0x01C4), Some(Architecture::Arm));
    assert_eq!(architecture(0xAA64), Some(Architecture::Arm64));
    // Unknown machines, and the GetNativeSystemInfo values this replaced.
    for unknown in [0, 5, 9, 12, 0x0200, 0xFFFF] {
        assert_eq!(architecture(unknown), None);
    }
}

#[test]
fn user_interactive_needs_a_visible_window_station_when_read() {
    assert!(user_interactive(None));
    assert!(user_interactive(Some(1)));
    assert!(user_interactive(Some(3)));
    assert!(!user_interactive(Some(0)));
    assert!(!user_interactive(Some(2)));
}

/// A scripted `GetSystemFirmwareTable`: the size it reports, the count the
/// read returns, and the last error for each call.
fn firmware(
    size: u32,
    read: u32,
    errors: (u32, u32),
) -> (Result<Vec<u8>, SmbiosUnavailable>, Vec<usize>) {
    let mut calls = Vec::new();
    let result = read_firmware_table(|buffer| {
        calls.push(buffer.len());
        if buffer.is_empty() {
            (size, errors.0)
        } else {
            buffer.fill(0xAB);
            (read, errors.1)
        }
    });
    (result, calls)
}

#[test]
fn firmware_table_reads_refuse_bad_sizes_and_short_reads() {
    // Zero size: the size query's error.
    assert_eq!(
        firmware(0, 0, (1, 0)),
        (Err(SmbiosUnavailable { error: Some(1) }), vec![0])
    );
    // Out of range: no error, and no read.
    for size in [7, MAX_SMBIOS_BYTES as u32 + 1] {
        assert_eq!(
            firmware(size, size, (5, 0)),
            (Err(SmbiosUnavailable { error: None }), vec![0])
        );
    }
    // A read that returns another count: the read's error.
    assert_eq!(
        firmware(64, 63, (0, 122)),
        (Err(SmbiosUnavailable { error: Some(122) }), vec![0, 64])
    );
    assert_eq!(
        firmware(64, 65, (0, 0)),
        (Err(SmbiosUnavailable { error: Some(0) }), vec![0, 64])
    );
    // The bounds themselves are read.
    for size in [8, MAX_SMBIOS_BYTES as u32] {
        let (result, calls) = firmware(size, size, (0, 0));
        assert_eq!(result.map(|table| table.len()), Ok(size as usize));
        assert_eq!(calls, vec![0, size as usize]);
    }
}

#[test]
fn dos_targets_take_the_first_non_empty_string_within_the_count() {
    let buffer: Vec<u16> = "\\Device\\inpoutx64\0\0".encode_utf16().collect();
    let count = buffer.len() as u32;
    assert_eq!(
        first_dos_target(&buffer, count).as_deref(),
        Some(r"\Device\inpoutx64")
    );
    // Nothing written (the call failed), a count past the buffer, an empty
    // first string, or no terminator within the count.
    assert_eq!(first_dos_target(&buffer, 0), None);
    assert_eq!(first_dos_target(&buffer, count + 1), None);
    assert_eq!(first_dos_target(&[0, 0x41, 0], 3), None);
    assert_eq!(first_dos_target(&buffer, 5), None);
}

#[test]
fn final_paths_match_the_expected_drive_path_only() {
    let expected = r"C:\Windows\System32\Drivers\inpoutx64.sys";
    assert!(final_path_matches(
        r"\\?\C:\Windows\System32\drivers\inpoutx64.sys",
        expected
    ));
    assert!(!final_path_matches(expected, expected));
    assert!(!final_path_matches(
        r"\\?\D:\Windows\System32\drivers\inpoutx64.sys",
        expected
    ));
    assert!(!final_path_matches(
        r"\\?\UNC\C:\Windows\System32\drivers\inpoutx64.sys",
        r"UNC\C:\Windows\System32\drivers\inpoutx64.sys"
    ));
    // Only ASCII letters fold.
    assert!(!final_path_matches(
        r"\\?\C:\WİNDOWS\x.sys",
        r"C:\Windows\x.sys"
    ));
}

// -------------------------------------------------------------- fixtures

/// A private fixture tree under the user's temporary directory, removed on
/// drop. Its path is canonical (long names, no `\\?\`), as the Windows
/// directory is.
struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "openblade-fan-stop-pin-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let base = fs::canonicalize(std::env::temp_dir()).expect("temporary directory");
        let base = base
            .to_str()
            .and_then(|path| path.strip_prefix(r"\\?\"))
            .expect("drive temporary directory")
            .to_owned();
        let root = Path::new(&base).join(name);
        let _ = fs::remove_dir_all(&root);
        fs::create_dir(&root).expect("fixture root");
        Self { root }
    }

    /// `<root>\<windows>` with the driver file holding `content`.
    fn windows(&self, windows: &str, content: &[u8]) -> String {
        let directory = self.root.join(windows);
        let file = directory.join(DRIVER_RELATIVE_PATH);
        fs::create_dir_all(file.parent().expect("driver directory")).expect("driver directory");
        fs::write(&file, content).expect("driver file");
        directory.to_str().expect("UTF-8 fixture").to_owned()
    }

    fn junction(&self, link: &Path, target: &Path) {
        let status = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .expect("mklink");
        assert!(status.status.success(), "junction: {status:?}");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Junctions are removed as links; their targets stay in the tree.
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn driver_bytes(length: usize, seed: u8) -> Vec<u8> {
    (0..length).map(|index| (index as u8) ^ seed).collect()
}

fn review_of(content: &[u8]) -> DriverReview {
    DriverReview {
        bytes: content.len() as u64,
        sha256: Box::leak(sha256_hex(content).into_boxed_str()),
    }
}

fn expected(windows: &str) -> String {
    format!(r"{windows}\{DRIVER_RELATIVE_PATH}")
}

fn refused(refusal: PinRefusal) -> Result<(), PinFailure> {
    Err(PinFailure::Refused(refusal))
}

fn pinned(windows: &str, metadata: Option<&str>, review: &DriverReview) -> Result<(), PinFailure> {
    pin_reviewed(windows, metadata, review).map(drop)
}

// ------------------------------------------------------------------- pin

#[test]
fn the_reviewed_file_is_pinned_and_held_share_read() {
    let fixture = Fixture::new();
    let content = driver_bytes(4096, 0x5A);
    let windows = fixture.windows("Windows", &content);
    let path = expected(&windows);
    // Managed compares the metadata path without case.
    let pin = pin_reviewed(
        &windows,
        Some(&path.to_ascii_uppercase()),
        &review_of(&content),
    )
    .expect("pin");
    assert!(pin.is_held());
    assert_eq!(pin.path(), path);
    assert_eq!(pin.bytes(), Ok(4096));

    // Readers share; writers and deleters do not while the pin is held.
    assert_eq!(fs::read(&path).expect("shared read"), content);
    let sharing = Some(32); // ERROR_SHARING_VIOLATION
    assert_eq!(
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .map(drop)
            .map_err(|error| error.raw_os_error()),
        Err(sharing)
    );
    assert_eq!(
        fs::remove_file(&path).map_err(|error| error.raw_os_error()),
        Err(sharing)
    );
    let moved = format!("{path}.moved");
    assert_eq!(
        fs::rename(&path, &moved).map_err(|error| error.raw_os_error()),
        Err(sharing)
    );
    drop(pin);
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("released pin");
}

#[test]
fn the_path_rule_runs_before_any_file_read() {
    let fixture = Fixture::new();
    let content = driver_bytes(64, 1);
    let review = review_of(&content);
    let windows = fixture.windows("Windows", &content);
    let other = fixture.windows("Other", &content);
    let unavailable = refused(PinRefusal::PathUnavailable);
    // No admitted path, another file, or a relative Windows directory.
    assert_eq!(pinned(&windows, None, &review), unavailable);
    assert_eq!(
        pinned(&windows, Some(&expected(&other)), &review),
        unavailable
    );
    assert_eq!(
        pinned("Windows", Some(DRIVER_RELATIVE_PATH), &review),
        unavailable
    );
    // A missing directory is still refused by the path rule first.
    let missing = fixture.root.join("Missing");
    let missing = missing.to_str().expect("UTF-8");
    assert_eq!(
        pinned(missing, Some(&expected(&other)), &review),
        unavailable
    );
    // With the path admitted, a missing file is a read failure.
    assert_eq!(
        pinned(missing, Some(&expected(missing)), &review),
        Err(PinFailure::Read(SourceError::win32(3)))
    );
}

#[test]
fn the_held_length_and_digest_must_be_the_reviewed_ones() {
    let fixture = Fixture::new();
    let content = driver_bytes(256, 7);
    let review = review_of(&content);
    let differs = refused(PinRefusal::ContentDiffers);

    let shorter = fixture.windows("Shorter", &content[..255]);
    assert_eq!(
        pinned(&shorter, Some(&expected(&shorter)), &review),
        differs
    );
    let mut longer_content = content.clone();
    longer_content.push(0);
    let longer = fixture.windows("Longer", &longer_content);
    assert_eq!(pinned(&longer, Some(&expected(&longer)), &review), differs);
    let mut changed = content.clone();
    changed[128] ^= 1;
    let same_length = fixture.windows("SameLength", &changed);
    assert_eq!(
        pinned(&same_length, Some(&expected(&same_length)), &review),
        differs
    );
    // The production review is the InpOut driver's: a fixture file is not.
    let windows = fixture.windows("Windows", &content);
    assert_eq!(
        pin_driver_file(&windows, Some(&expected(&windows))).map(drop),
        differs
    );
    let sized = driver_bytes(INPOUT_DRIVER.bytes as usize, 3);
    let inpout_length = fixture.windows("InpOutLength", &sized);
    assert_eq!(
        pin_driver_file(&inpout_length, Some(&expected(&inpout_length))).map(drop),
        differs
    );
}

#[test]
fn a_junction_at_any_component_is_refused() {
    let fixture = Fixture::new();
    let content = driver_bytes(64, 9);
    let review = review_of(&content);
    let real = fixture.windows("Real", &content);
    let unavailable = refused(PinRefusal::PathUnavailable);

    // The Windows directory itself.
    let link = fixture.root.join("Linked");
    fixture.junction(&link, Path::new(&real));
    let linked = link.to_str().expect("UTF-8");
    assert_eq!(
        pinned(linked, Some(&expected(linked)), &review),
        unavailable
    );

    // An intermediate component (System32) under a real directory.
    let parent = fixture.root.join("Intermediate");
    fs::create_dir(&parent).expect("intermediate");
    fixture.junction(&parent.join("System32"), &Path::new(&real).join("System32"));
    let intermediate = parent.to_str().expect("UTF-8");
    assert_eq!(
        pinned(intermediate, Some(&expected(intermediate)), &review),
        unavailable
    );

    // The real tree pins.
    assert_eq!(pinned(&real, Some(&expected(&real)), &review), Ok(()));
}

#[test]
fn a_leaf_symbolic_link_is_refused_where_links_can_be_made() {
    let fixture = Fixture::new();
    let content = driver_bytes(64, 11);
    let review = review_of(&content);
    let real = fixture.windows("Real", &content);
    let windows = fixture.windows("Windows", &content);
    let leaf = expected(&windows);
    fs::remove_file(&leaf).expect("replace leaf");
    match std::os::windows::fs::symlink_file(expected(&real), &leaf) {
        Ok(()) => assert_eq!(
            pinned(&windows, Some(&leaf), &review),
            refused(PinRefusal::PathUnavailable)
        ),
        // Creating links needs Developer Mode or the privilege.
        Err(error) => assert_eq!(error.raw_os_error(), Some(1314), "{error}"),
    }
}

#[test]
fn a_directory_or_directory_junction_at_the_leaf_is_never_pinned() {
    let fixture = Fixture::new();
    let content = driver_bytes(64, 13);
    let review = review_of(&content);
    // A plain directory passes the component walk; opening it as a file is
    // denied (ERROR_ACCESS_DENIED).
    let windows = fixture.windows("Windows", &content);
    let leaf = expected(&windows);
    fs::remove_file(&leaf).expect("replace leaf");
    fs::create_dir(&leaf).expect("leaf directory");
    assert_eq!(
        pinned(&windows, Some(&leaf), &review),
        Err(PinFailure::Read(SourceError::win32(5)))
    );
    // A junction at the leaf is refused by the component walk, before the
    // open would be denied.
    let linked = fixture.windows("Linked", &content);
    let leaf = expected(&linked);
    fs::remove_file(&leaf).expect("replace leaf");
    fixture.junction(Path::new(&leaf), Path::new(&windows));
    assert_eq!(
        pinned(&linked, Some(&leaf), &review),
        refused(PinRefusal::PathUnavailable)
    );
}

#[test]
fn a_non_canonical_windows_directory_is_refused_by_its_final_path() {
    let fixture = Fixture::new();
    let content = driver_bytes(64, 15);
    let review = review_of(&content);
    let windows = fixture.windows("Windows", &content);
    fs::create_dir(fixture.root.join("x")).expect("dot-dot base");
    let root = fixture.root.to_str().expect("UTF-8");
    // Each names the real file through plain directories only, but the held
    // handle's final path is the canonical one.
    for spelling in [format!(r"{root}\x\..\Windows"), format!(r"{root}\Windows.")] {
        let path = expected(&spelling);
        assert_eq!(fs::read(&path).expect("same file"), content);
        assert_eq!(
            pinned(&spelling, Some(&path), &review),
            refused(PinRefusal::PathUnavailable),
            "{spelling}"
        );
    }
    assert_eq!(pinned(&windows, Some(&expected(&windows)), &review), Ok(()));
}

#[test]
fn each_component_is_checked_for_its_own_reparse_point() {
    let fixture = Fixture::new();
    let real = fixture.windows("Real", b"x");
    assert_eq!(components_admitted(Path::new(&expected(&real))), Ok(true));
    let link = fixture.root.join("Linked");
    fixture.junction(&link, Path::new(&real));
    let linked = expected(link.to_str().expect("UTF-8"));
    assert_eq!(components_admitted(Path::new(&linked)), Ok(false));
    // A junction deeper in the path, under a real directory.
    let parent = fixture.root.join("Deeper");
    fs::create_dir(&parent).expect("deeper");
    fixture.junction(&parent.join("System32"), &Path::new(&real).join("System32"));
    let deeper = expected(parent.to_str().expect("UTF-8"));
    assert_eq!(components_admitted(Path::new(&deeper)), Ok(false));
    assert_eq!(
        components_admitted(&fixture.root.join("missing").join("x.sys")),
        Err(SourceError::win32(3))
    );
}

#[test]
fn the_held_handle_must_be_a_regular_file_at_the_expected_final_path() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    let real = fixture.windows("Real", b"x");
    let real_leaf = expected(&real);
    let file = File::open(&real_leaf).expect("real");
    assert_eq!(held_file_admitted(&file, &real_leaf), Ok(true));
    // Opened through a junction, the handle's final path is the target's.
    let link = fixture.root.join("Linked");
    fixture.junction(&link, Path::new(&real));
    let linked_leaf = expected(link.to_str().expect("UTF-8"));
    let through = File::open(&linked_leaf).expect("through junction");
    assert_eq!(held_file_admitted(&through, &linked_leaf), Ok(false));
    // The right file named by another expected path.
    assert_eq!(held_file_admitted(&file, &linked_leaf), Ok(false));
    // A directory handle at the expected path.
    let directory = Path::new(&real).join("System32");
    let handle = fs::OpenOptions::new()
        .read(true)
        .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
        .open(&directory)
        .expect("directory handle");
    assert_eq!(
        held_file_admitted(&handle, directory.to_str().expect("UTF-8")),
        Ok(false)
    );
}

// ------------------------------------------------------- driver file reads

#[test]
fn driver_content_is_hashed_only_at_the_reviewed_length() {
    let fixture = Fixture::new();
    let readers = WindowsAdmissionReaders;
    let short = fixture.windows("Short", &driver_bytes(100, 1));
    assert_eq!(
        readers
            .content(&expected(&short))
            .map(|c| (c.bytes, c.sha256)),
        Ok((100, None))
    );
    let sized = driver_bytes(INPOUT_DRIVER.bytes as usize, 2);
    let reviewed_length = fixture.windows("Sized", &sized);
    assert_eq!(
        readers
            .content(&expected(&reviewed_length))
            .map(|c| (c.bytes, c.sha256)),
        Ok((INPOUT_DRIVER.bytes, Some(sha256_hex(&sized))))
    );
    let missing = fixture.root.join("missing.sys");
    assert_eq!(
        readers.content(missing.to_str().expect("UTF-8")),
        Err(SourceError::win32(2))
    );
}

#[test]
fn the_reparse_attribute_is_the_files_own() {
    let fixture = Fixture::new();
    let readers = WindowsAdmissionReaders;
    let real = fixture.windows("Real", b"x");
    assert_eq!(readers.is_reparse_point(&expected(&real)), Ok(false));
    let link = fixture.root.join("Linked");
    fixture.junction(&link, Path::new(&real));
    let linked = link.to_str().expect("UTF-8");
    assert_eq!(readers.is_reparse_point(linked), Ok(true));
    // A file under the junction is not itself a reparse point; the pin's
    // component walk is what refuses it.
    assert_eq!(readers.is_reparse_point(&expected(linked)), Ok(false));
    let missing = fixture.root.join("missing.sys");
    assert_eq!(
        readers.is_reparse_point(missing.to_str().expect("UTF-8")),
        Err(SourceError::win32(2))
    );
}
