//! The laptop control HID transport, behind the `control-hid-feature-report`
//! feature: one HID collection opened by interface path, its metadata, and
//! overlapped feature reports.
//!
//! Callers select the exact collection and compare [`HidHandle::describe`]
//! with their reviewed identity (vendor, product, usage page, usage and the
//! contract's feature report length); this module admits nothing itself,
//! neither a collection nor a command. A set sends a [`FeatureReport`], which
//! each caller implements for its own typed requests; the caller's review of
//! those requests is the only command gate. There is no input or output
//! report path.
//!
//! [`FeatureOperation`] owns its buffer, event and `OVERLAPPED` from issue
//! to terminal completion, bound to the handle it was issued on: one
//! dropped while outstanding leaks its storage instead of freeing memory
//! Windows may still write. A caller that cannot prove completion keeps
//! (forgets) its handle and operation, as the Service does. [`HidHandle`]
//! stops its removal callbacks before closing the handle, and
//! [`HidHandle::retire`] reports whether that unregistration succeeded.
//!
//! The Fan Stop admission's zero-access identity reader
//! (`fan_stop_admission::hid`) stays separate: it opens without
//! `FILE_FLAG_OVERLAPPED` and without a removal watch, and maps its
//! failures to managed's HRESULT classes rather than to [`io::Error`].
#![allow(unsafe_code)]

use std::{
    cell::UnsafeCell,
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    ptr::{NonNull, null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Devices::{
        DeviceAndDriverInstallation::{
            CM_MapCrToWin32Err, CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEQUERYREMOVE,
            CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE, CM_NOTIFY_ACTION_DEVICEREMOVEPENDING,
            CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0_1,
            CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE, CM_Register_Notification,
            CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
        },
        HumanInterfaceDevice::{
            HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData,
            HidD_GetAttributes, HidD_GetPreparsedData, HidP_GetCaps, PHIDP_PREPARSED_DATA,
        },
    },
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_GEN_FAILURE, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING,
        ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    },
    System::{
        IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, INFINITE, WaitForSingleObject},
    },
};

// HID class transport requests for one feature report.
const IOCTL_HID_SET_FEATURE: u32 = 0x000B0191;
const IOCTL_HID_GET_FEATURE: u32 = 0x000B0192;

/// The desired access of managed's operational open
/// (`WindowsRazerHidEvidenceEvaluator.OperationalOpenParameters`).
const READ_WRITE: u32 = GENERIC_READ | GENERIC_WRITE;

/// One `CreateFileW` request. Managed's `OperationalOpenParameters` and
/// `MetadataOnlyOpenParameters` differ only in their desired access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct OpenParameters {
    desired_access: u32,
    share_mode: u32,
    disposition: u32,
    flags: u32,
}

impl OpenParameters {
    /// Every open shares read and write, opens an existing collection and
    /// is overlapped.
    const fn with_access(desired_access: u32) -> Self {
        Self {
            desired_access,
            share_mode: FILE_SHARE_READ | FILE_SHARE_WRITE,
            disposition: OPEN_EXISTING,
            flags: FILE_FLAG_OVERLAPPED,
        }
    }
}

/// The access a [`HidHandle`] is opened with. Every open shares read and
/// write: shared OS access is not proof of sole ownership, so callers hold
/// their own process fence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HidAccess {
    /// Zero access.
    Metadata,
    /// Read and write, or no handle (managed's matrix writer,
    /// `WindowsPid02E0MatrixFeatureOpener`, which refuses a collection it
    /// can open only with zero access).
    ReadWrite,
    /// Read and write; when Windows denies that open with
    /// `ERROR_ACCESS_DENIED`, and only then, zero access with the same share
    /// mode and flags. Feature IOCTLs need no data access, so either handle
    /// carries feature reports. This is managed's control-collection open
    /// (`WindowsRazerHidEvidenceEvaluator`, `ReadyWithAccessFallback`): the
    /// usage 1/2 control collection is a Mouse-class device under
    /// `mouclass`, which Windows opens for its own input, so a read/write
    /// open of it can be denied.
    ReadWriteOrMetadata,
}

/// The access a [`HidHandle`] holds: which open succeeded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HidOpened {
    /// Zero access, as [`HidAccess::Metadata`] asked.
    Metadata,
    /// Read and write.
    ReadWrite,
    /// Zero access after the read/write open was denied (managed
    /// `ReadyWithAccessFallback`).
    AccessFallback,
}

/// Both opens of [`HidAccess::ReadWriteOrMetadata`] failed: the denied
/// read/write open and the zero-access one. An open error carries it as its
/// inner error, with the zero-access failure's kind.
#[derive(Debug)]
pub struct AccessFallbackFailed {
    pub read_write: io::Error,
    pub metadata: io::Error,
}

impl std::fmt::Display for AccessFallbackFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "read/write HID open denied ({}); zero-access open failed ({})",
            self.read_write, self.metadata
        )
    }
}

impl std::error::Error for AccessFallbackFailed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.metadata)
    }
}

/// The opens `access` asks for, each through `create`: one open for
/// [`HidAccess::Metadata`] and [`HidAccess::ReadWrite`]; for
/// [`HidAccess::ReadWriteOrMetadata`], read/write, then zero access after
/// `ERROR_ACCESS_DENIED` only.
fn open_as<H>(
    access: HidAccess,
    mut create: impl FnMut(OpenParameters) -> io::Result<H>,
) -> io::Result<(H, HidOpened)> {
    match access {
        HidAccess::Metadata => Ok((create(OpenParameters::with_access(0))?, HidOpened::Metadata)),
        HidAccess::ReadWrite => Ok((
            create(OpenParameters::with_access(READ_WRITE))?,
            HidOpened::ReadWrite,
        )),
        HidAccess::ReadWriteOrMetadata => open_with_access_fallback(create),
    }
}

fn open_with_access_fallback<H>(
    mut create: impl FnMut(OpenParameters) -> io::Result<H>,
) -> io::Result<(H, HidOpened)> {
    let read_write = match create(OpenParameters::with_access(READ_WRITE)) {
        Ok(handle) => return Ok((handle, HidOpened::ReadWrite)),
        Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => error,
        Err(error) => return Err(error),
    };
    match create(OpenParameters::with_access(0)) {
        Ok(handle) => Ok((handle, HidOpened::AccessFallback)),
        Err(metadata) => Err(io::Error::new(
            metadata.kind(),
            AccessFallbackFailed {
                read_write,
                metadata,
            },
        )),
    }
}

/// The opened collection's attributes and capabilities.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HidDescriptor {
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub feature_report_byte_length: u16,
    pub version_number: u16,
}

/// A request a caller encodes as one complete `N`-byte feature report,
/// report ID first.
pub trait FeatureReport<const N: usize> {
    fn feature_report(&self) -> [u8; N];
}

/// One opened HID collection. Removal is watched from open until drop.
pub struct HidHandle {
    // Stop callbacks before closing the handle registered with ConfigMgr.
    removal: RemovalWatch,
    file: OwnedHandle,
    opened: HidOpened,
}

impl HidHandle {
    /// Opens `path` for overlapped I/O, noninheritable, sharing read and
    /// write, and registers for its removal. Whatever access it holds, the
    /// caller admits the opened collection through [`Self::describe`].
    pub fn open(path: &str, access: HidAccess) -> io::Result<Self> {
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let (file, opened) = open_as(access, |parameters| create_file(&path, parameters))?;
        let removal = RemovalWatch::register(&file)?;
        Ok(Self {
            removal,
            file,
            opened,
        })
    }

    /// The access this handle holds, for diagnostics.
    pub fn opened(&self) -> HidOpened {
        self.opened
    }

    /// The collection's attributes and capabilities, read from this handle.
    /// Fails if its removal was observed before or after the reads.
    pub fn describe(&self) -> io::Result<HidDescriptor> {
        self.removal.check()?;
        let raw = self.file.as_raw_handle();
        let mut attributes = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // SAFETY: The handle is borrowed for the call; the output is initialized.
        if !unsafe { HidD_GetAttributes(raw, &mut attributes) } {
            return Err(io::Error::last_os_error());
        }

        let mut preparsed = 0;
        // SAFETY: The handle is still live and the output is writable.
        if !unsafe { HidD_GetPreparsedData(raw, &mut preparsed) } {
            return Err(io::Error::last_os_error());
        }
        if preparsed == 0 {
            return Err(blocked("missing HID preparsed data"));
        }
        let preparsed = PreparsedData(preparsed);
        let mut caps = HIDP_CAPS::default();
        // SAFETY: PreparsedData owns this pointer through the call.
        if unsafe { HidP_GetCaps(preparsed.0, &mut caps) } != HIDP_STATUS_SUCCESS {
            return Err(blocked("failed to read HID caps"));
        }
        self.removal.check()?;
        Ok(HidDescriptor {
            vendor_id: attributes.VendorID,
            product_id: attributes.ProductID,
            usage_page: caps.UsagePage,
            usage: caps.Usage,
            feature_report_byte_length: caps.FeatureReportByteLength,
            version_number: attributes.VersionNumber,
        })
    }

    /// Unregisters the removal watch, draining its callbacks; the handle
    /// closes on drop. An error keeps the watch's context allocated.
    pub fn retire(&mut self) -> io::Result<()> {
        self.removal.unregister()
    }
}

/// One `CreateFileW` of the NUL-terminated `path` with `parameters`.
fn create_file(path: &[u16], parameters: OpenParameters) -> io::Result<OwnedHandle> {
    // SAFETY: The path is NUL-terminated. Null security attributes make
    // the returned handle noninheritable.
    let raw = unsafe {
        CreateFileW(
            path.as_ptr(),
            parameters.desired_access,
            parameters.share_mode,
            null(),
            parameters.disposition,
            parameters.flags,
            null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateFileW returned an owned file handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn blocked(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

/// One overlapped feature report of `N` bytes: a set of a
/// [`FeatureReport`], or a get into a zeroed buffer. It is issued once,
/// and is bound from then on to the handle it was issued on: every later
/// call names that handle, which proves it is still open.
pub struct FeatureOperation<const N: usize> {
    storage: NonNull<Storage<N>>,
    /// The handle the report was issued on.
    issued_on: Option<RawHandle>,
    sending: bool,
    synchronous: bool,
    cancel_requested: bool,
    outstanding: bool,
}

impl<const N: usize> FeatureOperation<N> {
    /// A set of `report`, prepared but not issued: an error here sent
    /// nothing.
    pub fn set(report: &impl FeatureReport<N>) -> io::Result<Self> {
        Self::new(report.feature_report(), true)
    }

    /// A get, prepared but not issued: an error here sent nothing.
    pub fn get() -> io::Result<Self> {
        Self::new([0; N], false)
    }

    fn storage(&self) -> &Storage<N> {
        // SAFETY: this allocation is owned by the operation and kept through
        // terminal completion. Win32 can only access its UnsafeCell fields.
        unsafe { self.storage.as_ref() }
    }

    fn new(buffer: [u8; N], sending: bool) -> io::Result<Self> {
        // SAFETY: An unnamed, private, manual-reset event owned by this operation.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Successful CreateEventW returned an owned handle.
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        Ok(Self {
            storage: NonNull::new(Box::into_raw(Box::new(Storage {
                buffer: UnsafeCell::new(buffer),
                overlapped: UnsafeCell::new(OVERLAPPED {
                    hEvent: event.as_raw_handle(),
                    ..OVERLAPPED::default()
                }),
                event,
            })))
            .expect("Box has a nonnull allocation"),
            issued_on: None,
            sending,
            synchronous: false,
            cancel_requested: false,
            outstanding: false,
        })
    }

    /// Issues the IOCTL on `handle`, which the operation is bound to from
    /// then on. An error is the driver's refusal of a call that reached it,
    /// or a refusal to issue an operation again while it is outstanding:
    /// Windows still owns its buffer and `OVERLAPPED`.
    pub fn issue(&mut self, handle: &HidHandle) -> io::Result<()> {
        let (storage, sending) = (self.storage, self.sending);
        self.issue_with(handle, |raw| {
            // SAFETY: The operation keeps this allocation through terminal
            // completion; Win32 only accesses its UnsafeCell fields.
            let storage = unsafe { storage.as_ref() };
            submit(raw, storage, sending)
        })
    }

    /// [`Self::issue`] around `submit`, which issues the IOCTL on the raw
    /// handle and reports whether it completed synchronously: refuses a
    /// second issue while one is outstanding and, once `submit` succeeds,
    /// binds the operation to `handle`.
    fn issue_with(
        &mut self,
        handle: &HidHandle,
        submit: impl FnOnce(RawHandle) -> io::Result<bool>,
    ) -> io::Result<()> {
        if self.outstanding {
            return Err(io::Error::other(
                "the feature report is already outstanding",
            ));
        }
        let raw = handle.file.as_raw_handle();
        self.synchronous = submit(raw)?;
        self.outstanding = true;
        self.issued_on = Some(raw);
        Ok(())
    }

    /// Panics unless `handle` is the one this operation was issued on:
    /// completion or cancellation on another handle would read another
    /// operation's result or cancel nothing.
    fn check_bound(&self, handle: &HidHandle) {
        if let Some(issued_on) = self.issued_on {
            assert!(
                issued_on == handle.file.as_raw_handle(),
                "a feature report is completed or cancelled only on the handle it was issued on"
            );
        }
    }

    /// The terminal result of `slot`'s operation on `handle`, taking it, or
    /// `None` while it is still pending. Never blocks.
    pub fn complete(
        handle: &HidHandle,
        slot: &mut Option<Self>,
    ) -> Option<io::Result<(usize, [u8; N])>> {
        let operation = slot.as_ref()?;
        operation.check_bound(handle);
        // SAFETY: The operation owns this event throughout the nonblocking wait.
        if !operation.synchronous
            && unsafe { WaitForSingleObject(operation.storage().event.as_raw_handle(), 0) }
                != WAIT_OBJECT_0
        {
            return None;
        }
        let mut bytes = 0;
        // SAFETY: All operation storage and the original handle are still live.
        let ok = unsafe {
            GetOverlappedResult(
                handle.file.as_raw_handle(),
                operation.storage().overlapped.get(),
                &mut bytes,
                0,
            )
        };
        let error = if ok == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_IO_INCOMPLETE as i32) {
                return None;
            }
            Some(error)
        } else {
            None
        };
        let mut operation = slot.take().expect("operation was polled");
        operation.outstanding = false;
        Some(match error {
            Some(error) => Err(error),
            // SAFETY: Terminal completion returned the buffer to this owner.
            None => Ok((bytes as usize, unsafe { *operation.storage().buffer.get() })),
        })
    }

    /// Requests cancellation of `slot`'s operation on `handle`, once.
    pub fn cancel(handle: &HidHandle, slot: &mut Option<Self>) {
        let Some(operation) = slot.as_mut() else {
            return;
        };
        operation.check_bound(handle);
        if operation.cancel_requested {
            return;
        }
        operation.cancel_requested = true;
        // SAFETY: Targets the operation on its original handle. All storage
        // remains owned even when cancellation races with completion or fails.
        unsafe {
            CancelIoEx(
                handle.file.as_raw_handle(),
                operation.storage().overlapped.get(),
            )
        };
    }

    /// Blocks on the operation's completion event until `slot`'s operation
    /// completes or until `deadline`, leaving it in `slot` (`None`).
    pub fn wait(
        handle: &HidHandle,
        slot: &mut Option<Self>,
        deadline: Instant,
    ) -> Option<io::Result<(usize, [u8; N])>> {
        loop {
            if let Some(completion) = Self::complete(handle, slot) {
                return Some(completion);
            }
            let operation = slot.as_ref()?;
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            // SAFETY: The operation owns this event throughout the wait.
            unsafe {
                WaitForSingleObject(
                    operation.storage().event.as_raw_handle(),
                    wait_milliseconds(deadline - now),
                )
            };
        }
    }

    /// Cancels `slot`'s operation and waits until `until` for its terminal
    /// completion: whether none remains outstanding. One that does keeps its
    /// storage, and its caller must keep the handle.
    pub fn drain(handle: &HidHandle, slot: &mut Option<Self>, until: Instant) -> bool {
        Self::cancel(handle, slot);
        Self::wait(handle, slot, until);
        slot.is_none()
    }
}

/// Issues one feature IOCTL over `storage` on `raw`: whether it completed
/// synchronously, or the driver's refusal. Pending is not an error.
fn submit<const N: usize>(raw: RawHandle, storage: &Storage<N>, sending: bool) -> io::Result<bool> {
    let length = N as u32;
    let frame = storage.buffer.get().cast();
    // SAFETY: The caller's retained handle is live. The stable allocation
    // owns buffer, event and OVERLAPPED until terminal completion.
    let result = unsafe {
        if sending {
            DeviceIoControl(
                raw,
                IOCTL_HID_SET_FEATURE,
                frame,
                length,
                null_mut(),
                0,
                null_mut(),
                storage.overlapped.get(),
            )
        } else {
            DeviceIoControl(
                raw,
                IOCTL_HID_GET_FEATURE,
                null(),
                0,
                frame,
                length,
                null_mut(),
                storage.overlapped.get(),
            )
        }
    };
    if result == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(error);
        }
    }
    Ok(result != 0)
}

/// `remaining`, rounded up to whole milliseconds so a wait never returns
/// early and spins, and kept below `INFINITE`.
fn wait_milliseconds(remaining: Duration) -> u32 {
    u32::try_from(remaining.as_nanos().div_ceil(1_000_000))
        .unwrap_or(u32::MAX)
        .min(INFINITE - 1)
}

impl<const N: usize> Drop for FeatureOperation<N> {
    fn drop(&mut self) {
        if !self.outstanding {
            // SAFETY: The operation is the sole owner of this allocation.
            // Win32 never acquired it, or terminal completion returned it.
            unsafe { drop(Box::from_raw(self.storage.as_ptr())) };
        }
    }
}

struct Storage<const N: usize> {
    buffer: UnsafeCell<[u8; N]>,
    overlapped: UnsafeCell<OVERLAPPED>,
    event: OwnedHandle,
}

struct PreparsedData(PHIDP_PREPARSED_DATA);

impl Drop for PreparsedData {
    fn drop(&mut self) {
        // SAFETY: This pointer came from HidD_GetPreparsedData and is freed once.
        unsafe { HidD_FreePreparsedData(self.0) };
    }
}

struct RemovalWatch {
    registration: HCMNOTIFICATION,
    revoked: *mut AtomicBool,
}

impl RemovalWatch {
    fn register(file: &OwnedHandle) -> io::Result<Self> {
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
            ..Default::default()
        };
        filter.u.DeviceHandle = CM_NOTIFY_FILTER_0_1 {
            hTarget: file.as_raw_handle(),
        };
        let revoked = Box::into_raw(Box::new(AtomicBool::new(false)));
        let mut registration = null_mut();
        // SAFETY: The callback sees only a stable atomic, which remains
        // allocated until unregistration completes.
        let result = unsafe {
            CM_Register_Notification(&filter, revoked.cast(), Some(notify), &mut registration)
        };
        if result != CR_SUCCESS {
            // SAFETY: No registration owns the context on failure.
            unsafe { drop(Box::from_raw(revoked)) };
            // SAFETY: Both arguments are scalar error codes.
            let error = unsafe { CM_MapCrToWin32Err(result, ERROR_GEN_FAILURE) };
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        Ok(Self {
            registration,
            revoked,
        })
    }

    fn check(&self) -> io::Result<()> {
        // A retired watch observes nothing, so it proves nothing either.
        // SAFETY: A registered watch's allocation lives until unregistration.
        if self.registration.is_null() || unsafe { (*self.revoked).load(Ordering::Acquire) } {
            return Err(blocked("opened HID removal was observed"));
        }
        Ok(())
    }

    fn unregister(&mut self) -> io::Result<()> {
        if self.registration.is_null() {
            return Ok(());
        }
        // SAFETY: The callback only touches its atomic. It never waits on
        // this thread or accesses the file handle.
        let result = unsafe { CM_Unregister_Notification(self.registration) };
        if result != CR_SUCCESS {
            // SAFETY: Both arguments are scalar error codes.
            let error = unsafe { CM_MapCrToWin32Err(result, ERROR_GEN_FAILURE) };
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        self.registration = null_mut();
        // SAFETY: Unregistration drained callbacks.
        unsafe { drop(Box::from_raw(self.revoked)) };
        Ok(())
    }
}

impl Drop for RemovalWatch {
    fn drop(&mut self) {
        // Keep the callback context alive if retirement fails.
        let _ = self.unregister();
    }
}

unsafe extern "system" fn notify(
    _registration: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _data: *const CM_NOTIFY_EVENT_DATA,
    _data_size: u32,
) -> u32 {
    if matches!(
        action,
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE
            | CM_NOTIFY_ACTION_DEVICEREMOVEPENDING
            | CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE
    ) {
        // SAFETY: The registered context is an AtomicBool, retained until
        // unregistration drains all callbacks.
        unsafe { (*context.cast::<AtomicBool>()).store(true, Ordering::Release) };
    }
    ERROR_SUCCESS
}

#[cfg(test)]
mod tests;
