//! Managed `Blade16KeyboardLightingLayout`: the exact RZ09-0581 MCU source
//! maps the matrix projection reads, loaded from the managed embedded
//! resource `Blade16KeyboardLightingLayout.json` once per process and refused
//! unless its pin and every reviewed source identity managed requires hold.
//! A refused fixture leaves the matrix inadmissible (`lighting_admission`),
//! as managed's static constructor fails its lighting factory.
//!
//! `Source` holds what those checks compare with, so another exact model loads
//! its own fixture through them. Every value of a `Source` is that model's.
use super::{DEVICE, MODEL};
use openblade_protocol::lighting::matrix::{CANVAS_HOLES, COLUMNS, KeyboardLayout, SLOT_COUNT};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::OnceLock};

/// The managed embedded resource, exact bytes.
const FIXTURE: &[u8] = include_bytes!(
    "../../../../../../src/OpenBlade.Contracts/Fixtures/Blade16KeyboardLightingLayout.json"
);
/// Managed `FixtureSha256`, which the semantic admission's
/// `matrix.sourceLayoutSha256` also names.
pub(super) const FIXTURE_SHA256: &str =
    "187711408FC0667273CABB19A1CB73B57CA53F98688993BA76E7352A8F2AE0FB";
const SOURCE: Source = Source {
    fixture: FIXTURE,
    sha256: FIXTURE_SHA256,
    model: MODEL,
    device: DEVICE,
    image_length: 57764,
    image_sha256: "90bbe0d8dd1ca31614a2465c7c8821347b2a667606c39bedadbd59b98886344f",
    table_offsets: [0xb345, 0xb915, 0xbdb5, 0xc7bd, 0xcce5, 0xd1b5],
    canvas_table: 0xb345,
    stored_byte: 0x1000_1990,
    selection: expected_selection,
    canvas_holes: CANVAS_HOLES,
    union_holes: [0, 17, 34, 51, 65, 68, 81, 85, 92],
    canvas_keys: &[],
};

/// One exact model's reviewed layout fixture and the source identities
/// managed's static constructor requires of it.
pub(super) struct Source {
    /// The managed embedded resource, exact bytes, and its uppercase SHA-256.
    pub(super) fixture: &'static [u8],
    pub(super) sha256: &'static str,
    pub(super) model: &'static str,
    /// The USB vendor and product IDs.
    pub(super) device: (u16, u16),
    pub(super) image_length: u64,
    pub(super) image_sha256: &'static str,
    /// The six physical tables, and the one the canvas is.
    pub(super) table_offsets: [u64; 6],
    pub(super) canvas_table: u64,
    /// The RAM address of the layout byte 00/86 returns.
    pub(super) stored_byte: u64,
    /// The firmware branch, table, auxiliary table and record count of each
    /// layout byte.
    pub(super) selection: fn(u8) -> [u64; 4],
    pub(super) canvas_holes: [usize; 16],
    /// The slots no table gives a key.
    pub(super) union_holes: [usize; 9],
    /// Canvas slots that stand for another key than their own table entry,
    /// with that key's usage.
    pub(super) canvas_keys: &'static [(usize, u8)],
}

impl Source {
    /// The verified maps, or `None` when the fixture fails any check.
    pub(super) fn load(&self) -> Option<SourceMaps> {
        load(self.fixture, self)
    }
}

/// The verified maps: the six physical tables, the table each layout byte
/// selects, and the usage each canvas slot stands for.
pub(crate) struct SourceMaps {
    tables: Vec<[u8; SLOT_COUNT]>,
    selector: [u8; 256],
    canvas: [u8; SLOT_COUNT],
}

impl SourceMaps {
    pub(crate) fn layout(&self) -> KeyboardLayout<'_> {
        KeyboardLayout {
            canvas: &self.canvas,
            tables: &self.tables,
            selector: &self.selector,
        }
    }
}

/// The verified maps, or `None` when the fixture fails any check.
pub(crate) fn source_maps() -> Option<&'static SourceMaps> {
    static MAPS: OnceLock<Option<SourceMaps>> = OnceLock::new();
    MAPS.get_or_init(|| SOURCE.load()).as_ref()
}

/// Managed `ExpectedSelection`: the reviewed firmware branch, table,
/// auxiliary table and record count of each layout byte.
fn expected_selection(id: u8) -> [u64; 4] {
    match id {
        0 | 1 | 5 | 11 => [0x5cd8, 0xb345, 0xb1cd, 47],
        8 => [0x5d00, 0xbdb5, 0xbc45, 46],
        9 => [0x5ce8, 0xb915, 0xb675, 84],
        7 => [0x5d46, 0xcce5, 0xcaed, 63],
        12 => [0x5d10, 0xd1b5, 0xd015, 52],
        3 => [0x5d3a, 0xc7bd, 0xc605, 55],
        4 => [0x5d2e, 0xc7bd, 0xc42d, 59],
        14 | 16 => [0x5d22, 0xc7bd, 0xc26d, 56],
        _ => [0x5d56, 0xc7bd, 0xc0e5, 49],
    }
}

fn number(value: &Value) -> Option<u64> {
    value.as_u64()
}

fn byte(value: &Value) -> Option<u8> {
    number(value).and_then(|value| u8::try_from(value).ok())
}

fn slots(value: &Value) -> Option<Vec<usize>> {
    value
        .as_array()?
        .iter()
        .map(|slot| number(slot).and_then(|slot| usize::try_from(slot).ok()))
        .collect()
}

/// Managed's static constructor, each `Require` in its order.
fn load(bytes: &[u8], source: &Source) -> Option<SourceMaps> {
    let digest: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    if digest != source.sha256 {
        return None;
    }
    verify(&serde_json::from_slice(bytes).ok()?, source)
}

fn verify(root: &Value, source: &Source) -> Option<SourceMaps> {
    let identity = number(&root["schemaVersion"]) == Some(1)
        && root["model"] == source.model
        && number(&root["vendorId"]) == Some(u64::from(source.device.0))
        && number(&root["productId"]) == Some(u64::from(source.device.1))
        && number(&root["rows"]) == Some((SLOT_COUNT / COLUMNS) as u64)
        && number(&root["columns"]) == Some(COLUMNS as u64)
        && number(&root["recordSize"]) == Some(8)
        && number(&root["source"]["imageLength"]) == Some(source.image_length)
        && root["source"]["imageSha256"] == source.image_sha256;
    if !identity {
        return None;
    }
    let mut tables = Vec::new();
    let mut offsets = Vec::new();
    let mut declared = BTreeMap::new();
    let mut union = [false; SLOT_COUNT];
    for table in root["tables"].as_array()? {
        let offset =
            number(&table["offset"]).filter(|offset| source.table_offsets.contains(offset))?;
        let usages: Vec<u8> = table["hidUsages"]
            .as_array()?
            .iter()
            .map(byte)
            .collect::<Option<_>>()?;
        let usages: [u8; SLOT_COUNT] = usages.try_into().ok()?;
        if number(&table["length"]) != Some((SLOT_COUNT * 8) as u64) || offsets.contains(&offset) {
            return None;
        }
        let holes: Vec<usize> = (0..SLOT_COUNT).filter(|&slot| usages[slot] == 0).collect();
        let mut keys: Vec<u8> = usages.iter().copied().filter(|&usage| usage != 0).collect();
        keys.sort_unstable();
        keys.dedup();
        if slots(&table["holes"])? != holes
            || number(&table["nonzeroCount"]) != Some((SLOT_COUNT - holes.len()) as u64)
            || keys.len() != SLOT_COUNT - holes.len()
        {
            return None;
        }
        for id in table["layoutIds"].as_array()? {
            if declared.insert(byte(id)?, offset).is_some() {
                return None;
            }
        }
        for (slot, key) in union.iter_mut().enumerate() {
            *key |= usages[slot] != 0;
        }
        offsets.push(offset);
        tables.push(usages);
    }
    if tables.len() != source.table_offsets.len() || declared.len() != 256 {
        return None;
    }
    let selector = &root["selector"];
    let entries = selector["allByteValues"].as_array()?;
    if number(&selector["storedByteAddress"]) != Some(source.stored_byte)
        || selector["query"] != "00/86"
        || number(&selector["queryPayloadIndex"]) != Some(0)
        || entries.len() != 256
    {
        return None;
    }
    let mut selection = [None; 256];
    for entry in entries {
        let id = byte(&entry["layoutId"])?;
        let actual = [
            "branchOffset",
            "tableOffset",
            "auxiliaryTableOffset",
            "auxiliaryRecordCount",
        ]
        .map(|member| number(&entry[member]));
        let expected = (source.selection)(id);
        if selection[usize::from(id)].is_some()
            || actual != expected.map(Some)
            || declared.get(&id) != Some(&expected[1])
        {
            return None;
        }
        let table = offsets.iter().position(|&offset| offset == expected[1])?;
        selection[usize::from(id)] = Some(u8::try_from(table).ok()?);
    }
    let selector = selection.map(|table| table.unwrap_or(u8::MAX));
    let table = offsets
        .iter()
        .position(|&offset| offset == source.canvas_table)?;
    let mut canvas = tables[table];
    let canvas_holes: Vec<usize> = (0..SLOT_COUNT).filter(|&slot| canvas[slot] == 0).collect();
    let union_holes: Vec<usize> = (0..SLOT_COUNT).filter(|&slot| !union[slot]).collect();
    if selector.contains(&u8::MAX)
        || canvas_holes != source.canvas_holes
        || union_holes != source.union_holes
        || slots(&root["unionHoles"])? != union_holes
    {
        return None;
    }
    for &(slot, usage) in source.canvas_keys {
        canvas[slot] = usage;
    }
    Some(SourceMaps {
        tables,
        selector,
        canvas,
    })
}

#[cfg(test)]
mod tests;
