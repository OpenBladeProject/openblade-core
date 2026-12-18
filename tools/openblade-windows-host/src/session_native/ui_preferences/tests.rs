//! The managed vectors (`ui-preference-vectors.json`) replayed through both
//! reads, and the recorded schema's own checks.
use serde_json::Value;

use super::{Read, bind, enum_value, json, schema};

pub(in crate::session_native) const VECTORS: &str =
    include_str!("../../../tests/data/ui-preference-vectors.json");

/// Each recorded row and the file content it describes.
pub(in crate::session_native) fn rows() -> Vec<(Value, Option<Vec<u8>>)> {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    vectors["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row.clone(), content(row)))
        .collect()
}

fn content(row: &Value) -> Option<Vec<u8>> {
    let mut bytes = if let Some(encoded) = row["base64"].as_str() {
        base64(encoded)
    } else {
        row["content"].as_str()?.as_bytes().to_vec()
    };
    if let Some(size) = row["size"].as_u64() {
        let text = String::from_utf8(bytes).unwrap();
        let bom = if row["bom"] == true { 3 } else { 0 };
        let padding = size as usize - bom - (text.len() - "PAD".len());
        bytes = text.replace("PAD", &"x".repeat(padding)).into_bytes();
    }
    if row["bom"] == true {
        bytes.splice(0..0, *b"\xEF\xBB\xBF");
    }
    Some(bytes)
}

fn base64(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::new();
    let (mut bits, mut count) = (0u32, 0);
    for digit in text.bytes().take_while(|&digit| digit != b'=') {
        let value = ALPHABET
            .iter()
            .position(|&candidate| candidate == digit)
            .unwrap();
        bits = bits << 6 | value as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    bytes
}

#[test]
fn both_reads_fall_back_where_managed_does() {
    let rows = rows();
    assert!(rows.len() > 2000, "{} rows", rows.len());
    let mut differences = Vec::new();
    for (row, content) in &rows {
        let case = row["case"].as_str().unwrap();
        let preferences = bind(content.as_deref(), Read::Preferences);
        let expected_thx = row["thx"].as_bool().unwrap();
        let actual_thx = preferences
            .as_ref()
            .is_ok_and(|preferences| preferences.enabled("thxAudioIntegrationEnabled"));
        if (row["load"] == "read") != (preferences.is_ok() && content.is_some())
            || actual_thx != expected_thx
        {
            differences.push(format!("load {case}: {}", row["load"]));
        }
        let input = bind(content.as_deref(), Read::Input);
        let expected_read = row["source"] == "read";
        let observed = input
            .as_ref()
            .is_ok_and(|input| input.enabled("thxAudioIntegrationEnabled"));
        if input.is_ok() != expected_read
            || (expected_read && observed != row["observedThx"].as_bool().unwrap())
        {
            differences.push(format!("source {case}: {}", row["source"]));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn a_missing_file_binds_every_member_at_its_default() {
    for read in [Read::Preferences, Read::Input] {
        let preferences = bind(None, read).unwrap();
        assert!(preferences.member("thxAudioIntegrationEnabled").is_none());
    }
}

#[test]
fn the_recorded_schema_loads_and_a_changed_setting_refuses_it() {
    let recorded = include_str!("schema.json");
    let schema = schema::load(recorded).expect("the recorded schema loads");
    assert_eq!(schema.dashboard_version, 2);
    for (from, to) in [
        (
            "\"propertyNameCaseInsensitive\": true",
            "\"propertyNameCaseInsensitive\": false",
        ),
        ("\"maxDepth\": 64", "\"maxDepth\": 32"),
        ("\"kind\": \"dateTimeOffset\"", "\"kind\": \"timeSpan\""),
        (
            "\"KeyboardInputBackendJsonConverter\"",
            "\"FutureJsonConverter\"",
        ),
    ] {
        assert!(recorded.contains(from), "{from}");
        assert!(
            schema::load(&recorded.replacen(from, to, 1)).is_none(),
            "{to}"
        );
    }
}

#[test]
fn enum_values_follow_the_string_enum_converter() {
    let value = |text: &str| {
        let json = json::parse(text.as_bytes()).unwrap();
        enum_value("SpecialKeySlot", &json)
    };
    assert_eq!(value("\"m3\""), Some(2));
    assert_eq!(value("\" M2 , M3 ,\""), Some(1 | 2));
    assert_eq!(value("\"+0004\""), Some(4));
    assert_eq!(value("17"), Some(17));
    assert_eq!(value("\"M2,,M3\""), None);
    assert_eq!(value("\"M9\""), None);
    assert_eq!(value("1.0"), None);
    assert_eq!(enum_value("FutureEnum", &json::Json::Null), None);
}

#[test]
fn the_parser_keeps_strings_as_written_and_checks_only_their_escapes() {
    assert!(json::parse(b"{\"a\":\"\\ud800\",\"b\":\"\xFF\"}").is_ok());
    assert!(json::parse(b"{\"a\":\"\\x\"}").is_err());
    assert!(json::parse(b"[\"\\u12\"]").is_err());
    let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    assert!(json::parse(nested(64).as_bytes()).is_ok());
    assert!(json::parse(nested(65).as_bytes()).is_err());
}
