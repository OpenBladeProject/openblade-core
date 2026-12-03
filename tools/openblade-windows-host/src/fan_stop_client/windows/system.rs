//! The client's operating-system side: the installation checks, the
//! reservation store, the pipe, the proxy launch and the retained owner.
//! No test build calls these; they are left to attended validation.
#![allow(unsafe_code)]

use super::client::{Channel, Installation, Owner, OwnerFacts, Proxy, System};
use super::failure::named;
use crate::child_process::{Child, Console};
use crate::fan_stop_process::launch::{self, Run};
use crate::fan_stop_store::ReservationStore;
use crate::guardian_installation::{require_local_system, verify_installed_image};
use crate::overlapped;
use crate::retained_process::{InstanceError, RetainedProcessInstance};
use openblade_domain::fan_stop::guardian::MAXIMUM_FRAME_BYTES;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_INVALID_PARAMETER, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, PIPE_ACCESS_INBOUND,
};
use windows_sys::Win32::System::IO::CancelIoEx;
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_SYNCHRONIZE,
};

/// A protected DACL with one grant to SYSTEM. Managed's
/// `PipeOptions.CurrentUserOnly` grants the token's owner SID, which for
/// LocalSystem is Administrators, so this is stricter: only a LocalSystem
/// process, the owner among them, can connect. The owner connects at the
/// identification level, which needs no further grant.
const SYSTEM_ONLY: &str = "D:P(A;;GA;;;SY)";

/// The proxy's standard output pipe's name after the Service pipe's.
const OUTPUT_SUFFIX: &str = ".Output";

/// The owner's process object as `RetainedProcessInstance` retains it.
const OWNER_ACCESS: u32 = PROCESS_QUERY_INFORMATION | PROCESS_SYNCHRONIZE;

fn wide(text: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.encode_wide().chain([0]).collect()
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

/// The end of a pipe is the end of its stream.
fn end_of_pipe(result: io::Result<usize>) -> io::Result<usize> {
    match result {
        Err(error) if error.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(0),
        other => other,
    }
}

/// Managed's constructor checks (`WindowsFanStopGuardianClient.cs` 33-39)
/// and the reservation's Service identity (`Process.GetCurrentProcess`,
/// 69-73).
pub(super) fn installation() -> io::Result<Installation> {
    require_local_system()?;
    let service = std::env::current_exe()?;
    let directory = service
        .parent()
        .ok_or_else(|| invalid("Guardian paths must be local absolute paths."))?
        .to_path_buf();
    let image = directory.join(launch::IMAGE_NAME);
    // The image and its directory, as managed verifies both.
    verify_installed_image(&image)?;
    let store = ReservationStore::path()?
        .to_str()
        .ok_or_else(|| invalid("Guardian paths must be local absolute paths."))?
        .to_owned();
    let current = RetainedProcessInstance::capture_self()?;
    let service_start_utc_ticks =
        launch::utc_ticks(current.creation()).ok_or_else(|| invalid("service start"))?;
    Ok(Installation {
        service_pid: std::process::id(),
        service_start_utc_ticks,
        image,
        directory,
        store,
    })
}

/// The production seam.
pub(super) struct Os {
    store: ReservationStore,
}

impl Os {
    pub(super) const fn new(store: ReservationStore) -> Self {
        Self { store }
    }
}

/// One named pipe server instance, created first and alone, with the
/// SYSTEM-only descriptor.
fn create_pipe(name: &str, access: u32, out_buffer: u32) -> io::Result<File> {
    let descriptor = crate::pipe_primitives::descriptor(SYSTEM_ONLY)?;
    let attributes = descriptor.security_attributes();
    let path = wide(OsStr::new(&format!(r"\\.\pipe\{name}")));
    let buffer = MAXIMUM_FRAME_BYTES as u32;
    // SAFETY: path is NUL-terminated and the attributes outlive the call;
    // the result is checked and owned once.
    let pipe = unsafe {
        CreateNamedPipeW(
            path.as_ptr(),
            access | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            out_buffer,
            buffer,
            0,
            &attributes,
        )
    };
    Ok(File::from(owned(pipe)?))
}

impl System for Os {
    type Store = ReservationStore;
    type Channel = ServerPipe;
    type Proxy = ProxyProcess;
    type Owner = OwnerProcess;

    fn store(&self) -> &ReservationStore {
        &self.store
    }

    fn verify_image(&self, image: &Path) -> io::Result<()> {
        verify_installed_image(image)
    }

    /// Managed's `NamedPipeServerStream(InOut, 1, Byte, Asynchronous |
    /// CurrentUserOnly | FirstPipeInstance, 8192, 8192)`.
    fn create_channel(&self, name: &str) -> io::Result<ServerPipe> {
        Ok(ServerPipe {
            pipe: create_pipe(name, PIPE_ACCESS_DUPLEX, MAXIMUM_FRAME_BYTES as u32)?,
            closed: AtomicBool::new(false),
        })
    }

    /// Managed's `ProcessStartInfo` (84-94): no shell, no window, standard
    /// output captured, the Service's directory. The output is a pipe this
    /// process reads overlapped, so the identity read keeps its deadline;
    /// the proxy inherits only its synchronous write end.
    fn launch(&self, image: &Path, directory: &Path, run: &Run) -> io::Result<ProxyProcess> {
        let arguments = launch::proxy_arguments(run);
        let name = format!("{}{OUTPUT_SUFFIX}", run.pipe);
        let output = create_pipe(&name, PIPE_ACCESS_INBOUND, 0)?;
        let path = wide(OsStr::new(&format!(r"\\.\pipe\{name}")));
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: 1,
        };
        // SAFETY: path is NUL-terminated and the attributes outlive the
        // call; the result is checked and owned once.
        let write = owned(unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_WRITE,
                0,
                &attributes,
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        })?;
        let (process, _) = Child {
            image,
            arguments: &arguments,
            inherit: &[write.as_raw_handle()],
            console: Console::Output(write.as_raw_handle()),
            flags: CREATE_NO_WINDOW,
            directory: Some(directory),
        }
        .spawn()?;
        // Only the proxy holds the write end now: its exit ends the stream.
        drop(write);
        Ok(ProxyProcess {
            _process: process,
            output,
        })
    }

    /// Managed `Process.GetProcessById` and its `SafeHandle`: one open, then
    /// that original object is retained. A process that is gone is
    /// managed's `ArgumentException`; one that has exited, its refusal.
    fn open_owner(&self, pid: u32) -> io::Result<OwnerProcess> {
        // SAFETY: the result is checked and owned once.
        let handle = unsafe { OpenProcess(OWNER_ACCESS, 0, pid) };
        let handle = owned(handle).map_err(|error| {
            if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                named(
                    io::ErrorKind::NotFound,
                    "ArgumentException",
                    "Guardian owner process is not running.",
                )
            } else {
                error
            }
        })?;
        match RetainedProcessInstance::capture(handle.as_handle()) {
            Ok(instance) => Ok(OwnerProcess(instance)),
            Err(InstanceError::Exited) => Err(named(
                io::ErrorKind::PermissionDenied,
                "UnauthorizedAccessException",
                "Guardian peer is not the original installed process.",
            )),
            Err(InstanceError::Denied(error)) => Err(error),
        }
    }

    fn spawn(&self, work: Box<dyn FnOnce() + Send>) -> io::Result<JoinHandle<()>> {
        thread::Builder::new()
            .name("fan-stop-guardian-client".into())
            .spawn(work)
    }
}

/// The pipe's Service end.
pub(super) struct ServerPipe {
    pipe: File,
    closed: AtomicBool,
}

impl Channel for ServerPipe {
    fn accept(&self, deadline: Duration) -> io::Result<()> {
        overlapped::connect(&self.pipe, deadline)
    }

    fn client_pid(&self) -> io::Result<u32> {
        let mut pid = 0;
        // SAFETY: the pipe is live; pid is writable.
        if unsafe { GetNamedPipeClientProcessId(self.pipe.as_raw_handle(), &mut pid) } == 0 {
            return Err(io::Error::other(
                "Guardian pipe peer identity is unavailable.",
            ));
        }
        Ok(pid)
    }

    fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        end_of_pipe(overlapped::transfer(&self.pipe, buffer, false, None))
    }

    fn write(&self, bytes: &[u8], deadline: Duration) -> io::Result<()> {
        let deadline = Instant::now() + deadline;
        let mut frame = bytes.to_vec();
        let mut sent = 0;
        while sent < frame.len() {
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or(io::ErrorKind::TimedOut)?;
            match overlapped::transfer(&self.pipe, &mut frame[sent..], true, Some(left))? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                written => sent += written,
            }
        }
        Ok(())
    }

    /// Managed's `pipe.Dispose()`: the disconnect fails every later
    /// transfer, and the cancel ends the pending ones.
    fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        // SAFETY: the pipe is live until this value drops.
        unsafe {
            DisconnectNamedPipe(self.pipe.as_raw_handle());
            CancelIoEx(self.pipe.as_raw_handle(), null());
        }
    }
}

/// The launched proxy's process object and its standard output.
pub(super) struct ProxyProcess {
    /// Held for the run (managed `using (proxy)`), never terminated.
    _process: OwnedHandle,
    output: File,
}

impl Proxy for ProxyProcess {
    fn read(&mut self, buffer: &mut [u8], deadline: Duration) -> io::Result<usize> {
        end_of_pipe(overlapped::transfer(
            &self.output,
            buffer,
            false,
            Some(deadline),
        ))
    }
}

/// The retained original owner process object.
pub(super) struct OwnerProcess(RetainedProcessInstance);

impl Owner for OwnerProcess {
    fn facts(&self) -> io::Result<OwnerFacts> {
        Ok(OwnerFacts {
            start_utc_ticks: launch::utc_ticks(self.0.creation())
                .ok_or_else(|| invalid("owner start"))?,
            image: self.0.image(),
            session: self.0.session(),
        })
    }

    fn wait_exit(&self) -> io::Result<u32> {
        self.0.wait_exit()
    }
}
