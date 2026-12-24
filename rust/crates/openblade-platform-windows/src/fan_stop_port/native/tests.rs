//! The overlapped request machinery over a private temporary file, opened
//! as the port opens its device: no access rights, every share mode,
//! overlapped. File-system control codes make a request fail outright,
//! complete synchronously, or pend (an oplock request pends until the
//! oplock breaks or the request is cancelled). No test opens
//! `\\.\inpoutx64`.

use super::{Device, wait_milliseconds};
use crate::fan_stop_port::{Completion, DeviceIo, Issued, Latch, PendingIo, Port, Request};
use core::time::Duration;
use openblade_domain::fan_stop::{
    journal::{PortResult, port_effect},
    mailbox::Release,
};
use std::{
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::PathBuf,
    ptr::{null, null_mut},
    rc::Rc,
    sync::atomic::{AtomicU32, Ordering},
};
use windows_sys::Win32::{
    Foundation::{ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, GetLastError, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    },
    System::Threading::INFINITE,
};

/// Live request storage on this thread: every test runs on its own thread.
pub(super) mod live {
    use core::cell::Cell;

    thread_local! {
        static LIVE: Cell<usize> = const { Cell::new(0) };
    }

    pub(in crate::fan_stop_port::native) fn allocated() {
        LIVE.with(|live| live.set(live.get() + 1));
    }

    pub(in crate::fan_stop_port::native) fn freed() {
        LIVE.with(|live| live.set(live.get() - 1));
    }

    pub(super) fn count() -> usize {
        LIVE.with(Cell::get)
    }
}

/// Pends until the oplock breaks or the request is cancelled.
const FSCTL_REQUEST_OPLOCK_LEVEL_1: u32 = 0x0009_0000;
/// Completes at once; takes no buffers.
const FSCTL_IS_VOLUME_MOUNTED: u32 = 0x0009_0028;
/// Returns a two-byte compression state; fails at once without an output
/// buffer.
const FSCTL_GET_COMPRESSION: u32 = 0x0009_003C;

const fn request(code: u32, reads: bool) -> Request {
    Request {
        code,
        input: [0; 3],
        input_length: 0,
        reads,
    }
}

/// A private temporary file, deleted on drop.
struct TempFile(PathBuf);

impl TempFile {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "openblade-fan-stop-port-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, b"openblade").expect("the temporary file is written");
        Self(path)
    }

    /// The file as the port opens its device.
    fn device(&self) -> Device {
        let name: Vec<u16> = self
            .0
            .as_os_str()
            .to_str()
            .expect("a Unicode temporary path")
            .encode_utf16()
            .chain([0])
            .collect();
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
        // SAFETY: reads the calling thread's last-error value.
        assert_ne!(raw, INVALID_HANDLE_VALUE, "open: {}", unsafe {
            GetLastError()
        });
        // SAFETY: a successful CreateFileW returned a uniquely owned handle.
        Device(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn done(issued: Issued<super::Pending>) -> Completion {
    match issued {
        Issued::Done(completion) => completion,
        Issued::Pending(_) => panic!("the request pended"),
        Issued::Unsent(error) => panic!("the request was not sent: {error}"),
    }
}

#[test]
fn a_refused_request_is_done_at_once_and_frees_its_buffers() {
    let file = TempFile::new();
    let mut device = file.device();
    let completion = done(device.issue(&request(FSCTL_GET_COMPRESSION, false)));
    assert!(!completion.succeeded);
    assert_eq!(completion.bytes_returned, 0);
    assert_ne!(completion.native_error, 0);
    assert_ne!(completion.native_error, ERROR_IO_PENDING);
    assert_eq!(live::count(), 0);
    assert_eq!(device.close(), Ok(()));
}

#[test]
fn only_a_read_passes_its_one_byte_output() {
    let file = TempFile::new();
    let mut device = file.device();
    let without = done(device.issue(&request(FSCTL_GET_COMPRESSION, false)));
    let with = done(device.issue(&request(FSCTL_GET_COMPRESSION, true)));
    // The two-byte state cannot fit one byte, but the driver saw a buffer.
    assert!(!with.succeeded);
    assert_ne!(with.native_error, without.native_error);
    assert_eq!(live::count(), 0);
    assert_eq!(device.close(), Ok(()));
}

#[test]
fn a_synchronous_completion_is_read_without_waiting_and_frees_its_buffers() {
    let file = TempFile::new();
    let mut device = file.device();
    assert_eq!(
        done(device.issue(&request(FSCTL_IS_VOLUME_MOUNTED, false))),
        Completion {
            succeeded: true,
            bytes_returned: 0,
            value: 0,
            native_error: 0,
        }
    );
    assert_eq!(live::count(), 0);
    assert_eq!(device.close(), Ok(()));
}

#[test]
fn a_pended_request_completing_within_its_budget_returns_its_result() {
    let file = TempFile::new();
    let mut device = file.device();
    let Issued::Pending(mut pending) = device.issue(&request(FSCTL_REQUEST_OPLOCK_LEVEL_1, false))
    else {
        panic!("the oplock request pends");
    };
    assert_eq!(live::count(), 1);
    // Another open breaks the oplock; it waits for this handle to close.
    let path = file.0.clone();
    let breaker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        std::fs::File::open(path).map(drop)
    });
    let completion = pending
        .wait(Duration::from_secs(10))
        .expect("the break completes it");
    assert!(completion.succeeded, "{completion:?}");
    assert_eq!(live::count(), 0);
    assert_eq!(device.close(), Ok(()));
    breaker
        .join()
        .expect("the breaker")
        .expect("the breaking open");
}

#[test]
fn a_pended_request_past_its_budget_is_cancelled_drained_and_freed() {
    let file = TempFile::new();
    let latch: &'static Latch = Box::leak(Box::new(Latch::new()));
    let pin = Rc::new(());
    let mut port = Port::open(latch, &pin, || Ok(file.device())).expect("the file opens");
    let budget = Duration::from_millis(50);
    assert_eq!(
        port.exchange(request(FSCTL_REQUEST_OPLOCK_LEVEL_1, false), budget),
        PortResult {
            succeeded: false,
            bytes_returned: 0,
            value: 0,
            native_error: ERROR_OPERATION_ABORTED as i32,
            effect: port_effect::MAY_HAVE_PERFORMED,
        }
    );
    assert_eq!(live::count(), 0);
    // The drained cancellation leaves the handle usable.
    assert_eq!(
        port.exchange(request(FSCTL_IS_VOLUME_MOUNTED, false), budget),
        PortResult {
            succeeded: true,
            bytes_returned: 0,
            value: 0,
            native_error: 0,
            effect: port_effect::PERFORMED,
        }
    );
    assert_eq!(port.release(), Release::Closed);
}

#[test]
fn an_abandoned_request_keeps_its_buffers_for_the_process() {
    let file = TempFile::new();
    let mut device = file.device();
    let Issued::Pending(mut pending) = device.issue(&request(FSCTL_REQUEST_OPLOCK_LEVEL_1, false))
    else {
        panic!("the oplock request pends");
    };
    assert_eq!(pending.wait(Duration::from_millis(20)), None);
    // Not cancelled, as with a driver that ignores cancellation.
    pending.abandon();
    assert_eq!(live::count(), 1);
    // Closing the handle completes the request into the retained storage.
    assert_eq!(device.close(), Ok(()));
    assert_eq!(live::count(), 1);
}

#[test]
fn a_dropped_pending_request_keeps_its_buffers() {
    let file = TempFile::new();
    let mut device = file.device();
    {
        let issued = device.issue(&request(FSCTL_REQUEST_OPLOCK_LEVEL_1, false));
        assert!(matches!(issued, Issued::Pending(_)));
    }
    assert_eq!(live::count(), 1);
    assert_eq!(device.close(), Ok(()));
}

#[test]
fn waits_round_up_to_whole_milliseconds_and_never_wait_forever() {
    for (timeout, milliseconds) in [
        (Duration::ZERO, 0),
        (Duration::from_nanos(1), 1),
        (Duration::from_millis(1), 1),
        (Duration::from_nanos(1_000_001), 2),
        (Duration::from_millis(250), 250),
        (Duration::from_millis(u64::from(INFINITE - 2)), INFINITE - 2),
        (Duration::from_millis(u64::from(INFINITE - 1)), INFINITE - 1),
        (Duration::from_millis(u64::from(INFINITE)), INFINITE - 1),
        (Duration::MAX, INFINITE - 1),
    ] {
        assert_eq!(wait_milliseconds(timeout), milliseconds, "{timeout:?}");
    }
}
