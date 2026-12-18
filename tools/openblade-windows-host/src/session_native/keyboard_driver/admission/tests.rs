//! The managed-recorded `admission` rows (`snap-tap-driver-vectors.txt`,
//! written by `SnapTapDriverNativeVectorTests` from
//! `RazerSnapTapDriverAdmission.Evaluate`) replayed through `evaluate` and a
//! scripted supplier.
use std::collections::VecDeque;

use serde_json::Value;

use super::*;

const VECTORS: &str = include_str!("../../../../tests/data/snap-tap-driver-vectors.txt");

fn rows() -> impl Iterator<Item = Vec<&'static str>> {
    VECTORS
        .lines()
        .filter(|line| line.starts_with("admission|"))
        .map(|line| line.split('|').skip(1).collect())
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|value| text(value).unwrap())
        .collect()
}

fn container(value: &Value) -> Container {
    Container(u128::from_str_radix(&value.as_str().unwrap().replace('-', ""), 16).unwrap())
}

fn evidence(value: &Value) -> Evidence {
    Evidence {
        installed: value["Installed"].as_bool().unwrap(),
        trusted: value["Trusted"].as_bool().unwrap(),
        identity: text(&value["Identity"]),
    }
}

/// The recorder's snapshot, serialized by System.Text.Json.
fn snapshot(json: &str) -> Snapshot {
    let value: Value = serde_json::from_str(json).unwrap();
    Snapshot {
        bios_manufacturer: text(&value["BiosManufacturer"]),
        bios_product: text(&value["BiosProduct"]),
        system_manufacturer: text(&value["SystemManufacturer"]),
        system_product: text(&value["SystemProduct"]),
        common: evidence(&value["Common"]),
        device: evidence(&value["Device"]),
        controls: value["Controls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|control| Control {
                path: text(&control["Path"]).unwrap(),
                instance: text(&control["Instance"]).unwrap(),
                service: text(&control["Service"]).unwrap(),
                container: container(&control["Container"]),
                ancestors: strings(&control["Ancestors"]),
            })
            .collect(),
        keyboards: value["Keyboards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|keyboard| Keyboard {
                instance: text(&keyboard["Instance"]).unwrap(),
                upper_filters: strings(&keyboard["Filters"]),
                container: container(&keyboard["Container"]),
                ancestors: strings(&keyboard["Ancestors"]),
            })
            .collect(),
        competing_controller: value["Competing"].as_bool().unwrap(),
        controllers_complete: value["Complete"].as_bool().unwrap(),
        active_console: value["ActiveConsole"].as_bool().unwrap(),
    }
}

fn name(failure: Failure) -> &'static str {
    match failure {
        Failure::UnsupportedModel => "UnsupportedModel",
        Failure::InactiveConsoleSession => "InactiveConsoleSession",
        Failure::IncompleteControllerObservation => "IncompleteControllerObservation",
        Failure::CompetingController => "CompetingController",
        Failure::DriverSetupRequired => "DriverSetupRequired",
        Failure::ManualDriverSetupRequired => "ManualDriverSetupRequired",
        Failure::DriverPackageUntrusted => "DriverPackageUntrusted",
        Failure::DriverFilesUnavailable => "DriverFilesUnavailable",
        Failure::ControlIdentityMismatch => "ControlIdentityMismatch",
        Failure::KeyboardIdentityMismatch => "KeyboardIdentityMismatch",
        Failure::DiscoveryFailed => "DiscoveryFailed",
    }
}

#[test]
fn every_recorded_snapshot_is_admitted_or_refused_as_managed() {
    let mut count = 0;
    for row in rows() {
        let actual = match evaluate(&snapshot(row[1])) {
            Ok(endpoint) => ["None".to_owned(), endpoint.path, endpoint.identity_token],
            Err(failure) => [name(failure).to_owned(), "-".to_owned(), "-".to_owned()],
        };
        assert_eq!(actual, row[2..], "{}", row[0]);
        count += 1;
    }
    assert_eq!(count, 55);
}

#[test]
fn each_model_admits_only_its_own_profile() {
    for row in rows().filter(|row| row[0].starts_with("clean-")) {
        let endpoint = evaluate(&snapshot(row[1])).unwrap();
        assert_eq!(
            format!("clean-{}", endpoint.profile.product_id),
            row[0],
            "{}",
            endpoint.profile.product_name
        );
    }
}

struct Captures(VecDeque<Result<Snapshot, Undiscovered>>);

impl Supplier for Captures {
    fn capture(&mut self) -> Result<Snapshot, Undiscovered> {
        self.0.pop_front().unwrap()
    }
}

#[test]
fn every_resolution_and_currency_check_captures_afresh() {
    let row = rows().find(|row| row[0] == "clean-02E0").unwrap();
    let clean = snapshot(row[1]);
    let moved = Snapshot {
        controls: vec![Control {
            path: clean.controls[0].path.to_lowercase(),
            ..clean.controls[0].clone()
        }],
        ..clean.clone()
    };
    let replaced = Snapshot {
        common: Evidence {
            identity: Some("RZCOMMON-UPDATED".to_owned()),
            ..clean.common.clone()
        },
        ..clean.clone()
    };
    let mut admission = Admission::new(Captures(VecDeque::from([
        Ok(clean.clone()),
        Ok(clean.clone()),
        Ok(replaced),
        Err(Undiscovered),
        Ok(Snapshot {
            active_console: false,
            ..clean
        }),
        Err(Undiscovered),
    ])));
    let endpoint = admission.endpoint().unwrap();
    assert!(admission.is_current(&endpoint));
    // A compatible package update is a new endpoint, never the old one.
    assert!(!admission.is_current(&endpoint));
    assert!(!admission.is_current(&endpoint));
    assert_eq!(admission.endpoint(), Err(Failure::InactiveConsoleSession));
    assert_eq!(admission.endpoint(), Err(Failure::DiscoveryFailed));
    // The path compares ignoring case; the identity does not change with it
    // because it is upper-cased.
    let mut admission = Admission::new(Captures(VecDeque::from([Ok(moved)])));
    assert!(admission.is_current(&endpoint));
}

#[test]
fn the_identity_upper_cases_as_the_invariant_culture() {
    assert_eq!(upper_invariant("aß-ı-é-ſ-ǆ"), "Aß-ı-É-S-Ǆ");
    assert_eq!(
        Container(0x6c5a7b1e_0f3d_4e2a_9b8c_1d2e3f405162).text(),
        "6c5a7b1e-0f3d-4e2a-9b8c-1d2e3f405162"
    );
}
