//! The custody proof and the steps of an activation beside programs that have
//! the files open, on real files.
use super::super::{
    fixture::{OwnerRoot, reservation},
    history::{RECORD_STAGES, record_name},
};
use super::*;
use crate::native_owner_record::RUN;
use crate::{
    held_file::{is_held, while_held},
    sealed_files::RECORD_TIME,
};
use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt, time::Duration};

/// A handle on `name` that shares nothing, on a new file where there is none.
fn hold(root: &OwnerRoot, name: &str) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(root.path(name))
        .unwrap()
}

/// The phases of the owner records on the disk.
fn phases(root: &OwnerRoot) -> Vec<Phase> {
    (1..)
        .map_while(|at| std::fs::read(root.path(&record_name(at))).ok())
        .map(|bytes| Record::parse(&bytes).unwrap().phase)
        .collect()
}

/// A program that only reads the record, before the process opens it or
/// after, neither keeps the history from being read nor spoils the proof. No
/// program can change the record while the process lives.
#[test]
fn the_record_that_ends_the_history_stays_in_hand() {
    let root = OwnerRoot::new("custody-kept");
    let mut store = root.active('4');
    store.retire_unhurried().unwrap();
    drop(store);
    let last = root.path(&record_name(4));
    let before = File::open(&last).unwrap();
    let store = root.store().unwrap();
    let after = File::open(&last).unwrap();
    drop((before, after));
    for changed in [
        OpenOptions::new().write(true).open(&last).map(drop),
        std::fs::remove_file(&last),
        std::fs::rename(&last, root.path("elsewhere")),
        OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&last)
            .map(drop),
    ] {
        assert!(is_held(&changed.unwrap_err()));
    }
    store.verify_journal_custody().unwrap();
}

/// A reader of the last record that locks all of its bytes.
fn locked(root: &OwnerRoot) -> File {
    let reader = File::open(root.path(&record_name(2))).unwrap();
    reader.try_lock().unwrap();
    reader
}

/// Whoever may read the record may also lock its bytes. That is no change of
/// it, whether the process has the record in hand or takes it only now, and
/// it hides none.
#[test]
fn a_lock_on_the_last_record_is_read_past() {
    let root = OwnerRoot::new("custody-locked");
    let store = root.active('4');
    let reader = locked(&root);
    let record = root.path(&record_name(2));
    assert!(std::fs::read(&record).is_err());
    store.verify_journal_custody().unwrap();
    store.last_file.published();
    store.hold_last().unwrap();
    store.verify_journal_custody().unwrap();
    drop(reader);
    store.last_file.release();
    let mut bytes = std::fs::read(&record).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&record, bytes).unwrap();
    let _reader = locked(&root);
    assert!(store.verify_journal_custody().is_err());
}

/// The handle in hand proves the record's bytes only. That the record is still
/// the only file of its name, and protected, is proved each time, whatever
/// somebody has locked.
#[test]
fn the_record_in_hand_is_still_proved_to_be_the_record() {
    for change in ["protection", "link", "name"] {
        let root = OwnerRoot::new(&format!("custody-proof-{change}"));
        let mut store = root.active('4');
        let _reader = locked(&root);
        store.verify_journal_custody().unwrap();
        let other = root.path("other");
        match change {
            "protection" => {
                store.verifier = Some(Arc::new(|file| {
                    let path = String::from_utf16(&paths::final_path(file)?).unwrap();
                    let refused = path.ends_with(&record_name(2));
                    if refused { Err(deny()) } else { Ok(()) }
                }));
            }
            "link" => std::fs::hard_link(root.path(&record_name(2)), other).unwrap(),
            _ => {
                std::fs::write(&other, store.last.as_ref().unwrap().bytes()).unwrap();
                store.last_file.read(Some(File::open(other).unwrap()));
            }
        }
        assert!(store.verify_journal_custody().is_err(), "{change}");
    }
}

/// Between the publication of a record and the first proof of it another
/// program can take the file. That is no change of the custody, however long
/// it lasts. What it did to the record is one.
#[test]
fn a_new_record_that_somebody_took_is_proved_later() {
    for changed in [false, true] {
        let root = OwnerRoot::new(&format!("custody-taken-{changed}"));
        let store = root.active('4');
        // As if the process had not looked since it published the record.
        store.last_file.published();
        let mut holder = hold(&root, &record_name(2));
        store.verify_journal_custody().unwrap();
        assert!(is_held(&store.hold_last().unwrap_err()));
        if changed {
            holder.write_all(b"changed").unwrap();
        }
        store.verify_journal_custody().unwrap();
        drop(holder);
        assert_eq!(store.verify_journal_custody().is_err(), changed);
        assert_eq!(store.hold_last().is_err(), changed);
    }
}

/// Only a record of this process has that excuse. One that it read is in its
/// hand, so without it the custody is gone.
#[test]
fn a_record_that_was_read_has_no_such_excuse() {
    let root = OwnerRoot::new("custody-read");
    drop(root.active('4'));
    let store = root.store().unwrap();
    store.last_file.release();
    let holder = hold(&root, &record_name(2));
    assert!(store.verify_journal_custody().is_err());
    drop(holder);
    store.verify_journal_custody().unwrap();
}

/// A history that somebody holds without sharing is read once they let go,
/// and refused at the end of the time.
#[test]
fn a_start_reads_a_history_that_was_held_for_a_moment() {
    let root = OwnerRoot::new("custody-start");
    let mut store = root.active('4');
    store.retire_unhurried().unwrap();
    drop(store);
    for name in ["writer.lock", &record_name(1), &record_name(4)] {
        let holder = hold(&root, name);
        let started = Instant::now();
        let time = Duration::from_millis(200);
        let refused = while_held(started + time, is_held, || root.store());
        assert!(is_held(&refused.err().unwrap()), "{name}");
        assert!(started.elapsed() >= time, "{name}: it was tried once");
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(time);
            drop(holder);
        });
        let end = Instant::now() + Duration::from_secs(60);
        while_held(end, is_held, || root.store()).unwrap();
        letting_go.join().unwrap();
    }
}

/// An activation that meets a holder at one of its steps changes nothing
/// more, says that nothing is in doubt and does not wait. The next try takes
/// the steps that are left, and none twice.
#[test]
fn an_activation_goes_on_after_each_step_that_met_a_holder() {
    for reached in 0..2 {
        let root = OwnerRoot::new(&format!("custody-steps-{reached}"));
        let mut store = root.store().unwrap();
        let holders: Arc<Mutex<Vec<File>>> = Arc::default();
        if reached == 0 {
            *holders.lock().unwrap() = RECORD_STAGES.map(|stage| hold(&root, stage)).into();
        } else {
            // They take the stages once the reservation is in place.
            let (taken, path) = (holders.clone(), root.path(""));
            store.history_boundary = Some(Arc::new(move |step| {
                let mut taken = taken.lock().unwrap();
                if step == "owner:verified" && taken.is_empty() {
                    *taken = RECORD_STAGES
                        .map(|stage| {
                            OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .share_mode(0)
                                .open(path.join(stage))
                                .unwrap()
                        })
                        .into();
                }
                Ok(())
            }));
        }
        for _ in 0..2 {
            let started = Instant::now();
            let failure = store.activate_injected(reservation('4')).unwrap_err();
            assert!(started.elapsed() < RECORD_TIME, "it waited for the holder");
            assert!(!failure.in_doubt && is_held(&failure.cause), "{failure:?}");
            assert_eq!(phases(&root), RUN[..reached]);
            store.verify_journal_custody().unwrap();
        }
        store.history_boundary = None;
        holders.lock().unwrap().clear();
        // Another process of this generation does not go on from its run.
        if reached == 1 {
            let mut other = reservation('4');
            other.nonce = "5".repeat(64);
            assert!(store.activate_injected(other).is_err());
            assert_eq!(phases(&root), RUN[..reached]);
        }
        store.activate_injected(reservation('4')).unwrap();
        assert_eq!(phases(&root), RUN[..2]);
        store.retire_unhurried().unwrap();
        assert_eq!(phases(&root), RUN);
        assert!(store.activate_injected(reservation('4')).is_err());
    }
}

/// A program that holds only the first stage holds nobody up: the run goes
/// through the second one.
#[test]
fn an_activation_takes_the_second_stage_beside_a_holder_of_the_first() {
    let root = OwnerRoot::new("custody-second-stage");
    let mut store = root.store().unwrap();
    let _holder = hold(&root, RECORD_STAGES[0]);
    store.activate_injected(reservation('4')).unwrap();
    assert_eq!(phases(&root), RUN[..2]);
}

/// The last step is the proof of the Active record. Until it succeeds the
/// activation has not, although nothing is in doubt.
#[test]
fn an_activation_ends_with_its_record_in_hand() {
    let root = OwnerRoot::new("custody-hand");
    let mut store = root.active('4');
    store.last_file.published();
    let holder = hold(&root, &record_name(2));
    let failure = store.activate_injected(reservation('4')).unwrap_err();
    assert!(!failure.in_doubt && is_held(&failure.cause), "{failure:?}");
    drop(holder);
    store.activate_injected(reservation('4')).unwrap();
    assert_eq!(phases(&root), RUN[..2]);
}

/// The process ends, or stops, while its run is only reserved: nothing was
/// opened, and the next one goes on after it.
#[test]
fn a_run_left_reserved_by_a_holder_was_never_opened() {
    for stops in [false, true] {
        let root = OwnerRoot::new(&format!("custody-reserved-{stops}"));
        let mut store = root.store().unwrap();
        let (taken, path) = (Arc::new(Mutex::new(Vec::new())), root.path(""));
        let holders = taken.clone();
        store.history_boundary = Some(Arc::new(move |step| {
            if step == "owner:verified" {
                let stages = RECORD_STAGES.map(|stage| File::create_new(path.join(stage)).unwrap());
                taken.lock().unwrap().extend(stages);
            }
            Ok(())
        }));
        assert!(store.activate_injected(reservation('4')).is_err());
        store.history_boundary = None;
        if stops {
            store.retire_unhurried().unwrap();
        }
        drop(store);
        holders.lock().unwrap().clear();
        assert_eq!(phases(&root), RUN[..1]);
        let mut next = root.store().unwrap();
        let undrained = crate::native_package::Undrained::of(&[]);
        assert!(continuity::clean_end(&undrained, &mut next).is_ok());
        let later = Record {
            process: "18:2".into(),
            nonce: "5".repeat(64),
            ..reservation('4')
        };
        next.activate_injected(later).unwrap();
    }
}
