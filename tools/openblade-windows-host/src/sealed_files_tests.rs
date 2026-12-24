//! What a fold may publish and delete, on real files.
use super::*;
use crate::windows_protected_path::oplock_tests::{Fixture, Oplock};
use std::{
    cell::{Cell, RefCell},
    os::windows::fs::OpenOptionsExt,
};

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
    assert!(held_file::outlasted(&error.cause), "{error:?}");
    assert!(!error.in_doubt);
    assert!(text(&fixture, "sealed.bin").is_none());
    // The next fold meets the same holder, and one after it let go.
    let publish = || {
        plain(&fixture, |folder| {
            folder.publish("stage.pending", "sealed.bin", b"sealed")
        })
    };
    assert!(held_file::outlasted(&publish().unwrap_err().cause));
    drop(holder);
    publish().unwrap();
    assert_eq!(text(&fixture, "sealed.bin").unwrap(), b"sealed");
}

const STAGES: [&str; 2] = ["first.pending", "second.pending"];

/// `publish_record` for no longer than `time`.
fn record(fixture: &Fixture, time: Duration) -> Result<(), Unpublished> {
    Folder {
        directory: &fixture.parent(),
        check: &|_| Ok(()),
        until: Instant::now() + time,
        boundary: &|_| Ok(()),
    }
    .publish_record(STAGES, "record.bin", b"whole")
}

/// Only a failure after the rename leaves it open whether the file is there.
#[test]
fn a_failure_says_whether_the_file_may_be_in_place() {
    for (step, in_doubt) in [
        ("cleared", false),
        ("created", false),
        ("written", false),
        ("flushed", false),
        ("readback", false),
        ("renamed", true),
        ("verified", true),
    ] {
        let fixture = Fixture::new();
        let cut = |at: &str| {
            if at == step {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(())
        };
        let failure = folding(&fixture, &|_| Ok(()), &cut, |folder| {
            folder.publish_record(STAGES, "record.bin", b"whole")
        })
        .unwrap_err();
        assert_eq!(failure.cause.kind(), io::ErrorKind::Interrupted, "{step}");
        assert_eq!(failure.in_doubt, in_doubt, "{step}");
        assert_eq!(text(&fixture, "record.bin").is_some(), in_doubt, "{step}");
        // Not even the second stage was tried.
        assert!(text(&fixture, STAGES[1]).is_none(), "{step}");
    }
}

/// A record that may be in place is not published again, whatever the error
/// says about a holder.
#[test]
fn a_file_that_may_be_in_place_is_not_published_again() {
    let fixture = Fixture::new();
    let tries = Cell::new(0);
    let failure = folding(
        &fixture,
        &|_| Ok(()),
        &|step| {
            if step == "renamed" {
                return Err(io::Error::from_raw_os_error(32));
            }
            tries.set(tries.get() + u32::from(step == "cleared"));
            Ok(())
        },
        |folder| folder.publish_record(STAGES, "record.bin", b"whole"),
    )
    .unwrap_err();
    assert!(failure.in_doubt && held_file::is_held(&failure.cause));
    assert_eq!(tries.get(), 1);
}

/// What the stage holds is compared with what it should hold before it gets
/// its name. The handle that changes it here is the publication's own.
#[test]
fn a_stage_that_does_not_read_back_is_not_published() {
    let fixture = Fixture::new();
    let stage = RefCell::new(None);
    let failure = folding(
        &fixture,
        &|file| {
            *stage.borrow_mut() = Some(file.try_clone()?);
            Ok(())
        },
        &|step| {
            if step == "flushed" {
                let mut stage = stage.borrow_mut().take().unwrap();
                stage.rewind()?;
                stage.write_all(b"other")?;
            }
            Ok(())
        },
        |folder| folder.publish("stage.pending", "sealed.bin", b"whole"),
    )
    .unwrap_err();
    assert!(!failure.in_doubt, "{failure:?}");
    assert!(text(&fixture, "sealed.bin").is_none());
    assert_eq!(text(&fixture, "stage.pending").unwrap(), b"other");
}

/// Both stages are tried again while there is time, so a record outlives
/// whoever has them open for a moment.
#[test]
fn a_record_outlives_a_moments_holder_of_both_stages() {
    let fixture = Fixture::new();
    let holders = STAGES.map(|stage| {
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(fixture.file(stage))
            .unwrap()
    });
    let failure = record(&fixture, Duration::from_millis(200)).unwrap_err();
    assert!(!failure.in_doubt && held_file::changed_nothing(&failure.cause));
    assert!(text(&fixture, "record.bin").is_none());
    let letting_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        drop(holders);
    });
    record(&fixture, Duration::from_secs(60)).unwrap();
    letting_go.join().unwrap();
    assert_eq!(text(&fixture, "record.bin").unwrap(), b"whole");
}

/// A record goes through its second stage while the first is held, one left
/// earlier or one caught while it is new, and appears whole or not at all.
#[test]
fn a_record_takes_its_second_stage_while_the_first_is_held() {
    for (held, left) in [(0, true), (1, true), (2, true), (1, false), (2, false)] {
        let fixture = Fixture::new();
        let hold = |stage: &str| Oplock::attributes(&fixture.0.join(stage));
        let holders = RefCell::new(Vec::new());
        if left {
            for stage in &STAGES[..held] {
                fixture.file(stage);
                holders.borrow_mut().push(hold(stage));
            }
        }
        let ended = Folder {
            directory: &fixture.parent(),
            check: &|_| Ok(()),
            // Holders of both stages keep the record from being published.
            until: Instant::now() + Duration::from_secs(if held == 2 { 3 } else { 60 }),
            boundary: &|step| {
                let caught = holders.borrow().len();
                if step == "created" && caught < held {
                    holders.borrow_mut().push(hold(STAGES[caught]));
                }
                Ok(())
            },
        }
        .publish_record(STAGES, "record.bin", b"whole");
        if held == STAGES.len() {
            let failure = ended.unwrap_err();
            assert!(!failure.in_doubt && held_file::changed_nothing(&failure.cause));
            assert!(text(&fixture, "record.bin").is_none());
            holders.take();
            // The next publication takes the first stage again.
            record(&fixture, Duration::from_secs(60)).unwrap();
            assert!(text(&fixture, STAGES[0]).is_none());
        } else {
            ended.unwrap();
            assert!(text(&fixture, STAGES[1]).is_none());
        }
        assert_eq!(text(&fixture, "record.bin").unwrap(), b"whole");
    }
    // A handle that shares nothing holds a stage as well.
    let fixture = Fixture::new();
    let stage = fixture.file(STAGES[0]);
    let holder = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(stage)
        .unwrap();
    record(&fixture, Duration::from_secs(60)).unwrap();
    drop(holder);
    assert_eq!(text(&fixture, "record.bin").unwrap(), b"whole");
}

/// Both stages share one end: a holder of the first that takes all of the
/// time leaves none for the second, which is then not even opened.
#[test]
fn a_second_stage_gets_no_time_of_its_own() {
    let fixture = Fixture::new();
    let [first, second] = STAGES.map(|stage| Oplock::attributes(&fixture.file(stage)));
    let failure = record(&fixture, Duration::from_millis(500)).unwrap_err();
    assert!(held_file::outlasted(&failure.cause));
    assert!(first.break_requested());
    assert!(!second.break_requested());
    assert!(text(&fixture, "record.bin").is_none());
}

/// What nobody holds refuses once: a name that is taken, and a stage with
/// another protection.
#[test]
fn only_a_holder_sends_a_record_through_its_second_stage() {
    let fixture = Fixture::new();
    fixture.file("record.bin");
    let publish = |check: &dyn Fn(&File) -> io::Result<()>| {
        let refused = folding(&fixture, check, &|_| Ok(()), |folder| {
            folder.publish_record(STAGES, "record.bin", b"new")
        })
        .unwrap_err();
        assert!(!held_file::is_held(&refused.cause));
        assert!(text(&fixture, STAGES[1]).is_none());
        assert_eq!(text(&fixture, "record.bin").unwrap(), b"record");
        refused.in_doubt
    };
    // The taken name may be this publication's own, for all the caller knows.
    assert!(publish(&|_| Ok(())));
    assert!(text(&fixture, STAGES[0]).is_some());
    assert!(!publish(&|_| Err(denied("another protection"))));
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
        folder
            .publish("stage.pending", "sealed.bin", b"sealed")
            .map_err(Into::into),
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
