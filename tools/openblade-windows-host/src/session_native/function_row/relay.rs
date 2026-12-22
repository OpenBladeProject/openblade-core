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
//! the lost worker still owes is sent by the endpoint. A panel step runs
//! through the hook's own brightness route and OSD (`display_brightness`),
//! on a blocking thread so the relay's stop can still cancel it before it
//! submits anything. It waits for the display operation gate only within
//! `RELAYED_GATE_WAIT`, so it ends within `RELAYED_STEP_LIMIT`, before the
//! worker's reply wait. A build without the brightness write answers every
//! step `NotApplied`, and its status never offers one.
//!
//! Dropping the relay stops it and waits up to `fence::FINISH` for its
//! thread, whose port lets one exchange run after the stop. A thread that
//! outlives that is retired and starts no further exchange (`fence`).
#![allow(unsafe_code)]

#[cfg(openblade_function_row_brightness)]
use std::sync::Mutex;
use std::{
    io,
    os::windows::io::AsRawHandle,
    sync::{Arc, atomic::AtomicBool},
    thread,
    time::Instant,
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
    service::{self, Reply},
};
use crate::{
    loaded_origin::Origin,
    session_native::{
        keyboard_driver::{
            process::Process,
            relay::{
                PERIOD,
                endpoint::{self, End, Endpoint, Listener, Notice, Port, Reset, service_request},
                fence::{self, FINISH, Fence, Finish, Handle},
                peer::own_worker,
                pipe_name,
                server::{self, Instances},
                windows::{Ownership, facts},
                wire::{Direction, Nonce, Operation, Outcome, Panel, Published},
            },
            role::RelayStart,
        },
        scm_peer::WindowsInstalledServiceAuthority,
        service_client::{ReportChannel, connect_installed, installed_peer},
    },
};

#[cfg(openblade_function_row_brightness)]
use super::display_brightness::{DisplayBrightness, KeyEffects, Osd, Relayed, relay_step};

/// The driver role's start of a relay per helper it launches with the
/// function row. With the brightness write, `brightness` is the Display
/// endpoint's route that the relayed panel steps take.
pub(crate) fn starter(
    origin: Arc<Origin>,
    admission: Arc<Admission>,
    #[cfg(openblade_function_row_brightness)] brightness: Arc<
        crate::session_native::display_query::BrightnessPort,
    >,
) -> RelayStart {
    #[cfg(openblade_function_row_brightness)]
    let route = DisplayBrightness::new(
        Arc::new(Relayed(brightness)),
        Arc::new(Osd::current_user(record)),
    );
    Arc::new(move |supervisor| {
        match start(
            &origin,
            &admission,
            #[cfg(openblade_function_row_brightness)]
            &route,
            supervisor,
        ) {
            Ok(relay) => Some(Box::new(relay)),
            Err(error) => {
                notice(DriverRelayNotice::Unavailable(error.kind()));
                None
            }
        }
    })
}

/// Serves the helper `supervisor` this Agent just launched, until the
/// returned relay is dropped. A failure after this returns is recorded on
/// the relay's thread; the helper's worker then finds no relay.
fn start(
    origin: &Arc<Origin>,
    admission: &Arc<Admission>,
    #[cfg(openblade_function_row_brightness)] route: &DisplayBrightness,
    supervisor: u32,
) -> io::Result<Relay> {
    // Held for the relay's life, so the helper's id is not reused under it.
    let supervisor = Process::open(supervisor)?;
    let (origin, admission) = (Arc::clone(origin), Arc::clone(admission));
    #[cfg(openblade_function_row_brightness)]
    let route = route.clone();
    let (handle, fence) = fence::fence();
    thread::Builder::new()
        .name("OpenBlade function-row driver relay".into())
        .spawn(move || {
            let served = server::unwound(|| {
                serve(
                    &origin,
                    &admission,
                    #[cfg(openblade_function_row_brightness)]
                    &route,
                    supervisor,
                    fence,
                )
            });
            if let Err(error) = served {
                notice(DriverRelayNotice::Unavailable(error.kind()));
            }
        })?;
    Ok(Relay(handle))
}

/// One helper's relay. Dropping it stops the relay, which settles what a
/// lost worker owes, and waits up to `FINISH` for that.
pub(crate) struct Relay(Handle);

impl Drop for Relay {
    fn drop(&mut self) {
        if self.0.stop(FINISH) == Finish::Retired {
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
        // Never reached: only a Service outcome latches or settles.
        Outcome::Panel(_) => RelayOutcome::Refused,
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
            reset: relay_reset(reset),
        },
        Notice::Settled(reset) => match relay_reset(reset) {
            Some(reset) => DriverRelayNotice::Settled(reset),
            None => return,
        },
    });
}

fn relay_reset(reset: Reset) -> Option<RelayReset> {
    match reset {
        Reset::NotOwed => None,
        Reset::Released => Some(RelayReset::Released),
        Reset::Lost(lost) => Some(RelayReset::Lost(outcome(lost))),
        Reset::Unconfirmed(unconfirmed) => Some(RelayReset::Unconfirmed(outcome(unconfirmed))),
        Reset::NotAdmitted => Some(RelayReset::NotAdmitted),
    }
}

fn serve(
    origin: &Arc<Origin>,
    admission: &Arc<Admission>,
    #[cfg(openblade_function_row_brightness)] route: &DisplayBrightness,
    supervisor: Process,
    fence: Fence,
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
        let stop = fence.stopped();
        let canceled = Arc::new(AtomicBool::new(false));
        // The route's halted repeats and recorded notices last as long as
        // this helper's relay, across its workers.
        #[cfg(openblade_function_row_brightness)]
        let panel = Arc::new(Mutex::new(route.effects(Arc::clone(&canceled), record)));
        let mut port = fence.port(
            AgentPort {
                channel,
                admission,
                resets: admission.fn_resets(),
                canceled: Arc::clone(&canceled),
                #[cfg(openblade_function_row_brightness)]
                panel,
            },
            canceled,
        );
        let mut endpoint = Endpoint::default();
        endpoint::run(
            &mut listener,
            &mut port,
            &mut endpoint,
            stop,
            PERIOD,
            report,
        )
        .await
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

/// This Agent's Service, panel route and the function row's admission. Its
/// fence sets `canceled` at a stop, which both the Service exchange and the
/// panel step read.
struct AgentPort<'a> {
    channel: ReportChannel<'a>,
    admission: &'a Admission,
    resets: watch::Receiver<u32>,
    canceled: Arc<AtomicBool>,
    #[cfg(openblade_function_row_brightness)]
    panel: Arc<Mutex<KeyEffects>>,
}

impl Port for AgentPort<'_> {
    fn published(&self) -> Published {
        self.admission.published(Instant::now())
    }

    async fn reset(&mut self) {
        if self.resets.changed().await.is_err() {
            // The admission outlives this port, so its sender does too.
            std::future::pending::<()>().await;
        }
    }

    async fn send(&mut self, operation: Operation) -> Outcome {
        let Some(request) = service_request(operation) else {
            return Outcome::Denied;
        };
        match service::exchange(
            &mut self.channel,
            request,
            &self.canceled,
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

    /// The route blocks for up to `RELAYED_STEP_LIMIT`, so it runs off this
    /// runtime, which keeps serving the stop that cancels a step still
    /// waiting for the display operation gate.
    #[cfg(openblade_function_row_brightness)]
    async fn step(&mut self, direction: Direction, press: bool) -> Panel {
        let effects = Arc::clone(&self.panel);
        tokio::task::spawn_blocking(move || relay_step(&effects, direction, press))
            .await
            // A step that panicked is the route's to resolve; none is replayed.
            .unwrap_or(Panel::NotApplied)
    }

    #[cfg(not(openblade_function_row_brightness))]
    async fn step(&mut self, _direction: Direction, _press: bool) -> Panel {
        Panel::NotApplied
    }
}
