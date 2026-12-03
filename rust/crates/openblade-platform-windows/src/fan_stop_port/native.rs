//! The Win32 InpOut device: its zero-access overlapped open and one
//! overlapped `DeviceIoControl` per request. Compile-only in tests: nothing
//! here runs without the installed driver.
#![allow(unsafe_code)]

use super::{Completion, DeviceIo, Issued, PendingIo, Request};
use core::{cell::UnsafeCell, time::Duration};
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

/// The owned `\\.\inpoutx64` handle.
#[derive(Debug)]
pub(super) struct Device(OwnedHandle);

impl Device {
    /// Managed `OpenDevice`: no access rights, share read, write and
    /// delete, existing only; overlapped so every wait is bounded.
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

/// One request's buffers, event and `OVERLAPPED`, at a stable address
/// that the driver may use until terminal completion.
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

/// An in-flight IOCTL on a device handle that outlives it.
pub(super) struct Pending {
    storage: Option<Box<Storage>>,
    device: RawHandle,
}

impl Drop for Pending {
    fn drop(&mut self) {
        // Dropped before terminal completion: the driver may still write
        // this storage, so it is never freed.
        if let Some(storage) = self.storage.take() {
            Box::leak(storage);
        }
    }
}

impl Pending {
    /// The terminal result, freeing the storage it returned, or `None`
    /// while the IOCTL is incomplete.
    fn take_result(&mut self) -> Option<Completion> {
        let completion = self.storage.as_ref()?.result(self.device)?;
        drop(self.storage.take());
        Some(completion)
    }
}

impl PendingIo for Pending {
    fn wait(&mut self, timeout: Duration) -> Option<Completion> {
        let storage = self.storage.as_ref()?;
        // Whole milliseconds, rounded up, and never INFINITE.
        let milliseconds = u32::try_from(timeout.as_nanos().div_ceil(1_000_000))
            .unwrap_or(INFINITE - 1)
            .min(INFINITE - 1);
        // SAFETY: the operation owns this event until terminal completion.
        if unsafe { WaitForSingleObject(storage.event.as_raw_handle(), milliseconds) }
            != WAIT_OBJECT_0
        {
            return None;
        }
        self.take_result()
    }

    fn cancel(&mut self) {
        if let Some(storage) = &self.storage {
            // SAFETY: targets this operation on its original handle; its
            // storage stays allocated whether or not cancellation lands.
            unsafe { CancelIoEx(self.device, storage.overlapped.get()) };
        }
    }

    fn abandon(self) {
        // Drop leaks the storage of an incomplete operation.
    }
}

impl DeviceIo for Device {
    type Pending = Pending;

    fn issue(&mut self, request: &Request) -> Issued<Pending> {
        let storage = match Storage::new(request) {
            Ok(storage) => storage,
            Err(native_error) => return Issued::Unsent(native_error),
        };
        let device = self.0.as_raw_handle();
        let (output, output_length) = if request.reads {
            (storage.output.get().cast(), 1)
        } else {
            (null_mut(), 0)
        };
        // SAFETY: the live device handle; the boxed storage owns the input,
        // output and OVERLAPPED at stable addresses until terminal
        // completion, or for the process lifetime once abandoned.
        let issued = unsafe {
            DeviceIoControl(
                device,
                request.code,
                storage.input.as_ptr().cast(),
                request.input().len() as u32,
                output,
                output_length,
                null_mut(),
                storage.overlapped.get(),
            )
        } != 0;
        let native_error = if issued { 0 } else { last_error() };
        if !issued && native_error != ERROR_IO_PENDING {
            // The driver refused the call outright; nothing is in flight.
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
