//! The managed-recorded rows (`snap-tap-driver-journal-vectors.txt`, written by
//! `SnapTapDriverJournalNativeVectorTests` from `DriverOwnershipJournalReader`)
//! replayed through the reader, and the bounds the rows do not carry.
use std::path::PathBuf;

use super::*;

const VECTORS: &str = include_str!("../../../tests/data/snap-tap-driver-journal-vectors.txt");

/// Rows where managed binds a journal the native reader refuses: managed
/// reads an offset-less `CreatedAt` in local time.
const STRICTER: &[&str] = &["created-unspecified"];

pub(in crate::session_native) fn rows(kind: &str) -> impl Iterator<Item = Vec<&'static str>> {
    let prefix = format!("{kind}|");
    VECTORS
        .lines()
        .filter(move |line| line.starts_with(&prefix))
        .map(|line| line.split('|').skip(1).collect())
}

/// The recorder's escapes of a JSON cell.
fn unescape(cell: &str) -> String {
    cell.replace("<LF>", "\n").replace("<BOM>", "\u{FEFF}")
}

/// The vectors' clock: every recorded boot is earlier in 2026, and 2999 is
/// in the future.
fn now() -> Ticks {
    time::parse_offset("2026-12-18T00:00:00Z").unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "openblade-driver-journal-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    directory
}

fn outcome(journal: Result<Option<OwnershipJournal>, Unreadable>) -> String {
    match journal {
        Ok(Some(journal)) => format!(
            "ok:{}:{}:{}:{}:{}",
            journal.features.0,
            journal.boot_identity,
            journal
                .supervisor_process_id
                .map_or_else(|| "~".to_owned(), |id| id.to_string()),
            u8::from(journal.latched),
            journal.baseline_hooks.len()
        ),
        Ok(None) => "none".to_owned(),
        Err(Unreadable) => "error".to_owned(),
    }
}

#[test]
fn every_recorded_journal_reads_as_managed() {
    let directory = scratch("read");
    let mut count = 0;
    for row in rows("read") {
        let (label, name, json, expected) = (row[0], row[1], row[2], row[3]);
        let actual = if json == "-" {
            outcome(read(&directory.join(name), SNAP_TAP, now()))
        } else {
            fs::write(directory.join(name), unescape(json)).unwrap();
            let actual = outcome(read(&directory, name, now()));
            fs::remove_file(directory.join(name)).unwrap();
            actual
        };
        if STRICTER.contains(&label) {
            assert!(expected.starts_with("ok:"), "{label}");
            assert_eq!(actual, "error", "{label}");
        } else {
            assert_eq!(actual, expected, "{label}");
        }
        count += 1;
    }
    assert!(count >= 85, "{count}");
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn every_recorded_decision_matches_managed() {
    let directory = scratch("allow");
    let mut count = 0;
    for row in rows("allow") {
        let feature = match row[0] {
            "SnapTap" => Feature::SnapTap,
            "FunctionRow" => Feature::FunctionRow,
            other => panic!("{other}"),
        };
        for (name, json) in [(SNAP_TAP, row[1]), (FUNCTION_ROW, row[2])] {
            let path = directory.join(name);
            if json == "-" {
                let _ = fs::remove_file(path);
            } else {
                fs::write(path, unescape(json)).unwrap();
            }
        }
        let current = row[3];
        let mut read = false;
        let decision = inspect(
            &directory,
            feature,
            || {
                read = true;
                (current != "!").then(|| current.to_owned())
            },
            now(),
        );
        let decision = match decision {
            Journal::Clear => "allow",
            Journal::Owned => "refuse",
            Journal::Unobservable => "error",
        };
        assert_eq!(
            (u8::from(read).to_string().as_str(), decision),
            (row[4], row[5]),
            "{row:?}"
        );
        count += 1;
    }
    assert!(count >= 58, "{count}");
    let _ = fs::remove_dir_all(directory);
}

fn journal(hooks: usize) -> String {
    let record = format!("\"{}\"", "AAAA".repeat(97) + "AA==");
    format!(
        r#"{{"BootIdentity":"2026-01-01T00:00:00.0000000Z","BaselineHooks":[{}],"Features":1}}"#,
        vec![record; hooks].join(",")
    )
}

#[test]
fn the_hook_count_and_file_length_are_bounded() {
    assert_eq!(
        bind(SNAP_TAP, journal(256).as_bytes(), now()).map(|journal| journal.baseline_hooks.len()),
        Ok(256)
    );
    assert_eq!(
        bind(SNAP_TAP, journal(257).as_bytes(), now()),
        Err(Unreadable)
    );
    let directory = scratch("length");
    let padded = |length: usize| {
        let text = journal(0);
        let mut bytes = text.into_bytes();
        bytes.resize(length, b' ');
        bytes
    };
    fs::write(directory.join(SNAP_TAP), padded(131_072)).unwrap();
    assert!(matches!(read(&directory, SNAP_TAP, now()), Ok(Some(_))));
    fs::write(directory.join(SNAP_TAP), padded(131_073)).unwrap();
    assert_eq!(read(&directory, SNAP_TAP, now()), Err(Unreadable));
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn a_journal_that_is_not_a_file_or_is_held_open_cannot_be_observed() {
    let directory = scratch("unreadable");
    fs::create_dir(directory.join(SNAP_TAP)).unwrap();
    assert_eq!(read(&directory, SNAP_TAP, now()), Err(Unreadable));
    assert_eq!(
        inspect(&directory, Feature::SnapTap, || None, now()),
        Journal::Unobservable
    );
    fs::remove_dir(directory.join(SNAP_TAP)).unwrap();
    // A writer that is still writing shuts the reader out.
    let path = directory.join(FUNCTION_ROW);
    let writer = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    assert_eq!(read(&directory, FUNCTION_ROW, now()), Err(Unreadable));
    drop(writer);
    // A name Windows cannot look up is no proof of absence.
    assert_eq!(read(&directory, "bad\0name", now()), Err(Unreadable));
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn the_base64_decoder_is_the_standard_padded_alphabet() {
    assert_eq!(base64(""), Some(Vec::new()));
    assert_eq!(base64("AQID"), Some(vec![1, 2, 3]));
    assert_eq!(base64("AQI="), Some(vec![1, 2]));
    assert_eq!(base64("AQ=="), Some(vec![1]));
    assert_eq!(base64(" A Q\t=\r=\n"), Some(vec![1]));
    assert_eq!(base64("+/+/"), Some(vec![0xfb, 0xff, 0xbf]));
    for refused in [
        "AQ", "AQ=", "A===", "====", "AQ==AQID", "-_-_", "AQJ=", "AR==", "AQ\u{b}=",
    ] {
        assert_eq!(base64(refused), None, "{refused}");
    }
}

#[test]
fn nesting_is_counted_outside_strings() {
    assert_eq!(depth(b"{}"), 1);
    assert_eq!(depth(br#"{"a":[[{}]]}"#), 4);
    assert_eq!(depth(br#"{"a":"[[[[\"[["}"#), 1);
    assert_eq!(depth(br#"{"a\\":[]}"#), 2);
}

#[test]
fn a_later_boot_needs_both_boots_and_a_strict_order() {
    let early = "2026-01-01T00:00:00.0000000Z";
    let late = "2026-01-01T00:00:00.0000001Z";
    assert!(is_later_boot(early, late, now()));
    assert!(!is_later_boot(late, early, now()));
    assert!(!is_later_boot(early, early, now()));
    assert!(!is_later_boot("unknown", late, now()));
    assert!(!is_later_boot(early, "2999-01-01T00:00:00.0000000Z", now()));
}
