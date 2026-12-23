//! What a fold may publish and delete, on real files.
use super::*;
use crate::windows_protected_path::oplock_tests::{Fixture, Oplock};
use std::cell::{Cell, RefCell};

/// Runs `fold` over the fixture with the crash points and the protection
/// check given.
fn folding<T>(
    fixture: &Fixture,
    check: &dyn Fn(&File) -> io::Result<()>,
    boundary: &dyn Fn(&str) -> io::Result<()>,
    fold: impl FnOnce(&Folder<'_>) -> T,
) -> T {
    let directory = fixture.parent();
    fold(&Folder {
        directory: &directory,
        check,
        until: Instant::now() + Duration::from_secs(60),
        boundary,
    })
}
fn plain<T>(fixture: &Fixture, fold: impl FnOnce(&Folder<'_>) -> T) -> T {
    folding(fixture, &|_| Ok(()), &|_| Ok(()), fold)
}
fn text(fixture: &Fixture, name: &str) -> Option<Vec<u8>> {
    std::fs::read(fixture.0.join(name)).ok()
}

#[test]
fn a_published_file_replaces_no_other_and_no_stage_is_left_of_it() {
    let fixture = Fixture::new();
    fixture.file("stage.pending");
    plain(&fixture, |folder| {
        folder
            .publish("stage.pending", "sealed.bin", b"first")
            .unwrap();
        assert_eq!(folder.read("sealed.bin").unwrap(), b"first");
        assert!(text(&fixture, "stage.pending").is_none());
        assert!(
            folder
                .publish("stage.pending", "sealed.bin", b"second")
                .is_err()
        );
    });
    assert_eq!(text(&fixture, "sealed.bin").unwrap(), b"first");
}

#[test]
fn only_what_was_folded_is_deleted() {
    let fixture = Fixture::new();
    fixture.file("record.bin");
    plain(&fixture, |folder| {
        assert!(
            folder
                .delete("record.bin", |bytes| bytes == b"other")
                .is_err()
        );
        assert!(text(&fixture, "record.bin").is_some());
        folder
            .delete("record.bin", |bytes| bytes == b"record")
            .unwrap();
        assert!(text(&fixture, "record.bin").is_none());
        // It is already gone.
        folder.delete("record.bin", |_| panic!()).unwrap();
    });
}

/// A file with another protection, a hard link and a directory are no
/// records: none is read, deleted or replaced.
#[test]
fn a_file_that_is_no_protected_record_is_refused_and_kept() {
    let refused = |fixture: &Fixture, check: &dyn Fn(&File) -> io::Result<()>| {
        folding(fixture, check, &|_| Ok(()), |folder| {
            assert!(folder.read("record.bin").is_err());
            assert!(folder.delete("record.bin", |_| true).is_err());
            assert!(folder.publish("record.bin", "sealed.bin", b"new").is_err());
        });
        assert!(fixture.0.join("record.bin").exists());
        assert!(!fixture.0.join("sealed.bin").exists());
    };
    let protection = Fixture::new();
    protection.file("record.bin");
    refused(&protection, &|_| Err(denied("another protection")));
    let linked = Fixture::new();
    let record = linked.file("record.bin");
    std::fs::hard_link(&record, linked.0.join("other.bin")).unwrap();
    refused(&linked, &|_| Ok(()));
    let directory = Fixture::new();
    std::fs::create_dir(directory.0.join("record.bin")).unwrap();
    refused(&directory, &|_| Ok(()));
}

/// Anyone who may list the folder can catch the stage while it is new, for
/// its attributes alone. That costs the fold its bound and nothing else.
#[test]
fn a_stage_that_is_caught_while_it_is_new_ends_the_publication() {
    let fixture = Fixture::new();
    let holder = RefCell::new(None);
    let error = folding(
        &fixture,
        &|_| Ok(()),
        &|step| {
            if step == "created" {
                let stage = fixture.0.join("stage.pending");
                *holder.borrow_mut() = Some(Oplock::attributes(&stage));
            }
            assert_ne!(step, "renamed");
            Ok(())
        },
        |folder| folder.publish("stage.pending", "sealed.bin", b"sealed"),
    )
    .unwrap_err();
    assert!(held_file::outlasted(&error), "{error:?}");
    assert!(text(&fixture, "sealed.bin").is_none());
    // The next fold meets the same holder, and one after it let go.
    let publish = || {
        plain(&fixture, |folder| {
            folder.publish("stage.pending", "sealed.bin", b"sealed")
        })
    };
    assert!(held_file::outlasted(&publish().unwrap_err()));
    drop(holder);
    publish().unwrap();
    assert_eq!(text(&fixture, "sealed.bin").unwrap(), b"sealed");
}

/// A fold whose time is over opens, changes and deletes nothing more.
#[test]
fn a_fold_ends_with_its_time() {
    let fixture = Fixture::new();
    fixture.file("record.bin");
    let folder = Folder {
        directory: &fixture.parent(),
        check: &|_| Ok(()),
        until: Instant::now(),
        boundary: &|_| Ok(()),
    };
    for ended in [
        folder.publish("stage.pending", "sealed.bin", b"sealed"),
        folder.delete("record.bin", |_| true),
        folder.read("record.bin").map(drop),
    ] {
        assert!(held_file::outlasted(&ended.unwrap_err()));
    }
    assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(), 1);
}

/// Another program that opens the new file at once does not fail its
/// publication: nothing opens it again by name.
#[test]
fn a_new_file_that_another_program_opens_is_published() {
    let fixture = Fixture::new();
    let opened = Cell::new(None);
    folding(
        &fixture,
        &|_| Ok(()),
        &|step| {
            if step == "renamed" {
                // For its attributes, which no share mode refuses.
                opened.set(Some(Oplock::attributes(&fixture.0.join("sealed.bin"))));
            }
            Ok(())
        },
        |folder| folder.publish("stage.pending", "sealed.bin", b"sealed"),
    )
    .unwrap();
    assert!(opened.take().is_some());
}
