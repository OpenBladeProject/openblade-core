//! `JsonSerializer.Serialize` with the default options, byte for byte, for
//! the two shapes the base-audio proof hashes: the relevant inventory nodes
//! and a recipe. Properties are PascalCase in declaration order and the
//! output is compact.
//!
//! Strings use the default `JavaScriptEncoder`: printable ASCII is literal
//! except `"`, `&`, `'`, `+`, `<`, `>` and `` ` ``, which become `\u00XX`;
//! a backslash is `\\`; tab, line feed, carriage return, backspace and form
//! feed keep their short escapes; every other UTF-16 unit, including each
//! half of a surrogate pair, is `\uXXXX` in upper-case hex.
use super::Node;
use std::fmt::Write;

/// A JSON string as the default encoder writes it.
pub(super) fn string(output: &mut String, value: &str) {
    output.push('"');
    for unit in value.encode_utf16() {
        match unit {
            0x5C => output.push_str(r"\\"),
            0x0A => output.push_str(r"\n"),
            0x0D => output.push_str(r"\r"),
            0x09 => output.push_str(r"\t"),
            0x08 => output.push_str(r"\b"),
            0x0C => output.push_str(r"\f"),
            0x22 | 0x26 | 0x27 | 0x2B | 0x3C | 0x3E | 0x60 => escape(output, unit),
            0x20..=0x7E => output.push(char::from(unit as u8)),
            _ => escape(output, unit),
        }
    }
    output.push('"');
}

fn escape(output: &mut String, unit: u16) {
    // Writing to a String cannot fail.
    let _ = write!(output, "\\u{unit:04X}");
}

/// A JSON array of strings.
pub(super) fn strings<'a>(output: &mut String, values: impl IntoIterator<Item = &'a str>) {
    output.push('[');
    for (index, value) in values.into_iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        string(output, value);
    }
    output.push(']');
}

/// A JSON array of `item`s.
pub(super) fn array<T>(output: &mut String, values: &[T], mut item: impl FnMut(&mut String, &T)) {
    output.push('[');
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        item(output, value);
    }
    output.push(']');
}

/// A property name and its separator, after the object's first property.
pub(super) fn property(output: &mut String, name: &str) {
    if !output.ends_with('{') {
        output.push(',');
    }
    string(output, name);
    output.push(':');
}

/// `JsonSerializer.Serialize(nodes)` of `ThxBaseAudioNode[]`.
pub(super) fn nodes(nodes: &[&Node]) -> String {
    let mut output = String::new();
    array(&mut output, nodes, |output, node| {
        output.push('{');
        for (name, value) in [("Id", &node.id), ("Parent", &node.parent)] {
            property(output, name);
            string(output, value);
        }
        property(output, "HardwareIds");
        strings(output, node.hardware_ids.iter().map(String::as_str));
        property(output, "CompatibleIds");
        strings(output, node.compatible_ids.iter().map(String::as_str));
        for (name, value) in [("Status", node.status), ("Problem", node.problem)] {
            property(output, name);
            output.push_str(&value.to_string());
        }
        for (name, value) in [
            ("PublishedInf", &node.published_inf),
            ("StoreInf", &node.store_inf),
            ("Section", &node.section),
            ("Provider", &node.provider),
            ("Version", &node.version),
            ("Service", &node.service),
            ("Class", &node.class),
        ] {
            property(output, name);
            string(output, value);
        }
        output.push('}');
    });
    output
}
