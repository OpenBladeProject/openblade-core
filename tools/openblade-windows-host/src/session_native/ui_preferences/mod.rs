//! `preferences.json` read the way the managed Session Agent and Tray bind
//! it, shared by the THX integration, the function row, the special keys and
//! SnapTap.
//!
//! Managed reads the file two ways, and each native reader follows the one
//! its managed counterpart uses:
//! - [`Read::Preferences`] is `UiPreferenceStore.LoadAsync`, which the THX
//!   controller reads. Any member of the whole `UiPreferences` record that
//!   does not bind returns the defaults.
//! - [`Read::Input`] is `SpecialKeyBindingSource` reading
//!   `LoadInputPreferencesAsync`: the five `UiInputPreferences` members, and
//!   the bindings normalized. A failure keeps the last values read, and the
//!   THX coordinator, the function row, the special keys and SnapTap follow
//!   it.
//!
//! The record's members, types and converters are the schema
//! `UiPreferenceNativeSchemaTests` records from the managed serializer
//! options (`schema.json`), so a changed record fails that test until the
//! schema is regenerated. The custom converters, `JsonStringEnumConverter`,
//! number, date and string reading are ported by hand. The vectors
//! `UiPreferenceNativeVectorTests` records from both managed reads pin them
//! (`tests/data/ui-preference-vectors.json`). The one known difference is a
//! date without an offset within 14 hours of either end of the `DateTime`
//! range, which reads here as malformed (see `dates`).
mod dates;
#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-windows-v1"
))]
mod input;
mod json;
mod scalars;
mod schema;
mod validate;

#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-windows-v1"
))]
pub(in crate::session_native) use input::{KeyboardBackend, PolledPreference, keyboard_backend};
pub(in crate::session_native) use json::{Decoded, Json};
use scalars::int32_number;
use schema::Schema;
use validate::Validator;

/// Managed `UiPreferenceStore.MaximumFileSizeBytes`.
pub(in crate::session_native) const MAXIMUM_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_native) enum Read {
    // Only the THX controller reads the whole record.
    #[cfg_attr(not(feature = "agent-thx-audio-v1"), allow(dead_code))]
    Preferences,
    Input,
}

#[derive(Debug, Eq, PartialEq)]
pub(in crate::session_native) struct Unreadable;

/// The root object of a preference file's content that binds as `read`
/// binds it. `None` is a missing file, which binds as an empty object: every
/// member at its default.
pub(in crate::session_native) fn bind(
    content: Option<&[u8]>,
    read: Read,
) -> Result<Preferences<'_>, Unreadable> {
    let Some(mut bytes) = content else {
        return Ok(Preferences {
            root: Json::Object(Vec::new()),
        });
    };
    if bytes.len() as u64 > MAXIMUM_BYTES {
        return Err(Unreadable);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        bytes = rest;
    }
    let schema = Schema::get().ok_or(Unreadable)?;
    let root = json::parse(bytes).map_err(|_| Unreadable)?;
    let bound = match read {
        Read::Preferences => binds_preferences(schema, &root),
        Read::Input => binds_input(schema, &root),
    };
    bound.then_some(Preferences { root }).ok_or(Unreadable)
}

/// A bound preference object.
pub(in crate::session_native) struct Preferences<'a> {
    root: Json<'a>,
}

impl<'a> Preferences<'a> {
    /// The member managed binds for `name`: the last one whose name matches
    /// it ignoring ordinal case.
    pub(in crate::session_native) fn member(&self, name: &str) -> Option<&Json<'a>> {
        self.root.member(name)
    }

    /// Whether the boolean member `name` is `true`.
    #[cfg_attr(not(feature = "agent-thx-audio-v1"), allow(dead_code))]
    pub(in crate::session_native) fn enabled(&self, name: &str) -> bool {
        matches!(self.member(name), Some(Json::Bool(true)))
    }
}

/// The value `JsonStringEnumConverter` binds a bound member of the managed
/// enum `name` to, such as `SpecialKeySlot`: an integer, or names combined.
#[cfg_attr(not(feature = "agent-special-keys-v1"), allow(dead_code))]
pub(in crate::session_native) fn enum_value(name: &str, value: &Json<'_>) -> Option<i32> {
    let schema = Schema::get()?;
    let validator = Validator {
        schema,
        lossy: false,
    };
    validator.enum_value(schema.enumeration(name)?, value)
}

/// `LoadAsync`. Before binding it reads every root member's name and, in each
/// `trayDashboard` object, every member's name and each `schemaVersion`,
/// which must be a number, and those reads throw on what binding forgives.
/// A dashboard schema version above the current one is a future dashboard:
/// the record is written again with each `trayDashboard` member replaced by
/// just that version, and the rewrite is what binds.
fn binds_preferences(schema: &Schema, root: &Json<'_>) -> bool {
    let Json::Object(members) = root else {
        // `null` deserializes to no record, and anything else throws.
        return false;
    };
    let mut future = false;
    for (name, value) in members {
        let Decoded::Text(name) = name.decode() else {
            return false;
        };
        if future || !same_name(&name, "trayDashboard") {
            continue;
        }
        let Json::Object(dashboard) = value else {
            continue;
        };
        for (name, value) in dashboard {
            let Decoded::Text(name) = name.decode() else {
                return false;
            };
            if !same_name(&name, "schemaVersion") {
                continue;
            }
            // `JsonElement.TryGetInt32` throws on anything but a number.
            let Json::Number(number) = value else {
                return false;
            };
            if int32_number(number).is_some_and(|version| version > schema.dashboard_version) {
                future = true;
                break;
            }
        }
    }
    if !future {
        return Validator {
            schema,
            lossy: false,
        }
        .object(schema.preferences, root);
    }

    // The rewrite reads every other value and replaces invalid UTF-8, but a
    // lone surrogate escape throws. The placeholder dashboards always bind.
    let others = members
        .iter()
        .filter(|(name, _)| !name.matches("trayDashboard"));
    if others.clone().any(|(_, value)| value.has_lone_surrogate()) {
        return false;
    }
    Validator {
        schema,
        lossy: true,
    }
    .members(schema.preferences, others)
}

/// `LoadInputPreferencesAsync` and the source's normalization, which throws
/// on a `null` binding.
fn binds_input(schema: &Schema, root: &Json<'_>) -> bool {
    let validator = Validator {
        schema,
        lossy: false,
    };
    if !validator.object(schema.input, root) {
        return false;
    }
    !matches!(
        root.member("specialKeyBindings"),
        Some(Json::Array(elements)) if elements.iter().any(|element| matches!(element, Json::Null))
    )
}

fn same_name(name: &str, expected: &str) -> bool {
    openblade_domain::ordinal_case::same_ordinal_ignoring_case(name, expected)
}

#[cfg(test)]
pub(in crate::session_native) mod tests;
