//! One overlapped operation on a handle opened with `FILE_FLAG_OVERLAPPED`,
//! waited for to its completion so that its `OVERLAPPED` outlives it. A
//! deadline cancels the operation first; another thread's `CancelIoEx` on the
//! handle ends it too. Both the guardian owner's pipe and the Service's side
//! of it use these.
#![allow(unsafe_code)]

use core::time::Duration;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, GetLastError, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

/// Runs the operation `begin` starts on `handle` with its `OVERLAPPED`, and
/// waits for it to finish: within `deadline` when one is given, after which
/// it is cancelled and still waited for. `begin` returns the start call's
/// result and whether an immediate failure means success (managed's
/// `ERROR_PIPE_CONNECTED`). The transferred byte count.
fn complete(
    handle: RawHandle,
    deadline: Option<Duration>,
    begin: impl FnOnce(*mut OVERLAPPED) -> i32,
    immediate: u32,
) -> io::Result<u32> {
    // SAFETY: a fresh manual-reset event, owned here.
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the event is fresh and owned once.
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    let mut overlapped = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..Default::default()
    };
    // SAFETY: overlapped stays alive and unmoved until GetOverlappedResult
    // below has waited for the operation to finish.
    unsafe {
        if begin(&raw mut overlapped) == 0 {
            match GetLastError() {
                ERROR_IO_PENDING => {}
                code if code == immediate && immediate != 0 => return Ok(0),
                _ => return Err(io::Error::last_os_error()),
            }
        }
        let mut expired = false;
        if let Some(deadline) = deadline {
            let milliseconds = u32::try_from(deadline.as_millis()).unwrap_or(INFINITE - 1);
            if WaitForSingleObject(event.as_raw_handle(), milliseconds) != WAIT_OBJECT_0 {
                expired = true;
                CancelIoEx(handle, &overlapped);
            }
        }
        let mut done = 0u32;
        if GetOverlappedResult(handle, &overlapped, &mut done, 1) == 0 {
            let error = io::Error::last_os_error();
            // The deadline cancelled it: report the timeout, not the abort.
            if expired && error.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            return Err(error);
        }
        Ok(done)
    }
}

/// One overlapped read or write of `buffer` on `file`, cancelled after
/// `deadline`. The byte count it moved; a cancelled one fails.
pub(crate) fn transfer(
    file: &impl AsRawHandle,
    buffer: &mut [u8],
    write: bool,
    deadline: Option<Duration>,
) -> io::Result<usize> {
    let handle = file.as_raw_handle();
    let length = u32::try_from(buffer.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "transfer"))?;
    let done = complete(
        handle,
        deadline,
        |overlapped| {
            // SAFETY: buffer outlives the operation, which `complete` waits
            // for before it returns.
            unsafe {
                if write {
                    WriteFile(handle, buffer.as_ptr(), length, null_mut(), overlapped)
                } else {
                    ReadFile(handle, buffer.as_mut_ptr(), length, null_mut(), overlapped)
                }
            }
        },
        0,
    )?;
    Ok(done as usize)
}

/// Waits up to `deadline` for a client to connect to the server pipe
/// `pipe`; a client that connected before the wait counts.
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
pub(crate) fn connect(pipe: &impl AsRawHandle, deadline: Duration) -> io::Result<()> {
    use windows_sys::Win32::Foundation::ERROR_PIPE_CONNECTED;
    use windows_sys::Win32::System::Pipes::ConnectNamedPipe;

    let handle = pipe.as_raw_handle();
    complete(
        handle,
        Some(deadline),
        // SAFETY: the pipe is a live server instance and the overlapped
        // structure outlives the wait.
        |overlapped| unsafe { ConnectNamedPipe(handle, overlapped) },
        ERROR_PIPE_CONNECTED,
    )
    .map(drop)
}
