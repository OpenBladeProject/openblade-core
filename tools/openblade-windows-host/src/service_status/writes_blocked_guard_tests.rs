//! `writesBlocked` is a presentation fact for the Tray and the Agents, never
//! write authority. This textual allowlist fails when non-test source names
//! the flag outside the files that fold it into a status or read it for an
//! Agent role, so a write path that starts to consult it is reviewed. It does
//! not see a name reached through a wire-JSON key alias or a macro; the
//! wire key is scanned too (`writesBlocked`).
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Non-test files that may name the flag, relative to `src`: the status that
/// folds it and its role views, the Agent roles that read a connected status,
/// the diagnostic export that prints it and the replay hosts, which build
/// their own JSON status.
const ALLOWED: &[&str] = &[
    "battery_runtime.rs",
    "battery_runtime/application.rs",
    "battery_runtime/lighting.rs",
    "battery_runtime/thermal.rs",
    "diagnostic_export/sections.rs",
    "fan_runtime.rs",
    "performance_runtime.rs",
    "runtime.rs",
    "service_status.rs",
    // Derives the flag again for the client's view.
    "service_status/client_view.rs",
    // Managed `IsBlade18FnInputAdmitted` admits no Fn-layer input from a
    // writes-blocked status; the flag only decides where Fn is assumed
    // released.
    "service_status/fn_input_reset.rs",
    "service_status/lighting_input.rs",
    "service_status/lighting_policy.rs",
    "service_status/microphone_mute.rs",
    "service_status/one_shot.rs",
    "service_status/performance_shortcut.rs",
    // Managed `PowerSourcePolicy.ProfileSource` selects no saved preferences
    // for an unnamed source from a writes-blocked status; the flag only
    // withholds them.
    "service_status/profile_power.rs",
    "service_status/thx_audio.rs",
    // The one derivation.
    "service_status/write_block.rs",
    "session_native/lighting/input/status.rs",
    "session_native/lighting/microphone/status.rs",
    // Managed selects no preset from a writes-blocked status and leaves the
    // choice to the Service.
    "session_native/performance_shortcut/status.rs",
    // Managed `ThxAudioAutomationCoordinator.Observe` applies no settings from a
    // writes-blocked status; the flag only withholds an automatic application.
    "session_native/thx_audio/automation/status.rs",
    "windows/scm/installed/mailbox_read.rs",
    "windows/scm/installed/status_source.rs",
    "windows/scm/installed/battery_mutation.rs",
];

fn is_test(path: &Path) -> bool {
    let name = path.file_name().unwrap().to_str().unwrap();
    name == "tests.rs"
        || name.ends_with("_tests.rs")
        || path.components().any(|part| {
            part.as_os_str()
                .to_str()
                .is_some_and(|part| part == "tests" || part.ends_with("_tests"))
        })
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") && !is_test(&path) {
            found.push(path);
        }
    }
}

/// Every non-test source file, by its path relative to `src`, in order.
pub(super) fn source_texts() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    let mut texts: Vec<_> = files
        .into_iter()
        .map(|path| {
            let relative = path.strip_prefix(&root).unwrap().to_str().unwrap();
            (
                relative.replace(std::path::MAIN_SEPARATOR, "/"),
                fs::read_to_string(&path).unwrap(),
            )
        })
        .collect();
    texts.sort();
    texts
}

#[test]
fn no_write_path_reads_writes_blocked() {
    let named: Vec<String> = source_texts()
        .into_iter()
        .filter(|(_, text)| text.contains("writes_blocked") || text.contains("writesBlocked"))
        .map(|(path, _)| path)
        .collect();
    let unreviewed: Vec<_> = named
        .iter()
        .filter(|name| !ALLOWED.contains(&name.as_str()))
        .collect();
    assert!(
        unreviewed.is_empty(),
        "writesBlocked is never write authority; review {unreviewed:?}"
    );
    // Every allowlisted file still names it, so a stale entry is removed.
    for allowed in ALLOWED {
        assert!(named.iter().any(|name| name == allowed), "stale: {allowed}");
    }
}
