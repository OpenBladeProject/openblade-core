//! Whether the process an ownership record names still runs. An id alone
//! proves nothing: Windows reuses it, so the record's times decide.
#![allow(unsafe_code)]

use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};

use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, FILETIME},
    System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    },
};

use super::time::Ticks;

/// `STILL_ACTIVE`: the exit code of a running process.
const STILL_ACTIVE: u32 = 259;

/// What could be read of a process.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Observed {
    /// No process can have this id.
    InvalidId,
    /// It could not be opened, with this Win32 error.
    Unopened(Option<i32>),
    /// Its exit code or times could not be read.
    Unreadable,
    Exited,
    /// Running, created at this FILETIME.
    Running(u64),
}

/// Managed `IsLiveSince`: a running process with this id that started no
/// later than `not_after`. A process that cannot be opened for lack of
/// access, or whose times cannot be read, cannot be ruled out.
#[cfg_attr(not(feature = "agent-snap-tap-driver-v1"), allow(dead_code))]
pub(crate) fn is_live_since(id: i32, not_after: Ticks) -> bool {
    live_since(observe(id), not_after)
}

/// Managed `IsLiveSince`'s decision.
#[cfg_attr(not(feature = "agent-snap-tap-driver-v1"), allow(dead_code))]
fn live_since(observed: Observed, not_after: Ticks) -> bool {
    match observed {
        Observed::InvalidId | Observed::Exited => false,
        Observed::Unopened(error) => error == Some(ERROR_ACCESS_DENIED as i32),
        Observed::Unreadable => true,
        Observed::Running(created) => {
            Ticks::from_filetime(created).is_none_or(|created| created <= not_after)
        }
    }
}

/// The process created at exactly `created` under the observed id is proven
/// gone: no process has the id, the one that has it exited, or it was created
/// at another time. Windows records a creation time once, so a later clock
/// change moves neither side. Anything that could not be read proves nothing.
pub(crate) fn proven_gone(observed: Observed, created: Ticks) -> bool {
    match observed {
        Observed::InvalidId | Observed::Exited => true,
        Observed::Unopened(error) => error == Some(ERROR_INVALID_PARAMETER as i32),
        Observed::Unreadable => false,
        Observed::Running(running) => {
            Ticks::from_filetime(running).is_some_and(|running| running != created)
        }
    }
}

/// When this process was created, as `observe` reads it from any other.
pub(crate) fn own_creation() -> Option<Ticks> {
    match observe(i32::try_from(std::process::id()).ok()?) {
        Observed::Running(created) => Ticks::from_filetime(created),
        _ => None,
    }
}

pub(crate) fn observe(id: i32) -> Observed {
    let Ok(id) = u32::try_from(id) else {
        return Observed::InvalidId;
    };
    // SAFETY: no handle inheritance; query access only.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if raw.is_null() {
        return Observed::Unopened(io::Error::last_os_error().raw_os_error());
    }
    // SAFETY: a handle this call opened, owned once.
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut code = 0u32;
    // SAFETY: an owned handle and a writable slot.
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0 {
        return Observed::Unreadable;
    }
    if code != STILL_ACTIVE {
        return Observed::Exited;
    }
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: an owned handle and four writable FILETIMEs.
    if unsafe { GetProcessTimes(process.as_raw_handle(), created, exited, kernel, user) } == 0 {
        return Observed::Unreadable;
    }
    Observed::Running(
        (u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Ticks = Ticks(638_000_000_000_000_000);

    fn filetime(ticks: Ticks) -> u64 {
        u64::try_from(ticks.0 - 504_911_232_000_000_000).unwrap()
    }

    #[test]
    fn a_process_that_cannot_be_ruled_out_reads_as_live() {
        let created = filetime(AT);
        // Lacking access to it proves nothing (managed reads access denied as
        // live); any other open failure means no such process.
        assert!(live_since(Observed::Unopened(Some(5)), AT));
        assert!(!live_since(Observed::Unopened(Some(87)), AT));
        assert!(!live_since(Observed::Unopened(None), AT));
        assert!(live_since(Observed::Unreadable, AT));
        assert!(!live_since(Observed::Exited, AT));
        assert!(!live_since(Observed::InvalidId, AT));
        assert!(live_since(Observed::Running(created), AT));
        assert!(!live_since(Observed::Running(created + 1), AT));
    }

    #[test]
    fn only_positive_evidence_proves_a_process_gone() {
        let created = filetime(AT);
        assert!(proven_gone(Observed::InvalidId, AT));
        assert!(proven_gone(Observed::Exited, AT));
        // ERROR_INVALID_PARAMETER: no process has the id.
        assert!(proven_gone(Observed::Unopened(Some(87)), AT));
        for error in [Some(5), Some(8), None] {
            assert!(!proven_gone(Observed::Unopened(error), AT), "{error:?}");
        }
        assert!(!proven_gone(Observed::Unreadable, AT));
        assert!(!proven_gone(Observed::Running(created), AT));
        // The id was reused, even by a process that reads as older because
        // the clock was set back.
        assert!(proven_gone(Observed::Running(created + 1), AT));
        assert!(proven_gone(Observed::Running(created - 1), AT));
        assert!(!proven_gone(Observed::Running(u64::MAX), AT));
    }

    #[test]
    fn this_process_is_not_gone() {
        let id = i32::try_from(std::process::id()).unwrap();
        let created = own_creation().unwrap();
        assert!(created <= crate::session_native::time::now());
        assert!(!proven_gone(observe(id), created));
        assert!(proven_gone(observe(id), Ticks(created.0 + 1)));
        assert!(proven_gone(observe(-1), created));
    }
}
