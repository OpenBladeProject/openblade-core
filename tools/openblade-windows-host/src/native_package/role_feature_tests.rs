//! `build/NativeRoleFeatures.json` is the one list of what the release role
//! images are built with. The managed reader's tests check the same file.
use super::capabilities;
use serde_json::Value;
use std::collections::BTreeSet;

const LIST: &str = include_str!("../../../../build/NativeRoleFeatures.json");

fn names(role: &Value, name: &str) -> Vec<String> {
    let values = role[name].as_array().expect("a list").iter();
    values.map(|v| v.as_str().unwrap().to_owned()).collect()
}

fn roles() -> Vec<Value> {
    let list: Value = serde_json::from_str(LIST).unwrap();
    list["roles"].as_array().expect("the roles").clone()
}

#[test]
fn the_package_reader_admits_every_listed_role() {
    let roles = roles();
    assert_eq!(
        roles.iter().map(|r| &r["role"]).collect::<Vec<_>>(),
        ["service", "agent"]
    );
    for role in &roles {
        let features = names(role, "features").join(",");
        let claimed = names(role, "capabilities").join(",");
        capabilities(2, role["role"].as_str().unwrap(), &features, &claimed).unwrap();
    }
}

#[test]
fn every_listed_feature_set_names_all_it_implies() {
    // The release build passes the list to Cargo and compares it with what the
    // image reports, so a feature this manifest newly implies must be reviewed
    // into the list. This finds the difference without a release build.
    let output = std::process::Command::new(env!("CARGO"))
        .args(["metadata", "--no-deps", "--offline", "--format-version=1"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let implied = &metadata["packages"][0]["features"];
    for role in roles() {
        let listed: BTreeSet<_> = names(&role, "features").into_iter().collect();
        for feature in &listed {
            for other in names(implied, feature) {
                assert!(
                    other.contains('/') || listed.contains(&other),
                    "{} implies {other}, which the {} list does not name",
                    feature,
                    role["role"]
                );
            }
        }
    }
}
