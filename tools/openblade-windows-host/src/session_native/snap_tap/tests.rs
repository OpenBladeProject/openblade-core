//! Offline tests: no hook, driver or hardware. The managed vectors pin the
//! preference, marker and status formats; scripted machines, hooks and
//! workers pin the worker sequence (`worker`) and the coordinator's latch
//! rules (`coordinator`).
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};

use openblade_platform_windows::snap_tap::profile::PROFILES;

use super::{
    marker::{FILE, Helper, Marker, MarkerFile, Settling, Unbound, can_discard},
    preference::{self, Selection},
    publisher::{Finished, Publisher},
    status::{Driver, DriverStatusFiles, Failure, State, Status, snap_tap_file},
    system,
    time::{self, Ticks},
    worker::{self as hook_worker, Stop},
};
use crate::session_native::{
    live_process::{self, Observed},
    ui_preferences::KeyboardBackend,
};

mod coordinator;
mod worker;

const VECTORS: &str = include_str!("../../../tests/data/snap-tap-windows-vectors.txt");

/// The fields of every `kind` row after the kind.
fn rows(kind: &str) -> impl Iterator<Item = Vec<&'static str>> {
    let prefix = format!("{kind}|");
    VECTORS
        .lines()
        .filter(move |line| line.starts_with(&prefix))
        .map(|line| line.split('|').skip(1).collect())
}

/// The vectors' clock: every recorded instant is earlier in 2026.
fn now() -> Ticks {
    time::parse_offset("2026-12-18T00:00:00Z").unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("openblade-snap-tap-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

#[test]
fn the_selection_reads_where_the_managed_source_does() {
    let mut differences = Vec::new();
    let mut read = 0;
    for (row, content) in crate::session_native::ui_preferences::tests::rows() {
        let expected = (row["source"] == "read").then(|| {
            (
                row["snapTapEnabled"].as_bool().unwrap(),
                row["snapTapBackend"].as_i64().unwrap(),
            )
        });
        let actual = preference::parse(content.as_deref()).ok().map(|selection| {
            (
                selection.enabled,
                match selection.backend {
                    None => 0,
                    Some(KeyboardBackend::WindowsHook) => 1,
                    Some(KeyboardBackend::RazerDriver) => 2,
                },
            )
        });
        read += usize::from(expected.is_some());
        if actual != expected {
            differences.push(format!("{}: {expected:?}, read {actual:?}", row["case"]));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    assert!(read > 20, "{read}");
}

#[test]
fn only_an_enabled_windows_hook_selection_runs_the_hook() {
    let selection = |enabled, backend| Selection { enabled, backend };
    assert!(!Selection::default().windows_hook());
    assert!(!Selection::default().windows_backend());
    assert!(selection(true, Some(KeyboardBackend::WindowsHook)).windows_hook());
    assert!(!selection(false, Some(KeyboardBackend::WindowsHook)).windows_hook());
    assert!(selection(false, Some(KeyboardBackend::WindowsHook)).windows_backend());
    assert!(!selection(true, Some(KeyboardBackend::RazerDriver)).windows_hook());
    assert!(!selection(true, None).windows_hook());
    let parsed = |text: &str| preference::parse(Some(text.as_bytes()));
    assert_eq!(preference::parse(None), Ok(Selection::default()));
    assert_eq!(
        parsed(r#"{"snapTapEnabled":true,"snapTapBackend":"windowshook"}"#),
        Ok(selection(true, Some(KeyboardBackend::WindowsHook)))
    );
    assert_eq!(
        parsed(r#"{"snapTapEnabled":true,"snapTapBackend":3}"#),
        Ok(selection(true, None))
    );
    assert!(parsed(r#"{"snapTapEnabled":1}"#).is_err());
    assert!(parsed(r#"{"snapTapBackend":true}"#).is_err());
}

#[test]
fn every_recorded_marker_binds_and_is_discarded_as_managed() {
    let mut count = 0;
    for row in rows("marker") {
        let json = row[2..].join("|").replace("\\n", "\n");
        let actual = match Marker::bind(json.as_bytes()) {
            Ok(marker) if can_discard(marker.as_ref(), row[1], now()) => "discard",
            Ok(_) => "keep",
            Err(Unbound) => "error",
        };
        assert_eq!(actual, row[0], "{row:?}");
        count += 1;
    }
    assert!(count >= 55, "{count}");
}

#[test]
fn every_recorded_status_is_written_byte_for_byte() {
    let mut count = 0;
    for row in rows("status") {
        // state|updatedAt|processId|failure|file; the file holds no `|`.
        let status = Status {
            state: state(row[0]),
            updated_at: time::parse_offset(row[1]).unwrap(),
            process_id: row[2].parse().unwrap(),
            failure: chain(row[3]),
            driver: None,
        };
        assert_eq!(status.encode(), row[4], "{row:?}");
        // The supervisor and the coordinator read back what was written.
        assert_eq!(Status::decode(row[4].as_bytes()), Some(status), "{row:?}");
        count += 1;
    }
    assert_eq!(count, 12);
}

#[test]
fn only_a_status_of_this_binarys_shape_reads_back() {
    let written = Status {
        state: State::Failed,
        updated_at: now(),
        process_id: 41,
        failure: Some(Failure::new(
            "SnapTapWorker",
            "Run",
            "InputLoop",
            "SendTimedOut",
            true,
        )),
        driver: Some(Driver {
            model: Some(PROFILES[0].product_name),
            experimental: false,
        }),
    };
    let text = written.encode();
    assert_eq!(Status::decode(text.as_bytes()), Some(written.clone()));
    for (from, to) in [
        (
            "\"exceptionType\":null",
            "\"exceptionType\":\"IOException\"",
        ),
        ("\"detailsTruncated\":false", "\"detailsTruncated\":true"),
        ("\"version\":1", "\"version\":2"),
        ("\"backend\":\"RazerDriver\"", "\"backend\":\"Other\""),
        (PROFILES[0].product_name, "Blade 99"),
        ("\"processId\":41", "\"processId\":-1"),
    ] {
        assert!(text.contains(from), "{from}");
        assert_eq!(
            Status::decode(text.replace(from, to).as_bytes()),
            None,
            "{to}"
        );
    }
    assert_eq!(Status::decode(b"null"), None);
    assert_eq!(Status::decode(b"{}"), None);
    assert!(text.contains("\"related\":null"));
    assert_eq!(
        Status::decode(
            text.replace("\"related\":null", "\"related\":[]")
                .as_bytes()
        ),
        None
    );

    // Managed's own limits: sixteen failures deep, 96-character names and
    // an 8192-character context.
    let chain = |depth: usize, reason: &str, context: &str| {
        let mut failure: Option<Failure> = None;
        for _ in 0..depth {
            let mut next = Failure::new("SnapTapWorker", "Run", "InputLoop", "Failed", false)
                .with_context(context.to_owned());
            next.reason = reason.to_owned().into();
            next.cause = failure.map(Box::new);
            failure = Some(next);
        }
        Status {
            failure,
            ..written.clone()
        }
    };
    let fits = chain(16, &"R".repeat(96), &"c".repeat(8192));
    assert_eq!(Status::decode(fits.encode().as_bytes()), Some(fits));
    for over in [
        chain(17, "R", "c"),
        chain(1, &"R".repeat(97), "c"),
        chain(1, "R", &"c".repeat(8193)),
    ] {
        assert_eq!(Status::decode(over.encode().as_bytes()), None);
    }
}

#[test]
fn every_recorded_driver_status_is_written_to_its_files_byte_for_byte() {
    use crate::session_native::driver_journal::{Features, tests::rows};
    let directory = scratch("driver-status");
    let files = DriverStatusFiles::new(&directory, 7);
    let read = |name: &str| {
        std::fs::read_to_string(directory.join(format!("{name}-7.json")))
            .unwrap_or_else(|_| "-".to_owned())
    };
    let mut count = 0;
    for row in rows("status") {
        // features|fnKnown|state|updatedAt|pid|model|experimental|failure|
        // joint|snap|row; no file holds a `|`.
        for name in [
            "keyboard-driver-status",
            "snap-tap-status",
            "function-row-status",
        ] {
            let _ = std::fs::remove_file(directory.join(format!("{name}-7.json")));
        }
        let model = (row[5] != "~").then(|| &*Box::leak(row[5].to_owned().into_boxed_str()));
        let status = Status {
            state: state(row[2]),
            updated_at: time::parse_offset(row[3]).unwrap(),
            process_id: row[4].parse().unwrap(),
            failure: chain(row[7]),
            driver: Some(Driver {
                model,
                experimental: row[6] == "1",
            }),
        };
        files
            .write(&status, Features(row[0].parse().unwrap()), row[1] == "1")
            .unwrap();
        assert_eq!(
            [
                read("keyboard-driver-status"),
                read("snap-tap-status"),
                read("function-row-status")
            ],
            [row[8], row[9], row[10]],
            "{row:?}"
        );
        assert_eq!(Status::decode(row[8].as_bytes()), Some(status), "{row:?}");
        count += 1;
    }
    assert_eq!(count, 88);
    // A status without the driver's members is still the driver backend's.
    let status = Status {
        state: State::Off,
        updated_at: now(),
        process_id: 0,
        failure: None,
        driver: None,
    };
    files.write(&status, Features(0), false).unwrap();
    assert!(read("keyboard-driver-status").ends_with(r#","backend":"RazerDriver"}}"#));
    // Undefined features write no file, as managed `Validate` throws first.
    std::fs::remove_file(directory.join("keyboard-driver-status-7.json")).unwrap();
    for features in [4, -1, 7] {
        let error = files.write(&status, Features(features), true).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(read("keyboard-driver-status"), "-");
    }
    let _ = std::fs::remove_dir_all(directory);
}

fn state(name: &str) -> State {
    match name {
        "Off" => State::Off,
        "Starting" => State::Starting,
        "WaitingForRelease" => State::WaitingForRelease,
        "Active" => State::Active,
        "Paused" => State::Paused,
        "Failed" => State::Failed,
        "Armed" => State::Armed,
        "Unavailable" => State::Unavailable,
        "RecoveryRequired" => State::RecoveryRequired,
        "DriverMissing" => State::DriverMissing,
        "UnsupportedModel" => State::UnsupportedModel,
        "ManualDriverSetupRequired" => State::ManualDriverSetupRequired,
        "WaitingForFunctionKey" => State::WaitingForFunctionKey,
        other => panic!("unknown state {other}"),
    }
}

/// `Component,Operation,Stage,Reason,MayHaveSubmitted,NativeErrorCode` per
/// node, outermost first, joined by `>`.
fn chain(text: &'static str) -> Option<Failure> {
    if text == "-" {
        return None;
    }
    let mut failure: Option<Failure> = None;
    for node in text.split('>').rev() {
        let part: Vec<&'static str> = node.split(',').collect();
        let mut next = Failure::new(part[0], part[1], part[2], part[3], part[4] == "1");
        if part[5] != "-" {
            next = next.with_native_error(part[5].parse().unwrap());
        }
        if let Some(cause) = failure {
            next = next.with_cause(cause);
        }
        failure = Some(next);
    }
    failure
}

#[test]
fn instants_round_trip_in_both_managed_forms() {
    let instant = time::parse_offset("2026-02-28T23:59:59.1234567+00:00").unwrap();
    assert_eq!(instant.offset_text(), "2026-02-28T23:59:59.1234567+00:00");
    assert_eq!(instant.round_trip_text(), "2026-02-28T23:59:59.1234567Z");
    assert_eq!(
        time::parse_round_trip_utc("2026-02-28T23:59:59.1234567Z"),
        Some(instant)
    );
    let whole = time::parse_offset("2024-02-29T00:00:00Z").unwrap();
    assert_eq!(whole.offset_text(), "2024-02-29T00:00:00+00:00");
    assert_eq!(
        time::parse_offset("2026-01-01T08:05:00+08:00"),
        time::parse_offset("2026-01-01T00:05:00Z")
    );
    assert_eq!(
        time::parse_offset("2025-12-31T22:35:00.5-01:30"),
        time::parse_offset("2026-01-01T00:05:00.5Z")
    );
    for refused in [
        "2026-02-29T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-01-01T24:00:00Z",
        "2026-01-01T00:00:00",
        "2026-01-01T00:00:00.12345678Z",
        "2026-01-01T00:00:00.Z",
        "2026-01-01T00:00:00+15:00",
        "2026-01-01 00:00:00Z",
        "0000-01-01T00:00:00Z",
    ] {
        assert_eq!(time::parse_offset(refused), None, "{refused}");
    }
    for refused in [
        "2026-01-01T00:00:00Z",
        "2026-01-01T00:00:00.000000Z",
        "2026-01-01T00:00:00.0000000+00:00",
        "2026-01-01T00:00:00.0000000z",
    ] {
        assert_eq!(time::parse_round_trip_utc(refused), None, "{refused}");
    }
    let filetime = 133_800_000_000_000_000_u64;
    assert_eq!(
        Ticks::from_filetime(filetime).unwrap().0,
        filetime as i64 + 504_911_232_000_000_000
    );
}

fn helper() -> Helper {
    Helper {
        process_id: 4321,
        started_at: time::parse_offset("2026-12-17T08:00:00.25Z").unwrap(),
        version: "0.0.0".into(),
        path_hash: "AB".repeat(32),
        created_at: time::parse_offset("2026-12-17T07:59:30.5Z"),
    }
}

const BOOT: &str = "2026-12-17T07:59:00.0000000Z";
const LATER_BOOT: &str = "2026-12-17T20:00:00.0000000Z";

fn helper_after_boot() -> Helper {
    Helper {
        started_at: time::parse_offset("2026-12-17T20:01:00Z").unwrap(),
        ..helper()
    }
}

#[test]
fn the_marker_is_created_once_and_released_only_unchanged() {
    let directory = scratch("marker");
    let file = MarkerFile::new(&directory);
    let path = directory.join(FILE);
    let lease = file
        .acquire(|| Some(BOOT.into()), &helper(), now())
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!(
            r#"{{"Version":1,"BootIdentity":"{BOOT}","HelperProcessId":4321,"HelperStartedAt":"2026-12-17T08:00:00.25+00:00","HelperVersion":"0.0.0","ExecutablePathHash":"{}","OwnerCreatedAt":"2026-12-17T07:59:30.5+00:00","Latched":false}}"#,
            "AB".repeat(32)
        )
    );
    // The same boot's marker refuses the next lifetime and is kept.
    let refused = file
        .acquire(|| Some(BOOT.into()), &helper(), now())
        .err()
        .unwrap();
    assert_eq!(refused.reason, "WindowsOwnershipRecoveryRequired");
    assert!(refused.may_have_submitted);
    assert!(path.exists());
    lease.complete_cleanly().unwrap();
    assert!(!path.exists());

    // A later boot discards a kept marker.
    let _kept = file
        .acquire(|| Some(BOOT.into()), &helper(), now())
        .unwrap();
    let lease = file
        .acquire(|| Some(LATER_BOOT.into()), &helper_after_boot(), now())
        .unwrap();
    // A marker changed under the lease is kept.
    std::fs::write(&path, br#"{"Version":1}"#).unwrap();
    assert_eq!(
        lease.complete_cleanly().err().unwrap().reason,
        "WindowsOwnershipMarkerChanged"
    );
    // Its latch changes only its own marker.
    assert_eq!(std::fs::read(&path).unwrap(), br#"{"Version":1}"#);
    let _ = std::fs::remove_dir_all(directory);
}

/// The next start of this boot releases the marker: its owner is gone and every
/// input is up.
fn releases(file: &MarkerFile) -> bool {
    file.admit_driver(Some(BOOT.into()), now(), &mut Settled::default())
        .is_ok()
}

/// What a settlement reads: an owner that is gone, and released inputs unless
/// the stop comes first.
#[derive(Default)]
struct Settled {
    held: bool,
    waited: usize,
}

impl Settling for Settled {
    fn process(&self, _: i32) -> Observed {
        Observed::Exited
    }

    fn inputs_released(&self) -> bool {
        !self.held
    }

    fn stop_requested(&self) -> bool {
        self.held
    }

    fn waiting(&mut self) {
        self.waited += 1;
    }
}

/// The Razer-driver helper releases an ended owner's marker before it judges
/// what is left, and exits as managed's does.
#[test]
fn the_driver_helper_settles_the_marker_before_it_judges_it() {
    let directory = scratch("marker-driver");
    let file = MarkerFile::new(&directory);
    let path = directory.join(FILE);
    let ended = Marker {
        owner_created_at: helper().created_at,
        ..previous()
    };
    // Nothing to judge.
    assert!(releases(&file));
    std::fs::write(&path, ended.encode()).unwrap();
    let mut held = Settled {
        held: true,
        ..Settled::default()
    };
    assert_eq!(
        file.admit_driver(Some(BOOT.into()), now(), &mut held),
        Err((hook_worker::CLEAN, State::Off, None))
    );
    assert_eq!(held.waited, 1);
    assert!(path.exists());
    assert!(releases(&file));
    assert!(!path.exists());
    // Latched, or without a boot to compare with: recovery.
    let latched = Marker {
        latched: true,
        ..ended.clone()
    };
    for (marker, boot, reason) in [
        (
            &latched,
            Some(BOOT.into()),
            "WindowsOwnershipRecoveryRequired",
        ),
        (&ended, None, "WindowsOwnershipObservationFailed"),
    ] {
        std::fs::write(&path, marker.encode()).unwrap();
        let (code, state, failure) = file
            .admit_driver(boot, now(), &mut Settled::default())
            .unwrap_err();
        assert_eq!(
            (code, state),
            (hook_worker::RECOVERY, State::RecoveryRequired)
        );
        assert_eq!(failure.unwrap().reason, reason);
        assert!(path.exists());
    }
    let _ = std::fs::remove_dir_all(directory);
}

/// A hook thread that did not end with its stop latches its own marker, so the
/// next Agent does not release it. The thread's clean end afterwards still
/// deletes the marker, and the next marker starts unlatched.
#[test]
fn a_hook_that_outlives_its_stop_latches_its_marker() {
    let directory = scratch("marker-outlived");
    let file = MarkerFile::new(&directory);
    let path = directory.join(FILE);
    let latch = directory.join("snaptap-windows-ownership.latched.json");
    let own = Helper {
        process_id: std::process::id(),
        ..helper()
    };
    // No marker, or another process's: nothing to latch.
    file.latch_outlived();
    assert!(!latch.exists());
    let lease = file
        .acquire(|| Some(BOOT.into()), &helper(), now())
        .unwrap();
    file.latch_outlived();
    assert!(!latch.exists());
    lease.complete_cleanly().unwrap();

    let lease = file.acquire(|| Some(BOOT.into()), &own, now()).unwrap();
    file.latch_outlived();
    assert!(!releases(&file));
    assert!(path.exists());
    lease.complete_cleanly().unwrap();
    assert!(!path.exists());
    // Its process ends abruptly this time.
    std::mem::forget(file.acquire(|| Some(BOOT.into()), &own, now()).unwrap());
    assert!(releases(&file));
    let _ = std::fs::remove_dir_all(directory);
}

/// The marker names this process by the creation time Windows gives any other
/// one, so the next Agent does not take a living one for gone.
#[test]
fn the_marker_records_when_its_process_was_created() {
    let written = system::helper(now()).unwrap();
    assert_eq!(written.started_at, now());
    let created = written.created_at.unwrap();
    assert_eq!(Some(created), live_process::own_creation());
    let id = i32::try_from(written.process_id).unwrap();
    assert!(!live_process::proven_gone(
        live_process::observe(id),
        created
    ));
}

/// A lifetime that ends uncleanly in a living process latches its marker. The
/// latch is swapped in whole. When that fails, the marker still reads for the
/// next Windows start, and the file left beside it latches it in this one.
#[test]
fn a_failed_latch_leaves_a_marker_that_reads_as_latched() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let directory = scratch("marker-latch");
    let file = MarkerFile::new(&directory);
    let path = directory.join(FILE);
    let temporary = directory.join("snaptap-windows-ownership.latched.json");
    // The second reader lets no one read the marker either.
    for (locked, share) in [(false, 1), (true, 1), (true, 0)] {
        // Left by a process that was ended while it wrote it.
        std::fs::write(&temporary, b"{").unwrap();
        let lease = file
            .acquire(|| Some(BOOT.into()), &helper(), now())
            .unwrap();
        let whole = std::fs::read(&path).unwrap();
        // Another reader that lets no one replace the file.
        let reader = locked.then(|| {
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(share)
                .open(&path)
                .unwrap()
        });
        drop(lease);
        drop(reader);
        let kept = std::fs::read(&path).unwrap();
        let marker = Marker::bind(&kept).unwrap().unwrap();
        assert_eq!(marker.latched, !locked);
        assert_eq!(kept == whole, locked);
        assert_eq!(temporary.exists(), locked);
        assert!(!releases(&file), "latched");
        file.reconcile(|| Some(LATER_BOOT.into()), now()).unwrap();
        assert!(!path.exists());
    }
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn the_marker_refuses_without_a_boot_or_with_unreadable_evidence() {
    let directory = scratch("marker-refusal");
    let file = MarkerFile::new(&directory);
    let path = directory.join(FILE);
    // No boot identity: nothing is created.
    let refused = file.acquire(|| None, &helper(), now()).err().unwrap();
    assert_eq!(refused.reason, "WindowsBootIdentityUnavailable");
    assert!(!path.exists());
    // Nor with one that is unreadable or later than a minute from now.
    for boot in ["not a boot", "2026-12-18T00:01:00.0000001Z"] {
        let refused = file
            .acquire(|| Some(boot.into()), &helper(), now())
            .err()
            .unwrap();
        assert_eq!(refused.reason, "WindowsBootIdentityUnavailable", "{boot}");
        assert!(!path.exists(), "{boot}");
    }
    // Malformed evidence is an observation failure and stays, in a later boot
    // too: managed discards only a marker it can read.
    let whole = previous().encode();
    for malformed in ["", &whole[..whole.len() / 2], "{ not json"] {
        std::fs::write(&path, malformed).unwrap();
        let refused = file
            .acquire(|| Some(LATER_BOOT.into()), &helper_after_boot(), now())
            .err()
            .unwrap();
        assert_eq!(refused.reason, "WindowsOwnershipObservationFailed");
        assert!(path.exists());
    }
    // An oversized marker too.
    std::fs::write(&path, vec![b' '; 16_385]).unwrap();
    assert_eq!(
        file.acquire(|| Some(LATER_BOOT.into()), &helper_after_boot(), now())
            .err()
            .unwrap()
            .reason,
        "WindowsOwnershipObservationFailed"
    );
    // A prior marker is not discarded without a readable boot.
    std::fs::write(&path, previous().encode()).unwrap();
    assert_eq!(
        file.acquire(|| None, &helper(), now())
            .err()
            .unwrap()
            .reason,
        "WindowsOwnershipObservationFailed"
    );
    assert!(path.exists());
    let _ = std::fs::remove_dir_all(directory);
}

fn previous() -> Marker {
    Marker {
        version: 1,
        boot_identity: Some(BOOT.into()),
        helper_process_id: 4321,
        helper_started_at: helper().started_at,
        helper_version: Some("0.0.0".into()),
        executable_path_hash: Some("AB".repeat(32)),
        owner_created_at: None,
        latched: false,
    }
}

/// The native members never change what managed binds or discards, and one
/// that does not read keeps the marker of this boot.
#[test]
fn an_unreadable_native_member_proves_nothing() {
    let native = |members: &str| {
        let json = previous().encode();
        let json = json.replace(r#","OwnerCreatedAt":null,"Latched":false"#, members);
        Marker::bind(json.as_bytes()).unwrap().unwrap()
    };
    assert_eq!(native(""), previous());
    let created = time::parse_offset("2026-12-17T07:59:30.5Z");
    assert_eq!(
        native(r#","OwnerCreatedAt":"2026-12-17T07:59:30.5+00:00""#).owner_created_at,
        created
    );
    for unreadable in ["7", "null", r#""yesterday""#, r#""2026-12-17T07:59:30""#] {
        let marker = native(&format!(r#","OwnerCreatedAt":{unreadable}"#));
        assert_eq!(marker.owner_created_at, None, "{unreadable}");
    }
    for latched in ["true", "null", "0", r#""false""#] {
        let marker = native(&format!(r#","Latched":{latched}"#));
        assert!(marker.latched, "{latched}");
        let later = Ticks(now().0 + 864_000_000_000);
        assert!(can_discard(
            Some(&marker),
            "2026-12-18T12:00:00.0000000Z",
            later
        ));
    }
}

#[test]
fn the_status_file_is_replaced_whole() {
    let directory = scratch("status");
    let file = snap_tap_file(&directory, 7);
    assert!(file.path().ends_with("snap-tap-status-7.json"));
    let status = |state| Status {
        state,
        updated_at: now(),
        process_id: 9,
        failure: None,
        driver: None,
    };
    file.write(&status(State::Starting)).unwrap();
    // A reader holding the old file open with delete sharing does not block
    // the replacement.
    let reader = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(7)
            .open(file.path())
            .unwrap()
    };
    file.write(&status(State::Armed)).unwrap();
    drop(reader);
    assert_eq!(
        std::fs::read_to_string(file.path()).unwrap(),
        status(State::Armed).encode()
    );
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(directory);
}

pub(super) type Written = Arc<Mutex<Vec<Status>>>;

pub(super) fn publisher(fail: bool) -> (Publisher, Written) {
    let written = Written::default();
    let sink = Arc::clone(&written);
    let publisher = Publisher::start(
        Box::new(move |status: &Status| {
            if fail {
                return Err(std::io::Error::other("scripted"));
            }
            sink.lock().unwrap().push(status.clone());
            Ok(())
        }),
        9,
        now,
    )
    .unwrap();
    (publisher, written)
}

#[test]
fn the_publisher_drops_repeats_and_returns_a_terminal_failure() {
    let (mut publisher, written) = publisher(false);
    publisher.publish(State::WaitingForRelease, None);
    publisher.publish(State::WaitingForRelease, None);
    let failure = Failure::worker("Admission", "CompetingController", false);
    publisher.publish(State::Unavailable, Some(failure.clone()));
    let Finished { failed, terminal } = publisher.finish(Duration::from_secs(5));
    assert!(!failed);
    let written = written.lock().unwrap();
    assert_eq!(written.last().unwrap().state, State::Unavailable);
    assert!(written.len() <= 2);
    assert_eq!(terminal.unwrap().failure, Some(failure));

    let (mut publisher, _) = self::publisher(false);
    publisher.publish(State::Off, None);
    assert!(publisher.finish(Duration::from_secs(5)).terminal.is_none());
}

/// The Razer-driver projection depends on the function key's knowledge, so
/// a repeated state is written again once that knowledge changes, and only
/// then.
#[test]
fn a_change_of_function_key_knowledge_is_published_again() {
    let (mut publisher, written) = publisher(false);
    let wait_for = |count: usize| {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while written.lock().unwrap().len() < count && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(written.lock().unwrap().len(), count);
    };
    publisher.publish(State::Armed, None);
    wait_for(1);
    publisher.publish(State::Armed, None);
    publisher.set_function_key_known(true);
    publisher.publish(State::Armed, None);
    wait_for(2);
    publisher.publish(State::Armed, None);
    assert!(!publisher.finish(Duration::from_secs(5)).failed);
    assert_eq!(written.lock().unwrap().len(), 2);
}

#[test]
fn a_failed_write_marks_the_publisher_failed() {
    let (mut publisher, _) = publisher(true);
    publisher.publish(State::WaitingForRelease, None);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !publisher.failed() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(publisher.failed());
    let finished = publisher.finish(Duration::from_secs(5));
    assert!(finished.failed);
    assert!(finished.terminal.is_none());
}

#[test]
fn a_writer_still_busy_at_finish_marks_the_publisher_failed() {
    let gate = Arc::new(Mutex::new(()));
    let held = gate.lock().unwrap();
    let blocked = Arc::clone(&gate);
    let mut publisher = Publisher::start(
        Box::new(move |_: &Status| {
            drop(blocked.lock().unwrap());
            Ok(())
        }),
        9,
        now,
    )
    .unwrap();
    publisher.publish(State::Off, None);
    assert!(publisher.finish(Duration::from_millis(50)).failed);
    drop(held);
}

#[test]
fn a_stop_or_a_lost_supervisor_stops_the_worker() {
    let supervisor = Arc::new(());
    let stop = Stop {
        flag: Arc::new(AtomicBool::new(false)),
        supervisor: Arc::downgrade(&supervisor),
    };
    assert!(!stop.requested());
    stop.flag.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(stop.requested());
    stop.flag.store(false, std::sync::atomic::Ordering::SeqCst);
    drop(supervisor);
    assert!(stop.requested());
}

#[test]
fn a_worker_thread_that_ends_without_reporting_is_a_panic() {
    let (report, exit) = std::sync::mpsc::sync_channel(1);
    let thread = std::thread::spawn(move || {
        let _report = report;
        panic!("scripted worker panic");
    });
    let mut running = super::HookThread {
        stop: Arc::new(AtomicBool::new(false)),
        exit,
        thread: Some(thread),
    };
    let exit = super::Running::wait(&mut running, Duration::from_secs(5)).unwrap();
    assert_eq!(exit.code, super::PANICKED);
    assert!(exit.terminal.is_none());
    assert!(running.thread.is_none(), "the thread was joined");
}
