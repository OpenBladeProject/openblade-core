//! Portable, lossless thermal history grammar. No filesystem/default suppliers.
use crate::thermal_mutation::{CUSTOM, Preset, progress_follows, settled, valid_progress};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::prelude::rust_2024::*;
use std::{
    collections::{BTreeMap, HashSet},
    fmt, format, io,
    ops::Range,
};
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
pub fn deny() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Thermal history is unresolved or unsupported.",
    )
}
/// Files of a roll that a roll of this journal does not leave.
pub fn deny_roll() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Thermal history holds files of a roll that its journal does not explain.",
    )
}
pub fn digest(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn is_guid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
        && s != "00000000-0000-0000-0000-000000000000"
}
pub const SEGMENT: usize = 1024 * 1024;
pub const ROW: usize = 16384;
pub const CONTRACT: &str = "service-thermal-mutation-v1/rows-v1";
pub const ACTIVE: &str = "thermal-mutation.journal";
pub const STAGING: &str = "thermal-mutation.journal.rollover";
/// The stage of a row, which a roll never leaves.
pub const PENDING: &str = "thermal-mutation.journal.pending";

mod compaction;
mod records;
mod roll;
mod room;
mod rows;
mod segments;
#[cfg(test)]
mod tests;
use compaction::*;
pub use {records::*, roll::*, room::*, rows::*, segments::*};

/// A capacity refusal, with the reason a user reads where one is known.
#[derive(Debug)]
struct PrepublicationCapacity(Option<&'static str>);
impl fmt::Display for PrepublicationCapacity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.unwrap_or("Thermal progress capacity refused before publication; retained cleanup reservation remains intact."))
    }
}
impl std::error::Error for PrepublicationCapacity {}
pub fn capacity_refusal() -> io::Error {
    io::Error::new(io::ErrorKind::StorageFull, PrepublicationCapacity(None))
}
/// `capacity_refusal` that tells the user why and what to do about it.
pub fn capacity_refusal_because(reason: &'static str) -> io::Error {
    io::Error::new(
        io::ErrorKind::StorageFull,
        PrepublicationCapacity(Some(reason)),
    )
}
/// The reason a `capacity_refusal_because` gave.
pub fn capacity_reason(e: &io::Error) -> Option<&'static str> {
    e.get_ref()?.downcast_ref::<PrepublicationCapacity>()?.0
}
pub fn known_capacity_refusal(e: &io::Error) -> bool {
    e.get_ref()
        .is_some_and(|e| e.is::<PrepublicationCapacity>())
}
