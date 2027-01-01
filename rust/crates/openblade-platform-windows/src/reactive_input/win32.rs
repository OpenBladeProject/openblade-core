//! The Win32 calls of the keyboard input sink: a message-only window, its Raw
//! Input registration and its message loop. Everything here runs on the worker
//! thread that created the window, which owns it until `Window::close`.
//!
//! The window procedure only reads: a `WM_INPUT` packet is copied out and
//! handed to the dispatcher, the system's own handling still runs for it
//! (`DefWindowProcW`), and no key is ever consumed. It never unwinds into
//! Windows. A panic in the dispatcher is caught there and ends the loop.
#![allow(unsafe_code)]

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    mem::size_of,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

use windows_sys::Win32::{
    Foundation::{GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW,
        Performance::QueryPerformanceCounter,
        Power::{RegisterSuspendResumeNotification, UnregisterSuspendResumeNotification},
        RemoteDesktop::{WTSRegisterSessionNotification, WTSUnRegisterSessionNotification},
        Threading::GetCurrentProcessId,
    },
    UI::{
        Input::{
            GetRawInputData, GetRawInputDeviceInfoW, HRAWINPUT, RAWHID, RAWINPUT, RAWINPUTDEVICE,
            RAWINPUTHEADER, RAWKEYBOARD, RID_HEADER, RID_INPUT, RIDEV_DEVNOTIFY, RIDEV_INPUTSINK,
            RIDEV_PAGEONLY, RIDEV_REMOVE, RIDI_DEVICENAME, RIM_TYPEHID, RIM_TYPEKEYBOARD,
            RegisterRawInputDevices,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageTime,
            GetMessageW, GetQueueStatus, HWND_MESSAGE, MSG, PostMessageW, PostQuitMessage,
            QS_RAWINPUT, RegisterClassExW, TranslateMessage, UnregisterClassW, WM_APP, WM_CLOSE,
            WM_INPUT, WM_INPUT_DEVICE_CHANGE, WM_POWERBROADCAST, WNDCLASSEXW,
        },
    },
};

use super::{Code, Device, Input, Post, Poster, Registrar, Report, Win32};

/// `HID_USAGE_PAGE_GENERIC` and `HID_USAGE_GENERIC_KEYBOARD`: only keyboards
/// are registered, not the whole generic desktop page.
const USAGE_PAGE: u16 = 0x01;
const USAGE_KEYBOARD: u16 = 0x06;
/// `HID_USAGE_PAGE_CONSUMER`. With the generic desktop page, registered whole,
/// it carries the Razer Fn-layer collections (managed registers the same two
/// pages).
const USAGE_PAGE_CONSUMER: u16 = 0x0C;
/// Managed `MaximumRawInputBytes`: no packet is read beyond it.
const MAX_PACKET_BYTES: u32 = 64 * 1024;
/// Managed refuses a device name longer than this.
const MAX_NAME_CHARACTERS: u32 = 4096;
/// `ERROR_INTERNAL_ERROR`, for a loop that ended because a callback panicked.
const PANICKED: u32 = 1359;
/// `ERROR_INVALID_DATA`, for a name query that answered nothing usable.
const INVALID_DATA: u32 = 13;
/// `WM_WTSSESSION_CHANGE`.
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
/// `NOTIFY_FOR_THIS_SESSION` and `DEVICE_NOTIFY_WINDOW_HANDLE`.
const NOTIFY_FOR_THIS_SESSION: u32 = 0;
const DEVICE_NOTIFY_WINDOW_HANDLE: u32 = 0;

/// A session change that moves the keyboard to or from another desktop:
/// console connect and disconnect, remote connect and disconnect, lock and
/// unlock.
fn session_change(code: WPARAM) -> bool {
    matches!(code, 1..=4 | 7 | 8)
}

/// `PBT_APMRESUMEAUTOMATIC` and `PBT_APMRESUMESUSPEND`.
fn resumed(code: WPARAM) -> bool {
    matches!(code, 0x12 | 7)
}

/// Makes each window class name its own.
static SEQUENCE: AtomicU32 = AtomicU32::new(0);

thread_local! {
    /// A thin pointer to the `&mut dyn FnMut(Input)` of the loop that is
    /// dispatching, set only around `DispatchMessageW` on this thread. It is
    /// taken out while the callback runs, so it can never be reached twice.
    static ROUTE: Cell<*mut c_void> = const { Cell::new(null_mut()) };
    /// A callback panicked: the loop must end.
    static FAULTED: Cell<bool> = const { Cell::new(false) };
    /// Whether any subscriber wants Raw HID packets, for the loop that is
    /// pumping on this thread. Unset, no packet is read as HID.
    static HID_WANTED: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
    /// The bytes of the HID packet being read, kept between packets. Eight-byte
    /// words, so the packet is aligned as `RAWINPUT` is.
    static PACKET: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// The user32 calls of one sink window.
pub(super) struct Native {
    module: HANDLE,
    /// The class name, which the window class and the window refer to.
    class: Vec<u16>,
    hid_wanted: Arc<AtomicBool>,
    /// The resume notification of the window, when Windows gave one.
    power: Option<isize>,
    /// The window is registered for session notifications.
    session: bool,
}

impl Native {
    pub(super) fn new(hid_wanted: Arc<AtomicBool>) -> Self {
        Self {
            module: null_mut(),
            class: Vec::new(),
            hid_wanted,
            power: None,
            session: false,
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
        // A lock, an unlock, a console switch and a resume lose key state, so
        // the window asks to hear them. They are an improvement, not a need:
        // a refusal leaves the sink as it was.
        // SAFETY: the window was just created by this thread.
        unsafe {
            self.session = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) != 0;
            let power = RegisterSuspendResumeNotification(window, DEVICE_NOTIFY_WINDOW_HANDLE);
            self.power = (power != 0).then_some(power);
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
        HID_WANTED.replace(Some(Arc::clone(&self.hid_wanted)));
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
            // Managed `ObserveKeyboardInputCaughtUp`: the high word holds the
            // input types still queued for this thread.
            // SAFETY: reads this thread's own queue.
            if (unsafe { GetQueueStatus(QS_RAWINPUT) } >> 16) & QS_RAWINPUT == 0 {
                // The dispatcher catches a subscriber's panic itself.
                if catch_unwind(AssertUnwindSafe(|| deliver(Input::CaughtUp))).is_err() {
                    return Err(PANICKED);
                }
            }
        }
    }

    fn remove_input(&mut self, hid: bool) {
        // A registration is removed with no target window.
        let keyboard = RAWINPUTDEVICE {
            usUsagePage: USAGE_PAGE,
            usUsage: USAGE_KEYBOARD,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: null_mut(),
        };
        let pages = [USAGE_PAGE, USAGE_PAGE_CONSUMER].map(|page| RAWINPUTDEVICE {
            usUsagePage: page,
            usUsage: 0,
            dwFlags: RIDEV_REMOVE | RIDEV_PAGEONLY,
            hwndTarget: null_mut(),
        });
        let devices = [keyboard, pages[0], pages[1]];
        let count = if hid { devices.len() } else { 1 };
        // SAFETY: live descriptors of the stated size. A failure leaves
        // nothing to retry: the registration dies with the window.
        unsafe {
            RegisterRawInputDevices(
                devices.as_ptr(),
                count as u32,
                size_of::<RAWINPUTDEVICE>() as u32,
            )
        };
    }

    fn destroy_window(&mut self, window: isize) {
        // SAFETY: the registrations were made for this window by this thread.
        unsafe {
            if let Some(power) = self.power.take() {
                UnregisterSuspendResumeNotification(power);
            }
            if std::mem::take(&mut self.session) {
                WTSUnRegisterSessionNotification(window as HWND);
            }
        }
        // SAFETY: on the thread that created the window, once.
        unsafe { DestroyWindow(window as HWND) };
    }

    fn unregister_class(&mut self) {
        // SAFETY: the name and module are the ones the class was registered with.
        unsafe { UnregisterClassW(self.class.as_ptr(), self.module) };
    }

    fn poster(&self) -> Poster {
        Arc::new(|window, post| {
            let message = match post {
                Post::Close => WM_CLOSE,
                Post::Registrations => WM_APP,
            };
            // SAFETY: plain call with value arguments. A post after the window is
            // destroyed fails and is ignored; reaching a recycled handle is
            // theoretical and only wakes a loop for nothing.
            unsafe { PostMessageW(window as HWND, message, 0, 0) };
        })
    }

    fn hid_registrar(&self) -> Registrar {
        Arc::new(|window, add| {
            // Managed's two page-only registrations, to the same window as the
            // keyboard. Adding replaces nothing; removing touches the two page
            // entries and never the keyboard registration, which other
            // subscribers still use.
            let devices = [USAGE_PAGE, USAGE_PAGE_CONSUMER].map(|page| RAWINPUTDEVICE {
                usUsagePage: page,
                usUsage: 0,
                dwFlags: if add {
                    RIDEV_INPUTSINK | RIDEV_DEVNOTIFY | RIDEV_PAGEONLY
                } else {
                    RIDEV_REMOVE | RIDEV_PAGEONLY
                },
                hwndTarget: if add { window as HWND } else { null_mut() },
            });
            // SAFETY: live descriptors of the stated size; the window exists
            // while its sink takes subscribers, which is the only time this is
            // called.
            let registered = unsafe {
                RegisterRawInputDevices(
                    devices.as_ptr(),
                    devices.len() as u32,
                    size_of::<RAWINPUTDEVICE>() as u32,
                )
            };
            if registered == 0 {
                // SAFETY: reads this thread's error of the call above.
                return Err(unsafe { GetLastError() });
            }
            Ok(())
        })
    }
}

/// Takes the callback out of reach when the pump ends, on every way out.
struct Unrouted;

impl Drop for Unrouted {
    fn drop(&mut self) {
        ROUTE.set(null_mut());
        HID_WANTED.replace(None);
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
            let hid_wanted = HID_WANTED.with_borrow(|wanted| {
                wanted
                    .as_ref()
                    .is_some_and(|wanted| wanted.load(Ordering::Acquire))
            });
            // SAFETY: reads the time of the message being handled.
            let time = unsafe { GetMessageTime() } as u32;
            read_packet(lparam as HRAWINPUT, hid_wanted, time, deliver);
            false
        }
        WM_INPUT_DEVICE_CHANGE => {
            deliver(Input::DeviceChange(lparam as Device));
            false
        }
        WM_APP => {
            deliver(Input::Registrations);
            true
        }
        WM_WTSSESSION_CHANGE if session_change(wparam) => {
            deliver(Input::Session);
            false
        }
        WM_POWERBROADCAST if resumed(wparam) => {
            deliver(Input::Session);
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

/// What one `WM_INPUT` packet delivers: its keyboard key, or each report of
/// its HID packet when somebody wants them. A packet that cannot be read, or
/// is malformed, is a `Lost` for anyone who tracks HID state, because it may
/// have hidden a transition. Mouse packets, and HID packets nobody wants, are
/// not read beyond their header.
fn read_packet(packet: HRAWINPUT, hid_wanted: bool, time: u32, mut emit: impl FnMut(Input)) {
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
    if read == u32::MAX || read < header_size {
        if hid_wanted {
            emit(Input::Lost { device: 0 });
        }
        return;
    }
    let device = header.hDevice as Device;
    let failed = match header.dwType {
        RIM_TYPEKEYBOARD => match read_key(packet, &header, time) {
            Some(key) => {
                emit(key);
                false
            }
            None => true,
        },
        RIM_TYPEHID => hid_wanted && !read_hid(packet, &header, &mut emit),
        _ => false,
    };
    if failed && hid_wanted {
        emit(Input::Lost { device });
    }
}

/// The keyboard packet of a `WM_INPUT` whose header was read, or `None` for a
/// packet that cannot be read.
fn read_key(packet: HRAWINPUT, header: &RAWINPUTHEADER, time: u32) -> Option<Input> {
    let header_size = size_of::<RAWINPUTHEADER>() as u32;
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
        virtual_key: keyboard.VKey,
        time,
    })
}

/// Emit each report of a HID packet whose header was read. Managed's checks:
/// a packet larger than [`MAX_PACKET_BYTES`], one with no report or an empty
/// one, or one shorter than its own sizes say, is malformed (`false`).
fn read_hid(packet: HRAWINPUT, header: &RAWINPUTHEADER, emit: &mut impl FnMut(Input)) -> bool {
    let header_size = size_of::<RAWINPUTHEADER>();
    let hid_header = size_of::<u32>() * 2;
    let total = header.dwSize as usize;
    if total < header_size + hid_header || total > MAX_PACKET_BYTES as usize {
        return false;
    }
    PACKET.with_borrow_mut(|words| {
        words.resize(total.div_ceil(size_of::<u64>()), 0);
        let mut size = total as u32;
        // SAFETY: the buffer holds at least `size` bytes, aligned for a
        // `RAWINPUT`; the system fills at most `size` of them.
        let read = unsafe {
            GetRawInputData(
                packet,
                RID_INPUT,
                words.as_mut_ptr().cast(),
                &mut size,
                header_size as u32,
            )
        };
        if read == u32::MAX || (read as usize) < header_size + hid_header {
            return false;
        }
        // SAFETY: at least a `RAWINPUTHEADER` and a `RAWHID` header were
        // copied (checked above), into a buffer aligned for both.
        let (report_size, count) = unsafe {
            let hid = words
                .as_ptr()
                .cast::<u8>()
                .add(header_size)
                .cast::<RAWHID>();
            ((*hid).dwSizeHid as usize, (*hid).dwCount as usize)
        };
        let Some(bytes) = report_size.checked_mul(count) else {
            return false;
        };
        if report_size == 0
            || count == 0
            || bytes > MAX_PACKET_BYTES as usize
            || header_size + hid_header + bytes > read as usize
        {
            return false;
        }
        // SAFETY: `read` bytes were copied and the reports lie within them.
        let reports = unsafe {
            std::slice::from_raw_parts(
                words.as_ptr().cast::<u8>().add(header_size + hid_header),
                bytes,
            )
        };
        for report in reports.chunks_exact(report_size) {
            emit(Input::Hid {
                device: header.hDevice as Device,
                report: Report::new(report),
            });
        }
        true
    })
}

/// The name of a Raw Input device, as managed `TryResolveInputDevice` reads
/// it. A handle of no device and a name that is too long are no keyboard of
/// ours (`Ok(None)`); a query Windows fails is an error, which is no evidence
/// about the device.
pub(crate) fn device_path(device: Device) -> Result<Option<String>, Code> {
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

/// The longest device name [`device_named`] reads. A Raw Input name is an
/// interface path well under it.
#[cfg(feature = "default-fn-layer")]
const NAMED_CHARACTERS: usize = 512;

/// Whether the device with this Raw Input `handle` is still there and its
/// name passes `test`, for a caller that may not allocate: one query into a
/// buffer on the stack. A handle of no device, a failed query, an empty name
/// and one longer than the buffer do not pass.
#[cfg(feature = "default-fn-layer")]
#[must_use]
pub fn device_named(handle: u64, test: impl FnOnce(&str) -> bool) -> bool {
    let Ok(device) = Device::try_from(handle) else {
        return false;
    };
    if device == 0 {
        return false;
    }
    let mut name = [0_u16; NAMED_CHARACTERS];
    let mut characters = NAMED_CHARACTERS as u32;
    // SAFETY: the buffer holds `characters` UTF-16 units; a longer name fails.
    let copied = unsafe {
        GetRawInputDeviceInfoW(
            device as HANDLE,
            RIDI_DEVICENAME,
            name.as_mut_ptr().cast(),
            &mut characters,
        )
    };
    copied != u32::MAX && copied as usize <= NAMED_CHARACTERS && test_name(&name, test)
}

/// `test` on the name up to its terminator. A unit outside ASCII, which no
/// hardware ID holds, reads as `?`.
#[cfg(feature = "default-fn-layer")]
fn test_name(name: &[u16; NAMED_CHARACTERS], test: impl FnOnce(&str) -> bool) -> bool {
    let mut text = [0_u8; NAMED_CHARACTERS];
    let mut length = 0;
    for (slot, unit) in text
        .iter_mut()
        .zip(name.iter().take_while(|unit| **unit != 0))
    {
        *slot = u8::try_from(*unit)
            .ok()
            .filter(u8::is_ascii)
            .unwrap_or(b'?');
        length += 1;
    }
    length != 0 && std::str::from_utf8(&text[..length]).is_ok_and(test)
}

#[cfg(all(test, feature = "default-fn-layer"))]
mod named_tests {
    use super::{NAMED_CHARACTERS, device_named, test_name};

    fn name(text: &str) -> [u16; NAMED_CHARACTERS] {
        let mut name = [0; NAMED_CHARACTERS];
        for (slot, unit) in name.iter_mut().zip(text.encode_utf16()) {
            *slot = unit;
        }
        name
    }

    #[test]
    fn a_name_is_read_up_to_its_terminator() {
        let path = r"\\?\HID#VID_1532&PID_02A0&MI_01&Col05#8&1#{guid}";
        assert!(test_name(&name(path), |read| read == path));
        assert!(!test_name(&name(path), |read| read.contains("02E0")));
        assert!(test_name(&name("a\u{0141}b"), |read| read == "a?b"));
        // A name that fills the buffer has no terminator left to find.
        let full = "x".repeat(NAMED_CHARACTERS);
        assert!(test_name(&name(&full), |read| read.len() == NAMED_CHARACTERS));
        assert!(!test_name(&name(""), |_| true));
    }

    #[test]
    fn a_handle_of_no_device_is_never_named() {
        assert!(!device_named(0, |_| true));
        // No device ever has this handle.
        assert!(!device_named(u64::MAX, |_| true));
    }
}

/// `QueryPerformanceCounter`, managed's `Stopwatch.GetTimestamp`.
pub(super) fn observed_now() -> i64 {
    let mut ticks = 0_i64;
    // SAFETY: the system writes one `i64`; the call cannot fail on a supported Windows.
    unsafe { QueryPerformanceCounter(&mut ticks) };
    ticks
}
