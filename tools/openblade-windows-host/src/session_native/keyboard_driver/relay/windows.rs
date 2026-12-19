//! The relay's Windows parts that both ends share, and the worker's
//! connection. Each check is decided in `peer`; no test builds these.
#![allow(unsafe_code)]

use std::{
    io,
    os::windows::io::AsRawHandle,
    sync::{Arc, mpsc::sync_channel},
    thread,
    time::{Duration, Instant},
};

use openblade_domain::function_row::Device;
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY},
    Storage::FileSystem::SECURITY_IDENTIFICATION,
    System::Pipes::GetNamedPipeServerProcessId,
};

use super::{
    super::process::{self, Parent as _, Process, parent_of},
    client::{self, Client, Shared},
    peer::{Facts, Own, own_agent},
    pipe_name,
};

/// How long the worker tries to reach the Agent's pipe.
const CONNECT: Duration = Duration::from_secs(5);
const CONNECT_POLL: Duration = Duration::from_millis(50);

/// What can be read of `process` through its open handle.
pub(crate) fn facts(process: &Process) -> Facts {
    Facts {
        id: process.id(),
        parent: parent_of(process.id()),
        created: process.created(),
        running: process.running(),
        session: process.session(),
        image: process.image(),
        user: process.user(),
    }
}

/// This process's own session, image and user.
pub(crate) struct Ownership {
    session: Option<u32>,
    image: Option<String>,
    user: Option<String>,
}

impl Ownership {
    pub(crate) fn read() -> Self {
        Self {
            session: process::own_session(),
            image: process::own_image(),
            user: process::own_user(),
        }
    }

    pub(crate) fn own(&self) -> Own<'_> {
        Own {
            session: self.session,
            image: self.image.as_deref(),
            user: self.user.as_deref(),
        }
    }
}

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "the relay's server is not this worker's Agent",
    )
}

/// The worker's end: the connection runs on its own thread until every
/// `client` handle is dropped.
// `connect` and this wait for the same callers as `client`, the function
// row's Windows observer and pump in the worker.
#[allow(dead_code)]
pub(crate) struct Connection {
    pub(crate) client: Client,
    pub(crate) shared: Arc<Shared>,
}

/// Connects the worker of `supervisor` to its own Agent for `device`, and
/// verifies the Agent before anything is written. The Agent's process stays
/// open for the connection's life, so its id is not reused under it.
#[allow(dead_code)]
pub(crate) fn connect(supervisor: &Process, device: Device) -> io::Result<Connection> {
    let supervisor_facts = facts(supervisor);
    let agent_id = supervisor_facts.parent.ok_or_else(denied)?;
    let agent = Process::open(agent_id)?;
    let ownership = Ownership::read();
    let name = pipe_name(agent_id, supervisor.id());
    let (client, requests) = Client::channel();
    let shared = Arc::new(Shared::new(Instant::now()));
    let thread_shared = Arc::clone(&shared);
    let (opened, ready) = sync_channel::<io::Result<()>>(1);
    thread::Builder::new()
        .name("OpenBlade function-row relay".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = opened.send(Err(error));
                    return;
                }
            };
            runtime.block_on(async move {
                let pipe = match open(&name).await.and_then(|pipe| {
                    let mut server = 0;
                    // SAFETY: an open pipe and a writable slot.
                    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) }
                        == 0
                    {
                        return Err(io::Error::last_os_error());
                    }
                    if own_agent(server, &facts(&agent), &supervisor_facts, ownership.own()) {
                        Ok(pipe)
                    } else {
                        Err(denied())
                    }
                }) {
                    Ok(pipe) => pipe,
                    Err(error) => {
                        let _ = opened.send(Err(error));
                        return;
                    }
                };
                let _ = opened.send(Ok(()));
                client::run(pipe, requests, &thread_shared, device).await;
                drop(agent);
            });
        })?;
    ready
        .recv()
        .map_err(|_| io::Error::other("the relay thread ended"))??;
    Ok(Connection { client, shared })
}

/// An identification-level client of the Agent's pipe, within `CONNECT`.
async fn open(name: &str) -> io::Result<NamedPipeClient> {
    let deadline = Instant::now() + CONNECT;
    loop {
        // Identification only, and static tracking: the Agent checks the
        // identity this connection was opened with.
        match ClientOptions::new()
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(name)
        {
            Ok(pipe) => return Ok(pipe),
            Err(error)
                if Instant::now() < deadline
                    && matches!(
                        error.raw_os_error().map(|code| code as u32),
                        Some(ERROR_PIPE_BUSY | ERROR_FILE_NOT_FOUND)
                    ) =>
            {
                tokio::time::sleep(CONNECT_POLL).await;
            }
            Err(error) => return Err(error),
        }
    }
}
