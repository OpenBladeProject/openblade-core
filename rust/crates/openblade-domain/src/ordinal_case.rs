//! Managed `StringComparison.OrdinalIgnoreCase`, for every native port of a
//! managed comparison that uses it: profile paths and rule names, installed
//! driver packages, device identities and controller names.
//!
//! Characters compare one to one through managed's own case sets, recorded
//! by a managed test and compiled in as a table (`folds`), so this does not
//! follow the case tables of the Rust standard library or of Windows, which
//! both differ from managed's for some letters. A sharp s is not `SS`, and a
//! dotless i, a long s or the Kelvin sign is no ASCII letter. Managed's casing
//! of the basic plane follows the ICU of the runtime that recorded the table,
//! so letters added in newer Unicode versions may compare differently on
//! another Windows build. Pure `core`: no allocation and no feature, so any
//! crate or lane can reach it.

mod folds;

use folds::FOLDS;

/// The character managed `StringComparison.OrdinalIgnoreCase` compares
/// `character` as: the least member of the set it holds equal.
pub fn fold_ordinal_case(character: char) -> char {
    let scalar = character as u32;
    let index = FOLDS.partition_point(|&(_, last, _, _)| last < scalar);
    match FOLDS.get(index) {
        Some(&(first, _, step, folded))
            if scalar >= first && (scalar - first).is_multiple_of(step) =>
        {
            char::from_u32(folded + (scalar - first)).unwrap_or(character)
        }
        _ => character,
    }
}

/// Managed `string.Equals(left, right, StringComparison.OrdinalIgnoreCase)`.
pub fn same_ordinal_ignoring_case(left: &str, right: &str) -> bool {
    left.chars()
        .map(fold_ordinal_case)
        .eq(right.chars().map(fold_ordinal_case))
}

/// What follows `prefix` in `text` when managed
/// `text.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)` holds.
pub fn strip_prefix_ordinal_ignoring_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let mut rest = text.chars();
    for expected in prefix.chars() {
        if fold_ordinal_case(rest.next()?) != fold_ordinal_case(expected) {
            return None;
        }
    }
    Some(rest.as_str())
}

/// Managed `text.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)`.
pub fn starts_with_ordinal_ignoring_case(text: &str, prefix: &str) -> bool {
    strip_prefix_ordinal_ignoring_case(text, prefix).is_some()
}

/// Managed `text.EndsWith(suffix, StringComparison.OrdinalIgnoreCase)`.
pub fn ends_with_ordinal_ignoring_case(text: &str, suffix: &str) -> bool {
    let mut rest = text.chars().rev();
    suffix.chars().rev().all(|expected| {
        rest.next()
            .is_some_and(|actual| fold_ordinal_case(actual) == fold_ordinal_case(expected))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each row's verdict is the recorded table's: managed joins é and É and
    // keeps ß, ı, ſ and the Kelvin sign apart from SS, I, S and k
    // (`profile-ordinal-ignore-case.json`).
    const ROWS: &[(&str, &str, bool)] = &[
        ("Stra\u{df}e", "STRASSE", false),
        ("\u{131}", "I", false),
        ("\u{17f}", "S", false),
        ("\u{212a}", "k", false),
        ("K", "k", true),
        ("\u{e9}", "\u{c9}", true),
        // Joined although their UTF-8 lengths differ (three bytes and two).
        ("\u{2c62}", "\u{26b}", true),
        ("RzCommon.sys", "RZCOMMON.SYS", true),
    ];

    #[test]
    fn equality_folds_one_character_to_one() {
        for &(left, right, same) in ROWS {
            assert_eq!(same_ordinal_ignoring_case(left, right), same, "{left:?}");
            assert_eq!(same_ordinal_ignoring_case(right, left), same, "{left:?}");
        }
        assert!(!same_ordinal_ignoring_case("RzCommon.sy", "RzCommon.sys"));
        assert!(same_ordinal_ignoring_case("", ""));
    }

    #[test]
    fn prefixes_and_suffixes_compare_as_equality_does() {
        for &(text, prefix, same) in &[
            ("Stra\u{df}e\\x", "STRASSE\\", false),
            ("\u{131}NF\\x", "INF\\", false),
            ("\u{17f}ystem32\\x", "System32\\", false),
            ("\u{212a}ey\\x", "key\\", false),
            ("Key\\x", "kEY\\", true),
            ("\u{e9}t\u{e9}\\x", "\u{c9}T\u{c9}\\", true),
        ] {
            assert_eq!(
                starts_with_ordinal_ignoring_case(text, prefix),
                same,
                "{text:?}"
            );
        }
        for &(text, suffix, same) in &[
            ("a.Stra\u{df}e", ".STRASSE", false),
            ("a.\u{131}nf", ".INF", false),
            ("a.\u{17f}ys", ".SYS", false),
            ("a.\u{212a}", ".k", false),
            ("a.K", ".k", true),
            ("a.\u{e9}", ".\u{c9}", true),
            ("oem42.CAT", ".cat", true),
        ] {
            assert_eq!(
                ends_with_ordinal_ignoring_case(text, suffix),
                same,
                "{text:?}"
            );
        }
        assert_eq!(
            strip_prefix_ordinal_ignoring_case("\u{c9}t\u{e9}\\x", "\u{e9}T\u{c9}\\"),
            Some("x")
        );
        // The rest starts after the matched text, not after the pattern's
        // byte length: Ɫ is three bytes and the ɫ it matches two.
        assert_eq!(
            strip_prefix_ordinal_ignoring_case("\u{2c62}x\\rest", "\u{26b}X\\"),
            Some("rest")
        );
        assert_eq!(
            strip_prefix_ordinal_ignoring_case("\u{26b}x\\rest", "\u{2c62}X\\"),
            Some("rest")
        );
        assert_eq!(strip_prefix_ordinal_ignoring_case("abc", ""), Some("abc"));
        assert!(ends_with_ordinal_ignoring_case("abc", ""));
    }

    #[test]
    fn a_shorter_text_never_matches() {
        assert_eq!(
            strip_prefix_ordinal_ignoring_case("NTamd6", "NTAMD64."),
            None
        );
        assert!(!starts_with_ordinal_ignoring_case("", "a"));
        assert!(!ends_with_ordinal_ignoring_case("at", ".cat"));
        assert!(!ends_with_ordinal_ignoring_case("", "a"));
    }
}
