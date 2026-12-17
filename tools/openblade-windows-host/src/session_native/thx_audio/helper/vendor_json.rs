//! Managed `ThxVendorJson`: the bounded values the vendor client returns.
//! Every failure is managed's `InvalidDataException`.
use super::super::wire::{MAX_FRAME, MAXIMUM_PRESETS, valid_id};
use serde_json::Value;

pub(super) const INVALID: &str = "InvalidDataException";
/// `JsonDocumentOptions.MaxDepth`.
const MAXIMUM_DEPTH: usize = 8;

type Parsed<T> = Result<T, &'static str>;

/// `JsonDocument.Parse`: one value, no comments or trailing commas, nested
/// at most eight deep, at most 64 Ki UTF-16 units.
fn parse(json: &str) -> Parsed<Value> {
    if json.is_empty() || json.encode_utf16().count() > MAX_FRAME || !within_depth(json) {
        return Err(INVALID);
    }
    serde_json::from_str(json).map_err(|_| INVALID)
}

/// The deepest array or object nesting outside strings.
fn within_depth(json: &str) -> bool {
    let (mut depth, mut string, mut escaped) = (0usize, false, false);
    for byte in json.bytes() {
        if string {
            match (escaped, byte) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => string = false,
                _ => (),
            }
            continue;
        }
        match byte {
            b'"' => string = true,
            b'[' | b'{' => {
                depth += 1;
                if depth > MAXIMUM_DEPTH {
                    return false;
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => (),
        }
    }
    true
}

pub(super) fn boolean(json: &str) -> Parsed<bool> {
    parse(json)?.as_bool().ok_or(INVALID)
}

/// A finite number within the inclusive bounds.
pub(super) fn float(json: &str, minimum: f64, maximum: f64) -> Parsed<f64> {
    match parse(json)? {
        Value::Number(number) => number
            .as_f64()
            .filter(|value| value.is_finite() && (minimum..=maximum).contains(value))
            .ok_or(INVALID),
        _ => Err(INVALID),
    }
}

/// A distinct list of at most 256 valid IDs.
pub(super) fn preset_ids(json: &str) -> Parsed<Vec<String>> {
    let Value::Array(values) = parse(json)? else {
        return Err(INVALID);
    };
    let mut presets: Vec<String> = Vec::new();
    for value in values {
        let Value::String(id) = value else {
            return Err(INVALID);
        };
        if !valid_id(&id) || presets.contains(&id) {
            return Err(INVALID);
        }
        presets.push(id);
        if presets.len() > MAXIMUM_PRESETS {
            return Err(INVALID);
        }
    }
    Ok(presets)
}

/// The pinned client returns a bare preset ID; cached middleware also
/// describes JSON string or null responses. Membership in the same
/// endpoint's list is checked by the caller.
pub(super) fn selected_preset(json: &str) -> Parsed<Option<String>> {
    if json != "null"
        && valid_id(json)
        && json.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
        })
    {
        return Ok(Some(json.to_owned()));
    }
    match parse(json)? {
        Value::Null => Ok(None),
        Value::String(id) if valid_id(&id) => Ok(Some(id)),
        _ => Err(INVALID),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_parse_as_managed_parses_them() {
        assert_eq!(boolean(" true "), Ok(true));
        assert_eq!(boolean("false"), Ok(false));
        assert_eq!(boolean("1"), Err(INVALID));
        assert_eq!(boolean(""), Err(INVALID));
        assert_eq!(boolean("true,"), Err(INVALID));
        assert_eq!(float("-12", -12.0, 12.0), Ok(-12.0));
        assert_eq!(float("12.5", -12.0, 12.0), Err(INVALID));
        assert_eq!(float("\"1\"", -12.0, 12.0), Err(INVALID));
        assert_eq!(float("0.35", 0.0, 1.0), Ok(0.35));
        assert_eq!(
            preset_ids(r#"["game","podcast"]"#),
            Ok(vec!["game".into(), "podcast".into()])
        );
        assert_eq!(preset_ids(r#"["game","game"]"#), Err(INVALID));
        assert_eq!(preset_ids(r#"[" game"]"#), Err(INVALID));
        assert_eq!(preset_ids(r#"[1]"#), Err(INVALID));
        assert_eq!(preset_ids("{}"), Err(INVALID));
        let full: Vec<String> = (0..256).map(|index| format!("\"p{index}\"")).collect();
        assert_eq!(
            preset_ids(&format!("[{}]", full.join(","))).map(|v| v.len()),
            Ok(256)
        );
        let over: Vec<String> = (0..257).map(|index| format!("\"p{index}\"")).collect();
        assert_eq!(preset_ids(&format!("[{}]", over.join(","))), Err(INVALID));
        assert_eq!(selected_preset("music"), Ok(Some("music".into())));
        assert_eq!(selected_preset("\"music\""), Ok(Some("music".into())));
        assert_eq!(selected_preset("null"), Ok(None));
        assert_eq!(selected_preset("\"\""), Err(INVALID));
        assert_eq!(selected_preset("mus ic"), Err(INVALID));
        assert_eq!(boolean("[[[[[[[[true]]]]]]]]"), Err(INVALID));
        assert_eq!(boolean("[[[[[[[[[true]]]]]]]]]"), Err(INVALID));
        assert!(within_depth("[[[[[[[[1]]]]]]]]"));
        assert!(!within_depth("[[[[[[[[[1]]]]]]]]]"));
        assert!(within_depth(r#""[[[[[[[[[[""#));
    }
}
