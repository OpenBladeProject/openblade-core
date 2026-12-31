//! The rows of a journal: what one holds, in which order they follow each other,
//! and what they leave live.
use super::*;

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
    /// for the settled row its reading proves, and every other row for its
    /// own. `None` for a Reconciled row that proves nothing, or of a
    /// temporary-charge request, which no reader admits.
    pub fn stage(&self) -> Option<u8> {
        if self.progress != crate::fan_history::RECONCILED {
            return Some(self.progress);
        }
        let reading = self.reconciled.as_ref()?;
        match (&self.fan, &self.battery, &self.tfc) {
            (Some(fan), _, _) => fan.reconciles(reading),
            (_, Some(battery), _) => battery.reconciles(reading),
            (_, _, Some(_)) => None,
            _ => crate::thermal_mutation::reconciles(self.destination, reading),
        }
    }
    /// Whether this row took manual fans that a later row must hand back.
    pub fn owns_fans(&self) -> bool {
        self.fan.is_some() && self.stage() == Some(30)
    }
    /// The longest row this request may still write, for capacity
    /// reservations: a Reconciled one, which may replace any settled row.
    pub fn widest_row(&self) -> Self {
        Self {
            progress: crate::fan_history::RECONCILED,
            reconciled: Some(crate::fan_history::Reconciled {
                of: 83,
                observed: [[208, 0]; 2],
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
    pub(super) fn bytes(&self) -> io::Result<Vec<u8>> {
        Ok(serde_json::to_vec(&[
            &self.fan,
            &self.temporary,
            &self.hyperboost,
        ])?)
    }
    pub(super) fn any(&self) -> bool {
        self.fan.is_some() || self.temporary.is_some() || self.hyperboost.is_some()
    }
}
/// What a run of rows ends as.
pub(super) struct Rows {
    pub(super) records: u64,
    pub(super) last: Option<Entry>,
    pub(super) owners: Owners,
    pub(super) settled: Boundary,
}
/// The end of the last row that settled with nothing live after it: the bytes
/// and rows up to there and the last of them. All zero where no row did.
#[derive(Default)]
pub(super) struct Boundary {
    pub(super) length: usize,
    pub(super) records: u64,
    pub(super) last: Option<Entry>,
}
/// `rows`, with the owners its rows leave live.
pub fn rows_with_owners(
    bytes: &[u8],
    visit: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<(u64, Option<Entry>, Owners)> {
    rows_from(bytes, None, visit).map(|rows| (rows.records, rows.last, rows.owners))
}
pub(super) fn rows_from(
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
                    || !entry.stage().is_some_and(|p| b.valid_progress(p))
                    || b.hash()? != entry.intent
            } else if let Some(f) = &entry.fan {
                entry.requested.is_some()
                    || entry.destination != 0
                    || !entry.stage().is_some_and(|p| f.valid_progress(p))
                    || f.hash()? != entry.intent
            } else {
                !entry
                    .stage()
                    .is_some_and(|p| valid_progress(entry.destination, p))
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
                    || !match &entry.reconciled {
                        Some(reading) => reading.of == p.progress,
                        None => entry.fan.as_ref().map_or_else(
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
                            |f| {
                                p.stage()
                                    .is_some_and(|prior| f.follows(prior, entry.progress))
                            },
                        ),
                    }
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
        let stage = e.stage();
        if stage == Some(Progress::Confirmed as u8) {
            *owner = (e.destination == HYPERBOOST).then(|| e.clone());
        } else if stage == Some(Progress::KnownNotSubmitted as u8) && e.destination == HYPERBOOST {
            *owner = None;
        }
    }
    // Without the feature no reader admits a row that could own it.
    #[cfg(not(feature = "hyperboost"))]
    let _ = (owner, e);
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
/// `bytes` with the read-only settlement of the HyperBoost its rows leave
/// owned, after a reading found firmware out of it: the entering row again
/// under `request` and `owner`, Prepared and KnownNotSubmitted, which
/// `hyperboost_owned` reads as the end of ownership. Both rows come at once,
/// so no point between them leaves an unsettled one. Refused where nothing is
/// owned and wherever `rows` admits no new performance row: after an unsettled
/// one, and beside an owned fan change. A journal longer than `limit` is a
/// `capacity_refusal`.
#[cfg(feature = "hyperboost")]
pub fn settle_hyperboost(
    bytes: &[u8],
    request: &str,
    owner: &str,
    limit: usize,
) -> io::Result<Vec<u8>> {
    use crate::thermal_mutation::Progress;
    let mut row = hyperboost_owner(bytes)?.ok_or_else(deny)?;
    row.request = request.into();
    row.owner = owner.into();
    // The reading of a look that proved the entry is not these rows'.
    row.reconciled = None;
    let mut settled = bytes.to_vec();
    for progress in [Progress::Prepared, Progress::KnownNotSubmitted] {
        row.progress = progress as u8;
        settled.extend(serde_json::to_vec(&row)?);
        settled.push(b'\n');
    }
    if settled.len() > limit {
        return Err(capacity_refusal());
    }
    rows(&settled, |_, _| Ok(()))?;
    Ok(settled)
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
