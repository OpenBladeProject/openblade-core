//! The Win32 calls of the keyboard input sink: a message-only window, its Raw
//! Input registration and its message loop. Everything here runs on the worker
//! thread that created the window, which owns it until `Window::close`.
//!
//! The window procedure only reads: a `WM_INPUT` packet is copied out and
//! handed to the router, the system's own handling still runs for it
//! (`DefWindowProcW`), and no key is ever consumed. It never unwinds into
//! Windows. A panic in the router is caught there and ends the loop.
#![allow(unsafe_code)]

use std::{
    cell::Cell,
    ffi::c_void,
    mem::size_of,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use windows_sys::Win32::{
    Foundation::{GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW, Performance::QueryPerformanceCounter,
        Threading::GetCurrentProcessId,
    },
    UI::{
        Input::{
            GetRawInputData, GetRawInputDeviceInfoW, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
            RAWINPUTHEADER, RAWKEYBOARD, RID_HEADER, RID_INPUT, RIDEV_DEVNOTIFY, RIDEV_INPUTSINK,
            RIDEV_REMOVE, RIDI_DEVICENAME, RIM_TYPEKEYBOARD, RegisterRawInputDevices,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
            HWND_MESSAGE, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, TranslateMessage,
            UnregisterClassW, WM_CLOSE, WM_INPUT, WM_INPUT_DEVICE_CHANGE, WNDCLASSEXW,
        },
    },
};

use super::{Code, Device, Input, Poster, Win32};

/// `HID_USAGE_PAGE_GENERIC` and `HID_USAGE_GENERIC_KEYBOARD`: only keyboards
/// are registered, not the whole generic desktop page.
const USAGE_PAGE: u16 = 0x01;
const USAGE_KEYBOARD: u16 = 0x06;
/// Managed refuses a device name longer than this.
const MAX_NAME_CHARACTERS: u32 = 4096;
/// `ERROR_INTERNAL_ERROR`, for a loop that ended because a callback panicked.
const PANICKED: u32 = 1359;
/// `ERROR_INVALID_DATA`, for a name query that answered nothing usable.
const INVALID_DATA: u32 = 13;

/// Makes each window class name its own.
static SEQUENCE: AtomicU32 = AtomicU32::new(0);

thread_local! {
    /// A thin pointer to the `&mut dyn FnMut(Input)` of the loop that is
    /// dispatching, set only around `DispatchMessageW` on this thread. It is
    /// taken out while the callback runs, so it can never be reached twice.
    static ROUTE: Cell<*mut c_void> = const { Cell::new(null_mut()) };
    /// A callback panicked: the loop must end.
    static FAULTED: Cell<bool> = const { Cell::new(false) };
}

/// The user32 calls of one sink window.
pub(super) struct Native {
    module: HANDLE,
    /// The class name, which the window class and the window refer to.
    class: Vec<u16>,
}

impl Native {
    pub(super) fn new() -> Self {
        Self {
            module: null_mut(),
            class: Vec::new(),
        }
    }
}

impl Win32 for Native {
    fn register_class(&mut self) -> Result<(), Code> {
        // SAFETY: plain Win32 calls on this thread with live arguments; the
        // class name is kept until the class is removed.
        unsafe {
            self.module = GetModuleHandleW(null());
            if self.module.is_null() {
                return Err(GetLastError());
            }
            self.class = format!(
                "OpenBlade.ReactiveInput.{}.{}\0",
                GetCurrentProcessId(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            )
            .encode_utf16()
            .collect();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_procedure),
                hInstance: self.module,
                lpszClassName: self.class.as_ptr(),
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                return Err(GetLastError());
            }
        }
        Ok(())
    }

    fn create_window(&mut self) -> Result<isize, Code> {
        // SAFETY: the class was registered by this thread and is still held.
        let window = unsafe {
            CreateWindowExW(
                0,
                self.class.as_ptr(),
                null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                self.module,
                null(),
            )
        };
        if window.is_null() {
            // SAFETY: reads this thread's error of the call above.
            return Err(unsafe { GetLastError() });
        }
        Ok(window as isize)
    }

    fn register_input(&mut self, window: isize) -> Result<(), Code> {
        let device = RAWINPUTDEVICE {
            usUsagePage: USAGE_PAGE,
            usUsage: USAGE_KEYBOARD,
            dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
            hwndTarget: window as HWND,
        };
        // SAFETY: one live descriptor of the stated size.
        if unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) } == 0 {
            // SAFETY: reads this thread's error of the call above.
            return Err(unsafe { GetLastError() });
        }
        Ok(())
    }

    fn pump(&mut self, on: &mut dyn FnMut(Input)) -> Result<(), Code> {
        let mut route: &mut dyn FnMut(Input) = on;
        // The callback is reachable for the whole pump, `GetMessageW` included:
        // it dispatches the messages that were sent to this thread's window
        // (WM_INPUT_DEVICE_CHANGE arrives that way) from inside the call.
        ROUTE.set((&raw mut route).cast::<c_void>());
        let _unrouted = Unrouted;
        loop {
            let mut message = MSG::default();
            // SAFETY: the loop of the thread that created the window.
            match unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } {
                // SAFETY: reads this thread's error of the call above.
                -1 => return Err(unsafe { GetLastError() }),
                0 => return Ok(()),
                _ => (),
            }
            // SAFETY: `message` was just retrieved on this thread.
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if FAULTED.replace(false) {
                return Err(PANICKED);
            }
        }
    }

    fn remove_input(&mut self) {
        // A registration is removed with no target window.
        let device = RAWINPUTDEVICE {
            usUsagePage: USAGE_PAGE,
            usUsage: USAGE_KEYBOARD,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: null_mut(),
        };
        // SAFETY: one live descriptor of the stated size. A failure leaves
        // nothing to retry: the registration dies with the window.
        unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) };
    }

    fn destroy_window(&mut self, window: isize) {
        // SAFETY: on the thread that created the window, once.
        unsafe { DestroyWindow(window as HWND) };
    }

    fn unregister_class(&mut self) {
        // SAFETY: the name and module are the ones the class was registered with.
        unsafe { UnregisterClassW(self.class.as_ptr(), self.module) };
    }

    fn poster(&self) -> Poster {
        Arc::new(|window| {
            // SAFETY: `Window` posts only while the window exists: it empties
            // its handle before it destroys the window.
            unsafe { PostMessageW(window as HWND, WM_CLOSE, 0, 0) };
        })
    }
}

/// Takes the callback out of reach when the pump ends, on every way out.
struct Unrouted;

impl Drop for Unrouted {
    fn drop(&mut self) {
        ROUTE.set(null_mut());
    }
}

/// Hand one input to the running loop's callback.
fn deliver(input: Input) {
    let route = ROUTE.replace(null_mut());
    if route.is_null() {
        return;
    }
    // SAFETY: `pump` set this to the address of its live `&mut dyn
    // FnMut(Input)` for as long as it runs, and clears it before it returns;
    // it was taken out above, so no second reference exists.
    let on = unsafe { &mut *route.cast::<&mut dyn FnMut(Input)>() };
    on(input);
    ROUTE.set(route);
}

unsafe extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = catch_unwind(AssertUnwindSafe(|| match message {
        WM_INPUT => {
            if let Some(input) = read_key(lparam as HRAWINPUT) {
                deliver(input);
            }
            false
        }
        WM_INPUT_DEVICE_CHANGE => {
            deliver(Input::DeviceChange(lparam as Device));
            false
        }
        WM_CLOSE => {
            // SAFETY: ends the loop of this thread.
            unsafe { PostQuitMessage(0) };
            true
        }
        _ => false,
    }));
    match handled {
        Ok(true) => 0,
        // SAFETY: the system's own handling of the message.
        Ok(false) => unsafe { DefWindowProcW(window, message, wparam, lparam) },
        Err(_) => {
            FAULTED.set(true);
            // SAFETY: ends the loop of this thread.
            unsafe { PostQuitMessage(0) };
            0
        }
    }
}

/// The keyboard packet of a `WM_INPUT`, or `None` for any other packet or one
/// that cannot be read.
fn read_key(packet: HRAWINPUT) -> Option<Input> {
    let header_size = size_of::<RAWINPUTHEADER>() as u32;
    let mut header = RAWINPUTHEADER::default();
    let mut size = header_size;
    // SAFETY: the system fills at most `size` bytes of `header`.
    let read = unsafe {
        GetRawInputData(
            packet,
            RID_HEADER,
            (&raw mut header).cast(),
            &mut size,
            header_size,
        )
    };
    // `read` is the number of bytes copied; `size` is the in/out buffer size.
    if read == u32::MAX || read < header_size || header.dwType != RIM_TYPEKEYBOARD {
        return None;
    }
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: the system fills at most `size` bytes of `raw`.
    let read = unsafe {
        GetRawInputData(
            packet,
            RID_INPUT,
            (&raw mut raw).cast(),
            &mut size,
            header_size,
        )
    };
    let keyboard_size = header_size as usize + size_of::<RAWKEYBOARD>();
    if read == u32::MAX || (read as usize) < keyboard_size || raw.header.hDevice != header.hDevice {
        return None;
    }
    // SAFETY: the header says this is a keyboard packet, which fills the
    // `keyboard` member of the union.
    let keyboard = unsafe { raw.data.keyboard };
    Some(Input::Key {
        device: header.hDevice as Device,
        make_code: keyboard.MakeCode,
        flags: keyboard.Flags,
    })
}

/// The name of a Raw Input device, as managed `TryResolveInputDevice` reads
/// it. A handle of no device and a name that is too long are no keyboard of
/// ours (`Ok(None)`); a query Windows fails is an error, which is no evidence
/// about the device.
pub(super) fn device_path(device: Device) -> Result<Option<String>, Code> {
    if device == 0 {
        return Ok(None);
    }
    let handle = device as HANDLE;
    let mut characters = 0_u32;
    // SAFETY: a null buffer asks for the size in characters.
    let sized =
        unsafe { GetRawInputDeviceInfoW(handle, RIDI_DEVICENAME, null_mut(), &mut characters) };
    if sized == u32::MAX {
        // SAFETY: reads this thread's error of the call above.
        return Err(unsafe { GetLastError() });
    }
    if characters == 0 {
        return Err(INVALID_DATA);
    }
    if characters > MAX_NAME_CHARACTERS {
        return Ok(None);
    }
    let mut name = vec![0_u16; characters as usize];
    // SAFETY: the buffer holds `characters` UTF-16 units, as the size query said.
    let copied = unsafe {
        GetRawInputDeviceInfoW(
            handle,
            RIDI_DEVICENAME,
            name.as_mut_ptr().cast(),
            &mut characters,
        )
    };
    if copied == u32::MAX {
        // SAFETY: reads this thread's error of the call above.
        return Err(unsafe { GetLastError() });
    }
    let end = name
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(name.len());
    Ok(Some(String::from_utf16_lossy(&name[..end])))
}

/// `QueryPerformanceCounter`, managed's `Stopwatch.GetTimestamp`.
pub(super) fn observed_now() -> i64 {
    let mut ticks = 0_i64;
    // SAFETY: the system writes one `i64`; the call cannot fail on a supported Windows.
    unsafe { QueryPerformanceCounter(&mut ticks) };
    ticks
}
