//! The Agent's end of the Razer-driver worker's function-row relay
//! (`keyboard_driver::relay`): for each helper the driver coordinator
//! launches with the function row, a thread serves that helper's workers
//! over this Agent's own Service authority and this role's admission.
//!
//! The thread acquires the installed Service generation, creates the
//! helper's pipe as its first instance, and serves one connection at a time
//! until the helper is gone. A client that is not the helper's own worker
//! is turned away before a byte is written (`peer::own_worker`). Requests go
//! out through the same typed exchange the Windows hook's actions use, once
//! each; a release the lost worker still owes is sent by the endpoint.
#![allow(unsafe_code)]

use std::{
    io,
    os::windows::io::AsRawHandle,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Release},
        mpsc::{Receiver, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

use openblade_platform_windows::{
    agent_diagnostics::{
        DriverRelayNotice, Event, FunctionRowNotice, RelayEnd, RelayReset, record,
    },
    function_row_hook::executor::{Direction as HookDirection, DisplayBrightnessUsage},
};
use openblade_windows_host::pipe::{Connection, Endpoint as Pipe};
use tokio::sync::watch;
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY},
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    System::Pipes::GetNamedPipeClientProcessId,
};

use super::{
    Admission,
    service::{self, Reply, Request},
};
use crate::{
    loaded_origin::Origin,
    session_native::{
        keyboard_driver::{
            process::Process,
            relay::{
                PERIOD,
                endpoint::{self, End, Endpoint, Listener, Notice, Port, Reset},
                peer::own_worker,
                pipe_name,
                windows::{Ownership, facts},
                wire::{Direction, Nonce, Operation, Outcome, RowStatus, Usage},
            },
            role::RelayStart,
        },
        scm_peer::WindowsInstalledServiceAuthority,
        service_client::{ReportChannel, connect_installed, installed_peer},
    },
};

/// How long dropping a relay waits for its thread to settle the hold.
const FINISH: Duration = Duration::from_secs(1);
/// How long a new instance may wait for the previous one's handle to close.
const RELISTEN: Duration = Duration::from_secs(2);
const RELISTEN_POLL: Duration = Duration::from_millis(20);

/// The driver role's start of a relay per helper it launches with the
/// function row.
pub(crate) fn starter(origin: Arc<Origin>, admission: Arc<Admission>) -> RelayStart {
    Arc::new(
        move |supervisor| match start(&origin, &admission, supervisor) {
            Ok(relay) => Some(Box::new(relay)),
            Err(error) => {
                notice(DriverRelayNotice::Unavailable(error.kind()));
                None
            }
        },
    )
}

/// Serves the helper `supervisor` this Agent just launched, until the
/// returned relay is dropped. A failure after this returns is recorded on
/// the relay's thread; the helper's worker then finds no relay.
fn start(origin: &Arc<Origin>, admission: &Arc<Admission>, supervisor: u32) -> io::Result<Relay> {
    // Held for the relay's life, so the helper's id is not reused under it.
    let supervisor = Process::open(supervisor)?;
    let (origin, admission) = (Arc::clone(origin), Arc::clone(admission));
    let (stop, stopped) = watch::channel(false);
    let (done, finished) = sync_channel(1);
    thread::Builder::new()
        .name("OpenBlade function-row driver relay".into())
        .spawn(move || {
            if let Err(error) = serve(&origin, &admission, supervisor, stopped) {
                notice(DriverRelayNotice::Unavailable(error.kind()));
            }
            let _ = done.send(());
        })?;
    Ok(Relay { stop, finished })
}

/// One helper's relay. Dropping it stops the relay, which settles what a
/// lost worker owes, and waits up to `FINISH` for that.
pub(crate) struct Relay {
    stop: watch::Sender<bool>,
    finished: Receiver<()>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.send_replace(true);
        let _ = self.finished.recv_timeout(FINISH);
    }
}

fn notice(notice: DriverRelayNotice) {
    record(Event::FunctionRow(FunctionRowNotice::DriverRelay(notice)));
}

fn report(relayed: Notice) {
    notice(match relayed {
        Notice::PeerRefused => DriverRelayNotice::PeerRefused,
        Notice::Ended(end, reset) => DriverRelayNotice::Ended {
            end: match end {
                End::Stopped => RelayEnd::Stopped,
                End::Closed => RelayEnd::Closed,
                End::Malformed => RelayEnd::Malformed,
                End::StaleNonce => RelayEnd::StaleNonce,
                End::OutOfSequence => RelayEnd::OutOfSequence,
            },
            reset: match reset {
                Reset::NotOwed => None,
                Reset::Released => Some(RelayReset::Released),
                Reset::Unconfirmed(_) => Some(RelayReset::Unconfirmed),
                Reset::NotAdmitted => Some(RelayReset::NotAdmitted),
            },
        },
    });
}

fn serve(
    origin: &Arc<Origin>,
    admission: &Arc<Admission>,
    supervisor: Process,
    stop: watch::Receiver<bool>,
) -> io::Result<()> {
    let authority = WindowsInstalledServiceAuthority::from_agent(Arc::clone(origin))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut channel = ReportChannel::new(Some(&authority));
    // A Service that is not running yet is acquired by the first request.
    let _ = channel.prime();
    let path = pipe_name(std::process::id(), supervisor.id());
    let pipe = Pipe::new(path, 1)?;
    // The first instance proves no other process holds the name.
    let first = pipe.listen_first()?;
    let mut listener = Clients {
        pipe,
        next: Some(first),
        supervisor,
        ownership: Ownership::read(),
    };
    let canceled = AtomicBool::new(false);
    let mut port = AgentPort {
        channel,
        admission,
        canceled: &canceled,
    };
    let mut endpoint = Endpoint::default();
    let mut watched = stop.clone();
    runtime.block_on(async {
        // A stop withdraws requests not yet written, except a release.
        let cancel = async {
            let _ = watched.wait_for(|stop| *stop).await;
            canceled.store(true, Release);
            std::future::pending::<()>().await;
        };
        tokio::select! {
            biased;
            result = endpoint::run(
                &mut listener,
                &mut port,
                &mut endpoint,
                stop,
                PERIOD,
                report,
            ) => result,
            () = cancel => Ok(()),
        }
    })
}

/// The helper's pipe and its own workers.
struct Clients {
    pipe: Pipe,
    next: Option<Connection>,
    supervisor: Process,
    ownership: Ownership,
}

impl Clients {
    /// A new instance once the previous one's handle has closed.
    async fn instance(&mut self) -> io::Result<Connection> {
        if let Some(first) = self.next.take() {
            return Ok(first);
        }
        let deadline = Instant::now() + RELISTEN;
        loop {
            match self.pipe.listen_first() {
                Err(error)
                    if Instant::now() < deadline
                        && matches!(
                            error.raw_os_error().map(|code| code as u32),
                            Some(ERROR_PIPE_BUSY | ERROR_ACCESS_DENIED)
                        ) =>
                {
                    tokio::time::sleep(RELISTEN_POLL).await;
                }
                result => return result,
            }
        }
    }
}

impl Listener for Clients {
    type Stream = Connection;

    async fn accept(&mut self) -> io::Result<(Connection, bool)> {
        let connection = self.instance().await?;
        connection.connect().await?;
        let mut client = 0;
        // SAFETY: a connected pipe and a writable slot.
        let own = unsafe { GetNamedPipeClientProcessId(connection.as_raw_handle(), &mut client) }
            != 0
            // The client opened at identification level with static
            // tracking, so its token is checkable before any read.
            && self.pipe.identity.authorize(&connection).is_ok()
            && Process::open(client).is_ok_and(|process| {
                own_worker(
                    &facts(&process),
                    &facts(&self.supervisor),
                    self.ownership.own(),
                )
            });
        Ok((connection, own))
    }

    fn nonce(&mut self) -> io::Result<Nonce> {
        let mut nonce = [0u8; 16];
        // SAFETY: the buffer is writable for its length.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                nonce.as_mut_ptr(),
                nonce.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status < 0 {
            return Err(io::Error::other("the relay nonce is unavailable"));
        }
        Ok(nonce)
    }
}

/// This Agent's Service and the function row's admission.
struct AgentPort<'a> {
    channel: ReportChannel<'a>,
    admission: &'a Admission,
    canceled: &'a AtomicBool,
}

fn request(operation: Operation) -> Request {
    let direction = |direction| match direction {
        Direction::Decrease => HookDirection::Decrease,
        Direction::Increase => HookDirection::Increase,
    };
    match operation {
        Operation::KeyboardBrightness(way) => Request::KeyboardBrightness(direction(way)),
        Operation::DisplayUsage(Usage::Released) => {
            Request::DisplayUsage(DisplayBrightnessUsage::Released)
        }
        Operation::DisplayUsage(Usage::Held(way)) => {
            Request::DisplayUsage(DisplayBrightnessUsage::Held(direction(way)))
        }
    }
}

impl Port for AgentPort<'_> {
    fn status(&self) -> Option<RowStatus> {
        self.admission.relay_status(Instant::now())
    }

    async fn send(&mut self, operation: Operation) -> Outcome {
        match service::exchange(
            &mut self.channel,
            request(operation),
            self.canceled,
            connect_installed,
            installed_peer,
        )
        .await
        {
            Reply::Answered(status) => Outcome::Answered(status),
            Reply::Refused => Outcome::Refused,
            Reply::NotSent(_) => Outcome::NotSent,
            Reply::Uncertain(_) => Outcome::Uncertain,
        }
    }
}
