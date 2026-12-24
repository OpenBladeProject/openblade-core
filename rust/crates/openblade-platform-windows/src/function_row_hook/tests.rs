use super::*;
use openblade_domain::function_row::{Action, Actions, PrimaryMode};

const ADMITTED: StartupAdmission = StartupAdmission {
    requested_backend: Some(Backend::WindowsHook),
    local_session_confirmed: true,
    startup_recovery_clear: true,
    driver_can_transfer: true,
    previous_windows_hook_retired: true,
};

const ACTIVE: Observation = Observation {
    exact_device: Some(Device::Rz09_0581),
    selected_backend: Some(Backend::WindowsHook),
    status: Status::FirmwareDriverMode { active: true },
    fn_pressed: Some(false),
    primary_mode: Some(PrimaryMode::MultimediaKeys),
    lifecycle: Lifecycle::Active,
    performable: Actions::ALL,
};

/// More pumps than any scripted run needs: a run that never retires fails its
/// test here instead of looping while the call log grows.
const PUMP_LIMIT: usize = 10_000;

struct Fake<F> {
    now: Instant,
    on_pump: F,
    calls: Vec<&'static str>,
    install_error: Option<u32>,
    uninstall_error: Option<u32>,
    /// The result of each replacement in turn; `Ok` once they run out.
    replace_results: Vec<Result<(), HookError>>,
    handle: u32,
    waits: Vec<Option<Duration>>,
    /// The message clock, which a test may move from its pump.
    tick: Arc<AtomicU32>,
}

impl<F> Fake<F> {
    fn new(on_pump: F) -> Self {
        Self {
            now: Instant::now(),
            on_pump,
            calls: Vec::new(),
            install_error: None,
            uninstall_error: None,
            replace_results: Vec::new(),
            handle: 42,
            waits: Vec::new(),
            tick: Arc::default(),
        }
    }
}

impl<F: FnMut(&mut Callback, Instant) -> Result<bool, u32>> Messages for Fake<F> {
    type Handle = u32;

    fn now(&self) -> Instant {
        self.now
    }

    fn message_time(&self) -> u32 {
        self.tick.load(SeqCst)
    }

    fn install(&mut self, shared: &Arc<Shared>) -> Result<u32, HookError> {
        assert!(!shared.installed.load(SeqCst));
        self.calls.push("install");
        self.install_error
            .map_or(Ok(42), |code| Err(HookError::Install(code)))
    }

    fn pump(&mut self, callback: &mut Callback, wait: Option<Duration>) -> Result<bool, u32> {
        assert!(
            self.waits.len() < PUMP_LIMIT,
            "the run never retired after {PUMP_LIMIT} pumps"
        );
        self.calls.push("pump");
        self.waits.push(wait);
        self.now += Duration::from_millis(50);
        (self.on_pump)(callback, self.now)
    }

    fn uninstall(&mut self, handle: u32, shared: &Shared) -> Result<(), u32> {
        assert!(!shared.installed.load(SeqCst), "no longer reported");
        self.calls.push("uninstall");
        assert_eq!(handle, self.handle);
        self.uninstall_error.map_or(Ok(()), Err)
    }

    fn replace(&mut self, handle: &mut u32, _: &Arc<Shared>) -> Result<(), HookError> {
        self.calls.push("replace");
        assert_eq!(*handle, self.handle);
        let result = if self.replace_results.is_empty() {
            Ok(())
        } else {
            self.replace_results.remove(0)
        };
        if !matches!(result, Err(HookError::Replace(_))) {
            self.handle += 1;
            *handle = self.handle;
        }
        result
    }
}

fn no_pump(_: &mut Callback, _: Instant) -> Result<bool, u32> {
    panic!("unexpected pump");
}

fn key(scan_code: u16, down: bool) -> Stroke {
    Stroke { scan_code, down }
}

fn expect_actions(mut actions: HookActions, expected: &[(Action, Phase)]) {
    let mut received = Vec::new();
    while actions.dispatch_next(|event| {
        received.push((event.action, event.phase));
        Ok(())
    }) {}
    assert_eq!(received, expected);
}

#[test]
fn startup_refuses_unproved_ownership_non_windows_stale_and_cancelled() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    for admission in [
        StartupAdmission {
            requested_backend: Some(Backend::RazerDriver),
            ..ADMITTED
        },
        StartupAdmission {
            local_session_confirmed: false,
            ..ADMITTED
        },
        StartupAdmission {
            startup_recovery_clear: false,
            ..ADMITTED
        },
        StartupAdmission {
            driver_can_transfer: false,
            ..ADMITTED
        },
        StartupAdmission {
            previous_windows_hook_retired: false,
            ..ADMITTED
        },
    ] {
        let (hook, control, _actions) = FunctionRowHook::new();
        let mut messages = Fake::new(no_pump);
        control.publish(ACTIVE, messages.now + Duration::from_secs(1));
        assert_eq!(
            hook.run_with(admission, &mut messages, &SLOT),
            Err(HookError::StartupRefused)
        );
        assert!(messages.calls.is_empty());
        assert!(control.retired_cleanly());
    }

    let mut messages = Fake::new(no_pump);
    let (hook, control, _actions) = FunctionRowHook::new();
    control.publish(ACTIVE, messages.now);
    assert_eq!(
        hook.run_with(ADMITTED, &mut messages, &SLOT),
        Err(HookError::StartupRefused)
    );

    let (hook, control, _actions) = FunctionRowHook::new();
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    control.stop();
    assert_eq!(
        hook.run_with(ADMITTED, &mut messages, &SLOT),
        Err(HookError::Cancelled)
    );

    let (hook, control, actions) = FunctionRowHook::new();
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    drop(actions);
    assert_eq!(
        hook.run_with(ADMITTED, &mut messages, &SLOT),
        Err(HookError::Cancelled)
    );
    assert!(messages.calls.is_empty());
    assert!(!SLOT.load(SeqCst));
}

#[test]
fn a_held_key_keeps_pairing_when_admission_expires_and_on_stop() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, actions) = FunctionRowHook::new();
    let mut step = 0;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        step += 1;
        match step {
            1 => assert!(callback.route(key(0x3c, true), false, now)),
            2 => {
                assert!(callback.route(key(0x3c, true), true, now));
                // Fresh F3 fails open after expiry, including after readmission.
                assert!(!callback.route(key(0x3d, true), false, now));
                control.publish(ACTIVE, now + Duration::from_secs(1));
                assert!(!callback.route(key(0x3d, true), true, now));
                assert!(!callback.route(key(0x3d, false), false, now));
                control.stop();
            }
            3 => {
                assert!(callback.route(key(0x3c, true), true, now));
                assert!(!callback.route(key(0x44, true), false, now));
                assert!(!callback.route(key(0x44, false), false, now));
                assert!(callback.route(key(0x3c, false), false, now));
            }
            _ => panic!("did not retire after release"),
        }
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_millis(75));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    assert_eq!(
        messages.calls,
        ["install", "pump", "pump", "pump", "uninstall"]
    );
    assert!(!control.retired_cleanly());
    assert!(SLOT.load(SeqCst));

    let (second, control2, _actions) = FunctionRowHook::new();
    control2.publish(ACTIVE, messages.now + Duration::from_secs(1));
    let mut other = Fake::new(no_pump);
    assert_eq!(
        second.run_with(ADMITTED, &mut other, &SLOT),
        Err(HookError::AlreadyOwned)
    );
    assert!(control2.retired_cleanly());
    assert!(SLOT.load(SeqCst));
    expect_actions(
        actions,
        &[
            (Action::VolumeDown, Phase::Down),
            (Action::VolumeDown, Phase::Repeat),
            (Action::VolumeDown, Phase::Up),
        ],
    );
    assert!(control.retired_cleanly());
    assert!(!SLOT.load(SeqCst));
}

#[test]
fn a_held_key_never_overflows_the_queue_while_its_action_runs() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, mut actions) = FunctionRowHook::new();
    let mut ran = Vec::new();
    let mut pumps = 0;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        pumps += 1;
        if pumps == 1 {
            assert!(callback.route(key(0x3c, true), false, now));
            // Typematic repeats while the press runs coalesce into it.
            assert!(actions.dispatch_next(|event| {
                ran.push((event.action, event.phase));
                for _ in 0..4 * ACTION_CAPACITY {
                    assert!(callback.route(key(0x3c, true), true, now));
                }
                Ok(())
            }));
            // Once it has run, the next repeat queues again.
            assert!(callback.route(key(0x3c, true), true, now));
            assert!(callback.route(key(0x3c, false), false, now));
            control.stop();
        }
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    drop(messages);
    assert_eq!(ran, [(Action::VolumeDown, Phase::Down)]);
    expect_actions(
        actions,
        &[
            (Action::VolumeDown, Phase::Repeat),
            (Action::VolumeDown, Phase::Up),
        ],
    );
    assert!(!control.needs_recovery(Recovery::DeliveryLost));
    assert!(control.retired_cleanly());
}

#[test]
fn repeats_behind_another_slow_action_leave_room_for_presses_and_releases() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, mut actions) = FunctionRowHook::new();
    let mut ran = Vec::new();
    let mut pumps = 0;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        pumps += 1;
        if pumps == 1 {
            // A slow action (a Service request) runs while another key is
            // held: its repeats leave a slot for every row and layer key's release, and
            // the rest are dropped without a loss.
            assert!(callback.route(key(0x44, true), false, now));
            assert!(actions.dispatch_next(|event| {
                ran.push((event.action, event.phase));
                assert!(callback.route(key(0x3c, true), false, now));
                for _ in 0..4 * ACTION_CAPACITY {
                    assert!(callback.route(key(0x3c, true), true, now));
                }
                assert!(callback.route(key(0x3c, false), false, now));
                Ok(())
            }));
            assert!(callback.route(key(0x44, false), false, now));
            control.stop();
        }
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    drop(messages);
    assert_eq!(ran, [(Action::KeyboardBrightnessDown, Phase::Down)]);
    // The running delivery and the press take two of the slots repeats may use.
    let mut expected = vec![(Action::VolumeDown, Phase::Down)];
    expected.extend([(Action::VolumeDown, Phase::Repeat); ACTION_CAPACITY - RELEASE_RESERVE - 2]);
    expected.extend([
        (Action::VolumeDown, Phase::Up),
        (Action::KeyboardBrightnessDown, Phase::Up),
    ]);
    expect_actions(actions, &expected);
    assert!(!control.needs_recovery(Recovery::DeliveryLost));
    assert!(!control.needs_recovery(Recovery::ReleaseLost));
    assert!(control.retired_cleanly());
}

#[test]
fn a_swallowed_press_s_repeats_stay_latched_until_its_release() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, actions) = FunctionRowHook::new();
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        assert!(!callback.route(key(0x3c, true), true, now)); // Started mid-press.
        assert!(callback.route(key(0x3c, true), false, now));
        // Windows never marks a swallowed key down, so its repeat looks fresh.
        assert!(callback.route(key(0x3c, true), false, now));
        assert!(callback.route(key(0x3c, false), false, now));
        control.stop();
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    expect_actions(
        actions,
        &[
            (Action::VolumeDown, Phase::Down),
            (Action::VolumeDown, Phase::Repeat),
            (Action::VolumeDown, Phase::Up),
        ],
    );
    assert!(control.retired_cleanly());
}

#[test]
fn a_press_without_room_for_its_release_passes_and_nothing_is_lost() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, actions) = FunctionRowHook::with_capacity(2);
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        assert!(callback.route(key(0x3c, true), false, now));
        // One slot is left and the held key's release is owed it.
        assert!(!callback.route(key(0x3d, true), false, now));
        assert!(!callback.route(key(0x3d, false), false, now));
        assert!(callback.route(key(0x3c, false), false, now));
        control.stop();
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    expect_actions(
        actions,
        &[
            (Action::VolumeDown, Phase::Down),
            (Action::VolumeDown, Phase::Up),
        ],
    );
    assert!(!control.needs_recovery(Recovery::DeliveryLost));
    assert!(!control.needs_recovery(Recovery::ReleaseLost));
    assert!(control.retired_cleanly());
}

#[test]
fn taps_of_other_keys_behind_a_slow_action_never_take_a_held_keys_release() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, mut actions) = FunctionRowHook::new();
    let mut ran = Vec::new();
    let mut refused = false;
    let mut pumps = 0;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        pumps += 1;
        if pumps == 1 {
            assert!(callback.route(key(0x44, true), false, now));
            assert!(actions.dispatch_next(|event| {
                ran.push((event.action, event.phase));
                // The held key's action is slow: tap other keys until a press
                // is refused. Repeats of the held key coalesce into its action.
                for _ in 0..4 * ACTION_CAPACITY {
                    assert!(callback.route(key(0x44, true), true, now));
                    let suppressed = callback.route(key(0x3c, true), false, now);
                    callback.route(key(0x3c, false), false, now);
                    if !suppressed {
                        refused = true;
                        break;
                    }
                }
                assert!(callback.route(key(0x44, false), false, now));
                Ok(())
            }));
            control.stop();
        }
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    drop(messages);
    assert!(refused, "the queue never ran out of room");
    assert_eq!(ran, [(Action::KeyboardBrightnessDown, Phase::Down)]);
    assert!(!control.needs_recovery(Recovery::DeliveryLost));
    assert!(!control.needs_recovery(Recovery::ReleaseLost));
    let mut released = false;
    while actions.dispatch_next(|event| {
        released |= (event.action, event.phase) == (Action::KeyboardBrightnessDown, Phase::Up);
        Ok(())
    }) {}
    assert!(released, "the held key's release was not delivered");
    assert!(control.retired_cleanly());
}

#[test]
fn ambiguous_action_is_never_replayed_and_queued_release_is_lost() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, mut actions) = FunctionRowHook::new();
    let mut calls = 0;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        assert!(callback.route(key(0x3c, true), false, now));
        assert!(callback.route(key(0x3c, false), false, now));
        assert!(actions.dispatch_next(|event| {
            calls += 1;
            assert_eq!(event.phase, Phase::Down);
            Err(ActionFailure::PossiblySubmitted)
        }));
        assert!(!callback.route(key(0x3d, true), false, now));
        assert!(!callback.route(key(0x3d, false), false, now));
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    assert_eq!(calls, 1);
    expect_actions(actions, &[]);
    assert!(control.needs_recovery(Recovery::OutputUncertain));
    assert!(control.needs_recovery(Recovery::ReleaseLost));
    assert!(!control.retired_cleanly());
}

#[test]
fn drain_deadline_and_failed_unhook_prevent_handoff() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, actions) = FunctionRowHook::new();
    let mut first = true;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        if std::mem::take(&mut first) {
            assert!(callback.route(key(0x3c, true), false, now));
            control.stop();
        }
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    messages.uninstall_error = Some(5);
    assert_eq!(
        hook.run_with(ADMITTED, &mut messages, &SLOT),
        Err(HookError::Unhook {
            code: 5,
            message_loop: None
        })
    );
    assert_eq!(
        messages
            .calls
            .iter()
            .filter(|&&call| call == "pump")
            .count(),
        6
    );
    assert_eq!(messages.calls.last(), Some(&"uninstall"));
    expect_actions(actions, &[]);
    assert!(control.needs_recovery(Recovery::KeysHeld));
    assert!(control.needs_recovery(Recovery::ReleaseLost));
    assert!(control.needs_recovery(Recovery::UnhookUnconfirmed));
    assert!(!control.retired_cleanly());
    assert!(SLOT.load(SeqCst));
}

#[test]
fn install_failure_retires_without_unhook_and_pump_failure_still_unhooks() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, _actions) = FunctionRowHook::new();
    let mut messages = Fake::new(no_pump);
    messages.install_error = Some(7);
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(
        hook.run_with(ADMITTED, &mut messages, &SLOT),
        Err(HookError::Install(7))
    );
    assert_eq!(messages.calls, ["install"]);
    assert!(control.retired_cleanly());
    assert!(!SLOT.load(SeqCst));

    let (hook, control, _actions) = FunctionRowHook::new();
    let mut messages = Fake::new(|_: &mut Callback, _| Err(8));
    messages.uninstall_error = Some(9);
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(
        hook.run_with(ADMITTED, &mut messages, &SLOT),
        Err(HookError::Unhook {
            code: 9,
            message_loop: Some(MessageLoopError::Native(8))
        })
    );
    assert_eq!(messages.calls, ["install", "pump", "uninstall"]);
    assert!(control.needs_recovery(Recovery::MessageLoopFailed));
    assert!(!control.retired_cleanly());
}

/// A run serves only while its hook is in place and takes new presses, never
/// from a start that failed to install it or while it retires.
#[test]
fn a_run_serves_only_while_its_hook_takes_presses() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    for install_error in [Some(7), None] {
        let (hook, control, _actions) = FunctionRowHook::new();
        let mut pumped = 0;
        let mut messages = Fake::new(|_: &mut Callback, _| {
            assert!(control.serving());
            pumped += 1;
            control.stop();
            assert!(!control.serving());
            Ok(true)
        });
        messages.install_error = install_error;
        control.publish(ACTIVE, messages.now + Duration::from_secs(1));
        assert!(!control.serving());
        let result = hook.run_with(ADMITTED, &mut messages, &SLOT);
        assert_eq!(result.is_err(), install_error.is_some());
        drop(messages);
        assert_eq!(pumped, usize::from(install_error.is_none()));
        assert!(!control.serving());
        assert!(control.retired_cleanly());
    }
}

#[test]
fn stopping_snapshot_retires_without_another_edge_or_waiting_for_passed_keys() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, actions) = FunctionRowHook::new();
    let mut once = true;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        assert!(std::mem::take(&mut once), "unexpected second pump");
        assert!(!callback.route(key(0x3e, true), true, now));
        control.publish(
            Observation {
                lifecycle: Lifecycle::Stopping,
                ..ACTIVE
            },
            now,
        );
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    assert_eq!(messages.calls, ["install", "pump", "uninstall"]);
    expect_actions(actions, &[]);
    assert!(control.retired_cleanly());
    assert!(!control.needs_recovery(Recovery::KeysHeld));
    assert!(!SLOT.load(SeqCst));
}

#[test]
fn definite_delivery_loss_can_retire_when_no_release_or_output_is_uncertain() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, actions) = FunctionRowHook::new();
    let mut messages = Fake::new(|callback: &mut Callback, _| {
        callback.hook.shared.flag(Recovery::DeliveryLost);
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    expect_actions(actions, &[]);
    assert!(control.needs_recovery(Recovery::DeliveryLost));
    assert!(control.retired_cleanly());
    assert!(!SLOT.load(SeqCst));
}

#[test]
fn atomic_admission_retains_exact_layer_and_expiry_together() {
    let snapshot = AdmissionSnapshot::default();
    let before = snapshot.origin + Duration::from_micros(1);
    let expiry = before + Duration::from_micros(1);
    for exact_device in [Some(Device::Rz09_0581), Some(Device::Rz09_0528)] {
        for fn_pressed in [None, Some(false), Some(true)] {
            for primary_mode in [
                None,
                Some(PrimaryMode::FunctionKeys),
                Some(PrimaryMode::MultimediaKeys),
            ] {
                for performable in [
                    Actions::NONE,
                    Actions::ALL,
                    Actions::NONE.with(Action::DisplayBrightnessDown),
                    Actions::NONE.with(Action::PrintScreen),
                ] {
                    let observation = Observation {
                        exact_device,
                        fn_pressed,
                        primary_mode,
                        performable,
                        ..ACTIVE
                    };
                    snapshot.publish(observation, expiry);
                    assert_eq!(snapshot.read(before), observation);
                    assert_eq!(snapshot.read(expiry), UNKNOWN);
                }
            }
        }
    }
    snapshot.publish(
        Observation {
            exact_device: Some(Device::Rz09_0484),
            selected_backend: Some(Backend::RazerDriver),
            status: Status::HostManagedFn {
                stroke_admitted: true,
            },
            ..ACTIVE
        },
        expiry,
    );
    let observation = snapshot.read(before);
    assert_eq!(observation.exact_device, None);
    assert_eq!(observation.selected_backend, None);
    assert_eq!(observation.status, Status::Unknown);
}

#[path = "executor_tests.rs"]
mod executor_tests;

/// Counts heap operations on threads that opt in, so a callback can be shown
/// to run without the allocator, whose lock could exceed the hook timeout.
#[allow(unsafe_code)]
mod allocations {
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        cell::Cell,
    };

    struct Counting;

    thread_local! {
        static COUNTING: Cell<bool> = const { Cell::new(false) };
        static COUNT: Cell<usize> = const { Cell::new(0) };
    }

    fn note() {
        if COUNTING.with(Cell::get) {
            COUNT.with(|count| count.set(count.get() + 1));
        }
    }

    // SAFETY: every operation forwards to System unchanged.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            note();
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
            note();
            unsafe { System.dealloc(pointer, layout) }
        }

        unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            note();
            unsafe { System.realloc(pointer, layout, size) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    /// The heap operations `body` performs on this thread.
    pub(super) fn during<T>(body: impl FnOnce() -> T) -> (T, usize) {
        COUNT.with(|count| count.set(0));
        COUNTING.with(|counting| counting.set(true));
        let result = body();
        COUNTING.with(|counting| counting.set(false));
        (result, COUNT.with(Cell::get))
    }
}

#[test]
fn the_callback_neither_allocates_nor_blocks_when_a_delivery_is_lost() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, actions) = FunctionRowHook::with_capacity(2);
    let shared = Arc::clone(&control.0);
    let mut actions = Some(actions);
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        // A held wake lock must not stall the flag that a loss raises: a
        // callback that waited for it would never return.
        let _wake = shared.wake.lock().unwrap();
        let (down, heap) = allocations::during(|| callback.route(key(0x3c, true), false, now));
        assert!(down);
        assert_eq!(heap, 0, "the hook callback allocated");
        // The consumer ends before the release: its send fails, the loss is
        // flagged, and every later key passes.
        let mut consumer = actions.take().unwrap();
        assert!(consumer.dispatch_next(|_| Ok(())));
        drop(consumer);
        let (routed, heap) = allocations::during(|| {
            [
                callback.route(key(0x3c, false), false, now),
                callback.route(key(0x3d, true), false, now),
                callback.route(key(0x3d, false), false, now),
                callback.route(key(0x01, true), false, now),
            ]
        });
        assert_eq!(routed, [true, false, false, false]);
        assert_eq!(heap, 0, "the hook callback allocated");
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    assert!(control.needs_recovery(Recovery::DeliveryLost));
    assert!(control.needs_recovery(Recovery::ReleaseLost));
    assert!(!control.retired_cleanly());
}

#[test]
fn routing_to_a_parked_worker_does_not_allocate() {
    // Production's worker waits in `recv`, so every send wakes it.
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, mut actions) = FunctionRowHook::new();
    // How often the worker has entered `recv`: once before the first
    // delivery and once after each one.
    let entered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let consumer = std::thread::spawn({
        let entered = Arc::clone(&entered);
        move || {
            let mut delivered = 0;
            loop {
                entered.fetch_add(1, SeqCst);
                if !actions.dispatch_next(|_| Ok(())) {
                    return delivered;
                }
                delivered += 1;
            }
        }
    });
    let parked = |deliveries: usize| {
        // Until the worker has taken every delivery so far and come back to
        // `recv`. Parking only strengthens the test; a worker still on its way
        // into `recv` cannot make it fail.
        let deadline = Instant::now() + Duration::from_secs(10);
        while entered.load(SeqCst) != deliveries + 1 {
            assert!(
                Instant::now() < deadline,
                "the worker did not return to recv"
            );
            std::thread::yield_now();
        }
    };
    let mut pumps = 0;
    let mut heap = Vec::new();
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        pumps += 1;
        if pumps == 1 {
            for (index, (stroke, was_down)) in [
                (key(0x3c, true), false),
                (key(0x3c, true), true),
                (key(0x3c, false), false),
                (key(0x3d, true), false),
                (key(0x3d, false), false),
            ]
            .into_iter()
            .enumerate()
            {
                // Each route, the repeat included, queues one delivery.
                parked(index);
                let (suppressed, operations) =
                    allocations::during(|| callback.route(stroke, was_down, now));
                assert!(suppressed, "{stroke:?}");
                heap.push(operations);
            }
            parked(5);
            control.cancel();
        }
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(60));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    assert_eq!(consumer.join().unwrap(), 5);
    assert_eq!(heap, [0; 5], "the hook callback allocated");
}

#[test]
fn a_stopping_hook_waits_no_longer_than_the_drain_limit() {
    // Windows removes a low-level hook whose callback exceeds
    // LowLevelHooksTimeout (300 ms by default); the drain stays below it.
    const LOW_LEVEL_HOOKS_TIMEOUT: Duration = Duration::from_millis(300);
    const { assert!(DRAIN_LIMIT.as_millis() < LOW_LEVEL_HOOKS_TIMEOUT.as_millis()) };
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, _actions) = FunctionRowHook::new();
    let stopped_at = std::cell::Cell::new(None);
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        if stopped_at.get().is_none() {
            // Held, and its release never arrives.
            assert!(callback.route(key(0x3c, true), false, now));
            control.cancel();
            stopped_at.set(Some(now));
        }
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    let stopped_at = stopped_at.get().unwrap();
    // The fake clock advances 50 ms per pump; the drain ends at its deadline.
    assert!(messages.now - stopped_at <= DRAIN_LIMIT);
    assert_eq!(messages.waits[0], None);
    assert!(
        messages.waits[1..]
            .iter()
            .all(|wait| wait.is_some_and(|wait| wait <= DRAIN_LIMIT))
    );
    assert_eq!(messages.calls.last(), Some(&"uninstall"));
    assert!(control.needs_recovery(Recovery::KeysHeld));
    assert!(SLOT.load(SeqCst));
}

#[test]
fn a_press_is_admitted_only_if_its_own_slot_leaves_every_release_a_slot() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    // Capacity 3: with A held, B's delivery would leave two slots for two
    // owed releases only if the press itself were not counted.
    let (hook, control, actions) = FunctionRowHook::with_capacity(3);
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        assert!(callback.route(key(0x3c, true), false, now));
        assert!(!callback.route(key(0x3d, true), false, now));
        assert!(callback.route(key(0x3c, false), false, now));
        assert!(!callback.route(key(0x3d, false), false, now));
        control.stop();
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    expect_actions(
        actions,
        &[
            (Action::VolumeDown, Phase::Down),
            (Action::VolumeDown, Phase::Up),
        ],
    );
    assert!(!control.needs_recovery(Recovery::ReleaseLost));
    assert!(control.retired_cleanly());
}

#[test]
fn a_release_arriving_after_a_delivery_loss_is_flagged_lost() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, actions) = FunctionRowHook::new();
    let shared = Arc::clone(&control.0);
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        assert!(callback.route(key(0x3c, true), false, now));
        // A loss with no release in it: the queue is closed to every event.
        shared.flag(Recovery::DeliveryLost);
        assert!(!control.needs_recovery(Recovery::ReleaseLost));
        // The suppressed key's release is swallowed but cannot be queued.
        assert!(callback.route(key(0x3c, false), false, now));
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    drop(actions);
    assert!(control.needs_recovery(Recovery::ReleaseLost));
    assert!(!control.retired_cleanly());
}

#[path = "layer_tests.rs"]
mod layer_tests;

/// Managed reinstalls without a bound. Here a burst is bounded per window, so
/// a hook Windows keeps removing cannot spin the run, while missed edges
/// spread over time never run out of reinstalls.
#[test]
fn reinstalls_are_bounded_per_window_not_per_run() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let mut reinstalls = Reinstalls::default();
    for second in 0..3 {
        assert!(reinstalls.take(at(second)));
    }
    assert!(!reinstalls.take(at(9)));
    assert!(reinstalls.take(start + REINSTALL_WINDOW));
    assert!(!reinstalls.take(start + REINSTALL_WINDOW));
    let mut reinstalls = Reinstalls::default();
    for minute in 0..100 {
        assert!(reinstalls.take(at(4 * minute)), "{minute}");
    }
}

/// A scheduled reinstall waits for room in the same window: a burst of
/// retries spreads to three per window, and spaced retries keep their time.
#[test]
fn scheduled_reinstalls_wait_for_room_in_the_window() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let mut reinstalls = Reinstalls::default();
    let scheduled: Vec<_> = (0..7)
        .map(|second| reinstalls.schedule(at(second)))
        .collect();
    assert_eq!(
        scheduled,
        [at(0), at(1), at(2), at(10), at(11), at(12), at(20)]
    );
    // A scheduled reinstall spends the window that `take` reads.
    assert!(!reinstalls.take(at(20)));
    assert!(reinstalls.take(at(21)));
    let mut reinstalls = Reinstalls::default();
    for minute in 0..100 {
        assert_eq!(reinstalls.schedule(at(4 * minute)), at(4 * minute));
    }
}

/// The function row's handoff to the Razer driver frees the row on a clean
/// retirement and assumes no key is still held, so every recovery that may
/// leave a key held or its output uncertain keeps the run from retiring
/// cleanly.
#[test]
fn a_recovery_that_may_leave_a_key_held_blocks_a_clean_retirement() {
    let clean = Shared::default();
    clean.finish();
    assert!(clean.handoff_ready.load(SeqCst));
    for reason in [
        Recovery::KeysHeld,
        Recovery::ReleaseLost,
        Recovery::OutputUncertain,
        Recovery::UnhookUnconfirmed,
    ] {
        let shared = Shared::default();
        shared.flag(reason);
        shared.finish();
        assert!(!shared.handoff_ready.load(SeqCst), "{reason:?}");
    }
}

/// A run that needs recovery while nothing asked it to stop keeps its hook for
/// the key the user still holds, so that key does not count as left held
/// (managed's hook runs on). A release the hook never saw, as on the secure
/// desktop, leaves the key latched until its next press and release. A stop
/// meanwhile ends the wait as any stop does. The consumer ends at once, so what
/// it still holds down is released without waiting for the key.
#[test]
fn a_recovery_waits_for_a_held_key_until_its_release_or_a_stop() {
    const UNSEEN: Duration = Duration::from_secs(30);
    #[derive(Clone, Copy, Debug)]
    enum Then {
        Released,
        Stopped,
        /// Only the key's next press and release are seen.
        Unseen,
    }
    for then in [Then::Released, Then::Stopped, Then::Unseen] {
        let slot = Box::leak(Box::new(AtomicBool::new(false)));
        let (hook, control, actions) = FunctionRowHook::new();
        let shared = Arc::clone(&control.0);
        let started = std::cell::Cell::new(None);
        let mut messages = Fake::new(|callback: &mut Callback, now| {
            let Some(at) = started.get() else {
                started.set(Some(now));
                assert!(callback.route(key(0x3c, true), false, now));
                assert!(control.serving());
                shared.flag(Recovery::OutputUncertain);
                assert!(!control.serving());
                return Ok(true);
            };
            // Well past the limit of a stop.
            if now - at == Duration::from_secs(1) {
                while let Ok(delivery) = actions.0.try_recv() {
                    drop(delivery);
                }
                assert!(matches!(
                    actions.0.try_recv(),
                    Err(std::sync::mpsc::TryRecvError::Disconnected)
                ));
                // The consumer ends by itself then, which is no reason to stop.
                shared.consumer_ready.store(false, SeqCst);
                match then {
                    Then::Released => assert!(callback.route(key(0x3c, false), false, now)),
                    Then::Stopped => control.stop(),
                    Then::Unseen => {}
                }
            }
            if now - at == UNSEEN {
                assert!(callback.route(key(0x3c, true), false, now));
                assert!(callback.route(key(0x3c, false), false, now));
            }
            // Another key passes meanwhile.
            assert!(!callback.route(key(0x3d, true), false, now));
            assert!(!callback.route(key(0x3d, false), false, now));
            Ok(true)
        });
        control.publish(ACTIVE, messages.now + Duration::from_secs(60));
        assert_eq!(hook.run_with(ADMITTED, &mut messages, slot), Ok(()));
        let ran = messages.now - started.get().unwrap();
        let expected = match then {
            Then::Released => Duration::from_secs(1),
            Then::Stopped => Duration::from_secs(1) + DRAIN_LIMIT,
            Then::Unseen => UNSEEN,
        };
        assert!(
            ran >= expected && ran <= expected + Duration::from_millis(50),
            "{then:?}: {ran:?}"
        );
        drop(actions);
        let released = !matches!(then, Then::Stopped);
        assert_eq!(control.needs_recovery(Recovery::KeysHeld), !released);
        assert_eq!(control.hook_released(), released, "{then:?}");
    }
}

/// A hook that is gone sees no release, so its run does not wait for one.
#[test]
fn a_lost_hook_waits_no_longer_than_a_stop() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, _actions) = FunctionRowHook::new();
    let mut lost_at = None;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        if lost_at.is_none() {
            lost_at = Some(now);
            assert!(callback.route(key(0x3c, true), false, now));
            callback.layer.reinstall = true;
        }
        Ok(true)
    });
    messages.replace_results = vec![Err(HookError::Replace(5))];
    control.publish(ACTIVE, messages.now + Duration::from_secs(60));
    assert_eq!(
        hook.run_with(ADMITTED, &mut messages, &SLOT),
        Err(HookError::Replace(5))
    );
    let ended = messages.now;
    drop(messages);
    assert!(ended - lost_at.unwrap() <= DRAIN_LIMIT);
    assert!(control.needs_recovery(Recovery::KeysHeld));
}

/// A run whose consumer is gone can deliver nothing, so it waits for a held key
/// no longer than a stop does.
#[test]
fn a_lost_consumer_waits_no_longer_than_a_stop() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    let (hook, control, actions) = FunctionRowHook::new();
    let mut actions = Some(actions);
    let mut lost_at = None;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        if let Some(actions) = actions.take() {
            lost_at = Some(now);
            assert!(callback.route(key(0x3c, true), false, now));
            drop(actions);
        }
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(60));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    let ended = messages.now;
    drop(messages);
    assert!(ended - lost_at.unwrap() <= DRAIN_LIMIT + Duration::from_millis(50));
    assert!(control.needs_recovery(Recovery::KeysHeld));
}

/// Only uncertain output can be settled, and only once the hook thread, the
/// queue and the worker ended. A hook that may still be installed, or that
/// ended with a suppressed key held, stays owned, as managed's tracker keeps
/// it. The settlement frees the in-process slot for the next run.
#[test]
fn only_a_run_that_left_nothing_but_output_settles() {
    let run = |reasons: &[Recovery]| {
        let slot: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(true)));
        let shared = Arc::new(Shared::default());
        let _ = shared.slot.set(slot);
        shared.owns_slot.store(true, SeqCst);
        for reason in reasons {
            shared.flag(*reason);
        }
        (HookControl(shared), slot)
    };
    for reason in [Recovery::ReleaseLost, Recovery::OutputUncertain] {
        let (control, slot) = run(&[reason]);
        // The hook thread, then a delivery, then the worker are still there.
        assert!(!control.hook_released() && !control.settle_released());
        control.0.pending.store(1, SeqCst);
        control.0.finish();
        assert!(!control.hook_released() && !control.settle_released());
        control.0.pending.store(0, SeqCst);
        control.0.worker_pending.store(true, SeqCst);
        assert!(!control.hook_released() && !control.settle_released());
        control.0.worker_pending.store(false, SeqCst);
        assert!(control.hook_released(), "{reason:?}");
        assert!(!control.retired_cleanly() && slot.load(SeqCst));
        assert!(control.settle_released());
        assert!(control.retired_cleanly() && !slot.load(SeqCst));
        // A later run may hold the slot by now: settling again frees nothing.
        slot.store(true, SeqCst);
        assert!(control.settle_released() && slot.load(SeqCst));
    }
    for reason in [Recovery::KeysHeld, Recovery::UnhookUnconfirmed] {
        let (control, slot) = run(&[Recovery::OutputUncertain, reason]);
        control.0.finish();
        assert!(!control.hook_released(), "{reason:?}");
        assert!(!control.settle_released());
        assert!(slot.load(SeqCst));
    }
    // A clean run has nothing to settle.
    let (control, _) = run(&[]);
    control.0.finish();
    assert!(control.retired_cleanly() && control.settle_released());
}
