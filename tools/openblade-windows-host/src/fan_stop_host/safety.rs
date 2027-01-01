//! Managed `So6120ServiceSafetySampler`'s worker over the domain's
//! `SafetySampler` (`OpenBlade.FanStop.Guardian/So6120ServiceSafetySampler.cs`).
//!
//! Two threads serve one activation. The **reader** owns the temperature
//! source and the volatile-admission readers and performs each cycle's
//! observation: volatile admission, then, when admitted, the temperature
//! read (managed's `Task.Run`, 152-163). The **worker** starts each cycle
//! on the owner's clock, waits for its observation for at most the maximum
//! sample age or until the sampler stops, completes it through the domain,
//! and paces the next cycle start-to-start (managed `RunAsync`, 140-219).
//! The owner's thread only reads and ends the published proof; it never
//! reads a sensor and never waits for a native read.
//!
//! A cycle that outlives its bound ends Stop as a safety condition. Its
//! read is then cancelled and the worker waits for it to really return
//! before anything else happens: a read is never retried, never run
//! concurrently with another, and its source is dropped only after the
//! worker's last read has returned (managed 197-204). A cycle whose whole
//! age at completion exceeds the bound is reported deadline-cancelled, so
//! the domain refuses it; an admitted reading that is incomplete or stale
//! is the domain thermal policy's to refuse (`thermal::Sample`). The
//! source's own readers report a value they cannot vouch for as `None`.

use super::super::fan_stop_owner::{
    Clock, Safety, SafetyBinding, VolatileSources, observe_volatile_admission,
};
use openblade_domain::fan_stop::sampler::{
    self, CycleObservation, MAXIMUM_SAMPLE_AGE, Reading, SafetySampler, SafetySnapshot,
    VolatileAdmission,
};
use openblade_domain::fan_stop::{EndReason, FanStopSettings};
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

/// Managed `Acquire`'s bound on the CPU reader's preparation.
pub(crate) const PREPARATION: Duration = Duration::from_secs(10);
/// How often a waiting preparation looks at the caller's stop request,
/// which managed's cancellation token delivers at once.
const STOP_POLL: Duration = Duration::from_millis(50);
/// Managed `MaximumSampleAge` in real time, for the waits the owner's
/// clock cannot interrupt.
const MAXIMUM_AGE: Duration = ticks(MAXIMUM_SAMPLE_AGE);
/// The exception type a failed volatile read raises in managed
/// (`So6120WindowsSupervisedMetadata.CaptureServiceVolatile`).
const READ_FAILURE: &str = "Win32Exception";

const fn ticks(ticks: i64) -> Duration {
    Duration::from_nanos(ticks.unsigned_abs() * 100)
}

/// Managed `IFanTemperatureSource` for one activation. Its reads run on the
/// sampler's reader thread, one at a time.
pub trait TemperatureSource: Send + 'static {
    /// Managed `PrepareAsync`: whether the CPU reader is ready. `Err` names
    /// the failure, as managed names the exception type.
    fn prepare(&mut self) -> Result<bool, String>;
    /// Managed `ReadAsync`, or `ReadForFanStopAsync` for the Custom end
    /// mode. `cancel` is set once the cycle's bound has passed or the
    /// sampler stops; a reading it can no longer vouch for is `None`.
    /// `Err` names a failure, which ends Stop as a safety condition. The
    /// flag is this cycle's own, shared so that a source reading on threads
    /// of its own can hand it to them.
    fn read(&mut self, for_fan_stop: bool, cancel: &Arc<AtomicBool>) -> Result<Reading, String>;
}

/// One cycle's observation, before its completion stamp.
struct Observation {
    admission: VolatileAdmission,
    temperature_started: i64,
    reading: Reading,
}

enum Job {
    Prepare,
    Observe { cancel: Arc<AtomicBool> },
}

enum Reply {
    Prepared(Result<bool, String>),
    Observed(Result<Observation, String>),
}

struct State {
    sampler: SafetySampler,
    /// The reader's answer to the outstanding job.
    reply: Option<Reply>,
    /// Managed `initial`: the first cycle finished, or the worker ended.
    initial: bool,
    /// Managed `ownedInitial`: the first owned cycle finished, Stop ended,
    /// or the worker ended.
    owned_initial: bool,
    /// Managed `wake`: begin the next cycle without waiting.
    wake: bool,
    /// Managed `stop`: the sampler was stopped.
    stopped: bool,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic on either thread leaves the sampler as it was: every
        // later proof is read through the domain's own rules.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until `done` holds or `timeout` has passed; whether it holds.
    fn wait_for<'a>(
        &'a self,
        mut state: MutexGuard<'a, State>,
        timeout: Option<Duration>,
        mut done: impl FnMut(&State) -> bool,
    ) -> (MutexGuard<'a, State>, bool) {
        let until = timeout.map(|timeout| Instant::now() + timeout);
        while !done(&state) {
            state = match until {
                None => self
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(until) => {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return (state, false);
                    }
                    self.changed
                        .wait_timeout(state, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
        (state, true)
    }

    fn publish(&self, state: MutexGuard<'_, State>) {
        drop(state);
        self.changed.notify_all();
    }
}

/// The running sampler of one activation ([`Safety`]).
pub struct SamplerWorker<C: Clock> {
    shared: Arc<Shared>,
    clock: C,
}

impl<C: Clock + Send + 'static> SamplerWorker<C> {
    /// Managed `Acquire`'s preparation, then the sampler: prepares `source`
    /// on the reader thread within `PREPARATION` (10 s) or until
    /// `stop_requested`, the caller's stop that managed passes as the
    /// preparation's cancellation token, and, once it is ready, starts the
    /// worker. `Err` is the preparation outcome as managed reports it: its
    /// exception's type with whether the caller had asked to stop, or
    /// `NotReady`. A stop requested before the preparation prepares nothing;
    /// a preparation still running is left to finish on its own thread, and
    /// no cycle ever starts.
    ///
    /// Settings the thermal policy refuses and a thread that cannot start
    /// are reported in the same form. Managed raises the first from the
    /// sampler's constructor, after the preparation and outside its refusal;
    /// it cannot occur here or there, since the owner refuses malformed
    /// settings before it acquires anything (`So6120ServiceDutyPlatform.cs`
    /// 81, `fan_stop_owner::stop`). Managed has no counterpart of the
    /// second.
    pub fn start<T, V>(
        settings: FanStopSettings,
        binding: SafetyBinding,
        clock: C,
        source: T,
        sources: V,
        stop_requested: &dyn Fn() -> bool,
    ) -> Result<Self, String>
    where
        T: TemperatureSource,
        V: VolatileSources + Send + 'static,
    {
        let sampler = SafetySampler::new(settings)
            .ok_or_else(|| failed("ArgumentException", stop_requested()))?;
        // Managed `WaitAsync` and `PrepareAsync` both refuse a token that is
        // already cancelled, before any reader work.
        if stop_requested() {
            return Err(failed(CANCELED, true));
        }
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                sampler,
                reply: None,
                initial: false,
                owned_initial: false,
                wake: false,
                stopped: false,
            }),
            changed: Condvar::new(),
        });
        let (jobs, received) = mpsc::channel();
        let reader = Reader {
            shared: shared.clone(),
            clock: clock.clone(),
            binding,
            for_fan_stop: settings.custom(),
            source,
            sources,
        };
        std::thread::Builder::new()
            .name("fan-stop-sampler-reader".into())
            .spawn(move || reader.run(&received))
            .map_err(|_| failed("ThreadStartException", stop_requested()))?;
        // The reader ends when the job channel closes; a refused
        // preparation drops it here.
        let _ = jobs.send(Job::Prepare);
        match await_preparation(&shared, stop_requested) {
            Ok(true) => {}
            Ok(false) => return Err("NotReady".into()),
            Err(exception) => return Err(failed(&exception, stop_requested())),
        }
        let worker = Worker {
            shared: shared.clone(),
            clock: clock.clone(),
            jobs,
        };
        std::thread::Builder::new()
            .name("fan-stop-sampler".into())
            .spawn(move || worker.run())
            .map_err(|_| failed("ThreadStartException", stop_requested()))?;
        Ok(Self { shared, clock })
    }

    fn read_fresh_locked(&self, mut state: MutexGuard<'_, State>) -> SafetySnapshot {
        state.sampler.read_fresh(self.clock.now())
    }
}

impl<C: Clock> Drop for SamplerWorker<C> {
    fn drop(&mut self) {
        stop(&self.shared);
    }
}

/// What managed's cancelled `WaitAsync` raises.
const CANCELED: &str = "TaskCanceledException";

/// Managed's preparation refusal for an exception: its type, and whether
/// the caller had asked to stop (`canceled={token.IsCancellationRequested}`).
fn failed(exception: &str, stop_requested: bool) -> String {
    let canceled = if stop_requested { "True" } else { "False" };
    format!("{exception}; canceled={canceled}")
}

/// Waits for the reader's answer to the preparation, for at most
/// `PREPARATION` and only until the caller asks to stop: whether the source
/// is ready, or the exception managed's wait raises.
fn await_preparation(shared: &Shared, stop_requested: &dyn Fn() -> bool) -> Result<bool, String> {
    let until = Instant::now() + PREPARATION;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let (mut state, answered) =
            shared.wait_for(shared.lock(), Some(left.min(STOP_POLL)), |state| {
                state.reply.is_some()
            });
        if answered {
            return match state.reply.take() {
                Some(Reply::Prepared(prepared)) => prepared,
                _ => Err("InvalidOperationException".into()),
            };
        }
        drop(state);
        if stop_requested() {
            return Err(CANCELED.into());
        }
        if left.is_zero() {
            return Err("TimeoutException".into());
        }
    }
}

fn stop(shared: &Shared) {
    let mut state = shared.lock();
    state.sampler.dispose();
    state.stopped = true;
    shared.publish(state);
}

impl<C: Clock + Send + 'static> Safety for SamplerWorker<C> {
    fn wait_initial(&mut self) -> SafetySnapshot {
        let (mut state, finished) =
            self.shared
                .wait_for(self.shared.lock(), Some(MAXIMUM_AGE), |state| state.initial);
        if !finished {
            state.sampler.end(
                EndReason::SafetyCondition,
                sampler::detail::INITIAL_UNBOUNDED,
            );
        }
        self.read_fresh_locked(state)
    }

    fn begin_owned_stop(&mut self) -> SafetySnapshot {
        let mut state = self.shared.lock();
        if state.stopped {
            return self.read_fresh_locked(state);
        }
        state.sampler.begin_owned_stop();
        state.wake = true;
        self.shared.changed.notify_all();
        // An entry cycle in flight stays an entry cycle; the handoff waits,
        // bounded, for the first owned one.
        let (mut state, finished) = self
            .shared
            .wait_for(state, Some(MAXIMUM_AGE), |state| state.owned_initial);
        if !finished {
            state
                .sampler
                .end(EndReason::SafetyCondition, sampler::detail::OWNED_UNBOUNDED);
        }
        self.read_fresh_locked(state)
    }

    fn read_fresh(&mut self) -> SafetySnapshot {
        self.read_fresh_locked(self.shared.lock())
    }

    fn current(&self) -> SafetySnapshot {
        self.shared.lock().sampler.current().clone()
    }

    fn end(&mut self, reason: EndReason, detail: &str) {
        self.shared.lock().sampler.end(reason, detail);
    }

    fn stop(&mut self) {
        stop(&self.shared);
    }
}

/// The reader thread: one job at a time, answered through the shared state.
struct Reader<C, T, V> {
    shared: Arc<Shared>,
    clock: C,
    binding: SafetyBinding,
    for_fan_stop: bool,
    source: T,
    sources: V,
}

impl<C: Clock, T: TemperatureSource, V: VolatileSources> Reader<C, T, V> {
    fn run(mut self, jobs: &mpsc::Receiver<Job>) {
        while let Ok(job) = jobs.recv() {
            let reply = match job {
                Job::Prepare => Reply::Prepared(self.source.prepare()),
                Job::Observe { cancel } => Reply::Observed(self.observe(&cancel)),
            };
            let mut state = self.shared.lock();
            state.reply = Some(reply);
            self.shared.publish(state);
        }
        // The source is dropped here, after its last read returned.
    }

    fn observe(&mut self, cancel: &Arc<AtomicBool>) -> Result<Observation, String> {
        let admission = observe_volatile_admission(&self.clock, &mut self.sources, self.binding)
            .map_err(|_| READ_FAILURE.to_owned())?;
        let temperature_started = self.clock.now();
        let reading = if admission.admitted {
            self.source.read(self.for_fan_stop, cancel)?
        } else {
            Reading::default()
        };
        Ok(Observation {
            admission,
            temperature_started,
            reading,
        })
    }
}

/// The worker thread: managed `RunAsync`.
struct Worker<C> {
    shared: Arc<Shared>,
    clock: C,
    jobs: mpsc::Sender<Job>,
}

impl<C: Clock> Worker<C> {
    fn run(self) {
        while self.cycle() {}
        let mut state = self.shared.lock();
        state.initial = true;
        state.owned_initial = true;
        self.shared.publish(state);
        // Dropping the job channel ends the reader, which drops the source.
    }

    /// One cycle and the wait after it; whether another may follow.
    fn cycle(&self) -> bool {
        let Some(cycle) = self.shared.lock().sampler.begin_cycle(self.clock.now()) else {
            return false;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        if self
            .jobs
            .send(Job::Observe {
                cancel: cancel.clone(),
            })
            .is_err()
        {
            let mut state = self.shared.lock();
            state.sampler.fail_cycle("ObjectDisposedException");
            return false;
        }
        let (mut state, _) = self
            .shared
            .wait_for(self.shared.lock(), Some(MAXIMUM_AGE), |state| {
                state.reply.is_some() || state.stopped
            });
        match state.reply.take() {
            Some(Reply::Observed(Ok(observation))) => {
                let completed = self.clock.now();
                let deadline_canceled =
                    state.stopped || completed - cycle.started > MAXIMUM_SAMPLE_AGE;
                state.sampler.complete(
                    cycle,
                    CycleObservation {
                        admission: observation.admission,
                        temperature_started: observation.temperature_started,
                        reading: observation.reading,
                        completed,
                        deadline_canceled,
                    },
                );
            }
            // A stopping sampler records nothing (`fail_cycle` checks).
            Some(Reply::Observed(Err(error))) => state.sampler.fail_cycle(&error),
            Some(Reply::Prepared(_)) => state.sampler.fail_cycle("InvalidOperationException"),
            None => {
                if !state.stopped {
                    state.sampler.fail_cycle("TimeoutException");
                }
                // The read is outstanding: cancel it, then keep its source
                // until it really returns. It is never retried.
                cancel.store(true, Ordering::Release);
                state = self
                    .shared
                    .wait_for(state, None, |state| state.reply.is_some())
                    .0;
                state.reply = None;
            }
        }
        state.initial = true;
        let ended = state.sampler.current().end_reason != EndReason::None;
        if cycle.for_owned_stop || ended {
            state.owned_initial = true;
        }
        let delay = state.sampler.next_delay(cycle, self.clock.now());
        self.shared.changed.notify_all();
        let Some(delay) = delay else {
            return false;
        };
        // Start-to-start pacing; an owned-Stop handoff or a stop wakes it.
        let (mut state, _) = self.shared.wait_for(state, Some(ticks(delay)), |state| {
            state.wake || state.stopped
        });
        state.wake = false;
        !state.stopped
    }
}
