//! Win32 ABI for the synchronous adapter, run by the Agent role built with
//! `snap-tap-hook`. No test installs this hook.
#![allow(unsafe_code)]

use std::{cell::Cell, ffi::c_void, mem::size_of, ptr, time::Instant};

use windows_sys::Win32::{
    Foundation::{GetLastError, LPARAM, LRESULT, WPARAM},
    System::{
        LibraryLoader::{
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            GetModuleHandleExW,
        },
        RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId},
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetKeyboardLayout, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
            KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW, SendInput,
        },
        WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW,
            GetWindowThreadProcessId, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, KillTimer, MSG,
            PM_NOREMOVE, PeekMessageW, SPI_GETKEYBOARDSPEED, SetTimer, SetWindowsHookExW,
            SystemParametersInfoW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_TIMER,
        },
    },
};

use super::super::{
    Batch, Failure, Key, Observation, Status, Stroke, Submission, pair_released,
    virtual_keys_released,
};
use super::{
    Admission, Context, HookEvent, Input, Messages, Output, OwnershipAdmission, Pending, Reason,
    Retirement, Route, run,
};

/// The Agent role's facade. Admission reads registry and controller evidence
/// on this thread between messages, never inside the callback. The stop check
/// (which includes loss of supervision) runs in the callback and publication
/// between messages; neither may block or write a file.
pub trait Host {
    fn admission(&mut self) -> Admission<'_>;
    fn stop_requested(&self) -> bool;
    fn publisher_failed(&self) -> bool;
    fn publish(&mut self, status: Status, failure: Option<Failure>);
}

/// Must run on the owning helper thread for its full lifetime.
pub fn run_windows(
    host: &mut dyn Host,
    ownership: OwnershipAdmission<impl FnOnce() -> bool>,
) -> Result<Option<Retirement>, Reason> {
    UNLEASED.with(Cell::take);
    run(
        WindowsInput {
            host,
            started: Instant::now(),
        },
        WindowsMessages,
        ownership,
    )
}

thread_local! {
    // WH_KEYBOARD_LL calls back on the installing thread. Store a thin pointer
    // to the borrowed callback reference only while USER32 pumps this thread.
    static ACTIVE: Cell<*mut c_void> = const { Cell::new(ptr::null_mut()) };
    // The A/D edges a callback passed on with no lease, while this thread was
    // inside its own SendInput. The adapter settles them after the call. A
    // Cell, not a RefCell: no borrow can be outstanding when a callback
    // arrives, so no edge is dropped unrecorded.
    static UNLEASED: Cell<Pending> = Cell::new(Pending::default());
}

struct Restore<'a>(&'a Cell<*mut c_void>, *mut c_void);

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        self.0.set(self.1);
    }
}

fn with_route<T>(mut route: &mut Route<'_>, pump: impl FnOnce() -> T) -> T {
    ACTIVE.with(|active| {
        let previous = active.replace(ptr::from_mut(&mut route).cast());
        let _restore = Restore(active, previous);
        pump()
    })
}

unsafe extern "system" fn callback(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && data != 0 {
        // SAFETY: USER32 supplies a live packet at HC_ACTION.
        let packet = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
        let event = HookEvent {
            scan: packet.scanCode,
            flags: packet.flags,
            message,
        };
        let suppress = ACTIVE.with(|active| {
            let route = active.replace(ptr::null_mut());
            if route.is_null() {
                // No lease: this thread waits inside its own SendInput. Pass
                // the edge on and leave it for the adapter to settle.
                UNLEASED.with(|unleased| {
                    let mut pending = unleased.take();
                    pending.record(event);
                    unleased.set(pending);
                });
                return false;
            }
            let _restore = Restore(active, route);
            // SAFETY: The erased reference belongs to with_route on this
            // thread. Removing it from ACTIVE prevents a nested call from
            // borrowing it again.
            let route = unsafe { &mut *route.cast::<&mut Route<'_>>() };
            route(event)
        });
        if suppress {
            return 1;
        }
    }

    // SAFETY: Preserve the original arguments and the next hook's return.
    // CallNextHookEx ignores the handle.
    unsafe { CallNextHookEx(ptr::null_mut(), code, message, data) }
}

struct WindowsMessages;

impl Messages for WindowsMessages {
    type Hook = HHOOK;
    type Message = MSG;

    fn install(&mut self) -> Result<HHOOK, u32> {
        let mut message = MSG::default();
        let mut module = ptr::null_mut();
        // SAFETY: The queue probe has writable storage. FROM_ADDRESS uses the
        // callback address to identify its loaded module without a new reference.
        unsafe {
            PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_NOREMOVE);
            if GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                callback as *const u16,
                &mut module,
            ) == 0
            {
                return Err(GetLastError());
            }
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(callback), module, 0);
            if hook.is_null() {
                Err(GetLastError())
            } else {
                Ok(hook)
            }
        }
    }

    fn start_timer(&mut self) -> Result<usize, u32> {
        // SAFETY: A thread timer with no callback posts WM_TIMER to this queue.
        let timer = unsafe { SetTimer(ptr::null_mut(), 0, 10, None) };
        if timer == 0 {
            Err(last_error())
        } else {
            Ok(timer)
        }
    }

    fn receive(&mut self, route: &mut Route<'_>) -> Result<Option<MSG>, u32> {
        let mut message = MSG::default();
        // SAFETY: USER32 can fill message while the route lease remains in scope.
        match with_route(route, || unsafe {
            GetMessageW(&mut message, ptr::null_mut(), 0, 0)
        }) {
            -1 => Err(last_error()),
            0 => Ok(None),
            _ => Ok(Some(message)),
        }
    }

    fn timer_id(message: &MSG) -> Option<usize> {
        (message.hwnd.is_null() && message.message == WM_TIMER).then_some(message.wParam)
    }

    fn dispatch(&mut self, message: MSG, route: &mut Route<'_>) {
        // SAFETY: message was retrieved on this thread and stays live during dispatch.
        with_route(route, || unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        });
    }

    fn unhook(&mut self, hook: HHOOK) -> Result<(), u32> {
        // SAFETY: run consumes the owned handle once, after the last route lease.
        if unsafe { UnhookWindowsHookEx(hook) } == 0 {
            Err(last_error())
        } else {
            Ok(())
        }
    }

    fn kill_timer(&mut self, timer: usize) -> Result<(), u32> {
        // SAFETY: This is the ID of the timer installed on the calling thread.
        if unsafe { KillTimer(ptr::null_mut(), timer) } == 0 {
            Err(last_error())
        } else {
            Ok(())
        }
    }
}

fn last_error() -> u32 {
    // SAFETY: Read this thread's diagnostic from the immediately preceding call.
    unsafe { GetLastError() }
}

struct WindowsInput<'a> {
    host: &'a mut dyn Host,
    started: Instant,
}

impl WindowsInput<'_> {
    fn now(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_nanos() / 100).unwrap_or(u64::MAX)
    }
}

impl Input for WindowsInput<'_> {
    fn admission(&mut self) -> Admission<'_> {
        let console = active_console();
        let mut snapshot = self.host.admission();
        snapshot.active_console &= console;
        snapshot
    }

    fn stop_requested(&self) -> bool {
        self.host.stop_requested()
    }

    fn keyboard_speed(&self) -> Option<u32> {
        let mut speed = 0u32;
        // SAFETY: SPI_GETKEYBOARDSPEED writes a UINT to this out-pointer.
        (unsafe {
            SystemParametersInfoW(SPI_GETKEYBOARDSPEED, 0, ptr::from_mut(&mut speed).cast(), 0)
        } != 0)
            .then_some(speed)
    }

    fn released(&self, context: Context) -> (bool, bool) {
        if !context.valid() || !virtual_keys_released(key_state) {
            return (false, false);
        }
        // SAFETY: The layout comes from GetKeyboardLayout. Invalid mappings
        // yield zero, which cannot admit an all-released observation.
        let map = |scan| unsafe { MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK_EX, context.layout as _) };
        (true, pair_released(map, key_state))
    }

    fn publisher_failed(&self) -> bool {
        self.host.publisher_failed()
    }

    fn publish(&mut self, status: Status, failure: Option<Failure>) {
        self.host.publish(status, failure);
    }

    fn unleased(&mut self) -> Pending {
        UNLEASED.with(Cell::take)
    }
}

impl Output for WindowsInput<'_> {
    fn observe(&mut self) -> Observation {
        Observation {
            stop_requested: self.host.stop_requested(),
            active_console: active_console(),
            context: foreground_context(),
            at: self.now(),
        }
    }

    fn submit(&mut self, batch: Batch) -> Submission {
        let tag = (0x4f42_5354_0000_0000u64 | u64::from(std::process::id())) as usize;
        let mut inputs = [INPUT::default(); 2];
        match batch {
            Batch::One(stroke) => inputs[0] = encode(stroke, tag),
            Batch::Pair(first, second) => inputs = [encode(first, tag), encode(second, tag)],
        }

        // SAFETY: inputs holds exactly the initialized prefix named by count.
        // USER32 returns the exact insertion count, including a zero or short
        // count. The policy owns the failure decision and never replays it.
        let accepted = unsafe {
            SendInput(
                batch.count() as u32,
                inputs.as_ptr(),
                size_of::<INPUT>() as i32,
            )
        };
        Submission::Count {
            accepted: accepted as usize,
            completed_at: self.now(),
        }
    }
}

fn encode(stroke: Stroke, tag: usize) -> INPUT {
    let scan = match stroke.key {
        Key::A => 0x1e,
        Key::D => 0x20,
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wScan: scan,
                dwFlags: KEYEVENTF_SCANCODE | if stroke.down { 0 } else { KEYEVENTF_KEYUP },
                dwExtraInfo: tag,
                ..KEYBDINPUT::default()
            },
        },
    }
}

fn active_console() -> bool {
    let mut current = 0u32;
    // SAFETY: current is writable. The active console API needs no arguments.
    unsafe {
        ProcessIdToSessionId(std::process::id(), &mut current) != 0
            && current != 0
            && current != u32::MAX
            && current == WTSGetActiveConsoleSessionId()
    }
}

fn foreground_context() -> Context {
    // SAFETY: HWND is only passed back to USER32. A vanished window returns
    // thread ID zero and must not fall back to this helper's keyboard layout.
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.is_null() {
            return Context::default();
        }
        let thread = GetWindowThreadProcessId(foreground, ptr::null_mut());
        let layout = if thread == 0 {
            0
        } else {
            GetKeyboardLayout(thread) as usize
        };
        Context {
            foreground: foreground as usize,
            layout,
        }
    }
}

fn key_state(key: i32) -> i16 {
    // SAFETY: GetAsyncKeyState takes any virtual-key code and only reads.
    unsafe { GetAsyncKeyState(key) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strokes_encode_their_scan_code_and_direction_with_the_tag() {
        for (key, scan) in [(Key::A, 0x1e), (Key::D, 0x20)] {
            for down in [true, false] {
                let input = encode(Stroke { key, down }, 0x4f42);
                assert_eq!(input.r#type, INPUT_KEYBOARD);
                // SAFETY: encode writes the keyboard member.
                let keyboard = unsafe { input.Anonymous.ki };
                assert_eq!(keyboard.wScan, scan);
                assert_eq!(keyboard.wVk, 0);
                assert_eq!(
                    keyboard.dwFlags,
                    KEYEVENTF_SCANCODE | if down { 0 } else { KEYEVENTF_KEYUP }
                );
                assert_eq!(keyboard.dwExtraInfo, 0x4f42);
            }
        }
    }

    struct NoHost;

    impl Host for NoHost {
        fn admission(&mut self) -> Admission<'_> {
            unreachable!("the queue needs no admission")
        }
        fn stop_requested(&self) -> bool {
            false
        }
        fn publisher_failed(&self) -> bool {
            false
        }
        fn publish(&mut self, _: Status, _: Option<Failure>) {}
    }

    /// Calls the hook procedure the way USER32 does; nothing is installed.
    fn deliver(scan: u32, flags: u32, message: usize) -> LRESULT {
        let packet = KBDLLHOOKSTRUCT {
            vkCode: 0,
            scanCode: scan,
            flags,
            time: 0,
            dwExtraInfo: 0,
        };
        // SAFETY: a live packet for the call's duration, as at HC_ACTION.
        // CallNextHookEx with no hook installed only returns 0.
        unsafe { callback(HC_ACTION as i32, message, ptr::from_ref(&packet) as LPARAM) }
    }

    fn scans(pending: &Pending) -> Vec<(u32, usize)> {
        pending
            .edges()
            .iter()
            .map(|event| (event.scan, event.message))
            .collect()
    }

    #[test]
    fn an_edge_with_no_lease_is_passed_on_and_queued_for_the_adapter() {
        UNLEASED.with(Cell::take);
        assert_eq!(deliver(0x1e, 0x80, 0x101), 0);
        assert_eq!(deliver(0x20, 0x10, 0x100), 0, "injected");
        assert_eq!(deliver(0x20, 0, 0x100), 0);
        let mut host = NoHost;
        let mut input = WindowsInput {
            host: &mut host,
            started: Instant::now(),
        };
        let pending = input.unleased();
        assert_eq!(scans(&pending), [(0x1e, 0x101), (0x20, 0x100)]);
        assert!(!pending.lost);
        assert!(input.unleased().is_empty(), "taking empties the queue");
    }

    #[test]
    fn a_leased_edge_is_routed_and_not_queued() {
        UNLEASED.with(Cell::take);
        let mut routed = Vec::new();
        let suppressed = with_route(
            &mut |event: HookEvent| {
                routed.push((event.scan, event.message));
                true
            },
            || deliver(0x20, 0, 0x100),
        );
        assert_eq!(suppressed, 1);
        assert_eq!(routed, [(0x20, 0x100)]);
        assert!(UNLEASED.with(Cell::take).is_empty());
    }
}
