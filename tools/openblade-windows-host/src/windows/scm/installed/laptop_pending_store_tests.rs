//! The laptop-control pending record on real files in an owner directory:
//! the staged replace, compare-and-swap, the writer gate and the fail-closed
//! reads.
use super::super::fixture::{OwnerRoot, Program, reservation};
use super::*;

const OWNER: char = '4';

fn on_disk(root: &OwnerRoot, name: &str) -> Option<Vec<u8>> {
    std::fs::read(root.path(name)).ok()
}

#[test]
fn a_record_survives_the_process_that_wrote_it() {
    let root = OwnerRoot::new("laptop-round-trip");
    let store = root.active(OWNER);
    assert_eq!(store.laptop_pending_read().unwrap(), None);
    store.laptop_pending_replace(None, b"first").unwrap();
    store
        .laptop_pending_replace(Some(b"first"), b"second")
        .unwrap();
    assert_eq!(on_disk(&root, RECORD).unwrap(), b"second");
    assert_eq!(on_disk(&root, STAGE), None);
    drop(store);
    // A later process, before it activates, reads exactly what was written.
    let later = root.store().unwrap();
    assert_eq!(later.laptop_pending_read().unwrap().unwrap(), b"second");
}

/// A record of one advisory entry that `nonce` asked for.
fn asked_by(nonce: char) -> Vec<u8> {
    let owner = nonce.to_string().repeat(64);
    format!(
        r#"{{"Version":2,"Machine":"HOST","Identity":"RZ09-0581|1532:02E0","Entries":[{{"Requested":{{"Control":2,"Enabled":true,"FunctionKeyMode":null}},"ReconciliationRequired":false,"Owner":"{owner}"}}]}}"#
    )
    .into_bytes()
}

/// Another native version's Service, a later generation, reads and replaces
/// what an earlier owner of the same history asked for. An owner that the
/// history never made Active is refused in both directions.
#[test]
fn a_later_generation_reads_a_known_owner_only() {
    let root = OwnerRoot::new("laptop-generation");
    let mut store = root.active(OWNER);
    assert!(store.laptop_pending_replace(None, &asked_by('5')).is_err());
    assert_eq!(on_disk(&root, RECORD), None);
    store
        .laptop_pending_replace(None, &asked_by(OWNER))
        .unwrap();
    store.retire_unhurried().unwrap();
    drop(store);
    let mut later = root.store().unwrap();
    assert_eq!(
        later.laptop_pending_read().unwrap().unwrap(),
        asked_by(OWNER)
    );
    let mut next = reservation('5');
    next.process = "18:1".into();
    later.activate_injected(next).unwrap();
    later
        .laptop_pending_replace(Some(&asked_by(OWNER)), &asked_by('5'))
        .unwrap();
    std::fs::write(root.path(RECORD), asked_by('6')).unwrap();
    assert!(later.laptop_pending_read().is_err());
}

#[test]
fn a_replace_is_compare_and_swap_on_the_bytes_it_read() {
    let root = OwnerRoot::new("laptop-cas");
    let store = root.active(OWNER);
    store.laptop_pending_replace(None, b"first").unwrap();
    assert!(store.laptop_pending_replace(None, b"other").is_err());
    std::fs::write(root.path(RECORD), b"changed").unwrap();
    assert!(
        store
            .laptop_pending_replace(Some(b"first"), b"second")
            .is_err()
    );
    assert_eq!(on_disk(&root, RECORD).unwrap(), b"changed");
    assert_eq!(on_disk(&root, STAGE), None);
}

#[test]
fn only_this_processs_active_owner_writes() {
    let root = OwnerRoot::new("laptop-writer");
    let mut store = root.store().unwrap();
    assert_eq!(store.laptop_pending_read().unwrap(), None);
    assert!(store.laptop_pending_replace(None, b"first").is_err());
    store.activate_injected(reservation(OWNER)).unwrap();
    store.laptop_pending_replace(None, b"first").unwrap();
    store.retire_unhurried().unwrap();
    assert!(
        store
            .laptop_pending_replace(Some(b"first"), b"second")
            .is_err()
    );
    assert_eq!(on_disk(&root, RECORD).unwrap(), b"first");
}

#[test]
fn a_leftover_stage_or_an_oversized_record_refuses_reads_and_is_kept() {
    let root = OwnerRoot::new("laptop-stage");
    let store = root.active(OWNER);
    std::fs::write(root.path(STAGE), b"evidence").unwrap();
    assert!(store.laptop_pending_read().is_err());
    assert!(store.laptop_pending_replace(None, b"first").is_err());
    assert_eq!(on_disk(&root, STAGE).unwrap(), b"evidence");
    std::fs::remove_file(root.path(STAGE)).unwrap();
    std::fs::write(root.path(RECORD), vec![b' '; MAX_BYTES + 1]).unwrap();
    assert!(store.laptop_pending_read().is_err());
    std::fs::write(root.path(RECORD), vec![b' '; MAX_BYTES]).unwrap();
    assert_eq!(
        store.laptop_pending_read().unwrap().unwrap().len(),
        MAX_BYTES
    );
    // Nothing outside managed's bound is ever written.
    let expected = vec![b' '; MAX_BYTES];
    assert!(
        store
            .laptop_pending_replace(Some(&expected), &vec![b' '; MAX_BYTES + 1])
            .is_err()
    );
    assert!(store.laptop_pending_replace(Some(&expected), b"").is_err());
}

#[test]
fn a_failed_publication_leaves_the_stage_refusing_reads() {
    let root = OwnerRoot::new("laptop-crash");
    let mut store = root.active(OWNER);
    store.history_boundary = Some(Arc::new(|at| {
        if at == "laptop-pending:flushed" {
            return Err(io::ErrorKind::StorageFull.into());
        }
        Ok(())
    }));
    assert!(store.laptop_pending_replace(None, b"first").is_err());
    assert_eq!(on_disk(&root, RECORD), None);
    assert_eq!(on_disk(&root, STAGE).unwrap(), b"first");
    assert!(store.laptop_pending_read().is_err());
}

/// The claim of an interrupted replace never returned, so its setter was never
/// sent. After a clean end the next process removes the stage before it reads
/// the record; a stage beside a record it cannot read, or one that no replace
/// wrote, stays and keeps refusing.
#[test]
fn a_later_start_removes_the_stage_of_a_replace_that_never_happened() {
    const READABLE: &[u8] =
        br#"{"Version":2,"Machine":"HOST","Identity":"RZ09-0581|1532:02E0","Entries":[]}"#;
    let link = std::env::temp_dir().join(format!("openblade-stage-{}", std::process::id()));
    for (tag, record, keeps) in [
        ("none", None, false),
        ("readable", Some(READABLE), false),
        ("unreadable", Some(&b"{"[..]), true),
        ("linked", Some(READABLE), true),
    ] {
        let root = OwnerRoot::new(&format!("laptop-leftover-{tag}"));
        let mut store = root.active(OWNER);
        if let Some(record) = record {
            store.laptop_pending_replace(None, record).unwrap();
        }
        store.history_boundary = Some(Arc::new(|at| {
            if at == "laptop-pending:written" {
                return Err(io::ErrorKind::StorageFull.into());
            }
            Ok(())
        }));
        assert!(store.laptop_pending_replace(record, b"next").is_err());
        store.history_boundary = None;
        store.retire_unhurried().unwrap();
        drop(store);
        if tag == "linked" {
            std::fs::hard_link(root.path(STAGE), &link).unwrap();
        }
        let mut later = root.store().unwrap();
        let clean = continuity::clean_end(&crate::native_package::Undrained::of(&[]), &mut later);
        let unclean = Err(continuity::Unclean::UnretiredOwner);
        assert!(continuity::fold_earlier(&unclean, &later, &[]).is_empty());
        assert!(later.laptop_pending_read().is_err(), "{tag}");
        let failures = continuity::fold_earlier(&clean, &later, &[]);
        assert_eq!(failures.len(), usize::from(keeps), "{tag}");
        assert_eq!(on_disk(&root, STAGE).is_some(), keeps, "{tag}");
        assert_eq!(on_disk(&root, RECORD).as_deref(), record, "{tag}");
        if !keeps {
            assert_eq!(later.laptop_pending_read().unwrap().as_deref(), record);
            assert!(continuity::fold_earlier(&clean, &later, &[]).is_empty());
        }
    }
    let _ = std::fs::remove_file(link);
}

/// A program that keeps the record open costs the change that waited for it.
/// The record and its reads stay as they were, and the next change is stored.
#[test]
fn a_held_record_costs_only_the_replace() {
    let root = OwnerRoot::new("laptop-held-record");
    let mut store = root.active(OWNER);
    store.laptop_pending_replace(None, b"first").unwrap();
    let (program, path) = (Program::default(), root.path(RECORD));
    let holder = program.clone();
    store.before_each_try(move |number| {
        if number == 1 {
            holder.opens(&path);
        }
        Ok(())
    });
    let error = store
        .laptop_pending_replace(Some(b"first"), b"second")
        .unwrap_err();
    assert!(certainly_not_stored(&error), "{error:?}");
    assert_eq!(on_disk(&root, STAGE), None);
    assert_eq!(store.laptop_pending_read().unwrap().unwrap(), b"first");
    program.closes();
    store
        .laptop_pending_replace(Some(b"first"), b"third")
        .unwrap();
    assert_eq!(on_disk(&root, RECORD).unwrap(), b"third");
}

/// Somebody who does not answer for the stage costs a bounded wait. The stage
/// can then neither be renamed nor removed, so it stays as evidence, and the
/// record keeps its bytes.
#[test]
fn a_held_stage_ends_the_replace_and_leaves_the_record() {
    let root = OwnerRoot::new("laptop-held");
    let mut store = root.active(OWNER);
    store.laptop_pending_replace(None, b"first").unwrap();
    let (program, path) = (Program::default(), root.path(STAGE));
    let holder = program.clone();
    store.before_each_try(move |number| {
        if number == 1 {
            holder.holds(&path);
        }
        Ok(())
    });
    let error = store
        .laptop_pending_replace(Some(b"first"), b"second")
        .unwrap_err();
    assert!(crate::held_file::changed_nothing(&error), "{error:?}");
    assert!(!certainly_not_stored(&error));
    program.closes();
    assert_eq!(on_disk(&root, RECORD).unwrap(), b"first");
    assert_eq!(on_disk(&root, STAGE).unwrap(), b"second");
    assert!(store.laptop_pending_read().is_err());
}
