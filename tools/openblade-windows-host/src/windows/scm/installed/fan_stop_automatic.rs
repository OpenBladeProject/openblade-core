//! Automatic Stop: managed `MaintainAutomaticFanStopAsync`
//! (`ServiceControlRuntime.FanStopAutomation.cs` 195-259) as one run of the
//! monitor the readiness Fan Stop loop starts every [`MONITOR_INTERVAL`]
//! (`Runtime::automatic_fan_stop`).
//!
//! A run checks managed's preconditions for the pair whose armed
//! eligibility it waits on, samples both temperatures
//! (`ReadSource::fan_stop_temperatures`), and advances the cool timer
//! (`CoolTimer::observe`) under the operation gate. Once the samples have
//! stayed cool for the saved interval it reads the device under that gate
//! (`Runtime::fan_stop_entry_admission`) and enters the guardian Stop a Stop
//! request would, with an [`Automatic`] context whose callbacks also require
//! the eligibility the run read. A refused precondition, a sample the
//! workers refuse or that comes back late, and anything that changed across
//! the sample reset the timer without pausing; an attempt that does not
//! apply, or is dropped, pauses with `AttemptFailed`, so it is never
//! retried.
//!
//! # Deviations
//!
//! - The sample runs outside the operation gate and the decision waits for
//!   it at most [`DECISION_WAIT`], within the sample's maximum age, where
//!   managed's whole pass holds it: a sample of up to two seconds under the
//!   gate would hold every request. A gate held longer skips the decision,
//!   as a skipped managed pass would, and the next sample's gap rule judges
//!   the interval. The eligibility, the timer and the session are checked
//!   again after the sample, as managed checks them.
//! - A run's session check reuses the owner's last full capture while the
//!   lifecycle epoch it was taken at is current and the status names no
//!   potential controller ([`Monitor::kept`]); a full capture scans every
//!   process and service (Q8: about 11 ms for the process half alone), and
//!   every session and power event moves the epoch. The entry at Due takes
//!   a full capture.
//! - One entry reading at Due serves the controller's admission, where
//!   managed's pass and its `SetModeAsync` each read: both run under one
//!   gate hold, so nothing can write between them.
//! - An entry the reading at Due does not admit or complete resets the
//!   interval without pausing, where managed's `SetModeAsync` refusal
//!   pauses `AttemptFailed`: the per-run supply check reads a class up to
//!   `MAXIMUM_AGE` old, where managed's pass would have reset the timer
//!   before Due.
//! - A stronger adapter the reading at Due finds pauses `PowerChanged`
//!   through the power boundary, before anything is dispatched; managed's
//!   refused `SetModeAsync` pauses an eligibility its classification has
//!   already paused, which keeps `PowerChanged`.
//! - A confirmation in progress also ends when the eligibility moves
//!   (`Automatic::continuation_admitted`), where managed's continuation
//!   checks the owned admission alone: a ManualAuto or any other boundary
//!   returns the fans to Auto at once rather than after the confirmation.
use super::*;
use openblade_domain::fan_stop::{
    FanStopSettings, TICKS_PER_SECOND,
    automatic::{Acquisition, Tick},
    eligibility::Eligibility,
    sampler::{MAXIMUM_SAMPLE_AGE, Reading},
};

/// Managed's automatic monitor cadence: one run at most per second, started
/// only on a maintenance interval tick.
pub(in super::super::super::super) const MONITOR_INTERVAL: Duration = Duration::from_secs(1);
/// What the entry reading at Due may take (Q7), as a request's deadline
/// bounds its own; the owner's confirmation then has its own budget.
const ENTRY_BUDGET: Duration = Duration::from_secs(5);
/// What a run's decision waits for the operation gate: a stream frame's
/// `FRAME_BUDGET` (`lighting_stream.rs`), the longest a frame holds it. A
/// brightness step holds it for one usage write. Both recur at a cadence
/// the one-second monitor interval is a multiple of, so in the worst case
/// a decision that skipped one can meet it again a second later, and two
/// skipped decisions restart the interval (the gap rule): an animated
/// effect can delay the entry. A longer holder, a request through its
/// confirmation, still skips the decision.
const DECISION_WAIT: Duration = Duration::from_millis(500);

/// A temperature sample the monitor awaits: `None` when its workers did
/// not answer within managed's `MaximumSampleAge`.
pub(in super::super::super::super) type Sample = Pin<Box<dyn Future<Output = Option<Reading>>>>;

/// Where a run's samples and its clock come from: the reader's temperature
/// workers and the runtime's monotonic clock, or a test's script.
pub(in super::super::super::super) trait Temperatures {
    /// The monitor's clock, in 100 ns ticks of one monotonic source.
    fn now(&self) -> i64;
    /// One sample begun now, or `None`, with nothing queued, when its
    /// workers refuse it.
    fn sample(&self) -> Option<Sample>;
}

/// The reader's own temperature workers (managed `ReadForFanStopAsync`).
struct Workers<'a> {
    reader: &'a ReadSource,
    origin: Instant,
}

impl Temperatures for Workers<'_> {
    fn now(&self) -> i64 {
        ticks(Instant::now().saturating_duration_since(self.origin))
    }

    fn sample(&self) -> Option<Sample> {
        let sample = self.reader.fan_stop_temperatures(Instant::now())?;
        Some(Box::pin(sample))
    }
}

/// `elapsed` in 100 ns ticks; a span too long for them saturates.
fn ticks(elapsed: Duration) -> i64 {
    let per_tick = 1_000_000_000 / u128::try_from(TICKS_PER_SECOND).unwrap_or(1);
    i64::try_from(elapsed.as_nanos() / per_tick).unwrap_or(i64::MAX)
}

/// `ticks` 100 ns ticks as a span; none when negative.
fn span(ticks: i64) -> Duration {
    Duration::from_nanos(u64::try_from(ticks).unwrap_or(0).saturating_mul(100))
}

/// The owner pair's last full capture, and the lifecycle epoch it was taken
/// at (Q8).
struct Kept {
    pair: (String, u32),
    epoch: u64,
    storage: Arc<Storage>,
    fresh: Arc<dyn Fresh>,
}

/// The monitor's state on the Service: its clock's origin and the capture
/// a run's session check may reuse. The cool timer is the eligibility's,
/// in [`Automation`](super::super::Automation).
pub(super) struct Monitor {
    origin: Instant,
    kept: RefCell<Option<Kept>>,
    #[cfg(test)]
    scripted: RefCell<Option<Rc<dyn Temperatures>>>,
}

impl Default for Monitor {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            kept: RefCell::default(),
            #[cfg(test)]
            scripted: RefCell::default(),
        }
    }
}

impl Monitor {
    fn temperatures<'a>(&self, reader: &'a ReadSource) -> Rc<dyn Temperatures + 'a> {
        #[cfg(test)]
        if let Some(scripted) = self.scripted.borrow().clone() {
            return scripted;
        }
        Rc::new(Workers {
            reader,
            origin: self.origin,
        })
    }

    /// The capture kept for `pair` at the lifecycle `epoch`, if it is still
    /// that one's.
    fn kept(&self, pair: (&str, u32), epoch: u64) -> Option<PairCapture> {
        self.kept
            .borrow()
            .as_ref()
            .filter(|kept| (kept.pair.0.as_str(), kept.pair.1) == pair && kept.epoch == epoch)
            .map(|kept| (kept.storage.clone(), kept.fresh.clone()))
    }

    fn keep(&self, kept: Option<Kept>) {
        *self.kept.borrow_mut() = kept;
    }
}

/// What a run's preconditions admitted.
struct Admitted {
    /// The pair whose armed eligibility the run waits on.
    pair: (String, u32),
    /// The eligibility as the run read it, compared whole afterwards.
    eligibility: Eligibility,
    /// How many times the timer had been reset by a site that keeps the
    /// generation: a reset across the sample voids it.
    resets: u64,
    settings: FanStopSettings,
}

/// The monitor's context for the Stop it enters: the owner pair's capture,
/// the admission read at Due under the same gate hold, and the eligibility
/// every callback requires unchanged (managed's `ReferenceEquals` lambdas).
struct Automatic<'a> {
    service: &'a Service,
    captured: Captured<'a>,
    admission: Admission,
    eligibility: Eligibility,
    status: &'a Snapshot,
}

impl Automatic<'_> {
    fn unchanged(&self) -> bool {
        self.captured.runtime.fan_stop.borrow().eligibility() == self.eligibility
    }

    fn ended(&self) -> bool {
        self.service.continuity.ended()
    }
}

impl Context for Automatic<'_> {
    fn has_evidence(&self) -> bool {
        self.service.hold.evident()
    }

    /// The reading taken at Due: the operation gate has been held since, so
    /// nothing could write in between.
    fn admission(&self) -> Pin<Box<dyn Future<Output = io::Result<Admission>> + '_>> {
        Box::pin(std::future::ready(Ok(self.admission)))
    }

    fn command_admitted(&self) -> bool {
        self.captured.admitted()
    }

    fn request_admitted(&self) -> bool {
        self.unchanged() && self.captured.admitted()
    }

    fn stop_entry_admitted(&self) -> bool {
        self.unchanged() && self.captured.admitted() && !self.ended()
    }

    fn continuation_admitted(&self) -> bool {
        self.unchanged() && self.captured.admitted() && !self.ended()
    }

    fn normal_fan_control(&self) -> Option<serde_json::Value> {
        self.status.desired_fan_control()
    }

    fn leased(&self) {
        self.service.publish_continuity(|| self.captured.admitted());
    }
}

/// Managed's `catch` around the automatic `SetModeAsync`: a run dropped
/// while it enters pauses `AttemptFailed`, as one that returns refused does.
struct Attempt<'a> {
    runtime: &'a Runtime,
    settled: bool,
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if !self.settled {
            self.runtime
                .fan_stop_boundary(eligibility::Boundary::AttemptFailed);
        }
    }
}

impl Runtime {
    /// One run of the automatic Stop monitor (managed
    /// `MaintainAutomaticFanStopAsync`) over `status`, the latest
    /// publication. True when the published status changed. Only fatal
    /// admission evidence is an error.
    pub(in super::super::super::super) async fn automatic_fan_stop(
        &self,
        mailbox: &MailboxSource,
        status: &Snapshot,
    ) -> io::Result<bool> {
        let (Some(service), MailboxSource::Reader(reader)) = (self.fan_stop_service(), mailbox)
        else {
            return Ok(false);
        };
        verify_retained_failure(&self.fatal)?;
        if service.guardian.view().requires_recovery {
            let changed = self.fan_stop_boundary(eligibility::Boundary::Safety);
            self.fan_stop.borrow_mut().reset_timer();
            return Ok(changed);
        }
        let Some(admitted) = self.monitor_admission(service, reader, status)? else {
            self.fan_stop.borrow_mut().reset_timer();
            return Ok(false);
        };
        let temperatures = service.monitor.temperatures(reader);
        let started = temperatures.now();
        let Some(sample) = temperatures.sample() else {
            self.fan_stop.borrow_mut().reset_timer();
            return Ok(false);
        };
        let reading = sample.await;
        // The decision waits briefly for the gate, never past the sample's
        // maximum age, and the sample's completion is stamped once the gate
        // is held: nothing awaits from there to the decision, so its age is
        // judged at the time it is decided on.
        let age = temperatures.now().saturating_sub(started);
        let wait = DECISION_WAIT.min(span(MAXIMUM_SAMPLE_AGE.saturating_sub(age)));
        let Ok(_serial) = tokio::time::timeout(wait, self.gate.lock()).await else {
            return Ok(false);
        };
        let completed = temperatures.now();
        if !self.still_admitted(service, reader, status, &admitted)? {
            self.fan_stop.borrow_mut().reset_timer();
            return Ok(false);
        }
        let acquisition = Acquisition {
            reading: reading.unwrap_or_default(),
            started,
            completed,
            canceled: reading.is_none(),
        };
        let tick = self
            .fan_stop
            .borrow_mut()
            .observe_sample(&admitted.settings, &acquisition);
        if tick != Tick::Due {
            return Ok(false);
        }
        self.enter_automatic_fan_stop(service, reader, status, admitted)
            .await
    }

    /// Managed's preconditions (`MaintainAutomaticFanStopAsync` 199-212) for
    /// the pair whose armed eligibility the monitor waits on: nothing owned
    /// or blocking the thermal writers, the pair's session, its saved
    /// settings enabled, the transaction resolved, and the Stop its status
    /// projects (`fan_stop_can_stop`: the device's Fan Stop evidence, a
    /// Balanced or unread preset and a fresh USB-C class).
    fn monitor_admission(
        &self,
        service: &Service,
        reader: &ReadSource,
        status: &Snapshot,
    ) -> io::Result<Option<Admitted>> {
        let (pair, eligibility, resets) = {
            let automation = self.fan_stop.borrow();
            let Some(pair) = automation.armed_owner() else {
                return Ok(None);
            };
            (pair, automation.eligibility(), automation.timer_resets())
        };
        // Nothing owned or blocking the thermal writers is `fan_stop_can_stop`'s
        // (`Service::stop_possible`); it is checked last, as it needs the
        // capture.
        let Some((storage, fresh)) = self.monitor_session(service, reader, &pair, status)? else {
            return Ok(None);
        };
        let Ok(settings) = storage.fan_stop_settings() else {
            return Ok(None);
        };
        let admitted = settings.automatic_enabled
            && self.fan_stop_transaction_resolved(service, reader, Some(&storage))
            && self.fan_stop_can_stop(status, &storage, fresh.as_ref());
        Ok(admitted.then_some(Admitted {
            pair,
            eligibility,
            resets,
            settings,
        }))
    }

    /// Managed's recheck after the sample (224-226): the eligibility and
    /// the timer as the run read them, nothing owned or fenced since, and
    /// the pair's session still admitted.
    fn still_admitted(
        &self,
        service: &Service,
        reader: &ReadSource,
        status: &Snapshot,
        admitted: &Admitted,
    ) -> io::Result<bool> {
        let unchanged = {
            let automation = self.fan_stop.borrow();
            automation.eligibility() == admitted.eligibility
                && automation.timer_resets() == admitted.resets
        };
        let view = service.view();
        Ok(unchanged
            && !view.requires_recovery
            && !view.blocks_ordinary_thermal_writes()
            && self
                .monitor_session(service, reader, &admitted.pair, status)?
                .is_some())
    }

    /// The owner pair's session for a run: its write capture authorizes now
    /// (the console session and its user, no competing controller, known AC,
    /// outside low power), the status names no potential controller, and the
    /// Service is not ending. A full capture is kept for the lifecycle epoch
    /// it was taken at, and answers later runs while that epoch is current
    /// (Q8); without an epoch every run takes one.
    fn monitor_session(
        &self,
        service: &Service,
        reader: &ReadSource,
        (sid, session): &(String, u32),
        status: &Snapshot,
    ) -> io::Result<Option<PairCapture>> {
        if status.names_potential_controllers() || service.continuity.ended() {
            return Ok(None);
        }
        let pair = (sid.as_str(), *session);
        let epoch = self.admission_epoch();
        if let Some(epoch) = epoch
            && let Some(kept) = service.monitor.kept(pair, epoch)
        {
            return Ok(Some(kept));
        }
        service.monitor.keep(None);
        let captured = Captured::new(self, reader, Some(pair)).capture()?;
        // An event during the capture moves the epoch, so the next run
        // captures again.
        if let (Some(epoch), Some((storage, fresh))) = (epoch, &captured) {
            service.monitor.keep(Some(Kept {
                pair: (sid.clone(), *session),
                epoch,
                storage: storage.clone(),
                fresh: fresh.clone(),
            }));
        }
        Ok(captured)
    }

    /// Managed's entry once the interval is due (247-258), under the gate
    /// the run holds: a full capture, the entry reading (Q7's
    /// [`ENTRY_BUDGET`]), then the guardian Stop. An entry the reading does
    /// not admit or complete, or a boundary it raised, resets the interval
    /// (already reset at Due) without pausing; a Stop that does not apply
    /// pauses `AttemptFailed`.
    async fn enter_automatic_fan_stop(
        &self,
        service: &Service,
        reader: &ReadSource,
        status: &Snapshot,
        admitted: Admitted,
    ) -> io::Result<bool> {
        let Admitted {
            pair,
            eligibility,
            settings,
            ..
        } = admitted;
        let captured = Captured::new(self, reader, Some((pair.0.as_str(), pair.1)));
        let Some(entry) = captured.capture()? else {
            return Ok(false);
        };
        let deadline = Instant::now() + ENTRY_BUDGET;
        // A reading that does not complete refuses the entry, as it refuses
        // a request, without a pause. Only fatal evidence ends the run.
        let admission = match self
            .fan_stop_entry_admission(service, reader, true, Some(&entry), status, deadline)
            .await
        {
            Ok(admission) => Some(admission),
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => {
                verify_retained_failure(&self.fatal)?;
                None
            }
        };
        // A stronger adapter the reading found, or a boundary raised while
        // it ran, has paused the eligibility.
        let current = self.fan_stop.borrow().eligibility();
        let changed =
            (current.mode(), current.reason()) != (eligibility.mode(), eligibility.reason());
        let Some(admission) = admission else {
            return Ok(changed);
        };
        if current != eligibility || !admission.transaction_resolved || !admission.can_stop() {
            return Ok(changed);
        }
        if !service.guardian.configure_settings(settings) {
            return Ok(self.fan_stop_boundary(eligibility::Boundary::AttemptFailed) | changed);
        }
        *service.owner.borrow_mut() = Some(pair.clone());
        let context = Automatic {
            service,
            captured,
            admission,
            eligibility,
            status,
        };
        let mut attempt = Attempt {
            runtime: self,
            settled: false,
        };
        let reply = service.guardian.set_mode(true, &context).await;
        attempt.settled = true;
        service.publish_continuity(|| context.captured.admitted());
        let mut changed = self.publish_fan_stop(service) | changed;
        if !reply.is_applied() {
            changed |= self.fan_stop_boundary(eligibility::Boundary::AttemptFailed);
        }
        // Fatal evidence the entry found ends the run, as it ends a request.
        verify_retained_failure(&self.fatal)?;
        Ok(changed)
    }
}

#[cfg(test)]
impl Runtime {
    /// Has every later monitor run sample `temperatures` instead of the
    /// reader's workers.
    pub(in super::super::super::super) fn script_fan_stop_temperatures(
        &self,
        temperatures: Rc<dyn Temperatures>,
    ) {
        let service = self.fan_stop_service().expect("a composed guardian");
        *service.monitor.scripted.borrow_mut() = Some(temperatures);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The clock's ticks are managed's 100 ns ones, and saturate.
    #[test]
    fn the_clock_counts_100_ns_ticks() {
        assert_eq!(ticks(Duration::from_secs(1)), TICKS_PER_SECOND);
        assert_eq!(ticks(Duration::from_nanos(250)), 2);
        assert_eq!(ticks(Duration::MAX), i64::MAX);
    }
}
