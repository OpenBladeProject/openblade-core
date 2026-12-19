//! The Razer-driver helper's process layer (managed `SnapTapInputProcess`,
//! `SnapTapInputHost`'s parent and exclusion checks, `SnapTapWorkerJob`,
//! the supervisor's worker signals and `SnapTapWorkerProgress`'s shared
//! memory).
//!
//! - **Names.** Every signal is a session-local object named by the process
//!   that creates it: the Agent names the helper's stop, the supervisor
//!   names its worker's stop, heartbeat, admission window, start gate and
//!   progress record.
//! - **Containment.** A worker runs in a kill-on-close job whose handle
//!   cannot be inherited; a child that could not be put in it is ended
//!   before the launch fails, so no worker runs outside its supervisor's
//!   lifetime.
//! - **Parent.** A helper or worker serves only a running parent of the same
//!   session, image and user (`trusted_parent`).
//! - **Exclusion.** One helper per backend, session and user, and one
//!   SnapTap owner per session and user, under managed's mutex names.
//!
//! Tests start only inert children of the test binary.
#![allow(unsafe_code)]

use std::{
    io,
    os::windows::{
        io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    ptr::null,
    time::Duration,
};

use openblade_platform_windows::snap_tap::driver::progress::{Region, SIZE};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, FILETIME, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
        SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories},
        Memory::{
            CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS,
            MapViewOfFile, OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
        },
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            CREATE_NO_WINDOW, CreateEventW, EVENT_MODIFY_STATE, GetExitCodeProcess,
            GetProcessTimes, OpenEventW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, ResetEvent,
            SYNCHRONIZATION_SYNCHRONIZE, SetEvent, WaitForSingleObject,
        },
    },
};

use super::arguments::RAZER_DRIVER;
use crate::session_native::time::Ticks;

/// Managed `StartWorker`'s wait for a child it could not contain.
const UNCONTAINED_WAIT: Duration = Duration::from_millis(1_500);
/// `GetExitCodeProcess`'s running value.
const STILL_ACTIVE: u32 = 259;

/// Managed `SnapTapInputProcess.StopEventName(owner)`: the Agent names its
/// helper's stop, the supervisor its worker's.
pub(crate) fn stop_name(owner: u32) -> String {
    format!(r"Local\OpenBlade.SnapTap.Stop.{owner}.{RAZER_DRIVER}")
}

/// Managed `SnapTapDriverSupervisor.HeartbeatName`.
pub(crate) fn heartbeat_name(supervisor: u32) -> String {
    format!(r"Local\OpenBlade.SnapTap.Heartbeat.{supervisor}")
}

/// Managed `StartGateName`.
pub(crate) fn start_name(supervisor: u32) -> String {
    format!(r"Local\OpenBlade.SnapTap.Start.{supervisor}")
}

/// Managed `AdmissionName`.
pub(crate) fn admission_name(supervisor: u32) -> String {
    format!(r"Local\OpenBlade.SnapTap.Admission.{supervisor}")
}

/// Managed `SnapTapWorkerProgress.Name`.
pub(crate) fn progress_name(supervisor: u32) -> String {
    format!(r"Local\OpenBlade.SnapTap.Progress.{supervisor}")
}

/// Managed `SnapTapInputHost`'s per-session, per-user exclusion: the
/// backend's own mutex, and the pair mutex SnapTap's two backends share.
/// `user_sid` is the current user's SID string.
pub(in crate::session_native) use crate::session_native::snap_tap::system::exclusion_names;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn owned(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the caller passes a handle a Win32 call just returned to it.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

/// A named event.
pub(crate) struct Event(OwnedHandle);

impl Event {
    /// Creates or opens `name`, unsignaled when created. Managed creates
    /// with `EventWaitHandle(false, mode, name)`, which also opens an
    /// existing one.
    pub(crate) fn create(name: &str, manual_reset: bool) -> io::Result<Self> {
        let name = wide(name);
        // SAFETY: default security and a NUL-terminated name.
        owned(unsafe { CreateEventW(null(), i32::from(manual_reset), 0, name.as_ptr()) }).map(Self)
    }

    /// Opens an existing `name` (managed `OpenExisting`).
    pub(crate) fn open(name: &str) -> io::Result<Self> {
        let name = wide(name);
        // SAFETY: a NUL-terminated name; wait and set rights only.
        owned(unsafe {
            OpenEventW(
                SYNCHRONIZATION_SYNCHRONIZE | EVENT_MODIFY_STATE,
                0,
                name.as_ptr(),
            )
        })
        .map(Self)
    }

    pub(crate) fn set(&self) {
        // SAFETY: an owned event handle.
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }

    pub(crate) fn reset(&self) {
        // SAFETY: an owned event handle.
        unsafe { ResetEvent(self.0.as_raw_handle()) };
    }

    /// Waits up to `milliseconds` for the event; an auto-reset event is
    /// consumed.
    pub(crate) fn wait(&self, milliseconds: u32) -> bool {
        // SAFETY: an owned event handle.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), milliseconds) == WAIT_OBJECT_0 }
    }
}

/// Managed `SnapTapWorkerJob`: closing it ends every process in it.
pub(crate) struct Job(OwnedHandle);

/// The job's limit: only kill-on-close.
pub(crate) fn kill_on_close_limits() -> JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    limits
}

impl Job {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: an anonymous job with default security.
        let job = Self(owned(unsafe { CreateJobObjectW(null(), null()) })?);
        // Default security already makes the handle non-inheritable; managed
        // clears the flag anyway so no later start can inherit it.
        // SAFETY: an owned handle.
        if unsafe { SetHandleInformation(job.0.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let limits = kill_on_close_limits();
        // SAFETY: the structure is the documented class's layout and size.
        if unsafe {
            SetInformationJobObject(
                job.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    pub(crate) fn assign(&self, child: &Child) -> io::Result<()> {
        // SAFETY: both handles are owned and open.
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// A hidden start of `image` from its own directory, with `arguments`.
pub(crate) fn hidden(image: &Path, arguments: &[String]) -> Command {
    let mut command = Command::new(image);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(directory) = image.parent() {
        command.current_dir(directory);
    }
    command
}

/// Restricts this process's DLL search to System32, as the THX helper does.
// Only the helper and worker entry calls it, which tests do not build.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn restrict_dll_search() -> bool {
    // SAFETY: a process-wide loader setting with a defined flag.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) != 0 }
}

/// One supervisor's worker launches (managed `StartWorker`'s attempts).
///
/// A child that `assign` could not put in its job is killed and waited for
/// before the error returns. One not seen to end waits on the same start
/// gate as the next worker, so where managed retries, every later launch
/// fails with that first error and starts nothing. The child still stops on
/// the supervisor's stop or exit.
pub(crate) struct Launcher {
    /// The wait for an uncontained child's exit after its kill.
    settle: fn(&mut Child) -> Option<i32>,
    /// The error of the launch whose child escaped.
    escaped: Option<io::Error>,
}

impl Launcher {
    pub(crate) fn new() -> Self {
        Self::settling(|child| wait_child(child, UNCONTAINED_WAIT))
    }

    fn settling(settle: fn(&mut Child) -> Option<i32>) -> Self {
        Self {
            settle,
            escaped: None,
        }
    }

    pub(crate) fn launch(
        &mut self,
        mut command: Command,
        job: &Job,
        assign: impl FnOnce(&Job, &Child) -> io::Result<()>,
    ) -> io::Result<Child> {
        if let Some(escaped) = &self.escaped {
            return Err(again(escaped));
        }
        let mut child = command.spawn()?;
        if let Err(error) = assign(job, &child) {
            // Its exit is the proof: a failed kill of an exited child is fine.
            let _ = child.kill();
            if (self.settle)(&mut child).is_none() {
                self.escaped = Some(again(&error));
            }
            return Err(error);
        }
        Ok(child)
    }
}

/// The same error again, with its native code when it has one.
fn again(error: &io::Error) -> io::Error {
    error.raw_os_error().map_or_else(
        || io::Error::new(error.kind(), error.to_string()),
        io::Error::from_raw_os_error,
    )
}

/// The child's exit code once it exits within `timeout`.
pub(crate) fn wait_child(child: &mut Child, timeout: Duration) -> Option<i32> {
    let milliseconds = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: the child's owned process handle.
    if unsafe { WaitForSingleObject(child.as_raw_handle(), milliseconds) } != WAIT_OBJECT_0 {
        return None;
    }
    let mut code = 0u32;
    // SAFETY: as above; the output slot is writable.
    (unsafe { GetExitCodeProcess(child.as_raw_handle(), &mut code) } != 0).then_some(code as i32)
}

/// The worker's progress record in shared memory (managed
/// `MemoryMappedFile` of `Size` bytes).
pub(crate) struct SharedProgress {
    _mapping: OwnedHandle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl SharedProgress {
    /// Managed `CreateOrOpen`.
    pub(crate) fn create(name: &str) -> io::Result<Self> {
        let name = wide(name);
        // SAFETY: a pagefile-backed mapping of SIZE bytes with default
        // security and a NUL-terminated name.
        let mapping = owned(unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                null(),
                PAGE_READWRITE,
                0,
                SIZE as u32,
                name.as_ptr(),
            )
        })?;
        Self::map(mapping)
    }

    /// Managed `OpenExisting`.
    pub(crate) fn open(name: &str) -> io::Result<Self> {
        let name = wide(name);
        // SAFETY: a NUL-terminated name; read and write access only.
        let mapping =
            owned(unsafe { OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, 0, name.as_ptr()) })?;
        Self::map(mapping)
    }

    fn map(mapping: OwnedHandle) -> io::Result<Self> {
        // SAFETY: an owned mapping of at least SIZE bytes.
        let view = unsafe {
            MapViewOfFile(
                mapping.as_raw_handle(),
                FILE_MAP_READ | FILE_MAP_WRITE,
                0,
                0,
                SIZE,
            )
        };
        if view.Value.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            _mapping: mapping,
            view,
        })
    }

    fn bytes<const N: usize>(&self, offset: usize) -> [u8; N] {
        let mut bytes = [0u8; N];
        if offset + N <= SIZE {
            // SAFETY: the view is SIZE bytes; another process may write it
            // concurrently, which only tears a diagnostic value.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    self.view.Value.cast::<u8>().add(offset),
                    bytes.as_mut_ptr(),
                    N,
                );
            }
        }
        bytes
    }

    fn put(&mut self, offset: usize, bytes: &[u8]) {
        if offset + bytes.len() <= SIZE {
            // SAFETY: as above; the view is writable.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    self.view.Value.cast::<u8>().add(offset),
                    bytes.len(),
                );
            }
        }
    }
}

impl Region for SharedProgress {
    fn read_i32(&self, offset: usize) -> i32 {
        i32::from_le_bytes(self.bytes(offset))
    }

    fn read_i64(&self, offset: usize) -> i64 {
        i64::from_le_bytes(self.bytes(offset))
    }

    fn write_i32(&mut self, offset: usize, value: i32) {
        self.put(offset, &value.to_le_bytes());
    }

    fn write_i64(&mut self, offset: usize, value: i64) {
        self.put(offset, &value.to_le_bytes());
    }
}

impl Drop for SharedProgress {
    fn drop(&mut self) {
        // SAFETY: the view this value mapped.
        unsafe { UnmapViewOfFile(self.view) };
    }
}

/// What a helper or worker knows of the process that named itself its
/// parent.
pub(crate) trait Parent {
    fn running(&self) -> bool;
    fn session(&self) -> Option<u32>;
    fn image(&self) -> Option<String>;
    fn user(&self) -> Option<String>;
}

/// Managed `ValidateParent`: a running process of this session, image and
/// user. The image compares as full paths, ignoring case.
pub(crate) fn trusted_parent(
    parent: &impl Parent,
    session: Option<u32>,
    image: Option<&str>,
    user: Option<&str>,
) -> bool {
    use openblade_domain::ordinal_case::same_ordinal_ignoring_case;
    parent.running()
        && session.is_some()
        && parent.session() == session
        && image.is_some_and(|own| {
            parent
                .image()
                .is_some_and(|image| same_ordinal_ignoring_case(&image, own))
        })
        && user.is_some_and(|own| parent.user().as_deref() == Some(own))
}

/// A process opened for `SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION`.
pub(crate) struct Process {
    id: u32,
    handle: OwnedHandle,
}

impl Process {
    pub(crate) fn open(id: u32) -> io::Result<Self> {
        // SAFETY: no handle inheritance; managed's 0x00101000 access.
        let handle = owned(unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                id,
            )
        })?;
        Ok(Self { id, handle })
    }

    /// The process has exited.
    pub(crate) fn exited(&self) -> bool {
        // SAFETY: an owned process handle.
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) != WAIT_TIMEOUT }
    }

    // This, `created` and `parent_of` serve the function row's relay.
    #[cfg_attr(any(test, not(feature = "agent-function-row-v1")), allow(dead_code))]
    pub(crate) fn id(&self) -> u32 {
        self.id
    }

    /// Its creation time as a FILETIME. The open handle keeps the id from
    /// being reused, so this names the process for as long as it is held.
    #[cfg_attr(any(test, not(feature = "agent-function-row-v1")), allow(dead_code))]
    pub(crate) fn created(&self) -> Option<u64> {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: an owned handle with query access and four writable
        // FILETIMEs.
        (unsafe { GetProcessTimes(self.handle.as_raw_handle(), created, exited, kernel, user) }
            != 0)
            .then(|| (u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime))
    }
}

/// A process's Toolhelp parent (managed `ReadCurrentParentId`). The id
/// alone can name a reused process; pair it with start times.
#[cfg_attr(any(test, not(feature = "agent-function-row-v1")), allow(dead_code))]
pub(crate) fn parent_of(id: u32) -> Option<u32> {
    let mut parent = None;
    openblade_platform_windows::process_snapshot::visit_processes(|entry| {
        if entry.th32ProcessID != id {
            return true;
        }
        parent = Some(entry.th32ParentProcessID).filter(|parent| *parent != 0);
        false
    });
    parent
}

/// This process's session.
pub(crate) fn own_session() -> Option<u32> {
    session_of(std::process::id())
}

fn session_of(id: u32) -> Option<u32> {
    let mut session = 0;
    // SAFETY: a writable session slot.
    (unsafe { ProcessIdToSessionId(id, &mut session) } != 0).then_some(session)
}

/// This process's full image path, read as a parent's is.
pub(crate) fn own_image() -> Option<String> {
    // SAFETY: the current-process pseudohandle is borrowed, never closed.
    image_of(unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() })
}

fn image_of(process: HANDLE) -> Option<String> {
    let mut buffer = vec![0u16; 32_768];
    let mut length = buffer.len() as u32;
    // SAFETY: a process handle with query access and a writable buffer of
    // `length` units.
    if unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length) } == 0 {
        return None;
    }
    String::from_utf16(&buffer[..length as usize]).ok()
}

/// This process's user SID.
pub(crate) fn own_user() -> Option<String> {
    let token = crate::windows_token::process_token().ok()?;
    crate::windows_token::Identity::read(&token)
        .ok()
        .map(|identity| identity.sid)
}

impl Parent for Process {
    fn running(&self) -> bool {
        !self.exited()
    }

    fn session(&self) -> Option<u32> {
        session_of(self.id)
    }

    fn image(&self) -> Option<String> {
        image_of(self.handle.as_raw_handle())
    }

    fn user(&self) -> Option<String> {
        // SAFETY: the handle outlives the borrow.
        let process = unsafe { BorrowedHandle::borrow_raw(self.handle.as_raw_handle()) };
        let token = crate::windows_token::process_token_for(process).ok()?;
        crate::windows_token::Identity::read(&token)
            .ok()
            .map(|identity| identity.sid)
    }
}

/// Managed `IsLiveSince`: a running process with this id that started no
/// later than `not_after`. A process that cannot be opened for lack of
/// access, or whose times cannot be read, cannot be ruled out.
pub(crate) fn is_live_since(id: i32, not_after: Ticks) -> bool {
    live_since(observe(id), not_after)
}

/// What `is_live_since` could read of a process.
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

/// Managed `IsLiveSince`'s decision.
pub(crate) fn live_since(observed: Observed, not_after: Ticks) -> bool {
    match observed {
        Observed::InvalidId | Observed::Exited => false,
        Observed::Unopened(error) => error == Some(ERROR_ACCESS_DENIED as i32),
        Observed::Unreadable => true,
        Observed::Running(created) => {
            Ticks::from_filetime(created).is_none_or(|created| created <= not_after)
        }
    }
}

fn observe(id: i32) -> Observed {
    let Ok(id) = u32::try_from(id) else {
        return Observed::InvalidId;
    };
    // SAFETY: no handle inheritance; query access only.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    let process = match owned(raw) {
        Ok(process) => process,
        Err(error) => return Observed::Unopened(error.raw_os_error()),
    };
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

/// A named mutex this thread owns; released and closed on drop.
pub(crate) struct Owned(OwnedHandle);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this thread owns the mutex.
        unsafe { windows_sys::Win32::System::Threading::ReleaseMutex(self.0.as_raw_handle()) };
    }
}

/// Managed `Mutex.WaitOne(0)` outcome.
#[derive(Debug)]
pub(crate) enum Ownership {
    Owned(Owned),
    /// Another holder has it.
    Busy,
    /// Its holder ended without releasing it: an abandoned helper might
    /// have submitted input.
    Abandoned,
}

pub(crate) fn own(name: &str) -> io::Result<Ownership> {
    use windows_sys::Win32::{Foundation::WAIT_ABANDONED, System::Threading::CreateMutexW};
    let name = wide(name);
    // SAFETY: a NUL-terminated name, default security, not initially owned.
    let handle = owned(unsafe { CreateMutexW(null(), 0, name.as_ptr()) })?;
    // SAFETY: a mutex handle this function owns.
    Ok(
        match unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ownership::Owned(Owned(handle)),
            WAIT_ABANDONED => {
                drop(Owned(handle));
                Ownership::Abandoned
            }
            _ => Ownership::Busy,
        },
    )
}

impl std::fmt::Debug for Owned {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Owned")
    }
}

#[cfg(test)]
mod tests;
