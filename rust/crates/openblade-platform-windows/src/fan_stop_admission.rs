//! Windows readers for the Fan Stop guardian's admission
//! (`openblade_domain::fan_stop::admission`) and the reviewed driver file
//! pin, behind the `fan-stop-admission` feature.
//!
//! [`WindowsAdmissionReaders`] implements the domain's Host, Smbios,
//! ConsoleAndPower and Driver source traits with the reads managed
//! `So6120WindowsSupervisedMetadata` and `WindowsHostIdentitySource`
//! perform: the 64-bit `HKLM` registry view (string values, unexpanded),
//! `RtlGetVersion` and the native processor architecture, the boot's raw
//! `RSMB` table, `GetSystemPowerStatus`, the process and active console
//! sessions and the window station's visibility, the system Windows
//! directory, the `inpoutx64` service's `ImagePath` and SCM status, the
//! driver file's attributes and share-read content, and its DOS device
//! target. Every read is a query: nothing here changes a setting, controls
//! a service or opens a device. The HID and controller readers belong to
//! the slices that admit those stages.
//!
//! [`pin_driver_file`] is managed `So6120NativeAcquisition.PinDriverFile`,
//! made stricter: every path component is refused when it is a reparse
//! point, and the held handle's own attributes and final path must name the
//! expected regular file before its length and SHA-256 are checked.
//!
//! The pure helpers below carry each reader's decisions so tests can drive
//! them without calling the operating system.

mod native;
mod pin;
#[cfg(test)]
mod tests;

pub use native::WindowsAdmissionReaders;
pub use pin::{PinFailure, PinnedDriver, pin_driver_file};

use openblade_domain::fan_stop::admission::{
    SourceError, capture::SmbiosUnavailable, host::Architecture, smbios,
};

/// Managed `OperatingSystem.IsWindows()` for the running process.
pub const PROCESS_WINDOWS: bool = cfg!(windows);
/// Managed `RuntimeInformation.ProcessArchitecture == Architecture.X64`.
pub const PROCESS_X64: bool = cfg!(target_arch = "x86_64");

/// `WSF_VISIBLE`: the window station has visible display surfaces.
const WSF_VISIBLE: u32 = 0x0001;
/// The `QueryDosDeviceW` buffer managed allocates, in UTF-16 units.
const DOS_TARGET_CAPACITY: usize = 512;
/// The largest registry string read, in bytes. Identity, `ImagePath` and
/// `InstallationType` values are far shorter; a larger value is refused.
const MAX_REGISTRY_STRING_BYTES: u32 = 64 * 1024;

fn io_error(error: &std::io::Error) -> SourceError {
    error
        .raw_os_error()
        .and_then(|code| u32::try_from(code).ok())
        .map_or(SourceError::IO, SourceError::win32)
}

/// A registry string as managed's `RegistryKey.GetValue` returns it: the
/// stored text without its terminating NULs. An embedded NUL is kept, so a
/// value that is not exactly the expected text never matches it.
fn decode_registry_string(units: &[u16]) -> String {
    let end = units
        .iter()
        .rposition(|&unit| unit != 0)
        .map_or(0, |last| last + 1);
    String::from_utf16_lossy(&units[..end])
}

/// Managed `RuntimeInformation.OSArchitecture` from the native
/// `wProcessorArchitecture`. Another architecture is not one managed names
/// here; the platform read fails, which refuses as managed's mismatch does.
const fn architecture(processor: u16) -> Option<Architecture> {
    match processor {
        0 => Some(Architecture::X86),
        5 => Some(Architecture::Arm),
        9 => Some(Architecture::X64),
        12 => Some(Architecture::Arm64),
        _ => None,
    }
}

/// .NET `Environment.UserInteractive`: true unless the process window
/// station's flags were read and lack `WSF_VISIBLE`.
const fn user_interactive(window_station_flags: Option<u32>) -> bool {
    match window_station_flags {
        Some(flags) => flags & WSF_VISIBLE != 0,
        None => true,
    }
}

/// Managed `TryReadBootReportedEcVersion`'s read protocol over
/// `GetSystemFirmwareTable`. `query` fills its buffer (empty for the size
/// query) and returns the call's result with the thread's last error.
fn read_firmware_table(
    mut query: impl FnMut(&mut [u8]) -> (u32, u32),
) -> Result<Vec<u8>, SmbiosUnavailable> {
    let (size, error) = query(&mut []);
    let Ok(length) = usize::try_from(size) else {
        return Err(SmbiosUnavailable { error: None });
    };
    if !smbios::table_size_admitted(length) {
        return Err(SmbiosUnavailable {
            error: (size == 0).then_some(error as i32),
        });
    }
    let mut table = vec![0; length];
    let (read, error) = query(&mut table);
    if read != size {
        return Err(SmbiosUnavailable {
            error: Some(error as i32),
        });
    }
    Ok(table)
}

/// Managed `ReadDriverMetadata`'s DOS target: the text before the first NUL
/// of the `chars` units `QueryDosDeviceW` wrote, when that text is not
/// empty and the count fits the buffer.
fn first_dos_target(buffer: &[u16], chars: u32) -> Option<String> {
    let written = buffer.get(..usize::try_from(chars).ok()?)?;
    let first_null = written.iter().position(|&unit| unit == 0)?;
    (first_null > 0).then(|| String::from_utf16_lossy(&written[..first_null]))
}

/// Whether the held handle's normalized DOS final path names `expected`.
/// ASCII letters compare without case; a UNC final path never matches a
/// drive path.
fn final_path_matches(final_path: &str, expected: &str) -> bool {
    final_path
        .strip_prefix(r"\\?\")
        .filter(|path| !path.starts_with(r"UNC\"))
        .is_some_and(|path| path.eq_ignore_ascii_case(expected))
}
