#![allow(unsafe_code)]

use std::{
    cell::Cell,
    io,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::Arc,
};

use tokio::{
    net::windows::named_pipe::{NamedPipeClient, ServerOptions},
    time::{sleep, timeout},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED, HANDLE,
        INVALID_HANDLE_VALUE,
    },
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        PSECURITY_DESCRIPTOR, RevertToSelf, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    },
    Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX},
    System::{
        Pipes::{
            CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientSessionId,
            GetNamedPipeServerProcessId, GetNamedPipeServerSessionId, ImpersonateNamedPipeClient,
            PIPE_REJECT_REMOTE_CLIENTS,
        },
        Threading::{GetCurrentThread, OpenThreadToken},
    },
};

pub use crate::windows_token::Identity;
use crate::windows_token::{LocalAllocation, check, process_token};

mod response;
pub use response::{Connection, MAX_WRITE_BYTES};

const PIPE_BUFFER_BYTES: u32 = 8192;
const DISPLAY_PREFIX: &str = "OpenBlade.Session.Display.v1";
const GPU_PREFIX: &str = "OpenBlade.Session.Gpu.v2";
const AUDIO_PREFIX: &str = "OpenBlade.Session.Audio.v2";
const BATTERY_SUFFIX: &str = ".Battery.v1";
/// The held claim, the connection being served and the listener open beside
/// it (`Listener`). Managed `SessionAgentPipeOwner` allows the last two and
/// needs no claim instance.
pub const SESSION_INSTANCES: u32 = 3;

/// Managed `SessionAgentPipeEndpoint.Create`: the prefix, then the upper-case
/// hex of the first 16 bytes of SHA-256 over `"{sid}|{session}"`.
fn session_pipe_path(prefix: &str, sid: &str, session: u32, suffix: &str) -> String {
    let hash = crate::session_events::session_suffix(sid, session);
    format!(r"\\.\pipe\{prefix}.{hash}{suffix}")
}

fn descriptor(sddl: &str) -> io::Result<LocalAllocation> {
    let sddl: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: SDDL is NUL-terminated and the out pointer remains valid for the call.
    check(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    })?;
    Ok(LocalAllocation(descriptor))
}

pub struct Endpoint {
    path: String,
    instances: u32,
    descriptor: LocalAllocation,
    pub identity: Arc<Identity>,
}

impl Endpoint {
    pub fn new(path: String, instances: u32) -> io::Result<Self> {
        let identity = Identity::read(&process_token()?)?;
        // Protected one-SID DACL and explicit owner match the managed session pipe.
        // Generic write also permits this SID to create instances; caller SID,
        // session and authentication-LUID admission remain independently required.
        let descriptor = descriptor(&format!("O:{0}D:P(A;;GA;;;{0})", identity.sid))?;
        Ok(Self {
            path,
            instances,
            descriptor,
            identity: Arc::new(identity),
        })
    }

    /// Existing managed Battery.v1 name and protected one-SID ownership policy.
    /// No caller-supplied endpoint path or session evidence is accepted here.
    pub fn current_user_battery() -> io::Result<Self> {
        Self::current_user_session(DISPLAY_PREFIX, BATTERY_SUFFIX)
    }

    /// Fixed managed Display.v1 endpoint, query-only in the selected Agent.
    pub fn current_user_display() -> io::Result<Self> {
        Self::current_user_session(DISPLAY_PREFIX, "")
    }

    /// Fixed managed Gpu.v2 endpoint (`SessionAgentPipeEndpoint.CreateGpu`).
    pub fn current_user_gpu() -> io::Result<Self> {
        Self::current_user_session(GPU_PREFIX, "")
    }

    /// Fixed managed Audio.v2 endpoint (`SessionAgentPipeEndpoint.CreateAudio`).
    pub fn current_user_audio() -> io::Result<Self> {
        Self::current_user_session(AUDIO_PREFIX, "")
    }

    fn current_user_session(prefix: &'static str, suffix: &'static str) -> io::Result<Self> {
        let identity = Identity::read(&process_token()?)?;
        if identity.session == 0
            || !identity.primary
            || matches!(identity.sid.as_str(), "S-1-5-18" | "S-1-5-19" | "S-1-5-20")
        {
            return Err(denied());
        }
        let endpoint = Self::new(
            session_pipe_path(prefix, &identity.sid, identity.session, suffix),
            SESSION_INSTANCES,
        )?;
        if endpoint.identity.sid != identity.sid
            || endpoint.identity.session != identity.session
            || endpoint.identity.authentication.LowPart != identity.authentication.LowPart
            || endpoint.identity.authentication.HighPart != identity.authentication.HighPart
            || !endpoint.identity.primary
        {
            return Err(denied());
        }
        Ok(endpoint)
    }

    /// Holds the name: its first instance, refused while anyone holds another
    /// (`FILE_FLAG_FIRST_PIPE_INSTANCE`). It is synchronous, so dropping it
    /// does not wait for Tokio to drain overlapped completions, and
    /// disconnected, so no client can reach it. One that connected since the
    /// create is dropped and finds the listener when it tries again.
    pub fn claim(&self) -> io::Result<OwnedHandle> {
        let path: Vec<_> = self.path.encode_utf16().chain([0]).collect();
        // SAFETY: both the path and explicit descriptor live through this call.
        let server = unsafe {
            CreateNamedPipeW(
                path.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_REJECT_REMOTE_CLIENTS,
                self.instances,
                PIPE_BUFFER_BYTES,
                PIPE_BUFFER_BYTES,
                0,
                &self.security_attributes(),
            )
        };
        if server == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a successful CreateNamedPipeW transfers an owned pipe handle.
        let server = unsafe { OwnedHandle::from_raw_handle(server) };
        // SAFETY: the server handle is borrowed for this call.
        check(unsafe { DisconnectNamedPipe(server.as_raw_handle()) })?;
        Ok(server)
    }

    pub fn listen(&self) -> io::Result<Connection> {
        self.create(false)
    }

    /// The first instance of this name, which fails when any instance of it
    /// already exists (`FILE_FLAG_FIRST_PIPE_INSTANCE`).
    pub fn listen_first(&self) -> io::Result<Connection> {
        self.create(true)
    }

    fn create(&self, first: bool) -> io::Result<Connection> {
        let mut attributes = self.security_attributes();
        // SAFETY: the Win32 SECURITY_ATTRIBUTES and its descriptor remain valid
        // for synchronous CreateNamedPipeW. Tokio owns a successful pipe handle.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .max_instances(self.instances as usize)
                .in_buffer_size(PIPE_BUFFER_BYTES)
                .out_buffer_size(PIPE_BUFFER_BYTES)
                .create_with_security_attributes_raw(
                    &self.path,
                    (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
                )
                .map(Connection::new)
        }
    }

    pub async fn next_listener(&self) -> io::Result<Connection> {
        use std::time::Duration;

        timeout(Duration::from_secs(2), async {
            loop {
                match self.listen() {
                    Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                        // A retired overlapped operation can briefly retain its handle.
                        sleep(Duration::from_millis(20)).await;
                    }
                    result => return result,
                }
            }
        })
        .await?
    }

    /// The accept side of an endpoint that serves one connection at a time.
    pub fn listener(&self) -> Listener<'_> {
        Listener {
            endpoint: self,
            replacement: Cell::new(None),
        }
    }

    fn security_attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.0,
            bInheritHandle: 0,
        }
    }
}

/// Managed `SessionAgentPipeServer.RunAsync`'s accept: the replacement
/// listener opens before the accepted connection is served. While a request
/// runs, or a canceled one drains, the next client therefore connects and
/// waits for its reply instead of failing its connect deadline. It is not
/// read until the endpoint accepts again, so requests stay serialized.
pub struct Listener<'a> {
    endpoint: &'a Endpoint,
    replacement: Cell<Option<Connection>>,
}

impl Listener<'_> {
    /// The next connected client. One that closed while it waited retires its
    /// listener (managed `PipeClosed`) and its request is never read. That
    /// check comes last, because opening the replacement can wait for a retired
    /// instance and the client may give up meanwhile. Dropping the future drops
    /// the listener it holds, and the next accept opens another.
    pub async fn accept(&self) -> io::Result<Connection> {
        loop {
            let listener = match self.replacement.take() {
                Some(listener) => listener,
                None => self.endpoint.next_listener().await?,
            };
            let connected = match listener.connect().await {
                Ok(()) => true,
                Err(error) if stale_connection(&error) => false,
                Err(error) => return Err(error),
            };
            self.replacement
                .set(Some(self.endpoint.next_listener().await?));
            if connected && listener.client_present()? {
                return Ok(listener);
            }
        }
    }
}

impl Identity {
    /// Session of the same process token used to create a private endpoint.
    pub fn fixture_session() -> io::Result<u32> {
        Ok(Self::read(&process_token()?)?.session)
    }

    pub fn fixture_owner(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.sid, self.session, self.authentication.HighPart, self.authentication.LowPart
        )
    }

    pub fn authorize_server(&self, pipe: &NamedPipeClient, expected_pid: u32) -> io::Result<()> {
        let mut pid = 0;
        let mut session = 0;
        // SAFETY: the client pipe is borrowed and both output slots are valid.
        unsafe {
            check(GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid))?;
            check(GetNamedPipeServerSessionId(
                pipe.as_raw_handle(),
                &mut session,
            ))?;
        }
        if expected_pid == 0 || pid != expected_pid || session == 0 || session != self.session {
            return Err(denied());
        }
        Ok(())
    }

    pub fn authorize(&self, pipe: &impl AsRawHandle) -> io::Result<()> {
        // Verify the connecting process session independently of the read token.
        let mut session = 0;
        // SAFETY: the pipe is connected and borrowed, with a valid output slot.
        check(unsafe { GetNamedPipeClientSessionId(pipe.as_raw_handle(), &mut session) })?;
        if session != self.session {
            return Err(denied());
        }
        let peer = Self::read(&peer_token(pipe)?)?;
        if peer.sid != self.sid
            || peer.session != self.session
            || peer.authentication.LowPart != self.authentication.LowPart
            || peer.authentication.HighPart != self.authentication.HighPart
        {
            return Err(denied());
        }
        Ok(())
    }
}

fn peer_token(pipe: &impl AsRawHandle) -> io::Result<OwnedHandle> {
    let mut token: HANDLE = null_mut();
    // SAFETY: the borrowed connected pipe has just supplied bytes. Only the
    // synchronous thread-token query runs impersonated. Revert before returning,
    // including on query failure, and terminate if reverting itself fails.
    unsafe {
        check(ImpersonateNamedPipeClient(pipe.as_raw_handle()))?;
        let opened = check(OpenThreadToken(
            GetCurrentThread(),
            TOKEN_QUERY,
            1,
            &mut token,
        ));
        if RevertToSelf() == 0 {
            std::process::abort();
        }
        opened?;
        Ok(OwnedHandle::from_raw_handle(token))
    }
}

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "development client is outside the host logon",
    )
}

pub fn stale_connection(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{File, OpenOptions},
        os::windows::fs::OpenOptionsExt,
    };
    use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

    /// `SessionAgentLeaseNativeVectorTests` records the managed names.
    #[test]
    fn session_pipe_names_match_managed_endpoint_composition() {
        let vectors: serde_json::Value =
            serde_json::from_str(include_str!("../tests/data/session-lease-vectors.json")).unwrap();
        let rows = vectors["signIns"].as_array().unwrap();
        assert!(rows.len() >= 4);
        for row in rows {
            let sid = row["sid"].as_str().unwrap();
            let session = u32::try_from(row["session"].as_u64().unwrap()).unwrap();
            for (pipe, prefix, suffix) in [
                ("display", DISPLAY_PREFIX, ""),
                ("gpu", GPU_PREFIX, ""),
                ("audio", AUDIO_PREFIX, ""),
                ("battery", DISPLAY_PREFIX, BATTERY_SUFFIX),
            ] {
                assert_eq!(
                    session_pipe_path(prefix, sid, session, suffix),
                    format!(r"\\.\pipe\{}", row[pipe].as_str().unwrap()),
                    "{row}"
                );
            }
        }
    }

    /// Managed `SessionAgentPipeSecurity.Create`: the user owns the pipe
    /// and is the only one its protected DACL names.
    #[test]
    fn a_claimed_name_belongs_to_its_user_alone() {
        use windows_sys::Win32::Security::{
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo,
                SE_KERNEL_OBJECT,
            },
            DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        };
        let endpoint = Endpoint::new(private_name("Security"), SESSION_INSTANCES).unwrap();
        let claim = endpoint.claim().unwrap();
        let wanted = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let mut held = null_mut();
        // SAFETY: the claim is a live handle, the out pointer is writable, and
        // the allocation is owned as soon as it exists.
        let held = unsafe {
            let result = GetSecurityInfo(
                claim.as_raw_handle(),
                SE_KERNEL_OBJECT,
                wanted,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut held,
            );
            assert_eq!(result, 0);
            LocalAllocation(held)
        };
        let sddl = |descriptor: &LocalAllocation| {
            let mut text = null_mut();
            // SAFETY: the descriptor is live, the out pointer is writable, and
            // the NUL-terminated text is owned as soon as it exists.
            unsafe {
                check(ConvertSecurityDescriptorToStringSecurityDescriptorW(
                    descriptor.0,
                    SDDL_REVISION_1,
                    wanted,
                    &mut text,
                    null_mut(),
                ))
                .unwrap();
                let text = LocalAllocation(text.cast());
                let start: *const u16 = text.0.cast();
                let length = (0..).find(|&at| *start.add(at) == 0).unwrap();
                String::from_utf16(std::slice::from_raw_parts(start, length)).unwrap()
            }
        };
        // Windows writes some accounts by alias, such as LA for the built-in
        // Administrator, so it writes both sides.
        let sid = &endpoint.identity.sid;
        let expected = descriptor(&format!("O:{sid}D:P(A;;FA;;;{sid})")).unwrap();
        assert_eq!(sddl(&held), sddl(&expected));
    }

    /// The Tray retries its connect while the Agent starts, so a client can
    /// reach the claim the moment it exists. The claim must still hold the
    /// name, and that client must not keep an instance nobody serves.
    #[test]
    fn a_waiting_client_can_neither_fail_nor_occupy_the_claim() {
        use std::{
            sync::atomic::{AtomicBool, AtomicU32, Ordering},
            thread,
        };
        let endpoint = Endpoint::new(private_name("Claim"), SESSION_INSTANCES).unwrap();
        let path = endpoint.path.clone();
        let (done, reached) = (AtomicBool::new(false), AtomicU32::new(0));
        thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        if OpenOptions::new().read(true).open(&path).is_ok() {
                            reached.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                });
            }
            let claims: Vec<_> = (0..2_000).map(|_| endpoint.claim().map(drop)).collect();
            done.store(true, Ordering::Relaxed);
            for claim in claims {
                claim.unwrap();
            }
        });
        let _claim = endpoint.claim().unwrap();
        assert_eq!(
            OpenOptions::new()
                .read(true)
                .open(&path)
                .unwrap_err()
                .raw_os_error(),
            Some(ERROR_PIPE_BUSY.cast_signed())
        );
    }

    fn private_name(test: &str) -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let process = std::process::id();
        format!(r"\\.\pipe\OpenBlade.Test.{test}.{process}.{nanos}")
    }

    /// A private one-instance pipe, as the THX helper's, is refused when its
    /// name already exists, so no earlier server can stand in for it.
    #[tokio::test]
    async fn a_first_instance_is_refused_when_the_name_exists() {
        // Two instances are allowed, so only the first-instance flag refuses
        // the second create; an ordinary create of the name still succeeds.
        let endpoint = Endpoint::new(private_name("First"), 2).unwrap();
        let first = endpoint.listen_first().unwrap();
        assert_eq!(
            endpoint.listen_first().unwrap_err().raw_os_error(),
            Some(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32)
        );
        drop(endpoint.listen().unwrap());
        drop(first);
        drop(endpoint.listen_first().unwrap());
    }

    /// While a retired connection still holds its instance, the replacement
    /// cannot open yet. A waiting client that gives up in that time is dropped
    /// unread, and the next client is served in its place. The claim, that
    /// client and its replacement use every instance, so its accept would time
    /// out if the dropped one had kept its own.
    #[tokio::test]
    async fn a_client_that_leaves_while_the_replacement_opens_is_never_returned() {
        use std::{io::Write as _, time::Duration};
        use tokio::io::AsyncReadExt as _;

        let endpoint = Endpoint::new(private_name("Leaves"), SESSION_INSTANCES).unwrap();
        let _claim = endpoint.claim().unwrap();
        let listener = endpoint.listener();
        // A plain handle, which closes as it drops.
        let client = async |request: &[u8]| -> File {
            loop {
                let opened = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .security_qos_flags(SECURITY_IDENTIFICATION)
                    .open(&endpoint.path);
                if let Ok(mut client) = opened {
                    client.write_all(request).unwrap();
                    return client;
                }
                sleep(Duration::from_millis(1)).await;
            }
        };
        timeout(Duration::from_secs(20), async {
            let (served, _first) = tokio::join!(listener.accept(), client(b"first"));
            let served = served.unwrap();
            let leaving = client(b"gone").await;

            let accept = listener.accept();
            tokio::pin!(accept);
            assert!(
                timeout(Duration::from_millis(100), &mut accept)
                    .await
                    .is_err(),
                "the served connection still holds the replacement's instance"
            );
            drop(leaving);
            drop(served);

            let (next, _live) = tokio::join!(accept, client(b"live"));
            let mut request = [0; 4];
            next.unwrap().read_exact(&mut request).await.unwrap();
            assert_eq!(&request, b"live");
        })
        .await
        .unwrap();
    }
}
