//! The Windows source of the user's idle time (managed
//! `WindowsUserIdleTimeSource`), which belongs to the signed-in user's
//! session: this role runs in the Agent and not in the Service (AGENTS.md
//! architecture rule 2). The display state comes from `session_display`.
#![allow(unsafe_code)]
use std::{io, time::Duration};

use windows_sys::Win32::{
    System::SystemInformation::GetTickCount64,
    UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
};

/// Managed `Environment.TickCount64` truncated to the 32 bits
/// `GetLastInputInfo` reports: the time since the last input, across the
/// 49.7-day wrap of the counter.
pub(super) fn elapsed(now_tick: u32, last_input_tick: u32) -> Duration {
    Duration::from_millis(u64::from(now_tick.wrapping_sub(last_input_tick)))
}

/// The time since the user's last input in this session (managed
/// `GetIdleTime`). A failure carries the Win32 error.
pub(super) fn idle_time() -> io::Result<Duration> {
    let mut input = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `input` is an owned LASTINPUTINFO with its size set.
    if unsafe { GetLastInputInfo(&mut input) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: GetTickCount64 takes no arguments and has no preconditions.
    let now = unsafe { GetTickCount64() } as u32;
    Ok(elapsed(now, input.dwTime))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_since_input_survives_the_tick_counter_wrapping() {
        assert_eq!(elapsed(10_000, 4_000), Duration::from_millis(6_000));
        assert_eq!(elapsed(5, u32::MAX - 4), Duration::from_millis(10));
        assert_eq!(elapsed(7, 7), Duration::ZERO);
    }
}
