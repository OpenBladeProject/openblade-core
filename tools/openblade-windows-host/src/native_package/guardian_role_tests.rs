use super::*;

const DATA: &str = include_str!("../../tests/data/native-package-v3.json");
const SERVICE_FEATURES: &str = "installed-service-candidate,native-agent-entry-compile-check,service-metadata-only-v1,startup-custody-v1";

fn data() -> serde_json::Value {
    serde_json::from_str(DATA).unwrap()
}
fn recipes() -> [&'static Recipe; 2] {
    [Recipe::with_guardian(false), Recipe::with_guardian(true)]
}

/// One inert role image and its artifact record.
fn role_image(role: &str, nonce: char) -> (Vec<u8>, Vec<u8>) {
    role_image_importing(role, nonce, &["kernel32.dll"])
}
fn role_image_importing(role: &str, nonce: char, imports: &[&str]) -> (Vec<u8>, Vec<u8>) {
    let (features, capabilities) = match role {
        "service" => (
            SERVICE_FEATURES,
            "private-service-custody-v1,service-metadata-only-v1",
        ),
        "agent" => (SERVICE_FEATURES, "none"),
        _ => (GUARDIAN_FEATURES, GUARDIAN_HOST),
    };
    let id = format!("{}-{role}", nonce.to_string().repeat(64));
    let source = "a".repeat(40);
    let compiler = "rustc 1.99.1 (inert test data)";
    let target = "x86_64-pc-windows-msvc";
    let image = bound_image(&encode(
        "OpenBlade.NativeArtifact.v2",
        &[
            &id,
            role,
            target,
            &source,
            features,
            compiler,
            "release",
            capabilities,
        ],
    ));
    // bound_image imports kernel32.dll.
    let image = if imports == ["kernel32.dll"] {
        image
    } else {
        with_imports(image, imports)
    };
    let (size, sha) = (image.len().to_string(), digest(&image));
    let record = encode(
        "OpenBlade.NativeArtifactRecord.v2",
        &[
            &id,
            role,
            target,
            &source,
            features,
            compiler,
            "release",
            &size,
            &sha,
            &imports.join(","),
            capabilities,
        ],
    );
    (image, record)
}

fn inventory(recipe: &Recipe, images: &[Vec<u8>]) -> Vec<u8> {
    let release = vector_release();
    let mut bytes = recipe.inventory_header.to_vec();
    bytes.extend([0xaa; 20]);
    for part in release.version.split('.') {
        bytes.extend(part.parse::<u16>().unwrap().to_le_bytes());
    }
    for image in images {
        bytes.extend(Sha256::digest(image));
    }
    bytes
}

/// A package record of `recipe`'s version, with `records` in its role fields.
fn package(header: &str, name: &str, inventory: &[u8], records: &[Vec<u8>]) -> Vec<u8> {
    let v = vector();
    let release = vector_release();
    let records: Vec<_> = records.iter().map(|record| encode64(record)).collect();
    let installation = release.installation_id.replace('-', "");
    let size = release.installer_size.to_string();
    let manifest = digest(&bytes(&v, "manifest"));
    let signature = digest(&bytes(&v, "signature"));
    let (inventory, projection) = (digest(inventory), "a".repeat(64));
    let mut fields = vec![
        "LocalDev",
        &installation,
        &release.installer_sha256,
        &size,
        &manifest,
        &signature,
        &release.signing_key_id,
        &inventory,
        &records[0],
        &records[1],
        name,
        &projection,
    ];
    fields.extend(records[2..].iter().map(String::as_str));
    encode(header, &fields)
}

fn epoch_fields(package: &[u8], ids: &[String]) -> Vec<String> {
    let release = vector_release();
    let mut fields: Vec<String> = [
        "Committed",
        &"2".repeat(32),
        ZERO,
        "1",
        &release.installation_id.replace('-', ""),
        &digest(package),
        &"3".repeat(32),
        &ids[0],
        &ids[1],
        &"e".repeat(64),
        &"f".repeat(64),
    ]
    .map(str::to_owned)
    .to_vec();
    fields.extend(ids[2..].iter().cloned());
    fields
}
fn epoch(header: &str, fields: &[String]) -> Vec<u8> {
    encode(
        header,
        &fields.iter().map(String::as_str).collect::<Vec<_>>(),
    )
}

/// A whole package and epoch of one version, built by this module.
struct Set {
    images: Vec<Vec<u8>>,
    records: Vec<Vec<u8>>,
    inventory: Vec<u8>,
    package: Vec<u8>,
    epoch: Vec<u8>,
}
fn set(recipe: &Recipe) -> Set {
    let (images, records): (Vec<_>, Vec<_>) = recipe
        .images
        .iter()
        .map(|image| role_image(image.role, 'b'))
        .unzip();
    let ids: Vec<_> = recipe
        .images
        .iter()
        .map(|image| format!("{}-{}", "b".repeat(64), image.role))
        .collect();
    let inventory = inventory(recipe, &images);
    let package = package(recipe.package_header, recipe.name, &inventory, &records);
    let epoch = epoch(recipe.epoch_header, &epoch_fields(&package, &ids));
    Set {
        images,
        records,
        inventory,
        package,
        epoch,
    }
}

/// The exact text of native-package-v3.json.
fn generated() -> String {
    let [two, three] = recipes();
    let set = set(three);
    let ids = |nonces: [char; 3], roles: [&str; 3]| -> Vec<String> {
        nonces
            .iter()
            .zip(roles)
            .map(|(nonce, role)| format!("{}-{role}", nonce.to_string().repeat(64)))
            .collect()
    };
    let roles = ["service", "agent", GUARDIAN];
    let named = |header: &str, ids: &[String]| epoch(header, &epoch_fields(&set.package, ids));
    let refused_epochs = [
        (
            "guardian-of-another-build",
            named(three.epoch_header, &ids(['b', 'b', 'c'], roles)),
        ),
        (
            "service-of-another-build",
            named(three.epoch_header, &ids(['c', 'b', 'b'], roles)),
        ),
        (
            "agent-of-another-build",
            named(three.epoch_header, &ids(['b', 'c', 'b'], roles)),
        ),
        (
            "service-as-guardian",
            named(
                three.epoch_header,
                &ids(['b'; 3], ["service", "agent", "service"]),
            ),
        ),
        (
            "guardian-in-a-two-role-epoch",
            named(two.epoch_header, &ids(['b'; 3], roles)),
        ),
        (
            "three-role-epoch-without-a-guardian",
            named(three.epoch_header, &ids(['b'; 3], roles)[..2]),
        ),
    ];
    let refused_packages = [
        (
            "two-images-in-a-three-role-package",
            package(
                three.package_header,
                three.name,
                &set.inventory,
                &set.records[..2],
            ),
        ),
        (
            "three-images-in-a-two-role-package",
            package(two.package_header, two.name, &set.inventory, &set.records),
        ),
        (
            "two-role-recipe-in-a-three-role-package",
            package(three.package_header, two.name, &set.inventory, &set.records),
        ),
    ];
    let text = |bytes: &[u8]| encode64(bytes);
    let cases = |cases: &[(&str, Vec<u8>)]| -> serde_json::Value {
        cases
            .iter()
            .map(|(name, record)| serde_json::json!({ "name": name, "record": text(record) }))
            .collect()
    };
    let table: Vec<_> = recipes()
        .iter()
        .map(|recipe| {
            serde_json::json!({
                "name": recipe.name,
                "packageHeader": recipe.package_header,
                "packageFields": recipe.package_fields,
                "epochHeader": recipe.epoch_header,
                "epochFields": recipe.epoch_fields,
                "inventoryHeader": text(recipe.inventory_header),
                "images": recipe.images.iter().map(|image| serde_json::json!({
                    "file": image.file, "role": image.role, "recordField": image.record_field,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let images: Vec<_> = roles
        .iter()
        .zip(set.images.iter().zip(&set.records))
        .map(|(role, (image, record))| {
            serde_json::json!({ "role": role, "image": text(image), "record": text(record) })
        })
        .collect();
    let value = serde_json::json!({
        "note": "What a two-role and a three-role package carry, and one three-role package of \
                 inert PE32+ images without executable instructions. Production refuses it in both \
                 languages. Generated by native_package::tests::guardian_role::\
                 regenerate_native_package_v3.",
        "recipes": table,
        "guardianFeatures": GUARDIAN_FEATURES,
        "guardianCapabilities": GUARDIAN_HOST,
        "roles": images,
        "inventory": text(&set.inventory),
        "package": text(&set.package),
        "epoch": text(&set.epoch),
        "refusedEpochs": cases(&refused_epochs),
        "refusedPackages": cases(&refused_packages),
    });
    serde_json::to_string_pretty(&value).unwrap() + "\n"
}

/// Rewrites the data after a change of the table or the records:
/// `cargo test --lib regenerate_native_package_v3 -- --ignored`.
#[test]
#[ignore = "writes tests/data/native-package-v3.json"]
fn regenerate_native_package_v3() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/native-package-v3.json"
    );
    std::fs::write(path, generated()).unwrap();
}

#[test]
fn the_shared_data_is_the_generator_output() {
    let generated: serde_json::Value = serde_json::from_str(&generated()).unwrap();
    assert!(
        data() == generated,
        "regenerate native-package-v3.json with regenerate_native_package_v3"
    );
}

fn role_images_agree(package: &[u8], epoch: &[u8], images: &[Vec<u8>], inventory: &[u8]) -> bool {
    let release = vector_release();
    let package = package_record_admitting(package, true).unwrap();
    let epoch = Epoch::parse_admitting(epoch, true).unwrap();
    role_digests(inventory, package.recipe, &release)
        .and_then(|digests| require_role_images(&package, images, &digests, &epoch, &release))
        .is_ok()
}

#[test]
fn both_package_versions_are_read_from_their_records_to_their_images() {
    for recipe in recipes() {
        let set = set(recipe);
        let package = package_record_admitting(&set.package, true).unwrap();
        assert_eq!((package.recipe, &package.artifacts), (recipe, &set.records));
        let epoch = Epoch::parse_admitting(&set.epoch, true).unwrap();
        assert_eq!(epoch.recipe(), recipe);
        assert!(role_images_agree(
            &set.package,
            &set.epoch,
            &set.images,
            &set.inventory
        ));
    }
}

#[test]
fn an_epoch_commits_only_to_a_package_of_its_own_version() {
    let [two, three] = recipes().map(set);
    for (package, own, other) in [(&two, &two, &three), (&three, &three, &two)] {
        let read = |epoch: &[u8]| {
            let mut epoch = Epoch::parse_admitting(epoch, true).unwrap();
            // Only the version may differ, so the digest always agrees.
            epoch.package = digest(&package.package);
            committed_package_admitting(&package.package, &epoch, true).is_ok()
        };
        assert!(read(&own.epoch));
        assert!(!read(&other.epoch));
    }
    let mut epoch = Epoch::parse(&two.epoch).unwrap();
    assert!(committed_package(&two.package, &epoch).is_ok());
    epoch.package = digest(&three.package);
    assert!(committed_package(&two.package, &epoch).is_err());
    // Production refuses the three-role package here too.
    let epoch = Epoch::parse_admitting(&three.epoch, true).unwrap();
    assert!(committed_package(&three.package, &epoch).is_err());
}

#[test]
fn production_refuses_the_three_role_package_and_epoch_and_nothing_else() {
    let [two, three] = recipes().map(set);
    assert_eq!(
        Epoch::parse(&two.epoch).unwrap(),
        Epoch::parse_admitting(&two.epoch, true).unwrap()
    );
    assert!(package_record(&two.package).is_ok());
    // Both are whole records that the same readers take once it is admitted.
    assert!(Epoch::parse_admitting(&three.epoch, true).is_ok());
    assert!(package_record_admitting(&three.package, true).is_ok());
    assert!(Epoch::parse(&three.epoch).is_err());
    assert!(package_record(&three.package).is_err());
}

#[test]
fn records_that_differ_from_their_version_are_refused_with_the_guardian_admitted() {
    let data = data();
    for case in data["refusedEpochs"].as_array().unwrap() {
        let record = bytes(case, "record");
        assert!(
            Epoch::parse_admitting(&record, true).is_err(),
            "{}",
            case["name"]
        );
    }
    for case in data["refusedPackages"].as_array().unwrap() {
        let record = large(case, "record");
        assert!(
            package_record_admitting(&record, true).is_err(),
            "{}",
            case["name"]
        );
    }
}

#[test]
fn a_package_and_an_epoch_of_different_versions_are_refused() {
    let [two, three] = recipes().map(set);
    // Each pair agrees on every image the two versions share.
    assert!(!role_images_agree(
        &three.package,
        &two.epoch,
        &three.images,
        &three.inventory
    ));
    assert!(!role_images_agree(
        &two.package,
        &three.epoch,
        &two.images,
        &two.inventory
    ));
    assert!(!role_images_agree(
        &two.package,
        &three.epoch,
        &three.images,
        &two.inventory
    ));
}

#[test]
fn the_guardian_image_must_be_the_one_every_record_names() {
    let [_, three] = recipes().map(set);
    let agree = |package: &[u8], images: &[Vec<u8>], inventory: &[u8]| {
        role_images_agree(package, &three.epoch, images, inventory)
    };
    let recipe = Recipe::with_guardian(true);
    let packed = |inventory: &[u8], records: &[Vec<u8>]| {
        package(recipe.package_header, recipe.name, inventory, records)
    };
    // Its bytes, its record and its place.
    let mut changed = three.images.clone();
    *changed[2].last_mut().unwrap() ^= 1;
    assert!(!agree(&three.package, &changed, &three.inventory));
    let listed = inventory(recipe, &changed);
    assert!(!agree(
        &packed(&listed, &three.records),
        &three.images,
        &listed
    ));
    assert!(!agree(&three.package, &three.images[..2], &three.inventory));
    for (first, second) in [(0, 2), (1, 2)] {
        let (mut images, mut records) = (three.images.clone(), three.records.clone());
        images.swap(first, second);
        records.swap(first, second);
        let listed = inventory(recipe, &images);
        assert!(!agree(&packed(&listed, &records), &images, &listed));
    }
    // A guardian of another build, with every digest and record of its own.
    let (image, record) = role_image(GUARDIAN, 'c');
    let (mut images, mut records) = (three.images.clone(), three.records.clone());
    images[2] = image;
    records[2] = record;
    let listed = inventory(recipe, &images);
    assert!(!agree(&packed(&listed, &records), &images, &listed));
}

#[test]
fn the_inventory_lists_one_distinct_digest_for_each_role_of_its_version() {
    let release = vector_release();
    let [two, three] = recipes().map(set);
    let [pair, trio] = recipes();
    assert_eq!(
        role_digests(&two.inventory, pair, &release).unwrap().len(),
        2
    );
    assert_eq!(
        role_digests(&three.inventory, trio, &release)
            .unwrap()
            .len(),
        3
    );
    // Neither version is read as the other, whatever its length claims.
    assert!(role_digests(&two.inventory, trio, &release).is_err());
    assert!(role_digests(&three.inventory, pair, &release).is_err());
    let mut relabeled = three.inventory.clone();
    relabeled[..pair.inventory_header.len()].copy_from_slice(pair.inventory_header);
    assert!(role_digests(&relabeled, trio, &release).is_err());
    assert!(role_digests(&relabeled, pair, &release).is_err());
    for (first, second) in [(0, 1), (0, 2), (1, 2)] {
        let mut images = three.images.clone();
        images[second] = images[first].clone();
        assert!(role_digests(&inventory(trio, &images), trio, &release).is_err());
    }
    // The build it names is the release's.
    let build = trio.inventory_header.len();
    for at in [build, build + 20, build + 27] {
        let mut changed = three.inventory.clone();
        changed[at] ^= 1;
        assert!(role_digests(&changed, trio, &release).is_err(), "{at}");
    }
}

#[test]
fn the_guardian_role_takes_its_exact_host_build_only() {
    let release = vector_release();
    let (image, record) = role_image(GUARDIAN, 'b');
    assert_eq!(
        inspect_artifact(&record, &image, GUARDIAN, &release).unwrap(),
        format!("{}-guardian", "b".repeat(64))
    );
    assert!(capabilities(2, GUARDIAN, GUARDIAN_FEATURES, GUARDIAN_HOST).is_ok());
    assert!(capabilities(1, GUARDIAN, GUARDIAN_FEATURES, GUARDIAN_HOST).is_err());
    for role in ["service", "agent"] {
        // Its image fits neither slot, and neither other image fits its own.
        assert!(inspect_artifact(&record, &image, role, &release).is_err());
        assert!(capabilities(2, role, GUARDIAN_FEATURES, GUARDIAN_HOST).is_err());
        let (image, record) = role_image(role, 'b');
        inspect_artifact(&record, &image, role, &release).unwrap();
        assert!(inspect_artifact(&record, &image, GUARDIAN, &release).is_err());
    }
    for features in [
        "service-fan-stop-guardian-host-v1",
        "driver-api-trust,service-fan-stop-guardian-v1",
        "driver-api-trust,service-fan-stop-guardian-host-v1",
        "driver-api-trust,scratch-loader,service-fan-stop-guardian-host-v1,service-fan-stop-guardian-v1",
        "driver-api-trust,service-fan-stop-guardian-client-v1,service-fan-stop-guardian-host-v1,service-fan-stop-guardian-v1",
        "driver-api-trust,native-agent-entry-compile-check,service-fan-stop-guardian-host-v1,service-fan-stop-guardian-v1",
        SERVICE_FEATURES,
    ] {
        assert!(
            capabilities(2, GUARDIAN, features, GUARDIAN_HOST).is_err(),
            "{features}"
        );
    }
    for claimed in [
        "none",
        "service-fan-stop-guardian-v1",
        "service-fan-stop-guardian-host-v1,service-fan-stop-guardian-v1",
        "private-service-custody-v1,service-metadata-only-v1",
    ] {
        assert!(
            capabilities(2, GUARDIAN, GUARDIAN_FEATURES, claimed).is_err(),
            "{claimed}"
        );
    }
}

/// The import table of a release guardian image, read without executing it.
/// The managed `NativeGuardianPackageTests` pins the same set.
const REAL_GUARDIAN_IMPORTS: [&str; 17] = [
    "advapi32.dll",
    "api-ms-win-core-synch-l1-2-0.dll",
    "bcryptprimitives.dll",
    "cfgmgr32.dll",
    "combase.dll",
    "crypt32.dll",
    "dxgi.dll",
    "gdi32.dll",
    "hid.dll",
    "kernel32.dll",
    "ntdll.dll",
    "ole32.dll",
    "pdh.dll",
    "setupapi.dll",
    "shell32.dll",
    "user32.dll",
    "wintrust.dll",
];

/// The guardian's GPU sampler imports two DLLs that nobody has reviewed for a
/// package yet, so even a reader that admits the guardian refuses its image.
#[test]
fn the_real_guardian_is_refused_until_its_imports_are_reviewed() {
    let release = vector_release();
    let accepts = |unreviewed: &[&str]| {
        let imports: Vec<_> = REAL_GUARDIAN_IMPORTS
            .into_iter()
            .filter(|name| !["dxgi.dll", "pdh.dll"].contains(name) || unreviewed.contains(name))
            .collect();
        let (image, record) = role_image_importing(GUARDIAN, 'b', &imports);
        inspect_artifact(&record, &image, GUARDIAN, &release).is_ok()
    };
    assert!(accepts(&[]));
    for unreviewed in [&["dxgi.dll", "pdh.dll"][..], &["dxgi.dll"], &["pdh.dll"]] {
        assert!(!accepts(unreviewed), "{unreviewed:?}");
    }
}

#[test]
fn only_a_service_identity_has_a_startup_policy() {
    for (role, policy) in [
        ("service", Some("service-metadata-only-v1")),
        ("agent", None),
        (GUARDIAN, None),
    ] {
        let (image, _) = role_image(role, 'b');
        let identity = compiled_record(&image).unwrap();
        assert_eq!(startup_policy(identity).ok(), policy, "{role}");
    }
    let v1 = |role| {
        let fields = [
            "id", role, "target", "source", "features", "compiler", "release",
        ];
        startup_policy(&encode("OpenBlade.NativeArtifact.v1", &fields)).ok()
    };
    assert_eq!(v1("service"), Some("metadata-only-no-firmware"));
    assert_eq!((v1("agent"), v1(GUARDIAN)), (None, None));
}

/// A private folder for one test. The Service compiles this module twice, and
/// both copies run in one test process.
fn fixture_folder(name: &str) -> PathBuf {
    let copy = module_path!().replace("::", "-");
    std::env::temp_dir().join(format!("{copy}-{name}-{}", std::process::id()))
}

#[test]
fn the_app_folder_holds_exactly_the_files_of_its_package_version() {
    let folder = fixture_folder("app-names");
    std::fs::create_dir_all(&folder).unwrap();
    let hold = |files: &[&str]| {
        for entry in std::fs::read_dir(&folder).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for file in files {
            std::fs::write(folder.join(file), b"x").unwrap();
        }
        recipes().map(|recipe| app_names(&folder, recipe).is_ok())
    };
    let [two, three] = recipes().map(|recipe| {
        recipe
            .images
            .iter()
            .map(|image| image.file)
            .collect::<Vec<_>>()
    });
    let held = [
        hold(&two),
        hold(&three),
        hold(&[two[0], two[1], "version.dll"]),
        hold(&[three[0], three[1], three[2], "version.dll"]),
        hold(&[three[0], three[2]]),
        hold(&[]),
    ];
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(
        held,
        [
            [true, false],
            [false, true],
            [false, false],
            [false, false],
            [false, false],
            [false, false]
        ]
    );
}

/// Two identities at the shared bound and the guardian's exact record: the
/// largest package a build can produce still fits its 16384-byte record.
#[test]
fn a_three_role_package_fits_at_the_identity_bound() {
    let recipe = Recipe::with_guardian(true);
    let cases = identity_bound_cases();
    let case = |name: &str| {
        let cases = cases["cases"].as_array().unwrap();
        large(
            cases.iter().find(|case| case["name"] == name).unwrap(),
            "record",
        )
    };
    let records = [
        case("service-at-bound"),
        case("agent-at-bound"),
        role_image(GUARDIAN, 'c').1,
    ];
    let package = package(recipe.package_header, recipe.name, b"roles", &records);
    assert!(
        package.len() > 12_000 && package.len() < 16384,
        "{}",
        package.len()
    );
    assert_eq!(
        package_record_admitting(&package, true).unwrap().artifacts,
        records
    );
}

#[test]
fn an_epoch_keeps_its_guardian_from_its_origin_on() {
    let [two, three] = recipes().map(set);
    let [two, three] = [two, three].map(|set| Epoch::parse_admitting(&set.epoch, true).unwrap());
    assert!(three.same_origin(&three.clone()));
    // Only the guardian differs.
    let mut without = three.clone();
    without.guardian = None;
    assert!(!three.same_origin(&without) && !without.same_origin(&three));
    assert_eq!((without.service, without.agent), (two.service, two.agent));
}

/// What the custody gives the Service's Fan Stop client.
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
mod client_image {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    const FILE: &str = "OpenBlade.FanStop.Guardian.exe";

    /// An epoch's app folder with the images of `set`, each held as
    /// `open_file` holds it.
    struct App {
        folder: PathBuf,
        files: Vec<File>,
    }
    impl App {
        fn new(name: &str, recipe: &Recipe, set: &Set) -> Self {
            let folder = fixture_folder(name);
            std::fs::create_dir_all(&folder).unwrap();
            let files = recipe
                .images
                .iter()
                .zip(&set.images)
                .map(|(image, bytes)| {
                    let path = folder.join(image.file);
                    std::fs::write(&path, bytes).unwrap();
                    std::fs::OpenOptions::new()
                        .access_mode(FILE_GENERIC_READ)
                        .share_mode(FILE_SHARE_READ)
                        .open(path)
                        .unwrap()
                })
                .collect();
            Self { folder, files }
        }
        fn writable(&self, file: &str) -> bool {
            std::fs::OpenOptions::new()
                .append(true)
                .open(self.folder.join(file))
                .is_ok()
        }
    }
    impl Drop for App {
        fn drop(&mut self) {
            self.files.clear();
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn a_three_role_package_gives_the_guardian_it_holds_and_records() {
        let recipe = Recipe::with_guardian(true);
        let set = set(recipe);
        assert!(role_images_agree(
            &set.package,
            &set.epoch,
            &set.images,
            &set.inventory
        ));
        let digests = role_digests(&set.inventory, recipe, &vector_release()).unwrap();
        let mut app = App::new("three", recipe, &set);
        let image = guardian_image::held(recipe, &app.folder, &digests, &app.files)
            .unwrap()
            .unwrap();
        assert_eq!(image.path(), app.folder.join(FILE));
        assert_eq!(image.digest()[..], Sha256::digest(&set.images[2])[..]);
        // It holds that file by itself, and no other.
        app.files.clear();
        assert!(!app.writable(FILE));
        assert!(app.writable(recipe.images[0].file) && app.writable(recipe.images[1].file));
        // The custody's own duplicate carries the image's lock.
        let reader = File::open(app.folder.join(FILE)).unwrap();
        assert!(reader.try_lock().is_err());
        drop(image);
        reader.try_lock().unwrap();
        drop(reader);
        assert!(app.writable(FILE));
    }

    #[test]
    fn a_guardian_another_process_has_locked_is_refused() {
        let recipe = Recipe::with_guardian(true);
        let set = set(recipe);
        let digests = role_digests(&set.inventory, recipe, &vector_release()).unwrap();
        let app = App::new("locked", recipe, &set);
        let reader = File::open(app.folder.join(FILE)).unwrap();
        reader.try_lock().unwrap();
        assert!(guardian_image::held(recipe, &app.folder, &digests, &app.files).is_err());
        reader.unlock().unwrap();
        assert!(guardian_image::held(recipe, &app.folder, &digests, &app.files).is_ok());
    }

    #[test]
    fn a_package_without_a_guardian_gives_none_whatever_lies_in_its_folder() {
        let recipe = Recipe::with_guardian(false);
        let set = set(recipe);
        let digests = role_digests(&set.inventory, recipe, &vector_release()).unwrap();
        let app = App::new("two", recipe, &set);
        std::fs::write(app.folder.join(FILE), b"stray").unwrap();
        let image = guardian_image::held(recipe, &app.folder, &digests, &app.files).unwrap();
        assert!(image.is_none());
    }

    #[test]
    fn a_guardian_without_its_digest_or_its_held_file_is_refused() {
        let recipe = Recipe::with_guardian(true);
        let set = set(recipe);
        let digests = role_digests(&set.inventory, recipe, &vector_release()).unwrap();
        let app = App::new("short", recipe, &set);
        for (digests, files) in [
            (&digests[..2], &app.files[..]),
            (&digests[..], &app.files[..2]),
        ] {
            assert!(guardian_image::held(recipe, &app.folder, digests, files).is_err());
        }
    }

    /// No fixture has the installed store or a live Service origin, so this
    /// reads the three lines that join the custody to the client.
    #[test]
    fn the_service_verifies_its_origin_and_passes_the_client_its_image() {
        let package = include_str!("../native_package.rs");
        let chosen = "guardian_image::held(recipe, &app_path, &digests, &image_files)?;";
        assert_eq!(package.matches(chosen).count(), 1);
        let origin = include_str!("../loaded_origin.rs");
        let accessor = &origin[origin.find("fn guardian_image(").unwrap()..];
        let accessor = &accessor[..accessor.find("\n    }\n").unwrap()];
        let verified = accessor.find("self.verify()?;").unwrap();
        assert!(verified < accessor.find(".guardian_image()").unwrap());
        let source = include_str!("../windows/scm/installed/status_source.rs");
        let client = "fan_stop_client::windows::installed(";
        assert_eq!(source.matches(client).count(), 1);
        let arguments = &source[source.find(client).unwrap() + client.len()..];
        assert!(
            arguments
                .trim_start()
                .starts_with("origin.guardian_image()?,")
        );
    }
}
