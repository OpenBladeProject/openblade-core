//! ManualCurve maintenance: managed `ServiceFanCurveLoop` and
//! `MaintainFanCurveAsync` (`ServiceControlRuntime.cs` 2996-3268) as one
//! run of the loop the readiness serve loop starts every [`INTERVAL`]
//! (`Runtime::maintain_fan_curve`).
//!
//! A curve is entered by the ordinary fan paths: an explicit ManualCurve
//! request, or a reconciliation of saved ManualCurve intent, writes both fans
//! at the range maximum under the v4 fan record (`fan_history::CURVE_CONTRACT`).
//! A run steps only such an owner's manual fans. It checks managed's
//! preconditions without reading the device, samples both temperatures
//! outside the operation gate (`ReadSource::fan_curve_temperatures`),
//! filters them once (`fan_curve::Filter`) and computes the targets the
//! owner's saved curve gives. Targets equal to the owner's are not
//! rewritten unless the loop reset since its last applied step (managed
//! `ClearLastFanCurveTargets`), so a run admitted again writes once even
//! where its targets equal the record's. Otherwise, under the gate, the step is an ordinary fan write
//! (`Runtime::apply_fan_locked`): a reconciliation of saved intent at the
//! external classes, with every per-write admission, readback and
//! stop-on-ambiguity path, a drift decision that preserves external changes,
//! and this loop's scope (`Guard`). The step computes its own targets from
//! the curve it resolves afresh and writes one target pair, never a state
//! pair (`Plan::curve`).
//!
//! A step that may have been submitted without confirmation halts the loop:
//! nothing is replayed, the store's fence is reconciled read-only as for
//! every writer, and the loop resumes only after another fan write
//! establishes a fresh owner. Until then the status says so (`HALTED`), also
//! once a look has settled the step's row (`fan::settlement`): the fans keep
//! the speeds they have. A refusal with nothing submitted resets the
//! filter, and the next run starts over, as managed's does; until a step
//! applies, the status leads with the reason (`REFUSED`).
//!
//! After each applied step the loop makes the change record short again
//! (`Storage::tidy`), so the next one finds room. A step that still has none is
//! not retried: nothing in the record can be taken out then, so every later one
//! would be refused too, whatever the temperature. The loop then returns the fans to Automatic
//! (`Runtime::hand_back_curve`), runs no step until another fan write
//! establishes an owner, and the status says which of the two the fans run. It
//! does the same where a saved fan change that replaces the curve is refused
//! for that reason (`Runtime::curve_out_of_room`), since no step would follow
//! the curve then. An attempt known to have sent nothing is made again after 1,
//! 2, 5, 10 and then every 30 s, whenever the curve would be admitted; one that
//! may have been submitted never is.
//!
//! On battery that saved change is the unplug's own: the battery profile's
//! fixed speed or Maximum over the held curve. Nothing else would then change
//! the fans for the whole battery session, so the loop hands them back there
//! too and owes the unplug's reconciliation again. With no fans held the record
//! rolls, and the battery setting applies. The Automatic fans in between are
//! there for that roll alone; with room the change is direct.
//!
//! While a step's prereads get no reply, the next steps wait
//! (`step_spacing`): each unanswered request spends one of the process's
//! transaction IDs, which a step every second would use up in minutes. The
//! runs keep sampling meanwhile, so the first step after the device answers
//! again, at most 15 s later, carries the current target or the fail-safe
//! maximum. A silent device could not have taken that write either. A return of
//! the fans does not wait for this: its own intervals end at 30 s, twice as long.
//!
//! # Deviations
//!
//! - Battery runs no curve (`Plan::curve`), and there this loop writes
//!   nothing but the hand-back of a curve without room. Managed's loop hands
//!   owned curve fans back itself when the curve stops being admitted; native
//!   leaves that to the power-source trigger's reconciliation, which applies
//!   the battery profile's fans (`thermal_storage::curve_waits`), and to an
//!   explicit Automatic request or Stop. Until the reconciliation has written, the fans keep their last
//!   curve targets. External power enters the curve again at its maximum.
//! - A run that gets no sample within [`SAMPLE_BUDGET`] writes nothing; once
//!   no sample has arrived for [`STALE_SAMPLE`] the run treats the CPU
//!   temperature as unavailable, which forces the fail-safe maximum.
//!   Managed's source always answers, with missing readings where a sensor
//!   failed.
//! - Managed tries a target whose preread failed once more after 5 s and then
//!   drops its fan ownership (`exactFanControlOwnership`), so its curve stays
//!   stopped until another fan write. Native keeps the owner and tries again
//!   at the waits above, so the curve and its fail-safe come back by
//!   themselves.
//! - Unclassified external power writes nothing: a native reconciliation
//!   applies saved intent only on a classified class, where managed admits
//!   the curve with fresh AC presence.
//! - The halt after an uncertain step ends at any fresh owner this loop
//!   did not make, where managed names an explicit fan action. Besides an
//!   explicit request, that is a reconciliation's curve entry, which happens
//!   only where no running curve matches (`FanPermit::curve_running`): the
//!   saved curve changed, the fans read Automatic, the owner is gone, was
//!   handed back or is another user's, or the drift tracker did not own the
//!   manual fans before the reconciliation's reading, as after a fan change
//!   outside OpenBlade. Either write passes the full admission and needs the
//!   store's fence settled first.
//! - Managed says once that it will not replay the step, and lists the fans as
//!   changed outside OpenBlade until an explicit fan action. Native says it in
//!   every status while the halt holds, and lists no change: the fans run
//!   OpenBlade's own speeds, and a change listed would end the ownership that
//!   the hand-back and the next reconciliation go by.
//! - Managed keeps no durable change record, so no step of its is refused for
//!   room and it hands a curve back only once the curve itself is unavailable
//!   (`NeedsUnavailableOwnedFanHandback`, ServiceControlRuntime.cs 14085): by
//!   capability, power source or performance mode. The hand-back is its own
//!   (`RestoreOwnedAutomaticFansCoreAsync`, 14123), with the saved fan settings
//!   kept. Managed keeps the selector the fans run and applies the saved mode
//!   later; native's carries it, as every other return does, because a mode
//!   chosen over held fans is promised for this moment and nothing later would
//!   apply it. Managed tries again on every run where nothing was sent; native
//!   waits longer each time, and stops while the change record still has room
//!   for the user's own return.
use super::super::fan::{CurveOwner, CurveSample, FanStep, curve_targets};
use super::*;
use crate::installed::readiness::mailbox_read::{
    ReadSource,
    step_spacing::{self, Spacing},
};
use openblade_domain::fan_curve::{Filter, Temperatures};
use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};

/// Managed's `PeriodicTimer(1 s)`.
pub(in super::super::super) const INTERVAL: Duration = Duration::from_secs(1);
/// What a run waits for both temperature workers.
const SAMPLE_BUDGET: Duration = Duration::from_secs(2);
/// No sample for this long reads as an unavailable CPU temperature: the
/// filter's own maximum gap (`fan_curve::MAXIMUM_SAMPLE_GAP_TICKS`).
const STALE_SAMPLE: Duration = Duration::from_secs(10);
/// What a run's write waits for the operation gate, as the automatic Fan
/// Stop monitor's decision does; a gate held longer skips the run.
const DECISION_WAIT: Duration = Duration::from_millis(500);
/// How long after an attempt to hand the fans back that sent nothing the next
/// one starts, in seconds; the last holds from then on.
const HAND_BACK_AGAIN: [u64; 5] = [1, 2, 5, 10, 30];
/// The attempts over a change made outside OpenBlade. Each is refused before
/// its first row, so the space for the user's own return never ends them. This
/// many take some 18 minutes, as long as attempts that leave rows.
const HAND_BACK_OVER_CHANGE: usize = 40;
/// A step's deadline, a reconciliation step's.
const STEP_BUDGET: Duration = crate::service_frame::RECONCILE_BUDGET;
/// The domain of the trigger id each step's journal id derives from.
const REQUEST_DOMAIN: &str = "OpenBlade.FanCurve\n";
/// Managed's fail-safe status messages.
pub(in super::super::super) const CPU_UNAVAILABLE: &str =
    "Manual fan curve is using maximum speed because CPU package temperature is unavailable.";
pub(in super::super::super) const THERMAL_SAFETY: &str =
    "Manual fan curve is using maximum speed for thermal safety.";

/// Managed's sentence for a step whose submission stayed uncertain
/// (`MaintainFanCurveAsync`, ServiceControlRuntime.cs 3220).
pub(in super::super::super) const HALTED: &str = "Automatic fan-curve maintenance will not replay the target write until an explicit fan action establishes fresh ownership.";

/// The status while the fans of a curve without room for its next step are back
/// on Automatic (`Halt::Room`).
pub(in super::super::super) const HANDED_BACK: &str = "The fan curve stopped, and the fans are back on Automatic, because OpenBlade's change record had no space left for the next fan change. Choose your fan setting again to restart it.";
/// The same while the fans are not back and the loop tries again
/// (`Halt::Returning`).
pub(in super::super::super) const HANDING_BACK: &str = "The fan curve stopped, because OpenBlade's change record has no space left for the next fan change. The fans are not back on Automatic yet and keep a fixed speed. OpenBlade will try again.";
/// The same over a mode or fans changed outside OpenBlade, which the loop
/// leaves alone: the attempts wait for that change to be undone, and end.
pub(in super::super::super) const HAND_BACK_OVER_CHANGE_TEXT: &str = "The fan curve stopped, because OpenBlade's change record has no space left for the next fan change. The performance mode or the fans were changed outside OpenBlade, so OpenBlade leaves the fans as they are. Set the fans to Automatic, then choose your fan setting again. If the fans do not return, restart the laptop.";
/// The same once the loop has given up.
pub(in super::super::super) const NOT_HANDED_BACK: &str = "The fan curve stopped, because OpenBlade's change record has no space left for the next fan change. The fans could not be returned to Automatic, so they keep a fixed speed. Set the fans to Automatic, then choose your fan setting again. If the fans do not return, restart the laptop.";
/// The same while the hand-back's outcome is open.
pub(in super::super::super) const UNCONFIRMED_HAND_BACK: &str = "The fan curve stopped, because OpenBlade's change record has no space left for the next fan change. The return of the fans to Automatic is not confirmed, so they may keep a fixed speed. OpenBlade will not send it again. If this message stays, restart the laptop.";
/// The status after a refused step, before the reason.
pub(in super::super::super) const REFUSED: &str = "The fan curve could not set the fans, so they keep their last speed. OpenBlade will try again.";

/// A temperature sample a run awaits: `None` when the workers did not
/// answer within the bound.
pub(in super::super::super) type Sampled = Pin<Box<dyn Future<Output = Option<Temperatures>>>>;

/// Where a run's samples come from: the reader's temperature workers, or a
/// test's script.
pub(in super::super::super) trait Sampler {
    /// The sample to await, bounded by `until`; `None` when no worker takes
    /// the request.
    fn sample(&self, reader: &ReadSource, until: Instant) -> Option<Sampled>;
}

/// The reader's CPU and GPU workers (`ReadSource::fan_curve_temperatures`).
#[cfg_attr(test, allow(dead_code))]
struct Workers;

impl Sampler for Workers {
    fn sample(&self, reader: &ReadSource, until: Instant) -> Option<Sampled> {
        let sample = reader.fan_curve_temperatures(until)?;
        Some(Box::pin(sample))
    }
}

/// Why the loop writes nothing until another fan write establishes an owner it
/// did not make.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Halt {
    /// A step may have been submitted without confirmation (`HALTED`).
    Uncertain,
    /// The change record has no room for the owner's next step. The loop runs
    /// no step, and tries to hand the fans back (`HandBack`).
    Returning,
    /// The same once the loop tries no more: the fans are back, an attempt may
    /// have been submitted, or another one could take the space that the
    /// user's own return needs.
    Room,
}

/// The attempts of `Halt::Returning`.
#[derive(Default)]
struct HandBack {
    made: usize,
    /// The earliest start of the next one.
    due: Option<Instant>,
    /// The journal id of the last one.
    last: Option<String>,
    /// The last one met a mode or fans changed outside OpenBlade and left them.
    changed: bool,
}

/// The loop's state on one runtime.
pub(in super::super) struct Loop {
    sampler: Box<dyn Sampler>,
    /// Set at Stop: no run starts and no write of a step in progress is
    /// admitted after it (`Guard`).
    stop: Arc<AtomicBool>,
    /// The filter's clock origin.
    epoch: Instant,
    filter: RefCell<Filter>,
    /// The last sample, or the start of the current admission: the stale
    /// rule counts from it.
    sampled: Cell<Option<Instant>>,
    /// Why the loop halted, with the owner's journal id and the step's own:
    /// nothing is written until another fan write establishes an owner that is
    /// neither.
    halted: RefCell<Option<(Halt, [String; 2])>>,
    /// What the hand-back of that owner's fans has tried. A reset keeps both: a
    /// curve that is admitted again still has no room.
    hand_back: RefCell<HandBack>,
    /// Why the last step was refused with nothing sent, until a step applies
    /// or the curve is no longer admitted.
    refused: RefCell<Option<String>>,
    /// The user whose curve the loop last stepped: only that user's status says
    /// why it does not run.
    user: RefCell<String>,
    /// Whether the owner's record targets are not known to run: set at the
    /// start and at every reset, cleared by an applied step. While it holds a
    /// run writes even targets equal to the record's, the fail-safe maximum
    /// included, as managed writes after `ClearLastFanCurveTargets`.
    stale: Cell<bool>,
    /// The wait after a step whose prereads got no reply.
    spacing: Spacing,
}

impl Loop {
    pub(in super::super) fn new(sampler: Box<dyn Sampler>) -> Self {
        Self {
            sampler,
            stop: Arc::default(),
            epoch: Instant::now(),
            filter: RefCell::new(Filter::new()),
            sampled: Cell::new(None),
            halted: RefCell::new(None),
            hand_back: RefCell::default(),
            refused: RefCell::new(None),
            user: RefCell::default(),
            stale: Cell::new(true),
            spacing: Spacing::default(),
        }
    }
    /// The reader's workers.
    #[cfg_attr(test, allow(dead_code))]
    pub(in super::super) fn workers() -> Self {
        Self::new(Box::new(Workers))
    }
    /// Managed `ClearLastFanCurveTargets`: the next admitted run seeds the
    /// filter again and writes its targets even when they equal the record's.
    fn reset(&self) {
        self.filter.borrow_mut().reset();
        self.sampled.set(None);
        self.stale.set(true);
        self.refused.replace(None);
    }
    /// Whether the halt still holds for the owner `request` and the loop writes
    /// nothing, not even a return of its fans: it ends at a fresh owner that no
    /// step of this loop made. No step runs while it holds, so the owner it was
    /// set at and the halted step are the only owners this loop can have made.
    fn halted_for(&self, request: &str) -> bool {
        let mut halted = self.halted.borrow_mut();
        match halted.as_ref() {
            None => false,
            Some((why, made)) if made.iter().any(|at| at == request) => *why != Halt::Returning,
            Some(_) => {
                *halted = None;
                false
            }
        }
    }
    fn halt(&self, why: Halt, owner: String, step: String) {
        self.halted.replace(Some((why, [owner, step])));
    }
    /// Whether the owner `request` has no room for its next step and its fans
    /// are to be handed back.
    fn returning(&self, request: &str) -> bool {
        self.halted
            .borrow()
            .as_ref()
            .is_some_and(|(why, made)| *why == Halt::Returning && made[0] == request)
    }
    /// Records why a step was refused. Whether that is news to a status that
    /// showed `before`.
    fn refuse(&self, reason: &str, before: Option<String>) -> bool {
        let refused = Some(format!("{REFUSED} {reason}"));
        let news = refused != before;
        self.refused.replace(refused);
        news
    }
}

/// One step's write admission (`thermal_drift::Scope`): it declares the
/// fans only, and closes at Stop or at its first refusal.
struct Guard {
    stop: Arc<AtomicBool>,
    refused: AtomicBool,
}

impl thermal_drift::Scope for Guard {
    fn declares(&self, fans: bool) -> bool {
        fans
    }
    fn open(&self) -> bool {
        !self.stop.load(Ordering::Acquire) && !self.refused.load(Ordering::Acquire)
    }
    fn admits(&self, fans: bool) -> bool {
        let admitted = self.open() && fans;
        if !admitted {
            self.refused.store(true, Ordering::Release);
        }
        admitted
    }
}

/// One fan step the loop ran: its journal id, and its result unless it was
/// dropped at its bound.
struct Written {
    request: String,
    stepped: Option<Stepped>,
}

/// What one run leaves for its caller: a step's status to publish, and the
/// fail-safe message a confirmed maximum carries.
#[derive(Default)]
pub(in super::super::super) struct Curved {
    pub(in super::super::super) snapshot: Option<Snapshot>,
    pub(in super::super::super) message: Option<&'static str>,
}

/// The journal id of one step: a GUID, as the journal requires, through
/// `step_id` over a trigger id distinct across steps and Service restarts
/// (the process id, the wall clock and a process-wide counter), as
/// `lifecycle_request`'s.
fn curve_request() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    super::step_id(
        &format!(
            "{REQUEST_DOMAIN}{}\n{at}\n{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ),
        "fans",
    )
}

/// The fail-safe message for a raw sample, managed's: a missing CPU names
/// the CPU, anything else is thermal safety.
fn fail_safe_message(raw: &Temperatures) -> &'static str {
    if raw.cpu.is_none() {
        CPU_UNAVAILABLE
    } else {
        THERMAL_SAFETY
    }
}

impl Runtime {
    /// Stops the loop: no run starts and no write of a step in progress is
    /// admitted after this.
    pub(in super::super::super) fn stop_fan_curve(&self) {
        if let Some(loop_) = self.fan_curve.get() {
            loop_.stop.store(true, Ordering::Release);
        }
    }

    /// Runs the loop with `sampler` as its temperature source.
    #[cfg(test)]
    pub(in super::super::super) fn run_fan_curve(&self, sampler: Box<dyn Sampler>) {
        assert!(self.fan_curve.set(Loop::new(sampler)).is_ok());
    }
    /// Why the curve of `sid` does not run, for its status: the loop's last
    /// step was refused, or the loop halted and the fans are still those of the
    /// owner it halted at or of the halted step. After a hand-back no owner is
    /// left, and the note stays while manual fans are still saved for `power`.
    pub(in super::super) fn curve_note(
        &self,
        sid: &str,
        store: &Storage,
        profile: Option<&Resolution<'_>>,
        power: i32,
    ) -> io::Result<Option<String>> {
        let Some(loop_) = self
            .fan_curve
            .get()
            .filter(|loop_| *loop_.user.borrow() == sid)
        else {
            return Ok(None);
        };
        let owner = self.fan_owner_request();

        if let Some((why, made)) = loop_.halted.borrow().as_ref() {
            let made = owner.as_ref().map(|owner| made.contains(owner));
            let tried = loop_.hand_back.borrow();
            let note = match (why, made) {
                (_, Some(false)) => None,
                (Halt::Uncertain, made) => made.map(|_| HALTED),
                (Halt::Room, _) if store.return_pending() => Some(UNCONFIRMED_HAND_BACK),
                // Fans changed outside OpenBlade admit no attempt either.
                (_, Some(true)) if tried.changed || self.owned_curve().is_none() => {
                    Some(HAND_BACK_OVER_CHANGE_TEXT)
                }
                (Halt::Room, Some(true)) => Some(NOT_HANDED_BACK),
                (Halt::Returning, Some(true)) => Some(HANDING_BACK),
                // No profile applies while the power source is not known.
                (Halt::Returning | Halt::Room, None) => (!(0..=2).contains(&power)
                    || store.desired_manual_fans(power, profile)?)
                .then_some(HANDED_BACK),
            };
            return Ok(note.map(str::to_owned));
        }
        Ok(loop_.refused.borrow().clone().filter(|_| owner.is_some()))
    }
    /// The user chose fans after the curve ran out of room, and none it held
    /// are left: the status says no more about it.
    pub(in super::super) fn curve_handed_over(&self) {
        if let Some(loop_) = self.fan_curve.get() {
            loop_
                .halted
                .borrow_mut()
                .take_if(|(why, _)| *why != Halt::Uncertain);
        }
    }
    /// A fan step found no room in the change record and sent nothing. While a
    /// curve holds the fans, no later step of it finds room either, so the loop
    /// hands them back (`hand_back_curve`). An owner the loop already halted at
    /// stays as it is.
    pub(in super::super) fn curve_out_of_room(&self) {
        if let (Some(loop_), Some(owner)) = (self.fan_curve.get(), self.curve_owner())
            && !loop_.halted_for(&owner.request)
            && !loop_.returning(&owner.request)
        {
            loop_.hand_back.take();
            loop_.halt(Halt::Returning, owner.request.clone(), owner.request);
        }
    }
    /// How long the loop still waits before it tries the hand-back again.
    #[cfg(test)]
    pub(in super::super::super) fn hand_back_wait(&self) -> Option<Duration> {
        let due = self.fan_curve.get()?.hand_back.borrow().due?;
        Some(due.saturating_duration_since(Instant::now()))
    }
    /// Whether a step left the loop halted.
    #[cfg(test)]
    pub(in super::super::super) fn fan_curve_halted(&self) -> bool {
        self.fan_curve
            .get()
            .is_some_and(|loop_| loop_.halted.borrow().is_some())
    }

    /// Managed's preconditions for the curve owner, read without the device:
    /// the gate clear and no lifecycle cause owed, Fan Stop holding nothing,
    /// a live curve owner whose pair has settled its startup and debts, its
    /// store unfenced, its manual fans exactly owned (`Runtime::owned_curve`,
    /// the rule a reconciliation's running-curve match shares) and confirmed, HyperBoost
    /// confirmed inactive, no potential competing controller and no battery,
    /// where only a hand-back may run. `None` resets the loop.
    ///
    /// The confirmed fans and HyperBoost come from the reader's retained last
    /// thermal observation, as managed's retained confirmed state does: the
    /// publication drops them once its read expires (`RETENTION_WINDOW`) while
    /// a client subscribes, and the loop requests no read. Each step reads
    /// firmware again under its own admission. The decoder reports HyperBoost
    /// on the 0581, so an unknown state is not admitted, as managed requires a
    /// confirmed inactive one.
    fn curve_admitted(
        &self,
        loop_: &Loop,
        reader: &ReadSource,
        status: &Snapshot,
    ) -> Option<CurveOwner> {
        if self.gate() == Gate::Low || self.lifecycle_pending() {
            return None;
        }
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if self.fan_stop_holds_fans() {
            return None;
        }
        let owner = self.owned_curve()?;
        let key = (owner.sid.clone(), owner.session);
        let admitted = !loop_.halted_for(&owner.request)
            && !self.starting(&owner.sid)
            && self.debt(&key) == Debt::Settled
            && !owner.storage.pending()
            && reader.confirmed_manual_fans()
            && reader.confirmed_hyper_boost() == Some(false)
            && !status.names_potential_controllers()
            && (status.thermal_power_source() != BATTERY || loop_.returning(&owner.request));
        admitted.then_some(owner)
    }

    /// The next step of `owner`'s curve: a sample taken outside the gate and
    /// the targets it gives, or the message of a run that writes nothing.
    async fn next_step(
        &self,
        loop_: &Loop,
        reader: &ReadSource,
        owner: &CurveOwner,
    ) -> Result<(CurveSample, bool), Option<&'static str>> {
        // The stale rule counts from the first admitted run.
        let started = Instant::now();
        if loop_.sampled.get().is_none() {
            loop_.sampled.set(Some(started));
        }
        let sample = match loop_.sampler.sample(reader, started + SAMPLE_BUDGET) {
            Some(sample) => sample.await,
            None => None,
        };
        let now = Instant::now();
        let raw = match sample {
            Some(raw) => {
                loop_.sampled.set(Some(now));
                raw
            }
            None if loop_
                .sampled
                .get()
                .is_some_and(|at| now.saturating_duration_since(at) < STALE_SAMPLE) =>
            {
                return Err(None);
            }
            // No sample for the stale span: the CPU temperature is
            // unavailable, which forces the fail-safe maximum.
            None => Temperatures::default(),
        };
        let ticks = i64::try_from(now.saturating_duration_since(loop_.epoch).as_nanos() / 100)
            .unwrap_or(i64::MAX);
        let filtered = loop_.filter.borrow_mut().filter(ticks, raw);
        let sample = CurveSample { raw, filtered };
        let Some(targets) = curve_targets(&owner.settings, sample) else {
            loop_.reset();
            return Err(None);
        };
        // Managed: targets equal to the last applied ones are not rewritten.
        // A fail-safe maximum already applied still publishes its notice.
        // After a reset the record's targets are not trusted: the fans may
        // have left them while the curve was not admitted.
        if !loop_.stale.get() && targets.pair == owner.targets {
            return Err(targets.fail_safe.then(|| fail_safe_message(&raw)));
        }
        if loop_.spacing.waits(reader.answers(), Instant::now()) {
            return Err(None);
        }
        Ok((sample, targets.fail_safe))
    }

    /// One fan step of the loop under the held gate, for `pair`: a curve step
    /// with its `sample` at the external classes, since battery runs no curve,
    /// or without one the hand-back, on battery too. An unclassified reading
    /// applies neither.
    async fn write_curve(
        &self,
        loop_: &Loop,
        mailbox: &MailboxSource,
        status: Snapshot,
        pair: &super::lifecycle::Pair,
        sample: Option<CurveSample>,
    ) -> io::Result<Written> {
        let request = curve_request();
        let guard = Arc::new(Guard {
            stop: loop_.stop.clone(),
            refused: AtomicBool::new(false),
        });
        let transition = Arc::new(
            thermal_drift::Transition::new(
                self.drift.clone(),
                thermal_drift::Mode::WithPrior,
                false,
                Instant::now(),
            )
            .scoped(Some(guard)),
        );
        let deadline = Instant::now() + STEP_BUDGET;
        let step = self.apply_fan_locked(
            mailbox.clone(),
            FanRequest {
                // As a lifecycle attempt's: an interactive user controlling
                // the console session, checked again by the step's capture
                // and every write's authorization.
                caller: Caller {
                    pid: Some(pair.pid),
                    logon: Logon::Interactive,
                    session: pair.session,
                    control_session: Some(pair.session),
                },
                sid: pair.sid.clone(),
                request: request.clone(),
                value: None,
                settings: None,
                deadline,
                status,
                curve: sample,
                transition: Some(transition),
            },
            match sample {
                Some(_) => FanStep::Reconcile(Classes::of([0, 2])),
                None => FanStep::HandBack,
            },
        );
        // As a reconciliation step: dropped at its bound, with the worker and
        // permit it registered left to settle (`reconcile_locked`).
        let stepped =
            match timeout_at(deadline + crate::service_frame::RECONCILE_MARGIN, step).await {
                Ok(stepped) => Some(stepped?),
                Err(_) => None,
            };
        Ok(Written { request, stepped })
    }

    /// Returns the fans of `held` to Automatic under the held gate, because
    /// their curve has no room for its next step.
    ///
    /// An attempt that is known to have sent nothing is made again after
    /// `HAND_BACK_AGAIN`, as managed does on its next run: the fans keep a fixed
    /// speed until then, whatever the temperature. One that may have been
    /// submitted is not, and neither is one whose rows could take the space
    /// the user's own return needs (`Storage::another_return_fits`), the first
    /// included. Attempts that a change outside OpenBlade refuses end after
    /// `HAND_BACK_OVER_CHANGE`.
    ///
    /// On battery the return stands between the curve and the battery profile's
    /// own fan setting, which had no room over the held fans. A confirmed one
    /// therefore owes the battery reconciliation again: nothing is held then, so
    /// the record rolls and the setting applies.
    async fn hand_back_curve(
        &self,
        loop_: &Loop,
        mailbox: &MailboxSource,
        status: &impl Fn() -> Snapshot,
        pair: &super::lifecycle::Pair,
        held: CurveOwner,
    ) -> io::Result<Curved> {
        loop_.reset();
        let fits = |first| held.storage.another_return_fits(first).unwrap_or(false);
        let over = |last: &str| {
            held.storage.pending() || submission_possible(&held.storage, last) || !fits(false)
        };
        // An attempt dropped at its bound may have settled since, and other
        // requests may have written rows.
        let last = loop_.hand_back.borrow().last.clone();
        let mut snapshot = None;
        let ended = if last.as_deref().map_or_else(|| !fits(true), over) {
            true
        } else {
            let Written { request, stepped } = self
                .write_curve(loop_, mailbox, status(), pair, None)
                .await?;
            let changed = stepped.as_ref().is_some_and(|stepped| stepped.excluded);
            if stepped
                .as_ref()
                .is_some_and(|s| s.outcome.status == 1 && s.class == Some(BATTERY))
            {
                self.owe(
                    (held.sid.clone(), held.session),
                    Debt::owed(Classes::of([BATTERY])),
                );
                self.lifecycle_owes();
            }
            snapshot = stepped.and_then(|stepped| stepped.snapshot);
            let mut tried = loop_.hand_back.borrow_mut();
            let wait = HAND_BACK_AGAIN[tried.made.min(HAND_BACK_AGAIN.len() - 1)];
            let made = tried.made + 1;
            let ended = over(&request) || changed && made >= HAND_BACK_OVER_CHANGE;
            *tried = HandBack {
                made,
                due: Some(Instant::now() + Duration::from_secs(wait)),
                last: Some(request),
                changed,
            };
            ended
        };
        if ended {
            loop_.halt(Halt::Room, held.request.clone(), held.request);
        }
        Ok(Curved {
            snapshot: snapshot.or_else(|| Some(status())),
            message: None,
        })
    }

    /// One run of the curve loop over the latest publication `status`. Only
    /// fatal admission evidence is an error.
    pub(in super::super::super) async fn maintain_fan_curve(
        &self,
        mailbox: &MailboxSource,
        status: impl Fn() -> Snapshot,
    ) -> io::Result<Curved> {
        let Some(loop_) = self.fan_curve.get() else {
            return Ok(Curved::default());
        };
        if loop_.stop.load(Ordering::Acquire) {
            return Ok(Curved::default());
        }
        verify_retained_failure(&self.fatal)?;
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(Curved::default());
        };
        let Some(owner) = self.curve_admitted(loop_, reader, &status()) else {
            loop_.reset();
            return Ok(Curved::default());
        };
        // A curve without room for a step needs no temperature.
        let step = if loop_.returning(&owner.request) {
            let due = loop_.hand_back.borrow().due;
            if due.is_some_and(|due| Instant::now() < due) {
                return Ok(Curved::default());
            }
            None
        } else {
            match self.next_step(loop_, reader, &owner).await {
                Ok(step) => Some(step),
                Err(message) => {
                    return Ok(Curved {
                        snapshot: None,
                        message,
                    });
                }
            }
        };
        let Ok(_serial) = tokio::time::timeout(DECISION_WAIT, self.gate.lock()).await else {
            return Ok(Curved::default());
        };
        verify_retained_failure(&self.fatal)?;
        // Everything is judged again under the gate: a write may have run
        // while the sample was taken.
        let Some(held) = self.curve_admitted(loop_, reader, &status()) else {
            loop_.reset();
            return Ok(Curved::default());
        };
        if held.request != owner.request || loop_.stop.load(Ordering::Acquire) {
            return Ok(Curved::default());
        }
        // The console session's interactive user must still be the owner's.
        let Some(pair) = self
            .lifecycle_pair()
            .filter(|pair| pair.sid == held.sid && pair.session == held.session)
        else {
            loop_.reset();
            return Ok(Curved::default());
        };
        loop_.user.replace(pair.sid.clone());
        let Some((sample, fail_safe)) = step else {
            return self
                .hand_back_curve(loop_, mailbox, &status, &pair, held)
                .await;
        };
        let answers = reader.answers();
        let Written { request, stepped } = self
            .write_curve(loop_, mailbox, status(), &pair, Some(sample))
            .await?;
        let possible = submission_possible(&held.storage, &request) || held.storage.pending();
        let applied = stepped
            .as_ref()
            .is_some_and(|stepped| stepped.outcome.status == 1)
            && self
                .curve_owner()
                .is_some_and(|owner| owner.request == request);
        if applied {
            loop_.spacing.answered();
            loop_.stale.set(false);
            loop_.refused.replace(None);
            // The step is over, so none of its deadlines runs, and no other write
            // starts before the gate is free. A failure is not the step's: a
            // store in doubt then fences the next write, as after a row.
            if !loop_.stop.load(Ordering::Acquire)
                && let Err(error) = held.storage.tidy()
            {
                remember_failure(&self.fatal, &error);
            }
            return Ok(Curved {
                snapshot: stepped.and_then(|stepped| stepped.snapshot),
                message: fail_safe.then(|| fail_safe_message(&sample.raw)),
            });
        }
        if !possible && loop_.returning(&held.request) {
            return self
                .hand_back_curve(loop_, mailbox, &status, &pair, held)
                .await;
        }
        let before = loop_.refused.borrow().clone();
        loop_.reset();
        if possible {
            // Never replayed: the store's fence is reconciled read-only, and
            // only a fresh owner ends the halt.
            loop_.halt(Halt::Uncertain, held.request, request);
            // A setter goes out only after answered prereads, and no try
            // follows until then.
            loop_.spacing.answered();
            return Ok(Curved {
                snapshot: stepped.and_then(|stepped| stepped.snapshot),
                message: None,
            });
        }
        loop_.spacing.failed(
            step_spacing::LOOP,
            answers,
            reader.answers(),
            Instant::now(),
        );
        // Fans changed outside OpenBlade are not the curve's any more, and a
        // power source without a curve has its own reconciliation: neither is
        // the curve's refusal.
        let news = match &stepped {
            Some(stepped) if stepped.excluded || stepped.unchanged => false,
            Some(stepped) => loop_.refuse(&stepped.outcome.message, before),
            None => loop_.refuse(super::UNFINISHED_UNSUBMITTED, before),
        };
        Ok(Curved {
            snapshot: stepped
                .and_then(|stepped| stepped.snapshot)
                .or_else(|| news.then(&status)),
            message: None,
        })
    }
}

#[cfg(test)]
#[path = "fan_curve_loop_tests.rs"]
mod tests;
