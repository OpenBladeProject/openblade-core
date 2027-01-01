//! The files of one epoch that the managed custody published from a package the
//! inventory tool made. `NativeBuiltPackageTests` records them and checks that
//! the managed build and custody still make the same bytes; this reader takes
//! them in the order `read_package` does, without the protected folder.
//! `NativeReleasePackageTests` does the same for three signed releases.
use super::*;

const DATA: &str = include_str!("../../tests/data/native-package-built-v1.json");

const RELEASES: &str = include_str!("../../tests/data/native-package-release-v1.json");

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
    let release = take(&published(), &file, RELEASE_KEYS).unwrap();
    assert_eq!(release.channel, "LocalDev");
}

/// Reads every file of one epoch, with the release keys given.
fn take(p: &Published, file: &dyn Fn(&str) -> Vec<u8>, keys: &[&str]) -> io::Result<Release> {
    let origin = Epoch::parse(&file("origin.bin")).unwrap();
    assert_eq!(
        (p.epoch.phase.as_str(), origin.phase.as_str()),
        ("Committed", "Provisional")
    );
    assert!(p.epoch.same_origin(&origin));
    // Production's reader, so the guardian stays refused.
    let package = committed_package(&p.package, &p.epoch).unwrap();
    let projection = file("verification.bin");
    assert_eq!(digest(&projection), package.fields[11]);
    let release = authenticate_projection(&projection, keys, &p.manifest, &p.signature)?;
    require_release_binding(
        &package.fields,
        &p.epoch.installation,
        &release,
        &p.manifest,
        &p.signature,
    )?;
    let installer = file("package.exe");
    assert_eq!(
        (installer.len() as u64, digest(&installer)),
        (release.installer_size, release.installer_sha256.clone())
    );
    let inventory = file("roles.bin");
    assert_eq!(digest(&inventory), package.fields[7]);
    let digests = role_digests(&inventory, package.recipe, &release)?;
    let images: Vec<_> = package
        .recipe
        .images
        .iter()
        .map(|image| file(&format!("app/{}", image.file)))
        .collect();
    require_role_images(&package, &images, &digests, &p.epoch, &release)?;
    Ok(release)
}

/// A stable release, a nightly one and a predecessor that the spare signed, as
/// the managed custody published them. The keys in the file are throwaway ones.
#[test]
fn the_reader_takes_the_releases_that_the_managed_custody_published() {
    let data: serde_json::Value = serde_json::from_str(RELEASES).unwrap();
    let key = |name: &str| data["keys"][name].as_str().unwrap();
    let all = [key("signing"), key("spare")];
    let mut sequence = 0;
    for (name, version, words, signer, other) in [
        ("predecessor", "1.2.2", [1u16, 2, 2, 0], "spare", "signing"),
        ("stable", "1.2.3", [1, 2, 3, 0], "signing", "spare"),
        (
            "nightly",
            "1.2.4-nightly.5",
            [1, 2, 4, 5],
            "signing",
            "spare",
        ),
    ] {
        let file = |file: &str| large(&data["packages"][name], file);
        let p = Published {
            epoch: Epoch::parse(&file("Committed.bin")).unwrap(),
            package: file("package.bin"),
            manifest: file("release.json"),
            signature: file("release.sig"),
        };
        let release = take(&p, &file, &all).unwrap();
        assert_eq!(
            (release.channel.as_str(), release.version.as_str()),
            ("Release", version)
        );
        assert_eq!(
            p.epoch.installation,
            RELEASE_INSTALLATION.replace('-', ""),
            "{name}"
        );
        assert!(release.sequence > sequence);
        sequence = release.sequence;
        let inventory = file("roles.bin");
        let recipe = Recipe::with_guardian(false);
        let at = recipe.inventory_header.len() + 20;
        assert_eq!(
            inventory[at..at + 8],
            *words.map(u16::to_le_bytes).as_flattened()
        );

        // Only the key of its record opens it, and production knows neither.
        assert!(take(&p, &file, &[key(signer)]).is_ok(), "{name}");
        assert!(take(&p, &file, &[key(other)]).is_err(), "{name}");
        assert!(take(&p, &file, RELEASE_KEYS).is_err(), "{name}");
        let projection = file("verification.bin");
        let production = authenticate_bound_projection(
            &projection,
            &digest(&projection),
            &p.manifest,
            &p.signature,
        );
        assert!(production.is_err(), "{name}");
    }

    // The role list of another version, or the signed release of another package.
    let part = |name: &str, file: &str| large(&data["packages"][name], file);
    let stable = |file: &str| part("stable", file);
    let keys = trusted_keys(&all).unwrap();
    let release = authenticate_projection(
        &release_projection(&keys[0].0, keys[0].1),
        &all,
        &stable("release.json"),
        &stable("release.sig"),
    )
    .unwrap();
    let recipe = Recipe::with_guardian(false);
    assert!(role_digests(&stable("roles.bin"), recipe, &release).is_ok());
    assert!(role_digests(&part("nightly", "roles.bin"), recipe, &release).is_err());
    let mut mixed = Published {
        epoch: Epoch::parse(&stable("Committed.bin")).unwrap(),
        package: stable("package.bin"),
        manifest: part("nightly", "release.json"),
        signature: part("nightly", "release.sig"),
    };
    assert!(take(&mixed, &stable, &all).is_err());
    mixed.manifest = stable("release.json");
    assert!(take(&mixed, &stable, &all).is_err());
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
