//! The reviewed 03/03, 03/00 and 03/02 keyboard lighting setters, the 03/0B
//! matrix frame encoder and the 03/0A handshake setter exist only behind the
//! protocol crate's `lighting-setters` feature, which only the host's
//! `service-lighting-v1` composition enables. As the Driver-mode guard
//! (`device_mode_guard_tests`) does for 00/04, this textual allowlist fails
//! when non-test source names a setter outside its codec and the one lighting
//! recipe, builds a lighting job outside its one owner, or changes the
//! commands the codec builds, so each change is reviewed against the commands
//! admitted for exact RZ09-0581. It does not see a name reached through a
//! glob import or a macro.
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The only non-test files that may name a lighting setter: its codec, the
/// lighting recipe (`Reader::apply_lighting`), and the semantic admission,
/// which encodes each setter only to compare its bytes with the reviewed
/// manifest and never sends one (`lighting_admission`).
const SETTER_USERS: &[&str] = &[
    "rust/crates/openblade-protocol/src/lighting.rs",
    "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting.rs",
    "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting_admission.rs",
];

/// The only non-test files that may name the matrix frame encoder or the
/// 03/0A handshake setter: their codec, the Static renderer recipe
/// (`Reader::render` and `Reader::keepalive`), and the semantic admission,
/// which encodes the known answer and the projection fingerprint and builds
/// the handshake only to compare it with the oracle.
const MATRIX_SETTER_USERS: &[&str] = &[
    "rust/crates/openblade-protocol/src/lighting/matrix.rs",
    "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting/render.rs",
    "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting_admission.rs",
];

/// The matrix codec's setters, named whole.
const MATRIX_SETTERS: [&str; 2] = ["TransitionSet", "encode_feature_report"];

/// The only non-test files that may build a lighting job, and so ask the
/// recipe for a setter: the Service's `setLightingOverride` composition and
/// its brightness step, refresh change and standby Off. The recipe's module
/// defines the constructors.
const JOB_USERS: &[&str] = &[
    "tools/openblade-windows-host/src/windows/scm/installed/lighting_controls.rs",
    "tools/openblade-windows-host/src/windows/scm/installed/lighting_mutation.rs",
];

/// Every lighting job constructor that can reach a setter or a store.
const JOB_CONSTRUCTORS: [&str; 8] = [
    "LightingJob::write(",
    "LightingJob::store(",
    "LightingJob::unopened(",
    "LightingJob::resolution(",
    "LightingJob::render(",
    "LightingJob::keepalive(",
    "LightingJob::step(",
    "LightingJob::standby(",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Test modules by this repository's naming, as the Driver-mode guard reads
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

/// Whether `text` names `ident` as a whole identifier (`LightingSettings`
/// is another type).
fn names(text: &str, ident: &str) -> bool {
    text.match_indices(ident).any(|(at, _)| {
        !text[at + ident.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
    })
}

/// A file's production text: everything before its trailing test item (the
/// last `#[cfg(test)]` at column 0), so a test-only field, helper or module
/// declared earlier never hides the production code after it. It fails
/// closed: the stripped tail must be that one item, so production code placed
/// after the last test item is a failure and not an unscanned blind spot.
fn production(text: &str) -> &str {
    let Some((head, tail)) = text.rsplit_once("\n#[cfg(test)]\n") else {
        return text;
    };
    // The item's own attributes and body: its column-0 lines other than
    // attributes, closers and comments name it, and only one may.
    let items = tail
        .lines()
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with(|c: char| c.is_whitespace() || matches!(c, '}' | ')' | ']'))
                && !line.starts_with("#[")
                && !line.starts_with("//")
        })
        .count();
    assert_eq!(
        items, 1,
        "the text after the last #[cfg(test)] is not one test item"
    );
    head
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
fn no_non_test_source_names_a_lighting_setter_or_builds_a_job_elsewhere() {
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
    let mut matrix_users = Vec::new();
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
            !text.contains("LightingSet as "),
            "{name} renames the setter"
        );
        assert!(!text.contains("LightingJob as "), "{name} renames the job");
        if names(&text, "LightingSet") {
            setter_users.push(name.clone());
        }
        for setter in MATRIX_SETTERS {
            assert!(
                !text.contains(&format!("{setter} as ")),
                "{name} renames {setter}"
            );
        }
        if MATRIX_SETTERS.iter().any(|setter| names(&text, setter)) {
            matrix_users.push(name.clone());
        }
        if JOB_CONSTRUCTORS.iter().any(|built| text.contains(built)) {
            job_users.push(name);
        }
    }
    setter_users.sort();
    assert_eq!(setter_users, SETTER_USERS);
    matrix_users.sort();
    assert_eq!(matrix_users, MATRIX_SETTER_USERS);
    job_users.sort();
    assert_eq!(job_users, JOB_USERS);
}

/// The codec builds every report through one fixed-length builder, from the
/// reviewed class, queries and setter IDs, and the setters and their type
/// exist only with the `lighting-setters` feature or in the module's tests.
#[test]
fn the_lighting_codec_builds_only_the_reviewed_commands_behind_its_feature() {
    let codec =
        fs::read_to_string(root().join("rust/crates/openblade-protocol/src/lighting.rs")).unwrap();
    for constant in [
        "const CLASS: u8 = 0x03;",
        "const BRIGHTNESS_QUERY: u8 = 0x83;",
        "const LOGO_STATE_QUERY: u8 = 0x80;",
        "const LOGO_EFFECT_QUERY: u8 = 0x82;",
        "    const BRIGHTNESS: u8 = 0x03;",
        "    const LOGO_STATE: u8 = 0x00;",
        "    const LOGO_EFFECT: u8 = 0x02;",
    ] {
        assert_eq!(codec.matches(constant).count(), 1, "{constant}");
    }
    // One builder, from the class, and every caller of it: the three queries
    // and the setter constructor.
    assert_eq!(codec.matches("RazerReport::create(").count(), 1);
    assert!(codec.contains("    RazerReport::create(transaction, CLASS, id, arguments)\n"));
    let ids = |call: &str| {
        codec
            .match_indices(call)
            .map(|(at, found)| {
                let id = &codec[at + found.len()..];
                id[..id.find(',').unwrap()].to_owned()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids("report(transaction, "),
        [
            "BRIGHTNESS_QUERY",
            "LOGO_STATE_QUERY",
            "LOGO_EFFECT_QUERY",
            "id"
        ]
    );
    assert_eq!(
        ids("Self::new(transaction, Self::"),
        ["BRIGHTNESS", "LOGO_STATE", "LOGO_EFFECT"]
    );
    let gate = "#[cfg(any(test, feature = \"lighting-setters\"))]\n";
    assert_eq!(codec.matches(gate).count(), 2);
    assert!(codec.contains(&format!("{gate}pub struct LightingSet {{")));
    assert!(codec.contains(&format!("{gate}impl LightingSet {{")));
    let tests = codec.split("#[cfg(test)]").skip(1).collect::<Vec<_>>();
    assert_eq!(tests, ["\nmod tests;\n"]);
}

/// The matrix codec builds the 00/86 query and the 03/0A:0500 setter from
/// the reviewed IDs and encodes only the 03/0B frame, and the frame encoder
/// and the setter exist only with `lighting-setters` or in its tests.
#[test]
fn the_matrix_codec_builds_only_the_reviewed_commands_behind_its_feature() {
    let codec =
        fs::read_to_string(root().join("rust/crates/openblade-protocol/src/lighting/matrix.rs"))
            .unwrap();
    for constant in [
        "pub const MATRIX_CLASS: u8 = 0x03;",
        "pub const MATRIX_COMMAND: u8 = 0x0B;",
        "    const CLASS: u8 = 0x00;
    const ID: u8 = 0x86;",
        "    const CLASS: u8 = 0x03;
    const ID: u8 = 0x0a;
    const ARGUMENTS: [u8; 2] = [0x05, 0x00];",
    ] {
        assert_eq!(codec.matches(constant).count(), 1, "{constant}");
    }
    assert_eq!(codec.matches("RazerReport::create(").count(), 2);
    assert!(codec.contains("RazerReport::create(transaction, Self::CLASS, Self::ID, &[0; 3])"));
    assert!(
        codec.contains("RazerReport::create(transaction, Self::CLASS, Self::ID, &Self::ARGUMENTS)")
    );
    let gate = "#[cfg(any(test, feature = \"lighting-setters\"))]
";
    assert_eq!(codec.matches(gate).count(), 3);
    assert!(codec.contains(&format!("{gate}pub fn encode_feature_report(")));
    assert!(codec.contains(&format!("{gate}pub struct TransitionSet {{")));
    assert!(codec.contains(&format!("{gate}impl TransitionSet {{")));
    let tests = codec.split("#[cfg(test)]").skip(1).collect::<Vec<_>>();
    assert_eq!(
        tests,
        ["
mod tests;
"]
    );
}

/// Only the host's lighting composition enables the setters.
#[test]
fn only_the_lighting_composition_enables_the_setters() {
    let root = root();
    let protocol =
        fs::read_to_string(root.join("rust/crates/openblade-protocol/Cargo.toml")).unwrap();
    assert!(protocol.contains("\nlighting-setters = []\n"));
    let host = fs::read_to_string(root.join("tools/openblade-windows-host/Cargo.toml")).unwrap();
    let enabling = host
        .lines()
        .filter(|line| line.contains("lighting-setters"))
        .collect::<Vec<_>>();
    assert_eq!(enabling.len(), 1, "{enabling:?}");
    assert!(enabling[0].starts_with("service-lighting-v1 = ["));
}

/// The lighting policy slice (L4a) only refuses, saves a preference and
/// publishes status: its files name no report, setter, job, frame,
/// renderer handle or write permit, so a later change that reaches a device
/// from them is reviewed here first.
#[test]
fn the_lighting_policy_reaches_no_command() {
    const POLICY: [&str; 5] = [
        "rust/crates/openblade-domain/src/lighting_policy.rs",
        "tools/openblade-windows-host/src/service_status/lighting_ops.rs",
        "tools/openblade-windows-host/src/service_status/lighting_policy.rs",
        "tools/openblade-windows-host/src/windows/scm/installed/lighting_policy.rs",
        "tools/openblade-windows-host/src/windows/scm/installed/lighting_suppression.rs",
    ];
    const DEVICE: [&str; 9] = [
        "RazerReport",
        "LightingSet",
        "LightingJob",
        "LightingTarget",
        "MatrixStream",
        "TransitionSet",
        "encode_feature_report",
        "Permit",
        "submit",
    ];
    for file in POLICY {
        let text = fs::read_to_string(root().join(file)).unwrap();
        for ident in DEVICE {
            assert!(!names(&text, ident), "{file} names {ident}");
        }
        assert!(!text.contains(".mutate("), "{file} mutates");
    }
}

/// Managed's `forceWrite` (slice L4b) changes only whether an admitted
/// setter is sent: the job's flag is read only by the write recipe and
/// set by the one owner that builds jobs, so it reaches no
/// other file and builds no report.
#[test]
fn force_is_read_only_by_the_recipes_and_set_only_by_the_job_owner() {
    let root = root();
    let mut files = Vec::new();
    sources(&root.join("tools/openblade-windows-host/src"), &mut files);
    let mut readers = Vec::new();
    let mut setters = Vec::new();
    for file in &files {
        let text = fs::read_to_string(file).unwrap();
        let name = file
            .strip_prefix(&root)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        if text.contains(".forced()") {
            setters.push(name.clone());
        }
        if names(&text, "job.force") {
            readers.push(name);
        }
    }
    setters.sort();
    readers.sort();
    assert_eq!(
        setters,
        ["tools/openblade-windows-host/src/windows/scm/installed/lighting_mutation.rs"]
    );
    assert_eq!(
        readers,
        ["tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting.rs"]
    );
}

/// The host-rendered effects (slice L4c) only draw frames for the 03/0B
/// matrix writer the Static renderer already uses: their renderer, their
/// sequence and key-triggered state, and their request mapping name no
/// report, command ID, query, setter, job, frame encoder, handle or write
/// permit and take no report from one, so no new command is built. The two
/// allowlists above still list the only files that build a setter, a matrix
/// frame or a job, and the reviewed command IDs stay the codec's own.
#[test]
fn the_host_rendered_effects_build_no_command() {
    const EFFECT_FILES: [&str; 8] = [
        "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting_effects.rs",
        "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting_effects/host.rs",
        "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting_effects/rz09_0528.rs",
        "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting_effects/rz09_0528/matrix.rs",
        "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting_effects/rz09_0528/oracle.rs",
        "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting_effects/rz09_0528/settings.rs",
        "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting_effects/sequence.rs",
        "tools/openblade-windows-host/src/windows/scm/installed/lighting_hosted.rs",
    ];
    // `names` matches the end of an identifier, so `Query` and `Set` are every
    // query and setter type of the protocol crate.
    const DEVICE: [&str; 13] = [
        "RazerReport",
        "Query",
        "Set",
        "LightingJob",
        "LightingTarget",
        "MatrixStream",
        "MatrixReport",
        "encode_feature_report",
        "stream_report",
        "Permit",
        "submit",
        "MATRIX_COMMAND",
        "MATRIX_CLASS",
    ];
    let mut scanned = String::new();
    for file in EFFECT_FILES {
        let text = fs::read_to_string(root().join(file)).unwrap();
        // The production part only: the effect module's tests encode frames
        // to compare them with managed's reports.
        let production = production(&text);
        for ident in DEVICE {
            assert!(!names(production, ident), "{file} names {ident}");
        }
        for call in [".mutate(", ".request(", ".encode("] {
            assert!(!production.contains(call), "{file} calls {call}");
        }
        scanned.push_str(production);
    }
    // The scan reaches code defined late in the largest file.
    assert!(scanned.contains("fn twinkle("), "the scan is truncated");
    // The set of lighting job and setter users is unchanged by the effects.
    assert_eq!(JOB_USERS.len(), 2);
    assert_eq!(SETTER_USERS.len(), 3);
    assert_eq!(MATRIX_SETTER_USERS.len(), 3);
}

/// No running host contains the RZ09-0528 renderers (slice K8a): only a test
/// build compiles their module, no other source of this crate names it, and it
/// keeps no public item. It is private to `lighting_effects`, so no other crate
/// can reach it; the domain's `model::rz09_0528` is that model's capability
/// record. The slice that adds that model's frame writer lifts this together
/// with the writer's own admission.
#[test]
fn only_tests_build_the_rz09_0528_renderers() {
    const MODULE: &str = "rz09_0528";
    const PARENT: &str =
        "tools/openblade-windows-host/src/discovery/hid_lease/performance/lighting_effects.rs";
    let root = root();
    let parent = fs::read_to_string(root.join(PARENT)).unwrap();
    let declaration =
        "\n#[cfg(all(test, feature = \"service-lighting-effects-v2\"))]\nmod rz09_0528;\n";
    assert_eq!(parent.matches(declaration).count(), 1);
    let mut files = Vec::new();
    sources(&root.join("tools/openblade-windows-host/src"), &mut files);
    let mut own = 0;
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        if file
            .components()
            .any(|part| Path::new(part.as_os_str()).file_stem().unwrap_or_default() == MODULE)
        {
            own += 1;
            assert!(!text.contains("pub(crate)"), "{}", file.display());
            continue;
        }
        let code = text.replace(declaration, "\n");
        let named = code
            .lines()
            .any(|line| !line.trim_start().starts_with("//") && names(line, MODULE));
        assert!(!named, "{} names {MODULE}", file.display());
    }
    assert_eq!(own, 4);
}

/// The host lighting input (slice L4d) writes only through the admitted 03/0B
/// frame path: its runtime and its stream connection name no report, command
/// ID, setter, job, frame encoder, handle or write permit; a frame goes
/// through `Runtime::submit_frame` (the stream's own submission) and a
/// recovery through the one recipe owner's `apply_at`. So no new command ID
/// is built, and the allowlists above stay the only builders of a setter, a
/// matrix frame or a job. The renderer's overlay and session-frame slot
/// reach the codec only through the effect and render modules already
/// listed.
#[test]
fn the_host_lighting_input_builds_no_command() {
    const INPUT_FILES: [&str; 2] = [
        "tools/openblade-windows-host/src/windows/scm/installed/lighting_input.rs",
        "tools/openblade-windows-host/src/windows/scm/installed/readiness_lighting_input.rs",
    ];
    const DEVICE: [&str; 14] = [
        "RazerReport",
        "LightingSet",
        "LightingJob",
        "LightingTarget",
        "MatrixStream",
        "MatrixReport",
        "TransitionSet",
        "encode_feature_report",
        "Permit",
        "submit",
        "MATRIX_COMMAND",
        "MATRIX_CLASS",
        "MATRIX_STREAM",
        "ReportId",
    ];
    let mut scanned = String::new();
    for file in INPUT_FILES {
        let text = fs::read_to_string(root().join(file)).unwrap();
        let production = production(&text);
        for ident in DEVICE {
            assert!(!names(production, ident), "{file} names {ident}");
        }
        assert!(!production.contains(".mutate("), "{file} mutates");
        assert!(
            !production.contains("0x0B") && !production.contains("0x0b"),
            "{file}"
        );
        scanned.push_str(production);
    }
    // The scan reaches the frame path and the recovery, which follow the
    // file's first test items.
    for needed in [
        "fn input_frame",
        "fn recover_lighting",
        "fn serve_lighting_stream",
    ] {
        assert!(
            scanned.contains(needed),
            "the scan is truncated before {needed}"
        );
    }
    assert_eq!(JOB_USERS.len(), 2);
    assert_eq!(SETTER_USERS.len(), 3);
    assert_eq!(MATRIX_SETTER_USERS.len(), 3);
}

/// The lighting ownership and restore (slice L4e) writes only through the one
/// recipe owner's `apply_target` and the capture it chooses: it names no
/// report, command ID, setter, job, frame encoder, handle or write permit, so
/// no command is added and the allowlists above stay the only builders of a
/// setter, a matrix frame or a job.
#[test]
fn the_lighting_restore_builds_no_command() {
    const FILE: &str = "tools/openblade-windows-host/src/windows/scm/installed/lighting_restore.rs";
    // The lighting step of a reconciliation is held to the same.
    const STEP: &str = "tools/openblade-windows-host/src/windows/scm/installed/lighting_step.rs";
    const DEVICE: [&str; 15] = [
        "RazerReport",
        "LightingSet",
        "LightingJob",
        "LightingTarget",
        "MatrixStream",
        "MatrixReport",
        "TransitionSet",
        "encode_feature_report",
        "Permit",
        "submit",
        "submit_frame",
        "MATRIX_COMMAND",
        "MATRIX_CLASS",
        "MATRIX_STREAM",
        "ReportId",
    ];
    let text = fs::read_to_string(root().join(FILE)).unwrap();
    let production = production(&text);
    for ident in DEVICE {
        assert!(!names(production, ident), "{FILE} names {ident}");
    }
    assert!(!production.contains(".mutate("), "{FILE} mutates");
    assert!(
        !production.contains("0x0B") && !production.contains("0x0b"),
        "{FILE}"
    );
    for needed in [
        "fn capture_automatic",
        "fn yield_lighting",
        "fn restore_lighting",
    ] {
        assert!(
            production.contains(needed),
            "the scan is truncated before {needed}"
        );
    }
    let step = fs::read_to_string(root().join(STEP)).unwrap();
    for ident in DEVICE {
        assert!(!names(&step, ident), "{STEP} names {ident}");
    }
    assert!(!step.contains(".mutate(") && !step.contains("0x0B") && !step.contains("0x0b"));
    assert!(step.contains(".apply_target(") && step.contains("fn may_clear"));
    assert_eq!(JOB_USERS.len(), 2);
    assert_eq!(SETTER_USERS.len(), 3);
    assert_eq!(MATRIX_SETTER_USERS.len(), 3);
}

/// The lifecycle lighting (slice L4f) arms candidates for the restore above
/// and reaches the keyboard only through `run_standby`, the composition's
/// one standby job (`LightingJob::standby`: the 03/83 query, the 03/03
/// setter to zero and its 03/83 readback, all reviewed) under the Service
/// cleanup admission. It names no report, command ID, setter, job, frame
/// encoder or write permit, so no command is added.
#[test]
fn the_lighting_lifecycle_builds_no_command() {
    const FILE: &str =
        "tools/openblade-windows-host/src/windows/scm/installed/lighting_lifecycle.rs";
    const DEVICE: [&str; 15] = [
        "RazerReport",
        "LightingSet",
        "LightingJob",
        "LightingTarget",
        "MatrixStream",
        "MatrixReport",
        "TransitionSet",
        "encode_feature_report",
        "Permit",
        "submit",
        "submit_frame",
        "MATRIX_COMMAND",
        "MATRIX_CLASS",
        "MATRIX_STREAM",
        "ReportId",
    ];
    let text = fs::read_to_string(root().join(FILE)).unwrap();
    // Code only: the module documentation names the job it asks for.
    let code: String = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for ident in DEVICE {
        assert!(!names(&code, ident), "{FILE} names {ident}");
    }
    assert!(!code.contains(".mutate"), "{FILE} mutates");
    assert!(!code.contains("0x0B") && !code.contains("0x0b"), "{FILE}");
    for needed in [
        "fn arm_startup_lighting",
        "fn keep_for_lifecycle",
        "fn defer_for_standby",
        "fn turn_off_lighting_for_standby",
        ".run_standby(",
    ] {
        assert!(
            code.contains(needed),
            "the scan is truncated before {needed}"
        );
    }
    assert!(!text.contains("#[cfg(test)]"), "{FILE} gained a test item");
    assert_eq!(JOB_USERS.len(), 2);
}

/// The captures that admit a locked console session and, with the user's
/// override policy, a present competing controller are chosen only by the
/// lighting ownership (`Runtime::capture_automatic`), built only by the
/// capture factory (`LightingGuard::capture`, `FrameGuard::capture_beside`)
/// and the Windows guard it calls (`WindowsGuard::capture_lighting`, the one
/// caller of `Gates::lighting`), so no thermal, battery or other writer can
/// reach them, by the enum or by a direct call. Documentation and the
/// definitions may name them.
#[test]
fn only_the_lighting_ownership_chooses_the_lighting_captures() {
    const INSTALLED: &str = "tools/openblade-windows-host/src/windows/scm/installed/";
    let users = |patterns: &[&str]| {
        let root = root();
        let mut files = Vec::new();
        sources(&root.join("tools/openblade-windows-host/src"), &mut files);
        let mut users = Vec::new();
        for file in &files {
            let text = fs::read_to_string(file).unwrap();
            // Code only, without the definitions: documentation may name them.
            let code = text
                .lines()
                .map(str::trim_start)
                .filter(|line| !line.starts_with("//") && !line.contains("fn "))
                .any(|line| patterns.iter().any(|pattern| line.contains(pattern)));
            if code {
                let name = file.strip_prefix(&root).unwrap().to_str().unwrap();
                users.push(name.replace('\\', "/").replace(INSTALLED, ""));
            }
        }
        users.sort();
        users
    };
    assert_eq!(
        users(&["Capture::Lighting", "Capture::BesideFrame"]),
        ["lighting_restore.rs", "thermal_mutation.rs"]
    );
    assert_eq!(
        users(&["LightingGuard::capture(", "FrameGuard::capture_beside("]),
        ["thermal_mutation.rs"]
    );
    assert_eq!(
        users(&["capture_lighting("]),
        ["lighting_restore.rs", "thermal_native.rs"]
    );
    assert_eq!(users(&["Gates::lighting("]), ["thermal_native.rs"]);
}
