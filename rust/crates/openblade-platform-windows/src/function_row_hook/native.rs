//! Win32 hook ABI, thread-local callback lease and message pump.
#![allow(unsafe_code)]

use std::{
    cell::Cell,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    sync::{Arc, PoisonError},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_HOOK_HANDLE, GetLastError, LPARAM, LRESULT, WAIT_FAILED, WPARAM},
    System::{
        LibraryLoader::{
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            GetModuleHandleExW,
        },
        SystemInformation::GetTickCount,
        Threading::{CreateEventW, SetEvent},
    },
    UI::{
        Input::KeyboardAndMouse::VK_F1,
        WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
            LLKHF_INJECTED, LLKHF_LOWER_IL_INJECTED, MSG, MWMO_INPUTAVAILABLE,
            MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, SetWindowsHookExW,
            TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT,
            WM_SYSKEYDOWN, WM_SYSKEYUP,
        },
    },
};

use super::{Callback, HookError, Instant, Key, Messages, Shared, Stroke};

const ROW_SCANS: [u32; 12] = [
    0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58,
];

fn edge(message: WPARAM) -> Option<bool> {
    match u32::try_from(message).ok()? {
        WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
        WM_KEYUP | WM_SYSKEYUP => Some(false),
        _ => None,
    }
}

struct RowStroke {
    bit: u16,
    stroke: Stroke,
}

/// One physical edge: the layer sees every key, the row only its own.
pub(super) struct Edge {
    key: Key,
    virtual_key: u32,
    scan_code: u32,
    down: bool,
    time: u32,
    row: Option<RowStroke>,
}

impl Edge {
    /// Record the edge for the hook-health check, then the layer first and
    /// the row with what the layer passes, as managed's one hook does.
    pub(super) fn dispatch(self, callback: &mut Callback, now: Instant) -> bool {
        callback
            .layer
            .health
            .record(self.scan_code, self.down, self.time);
        if callback.route_layer(self.key, self.virtual_key, self.down, now) {
            return true;
        }
        self.row.is_some_and(|row| row.dispatch(callback, now))
    }
}

impl RowStroke {
    fn dispatch(self, callback: &mut Callback, now: Instant) -> bool {
        // A suppressed down does not update Windows async key state. Until
        // this hook observes an up, a down may belong to a pre-existing press.
        let was_down = callback.released_keys & self.bit == 0;
        if self.stroke.down {
            callback.released_keys &= !self.bit;
        } else {
            callback.released_keys |= self.bit;
        }
        callback.route(self.stroke, was_down, now)
    }
}

pub(super) fn decode_edge(down: bool, packet: &KBDLLHOOKSTRUCT) -> Option<Edge> {
    if packet.flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED) != 0 {
        return None;
    }
    Some(Edge {
        key: Key::new(
            u16::try_from(packet.scanCode).ok().unwrap_or(u16::MAX),
            packet.flags & LLKHF_EXTENDED != 0,
        ),
        virtual_key: packet.vkCode,
        scan_code: packet.scanCode,
        down,
        time: packet.time,
        row: decode(down, packet),
    })
}

fn decode(down: bool, packet: &KBDLLHOOKSTRUCT) -> Option<RowStroke> {
    if packet.flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED | LLKHF_EXTENDED) != 0 {
        return None;
    }
    let index = packet.vkCode.checked_sub(u32::from(VK_F1))? as usize;
    let &scan = ROW_SCANS.get(index)?;
    (packet.scanCode == scan).then_some(RowStroke {
        bit: 1 << index,
        stroke: Stroke {
            scan_code: scan as u16,
            down,
        },
    })
}

thread_local! {
    // WH_KEYBOARD_LL is delivered on the installing thread. Only its pump
    // lends the callback state to Windows, and nested invocations pass through.
    static ACTIVE: Cell<*mut Callback> = const { Cell::new(ptr::null_mut()) };
}

struct Restore<'a>(&'a Cell<*mut Callback>, *mut Callback);

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        self.0.set(self.1);
    }
}

unsafe extern "system" fn callback(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    hook_result(
        code,
        message,
        data,
        |down, data| {
            ACTIVE.with(|active| {
                let state = active.replace(ptr::null_mut());
                if state.is_null() {
                    return false;
                }
                let _restore = Restore(active, state);
                // SAFETY: At HC_ACTION Windows supplies a live KBDLLHOOKSTRUCT.
                let packet = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
                decode_edge(down, packet).is_some_and(|edge| {
                    // SAFETY: pump lends this state to the current thread, and
                    // ACTIVE is cleared until this mutable borrow ends.
                    edge.dispatch(unsafe { &mut *state }, Instant::now())
                })
            })
        },
        || {
            // SAFETY: Forward the original callback arguments unchanged. Windows
            // ignores the hook handle for CallNextHookEx.
            unsafe { CallNextHookEx(ptr::null_mut(), code, message, data) }
        },
    )
}

fn hook_result(
    code: i32,
    message: WPARAM,
    data: LPARAM,
    process: impl FnOnce(bool, LPARAM) -> bool,
    next: impl FnOnce() -> LRESULT,
) -> LRESULT {
    if code == HC_ACTION as i32
        && data != 0
        && let Some(down) = edge(message)
        && process(down, data)
    {
        1
    } else {
        next()
    }
}

#[cfg(test)]
fn route_packet(
    down: bool,
    packet: &KBDLLHOOKSTRUCT,
    route: impl FnOnce(RowStroke) -> bool,
) -> bool {
    decode(down, packet).is_some_and(route)
}

pub(super) struct Wake(OwnedHandle);

impl Wake {
    fn create() -> Result<Self, HookError> {
        // SAFETY: Null creates an unnamed event with default security. The
        // owning wrapper closes the successful handle exactly once.
        let raw = unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) };
        if raw.is_null() {
            // SAFETY: This is the error from the failed event creation.
            return Err(HookError::WakeEvent(unsafe { GetLastError() }));
        }
        // SAFETY: This non-null event handle is newly created and uniquely owned.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(raw) }))
    }

    pub(super) fn signal(&self) {
        // SAFETY: The event stays alive for the call. A timed watchdog in
        // the message wait handles an unexpected failure to signal.
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }
}

#[derive(Default)]
pub(super) struct WindowsMessages {
    wake: Option<Arc<Wake>>,
}

fn wait_ms(drain: Option<Duration>) -> u32 {
    // Cancellation and worker failure normally wake the auto-reset event.
    // The watchdog bounds shutdown even if Windows fails to signal it.
    drain.map_or(1_000, |remaining| remaining.as_millis() as u32 + 1)
}

impl Messages for WindowsMessages {
    type Handle = HHOOK;

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn install(&mut self, shared: &Arc<Shared>) -> Result<HHOOK, HookError> {
        let wake = Arc::new(Wake::create()?);
        let hook = set_hook().map_err(HookError::Install)?;
        *shared.wake.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&wake));
        self.wake = Some(wake);
        Ok(hook)
    }

    fn message_time(&self) -> u32 {
        // SAFETY: GetTickCount has no preconditions.
        unsafe { GetTickCount() }
    }

    fn replace(&mut self, hook: &mut HHOOK, _: &Arc<Shared>) -> Result<(), HookError> {
        let replacement = set_hook().map_err(HookError::Replace)?;
        let retiring = std::mem::replace(hook, replacement);
        // This run installed the retiring handle and no longer uses it.
        unhook(retiring).map_err(|code| HookError::Unhook {
            code,
            message_loop: None,
        })
    }

    fn pump(&mut self, callback: &mut Callback, drain: Option<Duration>) -> Result<bool, u32> {
        let event = self
            .wake
            .as_ref()
            .expect("successful install owns the event")
            .0
            .as_raw_handle();
        ACTIVE.with(|active| {
            let _restore = Restore(active, active.replace(ptr::from_mut(callback)));
            // SAFETY: The borrowed event handle remains valid throughout the
            // wait. This thread keeps servicing sent hook messages.
            let wait = unsafe {
                MsgWaitForMultipleObjectsEx(
                    1,
                    &event,
                    wait_ms(drain),
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            if wait == WAIT_FAILED {
                // SAFETY: Read the failed wait's error from this thread.
                return Err(unsafe { GetLastError() });
            }
            let mut message = MSG::default();
            // SAFETY: MSG is writable. A null HWND selects this thread's queue.
            if unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) } == 0 {
                return Ok(true);
            }
            if message.message == WM_QUIT {
                return Ok(false);
            }
            // SAFETY: The initialized MSG came from this thread's message queue.
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            Ok(true)
        })
    }

    fn uninstall(&mut self, hook: HHOOK, shared: &Shared) -> Result<(), u32> {
        // This is the single handle installed by this run. The pump's loan
        // has ended, so any late callback passes through.
        let result = unhook(hook);
        shared
            .wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.wake.take();
        result
    }
}

/// Remove one hook this run installed.
fn unhook(hook: HHOOK) -> Result<(), u32> {
    // SAFETY: The caller installed `hook` on this thread and no longer uses it.
    let result = if unsafe { UnhookWindowsHookEx(hook) } == 0 {
        // SAFETY: Read the failed operation's error from this thread.
        Err(unsafe { GetLastError() })
    } else {
        Ok(())
    };
    unhooked(result)
}

/// Windows may already have removed a hook that timed out, which is the end
/// state an unhook wants (as `special_key_hook` treats it). Any other failure
/// leaves the hook unconfirmed.
fn unhooked(result: Result<(), u32>) -> Result<(), u32> {
    match result {
        Err(ERROR_INVALID_HOOK_HANDLE) => Ok(()),
        other => other,
    }
}

/// Managed `GetAsyncKeyState`: whether Windows holds `virtual_key` down.
#[cfg(not(test))]
pub(super) fn async_key_down(virtual_key: u32) -> bool {
    let Ok(virtual_key) = i32::try_from(virtual_key) else {
        return false;
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: GetAsyncKeyState reads the calling thread's desktop key state
    // and has no other preconditions.
    let state = unsafe { GetAsyncKeyState(virtual_key) };
    state.cast_unsigned() & 0x8000 != 0
}

/// Install this module's low-level keyboard hook on the current thread.
fn set_hook() -> Result<HHOOK, u32> {
    let mut module = ptr::null_mut();
    // SAFETY: FROM_ADDRESS treats the pointer as a code address, and the
    // out-pointer is writable. The module stays loaded while this code runs.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            callback as *const u16,
            &mut module,
        )
    };
    if found == 0 {
        // SAFETY: Read the failed operation's error from this thread.
        return Err(unsafe { GetLastError() });
    }
    // SAFETY: The callback matches HOOKPROC. WH_KEYBOARD_LL with thread
    // zero is serviced on this thread and does not inject a DLL.
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(callback), module, 0) };
    if hook.is_null() {
        // SAFETY: Read the failed operation's error from this thread.
        return Err(unsafe { GetLastError() });
    }
    Ok(hook)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hook_windows_already_removed_counts_as_unhooked() {
        assert_eq!(unhooked(Ok(())), Ok(()));
        assert_eq!(unhooked(Err(ERROR_INVALID_HOOK_HANDLE)), Ok(()));
        // Any other failure leaves the hook unconfirmed.
        assert_eq!(unhooked(Err(5)), Err(5));
    }

    #[test]
    fn native_routes_only_canonical_uninjected_function_keys() {
        for (index, scan) in ROW_SCANS.into_iter().enumerate() {
            let mut packet = KBDLLHOOKSTRUCT {
                vkCode: u32::from(VK_F1) + index as u32,
                scanCode: scan,
                ..KBDLLHOOKSTRUCT::default()
            };
            for (message, down) in [
                (WM_KEYDOWN, true),
                (WM_SYSKEYDOWN, true),
                (WM_KEYUP, false),
                (WM_SYSKEYUP, false),
            ] {
                assert!(route_packet(
                    edge(message as WPARAM).unwrap(),
                    &packet,
                    |edge| {
                        assert_eq!(
                            edge.stroke,
                            Stroke {
                                scan_code: scan as u16,
                                down
                            }
                        );
                        true
                    }
                ));
            }
            for flags in [LLKHF_INJECTED, LLKHF_LOWER_IL_INJECTED, LLKHF_EXTENDED] {
                packet.flags = flags;
                assert!(!route_packet(true, &packet, |_| panic!("ineligible flags")));
            }
            packet.flags = 0;
            packet.vkCode = 0x41;
            assert!(!route_packet(true, &packet, |_| panic!("unrelated VK")));
            packet.vkCode = u32::from(VK_F1) + index as u32;
            packet.scanCode += 1;
            assert!(!route_packet(true, &packet, |_| panic!("wrong scan")));
        }
        assert_eq!(edge(WM_QUIT as WPARAM), None);
    }

    #[test]
    fn native_repeats_pair_without_reading_windows_key_state() {
        use crate::function_row_hook::{
            Backend, Device, FunctionRowHook, Lifecycle, Observation, Status, WindowsHook,
        };
        use openblade_domain::function_row::{Action, Phase, PrimaryMode};
        use std::time::Duration;

        let (hook, control, mut actions) = FunctionRowHook::new();
        let now = Instant::now();
        control.publish(
            Observation {
                exact_device: Some(Device::Rz09_0581),
                selected_backend: Some(Backend::WindowsHook),
                status: Status::FirmwareDriverMode { active: true },
                fn_pressed: Some(false),
                primary_mode: Some(PrimaryMode::MultimediaKeys),
                lifecycle: Lifecycle::Active,
                performable: openblade_domain::function_row::Actions::ALL,
            },
            now + Duration::from_secs(1),
        );
        let mut callback = Callback {
            hook,
            device: Some(Device::Rz09_0581),
            layer: crate::function_row_hook::LayerHook::idle(),
            policy: WindowsHook::default(),
            released_keys: 0,
            draining: false,
        };

        for index in [1, 3] {
            let packet = KBDLLHOOKSTRUCT {
                vkCode: u32::from(VK_F1) + index as u32,
                scanCode: ROW_SCANS[index],
                ..KBDLLHOOKSTRUCT::default()
            };
            let mut dispatch =
                |down| route_packet(down, &packet, |edge| edge.dispatch(&mut callback, now));
            // A press already underway at install passes until its up.
            assert!(!dispatch(true));
            assert!(!dispatch(true));
            assert!(!dispatch(false));
            // An observed up admits the next press. A suppressed repeat stays
            // latched instead of looking like a stale release and fresh down.
            assert!(dispatch(true));
            assert!(dispatch(true));
            assert!(dispatch(false));
        }
        drop(callback);

        let mut seen = Vec::new();
        while actions.dispatch_next(|event| {
            seen.push((event.action, event.phase));
            Ok(())
        }) {}
        assert_eq!(
            seen,
            [
                (Action::VolumeDown, Phase::Down),
                (Action::VolumeDown, Phase::Repeat),
                (Action::VolumeDown, Phase::Up),
                (Action::Project, Phase::Down),
                (Action::Project, Phase::Up),
            ]
        );
    }

    #[test]
    fn hook_chain_receives_unhandled_events_and_its_result_is_returned() {
        for (code, message, data) in [
            (-1, WM_KEYDOWN, 42),
            (1, WM_KEYDOWN, 42),
            (0, WM_QUIT, 42),
            (0, WM_KEYDOWN, 0),
        ] {
            assert_eq!(
                hook_result(
                    code,
                    message as WPARAM,
                    data,
                    |_, _| panic!("invalid callback"),
                    || -9
                ),
                -9
            );
        }
        assert_eq!(
            hook_result(
                0,
                WM_SYSKEYUP as WPARAM,
                42,
                |down, data| {
                    assert!(!down);
                    assert_eq!(data, 42);
                    false
                },
                || 9
            ),
            9
        );
        assert_eq!(
            hook_result(
                0,
                WM_KEYDOWN as WPARAM,
                42,
                |down, _| down,
                || panic!("suppressed")
            ),
            1
        );
    }

    #[test]
    fn windows_callback_and_lifecycle_symbols_link_without_calling_them() {
        std::hint::black_box(callback as unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT);
        std::hint::black_box(WindowsMessages::install);
        std::hint::black_box(WindowsMessages::pump);
        std::hint::black_box(WindowsMessages::uninstall);
        std::hint::black_box(Wake::signal);
    }
}
