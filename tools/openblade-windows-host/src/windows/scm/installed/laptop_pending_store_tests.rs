//! The laptop-control pending record on real files in an owner directory:
//! the staged replace, compare-and-swap, the writer gate and the fail-closed
//! reads.
use super::super::fixture::{OwnerRoot, reservation};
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
    store.retire_active(record_end()).unwrap();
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
