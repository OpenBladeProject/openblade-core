//! Replays the files managed's `CoolingPadStateStore` wrote and read.
use super::*;
use crate::cooling_pad::pad_model::{Disk, IDENTITY, USER};
use serde_json::Value;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../../tests/data/cooling-pad-vectors.json")).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn store() -> (Store, Disk) {
    let disk = Disk::default();
    (Store::new(Box::new(disk.clone())), disk)
}

/// Loads `file` as `document`, ending in the file a save would write.
fn load(document: &str, name: &str, owner: &str, file: &[u8]) -> Result<Vec<u8>, Fault> {
    let (store, disk) = store();
    let cancel = Cancel::default();
    disk.state().files.insert(name.to_owned(), file.to_vec());
    match document {
        "settings" => {
            let settings = store.load_settings(owner, &cancel)?;
            store.save_settings(owner, &settings, &cancel)?;
        }
        "ownership" => {
            let record = store.load_ownership(&cancel)?.unwrap();
            store.save_ownership(&record, &cancel)?;
        }
        "resume" => {
            assert!(store.load_resume_intent(owner, &cancel)?);
            store.save_resume_intent(owner, true, &cancel)?;
        }
        other => panic!("{other}"),
    }
    Ok(disk.state().files[name].clone())
}

#[test]
fn managed_files_load_and_are_written_byte_for_byte() {
    let vectors = vectors();
    let rows = vectors["documents"].as_array().unwrap();
    assert!(rows.len() >= 6);
    for row in rows {
        let (document, file) = (text(&row["document"]), text(&row["text"]));
        let written = load(
            document,
            text(&row["file"]),
            row["owner"].as_str().unwrap_or(USER),
            file.as_bytes(),
        );
        assert_eq!(written.as_deref(), Ok(file.as_bytes()), "{document}");
    }
}

#[test]
fn the_same_texts_load_as_managed_loads() {
    let vectors = vectors();
    let rows = vectors["loads"].as_array().unwrap();
    let settings = user_file("settings", USER);
    let mut loaded = 0;
    for row in rows {
        let (document, file) = (text(&row["document"]), text(&row["text"]));
        let name = if document == "settings" {
            settings.as_str()
        } else {
            OWNERSHIP
        };
        let result = load(document, name, USER, file.as_bytes());
        let expected = row["loads"].as_bool().unwrap();
        loaded += usize::from(expected);
        assert_eq!(result.is_ok(), expected, "{document} {file}: {result:?}");
    }
    assert!(loaded > 10 && rows.len() - loaded > 20);
}

#[test]
fn a_file_outside_its_size_is_refused_before_it_is_read_as_json() {
    let cancel = Cancel::default();
    let (store, disk) = store();
    store
        .save_settings(USER, &Settings::default(), &cancel)
        .unwrap();
    let name = user_file("settings", USER);
    let mut file = disk.state().files[&name].clone();
    file.resize(MAXIMUM_BYTES, b' ');
    disk.state().files.insert(name.clone(), file.clone());
    assert!(store.load_settings(USER, &cancel).is_ok());
    file.push(b' ');
    for bytes in [file, Vec::new()] {
        disk.state().files.insert(name.clone(), bytes);
        assert_eq!(
            store.load_settings(USER, &cancel),
            Err(Fault::Other(
                "Cooling pad state has an invalid size.".to_owned()
            ))
        );
    }
}

#[test]
fn a_disk_failure_is_never_an_absent_record() {
    let cancel = Cancel::default();
    let (store, disk) = store();
    assert_eq!(store.load_ownership(&cancel), Ok(None));
    assert_eq!(store.load_settled(&cancel), Ok(false));
    for name in ["ownership", "settled", "settings", "resume"] {
        disk.state().refuse_reads = Some(name);
        let refused = match name {
            "ownership" => store.load_ownership(&cancel).map(drop),
            "settled" => store.load_settled(&cancel).map(drop),
            "settings" => store.load_settings(USER, &cancel).map(drop),
            _ => store.load_resume_intent(USER, &cancel).map(drop),
        };
        assert!(matches!(refused, Err(Fault::Io(_))), "{name}");
    }
}

#[test]
fn markers_are_present_or_deleted() {
    let cancel = Cancel::default();
    let (store, disk) = store();
    for present in [true, true, false, false] {
        store.save_settled(present, &cancel).unwrap();
        store.save_resume_intent(USER, present, &cancel).unwrap();
        assert_eq!(store.load_settled(&cancel), Ok(present));
        assert_eq!(store.load_resume_intent(USER, &cancel), Ok(present));
    }
    assert!(disk.state().files.is_empty());
}

#[test]
fn an_incomplete_restoration_record_is_never_saved() {
    use crate::cooling_pad::documents::DeviceSnapshot;
    let cancel = Cancel::default();
    let (store, disk) = store();
    let mut record = Ownership {
        owner: USER.to_owned(),
        baseline: DeviceSnapshot {
            identity: IDENTITY.to_owned(),
            ..DeviceSnapshot::default()
        },
        fan_changed: true,
        lighting_changed: false,
    };
    assert!(store.save_ownership(&record, &cancel).is_err());
    record.fan_changed = false;
    record.lighting_changed = true;
    assert!(store.save_ownership(&record, &cancel).is_err());
    assert!(disk.state().files.is_empty());
}

#[test]
fn settings_outside_their_ranges_are_never_saved() {
    let (store, disk) = store();
    let settings = Settings {
        fixed_rpm: 1,
        ..Settings::default()
    };
    assert!(!settings.is_well_formed());
    let refused = store.save_settings(USER, &settings, &Cancel::default());
    assert!(matches!(refused, Err(Fault::Other(_))));
    assert!(disk.state().files.is_empty());
}

#[test]
fn a_canceled_operation_touches_no_file() {
    let (store, disk) = store();
    let cancel = Cancel::default();
    cancel.request();
    assert_eq!(store.load_ownership(&cancel), Err(Fault::Canceled));
    assert_eq!(store.save_settled(true, &cancel), Err(Fault::Canceled));
    assert_eq!(store.clear_ownership(&cancel), Err(Fault::Canceled));
    assert_eq!(store.load_settled(&cancel), Err(Fault::Canceled));
    assert!(disk.state().changes.is_empty());
}
