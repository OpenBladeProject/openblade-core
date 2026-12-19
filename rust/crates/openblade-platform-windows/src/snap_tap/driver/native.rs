//! The Windows side of the driver contract: the RzCommon device file
//! (managed `RazerSnapTapNativeIo`) and the hook-table mutation gate
//! (managed `RazerKeyboardHookMutationGate`).
//!
//! The device file is opened once, after and before a fresh admission, for
//! overlapped requests. Reads stay bound to the admitted file object;
//! every mutation repeats the full admission first. A mutation that
//! outlives its timeout is cancelled and reported as possibly run, never
//! retried. While Windows still holds a cancelled request's buffers they
//! cannot be freed, so a request that does not finish cancelling within a
//! second ends the process, as managed `FailFast` does; the supervisor
//! observes the exit and never shares this subscribed file.
#![allow(unsafe_code)]

use std::{
    marker::PhantomData,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::{
        ERROR_INVALID_HANDLE, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, GetLastError,
        INVALID_HANDLE_VALUE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    },
    System::{
        IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
};

use super::transport::{Check, Fault, Io};

const GENERIC_READ_WRITE: u32 = 0xC000_0000;
const CANCEL_WAIT_MS: u32 = 1_000;

/// Why the device file could not be opened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenFault {
    /// The endpoint's admission did not hold before or after the open.
    AdmissionChanged,
    Win32(u32),
}

/// The admitted RzCommon device file. Owned by one worker thread.
pub struct NativeIo {
    file: Option<OwnedHandle>,
    is_current: Box<dyn FnMut() -> bool>,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn last_error() -> u32 {
    // SAFETY: Reads the calling thread's last-error value.
    unsafe { GetLastError() }
}

impl NativeIo {
    /// Opens `path` between two admissions that must both hold.
    pub fn open(path: &str, mut is_current: Box<dyn FnMut() -> bool>) -> Result<Self, OpenFault> {
        if !is_current() {
            return Err(OpenFault::AdmissionChanged);
        }
        let path = wide(path);
        // SAFETY: The path is NUL-terminated and outlives the call.
        let raw = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(OpenFault::Win32(last_error()));
        }
        // SAFETY: CreateFileW returned an owned handle.
        let file = unsafe { OwnedHandle::from_raw_handle(raw) };
        if !is_current() {
            return Err(OpenFault::AdmissionChanged);
        }
        Ok(Self {
            file: Some(file),
            is_current,
        })
    }
}

/// One request's buffers and `OVERLAPPED`, boxed so their addresses stay
/// fixed while Windows holds them.
struct Request {
    overlapped: OVERLAPPED,
    input: Vec<u8>,
    output: Vec<u8>,
    _event: OwnedHandle,
}

impl Io for NativeIo {
    fn request(
        &mut self,
        code: u32,
        input: &[u8],
        output: usize,
        timeout_ms: u32,
        read_only: bool,
        can_submit: Option<Check<'_>>,
    ) -> Result<Option<Vec<u8>>, Fault> {
        // Re-enumerating the device tree for every notification would stall
        // the input loop, so only mutations repeat the admission.
        if !read_only && !(self.is_current)() {
            return Err(Fault::AdmissionChanged);
        }
        let file = self
            .file
            .as_ref()
            .ok_or(Fault::Win32(ERROR_INVALID_HANDLE))?
            .as_raw_handle();
        // SAFETY: A manual-reset, initially unsignaled, unnamed event.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(Fault::Win32(last_error()));
        }
        // SAFETY: CreateEventW returned an owned handle.
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        let mut request = Box::new(Request {
            overlapped: OVERLAPPED {
                hEvent: event.as_raw_handle(),
                ..OVERLAPPED::default()
            },
            input: {
                // Never an empty allocation, as managed allocates at least a byte.
                let mut buffer = vec![0; input.len().max(1)];
                buffer[..input.len()].copy_from_slice(input);
                buffer
            },
            output: vec![0; output.max(1)],
            _event: event,
        });
        if let Some(check) = can_submit
            && !check()
        {
            return Err(Fault::Deferred);
        }
        let event = request.overlapped.hEvent;
        let overlapped: *mut OVERLAPPED = &mut request.overlapped;
        // SAFETY: The buffers and OVERLAPPED are boxed and outlive the
        // request: it completes, or cancels, before `request` drops, or the
        // process ends.
        let immediate = unsafe {
            DeviceIoControl(
                file,
                code,
                request.input.as_ptr().cast(),
                input.len() as u32,
                request.output.as_mut_ptr().cast(),
                output as u32,
                null_mut(),
                overlapped,
            )
        } != 0;
        if !immediate {
            let error = last_error();
            if error != ERROR_IO_PENDING {
                return Err(Fault::Win32(error));
            }
        }
        // SAFETY: The event is the request's own.
        let timed_out =
            !immediate && unsafe { WaitForSingleObject(event, timeout_ms) } != WAIT_OBJECT_0;
        if timed_out {
            // SAFETY: Cancels only this request on this file.
            unsafe { CancelIoEx(file, overlapped) };
            // SAFETY: The event is the request's own.
            if unsafe { WaitForSingleObject(event, CANCEL_WAIT_MS) } != WAIT_OBJECT_0 {
                // Windows still owns the buffers; nothing may free them.
                std::process::abort();
            }
        }
        let mut count = 0u32;
        // SAFETY: The request completed; the call reads its final status.
        if unsafe { GetOverlappedResult(file, overlapped, &mut count, 0) } == 0 {
            let error = last_error();
            if timed_out && read_only && error == ERROR_OPERATION_ABORTED {
                return Ok(None);
            }
            return Err(Fault::Win32(error));
        }
        if timed_out && !read_only {
            return Err(Fault::TimedOut);
        }
        if count as usize != output {
            return Err(Fault::Length);
        }
        request.output.truncate(output);
        Ok(Some(std::mem::take(&mut request.output)))
    }

    fn close(&mut self) -> Result<(), Fault> {
        self.file = None;
        Ok(())
    }
}

/// Managed `RazerKeyboardHookMutationGate`'s mutex name.
pub const MUTATION_GATE: &str = r"Local\OpenBlade.KeyboardDriver.HookMutation";
const GATE_WAIT_MS: u32 = 5_000;

/// Why the gate was not entered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GateFault {
    /// Another worker held the hook table for five seconds.
    Busy,
    /// Its previous owner ended inside a mutation, which may have been
    /// submitted: this attempt stops, and journals and a later independent
    /// read decide recovery.
    Abandoned,
    Win32(u32),
}

/// Serializes global hook-table mutations across feature workers. Not
/// `Send`: a mutex is released only by the thread that entered it.
pub struct MutationGate {
    mutex: OwnedHandle,
    _thread_affine: PhantomData<*const ()>,
}

impl MutationGate {
    pub fn enter() -> Result<Self, GateFault> {
        let name = wide(MUTATION_GATE);
        // SAFETY: The name is NUL-terminated; the mutex starts unowned.
        let raw = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if raw.is_null() {
            return Err(GateFault::Win32(last_error()));
        }
        // SAFETY: CreateMutexW returned an owned handle.
        let mutex = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: Waits on the handle just opened.
        match unsafe { WaitForSingleObject(mutex.as_raw_handle(), GATE_WAIT_MS) } {
            WAIT_OBJECT_0 => Ok(Self {
                mutex,
                _thread_affine: PhantomData,
            }),
            WAIT_ABANDONED => {
                // SAFETY: This thread owns the abandoned mutex now.
                unsafe { ReleaseMutex(mutex.as_raw_handle()) };
                Err(GateFault::Abandoned)
            }
            WAIT_TIMEOUT => Err(GateFault::Busy),
            _ => Err(GateFault::Win32(last_error())),
        }
    }
}

impl Drop for MutationGate {
    fn drop(&mut self) {
        // SAFETY: This thread owns the mutex it entered.
        unsafe { ReleaseMutex(self.mutex.as_raw_handle()) };
    }
}
