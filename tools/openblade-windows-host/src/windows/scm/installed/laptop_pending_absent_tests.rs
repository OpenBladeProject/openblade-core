//! A composition without the one-shot laptop controls cannot honour their
//! pending record, so it keeps the owner directory's complete-set refusal:
//! the record or its stage stops the owner Store from opening at all.
use super::fixture::OwnerRoot;

#[test]
fn a_composition_without_one_shot_controls_refuses_their_record_and_stage() {
    let bytes = br#"{"Version":1,"Machine":"PC","Identity":"RZ09-0581|1532:02E0","Entries":[]}"#;
    for name in [
        "laptop-control-pending.json",
        "laptop-control-pending.json.pending",
    ] {
        let root = OwnerRoot::new(&format!("laptop-absent-{name}"));
        drop(root.active('4'));
        assert!(root.store().is_ok(), "{name}");
        std::fs::write(root.path(name), bytes).unwrap();
        assert!(root.store().is_err(), "{name}");
        assert_eq!(std::fs::read(root.path(name)).unwrap(), bytes);
    }
}
