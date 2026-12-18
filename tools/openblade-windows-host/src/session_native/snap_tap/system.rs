//! Windows suppliers for the SnapTap role. Tests replace the machine and the
//! hook; only the file primitives run in tests.
#![allow(unsafe_code)]

use std::{
    fs, io,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};

use sha2::{Digest, Sha256};
use windows_sys::{
    Wdk::System::SystemInformation::NtQuerySystemInformation,
    Win32::{
        Foundation::{
            CloseHandle, ERROR_MORE_DATA, FILETIME, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
        },
        Storage::FileSystem::{FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ, ReplaceFileW},
        System::{
            Registry::{
                HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
                RRF_SUBKEY_WOW6464KEY, RegGetValueW,
            },
            RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId},
            SystemInformation::GetSystemTimePreciseAsFileTime,
            Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
        },
    },
};

use openblade_domain::ordinal_case::same_ordinal_ignoring_case;
use openblade_platform_windows::process_snapshot::visit_processes;

use super::{
    marker::Helper,
    preference,
    time::Ticks,
    worker::{Machine, Snapshot},
};
use crate::session_native::{
    driver_journal::{self, Journal},
    ui_preferences::MAXIMUM_BYTES,
};

/// `FileMode.CreateNew` with write-through; `share_read` is `FileShare.Read`,
/// otherwise `FileShare.None`.
pub(super) fn create_new(path: &Path, share_read: bool) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(if share_read { FILE_SHARE_READ } else { 0 })
        .custom_flags(FILE_FLAG_WRITE_THROUGH)
        .open(path)
}

/// Managed `File.Replace` over an existing file, else a move.
pub(super) fn replace(temporary: &Path, destination: &Path) -> io::Result<()> {
    if fs::symlink_metadata(destination).is_err() {
        return fs::rename(temporary, destination);
    }
    let destination = wide(destination.as_os_str());
    let temporary = wide(temporary.as_os_str());
    // SAFETY: both names are NUL-terminated; no backup, no reserved arguments.
    let replaced = unsafe {
        ReplaceFileW(
            destination.as_ptr(),
            temporary.as_ptr(),
            null(),
            0,
            null(),
            null(),
        )
    };
    if replaced == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn now() -> Ticks {
    let mut time = FILETIME::default();
    // SAFETY: a writable FILETIME.
    unsafe { GetSystemTimePreciseAsFileTime(&mut time) };
    Ticks::from_filetime(filetime(time)).unwrap_or_default()
}

fn filetime(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.encode_wide().chain([0]).collect()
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
fn boot_identity() -> Option<String> {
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

/// This process: the marker's helper is the Agent's worker lifetime.
fn helper(started_at: Ticks) -> Option<Helper> {
    let path = std::env::current_exe().ok()?;
    let hash = Sha256::digest(path.to_str()?.as_bytes());
    Some(Helper {
        process_id: std::process::id(),
        started_at,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        path_hash: hash.iter().map(|byte| format!("{byte:02X}")).collect(),
    })
}

/// Managed `HasActiveConsoleSession`.
fn active_console() -> bool {
    let mut session = 0;
    // SAFETY: this process's id and a writable session slot.
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } == 0 {
        return false;
    }
    // SAFETY: no arguments.
    let console = unsafe { WTSGetActiveConsoleSessionId() };
    session != 0 && session != u32::MAX && session == console
}

/// Managed `RegistryKey.GetValue(name, null, DoNotExpandEnvironmentNames)
/// as string` from the 64-bit view: a string value as stored, less its
/// terminating NUL; anything else, or no value, is empty, which no profile
/// matches.
fn machine_string(key: &str, name: &str) -> String {
    let key = wide(key.as_ref());
    let name = wide(name.as_ref());
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND | RRF_SUBKEY_WOW6464KEY;
    for _ in 0..2 {
        let mut bytes = 0;
        // SAFETY: NUL-terminated names; a null buffer asks for the size.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                flags,
                null_mut(),
                null_mut(),
                &mut bytes,
            )
        };
        if status != 0 || bytes > 64 * 1024 {
            return String::new();
        }
        let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
        let mut written = bytes;
        // SAFETY: the buffer holds `bytes` bytes.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                flags,
                null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut written,
            )
        };
        // The value grew between the calls: ask again.
        if status == ERROR_MORE_DATA {
            continue;
        }
        if status != 0 {
            return String::new();
        }
        buffer.truncate(written as usize / 2);
        if buffer.last() == Some(&0) {
            buffer.pop();
        }
        return String::from_utf16_lossy(&buffer);
    }
    String::new()
}

/// Managed `CompetingControllerNames`.
const COMPETING: [&str; 3] = [
    "RazerAppEngine",
    "Razer Synapse Service",
    "RazerSynapseService",
];

/// Managed `ObserveControllers`: (detected, complete) over one complete
/// process walk, names compared as managed `Process.ProcessName`.
fn controllers() -> (bool, bool) {
    observe_controllers(|each| visit_processes(|entry| each(&entry.szExeFile)))
}

/// (detected, complete) over one walk that hands `each` every image name
/// and reports whether it completed.
fn observe_controllers(walk: impl FnOnce(&mut dyn FnMut(&[u16]) -> bool) -> bool) -> (bool, bool) {
    let mut detected = false;
    let complete = walk(&mut |image| {
        detected |= competing(image);
        true
    });
    (detected, complete)
}

/// A ToolHelp image name is a competing controller: its `Process.ProcessName`
/// (the name without a final `.exe`) matches one of `COMPETING`.
fn competing(image: &[u16]) -> bool {
    let end = image
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(image.len());
    let name = String::from_utf16_lossy(&image[..end]);
    let name = match name.len().checked_sub(4) {
        Some(stem) if name.is_char_boundary(stem) && name[stem..].eq_ignore_ascii_case(".exe") => {
            &name[..stem]
        }
        _ => &name[..],
    };
    COMPETING
        .iter()
        .any(|competing| same_ordinal_ignoring_case(name, competing))
}

/// A named mutex this thread owns; released and closed on drop.
pub(super) struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this thread owns the mutex and the handle.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

/// Managed `Mutex.WaitOne(0)`: owned, or `None` when another holder has it
/// or it was abandoned (an abandoned helper might have submitted input).
fn own(name: &str) -> Option<Owned> {
    let name = wide(name.as_ref());
    // SAFETY: a NUL-terminated name, default security, not initially owned.
    let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: a mutex handle this function owns.
    match unsafe { WaitForSingleObject(handle, 0) } {
        WAIT_OBJECT_0 => Some(Owned(handle)),
        WAIT_ABANDONED => {
            drop(Owned(handle));
            None
        }
        _ => {
            // SAFETY: the handle is not used again.
            unsafe { CloseHandle(handle) };
            None
        }
    }
}

/// The production machine on the worker thread.
pub(super) struct Windows {
    directory: PathBuf,
}

impl Windows {
    pub(super) fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    /// Managed `SnapTapInputHost`'s per-session, per-user names.
    fn exclusion_names() -> Option<[String; 2]> {
        let token = crate::windows_token::process_token().ok()?;
        let sid = crate::windows_token::Identity::read(&token).ok()?.sid;
        let mut session = 0;
        // SAFETY: this process's id and a writable session slot.
        if unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } == 0 {
            return None;
        }
        let hash = Sha256::digest(sid.as_bytes());
        let user: String = hash[..8].iter().map(|byte| format!("{byte:02X}")).collect();
        Some([
            format!(r"Local\OpenBlade.SnapTap.windows-hook.{session}.{user}"),
            format!(r"Local\OpenBlade.SnapTapPair.{session}.{user}"),
        ])
    }
}

impl Machine for Windows {
    type Exclusion = (Owned, Owned);

    fn selected(&mut self) -> Option<bool> {
        let path = self.directory.join(super::PREFERENCES);
        let content = match fs::File::open(&path) {
            Ok(file) => {
                use std::io::Read as _;
                let mut content = Vec::new();
                file.take(MAXIMUM_BYTES + 1)
                    .read_to_end(&mut content)
                    .ok()?;
                Some(content)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(_) => return None,
        };
        preference::parse(content.as_deref())
            .ok()
            .map(preference::Selection::windows_hook)
    }

    fn exclusion(&mut self) -> Option<Self::Exclusion> {
        let [backend, pair] = Self::exclusion_names()?;
        let backend = own(&backend)?;
        Some((backend, own(&pair)?))
    }

    fn driver_journal(&mut self) -> Journal {
        driver_journal::inspect(&self.directory, &[driver_journal::SNAP_TAP])
    }

    fn snapshot(&mut self) -> Snapshot {
        const BIOS: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
        const SYSTEM: &str = r"SYSTEM\CurrentControlSet\Control\SystemInformation";
        let (competing, complete) = controllers();
        Snapshot {
            bios_manufacturer: machine_string(BIOS, "SystemManufacturer"),
            bios_product: machine_string(BIOS, "SystemProductName"),
            system_manufacturer: machine_string(SYSTEM, "SystemManufacturer"),
            system_product: machine_string(SYSTEM, "SystemProductName"),
            active_console: active_console(),
            controllers_complete: complete,
            competing_controller: competing,
        }
    }

    fn boot_identity(&mut self) -> Option<String> {
        boot_identity()
    }

    fn helper(&mut self, started_at: Ticks) -> Option<Helper> {
        helper(started_at)
    }

    fn now(&self) -> Ticks {
        now()
    }
}

/// The platform hook loop.
pub(super) struct WindowsHook;

impl super::worker::HookLoop for WindowsHook {
    fn run(
        &mut self,
        host: &mut dyn openblade_platform_windows::snap_tap::Host,
        acquire: &mut dyn FnMut() -> bool,
    ) -> Result<
        Option<openblade_platform_windows::snap_tap::Retirement>,
        openblade_platform_windows::snap_tap::Reason,
    > {
        openblade_platform_windows::snap_tap::run_windows(
            host,
            openblade_platform_windows::snap_tap::OwnershipAdmission {
                // The worker refused any driver journal before the loop.
                driver_marker_clear: true,
                acquire_windows_marker: acquire,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_native::snap_tap::worker::Machine;

    fn image(name: &str) -> [u16; 260] {
        let mut image = [0; 260];
        for (slot, unit) in image.iter_mut().zip(name.encode_utf16()) {
            *slot = unit;
        }
        image
    }

    #[test]
    fn one_competing_process_anywhere_in_a_complete_walk_is_detected() {
        let walk = |names: &'static [&'static str], complete: bool| {
            move |each: &mut dyn FnMut(&[u16]) -> bool| {
                for name in names {
                    if !each(&image(name)) {
                        return false;
                    }
                }
                complete
            }
        };
        let names = &["explorer.exe", "RazerAppEngine.exe", "notepad.exe"];
        assert_eq!(observe_controllers(walk(names, true)), (true, true));
        assert_eq!(observe_controllers(walk(names, false)), (true, false));
        assert_eq!(
            observe_controllers(walk(&["explorer.exe", "notepad.exe"], true)),
            (false, true)
        );
    }

    #[test]
    fn competing_controllers_match_by_process_name() {
        for name in [
            "RazerAppEngine.exe",
            "razerappengine.EXE",
            "Razer Synapse Service.exe",
            "RAZERSYNAPSESERVICE.exe",
            "RazerAppEngine",
        ] {
            assert!(competing(&image(name)), "{name}");
        }
        for name in [
            "RazerAppEngine2.exe",
            "RazerAppEngine.exe.exe",
            "Razer Synapse.exe",
            "explorer.exe",
            "",
        ] {
            assert!(!competing(&image(name)), "{name}");
        }
    }

    #[test]
    fn the_driver_journal_guard_reads_the_snap_tap_journal() {
        let directory = std::env::temp_dir().join(format!(
            "openblade-snap-tap-system-journal-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let mut windows = Windows::new(directory.clone());
        assert_eq!(windows.driver_journal(), Journal::Clear);
        std::fs::write(directory.join(driver_journal::SNAP_TAP), b"{}").unwrap();
        assert_eq!(windows.driver_journal(), Journal::Present);
        let _ = std::fs::remove_dir_all(directory);
    }
}
