//! Scripted values only: no test opens a HID collection or issues an IOCTL.
use super::*;

struct Request([u8; 4]);

impl FeatureReport<4> for Request {
    fn feature_report(&self) -> [u8; 4] {
        self.0
    }
}

fn buffer<const N: usize>(operation: &FeatureOperation<N>) -> [u8; N] {
    // SAFETY: The operation was never issued, so Win32 never acquired it.
    unsafe { *operation.storage().buffer.get() }
}

#[test]
fn a_set_carries_its_requests_encoded_report_and_a_get_a_zeroed_buffer() {
    let set = FeatureOperation::set(&Request([0, 7, 0x8c, 1])).unwrap();
    assert!(set.sending && !set.outstanding && !set.synchronous && !set.cancel_requested);
    assert_eq!(buffer(&set), [0, 7, 0x8c, 1]);

    let get = FeatureOperation::<4>::get().unwrap();
    assert!(!get.sending && !get.outstanding);
    assert_eq!(buffer(&get), [0; 4]);
}

/// Runs `access`'s opens over scripted results: each open records its
/// parameters and takes the next result.
fn open_as_scripted(
    access: HidAccess,
    results: Vec<io::Result<&'static str>>,
) -> (io::Result<(&'static str, HidOpened)>, Vec<OpenParameters>) {
    let mut results = results.into_iter();
    let mut opens = Vec::new();
    let opened = open_as(access, |parameters| {
        opens.push(parameters);
        results.next().expect("no more opens are scripted")
    });
    (opened, opens)
}

/// The control collection's opens, as their desired accesses.
fn open_scripted(
    results: Vec<io::Result<&'static str>>,
) -> (io::Result<(&'static str, HidOpened)>, Vec<u32>) {
    let (opened, opens) = open_as_scripted(HidAccess::ReadWriteOrMetadata, results);
    for parameters in &opens {
        assert_eq!(
            *parameters,
            OpenParameters::with_access(parameters.desired_access)
        );
    }
    (
        opened,
        opens
            .iter()
            .map(|parameters| parameters.desired_access)
            .collect(),
    )
}

fn os(code: u32) -> io::Error {
    io::Error::from_raw_os_error(code as i32)
}

#[test]
fn every_open_uses_managed_open_parameters() {
    // `OperationalOpenParameters`: GENERIC_READ | GENERIC_WRITE,
    // FileShare.ReadWrite, OPEN_EXISTING, FILE_FLAG_OVERLAPPED.
    assert_eq!(
        OpenParameters::with_access(READ_WRITE),
        OpenParameters {
            desired_access: 0xC000_0000,
            share_mode: 3,
            disposition: 3,
            flags: 0x4000_0000,
        }
    );
    // `MetadataOnlyOpenParameters`: the same with zero access.
    assert_eq!(
        OpenParameters::with_access(0),
        OpenParameters {
            desired_access: 0,
            share_mode: 3,
            disposition: 3,
            flags: 0x4000_0000,
        }
    );
}

#[test]
fn a_metadata_or_read_write_open_is_one_open_without_fallback() {
    for (access, desired, kind) in [
        (HidAccess::Metadata, 0, HidOpened::Metadata),
        (HidAccess::ReadWrite, READ_WRITE, HidOpened::ReadWrite),
    ] {
        let parameters = OpenParameters::with_access(desired);
        let (opened, opens) = open_as_scripted(access, vec![Ok("handle")]);
        assert_eq!(opened.unwrap(), ("handle", kind), "{access:?}");
        assert_eq!(opens, [parameters], "{access:?}");
        // A denied open is that open's error: the matrix writer's
        // read/write open never falls back.
        let (opened, opens) = open_as_scripted(access, vec![Err(os(ERROR_ACCESS_DENIED))]);
        assert_eq!(
            opened.unwrap_err().raw_os_error(),
            Some(ERROR_ACCESS_DENIED as i32),
            "{access:?}"
        );
        assert_eq!(opens, [parameters], "{access:?}");
    }
}

#[test]
fn the_control_open_falls_back_with_the_same_share_mode_and_flags() {
    let (opened, opens) = open_as_scripted(
        HidAccess::ReadWriteOrMetadata,
        vec![Err(os(ERROR_ACCESS_DENIED)), Ok("zero")],
    );
    assert_eq!(opened.unwrap(), ("zero", HidOpened::AccessFallback));
    assert_eq!(
        opens,
        [
            OpenParameters::with_access(READ_WRITE),
            OpenParameters::with_access(0)
        ]
    );
}

#[test]
fn a_read_write_open_needs_no_fallback() {
    let (opened, accesses) = open_scripted(vec![Ok("read-write")]);
    assert_eq!(opened.unwrap(), ("read-write", HidOpened::ReadWrite));
    assert_eq!(accesses, [READ_WRITE]);
}

#[test]
fn access_denied_falls_back_once_to_zero_access() {
    let (opened, accesses) = open_scripted(vec![Err(os(ERROR_ACCESS_DENIED)), Ok("zero")]);
    assert_eq!(opened.unwrap(), ("zero", HidOpened::AccessFallback));
    assert_eq!(accesses, [READ_WRITE, 0]);
}

#[test]
fn no_other_open_error_falls_back() {
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_GEN_FAILURE, ERROR_SHARING_VIOLATION,
    };
    for error in [
        os(ERROR_SHARING_VIOLATION),
        os(ERROR_FILE_NOT_FOUND),
        os(ERROR_GEN_FAILURE),
        io::Error::new(io::ErrorKind::PermissionDenied, "not a Win32 denial"),
    ] {
        let expected = (error.kind(), error.raw_os_error());
        let (opened, accesses) = open_scripted(vec![Err(error)]);
        let error = opened.unwrap_err();
        assert_eq!((error.kind(), error.raw_os_error()), expected);
        assert_eq!(accesses, [READ_WRITE]);
    }
}

#[test]
fn a_failed_fallback_reports_both_errors() {
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    let (opened, accesses) = open_scripted(vec![
        Err(os(ERROR_ACCESS_DENIED)),
        Err(os(ERROR_FILE_NOT_FOUND)),
    ]);
    assert_eq!(accesses, [READ_WRITE, 0]);
    let error = opened.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    let both = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<AccessFallbackFailed>())
        .expect("both errors are carried");
    assert_eq!(
        both.read_write.raw_os_error(),
        Some(ERROR_ACCESS_DENIED as i32)
    );
    assert_eq!(
        both.metadata.raw_os_error(),
        Some(ERROR_FILE_NOT_FOUND as i32)
    );
    let message = error.to_string();
    assert!(
        message.contains(&os(ERROR_ACCESS_DENIED).to_string())
            && message.contains(&os(ERROR_FILE_NOT_FOUND).to_string()),
        "{message}"
    );
}

/// A handle over an unnamed event instead of a HID collection, with no
/// removal registration: enough to bind operations, never to issue one.
fn unopened_handle() -> HidHandle {
    // SAFETY: An unnamed, private, manual-reset event.
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    assert!(!event.is_null());
    HidHandle {
        removal: RemovalWatch {
            registration: null_mut(),
            revoked: null_mut(),
        },
        // SAFETY: Successful CreateEventW returned an owned handle.
        file: unsafe { OwnedHandle::from_raw_handle(event) },
        opened: HidOpened::Metadata,
    }
}

/// An operation issued on `handle` through a submission that reports it
/// pending without sending anything.
fn outstanding_on(handle: &HidHandle) -> FeatureOperation<4> {
    let mut operation = FeatureOperation::get().unwrap();
    operation
        .issue_with(handle, |raw| {
            assert_eq!(raw, handle.file.as_raw_handle());
            Ok(false)
        })
        .unwrap();
    assert!(operation.outstanding && !operation.synchronous);
    operation
}

#[test]
fn a_refused_submission_leaves_the_operation_unissued_and_unbound() {
    let handle = unopened_handle();
    let mut operation = FeatureOperation::<4>::get().unwrap();
    let error = operation
        .issue_with(&handle, |_| Err(os(ERROR_GEN_FAILURE)))
        .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(ERROR_GEN_FAILURE as i32));
    assert!(!operation.outstanding);
    assert_eq!(operation.issued_on, None);
}

#[test]
fn an_outstanding_operation_is_not_issued_again() {
    let handle = unopened_handle();
    let mut operation = outstanding_on(&handle);
    // Refused before any IOCTL: the event handle would fail one.
    let error = operation.issue(&handle).unwrap_err();
    assert_eq!(error.raw_os_error(), None);
    assert_eq!(operation.issued_on, Some(handle.file.as_raw_handle()));
    // Its storage stays allocated for the Windows I/O it stands for.
    std::mem::forget(operation);
}

#[test]
fn a_pending_operation_completes_nothing_on_its_own_handle() {
    let handle = unopened_handle();
    let mut slot = Some(outstanding_on(&handle));
    assert!(FeatureOperation::complete(&handle, &mut slot).is_none());
    let deadline = Instant::now() + Duration::from_millis(20);
    assert!(FeatureOperation::wait(&handle, &mut slot, deadline).is_none());
    assert!(Instant::now() >= deadline);
    std::mem::forget(slot);
}

#[test]
#[should_panic(expected = "only on the handle it was issued on")]
fn completing_on_another_handle_panics() {
    let (issued, other) = (unopened_handle(), unopened_handle());
    let mut slot = Some(outstanding_on(&issued));
    FeatureOperation::complete(&other, &mut slot);
}

#[test]
#[should_panic(expected = "only on the handle it was issued on")]
fn cancelling_on_another_handle_panics() {
    let (issued, other) = (unopened_handle(), unopened_handle());
    let mut slot = Some(outstanding_on(&issued));
    FeatureOperation::cancel(&other, &mut slot);
}

#[test]
fn a_wait_rounds_up_to_whole_milliseconds_below_infinite() {
    assert_eq!(wait_milliseconds(Duration::ZERO), 0);
    assert_eq!(wait_milliseconds(Duration::from_micros(1)), 1);
    assert_eq!(wait_milliseconds(Duration::from_millis(5)), 5);
    assert_eq!(wait_milliseconds(Duration::from_micros(5_001)), 6);
    assert_eq!(wait_milliseconds(Duration::from_nanos(1)), 1);
    assert_eq!(wait_milliseconds(Duration::from_nanos(5_000_001)), 6);
    assert_eq!(wait_milliseconds(Duration::MAX), INFINITE - 1);
}

/// `STATUS_PENDING`, which an issued overlapped request holds in
/// `Internal` until the driver completes it.
const STATUS_PENDING: usize = 0x103;

#[test]
fn a_wait_wakes_on_its_completion_event_before_the_deadline() {
    use windows_sys::Win32::System::Threading::SetEvent;
    let handle = unopened_handle();
    let mut operation = FeatureOperation::<4>::get().unwrap();
    // SAFETY: Nothing is issued yet; the test owns the OVERLAPPED.
    unsafe { (*operation.storage().overlapped.get()).Internal = STATUS_PENDING };
    operation.issue_with(&handle, |_| Ok(false)).unwrap();
    let storage = operation.storage.as_ptr() as usize;
    let mut slot = Some(operation);
    // The driver's part, simulated: the reply, then the status and length,
    // then the event.
    let driver = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        let storage = storage as *const Storage<4>;
        // SAFETY: The operation stays outstanding, and its storage
        // allocated, until this event is signalled.
        unsafe {
            *(*storage).buffer.get() = [1, 2, 3, 4];
            let overlapped = (*storage).overlapped.get();
            (*overlapped).InternalHigh = 4;
            (*overlapped).Internal = 0;
            assert_ne!(SetEvent((*storage).event.as_raw_handle()), 0);
        }
    });
    let started = Instant::now();
    let deadline = started + Duration::from_secs(10);
    let completion = FeatureOperation::wait(&handle, &mut slot, deadline);
    let elapsed = started.elapsed();
    driver.join().unwrap();
    assert_eq!(completion.unwrap().unwrap(), (4, [1, 2, 3, 4]));
    assert!(slot.is_none());
    assert!(elapsed < Duration::from_secs(5), "woke after {elapsed:?}");
}

/// A temporary file standing in for a collection, removed on drop.
struct Temporary(std::path::PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A NUL-terminated wide path.
fn wide(path: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

#[test]
fn create_file_passes_its_parameters_to_windows() {
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    let file = Temporary(std::env::temp_dir().join(format!(
        "openblade-control-hid-open-{}.tmp",
        std::process::id()
    )));
    std::fs::write(&file.0, b"").unwrap();
    let held = create_file(&wide(&file.0), OpenParameters::with_access(READ_WRITE)).unwrap();
    // It shares read and write: another read/write open succeeds.
    let second = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&file.0);
    assert!(second.is_ok(), "{second:?}");
    drop((second, held));
    // It opens an existing collection only, creating nothing.
    let missing = file.0.with_extension("missing");
    let absent = create_file(&wide(&missing), OpenParameters::with_access(0)).map(drop);
    assert_eq!(
        absent.unwrap_err().raw_os_error(),
        Some(ERROR_FILE_NOT_FOUND as i32)
    );
    assert!(!missing.exists());
}
