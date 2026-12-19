//! The Windows machines of the Razer-driver helper and worker: the desktop
//! reads, the admitted device files, the mutation gate, and the worker's own
//! Raw Input delivery sink with the integrity reads it filters targets by.
//! Each delegates its decisions to the tested layers (`device`,
//! `worker::desktop_released`, the platform `delivery::Monitor`); no test
//! builds them.
#![allow(unsafe_code)]

use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};

use openblade_domain::function_row::Device;
use openblade_platform_windows::snap_tap::driver::{
    delivery::{Feed, Integrity, Message, Monitor, Sink},
    native::{MutationGate, NativeIo},
    protocol::Purpose,
    transport::Transport,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND, LPARAM},
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
        TOKEN_QUERY, TokenIntegrityLevel,
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        StationsAndDesktops::{GetThreadDesktop, GetUserObjectInformationW, UOI_IO},
        Threading::{
            GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
    UI::{
        Input::{
            GetRawInputData, HRAWINPUT,
            KeyboardAndMouse::{
                GetAsyncKeyState, GetKeyboardLayout, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW,
            },
            RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE,
            RIM_TYPEKEYBOARD, RegisterRawInputDevices,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
            GetWindowThreadProcessId, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW, RegisterClassExW,
            SPI_GETKEYBOARDSPEED, SystemParametersInfoW, UnregisterClassW, WM_INPUT, WNDCLASSEXW,
        },
    },
};

use super::{
    admission::{Admission, Endpoint, Failure as AdmissionFailure},
    device, process,
    supervisor::run,
    supplier::WindowsSupplier,
    worker::{self, Bracket, Desktop, Unavailable},
};
use crate::session_native::{
    snap_tap::system::active_console,
    time::{self, Ticks},
};

/// The desktop reads managed `SnapTapDriverLoop` makes.
pub(crate) struct WindowsDesktop;

impl Desktop for WindowsDesktop {
    fn foreground(&self) -> usize {
        // SAFETY: no arguments; the window is only passed back to USER32.
        unsafe { GetForegroundWindow() as usize }
    }

    fn window_layout(&self, window: usize) -> usize {
        if window == 0 {
            return 0;
        }
        // SAFETY: a window handle, possibly gone, which yields thread zero.
        let thread = unsafe { GetWindowThreadProcessId(window as HWND, null_mut()) };
        if thread == 0 {
            return 0;
        }
        // SAFETY: any thread id.
        unsafe { GetKeyboardLayout(thread) as usize }
    }

    fn thread_layout(&self) -> usize {
        // SAFETY: zero is this thread.
        unsafe { GetKeyboardLayout(0) as usize }
    }

    fn map_scan(&self, scan: u32, layout: usize) -> u32 {
        // SAFETY: an invalid layout maps to zero.
        unsafe { MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK_EX, layout as _) }
    }

    fn key_state(&self, key: i32) -> i16 {
        // SAFETY: any virtual-key code; read only.
        unsafe { GetAsyncKeyState(key) }
    }

    /// Managed `WindowsInputDesktop.ReceivesInput`: this thread's own desktop
    /// receives the input. Fails closed.
    fn receives_input(&self) -> bool {
        // SAFETY: this thread's desktop handle, which is not opened and so
        // not closed.
        let desktop = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
        if desktop.is_null() {
            return false;
        }
        let mut receiving = 0i32;
        let mut needed = 0u32;
        // SAFETY: a writable BOOL of the stated size.
        (unsafe {
            GetUserObjectInformationW(
                desktop,
                UOI_IO,
                (&raw mut receiving).cast(),
                size_of::<i32>() as u32,
                &mut needed,
            )
        }) != 0
            && receiving != 0
    }
}

fn endpoint() -> Result<Endpoint, AdmissionFailure> {
    Admission::new(WindowsSupplier).endpoint()
}

/// The supervisor's machine.
pub(crate) struct SupervisorMachine;

impl run::Machine for SupervisorMachine {
    type Guardian = Transport<NativeIo>;
    type Gate = MutationGate;

    fn endpoint(&mut self) -> Result<Endpoint, AdmissionFailure> {
        endpoint()
    }

    fn guardian(
        &mut self,
        endpoint: &Endpoint,
        purpose: Purpose,
    ) -> Result<Self::Guardian, Unavailable> {
        device::guardian(WindowsSupplier, endpoint, purpose, NativeIo::open)
    }

    fn enter_gate(&mut self) -> Result<MutationGate, ()> {
        MutationGate::enter().map_err(|_| ())
    }

    fn boot_identity(&mut self) -> Option<String> {
        time::boot_identity()
    }

    fn is_live_since(&mut self, process_id: i32, not_after: Ticks) -> bool {
        process::is_live_since(process_id, not_after)
    }

    fn all_released(&mut self) -> bool {
        worker::desktop_released(&WindowsDesktop)
    }

    fn active_console(&mut self) -> bool {
        active_console()
    }
}

/// Whether the Agent's coordinator launches this worker with the function
/// row (`coordinator::transfer_gate`). Not yet: the worker builds its
/// context (`row`) over the Agent's relay, but the RZ09-0484's admission
/// and Fn source are not ported and the product switch is not made
/// (`docs/windows-native-agent-snap-tap.md`, driver slice 7). Until then a
/// function-row launch waits, so the row's uncertain exit never holds it in
/// recovery.
pub(crate) const ROW_CONTEXT: bool = false;

#[cfg(not(feature = "agent-function-row-v1"))]
mod no_row {
    use openblade_domain::function_row::{Actions, Device, Event, PrimaryMode};
    use openblade_platform_windows::snap_tap::driver::delivery::Feed;

    use super::super::worker::{FunctionRow, Rejected};

    /// A build without the function row runs no context.
    pub(crate) enum NoRow {}

    impl FunctionRow for NoRow {
        fn failed(&self) -> bool {
            match *self {}
        }
        fn ready(&self) -> bool {
            match *self {}
        }
        fn function_key(&self) -> Option<bool> {
            match *self {}
        }
        fn function_key_known(&self) -> bool {
            match *self {}
        }
        fn device(&self) -> Option<Device> {
            match *self {}
        }
        fn primary_mode(&self) -> Option<PrimaryMode> {
            match *self {}
        }
        fn driver_mode_allows(&self) -> bool {
            match *self {}
        }
        fn performable(&self) -> Actions {
            match *self {}
        }
        fn take_delivery_feed(&mut self) -> Option<Feed> {
            match *self {}
        }
        fn publish(&mut self, _event: Event) -> Result<(), Rejected> {
            match *self {}
        }
        fn reset(&mut self) {
            match *self {}
        }
        fn stop(&mut self) -> bool {
            match *self {}
        }
        fn stop_completed(&self) -> bool {
            match *self {}
        }
        fn describe_failure(&self) -> Option<String> {
            match *self {}
        }
        fn describe_stop_failure(&self) -> String {
            match *self {}
        }
    }
}
#[cfg(not(feature = "agent-function-row-v1"))]
use no_row::NoRow;

/// The worker's machine.
pub(crate) struct WorkerMachine {
    /// The supervisor whose Agent the function row's relay connects to.
    #[cfg(feature = "agent-function-row-v1")]
    supervisor: process::Process,
}

impl WorkerMachine {
    /// The machine of the worker of `supervisor`.
    pub(crate) fn new(supervisor: u32) -> std::io::Result<Self> {
        #[cfg(not(feature = "agent-function-row-v1"))]
        let _ = supervisor;
        Ok(Self {
            #[cfg(feature = "agent-function-row-v1")]
            supervisor: process::Process::open(supervisor)?,
        })
    }
}

impl worker::Machine for WorkerMachine {
    type Io = NativeIo;
    type Gate = MutationGate;
    #[cfg(not(feature = "agent-function-row-v1"))]
    type Row = NoRow;
    #[cfg(feature = "agent-function-row-v1")]
    type Row = super::row::windows::WindowsRow;
    type Delivery = Monitor<WindowsIntegrity, RawInputSink>;

    fn endpoint(&mut self) -> Result<Endpoint, AdmissionFailure> {
        endpoint()
    }

    #[cfg(not(feature = "agent-function-row-v1"))]
    fn function_row(&mut self, _device: Device) -> Result<NoRow, Unavailable> {
        Err(Unavailable { native_error: None })
    }

    /// Managed `new FunctionRowDriverContext(profile)`.
    #[cfg(feature = "agent-function-row-v1")]
    fn function_row(&mut self, device: Device) -> Result<Self::Row, Unavailable> {
        super::row::windows::context(&self.supervisor, device)
    }

    fn open(&mut self, endpoint: &Endpoint, bracket: Bracket) -> Result<NativeIo, Unavailable> {
        device::open(WindowsSupplier, endpoint, bracket, NativeIo::open)
    }

    fn keyboard_speed(&mut self) -> Option<u32> {
        let mut speed = 0u32;
        // SAFETY: SPI_GETKEYBOARDSPEED writes a UINT to this pointer.
        (unsafe { SystemParametersInfoW(SPI_GETKEYBOARDSPEED, 0, (&raw mut speed).cast(), 0) } != 0)
            .then_some(speed)
    }

    fn delivery(&mut self, feed: Option<Feed>) -> Result<Self::Delivery, Unavailable> {
        let own = integrity(
            // SAFETY: the current-process pseudohandle, never closed.
            unsafe { GetCurrentProcess() },
        )
        .ok_or(Unavailable { native_error: None })?;
        Ok(match feed {
            Some(feed) => Monitor::shared(WindowsIntegrity, own, feed),
            None => Monitor::own(WindowsIntegrity, own, RawInputSink::register()?),
        })
    }

    fn enter_gate(&mut self) -> Result<MutationGate, ()> {
        MutationGate::enter().map_err(|_| ())
    }

    fn sleep(&mut self, milliseconds: u32) {
        std::thread::sleep(std::time::Duration::from_millis(milliseconds.into()));
    }

    fn foreground(&self) -> usize {
        WindowsDesktop.foreground()
    }

    fn window_layout(&self, window: usize) -> usize {
        WindowsDesktop.window_layout(window)
    }

    fn thread_layout(&self) -> usize {
        WindowsDesktop.thread_layout()
    }

    fn map_scan(&self, scan: u32, layout: usize) -> u32 {
        WindowsDesktop.map_scan(scan, layout)
    }

    fn key_state(&self, key: i32) -> i16 {
        WindowsDesktop.key_state(key)
    }

    fn receives_input(&self) -> bool {
        WindowsDesktop.receives_input()
    }
}

/// The mandatory integrity RID of `process`'s token.
fn integrity(process: HANDLE) -> Option<u32> {
    let mut token: HANDLE = null_mut();
    // SAFETY: a process handle with query access and a writable slot.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    // SAFETY: OpenProcessToken returned an owned handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut buffer = [0u64; 16];
    let mut length = 0u32;
    // SAFETY: an aligned writable buffer of the stated size.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut length,
        )
    } == 0
    {
        return None;
    }
    // SAFETY: the call wrote a TOKEN_MANDATORY_LABEL and its SID into the
    // buffer, which outlives these reads.
    unsafe {
        let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let sid = label.Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        if count == 0 {
            return None;
        }
        Some(*GetSidSubAuthority(sid, u32::from(count) - 1))
    }
}

/// The integrity of the process that owns a window.
pub(crate) struct WindowsIntegrity;

impl Integrity for WindowsIntegrity {
    fn of_window(&mut self, window: usize) -> Option<u32> {
        let mut id = 0u32;
        // SAFETY: a window handle, possibly gone, and a writable slot.
        if unsafe { GetWindowThreadProcessId(window as HWND, &mut id) } == 0 || id == 0 {
            return None;
        }
        // SAFETY: query access only, no inheritance.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
        if process.is_null() {
            return None;
        }
        // SAFETY: OpenProcess returned an owned handle.
        let process = unsafe { OwnedHandle::from_raw_handle(process) };
        integrity(process.as_raw_handle())
    }
}

/// Managed `SnapTapDeliveryMonitor`'s own keyboard sink: a message-only
/// window registered for keyboard Raw Input in the background. Create,
/// pump and drop it on the worker's input thread.
pub(crate) struct RawInputSink {
    class: Vec<u16>,
    window: HWND,
    registered: bool,
}

const KEYBOARD_PAGE: u16 = 0x01;
const KEYBOARD_USAGE: u16 = 0x06;

impl RawInputSink {
    fn register() -> Result<Self, Unavailable> {
        let error = || Unavailable {
            native_error: Some(std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32),
        };
        let class: Vec<u16> = format!("OpenBlade.SnapTapDelivery.{}", std::process::id())
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: this module's own handle.
        let module = unsafe { GetModuleHandleW(null()) };
        let description = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: module,
            lpszClassName: class.as_ptr(),
            ..WNDCLASSEXW::default()
        };
        // SAFETY: the description and its class name outlive the call.
        if unsafe { RegisterClassExW(&description) } == 0 {
            return Err(error());
        }
        let mut sink = Self {
            class,
            window: null_mut(),
            registered: false,
        };
        // SAFETY: a registered class, a message-only parent and no data.
        sink.window = unsafe {
            CreateWindowExW(
                0,
                sink.class.as_ptr(),
                [0u16].as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                module,
                null(),
            )
        };
        if sink.window.is_null() {
            return Err(error());
        }
        let device = RAWINPUTDEVICE {
            usUsagePage: KEYBOARD_PAGE,
            usUsage: KEYBOARD_USAGE,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: sink.window,
        };
        // SAFETY: one device of the stated size.
        if unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) } == 0 {
            return Err(error());
        }
        sink.registered = true;
        Ok(sink)
    }
}

impl Sink for RawInputSink {
    fn next(&mut self) -> Option<Message> {
        let mut message = MSG::default();
        // SAFETY: a writable MSG; any window of this thread.
        if unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } == 0 {
            return None;
        }
        if message.message != WM_INPUT || message.hwnd != self.window {
            // SAFETY: a message this thread just removed.
            unsafe { DispatchMessageW(&message) };
            return Some(Message::Other);
        }
        let report = read_keyboard(message.lParam);
        // Raw Input needs default processing to release the input handle.
        // SAFETY: the message's own window and arguments.
        unsafe {
            DefWindowProcW(
                message.hwnd,
                message.message,
                message.wParam,
                message.lParam,
            )
        };
        Some(report.unwrap_or(Message::Other))
    }
}

fn read_keyboard(packet: LPARAM) -> Option<Message> {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: a writable RAWINPUT of `size` bytes.
    let read = unsafe {
        GetRawInputData(
            packet as HRAWINPUT,
            RID_INPUT,
            (&raw mut input).cast(),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX
        || (read as usize) < size_of::<RAWINPUTHEADER>() + size_of_keyboard()
        || input.header.dwType != RIM_TYPEKEYBOARD
    {
        return None;
    }
    // SAFETY: a keyboard report fills the keyboard member.
    let keyboard = unsafe { input.data.keyboard };
    Some(Message::Keyboard {
        make_code: keyboard.MakeCode,
        flags: keyboard.Flags,
        // SendInput events, OpenBlade's own media keys included, carry no
        // device.
        device: !input.header.hDevice.is_null(),
    })
}

fn size_of_keyboard() -> usize {
    size_of::<windows_sys::Win32::UI::Input::RAWKEYBOARD>()
}

impl Drop for RawInputSink {
    fn drop(&mut self) {
        // SAFETY: this sink's own registration, window and class.
        unsafe {
            if self.registered {
                let device = RAWINPUTDEVICE {
                    usUsagePage: KEYBOARD_PAGE,
                    usUsage: KEYBOARD_USAGE,
                    dwFlags: RIDEV_REMOVE,
                    hwndTarget: null_mut(),
                };
                RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32);
            }
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
            UnregisterClassW(self.class.as_ptr(), GetModuleHandleW(null()));
        }
    }
}
