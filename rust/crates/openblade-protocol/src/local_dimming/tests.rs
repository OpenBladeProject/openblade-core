//! The local dimming rules against the rows managed records
//! (`ServiceControlRuntimeTests.NativeLocalDimmingVectors`).
extern crate std;
use super::{ClearPlan, admits_clear, mini_led_panel, plan_clear};
use crate::battery::{self, LOCAL_DIMMING};
use serde_json::Value;
use std::{borrow::ToOwned, vec::Vec};

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../tools/openblade-windows-host/tests/data/local-dimming-vectors.json"
    ))
    .unwrap()
}

fn rows(name: &str) -> Vec<Value> {
    vectors()[name].as_array().unwrap().clone()
}

/// The managed catalog, the two physically validated models included, admits
/// exactly the products native names.
#[test]
fn only_the_managed_models_admit_a_clear() {
    let models = rows("models");
    assert_eq!(models.len(), 25);
    let managed: Vec<u16> = models
        .iter()
        .filter(|row| row["supportsClear"].as_bool().unwrap())
        .map(|row| u16::try_from(row["productId"].as_u64().unwrap()).unwrap())
        .collect();
    assert_eq!(managed, [0x02B7, 0x02B8]);
    let native: Vec<u16> = (0..=u16::MAX).filter(|id| admits_clear(*id)).collect();
    assert_eq!(native, managed);
}

#[test]
fn every_panel_reply_decodes_as_managed_decodes_it() {
    let panels = rows("panels");
    assert_eq!(panels.len(), 258);
    for row in panels {
        let payload: Vec<u8> = row["payload"]
            .as_array()
            .unwrap()
            .iter()
            .map(|byte| u8::try_from(byte.as_u64().unwrap()).unwrap())
            .collect();
        assert_eq!(mini_led_panel(&payload), row["miniLed"].as_bool(), "{row}");
    }
}

#[test]
fn every_power_mode_byte_plans_as_managed_plans_it() {
    let plans = rows("plans");
    assert_eq!(plans.len(), 256);
    for (flags, row) in (0..=u8::MAX).zip(plans) {
        assert_eq!(row["flags"], flags);
        let managed = match row["kind"].as_str().unwrap() {
            "AlreadyClear" => None,
            "Clear" => Some(Ok(u8::try_from(row["value"].as_u64().unwrap()).unwrap())),
            "Blocked" => Some(Err(row["refusal"].as_str().unwrap().to_owned())),
            other => panic!("unknown plan {other}"),
        };
        let native = match plan_clear(flags) {
            ClearPlan::AlreadyClear => None,
            ClearPlan::Write(value) => Some(Ok(value)),
            ClearPlan::Refused(reason) => Some(Err(reason.to_owned())),
        };
        assert_eq!(native, managed, "{flags:02X}");
    }
}

/// A planned write changes bit 0x08 alone, and its result is a byte the
/// shared full-charge guard admits: a Clear leaves nothing on that the guard
/// would have refused to replace.
#[test]
fn a_planned_write_changes_only_local_dimming() {
    let mut planned = Vec::new();
    for flags in 0..=u8::MAX {
        if let ClearPlan::Write(value) = plan_clear(flags) {
            assert_eq!(flags ^ value, LOCAL_DIMMING);
            assert!(battery::temporary_write_admitted(value));
            // The same guard refuses the byte before the Clear.
            assert!(!battery::temporary_write_admitted(flags));
            planned.push((flags, value));
        }
    }
    assert_eq!(planned, [(0x08, 0x00), (0x0C, 0x04)]);
}
