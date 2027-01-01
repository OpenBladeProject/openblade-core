//! Win32 hook ABI, thread-local decision lease and message pump.
#![allow(unsafe_code)]

use std::{
    cell::Cell,
    ffi::c_void,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::Arc,
};

use windows_sys::Win32::{
    Foundation::{GetLastError, LPARAM, LRESULT, WAIT_FAILED, WPARAM},
    System::{
        LibraryLoader::{
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            GetModuleHandleExW,
        },
        Threading::{CreateEventW, SetEvent},
    },
    UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
        LLKHF_LOWER_IL_INJECTED, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
        PeekMessageW, QS_ALLINPUT, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
        WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
    },
};

use super::{Code, Edge, Surface, Waker};

/// How long a wait lasts when nobody wakes it: the stop and the reinstall
/// request normally wake the loop, and this bounds them if Windows fails to
/// signal.
const WATCHDOG_MS: u32 = 1_000;
/// The most messages one pump step dispatches, so a flood cannot starve the
/// loop's own flags.
const STEP_MESSAGES: usize = 64;
/// `ERROR_INTERNAL_ERROR`, for a loop that ended because a decision panicked.
const PANICKED: u32 = 1359;

thread_local! {
    // WH_KEYBOARD_LL is delivered on the installing thread. Only its pump lends
    // the decision function to Windows, and a nested invocation passes through.
    static DECIDE: Cell<*mut c_void> = const { Cell::new(ptr::null_mut()) };
    // A decision panicked: the loop must end.
    static FAULTED: Cell<bool> = const { Cell::new(false) };
}

/// A manual wake of the loop: an unnamed auto-reset event.
struct Wake(OwnedHandle);

impl Wake {
    fn create() -> Result<Self, Code> {
        // SAFETY: Null creates an unnamed event with default security. The
        // owning wrapper closes the successful handle exactly once.
        let raw = unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) };
        if raw.is_null() {
            // SAFETY: This is the error from the failed event creation.
            return Err(unsafe { GetLastError() });
        }
        // SAFETY: This non-null event handle is newly created and uniquely owned.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(raw) }))
    }

    fn signal(&self) {
        // SAFETY: The event stays alive for the call. The wait's watchdog covers
        // an unexpected failure to signal.
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }
}

/// The user32 calls of one hook.
pub(super) struct Native {
    wake: Result<Arc<Wake>, Code>,
}

impl Native {
    pub(super) fn new() -> Self {
        Self {
            wake: Wake::create().map(Arc::new),
        }
    }
}

impl Surface for Native {
    type Handle = HHOOK;

    fn install(&mut self) -> Result<HHOOK, Code> {
        if let Err(code) = &self.wake {
            return Err(*code);
        }
        let mut module = ptr::null_mut();
        // SAFETY: FROM_ADDRESS treats the pointer as a code address, and the
        // out-pointer is writable. The module stays loaded while this code runs.
        let found = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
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

    fn pump(&mut self, decide: &mut dyn FnMut(Edge) -> bool) -> Result<bool, Code> {
        let Ok(wake) = &self.wake else {
            return Err(PANICKED);
        };
        let event = wake.0.as_raw_handle();
        let mut route: &mut dyn FnMut(Edge) -> bool = decide;
        // The decision is reachable for the whole step, the wait included:
        // Windows runs the hook's callback from inside it.
        DECIDE.set((&raw mut route).cast::<c_void>());
        let _unlent = Unlent;
        // SAFETY: The borrowed event handle remains valid throughout the wait.
        // This thread keeps servicing sent hook messages.
        let wait = unsafe {
            MsgWaitForMultipleObjectsEx(1, &event, WATCHDOG_MS, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if wait == WAIT_FAILED {
            // SAFETY: Read the failed wait's error from this thread.
            return Err(unsafe { GetLastError() });
        }
        let mut message = MSG::default();
        for _ in 0..STEP_MESSAGES {
            // SAFETY: MSG is writable. A null HWND selects this thread's queue.
            if unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) } == 0 {
                break;
            }
            if message.message == WM_QUIT {
                return Ok(false);
            }
            // SAFETY: The initialized MSG came from this thread's message queue.
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if FAULTED.replace(false) {
            return Err(PANICKED);
        }
        Ok(true)
    }

    fn uninstall(&mut self, handle: HHOOK) -> Result<(), Code> {
        // SAFETY: This is the single handle installed by this surface. The
        // pump's lease has ended, so any late callback passes through.
        if unsafe { UnhookWindowsHookEx(handle) } == 0 {
            // SAFETY: Read the failed operation's error from this thread.
            return Err(unsafe { GetLastError() });
        }
        Ok(())
    }

    fn waker(&self) -> Waker {
        match &self.wake {
            Ok(wake) => {
                let wake = Arc::clone(wake);
                Arc::new(move || wake.signal())
            }
            // The surface cannot install, so there is no loop to wake.
            Err(_) => Arc::new(|| ()),
        }
    }
}

/// Takes the decision out of reach when the step ends, on every way out.
struct Unlent;

impl Drop for Unlent {
    fn drop(&mut self) {
        DECIDE.set(ptr::null_mut());
    }
}

/// Puts the lent decision back after one callback.
struct Restore(*mut c_void);

impl Drop for Restore {
    fn drop(&mut self) {
        DECIDE.set(self.0);
    }
}

fn edge(message: WPARAM) -> Option<bool> {
    match u32::try_from(message).ok()? {
        WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
        WM_KEYUP | WM_SYSKEYUP => Some(false),
        _ => None,
    }
}

/// The edge of a hook packet, or `None` for one Windows marks as injected:
/// only physical keys are shown to the decision.
fn physical(key_down: bool, packet: &KBDLLHOOKSTRUCT) -> Option<Edge> {
    if packet.flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED) != 0 {
        return None;
    }
    Some(Edge {
        virtual_key: packet.vkCode,
        scan_code: packet.scanCode,
        key_down,
        time: packet.time,
    })
}

fn route_packet(
    key_down: bool,
    packet: &KBDLLHOOKSTRUCT,
    decide: impl FnOnce(Edge) -> bool,
) -> bool {
    physical(key_down, packet).is_some_and(decide)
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
        && let Some(key_down) = edge(message)
        && process(key_down, data)
    {
        1
    } else {
        next()
    }
}

/// Show one packet to the lent decision. A decision that panics ends the loop
/// and its edge passes through.
fn decide_packet(key_down: bool, data: LPARAM) -> bool {
    let route = DECIDE.replace(ptr::null_mut());
    if route.is_null() {
        return false;
    }
    let _restore = Restore(route);
    // SAFETY: At HC_ACTION Windows supplies a live KBDLLHOOKSTRUCT.
    let packet = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
    route_packet(key_down, packet, |edge| {
        // SAFETY: `pump` set this to the address of its live `&mut dyn
        // FnMut(Edge) -> bool` for the step that is running, and DECIDE is
        // cleared until `_restore` runs, so this is the only reference.
        let decide = unsafe { &mut *route.cast::<&mut dyn FnMut(Edge) -> bool>() };
        catch_unwind(AssertUnwindSafe(|| decide(edge))).unwrap_or_else(|_| {
            FAULTED.set(true);
            false
        })
    })
}

unsafe extern "system" fn callback(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    hook_result(code, message, data, decide_packet, || {
        // SAFETY: Forward the original callback arguments unchanged. Windows
        // ignores the hook handle for CallNextHookEx.
        unsafe { CallNextHookEx(ptr::null_mut(), code, message, data) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(vk: u32, flags: u32) -> KBDLLHOOKSTRUCT {
        KBDLLHOOKSTRUCT {
            vkCode: vk,
            scanCode: 0x49,
            flags,
            time: 1234,
            dwExtraInfo: 0,
        }
    }

    #[test]
    fn a_physical_edge_is_shown_with_its_key_scan_code_direction_and_time() {
        for (message, down) in [
            (WM_KEYDOWN, true),
            (WM_SYSKEYDOWN, true),
            (WM_KEYUP, false),
            (WM_SYSKEYUP, false),
        ] {
            let mut shown = None;
            assert!(route_packet(
                edge(message as WPARAM).unwrap(),
                &packet(0x21, 0),
                |edge| {
                    shown = Some(edge);
                    true
                }
            ));
            assert_eq!(
                shown,
                Some(Edge {
                    virtual_key: 0x21,
                    scan_code: 0x49,
                    key_down: down,
                    time: 1234,
                })
            );
        }
        assert_eq!(edge(WM_QUIT as WPARAM), None);
    }

    #[test]
    fn an_injected_edge_is_never_shown() {
        for flags in [LLKHF_INJECTED, LLKHF_LOWER_IL_INJECTED, 0x13] {
            assert!(!route_packet(true, &packet(0x21, flags), |_| panic!(
                "an injected edge"
            )));
        }
    }

    #[test]
    fn the_hook_chain_receives_what_is_not_swallowed_and_its_result_is_returned() {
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
                || panic!("swallowed")
            ),
            1
        );
    }

    #[test]
    fn an_edge_with_no_lent_decision_passes_through() {
        // The packet is never read: nothing is lent, so nothing is decided.
        assert!(!decide_packet(true, 0));
    }

    #[test]
    fn the_lent_decision_swallows_or_passes_and_a_panic_ends_the_loop() {
        let packet = packet(0x22, 0);
        let data = (&raw const packet) as LPARAM;
        let mut calls = 0;
        let mut verdicts = [true, false].into_iter();
        let mut decide = |_: Edge| {
            calls += 1;
            verdicts.next().unwrap()
        };
        let mut route: &mut dyn FnMut(Edge) -> bool = &mut decide;
        DECIDE.set((&raw mut route).cast::<c_void>());
        assert!(decide_packet(true, data));
        // The lease is back for the next callback of the same step.
        assert!(!decide_packet(false, data));
        DECIDE.set(ptr::null_mut());
        assert_eq!(calls, 2);

        let mut panicking = |_: Edge| -> bool { panic!("a decision") };
        let mut route: &mut dyn FnMut(Edge) -> bool = &mut panicking;
        DECIDE.set((&raw mut route).cast::<c_void>());
        assert!(!decide_packet(true, data));
        DECIDE.set(ptr::null_mut());
        assert!(FAULTED.replace(false));
    }

    #[test]
    fn windows_callback_and_lifecycle_symbols_link_without_calling_them() {
        std::hint::black_box(callback as unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT);
        std::hint::black_box(Native::install);
        std::hint::black_box(Native::pump);
        std::hint::black_box(Native::uninstall);
    }
}
