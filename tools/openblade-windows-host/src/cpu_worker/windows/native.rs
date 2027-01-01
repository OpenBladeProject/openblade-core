//! Win32 handle setup. All blocking launch calls run on a blocking executor.
#![allow(unsafe_code)]

use std::{
    ffi::{OsStr, OsString, c_void},
    fs::{self, File},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::Mutex,
};

use tokio::{io::join, net::windows::named_pipe::NamedPipeServer, sync::oneshot};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_INSUFFICIENT_BUFFER, GENERIC_READ, GENERIC_WRITE, HANDLE, HANDLE_FLAG_INHERIT,
            INVALID_HANDLE_VALUE, LocalFree, SetHandleInformation, WAIT_FAILED, WAIT_OBJECT_0,
            WAIT_TIMEOUT,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ,
            OPEN_EXISTING, PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND, SECURITY_IDENTIFICATION,
            SECURITY_SQOS_PRESENT,
        },
        System::{
            Com::CoCreateGuid,
            JobObjects::{
                CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
            Pipes::{CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_REJECT_REMOTE_CLIENTS},
            Threading::{
                CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
                DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcessId,
                INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
                PROCESS_INFORMATION, RegisterWaitForSingleObject, STARTF_USESTDHANDLES,
                STARTUPINFOEXW, UnregisterWaitEx, UpdateProcThreadAttribute, WT_EXECUTEONLYONCE,
                WaitForSingleObject,
            },
        },
    },
    core::GUID,
};

use super::{Fault, Image, Pipes, ProcessOwner, Stage};

const PIPE_BUFFER: u32 = 4096;

pub(super) struct Process {
    // Declared first: the wait is unregistered before the handle it waits on
    // is closed.
    wait: Option<ExitWait>,
    job: Option<OwnedHandle>,
    process: OwnedHandle,
}

impl ProcessOwner for Process {
    fn close_job(&mut self) {
        drop(self.job.take());
    }

    fn exit_signal(&mut self) -> Result<oneshot::Receiver<()>, Fault> {
        let (wait, signal) = ExitWait::register(self.process.as_raw_handle())?;
        self.wait = Some(wait);
        Ok(signal)
    }

    fn exited(&self) -> Result<bool, Fault> {
        // SAFETY: the retained process handle is live for the whole zero-time wait.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            WAIT_FAILED => Err(last(Stage::ObserveExit)),
            _ => Err(Fault::new(
                Stage::ObserveExit,
                io::ErrorKind::InvalidData.into(),
            )),
        }
    }
}

type SignalSlot = Mutex<Option<oneshot::Sender<()>>>;

/// A one-shot thread-pool wait on a handle: the callback sends once when the
/// handle signals, and no thread or timer wakes before that.
pub(super) struct ExitWait {
    handle: HANDLE,
    /// Owned by this wait; the callback borrows it until unregistration.
    slot: *mut SignalSlot,
}

// SAFETY: the wait handle and the slot are owned by this value alone; the
// slot is a Mutex, so the pool callback may use it from its own thread.
unsafe impl Send for ExitWait {}

impl ExitWait {
    /// Waits on `object`, which the caller keeps open until this is dropped.
    pub(super) fn register(object: HANDLE) -> Result<(Self, oneshot::Receiver<()>), Fault> {
        let (sender, signal) = oneshot::channel();
        let slot = Box::into_raw(Box::new(Mutex::new(Some(sender))));
        let mut handle = null_mut();
        // SAFETY: `object` is a live waitable handle the caller keeps open
        // until this wait is dropped, and `slot` stays valid until then.
        let registered = unsafe {
            RegisterWaitForSingleObject(
                &mut handle,
                object,
                Some(signaled),
                slot.cast_const().cast(),
                INFINITE,
                WT_EXECUTEONLYONCE,
            )
        };
        if registered == 0 {
            let fault = last(Stage::ObserveExit);
            // SAFETY: registration failed, so no callback holds the slot.
            drop(unsafe { Box::from_raw(slot) });
            return Err(fault);
        }
        Ok((Self { handle, slot }, signal))
    }
}

impl Drop for ExitWait {
    fn drop(&mut self) {
        // SAFETY: a registered wait handle. INVALID_HANDLE_VALUE waits for a
        // running callback, so none can use the slot after a success.
        if unsafe { UnregisterWaitEx(self.handle, INVALID_HANDLE_VALUE) } != 0 {
            // SAFETY: the slot came from Box::into_raw and is unreferenced.
            drop(unsafe { Box::from_raw(self.slot) });
        }
        // Otherwise a callback might still run: the slot is leaked, not freed.
    }
}

unsafe extern "system" fn signaled(slot: *mut c_void, _timed_out: bool) {
    // SAFETY: the slot outlives the registration (`ExitWait::drop`).
    let slot = unsafe { &*slot.cast::<SignalSlot>() };
    if let Some(sender) = slot.lock().ok().and_then(|mut sender| sender.take()) {
        let _ = sender.send(());
    }
}

pub(super) struct ParentPipes {
    stdout: OwnedHandle,
    stdin: OwnedHandle,
}

impl ParentPipes {
    pub(super) fn register(self) -> Result<Pipes, Fault> {
        // SAFETY: these are distinct, connected, overlapped server ends. Tokio
        // takes ownership immediately, including on registration failure.
        let stdout = unsafe { NamedPipeServer::from_raw_handle(self.stdout.into_raw_handle()) }
            .map_err(|err| Fault::new(Stage::RegisterPipe, err))?;
        let stdin = unsafe { NamedPipeServer::from_raw_handle(self.stdin.into_raw_handle()) }
            .map_err(|err| Fault::new(Stage::RegisterPipe, err))?;
        Ok(join(stdout, stdin))
    }
}

pub(super) fn launch(spec: &Image) -> Result<(Process, ParentPipes), Fault> {
    let image_error = |err| Fault::new(Stage::Image, err);
    let directory = spec.directory.resolve().map_err(image_error)?;
    let directory = fs::canonicalize(&directory).map_err(image_error)?;
    let image_path = directory.join(spec.name);
    let image = fs::canonicalize(&image_path).map_err(image_error)?;
    if image != image_path {
        return Err(image_error(io::ErrorKind::InvalidInput.into()));
    }
    // Pin the image file against ordinary write/delete sharing during launch.
    let pinned_image = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&image)
        .map_err(image_error)?;
    if !pinned_image.metadata().map_err(image_error)?.is_file() {
        return Err(image_error(io::ErrorKind::InvalidInput.into()));
    }
    let application = wide(plain(&image).as_os_str())?;
    let cwd = wide(plain(&directory).as_os_str())?;
    // CreateProcessW is given an explicit application path, so this string only
    // supplies a fixed argv[0] and the image's fixed arguments.
    let mut command = wide(OsStr::new(&spec.command_line()))?;
    let empty_environment = [0_u16; 2];
    // A null block inherits this process's environment.
    let (environment, unicode) = if spec.inherit_environment {
        (null(), 0)
    } else {
        (
            empty_environment.as_ptr().cast(),
            CREATE_UNICODE_ENVIRONMENT,
        )
    };

    let job = kill_job()?;
    let (stdin, child_in) = pipe(spec.pipes, PIPE_ACCESS_OUTBOUND, GENERIC_READ)?;
    let (stdout, child_out) = pipe(spec.pipes, PIPE_ACCESS_INBOUND, GENERIC_WRITE)?;
    let stderr = File::options()
        .write(true)
        .open("NUL")
        .map_err(|err| Fault::new(Stage::Stderr, err))?;
    inherit(stderr.as_raw_handle(), Stage::Stderr)?;

    let handles = [
        child_in.as_raw_handle(),
        child_out.as_raw_handle(),
        stderr.as_raw_handle(),
    ];
    let jobs = [job.as_raw_handle()];
    let mut attributes = Attributes::new()?;
    attributes.set(
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        &handles,
        Stage::HandleList,
    )?;
    attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs, Stage::JobList)?;

    let mut info = STARTUPINFOEXW::default();
    info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    info.StartupInfo.hStdInput = handles[0];
    info.StartupInfo.hStdOutput = handles[1];
    info.StartupInfo.hStdError = handles[2];
    info.lpAttributeList = attributes.raw();
    let mut created = PROCESS_INFORMATION::default();

    // SAFETY: both attribute arrays and all referenced handles outlive the
    // initialized list. All strings and the environment are terminated. The
    // command buffer and result are writable.
    check(
        unsafe {
            CreateProcessW(
                application.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | unicode,
                environment,
                cwd.as_ptr(),
                &info.StartupInfo,
                &mut created,
            )
        },
        Stage::CreateProcessWithJob,
    )?;

    // SAFETY: success returns unique, owned process and primary-thread handles.
    let process = unsafe { OwnedHandle::from_raw_handle(created.hProcess) };
    drop(unsafe { OwnedHandle::from_raw_handle(created.hThread) });
    Ok((
        Process {
            wait: None,
            job: Some(job),
            process,
        },
        ParentPipes { stdout, stdin },
    ))
}

fn kill_job() -> Result<OwnedHandle, Fault> {
    // SAFETY: null attributes create a non-inheritable, unnamed handle.
    let job = owned(
        unsafe { CreateJobObjectW(null(), null()) },
        Stage::CreateJob,
    )?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: a live job handle and a correctly sized extended limit structure.
    check(
        unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        },
        Stage::ConfigureJob,
    )?;
    Ok(job)
}

/// The private pipes' protected DACL: full access for LocalSystem and the
/// creating token's owner, and none for anyone else. The default named-pipe
/// DACL also gives Everyone and Anonymous read access, which would let
/// another local user open the single instance first.
const PIPE_SECURITY: &str = "D:P(A;;GA;;;SY)(A;;GA;;;OW)";

/// A self-relative security descriptor from `PIPE_SECURITY`.
struct PipeSecurity(PSECURITY_DESCRIPTOR);

impl PipeSecurity {
    fn new() -> Result<Self, Fault> {
        let sddl: Vec<u16> = PIPE_SECURITY.encode_utf16().chain([0]).collect();
        let mut descriptor = null_mut();
        // SAFETY: a terminated SDDL string and writable descriptor storage;
        // the size output is optional.
        check(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    null_mut(),
                )
            },
            Stage::Pipe,
        )?;
        Ok(Self(descriptor))
    }
}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        // SAFETY: the descriptor was allocated by LocalAlloc in the conversion.
        unsafe { LocalFree(self.0) };
    }
}

pub(super) fn pipe(
    prefix: &str,
    server_access: u32,
    client_access: u32,
) -> Result<(OwnedHandle, OwnedHandle), Fault> {
    let mut nonce = GUID::default();
    // SAFETY: writable GUID storage.
    let result = unsafe { CoCreateGuid(&mut nonce) };
    if result < 0 {
        return Err(Fault::new(
            Stage::Pipe,
            io::Error::from_raw_os_error(result),
        ));
    }
    let name = format!(
        r"\\.\pipe\{prefix}-{:08x}{:04x}{:04x}{:016x}",
        nonce.data1,
        nonce.data2,
        nonce.data3,
        u64::from_be_bytes(nonce.data4),
    );
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let descriptor = PipeSecurity::new()?;
    let server_security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    // SAFETY: the name is terminated, the descriptor outlives the call, and
    // the first-instance flag refuses a name another process created first.
    let server = owned(
        unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                server_access | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BUFFER,
                PIPE_BUFFER,
                0,
                &server_security,
            )
        },
        Stage::Pipe,
    )?;
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 0,
    };
    // SAFETY: the terminated name identifies the server held above. The client
    // end uses synchronous byte-mode I/O for the fixture's standard streams.
    let client = owned(
        unsafe {
            CreateFileW(
                name.as_ptr(),
                client_access,
                0,
                &security,
                OPEN_EXISTING,
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            )
        },
        Stage::Pipe,
    )?;
    let mut peer = 0;
    // SAFETY: the server is connected and peer has space for a process ID.
    check(
        unsafe { GetNamedPipeClientProcessId(server.as_raw_handle(), &mut peer) },
        Stage::Pipe,
    )?;
    if peer != unsafe { GetCurrentProcessId() } {
        return Err(Fault::new(
            Stage::Pipe,
            io::ErrorKind::PermissionDenied.into(),
        ));
    }
    inherit(client.as_raw_handle(), Stage::Pipe)?;
    Ok((server, client))
}

struct Attributes(Vec<usize>);

impl Attributes {
    fn new() -> Result<Self, Fault> {
        let mut size = 0;
        // SAFETY: the null-list call queries the required storage.
        let result = unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size) };
        let error = last(Stage::HandleList);
        if result != 0 || error.win32 != Some(ERROR_INSUFFICIENT_BUFFER as i32) || size == 0 {
            return Err(error);
        }
        let mut buffer = vec![0_usize; size.div_ceil(size_of::<usize>())];
        // SAFETY: pointer-aligned writable storage of at least the returned size.
        check(
            unsafe {
                InitializeProcThreadAttributeList(buffer.as_mut_ptr().cast(), 2, 0, &mut size)
            },
            Stage::HandleList,
        )?;
        Ok(Self(buffer))
    }

    fn raw(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    fn set(&mut self, key: u32, handles: &[HANDLE], stage: Stage) -> Result<(), Fault> {
        // SAFETY: the caller keeps the backing arrays and handles alive until
        // this attribute list is deleted.
        check(
            unsafe {
                UpdateProcThreadAttribute(
                    self.raw(),
                    0,
                    key as usize,
                    handles.as_ptr().cast(),
                    size_of_val(handles),
                    null_mut(),
                    null(),
                )
            },
            stage,
        )
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: constructed only after a successful initialization.
        unsafe { DeleteProcThreadAttributeList(self.raw()) };
    }
}

/// A canonical drive path without the verbatim `\\?\` prefix
/// `fs::canonicalize` adds, as managed passes the helper's path. Any other
/// form, such as a verbatim UNC path, is kept.
pub(super) fn plain(path: &Path) -> PathBuf {
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    match units.as_slice() {
        [0x5C, 0x5C, 0x3F, 0x5C, drive, 0x3A, 0x5C, ..]
            if u8::try_from(*drive).is_ok_and(|drive| drive.is_ascii_alphabetic()) =>
        {
            PathBuf::from(OsString::from_wide(&units[4..]))
        }
        _ => path.to_owned(),
    }
}

fn wide(value: &OsStr) -> Result<Vec<u16>, Fault> {
    let mut units: Vec<u16> = value.encode_wide().collect();
    if units.contains(&0) {
        return Err(Fault::new(Stage::Image, io::ErrorKind::InvalidInput.into()));
    }
    units.push(0);
    Ok(units)
}

fn inherit(handle: HANDLE, stage: Stage) -> Result<(), Fault> {
    // SAFETY: the caller holds a live owned handle.
    check(
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) },
        stage,
    )
}

fn owned(handle: HANDLE, stage: Stage) -> Result<OwnedHandle, Fault> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(last(stage));
    }
    // SAFETY: used only for new owned handles returned by successful Win32 calls.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn check(result: i32, stage: Stage) -> Result<(), Fault> {
    if result == 0 {
        Err(last(stage))
    } else {
        Ok(())
    }
}

fn last(stage: Stage) -> Fault {
    Fault::new(stage, io::Error::last_os_error())
}
