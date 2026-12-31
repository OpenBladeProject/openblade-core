//! Versioned exact0581 fan evidence. Owned mode proof is deliberately unsettled
//! until independent Automatic release; callback retirement alone cannot hand back.
use crate::{
    fan_recipe::{FanIntent, is_ac_preset},
    thermal_history::{deny, digest},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{io, string::ToString, vec::Vec};
// v3 row grammar adds only progress51: independent Automatic observation tied
// to the exact original owner, without setter claims. Readers ship first.
pub const LEGACY_CONTRACT: &str = "service-fan-mutation-v2/rz09-0581-linked-v1";
pub const PREVIOUS_CONTRACT: &str = "service-fan-mutation-v2/rz09-0581-linked-v2";
pub const CONTRACT: &str = "service-battery-policy-v1/rz09-0581-fan-linked-v3";
/// v4: the v3 grammar for a ManualCurve (`FanIntent::CURVE`) record with
/// its per-channel `targets`. Only curve records use it, and they use only
/// it; v1-v3 rows keep their bytes, and a reader without v4 refuses the row
/// without deleting it.
pub const CURVE_CONTRACT: &str = "service-fan-curve-v1/rz09-0581-fan-linked-v4";
/// Contracts whose fan owner may coexist with battery and temporary-charge
/// rows (v3 and v4).
pub fn coexists(contract: &str) -> bool {
    matches!(contract, CONTRACT | CURVE_CONTRACT)
}
/// Contracts with the 51 close (v2, v3 and v4).
pub fn closes_observed(contract: &str) -> bool {
    matches!(contract, CONTRACT | PREVIOUS_CONTRACT | CURVE_CONTRACT)
}
/// The Reconciled row: a fan, performance or battery request that stopped with
/// its row open, closed by a read-only look. It repeats the request's own row
/// and adds [`Reconciled`]; no other row carries that member.
pub const RECONCILED: u8 = 90;
/// What a Reconciled row closes and what the read showed. Its result is not
/// written down: it follows from the request and these two
/// (`thermal_history::Entry::stage`), so a row cannot claim more than was read.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Reconciled {
    /// The progress of the open row this one closes.
    pub of: u8,
    /// Fan 1 and fan 2 as read (0D/82): the selector and the manual flag. A
    /// battery request reads its one policy register twice instead (07/92),
    /// each time with 0 beside it.
    pub observed: [[u8; 2]; 2],
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FanRecord {
    pub contract: std::string::String,
    pub requested: Value,
    pub intent: FanIntent,
    pub selector: u8,
    pub entry: bool,
    pub source: i32,
    pub preflight: [[u8; 2]; 2],
    pub ids: Vec<[u8; 2]>,
    pub cleanup: Vec<[u8; 2]>,
    /// A return to Automatic that writes Custom: its CPU and GPU levels, set
    /// by two 0D/07 setters after the selector-4 pair and read back by 0D/87.
    /// Absent otherwise, so earlier records keep their bytes and hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<[u8; 2]>,
    /// A v4 curve record's fan 1 (CPU) and fan 2 (GPU) targets, written as
    /// one target pair. Present exactly on v4 rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets: Option<[u16; 2]>,
}
impl FanRecord {
    pub fn setters(&self) -> usize {
        if self.entry || self.custom.is_some() {
            4
        } else {
            2
        }
    }
    pub fn validate(&self) -> io::Result<()> {
        if !matches!(
            self.contract.as_str(),
            CONTRACT | PREVIOUS_CONTRACT | LEGACY_CONTRACT | CURVE_CONTRACT
        ) || !self.curve_admitted()
            || !self.admitted_selector()
            || self.entry && !self.intent.manual()
            || self.ids.len()
                != self.setters()
                    + 1
                    + usize::from(self.entry && is_ac_preset(self.selector))
                    + usize::from(self.custom.is_some())
            || self.cleanup.len() != if self.intent.manual() { 5 } else { 0 }
        {
            return Err(deny());
        }
        let mut seen = [false; 256];
        for pair in self
            .preflight
            .iter()
            .chain(self.ids.iter())
            .chain(self.cleanup.iter())
        {
            for &id in pair {
                if id == 0 || id == 255 || seen[id as usize] {
                    return Err(deny());
                }
                seen[id as usize] = true;
            }
        }
        validate_requested(&self.requested)?;
        if let Some(mode) = self.requested["value"]["value"].as_u64() {
            let rpm = self.requested["settings"]["fixedSpeedRpm"]
                .as_u64()
                .unwrap_or(3700) as u16;
            if FanIntent::requested(mode as u8, rpm) != Some(self.intent) {
                return Err(deny());
            }
        }
        Ok(())
    }
    /// v4 holds exactly the curve records, each with admitted targets; every
    /// other contract keeps `FanIntent::checked` and no targets.
    fn curve_admitted(&self) -> bool {
        if self.contract == CURVE_CONTRACT {
            self.intent == FanIntent::CURVE
                && self.targets.is_some_and(|targets| {
                    targets
                        .iter()
                        .all(|&rpm| FanIntent::checked(1, rpm).is_some_and(|i| i.rpm == rpm))
                })
        } else {
            self.targets.is_none()
                && FanIntent::checked(self.intent.mode, self.intent.rpm) == Some(self.intent)
        }
    }
    /// The selector a record's recipe may write or keep on its power source
    /// (`fan_recipe::Plan`). Readers before one of these rows refuse it.
    /// - External power, unclassified (3) included: Balanced (0), Performance
    ///   (2) and Silent (5) in either direction, and a return to Automatic may
    ///   also write Custom (4) with admitted levels
    ///   (`thermal_mutation::Destination`). The battery selectors (3 and 6)
    ///   are admitted in either direction on classified power, and on
    ///   unclassified power only for a return to Automatic.
    /// - Battery (1): Balanced and the battery selectors in either direction,
    ///   and new targets over fans already manual under Performance or Silent.
    ///   No curve record exists there.
    fn admitted_selector(&self) -> bool {
        use crate::automation::{BATTERY, UNCLASSIFIED_EXTERNAL};
        let automatic = !self.intent.manual();
        if self.source == BATTERY {
            return self.custom.is_none()
                && self.contract != CURVE_CONTRACT
                && match self.selector {
                    0 | 3 | 6 => true,
                    selector => is_ac_preset(selector) && !automatic && !self.entry,
                };
        }
        if !matches!(self.source, 0 | 2 | UNCLASSIFIED_EXTERNAL) {
            return false;
        }
        match (self.selector, self.custom) {
            (0 | 2 | 5, None) => true,
            (3 | 6, None) => automatic || self.source != UNCLASSIFIED_EXTERNAL,
            (crate::thermal_mutation::CUSTOM_SELECTOR, Some([cpu, gpu])) => {
                automatic
                    && crate::thermal_mutation::Destination::custom(cpu.into(), gpu.into(), false)
                        .is_some()
            }
            _ => false,
        }
    }
    /// The settled progress a Reconciled row stands for: 30, manual fans this
    /// request owns, or 50, fans in firmware's hands. `None` where the
    /// reading proves neither, and the row stays open.
    ///
    /// - Both fans Automatic under one selector end the request from any
    ///   progress a setter may have reached, acknowledged or not, and any
    ///   ownership with it (managed `ExactFanControlOwnership.ObserveTopology`).
    /// - Both fans manual under this record's selector are owned only where
    ///   every setter this request sent was acknowledged (an odd progress of
    ///   its entry or target setters). A reading alone never makes an owner.
    pub fn reconciles(&self, reading: &Reconciled) -> Option<u8> {
        let end = 9 + self.setters() as u8 * 2;
        let entering = (10..=end).contains(&reading.of);
        let releasing = self.intent.manual() && matches!(reading.of, 31 | 40..=43);
        let [[selector, flag], other] = reading.observed;
        if !(entering || releasing) || other != [selector, flag] {
            return None;
        }
        match flag {
            0 => matches!(selector, 0 | 2..=7).then_some(50),
            1 => (entering
                && self.intent.manual()
                && reading.of % 2 == 1
                && selector == self.selector)
                .then_some(30),
            _ => None,
        }
    }
    /// Whether a Reconciled row that found manual fans closed the request
    /// before its last setter: OpenBlade owns the fans, but the record's
    /// speeds were not all sent.
    pub fn partial(&self, reading: &Reconciled) -> bool {
        self.reconciles(reading) == Some(30) && reading.of < 9 + self.setters() as u8 * 2
    }
    pub fn hash(&self) -> io::Result<std::string::String> {
        Ok(digest(&serde_json::to_vec(self)?))
    }
    pub fn valid_progress(&self, p: u8) -> bool {
        (p == 51 && closes_observed(&self.contract) && self.intent.manual())
            || matches!(p, 0 | 6 | 50)
            || (10..10 + self.setters() as u8 * 2).contains(&p)
            || self.intent.manual() && matches!(p, 30 | 31 | 40..=43)
    }
    pub fn follows(&self, p: u8, n: u8) -> bool {
        (p == 30 && n == 51 && closes_observed(&self.contract) && self.intent.manual())
            || (p == 0 && matches!(n, 6 | 10))
            || (p >= 10 && p < 9 + self.setters() as u8 * 2 && n == p + 1)
            || (p == 9 + self.setters() as u8 * 2
                && n == if self.intent.manual() { 30 } else { 50 })
            || (self.intent.manual()
                && ((p == 30 && n == 31)
                    || (p == 31 && n == 40)
                    || (matches!(p, 40..=42) && n == p + 1)
                    || (p == 43 && n == 50)))
    }
}
/// A raw fan record: nonnegative integer contracts, and `custom` absent rather
/// than null so both readers bind the same canonical bytes.
pub fn validate_raw(v: &Value) -> io::Result<()> {
    if v.get("custom").is_some_and(Value::is_null) || v.get("targets").is_some_and(Value::is_null) {
        return Err(deny());
    }
    validate_numbers(v)
}
// Fan fields are nonnegative integer contracts. Preserve lexical agreement with
// the managed reader, including rejection of negative zero and exponent forms.
pub fn validate_numbers(v: &Value) -> io::Result<()> {
    match v {
        Value::Number(n) => {
            let value = n.as_u64().ok_or_else(deny)?;
            if n.to_string() != value.to_string() {
                return Err(deny());
            }
        }
        Value::Array(a) => {
            for v in a {
                validate_numbers(v)?;
            }
        }
        Value::Object(o) => {
            for v in o.values() {
                validate_numbers(v)?;
            }
        }
        _ => {}
    }
    Ok(())
}
/// The largest target a model takes, which the write path keeps.
const WRITE_MAXIMUM_RPM: u64 = 5400;
/// Managed `FanControlSettings.MaximumSupportedSpeedRpm`, the largest target
/// managed's decoder admits.
const REPRESENTABLE_MAXIMUM_RPM: u64 = 5500;
pub fn validate_settings(v: &Value) -> io::Result<()> {
    settings_within(v, WRITE_MAXIMUM_RPM)
}
fn settings_within(v: &Value, maximum: u64) -> io::Result<()> {
    fn members(v: &Value, keys: &[&str]) -> io::Result<()> {
        if v.as_object()
            .is_none_or(|o| o.len() != keys.len() || o.keys().any(|k| !keys.contains(&k.as_str())))
        {
            Err(deny())
        } else {
            Ok(())
        }
    }
    let speed = |v: &Value| matches!(v.as_u64(),Some(n)if(2000..=maximum).contains(&n)&&n%100==0);
    members(v, &["mode", "fixedSpeedRpm", "manualCurve"])?;
    if !matches!(v["mode"].as_u64(), Some(0..=3)) || !speed(&v["fixedSpeedRpm"]) {
        return Err(deny());
    }
    let c = &v["manualCurve"];
    members(c, &["cpu", "gpu", "useHigherTemperatureForBoth"])?;
    if !c["useHigherTemperatureForBoth"].is_boolean() {
        return Err(deny());
    }
    for key in ["cpu", "gpu"] {
        let pts = c[key].as_array().ok_or_else(deny)?;
        if !(2..=10).contains(&pts.len()) {
            return Err(deny());
        }
        let mut last = None;
        for p in pts {
            members(p, &["temperatureCelsius", "speedRpm"])?;
            let t = p["temperatureCelsius"].as_u64().ok_or_else(deny)?;
            let rpm = p["speedRpm"].as_u64().ok_or_else(deny)?;
            if !(20..=100).contains(&t)
                || !speed(&p["speedRpm"])
                || last.is_some_and(|(pt, pr)| t <= pt || rpm < pr)
            {
                return Err(deny());
            }
            last = Some((t, rpm));
        }
    }
    Ok(())
}
pub fn validate_requested(v: &Value) -> io::Result<()> {
    requested_within(v, WRITE_MAXIMUM_RPM)
}
/// A request as managed decodes it: a target above the model's maximum is
/// read, so it can be refused with a reply. `validate_requested` still admits
/// every write.
pub fn validate_wire_requested(v: &Value) -> io::Result<()> {
    requested_within(v, REPRESENTABLE_MAXIMUM_RPM)
}
fn requested_within(v: &Value, maximum: u64) -> io::Result<()> {
    let o = v.as_object().ok_or_else(deny)?;
    if o.len() != 2 || !o.contains_key("value") || !o.contains_key("settings") {
        return Err(deny());
    }
    if v["value"].is_null() {
        if !v["settings"].is_null() {
            return Err(deny());
        }
        return Ok(());
    }
    let value = v["value"].as_object().ok_or_else(deny)?;
    if value.len() != 2
        || !matches!(v["value"]["value"].as_u64(), Some(0..=3))
        || !matches!(v["value"]["lifetime"].as_u64(), Some(0..=1))
    {
        return Err(deny());
    }
    if !v["settings"].is_null() {
        settings_within(&v["settings"], maximum)?;
        if v["value"]["value"] != v["settings"]["mode"] {
            return Err(deny());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_owner_scope_survives_retired_request_chains() {
        let vectors: Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-caller-scope-chains.json"
        ))
        .unwrap();
        let mut mismatches = Vec::new();
        for case in vectors["cases"].as_array().unwrap() {
            let raw = case["journal"].as_str().unwrap().as_bytes();
            let valid = case["valid"].as_bool().unwrap();
            let parsed = crate::thermal_history::rows(raw, |_, _| Ok(()));
            if parsed.is_ok() != valid {
                mismatches.push(case["name"].as_str().unwrap());
            }
            if valid {
                assert!(
                    crate::thermal_history::handback_complete(raw).unwrap(),
                    "{}",
                    case["name"]
                );
            }
        }
        assert!(
            mismatches.is_empty(),
            "retained owner scope mismatches: {mismatches:?}"
        );
    }
    /// The managed WindowsNativeFanHistory reader consumes the same vector.
    #[test]
    fn performance_selector_on_limited_power_matches_the_managed_reader() {
        source_vector_matches_the_managed_reader(
            include_str!(
                "../../../../tools/openblade-windows-host/tests/data/fan-history-v3-limited-source.json"
            ),
            2,
        );
    }
    /// Unclassified external power (3); the managed reader consumes the same vector.
    #[test]
    fn performance_selector_on_unclassified_power_matches_the_managed_reader() {
        source_vector_matches_the_managed_reader(
            include_str!(
                "../../../../tools/openblade-windows-host/tests/data/fan-history-v3-unclassified-source.json"
            ),
            3,
        );
    }
    /// A return to Automatic that writes the saved destination directly; the
    /// managed reader consumes the same vector.
    #[test]
    fn destination_return_records_match_the_managed_reader() {
        let v: Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-history-v3-destination-return.json"
        ))
        .unwrap();
        for case in v["cases"].as_array().unwrap() {
            let name = &case["name"];
            validate_raw(&case["fan"]).unwrap();
            let r: FanRecord = serde_json::from_value(case["fan"].clone()).unwrap();
            r.validate().unwrap();
            assert_eq!(
                r.setters(),
                if r.custom.is_some() { 4 } else { 2 },
                "{name}"
            );
            assert_eq!(
                serde_json::to_string(&r).unwrap(),
                case["canonical"].as_str().unwrap(),
                "{name}"
            );
            assert_eq!(r.hash().unwrap(), case["intent"], "{name}");
            let released = case["released"].as_str().unwrap().as_bytes();
            assert!(
                crate::thermal_history::handback_complete(released).unwrap(),
                "{name}"
            );
            let mut last = None;
            crate::thermal_history::rows(released, |e, _| {
                last = Some(e.progress);
                Ok(())
            })
            .unwrap();
            assert_eq!(last, Some(50), "{name}");
        }
        for case in v["rejected"].as_array().unwrap() {
            let refused = validate_raw(&case["fan"]).is_err()
                || serde_json::from_value::<FanRecord>(case["fan"].clone())
                    .map_err(io::Error::from)
                    .and_then(|r| r.validate())
                    .is_err();
            assert!(refused, "{}", case["name"]);
        }
        // An explicit null is refused by the row reader, not only the vector.
        let mut row: Value = serde_json::from_str(
            v["cases"][0]["released"]
                .as_str()
                .unwrap()
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap();
        let line = |row: &Value| [serde_json::to_vec(row).unwrap(), b"\n".to_vec()].concat();
        assert!(crate::thermal_history::rows(&line(&row), |_, _| Ok(())).is_ok());
        row["fan"]["custom"] = Value::Null;
        assert!(crate::thermal_history::rows(&line(&row), |_, _| Ok(())).is_err());
    }
    /// Battery (1) and the battery selectors, recorded by the managed reader
    /// (`NativeFanBatteryHistoryTests`): every admitted record with its
    /// owned and settled chains, and the refusals.
    #[test]
    fn battery_source_records_match_the_managed_reader() {
        let v: Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-history-v3-battery-source.json"
        ))
        .unwrap();
        let cases = v["cases"].as_array().unwrap();
        assert!(cases.len() >= 12);
        for case in cases {
            let name = &case["name"];
            validate_raw(&case["fan"]).unwrap();
            let r: FanRecord = serde_json::from_value(case["fan"].clone()).unwrap();
            r.validate().unwrap();
            assert_eq!(
                serde_json::to_string(&r).unwrap(),
                case["canonical"].as_str().unwrap(),
                "{name}"
            );
            assert_eq!(r.hash().unwrap(), case["intent"], "{name}");
            let settled = case["settled"].as_str().unwrap().as_bytes();
            assert!(
                crate::thermal_history::handback_complete(settled).unwrap(),
                "{name}"
            );
            // Every shorter chain reads too, and leaves a manual owner owed.
            let owned = case["owned"].as_str().unwrap().as_bytes();
            crate::thermal_history::rows(owned, |_, _| Ok(())).unwrap();
            if r.intent.manual() {
                assert!(
                    !crate::thermal_history::handback_complete(owned).unwrap(),
                    "{name}"
                );
            }
        }
        let rejected = v["rejected"].as_array().unwrap();
        assert!(rejected.len() >= 12);
        for case in rejected {
            let refused = validate_raw(&case["fan"]).is_err()
                || serde_json::from_value::<FanRecord>(case["fan"].clone())
                    .map_err(io::Error::from)
                    .and_then(|r| r.validate())
                    .is_err();
            assert!(refused, "{}", case["name"]);
        }
    }
    /// The v4 curve contract, recorded by the managed reader
    /// (`NativeFanCurveHistoryTests`): its records, chains and refusals, and
    /// the v1-v3 records whose bytes and digests it leaves unchanged.
    #[test]
    fn curve_records_match_the_managed_reader_and_leave_earlier_records_unchanged() {
        let v: Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-history-v4.json"
        ))
        .unwrap();
        let cases = v["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 6);
        for case in cases {
            let name = &case["name"];
            validate_raw(&case["fan"]).unwrap();
            let r: FanRecord = serde_json::from_value(case["fan"].clone()).unwrap();
            r.validate().unwrap();
            assert_eq!(r.contract, CURVE_CONTRACT);
            assert_eq!(r.intent, FanIntent::CURVE, "{name}");
            assert!(r.targets.is_some() && r.custom.is_none(), "{name}");
            assert_eq!(
                serde_json::to_string(&r).unwrap(),
                case["canonical"].as_str().unwrap(),
                "{name}"
            );
            assert_eq!(r.hash().unwrap(), case["intent"], "{name}");
            let end = 9 + r.setters() as u8 * 2;
            assert!(r.follows(end, 30) && !r.follows(end, 50), "{name}");
            assert!(r.valid_progress(51) && r.follows(30, 51), "{name}");
            assert!(coexists(&r.contract));
            let owned = case["owned"].as_str().unwrap().as_bytes();
            let released = case["released"].as_str().unwrap().as_bytes();
            assert!(
                crate::thermal_history::rows(owned, |_, _| Ok(())).is_ok(),
                "{name}"
            );
            assert!(
                !crate::thermal_history::handback_complete(owned).unwrap(),
                "{name}"
            );
            assert!(
                crate::thermal_history::handback_complete(released).unwrap(),
                "{name}"
            );
            // Each channel's target is bound by the record's digest.
            let mut swapped = r.clone();
            swapped.targets = r.targets.map(|[a, b]| [b, a]);
            if swapped.targets != r.targets {
                assert_ne!(swapped.hash().unwrap(), r.hash().unwrap(), "{name}");
            }
        }
        let rejected = v["rejected"].as_array().unwrap();
        assert!(rejected.len() >= 19);
        for case in rejected {
            let refused = validate_raw(&case["fan"]).is_err()
                || serde_json::from_value::<FanRecord>(case["fan"].clone())
                    .map_err(io::Error::from)
                    .and_then(|r| r.validate())
                    .is_err();
            assert!(refused, "{}", case["name"]);
        }
        let regression = v["regression"].as_array().unwrap();
        assert!(regression.len() >= 8);
        for case in regression {
            let name = &case["name"];
            validate_raw(&case["fan"]).unwrap();
            let r: FanRecord = serde_json::from_value(case["fan"].clone()).unwrap();
            r.validate().unwrap();
            assert!(
                r.contract != CURVE_CONTRACT && r.targets.is_none(),
                "{name}"
            );
            assert_eq!(
                serde_json::to_string(&r).unwrap(),
                case["canonical"].as_str().unwrap(),
                "{name}"
            );
            assert_eq!(r.hash().unwrap(), case["intent"], "{name}");
        }
        assert!(!coexists(PREVIOUS_CONTRACT) && !coexists(LEGACY_CONTRACT));
    }
    fn source_vector_matches_the_managed_reader(vector: &str, source: i32) {
        let v: Value = serde_json::from_str(vector).unwrap();
        let r: FanRecord = serde_json::from_value(v["fan"].clone()).unwrap();
        assert_eq!((r.selector, r.source), (2, source));
        r.validate().unwrap();
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            v["canonical"].as_str().unwrap()
        );
        assert_eq!(r.hash().unwrap(), v["intent"]);
        let released = v["released"].as_str().unwrap().as_bytes();
        assert!(crate::thermal_history::handback_complete(released).unwrap());
        for case in v["rejected"].as_array().unwrap() {
            let bad: FanRecord = serde_json::from_value(case["fan"].clone()).unwrap();
            assert!(bad.validate().is_err(), "{}", case["name"]);
        }
    }
    /// The host producer and the managed reader consume the same vector: an
    /// owner recorded under Balanced closed by 51 while firmware reports
    /// Automatic fans under Performance. The row carries no observed selector.
    #[test]
    fn foreign_selector_automatic_close_settles_the_owner_in_both_readers() {
        let v: Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-history-v3-foreign-selector-automatic.json"
        ))
        .unwrap();
        let owned = v["owned"].as_str().unwrap().as_bytes();
        let closed = v["closed"].as_str().unwrap().as_bytes();
        assert!(crate::thermal_history::rows(owned, |_, _| Ok(())).is_ok());
        assert!(!crate::thermal_history::handback_complete(owned).unwrap());
        assert!(crate::thermal_history::handback_complete(closed).unwrap());
        let mut last = None;
        crate::thermal_history::rows(closed, |e, _| {
            last = Some(e.clone());
            Ok(())
        })
        .unwrap();
        let last = last.unwrap();
        let r = last.fan.unwrap();
        assert_eq!(
            (last.progress, r.selector, r.contract.as_str()),
            (51, 0, CONTRACT)
        );
    }
    #[test]
    fn complete_cross_scope_histories_are_rejected_and_v3_auto_proof_is_exact() {
        let legacy: Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-history-v2.json"
        ))
        .unwrap();
        for (key, valid) in [
            ("sameScope", true),
            ("foreignSid", false),
            ("foreignSession", false),
        ] {
            assert_eq!(
                crate::thermal_history::handback_complete(legacy[key].as_str().unwrap().as_bytes())
                    .is_ok(),
                valid,
                "{key}"
            );
        }
        let v: Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-history-v3.json"
        ))
        .unwrap();
        let r: FanRecord = serde_json::from_value(v["fan"].clone()).unwrap();
        r.validate().unwrap();
        assert_eq!(r.hash().unwrap(), v["intent"]);
        assert!(r.valid_progress(51));
        assert!(r.follows(30, 51));
        assert!(!r.follows(31, 51));
        for key in [
            "released",
            "observedAutomatic",
            "retiredThenObservedAutomatic",
        ] {
            let raw = v[key].as_str().unwrap().as_bytes();
            assert!(crate::thermal_history::handback_complete(raw).unwrap());
            let mut rows: Vec<Value> = v[key]
                .as_str()
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            rows.last_mut().unwrap()["caller_pid"] = serde_json::json!(99);
            let mut bad = Vec::new();
            for row in rows {
                bad.extend(serde_json::to_vec(&row).unwrap());
                bad.push(10);
            }
            assert!(crate::thermal_history::rows(&bad, |_, _| Ok(())).is_err());
        }
    }
    #[test]
    fn shared_fan_vectors_preserve_mode_target_and_handback_contract() {
        let v: Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-history-v2.json"
        ))
        .unwrap();
        let r: FanRecord = serde_json::from_value(v["fan"].clone()).unwrap();
        r.validate().unwrap();
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            v["canonical"].as_str().unwrap()
        );
        assert_eq!(r.hash().unwrap(), v["intent"]);
        let owned = v["owned"].as_str().unwrap().as_bytes();
        let released = v["released"].as_str().unwrap().as_bytes();
        assert!(crate::thermal_history::rows(owned, |_, _| Ok(())).is_ok());
        assert!(!crate::thermal_history::handback_complete(owned).unwrap());
        assert!(crate::thermal_history::handback_complete(released).unwrap());
        for mut bad in [r.clone(), r.clone(), r.clone()] {
            bad.ids[0][0] = bad.cleanup[0][0];
            assert!(bad.validate().is_err());
        }
        let mut bad = r.clone();
        bad.contract.push('x');
        assert!(bad.validate().is_err());
        for p in [1, 5, 7, 18, 32, 44, 51] {
            assert!(!r.valid_progress(p));
        }
        assert!(!r.follows(30, 50));
        assert!(!r.follows(11, 14));
        assert!(r.follows(43, 50));
        let mut b = Vec::from(owned);
        let mut next: Value =
            serde_json::from_str(v["owned"].as_str().unwrap().lines().next().unwrap()).unwrap();
        next["request"] = serde_json::json!("aaaaaaaa-bbbb-cccc-dddd-000000000002");
        for p in [0, 6] {
            next["progress"] = serde_json::json!(p);
            let row: crate::thermal_history::Entry = serde_json::from_value(next.clone()).unwrap();
            b.extend(serde_json::to_vec(&row).unwrap());
            b.push(10);
        }
        assert!(!crate::thermal_history::handback_complete(&b).unwrap());
        let prior = b.clone();
        let owner = next["owner"].as_str().unwrap().to_string();
        let mut prepared = Vec::from(owned);
        next["progress"] = serde_json::json!(0);
        let row: crate::thermal_history::Entry = serde_json::from_value(next.clone()).unwrap();
        prepared.extend(serde_json::to_vec(&row).unwrap());
        prepared.push(10);
        crate::thermal_history::validate_prepared_retirement(&prepared, &prior, &owner).unwrap();
        for line in v["released"].as_str().unwrap().lines().skip(10) {
            b.extend(line.as_bytes());
            b.push(10);
        }
        assert!(crate::thermal_history::handback_complete(&b).unwrap());
        let mut unsafe_resume = prepared.clone();
        for line in v["released"].as_str().unwrap().lines().skip(10) {
            unsafe_resume.extend(line.as_bytes());
            unsafe_resume.push(10);
        }
        assert!(crate::thermal_history::rows(&unsafe_resume, |_, _| Ok(())).is_err());
    }
    /// The managed reader consumes the same vector
    /// (`NativeThermalHistoryTests`): every history a Reconciled row may
    /// stand in, who owns the fans after it, and the rows both refuse. The
    /// managed reader always knows HyperBoost's rows; this one without the
    /// feature refuses every history that needs them.
    #[test]
    fn reconciled_rows_match_the_managed_reader() {
        let v: Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/thermal-reconcile-v1.json"
        ))
        .unwrap();
        let journal = |case: &Value| -> Vec<u8> {
            case["rows"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|row| {
                    let line = v["rows"][row.as_str().unwrap()].as_str().unwrap();
                    [line.as_bytes(), b"\n"].concat()
                })
                .collect()
        };
        let read = |bytes: &[u8]| crate::thermal_history::rows(bytes, |_, _| Ok(()));
        let known = |case: &Value| case.get("needs").is_none() || cfg!(feature = "hyperboost");
        let accepted = v["accepted"].as_array().unwrap();
        assert!(accepted.len() >= 46);
        for case in accepted {
            let bytes = journal(case);
            if !known(case) {
                assert!(read(&bytes).is_err(), "{}", case["name"]);
                continue;
            }
            read(&bytes).unwrap_or_else(|_| panic!("{}", case["name"]));
            assert_eq!(
                !crate::thermal_history::handback_complete(&bytes).unwrap(),
                case["owned"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
            #[cfg(feature = "hyperboost")]
            assert_eq!(
                crate::thermal_history::hyperboost_owned(&bytes).unwrap(),
                case["hyperBoost"] == true,
                "{}",
                case["name"]
            );
            // Who owns HyperBoost after each of its rows, as the managed reader
            // says it.
            #[cfg(feature = "hyperboost")]
            if let Some(after) = case.get("hyperBoostAfter") {
                let mut end = 0;
                let mut owns = Vec::new();
                for line in bytes.split_inclusive(|b| *b == b'\n') {
                    end += line.len();
                    let owned = crate::thermal_history::hyperboost_owned(&bytes[..end]);
                    owns.push(Value::Bool(owned.unwrap()));
                }
                assert_eq!(*after, Value::Array(owns), "{}", case["name"]);
            }
            // Rust writes the row the vector holds, byte for byte.
            for line in bytes.split_inclusive(|b| *b == b'\n') {
                let entry: crate::thermal_history::Entry = serde_json::from_slice(line).unwrap();
                assert_eq!(serde_json::to_vec(&entry).unwrap(), line[..line.len() - 1]);
            }
        }
        // The Service writes an unowned entry's last three rows at once.
        #[cfg(feature = "hyperboost")]
        {
            let case = accepted
                .iter()
                .find(|case| {
                    case["name"] == "HyperBoost that may be somebody else's after an entry"
                })
                .unwrap();
            let bytes = journal(case);
            let lines: Vec<&[u8]> = bytes.split_inclusive(|b| *b == b'\n').collect();
            let [closed @ .., _, settled] = &lines[..] else {
                unreachable!()
            };
            let settled: crate::thermal_history::Entry = serde_json::from_slice(settled).unwrap();
            assert_eq!(
                crate::thermal_history::settle_hyperboost(
                    &closed.concat(),
                    &settled.request,
                    &settled.owner,
                    bytes.len(),
                )
                .unwrap(),
                bytes
            );
        }
        let refused = v["refused"].as_array().unwrap();
        assert!(refused.len() >= 61);
        for case in refused.iter().filter(|case| known(case)) {
            let bytes = journal(case);
            assert!(read(&bytes).is_err(), "{}", case["name"]);
            // Only the last row is refused.
            let prior = bytes[..bytes.len() - 1]
                .iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |at| at + 1);
            assert!(read(&bytes[..prior]).is_ok(), "{}", case["name"]);
        }
    }
    /// What each progress of a manual entry proves, for every pair of
    /// readings: manual fans are owned only after an acknowledged setter.
    #[test]
    fn a_reading_owns_manual_fans_only_after_an_acknowledged_setter() {
        let v: Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-history-v3.json"
        ))
        .unwrap();
        let record: FanRecord = serde_json::from_value(v["fan"].clone()).unwrap();
        let end = 9 + record.setters() as u8 * 2;
        for of in 0..=u8::MAX {
            let reading = |observed| Reconciled { of, observed };
            let sent = (10..=end).contains(&of);
            let manual = reading([[record.selector, 1]; 2]);
            assert_eq!(
                record.reconciles(&manual),
                (sent && of % 2 == 1).then_some(30),
                "{of}"
            );
            assert_eq!(
                record.partial(&manual),
                sent && of % 2 == 1 && of < end,
                "{of}"
            );
            let automatic = reading([[0, 0]; 2]);
            assert_eq!(
                record.reconciles(&automatic),
                (sent || matches!(of, 31 | 40..=43)).then_some(50),
                "{of}"
            );
            assert!(!record.partial(&automatic), "{of}");
        }
    }
}
