//! Managed's HyperBoost ownership journal, read-only. The convergence loop
//! and owned HyperBoost (`hyperboost`) both read it: managed owns its
//! recovery (`ReconcileUnexpectedExitAsync`), and native writes nothing on
//! its behalf, so native refuses a write while the journal is pending.
#[cfg(feature = "service-diagnostics-export-v1")]
use crate::diagnostic_export::json::Json as Export;
use openblade_domain::profile_set::{
    FanMode, decode,
    json::{self, Json},
};
use openblade_domain::thermal_convergence as ledger;
#[cfg(feature = "service-diagnostics-export-v1")]
use sha2::{Digest, Sha256};
use std::{io, sync::Arc};

/// Reads managed's HyperBoost ownership journal: its bytes, `None` when the
/// file is absent.
pub(in super::super) type Journal = Arc<dyn Fn() -> io::Result<Option<Vec<u8>>> + Send + Sync>;

/// Managed `HyperBoostOwnershipJournalState.Relinquished`.
pub(super) const RELINQUISHED: i64 = 3;
/// Managed `HyperBoostOwnershipJournalState.RestorePending`.
#[cfg(feature = "service-hyperboost-v1")]
pub(super) const RESTORE_PENDING: i64 = 2;
/// Managed `PerformancePreset.Custom` and its last value, `Creator`.
const CUSTOM_PRESET: i64 = 5;
const PRESETS: i64 = 9;
/// The members of managed `HyperBoostOwnershipJournalDocument`, as its
/// serializer writes them.
const MEMBERS: [&str; 15] = [
    "schemaVersion",
    "state",
    "baseMode",
    "updatedAtUtc",
    "requiresCoolingPad",
    "restorePerformance",
    "restoreCustomPerformance",
    "restoreGpuClockTuning",
    "restoreFanControl",
    "recoveryBaseline",
    "restoreRetryDisposition",
    "restoreRetryTarget",
    "transitionId",
    "restorePowerSource",
    "restoreUsesCurrentPowerDestination",
];

/// Managed `IsSafeMaintainHyperBoostJournalBaseline` over the journal's
/// bytes: absent, or a document managed's store reads
/// (`HyperBoostOwnershipJournalStore.LoadAsync`) as a recognized schema that
/// `IsWellFormed` admits, whose state is Relinquished.
///
/// It fails closed: a document native cannot read exactly as managed does
/// blocks, even where managed would read it. Managed's `JsonSerializerDefaults.Web`
/// reader matches names in any case, takes the last of duplicate members,
/// ignores unknown members and reads numbers from strings. Native accepts only
/// what managed writes: the camelCase members, each once, JSON numbers for the
/// document's own numbers and enums, and the update time as a full timestamp
/// with its offset (`timestamp`). Every member is type-checked whatever the
/// schema, since managed binds each one before it ignores any. The restore
/// intent's settings records are bound as stored profiles bind them
/// (`profile_set::decode`), which refuses their unknown members but reads
/// their integers through `Json::web_integer`, so a number in a string is
/// accepted there, as managed's `AllowReadingFromString` reads it. Every
/// object's names are exact and distinct (`json::parse` refuses a
/// duplicate), so no two of them are one member to managed's
/// case-insensitive reader. A recovery baseline is refused in every schema:
/// only a RestorePending journal may carry one. A Turbo base, which managed
/// admits, is refused as before: no native model enters HyperBoost from it.
pub(super) fn journal_safe(bytes: Option<&[u8]>) -> bool {
    let Some(bytes) = bytes else {
        return true;
    };
    json::parse(bytes).is_ok_and(|document| relinquished(&document).is_some())
}

/// The state a journal document names: managed's own members, each once,
/// and one of its four `HyperBoostOwnershipJournalState` values. `None` for
/// anything else, which managed's store reads as invalid.
///
/// It reads the state only. Managed also calls a document invalid when
/// `IsWellFormed` rejects it; native reads only a Relinquished document
/// exactly as managed does (`relinquished`), so a document of another state
/// that managed would call invalid still names its state here. That answer
/// admits nothing: `journal_safe` alone admits a HyperBoost write.
#[cfg(feature = "service-hyperboost-v1")]
pub(super) fn state(bytes: &[u8]) -> Option<i64> {
    let document = json::parse(bytes).ok()?;
    document
        .members()?
        .iter()
        .all(|(name, _)| MEMBERS.contains(&name.as_str()))
        .then_some(())?;
    document.member("state")?.integer(0, RELINQUISHED)
}

/// Managed `CreateHyperBoostOwnershipJournalDiagnostics` over the journal's
/// bytes, without a restore intent: the journal names no owner, and the
/// intent holds one user's saved settings, which no other user's export may
/// carry. A journal that cannot be read, or whose state does not parse, is
/// invalid. `valid` is `journal_safe` for a Relinquished document and null
/// for another state, which native does not check as managed does.
#[cfg(feature = "service-diagnostics-export-v1")]
pub(super) fn export(read: io::Result<Option<Vec<u8>>>) -> Export {
    use Export as Value;
    let invalid = || {
        let Value::Object(mut members) = crate::diagnostic_export::missing_ownership() else {
            return Value::Null;
        };
        for (name, value) in &mut members {
            match name.as_str() {
                "exists" => *value = Value::Bool(true),
                "valid" => *value = Value::Bool(false),
                _ => {}
            }
        }
        Value::Object(members)
    };
    let bytes = match read {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return crate::diagnostic_export::missing_ownership(),
        Err(_) => return invalid(),
    };
    let Ok(document) = json::parse(&bytes) else {
        return invalid();
    };
    let known = document.members().is_some_and(|members| {
        members
            .iter()
            .all(|(name, _)| MEMBERS.contains(&name.as_str()))
    });
    let get = |name: &str| document.member(name);
    let number = |name: &str| get(name).and_then(|v| v.integer(i32::MIN.into(), i32::MAX.into()));
    // A member managed serializes as its enum name; absent is the first.
    let named = |name: &str, names: &[&'static str]| {
        let index = match get(name) {
            None => 0,
            Some(_) => usize::try_from(number(name)?).ok()?,
        };
        names.get(index).copied()
    };
    let states = [
        "EnablePending",
        "OwnedConfirmed",
        "RestorePending",
        "Relinquished",
    ];
    let state = number("state").and_then(|state| {
        let state = usize::try_from(state).ok()?;
        states.get(state).copied()
    });
    let retry = named(
        "restoreRetryDisposition",
        &["None", "DeferredPreSubmission"],
    );
    let target = named(
        "restoreRetryTarget",
        &["None", "ExactJournalIntent", "CurrentPowerDestination"],
    );
    let (true, Some(state), Some(base), Some(retry), Some(target)) =
        (known, state, number("baseMode"), retry, target)
    else {
        return invalid();
    };
    let valid = if state == states[3] {
        Value::Bool(journal_safe(Some(&bytes)))
    } else {
        Value::Null
    };
    let sha256: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    Value::object([
        ("exists", Value::Bool(true)),
        ("valid", valid),
        ("state", Value::str(state)),
        ("baseMode", Value::Int(base)),
        (
            "requiresCoolingPad",
            get("requiresCoolingPad")
                .and_then(Json::boolean)
                .map_or(Value::Null, Value::Bool),
        ),
        ("restoreIntent", Value::Null),
        ("sha256", Value::str(sha256)),
        ("restoreRetryDisposition", Value::str(retry)),
        ("restoreRetryTarget", Value::str(target)),
        (
            "transitionId",
            get("transitionId")
                .and_then(Json::text)
                .filter(|id| ledger::Guid::parse(id).is_some())
                .map_or(Value::Null, Value::str),
        ),
    ])
}

/// `Some` for a recognized, well-formed Relinquished document.
fn relinquished(document: &Json) -> Option<()> {
    let members = document.members()?;
    if !members
        .iter()
        .all(|(name, _)| MEMBERS.contains(&name.as_str()))
    {
        return None;
    }
    let get = |name: &str| document.member(name);
    // A nullable member: absent or `null` is None, anything else is read.
    fn nullable<'a, T>(
        value: Option<&'a Json>,
        read: impl FnOnce(&'a Json) -> Option<T>,
    ) -> Option<Option<T>> {
        match value {
            None | Some(Json::Null) => Some(None),
            Some(value) => read(value).map(Some),
        }
    }
    let int = |value: &Json| value.integer(i32::MIN.into(), i32::MAX.into());
    let nullable_int = |name: &str| nullable(get(name), int);
    // The constructor's required parameters, which bind no `null`.
    let schema = int(get("schemaVersion")?)?;
    let state = int(get("state")?)?;
    let base = int(get("baseMode")?)?;
    if !timestamp(get("updatedAtUtc")?.text()?) {
        return None;
    }
    let requires_pad = nullable(get("requiresCoolingPad"), Json::boolean)?;
    let restore_performance = nullable_int("restorePerformance")?;
    let custom = nullable(get("restoreCustomPerformance"), |value| {
        decode::custom_performance(value).ok()
    })?;
    // `GpuClockTuningSettings.IsWellFormed` needs its offsets.
    nullable(get("restoreGpuClockTuning"), |value| {
        decode::gpu_clock_tuning(value)
            .ok()
            .filter(|tuning| tuning.offsets.is_some())
    })?;
    let fan_control = nullable(get("restoreFanControl"), |value| {
        decode::fan_control(value).ok()
    })?;
    let disposition = nullable_int("restoreRetryDisposition")?;
    let target = nullable_int("restoreRetryTarget")?;
    let transition = nullable(get("transitionId"), |value| {
        value.text().and_then(ledger::Guid::parse)
    })?;
    let power_source = nullable_int("restorePowerSource")?;
    // An init-only `bool`: its default when absent, never `null`.
    get("restoreUsesCurrentPowerDestination").map_or(Some(false), Json::boolean)?;
    if get("recoveryBaseline").is_some_and(|value| !value.is_null()) {
        return None;
    }
    let recognized = match schema {
        1 => requires_pad.is_none(),
        2 => requires_pad.is_some(),
        3..=8 => requires_pad.is_some() && restore_performance.is_some() && fan_control.is_some(),
        _ => false,
    };
    // Managed `HyperBoostRestoreIntent`: a legacy schema restores its base
    // mode with Automatic fans.
    let (performance, custom, fan_mode) = if schema >= 3 {
        (restore_performance?, custom, fan_control?.mode)
    } else {
        (base, None, FanMode::AUTOMATIC)
    };
    let restore = (0..=PRESETS).contains(&performance)
        && (performance == CUSTOM_PRESET) == custom.is_some()
        && fan_mode.is_defined();
    let base = match base {
        0..=2 => true,
        CUSTOM_PRESET => custom.is_some(),
        _ => false,
    };
    // Managed reads each later member only from the schema that added it:
    // the power source the restore is bound to, no retry, and a transition
    // ID that is not empty.
    let since = |added: i64, value: Option<i64>| if schema >= added { value } else { None };
    let power = schema != 8 || matches!(power_source, Some(0..=2));
    let retry = since(5, disposition).is_none_or(|value| value == 0)
        && since(6, target).is_none_or(|value| value == 0);
    let transition = schema < 7 || transition.is_none_or(|id| id != ledger::Guid::EMPTY);
    (recognized && state == RELINQUISHED && base && restore && power && retry && transition)
        .then_some(())
}

/// The update time as managed writes a `DateTimeOffset`:
/// `yyyy-MM-ddTHH:mm:ss`, an optional fraction of one to seven digits, and
/// `Z` or a `+hh:mm`/`-hh:mm` offset of at most 14 hours. Managed also reads
/// a date alone, a time without seconds or offset and longer fractions;
/// native refuses them. The first and last calendar days are refused too:
/// managed's `default` (`IsWellFormed`) and every time whose UTC instant
/// leaves `DateTimeOffset`'s range lie on them.
fn timestamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    let number = |range: std::ops::Range<usize>| -> Option<u32> {
        let digits = bytes.get(range)?;
        digits
            .iter()
            .all(u8::is_ascii_digit)
            .then(|| digits.iter().fold(0, |n, d| n * 10 + u32::from(d - b'0')))
    };
    let at = |index: usize, byte: u8| bytes.get(index) == Some(&byte);
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (
        number(0..4),
        number(5..7),
        number(8..10),
        number(11..13),
        number(14..16),
        number(17..19),
    ) else {
        return false;
    };
    if !(at(4, b'-') && at(7, b'-') && at(10, b'T') && at(13, b':') && at(16, b':')) {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    let mut rest = &bytes[19..];
    if let Some(fraction) = rest.strip_prefix(b".") {
        let digits = fraction.iter().take_while(|b| b.is_ascii_digit()).count();
        if !(1..=7).contains(&digits) {
            return false;
        }
        rest = &fraction[digits..];
    }
    let offset = match rest {
        b"Z" => true,
        [b'+' | b'-', h1, h2, b':', m1, m2] => {
            let two = |a: u8, b: u8| {
                (a.is_ascii_digit() && b.is_ascii_digit())
                    .then(|| u32::from(a - b'0') * 10 + u32::from(b - b'0'))
            };
            matches!(
                (two(*h1, *h2), two(*m1, *m2)),
                (Some(h), Some(m)) if m < 60 && h * 60 + m <= 14 * 60
            )
        }
        _ => false,
    };
    offset
        && (1..=9999).contains(&year)
        && (1..=days).contains(&day)
        && hour < 24
        && minute < 60
        && second < 60
        && !(year == 1 && month == 1 && day == 1)
        && !(year == 9999 && month == 12 && day == 31)
}

/// Reads managed's HyperBoost ownership journal,
/// `ProgramData\OpenBlade\hyperboost-ownership.json`, read-only through the
/// protected path checks every machine record is read with. `None` when the
/// file does not exist in the verified directory.
#[cfg(not(test))]
// Its readers are the HyperBoost probes the lifecycle triggers compose and
// the convergence loop.
#[cfg_attr(
    not(any(
        feature = "service-profile-triggers-v1",
        feature = "service-thermal-convergence-v1"
    )),
    allow(dead_code)
)]
pub(super) fn read() -> io::Result<Option<Vec<u8>>> {
    use crate::windows_protected_path::{self as paths, Policy};
    use std::{ffi::OsStr, io::Read};
    use windows_sys::{
        Wdk::Storage::FileSystem::{FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT},
        Win32::Storage::FileSystem::{FILE_GENERIC_READ, FILE_SHARE_READ},
    };
    let path = crate::service_install_identity::known_folder(
        &windows_sys::Win32::UI::Shell::FOLDERID_ProgramData,
    )?
    .join("OpenBlade");
    let (root, ancestors, _) = paths::pin_root(&path)?;
    paths::require_ntfs(&root)?;
    paths::verify_security(&root, Policy::ROOT)?;
    for (i, parent) in ancestors.iter().enumerate() {
        paths::verify_security(
            parent,
            if i + 1 == ancestors.len() {
                Policy::PROGRAM_DATA
            } else {
                Policy::ANCESTOR
            },
        )?;
    }
    let mut file = match paths::open_relative(
        &root,
        OsStr::new("hyperboost-ownership.json"),
        FILE_GENERIC_READ,
        FILE_SHARE_READ,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    ) {
        Ok(file) => file,
        Err(error) if paths::missing_leaf(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    paths::check_regular_file(&file)?;
    paths::verify_security(&file, Policy::Record)?;
    if file.metadata()?.len() > 65536 {
        return Err(paths::denied("the HyperBoost journal is too large"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

#[cfg(all(test, feature = "service-diagnostics-export-v1"))]
mod export_tests {
    use super::*;

    fn entry(read: io::Result<Option<Vec<u8>>>) -> serde_json::Value {
        serde_json::from_str(&export(read).write(false)).unwrap()
    }

    #[test]
    fn the_export_entry_names_the_journal_without_its_restore_intent() {
        use serde_json::{Value, json};
        let document = |state: i64| {
            serde_json::to_vec(&json!({
                "schemaVersion": 2, "state": state, "baseMode": 1,
                "updatedAtUtc": "2026-12-23T01:02:03Z", "requiresCoolingPad": false,
                "restorePerformance": 4,
                "restoreRetryTarget": 1,
                "transitionId": "11111111-2222-4333-8444-555555555555",
            }))
            .unwrap()
        };
        let bytes = document(RELINQUISHED);
        let sha: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect();
        assert_eq!(
            entry(Ok(Some(bytes))),
            json!({
                "exists": true, "valid": true, "state": "Relinquished", "baseMode": 1,
                "requiresCoolingPad": false, "restoreIntent": null, "sha256": sha,
                "restoreRetryDisposition": "None", "restoreRetryTarget": "ExactJournalIntent",
                "transitionId": "11111111-2222-4333-8444-555555555555",
            })
        );
        let pending = entry(Ok(Some(document(2))));
        assert_eq!(pending["state"], "RestorePending");
        assert_eq!(pending["valid"], Value::Null);
        assert_eq!(pending["restoreIntent"], Value::Null);
        let missing = entry(Ok(None));
        assert_eq!(missing["exists"], false);
        assert_eq!(missing["valid"], true);
        for read in [
            Ok(Some(document(4))),
            Ok(Some(b"not json".to_vec())),
            Err(io::ErrorKind::PermissionDenied.into()),
        ] {
            let invalid = entry(read);
            assert_eq!(invalid["exists"], true);
            assert_eq!(invalid["valid"], false);
            assert_eq!(invalid["state"], Value::Null);
            assert_eq!(invalid["sha256"], Value::Null);
        }
    }
}
