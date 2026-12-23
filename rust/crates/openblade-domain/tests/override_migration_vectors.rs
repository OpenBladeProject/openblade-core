//! The managed vectors for migrating a stored override document.
//!
//! `ServiceControlRuntimeTests.NativeOverrideMigrationVectors` records what
//! `PersistentOverrideStore.LoadAsync` leaves on disk for each document, and
//! verifies the same file; the host's store-open tests read it too.
#![cfg(feature = "profile-set")]

mod common;

use common::member;
use openblade_domain::profile_set::json::{self, Json};
use openblade_domain::profile_set::migrate_overrides;

const VECTORS: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/override-migration-vectors.json"
);

#[test]
fn every_managed_override_document_migrates_alike() {
    let root = json::parse(VECTORS.as_bytes()).unwrap();
    let Json::Array(cases) = member(&root, "cases") else {
        panic!("the cases are an array");
    };
    let mut failures = Vec::new();
    let mut outcomes = [0, 0, 0];
    let mut schemas = std::collections::BTreeSet::new();
    for case in cases {
        let name = member(case, "name").text().unwrap();
        let stored = case.member("text").map_or_else(
            || json::write(member(case, "document"), false),
            |text| text.text().unwrap().as_bytes().to_vec(),
        );
        let expect = member(case, "expect");
        let (outcome, observed) = match migrate_overrides(&stored) {
            Err(_) => (0, ("refused", None)),
            Ok(None) => (1, ("kept", None)),
            Ok(Some(bytes)) => {
                schemas.extend(member(member(case, "document"), "schemaVersion").integer(0, 100));
                (2, ("migrated", Some(String::from_utf8(bytes).unwrap())))
            }
        };
        outcomes[outcome] += 1;
        let managed = (
            member(expect, "outcome").text().unwrap(),
            expect
                .member("document")
                .map(|text| text.text().unwrap().to_owned()),
        );
        if observed != managed {
            failures.push(format!(
                "{name}\n  native:  {observed:?}\n  managed: {managed:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // Every schema is migrated, the current one where its normalisation
    // changes it.
    assert_eq!(schemas, (1..=11).collect());
    let [refused, kept, migrated] = outcomes;
    assert!(refused >= 25 && kept >= 2 && migrated >= 20, "{outcomes:?}");
}
