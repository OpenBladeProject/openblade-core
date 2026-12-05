//! Managed CPU temperature on the installed read source
//! (`service-live-readings-v1`).
//!
//! Managed reads it for an ObserveState that asks for `CpuTemperature`
//! (`ReadOptionalLiveSensorsAsync`, then `SafeWindowsFanTemperatureSource.
//! ReadForLiveReadingsAsync`) through `WindowsCpuTemperatureReader`: the
//! installed `OpenBlade.CpuTemperature.exe --worker` helper, which reads the
//! CPU sensors with LibreHardwareMonitor's CPU-only subset over PawnIO, in a
//! kill-on-close job the Service owns.
//!
//! Native supervises the same installed helper with the same reader
//! (`cpu_worker::Supervisor`) and transport (`cpu_worker::windows::
//! InstalledLauncher`): managed's 8-byte request and 20-byte reply, a
//! separate Ready exchange within 10 s that never carries a temperature, a
//! 1 s sample, wire sequences that continue across helpers, and managed's
//! poison, back-off and exit fence. A malformed, terminal or timed-out
//! exchange retires the helper; a replacement waits for the original
//! process handle to signal and for the back-off. The helper is created
//! inside its job, so it never runs outside it. Before every launch the
//! PawnIO read-only admission (`pawnio`) runs on the launch's blocking
//! thread, and a refusal launches nothing and counts as a failed start.
//!
//! The reader runs on a task this module owns, never on the HID read job.
//! An observation's request starts beside the job, and the observation
//! waits for its sample as for the GPU's (`gpu_temperature::Pending`): at
//! most 250 ms after its own reading and never later than 500 ms before its
//! deadline. Managed waits for its sample for up to the 1 s read timeout, so
//! a reply that takes longer than 250 ms after the HID reading is published
//! there and is null here. One sample runs at a time and one request may
//! wait for it; any further request gets none, and a waiting request whose
//! observation went or whose time ran out is skipped. A started sample is
//! not cancelled when its observation stops waiting, so a slow reply does
//! not kill a healthy helper; its value is dropped unpublished. The sample's
//! own 1 s exchange budget is its freshness bound: its value is read through
//! `Sample::celsius_for` with that budget, which adds only a refusal of a
//! reply whose task resumed after the budget. No value is ever cached or
//! reused.
//!
//! Stop cancels without waiting: a running sample is dropped, which retires
//! its helper (the job closes, so Windows ends the process), and the task
//! ends. Suspend changes nothing here: with no requests the helper exits on
//! its own 10 s idle timeout, and a later sample sees the exit and starts a
//! new one.
//!
//! A missing or refused PawnIO, a helper that cannot start, a cold start, a
//! timeout, a malformed or terminal reply, an exit mid-read and the back-off
//! all publish null, as managed does. A value the managed codec refuses
//! (above 115 C) is published as null rather than refusing the whole reply.
use super::gpu_temperature::{Pending, RESERVE};
use crate::pawnio;
#[cfg(windows)]
use openblade_windows_host::cpu_worker::windows::Admission;
use openblade_windows_host::cpu_worker::{PrivateChild, Supervisor};
use std::{cell::RefCell, io};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{
        mpsc::{self, error::TrySendError},
        oneshot, watch,
    },
    time::Instant,
};

struct Request {
    reply: oneshot::Sender<Option<i32>>,
    until: Instant,
}

impl Request {
    /// Whether no observation waits for this request any more.
    fn unwanted(&self) -> bool {
        self.reply.is_closed() || Instant::now() >= self.until
    }
}

/// Starts the reader task on the first request.
type Start = Box<dyn FnOnce(mpsc::Receiver<Request>, watch::Receiver<bool>)>;

enum State {
    /// No source, Stop, or a task that has ended.
    Absent,
    /// The source, started by the first request.
    Idle(Start),
    Running(mpsc::Sender<Request>),
}

/// The installed read source's CPU temperature reader.
pub(super) struct Host {
    state: RefCell<State>,
    /// Set by Stop; the task drops a running sample and ends.
    stopped: watch::Sender<bool>,
}

impl Host {
    /// No source: no sample is ever taken.
    pub(super) fn none() -> Self {
        Self::with_state(State::Absent)
    }

    /// The reader over the children `attach` launches.
    pub(super) fn new<S>(
        attach: impl FnMut() -> io::Result<PrivateChild<S>> + Send + 'static,
    ) -> Self
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        Self::with_state(State::Idle(Box::new(move |requests, stopped| {
            tokio::spawn(run(attach, requests, stopped));
        })))
    }

    /// The installed helper behind the PawnIO admission. Its directory is
    /// resolved for each launch, so a failure there is a failed start that
    /// the launcher records and the back-off retries. No test build has it:
    /// the PawnIO machine it inspects does not exist there.
    #[cfg(all(windows, not(test)))]
    pub(super) fn installed() -> Self {
        use openblade_windows_host::cpu_worker::windows::InstalledLauncher;
        Self::admitted_by(pawnio::Windows, |admission| {
            let launcher = InstalledLauncher::new(admission);
            Self::new(move || launcher.attach())
        })
    }

    /// The reader `launch` builds over the PawnIO admission of `machine`.
    #[cfg(windows)]
    fn admitted_by<M>(machine: M, launch: impl FnOnce(Admission) -> Self) -> Self
    where
        M: pawnio::Machine + Send + Sync + 'static,
    {
        launch(std::sync::Arc::new(pawnio::admission(machine)))
    }

    fn with_state(state: State) -> Self {
        Self {
            state: RefCell::new(state),
            stopped: watch::Sender::new(false),
        }
    }

    /// A sample for an observation that publishes by `deadline`, or None
    /// without a source, while a sample runs and another waits, after Stop,
    /// or without time for one.
    pub(super) fn request(&self, deadline: Instant) -> Option<Pending> {
        self.request_until(deadline.checked_sub(RESERVE)?)
    }

    /// A sample whose time ends at `until`, or None without a source, while
    /// a sample runs and another waits, after Stop, or once `until` has
    /// passed.
    pub(super) fn request_until(&self, until: Instant) -> Option<Pending> {
        Some(self.reserve_until(until)?.request())
    }

    /// The waiting place of a sample whose time ends at `until`, taken
    /// before the request is made, or None as `request_until` refuses. The
    /// automatic Fan Stop sample holds its CPU half's place here while it
    /// asks the GPU worker, so a refusal there queues nothing on either
    /// (`ReadSource::fan_stop_temperatures`); it shares the helper and the
    /// queue with live readings. The first reservation starts the task.
    pub(super) fn reserve_until(&self, until: Instant) -> Option<Reservation> {
        if until <= Instant::now() || *self.stopped.borrow() {
            return None;
        }
        let mut state = self.state.borrow_mut();
        if let State::Idle(_) = &*state
            && let State::Idle(start) = std::mem::replace(&mut *state, State::Absent)
        {
            // One request may wait while a sample runs; any other is refused.
            let (requests, receiver) = mpsc::channel(1);
            start(receiver, self.stopped.subscribe());
            *state = State::Running(requests);
        }
        let State::Running(requests) = &*state else {
            return None;
        };
        match requests.clone().try_reserve_owned() {
            Ok(place) => Some(Reservation { place, until }),
            Err(TrySendError::Full(_)) => None,
            Err(TrySendError::Closed(_)) => {
                *state = State::Absent;
                None
            }
        }
    }

    /// Stops the reader without waiting for it: a running sample is
    /// dropped, which retires its helper, and no request is served again.
    pub(super) fn stop(&self) {
        self.stopped.send_replace(true);
        *self.state.borrow_mut() = State::Absent;
    }
}

/// A reader's waiting place, held until its request is made. Dropping it
/// unused frees the place and asks for nothing.
pub(super) struct Reservation {
    place: mpsc::OwnedPermit<Request>,
    until: Instant,
}

impl Reservation {
    /// The request in the reserved place.
    pub(super) fn request(self) -> Pending {
        let (reply, receiver) = oneshot::channel();
        self.place.send(Request {
            reply,
            until: self.until,
        });
        Pending::new(receiver, self.until)
    }
}

/// Dropping the source ends its task as Stop does.
impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The reader task: one sample per wanted request until Stop or the end of
/// the requests. Dropping the supervisor at the end retires a live helper.
async fn run<S>(
    mut attach: impl FnMut() -> io::Result<PrivateChild<S>> + Send,
    mut requests: mpsc::Receiver<Request>,
    mut stopped: watch::Receiver<bool>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut supervisor = Supervisor::<S>::default();
    loop {
        let request = tokio::select! {
            biased;
            _ = stopped.wait_for(|stopped| *stopped) => break,
            request = requests.recv() => match request {
                Some(request) => request,
                None => break,
            },
        };
        if request.unwanted() {
            continue;
        }
        let celsius = tokio::select! {
            biased;
            // Dropping a sample that may have reached the helper retires it.
            _ = stopped.wait_for(|stopped| *stopped) => break,
            // Ages from its own request; a sample older than one read budget
            // is not a fresh reading.
            celsius = supervisor.sample_fresh(&mut attach) => celsius.map(i32::from),
        };
        if Instant::now() < request.until {
            let _ = request.reply.send(celsius);
        }
    }
}

#[cfg(test)]
#[path = "cpu_temperature_fake.rs"]
pub(super) mod fake;
#[cfg(test)]
#[path = "cpu_temperature_tests.rs"]
mod tests;
