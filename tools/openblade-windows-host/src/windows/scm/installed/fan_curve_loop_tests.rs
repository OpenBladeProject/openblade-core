use super::*;
use crate::installed::readiness::thermal_drift::Scope;

fn guard() -> (Guard, Arc<AtomicBool>) {
    let stop = Arc::new(AtomicBool::new(false));
    (
        Guard {
            stop: stop.clone(),
            refused: AtomicBool::new(false),
        },
        stop,
    )
}

/// A step declares only the fans; a performance setter is refused and
/// closes the step's scope for every later write.
#[test]
fn a_step_admits_only_fan_writes_and_closes_at_its_first_refusal() {
    let (guard, _) = guard();
    assert!(guard.declares(true));
    assert!(!guard.declares(false));
    assert!(guard.open());
    assert!(guard.admits(true));
    assert!(!guard.admits(false));
    assert!(!guard.open());
    assert!(!guard.admits(true));
}

/// Stop closes a step in progress before its next setter.
#[test]
fn stop_closes_a_step_in_progress() {
    let (guard, stop) = guard();
    assert!(guard.admits(true));
    stop.store(true, Ordering::Release);
    assert!(!guard.open());
    assert!(!guard.admits(true));
}

/// Managed's fail-safe messages: a missing CPU names the CPU; a missing
/// GPU or an emergency reading is thermal safety.
#[test]
fn the_fail_safe_message_names_a_missing_cpu() {
    assert_eq!(fail_safe_message(&Temperatures::default()), CPU_UNAVAILABLE);
    let gpu_missing = Temperatures {
        cpu: Some(50),
        ..Temperatures::default()
    };
    assert_eq!(fail_safe_message(&gpu_missing), THERMAL_SAFETY);
    let emergency = Temperatures {
        cpu: Some(96),
        gpu: Some(40),
        ..Temperatures::default()
    };
    assert_eq!(fail_safe_message(&emergency), THERMAL_SAFETY);
}

struct Silent;
impl Sampler for Silent {
    fn sample(&self, _: &ReadSource, _: Instant) -> Option<Sampled> {
        None
    }
}

/// The halt holds for the owner it was set at and for the halted step, and
/// ends at the first owner another fan write made.
#[test]
fn a_halt_ends_only_at_a_fresh_owner_the_loop_did_not_make() {
    let loop_ = Loop::new(Box::new(Silent));
    let (owner, step) = (curve_request(), curve_request());
    assert!(!loop_.halted_for(&owner));
    loop_.halt(Halt::Uncertain, owner.clone(), step.clone());
    assert!(loop_.halted_for(&owner));
    assert!(loop_.halted_for(&step));
    assert!(loop_.halted.borrow().is_some());
    assert!(!loop_.halted_for("explicit-2"));
    assert!(loop_.halted.borrow().is_none());
    assert!(!loop_.halted_for(&owner));
}

/// While the fans are to be handed back the halt lets the loop run for that
/// owner, and a run that is not admitted keeps it.
#[test]
fn a_reset_keeps_the_hand_back() {
    let loop_ = Loop::new(Box::new(Silent));
    let owner = curve_request();
    loop_.halt(Halt::Returning, owner.clone(), owner.clone());
    loop_.hand_back.borrow_mut().made = 3;
    loop_.reset();
    assert!(loop_.returning(&owner) && !loop_.halted_for(&owner));
    assert_eq!(loop_.hand_back.borrow().made, 3);
    assert!(!loop_.returning("explicit-2") && !loop_.halted_for("explicit-2"));
    assert!(!loop_.returning(&owner));
}

/// Every step has its own journal id, a GUID as the journal requires.
#[test]
fn step_ids_are_distinct_guids() {
    let (first, second) = (curve_request(), curve_request());
    assert_ne!(first, second);
    for id in [first, second] {
        assert_eq!(id.len(), 36, "{id}");
        assert!(
            id.char_indices()
                .all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) {
                    c == '-'
                } else {
                    c.is_ascii_hexdigit() && !c.is_ascii_uppercase()
                }),
            "{id}"
        );
    }
}
