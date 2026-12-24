//! The Win32 InpOut device: its zero-access overlapped open and one
//! overlapped `DeviceIoControl` per request. Only [`Device::open`] names
//! `\\.\inpoutx64`, and no test calls it: the tests drive the same request
//! machinery over a private temporary file's handle.
#![allow(unsafe_code)]

use super::{Completion, DeviceIo, Issued, PendingIo, Request};
use core::{cell::UnsafeCell, ptr::NonNull, time::Duration};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle, RawHandle},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, GetLastError, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    },
    System::{
        IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, INFINITE, WaitForSingleObject},
    },
};

/// The fixed device managed opens.
const DEVICE: &str = r"\\.\inpoutx64";

fn last_error() -> u32 {
    // SAFETY: reads the calling thread's last-error value.
    unsafe { GetLastError() }
}

/// `timeout` as a `WaitForSingleObject` interval: whole milliseconds,
/// rounded up so a sub-millisecond budget still waits, and never
/// `INFINITE`.
fn wait_milliseconds(timeout: Duration) -> u32 {
    u32::try_from(timeout.as_nanos().div_ceil(1_000_000))
        .map_or(INFINITE - 1, |milliseconds| milliseconds.min(INFINITE - 1))
}

/// The owned `\\.\inpoutx64` handle.
#[derive(Debug)]
pub(super) struct Device(OwnedHandle);

impl Device {
    /// Managed `OpenDevice`: no access rights, share read, write and
    /// delete, existing only; overlapped, so a request the driver pends
    /// can be bounded and cancelled.
    pub(super) fn open() -> Result<Self, u32> {
        let name: Vec<u16> = DEVICE.encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated name, no security attributes and no
        // template.
        let raw = unsafe {
            CreateFileW(
                name.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(last_error());
        }
        // SAFETY: a successful CreateFileW returned a uniquely owned handle.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(raw) }))
    }
}

/// One request's buffers, event and `OVERLAPPED`. From issue until its
/// terminal result is read it is owned through a raw pointer that the
/// kernel also holds, so it is never moved, and never freed before then.
struct Storage {
    overlapped: UnsafeCell<OVERLAPPED>,
    input: [u8; 3],
    output: UnsafeCell<u8>,
    event: OwnedHandle,
}

impl Storage {
    fn new(request: &Request) -> Result<Box<Self>, u32> {
        // SAFETY: an unnamed, unsecured, manual-reset, unsignaled event.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(last_error());
        }
        // SAFETY: a successful CreateEventW returned a uniquely owned handle.
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        #[cfg(test)]
        tests::live::allocated();
        Ok(Box::new(Self {
            overlapped: UnsafeCell::new(OVERLAPPED {
                hEvent: event.as_raw_handle(),
                ..OVERLAPPED::default()
            }),
            input: request.input,
            output: UnsafeCell::new(0),
            event,
        }))
    }

    /// The terminal result through `GetOverlappedResult` without waiting,
    /// or `None` while the IOCTL is incomplete.
    fn result(&self, device: RawHandle) -> Option<Completion> {
        let mut bytes = 0;
        // SAFETY: the device handle and this storage are live; no wait.
        let succeeded =
            unsafe { GetOverlappedResult(device, self.overlapped.get(), &mut bytes, 0) } != 0;
        let native_error = if succeeded { 0 } else { last_error() };
        if native_error == ERROR_IO_INCOMPLETE {
            return None;
        }
        Some(Completion {
            succeeded,
            bytes_returned: bytes,
            // SAFETY: terminal completion returned the output to this owner.
            value: unsafe { *self.output.get() },
            native_error,
        })
    }
}

#[cfg(test)]
impl Drop for Storage {
    fn drop(&mut self) {
        tests::live::freed();
    }
}

/// Frees storage that no I/O references any more.
///
/// # Safety
/// `storage` came from a leaked `Box` and is freed once, after the kernel
/// is done with it: the IOCTL never started or reached terminal completion.
unsafe fn free(storage: NonNull<Storage>) {
    // SAFETY: the caller's contract.
    drop(unsafe { Box::from_raw(storage.as_ptr()) });
}

/// An in-flight IOCTL on a device handle that outlives it. Dropping it
/// before terminal completion leaves its storage allocated for the process,
/// since the driver may still write it.
pub(super) struct Pending {
    /// The in-flight storage, until its terminal result is taken.
    storage: Option<NonNull<Storage>>,
    device: RawHandle,
}

impl Pending {
    /// The terminal result, freeing the storage it returned, or `None`
    /// while the IOCTL is incomplete.
    fn take_result(&mut self) -> Option<Completion> {
        let storage = self.storage?;
        // SAFETY: in-flight storage stays allocated until it is freed here.
        let completion = unsafe { storage.as_ref() }.result(self.device)?;
        self.storage = None;
        // SAFETY: terminal completion: the kernel no longer uses it.
        unsafe { free(storage) };
        Some(completion)
    }
}

impl PendingIo for Pending {
    fn wait(&mut self, timeout: Duration) -> Option<Completion> {
        let storage = self.storage?;
        // SAFETY: in-flight storage stays allocated; the operation owns its
        // event until terminal completion.
        let event = unsafe { storage.as_ref() }.event.as_raw_handle();
        // SAFETY: a live event handle and a bounded interval.
        if unsafe { WaitForSingleObject(event, wait_milliseconds(timeout)) } != WAIT_OBJECT_0 {
            return None;
        }
        self.take_result()
    }

    fn cancel(&mut self) {
        if let Some(storage) = self.storage {
            // SAFETY: targets this operation on its original handle; its
            // storage stays allocated whether or not cancellation lands.
            unsafe { CancelIoEx(self.device, storage.as_ref().overlapped.get()) };
        }
    }

    fn abandon(self) {
        // The storage of an incomplete operation is never freed.
    }
}

impl DeviceIo for Device {
    type Pending = Pending;

    fn issue(&mut self, request: &Request) -> Issued<Pending> {
        let storage = match Storage::new(request) {
            Ok(storage) => NonNull::from(Box::leak(storage)),
            Err(native_error) => return Issued::Unsent(native_error),
        };
        // SAFETY: just allocated; freed only through `free`.
        let buffers = unsafe { storage.as_ref() };
        let device = self.0.as_raw_handle();
        let (output, output_length) = if request.reads {
            (buffers.output.get().cast(), 1)
        } else {
            (null_mut(), 0)
        };
        // SAFETY: the live device handle; the storage owns the input,
        // output and OVERLAPPED at stable addresses until terminal
        // completion, or for the process lifetime once abandoned.
        let issued = unsafe {
            DeviceIoControl(
                device,
                request.code,
                buffers.input.as_ptr().cast(),
                request.input().len() as u32,
                output,
                output_length,
                null_mut(),
                buffers.overlapped.get(),
            )
        } != 0;
        let native_error = if issued { 0 } else { last_error() };
        if !issued && native_error != ERROR_IO_PENDING {
            // The driver refused the call outright; nothing is in flight.
            // SAFETY: no I/O references the storage.
            unsafe { free(storage) };
            return Issued::Done(Completion {
                succeeded: false,
                bytes_returned: 0,
                value: 0,
                native_error,
            });
        }
        let mut pending = Pending {
            storage: Some(storage),
            device,
        };
        if issued {
            // Completed synchronously: the result is already terminal, with
            // no wait on the event.
            if let Some(completion) = pending.take_result() {
                return Issued::Done(completion);
            }
        }
        Issued::Pending(pending)
    }

    fn close(self) -> Result<(), u32> {
        let raw = self.0.into_raw_handle();
        // SAFETY: the handle was uniquely owned and is closed exactly once.
        if unsafe { CloseHandle(raw) } == 0 {
            Err(last_error())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;
