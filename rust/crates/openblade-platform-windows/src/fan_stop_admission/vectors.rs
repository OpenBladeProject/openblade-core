//! The managed vectors the Fan Stop platform edge is pinned against
//! (`tests/OpenBlade.Service.Tests/FanStopPlatformNativeVectorsTests.cs`).

use openblade_domain::profile_set::json::{self, Json};

const VECTORS: &str = include_str!(
    "../../../../../tools/openblade-windows-host/tests/data/fan-stop-platform-vectors.json"
);

/// The rows of `section`.
pub(crate) fn rows(section: &str) -> Vec<Json> {
    let document = json::parse(VECTORS.as_bytes()).expect("the vectors parse");
    match document.member(section) {
        Some(Json::Array(rows)) if !rows.is_empty() => rows.clone(),
        _ => panic!("missing vector section {section}"),
    }
}

/// A row's integer member.
pub(crate) fn int(row: &Json, member: &str) -> i64 {
    row.member(member)
        .and_then(|value| value.integer(i64::MIN, i64::MAX))
        .unwrap_or_else(|| panic!("{} lacks integer {member}", name(row)))
}

/// A row's text member.
pub(crate) fn text<'a>(row: &'a Json, member: &str) -> &'a str {
    row.member(member)
        .and_then(Json::text)
        .unwrap_or_else(|| panic!("{} lacks text {member}", name(row)))
}

/// A row's Boolean member.
pub(crate) fn boolean(row: &Json, member: &str) -> bool {
    row.member(member)
        .and_then(Json::boolean)
        .unwrap_or_else(|| panic!("{} lacks Boolean {member}", name(row)))
}

/// A row's array-of-text member.
pub(crate) fn texts(row: &Json, member: &str) -> Vec<String> {
    match row.member(member) {
        Some(Json::Array(items)) => items
            .iter()
            .map(|item| {
                item.text()
                    .unwrap_or_else(|| panic!("{} has a non-text {member} item", name(row)))
                    .to_owned()
            })
            .collect(),
        _ => panic!("{} lacks text array {member}", name(row)),
    }
}

/// A row's array member, if present.
#[cfg(feature = "fan-stop-port")]
pub(crate) fn array<'a>(row: &'a Json, member: &str) -> Option<&'a [Json]> {
    match row.member(member)? {
        Json::Array(items) => Some(items),
        _ => panic!("{} has a non-array {member}", name(row)),
    }
}

/// An array item as an integer.
#[cfg(feature = "fan-stop-port")]
pub(crate) fn item(value: &Json) -> i64 {
    value
        .integer(i64::MIN, i64::MAX)
        .or_else(|| value.boolean().map(i64::from))
        .expect("an integer or Boolean item")
}

pub(crate) fn name(row: &Json) -> &str {
    row.member("name")
        .and_then(Json::text)
        .unwrap_or("<unnamed>")
}
