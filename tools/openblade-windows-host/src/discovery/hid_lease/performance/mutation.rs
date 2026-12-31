//! Typed mutation on the existing native port and process-wide transaction pool.
use super::*;
#[cfg(feature = "service-thermal-hyperboost-exit-v1")]
use openblade_domain::thermal_mutation::restored;
use openblade_domain::{
    automation::{BATTERY, UNCLASSIFIED_EXTERNAL},
    thermal_mutation::{
        Destination, Plan, Progress, admits_class, admits_windows, confirms, pins_class,
    },
};
use openblade_protocol::{custom_performance::CustomLevelPair, thermal_preset::PresetPair};
use std::sync::{Arc, Mutex, atomic::Ordering};

/// What a look at an open row reads (`Permit::settles`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Settles {
    /// Both fans (0D/82), with the levels under Custom (0D/87).
    Fans,
    /// The charge policy (07/92).
    #[cfg_attr(not(feature = "service-battery-policy-v1"), allow(dead_code))]
    Battery,
}
/// Internal host evidence. Clients cannot construct a permit or journal progress.
/// The implementation retains the actual owner, original request, loaded epoch,
/// user configuration and durable journal through callback retirement.
pub(crate) trait Permit: Send + Sync {
    /// Called synchronously before the Reader registers a native mutation worker.
    fn mutation_registered(&self) {}
    fn authorize(&self) -> Option<ReadAdmission>;
    /// Result publication is distinct from permission to submit another command.
    fn result_admitted(&self, expected: ReadAdmission) -> bool {
        self.authorize() == Some(expected)
    }
    fn temporary_target(&self) -> Option<bool> {
        None
    }
    fn temporary_reserved_ids(&self) -> Option<[u8; 8]> {
        None
    }
    /// Whether a temporary-charge cancel without reserved IDs draws fresh
    /// ones that its record names in place of its enable's reserved IDs, which
    /// an earlier attempt may have sent. They are pinned like those
    /// (`Reader::reserve_retained_pair`) and handed to `retained_pins`.
    fn temporary_fresh_ids(&self) -> bool {
        false
    }
    /// Another Power Mode Control setting is on, which a full-charge write
    /// would also replace: nothing was submitted.
    fn temporary_charge_refused(&self, _: openblade_protocol::battery::TemporaryWriteRefusal) {}
    fn resolve_temporary_charge(
        &self,
        _source: u8,
        _flags: u8,
        _policy: Option<u8>,
        _ids: [u8; 8],
        _cancel_ids: Option<[u8; 8]>,
    ) -> io::Result<Option<openblade_domain::temporary_charge_history::TemporaryChargeRecord>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn is_battery(&self) -> bool {
        false
    }
    /// Whether this battery permit applies saved intent on a trigger instead of
    /// a request (`battery_step`), and so shares its deadline with other steps.
    fn follows(&self) -> bool {
        false
    }
    fn resolve_battery(
        &self,
        _source: u8,
        _baseline: u8,
        _temporary: Option<bool>,
        _ids: [u8; 14],
    ) -> io::Result<Option<openblade_domain::battery_history::BatteryRecord>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn record_battery(&self, _progress: u8) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn observe_battery_policy(&self, _raw: u8) {}
    /// A whole reading after this recipe's setters, or one of a look's two
    /// different ones, that settles nothing.
    fn unconfirmed(&self, _observed: ObservedPerformance) {}
    fn observe_battery_temporary(&self, _temporary: bool) {}
    /// Called with `false` before a temporary-charge operation may send its
    /// IDs, and again once it stops, with whether the transaction pool proves
    /// that none was sent.
    fn observe_temporary_unsent(&self, _unsent: bool) {}
    /// The keyboard Driver-mode write job this permit carries, if it is one
    /// (`Reader::apply_device_mode`). Its result travels through the job.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn device_mode(&self) -> Option<&super::DeviceModeJob> {
        None
    }
    /// This job's own budget from its start, after the lane wait, when it is
    /// shorter than the request recipe budget.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn budget(&self) -> Option<std::time::Duration> {
        None
    }
    /// The keyboard lighting job this permit carries, if it is one
    /// (`Reader::apply_lighting`). Its result travels through the job.
    #[cfg(feature = "service-lighting-v1")]
    fn lighting(&self) -> Option<&super::LightingJob> {
        None
    }
    /// The one-shot laptop-control job this permit carries, if it is one
    /// (`Reader::apply_one_shot`). Its result travels through the job.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn one_shot(&self) -> Option<&super::OneShotJob> {
        None
    }
    /// The read-only Fan Stop entry job this permit carries, if it is one
    /// (`Reader::apply_fan_stop_entry`). Its pair is the job's observation;
    /// its supply travels through the job.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fn fan_stop_entry(&self) -> Option<&super::FanStopEntryJob> {
        None
    }
    /// Admits a lighting job at class `power`, which the job classified under
    /// its own admission (`Reader::lighting_power`), and stores its intent:
    /// whether the intent was stored, and so whether the job may continue.
    /// `performance` is the fresh firmware observation of an unclassified
    /// adapter, `None` for a classified one. The permit keeps why it refused.
    #[cfg(feature = "service-lighting-v1")]
    fn store_lighting(&self, _power: i32, _performance: Option<ObservedPerformance>) -> bool {
        false
    }
    fn is_fan(&self) -> bool {
        false
    }
    /// What this job only reads, to close a row that an interrupted recipe
    /// left open (`Reader::settle`). It sends no setter.
    fn settles(&self) -> Option<Settles> {
        None
    }
    /// What two readings alike reported: the selector and the manual flag of
    /// each fan, with the mode they make where they make one, or the charge
    /// policy twice, each with 0. The permit closes its row where that proves
    /// the state.
    fn looked(
        &self,
        _observed: [[u8; 2]; 2],
        _performance: Option<ObservedPerformance>,
    ) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    /// The fan intent, plus the saved destination a return to Automatic applies.
    fn resolve_fan(
        &self,
        _power: i32,
        _baseline: ObservedPerformance,
    ) -> io::Result<Option<(openblade_domain::fan_recipe::FanIntent, Option<Destination>)>> {
        Ok(None)
    }
    /// A ManualCurve step's per-channel targets (the curve loop's), written
    /// only over manual fans. `None` is the curve's entry at maximum.
    fn curve_step(&self) -> Option<[u16; 2]> {
        None
    }
    fn confirm_fan_noop(&self, _source: i32, _baseline: ObservedPerformance) -> io::Result<()> {
        Ok(())
    }
    fn prepare_fan(&self, _record: openblade_domain::fan_history::FanRecord) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn fan_record(&self) -> Option<openblade_domain::fan_history::FanRecord> {
        None
    }
    fn record_fan(&self, _progress: u8) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn cleanup(&self) -> bool {
        false
    }
    /// The record this permit resolved names `ids`, which the Reader pinned
    /// for it (`Reader::retain`). They stay pinned until the permit settles
    /// them; by default they stay pinned for the process.
    fn retained_pins(&self, _ids: &[u8]) {}
    /// Pins of records that have durably settled since the last call: no
    /// request bearing them can be sent for those records again. The Reader
    /// unpins them when it retires.
    fn settled_pins(&self) -> Vec<u8> {
        Vec::new()
    }
    /// The Windows power kind, read at the moment of the call: `Some(false)`
    /// is AC (ACLineStatus online), `Some(true)` battery and `None` unknown. It
    /// is never wattage evidence.
    fn windows_on_battery(&self) -> Option<bool> {
        None
    }
    /// Fresh positive Windows AC presence. An unclassified 07/8C reading admits
    /// an ordinary thermal setter only with it.
    fn external_presence(&self) -> bool {
        self.windows_on_battery() == Some(false)
    }
    /// Whether this operation's resolved destination is unchanged for a fresh
    /// external class that differs from its first one (see `PowerFence::admits`).
    fn destination_holds(&self, _power: i32) -> bool {
        false
    }
    /// Whether this operation is a HyperBoost exit that writes only managed's
    /// Balanced restore and leaves the saved intent unapplied. Managed's exit
    /// admits no ordinary command power (`ProductionBatteryPort`'s exit checks
    /// its precondition and final readback only), so each setter is admitted
    /// on a classified source that agrees with Windows, battery included
    /// (`thermal_mutation::admits_restore_class`), instead of the Balanced
    /// destination's own rule.
    #[cfg(feature = "service-hyperboost-v1")]
    fn restores_only(&self) -> bool {
        false
    }
    /// Set once the owned HyperBoost exit is in flight: its first setter's
    /// intent is being journaled, and the boundary that overtakes it waits
    /// for it, so its caller's cancellation no longer ends it. The flag is
    /// what ends it instead (`carried`); its deadline and every authorization
    /// stay. `None`, for every other job, keeps the job's own cancellation.
    fn in_flight(&self) -> Option<&AtomicBool> {
        None
    }
    /// Whether a thermal submission this recipe does not own is still
    /// unresolved, after at most one read-only resolution attempt within
    /// `budget` (managed `PendingWriteConfirmationTracker.Blocks`): every
    /// thermal writer refuses then, before any row or setter.
    fn thermal_fenced(&self, _budget: std::time::Duration) -> bool {
        false
    }
    /// A fresh admission a performance setter needs immediately before its
    /// intent row, after its own power reading: managed revalidates HyperBoost
    /// eligibility before each enable command (`requiredPadStatePerCommand`).
    /// A refusal sets its own cause; that setter is not submitted.
    /// `cancelled` is the job's cancellation, as for `resolve`.
    fn admits_setter(&self, _cancelled: &AtomicBool) -> bool {
        true
    }
    /// How long a row of the journal this permit writes takes to append, by
    /// its last few, `None` while none was measured. An owned cleanup, which is
    /// paced before its first row, charges its rows at it
    /// (`Pace::covers_before_rows`).
    fn append_pace(&self) -> Option<Duration> {
        None
    }
    /// Time the pace must leave after this recipe's setters for work that
    /// follows them inside the request, such as a paired NVML submission, or
    /// for a recipe that slows after its last pace check
    /// (`hyperboost::cleanup`).
    fn reserve(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
    /// Whether this operation writes no firmware (`setGpuClockTuning`): the
    /// Reader reads the pair and the adapter as for any performance request,
    /// and then `resolve_gpu_clock` is its whole admission. The operation
    /// settles after the job, in the Service.
    #[cfg(feature = "service-gpu-clock-tuning-v1")]
    fn gpu_clock_only(&self) -> bool {
        false
    }
    /// A GPU-only operation's admission at the fresh class `power` and the
    /// reading `baseline`: whether it was admitted. The permit keeps why it
    /// refused. `cancelled` is the job's cancellation, as for `resolve`.
    #[cfg(feature = "service-gpu-clock-tuning-v1")]
    fn resolve_gpu_clock(
        &self,
        _power: i32,
        _baseline: ObservedPerformance,
        _cancelled: &AtomicBool,
    ) -> io::Result<bool> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    /// A GPU-only operation's last check inside the job, before the Service
    /// submits it: the adapter was read again and kept `power_unchanged` (the
    /// class the operation was admitted on), and the job was not cancelled.
    /// Says whether the submission may follow; the permit keeps why not.
    #[cfg(feature = "service-gpu-clock-tuning-v1")]
    fn recheck_gpu_clock(&self, _power_unchanged: bool, _cancelled: &AtomicBool) -> bool {
        false
    }
    /// `cancelled` is the job's cancellation (`Limit::cancelled`), which the
    /// request's drop and `Worker::stop` set. A permit whose admission waits
    /// on an OS call hands it to that call, so the job thread is not held
    /// there past the request or a Stop.
    fn resolve(
        &self,
        power: i32,
        baseline: ObservedPerformance,
        cancelled: &AtomicBool,
    ) -> io::Result<Option<Destination>>;
    fn refused(&self, _cause: Refusal) {}
    fn failed(&self, _error: &io::Error) {}
    fn retired(&self) -> io::Result<Settlement> {
        Ok(Settlement::Complete)
    }
    fn record(&self, progress: Progress) -> io::Result<()>;
}

/// The IDs a Reader pinned for one durable record (`Permit::retained_pins`).
#[derive(Default)]
pub(crate) struct RecordPins(Mutex<Vec<u8>>);

impl RecordPins {
    pub(crate) fn retain(&self, ids: &[u8]) {
        // A poisoned lock records nothing, so those IDs stay pinned.
        if let Ok(mut pins) = self.0.lock() {
            pins.extend_from_slice(ids);
        }
    }
}

/// Pins of settled records, waiting for a Reader to retire and unpin them
/// (`Permit::settled_pins`). The permits of one runtime share it, so a record
/// that settles after its own Reader retired is unpinned by the next one.
#[derive(Default)]
pub(crate) struct SettledPins(Mutex<Vec<u8>>);

impl SettledPins {
    /// Queues `record`'s pins and leaves it none, so settling a record again
    /// queues nothing. A poisoned lock queues nothing, and the pins stay.
    pub(crate) fn settle(&self, record: &RecordPins) {
        if let (Ok(mut pins), Ok(mut queue)) = (record.0.lock(), self.0.lock()) {
            queue.append(&mut pins);
        }
    }

    pub(crate) fn take(&self) -> Vec<u8> {
        self.0
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue))
            .unwrap_or_default()
    }

    #[cfg(all(test, feature = "service-fan-mutation-v2"))]
    pub(crate) fn peek(&self) -> Vec<u8> {
        self.0.lock().map(|queue| queue.clone()).unwrap_or_default()
    }
}

/// Positive native retirement is independent from durable settlement.
pub(crate) enum Settlement {
    Complete,
    Unresolved(io::Error),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Refusal {
    TransactionCapacity,
    CurrentAdmission,
    PowerChanged,
    /// The adapter query completed without a class and Windows AC presence is
    /// not fresh: managed refuses the request before any intent is stored.
    UnclassifiedBlocked,
    /// No admitted native sequence reaches the destination from the confirmed
    /// state (`Plan::NoDirectPath`); nothing was prepared or submitted.
    #[cfg(not(feature = "service-thermal-hyperboost-exit-v1"))]
    NoDirectPath,
    /// The request's remaining time cannot cover the rest of the recipe at the
    /// pace this operation measured (`Pace`). Only the Prepared row was
    /// written and the first setter's power reading taken; no setter was
    /// submitted.
    Deadline,
    /// An earlier thermal submission outside this recipe, such as an NVML
    /// clock-offset write, is still unresolved after a read-only attempt
    /// (`Permit::thermal_fenced`): nothing was prepared or submitted.
    ThermalPending,
    /// No fan recipe reaches the intent from the confirmed state on this
    /// power class, with managed's reason when managed refuses it too
    /// (`fan_recipe::Plan::refusal`); nothing was prepared or submitted.
    NoFanRecipe(Option<&'static str>),
    /// The performance selector or a manual flag changed before the first
    /// setter of a return to Automatic that rereads them
    /// (`fan_recipe::return_stage_holds`): only the Prepared row was written.
    SelectorChanged,
}

/// The journal rows each setter appends after the pace check: its intent row
/// before the send and its acknowledged row after the reply.
pub(super) const APPENDS_PER_SETTER: u32 = 2;
/// The closing row after the final read: Confirmed, or the fan recipe's
/// settled row.
pub(super) const CLOSING_APPENDS: u32 = 1;
/// The exchanges a recipe has completed when it checks its pace: the first
/// setter's own 07/8C reading.
pub(super) const EXCHANGES_BEFORE_CHECK: u32 = 1;

/// One operation's measured pace. A recipe checks it once, after its Prepared
/// row and its first setter's own 07/8C reading and before that setter's
/// intent row, so a device or journal too slow to finish refuses the recipe
/// with nothing submitted instead of timing out between setters. With `E`
/// exchanges and `A` appends left, the recipe runs only if
///
/// `now + slowest + (E - 1) × second + A × append + fixed < deadline`.
///
/// The comparison is strict because `Limit::check` fails at the deadline.
///
/// - `slowest` and `second` are the two longest exchanges since `start`
///   (`Exchanges`), each timed from the previous reply to its own. They
///   charge the work before each send with the exchange: discovery and
///   authorization before the first, and every checkpoint's authorizations,
///   custody check and origin verification. One stall is charged once, at
///   its own length, and every other exchange at the second longest. A
///   single slow read or append is not a slow device, so it does not refuse
///   a recipe that has seconds to spare. A device that is slow throughout has two slow samples by the
///   check, the recipe's first 07/8C reading and the first setter's own, so
///   the second longest carries it.
/// - `append` is the Prepared append, timed directly (`prepared`). Every
///   later row goes through the same journal replace, so each of the
///   `A = APPENDS_PER_SETTER × setters + CLOSING_APPENDS` rows left is
///   charged at that length.
/// - `fixed` is the recipe's scheduled spacing that no exchange includes.
///
/// Excluded: retirement after the closing row, and any growth after the check
/// in the work per exchange, since every remaining exchange is charged at a
/// measured one.
pub(super) struct Pace {
    append: Duration,
}
impl Pace {
    pub(super) fn start<P: Port, A>(reader: &mut Reader<P, A>) -> Self {
        reader.exchanges = Exchanges {
            last: Some(Instant::now()),
            ..Exchanges::default()
        };
        Self {
            append: Duration::ZERO,
        }
    }
    /// Writes the Prepared row through `append` and times it. The exchange
    /// after it is timed from the end of the append, which `covers` charges
    /// for every row left instead.
    pub(super) fn prepared<P: Port, A>(
        &mut self,
        reader: &mut Reader<P, A>,
        append: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        let started = Instant::now();
        let written = append();
        self.append = Instant::now().saturating_duration_since(started);
        if let Some(last) = reader.exchanges.last.as_mut() {
            *last += self.append;
        }
        written
    }
    /// Whether the `exchanges` and the rows of `setters` still to come,
    /// plus `fixed` scheduled waits, end by the deadline at this pace.
    pub(super) fn covers<P: Port, A>(
        &self,
        reader: &Reader<P, A>,
        exchanges: u32,
        setters: u32,
        fixed: Duration,
        limit: Limit<'_>,
    ) -> bool {
        let appends = APPENDS_PER_SETTER * setters + CLOSING_APPENDS;
        ends_by(
            &reader.exchanges,
            exchanges,
            appends,
            self.append,
            fixed,
            limit,
        )
    }
    /// `covers` before a recipe's first row, for owned cleanup, which writes
    /// no Prepared row before its first. This recipe has timed no append, so
    /// each row left, that first one included, is charged at what the journal's
    /// last rows took (`append`, `Permit::append_pace`): the owner's own went
    /// through the same journal. A journal is slow for its own reasons, so no
    /// exchange says what a row costs; only a store that has appended nothing
    /// falls back to the second longest one.
    /// A cleanup that cannot finish by its deadline ends with no row and no
    /// setter, instead of leaving an unsettled 31 or 4x row.
    pub(super) fn covers_before_rows<P: Port, A>(
        reader: &Reader<P, A>,
        append: Option<Duration>,
        exchanges: u32,
        setters: u32,
        fixed: Duration,
        limit: Limit<'_>,
    ) -> bool {
        let measured = &reader.exchanges;
        let appends = 1 + APPENDS_PER_SETTER * setters + CLOSING_APPENDS;
        let append = append.unwrap_or(measured.second);
        ends_by(measured, exchanges, appends, append, fixed, limit)
    }
}
/// Whether `exchanges` at the measured pace, `appends` rows of `append` each
/// and `fixed` scheduled waits end before the deadline (`Pace`).
fn ends_by(
    measured: &Exchanges,
    exchanges: u32,
    appends: u32,
    append: Duration,
    fixed: Duration,
    limit: Limit<'_>,
) -> bool {
    measured
        .second
        .checked_mul(exchanges.saturating_sub(1))
        .and_then(|rest| rest.checked_add(measured.slowest))
        .and_then(|rest| rest.checked_add(append.checked_mul(appends)?))
        .and_then(|rest| rest.checked_add(fixed))
        .and_then(|rest| Instant::now().checked_add(rest))
        .is_some_and(|end| end < limit.deadline)
}

impl<P: Port> Reader<P, ReadAdmission> {
    /// One mutation job, whose thermal reads and own end `queries` hears of
    /// (`ThermalReads`).
    pub(super) async fn mutation_job(
        &mut self,
        permit: &dyn Permit,
        queries: &worker::Queries,
        limit: Limit<'_>,
    ) -> Option<ObservedPerformance> {
        self.thermal_reads = queries.thermal_reads.clone();
        self.apply_preset(permit, limit).await
    }

    pub(super) async fn apply_preset(
        &mut self,
        permit: &dyn Permit,
        limit: Limit<'_>,
    ) -> Option<ObservedPerformance> {
        self.exhausted = false;
        let observed = self.apply(permit, limit).await;
        self.mutation_ended(&mut || permit.authorize(), limit);
        // Any reservation may be the one that fails, the baseline
        // observation's included, so the cause is named here once.
        if observed.is_none() && self.exhausted {
            permit.refused(Refusal::TransactionCapacity);
        }
        // Taken after the operation, so the records it settled are included;
        // they are unpinned once this Reader has retired.
        self.settled.extend(permit.settled_pins());
        observed
    }

    async fn apply(
        &mut self,
        permit: &dyn Permit,
        limit: Limit<'_>,
    ) -> Option<ObservedPerformance> {
        // A look at an open row reads what its request wrote and sends no
        // setter.
        if let Some(settles) = permit.settles() {
            self.settle(permit, settles, limit).await;
            return None;
        }
        // A 00/04 write runs its own recipe and reads no thermal state.
        #[cfg(feature = "service-keyboard-driver-mode-v1")]
        if let Some(job) = permit.device_mode() {
            self.apply_device_mode(permit, job, limit).await;
            return None;
        }
        // A lighting job runs its own recipe and reads no thermal state.
        #[cfg(feature = "service-lighting-v1")]
        if let Some(job) = permit.lighting() {
            self.apply_lighting(permit, job, limit).await;
            return None;
        }
        // A one-shot laptop-control job runs its own recipe and reads no
        // thermal state.
        #[cfg(feature = "service-one-shot-laptop-controls-v1")]
        if let Some(job) = permit.one_shot() {
            self.apply_one_shot(permit, job, limit).await;
            return None;
        }
        // The Fan Stop entry reads the pair and the adapter and sends no
        // setter.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if let Some(job) = permit.fan_stop_entry() {
            return self.apply_fan_stop_entry(permit, job, limit).await;
        }
        if let Some(enabled) = permit.temporary_target() {
            self.apply_temporary_charge(permit, enabled, limit).await;
            return None;
        }
        if permit.is_battery() {
            self.apply_battery(permit, limit).await;
            // Battery results travel through their typed permit, never a fabricated thermal value.
            return None;
        }
        if permit.is_fan() {
            return self.apply_fan(permit, limit).await;
        }
        let fence = PowerFence::new(permit);
        let mut authorize = || fence.authorize();
        let mut pace = Pace::start(self);
        let baseline = self.observe(&mut authorize, limit).await?;
        let initial_power_ids = self.reserve_pair()?;
        let admission = self.admission;
        let power = {
            let mut attempt = Attempt {
                reader: self,
                completed: false,
            };
            let power = attempt
                .read_power(initial_power_ids[0], &mut authorize, admission, limit)
                .await?;
            attempt.completed = true;
            power
        };
        let power_source = fence.admit(power);
        // A GPU-only request names a power class that is not admitted as its own
        // refusal (`RequestPermit::refused`).
        #[cfg(feature = "service-gpu-clock-tuning-v1")]
        if power_source.is_none() && permit.gpu_clock_only() {
            permit.refused(Refusal::PowerChanged);
        }
        let power_source = power_source?;
        // A GPU-only operation admits itself, writes nothing and returns the
        // reading it was admitted on, once the adapter, read again after its
        // admission, still has the class it was admitted on.
        #[cfg(feature = "service-gpu-clock-tuning-v1")]
        if permit.gpu_clock_only() {
            if !permit
                .resolve_gpu_clock(power_source, baseline, limit.cancelled)
                .ok()?
            {
                return None;
            }
            // The first pair's second ID is reserved and unsent.
            fence.release();
            let mut attempt = Attempt {
                reader: self,
                completed: false,
            };
            let again = attempt
                .read_power(initial_power_ids[1], &mut authorize, admission, limit)
                .await?;
            attempt.completed = true;
            let unchanged = fence.admit(again) == Some(power_source);
            if !permit.recheck_gpu_clock(unchanged, limit.cancelled) {
                return None;
            }
            return Some(baseline);
        }
        let destination = permit
            .resolve(power_source, baseline, limit.cancelled)
            .ok()??;
        if permit.thermal_fenced(limit.deadline.saturating_duration_since(Instant::now())) {
            permit.refused(Refusal::ThermalPending);
            return None;
        }
        let restoring = match Plan::from_observation(baseline, destination) {
            Plan::Unchanged => return Some(baseline),
            #[cfg(not(feature = "service-thermal-hyperboost-exit-v1"))]
            Plan::NoDirectPath => {
                permit.refused(Refusal::NoDirectPath);
                return None;
            }
            #[cfg(feature = "service-thermal-hyperboost-exit-v1")]
            Plan::RestoreThenBattery { .. } => true,
            Plan::Direct { .. } => false,
        };
        // Managed `requireExternalPowerOnDirectHyperBoostExit`: a direct exit to
        // a non-Balanced preset needs every command's fresh reading in the same
        // classified external class, so a class change stops it without
        // replay. Managed's Balanced exit applies no class rule, and neither
        // does its restore sequence to a battery preset.
        if pins_class(baseline, destination) {
            fence.pin_class();
        }
        // Every setter, the restore pair's included, is admitted by the
        // destination's own class rule on its own fresh reading. Managed
        // classifies the adapter once for the restore sequence and checks no
        // later command: an unplug or a plug-in that still admits the battery
        // preset continues here as there, while an unclassified reading or a
        // Windows disagreement stops before the next command (stricter).
        fence.bind_destination(destination);
        // Reserve all remaining commands, including the independent final read
        // and its Custom level getters, before journaling/submitting.
        // Exhaustion cannot strand a partial recipe.
        let mut reserve = || self.reserve_pair();
        // Leaving HyperBoost for a battery preset: the restore pair, its two
        // power readings and the intermediate independent read come first.
        #[cfg(feature = "service-thermal-hyperboost-exit-v1")]
        let restore = match restoring {
            true => Some(Restore {
                pair: PresetPair::hyperboost_restore(reserve()?)?,
                power: reserve()?,
                read: reserve()?,
            }),
            false => None,
        };
        let setters = Setters::new(destination, &mut reserve)?;
        let mut power_ids = Vec::new();
        for _ in 0..destination.setters().div_ceil(2) {
            power_ids.push(reserve()?);
        }
        let final_ids = reserve()?;
        let level_ids = match destination {
            Destination::Custom(_) => Some(reserve()?),
            _ => None,
        };
        // Each setter is one power read and its own exchange; the restore
        // pair's intermediate read, the final pair and any Custom levels
        // follow.
        let all_setters = destination.setters() as u32 + 2 * u32::from(restoring);
        let remaining =
            2 * all_setters + 2 + 2 * u32::from(level_ids.is_some()) + 2 * u32::from(restoring);
        let admission = self.admission;
        let mut attempt = Attempt {
            reader: self,
            completed: false,
        };
        // An owned cleanup is paced once more, before its Prepared row, as
        // the owned fan handback is before its 31 (`Pace::covers_before_rows`):
        // a recipe that cannot finish by the cleanup's deadline, the end of
        // the Stop drain or of the suspend preparation, ends with no row and
        // no setter. Nothing was sent, so the Reader is not sealed.
        if permit.cleanup()
            && !Pace::covers_before_rows(
                attempt.reader,
                permit.append_pace(),
                remaining,
                all_setters,
                permit.reserve(),
                limit,
            )
        {
            attempt.completed = true;
            permit.refused(Refusal::Deadline);
            return None;
        }
        attempt.checkpoint(&mut authorize, admission, limit).ok()?;
        pace.prepared(attempt.reader, || permit.record(Progress::Prepared))
            .ok()?;
        let context = SetterContext {
            permit,
            fence: &fence,
            pace: &pace,
            source: power_source,
            admission,
            limit,
            // Paced once, before the operation's first intent row (`Pace`).
            remaining: (remaining - EXCHANGES_BEFORE_CHECK, all_setters),
        };
        #[cfg(feature = "service-thermal-hyperboost-exit-v1")]
        if let Some(restore) = &restore {
            for (index, command) in restore.pair.commands().iter().enumerate() {
                let progress = Progress::restore_setter(index)?;
                let power_id = restore.power[index];
                let acknowledge = |reply: &[u8]| restore.pair.acknowledge(index, reply).ok();
                attempt
                    .submit_setter(
                        &context,
                        &mut authorize,
                        power_id,
                        command,
                        progress,
                        index == 0,
                        acknowledge,
                    )
                    .await?;
            }
            // Managed reads the full state before any battery setter and
            // requires Balanced with Automatic fans. Anything else, or no
            // reading, stops with the restore pair's 83 row unsettled: the
            // outcome is indeterminate, so no battery setter is sent and
            // nothing is replayed.
            let observed = attempt
                .read_reserved_pair(&mut authorize, admission, limit, restore.read, false)
                .await?;
            if !restored(observed) {
                permit.unconfirmed(observed);
                return None;
            }
        }
        for (index, command) in setters.commands().enumerate() {
            let progress = Progress::setter(destination, index)?;
            let power_id = power_ids[index / 2][index % 2];
            let paced = index == 0 && !restoring;
            let acknowledge = |reply: &[u8]| setters.acknowledge(index, reply);
            attempt
                .submit_setter(
                    &context,
                    &mut authorize,
                    power_id,
                    command,
                    progress,
                    paced,
                    acknowledge,
                )
                .await?;
        }
        let limit = carried(permit, limit);
        // Custom settles only with its levels read back (managed
        // `verifyFinalState`); a mismatch or an unreadable level confirms
        // nothing and nothing is replayed.
        let observed = match level_ids {
            Some(level_ids) => {
                attempt
                    .read_reserved_custom(&mut authorize, admission, limit, final_ids, level_ids)
                    .await?
            }
            None => {
                attempt
                    .read_reserved_pair(&mut authorize, admission, limit, final_ids, false)
                    .await?
            }
        };
        if !confirms(observed, destination) {
            permit.unconfirmed(observed);
            return None;
        }
        attempt.checkpoint(&mut authorize, admission, limit).ok()?;
        permit.record(Progress::Confirmed).ok()?;
        attempt.completed = true;
        Some(observed)
    }
}
/// `limit` for the rest of a recipe: once the permit is in flight, its own
/// end replaces the job's cancellation (`Permit::in_flight`).
fn carried<'a>(permit: &'a dyn Permit, limit: Limit<'a>) -> Limit<'a> {
    Limit {
        cancelled: permit.in_flight().unwrap_or(limit.cancelled),
        ..limit
    }
}
/// What every setter of one performance recipe shares.
struct SetterContext<'c> {
    permit: &'c dyn Permit,
    fence: &'c PowerFence<'c>,
    pace: &'c Pace,
    source: i32,
    admission: ReadAdmission,
    limit: Limit<'c>,
    /// The exchanges and setters left at the pace check.
    remaining: (u32, u32),
}
/// Managed's HyperBoost restore pair before a battery preset, with its
/// reserved power readings and intermediate independent read.
#[cfg(feature = "service-thermal-hyperboost-exit-v1")]
struct Restore {
    pair: PresetPair,
    power: [u8; 2],
    read: [u8; 2],
}
impl<P: Port> Attempt<'_, P, ReadAdmission> {
    /// One setter: its own fresh 07/8C reading, which the fence must admit,
    /// then its intent row, the send, the exact echo and its acknowledged
    /// row. `paced` checks the operation's pace before the intent row.
    #[allow(clippy::too_many_arguments)]
    async fn submit_setter(
        &mut self,
        context: &SetterContext<'_>,
        authorize: Authorize<'_, ReadAdmission>,
        power_id: u8,
        command: &RazerReport,
        (intent, acknowledged): (Progress, Progress),
        paced: bool,
        acknowledge: impl FnOnce(&[u8]) -> Option<()>,
    ) -> Option<()> {
        let (admission, permit) = (context.admission, context.permit);
        let limit = carried(permit, context.limit);
        // This setter is admitted by its own reading, not by the source an
        // earlier reading carried (`PowerFence::release`).
        context.fence.release();
        self.checkpoint(authorize, admission, limit).ok()?;
        let Some(windows) = context.fence.before_query() else {
            permit.refused(Refusal::PowerChanged);
            return None;
        };
        let power = self
            .read_power(power_id, authorize, admission, limit)
            .await?;
        // Each command needs a fresh external reading from the exact decoder,
        // never ACLineStatus alone, that agrees with Windows AC presence.
        if !context.fence.admits(power, context.source, windows) {
            permit.refused(Refusal::PowerChanged);
            return None;
        }
        // A refusal here submitted nothing: retirement settles the Prepared
        // row as known not submitted. Retirement frees the IDs reserved
        // above that were never sent.
        let (exchanges, setters) = context.remaining;
        if paced
            && !context
                .pace
                .covers(self.reader, exchanges, setters, permit.reserve(), limit)
        {
            self.completed = true;
            permit.refused(Refusal::Deadline);
            return None;
        }
        // Refused as a power change is: nothing is submitted for this setter,
        // and an earlier one keeps its acknowledged row unsettled, so nothing
        // is replayed.
        if !permit.admits_setter(limit.cancelled) {
            return None;
        }
        self.checkpoint(authorize, admission, limit).ok()?;
        permit.record(intent).ok()?;
        let limit = carried(permit, limit);
        self.checkpoint(authorize, admission, limit).ok()?;
        let mut frame = [0; FRAME_LENGTH];
        frame[1..].copy_from_slice(&command.encode());
        self.transfer(Transfer::SendMutation(frame), limit)
            .await
            .ok()?;
        // Submitted: a power change from here on makes this setter no more
        // ambiguous, so it no longer stops the recipe (`PowerFence::release`).
        context.fence.release();
        limit.wait(SETTLE).await.ok()?;
        self.checkpoint(authorize, admission, limit).ok()?;
        let (length, frame) = self.transfer(Transfer::ReceiveReply, limit).await.ok()?;
        report_id_zero_reply(length, &frame)?;
        acknowledge(&frame[1..])?;
        permit.record(acknowledged).ok()
    }
}
/// A destination's reviewed setters in submission order: its 0D/02 pair, then
/// for Custom the 0D/07 CPU and GPU levels (managed `SetCustomPerformanceAsync`).
/// The fan return to Automatic writes the same setters (`apply_fan`).
pub(super) struct Setters {
    pair: PresetPair,
    levels: Option<CustomLevelPair>,
}
impl Setters {
    pub(super) fn new(
        destination: Destination,
        reserve: &mut impl FnMut() -> Option<[u8; 2]>,
    ) -> Option<Self> {
        Some(match destination {
            Destination::Preset(preset) => Self {
                pair: PresetPair::new(reserve()?, preset)?,
                levels: None,
            },
            Destination::Custom(levels) => Self {
                pair: PresetPair::custom(reserve()?)?,
                levels: Some(CustomLevelPair::new(reserve()?, levels.cpu, levels.gpu)?),
            },
            #[cfg(feature = "service-hyperboost-v1")]
            Destination::HyperBoost => Self {
                pair: PresetPair::hyperboost_enable(reserve()?)?,
                levels: None,
            },
        })
    }
    pub(super) fn commands(&self) -> impl Iterator<Item = &RazerReport> {
        self.pair
            .commands()
            .iter()
            .chain(self.levels.iter().flat_map(|levels| levels.commands()))
    }
    /// The exact echo of setter `index`.
    pub(super) fn acknowledge(&self, index: usize, reply: &[u8]) -> Option<()> {
        match (index, &self.levels) {
            (0 | 1, _) => self.pair.acknowledge(index, reply).ok(),
            (2 | 3, Some(levels)) => levels.acknowledge(index - 2, reply).ok(),
            _ => None,
        }
    }
}
/// Fresh-power admission for one ordinary thermal operation, after managed
/// `AdmitOrdinaryThermalCommandAsync` (f6502f85). An unclassified reading needs
/// fresh Windows AC presence. A performance setter needs it on every external
/// class (`allowBattery: false`), and so does a fan setter that carries a
/// performance preset. Other fan setters need it only on unclassified power,
/// since managed admits such a classified command while Windows reports
/// battery (`allowBattery: true`). A battery preset's setters are also
/// admitted on battery, read with Windows battery
/// (`thermal_mutation::admits_class`), and so is a fan recipe that starts
/// there (`admits_fan_source`). The Windows source a reading was
/// admitted with must hold at every later checkpoint until it is released
/// (managed `OrdinarySourceUnchanged` rechecks it at submission), so losing it
/// stops before the command is sent. A performance setter releases it once
/// its SET is sent (`release`): managed admits each command on its own fresh
/// reading, so the next setter's reading decides again. A fan operation
/// keeps it to its end. Each setter's reading is bracketed by Windows samples,
/// as managed brackets its query: one before the query that must admit the
/// command (`before_query`) and one after the reply that must equal it.
pub(super) struct PowerFence<'a> {
    permit: &'a dyn Permit,
    // Whether Windows battery admits a classified reading with no check: a fan
    // command that carries no performance preset.
    unchecked: AtomicBool,
    external: AtomicBool,
    battery: AtomicBool,
    pinned: AtomicBool,
    // A performance request's resolved destination, or the one a fan return
    // to Automatic carries.
    destination: std::sync::OnceLock<Destination>,
}
impl<'a> PowerFence<'a> {
    pub(super) fn new(permit: &'a dyn Permit) -> Self {
        Self {
            permit,
            unchecked: AtomicBool::new(permit.is_fan()),
            external: AtomicBool::new(false),
            battery: AtomicBool::new(false),
            pinned: AtomicBool::new(false),
            destination: std::sync::OnceLock::new(),
        }
    }
    pub(super) fn authorize(&self) -> Option<ReadAdmission> {
        let admission = self.permit.authorize()?;
        if self.external.load(Ordering::Acquire) && !self.permit.external_presence()
            || self.battery.load(Ordering::Acquire)
                && self.permit.windows_on_battery() != Some(true)
        {
            self.permit.refused(Refusal::PowerChanged);
            return None;
        }
        Some(admission)
    }
    /// Setter-time readings are then admitted by the destination's own class
    /// rule (`thermal_mutation::admits_class`).
    pub(super) fn bind_destination(&self, destination: Destination) {
        let _ = self.destination.set(destination);
    }
    /// Every later reading must be in the first reading's class: managed pins
    /// it for a direct HyperBoost exit and for a fan transition that keeps an
    /// AC or battery selector (`EnsureThermalWritePowerAsync`,
    /// `fan_recipe::Plan::pins_class`).
    pub(super) fn pin_class(&self) {
        self.pinned.store(true, Ordering::Release);
    }
    /// A fan return to Automatic that carries a saved destination applies it
    /// through managed `SetPerformanceAsync` or `SetCustomPerformanceAsync`:
    /// from here on every reading is admitted by that destination's class
    /// rule (`thermal_mutation::admits_class`), and the Windows source seen
    /// now must hold at every later checkpoint. An ordinary destination needs
    /// Windows AC presence; a battery preset is also admitted on battery with
    /// Windows battery. False when the first reading's class `source` is not
    /// admitted with fresh Windows power.
    pub(super) fn carry(&self, destination: Destination, source: i32) -> bool {
        self.unchecked.store(false, Ordering::Release);
        let windows = self.permit.windows_on_battery();
        if !admits_class(destination, source, windows) {
            return false;
        }
        self.external
            .store(windows == Some(false), Ordering::Release);
        self.battery.store(windows == Some(true), Ordering::Release);
        self.bind_destination(destination);
        true
    }
    /// Whether the first reading's class `source` may start a fan recipe. A
    /// battery reading needs Windows battery beside it, held at every later
    /// checkpoint: a battery reading while Windows reports AC, or no known
    /// power at all, proves nothing. Managed reads no adapter on battery for
    /// a Balanced baseline and admits the command on the Windows source
    /// alone; native takes the reading there too (stricter).
    pub(super) fn admits_fan_source(&self, source: i32) -> bool {
        source != BATTERY || self.battery.load(Ordering::Acquire)
    }
    /// The admitted class and the Windows power kind it was read with.
    fn source(&self, power: Power) -> Option<(i32, Option<bool>)> {
        let windows = self.permit.windows_on_battery();
        let presence = windows == Some(false);
        let unchecked = self.unchecked.load(Ordering::Acquire) && windows == Some(true);
        Some((power.thermal_source(presence, unchecked)?, windows))
    }
    /// The class of the operation's first reading.
    pub(super) fn admit(&self, power: Power) -> Option<i32> {
        let Some((source, windows)) = self.source(power) else {
            if power == Power::Unclassified {
                self.permit.refused(Refusal::UnclassifiedBlocked);
            }
            return None;
        };
        self.external
            .store(windows == Some(false) && source != 1, Ordering::Release);
        self.battery.store(
            self.permit.is_fan() && source == BATTERY && windows == Some(true),
            Ordering::Release,
        );
        Some(source)
    }
    /// Samples Windows before a setter's 07/8C query, as managed
    /// `AdmitOrdinaryThermalCommandAsync` captures its source first. None when
    /// that sample already refuses the command, which then stops before its
    /// query: an unknown kind, or Windows battery for any destination but a
    /// battery preset (`thermal_mutation::admits_windows`). Such a sample
    /// admits no reading after an unchanged reply either; refusing here sends
    /// no query that cannot admit the command, as managed throws before
    /// querying. A fan recipe that carries no destination keeps the Windows
    /// source it was admitted with (`authorize`), so its checkpoints refuse a
    /// lost one as before.
    pub(super) fn before_query(&self) -> Option<WindowsSample> {
        let windows = self.permit.windows_on_battery();
        let admitted = match self.destination.get() {
            Some(_) if self.restores_only() => windows.is_some(),
            Some(destination) => admits_windows(*destination, windows),
            None => windows.is_some(),
        };
        admitted.then_some(WindowsSample(windows))
    }
    /// A HyperBoost exit that writes only managed's Balanced restore
    /// (`Permit::restores_only`).
    fn restores_only(&self) -> bool {
        #[cfg(feature = "service-hyperboost-v1")]
        return self.permit.restores_only();
        #[cfg(not(feature = "service-hyperboost-v1"))]
        false
    }
    /// A setter-time reading against the first reading's class `source`,
    /// with the Windows kind sampled `before` its query.
    /// Managed admits each command on its own fresh reading: an external
    /// reading that agrees with Windows AC presence, or for a battery preset
    /// Windows battery (`AdmitOrdinaryThermalCommandAsync`). A class change
    /// between setters, among full, limited, unclassified and battery,
    /// therefore continues whenever the new reading still admits the
    /// destination. What stops, with its reason:
    /// - a Windows kind after the reply that differs from the one sampled
    ///   before the query (managed `capturePowerSource() != source`). A kind
    ///   that changes and returns while the query is in flight is seen by
    ///   neither side;
    /// - a reading the destination's class rule refuses: unclassified power
    ///   for a battery preset, battery for any other destination, or a
    ///   reading that disagrees with Windows (managed refuses that command).
    ///   It is decided before `destination_holds`, so such a reading never
    ///   becomes the current class and retires no temporary override
    ///   (`battery_reading_contradicts_windows`);
    /// - any change while the class is pinned (managed
    ///   `requireExternalPowerOnDirectHyperBoostExit` and the fan acPreset);
    /// - a change after which the permit's destination no longer holds: the
    ///   request was resolved for the first class, so a profile that differs
    ///   on the new class, or a temporary override that the change retired,
    ///   no longer stands (native deviation; managed resolves once).
    ///
    /// A fan recipe that carries no destination never crosses between
    /// external power and battery: its plan was selected for the side it
    /// started on (`fan_recipe::Plan::select`). Managed lets a Balanced
    /// recipe and targets under the Performance selector go on there
    /// (`allowBattery: true`; native deviation, stricter).
    pub(super) fn admits(&self, power: Power, source: i32, before: WindowsSample) -> bool {
        let Some((current, windows)) = self.source(power) else {
            return false;
        };
        if windows != before.0 {
            return false;
        }
        let class_admitted = match self.destination.get() {
            #[cfg(feature = "service-hyperboost-v1")]
            Some(_) if self.restores_only() => {
                openblade_domain::thermal_mutation::admits_restore_class(current, windows)
            }
            Some(destination) => admits_class(*destination, current, windows),
            None if source == BATTERY => current == BATTERY && windows == Some(true),
            None => current != BATTERY,
        };
        let admitted = class_admitted
            && (current == source
                || !self.pinned.load(Ordering::Acquire) && self.permit.destination_holds(current));
        if admitted {
            self.external
                .store(windows == Some(false) && current != 1, Ordering::Release);
            self.battery.store(current == 1, Ordering::Release);
        }
        admitted
    }
    /// Ends the Windows source a performance setter was admitted with, once
    /// its SET is sent and again before the next setter's own reading.
    /// Managed checks it only between a command's admission and its
    /// submission (`OrdinarySourceUnchanged`), so a change after a submitted
    /// setter stops nothing by itself: its reply is still read, and the
    /// independent reads after the last setter confirm what firmware holds,
    /// as managed's do. The next setter is not admitted on the released
    /// source: its Windows sample before the query must admit the command,
    /// and its reading must agree with an unchanged sample after the reply
    /// (`before_query`, `admits`), as managed brackets each query.
    pub(super) fn release(&self) {
        self.external.store(false, Ordering::Release);
        self.battery.store(false, Ordering::Release);
    }
}
/// The Windows power kind sampled before a setter's 07/8C query
/// (`PowerFence::before_query`), which its reading must still see after the
/// reply (`PowerFence::admits`).
#[derive(Clone, Copy)]
pub(super) struct WindowsSample(Option<bool>);
/// One fresh 07/8C adapter query.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Power {
    /// Both levels decode and the recommended level is nonzero.
    Classified { actual: u16, recommended: u16 },
    /// A completed query that classifies nothing: a correlated FAILED or
    /// NOT_SUPPORTED rejection, or a reply whose actual level is unmapped or
    /// whose recommended level is unmapped or zero. Managed reports it as
    /// `AdapterPowerState.Unknown` with `UnclassifiedAdapterResponseAvailable`.
    /// It is never full, limited or battery power.
    Unclassified,
}
impl Power {
    fn decode(actual: u8, recommended: u8) -> Self {
        match (watts(actual), watts(recommended)) {
            (Some(actual), Some(recommended @ 1..)) => Self::Classified {
                actual,
                recommended,
            },
            _ => Self::Unclassified,
        }
    }
    /// The classified class: 0 full, 1 battery, 2 limited. Battery policy and
    /// temporary charge use only this, so unclassified power never admits them.
    pub(super) fn source(self) -> Option<i32> {
        match self {
            Self::Classified { recommended: 0, .. } | Self::Unclassified => None,
            Self::Classified { actual: 0, .. } => Some(1),
            Self::Classified {
                actual,
                recommended,
            } => Some(if actual >= recommended { 0 } else { 2 }),
        }
    }
    /// The class an ordinary thermal setter is admitted on. Every external
    /// class, unclassified (3) included, counts with fresh positive Windows AC
    /// presence: managed `AdmitOrdinaryThermalCommandAsync` requires the fresh
    /// adapter reading and the Windows external source to agree. A classified
    /// class also counts `unchecked`, when managed admits the command without
    /// any check: a fan command while Windows reports battery. Battery needs no
    /// presence; each command's own rule then needs Windows battery beside it
    /// (`PowerFence::admits`, `PowerFence::admits_fan_source`).
    pub(super) fn thermal_source(self, presence: bool, unchecked: bool) -> Option<i32> {
        match self {
            Self::Unclassified => presence.then_some(UNCLASSIFIED_EXTERNAL),
            classified => classified
                .source()
                .filter(|s| *s == 1 || presence || unchecked),
        }
    }
}
use openblade_protocol::adapter_power::{AdapterPowerQuery, watts};
// Any admission: the observation job sends it too (`fan_stop_supply`).
impl<P: Port, A: ObservationProof> Attempt<'_, P, A> {
    /// One 07/8C reading: a checkpoint, then the exchange (`exchange_power`).
    pub(super) async fn read_power(
        &mut self,
        id: u8,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> Option<Power> {
        self.checkpoint(authorize, admission, limit).ok()?;
        self.exchange_power(id, authorize, admission, limit).await
    }

    /// The 07/8C exchange alone: its SET, settle, reply checkpoint, GET and
    /// decode. The caller has passed its own checkpoint just before it.
    pub(super) async fn exchange_power(
        &mut self,
        id: u8,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> Option<Power> {
        // The protocol crate's shared 07/8C query (the guardian's too).
        let query = AdapterPowerQuery::new(id);
        let mut frame = [0; FRAME_LENGTH];
        frame[1..].copy_from_slice(&query.encode());
        let query = query.request();
        self.transfer(Transfer::SendGetter(frame), limit)
            .await
            .ok()?;
        limit.wait(SETTLE).await.ok()?;
        self.checkpoint(authorize, admission, limit).ok()?;
        let (length, frame) = self.transfer(Transfer::ReceiveReply, limit).await.ok()?;
        report_id_zero_reply(length, &frame)?;
        // A correlated terminal rejection completed the query without wattage;
        // every other validation failure is no reading at all.
        if query.is_completed_rejection(&frame[1..]) {
            return Some(Power::Unclassified);
        }
        let payload = query.validate_response(&frame[1..], Some(2)).ok()?;
        let [actual, recommended] = payload.as_slice() else {
            return None;
        };
        // Managed maps a success reply to unclassified power only with single
        // report geometry (`WindowsRazerHidSession`,
        // `UnclassifiedAdapterResponseAvailable`); without it, no reading.
        Some(Power::decode(*actual, *recommended)).filter(|power| {
            *power != Power::Unclassified
                || openblade_protocol::has_single_report_geometry(&frame[1..])
        })
    }
}

#[cfg(windows)]
pub(crate) fn native_mutation_worker(permit: Arc<dyn Permit>) -> Worker<ReadAdmission> {
    super::windows::mutation_worker(permit)
}

/// Quarantines `ids` in the pool every native worker shares
/// (`Transactions::quarantine`).
#[cfg(windows)]
pub(crate) fn quarantine_native(ids: &[u8]) {
    super::windows::quarantine(ids);
}

/// Whether `quarantine` withholds a free ID of the pool every native worker
/// shares.
#[cfg(all(test, windows))]
pub(crate) fn quarantines_native_pool(quarantine: &dyn Fn(&[u8])) -> bool {
    super::windows::quarantines_process_pool(quarantine)
}
