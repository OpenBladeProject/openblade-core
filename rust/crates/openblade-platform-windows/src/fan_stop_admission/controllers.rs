//! The Controllers stage's Windows reads: managed
//! `So6120WindowsSupervisedMetadata.ReadControllerMetadata` with
//! `IsKnownControllerProcess` and `RazerControllerServiceAliases`
//! (`OpenBlade.Contracts/RazerControllerServiceAliases.cs`).
//!
//! Managed names every running process (`Process.GetProcesses`) and every
//! Win32 service in any state (`ServiceController.GetServices`). Processes
//! named `OpenBlade.Service` are the OpenBlade writers; any other process
//! with a known controller name, and any service whose key or display name
//! is a controller alias and is not stopped, is a detected controller. The
//! `OpenBlade` service's status is recorded when it is registered.
//!
//! This is not [`crate::controller_presence`]: that classifier reports
//! potential controllers and HyperBoost blockers with a verified-Synapse
//! patch exception, resolves service aliases one by one, and treats a paused
//! or stopping service as unknown. The Fan Stop guardian admits only when no
//! controller is detected at all, and managed counts every state but
//! Stopped. The process traversal itself is shared
//! ([`crate::process_snapshot::visit_processes`]). The two modules keep
//! their own alias lists because they group them for different rules; the
//! managed vectors pin these lists to managed's.
//!
//! Like managed's `GetServices`, the enumeration omits a service whose
//! security descriptor denies this caller `SERVICE_QUERY_STATUS`: such a
//! controller is not seen here. `controller_presence` looks each alias up
//! by name for that reason (`service_inventory.rs`); this stage keeps
//! managed's parity.
//!
//! Names compare as managed's `OrdinalIgnoreCase`
//! ([`same_ordinal_ignoring_case`]), so a case variant managed detects is
//! detected here too.
#![allow(unsafe_code)]

use super::COR_E_INVALIDOPERATION;
use crate::process_snapshot::visit_processes;
use openblade_domain::{
    fan_stop::admission::{SourceError, capture::Controllers},
    profile_set::text::same_ordinal_ignoring_case,
};
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::{ERROR_MORE_DATA, GetLastError},
    System::Services::{
        CloseServiceHandle, ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW, OpenSCManagerW,
        SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_STATE_ALL,
        SERVICE_STOPPED, SERVICE_WIN32,
    },
};

/// The process name of the OpenBlade service, whose instances are writers.
const OPEN_BLADE_WRITER: &str = "OpenBlade.Service";
/// The OpenBlade service's SCM key name.
const OPEN_BLADE_SERVICE: &str = "OpenBlade";
/// Managed `AdditionalControllerProcesses`.
const CONTROLLER_PROCESSES: &[&str] = &[
    "RazerAppEngine",
    "razerwdl",
    "GameManagerService3",
    "razer_elevation_service",
];
/// Managed `RazerControllerServiceAliases.KnownAliases`: key or display
/// names.
const KNOWN_ALIASES: &[&str] = &[
    "Razer Chroma SDK Diagnostic Service",
    "Razer Chroma SDK Server",
    "Razer Chroma SDK Service",
    "Razer Chroma Stream Server",
    "Razer Gaming Services Updater",
    "RazerSynapseService",
    "Razer Synapse Service",
];
/// Managed `InternalNameOnlyAliases`: key names only.
const INTERNAL_NAME_ONLY_ALIASES: &[&str] = &["RGS"];
/// The largest service enumeration buffer, in bytes.
const MAX_SERVICE_BUFFER: usize = 16 * 1024 * 1024;
/// The most enumeration calls one read makes.
const MAX_SERVICE_CALLS: usize = 1024;

/// One enumerated Win32 service: its key and display names and its
/// `SERVICE_STATUS.dwCurrentState`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ServiceRow {
    pub name: String,
    pub display_name: String,
    pub state: u32,
}

fn listed(names: &[&str], name: &str) -> bool {
    names
        .iter()
        .any(|alias| same_ordinal_ignoring_case(alias, name))
}

/// Managed `RazerControllerServiceAliases.Contains`.
fn controller_alias(name: &str) -> bool {
    listed(KNOWN_ALIASES, name) || listed(INTERNAL_NAME_ONLY_ALIASES, name)
}

/// Managed `IsKnownControllerProcess`.
pub(super) fn known_controller_process(name: &str) -> bool {
    listed(CONTROLLER_PROCESSES, name) || controller_alias(name)
}

/// Managed `RazerControllerServiceAliases.MatchesService`.
pub(super) fn controller_service(name: &str, display_name: &str) -> bool {
    controller_alias(name) || listed(KNOWN_ALIASES, display_name)
}

/// Managed `ReadControllerMetadata` over its two enumerations, in their
/// order: `(pid, ProcessName)` pairs, then the services.
pub(super) fn classify(processes: &[(u32, String)], services: &[ServiceRow]) -> Controllers {
    let mut controllers = Controllers::default();
    for (pid, name) in processes {
        if same_ordinal_ignoring_case(name, OPEN_BLADE_WRITER) {
            controllers.writer_pids.push(*pid as i32);
        } else if known_controller_process(name) {
            controllers.detected.push(name.clone());
        }
    }
    for service in services {
        if same_ordinal_ignoring_case(&service.name, OPEN_BLADE_SERVICE) {
            controllers.open_blade_status = Some(service.state);
        }
        if controller_service(&service.name, &service.display_name)
            && service.state != SERVICE_STOPPED
        {
            controllers.detected.push(service.name.clone());
        }
    }
    controllers
}

/// .NET `Process.ProcessName` from a Toolhelp image name: the text after
/// the last backslash, without one trailing `.exe` in any case.
pub(super) fn process_name(image: &[u16]) -> String {
    let end = image
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(image.len());
    let file = String::from_utf16_lossy(&image[..end]);
    let file = file.rsplit('\\').next().unwrap_or_default();
    match file.char_indices().rev().nth(3) {
        Some((stem, _)) if same_ordinal_ignoring_case(&file[stem..], ".exe") => {
            file[..stem].to_owned()
        }
        _ => file.to_owned(),
    }
}

/// Every running process's id and name. A traversal that did not end in
/// normal exhaustion fails as managed's `GetProcesses` does
/// (`InvalidOperationException`).
fn read_processes() -> Result<Vec<(u32, String)>, SourceError> {
    let mut processes = Vec::new();
    if !visit_processes(|entry| {
        processes.push((entry.th32ProcessID, process_name(&entry.szExeFile)));
        true
    }) {
        return Err(SourceError {
            code: COR_E_INVALIDOPERATION,
        });
    }
    Ok(processes)
}

struct ScHandle(SC_HANDLE);

impl Drop for ScHandle {
    fn drop(&mut self) {
        // SAFETY: only a successfully opened, uniquely owned handle is wrapped.
        unsafe { CloseServiceHandle(self.0) };
    }
}

/// The NUL-terminated UTF-16 text at `text`, which must lie within
/// `buffer`; `None` when it does not, or has no terminator there.
fn buffer_text(buffer: &[u64], text: *const u16) -> Option<String> {
    let units = buffer.len() * 4;
    let base = buffer.as_ptr().cast::<u16>() as usize;
    let offset = (text as usize).checked_sub(base)?;
    if offset % 2 != 0 || offset / 2 >= units {
        return None;
    }
    // SAFETY: the u64 buffer is initialized and viewed as u16 units.
    let all = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u16>(), units) };
    let rest = &all[offset / 2..];
    let end = rest.iter().position(|&unit| unit == 0)?;
    Some(String::from_utf16_lossy(&rest[..end]))
}

/// One `EnumServicesStatusExW` call that succeeded or reported
/// `ERROR_MORE_DATA`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Batch {
    /// The enumeration is complete.
    done: bool,
    /// The bytes the remaining entries need.
    needed: u32,
    /// The entries written at the start of the buffer.
    returned: u32,
}

/// The enumeration loop over `call`, which fills the buffer from the resume
/// handle as `EnumServicesStatusExW` does, or returns any error other than
/// `ERROR_MORE_DATA`.
///
/// Managed ignores its second enumeration's result, so a list that grew
/// between its size query and its read is silently cut short. This reads
/// on with the resume handle until the enumeration completes, and fails on
/// any other error with its `HRESULT_FROM_WIN32`: it never admits a partial
/// list.
fn enumerate_services(
    mut call: impl FnMut(&mut [u64], &mut u32) -> Result<Batch, u32>,
) -> Result<Vec<ServiceRow>, SourceError> {
    let mut rows = Vec::new();
    // u64 units keep the returned structures aligned.
    let mut buffer = vec![0u64; 64 * 1024 / 8];
    let mut resume = 0u32;
    for _ in 0..MAX_SERVICE_CALLS {
        let Batch {
            done,
            needed,
            returned,
        } = call(&mut buffer, &mut resume).map_err(SourceError::win32)?;
        let count = usize::try_from(returned).map_err(|_| SourceError::IO)?;
        if count > buffer.len() * 8 / size_of::<ENUM_SERVICE_STATUS_PROCESSW>() {
            return Err(SourceError::IO);
        }
        let entries = buffer.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>();
        for index in 0..count {
            // SAFETY: the call wrote `count` aligned entries at the start
            // of the buffer, which the bound above keeps inside it.
            let entry = unsafe { entries.add(index).read() };
            rows.push(ServiceRow {
                name: buffer_text(&buffer, entry.lpServiceName).ok_or(SourceError::IO)?,
                display_name: buffer_text(&buffer, entry.lpDisplayName).ok_or(SourceError::IO)?,
                state: entry.ServiceStatusProcess.dwCurrentState,
            });
        }
        if done {
            return Ok(rows);
        }
        if count == 0 {
            // Not even one entry fit: grow to the reported need.
            let wanted = usize::try_from(needed).map_err(|_| SourceError::IO)?;
            if wanted <= buffer.len() * 8 || wanted > MAX_SERVICE_BUFFER {
                return Err(SourceError::IO);
            }
            buffer = vec![0u64; wanted.div_ceil(8)];
        }
    }
    Err(SourceError::IO)
}

/// Every Win32 service in any state, as managed's `GetServices`: an SCM
/// handle with enumerate access, then `EnumServicesStatusExW` at
/// `SC_ENUM_PROCESS_INFO` for `SERVICE_WIN32` and `SERVICE_STATE_ALL`.
fn read_services() -> Result<Vec<ServiceRow>, SourceError> {
    // SAFETY: null names select the local active database; enumerate only.
    let raw = unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_ENUMERATE_SERVICE) };
    if raw.is_null() {
        // Managed's GetDataBaseHandleWithAccess raises InvalidOperationException.
        return Err(SourceError {
            code: COR_E_INVALIDOPERATION,
        });
    }
    let manager = ScHandle(raw);
    enumerate_services(|buffer, resume| {
        let bytes = u32::try_from(size_of_val(buffer)).unwrap_or(u32::MAX);
        let (mut needed, mut returned) = (0u32, 0u32);
        // SAFETY: an open manager handle, a writable buffer of `bytes`
        // bytes, valid outputs and the resume handle; no group filter.
        let done = unsafe {
            EnumServicesStatusExW(
                manager.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                buffer.as_mut_ptr().cast::<u8>(),
                bytes,
                &mut needed,
                &mut returned,
                resume,
                null(),
            )
        } != 0;
        // SAFETY: reads the calling thread's last-error value.
        let error = if done { 0 } else { unsafe { GetLastError() } };
        if !done && error != ERROR_MORE_DATA {
            return Err(error);
        }
        Ok(Batch {
            done,
            needed,
            returned,
        })
    })
}

/// Managed `ReadControllerMetadata`: processes first, then services.
pub(super) fn read() -> Result<Controllers, SourceError> {
    let processes = read_processes()?;
    let services = read_services()?;
    Ok(classify(&processes, &services))
}

#[cfg(test)]
mod tests;
