//! The scalar grammars `System.Text.Json` binds with: 32-bit integers and the
//! enum text of `JsonStringEnumConverter`.

/// `Utf8JsonReader.TryGetInt32` on a number token: an integer literal with no
/// fraction or exponent inside the 32-bit range.
pub(crate) fn int32_number(number: &str) -> Option<i32> {
    if number.contains(['.', 'e', 'E']) {
        return None;
    }
    integer(number)
}

/// `Utf8Parser.TryParse` for an `int`, which `AllowReadingFromString` applies
/// to a string's text and the enum reader to a numeric name: an optional sign
/// and ASCII digits, leading zeros allowed, nothing else.
pub(super) fn integer(text: &str) -> Option<i32> {
    let (negative, digits) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let significant = digits.trim_start_matches('0');
    if significant.len() > 10 {
        return None;
    }
    let magnitude: i64 = if significant.is_empty() {
        0
    } else {
        significant.parse().ok()?
    };
    i32::try_from(if negative { -magnitude } else { magnitude }).ok()
}

/// `JsonStringEnumConverter` reading a string for an enum without `[Flags]`
/// whose `members` are its names and values, with integer values allowed.
///
/// The text is trimmed of white space (`is_white_space`, managed's
/// `char.IsWhiteSpace`). Text that then starts with an ASCII digit or a sign
/// is one 32-bit integer, any value. Anything else is names separated by
/// commas, each trimmed and matched ignoring ordinal case, their values
/// combined with OR. No part may be empty, except that one comma may end the
/// text.
pub(super) fn enum_text<'n>(
    text: &str,
    members: impl Iterator<Item = (&'n str, i32)> + Clone,
    is_white_space: impl Fn(char) -> bool + Copy,
) -> Option<i32> {
    let text = text.trim_matches(is_white_space);
    let first = text.chars().next()?;
    if first.is_ascii_digit() || first == '+' || first == '-' {
        return integer(text);
    }
    let mut value = 0;
    let mut rest = text;
    loop {
        let (part, after) = match rest.split_once(',') {
            Some((part, after)) => (part, Some(after)),
            None => (rest, None),
        };
        let part = part.trim_matches(is_white_space);
        if part.is_empty() {
            return None;
        }
        let (_, member) = members.clone().find(|&(name, _)| {
            openblade_domain::ordinal_case::same_ordinal_ignoring_case(name, part)
        })?;
        value |= member;
        match after {
            Some(after) if !after.trim_start_matches(is_white_space).is_empty() => {
                rest = after.trim_start_matches(is_white_space);
            }
            _ => return Some(value),
        }
    }
}
