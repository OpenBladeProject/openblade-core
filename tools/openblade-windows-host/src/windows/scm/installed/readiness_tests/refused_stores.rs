//! Saved configurations another writer left beside a journal or a Driver-mode
//! record that says OpenBlade has something to hand back.
use super::*;

const RECORD: &str = "battery-configuration.commit.json.recovery-required";

pub(super) type Damage = fn(&MemoryFiles);

fn edited(files: &MemoryFiles, name: &str, edit: impl FnOnce(&mut Value)) {
    let mut document = files.document(name);
    edit(&mut document);
    files.put(name, document);
}
/// Every kind, and whether managed quarantines it.
pub(super) const STORES: [(&str, bool, Damage); 6] = [
    ("a valid store", false, |_| {}),
    ("an unknown profile member", true, |files| {
        edited(files, "profiles.json", |document| {
            document["profiles"]["pluggedIn"]["unknown"] = json!(1);
        });
        files.commit_configuration();
    }),
    ("a lighting brightness of 200", true, |files| {
        edited(files, "profiles.json", |document| {
            document["profiles"]["pluggedIn"]["lighting"]["brightness"] = json!(200);
        });
        files.commit_configuration();
    }),
    ("an unknown preferences member", true, |files| {
        edited(files, "battery-preferences.json", |document| {
            document["preferences"]["unknown"] = json!(1);
        });
        files.commit_configuration();
    }),
    ("an unfinished transaction", true, |files| {
        files.put(RECORD, json!({}));
    }),
    ("documents their marker does not commit", true, |files| {
        edited(files, "profiles.json", |document| {
            document["profiles"]["pluggedIn"]["performance"] = json!(2);
        });
    }),
];
pub(super) fn unknown_member() -> Damage {
    STORES[1].2
}
