//! The eight reviewed one-shot laptop-control setters exist only behind the
//! protocol crate's `laptop-control-setters` feature, which only the host's
//! `service-one-shot-laptop-controls-v1` composition enables. As the
//! lighting and Driver-mode guards do, this textual allowlist fails when
//! non-test source names the setter outside its codec and the one write
//! recipe, builds a one-shot job outside its one owner, or changes the
//! commands the codec builds, so each change is reviewed against the
//! fixture's commands for exact RZ09-0581. It does not see a name reached
//! through a glob import or a macro.
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The only non-test files that may name the setter: its codec and the
/// one-shot recipe (`Reader::apply_one_shot`).
const SETTER_USERS: &[&str] = &[
    "rust/crates/openblade-protocol/src/laptop_control.rs",
    "tools/openblade-windows-host/src/discovery/hid_lease/performance/one_shot.rs",
];

/// The only non-test file that may build a one-shot job, and so ask the
/// recipe for a setter or a getter: the Service's
/// `applyOneShotLaptopControl` runtime. The recipe's module defines the
/// constructors.
const JOB_USERS: &[&str] =
    &["tools/openblade-windows-host/src/windows/scm/installed/one_shot_mutation.rs"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Test modules by this repository's naming, as the other guards read them.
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

/// Whether `text` names `ident` as a whole identifier.
fn names(text: &str, ident: &str) -> bool {
    text.match_indices(ident).any(|(at, _)| {
        !text[at + ident.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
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

#[test]
fn no_non_test_source_names_the_one_shot_setter_or_builds_a_job_elsewhere() {
    let root = root();
    let mut files = Vec::new();
    sources(&root.join("tools/openblade-windows-host/src"), &mut files);
    for entry in fs::read_dir(root.join("rust/crates")).unwrap() {
        let krate = entry.unwrap().path();
        if krate.file_name().unwrap() != "openblade-ffi" && krate.join("src").is_dir() {
            sources(&krate.join("src"), &mut files);
        }
    }
    let mut setter_users = Vec::new();
    let mut job_users = Vec::new();
    for file in &files {
        let text = fs::read_to_string(file).unwrap();
        let name = file
            .strip_prefix(&root)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        assert!(
            !text.contains("LaptopControlSet as "),
            "{name} renames the setter"
        );
        assert!(!text.contains("OneShotJob as "), "{name} renames the job");
        if names(&text, "LaptopControlSet") {
            setter_users.push(name.clone());
        }
        if ["OneShotJob::write(", "OneShotJob::read("]
            .iter()
            .any(|built| text.contains(built))
        {
            job_users.push(name);
        }
    }
    setter_users.sort();
    assert_eq!(setter_users, SETTER_USERS);
    job_users.sort();
    assert_eq!(job_users, JOB_USERS);
}

/// The codec builds the three queries and the eight setters from fixed
/// tables, one builder each, and the setter type exists only with
/// `laptop-control-setters` or in the module's tests. The tables' bytes are
/// pinned to the managed fixture by the codec's own tests.
#[test]
fn the_codec_builds_only_the_reviewed_commands_behind_its_feature() {
    let codec =
        fs::read_to_string(root().join("rust/crates/openblade-protocol/src/laptop_control.rs"))
            .unwrap();
    for row in [
        "Self::StartupAnimation => (0x0F, 0x98, &[0x00], 1),",
        "Self::FunctionKeyPrimary => (0x02, 0x86, &[0x01, 0x00], 2),",
        "Self::GamingMode => (0x00, 0x88, &[0x00, 0x00, 0x00, 0x00], 4),",
        "Setting::StartupAnimation(true) => (0x0F, 0x18, &[0x00, 0x00], &[0x00, 0x00]),",
        "Setting::StartupAnimation(false) => (0x0F, 0x18, &[0x00, 0x01], &[0x00, 0x01]),",
        "(0x02, 0x06, &[0x01, 0x00], &[0x01, 0x00])",
        "(0x02, 0x06, &[0x01, 0x01], &[0x01, 0x01])",
        "Setting::GamingMode(true) => (0x00, 0x08, &[0x01, 0x00, 0x00, 0x00], GAMING_ACK),",
        "Setting::GamingMode(false) => (0x00, 0x08, &[0x00, 0x00, 0x00, 0x00], GAMING_ACK),",
        "(0x18, 0x04, &[0x00, 0x02, 0x01], &[0x00, 0x02, 0x01])",
        "(0x18, 0x04, &[0x00, 0x02, 0x00], &[0x00, 0x02, 0x00])",
    ] {
        assert_eq!(codec.matches(row).count(), 1, "{row}");
    }
    assert_eq!(codec.matches("RazerReport::create(").count(), 2);
    assert!(codec.contains("RazerReport::create(transaction, class, command, arguments)"));
    assert!(codec.contains("RazerReport::create(transaction, class, command, payload)"));
    let gate = "#[cfg(any(test, feature = \"laptop-control-setters\"))]\n";
    assert_eq!(codec.matches(gate).count(), 2);
    assert!(codec.contains(&format!("{gate}pub struct LaptopControlSet {{")));
    assert!(codec.contains(&format!("{gate}impl LaptopControlSet {{")));
    let tests = codec.split("#[cfg(test)]").skip(1).collect::<Vec<_>>();
    assert_eq!(tests, ["\nmod tests;\n"]);
}

/// Only the host's one-shot composition enables the setters.
#[test]
fn only_the_one_shot_composition_enables_the_setters() {
    let root = root();
    let protocol =
        fs::read_to_string(root.join("rust/crates/openblade-protocol/Cargo.toml")).unwrap();
    assert!(protocol.contains("\nlaptop-control-setters = []\n"));
    let host = fs::read_to_string(root.join("tools/openblade-windows-host/Cargo.toml")).unwrap();
    let enabling = host
        .lines()
        .filter(|line| line.contains("laptop-control-setters"))
        .collect::<Vec<_>>();
    assert_eq!(enabling.len(), 1, "{enabling:?}");
    assert!(enabling[0].starts_with("service-one-shot-laptop-controls-v1 = ["));
}
