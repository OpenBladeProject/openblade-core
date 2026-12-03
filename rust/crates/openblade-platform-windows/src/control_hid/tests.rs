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

#[test]
fn a_reply_needs_report_id_zero_and_the_driver_counted_length() {
    let frame = [0, 1, 2, 3];
    assert_eq!(report_id_zero_reply(3, &frame), Some(&frame[1..]));
    assert_eq!(report_id_zero_reply(4, &frame), Some(&frame[1..]));
    for length in [0, 1, 2, 5] {
        assert_eq!(report_id_zero_reply(length, &frame), None, "{length}");
    }
    assert_eq!(report_id_zero_reply(4, &[1, 1, 2, 3]), None);
    assert_eq!(report_id_zero_reply(0, &[0u8; 0]), None);
}

#[test]
fn the_transport_keeps_the_services_pacing() {
    assert_eq!(SETTLE, Duration::from_millis(30));
    assert_eq!(POLL, Duration::from_millis(5));
}

/// Runs the access-fallback sequence over scripted opens: each call
/// records its desired access and takes the next result.
fn open_scripted(
    results: Vec<io::Result<&'static str>>,
) -> (io::Result<(&'static str, HidOpened)>, Vec<u32>) {
    let mut results = results.into_iter();
    let mut accesses = Vec::new();
    let opened = open_with_access_fallback(|access| {
        accesses.push(access);
        results.next().expect("no more opens are scripted")
    });
    (opened, accesses)
}

fn os(code: u32) -> io::Error {
    io::Error::from_raw_os_error(code as i32)
}

#[test]
fn the_operational_open_asks_managed_read_write_access() {
    // `OperationalOpenParameters.DesiredAccess`.
    assert_eq!(READ_WRITE, 0xC000_0000);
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

/// An operation as `issue` leaves it on `handle`, with nothing issued.
fn outstanding_on(handle: &HidHandle) -> FeatureOperation<4> {
    let mut operation = FeatureOperation::get().unwrap();
    operation.outstanding = true;
    operation.issued_on = Some(handle.file.as_raw_handle());
    operation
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
    assert_eq!(wait_milliseconds(Duration::MAX), INFINITE - 1);
}
