//! Managed GPU temperature on the installed read source
//! (`service-live-readings-v1`).
//!
//! Managed reads it for an ObserveState that asks for `GpuTemperature`
//! (`ReadOptionalLiveSensorsAsync`, then `SafeWindowsFanTemperatureSource.
//! ReadForLiveReadingsAsync`). The gate, the idle reuse and dwell, the NVML
//! session and its lease are the shared sampler's (`crate::gpu_sampler`),
//! which the Fan Stop guardian also reads through; this module is the
//! Service's worker and the wait of an observation for its sample.
//!
//! The reads run on a worker thread this module owns, never on the HID read
//! job. An observation waits for its sample at most `AFTER_READING` after
//! its own reading and never later than `RESERVE` before its deadline. One
//! sample runs at a time and one request may wait for it; any further
//! request gets none. A request whose observation has gone is skipped.
//! Stop cancels a sample as managed's token does: it stops after the step
//! it is in, the workload, a D-state read or the NVML read, without waiting
//! for the worker, which ends the session when the call it is in returns.
//! An observation that stops waiting, and the request's own time, which
//! ends `RESERVE` before the observation's deadline, stop the sample the
//! same way only until it has started its NVML read. After that the sample
//! still rechecks the D-state and keeps a valid reading, as managed keeps
//! one its token did not cancel, so a read that outlasts the wait spares
//! the next idle samples their own. A sample that ends past its request's
//! time publishes nothing.
//!
//! A value the managed codec refuses (above 115 C) is published as null
//! rather than refusing the whole reply.
pub(super) use crate::gpu_sampler::Factory;
#[cfg(not(test))]
pub(super) use crate::gpu_sampler::windows_sampler;
use crate::gpu_sampler::{Cancellation, Reader, serve};
#[cfg(test)]
pub(super) use crate::gpu_sampler::{LEASE, Power, Probes, Sampler, TemperatureSession};
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

/// The part of an observation's time the sample leaves to the reply: the
/// read job's own reserve.
pub(super) const RESERVE: Duration = Duration::from_millis(500);
/// How long an observation whose reading has arrived still waits for its
/// sample, so a slow sample holds neither the reply nor the read source.
const AFTER_READING: Duration = Duration::from_millis(250);
/// The GPU temperatures the managed v91 codec writes.
const PUBLISHED: std::ops::RangeInclusive<i32> = 0..=115;

struct Request {
    reply: oneshot::Sender<Option<i32>>,
    until: Instant,
}

impl Request {
    /// Whether the request's time, `RESERVE` before its observation's
    /// deadline, has run out.
    fn expired(&self) -> bool {
        Instant::now() >= self.until
    }
}

/// One request's sample: Stop is managed's token, and a dropped reply or
/// the end of the request's time leaves the sample unwanted.
struct Sampling<'a> {
    request: &'a Request,
    stopped: &'a AtomicBool,
}

impl Cancellation for Sampling<'_> {
    fn cancelled(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// The observation dropped its reply, at `AFTER_READING` or because it
    /// went, or the request's time has run out.
    fn unwanted(&self) -> bool {
        self.request.reply.is_closed() || self.request.expired()
    }
}

/// The worker: one live-readings sample per request (`serve`). Stop cancels
/// a running sample and every waiting request, and a request whose
/// observation went or whose time ran out ends before the workload read. A
/// reply nobody waits for is dropped here, and so is one that ended past its
/// request's time, even before its observation asks for it.
fn run(factory: Factory, requests: &Receiver<Request>, stopped: &AtomicBool) {
    serve(factory, requests, |sampler, request| {
        let reading = sampler.read(
            Reader::LIVE_READINGS,
            &Sampling {
                request: &request,
                stopped,
            },
        );
        if !request.expired() {
            let _ = request.reply.send(reading.celsius);
        }
    });
}

enum State {
    /// No source, Stop, or a worker that could not start or has ended.
    Absent,
    /// The source, handed to the worker by the first request.
    Idle(Factory),
    Running(SyncSender<Request>),
}

/// The installed read source's GPU temperature worker.
pub(super) struct Host {
    state: RefCell<State>,
    /// Set by Stop; the worker checks it at each step of a sample.
    stopped: Arc<AtomicBool>,
}

/// A requested sample, published only if it arrives in time. The CPU
/// temperature worker's samples are awaited the same way
/// (`cpu_temperature`).
pub(super) struct Pending {
    reply: oneshot::Receiver<Option<i32>>,
    until: tokio::time::Instant,
}

impl Pending {
    /// A sample answered on `reply` for a request whose time ends at `until`.
    pub(super) fn new(reply: oneshot::Receiver<Option<i32>>, until: tokio::time::Instant) -> Self {
        Self { reply, until }
    }

    /// The temperature to publish, asked for once the observation's reading
    /// has arrived: None when the sample read none or did not arrive within
    /// `AFTER_READING`, or by its deadline. Dropping the reply cancels the
    /// sample.
    pub(super) async fn temperature(self) -> Option<i32> {
        let until = self.until.min(tokio::time::Instant::now() + AFTER_READING);
        tokio::time::timeout_at(until, self.reply)
            .await
            .ok()?
            .ok()
            .flatten()
            .filter(|celsius| PUBLISHED.contains(celsius))
    }
}

impl Host {
    /// No source: no sample is ever taken.
    pub(super) fn none() -> Self {
        Self::with_state(State::Absent)
    }

    pub(super) fn new(factory: Factory) -> Self {
        Self::with_state(State::Idle(factory))
    }

    fn with_state(state: State) -> Self {
        Self {
            state: RefCell::new(state),
            stopped: Arc::default(),
        }
    }

    /// A sample for an observation that publishes by `deadline`, or None
    /// without a source, while a sample still runs, or without time for one.
    /// The first request starts the worker.
    pub(super) fn request(&self, deadline: tokio::time::Instant) -> Option<Pending> {
        let until = deadline.checked_sub(RESERVE)?;
        if until <= tokio::time::Instant::now() {
            return None;
        }
        let mut state = self.state.borrow_mut();
        if let State::Idle(_) = &*state
            && let State::Idle(factory) = std::mem::replace(&mut *state, State::Absent)
        {
            *state = Self::start(factory, self.stopped.clone());
        }
        let State::Running(requests) = &*state else {
            return None;
        };
        let (reply, receiver) = oneshot::channel();
        match requests.try_send(Request {
            reply,
            until: until.into_std(),
        }) {
            Ok(()) => Some(Pending::new(receiver, until)),
            Err(TrySendError::Full(_)) => None,
            Err(TrySendError::Disconnected(_)) => {
                *state = State::Absent;
                None
            }
        }
    }

    /// Stops the worker without waiting for it: a running sample makes no
    /// further call after the one it is in, a waiting request is skipped,
    /// and the worker ends the session and exits.
    pub(super) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        *self.state.borrow_mut() = State::Absent;
    }

    fn start(factory: Factory, stopped: Arc<AtomicBool>) -> State {
        // One request may wait while a sample runs; any other is refused.
        let (requests, receiver) = sync_channel(1);
        match thread::Builder::new()
            .name("gpu-temperature".into())
            .spawn(move || run(factory, &receiver, &stopped))
        {
            Ok(_) => State::Running(requests),
            Err(_) => State::Absent,
        }
    }
}

#[cfg(test)]
#[path = "gpu_temperature_tests.rs"]
mod tests;
