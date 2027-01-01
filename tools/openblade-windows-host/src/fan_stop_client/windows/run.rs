//! One operation's thread: managed `RunAsync` (`WindowsFanStopGuardianClient
//! .cs` 144-210) and `PumpAsync` (212-244), with `FanStopGuardianTransport
//! .ReadAsync`'s frame (47-56) and `PeerPid`/`RetainPeer`'s checks (65-88).
//!
//! The run authenticates the owner, then publishes each status it reads.
//! On the owner's terminal status it waits for the retained owner to exit,
//! reads the durable result back, requires it to equal the live receipt,
//! a zero exit code and a released status, and only then archives the
//! reservation. Any failure publishes `RecoveryRequired`, unresolved, with
//! managed's text. The proxy and the owner are released, never terminated.

use super::client::{Channel, Inner, Owner, Proxy, System};
use super::failure::{exception, named};
use crate::fan_stop_client::{OperationId, Phase, Snapshot};
use openblade_domain::fan_stop::guardian::{self as wire, Command, OwnerIdentity};
use openblade_domain::fan_stop::reservation;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_exact(
    read: &mut impl FnMut(&mut [u8]) -> io::Result<usize>,
    buffer: &mut [u8],
) -> io::Result<()> {
    let mut filled = 0;
    while filled < buffer.len() {
        match read(&mut buffer[filled..])? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            count => filled += count,
        }
    }
    Ok(())
}

/// Managed `ReadAsync`'s frame: a little-endian length within the bound,
/// then exactly that payload.
pub(super) fn read_frame(
    mut read: impl FnMut(&mut [u8]) -> io::Result<usize>,
) -> io::Result<Vec<u8>> {
    let mut length = [0u8; 4];
    read_exact(&mut read, &mut length)?;
    let length =
        wire::frame_length(length).ok_or_else(|| invalid("Invalid guardian frame length."))?;
    let mut payload = vec![0u8; length];
    read_exact(&mut read, &mut payload)?;
    Ok(payload)
}

/// The pump's stop: managed's `stopPump` token.
#[derive(Default)]
pub(super) struct Stop {
    set: Mutex<bool>,
    changed: Condvar,
}

impl Stop {
    fn set(&self) {
        *self.set.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    fn is_set(&self) -> bool {
        *self.set.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits up to `limit`, or until set without one; whether it is set.
    fn wait(&self, limit: Option<Duration>) -> bool {
        let set = self.set.lock().unwrap_or_else(PoisonError::into_inner);
        let set = match limit {
            Some(limit) => {
                self.changed
                    .wait_timeout_while(set, limit, |set| !*set)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => self
                .changed
                .wait_while(set, |set| !*set)
                .unwrap_or_else(PoisonError::into_inner),
        };
        *set
    }
}

/// The run thread's body, start to end.
pub(super) fn run<S: System>(
    inner: &Arc<Inner<S>>,
    operation: OperationId,
    channel: S::Channel,
    mut proxy: S::Proxy,
) {
    let channel = Arc::new(channel);
    let stop = Arc::new(Stop::default());
    let mut pump = None;
    let mut owner = None;
    // A panic in the run, a seam's included, fails it as managed's
    // unexpected exception does; the pipe, the pump and the claim are still
    // released below, so the client is not left running.
    let served = panic::catch_unwind(AssertUnwindSafe(|| {
        serve(
            inner, operation, &channel, &mut proxy, &stop, &mut pump, &mut owner,
        )
    }));
    let failed = match &served {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(exception(error)),
        Err(_) => Some("Panic"),
    };
    if let Some(exception) = failed {
        let prior = inner.snapshot();
        inner.publish(Snapshot {
            phase: Phase::RecoveryRequired,
            unresolved: true,
            failure: Some(format!("Guardian channel failed ({exception}).")),
            command_pending: false,
            ..prior
        });
    }
    stop.set();
    // Closing the pipe requests the owner's Auto; it does not prove it.
    channel.close();
    if let Some(pump) = pump {
        // The pump catches its own failures; a panic there ends it alike.
        let _ = pump.join();
    }
    drop((owner, proxy));
    inner.end_run();
}

/// `RunAsync`'s `try` block.
fn serve<S: System>(
    inner: &Arc<Inner<S>>,
    operation: OperationId,
    channel: &Arc<S::Channel>,
    proxy: &mut S::Proxy,
    stop: &Arc<Stop>,
    pump: &mut Option<std::thread::JoinHandle<()>>,
    owner: &mut Option<S::Owner>,
) -> io::Result<()> {
    // The connection and the identity share one 15 s budget.
    let deadline = Instant::now() + inner.timing.identity;
    channel.accept(inner.timing.identity)?;
    let identity = read_frame(|buffer| {
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or(io::ErrorKind::TimedOut)?;
        proxy.read(buffer, left)
    })?;
    let identity = OwnerIdentity::decode(&identity)?;
    let client = channel.client_pid()?;
    if client == 0 || client > i32::MAX.cast_unsigned() {
        return Err(io::Error::other(
            "Guardian pipe peer identity is unavailable.",
        ));
    }
    if i64::from(client) != i64::from(identity.pid) {
        return Err(named(
            io::ErrorKind::PermissionDenied,
            "UnauthorizedAccessException",
            "Guardian pipe is not connected to the launched owner.",
        ));
    }
    let retained = owner.insert(retain(inner, identity, client)?);
    *pump = Some({
        let (shared, channel, stop) = (inner.clone(), channel.clone(), stop.clone());
        inner.system.spawn(Box::new(move || {
            run_pump(&shared, &*channel, operation, &stop)
        }))?
    });
    let store = inner.system.store();
    let mut owner_revision = 0;
    loop {
        // Unbounded, as managed reads with `CancellationToken.None`.
        let next = Snapshot::decode(&read_frame(|buffer| channel.read(buffer))?)?;
        // The decode refuses an owner exit claim, an undefined enum and an
        // overlong text (managed's shape checks, 167-169).
        if next.operation != operation || next.revision <= owner_revision {
            return Err(invalid("Guardian status generation or shape is invalid."));
        }
        owner_revision = next.revision;
        if matches!(next.phase, Phase::Completed | Phase::Refused) {
            // The owner has released its resources, but only this retained
            // process object can attest its actual exit.
            let code = retained.wait_exit()?;
            if reservation::read_owner_result(store, operation)? != next {
                return Err(invalid(
                    "Durable guardian completion differs from its live receipt.",
                ));
            }
            let next = Snapshot {
                owner_exited: true,
                ..next
            };
            if code != 0 || !next.released() {
                return Err(invalid(
                    "Guardian exit did not confirm complete Auto handback.",
                ));
            }
            reservation::finish(store, operation)?;
            inner.publish(next);
            return Ok(());
        }
        let end = next.unresolved || next.phase == Phase::RecoveryRequired;
        inner.publish(next);
        if end {
            return Ok(());
        }
    }
}

/// Managed `RetainPeer(identity.Pid, executable, identity.StartUtcTicks)`:
/// the protected image, then the original process object, alive, in session
/// zero, running that image and started when the proxy reported.
///
/// The custody has held the image at its path since before the proxy was
/// launched, and the pin proves that the path still names it, so a process
/// started from that path since then runs exactly that file. A guardian of
/// another epoch or of the managed app runs from another path and is refused:
/// this client then only releases its handle and keeps the reservation.
fn retain<S: System>(inner: &Inner<S>, identity: OwnerIdentity, pid: u32) -> io::Result<S::Owner> {
    let image = &inner.installation.image;
    let _pinned = inner.system.pin_image(image)?;
    let owner = inner.system.open_owner(pid)?;
    let facts = owner.facts()?;
    if facts.session != 0
        || !facts
            .image
            .as_os_str()
            .eq_ignore_ascii_case(image.path().as_os_str())
        || facts.start_utc_ticks != identity.start_utc_ticks
    {
        return Err(named(
            io::ErrorKind::PermissionDenied,
            "UnauthorizedAccessException",
            "Guardian peer is not the original installed process.",
        ));
    }
    Ok(owner)
}

/// Managed `PumpAsync`: one command every beat, Heartbeat while the Service
/// admits continuing Stop, else Automatic. Automatic is latched: it is sent
/// once and nothing is written after it. A failed write ends the pump, and
/// the pipe unless the owner has already ended it; nothing reconnects or
/// replays a command.
fn run_pump<S: System>(
    inner: &Inner<S>,
    channel: &S::Channel,
    operation: OperationId,
    stop: &Stop,
) {
    while !stop.is_set() {
        let mut automatic = inner.auto_requested();
        let mut fresh = None;
        if !automatic {
            // Heartbeats read published values only, never the gated entry
            // reader. A panicking reader is managed's throwing callback.
            fresh = panic::catch_unwind(AssertUnwindSafe(|| inner.continuation.admission()))
                .ok()
                .flatten();
            automatic = !fresh.is_some_and(|admission| admission.can_stop());
        }
        let command = Command::beat(
            operation,
            automatic,
            fresh.and_then(|admission| admission.observed_power),
        );
        let written = wire::frame(&command.encode())
            .ok_or_else(|| invalid("Guardian frame exceeds its bound."))
            .and_then(|frame| channel.write(&frame, inner.timing.write));
        match written {
            Ok(()) => {}
            // The owner's end is gone (`ERROR_BROKEN_PIPE`, `ERROR_NO_DATA`).
            // What it wrote first, its terminal status perhaps, is still
            // queued: the reader drains the pipe to its end, so that status
            // is still read, verified and archived. Managed disposes the
            // pipe here and can lose it.
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return,
            // A timeout or any other failure ends the pipe, and with it the
            // reader's wait.
            Err(_) => {
                if !stop.is_set() {
                    channel.close();
                }
                return;
            }
        }
        if automatic {
            stop.wait(None);
            return;
        }
        if stop.wait(Some(inner.timing.beat)) {
            return;
        }
    }
}
