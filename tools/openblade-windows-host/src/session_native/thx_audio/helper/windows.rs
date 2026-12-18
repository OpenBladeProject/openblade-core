//! The Windows helper process: the Agent-side child factory (managed
//! `WindowsThxAudioHelperChildFactory` and `WindowsThxAudioHelperChild`), the
//! helper-mode entry (managed `ThxAudioHelperHost` with its channel connector
//! and parent verifier) and the vendor client loader (managed
//! `ThxAudioNativeAdapter`, its setters included).
//!
//! None of this runs in development: tests drive `client` and `command`
//! through scripted children and vendors.
#![allow(unsafe_code)]

use super::super::admission::windows::{Source, component_path, open_verified_component};
use super::super::wire;
use super::client::{Child, Factory, TERMINATION};
use super::command::{Command, Vendor};
use super::legacy::windows::WindowsBackend;
use super::{COMMAND_SWITCH, MAXIMUM_LINE, pipe_name, system_effects};
use crate::driver_trust::{
    package::{Machine as _, Registry},
    windows::Machine,
};
use openblade_windows_host::pipe::{Connection, Endpoint};
use std::{
    ffi::{CString, c_char},
    fs::{File, OpenOptions},
    io::{self, BufReader},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::PathBuf,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader as AsyncBufReader};
use windows_sys::Win32::{
    Foundation::{FARPROC, HMODULE, WAIT_OBJECT_0},
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    Storage::FileSystem::SECURITY_IDENTIFICATION,
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
        LibraryLoader::{
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
            GetModuleHandleExW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
            SetDefaultDllDirectories,
        },
        Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId},
        Threading::{CREATE_NO_WINDOW, GetExitCodeProcess, TerminateProcess, WaitForSingleObject},
    },
};

/// Managed `ConnectTimeout`.
const CONNECT: Duration = Duration::from_secs(5);
const EXIT_POLL: Duration = Duration::from_millis(25);

/// One helper's kill-on-close job. The helper is assigned to it before any
/// exchange and every process it starts joins it, so terminating the job
/// ends the helper's whole tree, as managed `Kill(entireProcessTree: true)`
/// does. Closing it, which dropping the child or the Agent's exit does,
/// ends anything of that tree still running.
struct Job(OwnedHandle);

impl Job {
    fn new() -> io::Result<Self> {
        // SAFETY: an anonymous job with default security.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateJobObjectW returned an owned handle.
        let job = Self(unsafe { OwnedHandle::from_raw_handle(raw) });
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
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
}

/// Starts helpers of this image, each in its own job.
pub(crate) struct WindowsFactory {
    image: PathBuf,
}

impl WindowsFactory {
    pub(crate) fn new(origin: &crate::loaded_origin::Origin) -> Self {
        Self {
            image: origin.image.clone(),
        }
    }
}

/// The managed exception type a start failure stands for.
fn start_failure(_: io::Error) -> &'static str {
    "InvalidOperationException"
}

fn nonce() -> io::Result<u128> {
    let mut bytes = [0u8; 16];
    // SAFETY: the buffer is writable for its length.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(io::Error::other("the helper pipe nonce is unavailable"));
    }
    Ok(u128::from_le_bytes(bytes))
}

impl Factory for WindowsFactory {
    type Child = WindowsChild;

    fn start(&mut self) -> Result<WindowsChild, &'static str> {
        let job = Job::new().map_err(start_failure)?;
        let parent = std::process::id();
        let name = pipe_name(parent, nonce().map_err(start_failure)?);
        // The protected one-SID ACL of the current user, one instance.
        let endpoint = Endpoint::new(format!(r"\\.\pipe\{name}"), 1).map_err(start_failure)?;
        let pipe = endpoint.listen_first().map_err(start_failure)?;
        if !self.image.is_file() {
            return Err("InvalidOperationException");
        }
        let process = std::process::Command::new(&self.image)
            .args([COMMAND_SWITCH, &name, &parent.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|_| "Win32Exception")?;
        Ok(WindowsChild {
            job,
            contained: false,
            process,
            endpoint,
            pipe: Some(AsyncBufReader::new(pipe)),
            authenticated: false,
        })
    }
}

pub(crate) struct WindowsChild {
    job: Job,
    /// Set once the helper is in `job`; until then only the helper itself
    /// can be terminated.
    contained: bool,
    process: std::process::Child,
    endpoint: Endpoint,
    pipe: Option<AsyncBufReader<Connection>>,
    authenticated: bool,
}

impl WindowsChild {
    fn handle(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.process.as_raw_handle()
    }

    async fn exited_within(&self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        loop {
            if self.has_exited() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(EXIT_POLL).await;
        }
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl Child for WindowsChild {
    fn has_exited(&self) -> bool {
        // SAFETY: the process handle is owned by `process`.
        unsafe { WaitForSingleObject(self.handle(), 0) == WAIT_OBJECT_0 }
    }

    fn exit_code(&self) -> Option<u32> {
        if !self.has_exited() {
            return None;
        }
        let mut code = 0;
        // SAFETY: as above; the output slot is writable.
        (unsafe { GetExitCodeProcess(self.handle(), &mut code) } != 0).then_some(code)
    }

    fn assign_to_lifetime_owner(&mut self) -> bool {
        // SAFETY: both handles are owned and open.
        self.contained =
            unsafe { AssignProcessToJobObject(self.job.0.as_raw_handle(), self.handle()) != 0 };
        self.contained
    }

    async fn exchange(&mut self, mut line: Vec<u8>) -> io::Result<Vec<u8>> {
        let child = self.process.id();
        let pipe = self
            .pipe
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        let first = !self.authenticated;
        if first {
            pipe.get_ref().connect().await?;
            let mut client = 0;
            // SAFETY: the pipe is connected and the output slot is writable.
            if unsafe { GetNamedPipeClientProcessId(pipe.get_ref().as_raw_handle(), &mut client) }
                == 0
                || client != child
            {
                return Err(invalid("The THX helper pipe client identity is invalid."));
            }
        }
        if line.len() > MAXIMUM_LINE {
            return Err(invalid("The THX helper request exceeds 64 KiB."));
        }
        line.push(b'\n');
        pipe.get_mut().write_all(&line).await?;
        let mut response = Vec::new();
        (&mut *pipe)
            .take(MAXIMUM_LINE as u64 + 1)
            .read_until(b'\n', &mut response)
            .await?;
        if first {
            // The helper's identity is checked once, after its first reply
            // arrived and before that reply is used; the request written
            // before it went only to the process-ID-verified child. The helper
            // connects at identification level without
            // SECURITY_CONTEXT_TRACKING (`connect`), so static tracking makes
            // this the token it connected with, not one it switched to later,
            // and the check would also succeed before any read. Under dynamic
            // tracking `ImpersonateNamedPipeClient` would fail with
            // ERROR_CANNOT_IMPERSONATE until a message was read, which this
            // order also satisfies (`peer_token`'s precondition).
            self.endpoint.identity.authorize(pipe.get_ref())?;
            self.authenticated = true;
        }
        if response.last() != Some(&b'\n') {
            return Err(invalid("The THX helper response is invalid."));
        }
        response.pop();
        if response.last() == Some(&b'\r') {
            response.pop();
        }
        if response.is_empty() || response.len() > MAXIMUM_LINE {
            return Err(invalid("The THX helper response is invalid."));
        }
        Ok(response)
    }

    fn close_connection(&mut self) {
        self.pipe = None;
    }

    async fn confirm_exit(&mut self, within: Duration) -> bool {
        self.exited_within(within).await
    }

    async fn terminate_and_confirm_exit(&mut self) -> bool {
        if self.contained {
            // SAFETY: the job handle is owned and open. This ends the helper
            // and every process it started.
            unsafe { TerminateJobObject(self.job.0.as_raw_handle(), 1) };
        } else if !self.has_exited() {
            // SAFETY: the process handle is owned and open.
            unsafe { TerminateProcess(self.handle(), 1) };
        }
        self.exited_within(TERMINATION).await
    }
}

/// The helper-mode entry: verify the parent, connect, serve requests until
/// EOF or the first non-success. Exit code 2 refuses an unverified parent, as
/// managed does.
pub(crate) fn entry(pipe: &str, parent: u32) -> u8 {
    // SAFETY: restricts this process's DLL search to System32.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        return 2;
    }
    let Ok(channel) = connect(pipe, parent) else {
        return 2;
    };
    if !trusted_parent(parent) {
        return 2;
    }
    let Ok(writer) = channel.try_clone() else {
        return 2;
    };
    let mut input = BufReader::new(channel);
    let mut output = writer;
    let source = Source;
    // This thread never enters a single-threaded apartment, so the legacy
    // adapter's multithreaded apartment is its own, as managed's pool thread
    // is.
    let mut command = Command::new(
        &source,
        NativeClient::load,
        system_effects_disabled,
        WindowsBackend,
    );
    match command.run(&mut input, &mut output) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

/// Managed `WindowsThxActiveOutput.ReadSystemEffectsDisabled` over the
/// default render output and its FxProperties value in the 64-bit registry.
fn system_effects_disabled(product_id: &str, endpoint: wire::Endpoint) -> Option<bool> {
    let output = openblade_platform_windows::default_render_output::read();
    let output = output.as_ref().map(|output| system_effects::Output {
        id: &output.id,
        thx_product: output.thx_product.as_deref(),
        thx_endpoint: output.thx_endpoint.as_deref(),
    });
    system_effects::disabled(output, product_id, endpoint, |key| {
        match Machine.registry(key, system_effects::VALUE) {
            Ok(Registry::Number(value)) => Some(value),
            _ => None,
        }
    })
}

/// Managed `WindowsThxAudioHelperChannelConnector`: an identification-level
/// client of the parent's private pipe, within 5 s.
fn connect(pipe: &str, parent: u32) -> io::Result<File> {
    let path = format!(r"\\.\pipe\{pipe}");
    let deadline = Instant::now() + CONNECT;
    loop {
        match OpenOptions::new()
            .read(true)
            .write(true)
            // Identification only, and static tracking (no
            // SECURITY_CONTEXT_TRACKING): the parent checks the identity this
            // connection was opened with.
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&path)
        {
            Ok(file) => {
                let mut server = 0;
                // SAFETY: the pipe is open and the output slot is writable.
                if unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut server) } == 0
                    || server != parent
                {
                    return Err(invalid("The THX helper pipe server is not the parent."));
                }
                return Ok(file);
            }
            Err(error) if Instant::now() < deadline && retryable(&error) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error),
        }
    }
}

fn retryable(error: &io::Error) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY};
    matches!(error.raw_os_error(), Some(code) if code == ERROR_PIPE_BUSY as i32 || code == ERROR_FILE_NOT_FOUND as i32)
}

/// Managed `WindowsThxAudioHelperParentVerifier`: the pipe's server is this
/// process's Toolhelp parent and runs this same image.
fn trusted_parent(parent: u32) -> bool {
    let Ok(own) = std::env::current_exe() else {
        return false;
    };
    super::super::admission::windows::parent_of(std::process::id()) == Some(parent)
        && super::super::admission::windows::image_of(parent)
            .is_some_and(|image| image.eq_ignore_ascii_case(&own.to_string_lossy()))
}

type DeviceCall = unsafe extern "C" fn(*const c_char) -> u8;
type GetValueCall = unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_char;
/// `SetProperty(device, id, value, type)`; a null type for a switch.
type SetValueCall =
    unsafe extern "C" fn(*const c_char, *const c_char, *const c_char, *const c_char) -> u8;
/// `SelectPreset(device, group, preset)`.
type SelectPresetCall = unsafe extern "C" fn(*const c_char, *const c_char, *const c_char) -> u8;
type FreeMallocCall = unsafe extern "C" fn(*mut c_char);
/// What `GetProcAddress` returns before it is given its reviewed signature.
type Export = unsafe extern "system" fn() -> isize;

/// Managed `ThxAudioNativeAdapter` over the pinned client.
/// The image stays pinned for the helper's life: the client can leave
/// worker threads running after `RemoveDevice`.
struct NativeClient {
    add_device: DeviceCall,
    check_status: DeviceCall,
    remove_device: DeviceCall,
    get_property: GetValueCall,
    set_property: SetValueCall,
    get_preset_list: GetValueCall,
    get_selected_preset: GetValueCall,
    select_preset: SelectPresetCall,
    free_malloc: FreeMallocCall,
}

impl NativeClient {
    /// The verified file stays open, without write or delete sharing, until
    /// the loader has mapped that same path.
    fn load() -> Result<Self, &'static str> {
        let path = component_path().map_err(|fault| fault.type_name())?;
        let _held = open_verified_component(&path).map_err(|_| "InvalidDataException")?;
        let wide: Vec<u16> = path
            .as_os_str()
            .to_str()
            .ok_or("InvalidDataException")?
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: the path is terminated and the search is System32 only.
        let module = unsafe {
            LoadLibraryExW(
                wide.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return Err("InvalidOperationException");
        }
        let mut pinned: HMODULE = std::ptr::null_mut();
        // SAFETY: pins the module that contains the loaded image's base.
        if unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                module.cast_const().cast(),
                &mut pinned,
            )
        } == 0
        {
            return Err("InvalidOperationException");
        }
        let export = |name: &str| -> Result<Export, &'static str> {
            let name = CString::new(name).map_err(|_| "EntryPointNotFoundException")?;
            // SAFETY: the module is loaded and the name terminated.
            let address: FARPROC = unsafe { GetProcAddress(module, name.as_ptr().cast()) };
            address.ok_or("EntryPointNotFoundException")
        };
        // SAFETY: each export has the reviewed cdecl signature of managed
        // `ThxAudioNativeAdapter`; x64 has one calling convention.
        unsafe {
            Ok(Self {
                add_device: std::mem::transmute::<Export, DeviceCall>(export("AddDevice")?),
                check_status: std::mem::transmute::<Export, DeviceCall>(export("CheckStatus")?),
                remove_device: std::mem::transmute::<Export, DeviceCall>(export("RemoveDevice")?),
                get_property: std::mem::transmute::<Export, GetValueCall>(export("GetProperty")?),
                set_property: std::mem::transmute::<Export, SetValueCall>(export("SetProperty")?),
                get_preset_list: std::mem::transmute::<Export, GetValueCall>(export(
                    "GetPresetList",
                )?),
                get_selected_preset: std::mem::transmute::<Export, GetValueCall>(export(
                    "GetSelectedPreset",
                )?),
                select_preset: std::mem::transmute::<Export, SelectPresetCall>(export(
                    "SelectPreset",
                )?),
                free_malloc: std::mem::transmute::<Export, FreeMallocCall>(export("FreeMalloc")?),
            })
        }
    }

    fn call(&self, call: DeviceCall, device: &str) -> Result<bool, &'static str> {
        let device = CString::new(device).map_err(|_| "ArgumentException")?;
        // SAFETY: the argument is a terminated UTF-8 string that outlives the call.
        Ok(unsafe { call(device.as_ptr()) } != 0)
    }

    /// Managed `GetJson`: a terminated UTF-8 value under 64 KiB, freed with
    /// the client's own allocator.
    fn get(&self, call: GetValueCall, device: &str, id: &str) -> Result<String, &'static str> {
        let device = CString::new(device).map_err(|_| "ArgumentException")?;
        let id = CString::new(id).map_err(|_| "ArgumentException")?;
        // SAFETY: both arguments are terminated strings that outlive the call.
        let value = unsafe { call(device.as_ptr(), id.as_ptr()) };
        if value.is_null() {
            return Err("InvalidDataException");
        }
        let mut length = 0;
        // SAFETY: the client returned a terminated string; the scan stops at
        // its terminator or the 64 KiB bound.
        while length < MAXIMUM_LINE && unsafe { *value.add(length) } != 0 {
            length += 1;
        }
        let bytes =
            // SAFETY: `length` bytes were just read from this allocation.
            unsafe { std::slice::from_raw_parts(value.cast::<u8>(), length) }.to_vec();
        // SAFETY: the value came from this client's allocator.
        unsafe { (self.free_malloc)(value) };
        if length == MAXIMUM_LINE {
            return Err("InvalidDataException");
        }
        String::from_utf8(bytes).map_err(|_| "DecoderFallbackException")
    }
}

impl Vendor for NativeClient {
    fn add_device(&mut self, device: &str) -> Result<bool, &'static str> {
        self.call(self.add_device, device)
    }
    fn check_status(&mut self, device: &str) -> Result<bool, &'static str> {
        self.call(self.check_status, device)
    }
    fn remove_device(&mut self, device: &str) -> Result<bool, &'static str> {
        self.call(self.remove_device, device)
    }
    fn get_property(&mut self, device: &str, property: &str) -> Result<String, &'static str> {
        self.get(self.get_property, device, property)
    }
    fn get_preset_list(&mut self, device: &str, group: &str) -> Result<String, &'static str> {
        self.get(self.get_preset_list, device, group)
    }
    fn get_selected_preset(&mut self, device: &str, group: &str) -> Result<String, &'static str> {
        self.get(self.get_selected_preset, device, group)
    }
    fn set_property(
        &mut self,
        device: &str,
        property: &str,
        value: &str,
        property_type: Option<&str>,
    ) -> Result<bool, &'static str> {
        let device = CString::new(device).map_err(|_| "ArgumentException")?;
        let property = CString::new(property).map_err(|_| "ArgumentException")?;
        let value = CString::new(value).map_err(|_| "ArgumentException")?;
        let property_type = property_type
            .map(CString::new)
            .transpose()
            .map_err(|_| "ArgumentException")?;
        // SAFETY: every argument is a terminated UTF-8 string that outlives
        // the call; a switch passes a null type, as managed does.
        Ok(unsafe {
            (self.set_property)(
                device.as_ptr(),
                property.as_ptr(),
                value.as_ptr(),
                property_type
                    .as_ref()
                    .map_or(std::ptr::null(), |value| value.as_ptr()),
            )
        } != 0)
    }
    fn select_preset(
        &mut self,
        device: &str,
        group: &str,
        preset: &str,
    ) -> Result<bool, &'static str> {
        let device = CString::new(device).map_err(|_| "ArgumentException")?;
        let group = CString::new(group).map_err(|_| "ArgumentException")?;
        let preset = CString::new(preset).map_err(|_| "ArgumentException")?;
        // SAFETY: every argument is a terminated UTF-8 string that outlives
        // the call.
        Ok(unsafe { (self.select_preset)(device.as_ptr(), group.as_ptr(), preset.as_ptr()) } != 0)
    }
}
