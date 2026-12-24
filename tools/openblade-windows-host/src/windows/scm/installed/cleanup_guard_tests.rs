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

/// The names of the seam the tests replace, and the only non-test files that
/// may name each: what the loaded origin and Windows read, and the capture
/// over them.
const SEAM: [(&str, &[&str]); 3] = [
    (
        "TrustedOrigin",
        &[
            "loaded_origin.rs",
            "mailbox_read.rs",
            "origin_trust.rs",
            "thermal_native.rs",
        ],
    ),
    ("CleanupSuppliers", &["thermal_native.rs"]),
    ("capture_over", &["thermal_native.rs"]),
];

/// Production's own side of that seam, which no test runs, whole: each is one
/// delegation to what the tests do run, in its own trust form.
const DELEGATIONS: [(&str, &str); 5] = [
    (
        "windows/scm/installed/thermal_native.rs",
        "    pub(super) fn capture(
        origin: Arc<Origin>,
        custody: Arc<dyn ReadCustody>,
        scope: CleanupScope,
    ) -> io::Result<Arc<Self>> {
        Self::capture_over(origin, custody, scope, Box::new(WindowsSuppliers::native()))
    }
",
    ),
    (
        "windows/scm/installed/mailbox_read.rs",
        "    fn authorize_owned_stop(&self) -> Option<ReadAdmission> {
        owned_stop_admission(&self.state, self.origin.as_ref(), self.proof)
    }
",
    ),
    (
        "windows/scm/installed/mailbox_read.rs",
        "    fn authorize_cleanup(&self, scope: CleanupScope) -> Option<ReadAdmission> {
        cleanup_admission(&self.state, self.origin.as_ref(), scope, self.proof)
    }
",
    ),
    (
        "loaded_origin.rs",
        "    pub(crate) fn verify_owned_stop(&self) -> io::Result<()> {
        self.verify_as(Trust::OwnedStop)
    }
",
    ),
    (
        "loaded_origin.rs",
        "    pub(crate) fn owned_stop_committed(&self) -> io::Result<bool> {
        self.committed_as(Trust::OwnedStop)
    }
",
    ),
];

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

/// The non-test files that name any of `idents`, by path.
fn naming(idents: &[&str]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    sources(&host(), &mut files);
    files.retain(|file| {
        let text = fs::read_to_string(file).unwrap();
        idents.iter().any(|ident| names(&text, ident))
    });
    files
}
fn file_names(files: &[PathBuf]) -> Vec<&str> {
    let mut names: Vec<_> = files
        .iter()
        .map(|file| file.file_name().unwrap().to_str().unwrap())
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn only_the_reviewed_permits_hold_the_cleanup_admission() {
    let installed = host().join("windows/scm/installed");
    let holders = naming(&NAMES);
    for file in &holders {
        assert_eq!(
            file.parent().unwrap(),
            installed,
            "{} names the cleanup admission outside the installed Service",
            file.display()
        );
    }
    assert_eq!(file_names(&holders), HOLDERS);
    // The scan reads the permits it pins.
    let lighting = fs::read_to_string(installed.join("lighting_mutation.rs")).unwrap();
    assert!(lighting.contains("struct StandbyPermit {\n    cleanup: Arc<dyn Cleanup>,"));
}

/// The rigs run the cleanup admission over scripted evidence, so what they
/// leave out stays this small: a check added to production's side, or
/// evidence from anywhere but the loaded origin and Windows, needs a review.
#[test]
fn production_only_delegates_to_the_cleanup_admission_the_tests_run() {
    for (ident, users) in SEAM {
        assert_eq!(file_names(&naming(&[ident])), users, "{ident}");
    }
    for (file, delegation) in DELEGATIONS {
        let text = fs::read_to_string(host().join(file)).unwrap();
        assert_eq!(text.matches(delegation).count(), 1, "{file}: {delegation}");
    }
}
