//! Managed `SessionAudioRequestDispatcher.ReadBaseAudioDiagnostics`: the
//! snapshot becomes the bounded, identity-free `baseAudio` proof. The root's
//! instance identity, the host's sensitive tokens (`DiagnosticText.Redact`
//! with `UserModeDiagnosticTextRedactor`'s defaults) and every device
//! instance identifier are removed, control characters become spaces, and the
//! detail is cut to 1024 UTF-16 units.
//!
//! The device-identifier pattern
//! `\b(?:PCI|HDAUDIO|INTELAUDIO|SOUNDWIRE|USB|SDCA|SWD|SWC)\\[^\s|,]+`
//! (ignoring case, invariant culture) is matched by hand. Its names are
//! ASCII and .NET pairs none of their letters with another character, so
//! ASCII case-insensitive matching is exact. `\b` uses .NET's word class:
//! letters, decimal digits, connector punctuation, nonspacing marks, and the
//! zero-width joiner and non-joiner. Rust has no general-category query, so
//! letters and digits are `char::is_alphanumeric` (which also counts letter
//! numbers, other numbers and a few spacing marks) and the nonspacing marks
//! are the combining diacritical block; [`super`] lists this approximation.
use super::{Failure, Snapshot};
use openblade_domain::ordinal_case::strip_prefix_ordinal_ignoring_case;
use serde::Serialize;

// Shared with the diagnostic export, which also uses its plan; the file
// allows its own dead code outside tests and the profile lane.
#[cfg_attr(any(test, feature = "service-profiles-v1"), allow(dead_code))]
#[path = "../../../diagnostic_export/redact.rs"]
mod redact;

/// Managed `SessionAudioIpc.MaximumBaseAudioDetailCharacters`.
pub(in crate::session_native::thx_audio) const MAXIMUM_DETAIL: usize = 1024;
const REDACTED: &str = "[REDACTED]";
const NO_EXPLANATION: &str = "The base-audio query returned no explanation.";
const DEVICE_NAMES: [&str; 8] = [
    "PCI",
    "HDAUDIO",
    "INTELAUDIO",
    "SOUNDWIRE",
    "USB",
    "SDCA",
    "SWD",
    "SWC",
];

/// `ThxBaseAudioDiagnosticProof`, the Audio v2 response's optional
/// `baseAudio`. Observational only: its flags authorize nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::session_native::thx_audio) struct Proof {
    pub(in crate::session_native::thx_audio) exact_root: bool,
    pub(in crate::session_native::thx_audio) ready: bool,
    pub(in crate::session_native::thx_audio) can_install: bool,
    pub(in crate::session_native::thx_audio) detail: String,
}

/// Managed `ReadBaseAudioDiagnostics` of the provider's outcome: no proof
/// without a snapshot, and a failure, including inconsistent flags,
/// becomes a proof that admits nothing and names the exception type.
pub(in crate::session_native::thx_audio) fn diagnostic_proof(
    snapshot: Result<Option<Snapshot>, Failure>,
    sensitive_tokens: &[String],
) -> Option<Proof> {
    let failed = |type_name: &str| Proof {
        exact_root: false,
        ready: false,
        can_install: false,
        detail: format!("The base-audio diagnostic query failed: {type_name}."),
    };
    let snapshot = match snapshot {
        Ok(None) => return None,
        Ok(Some(snapshot)) => snapshot,
        Err(failure) => return Some(failed(failure.type_name)),
    };
    if (snapshot.ready || snapshot.can_install) && !snapshot.exact_root
        || snapshot.ready && snapshot.can_install
    {
        return Some(failed("InvalidDataException"));
    }
    // The target is private transaction identity: remove it defensively
    // before forwarding the identity-free explanation.
    let detail = if snapshot.target.is_empty() {
        snapshot.identity
    } else {
        replace_ignoring_case(&snapshot.identity, &snapshot.target, REDACTED)
    };
    let detail = redact::redact_text(&detail, sensitive_tokens);
    let detail = redact_device_identifiers(&detail);
    let detail: String = detail
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let mut detail = detail.trim().to_owned();
    if detail.is_empty() {
        detail = NO_EXPLANATION.into();
    }
    Some(Proof {
        exact_root: snapshot.exact_root,
        ready: snapshot.ready,
        can_install: snapshot.can_install,
        detail: truncate(&detail),
    })
}

/// `value.Replace(old, new, StringComparison.OrdinalIgnoreCase)`: leftmost,
/// non-overlapping.
fn replace_ignoring_case(value: &str, old: &str, new: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(character) = rest.chars().next() {
        if let Some(after) = strip_prefix_ordinal_ignoring_case(rest, old) {
            result.push_str(new);
            rest = after;
        } else {
            result.push(character);
            rest = &rest[character.len_utf8()..];
        }
    }
    result
}

/// .NET's `\b` word character (`RegexCharClass.IsBoundaryWordChar`), as
/// approximated in the module documentation.
fn is_word(character: char) -> bool {
    character.is_alphanumeric()
        || matches!(
            character,
            '_' | '\u{203F}'
                | '\u{2040}'
                | '\u{2054}'
                | '\u{FE33}'
                | '\u{FE34}'
                | '\u{FE4D}'..='\u{FE4F}'
                | '\u{FF3F}'
                | '\u{200C}'
                | '\u{200D}'
                | '\u{0300}'..='\u{036F}'
        )
}

/// The device identifier at the start of `text`: its byte length.
fn device_identifier(text: &str) -> Option<usize> {
    let name = DEVICE_NAMES.iter().find_map(|name| {
        let candidate = text.get(..name.len())?;
        (candidate.eq_ignore_ascii_case(name) && text[name.len()..].starts_with('\\'))
            .then_some(name.len() + 1)
    })?;
    let tail = text[name..]
        .char_indices()
        .find(|&(_, character)| character.is_whitespace() || matches!(character, '|' | ','))
        .map_or(text.len() - name, |(index, _)| index);
    (tail > 0).then_some(name + tail)
}

fn redact_device_identifiers(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut previous: Option<char> = None;
    let mut index = 0;
    while let Some(character) = value[index..].chars().next() {
        if !previous.is_some_and(is_word)
            && let Some(length) = device_identifier(&value[index..])
        {
            result.push_str(REDACTED);
            let end = index + length;
            previous = value[..end].chars().next_back();
            index = end;
            continue;
        }
        result.push(character);
        previous = Some(character);
        index += character.len_utf8();
    }
    result
}

/// The first 1024 UTF-16 units, then `TrimEnd`. Managed can cut a surrogate
/// pair in half; a Rust string cannot hold the half, so the cut then falls
/// before the pair.
fn truncate(detail: &str) -> String {
    let mut units = 0;
    let mut end = detail.len();
    for (index, character) in detail.char_indices() {
        if units + character.len_utf16() > MAXIMUM_DETAIL {
            end = index;
            break;
        }
        units += character.len_utf16();
    }
    if end == detail.len() {
        return detail.to_owned();
    }
    detail[..end].trim_end().to_owned()
}
