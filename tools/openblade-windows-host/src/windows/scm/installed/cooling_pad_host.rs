//! Windows and the loaded origin, as the pad asks them.
use super::{Client, Host, Transition, User};
use crate::loaded_origin::Origin;
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::Arc,
};
use windows_sys::Win32::{
    Foundation::{FILETIME, WAIT_TIMEOUT},
    System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        WaitForSingleObject,
    },
};

#[cfg_attr(test, allow(dead_code))] // Tests inject their own.
pub(super) struct Native(pub(super) Arc<Origin>);

impl Host for Native {
    fn trusted(&self, stopping: bool) -> bool {
        let lifetime = self.0.lifetime();
        if stopping {
            lifetime.verify_owned_stop().is_ok()
        } else {
            lifetime.verify().is_ok()
        }
    }

    fn low_power(&self) -> Option<Transition> {
        self.0.lifecycle.low_power()
    }

    fn console_user(&self) -> Option<User> {
        super::super::thermal_native::console_user()
    }

    fn power_generation(&self) -> Option<u64> {
        self.0
            .lifecycle
            .observe_power_kind(crate::origin_lifetime::sample_power_kind())
    }

    fn on_battery(&self) -> Option<bool> {
        super::super::thermal_native::windows_on_battery()
    }

    fn client(&self, pid: u32) -> Option<Client> {
        client(pid)
    }
}

/// Managed `ClientLeaseIdentity`. The process handle is kept, so a process
/// that later gets the same ID is never taken for this one.
#[allow(unsafe_code)]
pub(super) fn client(pid: u32) -> Option<Client> {
    // SAFETY: a nonnull result is this call's own handle.
    let process = unsafe {
        let process = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        );
        if process.is_null() {
            return None;
        }
        OwnedHandle::from_raw_handle(process)
    };
    let started = created(&process).ok()?;
    let alive = move || {
        // SAFETY: the handle is owned and carries SYNCHRONIZE; no wait.
        unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT }
    };
    alive().then(|| Client {
        started,
        alive: Arc::new(alive),
    })
}

#[allow(unsafe_code)]
fn created(process: &OwnedHandle) -> io::Result<u64> {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: the handle is owned with query rights and the outputs are live.
    if unsafe { GetProcessTimes(process.as_raw_handle(), created, exited, kernel, user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}
