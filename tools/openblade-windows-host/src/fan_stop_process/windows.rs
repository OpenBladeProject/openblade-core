//! The guardian process's Windows effects: managed `Program.Main`,
//! `RunProxyAsync` and `RunOwnerAsync` (`OpenBlade.FanStop.Guardian/
//! Program.cs` 15-181), `So6120GuardianProcess` (the owner launch and its
//! isolation check), `So6120GuardianCallerLifetime` (the proxy's private
//! job) and the owner's side of `FanStopGuardianTransport` and
//! `FanStopGuardianStore`.
//!
//! The owner's ordering and the meaning of its signals are in the
//! offline-tested modules beside this one: the leases, the exclusion's
//! lifetime, what a Service observation means, the statuses channel, the
//! command line; the store and image trust rules are `fan_stop_store`'s.
//! This file makes the operating-system calls and the checks that need live
//! handles: the image and store descriptors, the owner's isolation, the
//! control pipe, the pipe server's process, the token session and the
//! semaphore. Those are left to attended validation. Nothing here opens the
//! InpOut driver or a HID device: the owner's host does, after the shell's
//! exclusion is held.
#![allow(unsafe_code)]

use super::handles::{self, Observed, ServiceProcess};
use super::launch::{self, Role, Run};
use super::lease::{Channel, Signals};
use super::outbox::Outbox;
use super::owner::{Exit, Owner, OwnerSystem, record_startup_refusal};
use super::store::{self, OWNER_RESULT, RunFiles};
use crate::fan_stop_host::{
    MonotonicClock, Shell, Temperatures, WindowsAdapterChannel, WindowsHost,
};
use crate::fan_stop_owner::{Failure, StopRequest};
use crate::fan_stop_store::{
    self as guardian_store, verify_protected_directory, verify_protected_file, verify_trusted_image,
};
use crate::retained_process::{InstanceError, RetainedProcessInstance};
use crate::windows_protected_path as paths;
use crate::windows_token::{Identity, process_token};
use core::time::Duration;
use openblade_domain::fan_stop::guardian::{self as wire, OwnerIdentity};
use openblade_domain::fan_stop::reservation::{OperationId, Reservation};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Instant;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
    FILE_OPEN_REPARSE_POINT, FILE_WRITE_THROUGH,
};
use windows_sys::Win32::Foundation::{
    DuplicateHandle, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_IO_PENDING,
    ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE, GetHandleInformation, GetLastError, HANDLE,
    HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_TYPE_PIPE, GetFileType, OPEN_EXISTING, ReadFile,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
};
use windows_sys::Win32::System::Pipes::{CreatePipe, PeekNamedPipe, WaitNamedPipeW};
use windows_sys::Win32::System::SystemServices::JOB_OBJECT_QUERY;
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_CONSOLE, CreateEventW, CreateProcessW, CreateSemaphoreW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    GetExitCodeProcess, GetProcessId, GetProcessTimes, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, ReleaseSemaphore,
    STARTF_USESHOWWINDOW, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
};

/// Managed `Main`'s exit codes: refused arguments, and any failure.
const REFUSED: i32 = 2;
const FAILED: i32 = 3;

/// `RunOwnerAsync`'s Service connection and handshake budget, the status
/// write deadline and the lease watchdog's tick.
const STARTUP: Duration = Duration::from_secs(10);
const STATUS_DEADLINE: Duration = Duration::from_secs(2);
const WATCHDOG: Duration = Duration::from_millis(50);
/// The proxy's liveness pacing (`Program.cs` 74).
const PUMP: Duration = Duration::from_millis(500);

/// Managed's cross-process owner exclusion (`So6120ServiceDutyPlatform`
/// 85), shared with the managed guardian.
const EXCLUSION: &str = "Global\\OpenBlade.SO6120.SupervisedDirectDuty";

fn wide(text: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.encode_wide().chain([0]).collect()
}

fn check(success: i32) -> io::Result<()> {
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh handle this process owns and closes once.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// The guardian's entry: managed `Main` with its `catch { return 3; }`.
pub fn main() -> i32 {
    run().unwrap_or(FAILED)
}

fn run() -> io::Result<i32> {
    require_system()?;
    let executable = std::env::current_exe()?;
    let directory = executable
        .parent()
        .ok_or_else(|| invalid("Missing guardian apphost."))?
        .to_path_buf();
    if !executable
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.eq_ignore_ascii_case(launch::IMAGE_NAME))
    {
        return Ok(REFUSED);
    }
    verify_image(&executable)?;
    let Some(arguments) = std::env::args_os()
        .skip(1)
        .map(|argument| argument.into_string().ok())
        .collect::<Option<Vec<String>>>()
    else {
        return Ok(REFUSED);
    };
    let Some(role) = launch::parse(&arguments) else {
        return Ok(REFUSED);
    };
    let run = match &role {
        Role::Proxy(run) | Role::Owner { run, .. } => run,
    };
    let files = Store::open(Path::new(&run.store))?;
    // The host keeps this run's journal in the guardian store the Service
    // inspects, so the store the arguments name must be that directory.
    // Managed admits any protected directory with the store's name; this is
    // deliberately stricter. Any other is refused as an argument (exit 2),
    // before anything is read or recorded.
    if !guardian_store::is_guardian_store(&files.directory)? {
        return Ok(REFUSED);
    }
    let reservation = store::read_reservation(&files, run.operation)?;
    let service = retain_service(&directory.join(launch::SERVICE_IMAGE_NAME), &reservation)?;
    match role {
        Role::Proxy(run) => run_proxy(&run, &executable, service),
        Role::Owner {
            run,
            control,
            job,
            caller,
        } => {
            // SAFETY: the proxy passed these three inheritable handle values,
            // which this process now owns (managed wraps them owning).
            let (job, caller, control) = unsafe {
                (
                    OwnedHandle::from_raw_handle(job as RawHandle),
                    OwnedHandle::from_raw_handle(caller as RawHandle),
                    OwnedHandle::from_raw_handle(control as RawHandle),
                )
            };
            verify_owner_isolation(&job, &caller)?;
            drop((job, caller));
            verify_control(&control)?;
            Ok(run_owner(
                &run,
                Rc::new(files),
                reservation,
                Arc::new(service),
                File::from(control),
            ))
        }
    }
}

/// Managed `FanStopGuardianTransport.RequireSystem`'s identity: LocalSystem
/// in a 64-bit process.
fn local_system(identity: &Identity) -> bool {
    cfg!(target_pointer_width = "64") && identity.sid == "S-1-5-18"
}

/// Managed `FanStopGuardianTransport.RequireSystem`.
fn require_system() -> io::Result<()> {
    if local_system(&Identity::read(&process_token()?)?) {
        return Ok(());
    }
    Err(paths::denied(
        "The fan guardian requires the installed LocalSystem service.",
    ))
}

/// Managed `VerifyProtectedPath` on an image and its directory: the
/// directory pinned from the drive, then the image opened below it.
fn verify_image(image: &Path) -> io::Result<()> {
    let parent = image
        .parent()
        .ok_or_else(|| invalid("Guardian paths must be local absolute paths."))?;
    let name = image
        .file_name()
        .ok_or_else(|| invalid("Guardian paths must be local absolute paths."))?;
    let (directory, _ancestors, _) = paths::pin_root(parent)?;
    verify_trusted_image(&directory)?;
    let file = paths::open_relative(
        &directory,
        name,
        FILE_GENERIC_READ,
        FILE_SHARE_READ,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )?;
    paths::check_regular_file(&file)?;
    verify_trusted_image(&file)
}

/// Managed `RetainPeer` for the reserved Service: its installed image, the
/// original process object, LocalSystem in session zero and its start
/// time. The image path is compared exactly (managed ignores case).
fn retain_service(image: &Path, reservation: &Reservation) -> io::Result<ServicePeer> {
    verify_image(image)?;
    let pid = u32::try_from(reservation.service_pid).map_err(|_| invalid("service pid"))?;
    let created = launch::filetime(reservation.service_start_utc_ticks)
        .ok_or_else(|| invalid("service start"))?;
    let mut instance = RetainedProcessInstance::capture_expected(pid, created, image, 0)?;
    instance
        .require_service()
        .map_err(crate::retained_process::instance_io)?;
    Ok(ServicePeer(Mutex::new(Some(instance))))
}

/// The retained original Service process. A lost or failed observation is
/// final: the peer is never reopened.
struct ServicePeer(Mutex<Option<RetainedProcessInstance>>);

impl ServiceProcess for ServicePeer {
    fn observe(&self) -> Observed {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(instance) = held.as_mut() else {
            return Observed::Lost;
        };
        match instance.check_live() {
            Ok(()) => Observed::Running,
            Err(InstanceError::Exited) => Observed::Exited,
            Err(InstanceError::Denied(_)) => {
                *held = None;
                Observed::Lost
            }
        }
    }
}

impl ServicePeer {
    /// Managed `PeerPid(pipe) == ServicePid && !service.HasExited`.
    fn serves(&self, pipe: &File) -> bool {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        held.as_mut()
            .is_some_and(|instance| instance.check_pipe_server(pipe.as_handle()).is_ok())
    }
}

// The store's owner side.

/// The store directory, pinned for the process (managed verifies each path
/// it touches; every open here is relative to this handle).
struct Store {
    directory: File,
    _ancestors: Vec<File>,
}

impl Store {
    fn open(path: &Path) -> io::Result<Self> {
        let (directory, ancestors, _) = paths::pin_root(path)?;
        verify_protected_directory(&directory)?;
        Ok(Self {
            directory,
            _ancestors: ancestors,
        })
    }

    fn run_root(&self, operation: OperationId, disposition: u32) -> io::Result<File> {
        let root = paths::open_relative(
            &self.directory,
            OsStr::new(&operation.compact()),
            FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            disposition,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        verify_protected_directory(&root)?;
        Ok(root)
    }
}

impl RunFiles for Store {
    fn read_pending(&self, limit: usize) -> io::Result<Vec<u8>> {
        let file = paths::open_relative(
            &self.directory,
            OsStr::new("pending.json"),
            FILE_GENERIC_READ,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        verify_protected_file(&file)?;
        let mut bytes = Vec::new();
        file.take(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1))
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn create_run_root(&self, operation: OperationId) -> io::Result<()> {
        self.run_root(operation, FILE_OPEN_IF).map(drop)
    }

    fn create_owner_result(&self, operation: OperationId, bytes: &[u8]) -> io::Result<()> {
        let root = self.run_root(operation, FILE_OPEN)?;
        let mut file = paths::open_relative(
            &root,
            OsStr::new(OWNER_RESULT),
            FILE_GENERIC_WRITE,
            FILE_SHARE_READ,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_WRITE_THROUGH,
        )?;
        file.write_all(bytes)?;
        file.sync_all()
    }
}

// The proxy.

/// `RunProxyAsync`: the private caller job, the owner launched outside it,
/// the owner's identity on standard output, and the liveness pump until the
/// owner exits.
fn run_proxy(run: &Run, executable: &Path, service: ServicePeer) -> io::Result<i32> {
    let (read, write) = control_pipe()?;
    let lifetime = CallerLifetime::create()?;
    let arguments = launch::owner_arguments(
        run,
        read.as_raw_handle() as usize,
        lifetime.job.as_raw_handle() as usize,
        lifetime.caller.as_raw_handle() as usize,
    );
    let owner = start_owner(executable, &arguments, &read, &lifetime);
    // Managed disposes its copy of the client handle and the lifetime's
    // query handles whatever the launch did; the job itself stays rooted.
    drop((read, lifetime));
    let (owner, pid) = owner?;
    let stop = Arc::new(AtomicBool::new(false));
    let pump = {
        let stop = stop.clone();
        let service = Arc::new(service);
        thread::spawn(move || {
            let mut write = File::from(write);
            while !stop.load(Ordering::Acquire) {
                // A lost Service observation ends the pump; the owner then
                // reads the control pipe's end (managed's `catch`).
                let Some(signal) = launch::proxy_signal(service.observe()) else {
                    return;
                };
                if write.write_all(&[signal]).is_err() {
                    return;
                }
                thread::sleep(PUMP);
            }
        })
    };
    let identity = OwnerIdentity {
        pid: i32::try_from(pid).map_err(|_| invalid("owner pid"))?,
        start_utc_ticks: start_ticks(&owner)?,
    };
    let frame = wire::frame(&identity.encode()).ok_or_else(|| invalid("identity frame"))?;
    let mut stdout = io::stdout().lock();
    stdout.write_all(&frame)?;
    stdout.flush()?;
    drop(stdout);
    // SAFETY: owner is the live process handle CreateProcessW returned.
    let code = unsafe {
        if WaitForSingleObject(owner.as_raw_handle(), INFINITE) != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0u32;
        check(GetExitCodeProcess(owner.as_raw_handle(), &mut code))?;
        code
    };
    stop.store(true, Ordering::Release);
    drop(pump);
    Ok(code.cast_signed())
}

/// Managed `AnonymousPipeServerStream(Out, Inheritable)`: an inheritable
/// read end for the owner and this process's write end.
fn control_pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: both outputs are writable and the attributes outlive the call.
    check(unsafe { CreatePipe(&mut read, &mut write, &attributes, 0) })?;
    let (read, write) = (owned(read)?, owned(write)?);
    // SAFETY: write is a live handle this process owns.
    check(unsafe { SetHandleInformation(write.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) })?;
    Ok((read, write))
}

/// Managed `So6120GuardianCallerLifetime.CreateForCurrentProcess`: a
/// private job that kills its members when its last handle closes and lets
/// the owner break away, with inheritable query handles to it and to this
/// process. The job's own handle is leaked: closing it would end the proxy.
struct CallerLifetime {
    job: OwnedHandle,
    caller: OwnedHandle,
}

const REQUIRED_JOB_FLAGS: u32 = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;

impl CallerLifetime {
    fn create() -> io::Result<Self> {
        // SAFETY: every handle is checked before use and owned once; the
        // limit structure outlives each call.
        unsafe {
            let job = owned(CreateJobObjectW(null(), null()))?;
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = REQUIRED_JOB_FLAGS;
            check(SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            ))?;
            let current = GetCurrentProcess();
            let mut query = null_mut();
            check(DuplicateHandle(
                current,
                job.as_raw_handle(),
                current,
                &mut query,
                JOB_OBJECT_QUERY,
                1,
                0,
            ))?;
            let query = owned(query)?;
            let caller = owned(OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                1,
                std::process::id(),
            ))?;
            check(AssignProcessToJobObject(job.as_raw_handle(), current))?;
            // Rooted until the operating system tears the process down.
            std::mem::forget(job);
            Ok(Self { job: query, caller })
        }
    }
}

fn inheritable(handle: RawHandle) -> io::Result<bool> {
    let mut flags = 0;
    // SAFETY: the caller borrows a live handle; flags is writable.
    check(unsafe { GetHandleInformation(handle, &mut flags) })?;
    Ok(flags & HANDLE_FLAG_INHERIT != 0)
}

/// Managed `VerifyReadablePipe`: a pipe this process can read.
fn readable_pipe(handle: RawHandle) -> io::Result<()> {
    // SAFETY: the caller borrows a live handle; the peek reads no data.
    unsafe {
        if GetFileType(handle) != FILE_TYPE_PIPE {
            return Err(invalid("The guardian control handle must refer to a pipe."));
        }
        let mut available = 0;
        check(PeekNamedPipe(
            handle,
            null_mut(),
            0,
            null_mut(),
            &mut available,
            null_mut(),
        ))
    }
}

/// Managed `So6120GuardianProcess.Start`: the owner in its own hidden
/// console, broken away from the caller job, inheriting exactly the control
/// read end and the two verification handles.
fn start_owner(
    executable: &Path,
    arguments: &[String],
    control: &OwnedHandle,
    lifetime: &CallerLifetime,
) -> io::Result<(OwnedHandle, u32)> {
    let image = executable
        .to_str()
        .ok_or_else(|| invalid("The guardian executable must have a fully qualified path."))?;
    let mut line: Vec<String> = vec![image.into()];
    line.extend(arguments.iter().cloned());
    let line = launch::command_line(&line)
        .ok_or_else(|| invalid("A guardian argument cannot contain a null character."))?;
    let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
    let handles = [
        control.as_raw_handle(),
        lifetime.job.as_raw_handle(),
        lifetime.caller.as_raw_handle(),
    ];
    readable_pipe(handles[0])?;
    for handle in handles {
        if !inheritable(handle)? {
            return Err(invalid("Guardian handles must be inheritable."));
        }
    }
    let image = wide(executable.as_os_str());
    let mut size = 0usize;
    // SAFETY: the sizing call writes only size.
    let sized = unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
    // SAFETY: GetLastError reads this thread's error.
    if sized != 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER || size == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut storage = vec![0u64; size.div_ceil(8)];
    let list: LPPROC_THREAD_ATTRIBUTE_LIST = storage.as_mut_ptr().cast();
    // SAFETY: the list has the reported, aligned capacity, is deleted once
    // after initialization, and the handle array outlives CreateProcessW.
    unsafe {
        check(InitializeProcThreadAttributeList(list, 1, 0, &mut size))?;
        let started = (|| {
            check(UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(&handles),
                null_mut(),
                null(),
            ))?;
            let mut startup = STARTUPINFOEXW::default();
            startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            startup.StartupInfo.dwFlags = STARTF_USESHOWWINDOW;
            startup.StartupInfo.wShowWindow = 0; // SW_HIDE
            startup.lpAttributeList = list;
            let mut process = PROCESS_INFORMATION::default();
            check(CreateProcessW(
                image.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_NEW_CONSOLE | CREATE_BREAKAWAY_FROM_JOB,
                null(),
                null(),
                (&raw const startup).cast(),
                &mut process,
            ))?;
            drop(owned(process.hThread));
            Ok((owned(process.hProcess)?, process.dwProcessId))
        })();
        DeleteProcThreadAttributeList(list);
        started
    }
}

/// The owner's start time as managed's `StartTime.ToUniversalTime().Ticks`.
fn start_ticks(process: &OwnedHandle) -> io::Result<i64> {
    let mut times = [Default::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: process is live; the four outputs are writable.
    check(unsafe { GetProcessTimes(process.as_raw_handle(), created, exited, kernel, user) })?;
    let filetime = u64::from(times[0].dwHighDateTime) << 32 | u64::from(times[0].dwLowDateTime);
    launch::utc_ticks(filetime).ok_or_else(|| invalid("owner start"))
}

// The owner.

/// Managed `VerifyOwnerIsolation`: inheritance off, a console of its own, a
/// live original caller inside its private kill-on-close, breakaway job,
/// and this process outside that job.
fn verify_owner_isolation(job: &OwnedHandle, caller: &OwnedHandle) -> io::Result<()> {
    let refuse = |message| Err(io::Error::other(message));
    // SAFETY: both handles are live and owned; every output is writable.
    unsafe {
        check(SetHandleInformation(
            job.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            0,
        ))?;
        check(SetHandleInformation(
            caller.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            0,
        ))?;
        if GetConsoleWindow().is_null() {
            return refuse("The guardian requires its own Windows console.");
        }
        let mut processes = [0u32; 2];
        let count = GetConsoleProcessList(processes.as_mut_ptr(), 2);
        if count == 0 {
            return Err(io::Error::last_os_error());
        }
        if count != 1 || processes[0] != std::process::id() {
            return refuse("The guardian cannot run in a shared console.");
        }
        let caller_id = GetProcessId(caller.as_raw_handle());
        if caller_id == 0 {
            return Err(io::Error::last_os_error());
        }
        if caller_id == std::process::id() {
            return refuse("The guardian cannot be its own caller.");
        }
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        check(QueryInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw mut limits).cast(),
            size_of_val(&limits) as u32,
            null_mut(),
        ))?;
        if limits.BasicLimitInformation.LimitFlags & REQUIRED_JOB_FLAGS != REQUIRED_JOB_FLAGS {
            return refuse(
                "The caller job must permit breakaway and terminate members when its last handle closes.",
            );
        }
        let (mut caller_in, mut owner_in) = (0, 0);
        check(IsProcessInJob(
            caller.as_raw_handle(),
            job.as_raw_handle(),
            &mut caller_in,
        ))?;
        check(IsProcessInJob(
            GetCurrentProcess(),
            job.as_raw_handle(),
            &mut owner_in,
        ))?;
        let wait = WaitForSingleObject(caller.as_raw_handle(), 0);
        if wait != WAIT_OBJECT_0 && wait != WAIT_TIMEOUT {
            return Err(io::Error::last_os_error());
        }
        if caller_in == 0 || owner_in != 0 || wait != WAIT_TIMEOUT {
            return refuse(
                "The guardian requires a live original caller in its private job and must run outside that job.",
            );
        }
    }
    Ok(())
}

/// Managed `VerifyInheritedControl`.
fn verify_control(control: &OwnedHandle) -> io::Result<()> {
    readable_pipe(control.as_raw_handle())?;
    // SAFETY: control is a live handle this process owns.
    check(unsafe { SetHandleInformation(control.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) })
}

/// One overlapped transfer on `pipe`, waited for to completion so the
/// `OVERLAPPED` outlives it; `deadline` cancels it first.
fn transfer(
    pipe: &File,
    buffer: &mut [u8],
    write: bool,
    deadline: Option<Duration>,
) -> io::Result<usize> {
    let handle = pipe.as_raw_handle();
    // SAFETY: a fresh manual-reset event, owned here.
    let event = owned(unsafe { CreateEventW(null(), 1, 0, null()) })?;
    let mut overlapped = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..Default::default()
    };
    let length = u32::try_from(buffer.len()).map_err(|_| invalid("transfer"))?;
    // SAFETY: buffer and overlapped stay alive and unmoved until
    // GetOverlappedResult below has waited for the operation to finish.
    unsafe {
        let started = if write {
            WriteFile(handle, buffer.as_ptr(), length, null_mut(), &mut overlapped)
        } else {
            ReadFile(
                handle,
                buffer.as_mut_ptr(),
                length,
                null_mut(),
                &mut overlapped,
            )
        };
        if started == 0 && GetLastError() != ERROR_IO_PENDING {
            return Err(io::Error::last_os_error());
        }
        if let Some(deadline) = deadline {
            let milliseconds = u32::try_from(deadline.as_millis()).unwrap_or(INFINITE - 1);
            if WaitForSingleObject(event.as_raw_handle(), milliseconds) != WAIT_OBJECT_0 {
                CancelIoEx(handle, &overlapped);
            }
        }
        let mut done = 0u32;
        check(GetOverlappedResult(handle, &overlapped, &mut done, 1))?;
        Ok(done as usize)
    }
}

fn read_exact(pipe: &File, buffer: &mut [u8]) -> io::Result<()> {
    let mut filled = 0;
    while filled < buffer.len() {
        match transfer(pipe, &mut buffer[filled..], false, None)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            read => filled += read,
        }
    }
    Ok(())
}

/// Managed `FanStopGuardianTransport.ReadAsync`'s frame.
fn read_frame(pipe: &File) -> io::Result<Vec<u8>> {
    let mut length = [0u8; 4];
    read_exact(pipe, &mut length)?;
    let length =
        wire::frame_length(length).ok_or_else(|| invalid("Invalid guardian frame length."))?;
    let mut payload = vec![0u8; length];
    read_exact(pipe, &mut payload)?;
    Ok(payload)
}

fn write_frame(pipe: &File, payload: &[u8]) -> io::Result<()> {
    let mut frame =
        wire::frame(payload).ok_or_else(|| invalid("Invalid guardian frame length."))?;
    let deadline = Instant::now() + STATUS_DEADLINE;
    let mut sent = 0;
    while sent < frame.len() {
        let left = deadline
            .checked_duration_since(Instant::now())
            .ok_or(io::ErrorKind::TimedOut)?;
        match transfer(pipe, &mut frame[sent..], true, Some(left))? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            written => sent += written,
        }
    }
    Ok(())
}

/// Managed `NamedPipeClientStream.ConnectAsync` within `deadline`, at the
/// identification level the other native clients use, so the Service can
/// read this owner's token. The caller still checks the server's process.
fn connect(name: &str, deadline: Instant) -> Result<File, &'static str> {
    let path = wide(OsStr::new(&format!(r"\\.\pipe\{name}")));
    loop {
        // SAFETY: path is NUL-terminated; the result is checked.
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            )
        };
        if let Ok(handle) = owned(handle) {
            return Ok(File::from(handle));
        }
        let error = io::Error::last_os_error();
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return Err("OperationCanceledException");
        };
        match error.raw_os_error().map(|code| code as u32) {
            Some(ERROR_PIPE_BUSY) => {
                let wait = u32::try_from(left.as_millis())
                    .unwrap_or(u32::MAX - 1)
                    .max(1);
                // SAFETY: path is NUL-terminated.
                unsafe { WaitNamedPipeW(path.as_ptr(), wait) };
            }
            Some(ERROR_FILE_NOT_FOUND) => thread::sleep(left.min(Duration::from_millis(50))),
            _ => return Err(store::exception(&error)),
        }
    }
}

/// The owner's operating-system checks.
struct System<'a> {
    service: &'a ServicePeer,
}

/// The held exclusion semaphore; dropping it releases it.
struct Exclusion(OwnedHandle);

impl Drop for Exclusion {
    fn drop(&mut self) {
        // SAFETY: the handle is live and this owner took its one count.
        unsafe { ReleaseSemaphore(self.0.as_raw_handle(), 1, null_mut()) };
    }
}

impl OwnerSystem for System<'_> {
    type Exclusion = Exclusion;

    fn require_system_session(&mut self) -> Result<(), Failure> {
        let denied = |message: &'static str| Failure::new("UnauthorizedAccessException", message);
        let identity = process_token()
            .and_then(|token| Identity::read(&token))
            .map_err(|error| Failure::new(store::exception(&error), error.to_string()))?;
        if !local_system(&identity) {
            return Err(denied(
                "The fan guardian requires the installed LocalSystem service.",
            ));
        }
        if identity.session != 0 {
            return Err(denied("The guardian requires service session zero."));
        }
        Ok(())
    }

    fn try_exclusion(&mut self) -> Result<Option<Exclusion>, Failure> {
        let name = wide(OsStr::new(EXCLUSION));
        // SAFETY: name is NUL-terminated; the handle is checked and owned.
        let semaphore =
            owned(unsafe { CreateSemaphoreW(null(), 1, 1, name.as_ptr()) }).map_err(|error| {
                Failure::new("WaitHandleCannotBeOpenedException", error.to_string())
            })?;
        // SAFETY: semaphore is live.
        match unsafe { WaitForSingleObject(semaphore.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(Some(Exclusion(semaphore))),
            WAIT_TIMEOUT => Ok(None),
            _ => Err(Failure::new(
                "Win32Exception",
                io::Error::last_os_error().to_string(),
            )),
        }
    }

    fn service(&mut self) -> Observed {
        self.service.observe()
    }
}

/// The owner's Windows host.
type Composed = WindowsHost<WindowsAdapterChannel, fn() -> Temperatures>;

/// The owner's Windows host for `request`, on the clock `stop` reads: the
/// installed CPU helper and NVML, and the 07/8C query on the exact control
/// collection under the delegated lease.
#[cfg(not(test))]
fn owner_host(request: &StopRequest, shell: Shell) -> Result<(Composed, MonotonicClock), Failure> {
    Ok(super::host::windows_host(
        request,
        shell,
        WindowsAdapterChannel,
        Temperatures::installed,
    ))
}

/// No test build composes the installed temperature source
/// (`fan_stop_host::temperature`), so this one refuses. This is why the
/// owner's `make` stays fallible: a refusal after the exclusion is
/// recorded like any other.
#[cfg(test)]
fn owner_host(_: &StopRequest, _: Shell) -> Result<(Composed, MonotonicClock), Failure> {
    Err(Failure::new(
        "InvalidOperationException",
        "No test build composes the guardian's installed temperature source.",
    ))
}

/// `RunOwnerAsync` and `ExecuteOwner`.
fn run_owner(
    run: &Run,
    files: Rc<Store>,
    reservation: Reservation,
    service: Arc<ServicePeer>,
    control: File,
) -> i32 {
    let startup = Instant::now() + STARTUP;
    let pipe = match connect(&run.pipe, startup) {
        Ok(pipe) if service.serves(&pipe) && service.running() => pipe,
        refused => {
            let error = refused.err().unwrap_or("InvalidDataException");
            return match record_startup_refusal(&files, run.operation, error) {
                Ok(()) => 0,
                Err(_) => FAILED,
            };
        }
    };
    let pipe = Arc::new(pipe);
    let signals = Arc::new(Signals::new());
    let outbox = Outbox::default();
    let done = Arc::new(AtomicBool::new(false));
    let operation = run.operation;

    let writer = {
        let (pipe, signals, outbox) = (pipe.clone(), signals.clone(), outbox.clone());
        thread::spawn(move || {
            while let Some(status) = outbox.next() {
                if write_frame(&pipe, &status.encode()).is_err() {
                    signals.disconnected(Channel::Service);
                    return;
                }
            }
        })
    };
    {
        let (pipe, signals) = (pipe.clone(), signals.clone());
        thread::spawn(move || {
            while let Ok(payload) = read_frame(&pipe) {
                let Some(byte) = wire::service_signal(&payload, operation) else {
                    break;
                };
                if !signals.receive(Channel::Service, byte) {
                    return;
                }
            }
            signals.disconnected(Channel::Service);
        });
    }
    {
        let signals = signals.clone();
        let mut control = control;
        thread::spawn(move || {
            let mut byte = [0u8; 1];
            while matches!(control.read(&mut byte), Ok(1)) {
                if !signals.receive(Channel::Proxy, byte[0]) {
                    return;
                }
            }
            signals.disconnected(Channel::Proxy);
        });
    }
    {
        let (signals, done) = (signals.clone(), done.clone());
        thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                signals.check();
                thread::sleep(WATCHDOG);
            }
        });
    }
    let left = startup.saturating_duration_since(Instant::now());
    if !signals.await_first_heartbeats(left) {
        signals.cancel();
    }
    let owner = Owner {
        request: StopRequest {
            operation,
            service_pid: reservation.service_pid,
            service_start_utc_ticks: reservation.service_start_utc_ticks,
            settings: reservation.settings,
        },
        system: System { service: &service },
        files: files.clone(),
        publish: outbox.clone(),
        caller: signals.clone(),
    };
    let shell = handles::shell(signals, service.clone(), files, reservation);
    match owner.execute(|request| owner_host(request, shell)) {
        Exit::Ended(_) => {
            outbox.close();
            // The terminal status is sent before the owner exits.
            let _ = writer.join();
            done.store(true, Ordering::Release);
            0
        }
        Exit::Parked(parked) => {
            // Managed `Thread.Sleep(Infinite)` with `GC.KeepAlive`: the
            // exclusion, port, pin and journal stay held until the
            // operating system ends this process.
            let _retained = parked;
            loop {
                thread::park();
            }
        }
    }
}
