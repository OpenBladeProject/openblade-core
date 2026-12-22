//! The per-user special-key bindings: managed `SpecialKeyBindingSource`
//! reading `UiPreferenceStore.LoadInputPreferencesAsync` through the shared
//! preference read (`ui_preferences`, `Read::Input`), and
//! `SpecialKeyBindingDefaults` normalizing what it read.
//!
//! Matching managed:
//! - A missing file is the `UiInputPreferences` default, every slot Default,
//!   and so is a file without the member or with `null` for it.
//! - Every input member must bind, or the whole read fails; members match
//!   ignoring ordinal case, and of repeated members the last one stands.
//! - An element is a slot and an action. A slot or kind is read by
//!   `JsonStringEnumConverter`: an integer, or names. An undefined slot is
//!   skipped, an undefined kind is Default, and the first element of a slot
//!   wins. A missing slot is M1, a missing or `null` action is Default, and a
//!   missing kind is Default. A `null` element fails the read.
//! - `Normalize`: the value is trimmed, empty is none, and it is cut to 250
//!   (TypeText) or 2048 UTF-16 units.
//!
//! Deliberate differences:
//! - A value cut inside a surrogate pair drops the half pair.
//! - A website address is admitted by a fixed rule (see `is_web_address`), not
//!   by .NET `Uri.TryCreate`, for the addresses the vectors pin.
use openblade_domain::special_keys::{ActionKind, SLOT_COUNT, Slot, parse_shortcut};

pub(super) use crate::session_native::ui_preferences::MAXIMUM_BYTES;
use crate::session_native::ui_preferences::{Decoded, Json, Read, bind, enum_value};

const MEMBER: &str = "specialKeyBindings";
/// Managed `SpecialKeyBindingDefaults.MaximumTextLength` and `MaximumTargetLength`.
const MAXIMUM_TEXT: usize = 250;
const MAXIMUM_TARGET: usize = 2048;

/// Managed `SpecialKeyAction`, normalized.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Action {
    pub(super) kind: ActionKind,
    pub(super) value: Option<String>,
}

impl Action {
    pub(super) const DEFAULT: Self = Self {
        kind: ActionKind::Default,
        value: None,
    };

    /// Managed `SpecialKeyBindingDefaults.Normalize`.
    pub(super) fn normalized(kind: ActionKind, value: Option<&str>) -> Self {
        let value = value.map(trim).filter(|value| !value.is_empty());
        let maximum = if kind == ActionKind::TypeText {
            MAXIMUM_TEXT
        } else {
            MAXIMUM_TARGET
        };
        Self {
            kind,
            value: value.map(|value| cut(value, maximum).to_owned()),
        }
    }

    /// Managed `OverridesDefaultBehavior`: the action replaces the key's
    /// default and its value, if it needs one, is valid.
    pub(super) fn overrides_default(&self) -> bool {
        self.kind != ActionKind::Default && self.valid()
    }

    /// Managed `GetValidationMessage` is empty.
    fn valid(&self) -> bool {
        let value = self.value.as_deref();
        if self.kind.requires_value() && value.is_none() {
            return false;
        }
        match (self.kind, value) {
            (ActionKind::KeyboardShortcut, value) => parse_shortcut(value.unwrap_or("")).is_ok(),
            (ActionKind::OpenWebsite, value) => value.is_some_and(is_web_address),
            _ => true,
        }
    }
}

/// .NET `string.Trim()`.
fn trim(text: &str) -> &str {
    text.trim_matches(char::is_whitespace)
}

/// The first `maximum` UTF-16 units of `text`; a cut inside a surrogate pair
/// drops the half pair.
fn cut(text: &str, maximum: usize) -> &str {
    let mut units = 0;
    for (index, character) in text.char_indices() {
        units += character.len_utf16();
        if units > maximum {
            return &text[..index];
        }
    }
    text
}

/// `Uri.TryCreate(value, UriKind.Absolute)` with an `http` or `https` scheme,
/// for the addresses the vectors record: the scheme, two slashes (a backslash
/// counts as one), and an authority whose host is a bracketed address or
/// dotted labels of letters, digits, `-` and `_` (any non-ASCII character
/// too), with no empty label, and an optional port of at most 65535. A path,
/// query or fragment is not checked.
pub(super) fn is_web_address(value: &str) -> bool {
    let Some((scheme, rest)) = value.split_once(':') else {
        return false;
    };
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return false;
    }
    let slashes = |c: char| c == '/' || c == char::from(0x5C);
    let Some(rest) = rest
        .strip_prefix(slashes)
        .and_then(|rest| rest.strip_prefix(slashes))
    else {
        return false;
    };
    let authority = rest
        .split(['/', char::from(0x5C), '?', '#'])
        .next()
        .unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let (host, port) = if let Some(bracketed) = host_port.strip_prefix('[') {
        let Some((address, after)) = bracketed.split_once(']') else {
            return false;
        };
        let port = match after.strip_prefix(':') {
            Some(port) => Some(port),
            None if after.is_empty() => None,
            None => return false,
        };
        (address, port)
    } else {
        match host_port.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        }
    };
    if port.is_some_and(|port| {
        !port.is_empty()
            && (!port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().is_err())
    }) {
        return false;
    }
    if host_port.starts_with('[') {
        return !host.is_empty();
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    !name.is_empty()
        && name.split('.').all(|label| {
            !label.is_empty()
                && label
                    .chars()
                    .all(|c| !c.is_ascii() || c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

/// The five normalized actions, by slot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Bindings([Action; SLOT_COUNT]);

impl Default for Bindings {
    fn default() -> Self {
        Self([const { Action::DEFAULT }; SLOT_COUNT])
    }
}

impl Bindings {
    pub(super) fn action(&self, slot: Slot) -> &Action {
        &self.0[slot.index()]
    }

    /// Managed `ShouldHandleInDriverMode(slot, action)` for every slot, as a
    /// `SpecialKeySlotSet`: Default M3 and M5 keep the laptop's own behavior
    /// the firmware stops providing in Driver mode, and every valid custom
    /// action replaces the key.
    pub(super) fn driver_mode_slots(&self) -> u8 {
        Slot::ALL
            .into_iter()
            .filter(|&slot| {
                let action = self.action(slot);
                (matches!(slot, Slot::M3 | Slot::M5) && action.kind == ActionKind::Default)
                    || action.overrides_default()
            })
            .fold(0, |slots, slot| slots | slot.flag())
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Unreadable;

/// The bindings a preference file holds. `None` is a file that does not exist.
pub(super) fn parse(content: Option<&[u8]>) -> Result<Bindings, Unreadable> {
    let preferences = bind(content, Read::Input).map_err(|_| Unreadable)?;
    match preferences.member(MEMBER) {
        None | Some(Json::Null) => Ok(Bindings::default()),
        Some(Json::Array(elements)) => bindings_of(elements),
        Some(_) => Err(Unreadable),
    }
}

/// Bound elements; a value the bind refused is unreadable here too.
fn bindings_of(elements: &[Json<'_>]) -> Result<Bindings, Unreadable> {
    let mut bindings = Bindings::default();
    let mut seen = [false; SLOT_COUNT];
    for element in elements {
        if !matches!(element, Json::Object(_)) {
            return Err(Unreadable);
        }
        let slot = match element.member("slot") {
            None => Some(Slot::M1),
            Some(value) => slot_of(enum_value("SpecialKeySlot", value).ok_or(Unreadable)?),
        };
        let action = match element.member("action") {
            None | Some(Json::Null) => Action::DEFAULT,
            Some(action @ Json::Object(_)) => action_of(action)?,
            Some(_) => return Err(Unreadable),
        };
        if let Some(slot) = slot
            && !std::mem::replace(&mut seen[slot.index()], true)
        {
            bindings.0[slot.index()] = action;
        }
    }
    Ok(bindings)
}

fn action_of(action: &Json<'_>) -> Result<Action, Unreadable> {
    let kind = match action.member("kind") {
        None => Some(ActionKind::Default),
        Some(value) => kind_of(enum_value("SpecialKeyActionKind", value).ok_or(Unreadable)?),
    };
    let value = match action.member("value") {
        None | Some(Json::Null) => None,
        Some(Json::String(text)) => match text.decode() {
            Decoded::Text(text) => Some(text),
            _ => return Err(Unreadable),
        },
        Some(_) => return Err(Unreadable),
    };
    Ok(match kind {
        Some(kind) => Action::normalized(kind, value.as_deref()),
        None => Action::DEFAULT,
    })
}

fn slot_of(value: i32) -> Option<Slot> {
    usize::try_from(value)
        .ok()
        .and_then(|index| Slot::ALL.get(index))
        .copied()
}

fn kind_of(value: i32) -> Option<ActionKind> {
    usize::try_from(value)
        .ok()
        .and_then(|index| ActionKind::ALL.get(index))
        .copied()
}

#[cfg(test)]
mod tests;
