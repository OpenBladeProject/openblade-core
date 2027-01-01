use super::super::{
    Recipe, Release, authenticate_bound_projection, authenticate_projection, decode64, digest, hex,
    require_installer, require_release_binding, role_digests,
};
use super::*;
use serde_json::Value;
use std::fs::File;

fn data() -> Value {
    serde_json::from_str(include_str!(
        "../../tests/data/native-release-trust-v1.json"
    ))
    .unwrap()
}
fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap()
}
fn cases(data: &Value) -> &[Value] {
    data["cases"].as_array().unwrap()
}
/// The case, authenticated with the keys it treats as built in.
fn verdict(data: &Value, case: &Value) -> io::Result<Release> {
    let keys: Vec<_> = case["releaseKeys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| text(&data["keys"], name.as_str().unwrap()))
        .collect();
    authenticate_projection(
        text(case, "projection").as_bytes(),
        &keys,
        text(case, "manifest").as_bytes(),
        &decode64(text(case, "signature")).unwrap(),
    )
}
fn named<'a>(data: &'a Value, name: &str) -> &'a Value {
    cases(data)
        .iter()
        .find(|case| case["name"] == name)
        .unwrap()
}

#[test]
fn both_domains_give_the_shared_verdict_and_reason_on_every_input() {
    let data = data();
    assert_eq!(cases(&data).len(), 179);
    for case in cases(&data) {
        let expected = match case["accepts"].as_str() {
            Some(domain) => Ok(domain.to_owned()),
            None => Err(io::Error::from(match text(case, "nativeReason") {
                "Record" => Refusal::Record,
                "Manifest" => Refusal::Manifest,
                "OtherDomain" => Refusal::OtherDomain,
                "Installation" => Refusal::Installation,
                "Key" => Refusal::Key,
                "Signature" => Refusal::Signature,
                other => panic!("{other}"),
            })
            .to_string()),
        };
        assert_eq!(
            verdict(&data, case)
                .map(|release| release.channel)
                .map_err(|error| error.to_string()),
            expected,
            "{}",
            case["name"]
        );
    }
}

/// These readers open what the computer already holds, so a key that signs
/// nothing new still counts.
#[test]
fn a_key_for_records_only_opens_kept_releases() {
    let data = data();
    let marked = cases(&data).iter().filter(|case| {
        case["recordsOnly"].as_array().is_some_and(|names| {
            names
                .iter()
                .any(|name| data["keys"][name.as_str().unwrap()] == signer(case))
        })
    });
    assert_eq!(
        marked.filter(|case| case["accepts"] == "Release").count(),
        2
    );
}
/// The key that a case's record names.
fn signer(case: &Value) -> &str {
    text(case, "projection").lines().nth(5).unwrap()
}

/// One order for every release: the signed number, up to the managed maximum.
#[test]
fn the_sequence_is_the_signed_number() {
    let data = data();
    for name in ["release, largest sequence", "LocalDev, largest sequence"] {
        let release = verdict(&data, named(&data, name)).unwrap();
        assert_eq!(release.sequence, i64::MAX as u64, "{name}");
    }
}

/// Production passes only the built-in list, which is empty and holds none of
/// the throwaway keys.
#[test]
fn production_refuses_every_release_and_keeps_localdev() {
    let data = data();
    assert_eq!(
        serde_json::to_value(RELEASE_KEYS).unwrap(),
        data["builtInKeys"]
    );
    assert_eq!(data["builtInRecordsOnlyKeys"], serde_json::json!([]));
    assert_eq!(RELEASE_INSTALLATION, text(&data, "installation"));
    for case in cases(&data) {
        let projection = text(case, "projection").as_bytes();
        let release = authenticate_bound_projection(
            projection,
            &digest(projection),
            text(case, "manifest").as_bytes(),
            &decode64(text(case, "signature")).unwrap(),
        );
        assert_eq!(
            release.is_ok(),
            case["accepts"] == "LocalDev",
            "{}",
            case["name"]
        );
    }
}

#[test]
fn both_domains_read_the_shared_versions() {
    for case in data()["versions"].as_array().unwrap() {
        let domain = TrustDomain::named(text(case, "domain")).unwrap();
        assert_eq!(
            serde_json::to_value(domain.version_words(text(case, "version"))).unwrap(),
            case["words"],
            "{case}"
        );
    }
}

#[test]
fn each_domain_admits_only_its_own_installations() {
    for (installation, localdev, release) in [
        (RELEASE_INSTALLATION, false, true),
        ("11111111-1111-1111-1111-111111111111", true, false),
        ("", false, false),
    ] {
        assert_eq!(
            TrustDomain::LocalDev.admits_installation(installation),
            localdev
        );
        assert_eq!(
            TrustDomain::Release.admits_installation(installation),
            release
        );
    }
}

#[test]
fn a_release_installer_is_the_signed_one() {
    let data = data();
    let release = verdict(&data, named(&data, "release, right key")).unwrap();
    let path = std::env::temp_dir().join(format!("openblade-release-trust-{}", std::process::id()));
    for case in data["installers"].as_array().unwrap() {
        let bytes = case["bytes"].as_str().unwrap();
        let bytes = if bytes.is_empty() {
            Vec::new()
        } else {
            decode64(bytes).unwrap()
        };
        std::fs::write(&path, bytes).unwrap();
        let accepted = require_installer(&File::open(&path).unwrap(), &release).is_ok();
        assert_eq!(accepted, case["failure"].is_null(), "{}", case["name"]);
    }
    std::fs::remove_file(&path).unwrap();
}

/// The package record and roles.bin name the domain and build of the manifest.
#[test]
fn package_and_role_records_follow_the_domain_of_their_release() {
    let data = data();
    for (name, other, words) in [
        ("release, right key", "LocalDev", [1u16, 2, 3, 0]),
        ("release, nightly", "LocalDev", [1, 2, 3, 4]),
        ("LocalDev", "Release", [65535, 1, 2, 3]),
    ] {
        let case = named(&data, name);
        let release = verdict(&data, case).unwrap();
        let manifest = text(case, "manifest").as_bytes();
        let signature = decode64(text(case, "signature")).unwrap();
        let installation = release.installation_id.replace('-', "");
        let size = release.installer_size.to_string();
        let (manifest_digest, signature_digest) = (digest(manifest), digest(&signature));
        let mut fields = [
            release.channel.as_str(),
            &installation,
            &release.installer_sha256,
            &size,
            &manifest_digest,
            &signature_digest,
            &release.signing_key_id,
        ];
        let bound = |fields: &[&str]| {
            require_release_binding(fields, &installation, &release, manifest, &signature).is_ok()
        };
        assert!(bound(&fields), "{name}");
        fields[0] = other;
        assert!(!bound(&fields), "{name}");

        let recipe = Recipe::with_guardian(false);
        let mut inventory = recipe.inventory_header.to_vec();
        inventory.extend([0xaa; 20]);
        assert_eq!(hex(&[0xaa; 20]), release.source_revision);
        inventory.extend_from_slice(words.map(u16::to_le_bytes).as_flattened());
        for image in 0..recipe.images.len() {
            inventory.extend([image as u8 + 1; 32]);
        }
        assert!(role_digests(&inventory, recipe, &release).is_ok(), "{name}");
        let build = recipe.inventory_header.len() + 20;
        for at in build..build + 8 {
            let mut changed = inventory.clone();
            changed[at] ^= 1;
            assert!(
                role_digests(&changed, recipe, &release).is_err(),
                "{name} {at}"
            );
        }
    }
}
