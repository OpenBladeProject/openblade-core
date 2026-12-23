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
//!
//! The same worker takes the automatic Fan Stop sample
//! (`ReadSource::fan_stop_temperatures`, with
//! `service-fan-stop-guardian-client-v1`): managed's `ReadForFanStopAsync`
//! on the source its live readings use, so the two share one gate, session,
//! dwell and D0 reading, as managed's do. Its request names that reader
//! (`Reader::FAN_STOP`), which reads an idle D0 GPU at once and never renews
//! the session, and it waits for the whole reading, the workload and power
//! flags included, until its own time, the sample's age bound, rather than
//! for an observation's reading. It takes the same place in the worker's
//! queue: when a sample runs and another waits, it gets none. A
//! live-readings request queued behind it waits for it, until
//! `AFTER_READING` past its time, as managed's live read waits on the
//! source's gate (`FanStopSamples`).
pub(super) use crate::gpu_sampler::Factory;
#[cfg(not(test))]
pub(super) use crate::gpu_sampler::windows_sampler;
use crate::gpu_sampler::{Cancellation, Reader, Reading, serve};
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
/// The GPU temperatures the managed v94 codec writes.
const PUBLISHED: std::ops::RangeInclusive<i32> = 0..=115;

struct Request {
    reader: Reader,
    reply: oneshot::Sender<Reading>,
    until: Instant,
    /// A Fan Stop sample's place among those in flight, given up when the
    /// worker drops the request (`FanStopSamples`).
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    _in_flight: Option<InFlight>,
}

impl Request {
    /// Whether the request's time, `RESERVE` before its observation's
    /// deadline or a Fan Stop sample's age bound, has run out.
    fn expired(&self) -> bool {
        Instant::now() >= self.until
    }
}

/// The automatic Fan Stop samples the worker holds, running or waiting, and
/// the latest one's time. A live-readings request queued behind one waits
/// for it (`Pending::temperature`): managed's live read waits on the
/// source's gate for the Fan Stop read ahead of it, and an NVML start for
/// that read (an idle D0 GPU opens a session for every one) outlasts
/// `AFTER_READING`, which would otherwise publish a null temperature.
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[derive(Debug, Default)]
struct FanStopSamples(std::sync::Mutex<(usize, Option<tokio::time::Instant>)>);

#[cfg(feature = "service-fan-stop-guardian-client-v1")]
impl FanStopSamples {
    /// A Fan Stop sample whose time ends at `until` has been queued.
    fn enter(self: &Arc<Self>, until: tokio::time::Instant) -> InFlight {
        if let Ok(mut samples) = self.0.lock() {
            samples.0 += 1;
            samples.1 = Some(samples.1.map_or(until, |latest| latest.max(until)));
        }
        InFlight(self.clone())
    }

    /// When the latest Fan Stop sample the worker holds must end, if any.
    fn until(&self) -> Option<tokio::time::Instant> {
        self.0.lock().ok()?.1
    }
}

/// One Fan Stop sample's place in [`FanStopSamples`].
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[derive(Debug)]
struct InFlight(Arc<FanStopSamples>);

#[cfg(feature = "service-fan-stop-guardian-client-v1")]
impl Drop for InFlight {
    fn drop(&mut self) {
        if let Ok(mut samples) = (self.0).0.lock() {
            samples.0 = samples.0.saturating_sub(1);
            if samples.0 == 0 {
                samples.1 = None;
            }
        }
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

/// The worker: one sample of its request's reader per request (`serve`).
/// Stop cancels a running sample and every waiting request, and a request
/// whose caller went or whose time ran out ends before the workload read. A
/// reply nobody waits for is dropped here, and so is one that ended past its
/// request's time, even before its caller asks for it.
fn run(factory: Factory, requests: &Receiver<Request>, stopped: &AtomicBool) {
    serve(factory, requests, |sampler, request| {
        let reading = sampler.read(
            request.reader,
            &Sampling {
                request: &request,
                stopped,
            },
        );
        if !request.expired() {
            let _ = request.reply.send(reading);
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
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fan_stop: Arc<FanStopSamples>,
}

/// What a temperature worker answers: the CPU reader's temperature, or this
/// worker's whole reading, of which live readings publish the temperature.
pub(super) trait Answer {
    fn celsius(self) -> Option<i32>;
}

impl Answer for Option<i32> {
    fn celsius(self) -> Option<i32> {
        self
    }
}

impl Answer for Reading {
    fn celsius(self) -> Option<i32> {
        self.celsius
    }
}

/// A requested sample, used only if it arrives in time. The CPU
/// temperature worker's samples are awaited the same way
/// (`cpu_temperature`).
pub(super) struct Pending<T = Option<i32>> {
    reply: oneshot::Receiver<T>,
    until: tokio::time::Instant,
    /// The time of the Fan Stop sample this request was queued behind, which
    /// the wait after the reading extends to (`FanStopSamples`).
    behind: Option<tokio::time::Instant>,
}

impl<T> Pending<T> {
    /// A sample answered on `reply` for a request whose time ends at `until`.
    pub(super) fn new(reply: oneshot::Receiver<T>, until: tokio::time::Instant) -> Self {
        Self {
            reply,
            until,
            behind: None,
        }
    }

    /// The whole answer, for the automatic Fan Stop sample: waited for
    /// until the request's own time, or None when the worker answered
    /// nothing by then. Dropping the reply cancels the sample.
    #[cfg(any(
        feature = "service-fan-stop-guardian-client-v1",
        feature = "service-fan-curve-v1",
        feature = "service-cooling-pad-v1"
    ))]
    pub(super) async fn answer(self) -> Option<T> {
        tokio::time::timeout_at(self.until, self.reply)
            .await
            .ok()?
            .ok()
    }
}

impl<T: Answer> Pending<T> {
    /// The temperature to publish, asked for once the observation's reading
    /// has arrived: None when the sample read none or did not arrive within
    /// `AFTER_READING`, or by its deadline. Behind a Fan Stop sample the wait
    /// lasts until `AFTER_READING` after that sample's own time, if that is
    /// later. Dropping the reply cancels the sample.
    pub(super) async fn temperature(self) -> Option<i32> {
        let after = tokio::time::Instant::now() + AFTER_READING;
        let after = self
            .behind
            .map_or(after, |behind| after.max(behind + AFTER_READING));
        let until = self.until.min(after);
        tokio::time::timeout_at(until, self.reply)
            .await
            .ok()?
            .ok()?
            .celsius()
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
            #[cfg(feature = "service-fan-stop-guardian-client-v1")]
            fan_stop: Arc::default(),
        }
    }

    /// A live-readings sample for an observation that publishes by
    /// `deadline`, or None without a source, while a sample runs and another
    /// waits, or without time for one. Queued behind a Fan Stop sample, it
    /// waits for that one (`FanStopSamples`).
    pub(super) fn request(&self, deadline: tokio::time::Instant) -> Option<Pending<Reading>> {
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        let behind = self.fan_stop.until();
        #[cfg_attr(
            not(feature = "service-fan-stop-guardian-client-v1"),
            allow(unused_mut)
        )]
        let mut pending =
            self.request_for(Reader::LIVE_READINGS, deadline.checked_sub(RESERVE)?)?;
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        {
            pending.behind = behind;
        }
        Some(pending)
    }

    /// A sample of `reader` whose time ends at `until`, or None without a
    /// source, while a sample runs and another waits, or once `until` has
    /// passed. The first request starts the worker.
    pub(super) fn request_for(
        &self,
        reader: Reader,
        until: tokio::time::Instant,
    ) -> Option<Pending<Reading>> {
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
        // A refused request gives its place up at once.
        match requests.try_send(Request {
            reader,
            reply,
            until: until.into_std(),
            #[cfg(feature = "service-fan-stop-guardian-client-v1")]
            _in_flight: (reader == Reader::FAN_STOP).then(|| self.fan_stop.enter(until)),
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
