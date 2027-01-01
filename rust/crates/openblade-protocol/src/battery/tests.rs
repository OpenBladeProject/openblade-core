//! The full-charge refusal against the rows managed records
//! (`ServiceControlRuntimeTests.NativeTemporaryFullChargeVectors`).
extern crate std;
use super::{power_flags_defined, temporary_write_admitted, temporary_write_refusal};
use serde_json::Value;
use std::{string::ToString, vec::Vec};

#[test]
fn every_blocking_combination_names_its_settings_as_managed_does() {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../../tools/openblade-windows-host/tests/data/temporary-full-charge-refusal-vectors.json"
    ))
    .unwrap();
    let rows = vectors["rows"].as_array().unwrap();
    let blocking: Vec<u8> = (0..=u8::MAX)
        .filter(|flags| power_flags_defined(*flags) && !temporary_write_admitted(*flags))
        .collect();
    assert_eq!(blocking.len(), 14);
    assert_eq!(rows.len(), blocking.len());
    for (flags, row) in blocking.into_iter().zip(rows) {
        assert_eq!(row["flags"], flags);
        assert_eq!(
            temporary_write_refusal(flags).unwrap().to_string(),
            row["refusal"].as_str().unwrap()
        );
    }
}
