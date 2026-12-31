//! Compatible saved intent and durable per-submission fence. Constructors take
//! explicit storage first; the injected path never resolves a product root.
use crate::configuration;
use openblade_domain::{
    automation::{BATTERY, UNCLASSIFIED_EXTERNAL, temporary_after, temporary_expired},
    profile_set::{
        ApplicationProfile, CustomPerformance, FanControl, FanMode, PowerProfile, PowerSource,
        ProfileSet,
        application::{self, ApplicationContext, Confirmed, Power, Resolution},
    },
    thermal_mutation::{CUSTOM, Destination, Preset, Progress, progress_follows, settled},
};
// The selection a report makes and the terms a profile save compares
// (`SaveIntent`) belong to automatic reconciliation.
#[cfg(feature = "service-profile-triggers-v1")]
use openblade_domain::{
    application_context::{self, Rule},
    automation::Provenance,
    profile_set::{
        BatteryPolicy, GpuClockTuning, LaptopBehavior, LightingSettings, PerformancePreset,
    },
};
use serde_json::{Value, json};

use super::mailbox_read::CleanupScope;
#[cfg(feature = "service-power-observation-v1")]
use crate::service_status::observation::PowerClass;
use std::{
    io,
    sync::{Arc, Mutex},
};
use tokio::time::{Duration, Instant};

#[path = "battery_storage.rs"]
mod battery;
pub(super) use battery::TemporaryRelease;
#[cfg(feature = "service-temporary-charge-v1")]
pub(super) use battery::TemporaryTaken;
#[path = "configuration_reader.rs"]
mod reader;
pub(super) use reader::{
    QUARANTINE_BLOCKED, is_refused as is_configuration_refused, refused as configuration_refused,
};
#[cfg(feature = "service-profiles-v1")]
#[path = "profile_storage.rs"]
mod profiles;
#[cfg(any(
    feature = "service-fan-stop-v1",
    all(feature = "service-lighting-v1", feature = "service-profiles-v1"),
    feature = "service-firmware-override-v1"
))]
pub(super) use profiles::PreferencesSave;
#[cfg(feature = "service-profiles-v1")]
pub(super) use profiles::ProfileSave;
#[cfg(feature = "service-profile-triggers-v1")]
pub(super) use profiles::{PolicyChange, PolicySave, SavedPolicy};
#[cfg(feature = "service-thermal-convergence-v1")]
#[path = "thermal_convergence_ledger.rs"]
mod convergence;
#[cfg(feature = "service-lighting-v1")]
#[path = "lighting_storage.rs"]
mod lighting;

pub(super) const RELEASE_PAUSED: &str = "Temporary charge journal release is deferred.";
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ReleasePause {
    Busy,
    ReadUnavailable,
    Reconciliation(&'static str),
}
impl ReleasePause {
    pub(super) fn message(self) -> String {
        let reason = match self {
            Self::Busy => {
                "New mutations are paused until active work settles; no hardware command will be replayed."
            }
            Self::ReadUnavailable => {
                "New mutations are paused while a read-only check is retried; no hardware command will be replayed."
            }
            Self::Reconciliation(reason) => reason,
        };
        format!("{RELEASE_PAUSED} {reason}")
    }
    pub(super) fn compose(self, message: &str) -> String {
        // An unresolved settlement is the authoritative public reason. Keep
        // it equal to the owned pending outcome so existing typed rendering
        // emits it once; generic release wording must not demote that cause.
        match self {
            Self::Reconciliation(reason) => reason.into(),
            _ => format!("{message} {}", self.message()).trim().to_owned(),
        }
    }
}
#[derive(Debug)]
pub(super) struct ReleaseDeferred {
    pub(super) cause: ReleasePause,
    source: Option<io::Error>,
}
impl ReleaseDeferred {
    pub(super) fn busy() -> Self {
        Self {
            cause: ReleasePause::Busy,
            source: None,
        }
    }
    pub(super) fn reconciliation(reason: &'static str) -> Self {
        Self {
            cause: ReleasePause::Reconciliation(reason),
            source: None,
        }
    }
    pub(super) fn unreadable(error: io::Error) -> Self {
        Self {
            cause: ReleasePause::ReadUnavailable,
            source: Some(error),
        }
    }
    pub(super) fn into_error(self) -> io::Error {
        io::Error::new(io::ErrorKind::WouldBlock, self)
    }
}
impl std::fmt::Display for ReleaseDeferred {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.cause.message())
    }
}
impl std::error::Error for ReleaseDeferred {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_ref().map(|e| e as _)
    }
}
pub(super) fn is_release_deferred(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<ReleaseDeferred>())
}
// Created only at the raw open/read operations in the release-only adapter.
// Trust, custody, parsing, metadata and aggregate I/O errors are never tagged.
#[derive(Debug)]
struct ReleaseReadUnavailable(io::Error);
impl std::fmt::Display for ReleaseReadUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for ReleaseReadUnavailable {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}
/// An open of a release record that another handle holds: a sharing
/// violation, or an oplock break the holder has not acknowledged, which the
/// shared relative open reports instead of waiting for (#1028).
pub(super) fn release_open_error(error: io::Error) -> io::Error {
    use windows_sys::Win32::Foundation::{ERROR_OPLOCK_BREAK_IN_PROGRESS, ERROR_SHARING_VIOLATION};
    if matches!(error.raw_os_error(), Some(code)
        if code == ERROR_SHARING_VIOLATION as i32 || code == ERROR_OPLOCK_BREAK_IN_PROGRESS as i32)
    {
        io::Error::new(io::ErrorKind::WouldBlock, ReleaseReadUnavailable(error))
    } else {
        error
    }
}
pub(super) fn release_bytes_error(error: io::Error) -> io::Error {
    if error.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION as i32) {
        io::Error::new(io::ErrorKind::WouldBlock, ReleaseReadUnavailable(error))
    } else {
        error
    }
}
pub(super) fn is_release_read_unavailable(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|e| e.is::<ReleaseReadUnavailable>())
}
const OVERRIDES: &str = "manual-overrides.json";
const JOURNAL: &str = "thermal-mutation.journal";
pub(super) trait Files: Send + Sync {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>>;
    fn read_release(&self, _name: &str) -> io::Result<Option<Vec<u8>>> {
        Err(denied())
    }
    fn reserve(&self, expected: Option<&[u8]>, needed: usize) -> io::Result<Option<Vec<u8>>> {
        if needed > crate::thermal_history::SEGMENT
            || expected
                .unwrap_or_default()
                .len()
                .checked_add(needed)
                .is_none_or(|n| n > crate::thermal_history::SEGMENT)
        {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "Thermal progress capacity unavailable before Prepared.",
            ));
        }
        Ok(expected.map(<[u8]>::to_vec))
    }
    /// `reserve` once more after it failed, which ends by `until`. A store
    /// that cannot read its journal afresh refuses it.
    fn reserve_again(
        &self,
        _expected: Option<&[u8]>,
        _needed: usize,
        _until: std::time::Instant,
    ) -> io::Result<Option<Vec<u8>>> {
        Err(denied())
    }
    fn replace(&self, name: &str, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()>;
    /// A cleanup row under `scope`, which only a custodial store checks.
    fn replace_cleanup(
        &self,
        name: &str,
        _scope: CleanupScope,
        expected: Option<&[u8]>,
        bytes: &[u8],
    ) -> io::Result<()> {
        self.replace(name, expected, bytes)
    }
    fn replace_retired(&self, name: &str, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        self.replace(name, expected, bytes)
    }
    /// Appends the settlement of owned HyperBoost to the journal while it
    /// still holds exactly `expected`
    /// (`ReadCustody::journal_settle_hyperboost`), and returns what it holds
    /// then.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    fn settle_hyperboost(
        &self,
        _expected: &[u8],
        _request: &str,
        _limit: usize,
    ) -> io::Result<Vec<u8>> {
        Err(denied())
    }
    /// Deletes `name` only while it still holds exactly `expected`. A store
    /// that cannot prove the removal refuses it.
    #[cfg(feature = "service-profiles-v1")]
    fn remove(&self, _name: &str, _expected: &[u8]) -> io::Result<()> {
        Err(denied())
    }
    /// Removes the staging file a `replace` of `name` leaves where it fails.
    /// None is success. Only the owner of `name` may call this, and only for
    /// a file whose stage is never evidence: the override document's and the
    /// journal's are preserved for the handback. A store that cannot prove
    /// the removal refuses it.
    #[cfg(feature = "service-profiles-v1")]
    fn discard_stage(&self, _name: &str) -> io::Result<()> {
        Err(denied())
    }
}
/// The journal space a HyperBoost entry finds or rolls for, its own rows
/// included. All but `EXIT_RESERVE` of it is for the battery changes of the
/// session, some 2.8 KB each.
const HYPERBOOST_ROOM: usize = crate::thermal_history::SEGMENT / 4;
/// The journal space that only an exit may use while the active journal owns
/// a HyperBoost entry (`thermal_history::hyperboost_owned`). Ownership is read
/// from that journal alone, so a row that rolled it would hide the entry, and
/// Stop, a suspend and a display-off would leave HyperBoost on; and their
/// exit never rolls it, so without room it is refused.
///
/// 64 KiB holds the largest exit, some 7 KB for the ten rows of a Custom
/// request with GPU clock tuning, nine times over. An exit refused before its
/// first setter leaves two rows, 0.6 KB for a preset, so about a hundred of
/// those still leave room for the next one.
const EXIT_RESERVE: usize = 64 * 1024;
/// An entry's own rows, the last at the width of a Reconciled one, and the two
/// that may end the ownership that one names (`Storage::reconcile_unowned`):
/// each entry reserves `HYPERBOOST_ROOM`, or its rows and `EXIT_RESERVE`.
const _: () = {
    const ROW: usize = crate::thermal_history::ROW;
    assert!((6 + 2) * ROW <= HYPERBOOST_ROOM && 2 * ROW <= EXIT_RESERVE);
};
/// Why `keep_exit_reserve` refuses a change. The journal can still name an
/// entry whose HyperBoost something else already turned off, so the text does
/// not say that it is on, and its steps end the entry either way: a performance
/// mode that firmware does not show yet writes the row that ends it, and only
/// under Automatic fans.
#[cfg(feature = "service-hyperboost-v1")]
const EXIT_RESERVED: &str = "Nothing was sent to the laptop, because the space left in OpenBlade's change record is kept for ending HyperBoost. Set the fans to Automatic, choose a different performance mode, then try again.";
/// Why an entry beside a live temporary charge is refused: the charge's
/// reserved cancel must stay in the journal that holds its enable, so nothing
/// can roll it to make room. The unplug's cancel always has its space; turning
/// the charge off by hand needs more and may be refused here too.
const ENTRY_BESIDE_CHARGE: &str = "HyperBoost was not turned on, because OpenBlade's change record has too little space left while temporary full charge is on. Unplug the charger to end the full charge, plug it in again, then try again.";
/// The journal space that only a return to Automatic and Stop's handback may
/// use while the active journal owns manual fans. Held fans keep the journal
/// from rolling, so without room the fans could not return by request or at an
/// unplug.
///
/// A return writes at most ten rows and Stop's handback six. The largest row,
/// with two curves of ten points, takes 2 KB, so 64 KiB holds both twice over.
/// A curve's return and Stop's rows take some 12 KB. A return refused before
/// its first setter leaves two rows, so about thirty of those still leave room
/// for the next one.
const RETURN_RESERVE: usize = 64 * 1024;
/// What a request's own record adds to a held row of the same request: a
/// curve's targets, Custom's levels and IDs of three digits.
const ROW_MARGIN: usize = 256;
/// The rows of Stop's handback: 31, 40 to 43 and 50.
const HANDBACK_ROWS: usize = 6;
/// Why `keep_reserves` refuses a change over held fans.
const RETURN_RESERVED: &str = "Nothing was sent to the laptop, because the space left in OpenBlade's change record is kept for returning the fans to Automatic. Set the fans to Automatic, then try again.";
/// Why manual fans beside a live temporary charge are refused: the charge's
/// reserved cancel must stay in the journal that holds its enable
/// (`ENTRY_BESIDE_CHARGE`).
const FANS_BESIDE_CHARGE: &str = "Nothing was sent to the laptop, because OpenBlade's change record has too little space left while temporary full charge is on. Unplug the charger to end the full charge, plug it in again, then try again.";
/// Why a return of held fans is refused. Only returns refused for another
/// reason, over and over, use up `RETURN_RESERVE`; Stop's rows stay.
const NO_RETURN_ROOM: &str = "The fans keep their speed, because OpenBlade's change record has no space left for returning them to Automatic. Restart the laptop to return them.";
fn enters_hyperboost(destination: Destination) -> bool {
    #[cfg(feature = "service-hyperboost-v1")]
    return destination == Destination::HyperBoost;
    #[cfg(not(feature = "service-hyperboost-v1"))]
    {
        let _ = destination;
        false
    }
}
/// Refuses `needed` more bytes of rows that end no HyperBoost ownership where
/// they would roll an owned entry away or use its `EXIT_RESERVE`. The journal
/// is read only once the space is short, and it alone decides, so a restarted
/// Service keeps the reserve too.
fn keep_exit_reserve(journal: Option<&[u8]>, needed: usize) -> io::Result<()> {
    #[cfg(feature = "service-hyperboost-v1")]
    {
        let journal = journal.unwrap_or_default();
        let kept = journal
            .len()
            .checked_add(needed)
            .and_then(|used| used.checked_add(EXIT_RESERVE))
            .is_some_and(|used| used <= crate::thermal_history::SEGMENT);
        if !kept && crate::thermal_history::hyperboost_owned(journal)? {
            return Err(crate::thermal_history::capacity_refusal_because(
                EXIT_RESERVED,
            ));
        }
    }
    #[cfg(not(feature = "service-hyperboost-v1"))]
    let _ = (journal, needed);
    Ok(())
}
/// Refuses `needed` more bytes, `RETURN_RESERVE` included while the fans are
/// `held`, where they would use a reserve (`keep_exit_reserve`). Held fans
/// keep the journal from rolling, so what does not fit is refused.
fn keep_reserves(journal: Option<&[u8]>, needed: usize, held: bool) -> io::Result<()> {
    keep_exit_reserve(journal, needed)?;
    if held && !fits(journal, needed) {
        return Err(crate::thermal_history::capacity_refusal_because(
            RETURN_RESERVED,
        ));
    }
    Ok(())
}
/// Whether `needed` more bytes fit in the active journal without a roll.
fn fits(journal: Option<&[u8]>, needed: usize) -> bool {
    journal
        .unwrap_or_default()
        .len()
        .checked_add(needed)
        .is_some_and(|used| used <= crate::thermal_history::SEGMENT)
}
/// The row that took the manual fans the journal still owns.
fn held_fans(journal: Option<&[u8]>) -> io::Result<Option<Entry>> {
    let journal = journal.unwrap_or_default();
    let (_, _, owners) = crate::thermal_history::rows_with_owners(journal, |_, _| Ok(()))?;
    Ok(owners.fan)
}
/// The largest row `entry`'s fan request may still write.
fn fan_row(entry: &Entry) -> io::Result<usize> {
    Ok(serde_json::to_vec(&entry.widest_row())?.len() + 1)
}
/// Whether the journal holds a fan change this Service owns without its
/// handback; a journal the history cannot read counts as outstanding.
fn fan_owner_outstanding(journal: Option<&[u8]>) -> bool {
    !crate::thermal_history::handback_complete(journal.unwrap_or_default()).unwrap_or(false)
}
fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "thermal configuration or submission journal is quarantined",
    )
}
/// The override document bytes of `document`, with the saved lighting in
/// managed's member order where lighting is composed (`lighting_storage`).
fn document_bytes(document: &Value, s: &State) -> io::Result<Vec<u8>> {
    #[cfg(feature = "service-lighting-v1")]
    return lighting::document_bytes(document, s.lighting.as_ref());
    #[cfg(not(feature = "service-lighting-v1"))]
    {
        let _ = s;
        Ok(serde_json::to_vec(document)?)
    }
}
fn decode(bytes: &[u8]) -> io::Result<Value> {
    configuration::validate_json_members(bytes).map_err(io::Error::other)?;
    serde_json::from_slice(bytes).map_err(io::Error::other)
}
// Managed PersistentOverrideStore.CurrentSchemaVersion. Schema 9 added keyboard
// effect control, schema 10 lighting zone controls and schema 11 Custom GPU
// Boost; schema 8 is the oldest document whose fan details this bounded reader
// accepts without migration.
const OVERRIDE_SCHEMA: i64 = 11;
const OVERRIDE_ZONE_CONTROL_SCHEMA: i64 = 10;
const OVERRIDE_KEYBOARD_EFFECT_SCHEMA: i64 = 9;
const OVERRIDE_FAN_DETAIL_SCHEMA: i64 = 8;
fn overrides(bytes: Option<&[u8]>) -> io::Result<Value> {
    let mut document = match bytes {
        Some(bytes) => decode(bytes)?,
        None => {
            json!({"schemaVersion":OVERRIDE_SCHEMA,"overrides":{"performance":null,"fans":null,"lighting":null,"customPerformance":null,"fanControl":null,"gpuClockTuning":null}})
        }
    };
    let root = document.as_object_mut().ok_or_else(denied)?;
    if root.len() != 2
        || !matches!(
            root.get("schemaVersion").and_then(Value::as_i64),
            Some(1..=OVERRIDE_SCHEMA)
        )
    {
        return Err(denied());
    }
    let schema = root
        .get("schemaVersion")
        .and_then(Value::as_i64)
        .ok_or_else(denied)?;
    // Managed rejects these before typed migration, so the document is invalid
    // rather than preserved for later migration. The profile store's reader
    // asks the same questions of its own older schemas.
    if let Some(bytes) = bytes {
        use openblade_domain::profile_set::{document as saved, json};
        let whole = json::parse(bytes).map_err(|_| denied())?;
        if schema < OVERRIDE_SCHEMA && saved::contains_gpu_boost(&whole)
            || schema < OVERRIDE_ZONE_CONTROL_SCHEMA && saved::contains_zone_control(&whole)
            || schema < OVERRIDE_KEYBOARD_EFFECT_SCHEMA
                && saved::contains_keyboard_effect_control(&whole)
        {
            return Err(denied());
        }
    }
    if schema < OVERRIDE_FAN_DETAIL_SCHEMA {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Legacy overrides require managed migration; original bytes are preserved.",
        ));
    }
    let value = root
        .get_mut("overrides")
        .and_then(Value::as_object_mut)
        .ok_or_else(denied)?;
    if value.keys().any(|key| {
        ![
            "performance",
            "fans",
            "lighting",
            "customPerformance",
            "fanControl",
            "gpuClockTuning",
        ]
        .contains(&key.as_str())
    }) {
        return Err(denied());
    }
    for key in ["performance", "fans", "lighting"] {
        if !value.contains_key(key) {
            return Err(denied());
        }
    }
    if !value["performance"].is_null() && !matches!(value["performance"].as_i64(), Some(0..=9)) {
        return Err(denied());
    }
    if !value["fans"].is_null() && !matches!(value["fans"].as_i64(), Some(0..=3)) {
        return Err(denied());
    }
    for key in [
        "lighting",
        "customPerformance",
        "fanControl",
        "gpuClockTuning",
    ] {
        if value
            .get(key)
            .is_some_and(|v| !v.is_null() && !v.is_object())
        {
            return Err(denied());
        }
    }
    if value["performance"].as_i64() != Some(5)
        && value.get("customPerformance").is_some_and(|v| !v.is_null())
    {
        return Err(denied());
    }
    // Preserve all unrelated fields. Legacy fan detail normalization is the
    // managed FromLegacy rule; never replace a supplied manual curve/target.
    if let Some(mode) = value["fans"].as_i64() {
        if value.get("fanControl").is_none_or(Value::is_null) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Legacy fan details require managed normalization; original bytes are preserved.",
            ));
        } else if value["fanControl"]["mode"].as_i64() != Some(mode) {
            return Err(denied());
        }
    } else if value.get("fanControl").is_some_and(|v| !v.is_null()) {
        return Err(denied());
    }
    if let Some(v) = value.get("gpuClockTuning").filter(|v| !v.is_null()) {
        validate_gpu(v)?;
    }
    if let Some(v) = value.get("customPerformance").filter(|v| !v.is_null()) {
        members(v, &["cpu", "gpu", "maximumFans", "gpuClockOffsets"])?;
        if !matches!(v["cpu"].as_i64(), Some(0..=3))
            || !matches!(v["gpu"].as_i64(), Some(0..=3))
            || v.get("maximumFans").is_some_and(|v| !v.is_boolean())
        {
            return Err(denied());
        }
        if !v["gpuClockOffsets"].is_null() {
            offsets(&v["gpuClockOffsets"])?;
            if value.get("gpuClockTuning").is_some_and(|v| !v.is_null()) {
                return Err(denied());
            }
        }
    } else if value["performance"].as_i64() == Some(5) {
        return Err(denied());
    }
    if let Some(v) = value.get("fanControl").filter(|v| !v.is_null()) {
        fan_control(v)?;
    }
    // Schema 9 independent-intent preservation rewrites only non-null lighting.
    // With lighting composed, `lighting::saved` admits a current one.
    #[cfg(not(feature = "service-lighting-v1"))]
    if !value["lighting"].is_null() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Saved lighting override validation is outside this bounded composition; bytes are preserved.",
        ));
    }
    Ok(document)
}
fn members(v: &Value, allowed: &[&str]) -> io::Result<()> {
    if v.as_object()
        .is_none_or(|o| o.keys().any(|k| !allowed.contains(&k.as_str())))
    {
        Err(denied())
    } else {
        Ok(())
    }
}
fn offsets(v: &Value) -> io::Result<()> {
    members(v, &["coreMegahertz", "memoryMegahertz"])?;
    if ["coreMegahertz", "memoryMegahertz"]
        .iter()
        .any(|k| !matches!(v[k].as_i64(), Some(-10000..=10000)))
    {
        return Err(denied());
    }
    Ok(())
}
fn validate_gpu(v: &Value) -> io::Result<()> {
    crate::service_status::validate_gpu_tuning(v)
}
fn fan_control(v: &Value) -> io::Result<()> {
    members(v, &["mode", "fixedSpeedRpm", "manualCurve"])?;
    // Managed FanControlSettings.ValidateSpeed admits MaximumSupportedSpeedRpm
    // in stored intent for every model. Exact-model write admission remains
    // fan_history::validate_settings and the fan recipe, both at 5400.
    let speed = |v: &Value| matches!(v.as_i64(),Some(n) if (2000..=5500).contains(&n)&&n%100==0);
    if !matches!(v["mode"].as_i64(), Some(0..=3)) || !speed(&v["fixedSpeedRpm"]) {
        return Err(denied());
    }
    let curve = &v["manualCurve"];
    members(curve, &["cpu", "gpu", "useHigherTemperatureForBoth"])?;
    if !curve["useHigherTemperatureForBoth"].is_boolean() {
        return Err(denied());
    }
    for key in ["cpu", "gpu"] {
        let points = curve[key].as_array().ok_or_else(denied)?;
        if !(2..=10).contains(&points.len()) {
            return Err(denied());
        }
        let mut previous = None;
        for p in points {
            members(p, &["temperatureCelsius", "speedRpm"])?;
            let t = p["temperatureCelsius"].as_i64().ok_or_else(denied)?;
            if !(20..=100).contains(&t) || !speed(&p["speedRpm"]) {
                return Err(denied());
            }
            let rpm = p["speedRpm"].as_i64().unwrap();
            if previous.is_some_and(|(pt, ps)| t <= pt || rpm < ps) {
                return Err(denied());
            }
            previous = Some((t, rpm));
        }
    }
    Ok(())
}

pub(super) use crate::service_status::PerformanceOverride as Override;
/// The destination saved Custom settings name on exact RZ09-0581, if the
/// model admits them (`Destination::custom`). Settings without both levels
/// name none; `Selected::profile` supplies a profile's missing levels first.
pub(super) fn custom_destination(settings: &Value) -> Option<Destination> {
    Destination::custom(
        settings["cpu"].as_u64()?,
        settings["gpu"].as_u64()?,
        settings
            .get("maximumFans")
            .map_or(Some(false), Value::as_bool)?,
    )
}
/// Offsets in the saved override's JSON form.
fn offsets_value(offsets: openblade_domain::profile_set::model::GpuClockOffsets) -> Value {
    json!({
        "coreMegahertz": offsets.core_megahertz,
        "memoryMegahertz": offsets.memory_megahertz,
    })
}
/// A selected wire value, the destination it names on exact RZ09-0581 and
/// its provenance. `legacy_offsets` is legacy offsets saved inside the
/// selected Custom settings, a GPU clock effect (managed
/// `NormalizeLegacyGpuClockTuning`), in the saved offsets' JSON form.
struct Selected {
    value: i32,
    destination: Option<Destination>,
    legacy_offsets: Option<Value>,
    source: i32,
}
impl Selected {
    /// An override layer's value with the Custom settings saved beside it.
    /// A Custom override without them names no destination.
    fn saved(value: i32, custom: Option<&Value>, source: i32) -> Self {
        let custom = custom.filter(|c| !c.is_null()).filter(|_| value == CUSTOM);
        Self {
            value,
            destination: if value == CUSTOM {
                custom.and_then(custom_destination)
            } else {
                Preset::from_wire(value).map(Destination::Preset)
            },
            legacy_offsets: custom
                .and_then(|c| c.get("gpuClockOffsets"))
                .filter(|o| !o.is_null())
                .cloned(),
            source,
        }
    }
    /// The resolved profile's preset. Managed resolves a selected Custom's
    /// levels as the override's, then the profile's, then the confirmed
    /// state's, then `CustomPerformanceSettings.Default`
    /// (`ProfileAutomationState`), and its profile saves store those defaults
    /// in place of missing levels, so a profile without them selects
    /// Medium/High here too. The confirmed state is not consulted: a stored
    /// override Custom always carries its levels, and managed's normalized
    /// profiles never reach it.
    fn profile(profile: &PowerProfile, source: i32) -> Self {
        let value = profile.performance.0;
        let custom = (value == CUSTOM).then(|| {
            profile
                .custom_performance
                .unwrap_or(CustomPerformance::DEFAULT)
        });
        let level = |level: i32| u64::try_from(level).unwrap_or(u64::MAX);
        Self {
            value,
            destination: match custom {
                Some(c) => Destination::custom(level(c.cpu.0), level(c.gpu.0), c.maximum_fans),
                None => Preset::from_wire(value).map(Destination::Preset),
            },
            legacy_offsets: custom.and_then(|c| c.gpu_clock_offsets).map(offsets_value),
            source,
        }
    }
}
/// The classified source a native power class selects a power profile for.
/// Unclassified external power and an unknown class select none.
pub(super) fn power_source(power: i32) -> Option<PowerSource> {
    match power {
        0 => Some(PowerSource::PluggedIn),
        1 => Some(PowerSource::Battery),
        2 => Some(PowerSource::UsbC),
        _ => None,
    }
}
/// `profile` when it resolves a power profile for class `power`. Native
/// applies no profile on unclassified external or unknown power, where
/// managed `Resolve` would take `CreateObservedFallbackProfile`: there every
/// saved destination comes from an explicit override. A resolution for
/// another class selects nothing rather than that class's profile.
fn profile_layer<'r, 'a>(
    profile: Option<&'r Resolution<'a>>,
    power: i32,
) -> Option<&'r Resolution<'a>> {
    profile.filter(|r| power_source(power).is_some_and(|source| r.desired_source() == Some(source)))
}
/// The saved application rules, as managed `ProfileAutomationState` reads them.
#[cfg(feature = "service-profile-triggers-v1")]
fn rules(set: &ProfileSet) -> impl Iterator<Item = Rule<'_>> {
    set.application_profiles
        .iter()
        .map(ApplicationProfile::rule)
}
/// A resolved fan control as stored intent is written, so it compares with
/// the override layers' and the fan journal's settings.
fn fan_settings(settings: &FanControl) -> Value {
    let points = |points: &[openblade_domain::profile_set::FanCurvePoint]| {
        points
            .iter()
            .map(|p| json!({"temperatureCelsius":p.temperature_celsius,"speedRpm":p.speed_rpm}))
            .collect::<Vec<_>>()
    };
    let curve = &settings.manual_curve;
    json!({"mode":settings.mode.0,"fixedSpeedRpm":settings.fixed_speed_rpm,"manualCurve":{"cpu":points(&curve.cpu),"gpu":points(&curve.gpu),"useHigherTemperatureForBoth":curve.use_higher_temperature_for_both}})
}
/// The foreground application one interactive session reported: the path
/// in `NormalizeExecutablePath` form and a context for the active pair
/// managed `SetApplicationContext` keeps for it. Without automatic
/// reconciliation the context stays empty: each read selects the reported
/// path again in the profiles it read (`Storage::profile_layer`).
#[cfg(not(feature = "service-profile-triggers-v1"))]
#[derive(Clone, Debug, Default)]
pub(super) struct Foreground {
    reported: Option<String>,
    context: ApplicationContext,
}
#[cfg(not(feature = "service-profile-triggers-v1"))]
impl Foreground {
    pub(super) fn reported(path: Option<String>) -> Self {
        Self {
            reported: path,
            context: ApplicationContext::default(),
        }
    }
}
/// The active application pair one interactive session's report selected,
/// as managed `SetApplicationContext` keeps it: the rule id and the reported
/// path in `NormalizeExecutablePath` form. The report selects once
/// (`Storage::select_application`); a profile save retires the pair through
/// `ApplicationContext::update` (`Storage::retain_application`) and never
/// selects, so a rule that gains the path takes effect at the next report.
#[cfg(feature = "service-profile-triggers-v1")]
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Foreground {
    context: ApplicationContext,
}
#[cfg(feature = "service-profile-triggers-v1")]
impl Foreground {
    pub(super) fn active_id(&self) -> Option<&str> {
        self.context.active().map(|active| active.id)
    }
}
/// What a profile save compares before and after it stores, managed
/// `activeApplicationIntentChanged` (`Storage::save_intent`): the active id,
/// the desired state and the effective laptop behaviour at one class.
#[cfg(feature = "service-profile-triggers-v1")]
#[derive(Debug, PartialEq)]
pub(super) struct SaveIntent {
    application_profile_id: Option<String>,
    desired: Option<SaveDesired>,
    laptop_behavior: Option<LaptopBehavior>,
    /// The charge limit and battery protection the battery step applies, the
    /// temporary ones included.
    battery: (u8, bool),
    /// The lighting the lighting step applies, an override's included.
    #[cfg(feature = "service-lighting-restore-v1")]
    lighting: Option<LightingSettings>,
}
#[cfg(feature = "service-profile-triggers-v1")]
impl SaveIntent {
    /// `intent_changed` over two reads of the same class.
    pub(super) fn changed(&self, next: &Self) -> bool {
        fn view(
            i: &SaveIntent,
        ) -> application_context::Intent<'_, &Option<SaveDesired>, &Option<LaptopBehavior>>
        {
            application_context::Intent {
                application_profile_id: i.application_profile_id.as_deref(),
                desired: &i.desired,
                laptop_behavior: &i.laptop_behavior,
            }
        }
        application_context::intent_changed(&view(self), &view(next))
    }
    /// Whether the change reaches what a reconciliation applies: the active
    /// id, or the performance, fan or battery members, and the lighting where
    /// the lighting step is composed. A save that changes nothing else, such as
    /// laptop behaviour, has nothing to apply and replies Stored.
    pub(super) fn applied_changed(&self, next: &Self) -> bool {
        self.changed(next) && self.applied() != next.applied()
    }
    fn applied(&self) -> impl PartialEq + '_ {
        #[cfg(feature = "service-lighting-restore-v1")]
        let lighting = &self.lighting;
        #[cfg(not(feature = "service-lighting-restore-v1"))]
        let lighting = ();
        (
            self.application_profile_id.as_deref(),
            self.desired.as_ref().map(|d| {
                (
                    &d.performance,
                    &d.custom_performance,
                    &d.gpu_clock_tuning,
                    &d.fans,
                    &d.destination,
                    &d.fan,
                )
            }),
            self.battery,
            lighting,
        )
    }
}
/// Managed `ResolveAutomationDesired` as native composes it: the profile
/// layer's `desired_intent` with every member an explicit override decides
/// masked, and the composed destination and fan intent those overrides
/// select (`Storage::desired`, `Storage::desired_fan`).
#[cfg(feature = "service-profile-triggers-v1")]
#[derive(Debug, PartialEq)]
struct SaveDesired {
    performance: Option<application::Setting<PerformancePreset>>,
    custom_performance: Option<CustomPerformance>,
    gpu_clock_tuning: Option<GpuClockTuning>,
    fans: Option<(application::Setting<FanMode>, FanControl)>,
    lighting: (Option<LightingSettings>, Provenance),
    battery_policy: Option<BatteryPolicy>,
    battery_protection_enabled: bool,
    destination: Option<(Destination, i32)>,
    fan: Option<Value>,
}
/// The saved profiles, typed, with a session's foreground application
/// selected in them: one aggregate read, from which each class resolves
/// (`Self::at`) through the domain composition.
#[derive(Default)]
pub(super) struct ProfileLayer {
    set: Option<ProfileSet>,
    context: ApplicationContext,
}
impl ProfileLayer {
    /// The active saved application rule (`Snapshot::with_active_application`).
    pub(super) fn active_application(&self) -> Option<&str> {
        self.context.active().map(|active| active.id)
    }
    /// Managed `Resolve`'s profile layer at class `power`, or `None` when no
    /// aggregate is stored. Confirmed firmware state is left unknown: it
    /// shapes only the observed fallback profile, which native never applies
    /// (`profile_layer`), and Custom settings a destination does not carry,
    /// which `Selected::profile` defaults as managed's saves do.
    pub(super) fn at(&self, power: i32) -> io::Result<Option<Resolution<'_>>> {
        let Some(set) = &self.set else {
            return Ok(None);
        };
        application::resolve(
            &self.context,
            set,
            Power::retained(power_source(power)),
            Confirmed::default(),
        )
        .map(Some)
        .map_err(|invalid| io::Error::new(io::ErrorKind::InvalidData, invalid.0))
    }
    /// The cooling pad entries for class `power`, as they are stored: the
    /// active application's, which replaces the other whole, and the class's.
    #[cfg(feature = "service-cooling-pad-v1")]
    pub(super) fn cooling_pad_entries(
        &self,
        power: i32,
    ) -> io::Result<[Option<&openblade_domain::profile_set::CoolingPad>; 2]> {
        let (Some(set), Some(source)) = (&self.set, power_source(power)) else {
            return Ok([None, None]);
        };
        let application = application::application_override(&self.context, set, source);
        Ok([
            application.and_then(|entry| entry.cooling_pad.as_ref()),
            set.for_source(source).cooling_pad.as_ref(),
        ])
    }
}
use crate::thermal_history::Entry;
/// The most that the second try of a reservation may take
/// (`Storage::reserve_rows`), which holds the journal meanwhile: a Stop that
/// arrives then has 2 s for its whole drain. A settlement waits as long for a
/// journal somebody has open (`Store::journal_settle_hyperboost`).
pub(super) const RESERVE_AGAIN: Duration = Duration::from_millis(500);
/// What the store's last journaled rows took, of any family, each from its
/// request to its confirmed publication.
#[derive(Default)]
struct AppendTimes([Option<Duration>; 4]);
impl AppendTimes {
    fn record(&mut self, took: Duration) {
        self.0.rotate_right(1);
        self.0[0] = Some(took);
    }
    /// The shortest of them. One stalled row, however recent, says nothing
    /// about the next ones. Every request that sends a setter journals at least
    /// four rows, so a journal that is slow throughout has only slow ones here.
    fn pace(&self) -> Option<Duration> {
        self.0.iter().flatten().min().copied()
    }
}
/// The temporary override in `slot` while class `power` keeps it. A read never
/// retires one: the class a projection, a comparison or a step's later read
/// names is no evidence that power changed. Only a power reading
/// (`Storage::observe_power`) or a Windows power kind
/// (`Storage::observe_windows_power`) ends it.
fn live<T>(slot: &Option<(T, i32)>, power: i32) -> Option<&T> {
    slot.as_ref()
        .filter(|(_, saved)| !temporary_expired(*saved, power))
        .map(|(value, _)| value)
}
struct State {
    /// What the store or the journal holds is in doubt, so nothing is written
    /// until a restart reads them again. A refused configuration is not such a
    /// doubt (`refused`).
    quarantined: bool,
    /// The saved configuration was one managed quarantines when the store
    /// opened. As managed's quarantine, it lasts as long as the store: a
    /// restart, or another user's store in between, reads it again. It admits
    /// no request (`closed`), and the exit of HyperBoost the journal says
    /// native owns (`exits_owned_hyperboost`).
    refused: bool,
    /// The journal beside a refused configuration could not be read, so what
    /// native owns is unknown (`Storage::ownership_unknown`).
    journal_unread: bool,
    /// The Confirmed row of a HyperBoost entry, or a look's row that proves
    /// one, was not stored for certain:
    /// OpenBlade turned HyperBoost on, and `journal` does not name the entry
    /// (`Storage::ownership_unknown`).
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    entry_unrecorded: bool,
    configuration_failed: bool,
    configuration_changed: bool,
    // The saved configuration could not be read after a change was confirmed
    // and its last row stored (`Storage::hold_unread_settings`).
    configuration_unread: bool,
    preparation_failed: bool,
    intent_append_failed: bool,
    // Why the open row stays open: what the last read-only look at it found
    // (`Storage::row_says`), or `SUBMITTED` when this process looks at it no
    // more (`Storage::row_kept`).
    look: Option<&'static str>,
    bytes: Option<Vec<u8>>,
    document: Value,
    journal: Option<Vec<u8>>,
    last: Option<Entry>,
    // What the last journaled rows took (`Storage::append_pace`).
    appends: AppendTimes,
    temporary: Option<(Override, i32)>,
    temporary_fan: Option<(Value, i32)>,
    // The saved lighting override and the temporary one with its class
    // (`lighting_storage`).
    #[cfg(feature = "service-lighting-v1")]
    lighting: Option<openblade_domain::profile_set::LightingSettings>,
    #[cfg(feature = "service-lighting-v1")]
    temporary_lighting: Option<(openblade_domain::profile_set::LightingSettings, i32)>,
    #[cfg(feature = "service-lighting-v1")]
    temporary_lighting_generation: Option<u64>,
    // Windows power generations for `automation::temporary_after`: the latest
    // fresh power reading's, and each temporary's at its save.
    generation: Option<u64>,
    // The class that latest reading classified (`Storage::observe_power`),
    // current only while the Windows power generation stays `generation`.
    #[cfg(any(
        feature = "service-profile-triggers-v1",
        feature = "service-lighting-policy-v1"
    ))]
    power: Option<i32>,
    // The last PluggedIn or UsbC class and its Windows power generation, and
    // how the latest classification of a generation left it
    // (`Storage::power_class`).
    #[cfg(feature = "service-power-observation-v1")]
    classified: Option<(i32, u64)>,
    #[cfg(feature = "service-power-observation-v1")]
    classification: Option<(u64, PowerClass)>,
    temporary_generation: Option<u64>,
    temporary_fan_generation: Option<u64>,
    battery_limit: Option<u8>,
    battery_protection: Option<(bool, u8)>,
    battery_temporary: Option<bool>,
    temporary_capacity: usize,
    temporary_capacity_origin: Option<openblade_domain::temporary_charge_history::Origin>,
    // The part of a live enable's cancellation reservation that a fresh-ID
    // retry needs (`battery_storage::retry_capacity`); it outlives the
    // reserved cancel's Prepared row, which spends the reservation.
    temporary_retry_capacity: usize,
    // The shared thermal convergence ledger, read once at open.
    #[cfg(feature = "service-thermal-convergence-v1")]
    ledger: convergence::Ledger,
}
impl State {
    /// Whether no request may store or journal anything: a doubt, or a refused
    /// configuration (managed `ConfigurationQuarantineBlocked`).
    fn closed(&self) -> bool {
        self.quarantined || self.refused
    }
    /// Whether a row of `destination` may be journaled beside a refused
    /// configuration: only one of the exit of HyperBoost the journal says
    /// native owns, which restores Balanced and resolves no saved setting.
    /// Managed admits the same one write (`ownedLifecycleRestore`,
    /// ServiceControlRuntime.cs 6967-6985).
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    fn exits_owned_hyperboost(
        &self,
        destination: Destination,
        requested: &Option<Override>,
        progress: Progress,
    ) -> bool {
        let exits = destination == Destination::Preset(Preset::Balanced);
        // A later row follows its own Prepared row (`Storage::append`).
        let owned = progress != Progress::Prepared
            || crate::thermal_history::hyperboost_owned(
                self.journal.as_deref().unwrap_or_default(),
            )
            .unwrap_or(false);
        requested.is_none() && exits && owned
    }
    #[cfg(not(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    )))]
    fn exits_owned_hyperboost(&self, _: Destination, _: &Option<Override>, _: Progress) -> bool {
        false
    }
    /// Managed's `Automation.PowerSource` for a reading of `power`: a reading
    /// that classified nothing leaves the class held for its Windows power
    /// generation (managed `lastClassifiedExternalSource`), and without a held
    /// class, and in a composition that holds none, the reading itself.
    fn automation_class(&self, power: i32) -> i32 {
        #[cfg(feature = "service-power-observation-v1")]
        if power == UNCLASSIFIED_EXTERNAL
            && let Some((held, at)) = self.classified
            && self.generation == Some(at)
        {
            return held;
        }
        power
    }
}
pub(super) struct Storage {
    same_path: fn(&str, &str) -> bool,
    user_sid: String,
    files: Box<dyn Files>,
    state: Mutex<State>,
    /// Takes each power class a step reads (`observe_power`): the
    /// automatic Fan Stop power boundary, set once by the runtime's capture.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    power_observer: std::sync::OnceLock<PowerObserver>,
    #[cfg(test)]
    battery_append_hook: Mutex<Option<AppendHook>>,
}
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
pub(super) type PowerObserver = Box<dyn Fn(i32) + Send + Sync>;
#[cfg(test)]
type AppendHook = Arc<dyn Fn(&str) + Send + Sync>;
/// Whether a read-only look may close the open row `e` (`fan::settlement`):
/// a setter's intent stands in it, and it is no temporary charge, whose
/// enable would need an owner for its automatic cancel.
fn looked_at(e: &Entry) -> bool {
    cfg!(feature = "service-fan-mutation-v2")
        && e.progress != 0
        && !settled(e.progress)
        && e.tfc.is_none()
}
const SUBMITTED: &str = "A thermal command may have been submitted. Read-only reconciliation is required and no mutation will be replayed.";
fn pending_reason_locked(s: &State) -> &'static str {
    if s.last
        .as_ref()
        .is_some_and(|entry| entry.progress >= 1 && !settled(entry.progress))
    {
        s.look.unwrap_or(SUBMITTED)
    } else if s.intent_append_failed {
        "Thermal submission-intent journal publication could not be confirmed. Pending or published journal evidence is retained. Read-only reconciliation is required and no mutation will be replayed."
    } else if s.preparation_failed {
        "Thermal journal preparation could not be confirmed; storage reconciliation is required. The failed preparation reached no submission intent or thermal setter. Pending or published journal evidence is retained."
    } else if s.last.as_ref().is_some_and(|entry| entry.progress == 0) {
        "Intent stored and journal prepared; no mutation submission intent was reached. Explicit read-only reconciliation is required."
    } else if s.configuration_changed {
        "Saved configuration changed unexpectedly; storage reconciliation is required. No thermal submission is established by this change."
    } else if s.configuration_failed {
        "Saved configuration replacement failed; storage reconciliation is required. No thermal submission is established."
    } else if s.configuration_unread {
        "A change was made, but OpenBlade couldn’t read your saved settings afterwards. Laptop controls are off. Restart the laptop."
    } else {
        "An earlier thermal submission requires read-only reconciliation."
    }
}
impl Storage {
    /// `open_with` for a test that needs an admitted configuration.
    #[cfg(test)]
    pub(super) fn open(files: Box<dyn Files>, user_sid: &str) -> io::Result<Arc<Self>> {
        let storage = Self::open_with(files, user_sid, str::eq_ignore_ascii_case)?;
        if storage.refused() {
            return Err(configuration_refused());
        }
        Ok(storage)
    }
    /// Opens `user_sid`'s store. One whose saved configuration managed would
    /// quarantine opens too, as managed activates the user with it: it holds
    /// the saved overrides for the status and admits no request (`refused`).
    /// It holds the journal as well, since managed still exits a HyperBoost
    /// session its ownership journal names (`ReconcileUnexpectedExitAsync`,
    /// ServiceControlRuntime.cs 11554).
    pub(super) fn open_with(
        files: Box<dyn Files>,
        user_sid: &str,
        same_path: fn(&str, &str) -> bool,
    ) -> io::Result<Arc<Self>> {
        if !user_sid.starts_with("S-1-5-21-")
            || !user_sid
                .bytes()
                .all(|b| b.is_ascii_digit() || b"S-".contains(&b))
        {
            return Err(denied());
        }
        if files.read("manual-overrides.json.pending")?.is_some() {
            return Err(denied());
        }
        // Managed migrates an older aggregate when it loads it. An open that
        // writes no migration keeps this order: the aggregate, then the
        // override document, then the journal. One that does admits those
        // two first, so a refused open does not rewrite the configuration.
        let mut refused = false;
        let mut admit = |error: io::Error| {
            refused = is_configuration_refused(&error);
            if refused { Ok(None) } else { Err(error) }
        };
        #[cfg(feature = "service-profiles-v1")]
        let migration = match profiles::plan_migration(files.as_ref(), user_sid) {
            Ok(None) => saved_profiles(files.as_ref())
                .map(|_| None)
                .or_else(&mut admit)?,
            planned => planned.or_else(&mut admit)?,
        };
        #[cfg(not(feature = "service-profiles-v1"))]
        saved_profiles(files.as_ref()).or_else(&mut admit)?;
        let bytes = files.read(OVERRIDES)?;
        let saved_overrides = |bytes: Option<&[u8]>| -> io::Result<_> {
            #[cfg_attr(not(feature = "service-lighting-v1"), allow(unused_mut))]
            let mut document = overrides(bytes)?;
            #[cfg(feature = "service-lighting-v1")]
            let lighting = lighting::saved(bytes, &mut document)?;
            #[cfg(not(feature = "service-lighting-v1"))]
            let lighting = ();
            Ok((document, lighting))
        };
        // Beside a refused configuration, which admits no write, overrides
        // that cannot be used show as none, as managed's own quarantine of
        // them does.
        #[cfg_attr(not(feature = "service-lighting-v1"), allow(unused_variables))]
        let (document, lighting) = match saved_overrides(bytes.as_deref()) {
            Err(_) if refused => saved_overrides(None)?,
            saved => saved?,
        };
        let read_journal = || -> io::Result<_> {
            if files.read("thermal-mutation.journal.pending")?.is_some() {
                return Err(denied());
            }
            let journal = files.read(JOURNAL)?;
            let last = crate::thermal_history::rows(
                journal.as_deref().unwrap_or_default(),
                |_, _| Ok(()),
            )?
            .1;
            Ok((journal, last))
        };
        // Beside a refused configuration a journal that cannot be read is a
        // doubt instead of a store that does not open: the status still names
        // the refusal, and a Stop reports the HyperBoost it cannot tell
        // OpenBlade's (`ownership_unknown`). Fatal evidence stays fatal.
        let (journal, last, journal_unread) = match read_journal() {
            Err(error) if refused && !super::thermal_mutation::is_fatal_admission(&error) => {
                (None, None, true)
            }
            read => {
                let (journal, last) = read?;
                (journal, last, false)
            }
        };
        #[cfg(feature = "service-profiles-v1")]
        if let Some(migration) = migration {
            let written = migration
                .write(files.as_ref())
                .and_then(|()| saved_profiles(files.as_ref()));
            match written {
                Err(error) if is_configuration_refused(&error) => refused = true,
                written => drop(written?),
            }
        }
        #[cfg(feature = "service-profiles-v1")]
        profiles::opened(user_sid);
        // Read last, and never a reason to refuse the open: a ledger that is
        // not authoritative closes convergence only.
        #[cfg(feature = "service-thermal-convergence-v1")]
        let ledger = convergence::Ledger::load(files.as_ref(), user_sid);
        Ok(Arc::new(Self {
            #[cfg(test)]
            battery_append_hook: Mutex::new(None),
            #[cfg(feature = "service-fan-stop-guardian-client-v1")]
            power_observer: std::sync::OnceLock::new(),
            same_path,
            user_sid: user_sid.into(),
            files,
            state: Mutex::new(State {
                quarantined: journal_unread,
                refused,
                journal_unread,
                #[cfg(all(
                    feature = "service-hyperboost-v1",
                    feature = "service-profile-triggers-v1"
                ))]
                entry_unrecorded: false,
                configuration_failed: false,
                configuration_changed: false,
                configuration_unread: false,
                preparation_failed: false,
                intent_append_failed: false,
                // Only the store a fan change was written through looks at
                // its open row (`fan_settlement`).
                look: Some(SUBMITTED),
                bytes,
                document,
                journal,
                last,
                appends: AppendTimes::default(),
                temporary: None,
                temporary_fan: None,
                #[cfg(feature = "service-lighting-v1")]
                lighting,
                #[cfg(feature = "service-lighting-v1")]
                temporary_lighting: None,
                #[cfg(feature = "service-lighting-v1")]
                temporary_lighting_generation: None,
                generation: None,
                #[cfg(any(
                    feature = "service-profile-triggers-v1",
                    feature = "service-lighting-policy-v1"
                ))]
                power: None,
                #[cfg(feature = "service-power-observation-v1")]
                classified: None,
                #[cfg(feature = "service-power-observation-v1")]
                classification: None,
                temporary_generation: None,
                temporary_fan_generation: None,
                battery_limit: None,
                battery_protection: None,
                battery_temporary: None,
                temporary_capacity: 0,
                temporary_capacity_origin: None,
                temporary_retry_capacity: 0,
                #[cfg(feature = "service-thermal-convergence-v1")]
                ledger,
            }),
        }))
    }
    /// Whether the saved configuration was refused at open. A poisoned state
    /// admits nothing either.
    pub(super) fn refused(&self) -> bool {
        self.state.lock().map_or(true, |s| s.refused)
    }
    /// `read` of the saved configuration, refused where it was refused at
    /// open, whatever the files hold since.
    pub(super) fn admitted<T>(&self, read: impl FnOnce(&Self) -> io::Result<T>) -> io::Result<T> {
        if self.refused() {
            return Err(configuration_refused());
        }
        read(self)
    }
    /// Whether the journal cannot say what native owns: it could not be read
    /// (`State::journal_unread`), or the row that names an entry may be missing
    /// from it (`State::entry_unrecorded`).
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn ownership_unknown(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|s| s.journal_unread || s.entry_unrecorded)
    }
    /// Whether the saved configuration reads as refused now, by whichever
    /// writer damaged it.
    pub(super) fn reads_refused(&self) -> bool {
        self.typed_set()
            .is_err_and(|error| is_configuration_refused(&error))
    }
    pub(super) fn outstanding_fan(&self) -> bool {
        self.state
            .lock()
            .map_or(true, |s| fan_owner_outstanding(s.journal.as_deref()))
    }
    /// Whether native owns HyperBoost (`thermal_history::hyperboost_owned`
    /// over the active journal tail): only then is a HyperBoost reading
    /// OpenBlade's own, which the lifecycle exits leave. A poisoned state or
    /// an unreadable journal reads as not owned, so the reading stays
    /// external and nothing is written. A rollover moves rows into a sealed
    /// segment, so no fan or battery change may roll an owned one
    /// (`keep_exit_reserve`).
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn owns_hyperboost(&self) -> bool {
        self.hyperboost_entry().is_some()
    }
    /// The request of the entry that `owns_hyperboost` finds, whoever's it is.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn hyperboost_entry(&self) -> Option<String> {
        let s = self.state.lock().ok()?;
        crate::thermal_history::hyperboost_owner(s.journal.as_deref().unwrap_or_default())
            .ok()?
            .map(|entry| entry.request)
    }
    /// The session whose entry left HyperBoost owned, as its Confirmed row
    /// names it (`thermal_history::hyperboost_owner`), when that row is this
    /// store's user's. An exit the Service makes on its own
    /// (`hyperboost::cleanup`) has no caller, so it journals its rows for the
    /// session that entered. `None` when native owns nothing, or when the
    /// entry is another user's, whose rows this store cannot write.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn hyperboost_owner(&self) -> Option<HyperBoostOwner> {
        let s = self.state.lock().ok()?;
        let owner =
            crate::thermal_history::hyperboost_owner(s.journal.as_deref().unwrap_or_default())
                .ok()??;
        (owner.user_sid == self.user_sid).then_some(HyperBoostOwner {
            sid: owner.user_sid,
            caller_pid: owner.caller_pid,
            session: owner.session,
            owner: owner.owner,
            request: owner.request,
        })
    }
    /// Settles native ownership of the HyperBoost `entry`, which the journal
    /// must still name, with no firmware write, after a reading found firmware
    /// out of it
    /// (`thermal_history::settle_hyperboost`). Says whether it was recorded.
    ///
    /// Managed retires its ownership journal at such an observation whatever
    /// else holds (`RetireInactiveHyperBoostJournalIfPresentAsync`). So the
    /// rows, which send nothing and claim nothing was sent, need no write
    /// admission: a competing controller, the low-power gate or a running Stop
    /// does not refuse them. They need this process's activated lease
    /// (`ReadCustody::journal_settle_hyperboost`), a settled journal without an
    /// owned fan change, and room in the active segment, which they never
    /// roll. They take the exit's place, so `EXIT_RESERVE` is theirs too. The
    /// room a live temporary charge reserved stays its own.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn settle_hyperboost(&self, entry: &str, request: &str) -> io::Result<bool> {
        let mut s = self.state.lock().map_err(|_| denied())?;
        let journal = s.journal.as_deref().unwrap_or_default();
        if s.quarantined
            || crate::thermal_history::hyperboost_owner(journal)?
                .is_none_or(|named| named.request != entry)
            || s.last.as_ref().is_some_and(|e| !settled(e.progress))
            || fan_owner_outstanding(Some(journal))
        {
            return Ok(false);
        }
        let limit = crate::thermal_history::SEGMENT.saturating_sub(s.temporary_capacity);
        let result = self
            .files
            .settle_hyperboost(journal, request, limit)
            .and_then(|bytes| {
                let last = crate::thermal_history::rows(&bytes, |_, _| Ok(()))?.1;
                Ok((bytes, last))
            });
        match result {
            Ok((bytes, last)) => {
                s.journal = Some(bytes);
                s.last = last;
                Ok(true)
            }
            Err(error) if crate::thermal_history::known_capacity_refusal(&error) => Ok(false),
            Err(error) => {
                // As a failed Prepared append: the rows may be durable.
                s.quarantined = true;
                s.preparation_failed = true;
                Err(error)
            }
        }
    }
    /// Leaves the store in doubt, as an append that failed does.
    #[cfg(all(
        test,
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn quarantine_for_tests(&self) {
        self.state.lock().unwrap().quarantined = true;
    }
    /// Reserves `bytes` as a live temporary charge does.
    #[cfg(all(
        test,
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn reserve_for_tests(&self, bytes: usize) {
        self.state.lock().unwrap().temporary_capacity = bytes;
    }
    pub(super) fn pending(&self) -> bool {
        self.state.lock().map_or(true, |s| {
            s.quarantined || s.last.as_ref().is_some_and(|e| !settled(e.progress))
        })
    }
    /// Whether the row still open is one of a return to Automatic, the curve
    /// loop's or a request's.
    #[cfg(feature = "service-fan-curve-v1")]
    pub(super) fn return_pending(&self) -> bool {
        self.state.lock().is_ok_and(|s| {
            s.last.as_ref().is_some_and(|e| {
                !settled(e.progress) && e.fan.as_ref().is_some_and(|fan| !fan.intent.manual())
            })
        })
    }
    /// Whether the journal's last row is not settled and nothing in this
    /// process will settle it, so the controls stay off and the next start
    /// finds the same doubt (`continuity::rows_in_doubt`). Such a row refuses
    /// every later request's row (`append`), and only its own running job adds
    /// to it. A row this process looks at (`looked_at`) is left out until a
    /// look has left it open: the first one usually closes it, and a look can
    /// still close it later.
    pub(super) fn row_left_open(&self) -> bool {
        self.state.lock().is_ok_and(|s| {
            s.last.as_ref().is_some_and(|e| {
                let look_due = looked_at(e) && !s.quarantined && s.look.is_none();
                !settled(e.progress) && !look_due
            })
        })
    }
    /// Whether the journal's last row is not settled, whoever may settle it.
    pub(super) fn row_unsettled(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|s| s.last.as_ref().is_some_and(|e| !settled(e.progress)))
    }
    /// The subsystem whose write may have been submitted and is not settled
    /// (`observation::subsystem`): the last row's, and every journaled one
    /// while an intent row's publication or the row itself is unknown. A
    /// configuration or preparation failure reached no submission, or came after
    /// a settled one (`pending_reason_locked`).
    pub(super) fn unconfirmed(&self) -> u8 {
        use crate::service_status::observation::subsystem::JOURNALED;
        self.state.lock().map_or(JOURNALED, |s| {
            let row = s
                .last
                .as_ref()
                .map_or(0, super::mailbox_read::entry_subsystem);
            let unknown = s.intent_append_failed
                || s.quarantined
                    && !(s.configuration_failed
                        || s.configuration_changed
                        || s.configuration_unread
                        || s.preparation_failed
                        || s.last.as_ref().is_some_and(|entry| entry.progress == 0));
            if row != 0 || !unknown { row } else { JOURNALED }
        })
    }
    /// Whether a fence may hide a submitted setter (managed
    /// `SubmissionPossible`): an unsettled row past its intent, or an intent
    /// row whose publication was not confirmed. A changed or failed
    /// configuration, a failed preparation and a Prepared-only row reached no
    /// submission (`pending_reason_locked`).
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn submission_possible(&self) -> bool {
        self.state.lock().map_or(true, |s| {
            s.intent_append_failed
                || s.last
                    .as_ref()
                    .is_some_and(|e| e.progress >= 1 && !settled(e.progress))
        })
    }
    pub(super) fn save(&self, value: Option<Override>, power: i32) -> io::Result<()> {
        if let Some(v) = &value {
            v.validate()?;
        }
        self.typed_set()?;
        let mut s = self.state.lock().map_err(|_| denied())?;
        if s.closed() || s.last.as_ref().is_some_and(|e| !settled(e.progress)) {
            return Err(denied());
        }
        let mut next = s.document.clone();
        let saved = value.as_ref().filter(|v| v.lifetime == 1);
        next["overrides"]["performance"] = saved.map_or(Value::Null, |v| json!(v.value));
        // Managed `PersistentOverrideState` keeps Custom settings only beside
        // a persistent Custom override; validation already paired them.
        next["overrides"]["customPerformance"] = saved
            .and_then(|v| v.custom_performance.clone())
            .unwrap_or(Value::Null);
        next["overrides"]["gpuClockTuning"] = saved
            .and_then(|v| v.gpu_clock_tuning.clone())
            .unwrap_or(Value::Null);
        next["schemaVersion"] = json!(OVERRIDE_SCHEMA);
        let bytes = document_bytes(&next, &s)?;
        // Accepted intent is published only after atomic protected replacement
        // and independent byte readback. Unrelated overrides remain intact.
        if let Err(error) = self.files.replace(OVERRIDES, s.bytes.as_deref(), &bytes) {
            s.quarantined = true;
            s.configuration_failed = true;
            return Err(error);
        }
        s.bytes = Some(bytes);
        s.document = next;
        let class = s.automation_class(power);
        s.temporary = value.filter(|v| v.lifetime == 0).map(|v| (v, class));
        s.temporary_generation = s.generation;
        Ok(())
    }
    /// A fresh power class read at Windows power `generation`: keeps, refines
    /// or retires both temporaries (`automation::temporary_after`) before any
    /// read.
    pub(super) fn observe_power(&self, power: i32, generation: u64) -> io::Result<()> {
        let mut s = self.state.lock().map_err(|_| denied())?;
        s.generation = Some(generation);
        #[cfg(any(
            feature = "service-profile-triggers-v1",
            feature = "service-lighting-policy-v1"
        ))]
        {
            s.power = Some(power);
        }
        #[cfg(feature = "service-power-observation-v1")]
        {
            let state = if power == 3 {
                PowerClass::Retained
            } else {
                PowerClass::Confirmed
            };
            s.classification = Some((generation, state));
            if matches!(power, 0 | 2) {
                s.classified = Some((power, generation));
            }
        }
        let s = &mut *s;
        s.temporary = s.temporary.take().and_then(|(value, saved)| {
            temporary_after(saved, s.temporary_generation, power, generation)
                .map(|next| (value, next))
        });
        s.temporary_fan = s.temporary_fan.take().and_then(|(value, saved)| {
            temporary_after(saved, s.temporary_fan_generation, power, generation)
                .map(|next| (value, next))
        });
        #[cfg(feature = "service-lighting-v1")]
        lighting::observe_power(s, power, generation);
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if let Some(observer) = self.power_observer.get() {
            observer(power);
        }
        Ok(())
    }
    /// A fresh Windows power kind at Windows power `generation` without an
    /// adapter reading, as a status projection has it: battery or AC. It ends
    /// the temporaries of the other kind and of an earlier generation
    /// (`automation::temporary_after`), as managed's power boundary expires
    /// them, whether or not a step read the adapter in between. AC names no
    /// class, so it ends none saved on another external class of this
    /// generation.
    pub(super) fn observe_windows_power(
        &self,
        on_battery: bool,
        generation: u64,
    ) -> io::Result<()> {
        const BATTERY: i32 = 1;
        let kind = if on_battery {
            BATTERY
        } else {
            UNCLASSIFIED_EXTERNAL
        };
        let ended = |saved, at| temporary_after(saved, at, kind, generation).is_none();
        let s = &mut *self.state.lock().map_err(|_| denied())?;
        s.temporary
            .take_if(|(_, saved)| ended(*saved, s.temporary_generation));
        s.temporary_fan
            .take_if(|(_, saved)| ended(*saved, s.temporary_fan_generation));
        #[cfg(feature = "service-lighting-v1")]
        s.temporary_lighting
            .take_if(|(_, saved)| ended(*saved, s.temporary_lighting_generation));
        Ok(())
    }
    /// The class whose saved intent a write at the reading `power` applied
    /// (`State::automation_class`).
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn automation_class(&self, power: i32) -> io::Result<i32> {
        Ok(self
            .state
            .lock()
            .map_err(|_| denied())?
            .automation_class(power))
    }
    /// Reports every later `observe_power` class to the observer `observer`
    /// makes, unless this store already reports to one.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    pub(super) fn report_power(&self, observer: impl FnOnce() -> PowerObserver) {
        self.power_observer.get_or_init(observer);
    }
    /// The power class the latest step classified (`observe_power`) while
    /// Windows power is still at that reading's `generation`. A kind change
    /// advances the generation and retires it; a swap between external
    /// classes under unchanged AC presence is not seen here.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn observed_power(&self, generation: u64) -> io::Result<Option<i32>> {
        let s = self.state.lock().map_err(|_| denied())?;
        #[cfg(feature = "service-power-observation-v1")]
        if s.classification
            .is_some_and(|(at, state)| at == generation && state != PowerClass::Confirmed)
        {
            return Ok(None);
        }
        Ok(s.power.filter(|_| s.generation == Some(generation)))
    }
    /// An adapter classification at `generation` that found no class
    /// (`power_class`): it reads and retires nothing, and a step's own
    /// reading or the next classification replaces it.
    #[cfg(feature = "service-power-observation-v1")]
    pub(super) fn retain_power(&self, generation: u64, state: PowerClass) -> io::Result<()> {
        self.state.lock().map_err(|_| denied())?.classification = Some((generation, state));
        Ok(())
    }
    /// The last known class read at Windows power `generation`, and how the
    /// latest reading at it left that class.
    #[cfg(feature = "service-power-observation-v1")]
    pub(super) fn power_class(&self, generation: u64) -> io::Result<(Option<i32>, PowerClass)> {
        let s = self.state.lock().map_err(|_| denied())?;
        let held = s.classified.filter(|(_, at)| *at == generation);
        let state = s.classification.filter(|(at, _)| *at == generation);
        Ok((
            held.map(|(class, _)| class),
            state.map_or(PowerClass::Confirmed, |(_, state)| state),
        ))
    }
    /// The class the latest `observe_power` classified, whatever Windows
    /// power did since: the source managed's lighting power policy reads
    /// (`Automation.PowerSource`) until the next power change is handled. A
    /// reading that classified nothing leaves the held class there.
    #[cfg(feature = "service-lighting-policy-v1")]
    pub(super) fn last_power(&self) -> io::Result<Option<i32>> {
        let s = self.state.lock().map_err(|_| denied())?;
        Ok(s.power.map(|power| s.automation_class(power)))
    }
    /// One read of the saved profiles with `foreground` selected in them, for
    /// one request step: every class the step reads resolves from it
    /// (`ProfileLayer::at`). The selection is managed `SetApplicationContext`
    /// for the reported path over the profiles just read, so a profile edit
    /// takes effect at the next read without a new report.
    #[cfg(not(feature = "service-profile-triggers-v1"))]
    pub(super) fn profile_layer(&self, foreground: &Foreground) -> io::Result<ProfileLayer> {
        let set = self.typed_set()?;
        let mut context = foreground.context.clone();
        context.report(
            set.iter().flat_map(|set| {
                set.application_profiles
                    .iter()
                    .map(ApplicationProfile::rule)
            }),
            foreground.reported.as_deref(),
            self.same_path,
        );
        Ok(ProfileLayer { set, context })
    }
    /// One read of the saved profiles with `foreground`'s active pair, for
    /// one request step: every class the step reads resolves from it
    /// (`ProfileLayer::at`). The pair is the one the last report selected;
    /// a read never selects. A pair the saved rules no longer retain applies
    /// no override (`ApplicationContext::retained`), so a store changed by
    /// anything but `retain_application` cannot hand the active id's
    /// overrides to another rule.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn profile_layer(&self, foreground: &Foreground) -> io::Result<ProfileLayer> {
        let set = self.typed_set()?;
        let retained = set.as_ref().is_some_and(|set| {
            foreground
                .context
                .retained(rules(set), self.same_path)
                .is_some()
        });
        let context = if retained {
            foreground.context.clone()
        } else {
            ApplicationContext::default()
        };
        Ok(ProfileLayer { set, context })
    }
    fn typed_set(&self) -> io::Result<Option<ProfileSet>> {
        saved_profiles(self.files.as_ref())
    }
    /// Managed `SetApplicationContext` for one admitted report: the first
    /// enabled saved rule for `reported` becomes the active pair, over the
    /// profiles saved now. Returns the new pair and whether it changed from
    /// `current`. No saved aggregate selects nothing.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn select_application(
        &self,
        current: &Foreground,
        reported: Option<&str>,
    ) -> io::Result<(Foreground, bool)> {
        let set = self.typed_set()?;
        let mut next = current.clone();
        let changed = match &set {
            Some(set) => next.context.report(rules(set), reported, self.same_path),
            None => next.context.clear(),
        };
        Ok((next, changed))
    }
    /// Managed `ProfileAutomationState.UpdateProfiles` after a save: the
    /// active pair survives only while an enabled rule with its id still
    /// holds its path (`ApplicationContext::update`). It never selects.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn retain_application(&self, current: &Foreground) -> io::Result<Foreground> {
        let mut next = current.clone();
        match self.typed_set()? {
            Some(set) => {
                next.context.update(rules(&set), self.same_path);
            }
            None => {
                next.context.clear();
            }
        }
        Ok(next)
    }
    /// The terms managed `UpdateProfilesAsync` compares around a save, read
    /// at classified class `power` (`SaveIntent::changed`), without an
    /// adapter reading.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn save_intent(
        &self,
        foreground: &Foreground,
        power: i32,
    ) -> io::Result<SaveIntent> {
        let layer = self.profile_layer(foreground)?;
        let profile = layer.at(power)?;
        let desired = match profile_layer(profile.as_ref(), power) {
            None => None,
            Some(resolution) => {
                let intent = application::desired_intent(
                    resolution,
                    openblade_domain::profile_set::Capabilities::rz09_0581()
                        .supports_manual_fans_on_limited_power,
                )
                .map_err(|invalid| io::Error::new(io::ErrorKind::InvalidData, invalid.0))?;
                // An explicit override decides its members whatever the
                // profile says, so a profile edit under it is no change.
                let performance_overridden = self.current_override(power)?.is_some();
                let fans_overridden = self
                    .current_fan_override(power)?
                    .is_some_and(|v| !curve_waits(Some(v.value.into()), power));
                Some(SaveDesired {
                    performance: (!performance_overridden).then_some(intent.performance),
                    custom_performance: intent
                        .custom_performance
                        .filter(|_| !performance_overridden),
                    gpu_clock_tuning: intent.gpu_clock_tuning.filter(|_| !performance_overridden),
                    fans: (!fans_overridden).then(|| (intent.fans, intent.fan_control.clone())),
                    lighting: (intent.lighting.value.cloned(), intent.lighting.source),
                    battery_policy: intent.battery_policy,
                    battery_protection_enabled: intent.battery_protection_enabled,
                    destination: self.desired(power, Some(resolution))?,
                    fan: self.desired_fan(power, Some(resolution))?,
                })
            }
        };
        let battery = self.battery_terms(u8::try_from(power).map_err(|_| denied())?)?;
        Ok(SaveIntent {
            battery: (battery.limit, battery.protection),
            #[cfg(feature = "service-lighting-restore-v1")]
            lighting: match self.verified_lighting_override(power)? {
                Some(value) => Some(value.settings),
                None => profile.as_ref().and_then(|r| r.profile.lighting.clone()),
            },
            application_profile_id: layer.context.active().map(|a| a.id.to_owned()),
            desired,
            laptop_behavior: profile.as_ref().map(|r| r.laptop_behavior),
        })
    }
    /// The saved destination for class `power`, with its provenance. Custom
    /// settings the model does not admit and unadmitted presets select
    /// nothing; a profile's Custom without levels selects managed's default
    /// levels (`Selected::profile`). `profile` is the domain resolution at
    /// `power` (`ProfileLayer::at`).
    pub(super) fn desired(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<Option<(Destination, i32)>> {
        Ok(self
            .selected(power, profile)?
            .and_then(|s| s.destination.map(|d| (d, s.source))))
    }
    /// The composition managed `Resolve` layers for performance: a
    /// persistent override (source 4), then a temporary one (3), then the
    /// resolved profile, from the active application (2) when its override
    /// sets the preset and from the power profile (1) otherwise. Native keeps
    /// no recovered HyperBoost layer: it never selects HyperBoost, and the
    /// HyperBoost exit to a battery preset is refused as `Plan::NoDirectPath`
    /// (or, with the exit feature, runs the restore sequence first).
    fn selected(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<Option<Selected>> {
        let s = self.state.lock().map_err(|_| denied())?;
        let overrides = &s.document["overrides"];
        let persistent = overrides["performance"]
            .as_i64()
            .map(|n| (n as i32, Some(&overrides["customPerformance"])));
        let temporary = live(&s.temporary, power).map(|v| (v.value, v.custom_performance.as_ref()));
        for (value, source) in [(persistent, 4), (temporary, 3)] {
            if let Some((value, custom)) = value
                && openblade_domain::automation::override_source_eligible(value, power)
            {
                return Ok(Some(Selected::saved(value, custom, source)));
            }
        }
        drop(s);
        let Some(resolution) = profile_layer(profile, power) else {
            return Ok(None);
        };
        let value = resolution.profile.performance.0;
        if !openblade_domain::automation::performance_source_eligible(value, power) {
            return Ok(None);
        }
        // Managed `ApplicationProfileResolution`: an application's Custom
        // settings replace the power profile's, whichever selected Custom.
        // The provenance names the application when its override sets the
        // preset, Custom settings or GPU tuning, as managed `Resolve` does
        // (`DesiredIntent::performance`): the managed vector case "an
        // override of only custom levels or only gpu tuning is an application
        // source" (profile-resolution-vectors.json) records source 2 for an
        // override that sets only Custom levels or only GPU tuning. Every
        // composition reports it, with or without request triggers.
        let source = if resolution.application_override().is_some_and(|o| {
            o.performance.is_some()
                || o.custom_performance.is_some()
                || o.gpu_clock_tuning.is_some()
        }) {
            2
        } else {
            1
        };
        Ok(Some(Selected::profile(&resolution.profile, source)))
    }
    /// The selected policy is Custom with settings outside the RZ09-0581
    /// capability, which managed `ApplyPerformanceOutcomeAsync` reports as
    /// unsupported without a write.
    pub(super) fn custom_unsupported(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<bool> {
        Ok(self
            .selected(power, profile)?
            .is_some_and(|s| s.value == CUSTOM && s.destination.is_none()))
    }
    /// Whether the saved policy at class `power` carries a GPU clock effect,
    /// which has no native writer: an override's tuning, legacy offsets in the
    /// selected Custom settings, or the resolved profile's tuning.
    pub(super) fn gpu_incomplete(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<bool> {
        let s = self.state.lock().map_err(|_| denied())?;
        if !s.document["overrides"]["gpuClockTuning"].is_null()
            || live(&s.temporary, power).is_some_and(|v| v.gpu_clock_tuning.is_some())
        {
            return Ok(true);
        }
        drop(s);
        if self
            .selected(power, profile)?
            .is_some_and(|s| s.legacy_offsets.is_some())
        {
            return Ok(true);
        }
        if profile.is_none() {
            return Ok(false);
        }
        Ok(match power {
            // Unclassified external power selects no profile: only the
            // explicit overrides checked above can carry a GPU effect.
            UNCLASSIFIED_EXTERNAL => false,
            _ => profile_layer(profile, power).is_none_or(|r| r.profile.gpu_clock_tuning.is_some()),
        })
    }
    /// The GPU clock tuning managed `ProfileAutomationState.Resolve` selects
    /// at class `power`, in the saved override's JSON form: on a classified
    /// adapter only (`PowerSourcePolicy.IsExternal`), the active persistent
    /// override's tuning, then the active temporary one's, then the resolved
    /// profile's (an application's replaces its power profile's), and else,
    /// for a selected Custom, its legacy offsets as enabled tuning (managed
    /// `NormalizeLegacyGpuClockTuning`). An override is active where its
    /// preset is (`override_source_eligible`), whichever layer supplies the
    /// preset, so a profile's tuning applies beneath an override's preset.
    #[cfg(any(
        feature = "service-performance-shortcut-v1",
        feature = "service-gpu-clock-tuning-v1"
    ))]
    pub(super) fn gpu_tuning(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<Option<Value>> {
        // `PluggedIn` and `UsbC`; battery and unclassified power select none.
        if !matches!(power, 0 | 2) {
            return Ok(None);
        }
        let s = self.state.lock().map_err(|_| denied())?;
        let eligible =
            |value: i32| openblade_domain::automation::override_source_eligible(value, power);
        let overrides = &s.document["overrides"];
        let persistent = overrides["performance"]
            .as_i64()
            .filter(|value| eligible(*value as i32))
            .map(|_| &overrides["gpuClockTuning"])
            .filter(|tuning| !tuning.is_null());
        let temporary = live(&s.temporary, power)
            .filter(|v| eligible(v.value))
            .and_then(|v| v.gpu_clock_tuning.as_ref());
        if let Some(tuning) = persistent.or(temporary) {
            return Ok(Some(tuning.clone()));
        }
        drop(s);
        if let Some(tuning) = profile_layer(profile, power).and_then(|r| r.profile.gpu_clock_tuning)
        {
            return Ok(Some(json!({
                "enabled": tuning.enabled,
                "offsets": tuning.offsets.map(offsets_value),
            })));
        }
        Ok(self
            .selected(power, profile)?
            .filter(|s| s.value == CUSTOM)
            .and_then(|s| s.legacy_offsets)
            .map(|offsets| json!({"enabled": true, "offsets": offsets})))
    }
    pub(super) fn pending_reason(&self) -> io::Result<&'static str> {
        let s = self.state.lock().map_err(|_| {
            super::thermal_mutation::fatal_admission("Thermal storage state is poisoned.")
        })?;
        Ok(pending_reason_locked(&s))
    }

    /// The last row where only a read-only look can close it (`looked_at`).
    /// `None` for a quarantined journal.
    #[cfg(feature = "service-fan-mutation-v2")]
    pub(super) fn open_row(&self) -> Option<Entry> {
        let s = self.state.lock().ok()?;
        s.last
            .as_ref()
            .filter(|e| !s.quarantined && looked_at(e))
            .cloned()
    }
    /// Closes the open row with `row`, its Reconciled one: the journal's own
    /// last row with the reading that settles it (`Entry::stage`), and nothing
    /// else changed. The caller has judged the reading (`OpenRow::settle`).
    #[cfg(feature = "service-fan-mutation-v2")]
    pub(super) fn reconcile_row(
        &self,
        row: Entry,
        cleanup: Option<CleanupScope>,
    ) -> io::Result<()> {
        self.close_row(row, cleanup, |bytes, _| Ok(bytes))
    }
    /// The same for an entry's row that reads HyperBoost which may be somebody
    /// else's: with the settlement of the ownership that row would name, under
    /// `request` (`thermal_history::settle_hyperboost`). One append holds all
    /// three rows, so whatever ends this process, the journal has the open row
    /// or no owner. The entry's reservation covers them (`EXIT_RESERVE`); past
    /// the segment, or the room of a live temporary charge, they are a
    /// `capacity_refusal` and nothing is written.
    #[cfg(all(
        feature = "service-fan-mutation-v2",
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn reconcile_unowned(
        &self,
        row: Entry,
        request: &str,
        cleanup: Option<CleanupScope>,
    ) -> io::Result<()> {
        let owner = row.owner.clone();
        self.close_row(row, cleanup, |bytes, limit| {
            crate::thermal_history::settle_hyperboost(&bytes, request, &owner, limit)
        })
    }
    /// Appends `row` and what `settle` adds to the journal that holds it, given
    /// the most bytes it may have.
    #[cfg(feature = "service-fan-mutation-v2")]
    fn close_row(
        &self,
        row: Entry,
        cleanup: Option<CleanupScope>,
        settle: impl FnOnce(Vec<u8>, usize) -> io::Result<Vec<u8>>,
    ) -> io::Result<()> {
        let started = Instant::now();
        let mut s = self.state.lock().map_err(|_| denied())?;
        if s.quarantined || row.reconciled.is_none() {
            return Err(denied());
        }
        let mut bytes = s.journal.clone().unwrap_or_default();
        bytes.extend(serde_json::to_vec(&row)?);
        bytes.push(b'\n');
        let limit = crate::thermal_history::SEGMENT.saturating_sub(s.temporary_capacity);
        let bytes = settle(bytes, limit)?;
        // The reader every later process uses admits it after the open row.
        let last = crate::thermal_history::rows(&bytes, |_, _| Ok(()))?.1;
        let expected = s.journal.as_deref();
        let result = match cleanup {
            Some(scope) => self.files.replace_cleanup(JOURNAL, scope, expected, &bytes),
            None => self.files.replace(JOURNAL, expected, &bytes),
        };
        if let Err(error) = result {
            s.quarantined = true;
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-profile-triggers-v1"
            ))]
            {
                // A Confirmed row is an entry's, or ends every ownership.
                s.entry_unrecorded = row.stage() == Some(Progress::Confirmed as u8)
                    && crate::thermal_history::hyperboost_owner(&bytes)
                        .is_ok_and(|owner| owner.is_some());
            }
            return Err(error);
        }
        s.look = None;
        s.journal = Some(bytes);
        s.last = last;
        s.appends.record(started.elapsed());
        Ok(())
    }
    /// Whether the last row left the fans in firmware's hands.
    #[cfg(feature = "service-fan-mutation-v2")]
    pub(super) fn fans_ended(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|s| s.last.as_ref().is_some_and(Entry::ends_fans))
    }
    /// Why a look left the open row open (`pending_reason`).
    #[cfg(feature = "service-fan-mutation-v2")]
    pub(super) fn row_says(&self, reading: &'static str) {
        if let Ok(mut s) = self.state.lock() {
            s.look = Some(reading);
        }
    }
    /// The open row gets no further look from this process. A reason an
    /// earlier look gave stays. True when there was none.
    #[cfg(feature = "service-fan-mutation-v2")]
    pub(super) fn row_kept(&self) -> bool {
        self.state.lock().is_ok_and(|mut s| {
            let first = s.look.is_none();
            s.look.get_or_insert(SUBMITTED);
            first
        })
    }

    pub(super) fn quarantine_settlement(&self) -> io::Result<()> {
        self.state
            .lock()
            .map_err(|_| {
                super::thermal_mutation::fatal_admission("Thermal storage state is poisoned.")
            })?
            .quarantined = true;
        Ok(())
    }
    /// Holds every write, as `quarantine_settlement` does, because the saved
    /// configuration could not be read once a confirmed change had its last
    /// row: the change is recorded, and only the settings are unknown.
    pub(super) fn hold_unread_settings(&self) -> io::Result<()> {
        self.quarantine_settlement()?;
        if let Ok(mut s) = self.state.lock() {
            s.configuration_unread = true;
        }
        Ok(())
    }
    /// Whether this store was refused the saved configuration at open, failed to
    /// read or replace it or saw it change. Nothing releases this store, and
    /// every request's write waits. Another store reads the files afresh: the
    /// next start's, and the one a request opens after another user's took this
    /// one's place.
    pub(super) fn configuration_held(&self) -> bool {
        self.state.lock().is_ok_and(|s| {
            s.refused || s.configuration_failed || s.configuration_changed || s.configuration_unread
        })
    }
    /// Whether this store gave its journal up, because a record of a change was
    /// not stored or settled. `row_left_open` or `configuration_held` says more
    /// where it holds as well; alone, this leaves nothing known behind.
    /// Nothing releases this store either, as `configuration_held` says. Another
    /// one opens only over a whole journal without a stage, and holds writes
    /// again when its last row is not settled. A journal that a refused
    /// configuration's store could not read from the start lost no record of a
    /// change.
    pub(super) fn journal_held(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|s| s.quarantined && !s.journal_unread)
    }
    pub(super) fn configuration_failed(&self) -> bool {
        self.state.lock().map_or(true, |s| s.configuration_failed)
    }
    pub(super) fn current_override(&self, power: i32) -> io::Result<Option<Override>> {
        let mut s = self.state.lock().map_err(|_| denied())?;
        if self.files.read(OVERRIDES)? != s.bytes {
            s.quarantined = true;
            s.configuration_changed = true;
            return Err(denied());
        }
        if let Some(v) = live(&s.temporary, power) {
            return Ok(Some(v.clone()));
        }
        let saved = &s.document["overrides"];
        Ok(saved["performance"].as_i64().map(|n| Override {
            value: n as i32,
            lifetime: 1,
            custom_performance: saved
                .get("customPerformance")
                .filter(|v| !v.is_null())
                .cloned(),
            gpu_clock_tuning: saved
                .get("gpuClockTuning")
                .filter(|v| !v.is_null())
                .cloned(),
        }))
    }
    pub(super) fn save_fan(
        &self,
        value: Option<crate::service_status::FanOverride>,
        settings: Option<Value>,
        power: i32,
    ) -> io::Result<()> {
        openblade_domain::fan_history::validate_requested(
            &json!({"value":value,"settings":settings}),
        )?;
        self.typed_set()?;
        let mut s = self.state.lock().map_err(|_| denied())?;
        if s.closed() || s.last.as_ref().is_some_and(|e| !settled(e.progress)) {
            return Err(denied());
        }
        let resolved = value.as_ref().map(|v| resolved_fan(v, settings));
        let saved = value.as_ref().is_some_and(|v| v.lifetime == 1);
        let mut next = s.document.clone();
        next["overrides"]["fans"] = if saved {
            json!(value.as_ref().unwrap().value)
        } else {
            Value::Null
        };
        next["overrides"]["fanControl"] = if saved {
            resolved.clone().unwrap()
        } else {
            Value::Null
        };
        next["schemaVersion"] = json!(OVERRIDE_SCHEMA);
        let bytes = document_bytes(&next, &s)?;
        if let Err(e) = self.files.replace(OVERRIDES, s.bytes.as_deref(), &bytes) {
            s.quarantined = true;
            s.configuration_failed = true;
            return Err(e);
        }
        s.bytes = Some(bytes);
        s.document = next;
        let class = s.automation_class(power);
        s.temporary_fan = if !saved {
            resolved.map(|v| (v, class))
        } else {
            None
        };
        s.temporary_fan_generation = s.generation;
        Ok(())
    }
    /// The saved performance override managed validates a fan request
    /// against (`Automation.PerformanceOverride`): the persistent value, or an
    /// unexpired temporary one, without the source eligibility that `selected`
    /// applies. A saved Silent on battery is therefore still Silent here.
    pub(super) fn current_performance_override(&self, power: i32) -> io::Result<Option<i32>> {
        let s = self.state.lock().map_err(|_| denied())?;
        if let Some(n) = s.document["overrides"]["performance"].as_i64() {
            return Ok(Some(n as i32));
        }
        Ok(live(&s.temporary, power).map(|v| v.value))
    }
    pub(super) fn current_fan_override(
        &self,
        power: i32,
    ) -> io::Result<Option<crate::service_status::FanOverride>> {
        let s = self.state.lock().map_err(|_| denied())?;
        if let Some(v) = live(&s.temporary_fan, power) {
            return Ok(Some(crate::service_status::FanOverride {
                value: v["mode"].as_u64().ok_or_else(denied)? as u8,
                lifetime: 0,
            }));
        }
        Ok(s.document["overrides"]["fans"].as_u64().map(|mode| {
            crate::service_status::FanOverride {
                value: mode as u8,
                lifetime: 1,
            }
        }))
    }
    /// The check `save` makes before it replaces the override document, for
    /// a reconciliation that stores nothing: a document changed outside the
    /// Service fences writes (`configuration_changed`) before any submission.
    pub(super) fn verify_overrides(&self) -> io::Result<()> {
        let mut s = self.state.lock().map_err(|_| denied())?;
        if s.quarantined || s.last.as_ref().is_some_and(|e| !settled(e.progress)) {
            return Err(denied());
        }
        if self.files.read(OVERRIDES)? != s.bytes {
            s.quarantined = true;
            s.configuration_changed = true;
            return Err(denied());
        }
        Ok(())
    }
    // Integrity remains mandatory for release; mutable policy equality is not,
    // nor that the profiles can be used, so ones another writer damaged never
    // keep owned manual fans from their Automatic handback.
    pub(super) fn verify_fan_configuration(&self) -> io::Result<()> {
        reader::verify_committed(self.files.as_ref())?;
        let mut s = self.state.lock().map_err(|_| denied())?;
        if self.files.read(OVERRIDES)? != s.bytes {
            s.quarantined = true;
            s.configuration_changed = true;
        }
        if s.quarantined {
            return Err(denied());
        }
        Ok(())
    }
    /// What a `save_fan` of `value` and `settings` at class `power` leaves,
    /// read before it commits: whether the saved intent it replaces is manual
    /// (`desired_manual_fans`), and the settings `desired_fan` then selects.
    /// Every check of that later read but the override document's, which the
    /// save itself replaces, runs here, so a request whose resulting fan
    /// settings the domain decoder refuses stores nothing.
    pub(super) fn plan_fan_save(
        &self,
        value: Option<&crate::service_status::FanOverride>,
        settings: Option<&Value>,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<FanSave> {
        openblade_domain::fan_history::validate_requested(
            &json!({"value":value,"settings":settings}),
        )?;
        let leaving_manual = self.desired_manual_fans(power, profile)?;
        let settings = match value {
            // A temporary override is selected as resolved; a persistent one
            // is admitted as `desired_fan` admits the saved document.
            Some(v) => {
                let resolved = resolved_fan(v, settings.cloned());
                if v.lifetime == 1 {
                    openblade_domain::fan_history::validate_settings(&resolved)?;
                }
                if curve_waits(resolved["mode"].as_i64(), power) {
                    profile_fan(power, profile)?
                } else {
                    Some(resolved)
                }
            }
            None => profile_fan(power, profile)?,
        };
        Ok(FanSave {
            leaving_manual,
            settings,
        })
    }
    pub(super) fn desired_fan(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<Option<Value>> {
        let mut s = self.state.lock().map_err(|_| denied())?;
        if self.files.read(OVERRIDES)? != s.bytes {
            s.quarantined = true;
            s.configuration_changed = true;
            return Err(denied());
        }
        if let Some(v) = live(&s.temporary_fan, power)
            && !curve_waits(v["mode"].as_i64(), power)
        {
            return Ok(Some(v.clone()));
        }
        if !s.document["overrides"]["fanControl"].is_null() {
            // Stored intent may exceed the fan write bound; admit it here.
            let selected = s.document["overrides"]["fanControl"].clone();
            openblade_domain::fan_history::validate_settings(&selected)?;
            if !curve_waits(selected["mode"].as_i64(), power) {
                return Ok(Some(selected));
            }
        }
        drop(s);
        profile_fan(power, profile)
    }
    /// The settings of a saved curve override that class `power` leaves
    /// waiting (`curve_waits`), which a status still reports as the saved
    /// override (managed `Automation.FanControlOverride`).
    pub(super) fn waiting_curve(&self, power: i32) -> io::Result<Option<Value>> {
        let s = self.state.lock().map_err(|_| denied())?;
        let saved = live(&s.temporary_fan, power).unwrap_or(&s.document["overrides"]["fanControl"]);
        Ok(curve_waits(saved["mode"].as_i64(), power).then(|| saved.clone()))
    }
    /// Makes room for `needed` bytes of a request's rows before its first
    /// one, for every family. A known capacity refusal changed nothing.
    ///
    /// After any other failure the journal is read once more, by the request's
    /// deadline `until` (`Store::journal_reserve_again`), so what went wrong
    /// only for a moment costs neither the request nor the store. Whatever
    /// that cannot settle quarantines the store for the failure it had first.
    fn reserve_rows(&self, s: &mut State, needed: usize, until: Instant) -> io::Result<()> {
        use super::ownership::durable::held_elsewhere;
        use super::thermal_mutation::is_fatal_admission;
        use crate::thermal_history::known_capacity_refusal;
        let journal = s.journal.as_deref();
        let reserved = self.files.reserve(journal, needed).or_else(|error| {
            if known_capacity_refusal(&error) || is_fatal_admission(&error) {
                return Err(error);
            }
            let left = until.saturating_duration_since(Instant::now());
            let until = std::time::Instant::now() + left.min(RESERVE_AGAIN);
            if held_elsewhere(&error) {
                std::thread::sleep(crate::sealed_files::HELD_RETRY);
            }
            self.files
                .reserve_again(journal, needed, until)
                .map_err(|again| {
                    let known = known_capacity_refusal(&again) || is_fatal_admission(&again);
                    if known { again } else { error }
                })
        });
        match reserved {
            Ok(journal) => s.journal = journal,
            Err(error) if known_capacity_refusal(&error) => return Err(error),
            Err(error) => {
                s.quarantined = true;
                s.preparation_failed = true;
                return Err(error);
            }
        }
        Ok(())
    }
    /// Whether the curve loop may try the return of the held fans
    /// (`curve_loop::Runtime::hand_back_curve`), beside a live charge's cancel
    /// and an owned HyperBoost's exit. An attempt refused before its first
    /// setter leaves two rows, and the user's own return must still fit then.
    ///
    /// - Another try leaves half of `RETURN_RESERVE`. That half holds one return
    ///   of ten rows and Stop's six at the largest row (16 x 2 KB), so a request,
    ///   an unplug and Stop still return the fans once the loop has given up.
    /// - The `first` try leaves those 16 rows at the size of the held one, some
    ///   20 KB with a short curve. Only returns that were themselves refused
    ///   bring the journal below the half before it, and the fans then follow no
    ///   temperature, so it may go that far. It is not free: two more rows below
    ///   that line could leave the user's return no room.
    #[cfg(feature = "service-fan-curve-v1")]
    pub(super) fn another_return_fits(&self, first: bool) -> io::Result<bool> {
        const REFUSED_ROWS: usize = 2;
        const RETURN_ROWS: usize = 10;
        let s = self.state.lock().map_err(|_| denied())?;
        let journal = s.journal.as_deref();
        let Some(held) = held_fans(journal)? else {
            return Ok(true);
        };
        let row = fan_row(&held)?;
        let kept = if first {
            (row + ROW_MARGIN) * (RETURN_ROWS + HANDBACK_ROWS)
        } else {
            RETURN_RESERVE / 2
        };
        let needed = row * REFUSED_ROWS + s.temporary_capacity + kept;
        Ok(keep_exit_reserve(journal, needed).is_ok() && fits(journal, needed))
    }
    /// Why the journal has no room for an explicit fan request of `requested`
    /// over fans it holds, before that request stores anything: `manual` fans
    /// that would use `RETURN_RESERVE`, or a return that no longer fits, which
    /// may carry a `custom` destination. The estimate is at least what
    /// `record_fan` reserves for it, so a request that passes keeps both once
    /// its intent is stored. `None` where it fits, and where the journal holds
    /// no fans and may roll.
    pub(super) fn held_fans_refusal(
        &self,
        requested: &Value,
        manual: bool,
        custom: bool,
    ) -> io::Result<Option<&'static str>> {
        let s = self.state.lock().map_err(|_| denied())?;
        let journal = s.journal.as_deref();
        let Some(mut held) = held_fans(journal)? else {
            return Ok(None);
        };
        let retained = fan_row(&held)? * HANDBACK_ROWS;
        if let Some(record) = held.fan.as_mut() {
            record.requested = requested.clone();
        }
        let row = fan_row(&held)? + ROW_MARGIN;
        // As `FanRecord::setters`: four enter manual fans, which held ones may
        // need once firmware left them, or carry Custom, and two do otherwise.
        let setters = if manual || custom { 4 } else { 2 };
        let own = 2 + 2 * setters;
        let (rows, reserve, reason) = if manual {
            (own + HANDBACK_ROWS, RETURN_RESERVE, RETURN_RESERVED)
        } else {
            (own, 0, NO_RETURN_ROOM)
        };
        let needed = row * rows + retained + s.temporary_capacity + reserve;
        Ok((!fits(journal, needed)).then_some(reason))
    }
    pub(super) fn record_fan(
        &self,
        mut entry: Entry,
        cleanup: Option<CleanupScope>,
        until: Instant,
    ) -> io::Result<()> {
        let started = Instant::now();
        let mut s = self.state.lock().map_err(|_| denied())?;
        if s.closed() {
            return Err(denied());
        }
        entry.user_sid = self.user_sid.clone();
        let record = entry.fan.as_ref().ok_or_else(denied)?;
        record.validate()?;
        if entry.progress == 6
            && (s.last.as_ref().is_none_or(|p| p.progress != 0)
                || self
                    .files
                    .read("thermal-mutation.journal.pending")?
                    .is_some()
                || self.files.read(JOURNAL)? != s.journal)
        {
            return Err(denied());
        }
        if entry.progress == 0 {
            if s.last.as_ref().is_some_and(|e| !settled(e.progress)) {
                return Err(denied());
            }
            // Full manual operation plus owned Stop release, including two-digit
            // progress values, must fit without rollover while ownership is live.
            let row = fan_row(&entry)?;
            let manual = record.intent.manual();
            let mut rows = 2 + 2 * record.setters();
            if manual {
                rows += HANDBACK_ROWS;
            }
            if row > crate::thermal_history::ROW {
                return Err(denied());
            }
            let held = held_fans(s.journal.as_deref())?;
            let retained = held.as_ref().map(fan_row).transpose()?.unwrap_or(0);
            // Only manual fans leave a return to make room for.
            let returning = if manual { RETURN_RESERVE } else { 0 };
            let needed = [
                row.checked_mul(rows),
                retained.checked_mul(HANDBACK_ROWS),
                Some(s.temporary_capacity),
                Some(returning),
            ]
            .into_iter()
            .try_fold(0usize, |total, part| total.checked_add(part?))
            .ok_or_else(denied)?;
            // A return of owned fans is never refused for a reserve: it is what
            // theirs is for, they were taken from a reading out of HyperBoost,
            // and the history admits no performance row before their return.
            if manual || held.is_none() {
                keep_reserves(s.journal.as_deref(), needed, held.is_some())?;
            }
            // Beside a live charge nothing rolls.
            if s.temporary_capacity > 0 && !fits(s.journal.as_deref(), needed) {
                return Err(if manual {
                    crate::thermal_history::capacity_refusal_because(FANS_BESIDE_CHARGE)
                } else {
                    crate::thermal_history::capacity_refusal()
                });
            }
            self.reserve_rows(&mut s, needed, until)?;
        }
        let mut bytes = s.journal.clone().unwrap_or_default();
        bytes.extend(serde_json::to_vec(&entry)?);
        bytes.push(b'\n');
        crate::thermal_history::rows(&bytes, |_, _| Ok(()))?;
        let result = if entry.progress == 6 {
            self.files
                .replace_retired(JOURNAL, s.journal.as_deref(), &bytes)
        } else if let Some(scope) = cleanup {
            self.files
                .replace_cleanup(JOURNAL, scope, s.journal.as_deref(), &bytes)
        } else {
            self.files.replace(JOURNAL, s.journal.as_deref(), &bytes)
        };
        if let Err(e) = result {
            s.quarantined = true;
            s.preparation_failed = entry.progress == 0;
            s.intent_append_failed = matches!(entry.progress, 10 | 12 | 14 | 16 | 40 | 42);
            return Err(e);
        }
        s.look = None;
        s.journal = Some(bytes);
        s.last = Some(entry);
        s.appends.record(started.elapsed());
        Ok(())
    }
    /// A digest of every input saved-policy resolution reads: the protected
    /// override and configuration files, the override bytes this storage
    /// accepted, and both temporaries. Resolution is a function of these and
    /// of the class and application, so equal digests resolve equally and an
    /// operation need not parse them again (`FanPermit::authorize`).
    pub(super) fn policy_inputs(&self) -> io::Result<[u8; 32]> {
        use sha2::{Digest, Sha256};
        fn push(digest: &mut Sha256, bytes: Option<&[u8]>) {
            match bytes {
                None => digest.update([0]),
                Some(bytes) => {
                    digest.update([1]);
                    digest.update((bytes.len() as u64).to_le_bytes());
                    digest.update(bytes);
                }
            }
        }
        let mut digest = Sha256::new();
        for name in [
            OVERRIDES,
            configuration::RECOVERY_REQUIRED,
            configuration::PROFILE,
            configuration::PREFERENCES,
            configuration::COMMIT,
        ] {
            push(&mut digest, self.files.read(name)?.as_deref());
        }
        let s = self.state.lock().map_err(|_| denied())?;
        push(&mut digest, s.bytes.as_deref());
        let temporaries = serde_json::to_vec(&(&s.temporary, &s.temporary_fan))?;
        push(&mut digest, Some(&temporaries));
        Ok(digest.finalize().into())
    }
    /// The power profile's own performance and fan mode for class `power`, as
    /// managed `ValidateThermalOverrideCombination` reads them from
    /// `Automation.Profiles` (application profiles take no part), or managed
    /// `ProfileDefaults.CreateSafeDefaults` when no aggregate is stored.
    pub(super) fn profile_thermal(&self, power: i32) -> io::Result<Option<(i32, i32)>> {
        Ok(self
            .power_profile(power)?
            .map(|profile| (profile.performance.0, profile.fans.0)))
    }
    /// The power profile saved for classified class `power`, managed
    /// `ProfileDefaults.CreateSafeDefaults`'s when no aggregate is stored, and
    /// `None` for a class that has no profile.
    fn power_profile(&self, power: i32) -> io::Result<Option<PowerProfile>> {
        let Some(source) = power_source(power) else {
            return Ok(None);
        };
        let set = self.typed_set()?.unwrap_or_else(ProfileSet::safe_defaults);
        Ok(Some(set.for_source(source).clone()))
    }
    /// The power profile's own Custom settings for classified class `power`,
    /// as a performance shortcut that selects Custom reads them
    /// (`Automation.Profiles.ForPowerSource(source).CustomPerformance`), or
    /// managed `ProfileDefaults.CreateSafeDefaults`'s when no aggregate is
    /// stored. `None` is a profile without Custom settings.
    #[cfg(feature = "service-performance-shortcut-v1")]
    pub(super) fn profile_custom_performance(&self, power: i32) -> io::Result<Option<Value>> {
        Ok(self
            .power_profile(power)?
            .and_then(|profile| profile.custom_performance)
            .map(|custom| {
                json!({
                    "cpu": custom.cpu.0,
                    "gpu": custom.gpu.0,
                    "maximumFans": custom.maximum_fans,
                    "gpuClockOffsets": custom.gpu_clock_offsets.map(offsets_value),
                })
            }))
    }
    /// The wire value managed `Automation.Resolve(..).Performance` selects
    /// at classified class `power`, whether or not it names a native
    /// destination: `desired`'s selection, then, when no override applies
    /// and no profile resolution was read, the power profile's preset
    /// (`profile_thermal`, managed `ProfileDefaults.CreateSafeDefaults`'s
    /// when no aggregate is stored).
    /// `profile` is the domain resolution at `power` (`ProfileLayer::at`).
    #[cfg(feature = "service-performance-shortcut-v1")]
    pub(super) fn selected_performance(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<Option<i32>> {
        if let Some(selected) = self.selected(power, profile)? {
            return Ok(Some(selected.value));
        }
        if profile.is_some() {
            return Ok(None);
        }
        Ok(self
            .profile_thermal(power)?
            .map(|(performance, _)| performance))
    }
    /// Whether saved fan intent at class `power` is manual: an unexpired
    /// temporary fan override, then a persistent one, then the resolved
    /// profile's mode, which is the application's fan mode or fan control
    /// mode when its override sets one (`resolve::apply`).
    pub(super) fn desired_manual_fans(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<bool> {
        Ok(self.desired_fan_mode(power, profile)? != FanMode::AUTOMATIC)
    }
    /// The saved fan mode at class `power`, in `desired_manual_fans`'s
    /// order. A temporary override without a numeric mode names no defined
    /// mode, so it is manual with no native recipe.
    pub(super) fn desired_fan_mode(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<FanMode> {
        let undefined = FanMode(-1);
        let s = self.state.lock().map_err(|_| denied())?;
        if let Some(v) = live(&s.temporary_fan, power)
            && !curve_waits(v["mode"].as_i64(), power)
        {
            return Ok(v["mode"]
                .as_i64()
                .and_then(|mode| i32::try_from(mode).ok())
                .map_or(undefined, FanMode));
        }
        if let Some(mode) = s.document["overrides"]["fans"].as_i64()
            && !curve_waits(Some(mode), power)
        {
            return Ok(i32::try_from(mode).map_or(undefined, FanMode));
        }
        drop(s);
        Ok(profile_layer(profile, power).map_or(FanMode::AUTOMATIC, |r| r.profile.fans))
    }
    /// The saved profiles as a status carries them.
    pub(super) fn profiles(&self) -> io::Result<Option<Value>> {
        use openblade_domain::profile_set::{encode, json};
        self.typed_set()?
            .map(|set| {
                serde_json::from_slice(&json::write(&encode::profile_set(&set), false))
                    .map_err(io::Error::other)
            })
            .transpose()
    }
    /// The request id of the latest journal row.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn last_request(&self) -> Option<String> {
        self.state
            .lock()
            .ok()?
            .last
            .as_ref()
            .map(|e| e.request.clone())
    }
    /// What a row of this store's journal takes (`AppendTimes::pace`), `None`
    /// before its first. An owned cleanup charges its rows at it
    /// (`Permit::append_pace`).
    pub(super) fn append_pace(&self) -> Option<Duration> {
        self.state.lock().ok()?.appends.pace()
    }
    pub(super) fn progress(&self) -> Option<u8> {
        self.state.lock().ok()?.last.as_ref().map(|e| e.progress)
    }
    // Every caller, including the shared mutation tests, passes the journal fields individually.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record(
        &self,
        request: &str,
        owner: &str,
        destination: Destination,
        intent: &str,
        requested: &Option<Override>,
        caller_pid: u32,
        session: u32,
        progress: Progress,
        until: Instant,
    ) -> io::Result<()> {
        self.append(
            Row {
                request,
                owner,
                destination,
                intent,
                requested,
                caller_pid,
                session,
            },
            progress,
            None,
            until,
            enters_hyperboost(destination),
        )
    }
    /// `record` for a row of the Service's own cleanup under `scope`
    /// (`hyperboost::cleanup`): the same continuity and settled-tail checks,
    /// journaled under that scope's custody admission
    /// (`Files::replace_cleanup`) in place of the ordinary one.
    ///
    /// A cleanup never rolls the journal over. An ordinary Prepared row
    /// reserves its chain through custody, which seals the active segment
    /// when the chain does not fit, under the ordinary admission a cleanup
    /// does not hold. A cleanup's chain must fit the active segment as it
    /// is; otherwise the row is refused as known capacity, with nothing
    /// written, as the fan handback only ever appends rows its request
    /// reserved.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn record_cleanup(
        &self,
        scope: CleanupScope,
        row: Row<'_>,
        progress: Progress,
    ) -> io::Result<()> {
        // A cleanup reserves nothing, so no time bounds that.
        self.append(row, progress, Some(scope), Instant::now(), false)
    }
    /// `enters` marks a row of a HyperBoost entry, which keeps room for the
    /// session it starts. Every other performance row ends a HyperBoost
    /// ownership once it settles, so it may use `EXIT_RESERVE`.
    fn append(
        &self,
        row: Row<'_>,
        progress: Progress,
        cleanup: Option<CleanupScope>,
        until: Instant,
        enters: bool,
    ) -> io::Result<()> {
        let Row {
            request,
            owner,
            destination,
            intent,
            requested,
            caller_pid,
            session,
        } = row;
        let started = Instant::now();
        let mut s = self.state.lock().map_err(|_| denied())?;
        if s.quarantined || s.refused && !s.exits_owned_hyperboost(destination, requested, progress)
        {
            return Err(denied());
        }
        // The history refuses a performance row while a fan change this
        // Service owns is outstanding (`thermal_history`), so such a row is
        // refused before it is written rather than leaving the journal
        // unreadable. A request's later rows follow its Prepared row, and no
        // fan owner can open in between.
        if progress == Progress::Prepared && fan_owner_outstanding(s.journal.as_deref()) {
            return Err(denied());
        }
        if progress == Progress::KnownNotSubmitted
            && (s.last.as_ref().is_none_or(|e| e.progress != 0)
                || self
                    .files
                    .read("thermal-mutation.journal.pending")?
                    .is_some()
                || self.files.read(JOURNAL)? != s.journal)
        {
            return Err(denied());
        }
        if let Some(prior) = &s.last {
            if prior.request == request {
                if prior.owner != owner
                    || prior.user_sid != self.user_sid
                    || prior.caller_pid != caller_pid
                    || prior.session != session
                    || prior.intent != intent
                    || prior.destination != destination.wire()
                    || !progress_follows(destination.wire(), prior.progress, progress as u8)
                {
                    return Err(denied());
                }
            } else if !settled(prior.progress) || progress != Progress::Prepared {
                return Err(denied());
            }
        } else if progress != Progress::Prepared {
            return Err(denied());
        }
        let entry = Entry {
            tfc: None,
            battery: None,
            fan: None,
            request: request.into(),
            owner: owner.into(),
            user_sid: self.user_sid.clone(),
            caller_pid,
            session,
            requested: requested.clone(),
            destination: destination.wire(),
            intent: intent.into(),
            progress: progress as u8,
            reconciled: None,
        };
        if progress == Progress::Prepared {
            // Reserve the exact request's largest legal branch, its whole chain
            // (0..5, Custom's 0..4, 7..10, 5, or a battery preset's HyperBoost
            // restore chain 0, 80..83, 1..5), with its last row at the width of
            // a Reconciled one, which may close any stop of it. The Prepared
            // row's progress is one digit; each step adds its own extra digits.
            // The 0->6 retirement path is shorter.
            let row = serde_json::to_vec(&entry)?
                .len()
                .checked_add(1)
                .ok_or_else(denied)?;
            let chain = Progress::longest_chain(destination.wire()).ok_or_else(denied)?;
            let extra = |step: &Progress| (*step as u8).to_string().len() - 1;
            let widest = serde_json::to_vec(&entry.widest_row())?.len() + 1;
            if widest > crate::thermal_history::ROW {
                return Err(denied());
            }
            let needed = chain
                .iter()
                .try_fold(widest - row, |total, step| {
                    total.checked_add(row + extra(step))
                })
                .and_then(|n| n.checked_add(s.temporary_capacity))
                .ok_or_else(denied)?;
            // An entry is made from a reading out of HyperBoost, so an
            // ownership the journal still names is over and it may roll that.
            // Beside a live charge nothing rolls: only the exit's room is
            // asked for, so that little is refused.
            let needed = if !enters {
                needed
            } else if s.temporary_capacity == 0 {
                needed.max(HYPERBOOST_ROOM)
            } else {
                needed.checked_add(EXIT_RESERVE).ok_or_else(denied)?
            };
            // A live process-scoped TFC origin and its reserved cancellation
            // must stay together. Performance cannot spend or roll this quota.
            if s.temporary_capacity > 0
                && s.journal
                    .as_deref()
                    .unwrap_or_default()
                    .len()
                    .checked_add(needed)
                    .is_none_or(|n| n > crate::thermal_history::SEGMENT)
            {
                return Err(if enters {
                    crate::thermal_history::capacity_refusal_because(ENTRY_BESIDE_CHARGE)
                } else {
                    crate::thermal_history::capacity_refusal()
                });
            }
            if cleanup.is_some() {
                // No rollover under a cleanup admission (`record_cleanup`).
                if s.journal
                    .as_deref()
                    .unwrap_or_default()
                    .len()
                    .checked_add(needed)
                    .is_none_or(|n| n > crate::thermal_history::SEGMENT)
                {
                    return Err(crate::thermal_history::capacity_refusal());
                }
            } else {
                self.reserve_rows(&mut s, needed, until)?;
            }
        }
        let mut bytes = s.journal.clone().unwrap_or_default();
        bytes.extend(serde_json::to_vec(&entry)?);
        bytes.push(b'\n');
        if bytes.len() > 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "Thermal journal capacity exhausted; no further progress was recorded.",
            ));
        }
        // Settling a Prepared-only row as KnownNotSubmitted is the retirement
        // custody admits without a live lifecycle epoch, as the fan journal
        // does: the low-power gate or a stop that ends the request must not
        // strand its own Prepared row. Every other append keeps the ordinary
        // per-write authorization, or the cleanup scope's for the Service's
        // own cleanup.
        let result = if progress == Progress::KnownNotSubmitted {
            self.files
                .replace_retired(JOURNAL, s.journal.as_deref(), &bytes)
        } else if let Some(scope) = cleanup {
            self.files
                .replace_cleanup(JOURNAL, scope, s.journal.as_deref(), &bytes)
        } else {
            self.files.replace(JOURNAL, s.journal.as_deref(), &bytes)
        };
        if let Err(error) = result {
            s.quarantined = true;
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-profile-triggers-v1"
            ))]
            {
                s.entry_unrecorded = enters && progress == Progress::Confirmed;
            }
            // Only a new Prepared append establishes this local failure cause.
            // Staging or publication may already have left durable bytes.
            // Existing unresolved history cannot reach this append.
            s.preparation_failed = progress == Progress::Prepared;
            // An unsuccessful intent append may already be pending or published.
            // Cached Prepared is not proof that no intent evidence exists.
            s.intent_append_failed = progress.is_intent();
            return Err(error);
        }
        s.look = None;
        s.journal = Some(bytes);
        s.last = Some(entry);
        s.appends.record(started.elapsed());
        Ok(())
    }
}
/// The session that entered the HyperBoost native owns
/// (`Storage::hyperboost_owner`).
#[cfg(all(
    feature = "service-hyperboost-v1",
    feature = "service-profile-triggers-v1"
))]
#[derive(Debug, PartialEq, Eq)]
pub(super) struct HyperBoostOwner {
    pub(super) sid: String,
    pub(super) caller_pid: u32,
    pub(super) session: u32,
    /// The generation that entered: its rows' `owner`, which no other
    /// process writes.
    pub(super) owner: String,
    /// The request of that row, which no other entry has.
    pub(super) request: String,
}
/// The journal fields of one performance row but its progress
/// (`Storage::record`).
pub(super) struct Row<'a> {
    pub(super) request: &'a str,
    pub(super) owner: &'a str,
    pub(super) destination: Destination,
    pub(super) intent: &'a str,
    pub(super) requested: &'a Option<Override>,
    pub(super) caller_pid: u32,
    pub(super) session: u32,
}

/// The saved profiles, or `None` where nothing is stored. It never migrates or
/// writes; with service-profiles-v1 the open has already migrated an older
/// aggregate (`profiles::plan_migration`).
fn saved_profiles(files: &dyn Files) -> io::Result<Option<ProfileSet>> {
    Ok(reader::read(files)?.map(|committed| committed.profiles))
}

/// One absolute executable path in the form managed stores. `GetFullPath`
/// returns a `\\?\` or `\??\` path as written, so its segments are not
/// inspected, and it keeps the `\\.\` device prefix; any other `.` or `..`
/// segment means the path was never normalised.
pub(super) fn valid_application_path(p: &str) -> bool {
    let verbatim = p.starts_with(r"\\?\") || p.starts_with(r"\??\");
    let body = p.strip_prefix(r"\\.\").unwrap_or(p);
    p.encode_utf16().count() <= 32767
        && p.trim() == p
        && p.to_ascii_lowercase().ends_with(".exe")
        && !p.chars().any(char::is_control)
        && (verbatim
            || std::path::Path::new(p).is_absolute()
                && !body
                    .split(['\\', '/'])
                    .any(|part| matches!(part, "." | "..")))
}

// Exact managed FromLegacy defaults; only intent, never firmware confirmation.
pub(super) fn legacy_fan(mode: u8) -> Value {
    let points = |temps: [u8; 6], speeds: [u16; 6]| {
        temps
            .into_iter()
            .zip(speeds)
            .map(|(t, r)| json!({"temperatureCelsius":t,"speedRpm":r}))
            .collect::<Vec<_>>()
    };
    json!({"mode":mode,"fixedSpeedRpm":if mode==3{5400}else{3700},"manualCurve":{"cpu":points([40,50,60,70,80,90],[2000,2100,2600,3400,4400,5400]),"gpu":points([35,45,55,65,75,85],[2000,2100,2700,3600,4500,5400]),"useHigherTemperatureForBoth":true}})
}
/// The settings a fan override saves: the requested ones, or the legacy
/// defaults for its mode, with Maximum at its fixed bound.
fn resolved_fan(value: &crate::service_status::FanOverride, settings: Option<Value>) -> Value {
    let mut s = settings.unwrap_or_else(|| legacy_fan(value.value));
    if value.value == 3 {
        s["fixedSpeedRpm"] = json!(5400);
    }
    s
}
/// Whether a saved fan override of `mode` waits at class `power`: battery
/// runs no ManualCurve (`FanMode::available_on`), so there managed
/// `ProfileAutomationState.Resolve` skips the override, temporary or
/// persistent, and resolves the battery profile's fans. The override stays
/// saved and applies again on external power.
fn curve_waits(mode: Option<i64>, power: i32) -> bool {
    power == BATTERY && mode == Some(FanMode::MANUAL_CURVE.0.into())
}
/// The resolved profile's fan control at class `power`: the application's
/// when its override sets one, its legacy default when the override sets
/// only the mode, and otherwise the power profile's, or the legacy default
/// for the profile's mode (`resolve::apply`), admitted by the domain decoder.
fn profile_fan(power: i32, profile: Option<&Resolution<'_>>) -> io::Result<Option<Value>> {
    let Some(resolution) = profile_layer(profile, power) else {
        return Ok(None);
    };
    let selected = match &resolution.profile.fan_control {
        Some(settings) => fan_settings(settings),
        None => legacy_fan(resolution.profile.fans.0 as u8),
    };
    openblade_domain::fan_history::validate_settings(&selected)?;
    Ok(Some(selected))
}
/// What a fan save leaves, read before it commits (`Storage::plan_fan_save`).
pub(super) struct FanSave {
    /// The saved intent the save replaces is manual.
    pub(super) leaving_manual: bool,
    /// The settings `desired_fan` selects after the save.
    pub(super) settings: Option<Value>,
}
#[cfg(test)]
#[path = "thermal_storage_open_tests.rs"]
mod open_tests;
#[cfg(test)]
#[path = "thermal_storage_resolution_tests.rs"]
mod resolution_tests;
#[cfg(test)]
mod append_time_tests {
    use super::*;

    /// Each of the last four rows can be the quick one that says the journal is
    /// not slow. Four slow ones in a row say it is, whatever came before.
    #[test]
    fn a_cleanup_charges_a_row_at_the_shortest_of_the_last_four() {
        let mut appends = AppendTimes::default();
        assert_eq!(appends.pace(), None);
        for (took, pace) in [
            (300, 300),
            (15, 15),
            (310, 15),
            (320, 15),
            (330, 15),
            (340, 310),
            (20, 20),
        ] {
            appends.record(Duration::from_millis(took));
            assert_eq!(appends.pace(), Some(Duration::from_millis(pace)), "{took}");
        }
    }
}
#[cfg(test)]
mod application_path_tests {
    use super::valid_application_path;

    #[test]
    fn saved_application_paths_are_read_in_the_form_managed_stores() {
        for stored in [
            r"C:\Games\Game.exe",
            r"\\server\share\Game.EXE",
            r"\\server\Game.exe",
            // Managed stores these as written.
            r"\\?\C:\Games\..\Game.exe",
            r"\\?\C:\Games\.\Game.exe",
            r"\\?\C:\Games\\Game.exe",
            r"\\?\UNC\server\share\Game.exe",
            r"\??\C:\Games\..\Game.exe",
            // A device root is a prefix, not a current-directory segment.
            r"\\.\C:\Game.exe",
            r"\\.\Game.exe",
        ] {
            assert!(valid_application_path(stored), "{stored}");
        }
        for refused in [
            r"C:\Games\..\Game.exe",
            r"C:\Games\.\Game.exe",
            r"\\.\C:\Games\..\Game.exe",
            r"\\.\C:\Games\.\Game.exe",
            r"\\server\share\..\Game.exe",
            r"Games\Game.exe",
            r"C:Game.exe",
            r"\Games\Game.exe",
            r"C:\Games\Game.txt",
            r"\\?\C:\Games\Game.txt",
            " C:\\Games\\Game.exe",
            "C:\\Games\\Ga\u{1}me.exe",
        ] {
            assert!(!valid_application_path(refused), "{refused}");
        }
    }
}
#[cfg(test)]
mod release_read_tests {
    use super::*;
    #[test]
    fn tfc_release_only_exact_read_operations_tag_retryable_errors() {
        for code in [2, 5, 32, 33, 742, 995, 1117] {
            let open = release_open_error(io::Error::from_raw_os_error(code));
            let read = release_bytes_error(io::Error::from_raw_os_error(code));
            assert_eq!(
                is_release_read_unavailable(&open),
                code == 32 || code == 742
            );
            assert_eq!(is_release_read_unavailable(&read), code == 33);
            assert!(
                !is_release_read_unavailable(&io::Error::from_raw_os_error(code)),
                "aggregate errors are never tagged by number"
            );
        }
        let tagged = release_open_error(io::Error::from_raw_os_error(32));
        assert_eq!(
            tagged
                .get_ref()
                .unwrap()
                .downcast_ref::<ReleaseReadUnavailable>()
                .unwrap()
                .0
                .raw_os_error(),
            Some(32)
        );
        assert!(is_release_deferred(
            &ReleaseDeferred::unreadable(tagged).into_error()
        ));
        assert!(!is_release_deferred(&io::Error::other("unclassified")));
    }
}
