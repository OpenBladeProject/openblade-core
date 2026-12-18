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
            hold_fn(&feed, true);
            edge(callback, TOUCHPAD, false, 1, now);
            feed.key(0x14, 1, 1, Some(modern()));
            assert!(edge(callback, TOUCHPAD, true, 2, now));
        }
        // An F-row release of the laptop keyboard the hook never saw.
        feed.key(0x3C, 1, pumps + 2, Some(modern()));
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
    let (hook, control, _actions) = FunctionRowHook::with_capacity(4096);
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
                        let bit = key.action().map_or(0, |action| 1 << action.index());
                        let (down, was_down, held, admitted) = (flag(3), flag(4), flag(5), flag(6));
                        if was_down {
                            callback.layer.released &= !bit;
                        } else {
                            callback.layer.released |= bit;
                        }
                        callback.hook.shared.layer.function_held.store(held, SeqCst);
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
                            held,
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
