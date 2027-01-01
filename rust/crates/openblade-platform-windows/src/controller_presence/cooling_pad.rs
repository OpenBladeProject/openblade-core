//! The cooling pad's own controller check, C#
//! `WindowsCoolingPadDeviceProvider.CoolingPadAccessGuard`: the laptop's
//! competing controllers, the programs reviewed as able to write the pad, and
//! every Razer service that is not stopped. It reads the process list and
//! service states and changes nothing.
#![allow(unsafe_code)]

use std::ptr::null;

use windows_sys::Win32::{
    Foundation::{ERROR_MORE_DATA, GetLastError},
    System::Services::{
        ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW, OpenSCManagerW, SC_ENUM_PROCESS_INFO,
        SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_STATE_ALL, SERVICE_STOPPED,
        SERVICE_WIN32,
    },
};

use super::{eq, observe_inventory, process_inventory, service_inventory};

/// Programs that may write the pad. The reviewed Windows pad plugin runs
/// inside FanControl.
const PROGRAMS: [&str; 5] = [
    "FanControl",
    "OpenBlade.Capture",
    "USBPcapCMD",
    "RazerAppEngine",
    "SynapseAppEngine",
];

/// Razer Experience Service 0.2.7 is a model runner that Razer's driver
/// packages start automatically. Its binaries import no hid.dll, SetupAPI or
/// DeviceIoControl entry point, so it cannot submit pad feature reports.
const NOT_A_CONTROLLER: &str = "RazerExperienceService";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Controllers {
    Absent,
    Present,
    /// A scan failed or was incomplete.
    Unknown,
}

/// One fresh check. It opens no HID device.
pub fn read() -> Controllers {
    let processes = process_inventory::read();
    let services = service_inventory::read();
    let rows = services.service_rows();
    let ordinary = observe_inventory(&processes, services.scan(&rows), process_inventory::now());
    let Some(vendor) = active_services() else {
        return Controllers::Unknown;
    };
    if ordinary.warning().is_some() {
        return Controllers::Unknown;
    }
    let program = processes
        .process_rows()
        .iter()
        .any(|process| writes_pad(process.name));
    if !ordinary.potential_controllers().is_empty()
        || program
        || vendor
            .iter()
            .any(|(name, display)| vendor_service(name, display))
    {
        Controllers::Present
    } else {
        Controllers::Absent
    }
}

fn writes_pad(process: &str) -> bool {
    PROGRAMS.iter().any(|program| eq(process, program))
}

fn vendor_service(name: &str, display: &str) -> bool {
    let razer = |text: &str| text.to_ascii_lowercase().contains("razer");
    !eq(name, NOT_A_CONTROLLER) && (razer(name) || razer(display))
}

struct Scm(windows_sys::Win32::System::Services::SC_HANDLE);

impl Drop for Scm {
    fn drop(&mut self) {
        // SAFETY: Only a successfully opened, uniquely owned handle is wrapped.
        unsafe { windows_sys::Win32::System::Services::CloseServiceHandle(self.0) };
    }
}

/// The key and display name of every Win32 service that is not stopped. None
/// when the list cannot be read whole.
fn active_services() -> Option<Vec<(String, String)>> {
    /// The largest buffer the API takes.
    const MAXIMUM_BYTES: u32 = 256 * 1024;
    // SAFETY: Null names select the local active database, with list access only.
    let raw = unsafe {
        OpenSCManagerW(
            null(),
            null(),
            SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE,
        )
    };
    if raw.is_null() {
        return None;
    }
    let scm = Scm(raw);
    // u64 elements align the records, whose largest member is a pointer.
    let mut buffer = vec![0_u64; (MAXIMUM_BYTES / 8) as usize];
    let mut found = Vec::new();
    let mut resume = 0;
    loop {
        let (mut needed, mut count, before) = (0, 0, resume);
        // SAFETY: SCM is held; the buffer is writable for its whole length and
        // the counters are initialized.
        let complete = unsafe {
            EnumServicesStatusExW(
                scm.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                buffer.as_mut_ptr().cast(),
                MAXIMUM_BYTES,
                &mut needed,
                &mut count,
                &mut resume,
                null(),
            )
        } != 0;
        // SAFETY: Read immediately after the failed call.
        if !complete && unsafe { GetLastError() } != ERROR_MORE_DATA {
            return None;
        }
        let records: *const ENUM_SERVICE_STATUS_PROCESSW = buffer.as_ptr().cast();
        for index in 0..count as usize {
            // SAFETY: Windows returned `count` records at the buffer's start.
            let record = unsafe { &*records.add(index) };
            if record.ServiceStatusProcess.dwCurrentState != SERVICE_STOPPED {
                // SAFETY: Both names are NUL-terminated strings in the buffer.
                let names = unsafe { (text(record.lpServiceName), text(record.lpDisplayName)) };
                found.push((names.0?, names.1?));
            }
        }
        if complete {
            return Some(found);
        }
        // A page that moved nothing on would repeat without a bound.
        if count == 0 || resume <= before {
            return None;
        }
    }
}

/// A service name; an unpaired surrogate cannot hide one.
///
/// # Safety
/// `value` is null or a live NUL-terminated string.
unsafe fn text(value: *const u16) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let mut length = 0;
    // SAFETY: The caller promises a terminator.
    while unsafe { *value.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: `length` units precede the terminator.
    let units = unsafe { std::slice::from_raw_parts(value, length) };
    Some(String::from_utf16_lossy(units))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reviewed_programs_and_razer_services_can_write_the_pad() {
        for program in [
            "fancontrol",
            "OpenBlade.Capture",
            "USBPcapCMD",
            "razerappengine",
        ] {
            assert!(writes_pad(program), "{program}");
        }
        assert!(!writes_pad("OpenBlade.Service"));
        assert!(vendor_service("RzCentral", "Razer Central Service"));
        assert!(vendor_service("razer game manager", ""));
        assert!(vendor_service("RazerExperienceService2", ""));
        assert!(!vendor_service(
            "razerexperienceservice",
            "Razer Experience Service"
        ));
        assert!(!vendor_service("Spooler", "Print Spooler"));
    }

    #[test]
    fn the_running_services_are_listed_with_their_names() {
        // The event log runs on every supported Windows.
        let services = active_services().expect("the service list");
        assert!(services.iter().any(|(name, _)| eq(name, "EventLog")));
    }
}
