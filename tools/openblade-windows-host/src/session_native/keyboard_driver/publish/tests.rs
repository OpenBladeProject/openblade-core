//! The driver statuses reach the files their scope names.
use std::{fs, path::PathBuf, time::Duration};

use openblade_platform_windows::snap_tap::profile::PROFILES;

use super::*;

fn scratch(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "openblade-keyboard-driver-publish-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    directory
}

/// The writer's bound in these tests. Production keeps `FINISH`; a loaded
/// CI runner can take longer than that to flush several write-through files,
/// and these tests check what was written, not how fast.
const SETTLE: Duration = Duration::from_secs(30);

fn clock() -> Ticks {
    Ticks(638_000_000_000_000_000)
}

fn read(directory: &std::path::Path, name: &str) -> Option<Status> {
    Status::decode(&fs::read(directory.join(name)).ok()?)
}

fn profile(product_id: &str) -> &'static Profile {
    PROFILES
        .iter()
        .find(|profile| profile.product_id == product_id)
        .unwrap()
}

#[test]
fn a_status_reaches_the_files_of_its_scope_with_the_model() {
    let directory = scratch("scope");
    let mut publish = DriverPublish::with_clock(&directory, 7, clock).unwrap();
    publish.configure(Features::BOTH);
    publish.set_profile(profile("02C6"));
    publish.publish(State::Armed, None);
    assert!(publish.finish_within(SETTLE));
    let joint = read(&directory, "keyboard-driver-status-7.json").unwrap();
    assert_eq!(joint.state, State::Armed);
    assert_eq!(joint.process_id, std::process::id());
    assert_eq!(
        joint.driver,
        Some(Driver {
            model: Some("Blade 16 - RZ09-0528"),
            experimental: true
        })
    );
    assert_eq!(
        read(&directory, "snap-tap-status-7.json"),
        Some(joint.clone())
    );
    // The row waits for its function key until it is known.
    let row = read(&directory, "function-row-status-7.json").unwrap();
    assert_eq!(row.state, State::WaitingForFunctionKey);
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn the_function_key_becoming_known_is_published_again() {
    let directory = scratch("known");
    let mut publish = DriverPublish::with_clock(&directory, 8, clock).unwrap();
    publish.configure(Features::FUNCTION_ROW);
    publish.set_profile(profile("02E0"));
    publish.publish(State::Armed, None);
    publish.set_function_key_known(true);
    publish.publish(State::Armed, None);
    assert!(publish.finish_within(SETTLE));
    assert_eq!(
        read(&directory, "function-row-status-8.json").map(|row| row.state),
        Some(State::Armed)
    );
    // A function-row-only scope leaves the SnapTap file alone.
    assert_eq!(read(&directory, "snap-tap-status-8.json"), None);
    let joint = read(&directory, "keyboard-driver-status-8.json").unwrap();
    assert_eq!(
        joint.driver,
        Some(Driver {
            model: Some("Blade 16 - RZ09-0581"),
            experimental: false
        })
    );
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn an_unsupported_row_is_written_to_its_own_file_at_once() {
    let directory = scratch("unsupported");
    let mut publish = DriverPublish::with_clock(&directory, 9, clock).unwrap();
    publish.function_row_unsupported(profile("029F"));
    assert!(!publish.failed());
    let row = read(&directory, "function-row-status-9.json").unwrap();
    assert_eq!(row.state, State::UnsupportedModel);
    assert_eq!(row.failure.as_ref().unwrap().reason, "UnsupportedModel");
    assert!(row.driver.unwrap().experimental);
    assert!(publish.finish_within(SETTLE));
    assert_eq!(read(&directory, "keyboard-driver-status-9.json"), None);
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn an_unwritten_unsupported_row_fails_the_writer() {
    let directory = scratch("unwritable");
    // A directory where the row's file goes refuses the replace.
    fs::create_dir_all(directory.join("function-row-status-10.json")).unwrap();
    let mut publish = DriverPublish::with_clock(&directory, 10, clock).unwrap();
    publish.function_row_unsupported(profile("029F"));
    assert!(publish.failed());
    // A failed write ends the writer at once, so the production wait holds.
    assert!(!publish.finish());
    let _ = fs::remove_dir_all(&directory);
}
