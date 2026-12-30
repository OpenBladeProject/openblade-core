//! What a handback names comes from the one-shot record that this Service writes.
//! It is apart from the record's other tests because its expected answer spells
//! the managed names of the controls, which `client_view_guard_tests` keeps out of
//! every file with a Service decision.
use super::tests::entry;
use super::*;

/// Setup's reader takes every entry with a reading from this file and hands
/// it to managed. Its known answers start from the bytes written
/// here, so the two cannot drift apart.
#[test]
fn the_record_is_the_one_a_handback_reads() {
    let vector: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../../tests/Fixtures/Parity/native-handback-record-v2.json"
    ))
    .unwrap();
    let case = &vector["afterCrash"];
    let written = Document {
        version: 2,
        machine: "HOST".into(),
        identity: IDENTITY.into(),
        entries: vec![
            entry(0, Some(false), None, true),
            entry(1, None, Some(1), true),
            entry(2, Some(true), None, false),
            entry(3, Some(true), None, false),
        ],
    };
    let bytes = written.bytes().unwrap();
    assert_eq!(bytes, case["oneShotRecord"].as_str().unwrap().as_bytes());
    let read_back: Vec<i32> = written
        .entries
        .iter()
        .filter(|entry| !entry.write_only())
        .map(|entry| entry.requested.control)
        .collect();
    assert_eq!(read_back, [0, 1, 2]);
    let record: serde_json::Value = serde_json::from_str(case["record"].as_str().unwrap()).unwrap();
    assert_eq!(
        record["oneShot"],
        serde_json::json!({"identity": IDENTITY, "startupAnimation": false, "functionKeyPrimary": 1, "gamingMode": true})
    );
}
