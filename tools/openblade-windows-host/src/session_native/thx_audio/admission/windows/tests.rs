//! The production observations that can run on any Windows machine without
//! changing it: the pure parsers, and the shared Toolhelp walk, which takes a
//! read-only snapshot. SetupAPI, SCM and the component file stay behind
//! `Host` and are covered by the scripted host in `admission::tests`.
use super::{
    Fault, hardware_ids, image_of, is_competing, normalize_service_binary, parent_of, process_name,
    process_names, relevant, runs_from, terminated,
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
fn a_process_name_drops_only_a_final_exe_and_stops_at_its_terminator() {
    let mut image = wide("RazerAppEngine.EXE");
    image.extend([0, u16::from(b'x')]);
    assert_eq!(process_name(&image), "RazerAppEngine");
    assert_eq!(
        process_name(&wide("thxsahelper.exe.bak")),
        "thxsahelper.exe.bak"
    );
    assert_eq!(process_name(&wide("System")), "System");
    assert_eq!(process_name(&[0; 4]), "");
}

/// The walk this admission depends on completes on a real machine: the
/// regression of ending on `ERROR_NO_MORE_ITEMS`, which Toolhelp never
/// reports, made every admitted host fault here.
#[test]
fn the_process_walk_completes_and_names_this_process() {
    let own = std::env::current_exe().unwrap();
    let stem = own.file_stem().unwrap().to_str().unwrap();
    let names = process_names().unwrap();
    assert!(names.iter().any(|name| name.eq_ignore_ascii_case(stem)));
}

#[test]
fn this_process_has_a_toolhelp_parent_and_a_readable_image() {
    let own = std::process::id();
    assert!(parent_of(own).is_some_and(|parent| parent != 0 && parent != own));
    let image = image_of(own).unwrap();
    assert!(image.eq_ignore_ascii_case(&std::env::current_exe().unwrap().to_string_lossy()));
    assert_eq!(parent_of(0xFFFF_FFFC), None);
}

#[test]
fn a_terminated_string_has_exactly_one_terminator_at_its_end() {
    let mut text = wide("USB\\VID_1532&PID_02E0");
    text.push(0);
    assert_eq!(terminated(&text).unwrap(), "USB\\VID_1532&PID_02E0");
    for invalid in [&[0u16][..], &[], &[65, 0, 66, 0], &[65, 66]] {
        assert!(matches!(
            terminated(invalid),
            Err(Fault::Other("InvalidDataException"))
        ));
    }
}

#[test]
fn hardware_ids_are_a_terminated_list_without_early_terminators() {
    let bytes = |text: &str| -> Vec<u8> {
        wide(text)
            .iter()
            .flat_map(|unit| unit.to_le_bytes())
            .collect()
    };
    assert_eq!(
        hardware_ids(&bytes("A\0B\0\0"), 0x2012).unwrap(),
        ["A".to_owned(), "B".to_owned()]
    );
    assert!(hardware_ids(&bytes("\0\0"), 0x2012).unwrap().is_empty());
    for (value, kind) in [
        (bytes("A\0B\0\0"), 0x12),
        (bytes("A\0\0B\0\0"), 0x2012),
        (bytes("A\0B"), 0x2012),
        (vec![0, 0, 0], 0x2012),
    ] {
        assert!(hardware_ids(&value, kind).is_err());
    }
}

#[test]
fn a_service_command_line_yields_its_quoted_or_first_token() {
    assert_eq!(
        normalize_service_binary(r#"  "C:\Windows\System32\thx svc.exe" -k  "#),
        r"C:\Windows\System32\thx svc.exe"
    );
    assert_eq!(
        normalize_service_binary(r"C:\Windows\System32\thx.exe -k"),
        r"C:\Windows\System32\thx.exe"
    );
    assert_eq!(normalize_service_binary(r#""""#), "");
}

#[test]
fn only_thx_and_audio_bus_devnodes_are_relevant() {
    assert!(relevant(r"SWC\VEN_THX&AID_0001\1", &[]));
    // Managed `IsRelevant` compares the prefixes as `OrdinalIgnoreCase`.
    assert!(relevant(r"swc\Ven_Thx&AID_0001\1", &[]));
    assert!(!relevant("\u{17f}WC\\VEN_THX&AID_0001\\1", &[]));
    assert!(relevant(r"ROOT\X", &[r"INTELAUDIO\FUNC_01".to_owned()]));
    assert!(relevant(r"ROOT\X", &[r"IntelAudio\FUNC_01".to_owned()]));
    assert!(!relevant(
        r"USB\VID_1532&PID_02E0\1",
        &[r"USB\VID_1532".to_owned()]
    ));
}

#[test]
fn service_images_and_process_names_compare_as_ordinal_ignore_case() {
    const BINARY: &str = r"C:\Windows\System32\VSSrv.exe";
    assert!(runs_from(r"c:\windows\system32\vssrv.exe", BINARY));
    assert!(runs_from(
        r"C:\Windows\System32\..\System32\VSSrv.exe",
        BINARY
    ));
    // Neither a full case mapping nor a letter whose upper case is ASCII.
    assert!(!runs_from("C:\\Windows\\System32\\V\u{df}rv.exe", BINARY));
    assert!(!runs_from("c:\\w\u{131}ndows\\system32\\vssrv.ex", BINARY));
    assert!(is_competing("razerappengine"));
    assert!(is_competing("THXSAHELPER-DISCOVERY"));
    assert!(!is_competing("RazerAppEng\u{131}ne"));
    assert!(!is_competing("thx\u{17f}ahelper"));
    assert!(!is_competing("RazerAppEngine.exe"));
}
