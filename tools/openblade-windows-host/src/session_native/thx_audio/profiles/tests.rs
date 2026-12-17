use super::super::wire::MAXIMUM_APPLICATION_PROFILES;
use super::*;
use serde_json::Value;

const VECTORS: &str = include_str!("../../../../tests/data/thx-application-profile-catalog.json");

fn recorded() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

#[test]
fn the_catalog_is_in_strict_ordinal_order_for_its_binary_search() {
    assert!(
        PROFILES.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "the rows must be strictly ascending by ordinal executable name"
    );
    assert_eq!(PROFILES.len(), 231);
    assert!(PROFILES.len() <= MAXIMUM_APPLICATION_PROFILES);
}

#[test]
fn the_catalog_is_the_managed_catalog() {
    let vectors = recorded();
    assert_eq!(
        vectors["maximumProfiles"].as_u64(),
        Some(MAXIMUM_APPLICATION_PROFILES as u64)
    );
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let recorded: Vec<_> = vectors["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["executableName"].as_str().unwrap().to_owned(),
                text(&row["immersivePresetId"]),
                text(&row["competitivePresetId"]),
            )
        })
        .collect();
    let native: Vec<_> = PROFILES
        .iter()
        .map(|(name, immersive, competitive)| {
            (
                (*name).to_owned(),
                immersive.map(str::to_owned),
                competitive.map(str::to_owned),
            )
        })
        .collect();
    assert_eq!(native, recorded);
}

#[test]
fn every_row_resolves_and_nothing_else_does() {
    for (name, immersive, competitive) in PROFILES {
        assert_eq!(
            resolve(name, ApplicationMode::Immersive),
            *immersive,
            "{name}"
        );
        assert_eq!(
            resolve(name, ApplicationMode::Competitive),
            *competitive,
            "{name}"
        );
    }
    // Managed resolves through an ordinal dictionary: no case folding, no
    // trimming and no partial names.
    for name in [
        "",
        "PUBG.EXE",
        "pubg",
        " pubg.exe",
        "pubg.exe ",
        "aaa.exe",
        "zzz.exe",
    ] {
        for mode in [ApplicationMode::Immersive, ApplicationMode::Competitive] {
            assert_eq!(resolve(name, mode), None, "{name:?}");
        }
    }
}
