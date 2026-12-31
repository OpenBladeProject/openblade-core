//! Real renames and deletes against real oplocks on NTFS fixtures.
use super::*;
use crate::windows_protected_path::oplock_tests::{Fixture, Oplock};
use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES,
};

/// An end that no test reaches.
fn later() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

/// A file of the fixture, held as a fold holds a record.
fn held_open(fixture: &Fixture, name: &str) -> File {
    std::fs::OpenOptions::new()
        .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
        .share_mode(0)
        .open(fixture.0.join(name))
        .unwrap()
}

fn assert_held(error: &io::Error) {
    assert_eq!(
        error.raw_os_error(),
        Some(ERROR_OPLOCK_BREAK_IN_PROGRESS as i32),
        "{error:?}"
    );
    assert!(outlasted(error) && changed_nothing(error));
}

/// A step waits only for a holder, and only until its end.
#[test]
fn a_held_step_is_taken_again_until_its_end() {
    let held = || io::Error::from_raw_os_error(ERROR_OPLOCK_BREAK_IN_PROGRESS as i32);
    let mut tries = 0;
    let taken = while_held(later(), is_held, || {
        tries += 1;
        if tries < 3 { Err(held()) } else { Ok(tries) }
    });
    assert_eq!(taken.unwrap(), 3);
    for (until, failure, expected) in [
        (Instant::now(), held(), true),
        (later(), io::ErrorKind::PermissionDenied.into(), false),
    ] {
        let mut failure = Some(failure);
        let error =
            while_held(until, is_held, || Err::<(), _>(failure.take().unwrap())).unwrap_err();
        assert_eq!(is_held(&error), expected);
    }
}

#[test]
fn a_rename_ends_at_its_bound_and_leaves_the_file_where_it_was() {
    let fixture = Fixture::new();
    let stage = fixture.file("stage.pending");
    let file = held_open(&fixture, "stage.pending");
    let holder = Oplock::attributes(&stage);
    let started = Instant::now();
    let error = rename_new(&fixture.parent(), &file, "sealed.bin", later()).unwrap_err();
    assert_held(&error);
    assert!(started.elapsed() < BOUNDS.holder + BOUNDS.cancel);
    assert!(holder.break_requested());
    assert!(stage.exists() && !fixture.0.join("sealed.bin").exists());
    // The same handle works once the holder let go.
    drop(holder);
    rename_new(&fixture.parent(), &file, "sealed.bin", later()).unwrap();
    assert!(!stage.exists() && fixture.0.join("sealed.bin").exists());
}

/// The holder may have the file itself or the one it replaces.
#[test]
fn a_replacing_rename_ends_at_its_bound_and_replaces_nothing_by_then() {
    for held in ["stage.pending", "record.bin"] {
        let fixture = Fixture::new();
        let stage = fixture.0.join("stage.pending");
        let record = fixture.0.join("record.bin");
        std::fs::write(&stage, b"next").unwrap();
        std::fs::write(&record, b"earlier").unwrap();
        let file = held_open(&fixture, "stage.pending");
        let directory = fixture.parent();
        let holder = Oplock::attributes(&fixture.0.join(held));
        let started = Instant::now();
        let error = rename_over(&directory, &file, "record.bin", later()).unwrap_err();
        assert_held(&error);
        assert!(started.elapsed() < BOUNDS.holder + BOUNDS.cancel, "{held}");
        assert!(holder.break_requested(), "{held}");
        assert!(stage.exists(), "{held}");
        assert_eq!(std::fs::read(&record).unwrap(), b"earlier", "{held}");
        drop(holder);
        rename_over(&directory, &file, "record.bin", later()).unwrap();
        drop(file);
        assert!(!stage.exists(), "{held}");
        assert_eq!(std::fs::read(&record).unwrap(), b"next", "{held}");
    }
}

/// Windows does not replace a file that anyone has open, however they share it.
/// The refusal comes at once, and is known to have changed nothing.
#[test]
fn a_file_that_is_open_is_not_replaced_and_changes_nothing() {
    let fixture = Fixture::new();
    let stage = fixture.0.join("stage.pending");
    let record = fixture.0.join("record.bin");
    std::fs::write(&stage, b"next").unwrap();
    std::fs::write(&record, b"earlier").unwrap();
    let file = held_open(&fixture, "stage.pending");
    let directory = fixture.parent();
    let reader = std::fs::File::open(&record).unwrap();
    let error = rename_over(&directory, &file, "record.bin", later()).unwrap_err();
    assert!(changed_nothing(&error) && !outlasted(&error), "{error:?}");
    assert!(error.to_string().contains("os error 5"), "{error}");
    assert!(stage.exists());
    assert_eq!(std::fs::read(&record).unwrap(), b"earlier");
    drop(reader);
    rename_over(&directory, &file, "record.bin", later()).unwrap();
    drop(file);
    assert_eq!(std::fs::read(&record).unwrap(), b"next");
}

/// The end the caller names holds for it, and so does the check of the place.
#[test]
fn a_replacing_rename_starts_in_time_and_in_its_directory() {
    let fixture = Fixture::new();
    fixture.file("stage.pending");
    let file = held_open(&fixture, "stage.pending");
    let error = rename_over(&fixture.parent(), &file, "record.bin", Instant::now()).unwrap_err();
    assert!(outlasted(&error) && changed_nothing(&error));
    assert!(!fixture.0.join("record.bin").exists());
    let elsewhere = Fixture::new();
    let error = rename_over(&elsewhere.parent(), &file, "record.bin", later()).unwrap_err();
    assert!(!changed_nothing(&error), "{error:?}");
}

#[test]
fn a_delete_ends_at_its_bound() {
    let fixture = Fixture::new();
    let record = fixture.file("record.bin");
    let holder = Oplock::attributes(&record);
    assert_held(&delete(held_open(&fixture, "record.bin"), later()).unwrap_err());
    assert!(holder.break_requested());
    drop(holder);
    assert!(record.exists());
    delete(held_open(&fixture, "record.bin"), later()).unwrap();
    assert!(!record.exists());
}

/// The caller's end shortens the wait for a holder, and after it nothing is
/// changed, held or not.
#[test]
fn nothing_waits_or_starts_past_the_end_the_caller_names() {
    let fixture = Fixture::new();
    let record = fixture.file("record.bin");
    let started = Instant::now();
    // On a machine that stalls here the end may have passed, which is an error.
    let bounds = Bounds::until(started + BOUNDS.holder / 2);
    assert!(!bounds.is_ok_and(|bounds| bounds.holder > BOUNDS.holder / 2));
    assert_eq!(Bounds::until(later()).unwrap().holder, BOUNDS.holder);
    let stage = held_open(&fixture, "record.bin");
    for ended in [
        rename_new(&fixture.parent(), &stage, "sealed.bin", started),
        delete(stage, started),
    ] {
        let error = ended.unwrap_err();
        assert!(outlasted(&error) && changed_nothing(&error));
        assert!(record.exists());
    }
}

/// A cancelled rename is judged by where the file is. It may have its new
/// name all the same, and then nothing is tried again.
#[test]
fn a_cancelled_rename_is_held_only_while_the_file_is_where_it_was() {
    let [before, published, elsewhere] = [&[1u16][..], &[2], &[3]];
    for cancelled in [true, false] {
        renamed(cancelled, before, published, published).unwrap();
        let error = renamed(cancelled, before, elsewhere, published).unwrap_err();
        assert!(!changed_nothing(&error), "{error:?}");
        let error = renamed(cancelled, before, before, published).unwrap_err();
        assert_eq!(changed_nothing(&error), cancelled, "{error:?}");
    }
}

#[test]
fn a_holder_that_acknowledges_promptly_costs_no_error() {
    let fixture = Fixture::new();
    let stage = fixture.file("stage.pending");
    let file = held_open(&fixture, "stage.pending");
    let _holder = Oplock::attributes(&stage).acknowledging_after(Duration::from_millis(20));
    rename_new(&fixture.parent(), &file, "sealed.bin", later()).unwrap();
}

/// A deleted name goes at once, so it can be created again and no reader
/// finds a name it cannot open.
#[test]
fn a_deleted_name_is_free_while_another_handle_still_has_the_file() {
    let fixture = Fixture::new();
    let record = fixture.file("record.bin");
    let other = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .open(&record)
        .unwrap();
    delete(held_open(&fixture, "record.bin"), later()).unwrap();
    assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(), 0);
    fixture.file("record.bin");
    drop(other);
    assert!(record.exists());
}

#[test]
fn a_rename_never_replaces_and_stays_in_its_directory() {
    let fixture = Fixture::new();
    let stage = fixture.file("stage.pending");
    std::fs::write(fixture.0.join("sealed.bin"), b"earlier").unwrap();
    let file = held_open(&fixture, "stage.pending");
    let error = rename_new(&fixture.parent(), &file, "sealed.bin", later()).unwrap_err();
    assert!(!outlasted(&error) && !changed_nothing(&error), "{error:?}");
    assert!(stage.exists());
    assert_eq!(
        std::fs::read(fixture.0.join("sealed.bin")).unwrap(),
        b"earlier"
    );
    // A file of another directory is not published in this one.
    let elsewhere = Fixture::new();
    assert!(rename_new(&elsewhere.parent(), &file, "other.bin", later()).is_err());
}

/// A cancellation that comes before the call waits does nothing, so one is
/// not enough.
#[test]
fn a_call_that_starts_to_wait_after_its_first_cancellation_is_cancelled_too() {
    let fixture = Fixture::new();
    let record = fixture.file("record.bin");
    let _holder = Oplock::attributes(&record);
    let bounds = Bounds {
        holder: Duration::from_millis(10),
        ..BOUNDS
    };
    let ended = within(&bounds, &held_open(&fixture, "record.bin"), |file| {
        thread::sleep(Duration::from_millis(200));
        mark_deleted(file)
    });
    assert!(matches!(ended, Ok(Ended::Cancelled)), "{ended:?}");
}

/// A call that no cancellation ends is left behind with an unknown outcome.
/// Its one change may still happen, and only on its own file.
#[test]
fn a_call_that_does_not_end_is_left_with_an_unknown_outcome() {
    let fixture = Fixture::new();
    let stage = fixture.file("stage.pending");
    let bounds = Bounds {
        holder: Duration::from_millis(10),
        cancel: Duration::from_millis(50),
    };
    let (release, released) = mpsc::channel::<()>();
    let (send, finished) = mpsc::channel();
    let file = held_open(&fixture, "stage.pending");
    let error = within(&bounds, &file, move |file| {
        let _ = released.recv();
        let renamed = paths::rename_same_directory(file, "sealed.bin", false);
        let _ = send.send(());
        renamed
    })
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(outlasted(&error) && !changed_nothing(&error));
    // The caller's handle closes at once, and the file is still held.
    drop(file);
    assert!(std::fs::File::open(&stage).is_err());
    release.send(()).unwrap();
    finished.recv_timeout(BOUNDS.cancel).unwrap();
    let sealed = fixture.0.join("sealed.bin");
    assert!(!stage.exists() && sealed.exists());
    // The thread closes its handle after that, and the fixture goes only then.
    let until = later();
    while let Err(error) = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&sealed)
    {
        assert!(Instant::now() < until, "{error:?}");
        thread::sleep(CANCEL_RETRY);
    }
}

#[test]
fn an_ordinary_error_is_returned_as_it_is() {
    let fixture = Fixture::new();
    fixture.file("record.bin");
    let file = held_open(&fixture, "record.bin");
    let ended = within(&BOUNDS, &file, |_| Err(io::Error::from_raw_os_error(5)));
    assert!(
        matches!(&ended, Ok(Ended::Returned(Err(error))) if error.raw_os_error() == Some(5)
            && !outlasted(error)),
        "{ended:?}"
    );
}
