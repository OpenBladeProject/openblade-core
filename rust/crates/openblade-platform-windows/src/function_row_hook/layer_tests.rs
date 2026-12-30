//! The shared default Fn layer in the hook: managed's one hook, which runs
//! `ProcessBlade18KeyboardInput` before the function-row processor, with its
//! Raw Input half (`ProcessKeyboard`, `ProcessHid`) and the hook-health
//! reinstall.
use super::*;
use crate::function_row_hook::{
    layer::{INPUTS, LayerFeed},
    native::decode_edge,
};
use openblade_domain::default_fn_layer::{
    catalog::{Profile, find},
    keyboard::Keyboard,
};
use std::sync::atomic::AtomicUsize;
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::VK_F1,
    WindowsAndMessaging::{KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED},
};

const PAGE_UP: Key = Key::new(0x48, true);
const TOUCHPAD: Key = Key::new(0x14, false);
const PERFORMANCE: Key = Key::new(0x19, false);
const REFRESH: Key = Key::new(0x13, false);
const VOLUME_DOWN: Key = Key::new(0x3C, false);

/// RZ09-0508's keyboard and its report-4 collections.
const KEYBOARD: &str =
    r"\\?\HID#VID_1532&PID_02B6&MI_00&Col01#7&1&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}";
/// A keyboard no profile names.
#[cfg(feature = "default-fn-layer")]
const OTHER_KEYBOARD: &str =
    r"\\?\HID#VID_046D&PID_C52B&MI_00#7&1&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}";
const FN_HELD: [u8; 8] = [0x04, 0x0A, 0, 0, 0, 0, 0, 0];
const FN_RELEASED: [u8; 8] = [0x04, 0, 0, 0, 0, 0, 0, 0];

fn modern() -> &'static Profile {
    find(Some("RZ09-0508")).expect("catalogued")
}

const LAYER: LayerObservation = LayerObservation {
    profile: None,
    admitted: true,
    windows_hook: true,
    performance: true,
    refresh_rate: false,
    touchpad: true,
};

fn layer() -> LayerObservation {
    LayerObservation {
        profile: Some(modern()),
        ..LAYER
    }
}

/// The row's word for a layer-only model: no row device, but the actions
/// this build performs, which the layer's F-row keys need.
const PERFORMABLE: Observation = Observation {
    exact_device: None,
    ..ACTIVE_ROW
};
const ACTIVE_ROW: Observation = Observation {
    exact_device: Some(Device::Rz09_0581),
    selected_backend: Some(Backend::WindowsHook),
    status: Status::FirmwareDriverMode { active: true },
    fn_pressed: Some(false),
    primary_mode: Some(openblade_domain::function_row::PrimaryMode::MultimediaKeys),
    lifecycle: Lifecycle::Active,
    performable: Actions::ALL,
};

/// The exclusive-keyboard check, scripted: whether it holds and how often
/// the hook asked.
#[derive(Clone, Default)]
struct Topology {
    exclusive: Arc<AtomicBool>,
    asked: Arc<AtomicUsize>,
}

impl Topology {
    fn exclusive() -> Self {
        let topology = Self::default();
        topology.exclusive.store(true, SeqCst);
        topology
    }

    fn check(&self) -> Exclusive {
        let topology = self.clone();
        Box::new(move |profile, local| {
            assert_eq!(profile.model_number, "RZ09-0508");
            topology.asked.fetch_add(1, SeqCst);
            local && topology.exclusive.load(SeqCst)
        })
    }
}

/// A hook with the layer admitted for RZ09-0508 and its feed, reading Fn
/// held, as a run starts it.
fn hook(topology: &Topology) -> (FunctionRowHook, HookControl, HookActions, LayerFeed) {
    let (hook, control, actions) = FunctionRowHook::new();
    let hook = hook.with_exclusive(topology.check());
    let feed = hook.layer_feed();
    feed.set_local_session(true);
    (hook, control, actions, feed)
}

fn publish(control: &HookControl, messages_now: Instant, observation: LayerObservation) {
    let until = messages_now + Duration::from_secs(60);
    control.publish(PERFORMABLE, until);
    control.publish_layer(observation, until);
}

fn hold_fn(feed: &LayerFeed, held: bool) {
    let collection = feed.collection(KEYBOARD);
    feed.report(
        modern(),
        collection,
        if held { &FN_HELD } else { &FN_RELEASED },
    );
}

/// One physical edge through the hook's own decode, as Windows delivers it.
fn edge(callback: &mut Callback, key: Key, down: bool, time: u32, now: Instant) -> bool {
    let row = (0x3B..=0x44).contains(&key.scan_code) || matches!(key.scan_code, 0x57 | 0x58);
    let packet = KBDLLHOOKSTRUCT {
        vkCode: if row {
            u32::from(VK_F1)
                + match key.scan_code {
                    0x57 => 10,
                    0x58 => 11,
                    scan => u32::from(scan - 0x3B),
                }
        } else {
            0
        },
        scanCode: u32::from(key.scan_code),
        flags: if key.extended { LLKHF_EXTENDED } else { 0 },
        time,
        dwExtraInfo: 0,
    };
    decode_edge(down, &packet).is_some_and(|edge| edge.dispatch(callback, now))
}

/// A tap after the key was seen up, as a typed key leaves it.
fn tap(callback: &mut Callback, key: Key, time: u32, now: Instant) -> (bool, bool, bool) {
    edge(callback, key, false, time, now);
    let down = edge(callback, key, true, time + 1, now);
    let repeat = edge(callback, key, true, time + 2, now);
    let up = edge(callback, key, false, time + 3, now);
    (down, repeat, up)
}

fn delivered(mut actions: HookActions) -> Vec<Delivered> {
    let mut delivered = Vec::new();
    while actions.dispatch(|event| {
        delivered.push(event);
        Ok(())
    }) {}
    delivered
}

fn run(
    hook: FunctionRowHook,
    control: &HookControl,
    slot: &'static AtomicBool,
    admission: StartupAdmission,
    mut script: impl FnMut(&mut Callback, Instant),
) -> Result<(), HookError> {
    let mut pumps = 0;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        pumps += 1;
        if pumps == 1 {
            script(callback, now);
            control.stop();
        }
        Ok(true)
    });
    publish(control, messages.now, layer());
    hook.run_with(admission, &mut messages, slot)
}

fn navigation(phase: Phase) -> Delivered {
    Delivered::Navigation {
        key: Navigation::PageUp,
        scan_code: 0x48,
        phase,
    }
}

#[test]
fn a_layer_profile_alone_admits_a_run_without_the_row_proofs() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let layer_only = StartupAdmission {
        requested_backend: None,
        startup_recovery_clear: false,
        driver_can_transfer: false,
        ..ADMITTED
    };
    let result = run(hook, &control, &SLOT, layer_only, |callback, now| {
        hold_fn(&feed, true);
        assert_eq!(tap(callback, PAGE_UP, 10, now), (true, true, true));
        // Without the function-row proofs the layer takes no F-row key.
        assert_eq!(tap(callback, VOLUME_DOWN, 20, now), (false, false, false));
    });
    assert_eq!(result, Ok(()));
    assert_eq!(
        delivered(actions),
        [navigation(Phase::Down), navigation(Phase::Repeat)]
    );
    assert!(control.retired_cleanly());
}

#[test]
fn startup_needs_a_local_session_a_retired_hook_and_a_row_device_or_layer_profile() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    for (admission, observation) in [
        (
            StartupAdmission {
                local_session_confirmed: false,
                ..ADMITTED
            },
            layer(),
        ),
        (
            StartupAdmission {
                previous_windows_hook_retired: false,
                ..ADMITTED
            },
            layer(),
        ),
        (ADMITTED, LAYER),
    ] {
        let (hook, control, _actions, _feed) = hook(&Topology::exclusive());
        let mut messages = Fake::new(no_pump);
        control.publish(PERFORMABLE, messages.now + Duration::from_secs(1));
        control.publish_layer(observation, messages.now + Duration::from_secs(1));
        assert_eq!(
            hook.run_with(admission, &mut messages, &SLOT),
            Err(HookError::StartupRefused)
        );
        assert!(messages.calls.is_empty());
    }
}

#[test]
fn fn_layer_keys_act_only_while_fn_is_known_held_and_the_layer_admitted() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        // Fn unknown: no report yet.
        assert_eq!(tap(callback, PAGE_UP, 10, now), (false, false, false));
        hold_fn(&feed, true);
        assert_eq!(tap(callback, PAGE_UP, 20, now), (true, true, true));
        // Fn+F2 on a model whose function row the layer owns goes to the
        // function-row executor.
        assert_eq!(tap(callback, VOLUME_DOWN, 30, now), (true, true, true));
        hold_fn(&feed, false);
        assert_eq!(tap(callback, PAGE_UP, 40, now), (false, false, false));
        // A layer that is no longer admitted passes every key.
        hold_fn(&feed, true);
        control.publish_layer(
            LayerObservation {
                admitted: false,
                ..layer()
            },
            now + Duration::from_secs(60),
        );
        assert_eq!(tap(callback, PAGE_UP, 50, now), (false, false, false));
        // An expired layer word too.
        control.publish_layer(layer(), now);
        assert_eq!(tap(callback, PAGE_UP, 60, now), (false, false, false));
    });
    assert_eq!(result, Ok(()));
    let row = |phase| {
        Delivered::Row(Event {
            scan_code: 0x3C,
            action: openblade_domain::function_row::Action::VolumeDown,
            phase,
        })
    };
    assert_eq!(
        delivered(actions),
        [
            navigation(Phase::Down),
            navigation(Phase::Repeat),
            row(Phase::Down),
            row(Phase::Repeat),
            row(Phase::Up),
        ]
    );
    assert!(control.retired_cleanly());
}

#[test]
fn shortcuts_act_on_release_and_unperformable_ones_pass_through() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        hold_fn(&feed, true);
        assert_eq!(tap(callback, TOUCHPAD, 10, now), (true, true, true));
        assert_eq!(tap(callback, PERFORMANCE, 20, now), (true, true, true));
        // This build cannot change the refresh rate: Fn+R types R.
        assert_eq!(tap(callback, REFRESH, 30, now), (false, false, false));
        control.publish_layer(
            LayerObservation {
                performance: false,
                ..layer()
            },
            now + Duration::from_secs(60),
        );
        assert_eq!(tap(callback, PERFORMANCE, 40, now), (false, false, false));
    });
    assert_eq!(result, Ok(()));
    assert_eq!(
        delivered(actions),
        [
            Delivered::Shortcut(Shortcut::Touchpad),
            Delivered::Shortcut(Shortcut::Performance),
        ]
    );
}

#[test]
fn a_shared_keyboard_passes_latched_presses_and_resets_delivered_ones() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let shared = topology.clone();
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        hold_fn(&feed, true);
        edge(callback, PAGE_UP, false, 1, now);
        assert!(edge(callback, PAGE_UP, true, 2, now));
        // Another keyboard arrives: the repeat and release reach Windows.
        shared.exclusive.store(false, SeqCst);
        assert!(!edge(callback, PAGE_UP, true, 3, now));
        assert!(!edge(callback, PAGE_UP, false, 4, now));
        // A new press is checked again and passes too.
        assert!(!edge(callback, PAGE_UP, true, 5, now));
        assert!(!edge(callback, PAGE_UP, false, 6, now));
    });
    assert_eq!(result, Ok(()));
    assert_eq!(
        delivered(actions),
        [navigation(Phase::Down), Delivered::Reset]
    );
    // Only edges that could be swallowed run the check.
    assert_eq!(topology.asked.load(SeqCst), 3);
}

#[test]
fn ambiguous_fn_lost_packets_device_changes_and_fn_resets_cancel_the_layer() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        hold_fn(&feed, true);
        // Fn reported by a second collection: ambiguous, released, and the
        // held press is cancelled but stays swallowed through its release.
        edge(callback, TOUCHPAD, false, 1, now);
        assert!(edge(callback, TOUCHPAD, true, 2, now));
        let second = feed.collection(&KEYBOARD.replace("Col01", "Col02"));
        feed.report(modern(), second, &FN_HELD);
        callback.drain_layer(now);
        assert!(!feed_holds_fn(callback));
        assert!(edge(callback, TOUCHPAD, false, 3, now));
        // A device change clears the ambiguity; a lost packet then
        // invalidates Fn and cancels the delivered press.
        let feed = &feed;
        feed.device_changed();
        hold_fn(feed, true);
        callback.drain_layer(now);
        edge(callback, PAGE_UP, false, 5, now);
        assert!(edge(callback, PAGE_UP, true, 6, now));
        feed.packet_failed();
        assert!(!feed_holds_fn(callback));
        callback.drain_layer(now);
        assert!(
            edge(callback, PAGE_UP, false, 7, now),
            "cancelled, still swallowed"
        );
        // A device change passes every latched press through.
        hold_fn(feed, true);
        assert!(edge(callback, PAGE_UP, true, 8, now));
        feed.device_changed();
        callback.drain_layer(now);
        assert!(!edge(callback, PAGE_UP, false, 9, now));
        // Managed `ResetFunctionPInput`: Fn released and a delivered press
        // reset, its release still swallowed.
        hold_fn(feed, true);
        assert!(edge(callback, PAGE_UP, true, 10, now));
        control.reset_layer_fn();
        assert!(!feed_holds_fn(callback));
        assert!(edge(callback, PAGE_UP, false, 11, now));
    });
    assert_eq!(result, Ok(()));
    assert_eq!(
        delivered(actions),
        [
            // The Touchpad press is cancelled before its release acts.
            Delivered::Reset,
            navigation(Phase::Down),
            Delivered::Reset,
            navigation(Phase::Down),
            Delivered::Reset,
            navigation(Phase::Down),
            Delivered::Reset,
        ]
    );
}

fn feed_holds_fn(callback: &Callback) -> bool {
    callback.hook.shared.layer.function_held.load(SeqCst)
}

/// The Raw Input sink's events reach the layer as the feed's own calls: a
/// report sets Fn, an ended sink is a lost packet, and a session or device
/// change reads the local session again.
#[cfg(feature = "default-fn-layer")]
#[test]
fn the_raw_input_sink_s_events_drive_the_feed() {
    use crate::reactive_input::{Event, Hid, Report, Reset};
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, _actions, feed) = hook(&topology);
    let device = feed.classify(KEYBOARD);
    let report = |bytes: &[u8]| {
        Event::Hid(Hid {
            device,
            handle: 1,
            report: Report::new(bytes),
        })
    };
    let local = |callback: &Callback| callback.hook.shared.layer.local_session.load(SeqCst);
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, _| {
        feed.event(report(&FN_HELD), || unreachable!("no session read"));
        assert!(feed_holds_fn(callback));
        feed.event(Event::Ended, || unreachable!("no session read"));
        assert!(!feed_holds_fn(callback));
        feed.event(report(&FN_HELD), || true);
        feed.event(Event::Reset(Reset::Session), || false);
        assert!(!feed_holds_fn(callback) && !local(callback));
        feed.event(Event::Reset(Reset::DeviceChanged), || true);
        assert!(local(callback));
        // A report from a keyboard no profile names carries no Fn.
        feed.event(
            Event::Hid(Hid {
                device: feed.classify(OTHER_KEYBOARD),
                handle: 1,
                report: Report::new(&FN_HELD),
            }),
            || true,
        );
        assert!(!feed_holds_fn(callback));
    });
    assert_eq!(result, Ok(()));
}

#[test]
fn a_full_feed_queue_passes_every_latched_press() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        hold_fn(&feed, true);
        edge(callback, PAGE_UP, false, 1, now);
        assert!(edge(callback, PAGE_UP, true, 2, now));
        // Packets of another keyboard fill the queue before the hook drains.
        for time in 0..=INPUTS as u32 {
            feed.key(0x1E, 0, 1000 + time, None);
        }
        callback.drain_layer(now);
        assert!(!edge(callback, PAGE_UP, false, 3, now));
    });
    assert_eq!(result, Ok(()));
    assert_eq!(
        delivered(actions),
        [navigation(Phase::Down), Delivered::Reset]
    );
}

#[test]
fn raw_input_publishes_a_fresh_pass_through_shortcut_once() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::default();
    let (hook, control, actions, feed) = hook(&topology);
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        hold_fn(&feed, true);
        edge(callback, TOUCHPAD, false, 1, now);
        // The topology refuses, so the new press passes through the hook
        // and its Raw Input packet performs the shortcut.
        assert!(!edge(callback, TOUCHPAD, true, 2, now));
        feed.key(0x14, 0, 2, Some(modern()));
        assert!(!edge(callback, TOUCHPAD, true, 3, now));
        feed.key(0x14, 0, 3, Some(modern()));
        callback.drain_layer(now);
        // Another keyboard's packet of the same key does nothing.
        assert!(!edge(callback, TOUCHPAD, false, 4, now));
        assert!(!edge(callback, TOUCHPAD, true, 5, now));
        feed.key(0x14, 0, 5, None);
        callback.drain_layer(now);
    });
    assert_eq!(result, Ok(()));
    assert_eq!(
        delivered(actions),
        [Delivered::Shortcut(Shortcut::Touchpad)]
    );
    assert!(!control.needs_recovery(Recovery::HookLost));
}

#[test]
fn a_missed_release_of_a_delivered_press_acts_and_reinstalls_the_hook() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let mut pumps = 0;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        pumps += 1;
        match pumps {
            1 => {
                hold_fn(&feed, true);
                edge(callback, TOUCHPAD, false, 1, now);
                feed.key(0x14, 1, 1, Some(modern()));
                assert!(edge(callback, TOUCHPAD, true, 2, now));
                // Windows removed the hook: Raw Input sees a release it never
                // reported.
                feed.key(0x14, 1, 9, Some(modern()));
            }
            2 => {
                assert!(!callback.layer.keyboard.has_consumed_keys());
                control.stop();
            }
            _ => {}
        }
        Ok(true)
    });
    publish(&control, messages.now, layer());
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    assert_eq!(
        messages.calls,
        ["install", "pump", "replace", "pump", "uninstall"]
    );
    drop(messages);
    assert_eq!(
        delivered(actions),
        [Delivered::Shortcut(Shortcut::Touchpad)]
    );
    assert!(control.retired_cleanly());
}

#[test]
fn reinstalls_are_bounded_and_a_failed_replacement_retires_the_run() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    for (results, expected, calls) in [
        (
            vec![],
            Err(HookError::HookLost),
            vec!["replace", "replace", "replace"],
        ),
        (
            vec![Err(HookError::Replace(5))],
            Err(HookError::Replace(5)),
            vec!["replace"],
        ),
        (
            vec![Err(HookError::Unhook {
                code: 6,
                message_loop: None,
            })],
            Err(HookError::Unhook {
                code: 6,
                message_loop: None,
            }),
            vec!["replace"],
        ),
    ] {
        let topology = Topology::exclusive();
        let (hook, control, _actions, feed) = hook(&topology);
        let mut pumps = 0_u32;
        let mut messages = Fake::new(|_: &mut Callback, _| {
            pumps += 1;
            // An F-row release of the laptop keyboard the hook never saw, on
            // every pass, until the run retires.
            feed.key(0x3C, 1, pumps, Some(modern()));
            if pumps > 10 {
                control.stop();
            }
            Ok(true)
        });
        messages.replace_results = results;
        publish(&control, messages.now, layer());
        assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), expected);
        let replaced: Vec<_> = messages
            .calls
            .iter()
            .filter(|call| **call == "replace")
            .copied()
            .collect();
        assert_eq!(replaced, calls);
        assert_eq!(messages.calls.last(), Some(&"uninstall"));
        assert!(control.needs_recovery(Recovery::HookLost));
        // The slot is released unless the old hook's removal is unconfirmed;
        // the error itself keeps the supervisor from installing again.
        assert_eq!(
            control.retired_cleanly(),
            !matches!(expected, Err(HookError::Unhook { .. }))
        );
    }
}

/// A failed replacement retires the run; a missed edge seen while it drains a
/// held press never replaces the hook again.
#[test]
fn a_failed_replacement_is_never_retried_while_the_run_drains() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, _actions, feed) = hook(&topology);
    let mut pumps = 0_u32;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        pumps += 1;
        if pumps == 1 {
            // Fn+F2 held: its delivered action holds output until its release.
            hold_fn(&feed, true);
            edge(callback, VOLUME_DOWN, false, 1, now);
            feed.key(0x3C, 1, 1, Some(modern()));
            assert!(edge(callback, VOLUME_DOWN, true, 2, now));
        }
        // An F3 release of the laptop keyboard the hook never saw.
        feed.key(0x3D, 1, pumps + 2, Some(modern()));
        Ok(true)
    });
    messages.replace_results = vec![Err(HookError::Replace(5))];
    publish(&control, messages.now, layer());
    assert_eq!(
        hook.run_with(ADMITTED, &mut messages, &SLOT),
        Err(HookError::Replace(5))
    );
    let calls = &messages.calls;
    assert_eq!(calls.iter().filter(|call| **call == "replace").count(), 1);
    // The run kept pumping, and seeing missed edges, while it drained the held
    // press until its deadline.
    assert!(
        calls.iter().filter(|call| **call == "pump").count() > 2,
        "{calls:?}"
    );
}

#[test]
fn an_observed_edge_or_an_unowned_key_never_reinstalls() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, _actions, feed) = hook(&topology);
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        // The hook saw this edge: Raw Input's copy matches it.
        edge(callback, VOLUME_DOWN, false, 7, now);
        feed.key(0x3C, 1, 7, Some(modern()));
        // Another keyboard's edge is not the laptop's.
        feed.key(0x3C, 1, 8, None);
        // An untracked F-row key while the run does not own the row.
        callback.layer.owns_function_row = false;
        feed.key(0x3D, 1, 9, Some(modern()));
        control.stop();
        Ok(true)
    });
    publish(&control, messages.now, layer());
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    assert!(!messages.calls.contains(&"replace"));
}

#[test]
fn injected_keys_never_reach_the_layer() {
    let (hook, _control, _actions) = FunctionRowHook::new();
    drop(hook);
    let packet = KBDLLHOOKSTRUCT {
        scanCode: 0x48,
        flags: LLKHF_EXTENDED | LLKHF_INJECTED,
        ..KBDLLHOOKSTRUCT::default()
    };
    assert!(decode_edge(true, &packet).is_none());
}

/// Every recorded managed latch row through the hook callback, in lockstep
/// with the domain latch that `openblade-domain`'s vector test pins to
/// managed. The hook derives was-down from the edges it saw, Fn from the
/// feed's atomic, admission from the layer word and the topology from the
/// injected check; a step that is not admitted first cancels, as managed's
/// `ReadBlade18Admission` does.
#[test]
fn the_recorded_latch_vectors_replay_through_the_hook() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    const VECTORS: &str = include_str!(
        "../../../../../tools/openblade-windows-host/tests/data/default-fn-layer-vectors.json"
    );
    let section = &VECTORS[VECTORS.find("\"keyboard\":[").expect("keyboard section")..];
    let rows: Vec<Vec<&str>> = section
        .split("\"steps\":[")
        .skip(1)
        .map(|row| {
            row[..row.find(']').expect("steps end")]
                .split('"')
                .filter(|step| !step.is_empty() && *step != ",")
                .collect()
        })
        .collect();
    assert!(rows.len() >= 10, "{} rows", rows.len());
    let topology = Topology::default();
    // Room for every delivery of the replay: nothing consumes them.
    let (mut hook, control, _actions) = FunctionRowHook::with_capacity(4096);
    // Windows key state, as each step reads it.
    let held = Arc::new(AtomicBool::new(false));
    let key_down = Arc::clone(&held);
    hook.key_down = Box::new(move |_| key_down.load(SeqCst));
    let hook = hook.with_exclusive(topology.check());
    hook.layer_feed().set_local_session(true);
    let mut replayed = 0;
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        for row in &rows {
            let mut reference = Keyboard::default();
            callback.layer.keyboard = Keyboard::default();
            callback.layer.confirmed = 0;
            for step in row {
                let step: Vec<&str> = step.split(' ').collect();
                let flag = |index: usize| step[index] == "1";
                let key = || Key::new(u16::from_str_radix(step[1], 16).expect("scan"), flag(2));
                match step[0] {
                    "h" => {
                        let key = key();
                        let (down, was_down, fn_held, admitted) =
                            (flag(3), flag(4), flag(5), flag(6));
                        held.store(was_down, SeqCst);
                        callback
                            .hook
                            .shared
                            .layer
                            .function_held
                            .store(fn_held, SeqCst);
                        topology.exclusive.store(flag(7), SeqCst);
                        control.publish_layer(
                            LayerObservation {
                                admitted,
                                refresh_rate: true,
                                ..layer()
                            },
                            now + Duration::from_secs(60),
                        );
                        if !admitted {
                            reference.cancel();
                        }
                        let asked_before = topology.asked.load(SeqCst);
                        let mut asked = false;
                        let expected = reference.process_exclusive(
                            key,
                            down,
                            was_down,
                            fn_held,
                            admitted,
                            || {
                                asked = true;
                                flag(7)
                            },
                        );
                        let suppress = edge(callback, key, down, 0, now);
                        assert_eq!(suppress, expected.suppress, "{step:?}");
                        assert_eq!(
                            topology.asked.load(SeqCst) > asked_before,
                            asked,
                            "{step:?}"
                        );
                    }
                    "f" => assert_eq!(
                        callback.layer.keyboard.take_fresh_pass_through(key()),
                        reference.take_fresh_pass_through(key())
                    ),
                    "r" => {
                        let owns = step[4] == "WindowsHook";
                        assert_eq!(
                            callback
                                .layer
                                .keyboard
                                .reconcile_missed_edge(key(), flag(3), owns),
                            reference.reconcile_missed_edge(key(), flag(3), owns)
                        );
                    }
                    "c" => {
                        callback.layer.keyboard.cancel_press(key());
                        reference.cancel_press(key());
                    }
                    "cancel" => {
                        callback.cancel_layer();
                        reference.cancel();
                    }
                    "passAll" => {
                        callback.layer.keyboard.pass_through_all_presses();
                        reference.pass_through_all_presses();
                    }
                    other => panic!("unknown step {other}"),
                }
                assert_eq!(callback.layer.keyboard, reference, "{step:?}");
                replayed += 1;
            }
        }
    });
    assert_eq!(result, Ok(()));
    assert!(replayed > 40, "{replayed} steps");
}

fn replaces(calls: &[&'static str]) -> usize {
    calls.iter().filter(|call| **call == "replace").count()
}

/// The Raw Input feed is subscribed before the hook thread installs, so keys
/// typed in between are queued for the first drain. Windows sends the hook a
/// key before its Raw Input packet, stamped with the same message time: a
/// packet stamped no later than the install was typed before the hook
/// existed, and shows nothing about it (managed registers Raw Input and
/// installs the hook back to back on one thread).
#[test]
fn packets_typed_before_the_install_never_replace_the_hook() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let layer_only = StartupAdmission {
        requested_backend: None,
        startup_recovery_clear: false,
        driver_can_transfer: false,
        ..ADMITTED
    };
    for (admission, make, typed, expected) in [
        // P typed and released just before the install, then just after.
        (ADMITTED, 0x19, 199, 0),
        (ADMITTED, 0x19, 200, 0),
        (ADMITTED, 0x19, 201, 1),
        // An arrow on a layer-only run.
        (layer_only, 0x48, 150, 0),
        (layer_only, 0x48, 250, 1),
    ] {
        let topology = Topology::exclusive();
        let (hook, control, _actions, feed) = hook(&topology);
        let mut pumps = 0;
        let mut messages = Fake::new(|_: &mut Callback, _| {
            pumps += 1;
            if pumps == 2 {
                control.stop();
            }
            Ok(true)
        });
        messages.tick.store(200, SeqCst);
        publish(&control, messages.now, layer());
        let flags = if make == 0x48 { 2 } else { 0 };
        feed.key(make, flags, typed, Some(modern()));
        feed.key(make, flags | 1, typed, Some(modern()));
        assert_eq!(hook.run_with(admission, &mut messages, &SLOT), Ok(()));
        assert_eq!(replaces(&messages.calls), expected, "{make:#x} at {typed}");
    }
}

/// A replacement moves the install time: a packet typed before it, which
/// reaches the hook thread after it, does not replace the new hook.
#[test]
fn a_packet_typed_before_a_replacement_never_replaces_it_again() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, _actions, feed) = hook(&topology);
    let clock = Arc::new(AtomicU32::new(0));
    let mut pumps = 0;
    let pump_clock = Arc::clone(&clock);
    let mut messages = Fake::new(|_: &mut Callback, _| {
        pumps += 1;
        // F3 releases of the laptop keyboard that the hook never saw.
        match pumps {
            1 => {
                feed.key(0x3D, 1, 5, Some(modern()));
                pump_clock.store(10, SeqCst);
            }
            2 => feed.key(0x3D, 1, 7, Some(modern())),
            3 => feed.key(0x3D, 1, 11, Some(modern())),
            _ => control.stop(),
        }
        Ok(true)
    });
    messages.tick = clock;
    publish(&control, messages.now, layer());
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    assert_eq!(
        messages.calls[..7],
        [
            "install", "pump", "replace", "pump", "pump", "replace", "pump"
        ]
    );
}

/// A replacement keeps the records of edges the old hook saw: their Raw
/// Input packets may still be on their way, and must not read as missed.
#[test]
fn the_health_records_survive_a_replacement() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, _actions, feed) = hook(&topology);
    let mut pumps = 0_u32;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        pumps += 1;
        if pumps == 1 {
            // The one edge the hook never saw: R down on the laptop keyboard.
            feed.key(0x13, 0, 1000, Some(modern()));
        } else {
            // The Raw Input copy of the edge the hook saw in the last pass.
            let previous = pumps - 1;
            feed.key(
                0x14,
                u16::from(previous.is_multiple_of(2)),
                previous,
                Some(modern()),
            );
        }
        // The hook sees the next edge of T, typed without Fn.
        assert!(!edge(callback, TOUCHPAD, pumps % 2 == 1, pumps, now));
        if pumps > 20 {
            control.stop();
        }
        Ok(true)
    });
    publish(&control, messages.now, layer());
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    assert_eq!(replaces(&messages.calls), 1);
    assert!(!control.needs_recovery(Recovery::HookLost));
}

/// A swallowed layer key whose delivery holds no output (Fn+Up's Page Up is
/// sent at its press) owes nothing at a stop or handoff. A delivered F-row
/// action holds output until its release, as a suppressed row key does.
#[test]
fn only_a_layer_key_that_holds_output_keeps_a_stop_waiting() {
    // An unclean run delivers nothing more.
    for (key, holds, expected) in [
        (PAGE_UP, false, vec![navigation(Phase::Down)]),
        (VOLUME_DOWN, true, vec![]),
    ] {
        let slot = Box::leak(Box::new(AtomicBool::new(false)));
        let topology = Topology::exclusive();
        let (hook, control, actions, feed) = hook(&topology);
        let result = run(hook, &control, slot, ADMITTED, |callback, now| {
            hold_fn(&feed, true);
            edge(callback, key, false, 1, now);
            assert!(edge(callback, key, true, 2, now));
        });
        assert_eq!(result, Ok(()));
        assert_eq!(delivered(actions), expected, "{key:?}");
        assert_eq!(control.needs_recovery(Recovery::KeysHeld), holds, "{key:?}");
        assert_eq!(
            control.needs_recovery(Recovery::ReleaseLost),
            holds,
            "{key:?}"
        );
        assert_eq!(control.retired_cleanly(), !holds, "{key:?}");
    }
}

/// Managed reads `GetAsyncKeyState` in the hook: a down is new unless Windows
/// already holds the key. The first press of a run is swallowed, a key held
/// before the run passes through, and the reader gets the packet's key.
#[test]
fn a_layer_down_repeats_a_press_only_while_windows_holds_the_key() {
    for held in [false, true] {
        let slot = Box::leak(Box::new(AtomicBool::new(false)));
        let topology = Topology::exclusive();
        let (mut hook, control, _actions, feed) = hook(&topology);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let reader = Arc::clone(&asked);
        hook.key_down = Box::new(move |virtual_key| {
            reader.lock().unwrap().push(virtual_key);
            held
        });
        let result = run(hook, &control, slot, ADMITTED, |callback, now| {
            hold_fn(&feed, true);
            // No release seen first.
            assert_eq!(edge(callback, VOLUME_DOWN, true, 1, now), !held);
            assert_eq!(edge(callback, VOLUME_DOWN, false, 2, now), !held);
        });
        assert_eq!(result, Ok(()));
        // Asked for the down only, with the packet's virtual key.
        assert_eq!(*asked.lock().unwrap(), [u32::from(VK_F1) + 1], "{held}");
    }
}

/// A release the hook missed and Raw Input reconciled leaves the key up in
/// Windows: its next Fn press is swallowed and acts.
#[test]
fn the_press_after_a_reconciled_release_is_swallowed() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let mut pumps = 0;
    let mut next = Vec::new();
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        pumps += 1;
        match pumps {
            1 => {
                hold_fn(&feed, true);
                edge(callback, PAGE_UP, false, 1, now);
                assert!(edge(callback, PAGE_UP, true, 2, now));
                // Windows removed the hook; the release reaches Raw Input only.
                feed.key(0x48, 3, 9, Some(modern()));
            }
            2 => {
                next.push(edge(callback, PAGE_UP, true, 20, now));
                next.push(edge(callback, PAGE_UP, false, 21, now));
                control.stop();
            }
            _ => {}
        }
        Ok(true)
    });
    publish(&control, messages.now, layer());
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    assert_eq!(replaces(&messages.calls), 1);
    drop(messages);
    assert_eq!(next, [true, true]);
    assert_eq!(
        delivered(actions),
        [navigation(Phase::Down), navigation(Phase::Down)]
    );
}

/// A cancel retires the run: a layer press that arrives before the loop sees
/// it passes through, as the row's own press does, and nothing acts.
#[test]
fn a_layer_press_in_the_pass_of_a_cancel_passes_through() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let mut pumps = 0;
    let mut edges = Vec::new();
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        pumps += 1;
        if pumps == 1 {
            hold_fn(&feed, true);
            edge(callback, PAGE_UP, false, 1, now);
            control.cancel();
            edges.push(edge(callback, PAGE_UP, true, 2, now));
            edges.push(edge(callback, PAGE_UP, false, 3, now));
        }
        Ok(true)
    });
    publish(&control, messages.now, layer());
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    drop(messages);
    assert_eq!(edges, [false, false]);
    assert_eq!(delivered(actions), []);
}

/// Managed `FunctionRowHookRecovery`: an F-row release of the row model's
/// own keyboard that the hook missed delivers the release its suppressed
/// press owes, and replaces the hook unless it was typed before the
/// install, across the message clock's wrap. Another keyboard's packet, and
/// an extended key with F2's scan code, change nothing.
#[test]
fn a_missed_row_release_of_the_row_keyboard_recovers_the_row() {
    for device in [Device::Rz09_0581, Device::Rz09_0528] {
        for (installed, released, expected) in [
            (0, 4, 1),
            (100, 4, 0),
            (100, 100, 0),
            (100, 101, 1),
            (u32::MAX, 0, 1),
            (5, u32::MAX, 0),
        ] {
            let case = format!("{device:?} installed at {installed}, released at {released}");
            let (result, run) = RowRun::new(device, installed).script(|callback, now, pass| {
                if pass.number > 1 {
                    return true;
                }
                // Fn up: the layer passes F2, and the row swallows it.
                edge(callback, VOLUME_DOWN, false, 1, now);
                pass.row_key(1, false);
                assert!(edge(callback, VOLUME_DOWN, true, 2, now));
                // An unnamed keyboard's F3, and an extended key with F2's
                // scan code, typed after every install.
                pass.feed.key(0x3D, 0, 200, None);
                pass.feed.key(0x3C, 3, 200, pass.keyboard);
                pass.row_key(released, false);
                false
            });
            assert_eq!(result, Ok(()), "{case}");
            assert_eq!(run.replaces, expected, "{case}");
            assert_eq!(run.phases, F2_TAP, "{case}");
            assert!(run.clean, "{case}");
        }
    }
}

const F2_TAP: [(u16, Phase); 2] = [(0x3C, Phase::Down), (0x3C, Phase::Up)];

/// A row run on RZ09-0581 or RZ09-0528 from the message time `installed`,
/// its layer admitted for RZ09-0508 and Fn released. After it ran: the
/// replacements, the row phases still delivered and whether it retired
/// cleanly.
struct RowRun {
    device: Device,
    installed: u32,
    replaces: usize,
    phases: Vec<(u16, Phase)>,
    clean: bool,
}

/// One pump of a [`RowRun`].
struct Pass<'a> {
    number: usize,
    feed: &'a LayerFeed,
    control: &'a HookControl,
    /// The worker's end, which a script may take.
    actions: &'a mut Option<HookActions>,
    /// The row model's laptop keyboard.
    keyboard: Option<&'static Profile>,
}

impl Pass<'_> {
    /// The Raw Input packet of an F2 edge of the row model's keyboard.
    fn row_key(&self, time: u32, down: bool) {
        self.feed.key(0x3C, u16::from(!down), time, self.keyboard);
    }
}

impl RowRun {
    fn new(device: Device, installed: u32) -> Self {
        Self {
            device,
            installed,
            replaces: 0,
            phases: Vec::new(),
            clean: false,
        }
    }

    /// Run `script` on every pump; it returns true to stop the run.
    fn script(
        mut self,
        mut script: impl FnMut(&mut Callback, Instant, Pass<'_>) -> bool,
    ) -> (Result<(), HookError>, Self) {
        let slot: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
        let topology = Topology::exclusive();
        let (hook, control, actions, feed) = hook(&topology);
        let mut actions = Some(actions);
        let keyboard = find(Some(match self.device {
            Device::Rz09_0581 => "RZ09-0581",
            Device::Rz09_0528 => "RZ09-0528",
            Device::Rz09_0484 => "RZ09-0484",
        }));
        let mut number = 0;
        let mut messages = Fake::new(|callback: &mut Callback, now| {
            number += 1;
            if number == 1 {
                hold_fn(&feed, false);
            }
            let pass = Pass {
                number,
                feed: &feed,
                control: &control,
                actions: &mut actions,
                keyboard,
            };
            if script(callback, now, pass) {
                control.stop();
            }
            Ok(true)
        });
        messages.tick.store(self.installed, SeqCst);
        let until = messages.now + Duration::from_secs(60);
        let row = Observation {
            exact_device: Some(self.device),
            ..ACTIVE_ROW
        };
        control.publish(row, until);
        control.publish_layer(layer(), until);
        let result = hook.run_with(ADMITTED, &mut messages, slot);
        self.replaces = replaces(&messages.calls);
        drop(messages);
        self.phases = actions.map_or_else(Vec::new, row_phases);
        self.clean = control.retired_cleanly();
        (result, self)
    }
}

fn row_phases(actions: HookActions) -> Vec<(u16, Phase)> {
    delivered(actions)
        .into_iter()
        .map(|delivered| match delivered {
            Delivered::Row(event) => (event.scan_code, event.phase),
            other => panic!("{other:?}"),
        })
        .collect()
}

/// Managed passes a press whose down the hook missed: Windows got the down,
/// so its repeats and release pass too. The run takes the missed down as the
/// key's state, so a repeat never reads as a new press, whatever the run saw
/// of the key before.
#[test]
fn a_missed_row_down_passes_the_rest_of_its_press() {
    // 0: no earlier edge, 1: a release, 2: a whole tap.
    for earlier in 0..3 {
        let mut verdicts = Vec::new();
        let (result, run) =
            RowRun::new(Device::Rz09_0581, 0).script(|callback, now, pass| match pass.number {
                1 => {
                    if earlier >= 1 {
                        edge(callback, VOLUME_DOWN, false, 1, now);
                        pass.row_key(1, false);
                    }
                    if earlier == 2 {
                        assert!(edge(callback, VOLUME_DOWN, true, 2, now));
                        assert!(edge(callback, VOLUME_DOWN, false, 3, now));
                        pass.row_key(2, true);
                        pass.row_key(3, false);
                    }
                    pass.row_key(10, true);
                    false
                }
                _ => {
                    verdicts.push(edge(callback, VOLUME_DOWN, true, 20, now));
                    verdicts.push(edge(callback, VOLUME_DOWN, false, 30, now));
                    true
                }
            });
        assert_eq!(result, Ok(()), "{earlier}");
        assert_eq!(verdicts, [false, false], "{earlier}");
        let tapped = if earlier == 2 { &F2_TAP[..] } else { &[] };
        assert_eq!(run.phases, tapped, "{earlier}");
        assert_eq!(run.replaces, 1, "{earlier}");
        assert!(run.clean, "{earlier}");
    }
}

/// After a missed release that the run recovered, the key is up in Windows:
/// its next press is new, swallowed and delivered, as managed's is.
#[test]
fn the_press_after_a_missed_row_release_acts() {
    let mut verdicts = Vec::new();
    let (result, run) = RowRun::new(Device::Rz09_0581, 0).script(|callback, now, pass| {
        if pass.number == 1 {
            edge(callback, VOLUME_DOWN, false, 1, now);
            pass.row_key(1, false);
            assert!(edge(callback, VOLUME_DOWN, true, 2, now));
            pass.row_key(2, true);
            // Its release, which the hook missed.
            pass.row_key(4, false);
            return false;
        }
        for time in [20, 40] {
            verdicts.push(edge(callback, VOLUME_DOWN, true, time, now));
            verdicts.push(edge(callback, VOLUME_DOWN, false, time + 10, now));
        }
        true
    });
    assert_eq!(result, Ok(()));
    assert_eq!(verdicts, [true; 4]);
    assert_eq!(run.phases, F2_TAP.repeat(3));
    assert!(run.clean);
}

/// An F-row edge the hook saw recovers nothing when its Raw Input packet
/// arrives: the press keeps its release, and the hook is not replaced.
#[test]
fn an_observed_row_edge_recovers_nothing() {
    let (result, run) = RowRun::new(Device::Rz09_0581, 0).script(|callback, now, pass| {
        edge(callback, VOLUME_DOWN, false, 1, now);
        pass.row_key(1, false);
        assert!(edge(callback, VOLUME_DOWN, true, 2, now));
        pass.row_key(2, true);
        callback.drain_layer(now);
        assert!(edge(callback, VOLUME_DOWN, false, 3, now));
        pass.row_key(3, false);
        callback.drain_layer(now);
        true
    });
    assert_eq!(result, Ok(()));
    assert_eq!(run.replaces, 0);
    assert_eq!(run.phases, F2_TAP);
    assert!(run.clean);
}

/// The packet's keyboard is the run's row model, whatever the status says
/// when it arrives: an invalidated status still recovers the release.
#[test]
fn a_missed_row_release_recovers_after_the_status_is_invalidated() {
    let (result, run) = RowRun::new(Device::Rz09_0581, 0).script(|callback, now, pass| {
        edge(callback, VOLUME_DOWN, false, 1, now);
        pass.row_key(1, false);
        assert!(edge(callback, VOLUME_DOWN, true, 2, now));
        pass.row_key(2, true);
        callback.drain_layer(now);
        pass.control.invalidate();
        pass.row_key(4, false);
        callback.drain_layer(now);
        true
    });
    assert_eq!(result, Ok(()));
    assert_eq!(run.phases, F2_TAP);
    assert!(run.clean);
}

/// A recovered release that cannot reach the worker leaves its output held:
/// the run needs recovery and does not hand off.
#[test]
fn a_recovered_row_release_that_cannot_be_queued_is_lost() {
    let (_, run) = RowRun::new(Device::Rz09_0581, 0).script(|callback, now, pass| {
        if pass.number == 1 {
            edge(callback, VOLUME_DOWN, false, 1, now);
            pass.row_key(1, false);
            assert!(edge(callback, VOLUME_DOWN, true, 2, now));
            pass.row_key(2, true);
            callback.drain_layer(now);
            *pass.actions = None;
            pass.row_key(4, false);
            callback.drain_layer(now);
            assert!(pass.control.needs_recovery(Recovery::ReleaseLost));
        }
        false
    });
    assert!(!run.clean);
}

/// A row press in the pass that stops the run or loses its worker passes
/// through. The row's own route sees the stop too, without the layer's
/// route before it. A run whose worker is gone retires by itself, typed
/// into or not.
#[test]
fn a_row_press_in_the_pass_of_a_stop_or_a_lost_worker_passes_through() {
    for (stop, typed) in [(true, true), (false, true), (false, false)] {
        let case = format!("stop {stop}, typed {typed}");
        let mut verdicts = Vec::new();
        let (result, run) = RowRun::new(Device::Rz09_0581, 0).script(|callback, now, pass| {
            if pass.number == 1 {
                edge(callback, VOLUME_DOWN, false, 1, now);
                if stop {
                    pass.control.stop();
                    verdicts.push(callback.route(key(0x3C, true), false, now));
                    verdicts.push(callback.route(key(0x3C, false), true, now));
                } else {
                    *pass.actions = None;
                }
                if typed {
                    verdicts.push(edge(callback, VOLUME_DOWN, true, 2, now));
                    verdicts.push(edge(callback, VOLUME_DOWN, false, 3, now));
                }
            }
            false
        });
        assert_eq!(result, Ok(()), "{case}");
        assert!(verdicts.iter().all(|swallowed| !swallowed), "{case}");
        assert_eq!(run.phases, [], "{case}");
    }
}

/// Windows removes the hook a fourth time in the window while a swallowed
/// row key is down, its press already performed. The run retires as
/// `HookLost` and never hands off, whether the key's release then reached
/// Raw Input or the key stays down: the supervisor blocks rather than guess
/// the output's state.
#[test]
fn a_hook_lost_while_a_row_key_is_down_never_hands_off() {
    for released in [true, false] {
        let mut performed = Vec::new();
        let (result, run) = RowRun::new(Device::Rz09_0581, 0).script(|callback, now, pass| {
            // Layer key edges of the laptop keyboard that the hook missed.
            let missed = |time, down: bool| {
                pass.feed
                    .key(0x48, 2 | u16::from(!down), time, Some(modern()))
            };
            match pass.number {
                1 => {
                    edge(callback, VOLUME_DOWN, false, 1, now);
                    pass.row_key(1, false);
                    assert!(edge(callback, VOLUME_DOWN, true, 2, now));
                    if let Some(actions) = pass.actions.as_mut() {
                        actions.dispatch(|event| {
                            performed.push(event);
                            Ok(())
                        });
                    }
                    missed(10, true);
                }
                2 => missed(20, false),
                3 => missed(30, true),
                4 if released => pass.row_key(40, false),
                4 => missed(40, false),
                _ => {}
            }
            false
        });
        assert_eq!(result, Err(HookError::HookLost), "{released}");
        assert_eq!(run.replaces, 3, "{released}");
        assert!(
            matches!(
                performed[..],
                [Delivered::Row(Event {
                    scan_code: 0x3C,
                    phase: Phase::Down,
                    ..
                })]
            ),
            "{performed:?}"
        );
        assert_eq!(run.phases, [], "{released}");
        assert!(!run.clean, "{released}");
    }
}

/// A cancel releases what a delivered F-row action holds: once the executor
/// has its reset, a stop no longer waits for the key's release.
#[test]
fn a_cancel_releases_the_output_a_layer_press_holds() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        hold_fn(&feed, true);
        edge(callback, VOLUME_DOWN, false, 1, now);
        assert!(edge(callback, VOLUME_DOWN, true, 2, now));
        assert_ne!(callback.layer.holding, 0);
        feed.device_changed();
        callback.drain_layer(now);
        assert_eq!(callback.layer.holding, 0);
    });
    assert_eq!(result, Ok(()));
    assert_eq!(delivered(actions).last(), Some(&Delivered::Reset));
    assert!(control.retired_cleanly());
}

/// A missed down of a delivered F-row press whose reset cannot be queued
/// leaves the output held: the stop waits for it and the run needs recovery.
#[test]
fn a_missed_down_whose_reset_is_lost_keeps_the_output_held() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    // Room for F2's press and its release only.
    let (hook, control, actions) = FunctionRowHook::with_capacity(2);
    let hook = hook.with_exclusive(topology.check());
    let feed = hook.layer_feed();
    feed.set_local_session(true);
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        hold_fn(&feed, true);
        edge(callback, VOLUME_DOWN, false, 1, now);
        feed.key(0x3C, 1, 1, Some(modern()));
        assert!(edge(callback, VOLUME_DOWN, true, 2, now));
        feed.key(0x3C, 0, 2, Some(modern()));
        // Fn+T without room for its release passes, and its Raw Input
        // packet queues the touchpad toggle into the last slot.
        edge(callback, TOUCHPAD, false, 3, now);
        assert!(!edge(callback, TOUCHPAD, true, 4, now));
        feed.key(0x14, 0, 4, Some(modern()));
        callback.drain_layer(now);
        assert_eq!(callback.hook.shared.pending.load(SeqCst), 2);
        // F2's down, which the hook missed: its reset finds the queue full.
        feed.key(0x3C, 0, 5, Some(modern()));
        callback.drain_layer(now);
        assert_eq!(callback.layer.confirmed, 0);
        assert_ne!(callback.layer.holding, 0);
    });
    assert_eq!(result, Ok(()));
    assert!(control.needs_recovery(Recovery::KeysHeld));
    assert!(!control.retired_cleanly());
    // A run that needs recovery performs nothing more.
    assert_eq!(delivered(actions), []);
}

/// Invalidating the admission withdraws the layer's word as well as the
/// row's: a layer key then passes.
#[test]
fn an_invalidated_admission_passes_every_layer_key() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        hold_fn(&feed, true);
        control.invalidate();
        assert!(!edge(callback, PAGE_UP, true, 1, now));
        assert!(!edge(callback, PAGE_UP, false, 2, now));
    });
    assert_eq!(result, Ok(()));
    assert_eq!(delivered(actions), []);
}

/// A press is swallowed only while the queue keeps a slot for its release:
/// without one it passes, and its release passes with it.
#[test]
fn a_layer_press_without_room_for_its_release_passes() {
    for (capacity, swallowed) in [(1, false), (2, true)] {
        let slot = Box::leak(Box::new(AtomicBool::new(false)));
        let topology = Topology::exclusive();
        let (hook, control, actions) = FunctionRowHook::with_capacity(capacity);
        let hook = hook.with_exclusive(topology.check());
        let feed = hook.layer_feed();
        feed.set_local_session(true);
        let result = run(hook, &control, slot, ADMITTED, |callback, now| {
            hold_fn(&feed, true);
            assert_eq!(edge(callback, PAGE_UP, true, 1, now), swallowed);
            assert_eq!(edge(callback, PAGE_UP, false, 2, now), swallowed);
        });
        assert_eq!(result, Ok(()));
        let expected = if swallowed {
            vec![navigation(Phase::Down)]
        } else {
            vec![]
        };
        assert_eq!(delivered(actions), expected, "{capacity}");
    }
}

/// Managed `ProcessKeyboard`: a down the hook missed of a key whose press
/// was delivered means its release was missed too, so the executor resets.
/// A missed down of a key with nothing delivered resets nothing.
#[test]
fn a_missed_down_of_a_delivered_press_resets_it() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        hold_fn(&feed, true);
        edge(callback, VOLUME_DOWN, false, 1, now);
        feed.key(0x3C, 1, 1, Some(modern()));
        assert!(edge(callback, VOLUME_DOWN, true, 2, now));
        feed.key(0x3D, 0, 3, Some(modern()));
        callback.drain_layer(now);
        assert_eq!(
            callback.layer.confirmed,
            1 << VOLUME_DOWN.action().unwrap().index()
        );
        feed.key(0x3C, 0, 4, Some(modern()));
        callback.drain_layer(now);
        assert_eq!(callback.layer.confirmed, 0);
        assert_eq!(callback.layer.holding, 0);
    });
    assert_eq!(result, Ok(()));
    let delivered = delivered(actions);
    assert!(
        matches!(
            delivered[..],
            [
                Delivered::Row(Event {
                    scan_code: 0x3C,
                    phase: Phase::Down,
                    ..
                }),
                Delivered::Reset
            ]
        ),
        "{delivered:?}"
    );
    assert!(control.retired_cleanly());
}

/// Managed `ResetFunctionPInput` resets the Fn source itself: a packet that
/// follows it cannot publish the Fn held before the reset. An unadmitted
/// layer invalidates the source the same way.
#[test]
fn a_reset_or_an_unadmitted_layer_clears_the_fn_source() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    for reset in [true, false] {
        let topology = Topology::exclusive();
        let (hook, control, _actions, feed) = hook(&topology);
        let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
            hold_fn(&feed, true);
            assert!(feed_holds_fn(callback));
            if reset {
                control.reset_layer_fn();
            } else {
                control.publish_layer(
                    LayerObservation {
                        admitted: false,
                        ..layer()
                    },
                    now + Duration::from_secs(60),
                );
            }
            // Any packet republishes the source's Fn.
            feed.key(0x1E, 0, 3, Some(modern()));
            assert!(!feed_holds_fn(callback), "{reset}");
        });
        assert_eq!(result, Ok(()));
    }
}

/// A report of the bound collection with a length the profile does not
/// accept invalidates Fn and cancels a delivered press. Another collection's
/// such report changes nothing.
#[test]
fn a_report_of_the_wrong_length_invalidates_only_its_bound_collection() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let mut long = [0; 65];
    long[..FN_HELD.len()].copy_from_slice(&FN_HELD);
    for bound in [true, false] {
        let topology = Topology::exclusive();
        let (hook, control, actions, feed) = hook(&topology);
        let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
            hold_fn(&feed, true);
            edge(callback, PAGE_UP, false, 1, now);
            assert!(edge(callback, PAGE_UP, true, 2, now));
            let collection = if bound {
                feed.collection(KEYBOARD)
            } else {
                feed.collection(&KEYBOARD.replace("Col01", "Col02"))
            };
            feed.report(modern(), collection, &long);
            callback.drain_layer(now);
            assert_eq!(feed_holds_fn(callback), !bound, "{bound}");
        });
        assert_eq!(result, Ok(()));
        let mut expected = vec![navigation(Phase::Down)];
        if bound {
            expected.push(Delivered::Reset);
        }
        assert_eq!(delivered(actions), expected, "{bound}");
    }
}

/// The admission word keeps every profile apart, the two that share a model
/// number included, and only that laptop's keyboard sends the layer's packets.
#[test]
fn the_admission_word_names_each_profile_by_its_usb_product() {
    use crate::function_row_hook::layer::same_profile;
    use openblade_domain::default_fn_layer::catalog::PROFILES;
    for profile in &PROFILES {
        let observation = LayerObservation {
            profile: Some(profile),
            admitted: true,
            windows_hook: false,
            performance: true,
            refresh_rate: false,
            touchpad: true,
        };
        let unpacked = LayerObservation::unpack(observation.pack());
        assert_eq!(unpacked, observation);
        let read = unpacked.profile.unwrap();
        assert_eq!(read.usb_product_id, profile.usb_product_id);
        for other in &PROFILES {
            assert_eq!(
                same_profile(Some(other), profile),
                std::ptr::eq(other, profile),
                "{} {}",
                other.usb_product_id,
                profile.usb_product_id
            );
        }
    }
}

/// A recovery raised while layer F-row keys are held reaches no executor with
/// the reset of their cancel. Each key still counts as held only until it is up:
/// seen by the hook, missed by it but seen by Raw Input, or passed because the
/// keyboard is shared by then. When none of them saw it, the key's next press and
/// release end it. The run then ends and is settled over released inputs, since that release was never delivered.
#[test]
fn a_layer_key_held_at_a_recovery_ends_with_its_release() {
    const VOLUME_UP: Key = Key::new(0x3D, false);
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Release {
        Seen,
        Missed,
        Shared,
        Unseen,
    }
    let start = |release| match release {
        Release::Unseen => Duration::from_secs(30),
        _ => Duration::ZERO,
    };
    for release in [
        Release::Seen,
        Release::Missed,
        Release::Shared,
        Release::Unseen,
    ] {
        let slot = Box::leak(Box::new(AtomicBool::new(false)));
        let topology = Topology::exclusive();
        let (hook, control, actions, feed) = hook(&topology);
        let shared = Arc::clone(&control.0);
        let started = std::cell::Cell::new(None);
        let mut time = 10;
        let mut messages = Fake::new(|callback: &mut Callback, now| {
            let Some(at) = started.get() else {
                started.set(Some(now));
                hold_fn(&feed, true);
                for key in [VOLUME_DOWN, VOLUME_UP] {
                    edge(callback, key, false, 1, now);
                    assert!(edge(callback, key, true, 2, now));
                }
                shared.flag(Recovery::OutputUncertain);
                return Ok(true);
            };
            time += 1;
            // A repeat is no release, nor is one Raw Input cannot pair.
            if now - at == Duration::from_millis(50) {
                for key in [VOLUME_DOWN, VOLUME_UP] {
                    assert!(edge(callback, key, true, time, now));
                    if matches!(release, Release::Missed | Release::Shared) {
                        feed.key(key.scan_code, 0, time + 100, Some(modern()));
                    }
                }
            }
            // One key, then the other.
            let key = match (now - at).checked_sub(start(release)) {
                Some(after) if after == Duration::from_millis(100) => VOLUME_DOWN,
                Some(after) if after == Duration::from_millis(400) => VOLUME_UP,
                _ => return Ok(true),
            };
            match release {
                Release::Seen => assert!(edge(callback, key, false, time, now)),
                Release::Missed => feed.key(key.scan_code, 1, time, Some(modern())),
                Release::Shared => {
                    topology.exclusive.store(false, SeqCst);
                    assert!(!edge(callback, key, false, time, now));
                }
                Release::Unseen => {
                    assert!(edge(callback, key, true, time, now));
                    edge(callback, key, false, time, now);
                }
            }
            Ok(true)
        });
        publish(&control, messages.now, layer());
        assert_eq!(hook.run_with(ADMITTED, &mut messages, slot), Ok(()));
        let ran = messages.now - started.get().unwrap();
        let expected = start(release) + Duration::from_millis(400);
        assert!(
            ran >= expected && ran <= expected + Duration::from_millis(50),
            "{release:?}: {ran:?}"
        );
        drop(messages);
        drop(actions);
        assert!(!control.needs_recovery(Recovery::KeysHeld), "{release:?}");
        assert!(control.needs_recovery(Recovery::ReleaseLost));
        assert!(control.hook_released(), "{release:?}");
        assert!(!control.retired_cleanly());
        assert!(control.settle_released());
    }
}

/// A canceled press whose reset did reach the executor owes nothing when its
/// key ends: the run stays clean.
#[test]
fn a_released_key_whose_reset_was_delivered_loses_nothing() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let topology = Topology::exclusive();
    let (hook, control, actions, feed) = hook(&topology);
    let result = run(hook, &control, &SLOT, ADMITTED, |callback, now| {
        hold_fn(&feed, true);
        edge(callback, VOLUME_DOWN, false, 1, now);
        assert!(edge(callback, VOLUME_DOWN, true, 2, now));
        feed.packet_failed();
        callback.drain_layer(now);
        assert!(edge(callback, VOLUME_DOWN, false, 3, now));
    });
    assert_eq!(result, Ok(()));
    assert_eq!(delivered(actions).last(), Some(&Delivered::Reset));
    assert!(control.retired_cleanly());
}
