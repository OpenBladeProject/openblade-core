//! The clock and the boot identity the ownership journals record.
#![allow(unsafe_code)]

use windows_sys::{
    Wdk::System::SystemInformation::NtQuerySystemInformation,
    Win32::{Foundation::FILETIME, System::SystemInformation::GetSystemTimePreciseAsFileTime},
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

/// `SYSTEM_TIMEOFDAY_INFORMATION`.
#[repr(C)]
#[derive(Default)]
struct TimeOfDay {
    boot_time: i64,
    current_time: i64,
    time_zone_bias: i64,
    time_zone_id: u32,
    reserved: u32,
    boot_time_bias: u64,
    sleep_time_bias: u64,
}

/// `SystemTimeOfDayInformation`.
const TIME_OF_DAY: i32 = 3;

/// The boot time in managed's boot identity form: WMI `LastBootUpTime`, which
/// carries microseconds, converted to UTC and written as round-trip text.
/// Windows keeps it stable within a boot, but a clock change moves it, as it
/// moves managed's.
pub(in crate::session_native) fn boot_identity() -> Option<String> {
    let mut information = TimeOfDay::default();
    let mut length = 0;
    // SAFETY: the buffer is a writable SYSTEM_TIMEOFDAY_INFORMATION of the
    // stated size.
    let status = unsafe {
        NtQuerySystemInformation(
            TIME_OF_DAY,
            (&mut information as *mut TimeOfDay).cast(),
            size_of::<TimeOfDay>() as u32,
            &mut length,
        )
    };
    if status < 0 || information.boot_time <= 0 {
        return None;
    }
    let ticks = Ticks::from_filetime(information.boot_time as u64)?;
    Some(Ticks(ticks.0 - ticks.0 % 10).round_trip_text())
}
