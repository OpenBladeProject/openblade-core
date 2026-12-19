//! The Agent's end of the Razer-driver worker's function-row relay
//! (`keyboard_driver::relay`): for each helper the driver coordinator
//! launches with the function row, a thread serves that helper's workers
//! over this Agent's own Service authority and this role's admission.
//!
//! The thread acquires the installed Service generation, creates the
//! helper's pipe as its first instance inside its own runtime
//! (`relay::server`), and serves one connection at a time until the helper
//! is gone. A client that is not the helper's own worker is turned away
//! before a byte is written (`peer::own_worker`). Requests go out through the
//! same typed exchange the Windows hook's actions use, once each; a release
//! the lost worker still owes is sent by the endpoint.
//!
//! Dropping the relay stops it and waits until the endpoint has settled,
//! which an exchange under stop bounds by its connect budget and stop grace
//! (`FINISH`). Should the thread still run after that, the relay is retired:
//! no request starts after it, so a late release cannot follow the next
//! helper generation.
#![allow(unsafe_code)]

use std::{
    io,
    os::windows::io::AsRawHandle,
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Release},
        },
        mpsc::{Receiver, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

use openblade_platform_windows::agent_diagnostics::{
    DriverRelayNotice, Event, FunctionRowNotice, RelayEnd, RelayOutcome, RelayReset, record,
};
use openblade_windows_host::pipe::Connection;
use tokio::sync::watch;
use windows_sys::Win32::{
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    System::Pipes::GetNamedPipeClientProcessId,
};

use super::{
    Admission,
    service::{self, Reply, STOP_REPLY_GRACE},
};
use crate::{
    loaded_origin::Origin,
    session_native::{
        keyboard_driver::{
            process::Process,
            relay::{
                PERIOD,
                endpoint::{self, End, Endpoint, Listener, Notice, Port, Reset, service_request},
                peer::own_worker,
                pipe_name,
                server::{self, Instances},
                windows::{Ownership, facts},
                wire::{Nonce, Operation, Outcome, RowStatus},
            },
            role::RelayStart,
        },
        scm_peer::WindowsInstalledServiceAuthority,
        service_client::{REPORT_CONNECT_BUDGET, ReportChannel, connect_installed, installed_peer},
    },
};

/// How long dropping a relay waits for its thread to settle the hold: an
/// owed release under stop is never withdrawn, so its exchange takes up to
/// the connect budget and, once written, the stop grace; and a second more.
const FINISH: Duration = Duration::from_millis(
    REPORT_CONNECT_BUDGET.as_millis() as u64 + STOP_REPLY_GRACE.as_millis() as u64 + 1_000,
);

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
    let retired = Arc::new(AtomicBool::new(false));
    let fence = Arc::clone(&retired);
    thread::Builder::new()
        .name("OpenBlade function-row driver relay".into())
        .spawn(move || {
            let served =
                server::unwound(|| serve(&origin, &admission, supervisor, stopped, &fence));
            if let Err(error) = served {
                notice(DriverRelayNotice::Unavailable(error.kind()));
            }
            let _ = done.send(());
        })?;
    Ok(Relay {
        stop,
        finished,
        retired,
    })
}

/// One helper's relay. Dropping it stops the relay, which settles what a
/// lost worker owes, and waits up to `FINISH` for that.
pub(crate) struct Relay {
    stop: watch::Sender<bool>,
    finished: Receiver<()>,
    /// Set when the thread outlives `FINISH`: no request starts after it.
    retired: Arc<AtomicBool>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.send_replace(true);
        if self.finished.recv_timeout(FINISH).is_err() {
            self.retired.store(true, Release);
            notice(DriverRelayNotice::Retired);
        }
    }
}

fn notice(notice: DriverRelayNotice) {
    record(Event::FunctionRow(FunctionRowNotice::DriverRelay(notice)));
}

fn outcome(outcome: Outcome) -> RelayOutcome {
    match outcome {
        Outcome::Answered(status) => RelayOutcome::Answered(status),
        Outcome::Refused => RelayOutcome::Refused,
        Outcome::NotSent => RelayOutcome::NotSent,
        Outcome::Uncertain => RelayOutcome::Uncertain,
        Outcome::Denied => RelayOutcome::Denied,
    }
}

fn report(relayed: Notice) {
    notice(match relayed {
        Notice::PeerRefused => DriverRelayNotice::PeerRefused,
        Notice::Latched(latched) => DriverRelayNotice::Latched(outcome(latched)),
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
                Reset::Lost(lost) => Some(RelayReset::Lost(outcome(lost))),
                Reset::Unconfirmed(unconfirmed) => {
                    Some(RelayReset::Unconfirmed(outcome(unconfirmed)))
                }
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
    retired: &AtomicBool,
) -> io::Result<()> {
    let authority = WindowsInstalledServiceAuthority::from_agent(Arc::clone(origin))?;
    let path = pipe_name(std::process::id(), supervisor.id());
    let ownership = Ownership::read();
    server::serve_on_this_thread(path, async move |instances| {
        let mut channel = ReportChannel::new(Some(&authority));
        // A Service that is not running yet is acquired by the first request.
        let _ = channel.prime();
        let mut listener = Clients {
            instances,
            supervisor,
            ownership,
        };
        let canceled = AtomicBool::new(false);
        let mut port = AgentPort {
            channel,
            admission,
            canceled: &canceled,
            retired,
        };
        let mut endpoint = Endpoint::default();
        let mut watched = stop.clone();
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
    instances: Instances,
    supervisor: Process,
    ownership: Ownership,
}

impl Listener for Clients {
    type Stream = Connection;

    async fn accept(&mut self) -> io::Result<(Connection, bool)> {
        let connection = self.instances.next().await?;
        connection.connect().await?;
        let mut client = 0;
        // SAFETY: a connected pipe and a writable slot.
        let own = unsafe { GetNamedPipeClientProcessId(connection.as_raw_handle(), &mut client) }
            != 0
            && self.instances.authorize(&connection)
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
    retired: &'a AtomicBool,
}

impl Port for AgentPort<'_> {
    fn status(&self) -> Option<RowStatus> {
        self.admission.relay_status(Instant::now())
    }

    async fn send(&mut self, operation: Operation) -> Outcome {
        if self.retired.load(Acquire) {
            return Outcome::NotSent;
        }
        match service::exchange(
            &mut self.channel,
            service_request(operation),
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
