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
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PerformanceOverride {
    pub value: i32,
    pub lifetime: u8,
    pub custom_performance: Option<Value>,
    pub gpu_clock_tuning: Option<Value>,
}
impl PerformanceOverride {
    /// Managed `PerformanceOverride.IsWellFormed` over the native values: a
    /// preset destination carries no Custom settings, and Custom (5) carries
    /// well-formed ones. Model capability is policy, checked when selected.
    pub fn validate(&self) -> io::Result<()> {
        let custom = self.custom_performance.as_ref();
        let well_formed = if self.value == CUSTOM {
            custom.is_some_and(|v| validate_custom_performance(v).is_ok())
        } else {
            Preset::from_wire(self.value).is_some() && custom.is_none()
        };
        if !well_formed || self.lifetime > 1 {
            return Err(invalid("unsupported or invalid thermal override"));
        }
        if let Some(gpu) = &self.gpu_clock_tuning {
            validate_gpu_tuning(gpu)?;
            // Legacy Custom offsets and GPU tuning are exclusive.
            if custom.is_some_and(|v| v.get("gpuClockOffsets").is_some_and(|o| !o.is_null())) {
                return Err(invalid("unsupported or invalid thermal override"));
            }
        }
        Ok(())
    }
}

/// Managed `CustomPerformanceSettings.IsWellFormed`: defined CPU and GPU
/// levels (Low 0 to Boost 3), the optional maximum-fan flag and optional legacy GPU offsets. Numbers must be in their
/// canonical integer form, so the managed reader's intent digest agrees.
pub fn validate_custom_performance(v: &Value) -> io::Result<()> {
    let level = |key: &str| {
        v[key]
            .as_u64()
            .is_some_and(|n| n <= 3 && canonical_integer(&v[key]))
    };
    let members = v.as_object().is_some_and(|o| {
        o.keys()
            .all(|k| ["cpu", "gpu", "maximumFans", "gpuClockOffsets"].contains(&k.as_str()))
    });
    if !members
        || !level("cpu")
        || !level("gpu")
        || v.get("maximumFans").is_some_and(|f| !f.is_boolean())
        || v.get("gpuClockOffsets")
            .is_some_and(|o| !o.is_null() && !valid_offsets(o, true))
    {
        return Err(invalid("unsupported or invalid thermal override"));
    }
    Ok(())
}

// An integer written as serde_json writes it back: no fraction, exponent or
// negative zero (arbitrary_precision keeps the original text).
fn canonical_integer(value: &Value) -> bool {
    let text = value.to_string();
    value
        .as_i64()
        .map(|n| n.to_string())
        .or_else(|| value.as_u64().map(|n| n.to_string()))
        == Some(text)
}

// Managed GpuClockOffsetSettings bounds; `canonical` also requires each number
// in its canonical integer form.
fn valid_offsets(value: &Value, canonical: bool) -> bool {
    value.as_object().is_some_and(|o| {
        o.len() == 2
            && o.keys()
                .all(|k| ["coreMegahertz", "memoryMegahertz"].contains(&k.as_str()))
    }) && ["coreMegahertz", "memoryMegahertz"].iter().all(|k| {
        value[k].as_i64().is_some_and(|n| {
            (-10000..=10000).contains(&n) && (!canonical || canonical_integer(&value[k]))
        })
    })
}

// Shared by saved intent and typed requests. Managed GpuClockTuningSettings
// emits EffectiveOffsets as a computed property (Profiles.cs); it grants no
// extra intent and must agree with Enabled/Offsets when it is present.
pub fn validate_gpu_tuning(gpu: &Value) -> io::Result<()> {
    let valid_offsets = |value: &Value| valid_offsets(value, false);
    if gpu.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !["enabled", "offsets", "effectiveOffsets"].contains(&k.as_str()))
    }) || !gpu["enabled"].is_boolean()
        || !valid_offsets(&gpu["offsets"])
    {
        return Err(invalid("unsupported or invalid thermal override"));
    }
    if let Some(effective) = gpu.get("effectiveOffsets") {
        let expected = if gpu["enabled"] == true {
            gpu["offsets"].clone()
        } else {
            serde_json::json!({"coreMegahertz":0,"memoryMegahertz":0})
        };
        if !valid_offsets(effective) || effective != &expected {
            return Err(invalid("inconsistent computed GPU offsets"));
        }
    }
    Ok(())
}

pub fn validate_json_members(bytes: &[u8]) -> serde_json::Result<()> {
    serde_json::from_slice::<StrictJson>(bytes).map(|_| ())
}

// Validate nested members in one streaming pass. No payload numbers are
// interpreted here, including arbitrary-precision numbers.
struct StrictJson;

impl<'de> Deserialize<'de> for StrictJson {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Self)
    }
}

impl<'de> Visitor<'de> for StrictJson {
    type Value = Self;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("configuration JSON without duplicate properties")
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self, M::Error> {
        let mut seen = HashSet::new();
        while let Some((key, _)) = map.next_entry::<String, StrictJson>()? {
            if !seen.insert(key) {
                return Err(de::Error::custom("duplicate configuration property"));
            }
        }
        Ok(self)
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self, S::Error> {
        while seq.next_element::<StrictJson>()?.is_some() {}
        Ok(self)
    }
}

pub const SEGMENT: usize = 1024 * 1024;
pub const ROW: usize = 16384;
pub const CONTRACT: &str = "service-thermal-mutation-v1/rows-v1";
pub const ACTIVE: &str = "thermal-mutation.journal";
pub const STAGING: &str = "thermal-mutation.journal.rollover";
/// The stage of a row, which a roll never leaves.
pub const PENDING: &str = "thermal-mutation.journal.pending";
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tfc: Option<crate::temporary_charge_history::TemporaryChargeRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery: Option<crate::battery_history::BatteryRecord>,
    pub request: String,
    pub owner: String,
    pub user_sid: String,
    pub caller_pid: u32,
    pub session: u32,
    pub requested: Option<PerformanceOverride>,
    pub destination: i32,
    pub intent: String,
    pub progress: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan: Option<crate::fan_history::FanRecord>,
    /// Present exactly on a Reconciled row (`fan_history::RECONCILED`), so
    /// every other row keeps its bytes. A reader without it refuses the row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconciled: Option<crate::fan_history::Reconciled>,
}
impl Entry {
    /// The progress this row leaves its request at: a Reconciled row stands
    /// for the owned (30) or the Automatic (50) row its reading proves, and
    /// every other row for its own. `None` for a Reconciled row that proves
    /// neither, which no reader admits.
    pub fn stage(&self) -> Option<u8> {
        if self.progress != crate::fan_history::RECONCILED {
            return Some(self.progress);
        }
        self.fan.as_ref()?.reconciles(self.reconciled.as_ref()?)
    }
    /// Whether this row took manual fans that a later row must hand back.
    pub fn owns_fans(&self) -> bool {
        self.fan.is_some() && self.stage() == Some(30)
    }
    /// The longest row this fan request may still write, for capacity
    /// reservations: a Reconciled one, which may replace its 30 and its 50.
    pub fn widest_fan_row(&self) -> Self {
        Self {
            progress: crate::fan_history::RECONCILED,
            reconciled: Some(crate::fan_history::Reconciled {
                of: 43,
                observed: [[7, 1]; 2],
            }),
            ..self.clone()
        }
    }
    /// Whether this row left the fans in firmware's hands.
    pub fn ends_fans(&self) -> bool {
        self.fan.is_some() && matches!(self.stage(), Some(50 | 51))
    }
}
/// Whether a row claims owned HyperBoost (`thermal_mutation::HYPERBOOST`)
/// with a requested override: the entry stores no intent, so its rows carry
/// none. Without owned HyperBoost the destination has no chain and is refused
/// by `valid_progress`.
fn hyperboost_requested(e: &Entry) -> bool {
    #[cfg(feature = "hyperboost")]
    return e.destination == crate::thermal_mutation::HYPERBOOST && e.requested.is_some();
    #[cfg(not(feature = "hyperboost"))]
    {
        let _ = e;
        false
    }
}
pub fn battery_fan_binding(e: &Entry) -> io::Result<String> {
    let fan = e.fan.as_ref().ok_or_else(deny)?;
    Ok(digest(&lines(
        "OpenBlade.BatteryFanOwner.v1",
        &[
            e.request.clone(),
            e.owner.clone(),
            e.user_sid.clone(),
            e.caller_pid.to_string(),
            e.session.to_string(),
            fan.hash()?,
        ],
    )))
}
/// Validate complete rows without retaining the lifetime log. Callback joins each
/// original row to authenticated owner/producer custody; no current-owner relabel.
pub fn rows(
    bytes: &[u8],
    visit: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<(u64, Option<Entry>)> {
    rows_from(bytes, None, visit).map(|rows| (rows.records, rows.last))
}
/// The owners still live after a run of rows, as `rows` admits each row
/// against them.
#[derive(Default)]
pub struct Owners {
    /// The fan row that took manual fans (`Entry::owns_fans`) and has not
    /// handed them back (`Entry::ends_fans`).
    pub fan: Option<Entry>,
    /// The temporary-charge enable that settled (72 or 73) with the charge
    /// enabled, until another temporary-charge request settles.
    pub temporary: Option<Entry>,
    /// The Confirmed row that leaves HyperBoost owned (`hyperboost_owned`).
    pub hyperboost: Option<Entry>,
}
impl Owners {
    fn bytes(&self) -> io::Result<Vec<u8>> {
        Ok(serde_json::to_vec(&[
            &self.fan,
            &self.temporary,
            &self.hyperboost,
        ])?)
    }
    fn any(&self) -> bool {
        self.fan.is_some() || self.temporary.is_some() || self.hyperboost.is_some()
    }
}
/// What a run of rows ends as.
struct Rows {
    records: u64,
    last: Option<Entry>,
    owners: Owners,
    settled: Boundary,
}
/// The end of the last row that settled with nothing live after it: the bytes
/// and rows up to there and the last of them. All zero where no row did.
#[derive(Default)]
struct Boundary {
    length: usize,
    records: u64,
    last: Option<Entry>,
}
/// `rows`, with the owners its rows leave live.
pub fn rows_with_owners(
    bytes: &[u8],
    visit: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<(u64, Option<Entry>, Owners)> {
    rows_from(bytes, None, visit).map(|rows| (rows.records, rows.last, rows.owners))
}
fn rows_from(
    bytes: &[u8],
    mut last: Option<Entry>,
    mut visit: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<Rows> {
    if bytes.len() > SEGMENT || !bytes.is_empty() && !bytes.ends_with(b"\n") {
        return Err(deny());
    }
    let mut owned = last.as_ref().filter(|e| e.owns_fans()).cloned();
    let mut temporary_owner: Option<Entry> = None;
    // The automatic cancel request that replaced the live enable's reserved
    // IDs. No other automatic cancel of that enable may follow it, so one
    // enable sends at most its reserved set and one fresh set.
    let mut replaced_by: Option<String> = None;
    let mut hyperboost: Option<Entry> = None;
    let mut boundary = Boundary::default();
    let mut position = 0;
    let mut count = 0u64;
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if line.len() < 2 || line.len() > ROW {
            return Err(deny());
        }
        validate_json_members(line).map_err(|_| deny())?;
        // Inspect optional-family shape before serde Option erases absent/null.
        // Legacy absence remains valid; a battery payload requires fan_owner,
        // with explicit null representing no owned fan.
        let shape: Value = serde_json::from_slice(line).map_err(|_| deny())?;
        if let Some(battery) = shape.get("battery")
            && (!battery.is_object() || battery.get("fan_owner").is_none())
        {
            return Err(deny());
        }
        if let Some(tfc) = shape.get("tfc")
            && (!tfc.is_object()
                || shape.get("fan").is_some()
                || shape.get("battery").is_some()
                || shape.get("requested") != Some(&Value::Null)
                || ["policy", "cancel_ids", "origin", "fan_owner"]
                    .iter()
                    .any(|k| tfc.get(k).is_none())
                // Absent means none; an explicit null has no meaning.
                || tfc.get("superseded_ids").is_some_and(Value::is_null))
        {
            return Err(deny());
        }
        let entry: Entry = serde_json::from_slice(line).map_err(|_| deny())?;
        // Present exactly on a Reconciled row; an explicit null has no meaning.
        if shape.get("reconciled").is_some() != (entry.progress == crate::fan_history::RECONCILED)
            || entry.reconciled.is_none() && shape.get("reconciled").is_some()
        {
            return Err(deny());
        }
        if entry.reconciled.is_some() {
            crate::fan_history::validate_numbers(&shape["reconciled"])?;
        }
        if let Some(tfc) = &entry.tfc {
            crate::fan_history::validate_numbers(&shape["tfc"])?;
            tfc.validate()?;
        }
        if let Some(v) = &entry.requested {
            v.validate()?;
        }
        if let Some(battery) = &entry.battery {
            crate::fan_history::validate_numbers(&shape["battery"])?;
            battery.validate()?;
        }
        if let Some(fan) = &entry.fan {
            crate::fan_history::validate_raw(&shape["fan"])?;
            fan.validate()?;
        }
        if !is_guid(&entry.request)
            || !hex(&entry.owner, 64)
            || !hex(&entry.intent, 64)
            || !entry.user_sid.starts_with("S-1-5-21-")
            || !entry
                .user_sid
                .bytes()
                .all(|b| b.is_ascii_digit() || b"S-".contains(&b))
            || entry.caller_pid == 0
            || entry.session == 0
            || if let Some(t) = &entry.tfc {
                entry.battery.is_some()
                    || entry.fan.is_some()
                    || entry.requested.is_some()
                    || entry.destination != 0
                    || !t.valid_progress(entry.progress)
                    || t.hash()? != entry.intent
            } else if let Some(b) = &entry.battery {
                entry.fan.is_some()
                    || entry.requested.is_some()
                    || entry.destination != 0
                    || !b.valid_progress(entry.progress)
                    || b.hash()? != entry.intent
            } else if let Some(f) = &entry.fan {
                entry.requested.is_some()
                    || entry.destination != 0
                    || !entry.stage().is_some_and(|p| f.valid_progress(p))
                    || f.hash()? != entry.intent
            } else {
                !valid_progress(entry.destination, entry.progress)
                    || hyperboost_requested(&entry)
                    || digest(&serde_json::to_vec(&entry.requested)?) != entry.intent
            }
        {
            return Err(deny());
        }
        if owned.as_ref().is_some_and(|owner| {
            entry.owner != owner.owner
                || entry.user_sid != owner.user_sid
                || entry.session != owner.session
                || entry.fan.is_none()
                    && !((entry.battery.is_some() || entry.tfc.is_some())
                        && owner
                            .fan
                            .as_ref()
                            .is_some_and(|f| crate::fan_history::coexists(&f.contract)))
        }) {
            return Err(deny());
        }
        if let Some(b) = &entry.battery {
            let expected = owned.as_ref().map(battery_fan_binding).transpose()?;
            if b.fan_owner != expected {
                return Err(deny());
            }
            if let Some(f) = owned.as_ref().and_then(|o| o.fan.as_ref())
                && f.preflight
                    .iter()
                    .chain(f.ids.iter())
                    .chain(f.cleanup.iter())
                    .flatten()
                    .any(|id| b.ids.contains(id))
            {
                return Err(deny());
            }
        }
        if let Some(t) = &entry.tfc {
            if let Some(origin) = &t.origin {
                let original = temporary_owner.as_ref().ok_or_else(deny)?;
                let enabled = original.tfc.as_ref().ok_or_else(deny)?;
                if origin.request != original.request
                    || origin.intent != original.intent
                    || entry.owner != original.owner
                    || entry.user_sid != original.user_sid
                    || entry.caller_pid != original.caller_pid
                    || entry.session != original.session
                    // Reserved IDs bind the cancel itself; fresh IDs name the
                    // reserved set they replace (`validate` keeps them apart).
                    || enabled.cancel_ids != Some(t.superseded_ids.unwrap_or(t.ids))
                    || replaced_by.as_ref().is_some_and(|r| *r != entry.request)
                {
                    return Err(deny());
                }
                if t.superseded_ids.is_some() {
                    replaced_by.get_or_insert_with(|| entry.request.clone());
                }
            }
            if t.fan_owner != owned.as_ref().map(battery_fan_binding).transpose()? {
                return Err(deny());
            }
            if let Some(f) = owned.as_ref().and_then(|o| o.fan.as_ref())
                && f.preflight
                    .iter()
                    .chain(f.ids.iter())
                    .chain(f.cleanup.iter())
                    .flatten()
                    .any(|id| {
                        t.ids.contains(id)
                            || t.cancel_ids.as_ref().is_some_and(|ids| ids.contains(id))
                    })
            {
                return Err(deny());
            }
        }
        let resumed_release = matches!(entry.progress, 31 | 51)
            && owned.as_ref().is_some_and(|owner| {
                let mut resumed = owner.clone();
                resumed.progress = entry.progress;
                resumed.reconciled = None;
                serde_json::to_vec(&resumed).ok() == serde_json::to_vec(&entry).ok()
            });
        if let Some(p) = &last {
            if p.request == entry.request {
                if p.owner != entry.owner
                    || p.user_sid != entry.user_sid
                    || p.caller_pid != entry.caller_pid
                    || p.session != entry.session
                    || p.destination != entry.destination
                    || p.intent != entry.intent
                    || p.tfc != entry.tfc
                    || p.battery != entry.battery
                    || p.fan != entry.fan
                    || !entry.fan.as_ref().map_or_else(
                        || {
                            entry.battery.as_ref().map_or_else(
                                || {
                                    entry.tfc.as_ref().map_or_else(
                                        || {
                                            progress_follows(
                                                entry.destination,
                                                p.progress,
                                                entry.progress,
                                            )
                                        },
                                        |t| t.follows(p.progress, entry.progress),
                                    )
                                },
                                |b| b.follows(p.progress, entry.progress),
                            )
                        },
                        |f| match &entry.reconciled {
                            Some(reading) => reading.of == p.progress,
                            None => p
                                .stage()
                                .is_some_and(|prior| f.follows(prior, entry.progress)),
                        },
                    )
                {
                    return Err(deny());
                }
            } else if !settled(p.progress)
                || !resumed_release
                    && (entry.progress != 0
                        || p.owns_fans()
                            && (entry.fan.is_none()
                                && !((entry.battery.is_some() || entry.tfc.is_some())
                                    && p.fan.as_ref().is_some_and(|f| {
                                        crate::fan_history::coexists(&f.contract)
                                    }))
                                || entry.owner != p.owner
                                || entry.user_sid != p.user_sid
                                || entry.session != p.session))
            {
                return Err(deny());
            }
        } else if entry.progress != 0 {
            return Err(deny());
        }
        if entry.fan.is_some() {
            if entry.owns_fans() {
                owned = Some(entry.clone());
            } else if entry.ends_fans() {
                owned = None;
            }
        }
        if let Some(t) = &entry.tfc
            && matches!(entry.progress, 72 | 73)
        {
            temporary_owner = t.desired.temporary.then(|| entry.clone());
            replaced_by = None;
        }
        own_hyperboost(&mut hyperboost, &entry);
        visit(&entry, line)?;
        count = count.checked_add(1).ok_or_else(deny)?;
        position += line.len();
        if settled(entry.progress)
            && owned.is_none()
            && temporary_owner.is_none()
            && hyperboost.is_none()
        {
            boundary = Boundary {
                length: position,
                records: count,
                last: Some(entry.clone()),
            };
        }
        last = Some(entry);
    }
    Ok(Rows {
        records: count,
        last,
        owners: Owners {
            fan: owned,
            temporary: temporary_owner,
            hyperboost,
        },
        settled: boundary,
    })
}
/// Follows the ownership of HyperBoost over one row (`hyperboost_owned`).
fn own_hyperboost(owner: &mut Option<Entry>, e: &Entry) {
    #[cfg(feature = "hyperboost")]
    if e.tfc.is_none() && e.battery.is_none() && e.fan.is_none() {
        use crate::thermal_mutation::{HYPERBOOST, Progress};
        if e.progress == Progress::Confirmed as u8 {
            *owner = (e.destination == HYPERBOOST).then(|| e.clone());
        } else if e.progress == Progress::KnownNotSubmitted as u8 && e.destination == HYPERBOOST {
            *owner = None;
        }
    }
    // Without the feature no reader admits a row that could own it.
    #[cfg(not(feature = "hyperboost"))]
    let _ = (owner, e);
}
fn lines(header: &str, fields: &[String]) -> Vec<u8> {
    format!("{}\n{}\n", header, fields.join("\n")).into_bytes()
}
fn parse<'a>(bytes: &'a [u8], header: &str, n: usize) -> io::Result<Vec<&'a str>> {
    if bytes.len() > 2048 || bytes.iter().any(|b| *b != 10 && !(32..=126).contains(b)) {
        return Err(deny());
    }
    let f: Vec<_> = std::str::from_utf8(bytes)
        .map_err(|_| deny())?
        .split('\n')
        .collect();
    if f.len() != n + 2 || f[0] != header || !f[n + 1].is_empty() {
        return Err(deny());
    }
    Ok(f[1..=n].to_vec())
}
fn number(v: &str) -> io::Result<u64> {
    let n: u64 = v.parse().map_err(|_| deny())?;
    if n.to_string() != v {
        return Err(deny());
    }
    Ok(n)
}
pub fn name(kind: &str, seq: u64) -> String {
    format!("{kind}-{seq:020}.bin")
}
/// The curve steps that compactions took out of a journal since its last
/// checkpoint (`compacted`). The digest is evidence of what they were and can
/// not be computed again once they are gone. A record names them only where
/// there are any, and is a v2 one then; every other record keeps its v1 bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dropped {
    pub requests: u64,
    /// SHA-256 over the one before it and that of the request's rows, one
    /// request at a time in the order of their first rows. 64 zeroes for none.
    pub digest: String,
}
impl Default for Dropped {
    fn default() -> Self {
        Self {
            requests: 0,
            digest: "0".repeat(64),
        }
    }
}
impl Dropped {
    fn any(&self) -> bool {
        self.requests > 0
    }
    fn fields(&self) -> [String; 2] {
        [self.requests.to_string(), self.digest.clone()]
    }
    fn parse(requests: &str, digest: &str) -> io::Result<Self> {
        let requests = number(requests)?;
        if requests == 0 || !hex(digest, 64) {
            return Err(deny());
        }
        Ok(Self {
            requests,
            digest: digest.into(),
        })
    }
    /// These and one more request, whose rows are `rows`.
    fn and(&self, rows: &[u8]) -> io::Result<Self> {
        Ok(Self {
            requests: self.requests.checked_add(1).ok_or_else(deny)?,
            digest: digest(&lines(
                "OpenBlade.ThermalDroppedRequest.v1",
                &[self.digest.clone(), digest(rows)],
            )),
        })
    }
}
#[derive(Clone)]
pub struct Checkpoint {
    pub sequence: u64,
    pub previous: String,
    pub segment: String,
    pub length: u64,
    pub records: u64,
    pub dropped: Dropped,
}
impl Checkpoint {
    pub fn bytes(&self) -> Vec<u8> {
        let mut fields = vec![
            self.sequence.to_string(),
            self.previous.clone(),
            self.segment.clone(),
            self.length.to_string(),
            self.records.to_string(),
        ];
        let header = if self.dropped.any() {
            fields.extend(self.dropped.fields());
            "OpenBlade.ThermalCheckpoint.v2"
        } else {
            "OpenBlade.ThermalCheckpoint.v1"
        };
        fields.push(CONTRACT.into());
        lines(header, &fields)
    }
    pub fn parse(b: &[u8]) -> io::Result<Self> {
        let v2 = b.starts_with(b"OpenBlade.ThermalCheckpoint.v2\n");
        let f = if v2 {
            parse(b, "OpenBlade.ThermalCheckpoint.v2", 8)?
        } else {
            parse(b, "OpenBlade.ThermalCheckpoint.v1", 6)?
        };
        let v = Self {
            sequence: number(f[0])?,
            previous: f[1].into(),
            segment: f[2].into(),
            length: number(f[3])?,
            records: number(f[4])?,
            dropped: if v2 {
                Dropped::parse(f[5], f[6])?
            } else {
                Dropped::default()
            },
        };
        if v.sequence == 0
            || !hex(&v.previous, 64)
            || !hex(&v.segment, 64)
            || v.length == 0
            || v.length > SEGMENT as u64
            || v.records == 0
            || v.records > v.length
            || f.last() != Some(&CONTRACT)
            || v.bytes() != b
        {
            return Err(deny());
        }
        Ok(v)
    }
}
pub struct View {
    pub physical: Option<Vec<u8>>,
    pub tail: Vec<u8>,
    pub sequence: u64,
    pub head: String,
    /// What compactions took out of this tail.
    pub dropped: Dropped,
}
pub fn envelope(sequence: u64, head: &str, tail: &[u8]) -> Vec<u8> {
    enveloped(sequence, head, &Dropped::default(), tail)
}
fn enveloped(sequence: u64, head: &str, dropped: &Dropped, tail: &[u8]) -> Vec<u8> {
    let mut fields = vec![sequence.to_string(), head.into()];
    let header = if dropped.any() {
        fields.extend(dropped.fields());
        "OpenBlade.ThermalActive.v2"
    } else {
        "OpenBlade.ThermalActive.v1"
    };
    fields.push(CONTRACT.into());
    let mut b = lines(header, &fields);
    b.push(b'\n');
    b.extend(tail);
    b
}
pub fn active(physical: Option<Vec<u8>>) -> io::Result<View> {
    let b = physical.as_deref().unwrap_or_default();
    if physical.as_ref().is_some_and(Vec::is_empty) {
        return Err(deny());
    }
    if b.starts_with(b"OpenBlade.ThermalActive.") {
        let end = b.windows(2).position(|v| v == b"\n\n").ok_or_else(deny)?;
        let v2 = b.starts_with(b"OpenBlade.ThermalActive.v2\n");
        let (f, dropped) = if v2 {
            let f = parse(&b[..end + 1], "OpenBlade.ThermalActive.v2", 5)?;
            let dropped = Dropped::parse(f[2], f[3])?;
            (f, dropped)
        } else {
            let f = parse(&b[..end + 1], "OpenBlade.ThermalActive.v1", 3)?;
            (f, Dropped::default())
        };
        let sequence = number(f[0])?;
        let tail = b[end + 2..].to_vec();
        let head = f[1].to_owned();
        // Only a compacted journal has a header before the first segment, and
        // it always keeps rows.
        let first = v2 && head.bytes().all(|b| b == b'0');
        if (sequence == 0) != first
            || !hex(&head, 64)
            || f.last() != Some(&CONTRACT)
            || tail.len() > SEGMENT
            || v2 && tail.is_empty()
        {
            return Err(deny());
        }
        Ok(View {
            physical,
            tail,
            sequence,
            head,
            dropped,
        })
    } else {
        if b.len() > SEGMENT {
            return Err(deny());
        }
        let tail = b.to_vec();
        Ok(View {
            physical,
            tail,
            sequence: 0,
            head: "0".repeat(64),
            dropped: Dropped::default(),
        })
    }
}
/// Names are fixed or checked counters; implementations MUST use protected
/// relative handles under the SAME owner writer and a durable readback.
///
/// `once` and `publish_active` make their file new, and fail where it exists.
/// With `cut` it must exist instead, as an unfinished roll or compaction left
/// it (`Roll::unfinished`), and its bytes are written again from the start.
pub trait Backend {
    fn read(&self, name: &str, max: usize) -> io::Result<Option<Vec<u8>>>;
    fn once(&self, name: &str, bytes: &[u8], cut: bool) -> io::Result<()>;
    fn publish_active(&self, expected: Option<&[u8]>, bytes: &[u8], cut: bool) -> io::Result<()>;
    /// Refuses every name but the files of the segments up to `sequence`, all
    /// of them there, and the files an operation that was cut off left.
    fn namespace(&self, sequence: u64) -> io::Result<Left>;
}
/// The files that an unfinished operation left beside the active journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    Nothing,
    /// The first files of the next roll in the order it writes them, at least
    /// one: `segment`, `checkpoint` and `roll`, then the stage of the active
    /// journal.
    Roll(usize),
    /// The stage of the active journal alone, which is all a compaction writes.
    Compaction,
}
/// What `Backend::namespace` returns, from which files of the next roll exist
/// in the order it writes them. A file without the ones before it is not what
/// a roll leaves, and the stage alone is a compaction's.
pub fn left_files(present: [bool; 4]) -> io::Result<Left> {
    if present == [false, false, false, true] {
        return Ok(Left::Compaction);
    }
    let count = present.iter().take_while(|there| **there).count();
    if present[count..].contains(&true) {
        return Err(deny_roll());
    }
    Ok(if count == 0 {
        Left::Nothing
    } else {
        Left::Roll(count)
    })
}
fn required(b: &impl Backend, n: &str, max: usize) -> io::Result<Vec<u8>> {
    b.read(n, max)?.ok_or_else(deny)
}
/// The sealed segments of a history, every one of them authenticated: the head
/// an active journal must name and the row its tail must follow. It is a
/// function of the sealed bytes alone, so it holds exactly as long as they are
/// known not to have changed. No checkpoint replaces original evidence or
/// original owner/producer joins: only `authenticate`, and sealing one more
/// authenticated tail (`Roll`), make one.
#[derive(Clone)]
pub struct Sealed {
    sequence: u64,
    head: String,
    last: Option<Entry>,
    /// Set where the last roll was a split one.
    carried: Option<Carried>,
}
/// What a split roll (`ThermalRoll.v2`) says of the rows it carried into the
/// journal after it. They begin that journal's rows, and later the next
/// segment, unless a compaction took some of them out: then its count says so
/// and the roll's digests of whole journals have nothing left to be compared
/// with.
#[derive(Clone)]
struct Carried {
    length: usize,
    rows: String,
    old: String,
    new: String,
    /// The old journal up to the end of the segment.
    before: Sha256,
}
impl Sealed {
    /// No segment yet.
    fn none() -> Self {
        Self {
            sequence: 0,
            head: "0".repeat(64),
            last: None,
            carried: None,
        }
    }
    /// Reads every segment up to `sequence` with its checkpoint and roll,
    /// one segment at a time, and joins each of their rows.
    pub fn authenticate(
        b: &impl Backend,
        sequence: u64,
        mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        let mut sealed = Self::none();
        for seq in 1..=sequence {
            let checkpoint = required(b, &name("checkpoint", seq), 2048)?;
            let segment = required(b, &name("segment", seq), SEGMENT)?;
            let (next, dropped, live) = sealed.then(&checkpoint, &segment, &mut join)?;
            let roll = required(b, &name("roll", seq), 2048)?;
            let before = sealed.active(&dropped, &segment);
            sealed = if roll.starts_with(b"OpenBlade.ThermalRoll.v2\n") {
                next.carrying(&roll, &before, segment.len(), live)?
            } else if roll == rolled(&before, &next, &[]) {
                next
            } else {
                return Err(deny());
            };
        }
        Ok(sealed)
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    /// Refuses a `view` whose envelope does not name exactly these segments.
    pub fn precedes(&self, view: &View) -> io::Result<()> {
        if view.sequence != self.sequence || view.head != self.head {
            return Err(deny());
        }
        Ok(())
    }
    /// Validates the complete rows of `tail`, from which `dropped` were taken,
    /// as the ones after these segments.
    pub fn continues(
        &self,
        tail: &[u8],
        dropped: &Dropped,
        join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        self.begins(tail, dropped)?;
        rows_from(tail, self.last.clone(), join).map(drop)
    }
    /// Refuses `rows` that do not begin with the ones the last roll carried.
    fn begins(&self, rows: &[u8], dropped: &Dropped) -> io::Result<()> {
        let Some(carried) = self.carried.as_ref().filter(|_| !dropped.any()) else {
            return Ok(());
        };
        let rows = rows.get(..carried.length).ok_or_else(deny)?;
        let mut old = carried.before.clone();
        old.update(rows);
        if digest(rows) != carried.rows
            || !rows.ends_with(b"\n")
            || format!("{:x}", old.finalize()) != carried.old
            || digest(&self.active(&Dropped::default(), rows)) != carried.new
        {
            return Err(deny());
        }
        Ok(())
    }
    /// The physical active journal that holds `tail`, from which `dropped` were
    /// taken, after these segments.
    pub fn active(&self, dropped: &Dropped, tail: &[u8]) -> Vec<u8> {
        if self.sequence == 0 && !dropped.any() {
            tail.to_vec()
        } else {
            enveloped(self.sequence, &self.head, dropped, tail)
        }
    }
    /// These segments, after the split roll `roll` of a journal that was
    /// `before` up to the end of the last of them. Unlike a v1 roll it seals
    /// only rows that leave nothing live, so `live` refuses it.
    fn carrying(self, roll: &[u8], before: &[u8], sealed: usize, live: bool) -> io::Result<Self> {
        let f = parse(roll, "OpenBlade.ThermalRoll.v2", 6)?;
        let length = usize::try_from(number(f[3])?).map_err(|_| deny())?;
        if live
            || !hex(f[0], 64)
            || !hex(f[1], 64)
            || f[2] != self.head
            || length == 0
            || length > SEGMENT - sealed
            || !hex(f[4], 64)
            || f[5] != CONTRACT
        {
            return Err(deny());
        }
        Ok(Self {
            carried: Some(Carried {
                length,
                rows: f[4].into(),
                old: f[0].into(),
                new: f[1].into(),
                before: Sha256::new_with_prefix(before),
            }),
            ..self
        })
    }
    /// These segments and `segment`, which `checkpoint` must describe, with
    /// what was dropped from it and whether it leaves anything live. A segment
    /// ends settled, with no owned fan.
    fn then(
        &self,
        checkpoint: &[u8],
        segment: &[u8],
        join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<(Self, Dropped, bool)> {
        let cp = Checkpoint::parse(checkpoint)?;
        self.begins(segment, &cp.dropped)?;
        let Rows {
            records,
            last,
            owners,
            ..
        } = rows_from(segment, self.last.clone(), join)?;
        if self.sequence.checked_add(1) != Some(cp.sequence)
            || cp.previous != self.head
            || cp.segment != digest(segment)
            || cp.length != segment.len() as u64
            || cp.records != records
            || owners.fan.is_some()
            || last.as_ref().is_none_or(|e| !settled(e.progress))
        {
            return Err(deny());
        }
        Ok((
            Self {
                sequence: cp.sequence,
                head: digest(checkpoint),
                last,
                carried: None,
            },
            cp.dropped,
            owners.any(),
        ))
    }
}
/// The one roll record that takes the active journal `old` to the one after
/// `next` that holds only `carried`.
fn rolled(old: &[u8], next: &Sealed, carried: &[u8]) -> Vec<u8> {
    let mut fields = vec![
        digest(old),
        digest(&next.active(&Dropped::default(), carried)),
        next.head.clone(),
    ];
    let header = if carried.is_empty() {
        "OpenBlade.ThermalRoll.v1"
    } else {
        fields.extend([carried.len().to_string(), digest(carried)]);
        "OpenBlade.ThermalRoll.v2"
    };
    fields.push(CONTRACT.into());
    lines(header, &fields)
}
/// The one change that makes room in an active journal: its files, in the order
/// they are written, and the journal that replaces it last. Every byte follows
/// from the journal and the segments before it, so the old journal is the
/// authority until the new one takes its name, and one that was cut off can be
/// finished from that journal alone, as often as it takes. It is metadata,
/// NEVER a firmware submission: it starts only at a settled row and changes no
/// row.
///
/// - A full roll seals the whole tail, which leaves nothing live.
/// - A split roll seals the rows up to the last one that left nothing live, and
///   carries the ones after it, byte for byte, into the new journal.
/// - A compaction (`compacted`) seals nothing and leaves the segments as they
///   are.
pub struct Roll {
    /// None for a compaction.
    files: Vec<(String, Vec<u8>)>,
    active: Vec<u8>,
    /// How many bytes of `active` are rows.
    rows: usize,
    next: Sealed,
    /// How many of its files and the stage an earlier try left.
    left: usize,
}
impl Roll {
    /// The full roll of `view`, which `sealed` precedes.
    fn new(
        sealed: &Sealed,
        view: &View,
        join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        let rows = rows_from(&view.tail, sealed.last.clone(), join)?;
        if rows.owners.fan.is_some() {
            return Err(capacity_refusal());
        }
        if rows.last.as_ref().is_none_or(|e| !settled(e.progress)) {
            return Err(deny());
        }
        let whole = Boundary {
            length: view.tail.len(),
            records: rows.records,
            last: rows.last,
        };
        Self::at(sealed, view, whole)
    }
    /// The full roll of `view`, or the split one where its rows leave anything
    /// live. No row before the first live one is a refusal of capacity: a roll
    /// makes no room there.
    fn split(
        sealed: &Sealed,
        view: &View,
        join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        let rows = rows_from(&view.tail, sealed.last.clone(), join)?;
        if rows.last.as_ref().is_none_or(|e| !settled(e.progress)) {
            return Err(deny());
        }
        if rows.settled.length == 0 {
            return Err(capacity_refusal());
        }
        Self::at(sealed, view, rows.settled)
    }
    /// The roll that seals the rows of `view` up to `end`.
    fn at(sealed: &Sealed, view: &View, end: Boundary) -> io::Result<Self> {
        let (segment, carried) = view.tail.split_at_checked(end.length).ok_or_else(deny)?;
        if segment.is_empty() {
            return Err(deny());
        }
        let sequence = sealed.sequence.checked_add(1).ok_or_else(deny)?;
        let checkpoint = Checkpoint {
            sequence,
            previous: sealed.head.clone(),
            segment: digest(segment),
            length: segment.len() as u64,
            records: end.records,
            dropped: view.dropped.clone(),
        }
        .bytes();
        let next = Sealed {
            sequence,
            head: digest(&checkpoint),
            last: end.last,
            carried: None,
        };
        let old = sealed.active(&view.dropped, &view.tail);
        let record = rolled(&old, &next, carried);
        let next = if carried.is_empty() {
            next
        } else {
            let before = &old[..old.len() - carried.len()];
            next.carrying(&record, before, segment.len(), false)?
        };
        Ok(Self {
            active: next.active(&Dropped::default(), carried),
            rows: carried.len(),
            files: vec![
                (name("segment", sequence), segment.to_vec()),
                (name("checkpoint", sequence), checkpoint),
                (name("roll", sequence), record),
            ],
            next,
            left: 0,
        })
    }
    /// The operation that left `left` of its files (`namespace`) beside
    /// `view`, which `sealed` precedes. A file is written only once the one
    /// before it is flushed and read back, so every file but the last must
    /// hold exactly its bytes. The last was being written: it may hold any
    /// bytes a write of that length can leave. No operation starts beside a
    /// row being staged, at an unsettled row or where it would make no room, so
    /// files beside such a journal refuse.
    pub fn unfinished(
        b: &impl Backend,
        view: &View,
        sealed: &Sealed,
        left: Left,
        mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        if b.read(PENDING, SEGMENT + 2048)?.is_some() {
            return Err(deny_roll());
        }
        // Read once: a store keeps a file open that this read, and shares it with
        // no one.
        let mut first = None;
        let (roll, left) = match left {
            Left::Nothing => return Err(deny()),
            Left::Roll(left) => {
                let sequence = sealed.sequence.checked_add(1).ok_or_else(deny)?;
                let segment = required(b, &name("segment", sequence), SEGMENT)?;
                let length = segment.len();
                first = Some(segment);
                let roll = match Self::split(sealed, view, &mut join) {
                    Ok(split) if length <= split.files[0].1.len() => Ok(split),
                    Err(error) if !known_capacity_refusal(&error) => Err(error),
                    // A full roll over something live. An exit of owned
                    // HyperBoost makes one where the journal has no room left.
                    _ => Self::new(sealed, view, join),
                };
                (roll, left)
            }
            Left::Compaction => (
                compacted(sealed, view, join)
                    .and_then(|compacted| compacted.ok_or_else(capacity_refusal)),
                1,
            ),
        };
        let roll = roll.map_err(|error| {
            if known_capacity_refusal(&error) {
                deny_roll()
            } else {
                error
            }
        })?;
        let files = roll.files.iter().map(|(name, bytes)| (&**name, bytes));
        for (index, (name, bytes)) in files.chain([(STAGING, &roll.active)]).enumerate() {
            if index < left {
                // `read` refuses a file longer than its bytes.
                let found = match first.take() {
                    Some(segment) => segment,
                    None => required(b, name, bytes.len())?,
                };
                if found.len() > bytes.len() || index + 1 < left && found != *bytes {
                    return Err(deny_roll());
                }
            }
        }
        Ok(Self { left, ..roll })
    }
    /// The rows of the journal it leaves.
    fn tail(&self) -> &[u8] {
        &self.active[self.active.len() - self.rows..]
    }
    /// Writes the files after the ones an earlier try left, the last of those
    /// again, and replaces the active journal of `view`. Immutable evidence is
    /// published before the journal that names it.
    pub fn finish(self, b: &impl Backend, view: &View) -> io::Result<Sealed> {
        let stage = self.files.len() + 1;
        for (index, (name, bytes)) in self.files.iter().enumerate() {
            if index + 1 >= self.left {
                b.once(name, bytes, index + 1 == self.left)?;
            }
        }
        // Compares the active journal with `view` before it stages the new one.
        b.publish_active(view.physical.as_deref(), &self.active, self.left == stage)?;
        Ok(self.next)
    }
}
/// The progress rows of a curve step that a compaction may drop: applied, or
/// known not to have been submitted. One that needed a reading to settle
/// (`fan_history::RECONCILED`), or that a return has closed, is never one.
const DROPPED: [&[u8]; 2] = [&[0, 10, 11, 12, 13, 30], &[0, 6]];
/// One request of a tail, as `compacted` judges it.
struct Request {
    rows: Vec<Range<usize>>,
    progress: Vec<u8>,
    /// A curve's step, not its entry.
    step: bool,
    owner: String,
    /// What a battery row that names it as the fans' owner holds.
    binding: Option<String>,
}
/// The compaction of `view`, which `sealed` precedes: the same journal without
/// the curve steps that later ones replaced, byte for byte otherwise. Nothing
/// where there is none.
///
/// Held fans keep their journal from rolling, and a curve that runs for days
/// writes a request each minute. A step goes only as a whole request, and only
/// if all of these hold:
/// - It is a curve's step (`CURVE_CONTRACT`) and not its entry, and its rows are
///   exactly `DROPPED`.
/// - It is older than the step or entry that owns the fans now, and of the
///   same Service run: a run that ended is committed to with its rows.
/// - No battery or temporary-charge row names it as the fans' owner.
///
/// What is left must be a valid tail with the same live owners.
fn compacted(
    sealed: &Sealed,
    view: &View,
    mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<Option<Roll>> {
    let mut requests: Vec<Request> = Vec::new();
    let mut indices = BTreeMap::<String, usize>::new();
    let mut bound = HashSet::new();
    let mut position = 0;
    let before = rows_from(&view.tail, sealed.last.clone(), |entry, row| {
        let index = *indices.entry(entry.request.clone()).or_insert_with(|| {
            requests.push(Request {
                rows: Vec::new(),
                progress: Vec::new(),
                step: false,
                owner: entry.owner.clone(),
                binding: None,
            });
            requests.len() - 1
        });
        let request = &mut requests[index];
        if let Some(fan) = &entry.fan {
            request.step = fan.contract == crate::fan_history::CURVE_CONTRACT && !fan.entry;
            request.binding = Some(battery_fan_binding(entry)?);
        }
        let named = entry.battery.as_ref().map(|b| &b.fan_owner);
        bound.extend(named.or(entry.tfc.as_ref().map(|t| &t.fan_owner)).cloned());
        request.rows.push(position..position + row.len());
        request.progress.push(entry.progress);
        position += row.len();
        join(entry, row)
    })?;
    if before.last.as_ref().is_none_or(|e| !settled(e.progress)) {
        return Err(deny());
    }
    let Some(owner) = &before.owners.fan else {
        return Ok(None);
    };
    let current = *indices.get(&owner.request).ok_or_else(deny)?;
    let mut dropped = view.dropped.clone();
    let mut kept = vec![true; requests.len()];
    for (index, request) in requests[..current].iter().enumerate() {
        if request.step
            && request.owner == owner.owner
            && DROPPED.contains(&&request.progress[..])
            && !bound.contains(&request.binding)
        {
            let rows: Vec<u8> = request
                .rows
                .iter()
                .flat_map(|row| view.tail[row.clone()].iter().copied())
                .collect();
            dropped = dropped.and(&rows)?;
            kept[index] = false;
        }
    }
    if dropped == view.dropped {
        return Ok(None);
    }
    let mut rows: Vec<_> = requests
        .iter()
        .zip(kept)
        .filter(|(_, kept)| *kept)
        .flat_map(|(request, _)| request.rows.iter().cloned())
        .collect();
    rows.sort_by_key(|row| row.start);
    let tail: Vec<u8> = rows
        .into_iter()
        .flat_map(|row| view.tail[row].iter().copied())
        .collect();
    let after = rows_from(&tail, sealed.last.clone(), |_, _| Ok(()))?;
    if serde_json::to_vec(&after.last)? != serde_json::to_vec(&before.last)?
        || after.owners.bytes()? != before.owners.bytes()?
    {
        return Err(deny());
    }
    Ok(Some(Roll {
        files: Vec::new(),
        active: sealed.active(&dropped, &tail),
        rows: tail.len(),
        next: sealed.clone(),
        left: 0,
    }))
}
pub fn validate_prepared_retirement(expected: &[u8], bytes: &[u8], owner: &str) -> io::Result<()> {
    let (n, last) = rows(expected, |_, _| Ok(()))?;
    let mut prior = last.ok_or_else(deny)?;
    if prior.progress != 0 || prior.owner != owner || !bytes.starts_with(expected) {
        return Err(deny());
    }
    prior.progress = 6;
    let mut required = expected.to_vec();
    required.extend(serde_json::to_vec(&prior)?);
    required.push(10);
    let (m, _) = rows(bytes, |_, _| Ok(()))?;
    if n.checked_add(1) != Some(m) || bytes != required {
        return Err(deny());
    }
    Ok(())
}
/// Whether the rows leave HyperBoost owned by native (`service-hyperboost-v1`
/// lifecycle exits): a performance row (no TFC, battery or fan member) that
/// settled Confirmed (5) for `thermal_mutation::HYPERBOOST`, with no later
/// performance row settled Confirmed for another destination (a confirmed
/// exit) and no later HyperBoost row settled KnownNotSubmitted (6). The
/// latter is an entry retired unsubmitted, which runs only when firmware was
/// not in HyperBoost, or the read-only settlement of an exit that found
/// firmware already out of HyperBoost. Unsettled rows, retired exits and
/// other row families leave ownership as it was; an unsettled tail fences
/// every write until a read-only reconciliation. The rows are validated as
/// `rows` validates them.
#[cfg(feature = "hyperboost")]
pub fn hyperboost_owned(bytes: &[u8]) -> io::Result<bool> {
    hyperboost_owner(bytes).map(|owner| owner.is_some())
}
/// The Confirmed HyperBoost row that leaves it owned (`hyperboost_owned`).
/// It names the user and session that entered, for whom an exit the Service
/// makes on its own, at Stop or at a suspend, journals its rows.
#[cfg(feature = "hyperboost")]
pub fn hyperboost_owner(bytes: &[u8]) -> io::Result<Option<Entry>> {
    rows_with_owners(bytes, |_, _| Ok(())).map(|(_, _, owners)| owners.hyperboost)
}
pub fn handback_complete(bytes: &[u8]) -> io::Result<bool> {
    let (_, _, owners) = rows_with_owners(bytes, |_, _| Ok(()))?;
    Ok(owners.fan.is_none())
}
/// What a change that keeps everything live in the journal is for (`make_room`).
#[derive(Clone, Copy, Debug)]
pub enum Room {
    /// Room for this many more bytes, now.
    Beside(usize),
    /// Less to write with each later row, where a change is worth it. Every row
    /// writes the whole journal again, and a curve that runs for days writes six
    /// a step. It also keeps a journal from ever running out of the room that
    /// these changes can make.
    Tidy,
}
/// The bytes of replaced curve steps that a compaction is worth: some eight
/// steps. A step then writes 0.16 MB, its share of the compaction included.
pub const COMPACT: usize = 32 * 1024;
/// The bytes of rows before the first live one that a split roll is worth while a
/// curve runs. Each step would write them again six times; but every segment, short
/// or long, costs each later start some 1.5 ms on top of its rows, and stays open.
pub const SPLIT: usize = 128 * 1024;
impl Room {
    /// The next change of `view`, which `sealed` precedes, if one helps.
    /// Compactions come first, since they seal nothing. A roll that would carry
    /// nothing is not one of them: nothing is live then, and `reserve` rolls.
    fn next(
        self,
        sealed: &Sealed,
        view: &View,
        mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Option<Roll>> {
        let length = view.tail.len();
        let enough = |taken: usize, worth: usize| match self {
            Self::Beside(needed) => (length - taken)
                .checked_add(needed)
                .is_some_and(|n| n <= SEGMENT),
            Self::Tidy => taken >= worth,
        };
        if length == 0 || enough(0, 1) {
            return Ok(None);
        }
        let compacted = compacted(sealed, view, &mut join)?;
        if compacted
            .as_ref()
            .is_some_and(|c| enough(length - c.rows, COMPACT))
        {
            return Ok(compacted);
        }
        let split = match Roll::split(sealed, view, join) {
            Ok(split) => Some(split).filter(|split| split.rows > 0),
            Err(error) if known_capacity_refusal(&error) => None,
            Err(error) => return Err(error),
        };
        if split
            .as_ref()
            .is_some_and(|s| enough(length - s.rows, SPLIT))
        {
            return Ok(split);
        }
        Ok(match self {
            Self::Beside(_) => compacted.or(split),
            Self::Tidy => None,
        })
    }
}
/// Changes the journal of `view`, which `sealed` precedes, by one compaction or
/// split roll for `want`: the segments and the rows then. `None` where none
/// helps, with nothing written. A caller that needs more room asks again. Rows
/// are never refused here: what still does not fit is `reserve`'s to refuse.
/// The caller has established that no change is unfinished (`namespace`).
pub fn make_room(
    b: &impl Backend,
    view: &View,
    sealed: &Sealed,
    want: Room,
    join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<Option<(Sealed, Vec<u8>)>> {
    let Some(roll) = want.next(sealed, view, join)? else {
        return Ok(None);
    };
    // Beside a row being staged a change could not be told from its leftovers.
    if b.read(PENDING, SEGMENT + 2048)?.is_some() {
        return Err(deny());
    }
    let tail = roll.tail().to_vec();
    roll.finish(b, view).map(|sealed| Some((sealed, tail)))
}
/// The rows that each change for `want` leaves of `tail`, one after the other
/// (`make_room`). They follow from the rows alone, so a caller that lost the
/// result of a change knows it by them.
pub fn made(tail: &[u8], want: Room) -> io::Result<Vec<Vec<u8>>> {
    let mut made: Vec<Vec<u8>> = Vec::new();
    // A compaction and a split roll, each at most once.
    while made.len() < 2 {
        let view = View {
            physical: None,
            tail: made.last().map_or(tail, |rows| rows).to_vec(),
            sequence: 0,
            head: "0".repeat(64),
            dropped: Dropped::default(),
        };
        let Some(roll) = want.next(&Sealed::none(), &view, |_, _| Ok(()))? else {
            break;
        };
        made.push(roll.tail().to_vec());
    }
    Ok(made)
}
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
/// Makes room for `needed` more bytes of rows after the tail of `view`, which
/// `sealed` precedes. `None` when they already fit: nothing was written.
/// Otherwise the settled tail is sealed as the next segment, and the segments
/// returned are derived from the exact bytes that were published and read back.
/// The caller has established that no roll is unfinished (`namespace`).
pub fn reserve(
    b: &impl Backend,
    view: &View,
    sealed: &Sealed,
    needed: usize,
    join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<Option<Sealed>> {
    if needed > SEGMENT {
        return Err(capacity_refusal());
    }
    if view.tail.len().checked_add(needed).ok_or_else(deny)? <= SEGMENT {
        return Ok(None);
    }
    let roll = Roll::new(sealed, view, join)?;
    // Beside a row being staged a roll could not be told from its leftovers.
    if b.read(PENDING, SEGMENT + 2048)?.is_some() {
        return Err(deny());
    }
    roll.finish(b, view).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        collections::BTreeMap,
    };
    #[derive(Default)]
    struct Memory {
        files: RefCell<BTreeMap<String, Vec<u8>>>,
        cut: Cell<usize>,
        step: Cell<usize>,
    }
    impl Memory {
        fn point(&self) -> io::Result<()> {
            let n = self.step.get() + 1;
            self.step.set(n);
            if n == self.cut.get() {
                Err(deny())
            } else {
                Ok(())
            }
        }
        /// Cut before the file, empty, half written and complete.
        fn write(&self, n: &str, b: &[u8]) -> io::Result<()> {
            for length in [0, b.len() / 2, b.len()] {
                self.point()?;
                self.files
                    .borrow_mut()
                    .insert(n.into(), b[..length].to_vec());
            }
            self.point()
        }
    }
    const KINDS: [&str; 3] = ["segment", "checkpoint", "roll"];
    /// The cuts of one roll: four for each of its four files, and the rename.
    const CUTS: usize = 17;
    /// Managed `IpcJsonValidation` refuses a member name it cannot decode as a
    /// malformed message (`IpcJsonValidationTests`), at any depth.
    #[test]
    fn member_names_that_are_not_valid_text_are_refused() {
        for (before, after) in [
            ("{\"", "\":1}"),
            ("{\"nested\":{\"", "\":1}}"),
            ("[{\"nested\":[{\"", "\":1}]}]"),
        ] {
            for name in [
                br"\ud800".as_slice(),
                br"\udc00",
                br"a\ud800b",
                &[0xFF],
                &[0xC3],
                &[0xED, 0xA0, 0x80],
            ] {
                let payload = [before.as_bytes(), name, after.as_bytes()].concat();
                assert!(validate_json_members(&payload).is_err(), "{name:?}");
            }
            for name in [r"\u0061", r"\ud83d\ude00", "\u{e9}"] {
                let payload = format!("{before}{name}{after}");
                validate_json_members(payload.as_bytes()).unwrap();
            }
        }
    }
    impl Backend for Memory {
        fn read(&self, n: &str, max: usize) -> io::Result<Option<Vec<u8>>> {
            let b = self.files.borrow().get(n).cloned();
            if b.as_ref().is_some_and(|b| b.len() > max) {
                return Err(deny());
            }
            Ok(b)
        }
        fn once(&self, n: &str, b: &[u8], cut: bool) -> io::Result<()> {
            if self.files.borrow().contains_key(n) != cut {
                return Err(deny());
            }
            self.write(n, b)
        }
        fn publish_active(&self, e: Option<&[u8]>, b: &[u8], cut: bool) -> io::Result<()> {
            if self.files.borrow().get(ACTIVE).map(Vec::as_slice) != e
                || self.files.borrow().contains_key(STAGING) != cut
            {
                return Err(deny());
            }
            self.write(STAGING, b)?;
            self.files.borrow_mut().insert(ACTIVE.into(), b.to_vec());
            self.files.borrow_mut().remove(STAGING);
            self.point()
        }
        fn namespace(&self, seq: u64) -> io::Result<Left> {
            let files = self.files.borrow();
            let roll = [
                name("segment", seq + 1),
                name("checkpoint", seq + 1),
                name("roll", seq + 1),
                STAGING.into(),
            ];
            let left = left_files(roll.each_ref().map(|name| files.contains_key(name)))?;
            let sealed = (1..=seq).flat_map(|n| KINDS.map(|kind| name(kind, n)));
            let known: Vec<_> = sealed
                .chain(roll)
                .chain([ACTIVE.into(), PENDING.into()])
                .collect();
            if files.keys().any(|name| !known.contains(name))
                || known[..seq as usize * 3]
                    .iter()
                    .any(|name| !files.contains_key(name))
            {
                return Err(deny());
            }
            Ok(left)
        }
    }
    type Join<'a> = &'a mut dyn FnMut(&Entry, &[u8]) -> io::Result<()>;
    /// `view` against a full authentication, as a process's first read.
    fn authenticated(b: &Memory, view: &View, join: Join<'_>) -> io::Result<Sealed> {
        let sealed = Sealed::authenticate(b, view.sequence, &mut *join)?;
        sealed.precedes(view)?;
        sealed.continues(&view.tail, &view.dropped, join)?;
        Ok(sealed)
    }
    fn inspect(
        b: &Memory,
        view: &View,
        mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        authenticated(b, view, &mut join)?;
        if b.namespace(view.sequence)? != Left::Nothing {
            return Err(deny_roll());
        }
        Ok(())
    }
    fn recover(
        b: &Memory,
        view: View,
        mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<View> {
        let sealed = authenticated(b, &view, &mut join)?;
        let left = b.namespace(view.sequence)?;
        if left == Left::Nothing {
            return Ok(view);
        }
        let sealed = Roll::unfinished(b, &view, &sealed, left, join)?.finish(b, &view)?;
        let view = active(b.read(ACTIVE, SEGMENT + 2048)?)?;
        sealed.precedes(&view)?;
        Ok(view)
    }
    /// What the tail holds afterwards.
    fn reserve(
        b: &Memory,
        expected: Option<&[u8]>,
        needed: usize,
        mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Vec<u8>> {
        let view = active(b.read(ACTIVE, SEGMENT + 2048)?)?;
        let sealed = authenticated(b, &view, &mut join)?;
        b.namespace(view.sequence)?;
        assert_eq!(view.tail, expected.unwrap_or_default());
        Ok(match super::reserve(b, &view, &sealed, needed, join)? {
            Some(_) => vec![],
            None => view.tail,
        })
    }
    /// The last sealed row is settled, so only the tail itself says that there
    /// is nothing to seal.
    #[test]
    fn a_roll_of_no_rows_is_refused() {
        let vector = vector();
        let rows = vector["segment"].as_str().unwrap().as_bytes();
        let view = |rows: &[u8]| View {
            physical: None,
            tail: rows.to_vec(),
            sequence: 0,
            head: "0".repeat(64),
            dropped: Dropped::default(),
        };
        let empty = |sealed: &Sealed| {
            Roll::new(sealed, &view(&[]), |_, _| Ok(())).is_err()
                && Roll::split(sealed, &view(&[]), |_, _| Ok(())).is_err()
        };
        let first = Sealed::authenticate(&Memory::default(), 0, |_, _| Ok(())).unwrap();
        assert!(empty(&first));
        let sealed = Roll::new(&first, &view(rows), |_, _| Ok(())).unwrap().next;
        assert!(sealed.last.is_some());
        assert!(empty(&sealed));
    }
    fn vector() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/thermal-history-v1.json"
        ))
        .unwrap()
    }
    #[test]
    fn rows_report_the_owners_they_leave_live() {
        let fan: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-history-v3.json"
        ))
        .unwrap();
        let tfc: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/temporary-charge-history-v1.json"
        ))
        .unwrap();
        let owners = |raw: &serde_json::Value| {
            rows_with_owners(raw.as_str().unwrap().as_bytes(), |_, _| Ok(()))
                .unwrap()
                .2
        };
        let case = |name: &str| {
            let cases = tfc["cases"].as_array().unwrap();
            owners(&cases.iter().find(|c| c["name"] == name).unwrap()["journal"])
        };
        let owned = owners(&fan["owned"]);
        assert_eq!(owned.fan.unwrap().progress, 30);
        assert!(owned.temporary.is_none());
        // A cleanup (50), an observed handback (51) and one after a retired
        // request (6) each end the ownership.
        for key in [
            "released",
            "observedAutomatic",
            "retiredThenObservedAutomatic",
        ] {
            assert!(owners(&fan[key]).fan.is_none(), "{key}");
        }
        let enabled = case("enable").temporary.unwrap();
        assert_eq!(
            (enabled.progress, enabled.tfc.unwrap().cancel_ids),
            (72, Some(core::array::from_fn(|i| 108 + i as u8)))
        );
        // A known-unsent cancel (6) leaves the enable live, and a settled
        // cancel ends it.
        let unsent = tfc["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "source-cancel-fresh-ids-after-known-unsent");
        let rows: Vec<&str> = unsent.unwrap()["journal"]
            .as_str()
            .unwrap()
            .split_inclusive('\n')
            .collect();
        let before_retry = rows[..6].concat();
        let live = rows_with_owners(before_retry.as_bytes(), |_, _| Ok(()))
            .unwrap()
            .2;
        assert_eq!(live.temporary.unwrap().progress, 72);
        for name in [
            "source-cancel-fresh-ids-after-known-unsent",
            "cancel-off-unknown-policy",
            "fresh-ids-bound-resets-at-next-enable",
        ] {
            assert!(case(name).temporary.is_none(), "{name}");
        }
    }
    /// The managed reader consumes the same journals.
    #[test]
    fn custom_rows_carry_their_settings_and_four_setters() {
        let v = vector();
        let custom = &v["customRows"];
        let requested: PerformanceOverride =
            serde_json::from_str(custom["requested"].as_str().unwrap()).unwrap();
        requested.validate().unwrap();
        assert_eq!(
            serde_json::to_string(&requested).unwrap(),
            custom["requested"].as_str().unwrap()
        );
        assert_eq!(
            digest(&serde_json::to_vec(&requested).unwrap()),
            custom["intent"].as_str().unwrap()
        );
        for (key, admitted) in [("admitted", true), ("refused", false)] {
            for case in custom[key].as_array().unwrap() {
                let journal = case["journal"].as_str().unwrap().as_bytes();
                assert_eq!(
                    rows(journal, |_, _| Ok(())).is_ok(),
                    admitted,
                    "{}",
                    case["name"]
                );
            }
        }
        // CPU Boost, GPU High and maximum fans are written settings.
        let boundary = &custom["boundary"];
        let settings = boundary["requested"].as_str().unwrap();
        let requested: PerformanceOverride = serde_json::from_str(settings).unwrap();
        requested.validate().unwrap();
        assert_eq!(serde_json::to_string(&requested).unwrap(), settings);
        assert_eq!(
            digest(&serde_json::to_vec(&requested).unwrap()),
            boundary["intent"].as_str().unwrap()
        );
        let complete = custom["admitted"][0]["journal"]
            .as_str()
            .unwrap()
            .replace(custom["requested"].as_str().unwrap(), settings)
            .replace(
                custom["intent"].as_str().unwrap(),
                boundary["intent"].as_str().unwrap(),
            );
        assert!(complete.contains("\"cpu\":3"));
        rows(complete.as_bytes(), |_, _| Ok(())).unwrap();
    }
    /// An owned HyperBoost entry (destination 100) is the enable pair's own
    /// chain and stores no override; a reader without owned HyperBoost refuses
    /// every such journal. The managed reader consumes the same journals.
    #[test]
    fn hyperboost_rows_are_the_enable_pair_without_a_requested_override() {
        let v = vector();
        for (key, admitted) in [("admitted", true), ("refused", false)] {
            let cases = v["hyperBoostRows"][key].as_array().unwrap();
            assert!(!cases.is_empty());
            for case in cases {
                let journal = case["journal"].as_str().unwrap().as_bytes();
                assert_eq!(
                    rows(journal, |_, _| Ok(())).is_ok(),
                    admitted && cfg!(feature = "hyperboost"),
                    "{}",
                    case["name"]
                );
            }
        }
    }
    /// Leaving HyperBoost for a battery preset journals the restore pair as
    /// 80-83 first; a reader without the restore sequence refuses every such
    /// journal. The managed reader consumes the same journals.
    #[test]
    fn hyperboost_exit_rows_journal_the_restore_pair_first() {
        let v = vector();
        let rows_vector = &v["hyperBoostExitRows"];
        for (key, admitted) in [("admitted", true), ("refused", false)] {
            let cases = rows_vector[key].as_array().unwrap();
            assert!(!cases.is_empty());
            for case in cases {
                let journal = case["journal"].as_str().unwrap().as_bytes();
                assert_eq!(
                    rows(journal, |_, _| Ok(())).is_ok(),
                    admitted && cfg!(feature = "hyperboost-exit"),
                    "{}",
                    case["name"]
                );
            }
        }
    }
    #[test]
    fn canonical_shared_grammar_and_original_generation_commitment() {
        let v = vector();
        let segment = v["segment"].as_str().unwrap().as_bytes();
        // Every admitted RZ09-0581 pair destination (Silent, Balanced,
        // Performance, Battery Saver, Battery Balanced) is a valid row; Custom
        // without its settings and out-of-range values are denied with a
        // valid intent digest.
        for (key, admitted) in [("admitted", true), ("refused", false)] {
            for row in v["presetRows"][key].as_array().unwrap() {
                let text = std::str::from_utf8(segment)
                    .unwrap()
                    .replace(
                        "\"requested\":{\"value\":1,",
                        &format!("\"requested\":{{\"value\":{},", row["value"]),
                    )
                    .replace(
                        v["intent"].as_str().unwrap(),
                        row["intent"].as_str().unwrap(),
                    )
                    .replace(
                        "\"destination\":1",
                        &format!("\"destination\":{}", row["destination"]),
                    );
                assert_eq!(text.matches(row["intent"].as_str().unwrap()).count(), 2);
                assert_eq!(
                    rows(text.as_bytes(), |_, _| Ok(())).is_ok(),
                    admitted,
                    "{row}"
                );
            }
        }
        // A destination alone still needs its own valid value range.
        for destination in [6, -1] {
            let text = std::str::from_utf8(segment).unwrap().replace(
                "\"destination\":1",
                &format!("\"destination\":{destination}"),
            );
            assert!(rows(text.as_bytes(), |_, _| Ok(())).is_err());
        }
        let cp = Checkpoint::parse(v["checkpoint"].as_str().unwrap().as_bytes()).unwrap();
        assert_eq!(cp.segment, digest(segment));
        assert_eq!(cp.records, 2);
        let view = active(Some(v["active"].as_str().unwrap().as_bytes().to_vec())).unwrap();
        assert_eq!(view.sequence, 1);
        assert_eq!(view.head, digest(&cp.bytes()));
        let mut commitment = digest(&lines(
            "OpenBlade.ThermalGeneration.v1",
            &[
                "1".repeat(32),
                "2".repeat(32),
                format!("{}-service", "3".repeat(64)),
            ],
        ));
        rows(segment, |e, raw| {
            assert_eq!(e.intent, v["intent"].as_str().unwrap());
            commitment = digest(&lines(
                "OpenBlade.ThermalGenerationRow.v1",
                &[
                    commitment.clone(),
                    digest(raw),
                    digest(v["owner"].as_str().unwrap().as_bytes()),
                ],
            ));
            Ok(())
        })
        .unwrap();
        assert_eq!(commitment, v["generation"].as_str().unwrap());
        for bad in v["rejectedRows"].as_array().unwrap() {
            assert!(rows(bad.as_str().unwrap().as_bytes(), |_, _| Ok(())).is_err());
        }
        let b = Memory::default();
        for (n, k) in [
            ("segment", "segment"),
            ("checkpoint", "checkpoint"),
            ("roll", "roll"),
        ] {
            b.files
                .borrow_mut()
                .insert(name(n, 1), v[k].as_str().unwrap().as_bytes().to_vec());
        }
        b.files
            .borrow_mut()
            .insert(ACTIVE.into(), view.physical.clone().unwrap());
        inspect(&b, &view, |_, _| Ok(())).unwrap();
    }
    /// Every state a cut roll leaves is finished from the old journal alone,
    /// also where the finishing is cut again, and it ends as the roll that was
    /// not cut: the same rows, sealed once.
    #[test]
    fn a_roll_cut_at_any_point_is_finished_to_the_same_files() {
        let v = vector();
        let original = v["segment"].as_str().unwrap().as_bytes().to_vec();
        let rolling = |cut: usize| {
            let b = Memory::default();
            b.files.borrow_mut().insert(ACTIVE.into(), original.clone());
            b.cut.set(cut);
            let result = reserve(&b, Some(&original), SEGMENT, |_, _| Ok(()));
            assert_eq!(result.is_ok(), cut == 0 || cut > CUTS, "{cut}");
            b
        };
        let finish = |b: &Memory| {
            let view = active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap();
            recover(b, view, |_, _| Ok(()))
        };
        let whole = rolling(CUTS + 1);
        assert_eq!(whole.step.get(), CUTS);
        assert_eq!(whole.files.borrow()[&name("segment", 1)], original);
        for cut in 1..=CUTS {
            for again in 0..=CUTS {
                let b = rolling(cut);
                b.step.set(0);
                b.cut.set(again);
                let finished = finish(&b);
                assert_eq!(finished.is_ok(), again == 0 || again > b.step.get());
                b.cut.set(0);
                if b.files.borrow().len() > 1 {
                    let view = finish(&b).unwrap();
                    inspect(&b, &view, |_, _| Ok(())).unwrap();
                    assert_eq!(*b.files.borrow(), *whole.files.borrow(), "{cut} {again}");
                } else {
                    assert_eq!(cut, 1, "only a roll that wrote nothing leaves nothing");
                    assert_eq!(b.files.borrow()[ACTIVE], original);
                }
            }
        }
    }
    /// What no roll of the journal leaves refuses, and nothing is written:
    /// a stage of a row, a changed byte in a file before the last, a last file
    /// longer than its bytes, files out of order or of another sequence, and
    /// a journal that a roll would not have sealed.
    #[test]
    fn files_that_no_cut_of_this_roll_leaves_are_refused() {
        let v = vector();
        let original = v["segment"].as_str().unwrap().as_bytes().to_vec();
        let b = Memory::default();
        b.files.borrow_mut().insert(ACTIVE.into(), original.clone());
        // Cut right before the rename: every file is complete.
        b.cut.set(CUTS - 1);
        assert!(reserve(&b, Some(&original), SEGMENT, |_, _| Ok(())).is_err());
        let complete = b.files.borrow().clone();
        assert_eq!(complete.len(), 5);
        let roll = [
            name("segment", 1),
            name("checkpoint", 1),
            name("roll", 1),
            STAGING.to_owned(),
        ];
        let refused = |case: &str, files: BTreeMap<String, Vec<u8>>| {
            let b = Memory {
                files: RefCell::new(files.clone()),
                ..Memory::default()
            };
            let view = active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap();
            assert!(recover(&b, view, |_, _| Ok(())).is_err(), "{case}");
            assert_eq!(*b.files.borrow(), files, "{case}");
        };
        let prepared = original[..original.iter().position(|b| *b == 10).unwrap() + 1].to_vec();
        // Nor does a roll begin beside a row being staged.
        let staged = Memory::default();
        for name in [ACTIVE, PENDING] {
            let bytes = original.clone();
            staged.files.borrow_mut().insert(name.into(), bytes);
        }
        let before = staged.files.borrow().clone();
        assert!(reserve(&staged, Some(&original), SEGMENT, |_, _| Ok(())).is_err());
        assert_eq!(*staged.files.borrow(), before);
        for left in 1..=4 {
            let mut files = complete.clone();
            for name in &roll[left..] {
                files.remove(name);
            }
            for name in &roll[..left - 1] {
                let mut changed = files.clone();
                changed.get_mut(name).unwrap()[0] ^= 1;
                refused(&format!("{left}: changed {name}"), changed);
                let mut short = files.clone();
                short.get_mut(name).unwrap().pop();
                refused(&format!("{left}: short {name}"), short);
                let mut missing = files.clone();
                missing.remove(name);
                refused(&format!("{left}: missing {name}"), missing);
            }
            let last = &roll[left - 1];
            let mut long = files.clone();
            long.get_mut(last).unwrap().push(0);
            refused(&format!("{left}: long {last}"), long);
            let mut other = files.clone();
            other.get_mut(last).unwrap().fill(0);
            let b = Memory {
                files: RefCell::new(other),
                ..Memory::default()
            };
            let view = active(Some(original.clone())).unwrap();
            recover(&b, view, |_, _| Ok(())).unwrap();
            for (stage, bytes) in [("empty", vec![]), ("row", original.clone())] {
                let mut staged = files.clone();
                staged.insert(PENDING.into(), bytes);
                refused(&format!("{left}: {stage} stage"), staged);
            }
            for (case, name) in [("next", name("segment", 2)), ("other", "other".into())] {
                let mut added = files.clone();
                added.insert(name, vec![]);
                refused(&format!("{left}: {case}"), added);
            }
            for (case, tail) in [("unsettled", Some(&prepared)), ("no rows", None)] {
                let mut files = files.clone();
                files.remove(ACTIVE);
                files.extend(tail.map(|tail| (ACTIVE.into(), tail.clone())));
                files.insert(roll[0].clone(), tail.cloned().unwrap_or_default());
                refused(&format!("{left}: {case}"), files);
            }
        }
    }
    /// The order of the files is the only thing `left_files` accepts, beside
    /// the stage alone.
    #[test]
    fn only_a_prefix_of_the_files_of_a_roll_counts() {
        for bits in 0..16u8 {
            let present = core::array::from_fn(|i| bits >> i & 1 == 1);
            let left = match bits {
                0 => Some(Left::Nothing),
                1 => Some(Left::Roll(1)),
                3 => Some(Left::Roll(2)),
                7 => Some(Left::Roll(3)),
                15 => Some(Left::Roll(4)),
                8 => Some(Left::Compaction),
                _ => None,
            };
            assert_eq!(left_files(present).ok(), left, "{bits:04b}");
        }
    }
    /// The files of one state of the v2 vectors, by the names a `Backend` uses.
    fn files_of(v: &Value, files: &Value) -> BTreeMap<String, Vec<u8>> {
        let files = files.as_object().unwrap().iter();
        files
            .map(|(name, parts)| {
                let mut parts = parts
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| p.as_str().unwrap());
                let mut bytes = parts.next().unwrap().as_bytes().to_vec();
                for row in parts {
                    bytes.extend(v["rows"][row].as_str().unwrap().as_bytes());
                    bytes.push(b'\n');
                }
                let name = name.strip_prefix("thermal-history/").unwrap_or(name);
                (name.to_owned(), bytes)
            })
            .collect()
    }
    fn holding(files: &BTreeMap<String, Vec<u8>>) -> Memory {
        Memory {
            files: RefCell::new(files.clone()),
            ..Memory::default()
        }
    }
    fn read_view(b: &Memory) -> io::Result<View> {
        active(b.read(ACTIVE, SEGMENT + 2048)?)
    }
    fn v2() -> Value {
        serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/thermal-history-v2.json"
        ))
        .unwrap()
    }
    /// The cases of `key` that this build admits rows of.
    fn admitted<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
        let cases = v[key].as_array().unwrap().iter();
        cases
            .filter(|case| cfg!(feature = "hyperboost") || case.get("hyperBoost").is_none())
            .collect()
    }
    /// The managed reader consumes the same vectors
    /// (`NativeThermalHistoryV2Tests`): every history with a v2 record that
    /// both accept, and the ones that break one rule each.
    #[test]
    fn v2_histories_match_the_managed_reader() {
        let v = v2();
        let mut refused = 0;
        for case in admitted(&v, "histories") {
            let b = holding(&files_of(&v, &case["files"]));
            let read =
                read_view(&b).and_then(|view| inspect(&b, &view, |_, _| Ok(())).map(|()| view));
            if case["accepted"] == false {
                assert!(read.is_err(), "{}", case["name"]);
                refused += 1;
                continue;
            }
            let view = read.unwrap_or_else(|error| std::panic!("{}: {error}", case["name"]));
            assert_eq!(view.dropped.requests, case["dropped"], "{}", case["name"]);
            assert_eq!(rows_in(&view.tail), case["rows"], "{}", case["name"]);
            // What was read is what a writer writes.
            let sealed = Sealed::authenticate(&b, view.sequence, |_, _| Ok(())).unwrap();
            let physical = sealed.active(&view.dropped, &view.tail);
            assert_eq!(view.physical, Some(physical), "{}", case["name"]);
        }
        assert!(refused > 40, "{refused}");
    }
    fn rows_in(bytes: &[u8]) -> usize {
        bytes.iter().filter(|b| **b == b'\n').count()
    }
    /// The operation the vectors describe, begun on the files before it.
    fn begin(b: &Memory, kind: &Value) -> io::Result<Sealed> {
        let view = read_view(b)?;
        let sealed = authenticated(b, &view, &mut |_, _| Ok(()))?;
        let roll = if kind == "roll" {
            Roll::split(&sealed, &view, |_, _| Ok(()))?
        } else {
            compacted(&sealed, &view, |_, _| Ok(()))?.ok_or_else(deny)?
        };
        roll.finish(b, &view)
    }
    /// Each split roll and compaction leaves the files the vectors say, with
    /// the same live owners, and every state a cut one leaves is finished to
    /// the same files from the old journal alone, also where the finishing is
    /// cut again.
    #[test]
    fn v2_operations_match_the_managed_reader_at_every_cut() {
        let v = v2();
        let operations = admitted(&v, "operations");
        assert!(operations.len() > 20);
        for case in operations {
            let name = &case["name"];
            let (before, after) = (files_of(&v, &case["before"]), files_of(&v, &case["after"]));
            let whole = holding(&before);
            begin(&whole, &case["kind"]).unwrap_or_else(|error| std::panic!("{name}: {error}"));
            assert_eq!(*whole.files.borrow(), after, "{name}");
            let live = |b: &Memory| {
                let view = read_view(b).unwrap();
                inspect(b, &view, |_, _| Ok(())).unwrap();
                rows_with_owners(&view.tail, |_, _| Ok(()))
                    .unwrap()
                    .2
                    .bytes()
                    .unwrap()
            };
            assert_eq!(live(&holding(&before)), live(&whole), "{name}");
            let cuts = whole.step.get();
            assert_eq!(cuts, if case["kind"] == "roll" { CUTS } else { 5 });
            for cut in 1..=cuts {
                for again in [0, cut / 2 + 1, cuts] {
                    let b = holding(&before);
                    b.cut.set(cut);
                    assert!(begin(&b, &case["kind"]).is_err());
                    b.step.set(0);
                    b.cut.set(again);
                    let _ = recover(&b, read_view(&b).unwrap(), |_, _| Ok(()));
                    b.cut.set(0);
                    let view = recover(&b, read_view(&b).unwrap(), |_, _| Ok(())).unwrap();
                    inspect(&b, &view, |_, _| Ok(())).unwrap();
                    let nothing = cut == 1;
                    let files = if nothing { &before } else { &after };
                    assert_eq!(*b.files.borrow(), *files, "{name}: {cut} {again}");
                }
            }
        }
    }
    type Files = BTreeMap<String, Vec<u8>>;
    /// The files an operation leaves up to each one, for a case of the vectors:
    /// their names in order, the last file of each state being complete.
    fn states(v: &Value, case: &Value) -> Vec<(Vec<String>, Files)> {
        let (before, mut after) = (files_of(v, &case["before"]), files_of(v, &case["after"]));
        let stage = after.remove(ACTIVE).unwrap();
        let new = after
            .into_iter()
            .filter(|(name, _)| !before.contains_key(name));
        let mut new: Vec<_> = new.collect();
        new.sort_by_key(|(name, _)| KINDS.iter().position(|kind| name.starts_with(kind)));
        new.push((STAGING.into(), stage));
        (1..=new.len())
            .map(|left| {
                let mut files = before.clone();
                files.extend(new[..left].iter().cloned());
                (
                    new[..left].iter().map(|(name, _)| name.clone()).collect(),
                    files,
                )
            })
            .collect()
    }
    /// A full roll that seals something live is finished as one, also where a
    /// split roll could start. While its segment holds no more than the split
    /// one's, either makes room, and what is live then stays in the journal.
    #[test]
    fn a_full_roll_over_something_live_is_finished_as_one() {
        let v = v2();
        for case in admitted(&v, "full") {
            let name = &case["name"];
            let (before, after) = (files_of(&v, &case["before"]), files_of(&v, &case["after"]));
            let b = holding(&before);
            let view = read_view(&b).unwrap();
            let sealed = authenticated(&b, &view, &mut |_, _| Ok(())).unwrap();
            super::reserve(&b, &view, &sealed, SEGMENT, |_, _| Ok(())).unwrap();
            assert_eq!(*b.files.borrow(), after, "{name}");
            for (names, mut files) in states(&v, case) {
                let last = names.last().unwrap();
                for cut in [0, 1, files[last].len() - 1, files[last].len()] {
                    files.get_mut(last).unwrap().truncate(cut);
                    let b = holding(&files);
                    let view = recover(&b, read_view(&b).unwrap(), |_, _| Ok(())).unwrap();
                    inspect(&b, &view, |_, _| Ok(())).unwrap();
                    if names.len() > 1 {
                        assert_eq!(*b.files.borrow(), after, "{name}: {names:?} {cut}");
                    }
                    files = states(&v, case).swap_remove(names.len() - 1).1;
                }
            }
        }
    }
    /// Files that no cut of the journal's own operation leaves refuse, and
    /// nothing is written.
    #[test]
    fn files_that_no_cut_of_a_v2_operation_leaves_are_refused() {
        let v = v2();
        let refused = |case: &Value, what: &str, files: &BTreeMap<String, Vec<u8>>| {
            let b = holding(files);
            let result = recover(&b, read_view(&b).unwrap(), |_, _| Ok(()));
            assert!(result.is_err(), "{}: {what}", case["name"]);
            assert_eq!(*b.files.borrow(), *files, "{}: {what}", case["name"]);
        };
        for case in admitted(&v, "operations") {
            let view = read_view(&holding(&files_of(&v, &case["before"]))).unwrap();
            let owners = rows_with_owners(&view.tail, |_, _| Ok(())).unwrap().2;
            let fans = owners.fan.is_some();
            for (names, files) in states(&v, case) {
                let (last, whole) = names.split_last().unwrap();
                let mut any = files.clone();
                any.get_mut(last).unwrap().fill(0);
                let b = holding(&any);
                recover(&b, read_view(&b).unwrap(), |_, _| Ok(())).unwrap();
                assert_eq!(*b.files.borrow(), files_of(&v, &case["after"]));
                let mut long = files.clone();
                let file = long.get_mut(last).unwrap();
                file.push(0);
                // Up to the whole journal it may be the segment of a full roll,
                // which only held fans refuse.
                if names.len() == 1 && *last != STAGING && !fans {
                    file.resize(view.tail.len() + 1, 0);
                }
                refused(case, "a longer last file", &long);
                let mut staged = files.clone();
                staged.insert(PENDING.into(), Vec::new());
                refused(case, "a row's stage", &staged);
                for name in whole {
                    let mut changed = files.clone();
                    *changed.get_mut(name).unwrap().last_mut().unwrap() ^= 1;
                    refused(case, "a changed file", &changed);
                    let mut missing = files.clone();
                    missing.remove(name);
                    refused(case, "a missing file", &missing);
                }
            }
        }
        for case in admitted(&v, "idle") {
            let mut files = files_of(&v, &case["before"]);
            let view = read_view(&holding(&files)).unwrap();
            let file = if case["kind"] == "roll" {
                name("segment", view.sequence + 1)
            } else {
                STAGING.into()
            };
            assert!(begin(&holding(&files), &case["kind"]).is_err());
            files.insert(file, Vec::new());
            refused(case, "a file beside it", &files);
        }
    }
    /// `make_room` for `needed` bytes after the tail of `b`, once.
    fn room(b: &Memory, want: Room) -> io::Result<Option<Vec<u8>>> {
        let view = read_view(b)?;
        let sealed = authenticated(b, &view, &mut |_, _| Ok(()))?;
        Ok(make_room(b, &view, &sealed, want, |_, _| Ok(()))?.map(|(_, tail)| tail))
    }
    /// The room asked for picks the change: nothing while it is there, else the
    /// compaction where that is enough, and else the split roll. The writer
    /// leaves the files of the vectors, so what the managed reader accepts after
    /// a cut of them it accepts after a cut of the writer.
    #[test]
    fn room_beside_something_live_takes_the_change_that_makes_it() {
        let v = v2();
        let mut changed = [0; 2];
        let mut compacted_first = 0;
        for case in admitted(&v, "operations") {
            let name = &case["name"];
            let (before, after) = (files_of(&v, &case["before"]), files_of(&v, &case["after"]));
            let length = |b: &Memory| read_view(b).unwrap().tail.len();
            let b = holding(&before);
            let old = read_view(&b).unwrap().tail;
            assert_eq!(room(&b, Room::Beside(SEGMENT - old.len())).unwrap(), None);
            assert_eq!(room(&b, Room::Tidy).unwrap(), None, "{name}: too little");
            let want = Room::Beside(SEGMENT - length(&holding(&after)));
            let tail = room(&b, want).unwrap();
            if length(&holding(&after)) == 0 {
                // Nothing is live, and `reserve` rolls.
                assert_eq!((tail, &*b.files.borrow()), (None, &before), "{name}");
                assert!(made(&old, want).unwrap().is_empty());
                continue;
            }
            if case["kind"] == "roll" && read_view(&b).unwrap().sequence == 0 {
                // Its replaced steps free as much, and that seals nothing.
                assert!(read_view(&b).unwrap().dropped.any(), "{name}");
                compacted_first += 1;
                continue;
            }
            assert_eq!(*b.files.borrow(), after, "{name}");
            assert_eq!(tail, Some(read_view(&b).unwrap().tail), "{name}");
            assert_eq!(made(&old, want).unwrap(), [tail.unwrap()], "{name}");
            let roll = usize::from(case["kind"] == "roll");
            changed[roll] += 1;
            for cut in 1..=b.step.get() {
                let b = holding(&before);
                b.cut.set(cut);
                assert!(room(&b, want).is_err());
                b.cut.set(0);
                let view = recover(&b, read_view(&b).unwrap(), |_, _| Ok(())).unwrap();
                let files = if cut == 1 { &before } else { &after };
                assert_eq!(*b.files.borrow(), *files, "{name}: {cut}");
                assert!(view.tail == old || made(&old, want).unwrap() == [view.tail]);
            }
            let staged = holding(&before);
            let stage = (PENDING.to_owned(), vec![1]);
            staged.files.borrow_mut().extend([stage]);
            assert!(room(&staged, want).is_err(), "{name}: a row's stage");
            assert_eq!(staged.files.borrow().len(), before.len() + 1);
        }
        assert!(changed[0] > 10 && changed[1] > 5, "{changed:?}");
        assert_eq!(compacted_first, 1);
        // Neither alone is enough: the compaction, and then the roll.
        let both = v["operations"].as_array().unwrap().iter();
        let more = Room::Beside(SEGMENT);
        let mut both = both.filter(|case| {
            let b = holding(&files_of(&v, &case["before"]));
            made(&read_view(&b).unwrap().tail, more).unwrap().len() == 2
        });
        let case = both.next().expect("rows for both changes");
        let b = holding(&files_of(&v, &case["before"]));
        let old = read_view(&b).unwrap().tail;
        let tails = [(); 2].map(|()| room(&b, more).unwrap().unwrap());
        assert_eq!(tails.to_vec(), made(&old, more).unwrap());
        let view = read_view(&b).unwrap();
        assert!(view.sequence > 0 && view.tail == tails[1] && !view.dropped.any());
        inspect(&b, &view, |_, _| Ok(())).unwrap();
        assert_eq!(room(&b, more).unwrap(), None, "nothing is left to change");
    }
    /// Where nothing helps, nothing is written and nothing is refused: what
    /// does not fit is `reserve`'s to refuse.
    #[test]
    fn a_journal_that_no_change_helps_stays_as_it_is() {
        let v = v2();
        for case in admitted(&v, "idle") {
            let before = files_of(&v, &case["before"]);
            let b = holding(&before);
            let done = room(&b, Room::Beside(SEGMENT));
            let unsettled = case["name"].as_str().unwrap().contains("unsettled");
            // The other of the two changes may still help it.
            let other = matches!(&done, Ok(Some(_)));
            assert_eq!(done.is_err(), unsettled, "{}", case["name"]);
            assert!(other || *b.files.borrow() == before, "{}", case["name"]);
        }
        assert_eq!(
            room(&Memory::default(), Room::Beside(SEGMENT)).unwrap(),
            None
        );
    }
    /// A request that nothing live stands beside, or that ends what is live,
    /// rolls the whole journal with v1 records, and held fans refuse that.
    #[test]
    fn a_reservation_writes_no_v2_record() {
        let v = v2();
        for case in admitted(&v, "operations") {
            let before = files_of(&v, &case["before"]);
            let b = holding(&before);
            let view = read_view(&b).unwrap();
            let sealed = authenticated(&b, &view, &mut |_, _| Ok(())).unwrap();
            let owners = rows_with_owners(&view.tail, |_, _| Ok(())).unwrap().2;
            let done = super::reserve(&b, &view, &sealed, SEGMENT, |_, _| Ok(()));
            assert_eq!(done.is_err(), owners.fan.is_some(), "{}", case["name"]);
            if owners.fan.is_some() {
                assert!(known_capacity_refusal(&done.err().unwrap()));
                assert_eq!(*b.files.borrow(), before);
            }
        }
    }
    #[test]
    fn unresolved_foreign_missing_and_oversized_capacity_remain_fenced() {
        let v = vector();
        let original = v["segment"].as_str().unwrap().as_bytes().to_vec();
        let b = Memory::default();
        b.files.borrow_mut().insert(ACTIVE.into(), original.clone());
        let before = b.files.borrow().clone();
        assert!(reserve(&b, Some(&original), SEGMENT + 1, |_, _| Ok(())).is_err());
        assert_eq!(*b.files.borrow(), before);
        assert!(reserve(&b, Some(&original), SEGMENT, |_, _| Err(deny())).is_err());
        assert_eq!(*b.files.borrow(), before);
        reserve(&b, Some(&original), SEGMENT, |_, _| Ok(())).unwrap();
        let mut crossed = active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap();
        crossed.tail = original.clone();
        assert!(
            inspect(&b, &crossed, |_, _| Ok(())).is_err(),
            "same request cannot restart at a segment boundary"
        );
        for kind in ["segment", "checkpoint", "roll"] {
            let file = b.files.borrow_mut().remove(&name(kind, 1)).unwrap();
            let view = active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap();
            assert!(inspect(&b, &view, |_, _| Ok(())).is_err());
            b.files.borrow_mut().insert(name(kind, 1), file);
        }
        b.files.borrow_mut().insert("foreign.bin".into(), vec![1]);
        let view = active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap();
        assert!(inspect(&b, &view, |_, _| Ok(())).is_err());
        let prepared = original[..original.iter().position(|b| *b == 10).unwrap() + 1].to_vec();
        let b = Memory::default();
        b.files.borrow_mut().insert(ACTIVE.into(), prepared.clone());
        assert!(reserve(&b, Some(&prepared), SEGMENT, |_, _| Ok(())).is_err());
        assert_eq!(b.files.borrow().len(), 1);
    }
    #[test]
    fn battery_correction_complete_rehashed_vectors_agree_for_active_and_archived_history() {
        let v: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/battery-history-v1.json"
        ))
        .unwrap();
        for case in v["corrections"].as_array().unwrap() {
            let raw = case["journal"].as_str().unwrap().as_bytes();
            let valid = case["valid"].as_bool().unwrap();
            assert_eq!(digest(raw), case["sha256"].as_str().unwrap());
            for rolled in [false, true] {
                let raw = if rolled {
                    case["archivedJournal"].as_str().unwrap().as_bytes()
                } else {
                    raw
                };
                let b = Memory::default();
                let physical = if rolled {
                    let cp = Checkpoint {
                        sequence: 1,
                        previous: "0".repeat(64),
                        segment: digest(raw),
                        length: raw.len() as u64,
                        records: raw.iter().filter(|&&c| c == b'\n').count() as u64,
                        dropped: Dropped::default(),
                    }
                    .bytes();
                    let empty = envelope(1, &digest(&cp), &[]);
                    let roll = lines(
                        "OpenBlade.ThermalRoll.v1",
                        &[digest(raw), digest(&empty), digest(&cp), CONTRACT.into()],
                    );
                    for (n, bytes) in [
                        ("segment", raw.to_vec()),
                        ("checkpoint", cp.clone()),
                        ("roll", roll),
                    ] {
                        b.files.borrow_mut().insert(name(n, 1), bytes);
                    }
                    empty
                } else {
                    raw.to_vec()
                };
                b.files.borrow_mut().insert(ACTIVE.into(), physical.clone());
                let before = b.files.borrow().clone();
                let view = active(Some(physical)).unwrap();
                let result = inspect(&b, &view, |e, _| {
                    assert_eq!(e.owner, "7".repeat(64));
                    Ok(())
                });
                assert_eq!(result.is_ok(), valid, "{} rolled={rolled}", case["name"]);
                assert_eq!(
                    *b.files.borrow(),
                    before,
                    "rejection must not rewrite history"
                );
            }
        }
    }
    #[test]
    fn battery_correction_completed_terminals_roll_and_recover_without_settling_pending_or_owned_rows()
     {
        let v: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/battery-history-v1.json"
        ))
        .unwrap();
        let confirmed = v["standalone"].as_str().unwrap().as_bytes().to_vec();
        let mut entry: Entry =
            serde_json::from_slice(confirmed.split(|b| *b == b'\n').next().unwrap()).unwrap();
        let battery = entry.battery.as_mut().unwrap();
        battery.baseline = battery.target;
        entry.intent = battery.hash().unwrap();
        let mut unchanged = Vec::new();
        for progress in [0, 63] {
            entry.progress = progress;
            unchanged.extend(serde_json::to_vec(&entry).unwrap());
            unchanged.push(b'\n');
        }
        for raw in [&confirmed, &unchanged] {
            assert!(handback_complete(raw).unwrap());
            for interrupted in [false, true] {
                let b = Memory::default();
                b.files.borrow_mut().insert(ACTIVE.into(), raw.to_vec());
                if interrupted {
                    b.cut.set(12);
                }
                let result = reserve(&b, Some(raw), SEGMENT, |_, _| Ok(()));
                if interrupted {
                    assert!(result.is_err());
                    assert_eq!(b.files.borrow().get(ACTIVE).unwrap(), raw);
                    b.cut.set(0);
                    let view =
                        recover(&b, active(Some(raw.to_vec())).unwrap(), |_, _| Ok(())).unwrap();
                    inspect(&b, &view, |_, _| Ok(())).unwrap();
                } else {
                    assert!(result.unwrap().is_empty());
                    inspect(
                        &b,
                        &active(b.read(ACTIVE, SEGMENT + 2048).unwrap()).unwrap(),
                        |_, _| Ok(()),
                    )
                    .unwrap();
                }
                assert_eq!(b.files.borrow().get(&name("segment", 1)).unwrap(), raw);
                let cp = Checkpoint::parse(b.files.borrow().get(&name("checkpoint", 1)).unwrap())
                    .unwrap();
                assert_eq!(cp.segment, digest(raw));
                assert_eq!(cp.length, raw.len() as u64);
                assert_eq!(
                    b.files.borrow().get(ACTIVE).unwrap(),
                    &envelope(1, &digest(&cp.bytes()), &[])
                );
            }
        }
        let owned = v["interleaved"]
            .as_str()
            .unwrap()
            .lines()
            .take_while(|line| !line.contains("\"battery\":"))
            .map(|line| format!("{line}\n"))
            .collect::<String>()
            .into_bytes();
        for raw in [
            confirmed
                .split_inclusive(|b| *b == b'\n')
                .take(2)
                .flatten()
                .copied()
                .collect::<Vec<_>>(),
            confirmed
                .split_inclusive(|b| *b == b'\n')
                .take(3)
                .flatten()
                .copied()
                .collect(),
            owned,
        ] {
            let b = Memory::default();
            b.files.borrow_mut().insert(ACTIVE.into(), raw.clone());
            assert!(reserve(&b, Some(&raw), SEGMENT, |_, _| Ok(())).is_err());
            assert_eq!(b.files.borrow().len(), 1);
            assert_eq!(b.files.borrow().get(ACTIVE).unwrap(), &raw);
            let cp = Checkpoint {
                sequence: 1,
                previous: "0".repeat(64),
                segment: digest(&raw),
                length: raw.len() as u64,
                records: raw.iter().filter(|&&c| c == b'\n').count() as u64,
                dropped: Dropped::default(),
            }
            .bytes();
            let empty = envelope(1, &digest(&cp), &[]);
            let intent = lines(
                "OpenBlade.ThermalRoll.v1",
                &[digest(&raw), digest(&empty), digest(&cp), CONTRACT.into()],
            );
            for (n, bytes) in [
                ("segment", raw.clone()),
                ("checkpoint", cp),
                ("roll", intent),
            ] {
                b.files.borrow_mut().insert(name(n, 1), bytes);
            }
            let before = b.files.borrow().clone();
            assert!(recover(&b, active(Some(raw)).unwrap(), |_, _| Ok(())).is_err());
            assert!(inspect(&b, &active(Some(empty)).unwrap(), |_, _| Ok(())).is_err());
            assert_eq!(*b.files.borrow(), before);
        }
    }
    /// A capacity refusal stays known, whether or not it names a reason.
    #[test]
    fn a_capacity_refusal_with_a_reason_is_still_known() {
        let plain = capacity_refusal();
        assert!(known_capacity_refusal(&plain));
        assert_eq!(capacity_reason(&plain), None);
        let because = capacity_refusal_because("Turn it off first.");
        assert!(known_capacity_refusal(&because));
        assert_eq!(capacity_reason(&because), Some("Turn it off first."));
        assert_eq!(because.to_string(), "Turn it off first.");
        let other = io::Error::from(io::ErrorKind::StorageFull);
        assert!(!known_capacity_refusal(&other));
        assert_eq!(capacity_reason(&other), None);
    }

    /// Native ownership of HyperBoost is the history's: a settled HyperBoost
    /// entry with no later confirmed exit or HyperBoost retirement.
    #[cfg(feature = "hyperboost")]
    #[test]
    fn hyperboost_ownership_follows_settled_performance_rows() {
        use crate::thermal_mutation::{HYPERBOOST, Preset};
        let balanced = crate::thermal_mutation::Destination::Preset(Preset::Balanced).wire();
        let battery = crate::thermal_mutation::Destination::Preset(Preset::BatterySaver).wire();
        let mut next = 0u32;
        let mut request = |destination: i32, progress: &[u8]| {
            next += 1;
            let mut bytes = Vec::new();
            for &progress in progress {
                let entry = Entry {
                    tfc: None,
                    battery: None,
                    fan: None,
                    request: format!("00000000-0000-4000-8000-{next:012}"),
                    owner: "a".repeat(64),
                    user_sid: "S-1-5-21-1-2-3-1001".into(),
                    caller_pid: 7,
                    session: 1,
                    requested: None,
                    destination,
                    intent: digest(b"null"),
                    progress,
                    reconciled: None,
                };
                bytes.extend(serde_json::to_vec(&entry).unwrap());
                bytes.push(b'\n');
            }
            bytes
        };
        let entered = request(HYPERBOOST, &[0, 1, 2, 3, 4, 5]);
        let owned = |parts: &[&[u8]]| hyperboost_owned(&parts.concat()).unwrap();
        assert!(!owned(&[]));
        assert!(owned(&[&entered]));
        // A confirmed exit, direct or through the restore chain, ends it.
        assert!(!owned(&[&entered, &request(balanced, &[0, 1, 2, 3, 4, 5])]));
        assert!(!owned(&[
            &entered,
            &request(battery, &[0, 80, 81, 82, 83, 1, 2, 3, 4, 5])
        ]));
        // So does the read-only settlement of an exit firmware already made.
        assert!(!owned(&[&entered, &request(HYPERBOOST, &[0, 6])]));
        // A retired exit and an unsettled one leave it owned.
        assert!(owned(&[&entered, &request(balanced, &[0, 6])]));
        assert!(owned(&[&entered, &request(balanced, &[0, 1, 2])]));
        // An entry that did not settle, or settled unsubmitted, owns nothing.
        assert!(!owned(&[&request(HYPERBOOST, &[0, 1, 2])]));
        assert!(!owned(&[&request(HYPERBOOST, &[0, 6])]));
        // An entry after an exit owns again, and that entry is the owner.
        let again = [
            entered.clone(),
            request(balanced, &[0, 1, 2, 3, 4, 5]),
            request(HYPERBOOST, &[0, 1, 2, 3, 4, 5]),
        ]
        .concat();
        assert!(hyperboost_owned(&again).unwrap());
        let first = hyperboost_owner(&entered).unwrap().unwrap();
        let second = hyperboost_owner(&again).unwrap().unwrap();
        assert_eq!((second.destination, second.progress), (HYPERBOOST, 5));
        assert_ne!(second.request, first.request);
        assert!(hyperboost_owner(&[]).unwrap().is_none());
        // Rows that do not validate are refused, never read as unowned.
        let mut broken = entered.clone();
        broken.pop();
        assert!(hyperboost_owned(&broken).is_err());
    }
    /// The request order holds across a sealed boundary too: a segment that
    /// begins with the request the one before it ended with is refused, with
    /// every digest right.
    #[test]
    fn a_segment_must_continue_the_rows_of_the_one_before_it() {
        let segment = vector()["segment"].as_str().unwrap().as_bytes().to_vec();
        let mut last = segment
            .split_inclusive(|b| *b == b'\n')
            .next_back()
            .and_then(|row| serde_json::from_slice::<Entry>(row).ok())
            .unwrap();
        let mut request = |id: &str| {
            last.request = id.into();
            (0..=5)
                .flat_map(|progress| {
                    last.progress = progress;
                    let mut row = serde_json::to_vec(&last).unwrap();
                    row.push(b'\n');
                    row
                })
                .collect::<Vec<_>>()
        };
        let (first, second) = (
            request("00000000-0000-4000-8000-000000000001"),
            request("00000000-0000-4000-8000-000000000002"),
        );
        for (next, accepted) in [(&second, true), (&first, false)] {
            let b = Memory::default();
            let mut head = "0".repeat(64);
            let mut old = first.clone();
            for (sequence, segment) in [(1, &first), (2, next)] {
                let checkpoint = Checkpoint {
                    sequence,
                    previous: head.clone(),
                    segment: digest(segment),
                    length: segment.len() as u64,
                    records: 6,
                    dropped: Dropped::default(),
                }
                .bytes();
                if sequence > 1 {
                    old = envelope(sequence - 1, &head, segment);
                }
                head = digest(&checkpoint);
                let empty = envelope(sequence, &head, &[]);
                let roll = lines(
                    "OpenBlade.ThermalRoll.v1",
                    &[digest(&old), digest(&empty), head.clone(), CONTRACT.into()],
                );
                let mut files = b.files.borrow_mut();
                files.insert(name("segment", sequence), segment.clone());
                files.insert(name("checkpoint", sequence), checkpoint);
                files.insert(name("roll", sequence), roll);
            }
            let view = active(Some(envelope(2, &head, &[]))).unwrap();
            assert_eq!(recover(&b, view, |_, _| Ok(())).is_ok(), accepted);
        }
    }
    /// The roll and the active head are derived from whatever checkpoint the
    /// files hold, so only the checkpoint's own fields can contradict the
    /// segment it describes.
    #[test]
    fn a_consistently_rehashed_checkpoint_must_still_describe_its_segment() {
        let segment = vector()["segment"].as_str().unwrap().as_bytes().to_vec();
        let records = segment.iter().filter(|b| **b == b'\n').count() as u64;
        let genuine = Checkpoint {
            sequence: 1,
            previous: "0".repeat(64),
            segment: digest(&segment),
            length: segment.len() as u64,
            records,
            dropped: Dropped::default(),
        };
        type Forge = fn(&mut Checkpoint);
        let cases: [(&str, Forge); 6] = [
            ("genuine", |_| ()),
            ("sequence", |c| c.sequence = 2),
            ("previous", |c| c.previous = digest(b"other")),
            ("segment", |c| c.segment = digest(b"other")),
            ("length", |c| c.length += 1),
            ("records", |c| c.records += 1),
        ];
        for (field, forge) in cases {
            let mut checkpoint = genuine.clone();
            forge(&mut checkpoint);
            let checkpoint = checkpoint.bytes();
            let head = digest(&checkpoint);
            let empty = envelope(1, &head, &[]);
            let roll = lines(
                "OpenBlade.ThermalRoll.v1",
                &[
                    digest(&segment),
                    digest(&empty),
                    head.clone(),
                    CONTRACT.into(),
                ],
            );
            let b = Memory::default();
            for (name, bytes) in [
                (name("checkpoint", 1), checkpoint),
                (name("segment", 1), segment.clone()),
                (name("roll", 1), roll),
            ] {
                b.files.borrow_mut().insert(name, bytes);
            }
            // As a new process reads it, published and interrupted.
            for (physical, sequence) in [(empty, 1), (segment.clone(), 0)] {
                b.files.borrow_mut().insert(ACTIVE.into(), physical.clone());
                let view = active(Some(physical)).unwrap();
                assert_eq!(view.sequence, sequence);
                let recovered = recover(&b, view, |_, _| Ok(()));
                assert_eq!(recovered.is_ok(), field == "genuine", "{field} {sequence}");
            }
        }
    }
}
