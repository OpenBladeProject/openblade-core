//! The files of one epoch that the managed custody published from a package the
//! inventory tool made. `NativeBuiltPackageTests` records them and checks that
//! the managed build and custody still make the same bytes; this reader takes
//! them in the order `read_package` does, without the protected folder.
use super::*;

const DATA: &str = include_str!("../../tests/data/native-package-built-v1.json");

fn file(name: &str) -> Vec<u8> {
    let data: serde_json::Value = serde_json::from_str(DATA).unwrap();
    large(&data["files"], name)
}

/// The package record's fields, the signed release and the two files it covers.
struct Published {
    epoch: Epoch,
    package: Vec<u8>,
    manifest: Vec<u8>,
    signature: Vec<u8>,
}
fn published() -> Published {
    Published {
        epoch: Epoch::parse(&file("Committed.bin")).unwrap(),
        package: file("package.bin"),
        manifest: file("release.json"),
        signature: file("release.sig"),
    }
}

#[test]
fn the_reader_takes_the_epoch_that_the_managed_custody_published() {
    let p = published();
    let origin = Epoch::parse(&file("origin.bin")).unwrap();
    assert_eq!(
        (p.epoch.phase.as_str(), origin.phase.as_str()),
        ("Committed", "Provisional")
    );
    assert!(p.epoch.same_origin(&origin));
    // Production's reader, so the guardian stays refused.
    let package = committed_package(&p.package, &p.epoch).unwrap();
    let release = authenticate_bound_projection(
        &file("verification.bin"),
        package.fields[11],
        &p.manifest,
        &p.signature,
    )
    .unwrap();
    require_release_binding(
        &package.fields,
        &p.epoch.installation,
        &release,
        &p.manifest,
        &p.signature,
    )
    .unwrap();
    let installer = file("package.exe");
    assert_eq!(
        (installer.len() as u64, digest(&installer)),
        (release.installer_size, release.installer_sha256.clone())
    );
    let inventory = file("roles.bin");
    assert_eq!(digest(&inventory), package.fields[7]);
    let digests = role_digests(&inventory, package.recipe, &release).unwrap();
    let images: Vec<_> = package
        .recipe
        .images
        .iter()
        .map(|image| file(&format!("app/{}", image.file)))
        .collect();
    require_role_images(&package, &images, &digests, &p.epoch, &release).unwrap();
}

#[test]
fn a_package_record_of_another_release_or_installation_is_refused() {
    let p = published();
    let package = committed_package(&p.package, &p.epoch).unwrap();
    let release = authenticate_bound_projection(
        &file("verification.bin"),
        package.fields[11],
        &p.manifest,
        &p.signature,
    )
    .unwrap();
    let bound = |fields: &[&str], installation: &str| {
        require_release_binding(fields, installation, &release, &p.manifest, &p.signature)
    };
    let installation = p.epoch.installation.as_str();
    bound(&package.fields, installation).unwrap();
    // Channel, installation, installer digest and size, manifest, signature, key.
    for index in 0..7 {
        let mut fields = package.fields.clone();
        let other = "2".repeat(fields[index].len());
        fields[index] = &other;
        assert!(bound(&fields, installation).is_err(), "field {index}");
    }
    // The epoch's installation and the release's must both be the record's.
    let other = "2".repeat(32);
    assert!(bound(&package.fields, &other).is_err());
    let mut fields = package.fields.clone();
    fields[1] = &other;
    assert!(bound(&fields, &other).is_err());
}
