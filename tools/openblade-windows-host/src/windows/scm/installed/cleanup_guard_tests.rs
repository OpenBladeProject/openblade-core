//! The Service's cleanup admission (`Cleanup`, `CleanupGuard`) needs no
//! signed-in console user, so only its five reviewed permits may hold one
//! (`thermal_mutation.rs`). This textual allowlist fails when non-test
//! source names the admission outside the files that define, capture or hold
//! it, so a new holder is reviewed with its fixed authority. It does not see
//! a name reached through a glob import, an alias or a macro.
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The only non-test files that may name the admission: the trait and its
/// factory (`thermal_mutation.rs`), the guard the Service captures
/// (`thermal_native.rs`), and the five permits that hold it: the keyboard's
/// Normal release, the owned fan handback, owned Stop's read-only look at an
/// interrupted fan change, the owned HyperBoost exit and the standby lighting
/// Off.
const HOLDERS: &[&str] = &[
    "driver_mode_owner.rs",
    "fan_mutation.rs",
    "fan_settlement.rs",
    "hyperboost_cleanup.rs",
    "lighting_mutation.rs",
    "thermal_mutation.rs",
    "thermal_native.rs",
];

/// The admission's names, whole.
const NAMES: [&str; 2] = ["dyn Cleanup", "CleanupGuard"];

fn host() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// Test modules by this repository's naming, as the lighting guard reads
/// them.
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

/// Whether `text` names `ident` as a whole identifier (`CleanupScope` is
/// another type).
fn names(text: &str, ident: &str) -> bool {
    text.match_indices(ident).any(|(at, _)| {
        !text[at + ident.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
    })
}

#[test]
fn only_the_reviewed_permits_hold_the_cleanup_admission() {
    let installed = host().join("windows/scm/installed");
    let mut files = Vec::new();
    sources(&host(), &mut files);
    let mut naming: Vec<String> = files
        .iter()
        .filter(|file| {
            let text = fs::read_to_string(file).unwrap();
            NAMES.iter().any(|name| names(&text, name))
        })
        .map(|file| {
            assert_eq!(
                file.parent().unwrap(),
                installed,
                "{} names the cleanup admission outside the installed Service",
                file.display()
            );
            file.file_name().unwrap().to_str().unwrap().to_owned()
        })
        .collect();
    naming.sort();
    assert_eq!(naming, HOLDERS);
    // The scan reads the permits it pins.
    let lighting = fs::read_to_string(installed.join("lighting_mutation.rs")).unwrap();
    assert!(lighting.contains("struct StandbyPermit {\n    cleanup: Arc<dyn Cleanup>,"));
}
