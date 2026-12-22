//! The RZ09-0484's own Fn source over injected statuses, packets and places:
//! the rows recorded from managed `SynapseFnLayerInputState`, then each way
//! its Fn stops being this laptop's current one.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};

use openblade_domain::default_fn_layer::catalog::{Profile, find};

use super::{
    super::blade18::{Blade18Fn, Place},
    *,
};

/// The laptop keyboard's report-4 collection, and a second one.
pub(super) const COLLECTION: u64 = 0x1_0001;
const OTHER: u64 = 0x1_0002;

/// Runs once, inside the next stroke read's place check.
type Hook = Box<dyn FnOnce() + Send>;

/// What a stroke read finds of the session and the bound collection.
pub(super) struct Here {
    local: Arc<AtomicBool>,
    /// The collection that is no longer the model's keyboard, zero for none.
    gone: Arc<AtomicU64>,
    during: Arc<Mutex<Option<Hook>>>,
}

pub(super) fn key(lease: &Lease) -> (Arc<Blade18Fn>, Here) {
    let here = Here {
        local: Arc::new(AtomicBool::new(true)),
        gone: Arc::default(),
        during: Arc::default(),
    };
    let local = Arc::clone(&here.local);
    let gone = Arc::clone(&here.gone);
    let during = Arc::clone(&here.during);
    let place = Place {
        local: Box::new(move || local.load(SeqCst)),
        expected: Box::new(move |collection| {
            let hook = during.lock().unwrap().take();
            if let Some(hook) = hook {
                hook();
            }
            collection != 0 && collection != gone.load(SeqCst)
        }),
    };
    (Arc::new(Blade18Fn::new(lease.clone(), place)), here)
}

struct Rig {
    relayed: Relayed,
    key: Arc<Blade18Fn>,
    here: Here,
}

impl Rig {
    /// An admitted row's source, with no report yet.
    fn new() -> Self {
        let relayed = Relayed::new(Device::Rz09_0484);
        relayed.push(host(true));
        let (key, here) = key(&relayed.lease);
        Self { relayed, key, here }
    }

    fn fn_report(&self, collection: u64, held: bool) {
        self.key.observe(&fn_report(collection, held));
    }

    /// Fn as managed `Read` has it: what is known, no place checked, and
    /// nothing while a reset is pending.
    fn known(&self) -> Option<bool> {
        self.key.snapshot().filter(|_| !self.key.reset_requested())
    }
}

/// The Agent's status of a RZ09-0484 whose driver row it does or does not
/// admit.
fn host(admitted: bool) -> Option<RowStatus> {
    Some(RowStatus {
        host_row: admitted,
        ..status(Device::Rz09_0484, DriverMode::Unknown)
    })
}

fn report(model: &str, collection: u64, bytes: &[u8]) -> InputEvent<&'static Profile> {
    InputEvent::Hid(Hid {
        device: find(Some(model)).unwrap(),
        handle: collection,
        report: Report::new(bytes),
    })
}

/// A report 4 at the RZ09-0484's own length, 16 bytes.
pub(super) fn fn_report(collection: u64, held: bool) -> InputEvent<&'static Profile> {
    let mut bytes = [0u8; 16];
    bytes[0] = 4;
    bytes[1] = if held { 0x0A } else { 0 };
    report("RZ09-0484", collection, &bytes)
}

fn key_packet() -> InputEvent<&'static Profile> {
    InputEvent::Key(Key {
        device: find(Some("RZ09-0484")).unwrap(),
        make_code: 0x3B,
        flags: 0,
        virtual_key: 0x70,
        message_time: 0,
        observed: 0,
    })
}

/// Every recorded sequence of reports, resets, invalidations and stroke
/// reads, with each cause that makes managed's `isCurrent` false and each
/// that makes it `Reset`.
#[test]
fn the_source_reads_as_managed_does() {
    #[derive(Clone, Copy, Debug)]
    enum Refusal {
        Unadmitted,
        Session,
        Collection,
    }
    #[derive(Clone, Copy, Debug)]
    enum Renewal {
        Agent,
        Devices,
        Session,
    }
    const RESETS: [Renewal; 3] = [Renewal::Agent, Renewal::Devices, Renewal::Session];
    let mut count = 0;
    for fields in rows_of(CONTEXT_VECTORS, "blade18") {
        count += 1;
        let (ops, trace) = (fields[0], fields[1]);
        for refusal in [Refusal::Unadmitted, Refusal::Session, Refusal::Collection] {
            for renewal in RESETS {
                let rig = Rig::new();
                let mut observed = String::new();
                for op in ops.bytes() {
                    let read = match op {
                        b'r' => rig.key.read(),
                        b'n' => {
                            match refusal {
                                Refusal::Unadmitted => rig.relayed.push(host(false)),
                                Refusal::Session => rig.here.local.store(false, SeqCst),
                                Refusal::Collection => {
                                    rig.here.gone.store(rig.key.bound(), SeqCst);
                                }
                            }
                            let read = rig.key.read();
                            rig.relayed.push(host(true));
                            rig.here.local.store(true, SeqCst);
                            rig.here.gone.store(0, SeqCst);
                            read
                        }
                        op => {
                            match op {
                                b'a' | b'A' => rig.fn_report(COLLECTION, op == b'A'),
                                b'b' | b'B' => rig.fn_report(OTHER, op == b'B'),
                                b'o' => {
                                    let mut bytes = [0u8; 16];
                                    bytes[0] = 5;
                                    rig.key.observe(&report("RZ09-0484", COLLECTION, &bytes));
                                }
                                b'i' => rig.key.observe(&InputEvent::Reset(Reset::PacketFailed)),
                                b'x' => match renewal {
                                    Renewal::Agent => rig.relayed.shared.reset(),
                                    Renewal::Devices => {
                                        rig.key.observe(&InputEvent::Reset(Reset::DeviceChanged))
                                    }
                                    Renewal::Session => {
                                        rig.key.observe(&InputEvent::Reset(Reset::Session));
                                    }
                                },
                                _ => panic!("{ops}"),
                            }
                            rig.known()
                        }
                    };
                    observed.push(match read {
                        None => '-',
                        Some(false) => '0',
                        Some(true) => '1',
                    });
                }
                assert_eq!(observed, trace, "{ops} {refusal:?} {renewal:?}");
            }
        }
    }
    assert_eq!(count, 1640);
}

#[test]
fn fn_starts_unknown_until_the_laptop_s_own_report() {
    let rig = Rig::new();
    assert_eq!(rig.key.read(), None);
    rig.key.observe(&key_packet());
    assert_eq!(rig.key.read(), None);
    // Other profiled keyboards' report 4, at their own lengths, is not it.
    for model in ["RZ09-0581", "RZ09-0483"] {
        let mut bytes = [0u8; 16];
        bytes[..2].copy_from_slice(&[4, 0x0A]);
        rig.key.observe(&report(model, OTHER, &bytes));
        assert_eq!(rig.key.read(), None, "{model}");
    }
    // Nor did they bind their collection.
    rig.fn_report(COLLECTION, true);
    assert_eq!(rig.key.read(), Some(true));
    // One of theirs leaves this model's Fn unknown, as managed's does.
    rig.key.observe(&report("RZ09-0483", OTHER, &[4, 0]));
    assert_eq!(rig.key.read(), None);
    rig.fn_report(COLLECTION, false);
    assert_eq!(rig.key.read(), Some(false));
}

#[test]
fn a_report_of_the_wrong_length_forgets_only_on_the_bound_collection() {
    let rig = Rig::new();
    let short = |collection| report("RZ09-0484", collection, &[4, 0x0A, 0]);
    rig.key.observe(&short(COLLECTION));
    assert_eq!(rig.key.read(), None);
    rig.fn_report(COLLECTION, true);
    rig.key.observe(&short(OTHER));
    assert_eq!(rig.key.read(), Some(true));
    rig.key.observe(&short(COLLECTION));
    assert_eq!(rig.key.read(), None);
    // It stayed bound: the next whole report is known again.
    rig.fn_report(COLLECTION, false);
    assert_eq!(rig.key.read(), Some(false));
}

#[test]
fn a_reset_between_press_and_stroke_discards_the_press() {
    let rig = Rig::new();
    rig.fn_report(COLLECTION, true);
    assert_eq!(rig.key.read(), Some(true));
    rig.relayed.shared.reset();
    // No packet applied it yet; the stroke already reads nothing.
    assert!(rig.key.reset_requested());
    assert_eq!(rig.key.read(), None);
    // The first packet of any kind does, and the press stays gone.
    rig.key.observe(&key_packet());
    assert!(!rig.key.reset_requested());
    assert_eq!(rig.key.read(), None);
    assert!(rig.key.snapshot().is_none());
    rig.fn_report(COLLECTION, true);
    assert_eq!(rig.key.read(), Some(true));
}

#[test]
fn a_run_of_resets_counts_as_one_and_the_report_after_it_as_new() {
    let rig = Rig::new();
    rig.fn_report(COLLECTION, true);
    for _ in 0..3 {
        rig.relayed.shared.reset();
    }
    rig.fn_report(COLLECTION, false);
    assert!(!rig.key.reset_requested());
    assert_eq!(rig.key.read(), Some(false));
    // A reset also ends an ambiguity.
    rig.fn_report(OTHER, false);
    assert_eq!(rig.key.read(), None);
    rig.relayed.shared.reset();
    rig.fn_report(OTHER, true);
    assert_eq!(rig.key.read(), Some(true));
}

#[test]
fn a_second_collection_is_ambiguous_until_the_devices_change() {
    let rig = Rig::new();
    rig.fn_report(COLLECTION, true);
    rig.fn_report(OTHER, false);
    assert_eq!(rig.key.read(), None);
    rig.fn_report(COLLECTION, true);
    assert_eq!(rig.key.read(), None);
    rig.key.observe(&InputEvent::Reset(Reset::DeviceChanged));
    assert_eq!(rig.key.read(), None);
    rig.fn_report(OTHER, true);
    assert_eq!(rig.key.read(), Some(true));
}

#[test]
fn a_removed_or_foreign_collection_is_not_read() {
    let rig = Rig::new();
    rig.fn_report(COLLECTION, true);
    // The stroke outruns the removal's own notice.
    rig.here.gone.store(COLLECTION, SeqCst);
    assert_eq!(rig.key.read(), None);
    // The check forgot that Fn: the collection returning does not bring it
    // back, its next report does.
    rig.here.gone.store(0, SeqCst);
    assert_eq!(rig.key.read(), None);
    rig.fn_report(COLLECTION, true);
    assert_eq!(rig.key.read(), Some(true));
    // The notice itself forgets it and the binding.
    rig.key.observe(&InputEvent::Reset(Reset::DeviceChanged));
    assert_eq!(rig.key.read(), None);
    rig.fn_report(OTHER, false);
    assert_eq!(rig.key.read(), Some(false));
}

#[test]
fn a_session_switch_forgets_fn() {
    let rig = Rig::new();
    rig.fn_report(COLLECTION, true);
    rig.here.local.store(false, SeqCst);
    assert_eq!(rig.key.read(), None);
    rig.here.local.store(true, SeqCst);
    assert_eq!(rig.key.read(), None);
    rig.fn_report(COLLECTION, true);
    assert_eq!(rig.key.read(), Some(true));
    rig.key.observe(&InputEvent::Reset(Reset::Session));
    assert_eq!(rig.key.read(), None);
}

#[test]
fn an_admission_that_leaves_and_returns_needs_a_new_report() {
    // A stroke saw it leave.
    let rig = Rig::new();
    rig.fn_report(COLLECTION, true);
    rig.relayed.push(host(false));
    assert_eq!(rig.key.read(), None);
    rig.relayed.push(host(true));
    assert_eq!(rig.key.read(), None);
    rig.fn_report(COLLECTION, true);
    assert_eq!(rig.key.read(), Some(true));
    // Only a packet did.
    rig.relayed.push(host(false));
    rig.key.observe(&key_packet());
    rig.relayed.push(host(true));
    assert_eq!(rig.key.read(), None);
    rig.fn_report(COLLECTION, true);
    assert_eq!(rig.key.read(), Some(true));
    // A report without it is not taken.
    rig.relayed.push(host(false));
    rig.fn_report(COLLECTION, true);
    rig.relayed.push(host(true));
    assert_eq!(rig.key.read(), None);
    // Another device's status admits nothing here.
    rig.relayed.push(Some(RowStatus {
        host_row: true,
        ..status(Device::Rz09_0581, DriverMode::Active)
    }));
    rig.fn_report(COLLECTION, true);
    assert_eq!(rig.key.read(), None);
    assert_eq!(rig.key.snapshot(), None);
}

#[test]
fn a_lapsed_lease_hides_fn_without_forgetting_it() {
    let rig = Rig::new();
    rig.fn_report(COLLECTION, true);
    rig.relayed.advance(Duration::from_secs(1));
    assert_eq!(rig.key.read(), None);
    // Reports are still observed meanwhile, so the renewed lease reads the
    // state now, not the one from before.
    rig.fn_report(COLLECTION, false);
    assert_eq!(rig.key.read(), None);
    rig.relayed.push(host(true));
    assert_eq!(rig.key.read(), Some(false));
}

#[test]
fn a_status_of_none_and_a_lost_relay_admit_nothing() {
    let rig = Rig::new();
    rig.fn_report(COLLECTION, true);
    rig.relayed.push(None);
    assert_eq!(rig.key.read(), None);
    rig.key.observe(&key_packet());
    rig.relayed.push(host(true));
    assert_eq!(rig.key.read(), None);
    rig.fn_report(COLLECTION, true);
    assert_eq!(rig.key.read(), Some(true));
    rig.relayed.shared.close(End::Closed);
    assert_eq!(rig.key.read(), None);
    rig.fn_report(COLLECTION, true);
    assert_eq!(rig.key.read(), None);
}

#[test]
fn what_happens_during_a_read_is_never_answered_from_before_it() {
    let during = |rig: &Rig, hook: Hook| *rig.here.during.lock().unwrap() = Some(hook);
    // A newer report. The read holds no lock the sink's thread takes.
    let rig = Rig::new();
    rig.fn_report(COLLECTION, true);
    let key = Arc::clone(&rig.key);
    during(
        &rig,
        Box::new(move || key.observe(&fn_report(COLLECTION, false))),
    );
    assert_eq!(rig.key.read(), None);
    assert_eq!(rig.key.read(), Some(false));
    // A refusal forgets only the report it checked.
    let key = Arc::clone(&rig.key);
    let gone = Arc::clone(&rig.here.gone);
    during(
        &rig,
        Box::new(move || {
            key.observe(&fn_report(COLLECTION, true));
            gone.store(COLLECTION, SeqCst);
        }),
    );
    assert_eq!(rig.key.read(), None);
    rig.here.gone.store(0, SeqCst);
    assert_eq!(rig.key.read(), Some(true));
    // The same report again is still a new one.
    let key = Arc::clone(&rig.key);
    during(
        &rig,
        Box::new(move || key.observe(&fn_report(COLLECTION, true))),
    );
    assert_eq!(rig.key.read(), None);
    assert_eq!(rig.key.read(), Some(true));
    // The Agent's reset.
    let shared = Arc::clone(&rig.relayed.shared);
    during(&rig, Box::new(move || shared.reset()));
    assert_eq!(rig.key.read(), None);
    assert_eq!(rig.key.read(), None);
}

#[test]
fn a_source_being_left_reports_nothing() {
    let rig = Rig::new();
    rig.fn_report(COLLECTION, true);
    rig.key.gone();
    assert_eq!(rig.key.read(), None);
    assert!(rig.key.snapshot().is_none());
}
