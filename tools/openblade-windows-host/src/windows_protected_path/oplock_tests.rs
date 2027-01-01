//! Relative opens that meet another handle's oplock wait for its break at most
//! a short bound (#1028). Real batch and directory handle-caching oplocks on
//! NTFS fixtures in a private directory under the temporary directory, never
//! acknowledged unless a test says so.
//! The test token holds them; a standard user who can open an entry can do
//! the same, and oplock and share rules do not depend on who holds the handle.
use super::*;
use std::{
    fs,
    io::Read,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use windows_sys::{
    Wdk::Storage::FileSystem::FILE_NON_DIRECTORY_FILE,
    Win32::{
        Foundation::{
            ERROR_IO_PENDING, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, WAIT_OBJECT_0,
        },
        Storage::FileSystem::{
            DELETE, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_READ_DATA,
            FILE_WRITE_ATTRIBUTES, LockFile, WRITE_DAC, WRITE_OWNER,
        },
        System::{
            IO::{DeviceIoControl, OVERLAPPED},
            Threading::{CreateEventW, WaitForSingleObject},
        },
    },
};

const FSCTL_REQUEST_BATCH_OPLOCK: u32 = 0x0009_0008;
const FSCTL_REQUEST_OPLOCK: u32 = 0x0009_0240;
/// Long enough for any open that does not wait; an open that does wait for
/// an unacknowledged break never returns while the holder is alive.
const BOUND: Duration = Duration::from_secs(10);

/// Repeats `scenario` while it says, with `None`, that another program on this
/// PC held one of its files past a bound. A virus scanner does that to new
/// files on a busy machine, and what ends there is what the bounds are for.
#[cfg(feature = "service-thermal-mutation-v1")]
pub(crate) fn undisturbed<T>(mut scenario: impl FnMut() -> Option<T>) -> T {
    (0..20)
        .find_map(|_| scenario())
        .expect("a scenario that no other program disturbs")
}

/// `<temp>\OpenBlade.OplockFixture-*`, removed when dropped.
pub(crate) struct Fixture(pub(crate) PathBuf);

impl Fixture {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let fixture = Self(long_temp_dir().join(format!(
            "OpenBlade.OplockFixture-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir(&fixture.0).unwrap();
        fixture
    }

    pub(crate) fn file(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, b"record").unwrap();
        path
    }

    fn directory(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir(&path).unwrap();
        path
    }

    /// The fixture directory, as admission holds a pinned parent.
    pub(crate) fn parent(&self) -> File {
        OpenOptions::new()
            .access_mode(ANCESTOR_ACCESS)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&self.0)
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An oplock whose holder never acknowledges a break. Dropping it closes the
/// handle, which ends any break and completes the pending request.
pub(crate) struct Oplock {
    file: Option<File>,
    event: OwnedHandle,
    // The kernel writes these until the request completes.
    request: Box<(OVERLAPPED, [u8; 12], [u8; 32])>,
    acknowledger: Option<thread::JoinHandle<()>>,
}

impl Oplock {
    /// A batch oplock on a file opened for reading with `share`.
    fn batch(path: &Path, share: u32) -> Self {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(share)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(path)
            .unwrap();
        Self::request(file, FSCTL_REQUEST_BATCH_OPLOCK, false)
    }

    /// A read and handle-caching oplock on a file opened for its attributes
    /// alone, which any user that may list the folder can take past every
    /// share mode.
    pub(crate) fn attributes(path: &Path) -> Self {
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | SYNCHRONIZE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(path)
            .unwrap();
        Self::request(file, FSCTL_REQUEST_OPLOCK, true)
    }

    /// A read and handle-caching oplock on a directory listed sharing
    /// nothing, which a standard user can take on any directory it may list.
    fn directory_sharing_nothing(path: &Path) -> Self {
        let file = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OVERLAPPED | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .unwrap();
        Self::request(file, FSCTL_REQUEST_OPLOCK, true)
    }

    fn request(file: File, code: u32, read_handle: bool) -> Self {
        // SAFETY: Creates a manual-reset event with default security.
        let raw = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        assert!(!raw.is_null());
        // SAFETY: The event handle was just created and is owned here.
        let event = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut request = Box::new((OVERLAPPED::default(), [0u8; 12], [0u8; 32]));
        request.0.hEvent = event.as_raw_handle();
        let (input, input_size, output, output_size) = if read_handle {
            // REQUEST_OPLOCK_INPUT_BUFFER v1: READ | HANDLE, REQUEST.
            request.1[0..2].copy_from_slice(&1u16.to_le_bytes());
            request.1[2..4].copy_from_slice(&12u16.to_le_bytes());
            request.1[4..8].copy_from_slice(&3u32.to_le_bytes());
            request.1[8..12].copy_from_slice(&1u32.to_le_bytes());
            // REQUEST_OPLOCK_OUTPUT_BUFFER v1.
            request.2[0..2].copy_from_slice(&1u16.to_le_bytes());
            request.2[2..4].copy_from_slice(&32u16.to_le_bytes());
            (
                request.1.as_ptr().cast(),
                12,
                request.2.as_mut_ptr().cast(),
                32,
            )
        } else {
            (ptr::null(), 0, ptr::null_mut(), 0)
        };
        // SAFETY: The buffers and OVERLAPPED are boxed and outlive the
        // request, which completes no later than the handle's close in Drop.
        let started = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                code,
                input,
                input_size,
                output,
                output_size,
                ptr::null_mut(),
                &mut request.0,
            )
        };
        let error = io::Error::last_os_error().raw_os_error();
        let oplock = Self {
            file: Some(file),
            event,
            request,
            acknowledger: None,
        };
        assert!(
            started == 0 && error == Some(ERROR_IO_PENDING as i32),
            "the oplock was not granted: {error:?}"
        );
        oplock
    }

    /// A holder that acknowledges as an indexer or backup holder does: it
    /// closes its handle `delay` after the break starts.
    pub(crate) fn acknowledging_after(mut self, delay: Duration) -> Self {
        let file = self.file.take();
        let event = self.event.as_raw_handle() as usize;
        self.acknowledger = Some(thread::spawn(move || {
            // SAFETY: The event outlives this thread, which Drop joins first.
            let broken = unsafe {
                WaitForSingleObject(event as _, BOUND.as_millis() as u32) == WAIT_OBJECT_0
            };
            if broken {
                thread::sleep(delay);
            }
            drop(file);
        }));
        self
    }

    /// The request completes when its break starts.
    pub(crate) fn break_requested(&self) -> bool {
        // SAFETY: The event handle is owned by self.
        unsafe { WaitForSingleObject(self.event.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }
}

impl Drop for Oplock {
    fn drop(&mut self) {
        drop(self.file.take());
        if let Some(acknowledger) = self.acknowledger.take() {
            let _ = acknowledger.join();
        }
        // SAFETY: The event handle is owned by self.
        let completed = unsafe {
            WaitForSingleObject(self.event.as_raw_handle(), BOUND.as_millis() as u32)
                == WAIT_OBJECT_0
        };
        if !completed {
            // The kernel may still write the request: never free it.
            std::mem::forget(std::mem::replace(
                &mut self.request,
                Box::new((OVERLAPPED::default(), [0; 12], [0; 32])),
            ));
        }
    }
}

/// Runs an open on its own thread and fails if it does not return within
/// [`BOUND`]. A stalled open is released when the test unwinds and drops the
/// holder.
fn bounded<T: Send + 'static>(open: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(open());
    });
    receiver
        .recv_timeout(BOUND)
        .expect("the open waited for the oplock break")
}

fn open_record(parent: File, name: &'static str, access: u32) -> io::Result<File> {
    open_relative(
        &parent,
        OsStr::new(name),
        access,
        FILE_SHARE_READ,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )
}

#[test]
fn only_attribute_only_access_is_usable_during_an_oplock_break() {
    assert!(usable_during_oplock_break(ANCESTOR_ACCESS));
    assert!(usable_during_oplock_break(READ_CONTROL));
    for access in [
        WRITE_DAC,
        WRITE_OWNER,
        FILE_WRITE_ATTRIBUTES,
        FILE_GENERIC_READ,
        FILE_READ_DATA,
        FILE_LIST_DIRECTORY | READ_CONTROL,
        FILE_GENERIC_EXECUTE,
        GENERIC_READ,
        DELETE | FILE_READ_ATTRIBUTES,
    ] {
        assert!(!usable_during_oplock_break(access), "{access:#x}");
    }
}

#[test]
fn a_record_open_reports_an_unacknowledged_batch_oplock_break_instead_of_waiting() {
    let fixture = Fixture::new();
    let path = fixture.file("record.bin");
    let oplock = Oplock::batch(&path, FILE_SHARE_READ);
    for _ in 0..2 {
        let parent = fixture.parent();
        let error = bounded(move || open_record(parent, "record.bin", FILE_GENERIC_READ))
            .expect_err("the open kept a handle that would wait to read");
        assert_eq!(
            error.raw_os_error(),
            Some(ERROR_OPLOCK_BREAK_IN_PROGRESS as i32)
        );
        assert!(oplock.break_requested());
    }
    // A descriptor check needs no data access, so it neither waits nor fails.
    let parent = fixture.parent();
    let descriptor = bounded(move || {
        let file = open_record(parent, "record.bin", ANCESTOR_ACCESS)?;
        retain_descriptor(&file).map(|_| ())
    });
    assert!(descriptor.is_ok(), "{descriptor:?}");
    drop(oplock);
    let mut bytes = Vec::new();
    open_record(fixture.parent(), "record.bin", FILE_GENERIC_READ)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"record");
}

/// An indexer, backup or antivirus holder acknowledges the break within
/// milliseconds: the open waits for that and keeps its handle, so the read
/// succeeds on the first attempt instead of reporting contention.
#[test]
fn a_holder_that_acknowledges_the_break_promptly_is_read_on_the_first_open() {
    let fixture = Fixture::new();
    let path = fixture.file("record.bin");
    let oplock =
        Oplock::batch(&path, FILE_SHARE_READ).acknowledging_after(Duration::from_millis(20));
    let parent = fixture.parent();
    let bytes = bounded(move || {
        let mut bytes = Vec::new();
        open_record(parent, "record.bin", FILE_GENERIC_READ)?.read_to_end(&mut bytes)?;
        io::Result::Ok(bytes)
    })
    .expect("the open did not wait for a prompt acknowledgement");
    assert_eq!(bytes, b"record");
    assert!(oplock.break_requested());
}

/// How much earlier than its timeout a Windows wait may end: about one
/// 15.6 ms timer tick, with margin. A wait that never ran still fails.
const TIMER_SLACK_MS: u64 = 50;

/// The wait for a holder that never acknowledges ends at its bound, far
/// sooner than [`BOUND`]. A Windows wait can end up to one timer tick
/// before its timeout, so the lower bound allows [`TIMER_SLACK_MS`].
#[test]
fn the_wait_for_a_holder_that_never_acknowledges_ends_at_its_bound() {
    let fixture = Fixture::new();
    let path = fixture.file("record.bin");
    let _oplock = Oplock::batch(&path, FILE_SHARE_READ);
    let parent = fixture.parent();
    let started = std::time::Instant::now();
    let error = bounded(move || open_record(parent, "record.bin", FILE_GENERIC_READ)).unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(
        error.raw_os_error(),
        Some(ERROR_OPLOCK_BREAK_IN_PROGRESS as i32)
    );
    assert!(
        elapsed >= Duration::from_millis(u64::from(OPLOCK_BREAK_WAIT_MS) - TIMER_SLACK_MS)
            && elapsed < Duration::from_secs(2),
        "{elapsed:?}"
    );
}

#[test]
fn a_batch_oplock_holder_sharing_nothing_is_a_sharing_violation_at_once() {
    let fixture = Fixture::new();
    let path = fixture.file("record.bin");
    let _oplock = Oplock::batch(&path, 0);
    let parent = fixture.parent();
    let error = bounded(move || open_record(parent, "record.bin", FILE_GENERIC_READ)).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(ERROR_SHARING_VIOLATION as i32));
}

/// No share mode keeps a handle for attributes alone out, so anyone who may
/// list a folder can put an oplock on a record that is open sharing nothing.
/// The record still opens and reads beside it; only its rename and its delete
/// wait for the holder (`held_file`).
#[test]
fn an_attribute_only_holder_passes_every_share_mode_and_blocks_no_read() {
    let fixture = Fixture::new();
    let path = fixture.file("record.bin");
    let exclusive = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let oplock = Oplock::attributes(&path);
    drop(exclusive);
    let parent = fixture.parent();
    let bytes = bounded(move || {
        let mut bytes = Vec::new();
        open_record(parent, "record.bin", FILE_GENERIC_READ)?.read_to_end(&mut bytes)?;
        io::Result::Ok(bytes)
    })
    .unwrap();
    assert_eq!(bytes, b"record");
    assert!(!oplock.break_requested());
}

#[test]
fn a_directory_held_sharing_nothing_under_a_handle_caching_oplock_refuses_its_pin_at_once() {
    let fixture = Fixture::new();
    let path = fixture.directory("leaf");
    let _oplock = Oplock::directory_sharing_nothing(&path);
    let parent = fixture.parent();
    let error = bounded(move || open_directory(&parent, OsStr::new("leaf"))).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(ERROR_SHARING_VIOLATION as i32));
    // An ancestor's attribute-only open takes no part in share accounting.
    let parent = fixture.parent();
    assert!(bounded(move || open_ancestor(&parent, OsStr::new("leaf"))).is_ok());
}

#[test]
fn a_byte_range_lock_fails_the_read_not_the_open() {
    let fixture = Fixture::new();
    let path = fixture.file("record.bin");
    let holder = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&path)
        .unwrap();
    // SAFETY: The holder owns a live handle; the range is within the file.
    assert_ne!(unsafe { LockFile(holder.as_raw_handle(), 0, 0, 1, 0) }, 0);
    let parent = fixture.parent();
    let read = bounded(move || {
        let mut file = open_record(parent, "record.bin", FILE_GENERIC_READ)?;
        file.read_to_end(&mut Vec::new())
    });
    assert_eq!(
        read.unwrap_err().raw_os_error(),
        Some(ERROR_LOCK_VIOLATION as i32)
    );
}
