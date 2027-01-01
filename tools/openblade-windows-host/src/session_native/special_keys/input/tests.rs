//! The special keys' input stage over scripted edges, reports and starters. No
//! test installs a hook, registers Raw Input or reaches a keyboard.
use std::{
    cell::Cell,
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{
            AtomicU32, AtomicUsize,
            Ordering::{Relaxed, SeqCst},
        },
    },
    time::Duration,
};

use openblade_domain::{
    function_row::Device,
    special_keys::{Slot, VK_PAGE_DOWN, VK_PAGE_UP},
};
use openblade_platform_windows::{
    agent_diagnostics::SpecialKeysNotice as Notice,
    reactive_input::{Event, Hid, Key, Report, Reset},
    special_key_hook::{Decide, Edge},
};
use tokio::sync::watch;

use super::{
    NO_LATCH, PASSED, RETRY, Reinstall, SWALLOWED, Shared, Starter, Wanted, hook_edge, overrides,
    sink_event, supervise, wanted,
};
use crate::session_native::{
    function_key::{FunctionKey, Reader},
    special_keys::{Bound, Feed, bindings::parse, feed::Press, status::Admission},
};

const ALL: u8 = 0b1_1111;
const FN_DOWN: [u8; 3] = [0x04, 0x0A, 0x00];
const FN_UP: [u8; 3] = [0x04, 0x00, 0x00];
const FN_M3: [u8; 3] = [0x04, 0x0A, 0x03];
const FN_M4: [u8; 3] = [0x04, 0x0A, 0xD3];
const FN_M5: [u8; 3] = [0x04, 0x0A, 0xD4];
const M1_REPORT: [u8; 3] = [0x01, 0x00, 0x4B];
const BIND_M1: &str =
    r#"{"specialKeyBindings":[{"slot":"M1","action":{"kind":"CyclePowerMode"}}]}"#;
const BIND_M4: &str =
    r#"{"specialKeyBindings":[{"slot":"M4","action":{"kind":"CyclePowerMode"}}]}"#;

async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

/// The input stage beside the shared Fn observer, which sees every event of
/// the shared sink before this stage does, as the sink's subscribers are
/// served in order.
struct Rig {
    feed: Arc<Feed>,
    bound: Arc<Bound>,
    shared: Arc<Shared>,
    function_key: Arc<FunctionKey>,
    generation: Cell<u64>,
}

impl Rig {
    fn new(device: Device, slots: u8) -> Self {
        let function_key = Arc::new(FunctionKey::default());
        let rig = Self {
            feed: Arc::default(),
            bound: Arc::default(),
            shared: Arc::new(Shared::new(Arc::clone(&function_key))),
            generation: Cell::new(function_key.started()),
            function_key,
        };
        // The file was read once: no file means every slot default.
        rig.bound.replace(parse(None).unwrap());
        rig.feed.connected(Some(Admission { device, slots }));
        rig.shared.sink_started();
        rig
    }

    /// Fn as the shared observer reads it.
    fn fn_state(&self) -> Option<bool> {
        self.function_key.read()
    }

    /// The sink and the Fn observer end together.
    fn gone(&self) {
        self.shared.sink_gone();
        self.function_key.gone();
    }

    /// And start together again.
    fn restart(&self) {
        self.generation.set(self.function_key.started());
        self.shared.sink_started();
    }

    /// What the Fn observer alone sees of an event.
    fn observe_fn(&self, event: &Event<Device>) {
        self.function_key.observe(self.generation.get(), event);
    }

    fn bind(&self, file: &str) {
        self.bound.replace(parse(Some(file.as_bytes())).unwrap());
    }

    fn event(&self, event: Event<Device>) {
        self.observe_fn(&event);
        sink_event(&self.shared, &self.feed, &self.bound, event);
    }

    fn report(&self, device: Device, bytes: &[u8]) {
        self.event(Event::Hid(Hid {
            device,
            handle: 1,
            report: Report::new(bytes),
        }));
    }

    fn key(&self, device: Device, virtual_key: u32, down: bool) {
        self.key_at(device, virtual_key, down, 7);
    }

    fn key_at(&self, device: Device, virtual_key: u32, down: bool, time: u32) {
        self.event(Event::Key(Key {
            device,
            make_code: 0x49,
            flags: u16::from(!down),
            virtual_key: virtual_key as u16,
            message_time: time,
            observed: 0,
        }));
    }

    fn drained(&self) -> Vec<Slot> {
        std::iter::from_fn(|| self.feed.next())
            .map(|press| match press {
                Press::Bound(slot) => slot,
                Press::Laptop(slot) => panic!("{slot:?} without its admission"),
            })
            .collect()
    }
}

fn edge(virtual_key: u32, key_down: bool) -> Edge {
    Edge {
        virtual_key,
        scan_code: 0x49,
        key_down,
        time: 7,
    }
}

fn edge_at(virtual_key: u32, key_down: bool, time: u32) -> Edge {
    Edge {
        time,
        ..edge(virtual_key, key_down)
    }
}

/// A hook of the rig. The swallow latches are the rig's, not the hook's, as
/// the supervisor's hooks share them.
fn hook_of(rig: &Rig) -> impl FnMut(Edge) -> bool + use<> {
    let (shared, feed, bound) = (
        Arc::clone(&rig.shared),
        Arc::clone(&rig.feed),
        Arc::clone(&rig.bound),
    );
    move |edge| hook_edge(&shared, &feed, &bound, edge)
}

// The hook. Managed `SpecialKeyKeyboardSuppressionState`: a press is swallowed
// only while Fn is known pressed, the model is exact, the key is admitted and
// overridden.

#[test]
fn fn_page_up_is_swallowed_and_queued_once_with_its_release() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut hook = hook_of(&rig);
    assert!(hook(edge(VK_PAGE_UP, true)));
    // Auto-repeat of the held key is swallowed and starts no second press.
    assert!(hook(edge(VK_PAGE_UP, true)));
    assert!(hook(edge(VK_PAGE_UP, false)));
    assert_eq!(rig.drained(), [Slot::M1]);
    // The release has gone: the next press is decided afresh.
    assert!(hook(edge(VK_PAGE_UP, true)));
    assert_eq!(rig.drained(), [Slot::M1]);
}

#[test]
fn page_down_is_m2_and_other_keys_are_never_swallowed() {
    let rig = Rig::new(Device::Rz09_0528, ALL);
    rig.bind(r#"{"specialKeyBindings":[{"slot":"M2","action":{"kind":"CyclePowerMode"}}]}"#);
    rig.report(Device::Rz09_0528, &FN_DOWN);
    let mut hook = hook_of(&rig);
    assert!(hook(edge(VK_PAGE_DOWN, true)));
    for key in [0x41, 0x23, 0x70, 0x20] {
        assert!(!hook(edge(key, true)), "{key:#x}");
        assert!(!hook(edge(key, false)), "{key:#x}");
    }
    assert!(hook(edge(VK_PAGE_DOWN, false)));
    assert_eq!(rig.drained(), [Slot::M2]);
}

#[test]
fn each_condition_alone_lets_the_key_through() {
    // Fn released.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_UP);
    assert!(!hook_of(&rig)(edge(VK_PAGE_UP, true)));

    // Fn unknown, because nothing reports it or a packet failed, or released
    // again after a source reset.
    for unknown in [
        |rig: &Rig| rig.gone(),
        |rig: &Rig| rig.event(Event::Reset(Reset::PacketFailed)),
        |rig: &Rig| rig.event(Event::Reset(Reset::DeviceChanged)),
        |rig: &Rig| rig.event(Event::Reset(Reset::Session)),
    ] {
        let rig = Rig::new(Device::Rz09_0581, ALL);
        rig.bind(BIND_M1);
        rig.report(Device::Rz09_0581, &FN_DOWN);
        unknown(&rig);
        assert!(!hook_of(&rig)(edge(VK_PAGE_UP, true)));
    }

    // No override: the default binding leaves M1 to Windows.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    assert!(!hook_of(&rig)(edge(VK_PAGE_UP, true)));

    // The status admits every key but M1.
    let rig = Rig::new(Device::Rz09_0581, ALL & !Slot::M1.flag());
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    assert!(!hook_of(&rig)(edge(VK_PAGE_UP, true)));

    // No admission at all.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    rig.feed.withdrawn();
    assert!(!hook_of(&rig)(edge(VK_PAGE_UP, true)));

    // A model that has no Fn layer of its own, even with Fn held.
    let rig = Rig::new(Device::Rz09_0484, ALL);
    rig.bind(BIND_M1);
    rig.observe_fn(&Event::Hid(Hid {
        device: Device::Rz09_0581,
        handle: 1,
        report: Report::new(&FN_DOWN),
    }));
    assert_eq!(rig.fn_state(), Some(true));
    assert!(!hook_of(&rig)(edge(VK_PAGE_UP, true)));
    assert!(rig.drained().is_empty());
}

#[test]
fn the_first_decision_of_a_press_holds_until_its_release() {
    // Fn released in the middle of a swallowed press: the release is swallowed too.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut swallowing = hook_of(&rig);
    assert!(swallowing(edge(VK_PAGE_UP, true)));
    rig.report(Device::Rz09_0581, &FN_UP);
    assert!(swallowing(edge(VK_PAGE_UP, false)));

    // Fn pressed in the middle of a passed press: the release passes too, so
    // Windows never sees an unmatched edge.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_UP);
    let mut passing = hook_of(&rig);
    assert!(!passing(edge(VK_PAGE_UP, true)));
    rig.report(Device::Rz09_0581, &FN_DOWN);
    assert!(!passing(edge(VK_PAGE_UP, true)));
    assert!(!passing(edge(VK_PAGE_UP, false)));
    assert!(rig.drained().is_empty());
}

#[test]
fn a_full_queue_still_swallows_the_key() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut hook = hook_of(&rig);
    for _ in 0..40 {
        assert!(hook(edge(VK_PAGE_UP, true)));
        assert!(hook(edge(VK_PAGE_UP, false)));
    }
    assert_eq!(
        rig.drained().len(),
        crate::session_native::special_keys::feed::CAPACITY
    );
    assert!(rig.feed.take_dropped());
}

// Raw Input and Raw HID.

#[test]
fn raw_input_triggers_a_key_the_hook_did_not_see_once_per_press() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    assert_eq!(rig.drained(), [Slot::M1]);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, false);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    assert_eq!(rig.drained(), [Slot::M1]);
}

#[test]
fn a_press_the_hook_queued_is_not_queued_again_by_raw_input_or_a_report() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    assert!(hook_of(&rig)(edge(VK_PAGE_UP, true)));
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    rig.report(Device::Rz09_0581, &M1_REPORT);
    assert_eq!(rig.drained(), [Slot::M1]);
    // The release clears it for the next press.
    rig.key(Device::Rz09_0581, VK_PAGE_UP, false);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    assert_eq!(rig.drained(), [Slot::M1]);
}

#[test]
fn raw_input_without_fn_or_override_queues_nothing() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    rig.key(Device::Rz09_0581, 0x41, true);
    assert!(rig.drained().is_empty());

    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    assert!(rig.drained().is_empty());
}

#[test]
fn the_fn_layer_names_m3_m4_and_m5_and_m1_with_fn() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(
        r#"{"specialKeyBindings":[
        {"slot":"M1","action":{"kind":"CyclePowerMode"}},
        {"slot":"M4","action":{"kind":"CyclePowerMode"}}]}"#,
    );
    // M3 and M5 are Driver-mode keys by default, as in managed.
    for (report, slot) in [
        (FN_M3, Slot::M3),
        (FN_M4, Slot::M4),
        (FN_M5, Slot::M5),
        (M1_REPORT, Slot::M1),
    ] {
        rig.report(Device::Rz09_0581, &FN_DOWN);
        rig.report(Device::Rz09_0581, &report);
        assert_eq!(rig.drained(), [slot], "{report:?}");
        rig.report(Device::Rz09_0581, &FN_UP);
    }
}

#[test]
fn the_fn_layer_reads_a_later_slot_of_a_full_snapshot() {
    // Report 4 is an unordered snapshot: Fn and an M key may sit in any slot,
    // up to the last of 64 bytes, and travel through the shared sink.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M4);
    let mut snapshot = [0; 64];
    snapshot[0] = 0x04;
    snapshot[62] = 0xD3;
    snapshot[63] = 0x0B;
    rig.report(Device::Rz09_0581, &snapshot);
    assert_eq!(rig.drained(), [Slot::M4]);
    rig.report(Device::Rz09_0581, &FN_UP);
    rig.report(Device::Rz09_0581, &[0x04, 0xD3, 0x0A]);
    assert_eq!(rig.drained(), [Slot::M4]);
}

#[test]
fn a_report_key_without_an_override_is_not_queued() {
    // M4 has no binding that overrides it on the RZ09-0581.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.report(Device::Rz09_0581, &FN_M4);
    assert!(rig.drained().is_empty());
    // And a key the status does not admit is not queued either.
    let rig = Rig::new(Device::Rz09_0581, ALL & !Slot::M3.flag());
    rig.report(Device::Rz09_0581, &FN_M3);
    assert!(rig.drained().is_empty());
}

// Managed `ShouldOverrideSpecialKey`: the RZ09-0528's M4 is overridden whatever
// the bindings say, on the report path and as a pure rule.

#[test]
fn m4_of_the_rz09_0528_is_overridden_without_a_binding() {
    let rig = Rig::new(Device::Rz09_0528, ALL);
    rig.report(Device::Rz09_0528, &FN_M4);
    assert_eq!(rig.drained(), [Slot::M4]);

    // Not on the other model, and not as a status that does not admit it.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.report(Device::Rz09_0581, &FN_M4);
    assert!(rig.drained().is_empty());
    let rig = Rig::new(Device::Rz09_0528, ALL & !Slot::M4.flag());
    rig.report(Device::Rz09_0528, &FN_M4);
    assert!(rig.drained().is_empty());
}

#[test]
fn the_override_rule_is_the_binding_or_m4_of_the_rz09_0528() {
    let bound = Bound::default();
    bound.replace(parse(None).unwrap());
    for device in [None, Some(Device::Rz09_0581), Some(Device::Rz09_0528)] {
        for slot in Slot::ALL {
            let default = matches!(slot, Slot::M3 | Slot::M5);
            let forced = device == Some(Device::Rz09_0528) && slot == Slot::M4;
            assert_eq!(
                overrides(device, slot, &bound),
                default || forced,
                "{device:?} {slot:?}"
            );
        }
    }
    bound.replace(parse(Some(BIND_M4.as_bytes())).unwrap());
    assert!(overrides(Some(Device::Rz09_0581), Slot::M4, &bound));
    assert!(overrides(None, Slot::M4, &bound));
    assert!(!overrides(None, Slot::M1, &bound));
}

#[test]
fn a_report_of_another_model_than_the_admitted_one_names_nothing() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.report(Device::Rz09_0528, &FN_DOWN);
    rig.report(Device::Rz09_0528, &FN_M4);
    assert!(rig.drained().is_empty());
}

// Fn tracking is the shared observer's (`function_key`); these pin what this
// stage reads of it.

#[test]
fn fn_starts_released_and_follows_the_function_reports() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    assert_eq!(rig.fn_state(), Some(false));
    rig.report(Device::Rz09_0581, &FN_DOWN);
    assert_eq!(rig.fn_state(), Some(true));
    // A keyboard report does not move it.
    rig.report(Device::Rz09_0581, &M1_REPORT);
    assert_eq!(rig.fn_state(), Some(true));
    rig.report(Device::Rz09_0581, &FN_UP);
    assert_eq!(rig.fn_state(), Some(false));
    rig.gone();
    assert_eq!(rig.fn_state(), None);
}

#[test]
fn a_short_report_or_a_failed_packet_makes_fn_unknown_until_a_function_report() {
    for invalidate in [
        |rig: &Rig| rig.report(Device::Rz09_0581, &[0x04, 0x0A]),
        |rig: &Rig| rig.report(Device::Rz09_0581, &[0x04]),
        |rig: &Rig| rig.event(Event::Reset(Reset::PacketFailed)),
    ] {
        let rig = Rig::new(Device::Rz09_0581, ALL);
        rig.report(Device::Rz09_0581, &FN_DOWN);
        invalidate(&rig);
        assert_eq!(rig.fn_state(), None);
        // Unknown Fn names no key and a keyboard report cannot clear it.
        rig.report(Device::Rz09_0581, &M1_REPORT);
        assert_eq!(rig.fn_state(), None);
        rig.bind(BIND_M1);
        rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
        assert!(rig.drained().is_empty());
        rig.report(Device::Rz09_0581, &FN_UP);
        assert_eq!(rig.fn_state(), Some(false));
    }
}

#[test]
fn a_source_reset_releases_fn_and_an_empty_or_other_report_keeps_it() {
    // Managed `AssumeReleased` on a device or session change; an empty report
    // and a report of another id say nothing about Fn.
    for reset in [Reset::DeviceChanged, Reset::Session] {
        let rig = Rig::new(Device::Rz09_0581, ALL);
        rig.report(Device::Rz09_0581, &FN_DOWN);
        rig.event(Event::Reset(reset));
        assert_eq!(rig.fn_state(), Some(false), "{reset:?}");
    }
    for other in [&[][..], &[0x01], &[0x01, 0x00]] {
        let rig = Rig::new(Device::Rz09_0581, ALL);
        rig.report(Device::Rz09_0581, &FN_DOWN);
        rig.report(Device::Rz09_0581, other);
        assert_eq!(rig.fn_state(), Some(true), "{other:?}");
    }
}

/// A build with both roles: the function row and the special keys read the
/// one observer that each event reached once.
#[cfg(feature = "agent-function-row-v1")]
#[test]
fn the_function_row_and_the_special_keys_read_one_fn_observer() {
    use openblade_domain::function_row::Backend;

    use crate::session_native::function_row::Admission;

    let rig = Rig::new(Device::Rz09_0581, ALL);
    let admission = Admission::observing(Arc::clone(&rig.function_key));
    admission.select(Some(Backend::WindowsHook));
    assert!(rig.function_key.wanted_by(Reader::FunctionRow));
    assert_eq!(admission.fn_pressed(), Some(false));
    rig.bind(BIND_M1);
    let mut hook = hook_of(&rig);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    assert_eq!(admission.fn_pressed(), Some(true));
    assert!(hook(edge(VK_PAGE_UP, true)));
    assert!(hook(edge(VK_PAGE_UP, false)));
    assert_eq!(rig.drained(), [Slot::M1]);
    // A short report leaves both without Fn.
    rig.report(Device::Rz09_0581, &[0x04, 0x0A]);
    assert_eq!(admission.fn_pressed(), None);
    assert!(!hook(edge(VK_PAGE_UP, true)));
    assert!(!hook(edge(VK_PAGE_UP, false)));
    rig.report(Device::Rz09_0581, &FN_UP);
    assert_eq!(admission.fn_pressed(), Some(false));
    // One role letting go keeps the observer for the other.
    admission.select(None);
    assert!(!rig.function_key.wanted_by(Reader::FunctionRow));
    assert_eq!(rig.fn_state(), Some(false));
}

#[test]
fn only_a_session_change_forgets_the_pressed_keys() {
    let held = |reset: Reset| {
        let rig = Rig::new(Device::Rz09_0581, ALL);
        rig.report(Device::Rz09_0581, &FN_DOWN);
        rig.report(Device::Rz09_0581, &FN_M3);
        assert_eq!(rig.drained(), [Slot::M3]);
        rig.event(Event::Reset(reset));
        // The key is reported again with no release in between.
        rig.report(Device::Rz09_0581, &FN_M3);
        rig.drained()
    };
    // A session change forgets the keys: they may have gone up on another
    // desktop or while the machine slept.
    assert_eq!(held(Reset::Session), [Slot::M3]);
    // A failed packet and a device change keep them, as managed does, and a
    // press is not repeated on a guess.
    assert!(held(Reset::PacketFailed).is_empty());
    assert!(held(Reset::DeviceChanged).is_empty());
}

// The hook's health check. Managed `LowLevelKeyboardHookHealthTracker`.

fn counting_reinstall(rig: &Rig) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&count);
    rig.shared.hook_installed(Arc::new(move || {
        counted.fetch_add(1, Relaxed);
    }));
    rig.shared.hook_active.store(true, SeqCst);
    count
}

#[test]
fn a_page_key_packet_the_hook_saw_asks_for_nothing() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    let count = counting_reinstall(&rig);
    let mut hook = hook_of(&rig);
    hook(edge(VK_PAGE_UP, true));
    hook(edge(VK_PAGE_UP, false));
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, false);
    assert_eq!(count.load(Relaxed), 0);
}

#[test]
fn a_page_key_packet_the_hook_did_not_see_replaces_the_hook_once_in_a_while() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    let count = counting_reinstall(&rig);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    assert_eq!(count.load(Relaxed), 1);
    // A second miss at once is the same failure.
    rig.key(Device::Rz09_0581, VK_PAGE_UP, false);
    assert_eq!(count.load(Relaxed), 1);
}

#[test]
fn an_edge_is_matched_by_key_direction_and_time_and_only_once() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    let count = counting_reinstall(&rig);
    let mut hook = hook_of(&rig);
    hook(edge(VK_PAGE_UP, true));
    // The same scan code and direction at another time is another edge.
    rig.event(Event::Key(Key {
        device: Device::Rz09_0581,
        make_code: 0x49,
        flags: 0,
        virtual_key: VK_PAGE_UP as u16,
        message_time: 8,
        observed: 0,
    }));
    assert_eq!(count.load(Relaxed), 1);

    let rig = Rig::new(Device::Rz09_0581, ALL);
    let count = counting_reinstall(&rig);
    let mut hook = hook_of(&rig);
    hook(edge(VK_PAGE_UP, true));
    // The direction differs.
    rig.key(Device::Rz09_0581, VK_PAGE_UP, false);
    assert_eq!(count.load(Relaxed), 1);

    // One observation answers one packet.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    let count = counting_reinstall(&rig);
    let mut hook = hook_of(&rig);
    hook(edge(VK_PAGE_UP, true));
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    assert_eq!(count.load(Relaxed), 0);
    std::thread::sleep(super::REINSTALL_SPACING);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    assert_eq!(count.load(Relaxed), 1);
}

#[test]
fn no_hook_no_request_and_other_keys_are_not_watched() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    let count = counting_reinstall(&rig);
    rig.shared.hook_active.store(false, SeqCst);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    rig.shared.hook_active.store(true, SeqCst);
    rig.key(Device::Rz09_0581, 0x41, true);
    assert_eq!(count.load(Relaxed), 0);
    // A hook that is gone is not asked either.
    rig.shared.hook_gone();
    rig.key(Device::Rz09_0581, VK_PAGE_UP, true);
    assert_eq!(count.load(Relaxed), 0);
}

// What the status and the bindings ask for.

#[test]
fn wanted_follows_the_admission_and_the_overrides() {
    let bound = Bound::default();
    let feed = Feed::default();
    assert_eq!(wanted(&feed, &bound), Wanted::default());
    // Before the file is first read nothing is overridden.
    feed.connected(Some(Admission {
        device: Device::Rz09_0581,
        slots: ALL,
    }));
    assert_eq!(wanted(&feed, &bound), Wanted::default());
    bound.replace(parse(None).unwrap());

    // The defaults override M3 and M5, which only a report names.
    feed.connected(Some(Admission {
        device: Device::Rz09_0581,
        slots: ALL,
    }));
    assert_eq!(
        wanted(&feed, &bound),
        Wanted {
            input: true,
            hook: false
        }
    );
    bound.replace(parse(Some(BIND_M1.as_bytes())).unwrap());
    assert_eq!(
        wanted(&feed, &bound),
        Wanted {
            input: true,
            hook: true
        }
    );

    feed.connected(Some(Admission {
        device: Device::Rz09_0581,
        slots: Slot::M1.flag(),
    }));
    assert_eq!(
        wanted(&feed, &bound),
        Wanted {
            input: true,
            hook: true
        }
    );
    feed.connected(Some(Admission {
        device: Device::Rz09_0581,
        slots: Slot::M2.flag(),
    }));
    assert_eq!(wanted(&feed, &bound), Wanted::default());
    // Page Down alone is enough for the hook.
    bound.replace(
        parse(Some(
            br#"{"specialKeyBindings":[{"slot":"M2","action":{"kind":"CyclePowerMode"}}]}"#,
        ))
        .unwrap(),
    );
    feed.connected(Some(Admission {
        device: Device::Rz09_0581,
        slots: Slot::M2.flag(),
    }));
    assert_eq!(
        wanted(&feed, &bound),
        Wanted {
            input: true,
            hook: true
        }
    );
    bound.replace(parse(Some(BIND_M1.as_bytes())).unwrap());
    feed.connected(Some(Admission {
        device: Device::Rz09_0581,
        slots: Slot::M4.flag(),
    }));
    assert_eq!(wanted(&feed, &bound), Wanted::default());
    // M4 of the RZ09-0528 is overridden by the model.
    feed.connected(Some(Admission {
        device: Device::Rz09_0528,
        slots: Slot::M4.flag(),
    }));
    assert_eq!(
        wanted(&feed, &bound),
        Wanted {
            input: true,
            hook: false
        }
    );
    feed.connected(Some(Admission {
        device: Device::Rz09_0484,
        slots: ALL,
    }));
    assert_eq!(wanted(&feed, &bound), Wanted::default());
    feed.withdrawn();
    assert_eq!(wanted(&feed, &bound), Wanted::default());
}

// The supervisor, over a scripted starter and the paused clock.

type Opened = Box<dyn FnOnce(Result<(), u32>) + Send>;

struct InputRun {
    publish: Box<dyn Fn(Event<Device>) + Send>,
    opened: Option<Opened>,
}

struct HookRun {
    decide: Decide,
    opened: Option<Opened>,
    ended: Option<Box<dyn FnOnce(Option<u32>) + Send>>,
}

#[derive(Default)]
struct Script {
    inputs: Mutex<Vec<InputRun>>,
    hooks: Mutex<Vec<HookRun>>,
    input_failure: AtomicU32,
    hook_failure: AtomicU32,
    live_inputs: AtomicUsize,
    live_hooks: AtomicUsize,
    reinstalls: Arc<AtomicUsize>,
}

struct Handle {
    script: Arc<Script>,
    input: bool,
}

impl Drop for Handle {
    fn drop(&mut self) {
        let live = if self.input {
            &self.script.live_inputs
        } else {
            &self.script.live_hooks
        };
        live.fetch_sub(1, SeqCst);
    }
}

struct Fake(Arc<Script>);

impl Starter for Fake {
    type Input = Handle;
    type Hook = Handle;

    fn input(
        &mut self,
        publish: Box<dyn Fn(Event<Device>) + Send>,
        opened: Box<dyn FnOnce(Result<(), u32>) + Send>,
    ) -> Result<Handle, u32> {
        let failure = self.0.input_failure.load(SeqCst);
        if failure != 0 {
            return Err(failure);
        }
        self.0.inputs.lock().unwrap().push(InputRun {
            publish,
            opened: Some(opened),
        });
        self.0.live_inputs.fetch_add(1, SeqCst);
        Ok(Handle {
            script: Arc::clone(&self.0),
            input: true,
        })
    }

    fn hook(
        &mut self,
        decide: Decide,
        opened: Box<dyn FnOnce(Result<(), u32>) + Send>,
        ended: Box<dyn FnOnce(Option<u32>) + Send>,
    ) -> Result<(Handle, Reinstall), u32> {
        let failure = self.0.hook_failure.load(SeqCst);
        if failure != 0 {
            return Err(failure);
        }
        self.0.hooks.lock().unwrap().push(HookRun {
            decide,
            opened: Some(opened),
            ended: Some(ended),
        });
        self.0.live_hooks.fetch_add(1, SeqCst);
        let reinstalls = Arc::clone(&self.0.reinstalls);
        Ok((
            Handle {
                script: Arc::clone(&self.0),
                input: false,
            },
            Arc::new(move || {
                reinstalls.fetch_add(1, SeqCst);
            }),
        ))
    }
}

impl Script {
    fn open_input(&self, index: usize, result: Result<(), u32>) {
        let opened = self.inputs.lock().unwrap()[index].opened.take().unwrap();
        opened(result);
    }

    fn end_input(&self, index: usize) {
        (self.inputs.lock().unwrap()[index].publish)(Event::Ended);
    }

    fn open_hook(&self, index: usize, result: Result<(), u32>) {
        let opened = self.hooks.lock().unwrap()[index].opened.take().unwrap();
        opened(result);
    }

    fn end_hook(&self, index: usize) {
        self.end_hook_with(index, None);
    }

    fn end_hook_with(&self, index: usize, code: Option<u32>) {
        let ended = self.hooks.lock().unwrap()[index].ended.take().unwrap();
        ended(code);
    }

    fn starts(&self) -> (usize, usize) {
        (
            self.inputs.lock().unwrap().len(),
            self.hooks.lock().unwrap().len(),
        )
    }

    fn live(&self) -> (usize, usize) {
        (self.live_inputs.load(SeqCst), self.live_hooks.load(SeqCst))
    }
}

/// Run the supervisor beside `driver`, then stop it.
async fn run<R>(
    rig: &Rig,
    script: &Arc<Script>,
    notices: &Arc<Mutex<Vec<Notice>>>,
    driver: impl Future<Output = R>,
) -> R {
    let (stop_tx, mut stop) = watch::channel(false);
    let sink = Arc::clone(notices);
    let supervisor = supervise(
        &rig.feed,
        &rig.bound,
        &rig.shared,
        Fake(Arc::clone(script)),
        &mut stop,
        move |notice| sink.lock().unwrap().push(notice),
    );
    let driver = async {
        let result = driver.await;
        stop_tx.send(true).unwrap();
        result
    };
    let (done, result) = tokio::join!(supervisor, driver);
    done.unwrap();
    result
}

fn fresh(device: Device, slots: u8) -> (Rig, Arc<Script>, Arc<Mutex<Vec<Notice>>>) {
    let rig = Rig::new(device, slots);
    // Nothing has started yet: no sink has told anything about Fn.
    rig.gone();
    (rig, Arc::default(), Arc::default())
}

#[tokio::test(start_paused = true)]
async fn nothing_starts_without_an_admitted_overridden_key() {
    let (rig, script, notices) = fresh(Device::Rz09_0581, ALL);
    rig.feed.withdrawn();
    run(&rig, &script, &notices, async {
        settle().await;
        assert_eq!(script.starts(), (0, 0));
        // Admitted: the defaults override M3 and M5, so the sink runs, and the
        // hook does not.
        rig.feed.connected(Some(Admission {
            device: Device::Rz09_0581,
            slots: ALL,
        }));
        settle().await;
        assert_eq!(script.starts(), (1, 0));
        assert_eq!(script.live(), (1, 0));
        // The sink asks the shared observer for Fn.
        assert!(rig.function_key.wanted_by(Reader::SpecialKeys));
    })
    .await;
    // The stop retires everything and no longer asks for Fn.
    assert_eq!(script.live(), (0, 0));
    assert!(!rig.function_key.wanted_by(Reader::SpecialKeys));
    assert!(notices.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_hook_runs_while_page_up_or_down_is_overridden_and_only_then() {
    let (rig, script, notices) = fresh(Device::Rz09_0581, ALL);
    run(&rig, &script, &notices, async {
        settle().await;
        assert_eq!(script.live(), (1, 0));
        rig.bound.replace(parse(Some(BIND_M1.as_bytes())).unwrap());
        settle().await;
        assert_eq!(script.live(), (1, 1));
        // The hook is not active for the sink's health check until it reports.
        assert!(!rig.shared.hook_active.load(SeqCst));
        script.open_hook(0, Ok(()));
        settle().await;
        assert!(rig.shared.hook_active.load(SeqCst));

        // Its decision is the rig's: Fn pressed swallows and queues M1. The
        // shared observer, a subscriber of its own, sees the report too.
        let fn_down = || {
            Event::Hid(Hid {
                device: Device::Rz09_0581,
                handle: 1,
                report: Report::new(&FN_DOWN),
            })
        };
        rig.restart();
        rig.observe_fn(&fn_down());
        (script.inputs.lock().unwrap()[0].publish)(fn_down());
        assert!((script.hooks.lock().unwrap()[0].decide)(edge(
            VK_PAGE_UP, true
        )));
        assert_eq!(rig.drained(), [Slot::M1]);

        // The binding goes: the hook goes, the sink stays for M3 and M5.
        rig.bound.replace(parse(None).unwrap());
        settle().await;
        assert_eq!(script.live(), (1, 0));
        assert!(!rig.shared.hook_active.load(SeqCst));

        // The admission goes: the sink goes with it, and Fn is no longer asked for.
        rig.feed.withdrawn();
        settle().await;
        assert_eq!(script.live(), (0, 0));
        assert!(!rig.function_key.wanted_by(Reader::SpecialKeys));

        // And it returns with a fresh start.
        rig.feed.connected(Some(Admission {
            device: Device::Rz09_0581,
            slots: ALL,
        }));
        settle().await;
        assert_eq!(script.starts(), (2, 1));
    })
    .await;
    assert_eq!(script.live(), (0, 0));
    assert!(notices.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_hook_replaces_itself_on_the_sinks_request() {
    let (rig, script, notices) = fresh(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    run(&rig, &script, &notices, async {
        settle().await;
        script.open_hook(0, Ok(()));
        settle().await;
        (script.inputs.lock().unwrap()[0].publish)(Event::Key(Key {
            device: Device::Rz09_0581,
            make_code: 0x49,
            flags: 0,
            virtual_key: VK_PAGE_UP as u16,
            message_time: 99,
            observed: 0,
        }));
        assert_eq!(script.reinstalls.load(SeqCst), 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_start_that_fails_is_reported_once_and_tried_again() {
    let (rig, script, notices) = fresh(Device::Rz09_0581, ALL);
    script.input_failure.store(5, SeqCst);
    run(&rig, &script, &notices, async {
        settle().await;
        for _ in 0..3 {
            tokio::time::advance(RETRY).await;
            settle().await;
        }
        assert_eq!(script.starts(), (0, 0));
        assert_eq!(*notices.lock().unwrap(), [Notice::InputFailed(5)]);
        // Fn is still asked for: the observer is a subscription of its own.
        assert!(rig.function_key.wanted_by(Reader::SpecialKeys));
        script.input_failure.store(0, SeqCst);
        tokio::time::advance(RETRY).await;
        settle().await;
        assert_eq!(script.starts(), (1, 0));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_part_that_ends_or_fails_its_setup_is_started_again_after_the_delay() {
    let (rig, script, notices) = fresh(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    run(&rig, &script, &notices, async {
        settle().await;
        assert_eq!(script.starts(), (1, 1));
        // The hook's setup fails.
        script.open_hook(0, Err(7));
        settle().await;
        assert_eq!(script.live(), (1, 0));
        assert_eq!(script.starts(), (1, 1), "not before the delay");
        tokio::time::advance(RETRY).await;
        settle().await;
        assert_eq!(script.starts(), (1, 2));
        script.open_hook(1, Ok(()));
        settle().await;
        // The hook ends alone.
        script.end_hook(1);
        settle().await;
        assert_eq!(script.live(), (1, 0));
        assert!(!rig.shared.hook_active.load(SeqCst));
        tokio::time::advance(RETRY).await;
        settle().await;
        assert_eq!(script.starts(), (1, 3));
        // The sink ends alone and is started again; Fn stays asked for.
        script.open_input(0, Ok(()));
        script.end_input(0);
        settle().await;
        assert_eq!(script.live().0, 0);
        assert!(rig.function_key.wanted_by(Reader::SpecialKeys));
        tokio::time::advance(RETRY).await;
        settle().await;
        assert_eq!(script.starts(), (2, 3));
    })
    .await;
    assert_eq!(
        *notices.lock().unwrap(),
        [Notice::HookFailed(7), Notice::HookEnded, Notice::InputEnded]
    );
}

#[tokio::test(start_paused = true)]
async fn what_a_replaced_part_says_late_is_ignored() {
    let (rig, script, notices) = fresh(Device::Rz09_0581, ALL);
    run(&rig, &script, &notices, async {
        settle().await;
        // The first sink ends, and a second takes its place.
        script.end_input(0);
        settle().await;
        tokio::time::advance(RETRY).await;
        settle().await;
        assert_eq!(script.starts(), (2, 0));
        // The first one's setup arrives late, and fails: the second is not hurt.
        let late = script.inputs.lock().unwrap()[0].opened.take();
        late.unwrap()(Err(9));
        settle().await;
        assert_eq!(script.live(), (1, 0));
        assert_eq!(*notices.lock().unwrap(), [Notice::InputEnded]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_failing_part_does_not_hold_up_the_other() {
    let (rig, script, notices) = fresh(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    script.hook_failure.store(3, SeqCst);
    run(&rig, &script, &notices, async {
        settle().await;
        assert_eq!(script.live(), (1, 0));
        assert_eq!(*notices.lock().unwrap(), [Notice::HookFailed(3)]);
    })
    .await;
}

// The swallow latches. A press whose release the hook never saw must not decide
// the next press of the key, and a replaced hook inherits a press in progress.

fn latch_of(rig: &Rig, slot: Slot) -> u8 {
    (rig.shared.latches[slot.index()].load(SeqCst) >> 32) as u8
}

#[test]
fn a_release_the_hook_missed_does_not_swallow_the_next_plain_press() {
    // The reviewer's probe: Fn+Page Up is swallowed, Fn is let go, and Windows
    // drops the hook before the release. The Raw Input release finds the hook
    // blind and asks for a new one.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    let reinstalls = counting_reinstall(&rig);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut old = hook_of(&rig);
    assert!(old(edge(VK_PAGE_UP, true)));
    rig.report(Device::Rz09_0581, &FN_UP);
    rig.key(Device::Rz09_0581, VK_PAGE_UP, false);
    assert_eq!(reinstalls.load(Relaxed), 1);
    assert_eq!(latch_of(&rig, Slot::M1), NO_LATCH);
    // A new hook, and a plain press with its repeat and release.
    let mut new = hook_of(&rig);
    assert!(!new(edge(VK_PAGE_UP, true)));
    assert!(!new(edge(VK_PAGE_UP, true)));
    assert!(!new(edge(VK_PAGE_UP, false)));
    assert_eq!(rig.drained(), [Slot::M1]);
}

#[test]
fn a_raw_release_clears_the_latch_even_while_no_hook_is_installed() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut hook = hook_of(&rig);
    assert!(hook(edge(VK_PAGE_UP, true)));
    assert_eq!(latch_of(&rig, Slot::M1), SWALLOWED);
    assert!(!rig.shared.hook_active.load(SeqCst));
    rig.report(Device::Rz09_0581, &FN_UP);
    // The hook did not see the release (its ring holds no such edge).
    rig.key(Device::Rz09_0581, VK_PAGE_UP, false);
    assert_eq!(latch_of(&rig, Slot::M1), NO_LATCH);
    assert!(!hook(edge(VK_PAGE_UP, true)));
}

#[test]
fn a_raw_release_the_hook_did_see_leaves_the_latch_of_the_next_press() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut hook = hook_of(&rig);
    assert!(hook(edge(VK_PAGE_UP, true)));
    assert!(hook(edge(VK_PAGE_UP, false)));
    // The next press starts before the first release's packet is handled.
    assert!(hook(edge(VK_PAGE_UP, true)));
    rig.key(Device::Rz09_0581, VK_PAGE_UP, false);
    assert_eq!(latch_of(&rig, Slot::M1), SWALLOWED);
    // Page Down's latch is not Page Up's.
    rig.key(Device::Rz09_0581, VK_PAGE_DOWN, false);
    assert_eq!(latch_of(&rig, Slot::M1), SWALLOWED);
}

#[test]
fn a_swallowed_latch_with_no_hook_edge_for_longer_than_any_key_repeat_expires() {
    let press = |gap: u32, expect: bool| {
        let rig = Rig::new(Device::Rz09_0581, ALL);
        rig.bind(BIND_M1);
        rig.report(Device::Rz09_0581, &FN_DOWN);
        let mut hook = hook_of(&rig);
        assert!(hook(edge_at(VK_PAGE_UP, true, 1000)));
        rig.report(Device::Rz09_0581, &FN_UP);
        // Neither the hook nor the sink saw the release.
        assert_eq!(hook(edge_at(VK_PAGE_UP, true, 1000 + gap)), expect, "{gap}");
    };
    // A held key repeats inside the limit, and a plain repeat of a swallowed
    // press is still swallowed.
    press(5000, true);
    press(5001, false);
    // The tick counter wraps.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut hook = hook_of(&rig);
    assert!(hook(edge_at(VK_PAGE_UP, true, u32::MAX - 5)));
    assert!(hook(edge_at(VK_PAGE_UP, true, 20)));
    // And across the sign boundary, where a plain signed difference overflows.
    assert!(hook(edge_at(VK_PAGE_UP, true, 0x7FFF_FFF0)));
    assert!(hook(edge_at(VK_PAGE_UP, true, 0x8000_0010)));
}

#[test]
fn a_release_is_never_decided_by_the_expiry() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut hook = hook_of(&rig);
    assert!(hook(edge_at(VK_PAGE_UP, true, 1000)));
    // A key held a long time without a repeat still has its release matched.
    assert!(hook(edge_at(VK_PAGE_UP, false, 9000)));
}

#[test]
fn a_replaced_hook_inherits_the_press_in_progress() {
    // A plain Page Up is held and passed, the hook is replaced, then Fn is
    // pressed: the repeat and the release pass with the key-down.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_UP);
    let mut first = hook_of(&rig);
    assert!(!first(edge(VK_PAGE_UP, true)));
    let mut second = hook_of(&rig);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    assert!(!second(edge(VK_PAGE_UP, true)));
    assert!(!second(edge(VK_PAGE_UP, false)));
    assert!(rig.drained().is_empty());
    // The same for a swallowed press, which must stay swallowed to its end.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut first = hook_of(&rig);
    assert!(first(edge(VK_PAGE_UP, true)));
    let mut second = hook_of(&rig);
    rig.report(Device::Rz09_0581, &FN_UP);
    assert!(second(edge(VK_PAGE_UP, false)));
}

#[test]
fn the_end_of_the_sink_and_a_session_change_clear_swallow_latches_and_the_held_keys() {
    for end in [(|rig: &Rig| rig.gone()) as fn(&Rig), |rig: &Rig| {
        rig.event(Event::Reset(Reset::Session))
    }] {
        let rig = Rig::new(Device::Rz09_0581, ALL);
        rig.bind(BIND_M1);
        rig.report(Device::Rz09_0581, &FN_DOWN);
        let mut hook = hook_of(&rig);
        assert!(hook(edge(VK_PAGE_UP, true)));
        rig.report(Device::Rz09_0581, &FN_M3);
        end(&rig);
        assert_eq!(latch_of(&rig, Slot::M1), NO_LATCH);
        assert_eq!(rig.shared.pressed.load(SeqCst), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn what_a_retired_part_says_late_is_ignored() {
    let (rig, script, notices) = fresh(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    run(&rig, &script, &notices, async {
        settle().await;
        assert_eq!(script.starts(), (1, 1));
        // Page Up is let go before the hook finished its setup.
        rig.bind(BIND_M4);
        settle().await;
        assert_eq!(script.live(), (1, 0));
        script.open_hook(0, Err(7));
        script.end_hook_with(0, Some(5));
        settle().await;
        tokio::time::advance(RETRY).await;
        settle().await;
        assert_eq!(script.starts(), (1, 1));
        assert!(notices.lock().unwrap().is_empty());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_hook_that_ends_with_a_win32_error_reports_it() {
    let (rig, script, notices) = fresh(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    run(&rig, &script, &notices, async {
        settle().await;
        script.open_hook(0, Ok(()));
        script.end_hook_with(0, Some(1400));
        settle().await;
        tokio::time::advance(RETRY).await;
        settle().await;
        script.open_hook(1, Ok(()));
        script.end_hook_with(1, None);
        settle().await;
    })
    .await;
    assert_eq!(
        *notices.lock().unwrap(),
        [Notice::HookFailed(1400), Notice::HookEnded]
    );
}

// A passed press is over only at its release; a swallowed one may also be
// dropped when nothing can say how it ended.

fn plain_press_then(rig: &Rig, mid_hold: fn(&Rig)) -> impl FnMut(Edge) -> bool + use<> {
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_UP);
    let mut hook = hook_of(rig);
    assert!(!hook(edge_at(VK_PAGE_UP, true, 1000)));
    mid_hold(rig);
    hook
}

#[test]
fn a_passed_press_held_past_the_old_expiry_still_passes_its_repeat_and_release() {
    // Fn is pressed in the middle of a plain hold, and the next repeat comes
    // 1.5 s later, as RepeatKeys can make it.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    let mut hook = plain_press_then(&rig, |rig| rig.report(Device::Rz09_0581, &FN_DOWN));
    assert!(!hook(edge_at(VK_PAGE_UP, true, 2500)));
    assert!(!hook(edge_at(VK_PAGE_UP, false, 2600)));
    assert!(rig.drained().is_empty());
}

#[test]
fn a_swallowed_press_with_slow_repeats_is_queued_once() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut hook = hook_of(&rig);
    for step in 0..4 {
        assert!(hook(edge_at(VK_PAGE_UP, true, 1000 + step * 2000)));
    }
    assert!(hook(edge_at(VK_PAGE_UP, false, 9000)));
    assert_eq!(rig.drained(), [Slot::M1]);
}

#[test]
fn the_end_of_the_sink_mid_press_never_leaves_a_key_down_unmatched() {
    // A swallowed press loses its latch with the sink: the repeat is decided
    // anew, passes (Fn is unknown), and its release passes with it.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut hook = hook_of(&rig);
    assert!(hook(edge(VK_PAGE_UP, true)));
    rig.gone();
    assert!(!hook(edge(VK_PAGE_UP, true)));
    assert!(!hook(edge(VK_PAGE_UP, false)));
    assert_eq!(latch_of(&rig, Slot::M1), NO_LATCH);
    // A passed press keeps its latch through the end of the sink.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    let mut hook = plain_press_then(&rig, Rig::gone);
    assert_eq!(latch_of(&rig, Slot::M1), PASSED);
    rig.restart();
    rig.report(Device::Rz09_0581, &FN_DOWN);
    assert!(!hook(edge_at(VK_PAGE_UP, true, 1500)));
    assert!(!hook(edge_at(VK_PAGE_UP, false, 1600)));
}

#[test]
fn a_session_change_mid_press_keeps_a_passed_latch_until_its_release() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    let mut hook = plain_press_then(&rig, |rig| rig.event(Event::Reset(Reset::Session)));
    assert_eq!(latch_of(&rig, Slot::M1), PASSED);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    assert!(!hook(edge_at(VK_PAGE_UP, true, 1500)));
    assert!(!hook(edge_at(VK_PAGE_UP, false, 1600)));
    assert!(rig.drained().is_empty());
}

#[test]
fn a_passed_latch_never_expires_but_a_raw_release_ends_it() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    let mut hook = plain_press_then(&rig, |_| ());
    rig.report(Device::Rz09_0581, &FN_DOWN);
    assert!(!hook(edge_at(VK_PAGE_UP, true, 1000 + 60_000)));
    assert_eq!(latch_of(&rig, Slot::M1), PASSED);
    rig.key_at(Device::Rz09_0581, VK_PAGE_UP, false, 61_100);
    assert_eq!(latch_of(&rig, Slot::M1), NO_LATCH);
}

// Ordering of what the sink says against what the hook decided.

#[test]
fn the_late_packets_of_an_earlier_press_do_not_end_a_newer_one() {
    // PROBE9: P1 is passed and released, the ring is cleared, P2 goes down and
    // is passed, and only then does the sink handle P1's packets.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_UP);
    let mut hook = hook_of(&rig);
    assert!(!hook(edge_at(VK_PAGE_UP, true, 100)));
    assert!(!hook(edge_at(VK_PAGE_UP, false, 110)));
    rig.shared.ring.clear();
    assert!(!hook(edge_at(VK_PAGE_UP, true, 200)));
    rig.key_at(Device::Rz09_0581, VK_PAGE_UP, true, 100);
    rig.key_at(Device::Rz09_0581, VK_PAGE_UP, false, 110);
    assert_eq!(latch_of(&rig, Slot::M1), PASSED);
    // Fn goes down in the middle of P2: its repeat and release pass.
    rig.report(Device::Rz09_0581, &FN_DOWN);
    assert!(!hook(edge_at(VK_PAGE_UP, true, 300)));
    assert!(!hook(edge_at(VK_PAGE_UP, false, 310)));
    assert!(rig.drained().is_empty());
}

#[test]
fn a_press_that_reached_windows_without_a_hook_decision_is_passed_to_its_end() {
    // PROBE8: Windows removed the hook, the key went down, the raw path queued
    // M1, and a new hook then sees the repeat and the release.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    rig.key_at(Device::Rz09_0581, VK_PAGE_UP, true, 50);
    assert_eq!(rig.drained(), [Slot::M1]);
    assert_eq!(latch_of(&rig, Slot::M1), PASSED);
    let mut hook = hook_of(&rig);
    assert!(!hook(edge_at(VK_PAGE_UP, true, 100)));
    assert!(!hook(edge_at(VK_PAGE_UP, false, 150)));
    // The repeat did not queue the action a second time.
    assert!(rig.drained().is_empty());
}

#[test]
fn an_untouched_slot_passes_an_undecided_press_after_long_uptime() {
    // PROBE8 with a tick count past 2^31 ms: the untouched slot's time 0 must
    // not read as a newer press.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    rig.key_at(Device::Rz09_0581, VK_PAGE_UP, true, 0x8000_0032);
    assert_eq!(rig.drained(), [Slot::M1]);
    assert_eq!(latch_of(&rig, Slot::M1), PASSED);
    let mut hook = hook_of(&rig);
    assert!(!hook(edge_at(VK_PAGE_UP, true, 0x8000_0064)));
    assert!(!hook(edge_at(VK_PAGE_UP, false, 0x8000_0096)));
    assert!(rig.drained().is_empty());
}

#[test]
fn a_swallowed_press_that_leaks_a_repeat_has_its_release_passed_too() {
    // PROBE8b: the repeat reaches Windows while no hook is installed.
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut hook = hook_of(&rig);
    assert!(hook(edge_at(VK_PAGE_UP, true, 10)));
    rig.key_at(Device::Rz09_0581, VK_PAGE_UP, true, 20);
    assert_eq!(latch_of(&rig, Slot::M1), PASSED);
    assert!(!hook(edge_at(VK_PAGE_UP, false, 30)));
}

#[test]
fn the_late_key_down_of_an_earlier_press_does_not_pass_a_newer_swallowed_one() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.bind(BIND_M1);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    let mut hook = hook_of(&rig);
    assert!(hook(edge_at(VK_PAGE_UP, true, 200)));
    rig.key_at(Device::Rz09_0581, VK_PAGE_UP, true, 100);
    assert_eq!(latch_of(&rig, Slot::M1), SWALLOWED);
    assert!(hook(edge_at(VK_PAGE_UP, false, 210)));
}

// The RZ09-0581's own Game mode and microphone keys. Managed
// `Rz09_0581DefaultLaptopKeyRawHidInput`, whose decoder the domain vectors pin.

const GAME_MODE: [u8; 3] = [0x04, 0x03, 0x00];
const MICROPHONE: [u8; 3] = [0x04, 0xD4, 0x00];
const NO_KEY: [u8; 3] = [0x04, 0x00, 0x00];

fn presses(rig: &Rig) -> Vec<Press> {
    std::iter::from_fn(|| rig.feed.next()).collect()
}

#[test]
fn the_laptop_s_own_keys_queue_their_defaults_once_per_press() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.feed.admit_laptop_keys(true);
    for report in [
        &GAME_MODE,
        &GAME_MODE,
        &NO_KEY,
        &GAME_MODE,
        &MICROPHONE,
        &MICROPHONE,
    ] {
        rig.report(Device::Rz09_0581, report);
    }
    assert_eq!(
        presses(&rig),
        [Slot::M3, Slot::M3, Slot::M5].map(Press::Laptop)
    );
    // With Fn they are the special keys, and only those.
    rig.report(Device::Rz09_0581, &FN_M5);
    rig.report(Device::Rz09_0581, &FN_DOWN);
    rig.report(Device::Rz09_0581, &FN_M3);
    assert_eq!(presses(&rig), [Slot::M5, Slot::M3].map(Press::Bound));
}

#[test]
fn another_model_s_reports_never_name_a_laptop_key() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.feed.admit_laptop_keys(true);
    for device in [Device::Rz09_0528, Device::Rz09_0484] {
        rig.report(device, &GAME_MODE);
        rig.report(device, &MICROPHONE);
    }
    assert!(presses(&rig).is_empty());
    // And nothing while the status admits none.
    rig.feed.admit_laptop_keys(false);
    rig.report(Device::Rz09_0581, &GAME_MODE);
    assert!(presses(&rig).is_empty());
}

/// Managed ends an overridden M4 packet before this decoder, so the packet does
/// not count as the release of a held laptop key.
#[test]
fn an_overridden_m4_packet_is_not_read_as_a_laptop_key_report() {
    let presses_after_m4 = |bind: &str| {
        let rig = Rig::new(Device::Rz09_0581, ALL);
        rig.feed.admit_laptop_keys(true);
        rig.bind(bind);
        rig.report(Device::Rz09_0581, &GAME_MODE);
        rig.report(Device::Rz09_0581, &FN_M4);
        rig.report(Device::Rz09_0581, &GAME_MODE);
        presses(&rig)
    };
    assert_eq!(
        presses_after_m4(BIND_M4),
        [Press::Laptop(Slot::M3), Press::Bound(Slot::M4)]
    );
    assert_eq!(
        presses_after_m4(BIND_M1),
        [Press::Laptop(Slot::M3), Press::Laptop(Slot::M3)],
        "a default M4 packet releases it"
    );
}

#[test]
fn a_held_laptop_key_is_forgotten_with_the_sink_and_the_session() {
    for (end, again) in [
        ((|rig: &Rig| rig.gone()) as fn(&Rig), true),
        (|rig: &Rig| rig.restart(), true),
        (|rig: &Rig| rig.event(Event::Reset(Reset::Session)), true),
        (
            |rig: &Rig| rig.event(Event::Reset(Reset::PacketFailed)),
            false,
        ),
    ] {
        let rig = Rig::new(Device::Rz09_0581, ALL);
        rig.feed.admit_laptop_keys(true);
        rig.report(Device::Rz09_0581, &GAME_MODE);
        assert_eq!(presses(&rig).len(), 1);
        end(&rig);
        rig.report(Device::Rz09_0581, &GAME_MODE);
        assert_eq!(presses(&rig).len(), usize::from(again));
    }
}

#[test]
fn a_session_change_forgets_the_presses_that_wait() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.feed.admit_laptop_keys(true);
    rig.report(Device::Rz09_0581, &FN_M3);
    rig.report(Device::Rz09_0581, &MICROPHONE);
    assert_eq!(rig.feed.pending(), 2);
    // The other resets are not another user's or desktop's.
    rig.event(Event::Reset(Reset::DeviceChanged));
    rig.event(Event::Reset(Reset::PacketFailed));
    assert_eq!(rig.feed.pending(), 2);
    rig.event(Event::Reset(Reset::Session));
    assert_eq!(rig.feed.pending(), 0);
}

#[test]
fn the_laptop_s_own_keys_keep_the_sink_and_need_no_hook() {
    let rig = Rig::new(Device::Rz09_0581, ALL);
    rig.feed.connected(None);
    assert_eq!(wanted(&rig.feed, &rig.bound), Wanted::default());
    rig.feed.admit_laptop_keys(true);
    assert_eq!(
        wanted(&rig.feed, &rig.bound),
        Wanted {
            input: true,
            hook: false
        }
    );
}
