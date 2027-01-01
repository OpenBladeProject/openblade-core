//! The trait's calls over the operating-system seam: managed
//! `WindowsFanStopGuardianClient`'s state, `StartAsync` with its failure
//! ladder (57-129), `RequestAutoAsync` (131-142), `Publish` (246-250) and
//! `DisposeAsync` (252-261).
//!
//! Managed holds its lock across the whole start. Here only the checks and
//! the claim of the run take the lock; the reservation, the pipe and the
//! launch run outside it, so [`GuardianClient::snapshot`] and the pump never
//! wait for them. The claim (`running`) refuses a second start meanwhile,
//! and records the claimed operation, so an Auto request for it or a close
//! during the start is kept for its pump, as managed's lock would have
//! held it until the start returned.

use super::image::GuardianImage;
use super::run;
use crate::fan_stop_client::{
    Availability, Continuation, FanStopSettings, GuardianClient, OperationId, Phase, Snapshot,
    StartupDisposition, Submission, idle,
};
use crate::fan_stop_process::launch::{self, Run};
use openblade_domain::fan_stop::guardian::status;
use openblade_domain::fan_stop::reservation::{self, Files, Reservation};
use std::io;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Managed `FanStopFirmwareAvailability.Read`: the reviewed model and its
/// reported EC firmware, as an availability. The Service composes it; it
/// may read host metadata but opens no device.
pub trait Firmware: Send + Sync + 'static {
    fn read(&self) -> Availability;
}

impl<F> Firmware for F
where
    F: Fn() -> Availability + Send + Sync + 'static,
{
    fn read(&self) -> Availability {
        self()
    }
}

/// The client's bounds.
#[derive(Clone, Copy, Debug)]
pub(super) struct Timing {
    /// The pipe connection and the owner's identity together (`RunAsync`'s
    /// 15 s startup token).
    pub identity: Duration,
    /// The pump's pacing.
    pub beat: Duration,
    /// One command frame's write.
    pub write: Duration,
    /// How long a firmware availability answers availability reads.
    pub firmware: Duration,
}

impl Timing {
    pub const MANAGED: Self = Self {
        identity: Duration::from_secs(15),
        beat: Duration::from_millis(500),
        write: Duration::from_secs(2),
        firmware: Duration::from_secs(5),
    };
}

/// What the client knows about its own installation.
#[derive(Clone, Debug)]
pub(super) struct Installation {
    /// The reservation's Service process (this one).
    pub service_pid: u32,
    pub service_start_utc_ticks: i64,
    /// The guardian image the Service's package custody holds. The client
    /// keeps it open until its last run has ended.
    pub image: GuardianImage,
    /// The fixed guardian store as the guardian's command line names it.
    pub store: String,
}

/// The pipe's Service end. One reader and one writer use it at once.
pub(super) trait Channel: Send + Sync + 'static {
    /// Waits up to `deadline` for the owner to connect.
    fn accept(&self, deadline: Duration) -> io::Result<()>;
    /// The connected client's process id (`GetNamedPipeClientProcessId`).
    fn client_pid(&self) -> io::Result<u32>;
    /// Reads what is available, without a bound; 0 at the end of the pipe.
    fn read(&self, buffer: &mut [u8]) -> io::Result<usize>;
    /// Writes all of `bytes` within `deadline`.
    fn write(&self, bytes: &[u8], deadline: Duration) -> io::Result<()>;
    /// Ends the pipe: pending and later transfers fail. The owner reads the
    /// end as a request for Auto. Repeating it does nothing.
    fn close(&self);
}

/// The launched proxy. Dropping it releases its handle; it is never
/// terminated.
pub(super) trait Proxy: Send + 'static {
    /// Reads the proxy's standard output within `deadline`; 0 at its end.
    fn read(&mut self, buffer: &mut [u8], deadline: Duration) -> io::Result<usize>;
}

/// The owner's process facts, read on the retained handle.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct OwnerFacts {
    pub start_utc_ticks: i64,
    pub image: PathBuf,
    pub session: u32,
}

/// The retained original owner process object. Dropping it releases the
/// handle; it is never terminated.
pub(super) trait Owner: Send + 'static {
    fn facts(&self) -> io::Result<OwnerFacts>;
    /// Waits for the retained object to exit; its exit code.
    fn wait_exit(&self) -> io::Result<u32>;
}

/// Every operating-system effect the client has.
pub(super) trait System: Send + Sync + 'static {
    type Store: Files + Send + Sync;
    type Channel: Channel;
    type Proxy: Proxy;
    type Owner: Owner;
    /// The verified image, held until this drops.
    type Image;

    fn store(&self) -> &Self::Store;
    /// Managed `VerifyProtectedPath` on the guardian image, which must also
    /// be the held one ([`GuardianImage::pin`]).
    fn pin_image(&self, image: &GuardianImage) -> io::Result<Self::Image>;
    /// The pipe's single, first instance, SYSTEM only.
    fn create_channel(&self, name: &str) -> io::Result<Self::Channel>;
    /// Starts the pinned `image` as the proxy for `run` (its command line
    /// after its image), in the image's directory, its standard output
    /// captured, without a window. An error means no process was created.
    fn launch(&self, image: &Self::Image, run: &Run) -> io::Result<Self::Proxy>;
    /// Opens the process `pid` and retains that object.
    fn open_owner(&self, pid: u32) -> io::Result<Self::Owner>;
    /// Starts a thread.
    fn spawn(&self, work: Box<dyn FnOnce() + Send>) -> io::Result<JoinHandle<()>>;
}

/// Each field has one job.
struct State {
    snapshot: Snapshot,
    /// A start is in progress or a run thread has not ended.
    running: bool,
    /// The operation a start in progress has claimed, until the start sets
    /// its snapshot or fails: Auto for it is accepted meanwhile.
    claimed: Option<OperationId>,
    /// The pump sends Automatic: requested for the current operation, or
    /// the client closed. Reset only by a new claim.
    auto: bool,
    /// Refuses every later start.
    closed: bool,
}

/// What the client's threads share.
pub(super) struct Inner<S: System> {
    pub system: S,
    pub installation: Installation,
    pub timing: Timing,
    startup: StartupDisposition,
    firmware: Box<dyn Firmware>,
    cached: Mutex<Option<(Instant, Availability)>>,
    pub continuation: Box<dyn Continuation>,
    state: Mutex<State>,
    ended: Condvar,
    changes: watch::Sender<u64>,
}

/// Managed `WindowsFanStopGuardianClient` with a verified guardian.
pub(super) struct Client<S: System> {
    inner: std::sync::Arc<Inner<S>>,
}

impl<S: System> Client<S> {
    pub fn new(
        system: S,
        installation: Installation,
        timing: Timing,
        startup: StartupDisposition,
        firmware: impl Firmware,
        continuation: impl Continuation,
    ) -> Self {
        Self {
            inner: std::sync::Arc::new(Inner {
                system,
                installation,
                timing,
                startup,
                firmware: Box::new(firmware),
                cached: Mutex::new(None),
                continuation: Box::new(continuation),
                state: Mutex::new(State {
                    snapshot: idle(),
                    running: false,
                    claimed: None,
                    auto: false,
                    closed: false,
                }),
                ended: Condvar::new(),
                changes: watch::Sender::new(0),
            }),
        }
    }

    /// The shared state, for the tests' seams.
    #[cfg(test)]
    pub fn inner(&self) -> &std::sync::Arc<Inner<S>> {
        &self.inner
    }

    /// `StartAsync` after the claim: the image check, the reservation, the
    /// pipe and the proxy, then the run thread. An image that is no longer
    /// the held one is `NotSubmitted` before anything is reserved, and the
    /// checked one stays pinned until the proxy exists. Then managed's ladder
    /// (100-127): nothing
    /// reserved is `NotSubmitted`; a failure before the proxy exists
    /// archives the reservation as not started, or is uncertain when that
    /// fails; a failure once the proxy exists is uncertain and keeps the
    /// reservation.
    fn launch(&self, operation: OperationId, settings: FanStopSettings) -> Submission {
        let inner = &self.inner;
        if !inner.firmware(true).available() {
            return Submission::NotSubmitted;
        }
        let installation = &inner.installation;
        let Ok(image) = inner.system.pin_image(&installation.image) else {
            return Submission::NotSubmitted;
        };
        let reserved = Reservation {
            operation_id: operation,
            service_pid: installation.service_pid.cast_signed(),
            service_start_utc_ticks: installation.service_start_utc_ticks,
            settings,
        };
        // The reservation exists before any child can start.
        if reservation::reserve(inner.system.store(), &reserved).is_err() {
            return Submission::NotSubmitted;
        }
        let run = Run {
            pipe: launch::pipe_name(installation.service_pid, operation),
            operation,
            store: installation.store.clone(),
        };
        let launched = inner.system.create_channel(&run.pipe).and_then(|channel| {
            let proxy = inner.system.launch(&image, &run)?;
            Ok((channel, proxy))
        });
        drop(image);
        let Ok((channel, proxy)) = launched else {
            return match reservation::abandon_before_launch(inner.system.store(), operation) {
                Ok(()) => Submission::NotSubmitted,
                Err(_) => self.uncertain(
                    operation,
                    "Guardian startup reservation could not be resolved.",
                ),
            };
        };
        {
            let mut state = inner.lock();
            // The run's snapshot replaces the claim. An Auto requested or a
            // close since the claim stays latched for the pump.
            state.claimed = None;
            state.snapshot = status::starting(operation, 1);
        }
        let shared = self.inner.clone();
        let work = Box::new(move || run::run(&shared, operation, channel, proxy));
        match inner.system.spawn(work) {
            // The run thread ends on its own; nothing joins it.
            Ok(_) => Submission::Submitted,
            // The work, with the pipe and the proxy handle, was dropped
            // unrun: the pipe's end asks the owner for Auto, and the proxy
            // keeps running.
            Err(_) => self.uncertain(operation, "Guardian startup became uncertain."),
        }
    }

    /// Never terminates a proxy or owner to make a retry possible.
    fn uncertain(&self, operation: OperationId, failure: &str) -> Submission {
        let mut state = self.inner.lock();
        state.claimed = None;
        state.snapshot = Snapshot {
            unresolved: true,
            failure: Some(failure.into()),
            ..Snapshot::new(operation, 1, Phase::RecoveryRequired)
        };
        Submission::Uncertain
    }
}

impl<S: System> Inner<S> {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Managed `FanStopFirmwareAvailability.Read(refresh)`.
    fn firmware(&self, refresh: bool) -> Availability {
        let mut cached = self.cached.lock().unwrap_or_else(PoisonError::into_inner);
        if !refresh
            && let Some((read, availability)) = cached.as_ref()
            && read.elapsed() < self.timing.firmware
        {
            return availability.clone();
        }
        let availability = self.firmware.read();
        *cached = Some((Instant::now(), availability.clone()));
        availability
    }

    pub fn snapshot(&self) -> Snapshot {
        self.lock().snapshot.clone()
    }

    /// Managed `Publish`: the client's own revision, then the change count.
    pub fn publish(&self, value: Snapshot) {
        {
            let mut state = self.lock();
            let revision = state.snapshot.revision.saturating_add(1);
            state.snapshot = Snapshot { revision, ..value };
        }
        self.changes
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    /// The pump's `autoRequested || disposed`: a close sets `auto` too.
    pub fn auto_requested(&self) -> bool {
        self.lock().auto
    }

    /// The run has ended, its archive and handles included, or the start
    /// that claimed it failed.
    pub fn end_run(&self) {
        {
            let mut state = self.lock();
            state.running = false;
            state.claimed = None;
        }
        self.ended.notify_all();
    }
}

impl<S: System> GuardianClient for Client<S> {
    fn availability(&self) -> Availability {
        self.inner.firmware(false)
    }

    fn startup_disposition(&self) -> StartupDisposition {
        self.inner.startup
    }

    fn snapshot(&self) -> Snapshot {
        self.inner.snapshot()
    }

    fn changes(&self) -> watch::Receiver<u64> {
        self.inner.changes.subscribe()
    }

    fn start(&self, operation: OperationId, settings: FanStopSettings) -> Submission {
        if !settings.is_well_formed() {
            return Submission::NotSubmitted;
        }
        {
            let mut state = self.inner.lock();
            if state.closed
                || operation == OperationId::EMPTY
                || self.inner.startup != StartupDisposition::Clear
                || state.running
                || state.snapshot.operation != OperationId::EMPTY && !state.snapshot.released()
            {
                return Submission::NotSubmitted;
            }
            state.running = true;
            // Auto requested for an earlier operation does not carry over.
            state.auto = false;
            state.claimed = Some(operation);
        }
        let submission = self.launch(operation, settings);
        if submission != Submission::Submitted {
            self.inner.end_run();
        }
        submission
    }

    fn request_auto(&self, operation: OperationId) -> Submission {
        let mut state = self.inner.lock();
        // During a start the claimed operation is current, though its
        // snapshot is not set yet; the pump reads the latch once it runs.
        let current = state.claimed.unwrap_or(state.snapshot.operation);
        if operation == OperationId::EMPTY || operation != current {
            return Submission::NotSubmitted;
        }
        state.auto = true;
        if state.claimed.is_none() && state.snapshot.unresolved {
            Submission::Uncertain
        } else {
            Submission::Submitted
        }
    }

    fn close(&self) {
        let mut state = self.inner.lock();
        state.closed = true;
        state.auto = true;
    }

    fn wait_closed(&self, budget: Duration) -> bool {
        let state = self.inner.lock();
        let (state, _) = self
            .inner
            .ended
            .wait_timeout_while(state, budget, |state| state.running)
            .unwrap_or_else(PoisonError::into_inner);
        !state.running
    }
}
