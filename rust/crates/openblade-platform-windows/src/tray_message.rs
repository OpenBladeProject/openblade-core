//! A registered window message the current user's Session Agent broadcasts to
//! the Tray, as managed `WindowsTrayBrightnessOsdNotifier` and
//! `WindowsTrayPerformanceShortcutNotificationSink` do:
//! `RegisterWindowMessageW` once, then
//! `PostMessageW(HWND_BROADCAST, message, wParam, 0)` for each signal.
//!
//! The caller names the message and encodes `wParam`; nothing here decides
//! when to post. A post is a current-user window message only: it reaches the
//! top-level windows of this desktop and carries no laptop command.
#![allow(unsafe_code)]

use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, GetLastError},
    UI::WindowsAndMessaging::{HWND_BROADCAST, PostMessageW, RegisterWindowMessageW},
};

/// One registered message. Registration is per session and lives as long as
/// the session; there is nothing to release.
#[derive(Debug)]
pub struct TrayMessage {
    message: u32,
}

impl TrayMessage {
    /// Register `name`. The error is the Win32 error code; a name holding a
    /// NUL is refused with `ERROR_INVALID_PARAMETER` before any call.
    pub fn register(name: &str) -> Result<Self, u32> {
        if name.is_empty() || name.contains('\0') {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: the name is NUL-terminated and outlives the call.
        let message = unsafe { RegisterWindowMessageW(name.as_ptr()) };
        if message == 0 {
            // SAFETY: reads this thread's last error after the failed call.
            return Err(unsafe { GetLastError() });
        }
        Ok(Self { message })
    }

    /// The registered message, 0xC000 through 0xFFFF.
    pub fn message(&self) -> u32 {
        self.message
    }

    /// Post `value` as `wParam` with a zero `lParam`. Posting never waits for
    /// a receiver. The error is the Win32 error code.
    pub fn post(&self, value: usize) -> Result<(), u32> {
        // SAFETY: a broadcast post passes only integers and keeps no pointer.
        if unsafe { PostMessageW(HWND_BROADCAST, self.message, value, 0) } == 0 {
            // SAFETY: reads this thread's last error after the failed call.
            return Err(unsafe { GetLastError() });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Registration only: no test posts a broadcast.
    #[test]
    fn a_name_registers_one_message_per_session() {
        let name = "OpenBlade.Tests.TrayMessage.Registration";
        let first = TrayMessage::register(name).unwrap();
        let again = TrayMessage::register(name).unwrap();
        assert_eq!(first.message(), again.message());
        assert!((0xC000..=0xFFFF).contains(&first.message()));
        let other = TrayMessage::register("OpenBlade.Tests.TrayMessage.Other").unwrap();
        assert_ne!(first.message(), other.message());
    }

    #[test]
    fn an_empty_or_nul_name_is_refused_before_registration() {
        for name in ["", "OpenBlade\0Tests"] {
            assert_eq!(
                TrayMessage::register(name).unwrap_err(),
                ERROR_INVALID_PARAMETER
            );
        }
    }
}
