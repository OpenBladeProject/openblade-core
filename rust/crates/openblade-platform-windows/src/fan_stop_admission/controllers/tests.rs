//! The Controllers stage's classification over scripted enumerations. No
//! test reads the process list or SCM.

use super::{ServiceRow, classify, controller_service, known_controller_process, process_name};
use openblade_domain::fan_stop::admission::capture::Controllers;

fn process(pid: u32, name: &str) -> (u32, String) {
    (pid, name.to_owned())
}

fn service(name: &str, display_name: &str, state: u32) -> ServiceRow {
    ServiceRow {
        name: name.to_owned(),
        display_name: display_name.to_owned(),
        state,
    }
}

const STOPPED: u32 = 1;
const RUNNING: u32 = 4;
const PAUSED: u32 = 7;

#[test]
fn an_idle_host_detects_nothing_and_records_the_writer() {
    let controllers = classify(
        &[
            process(4, "System"),
            process(42, "OpenBlade.Service"),
            process(77, "explorer"),
        ],
        &[
            service("OpenBlade", "OpenBlade", RUNNING),
            service("RazerSynapseService", "Razer Synapse Service", STOPPED),
        ],
    );
    assert_eq!(
        controllers,
        Controllers {
            detected: Vec::new(),
            open_blade_status: Some(RUNNING),
            writer_pids: vec![42],
        }
    );
}

#[test]
fn controllers_are_listed_in_enumeration_order_without_merging() {
    let controllers = classify(
        &[
            process(10, "RazerAppEngine"),
            process(11, "openblade.service"),
            process(12, "RGS"),
            process(13, "razerappengine"),
            process(14, "OpenBlade.Service"),
        ],
        &[
            service("RGS", "Razer Gaming Services Updater", PAUSED),
            service("Chroma", "Razer Chroma SDK Server", 3),
            service("Other", "RGS", RUNNING),
        ],
    );
    assert_eq!(
        controllers.detected,
        ["RazerAppEngine", "RGS", "razerappengine", "RGS", "Chroma"]
    );
    assert_eq!(controllers.writer_pids, [11, 14]);
    // OpenBlade is not registered.
    assert_eq!(controllers.open_blade_status, None);
}

#[test]
fn every_service_state_but_stopped_is_detected() {
    for state in 1..=7 {
        let controllers = classify(&[], &[service("RazerSynapseService", "x", state)]);
        assert_eq!(controllers.detected.is_empty(), state == STOPPED, "{state}");
    }
}

#[test]
fn the_openblade_service_status_is_recorded_in_any_state() {
    for state in 1..=7 {
        let controllers = classify(&[], &[service("openblade", "OpenBlade", state)]);
        assert_eq!(controllers.open_blade_status, Some(state));
        assert!(controllers.detected.is_empty());
    }
}

#[test]
fn aliases_follow_managed_lists() {
    for name in [
        "RazerAppEngine",
        "razerwdl",
        "GameManagerService3",
        "razer_elevation_service",
        "RGS",
        "Razer Synapse Service",
        "RAZERSYNAPSESERVICE",
    ] {
        assert!(known_controller_process(name), "{name}");
    }
    for name in ["RazerAppEngine.exe", "Razer", "OpenBlade.Service", ""] {
        assert!(!known_controller_process(name), "{name}");
    }
    // RGS is an internal key name only, never a display name.
    assert!(controller_service("rgs", "Anything"));
    assert!(!controller_service("Anything", "RGS"));
    assert!(controller_service("Anything", "razer chroma stream server"));
    // Process-only names are not service aliases.
    assert!(!controller_service("RazerAppEngine", "razerwdl"));
}

fn image(text: &str) -> [u16; 260] {
    let mut units = [0u16; 260];
    for (unit, value) in units.iter_mut().zip(text.encode_utf16()) {
        *unit = value;
    }
    units
}

#[test]
fn process_names_drop_one_exe_extension_as_managed() {
    assert_eq!(process_name(&image("RazerAppEngine.exe")), "RazerAppEngine");
    assert_eq!(process_name(&image("RazerAppEngine.EXE")), "RazerAppEngine");
    assert_eq!(process_name(&image("tool.exe.exe")), "tool.exe");
    assert_eq!(process_name(&image("Registry")), "Registry");
    assert_eq!(process_name(&image("service.dll")), "service.dll");
    assert_eq!(process_name(&image(".exe")), "");
    assert_eq!(process_name(&image("exe")), "exe");
    assert_eq!(process_name(&image(r"C:\dir\RGS.exe")), "RGS");
    assert_eq!(process_name(&image("[System Process]")), "[System Process]");
    // A full buffer without a terminator keeps every unit.
    assert_eq!(process_name(&[0x41; 4]), "AAAA");
    assert_eq!(process_name(&[0x52, 0xD800, 0]), "R\u{FFFD}");
}

#[test]
fn controller_names_compare_as_managed_records() {
    use crate::fan_stop_admission::vectors::{boolean, rows, text};
    for row in rows("processes") {
        assert_eq!(
            known_controller_process(text(&row, "process")),
            boolean(&row, "known"),
            "{}",
            text(&row, "name")
        );
    }
    for row in rows("services") {
        assert_eq!(
            controller_service(text(&row, "service"), text(&row, "display")),
            boolean(&row, "matches"),
            "{}",
            text(&row, "name")
        );
    }
}
