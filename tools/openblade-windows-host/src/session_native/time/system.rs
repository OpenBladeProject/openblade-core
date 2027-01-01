//! The clock of the files the Agent writes.
#![allow(unsafe_code)]

use windows_sys::Win32::{
    Foundation::FILETIME, System::SystemInformation::GetSystemTimePreciseAsFileTime,
};

use super::Ticks;

/// The current UTC time.
pub(in crate::session_native) fn now() -> Ticks {
    let mut time = FILETIME::default();
    // SAFETY: a writable FILETIME.
    unsafe { GetSystemTimePreciseAsFileTime(&mut time) };
    Ticks::from_filetime((u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime))
        .unwrap_or_default()
}
