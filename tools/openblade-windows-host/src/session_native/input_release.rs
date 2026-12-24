//! Whether Windows reports every key and button up, and A/D under the user's
//! layout, on the desktop that has the user's input (managed
//! `SnapTapDriverLoop.AllReleased`). The Razer-driver backend reads it before
//! it hooks, and the function row before it settles what an earlier run left. It
//! reads only.
#![allow(unsafe_code)]

use openblade_platform_windows::snap_tap::{pair_released, virtual_keys_released};

/// Managed `AllReleased`: the first aggregate enable can run RzCommon's
/// pressed-key hand-off, so it needs an idle keyboard and this desktop.
/// Another desktop reports every key up, so the desktop is read before and
/// after the scan.
pub(crate) fn all_released(
    key_state: impl Fn(i32) -> i16,
    input_desktop: impl Fn() -> bool,
    ad_released: impl FnOnce() -> bool,
) -> bool {
    input_desktop() && virtual_keys_released(key_state) && input_desktop() && ad_released()
}

/// A/D are up under the focused window's layout, or this thread's.
pub(crate) fn layout_released(
    window_layout: usize,
    thread_layout: impl FnOnce() -> usize,
    map_scan: impl Fn(u32, usize) -> u32,
    key_state: impl Fn(i32) -> i16,
) -> bool {
    let layout = if window_layout == 0 {
        thread_layout()
    } else {
        window_layout
    };
    layout != 0 && pair_released(|scan| map_scan(scan, layout), key_state)
}

/// The desktop reads `all_released` needs outside a worker run.
pub(crate) trait Desktop {
    fn foreground(&self) -> usize;
    fn window_layout(&self, window: usize) -> usize;
    fn thread_layout(&self) -> usize;
    fn map_scan(&self, scan: u32, layout: usize) -> u32;
    fn key_state(&self, key: i32) -> i16;
    fn receives_input(&self) -> bool;
}

/// Managed `SnapTapDriverLoop.AllReleased` outside a worker run: the same
/// reads a driver worker makes, this desktop before and after.
pub(crate) fn desktop_released(desktop: &impl Desktop) -> bool {
    all_released(
        |key| desktop.key_state(key),
        || desktop.receives_input(),
        || {
            layout_released(
                desktop.window_layout(desktop.foreground()),
                || desktop.thread_layout(),
                |scan, layout| desktop.map_scan(scan, layout),
                |key| desktop.key_state(key),
            )
        },
    )
}

// Only the roles that run it build the key reads.
#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-driver-v1"
))]
pub(crate) mod windows {
    use std::ptr::null_mut;

    use openblade_platform_windows::key_input::desktop_receives_input;
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, GetKeyboardLayout, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW,
            },
            WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
        },
    };

    use super::Desktop;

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

        fn receives_input(&self) -> bool {
            desktop_receives_input()
        }
    }
}
