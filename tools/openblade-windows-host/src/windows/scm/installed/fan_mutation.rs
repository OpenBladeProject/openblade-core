//! Installed explicit fan runtime; one original custody and one global journal.
use super::*;
use crate::discovery::performance::mutation::RecordPins;
use crate::service_status::FanOverride;
use crate::thermal_history::Entry;
use openblade_domain::{
    fan_history::{CONTRACT, FanRecord},
    fan_recipe::{FanIntent, automatic_handback},
};
use serde_json::{Value, json};
#[cfg(feature = "service-fan-mutation-v2")]
#[path = "fan_settlement.rs"]
pub(super) mod settlement;
// One admitted fan request and the status it was read against.
pub(in super::super) struct FanRequest {
    pub(in super::super) caller: Caller,
    pub(in super::super) sid: String,
    pub(in super::super) request: String,
    pub(in super::super) value: Option<FanOverride>,
    pub(in super::super) settings: Option<Value>,
    pub(in super::super) deadline: Instant,
    pub(in super::super) status: Snapshot,
    // A ManualCurve step's sample, from the curve loop (`curve_loop`): the
    // step computes its per-channel targets from the saved curve it resolves
    // and writes them only over manual fans, under every admission of a
    // reconciliation step. `None` everywhere else.
    #[cfg(feature = "service-fan-curve-v1")]
    pub(in super::super) curve: Option<CurveSample>,
    // A reconciliation's drift decision, shared by its steps; `None` for
    // an explicit request.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(in super::super) transition: Option<Arc<thermal_drift::Transition>>,
}
/// What one fan step applies under the held gate (`Runtime::apply_fan_locked`).
#[derive(Clone, Copy)]
pub(super) enum FanStep {
    /// An explicit request, which stores its intent.
    Request,
    /// Saved intent at these classes; it stores nothing.
    #[cfg_attr(not(feature = "service-profile-triggers-v1"), allow(dead_code))]
    Reconcile(Classes),
    /// The second half of an explicit battery preset over a fan change
    /// OpenBlade still owns (`Cause::FanReturn`): the owner's return to
    /// Automatic in that preset's own pair, whatever fans are saved. The
    /// performance step stored the preset; this one stores nothing and
    /// replies to that step alone.
    Return(Destination),
    /// The curve loop's return of the fans its owner holds, once the change
    /// record has no room for that owner's next step or for the setting that
    /// replaces it (`curve_loop::Runtime::hand_back_curve`): Automatic fans,
    /// whatever fans are saved, as managed `RestoreOwnedAutomaticFansCoreAsync`,
    /// with the saved performance mode, as every return. It stores nothing.
    #[cfg(feature = "service-fan-curve-v1")]
    HandBack,
}
impl FanStep {
    /// The classes a step that stores nothing applies at.
    fn classes(self) -> Option<Classes> {
        match self {
            Self::Request => None,
            Self::Reconcile(classes) => Some(classes),
            Self::Return(_) => Some(Classes(1 << BATTERY)),
            // Battery too, where no curve steps. The unplug's own reconciliation
            // returns the fans only where the battery profile saves Automatic:
            // its fixed speed or Maximum may find no room over the held curve.
            #[cfg(feature = "service-fan-curve-v1")]
            Self::HandBack => Some(Classes::of([0, 2, BATTERY])),
        }
    }
    /// The preset a `Return` writes.
    fn returned(self) -> Option<Destination> {
        match self {
            Self::Return(destination) => Some(destination),
            _ => None,
        }
    }
    fn hands_back(self) -> bool {
        #[cfg(feature = "service-fan-curve-v1")]
        return matches!(self, Self::HandBack);
        #[cfg(not(feature = "service-fan-curve-v1"))]
        false
    }
}
/// A fan request refused by `Refusal::Deadline` after its intent was saved.
const FAN_DEADLINE_STORED: &str = "Fan override intent was stored. Hardware result: The remaining request time cannot cover this recipe at the measured device pace; no fan setter was submitted.";
// Managed composes `Fans could not return to Automatic with the saved Custom
// performance intent.` with ApplyScopedAsync's `Unsupported("Performance")`.
const FAN_CUSTOM_UNSUPPORTED_STORED: &str = "Fan override intent was stored. Hardware result: Fans could not return to Automatic with the saved Custom performance intent. Performance value is not supported by the verified capability table.";
const FAN_CUSTOM_UNSUPPORTED_CLEARED: &str = "Fan override was cleared. Hardware result: Fans could not return to Automatic with the saved Custom performance intent. Performance value is not supported by the verified capability table.";
const FAN_DEADLINE_CLEARED: &str = "Fan override was cleared. Hardware result: The remaining request time cannot cover this recipe at the measured device pace; no fan setter was submitted.";
/// A fan request refused by the shared thermal fence (`Refusal::ThermalPending`)
/// after its intent was saved: managed `ScopedThermalWriteBlockReason`.
const FAN_PENDING_STORED: &str = "Fan override intent was stored. Hardware result: A thermal write requires read-only reconciliation before another command can be submitted.";
const FAN_PENDING_CLEARED: &str = "Fan override was cleared. Hardware result: A thermal write requires read-only reconciliation before another command can be submitted.";
/// A return to Automatic whose performance mode or manual flag changed before
/// its first setter (`Refusal::SelectorChanged`).
const FAN_SELECTOR_CHANGED: &str = "The performance mode or the fans changed while the fans were returning to Automatic. Nothing was sent. Choose Automatic again.";
pub(super) struct FanPermit {
    storage: Arc<Storage>,
    fresh: Arc<dyn Fresh>,
    request: String,
    owner: String,
    caller_pid: u32,
    session: u32,
    sid: String,
    authentication: Option<(u32, i32)>,
    custody: Arc<dyn ReadCustody>,
    prior: Mutex<Option<Arc<FanPermit>>>,
    requested: Value,
    value: Option<FanOverride>,
    settings: Option<Value>,
    // A reconciliation of saved intent (`Runtime::apply_fan_locked`): the
    // classes it applies at (`Classes`). It stores nothing.
    reconcile: Option<Classes>,
    // The preset a hand-over returns the owned fans with (`FanStep::Return`).
    returned: Option<Destination>,
    // A hand-back of a stopped curve's fans (`FanStep::HandBack`).
    hand_back: bool,
    // The curve loop's step (`FanRequest::curve`), and the targets it
    // computed from the saved curve it resolved (`resolve_fan`).
    #[cfg(feature = "service-fan-curve-v1")]
    curve: Option<CurveSample>,
    #[cfg(feature = "service-fan-curve-v1")]
    curve_targets: Mutex<Option<[u16; 2]>>,
    // A reconciliation's own adapter reading found a classified class
    // outside its classes: nothing was accepted or written.
    unchanged: AtomicBool,
    // The classified class a reconciliation's reading found inside its classes.
    class: Mutex<Option<i32>>,
    // A reconciliation's drift decision and the exclusion it made
    // (`thermal_drift`).
    #[cfg(feature = "service-profile-triggers-v1")]
    transition: Option<Arc<thermal_drift::Transition>>,
    // Confirmed thermal drift: this request's confirmed fan write is
    // OpenBlade's own, and a possibly submitted one is settled by the next
    // reading (`record_fan`).
    #[cfg(feature = "service-profile-triggers-v1")]
    drift: Arc<Mutex<thermal_drift::Tracker>>,
    #[cfg(feature = "service-profile-triggers-v1")]
    excluded: Mutex<Option<thermal_drift::Exclusion>>,
    application: Foreground,
    proof: ReadAdmission,
    selected: Mutex<Option<(i32, Value)>>,
    // The class whose saved intent this request's reading applies
    // (`Storage::automation_class`): what owns the fans it writes
    // (`Runtime::owns_exact_fans`).
    #[cfg(feature = "service-profile-triggers-v1")]
    owned_class: Mutex<Option<i32>>,
    // The saved destination this return to Automatic applies (see `saved_preset`).
    performance: Mutex<Option<Destination>>,
    // A saved destination was left unapplied because its GPU clock effect is unsupported.
    performance_gpu: AtomicBool,
    // A return to Automatic refused because the saved Custom is unsupported.
    custom_unsupported: AtomicBool,
    // The selector an earlier owner recorded, when this request's no-op closed it.
    released: Mutex<Option<u8>>,
    // A clear on unclassified external power: no profile applies, so only an
    // owned manual fan change is handed back to firmware Automatic.
    unclassified_clear: AtomicBool,
    // Refused before storage on unclassified power, or on a battery reading
    // that Windows does not confirm (`UNCLASSIFIED_BLOCKED`).
    unclassified_blocked: AtomicBool,
    // Rejected before storage by managed's fan power policy or thermal
    // combination check (`fan_override_rejected`); replied as Failed.
    rejected: Mutex<Option<String>>,
    // The saved-policy inputs (`Storage::policy_inputs`) the last passing
    // authorization resolved.
    verified: Mutex<Option<[u8; 32]>>,
    // Refused before the first setter: the remaining request time cannot cover
    // the recipe at the measured device pace (`Refusal::Deadline`).
    deadline: AtomicBool,
    // The request's deadline (`Storage::reserve_rows`).
    until: Instant,
    // Refused before any row or setter by the shared thermal fence
    // (`Refusal::ThermalPending`): a GPU clock submission is outstanding or
    // uncertain.
    thermal_pending: AtomicBool,
    // Why nothing was sent, as the reply states it: managed's reason why no
    // fan recipe reaches the intent from the observed state
    // (`Refusal::NoFanRecipe`), or `FAN_SELECTOR_CHANGED`.
    unsent: OnceLock<&'static str>,
    // The journal had no room for this step's rows: it sent nothing.
    no_room: AtomicBool,
    gpu_fence: GpuFence,
    // The GPU clock lane's observer when the Service composes one, for a
    // reconciliation's drift decision (`observe_gpu`).
    #[cfg(feature = "service-gpu-clock-tuning-v1")]
    gpu: Option<thermal_gpu::Observer>,
    // This request returns saved manual fans to Automatic (`previousManual`).
    returning: AtomicBool,
    record: Mutex<Option<FanRecord>>,
    // The IDs the Reader pinned for `record`, until it settles (`settle_pins`).
    pins: RecordPins,
    settled: Arc<SettledPins>,
    accepted: AtomicBool,
    owned: AtomicBool,
    // This owner's request was cut before its last setter (`settlement`): it
    // owns the manual fans, but its speeds are not known to run.
    #[cfg(feature = "service-fan-mutation-v2")]
    partial: AtomicBool,
    // A competing controller ran while this request's row was open
    // (`settlement`): manual fans may be that controller's from then on, so
    // the row closes only on Automatic fans.
    #[cfg(feature = "service-fan-mutation-v2")]
    contested: AtomicBool,
    release: AtomicBool,
    prepared: AtomicBool,
    joined: AtomicBool,
    registered: AtomicBool,
    // A job of this owner's one cleanup attempt (`release`) registered: from
    // then on it may have sent the owner's reserved cleanup IDs, the
    // baseline read's included before any row, so no other admission may
    // run the attempt again.
    cleanup_registered: AtomicBool,
    fatal: Arc<Mutex<Option<&'static str>>>,
}
// A canceled/refused future which never registered a mutation worker cannot
// later submit one. Do not retain false cross-scope authority for that case.
struct FanAwaitGuard(Arc<FanPermit>);
impl Drop for FanAwaitGuard {
    fn drop(&mut self) {
        if !self.0.registered.load(Ordering::Acquire) {
            self.0.joined.store(true, Ordering::Release);
        }
    }
}
impl FanPermit {
    /// Appends `progress` under this permit's own journal admission: the
    /// owned-Stop one for its cleanup, and the request's otherwise.
    fn write(&self, progress: u8) -> io::Result<()> {
        self.write_in(progress, self.cleanup().then_some(CleanupScope::OwnedStop))
    }
    /// Appends `progress` for this owner's exact record. A cleanup row is
    /// journaled under that cleanup scope's custody admission.
    fn write_in(&self, progress: u8, cleanup: Option<CleanupScope>) -> io::Result<()> {
        self.write_row(progress, None, cleanup)
    }
    /// `write_in` with what a Reconciled row read (`settlement`).
    fn write_row(
        &self,
        progress: u8,
        reconciled: Option<openblade_domain::fan_history::Reconciled>,
        cleanup: Option<CleanupScope>,
    ) -> io::Result<()> {
        let record = self
            .record
            .lock()
            .map_err(|_| io::ErrorKind::Other)?
            .clone()
            .ok_or(io::ErrorKind::PermissionDenied)?;
        let entry = Entry {
            tfc: None,
            battery: None,
            request: self.request.clone(),
            owner: self.owner.clone(),
            user_sid: String::new(),
            caller_pid: self.caller_pid,
            session: self.session,
            requested: None,
            destination: 0,
            intent: record.hash()?,
            progress,
            fan: Some(record),
            reconciled,
        };
        self.storage
            .record_fan(entry, cleanup, self.until)
            .inspect_err(|e| {
                if let Some(reason) = crate::thermal_history::capacity_reason(e) {
                    let _ = self.unsent.set(reason);
                }
                if crate::thermal_history::known_capacity_refusal(e) {
                    self.no_room.store(true, Ordering::Release);
                }
                remember_failure(&self.fatal, e);
            })
    }
    /// Queues the record's pins for the next Reader to unpin. Called only
    /// after a durable row closes the record: its own 50, 51 or 6, or a newer
    /// owner's 30 or 50 (`supersede_prior`). From then on nothing sends the
    /// record's IDs: owned Stop and the settle-only permit act only for the
    /// current owner, and the journal checks later battery IDs against the
    /// current owner's alone. A sent ID stays quarantined after unpinning.
    /// The pins move to the queue, so a second call queues nothing.
    fn settle_pins(&self) {
        self.settled.settle(&self.pins);
    }
    /// Drops the earlier owner once this request's 30 or 50 row has replaced
    /// it, and settles its record. It no longer owns anything, so owned Stop
    /// can never select it with cleanup IDs that are about to be unpinned.
    fn supersede_prior(&self) -> io::Result<()> {
        if let Some(prior) = self.prior.lock().map_err(|_| io::ErrorKind::Other)?.take() {
            prior.owned.store(false, Ordering::Release);
            prior.settle_pins();
        }
        Ok(())
    }
    /// The saved destination a return to Automatic applies, resolved as a
    /// performance request resolves it. Managed writes every destination there
    /// (`ApplyDirectAutomaticFanTransitionOutcomeAsync`). A configured GPU
    /// clock effect has no native writer, so then the observed selector is kept.
    /// `profile` is the resolution at `power` the caller read.
    fn saved_preset(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<Option<Destination>> {
        // A temporary override kept for another class has expired for both
        // reads (Storage expires it in each), as for a performance request.
        let desired = self.storage.desired(power, profile)?;
        if self.storage.gpu_incomplete(power, profile)? {
            return Ok(None);
        }
        Ok(desired.map(|(p, _)| p))
    }
    /// Why this explicit request, planned as `save`, has no room over the fans
    /// the journal holds (`Storage::held_fans_refusal`). One that selects no
    /// fan settings writes nothing and needs none, except a clear on
    /// unclassified power, which hands the held fans back.
    fn held_fans_refusal(
        &self,
        save: &crate::installed::readiness::thermal_storage::FanSave,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<Option<&'static str>> {
        let hands_back = power == UNCLASSIFIED_EXTERNAL && self.value.is_none();
        let manual = match &save.settings {
            _ if hands_back => false,
            Some(settings) => saved_intent(settings).is_some_and(FanIntent::manual),
            None => return Ok(None),
        };
        let custom = !hands_back
            && !manual
            && save.leaving_manual
            && matches!(
                self.saved_preset(power, profile)?,
                Some(Destination::Custom(_))
            );
        self.storage
            .held_fans_refusal(&self.requested, manual, custom)
    }
    /// `resolve_fan` for a hand-over (`FanStep::Return`): Automatic fans with
    /// `destination`. The saved fans stay as they are, and every admission from
    /// here on needs both still saved, as a request's do (`authorize`,
    /// `destination_holds`). Nothing is stored, so the override document is
    /// checked as a save would check it.
    fn resolve_return(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
        destination: Destination,
    ) -> io::Result<Option<(FanIntent, Option<Destination>)>> {
        self.storage.verify_overrides()?;
        self.accepted.store(true, Ordering::Release);
        let settings = self.storage.desired_fan(power, profile)?;
        self.returning.store(true, Ordering::Release);
        *self.performance.lock().map_err(|_| io::ErrorKind::Other)? = Some(destination);
        *self.selected.lock().map_err(|_| io::ErrorKind::Other)? =
            Some((power, settings.unwrap_or(Value::Null)));
        Ok(FanIntent::checked(0, 3700).map(|intent| (intent, Some(destination))))
    }
    /// Whether the Service composes the GPU clock lane
    /// (`Runtime::gpu_lane_composed`): the reconciliation's drift decision
    /// compares the intent, and looks at the offsets, as its performance step
    /// does.
    fn gpu_lane_composed(&self) -> bool {
        #[cfg(feature = "service-gpu-clock-tuning-v1")]
        return self.gpu.is_some();
        #[cfg(not(feature = "service-gpu-clock-tuning-v1"))]
        false
    }
    /// The drift decision's look at the GPU lane at class `power`, as the
    /// performance step's (`RequestPermit::observe_gpu`): this step may
    /// decide first, and keeps nothing for a half it does not take.
    #[cfg(feature = "service-profile-triggers-v1")]
    fn observe_gpu(&self, power: i32) -> io::Result<thermal_drift::Observed> {
        #[cfg(feature = "service-gpu-clock-tuning-v1")]
        return Ok(self
            .gpu
            .as_ref()
            .map_or(thermal_drift::Observed::NoOffsets, |observer| {
                observer.observe(power)
            }));
        #[cfg(not(feature = "service-gpu-clock-tuning-v1"))]
        {
            let _ = power;
            Ok(thermal_drift::Observed::NoOffsets)
        }
    }
    fn observe_power(&self, power: i32) -> io::Result<()> {
        let generation = self
            .fresh
            .power_generation()
            .ok_or(io::ErrorKind::PermissionDenied)?;
        self.storage.observe_power(power, generation)
    }
    fn override_rejected(&self, power: i32) -> io::Result<Option<String>> {
        override_rejected(
            &self.storage,
            self.fresh.as_ref(),
            self.value.as_ref(),
            power,
        )
    }
}
/// Managed's checks in `SetFanOverrideCoreAsync`, run on classified power
/// before the fan override `value` is stored, against managed's power source
/// (`managed_power_source`): an external reading under Windows battery is
/// checked as Battery. Unclassified power keeps its own admission
/// (`CanAdmitUnclassifiedExternalControl`).
fn override_rejected(
    storage: &Storage,
    fresh: &dyn Fresh,
    value: Option<&FanOverride>,
    power: i32,
) -> io::Result<Option<String>> {
    let Some(power) = managed_power_source(power, fresh) else {
        return Ok(None);
    };
    let Some((profile_performance, profile_fans)) = storage.profile_thermal(power)? else {
        return Ok(None);
    };
    let performance = storage
        .current_performance_override(power)?
        .unwrap_or(profile_performance);
    Ok(fan_override_rejected(
        value.map(|v| i32::from(v.value)),
        performance,
        profile_fans,
        power,
    ))
}
/// A fan request whose fresh admission refused before anything was accepted.
const FAN_ADMISSION_UNAVAILABLE: &str = "Current fan admission is unavailable.";
#[cfg(feature = "service-profile-triggers-v1")]
impl Runtime {
    /// Managed `ExecuteScopedMutationAsync` for an explicit fan request while
    /// the low-power gate is set: the override is validated and stored as
    /// `FanPermit::resolve_fan` stores it at a battery reading, and nothing is
    /// read or submitted. The reply is managed's committed message with its
    /// per-write refusal (`deferred_fan`), and the pair owes a reconciliation
    /// for the first report after the gate clears
    /// (`Runtime::owe_stored_intent`). Only Windows battery classifies power
    /// without an adapter reading (`triggers::deferred_store_refusal`).
    ///
    /// An owned fan change not yet handed back stores nothing: its
    /// continuity is proved by a write admission, which the gate refuses, and
    /// the handback it owes needs a write.
    fn store_fan_deferred(
        &self,
        store: super::triggers::DeferredStore<'_>,
        value: Option<FanOverride>,
        settings: Option<Value>,
    ) -> io::Result<Outcome> {
        use super::triggers::DeferredRefusal;
        match super::triggers::deferred_store_refusal(store.fresh) {
            Some(DeferredRefusal::Admission) => {
                return Ok(Outcome::blocked(FAN_ADMISSION_UNAVAILABLE));
            }
            Some(DeferredRefusal::Unclassified) => {
                return Ok(Outcome::blocked(UNCLASSIFIED_BLOCKED));
            }
            None => {}
        }
        if store.storage.outstanding_fan() {
            return Ok(Outcome::blocked(FAN_HANDBACK_OWED));
        }
        let storage = store.storage;
        match self.store_fan_now(store, value, settings) {
            Err(error) if is_fatal_admission(&error) => Err(error),
            Err(_) if storage.reads_refused() => Ok(Outcome::blocked(QUARANTINE_BLOCKED)),
            Err(_) => Ok(Outcome::blocked(FAN_NOT_ACCEPTED)),
            stored => stored,
        }
    }
    /// Every check and read of the store first, including the settings the
    /// save leaves (`Storage::plan_fan_save`), then the save and the debt
    /// together: an error before the save stores nothing, and nothing after
    /// it can fail.
    fn store_fan_now(
        &self,
        store: super::triggers::DeferredStore<'_>,
        value: Option<FanOverride>,
        settings: Option<Value>,
    ) -> io::Result<Outcome> {
        let super::triggers::DeferredStore {
            storage,
            fresh,
            application,
            pair,
        } = store;
        let generation = fresh
            .power_generation()
            .ok_or(io::ErrorKind::PermissionDenied)?;
        storage.observe_power(BATTERY, generation)?;
        if let Some(message) = override_rejected(storage, fresh, value.as_ref(), BATTERY)? {
            return Ok(rejected_outcome(&message));
        }
        // A saved document the domain decoder refuses stores nothing.
        let layer = storage.profile_layer(application)?;
        let profile = layer.at(BATTERY)?;
        let profile = profile.as_ref();
        let plan = storage.plan_fan_save(value.as_ref(), settings.as_ref(), BATTERY, profile)?;
        // Managed's return to Automatic from saved manual intent
        // (`ApplyDirectAutomaticFanTransitionOutcomeAsync`) applies the saved
        // preset first, and its gate refuses that step: the reply names the
        // preset, as `FanPermit::resolve_fan` carries it.
        let returning = if plan.leaving_manual && plan.settings.as_ref().is_some_and(automatic) {
            match storage.desired(BATTERY, profile)? {
                Some((destination, _)) => Some(destination.name()),
                None if storage.custom_unsupported(BATTERY, profile)? => Some("Custom"),
                None => None,
            }
        } else {
            None
        };
        let cleared = value.is_none();
        storage.save_fan(value, settings, BATTERY)?;
        self.owe_stored_intent(pair);
        Ok(deferred_fan(cleared, returning))
    }
}
/// The fan intent saved `settings` name. With `service-fan-curve-v1`,
/// ManualCurve is the curve's (`FanIntent::CURVE`), which only the curve
/// plan writes; without it, ManualCurve has no native recipe.
fn saved_intent(settings: &Value) -> Option<FanIntent> {
    let mode = settings["mode"].as_u64().unwrap_or(255) as u8;
    let rpm = settings["fixedSpeedRpm"].as_u64().unwrap_or(0) as u16;
    if cfg!(feature = "service-fan-curve-v1") {
        FanIntent::requested(mode, rpm)
    } else {
        FanIntent::checked(mode, rpm)
    }
}
/// One curve-loop sample (`FanRequest::curve`): the raw readings, which
/// alone decide a fail-safe maximum, and the filtered readings an ordinary
/// target follows (`fan_curve::targets`).
#[cfg(feature = "service-fan-curve-v1")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) struct CurveSample {
    pub(in super::super) raw: openblade_domain::fan_curve::Temperatures,
    pub(in super::super) filtered: openblade_domain::fan_curve::Temperatures,
}
/// A curve step's per-channel targets, fan 1 (CPU) then fan 2 (GPU), and
/// whether they are the fail-safe maximum.
#[cfg(feature = "service-fan-curve-v1")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CurveTargets {
    pub(super) pair: [u16; 2],
    pub(super) fail_safe: bool,
}
/// The targets saved ManualCurve `settings` give `sample`, managed
/// `CalculateManualFanCurveTargets` over the 0581's standard range
/// (2,000 to 5,400 RPM in 100 RPM steps, every preset). `None` for a curve
/// managed's validation refuses.
#[cfg(feature = "service-fan-curve-v1")]
pub(super) fn curve_targets(settings: &Value, sample: CurveSample) -> Option<CurveTargets> {
    use openblade_domain::fan_curve::{self, Curve, CurvePoint, SpeedRange};
    let curve = &settings["manualCurve"];
    let points = |key: &str| -> Option<Vec<CurvePoint>> {
        curve[key]
            .as_array()?
            .iter()
            .map(|point| {
                Some(CurvePoint {
                    temperature_celsius: i32::try_from(point["temperatureCelsius"].as_i64()?)
                        .ok()?,
                    speed_rpm: i32::try_from(point["speedRpm"].as_i64()?).ok()?,
                })
            })
            .collect()
    };
    let (cpu, gpu) = (points("cpu")?, points("gpu")?);
    let curve = Curve::new(&cpu, &gpu, curve["useHigherTemperatureForBoth"].as_bool()?)?;
    let targets = fan_curve::targets(&curve, sample.raw, sample.filtered, SpeedRange::STANDARD)?;
    let rpm = |value: i32| u16::try_from(value).ok();
    Some(CurveTargets {
        pair: [rpm(targets.fan1_rpm)?, rpm(targets.fan2_rpm)?],
        fail_safe: targets.fail_safe,
    })
}
/// The fan owner the curve loop steps for (`Runtime::curve_owner`): its
/// pair, its journal id, the saved settings it wrote at its class and the
/// per-channel targets its v4 record holds.
#[cfg(feature = "service-fan-curve-v1")]
pub(super) struct CurveOwner {
    pub(super) sid: String,
    pub(super) session: u32,
    pub(super) request: String,
    pub(super) settings: Value,
    pub(super) targets: [u16; 2],
    pub(super) storage: Arc<Storage>,
}
/// Whether fan `settings` decode to an Automatic intent.
#[cfg(feature = "service-profile-triggers-v1")]
fn automatic(settings: &Value) -> bool {
    FanIntent::checked(
        settings["mode"].as_u64().unwrap_or(255) as u8,
        settings["fixedSpeedRpm"].as_u64().unwrap_or(0) as u16,
    )
    .is_some_and(|intent| !intent.manual())
}
/// Managed's reply for a fan override its own checks reject.
fn rejected_outcome(message: &str) -> Outcome {
    Outcome {
        status: 3,
        message: format!("The requested intent was rejected: {message}"),
    }
}
/// The reply of an explicit fan request whose intent was stored while the
/// low-power gate was set: the committed message, a refused return to
/// Automatic with the saved preset `returning` names, and managed's per-write
/// refusal (`LOW_POWER_STEP`).
#[cfg(feature = "service-profile-triggers-v1")]
fn deferred_fan(cleared: bool, returning: Option<&str>) -> Outcome {
    let committed = if cleared {
        "Fan override was cleared."
    } else {
        "Fan override intent was stored."
    };
    let returning = returning.map_or(String::new(), |name| {
        format!("Fans could not return to Automatic with the saved {name} performance intent. ")
    });
    Outcome::blocked(format!(
        "{committed} Hardware result: {returning}{}",
        super::triggers::LOW_POWER_STEP
    ))
}
/// Managed `ControlCoordinator.Unsupported("Fans")`: a manual target above the
/// model's maximum. Managed stores the intent before this refusal; native's
/// stored intent and journal hold no such target, so it stores nothing.
const FAN_VALUE_UNSUPPORTED: &str = "Fans value is not supported by the verified capability table.";
/// A fan request that stored nothing: admission or persistence failed.
const FAN_NOT_ACCEPTED: &str =
    "Fan intent was not accepted; fresh admission or persistence did not complete.";
/// An explicit preset's return of the owned fans (`FanStep::Return`) that
/// ended before it was admitted: the request carried no fan intent.
const FAN_RETURN_NOT_STARTED: &str = "The fans were not returned to Automatic, because fresh admission did not complete; no fan setter was submitted.";
/// A fan request in low power while an owned fan change still owes its
/// handback to firmware Automatic (`Runtime::store_fan_deferred`).
#[cfg(feature = "service-profile-triggers-v1")]
const FAN_HANDBACK_OWED: &str = "Fan intent was not stored: OpenBlade still owns a fan change that has not been handed back to firmware Automatic, and the laptop is in a low-power transition.";
impl FanPermit {
    /// Whether a reconciliation of the saved ManualCurve `settings` finds a
    /// running curve over the manual fans of `baseline`: this user's fan
    /// owner exactly owns a curve (`exactly_owned_curve`) and wrote exactly
    /// those settings, so its record is that curve's. The fans count as
    /// OpenBlade's own as the tracker stood before this reconciliation's
    /// reading was judged (`Transition::owned_manual_fans`): that judgment
    /// makes fans showing the saved mode OpenBlade's own again, which would
    /// adopt a fan change made outside OpenBlade. The class is not compared:
    /// the loop steps on every external class. A curve entry from any other
    /// state, a changed curve and an explicit request are not matched. A loop
    /// step never asks: it resolves its own targets first.
    #[cfg(feature = "service-fan-curve-v1")]
    fn curve_running(&self, settings: &Value, baseline: ObservedPerformance) -> io::Result<bool> {
        if self.reconcile.is_none() || baseline.projection().1 == 0 {
            return Ok(false);
        }
        let fans_owned = self
            .transition
            .as_ref()
            .is_some_and(|transition| transition.owned_manual_fans());
        let prior = self.prior.lock().map_err(|_| io::ErrorKind::Other)?;
        let Some(owner) = prior.as_ref() else {
            return Ok(false);
        };
        Ok(
            exactly_owned_curve(owner, fans_owned)?.is_some_and(|curve| {
                curve.sid == self.sid
                    && curve.session == self.session
                    && curve.settings == *settings
            }),
        )
    }
    /// The curve this permit holds as the fan owner: its v4 record names the
    /// curve with its targets, all of them sent, it has not been handed back,
    /// and its store still owes the handback.
    #[cfg(feature = "service-fan-curve-v1")]
    fn held_curve(&self) -> io::Result<Option<CurveOwner>> {
        if !self.owned.load(Ordering::Acquire)
            || self.partial.load(Ordering::Acquire)
            || self.release.load(Ordering::Acquire)
            || !self.storage.outstanding_fan()
        {
            return Ok(None);
        }
        let record = self.record.lock().map_err(|_| io::ErrorKind::Other)?;
        let Some(record) = record.as_ref().filter(|record| record.intent.curve()) else {
            return Ok(None);
        };
        let Some(targets) = record.targets else {
            return Ok(None);
        };
        let selected = self.selected.lock().map_err(|_| io::ErrorKind::Other)?;
        let Some((_, settings)) = selected.as_ref() else {
            return Ok(None);
        };
        Ok(Some(CurveOwner {
            sid: self.sid.clone(),
            session: self.session,
            request: self.request.clone(),
            settings: settings.clone(),
            targets,
            storage: self.storage.clone(),
        }))
    }
}
/// Managed `IsExactFanIntentOwned` for a running ManualCurve, the one rule
/// the loop's admission (`Runtime::owned_curve`) and a reconciliation's
/// running-curve match (`FanPermit::curve_running`) share: `owner` holds a
/// curve (`FanPermit::held_curve`), and a reading confirmed its manual fans
/// as OpenBlade's own with no fan change outside OpenBlade since
/// (`fans_owned`, `Tracker::owns_manual_fans`). Managed clears the curve's
/// targets whenever it observes unowned fans; without this the loop would
/// trust targets the fans no longer run.
#[cfg(feature = "service-fan-curve-v1")]
fn exactly_owned_curve(owner: &FanPermit, fans_owned: bool) -> io::Result<Option<CurveOwner>> {
    if !fans_owned {
        return Ok(None);
    }
    owner.held_curve()
}
impl Permit for FanPermit {
    fn thermal_fenced(&self, budget: std::time::Duration) -> bool {
        self.gpu_fence.as_ref().is_some_and(|fenced| fenced(budget))
    }
    fn refused(&self, cause: Refusal) {
        match cause {
            Refusal::UnclassifiedBlocked => {
                self.unclassified_blocked.store(true, Ordering::Release);
            }
            Refusal::Deadline => self.deadline.store(true, Ordering::Release),
            Refusal::ThermalPending => self.thermal_pending.store(true, Ordering::Release),
            Refusal::NoFanRecipe(Some(reason)) => {
                let _ = self.unsent.set(reason);
            }
            Refusal::SelectorChanged => {
                let _ = self.unsent.set(FAN_SELECTOR_CHANGED);
            }
            _ => {}
        }
    }
    fn destination_holds(&self, power: i32) -> bool {
        // Owned Stop hands back to Automatic under the owner's selector, with
        // the same commands on every external class.
        if self.cleanup() {
            return true;
        }
        (|| -> io::Result<bool> {
            let Some((_, settings)) = self
                .selected
                .lock()
                .map_err(|_| io::ErrorKind::Other)?
                .clone()
            else {
                return Ok(false);
            };
            // A synthesized unclassified-clear handback has no saved settings
            // to compare: like owned Stop it hands back to Automatic on every
            // external class, as managed continues it. Only a carried preset
            // must still hold; a selector-2 handback without one is pinned by
            // the power fence instead.
            self.observe_power(power)?;
            let returning = self.returning.load(Ordering::Acquire);
            if settings.is_null() && !returning {
                return Ok(true);
            }
            // Resolved again from the saved profiles as they are now.
            let layer = self.storage.profile_layer(&self.application)?;
            let profile = layer.at(power)?;
            if !settings.is_null()
                && self.storage.desired_fan(power, profile.as_ref())? != Some(settings)
            {
                return Ok(false);
            }
            if !returning {
                return Ok(true);
            }
            let performance = *self.performance.lock().map_err(|_| io::ErrorKind::Other)?;
            Ok(self.saved_preset(power, profile.as_ref())? == performance)
        })()
        .inspect_err(|e| remember_failure(&self.fatal, e))
        .unwrap_or(false)
    }
    fn mutation_registered(&self) {
        self.registered.store(true, Ordering::Release);
        if self.release.load(Ordering::Acquire) {
            self.cleanup_registered.store(true, Ordering::Release);
        }
    }
    fn windows_on_battery(&self) -> Option<bool> {
        self.fresh.on_battery()
    }
    fn result_admitted(&self, expected: ReadAdmission) -> bool {
        if self.cleanup() && matches!(self.storage.progress(), Some(50 | 51)) {
            return verify_retained_failure(&self.fatal).is_ok()
                && self.fresh.verify_health().is_ok()
                && self.fresh.authorize_owned_stop() == Some(expected)
                && expected == self.proof;
        }
        self.authorize() == Some(expected)
    }
    fn is_fan(&self) -> bool {
        true
    }
    fn cleanup(&self) -> bool {
        self.release.load(Ordering::Acquire)
    }
    fn append_pace(&self) -> Option<std::time::Duration> {
        self.storage.append_pace()
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        verify_retained_failure(&self.fatal).ok()?;
        self.fresh
            .verify_health()
            .inspect_err(|e| remember_failure(&self.fatal, e))
            .ok()?;
        let proof = if self.cleanup() {
            if !self.owned.load(Ordering::Acquire) {
                return None;
            }
            self.fresh.authorize_owned_stop()
        } else {
            self.fresh.authorize()
        };
        if proof != Some(self.proof) {
            return None;
        }
        // Saved policy is request admission, never the release provenance of a
        // positively established owner. Cleanup preserves newer saved intent.
        if self.cleanup() {
            self.storage.verify_fan_configuration().ok()?;
        }
        if !self.cleanup()
            && let Some((source, settings)) = &*self.selected.lock().ok()?
        {
            // Saved policy is resolved again only when one of its inputs
            // changed since the last check that passed: every checkpoint still
            // reads them, but unchanged bytes are not parsed again. The inputs
            // are read first, so a change during the check is seen next time.
            let inputs = self.storage.policy_inputs().ok()?;
            if *self.verified.lock().ok()? != Some(inputs) {
                let layer = self.storage.profile_layer(&self.application).ok()?;
                let profile = layer.at(*source).ok()?;
                // A synthesized handback (null settings) needs saved fan intent
                // to stay cleared; any other selection needs it unchanged.
                if self
                    .storage
                    .desired_fan(*source, profile.as_ref())
                    .ok()?
                    .as_ref()
                    != Some(settings).filter(|s| !s.is_null())
                {
                    return None;
                }
                // The preset carried by a return to Automatic is saved policy
                // too: every setter needs it to remain the current destination.
                if let Some(destination) = *self.performance.lock().ok()?
                    && self.saved_preset(*source, profile.as_ref()).ok()? != Some(destination)
                {
                    return None;
                }
                *self.verified.lock().ok()? = Some(inputs);
            }
        }
        // A convergence attempt's or curve step's scope closes at Stop or at
        // a refusal (`thermal_drift::Scope::open`). It admits that step's own
        // writes: owned Stop's handback of the owner the step made is
        // admitted above, as every owner's is.
        #[cfg(feature = "service-profile-triggers-v1")]
        if !self.cleanup() && self.transition.as_ref().is_some_and(|t| !t.open()) {
            return None;
        }
        proof
    }
    fn resolve(
        &self,
        _: i32,
        _: ObservedPerformance,
        _: &AtomicBool,
    ) -> io::Result<Option<Destination>> {
        Ok(None)
    }
    fn resolve_fan(
        &self,
        power: i32,
        baseline: ObservedPerformance,
    ) -> io::Result<Option<(FanIntent, Option<Destination>)>> {
        if self.authorize().is_none() {
            return Ok(None);
        }
        // Managed `CanAdmitUnclassifiedExternalControl` needs confirmed
        // HyperBoost to be inactive; nothing is stored or written.
        // Managed applies saved intent only on classified power, so a
        // reconciliation that finds the adapter unclassified writes nothing.
        if power == UNCLASSIFIED_EXTERNAL
            && (self.reconcile.is_some() || baseline == ObservedPerformance::HyperBoostObserved)
        {
            self.unclassified_blocked.store(true, Ordering::Release);
            return Ok(None);
        }
        if battery_reading_contradicts_windows(power, self.fresh.as_ref()) {
            self.unclassified_blocked.store(true, Ordering::Release);
            return Ok(None);
        }
        self.observe_power(power)?;
        // A reconciliation applies only at the classes its trigger changed.
        if self
            .reconcile
            .is_some_and(|classes| !classes.contains(power))
        {
            self.unchanged.store(true, Ordering::Release);
            return Ok(None);
        }
        *self.class.lock().map_err(|_| io::ErrorKind::Other)? = Some(power);
        #[cfg(feature = "service-profile-triggers-v1")]
        {
            *self.owned_class.lock().map_err(|_| io::ErrorKind::Other)? =
                Some(self.storage.automation_class(power)?);
        }
        // A reconciliation validates no override, as managed
        // `ApplyFullTransitionAsync` does not.
        if self.reconcile.is_none()
            && let Some(message) = self.override_rejected(power)?
        {
            *self.rejected.lock().map_err(|_| io::ErrorKind::Other)? = Some(message);
            return Ok(None);
        }
        // One resolution for this step: saving the fan override below changes
        // no profile, and every later setter resolves again
        // (`destination_holds`, `authorize`).
        let layer = self.storage.profile_layer(&self.application)?;
        let profile = layer.at(power)?;
        let profile = profile.as_ref();
        if let Some(destination) = self.returned {
            return self.resolve_return(power, profile, destination);
        }
        // Managed applies the saved preset only when fans leave saved manual
        // intent (`previousManual` in ApplyFanControlTransitionCoreOutcomeAsync).
        // A reconciliation's trigger has already changed that intent, so it
        // reads the fans firmware reports instead, as its order does
        // (`DeviceSubsystemOrder.ForTransition`). It stores nothing, so the
        // override document is checked as a save would check it.
        // An explicit request reads everything its save leaves before the save
        // commits (`Storage::plan_fan_save`), so settings the domain decoder
        // refuses store nothing.
        let (leaving_manual, saved) = match self.reconcile {
            Some(_) => {
                self.storage.verify_overrides()?;
                (baseline.projection().1 != 0, None)
            }
            None => {
                let plan = self.storage.plan_fan_save(
                    self.value.as_ref(),
                    self.settings.as_ref(),
                    power,
                    profile,
                )?;
                // Over held fans the journal cannot roll. A request it has no
                // room for would change the saved fans and not the running
                // ones, so it stores nothing.
                if let Some(reason) = self.held_fans_refusal(&plan, power, profile)? {
                    let _ = self.unsent.set(reason);
                    return Ok(None);
                }
                self.storage
                    .save_fan(self.value.clone(), self.settings.clone(), power)?;
                (plan.leaving_manual, Some(plan.settings))
            }
        };
        self.accepted.store(true, Ordering::Release);
        if power == UNCLASSIFIED_EXTERNAL && self.value.is_none() {
            // Managed `ExecuteScopedMutationAsync`: with no profile to apply, a
            // clear hands back only an owned manual fan change, through
            // `RestoreOwnedAutomaticFansCoreAsync` (Automatic, no saved preset),
            // and otherwise writes nothing.
            self.unclassified_clear.store(true, Ordering::Release);
            if !self.storage.outstanding_fan() {
                return Ok(None);
            }
            *self.selected.lock().map_err(|_| io::ErrorKind::Other)? = Some((power, Value::Null));
            return Ok(FanIntent::checked(0, 3700).map(|i| (i, None)));
        }
        let settings = match saved {
            Some(settings) => settings,
            None => self.storage.desired_fan(power, profile)?,
        };
        // Before the plan: managed resolves its write exclusions before it
        // tries a subsystem.
        #[cfg(feature = "service-profile-triggers-v1")]
        if let Some(transition) = &self.transition
            && let Some(exclusion) = transition.decide(
                baseline,
                drift_intent(&self.storage, power, profile, self.gpu_lane_composed())?,
                &|| self.observe_gpu(power),
            )?
        {
            *self.excluded.lock().map_err(|_| io::ErrorKind::Other)? = Some(exclusion);
            return Ok(None);
        }
        if self.hand_back {
            // A mode chosen over held fans waits for their return. One that
            // native cannot apply is `None`, and the fans return without it.
            let performance = self.saved_preset(power, profile)?;
            self.returning.store(true, Ordering::Release);
            *self.performance.lock().map_err(|_| io::ErrorKind::Other)? = performance;
            *self.selected.lock().map_err(|_| io::ErrorKind::Other)? =
                Some((power, settings.unwrap_or(Value::Null)));
            return Ok(FanIntent::checked(0, 3700).map(|intent| (intent, performance)));
        }
        let Some(settings) = settings else {
            return Ok(None);
        };
        let intent = saved_intent(&settings);
        // A curve step applies only while the saved intent is still the curve:
        // a profile switch away from it leaves the step nothing to write, and
        // the new intent applies through its own reconciliation.
        #[cfg(feature = "service-fan-curve-v1")]
        if let Some(sample) = self.curve {
            if !intent.is_some_and(FanIntent::curve) {
                return Ok(None);
            }
            // The step's targets follow the curve saved now, never one the
            // loop read earlier; a curve that cannot be read writes nothing.
            let Some(targets) = curve_targets(&settings, sample) else {
                return Ok(None);
            };
            *self
                .curve_targets
                .lock()
                .map_err(|_| io::ErrorKind::Other)? = Some(targets.pair);
        } else if intent.is_some_and(FanIntent::curve) && self.curve_running(&settings, baseline)? {
            // Managed `FanModeMatches` (`InitiallyMatching`): the fans already
            // run this curve, so the reconciliation writes nothing to them
            // and the loop keeps stepping.
            self.unchanged.store(true, Ordering::Release);
            return Ok(None);
        }
        let returning = leaving_manual && intent.is_some_and(|i| !i.manual());
        self.returning.store(returning, Ordering::Release);
        let performance = if returning {
            self.saved_preset(power, profile)?
        } else {
            None
        };
        // Managed applies the saved Custom through
        // `ApplyDirectAutomaticFanTransitionOutcomeAsync`; its capability check
        // refuses unsupported settings before any write, so fans stay manual and
        // the reply says why. The fan intent above is still saved.
        if returning && performance.is_none() && self.storage.custom_unsupported(power, profile)? {
            self.custom_unsupported.store(true, Ordering::Release);
            *self.selected.lock().map_err(|_| io::ErrorKind::Other)? = Some((power, settings));
            return Ok(None);
        }
        if returning && performance.is_none() {
            self.performance_gpu.store(
                self.storage.gpu_incomplete(power, profile)?,
                Ordering::Release,
            );
        }
        *self.performance.lock().map_err(|_| io::ErrorKind::Other)? = performance;
        *self.selected.lock().map_err(|_| io::ErrorKind::Other)? = Some((power, settings));
        // The Reader selects the plan; an Automatic intent without one may still
        // be firmware's own state (`automatic_handback`), which writes nothing.
        Ok(intent.map(|i| (i, performance)))
    }
    fn confirm_fan_noop(&self, _source: i32, baseline: ObservedPerformance) -> io::Result<()> {
        self.authorize().ok_or(io::ErrorKind::PermissionDenied)?;
        // An explicit reply publishes this observation. Its HyperBoost state now
        // decodes beside the observation-only capability record, but Automatic
        // under an observed HyperBoost is not admitted natively
        // (docs/windows-native-thermal-mutation.md), so the explicit path stays
        // fenced, as before; owned Stop settles it and replies nothing.
        if baseline == ObservedPerformance::HyperBoostObserved {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut prior = self.prior.lock().map_err(|_| io::ErrorKind::Other)?;
        if let Some(owner) = prior.as_ref() {
            let record = owner
                .record
                .lock()
                .map_err(|_| io::ErrorKind::Other)?
                .clone()
                .ok_or(io::ErrorKind::PermissionDenied)?;
            // Neither the owner's selector nor its power source is compared:
            // Automatic fans are firmware's own handback state under any stock
            // selector and source, and managed's
            // `ExactFanControlOwnership.ObserveTopology` clears ownership on any
            // confirmed Automatic. Writing the old selector back first would be
            // an intermediate write with no firmware reason. The 51 row repeats
            // the owner's exact record, including its recorded source.
            if !owner.owned.load(Ordering::Acquire)
                || owner.release.load(Ordering::Acquire)
                || !openblade_domain::fan_history::closes_observed(&record.contract)
                || !automatic_handback(baseline)
                || self.storage.pending()
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            // Fresh explicit request authority, exact retained original owner bytes.
            // 51 is v3's independently observed Automatic proof: no setter ACKs.
            owner.write(51)?;
            owner.owned.store(false, Ordering::Release);
            owner.settle_pins();
            *self.released.lock().map_err(|_| io::ErrorKind::Other)? = Some(record.selector);
        }
        prior.take();
        Ok(())
    }
    fn fan_record(&self) -> Option<FanRecord> {
        self.record.lock().ok()?.clone().or_else(|| {
            Some(FanRecord {
                contract: if cfg!(feature = "service-battery-policy-v1") {
                    CONTRACT
                } else {
                    openblade_domain::fan_history::PREVIOUS_CONTRACT
                }
                .into(),
                requested: self.requested.clone(),
                intent: FanIntent::checked(0, 3700)?,
                selector: 0,
                entry: false,
                source: 0,
                preflight: [[0; 2]; 2],
                ids: Vec::new(),
                cleanup: Vec::new(),
                custom: None,
                targets: None,
            })
        })
    }
    #[cfg(feature = "service-fan-curve-v1")]
    fn curve_step(&self) -> Option<[u16; 2]> {
        *self.curve_targets.lock().ok()?
    }
    fn prepare_fan(&self, record: FanRecord) -> io::Result<()> {
        if self.cleanup() || self.prepared.load(Ordering::Acquire) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        *self.record.lock().map_err(|_| io::ErrorKind::Other)? = Some(record);
        Ok(())
    }
    fn record_fan(&self, progress: u8) -> io::Result<()> {
        self.authorize().ok_or(io::ErrorKind::PermissionDenied)?;
        // A convergence attempt admits each setter's intent afresh, before
        // its row: its reservation, the HyperBoost journal and the policy
        // must still hold (`thermal_drift::Scope::admits`).
        #[cfg(feature = "service-profile-triggers-v1")]
        if (10..30).contains(&progress)
            && progress.is_multiple_of(2)
            && let Some(transition) = &self.transition
            && !transition.admits(true)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.write(progress)?;
        if setter_intent(progress) {
            self.fresh.enter_flight();
        }
        // A journaled setter intent (10, 12, ...; 30 and 50 are the
        // confirmations) precedes its setter. A request dropped at its bound
        // or deadline, or failed after it, has no readback of its own, so the
        // next reading decides whether the write landed (`submitted_fans`);
        // the row it leaves unsettled still fences writes. Owned Stop
        // cleanup (40 and up) hands fans back and leaves drift alone.
        #[cfg(feature = "service-profile-triggers-v1")]
        if (10..30).contains(&progress) && progress.is_multiple_of(2) {
            let manual = self
                .record
                .lock()
                .map_err(|_| io::ErrorKind::Other)?
                .as_ref()
                .map(|record| record.intent.manual());
            let carried = *self.performance.lock().map_err(|_| io::ErrorKind::Other)?;
            let mut drift = self.drift.lock().map_err(|_| io::ErrorKind::Other)?;
            match (self.returned, manual) {
                // Managed confirms such a preset as Performance alone, so the
                // fans it returned count as changed outside OpenBlade.
                (Some(destination), _) => drift.submitted(destination),
                (None, Some(manual)) => drift.submitted_fans(manual, carried),
                (None, None) => {}
            }
        }
        if progress == 0 {
            self.prepared.store(true, Ordering::Release);
        }
        if progress == 30 {
            self.supersede_prior()?;
            self.owned.store(true, Ordering::Release);
        }
        // 51 is owned Stop cleanup's no-setter Automatic proof (see `apply_fan`).
        if matches!(progress, 50 | 51) {
            self.supersede_prior()?;
            self.owned.store(false, Ordering::Release);
            self.settle_pins();
        }
        Ok(())
    }
    fn retained_pins(&self, ids: &[u8]) {
        self.pins.retain(ids);
    }
    fn settled_pins(&self) -> Vec<u8> {
        self.settled.take()
    }
    fn record(&self, _: Progress) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn failed(&self, e: &io::Error) {
        remember_failure(&self.fatal, e)
    }
    fn retired(&self) -> io::Result<Settlement> {
        verify_retained_failure(&self.fatal)?;
        self.fresh.verify_health()?;
        if self.prepared.load(Ordering::Acquire) && self.storage.progress() == Some(0) {
            if let Err(e) = self.write(6) {
                self.storage.quarantine_settlement()?;
                return Ok(Settlement::Unresolved(e));
            }
            // Known not submitted: this Reader has retired, so the next one
            // unpins the record's IDs.
            self.settle_pins();
        }
        self.joined.store(true, Ordering::Release);
        Ok(Settlement::Complete)
    }
}
/// Whether a fan journal row names a setter about to be sent: 10, 12, ...
/// for a request and 40 and 42 for an owned handback. 30 and 50 confirm.
const fn setter_intent(progress: u8) -> bool {
    matches!(progress, 10..30 | 40..=43) && progress.is_multiple_of(2)
}
/// Settle-only owned Stop. Every SERVICE_CONTROL_POWEREVENT and SESSIONCHANGE
/// advances the lifecycle epoch the owner's proof pins, and the custody's
/// admission of a new job names the current one, so after an unplug, a
/// limited-adapter change, a lock or a resume the owner cannot start Stop's.
/// This permit carries a fresh Stop-scoped capture of the same owner
/// (`Fresh::capture_settle`) and can append only the owner's exact 51 row,
/// after the Reader's fresh, agreeing Automatic readback. It refuses every
/// other journal stage, so it cannot submit a setter: each setter needs its
/// journaled stage first (31, then 40-43). Managed hands back nothing when the
/// confirmed fans are already Automatic (`RestoreOwnedAutomaticFansCoreAsync`
/// stores `OwnedManualFanHandbackBlockReason` with no write); native must read
/// that state first, so it needs this fresh read admission.
struct FanSettlePermit {
    owner: Arc<FanPermit>,
    fresh: Arc<dyn Settle>,
    proof: ReadAdmission,
    // Built at Stop (`Runtime::gpu_fence`), not the owner request's: the
    // power change that moved the owner's epoch rearms its one ungated query.
    gpu_fence: GpuFence,
}
impl FanSettlePermit {
    fn capture(owner: &Arc<FanPermit>, gpu_fence: GpuFence) -> Option<Arc<Self>> {
        verify_retained_failure(&owner.fatal).ok()?;
        if !owner.owned.load(Ordering::Acquire) || !owner.release.load(Ordering::Acquire) {
            return None;
        }
        let fresh = owner
            .fresh
            .capture_settle(&owner.sid, owner.session, owner.authentication)
            .inspect_err(|e| remember_failure(&owner.fatal, e))
            .ok()?;
        fresh
            .verify_health()
            .inspect_err(|e| remember_failure(&owner.fatal, e))
            .ok()?;
        let proof = fresh.authorize_owned_stop()?;
        // Same original custody generation; only the lifecycle epoch is
        // fresh. The logon is not compared here: `capture_settle` takes the
        // owner's SID, session and LUID and checks them against the live
        // session token on every `authorize_owned_stop`, so a permit-side
        // comparison of the copied LUID could never fail.
        (proof.generation == owner.proof.generation).then(|| {
            Arc::new(Self {
                owner: owner.clone(),
                fresh,
                proof,
                gpu_fence,
            })
        })
    }
}
impl Permit for FanSettlePermit {
    fn mutation_registered(&self) {
        self.owner.cleanup_registered.store(true, Ordering::Release);
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        verify_retained_failure(&self.owner.fatal).ok()?;
        self.fresh
            .verify_health()
            .inspect_err(|e| remember_failure(&self.owner.fatal, e))
            .ok()?;
        if !self.owner.owned.load(Ordering::Acquire)
            || !self.owner.release.load(Ordering::Acquire)
            || self.fresh.authorize_owned_stop() != Some(self.proof)
        {
            return None;
        }
        self.owner.storage.verify_fan_configuration().ok()?;
        Some(self.proof)
    }
    fn result_admitted(&self, expected: ReadAdmission) -> bool {
        self.owner.storage.progress() == Some(51)
            && verify_retained_failure(&self.owner.fatal).is_ok()
            && self.fresh.verify_health().is_ok()
            && self.fresh.authorize_owned_stop() == Some(expected)
            && expected == self.proof
    }
    fn is_fan(&self) -> bool {
        true
    }
    fn cleanup(&self) -> bool {
        true
    }
    // An owned handback is fenced as every thermal writer is (managed
    // blocks prior-authority cleanup while a thermal confirmation is
    // pending), by the fence built at Stop.
    fn thermal_fenced(&self, budget: std::time::Duration) -> bool {
        self.gpu_fence.as_ref().is_some_and(|fenced| fenced(budget))
    }
    fn refused(&self, cause: Refusal) {
        self.owner.refused(cause);
    }
    fn fan_record(&self) -> Option<FanRecord> {
        // Only the owner's exact retained record, never a default.
        self.owner.record.lock().ok()?.clone()
    }
    fn record_fan(&self, progress: u8) -> io::Result<()> {
        if progress != 51 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.authorize().ok_or(io::ErrorKind::PermissionDenied)?;
        let contract = self
            .fan_record()
            .ok_or(io::ErrorKind::PermissionDenied)?
            .contract;
        if !openblade_domain::fan_history::closes_observed(&contract)
            || self.owner.storage.pending()
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.owner.write(51)?;
        self.owner.supersede_prior()?;
        self.owner.owned.store(false, Ordering::Release);
        self.owner.settle_pins();
        Ok(())
    }
    fn settled_pins(&self) -> Vec<u8> {
        self.owner.settled.take()
    }
    fn resolve_fan(
        &self,
        _power: i32,
        _baseline: ObservedPerformance,
    ) -> io::Result<Option<(FanIntent, Option<Destination>)>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn confirm_fan_noop(&self, _source: i32, _baseline: ObservedPerformance) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn prepare_fan(&self, _record: FanRecord) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn resolve(
        &self,
        _: i32,
        _: ObservedPerformance,
        _: &AtomicBool,
    ) -> io::Result<Option<Destination>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn record(&self, _: Progress) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn failed(&self, e: &io::Error) {
        remember_failure(&self.owner.fatal, e)
    }
    fn retired(&self) -> io::Result<Settlement> {
        verify_retained_failure(&self.owner.fatal)?;
        self.fresh.verify_health()?;
        Ok(Settlement::Complete)
    }
}
/// The Service's owned fan handback under its cleanup admission
/// (`Cleanup`), which needs no console user: at Stop or shutdown when the
/// owner's own capture no longer authorizes Stop, as after a logoff. It
/// never runs at a low-power boundary (`low_power_cleanup.rs`). It runs the
/// owner's exact cleanup recipe and nothing else: the fresh baseline read,
/// 51 when firmware already reports Automatic, and otherwise 31, the
/// Automatic setters' 40-43 and their confirmed 50 under the owner's
/// selector and reserved cleanup IDs. It cannot prepare, resolve or store an
/// intent, so it applies no saved destination and no manual value.
#[cfg(feature = "service-fan-mutation-v2")]
struct FanHandbackPermit {
    owner: Arc<FanPermit>,
    cleanup: Arc<dyn Cleanup>,
    proof: ReadAdmission,
    // Built at Stop, as the settle-only permit's is.
    gpu_fence: GpuFence,
}
#[cfg(feature = "service-fan-mutation-v2")]
impl FanHandbackPermit {
    fn capture(
        owner: &Arc<FanPermit>,
        cleanup: Arc<dyn Cleanup>,
        gpu_fence: GpuFence,
    ) -> Option<Arc<Self>> {
        // Owned Stop and shutdown only: a low-power boundary hands no fans
        // back (`low_power_cleanup.rs`).
        if cleanup.scope() != CleanupScope::OwnedStop {
            return None;
        }
        verify_retained_failure(&owner.fatal).ok()?;
        if !owner.owned.load(Ordering::Acquire) || !owner.release.load(Ordering::Acquire) {
            return None;
        }
        cleanup
            .verify_health()
            .inspect_err(|e| remember_failure(&owner.fatal, e))
            .ok()?;
        let proof = cleanup.authorize()?;
        // The same original custody generation the owner wrote under: a
        // custody reopened since cannot hand back another custody's record.
        (proof.generation == owner.proof.generation).then(|| {
            Arc::new(Self {
                owner: owner.clone(),
                cleanup,
                proof,
                gpu_fence,
            })
        })
    }
}
#[cfg(feature = "service-fan-mutation-v2")]
impl Permit for FanHandbackPermit {
    fn mutation_registered(&self) {
        self.owner.cleanup_registered.store(true, Ordering::Release);
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        verify_retained_failure(&self.owner.fatal).ok()?;
        self.cleanup
            .verify_health()
            .inspect_err(|e| remember_failure(&self.owner.fatal, e))
            .ok()?;
        if !self.owner.owned.load(Ordering::Acquire)
            || !self.owner.release.load(Ordering::Acquire)
            || self.cleanup.authorize() != Some(self.proof)
        {
            return None;
        }
        // Cleanup preserves newer saved intent, as the owner's own does.
        self.owner.storage.verify_fan_configuration().ok()?;
        Some(self.proof)
    }
    fn result_admitted(&self, expected: ReadAdmission) -> bool {
        matches!(self.owner.storage.progress(), Some(50 | 51))
            && verify_retained_failure(&self.owner.fatal).is_ok()
            && self.cleanup.verify_health().is_ok()
            && self.cleanup.authorize() == Some(expected)
            && expected == self.proof
    }
    fn is_fan(&self) -> bool {
        true
    }
    fn cleanup(&self) -> bool {
        true
    }
    fn append_pace(&self) -> Option<std::time::Duration> {
        self.owner.storage.append_pace()
    }
    // An owned handback is fenced as every thermal writer is (managed
    // blocks prior-authority cleanup while a thermal confirmation is
    // pending), by the fence built at Stop.
    fn thermal_fenced(&self, budget: std::time::Duration) -> bool {
        self.gpu_fence.as_ref().is_some_and(|fenced| fenced(budget))
    }
    fn refused(&self, cause: Refusal) {
        self.owner.refused(cause);
    }
    fn windows_on_battery(&self) -> Option<bool> {
        self.cleanup.on_battery()
    }
    // The handback commands are the same on every external class, as for
    // the owner's own cleanup (`FanPermit::destination_holds`).
    fn destination_holds(&self, _power: i32) -> bool {
        true
    }
    fn fan_record(&self) -> Option<FanRecord> {
        // Only the owner's exact retained record, never a default.
        self.owner.record.lock().ok()?.clone()
    }
    fn record_fan(&self, progress: u8) -> io::Result<()> {
        // The cleanup stages alone: no 0, 6 or 10-30 row, so no request
        // setter or Prepared row can be journaled under this admission.
        if !matches!(progress, 31 | 40..=43 | 50 | 51) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.authorize().ok_or(io::ErrorKind::PermissionDenied)?;
        let contract = self
            .fan_record()
            .ok_or(io::ErrorKind::PermissionDenied)?
            .contract;
        if !openblade_domain::fan_history::closes_observed(&contract)
            || (progress == 51 && self.owner.storage.pending())
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.owner.write_in(progress, Some(self.cleanup.scope()))?;
        if setter_intent(progress) {
            self.cleanup.enter_flight();
        }
        if matches!(progress, 50 | 51) {
            self.owner.supersede_prior()?;
            self.owner.owned.store(false, Ordering::Release);
            self.owner.settle_pins();
        }
        Ok(())
    }
    fn retained_pins(&self, ids: &[u8]) {
        self.owner.pins.retain(ids);
    }
    fn settled_pins(&self) -> Vec<u8> {
        self.owner.settled.take()
    }
    fn resolve_fan(
        &self,
        _power: i32,
        _baseline: ObservedPerformance,
    ) -> io::Result<Option<(FanIntent, Option<Destination>)>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn confirm_fan_noop(&self, _source: i32, _baseline: ObservedPerformance) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn prepare_fan(&self, _record: FanRecord) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn resolve(
        &self,
        _: i32,
        _: ObservedPerformance,
        _: &AtomicBool,
    ) -> io::Result<Option<Destination>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn record(&self, _: Progress) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn failed(&self, e: &io::Error) {
        remember_failure(&self.owner.fatal, e)
    }
    fn retired(&self) -> io::Result<Settlement> {
        verify_retained_failure(&self.owner.fatal)?;
        self.cleanup.verify_health()?;
        Ok(Settlement::Complete)
    }
}
#[cfg(feature = "service-fan-mutation-v2")]
impl Runtime {
    /// A fresh capture of the Service's cleanup admission for `scope`
    /// (`Runtime::cleanup`). `None` when it is not composed or refuses; only
    /// fatal admission evidence is an error.
    pub(super) fn capture_cleanup(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        scope: CleanupScope,
    ) -> io::Result<Option<Arc<dyn Cleanup>>> {
        let Some(factory) = self.cleanup.get() else {
            return Ok(None);
        };
        verify_retained_failure(&self.fatal)?;
        reader.custody().verify_integrity()?;
        match factory(reader.custody(), scope) {
            Ok(cleanup) => Ok(Some(cleanup)),
            Err(error) if is_fatal_admission(&error) => Err(error),
            Err(_) => {
                verify_retained_failure(&self.fatal)?;
                Ok(None)
            }
        }
    }
}
impl FanPermit {
    /// Whether this permit still owns its manual fans for `sid` in
    /// `session`: owned and not being handed back.
    fn live_for(&self, sid: &str, session: u32) -> bool {
        self.owned.load(Ordering::Acquire)
            && !self.release.load(Ordering::Acquire)
            && self.sid == sid
            && self.session == session
    }
}
#[cfg(feature = "service-thermal-convergence-v1")]
impl Runtime {
    /// Whether a live owner of the outstanding fan row holds it for `sid`
    /// in `session` (`FanPermit::live_for`): the part of the fan step's
    /// continuity check a status projection knows without an admission.
    pub(super) fn holds_live_fan_owner(&self, sid: &str, session: u32) -> bool {
        self.fan_owner
            .borrow()
            .as_ref()
            .is_some_and(|owner| owner.live_for(sid, session))
    }
}
impl Runtime {
    /// Whether the live owner of the outstanding fan row holds it for `sid`
    /// in `session` under this exact continuity: the admission generation
    /// of `proof`, the same `custody` and the same `authentication`. A fan
    /// step refuses to write over an outstanding row without it, and a
    /// convergence attempt checks it before it reserves a claim.
    pub(super) fn holds_fan_continuity(
        &self,
        sid: &str,
        session: u32,
        proof: &ReadAdmission,
        custody: &Arc<dyn ReadCustody>,
        authentication: Option<(u32, i32)>,
    ) -> bool {
        self.fan_owner.borrow().as_ref().is_some_and(|owner| {
            owner.live_for(sid, session)
                && owner.proof.generation == proof.generation
                && Arc::ptr_eq(&owner.custody, custody)
                && owner.authentication == authentication
        })
    }
}
impl Runtime {
    /// The live fan owner's curve (`FanPermit::held_curve`): a ManualCurve
    /// entry or step not yet handed back. A poisoned owner lock reads as none.
    #[cfg(feature = "service-fan-curve-v1")]
    pub(super) fn curve_owner(&self) -> Option<CurveOwner> {
        let owner = self.fan_owner.borrow().clone()?;
        owner.held_curve().ok().flatten()
    }
    /// The request of the live fan owner, whose speeds may not all have been
    /// sent (`FanPermit::partial`).
    #[cfg(feature = "service-fan-curve-v1")]
    pub(super) fn fan_owner_request(&self) -> Option<String> {
        let owner = self.fan_owner.borrow();
        let owner = owner.as_ref().filter(|p| p.owned.load(Ordering::Acquire))?;
        Some(owner.request.clone())
    }
    /// The curve the loop may step: the live owner's, exactly owned now
    /// (`exactly_owned_curve` with the drift tracker as it stands). A
    /// poisoned lock reads as none, which the loop does not admit.
    #[cfg(feature = "service-fan-curve-v1")]
    pub(super) fn owned_curve(&self) -> Option<CurveOwner> {
        let owner = self.fan_owner.borrow().clone()?;
        let fans_owned = self.drift.lock().ok()?.owns_manual_fans();
        exactly_owned_curve(&owner, fans_owned).ok().flatten()
    }
}
impl Runtime {
    /// Managed `IsExactFanIntentOwned` for the saved fan `desired` settings
    /// of `sid` at class `power`: this user's fan owner has not handed its
    /// manual fans back, it wrote exactly those settings at that class, all
    /// of them, and a reading confirmed them as OpenBlade's own with no fan
    /// change since.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(in super::super) fn owns_exact_fans(
        &self,
        sid: &str,
        session: u32,
        power: i32,
        desired: Option<&Value>,
    ) -> bool {
        let Some(desired) = desired else {
            return false;
        };
        let owner = self.fan_owner.borrow().clone();
        owner.is_some_and(|permit| {
            permit.sid == sid
                && permit.session == session
                && !permit.partial.load(Ordering::Acquire)
                && permit.storage.outstanding_fan()
                && permit
                    .owned_class
                    .lock()
                    .is_ok_and(|class| *class == Some(power))
                && permit.selected.lock().is_ok_and(|selected| {
                    selected
                        .as_ref()
                        .is_some_and(|(_, settings)| settings == desired)
                })
        }) && self
            .drift
            .lock()
            .is_ok_and(|tracker| tracker.owns_manual_fans())
    }
    // Shared by explicit fan/performance requests and retained policy refresh.
    // Do not evict the sole original per-user Storage cache while its positive
    // in-process fan owner still owes a release. No stale proof is renewed.
    pub(super) fn capture(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
    ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)> {
        self.capture_scoped(sid, session, custody, Purpose::Other, Capture::Write)
    }
    /// `capture` for an explicit request that writes: only it ends another
    /// user's wait for a full-charge cancel (`Purpose::Request`).
    pub(super) fn capture_request(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
    ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)> {
        self.capture_scoped(sid, session, custody, Purpose::Request, Capture::Write)
    }
    /// `capture_intent` for an explicit request that writes, as
    /// `capture_request`. In low power it only stores, so it ends no wait.
    pub(super) fn capture_change(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
    ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)> {
        self.capture_intent_for(sid, session, custody, Purpose::Request)
    }
    /// The capture of an explicit request, report or save that stores
    /// intent. While the low-power gate is set or the lifecycle is unknown,
    /// a refused write capture falls back to the storage-only one
    /// (`Capture::Storage`), which keeps every other check, including the
    /// cross-user fan and temporary fences below. Its `Fresh` authorizes no
    /// read or write, so the request stores its intent and takes the
    /// low-power deferral; a reconciliation step always takes `capture`.
    #[cfg_attr(
        not(any(
            all(feature = "service-lighting-v1", feature = "service-profiles-v1"),
            feature = "service-fan-stop-v1",
            feature = "service-profile-triggers-v1"
        )),
        allow(dead_code)
    )]
    pub(super) fn capture_intent(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
    ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)> {
        self.capture_intent_for(sid, session, custody, Purpose::Other)
    }
    fn capture_intent_for(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
        purpose: Purpose,
    ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)> {
        let captured = self.capture_scoped(sid, session, custody.clone(), purpose, Capture::Write);
        #[cfg(feature = "service-profile-triggers-v1")]
        if captured
            .as_ref()
            .is_err_and(|error| !is_fatal_admission(error))
            && self.in_low_power()
        {
            return self.capture_scoped(sid, session, custody, purpose, Capture::Storage);
        }
        captured
    }
    /// The clean reading of an animated stream (`Capture::Frame`): the write
    /// capture, except that the console session may be locked (Q7). Its
    /// `Fresh` admits frames only. The restore slice chooses its frame
    /// capture by the override policy instead (`capture_lighting`).
    #[cfg(all(
        feature = "service-lighting-v1",
        not(feature = "service-lighting-restore-v1")
    ))]
    pub(super) fn capture_frame(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
    ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)> {
        self.capture_scoped(sid, session, custody, Purpose::Other, Capture::Frame)
    }
    /// An automatic lighting write's capture (`Capture::Lighting`,
    /// `Capture::Frame` or `Capture::BesideFrame`), which only the lighting
    /// ownership chooses (`Runtime::capture_automatic`).
    #[cfg(feature = "service-lighting-restore-v1")]
    pub(super) fn capture_lighting(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
        capture: Capture,
    ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)> {
        self.capture_scoped(sid, session, custody, Purpose::Other, capture)
    }
    /// Whether another user's fan write has not joined or is pending, or that
    /// user still owes a manual-fan release: that user's store must stay cached.
    fn fan_cross_user(&self, sid: &str, session: u32) -> bool {
        let pending = self.fan_pending.borrow().clone();
        let owner = self.fan_owner.borrow().clone();
        pending.iter().chain(owner.iter()).any(|p| {
            (!p.joined.load(Ordering::Acquire)
                || p.storage.pending()
                || p.storage.outstanding_fan())
                && (p.sid != sid || p.session != session)
        })
    }
    /// The store of `sid`'s saved preferences for a request that changes
    /// them and nothing on the device (`Capture::Preferences`). It is
    /// admitted by the session's exact primary identity alone: it reads no
    /// device and takes no lifecycle epoch, so a competing controller, an
    /// unknown AC status or the low-power gate refuse nothing, as managed
    /// admits such a request with the active session and an admitted
    /// configuration. It keeps `capture`'s fences against another user's
    /// fan or temporary-charge owner, whose store the Service caches. It skips
    /// `capture`'s release of an ended temporary-charge owner, which frees a
    /// journal reservation and not the device, so an ended owner from another
    /// pair keeps refusing the save until a capture or `temporary_event_needed`
    /// releases it, and one whose cancel waits until this user's explicit
    /// request that writes gives it up (`capture_scoped`). The store's own
    /// transaction and quarantine apply.
    #[cfg(any(
        feature = "service-firmware-override-v1",
        feature = "service-lighting-policy-v1"
    ))]
    pub(super) fn preferences_storage(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
    ) -> io::Result<Arc<Storage>> {
        if self.fan_cross_user(sid, session) || self.temporary_cross_user(sid, session) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let fresh = (self.factory.admit)(sid, session, custody.clone(), Capture::Preferences)?;
        let storage = (self.factory.store)(sid, custody)?;
        fresh.verify_health()?;
        Ok(storage)
    }
    /// The store of a status read whose write capture was refused: the
    /// storage-only capture, whose `Fresh` authorizes no read or write, so
    /// only the saved members are projected from it. It keeps every check of
    /// the write capture but the lifecycle epoch, so it succeeds in low
    /// power, and also once the lifecycle is exhausted. A locked session or
    /// a competing controller refuses it too, and the status keeps the
    /// defaults there. Reading through it is not free of effects: it opens
    /// the user's store when none is cached (which may write a pending
    /// migration), evicts another user's cached store, registers the Fan
    /// Stop power sink and updates `captured`. An identity-only preference
    /// capture is to replace it. A refused store comes too (`capture_status`).
    #[cfg(all(
        feature = "service-fan-stop-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn capture_saved(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
    ) -> io::Result<Arc<Storage>> {
        self.capture_any(sid, session, custody, Purpose::Other, Capture::Storage)
            .map(|(store, _)| store)
    }
    /// The write capture of a status read, of an Automatic request that hands
    /// an owned Fan Stop back and of the battery boundary's exit of owned
    /// HyperBoost. Unlike any other's, it also returns a store whose saved
    /// configuration was refused at open (`Storage::refused`), whose status
    /// says so.
    pub(super) fn capture_status(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
    ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)> {
        self.capture_any(sid, session, custody, Purpose::Other, Capture::Write)
    }
    // Only explicit typed TFC false can select fresh same-SID recovery. This
    // never renews the old automatic proof or bypasses the shared fan fence.
    pub(super) fn capture_temporary_cancel(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
    ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)> {
        self.capture_scoped(sid, session, custody, Purpose::Cancel, Capture::Write)
    }
    /// The capture every writer and every request takes: a refused saved
    /// configuration admits none of them (managed
    /// `ConfigurationQuarantineBlocked`).
    fn capture_scoped(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
        purpose: Purpose,
        capture: Capture,
    ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)> {
        let captured = self.capture_any(sid, session, custody, purpose, capture)?;
        if captured.0.refused() {
            return Err(configuration_refused());
        }
        Ok(captured)
    }
    fn capture_any(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
        purpose: Purpose,
        capture: Capture,
    ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)> {
        self.reconcile_temporary_owner()?;
        if self.fan_cross_user(sid, session) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let recovery = (purpose == Purpose::Cancel)
            .then(|| self.temporary_cancel_recovery(sid, &custody))
            .flatten();
        // A charge its own user still wants keeps another user out. One whose
        // cancel only waits yields to an explicit request that writes.
        let foreign = self.temporary_cross_user(sid, session) && recovery.is_none();
        let yields =
            purpose != Purpose::Other && matches!(capture, Capture::Write) && self.cancel_waits();
        if foreign && !yields {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let fresh = (self.factory.admit)(sid, session, custody.clone(), capture)?;
        // Before the store of another user can replace the cached one: the
        // wait's reservation is released through its own user's store, and a
        // refused release leaves that store cached for the next attempt.
        if foreign {
            self.give_up_waiting_cancel()?;
        }
        let captured = ((self.factory.store)(sid, custody)?, fresh);
        if recovery
            .as_ref()
            .is_some_and(|storage| !Arc::ptr_eq(storage, &captured.0))
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // Every store a writer reads through reports its steps' adapter
        // readings to automatic Fan Stop's power boundary.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        self.report_fan_stop_power(&captured.0);
        // A refused store too: no request writes through it
        // (`capture_scoped`), and its journal still tells the Service's own
        // cleanups what native owns.
        *self.captured.borrow_mut() = Some(captured.0.clone());
        Ok(captured)
    }

    pub(in super::super) async fn apply_fan(
        &self,
        mailbox: MailboxSource,
        fan: FanRequest,
    ) -> io::Result<(Outcome, Option<Snapshot>)> {
        let requested = json!({"value":fan.value,"settings":fan.settings});
        if openblade_domain::fan_history::validate_requested(&requested).is_err() {
            return Ok((Outcome::blocked(FAN_VALUE_UNSUPPORTED), None));
        }
        let _serial = self.gate.lock().await;
        self.apply_fan_locked(mailbox, fan, FanStep::Request)
            .await
            .map(Stepped::reply)
    }
    /// The fan half of an explicit battery preset over a fan change OpenBlade
    /// still owns (`Cause::FanReturn`), after `permit`'s performance step
    /// stored the preset and submitted nothing. Managed writes the preset's
    /// pair, which returns the fans, and keeps the saved fans. Native's
    /// journal admits no performance row over the owner's open fan record, so
    /// the owner's own return writes that pair: a fan row under the same
    /// request, with every admission, readback and stop-on-ambiguity of a fan
    /// request. Returns the readback that confirmed it; otherwise `permit`
    /// keeps the fan step's reason.
    pub(super) async fn return_owned_fans(
        &self,
        reader: super::super::mailbox_read::ReadSource,
        permit: &RequestPermit,
        destination: Destination,
        fan: FanRequest,
    ) -> io::Result<Option<ObservedPerformance>> {
        let step = self
            .apply_fan_locked(
                MailboxSource::Reader(reader),
                fan,
                FanStep::Return(destination),
            )
            .await?;
        if step.readback.is_none() {
            permit.set_cause(if step.unchanged {
                Cause::PowerChanged
            } else {
                Cause::FanReturnRefused(step.outcome.message)
            });
        }
        Ok(step.readback)
    }
    /// One fan step under the held gate: an explicit request, or a step that
    /// stores nothing (`FanStep`) and keeps every per-write admission,
    /// re-check, readback and stop-on-ambiguity path of the request.
    pub(super) async fn apply_fan_locked(
        &self,
        mailbox: MailboxSource,
        fan: FanRequest,
        step: FanStep,
    ) -> io::Result<Stepped> {
        let reconcile = step.classes();
        let FanRequest {
            caller,
            sid,
            request,
            value,
            settings,
            deadline,
            status: status_snapshot,
            #[cfg(feature = "service-fan-curve-v1")]
            curve,
            #[cfg(feature = "service-profile-triggers-v1")]
            transition,
        } = fan;
        verify_retained_failure(&self.fatal)?;
        if caller.logon != Logon::Interactive
            || caller.control_session != Some(caller.session)
            || caller.pid.is_none()
        {
            return Ok(Stepped::new(
                Outcome::blocked("The active interactive Windows user is required."),
                None,
            ));
        }
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(Stepped::new(
                Outcome::blocked("Authenticated fan custody is unavailable."),
                None,
            ));
        };
        reader.drain_active().await?;
        if let Some(p) = self
            .fan_pending
            .borrow()
            .as_ref()
            .filter(|p| p.owned.load(Ordering::Acquire))
        {
            *self.fan_owner.borrow_mut() = Some(p.clone());
        }
        reader.custody().verify_integrity()?;
        // Managed pauses an armed automatic Fan Stop at a Fans mutation once
        // its session check passes, before the capture or anything else can
        // refuse it (`ExecuteScopedMutationAsync`, ServiceControlRuntime.cs
        // 14893-14900). Saved intent's reconciliation changes no mode.
        #[cfg(feature = "service-fan-stop-v1")]
        if reconcile.is_none() {
            self.fan_stop_boundary(openblade_domain::fan_stop::eligibility::Boundary::Mode);
        }
        // A reconciliation step writes, so it never takes a storage capture.
        let captured = if reconcile.is_some() {
            self.capture(&sid, caller.session, reader.custody())
        } else {
            self.capture_change(&sid, caller.session, reader.custody())
        };
        let (storage, fresh) = match captured {
            Ok(v) => v,
            Err(e) if is_fatal_admission(&e) => return Err(e),
            // Nothing was read from firmware or submitted.
            Err(e) => {
                return Ok(Stepped::transient(self.refused_capture(
                    &reader,
                    (&sid, caller.session),
                    "Fan configuration admission failed",
                    &e,
                )));
            }
        };
        // Managed releases an owned Fan Stop before a Fans write
        // (ServiceControlRuntime.cs 15164 for a scoped intent, 16861 for a
        // transition), and refuses while its recovery is required.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if let Some(refused) = self.release_fan_stop_for_write(&reader, deadline).await {
            return Ok(Stepped::new(refused, None));
        }
        // Managed `RequiresReconciliation` (ServiceControlRuntime.cs 15176 for
        // a scoped intent, 16870 for a transition), then the unsettled journal.
        if let Some(pause) = super::write_pause(&reader, &storage)? {
            return Ok(Stepped::new(Outcome::blocked(pause), None));
        }
        fresh.verify_health()?;
        let Some(proof) = fresh.authorize() else {
            // An explicit request while the low-power gate is set stores its
            // intent without any read or write, as managed stores it before
            // its write admission refuses (`store_fan_deferred`).
            #[cfg(feature = "service-profile-triggers-v1")]
            if reconcile.is_none() && self.in_low_power() {
                reader.retain_policy(self.thermal_policy(
                    sid.clone(),
                    caller.session,
                    reader.custody(),
                ));
                return self
                    .store_fan_deferred(
                        super::triggers::DeferredStore {
                            storage: &storage,
                            fresh: fresh.as_ref(),
                            application: &self.foreground(&sid, caller.session),
                            pair: (&sid, caller.session),
                        },
                        value,
                        settings,
                    )
                    .map(|outcome| Stepped::new(outcome, None));
            }
            return Ok(Stepped::new(
                Outcome::blocked(FAN_ADMISSION_UNAVAILABLE),
                None,
            ));
        };
        // A canceled explicit Auto may already have durably closed ownership on
        // its worker. After joining it, discard only that positively settled
        // obligation; never let a stale pointer obstruct a later true no-op.
        if !storage.outstanding_fan() {
            self.fan_owner.borrow_mut().take();
        }
        let prior = self.fan_owner.borrow().clone();
        if storage.outstanding_fan()
            && !self.holds_fan_continuity(
                &sid,
                caller.session,
                &proof,
                &reader.custody(),
                fresh.authentication(),
            )
        {
            return Ok(Stepped::new(
                Outcome::blocked(
                    "Fan ownership belongs to an earlier or invalid continuity; read-only reconciliation is required.",
                ),
                None,
            ));
        }
        // The gate once an explicit request holds its own write admission, for
        // a request the gate overtakes later (`overtaken_by_gate`). A
        // reconciliation reads its own before each step.
        #[cfg(feature = "service-profile-triggers-v1")]
        let mark = reconcile.is_none().then(|| self.gate_mark());
        let application = self.foreground(&sid, caller.session);
        #[cfg(feature = "service-profile-triggers-v1")]
        if let FanStep::Reconcile(classes) = step
            && let Some(refused) =
                refused_by_saved_intent(&storage, &application, classes, fresh.as_ref())?
        {
            return Ok(refused);
        }
        if let Some(p) = &prior {
            p.fresh.verify_health()?;
        }
        let permit = Arc::new(FanPermit {
            authentication: fresh.authentication(),
            storage,
            fresh,
            request,
            owner: format!("{:x}", Sha256::digest(proof.generation)),
            caller_pid: caller.pid.unwrap(),
            session: caller.session,
            sid: sid.clone(),
            custody: reader.custody(),
            prior: Mutex::new(prior),
            requested: json!({"value":value,"settings":settings}),
            value,
            settings,
            reconcile,
            returned: step.returned(),
            hand_back: step.hands_back(),
            #[cfg(feature = "service-fan-curve-v1")]
            curve,
            #[cfg(feature = "service-fan-curve-v1")]
            curve_targets: Mutex::new(None),
            unchanged: AtomicBool::new(false),
            class: Mutex::new(None),
            #[cfg(feature = "service-profile-triggers-v1")]
            transition,
            #[cfg(feature = "service-profile-triggers-v1")]
            drift: self.drift.clone(),
            #[cfg(feature = "service-profile-triggers-v1")]
            excluded: Mutex::new(None),
            application,
            proof,
            selected: Mutex::new(None),
            #[cfg(feature = "service-profile-triggers-v1")]
            owned_class: Mutex::new(None),
            performance: Mutex::new(None),
            performance_gpu: AtomicBool::new(false),
            released: Mutex::new(None),
            unclassified_clear: AtomicBool::new(false),
            unclassified_blocked: AtomicBool::new(false),
            rejected: Mutex::new(None),
            custom_unsupported: AtomicBool::new(false),
            deadline: AtomicBool::new(false),
            until: deadline,
            thermal_pending: AtomicBool::new(false),
            unsent: OnceLock::new(),
            no_room: AtomicBool::new(false),
            gpu_fence: self.gpu_fence(),
            #[cfg(feature = "service-gpu-clock-tuning-v1")]
            gpu: self.gpu.get().map(|lane| {
                thermal_gpu::Observer::new(lane.clone(), self.gpu_boundary(), deadline)
            }),
            verified: Mutex::new(None),
            returning: AtomicBool::new(false),
            record: Mutex::new(None),
            pins: RecordPins::default(),
            settled: self.settled_pins.clone(),
            accepted: AtomicBool::new(false),
            owned: AtomicBool::new(false),
            #[cfg(feature = "service-fan-mutation-v2")]
            partial: AtomicBool::new(false),
            #[cfg(feature = "service-fan-mutation-v2")]
            contested: AtomicBool::new(false),
            release: AtomicBool::new(false),
            prepared: AtomicBool::new(false),
            joined: AtomicBool::new(false),
            registered: AtomicBool::new(false),
            cleanup_registered: AtomicBool::new(false),
            fatal: self.fatal.clone(),
        });
        let store = permit.storage.clone();
        let policy_fresh = permit.fresh.clone();
        let policy_sid = sid.clone();
        let policy_runtime = self.clone();
        let refused_view = self.thermal_policy(sid.clone(), caller.session, reader.custody());
        reader.retain_policy(Rc::new(move |base| {
            policy_fresh.verify_health()?;
            if policy_fresh.authorize().is_none() {
                return Ok(base.without_private_policy());
            }
            #[cfg(feature = "service-power-observation-v1")]
            let base = policy_runtime.classified(base, policy_fresh.as_ref(), &store)?;
            let power = base.thermal_power_source();
            // Saved intent is read at an unknown class without fresh AC
            // presence (see `status_query_power`).
            let query = status_query_power(power, policy_fresh.as_ref());
            observe_query_power(&store, query, policy_fresh.as_ref())?;
            // The override document is checked before the profiles are read.
            let value = store.current_override(query)?;
            let layer = match store
                .profile_layer(&policy_runtime.foreground(&policy_sid, caller.session))
            {
                // Damaged by another writer while this fan is owned.
                Err(error) if is_configuration_refused(&error) => return refused_view(base),
                layer => layer?,
            };
            let profile = layer.at(query)?;
            let perf = store.desired(query, profile.as_ref())?;
            let fan_value = store.current_fan_override(query)?;
            let base = base.without_private_policy();
            #[cfg(feature = "service-profile-triggers-v1")]
            let class = convergence_power(query, policy_fresh.as_ref(), &store)?;
            #[cfg(feature = "service-profile-triggers-v1")]
            let convergence = policy_runtime.thermal_convergence(
                &base,
                &store,
                &policy_sid,
                caller.session,
                class,
                layer.at(class)?.as_ref(),
            )?;
            let projected = base
                .thermal_profiles(store.profiles()?)?
                .thermal_intent(
                    value.as_ref(),
                    perf.map(|v| v.0),
                    "Saved thermal intent; firmware mode is reported independently.",
                    None,
                )
                .thermal_provenance(perf.map(|v| v.1))
                .fan_intent(
                    fan_value.as_ref(),
                    store.desired_fan(query, profile.as_ref())?,
                    power,
                    "Saved fan intent; target RPM remains unreadable.",
                )
                .bind_private_user(&policy_sid);
            #[cfg(feature = "service-profile-triggers-v1")]
            let projected = projected.with_thermal_convergence(convergence);
            #[cfg(feature = "service-cooling-pad-v1")]
            let projected = projected
                .with_cooling_pad_profile(super::super::cooling_pad::profile(&layer, class)?);
            policy_runtime.project_saved_members(
                projected,
                &store,
                &layer,
                policy_fresh.as_ref(),
                &policy_sid,
                caller.session,
                query,
            )
        }));
        // Retain before awaiting: cancellation cannot discard an owned Stop obligation.
        *self.fan_pending.borrow_mut() = Some(permit.clone());
        let awaiting = FanAwaitGuard(permit.clone());
        let result = reader.mutate(permit.clone(), deadline).await;
        // In the poll that gave up the read lane, so before any later job:
        // what this request still awaits may let one read first
        // (`ReadSource::rebase_mutation`).
        let taken = Instant::now();
        drop(awaiting);
        verify_retained_failure(&self.fatal)?;
        permit.fresh.verify_health()?;
        if permit.owned.load(Ordering::Acquire) {
            *self.fan_owner.borrow_mut() = Some(permit.clone());
        } else if !permit.storage.outstanding_fan() && !permit.storage.pending() {
            self.fan_owner.borrow_mut().take();
        }
        #[cfg(feature = "service-fan-curve-v1")]
        if permit.no_room.load(Ordering::Acquire) && !permit.hand_back {
            self.curve_out_of_room();
        }
        #[cfg(feature = "service-fan-curve-v1")]
        if matches!(step, FanStep::Request)
            && permit.accepted.load(Ordering::Acquire)
            && !permit.storage.outstanding_fan()
        {
            self.curve_handed_over();
        }
        // Whatever this step journaled reached its confirmed end.
        let settled = !permit.storage.pending()
            && (permit.owned.load(Ordering::Acquire)
                || !permit.prepared.load(Ordering::Acquire)
                || permit.storage.progress() == Some(50));
        let applied = result.as_ref().is_ok_and(Option::is_some)
            && permit.authorize() == Some(proof)
            && settled;
        // Saved but unapplied fan intent is Blocked, as managed reports it: managed
        // has no fan deferral that returns Stored.
        let status = if permit.accepted.load(Ordering::Acquire) && applied {
            1
        } else {
            2
        };
        let refused;
        let message = if status == 1 {
            "Fan setters completed and independent mode was confirmed. Target RPM and rotation are not readable on this backend."
        } else if permit.storage.pending() {
            // A reconciliation names why the store is fenced, as its
            // performance step does: its trigger submitted nothing else.
            match permit.reconcile {
                Some(_) => permit.storage.pending_reason()?,
                None => {
                    "Fan submission or owned release remains unresolved; further writes are fenced."
                }
            }
        } else if permit.accepted.load(Ordering::Acquire)
            && permit.custom_unsupported.load(Ordering::Acquire)
        {
            if permit.value.is_none() {
                FAN_CUSTOM_UNSUPPORTED_CLEARED
            } else {
                FAN_CUSTOM_UNSUPPORTED_STORED
            }
        } else if permit.thermal_pending.load(Ordering::Acquire) {
            match (
                permit.accepted.load(Ordering::Acquire),
                permit.value.is_none(),
            ) {
                (true, true) => FAN_PENDING_CLEARED,
                (true, false) => FAN_PENDING_STORED,
                (false, _) => PENDING_OTHER,
            }
        } else if permit.accepted.load(Ordering::Acquire) && permit.deadline.load(Ordering::Acquire)
        {
            if permit.value.is_none() {
                FAN_DEADLINE_CLEARED
            } else {
                FAN_DEADLINE_STORED
            }
        } else if permit.accepted.load(Ordering::Acquire)
            && let Some(reason) = permit.unsent.get()
        {
            let stored = if permit.value.is_none() {
                "Fan override was cleared."
            } else {
                "Fan override intent was stored."
            };
            refused = format!("{stored} Hardware result: {reason}");
            &refused
        } else if let Some(reason) = permit.unsent.get() {
            refused = format!("The saved fan setting was not changed. {reason}");
            &refused
        } else if permit.accepted.load(Ordering::Acquire) {
            if permit.value.is_none() {
                "Fan override was cleared. Hardware result: This source or observed mode needs a native recipe that is not yet implemented, or admission/transaction capacity did not complete. No applied target is claimed."
            } else {
                "Fan override intent was stored. Hardware result: This source or observed mode needs a native recipe that is not yet implemented, or admission/transaction capacity did not complete. No applied target is claimed."
            }
        } else if permit.storage.reads_refused() {
            QUARANTINE_BLOCKED
        } else if permit.returned.is_some() {
            FAN_RETURN_NOT_STARTED
        } else {
            FAN_NOT_ACCEPTED
        };
        // A reconciliation (value None) committed nothing: only its hardware
        // result is reported, as managed `ApplyFullTransitionAsync` reports it.
        let message = match permit.reconcile {
            Some(_) => message
                .strip_prefix("Fan override was cleared. Hardware result: ")
                .unwrap_or(message),
            None => message,
        };
        if result.as_ref().is_err_and(is_fatal_admission) {
            return result.map(|_| unreachable!());
        }
        if permit.unchanged.load(Ordering::Acquire) {
            // Nothing was accepted or written; the reconciliation replies.
            return Ok(Stepped::unchanged());
        }
        // The reconciliation's drift decision wrote nothing of either thermal
        // subsystem (managed `ExternalChangePreserved` or
        // `PreservedForHyperBoost`).
        #[cfg(feature = "service-profile-triggers-v1")]
        if let Some(exclusion) = *permit.excluded.lock().map_err(|_| io::ErrorKind::Other)? {
            return Ok(Stepped {
                class: *permit.class.lock().map_err(|_| io::ErrorKind::Other)?,
                excluded: true,
                ..Stepped::new(Outcome::blocked(exclusion.message("Fans")), None)
            });
        }
        // A job that ended before its intent was accepted, which journals
        // nothing (an adapter not classified yet, or time or admission that ran
        // out while reading; a reconciliation is never rejected), a pace
        // refusal, or a job that prepared a plan and then ran out of time or
        // admission. An accepted job that prepared nothing found no native
        // plan, which the same saved intent finds again. A job that stopped
        // after its intent row may have submitted: the journal says so, and
        // the reconciliation then retries nothing.
        let transient = observed_none(&result)
            && (!permit.accepted.load(Ordering::Acquire)
                || permit.deadline.load(Ordering::Acquire)
                || permit.thermal_pending.load(Ordering::Acquire)
                || permit.prepared.load(Ordering::Acquire));
        let class = *permit.class.lock().map_err(|_| io::ErrorKind::Other)?;
        // A return to Automatic that carried the saved destination reports it as
        // managed does, with managed's PerformancePreset names.
        let performance = *permit
            .performance
            .lock()
            .map_err(|_| io::ErrorKind::Other)?;
        let observed = result.as_ref().ok().copied().flatten();
        // A hand-over replies through its performance step, which projects the
        // status and owns a settled return's readback as its own, whatever
        // admission is left: an unsettled one confirms nothing.
        if permit.returned.is_some() {
            return Ok(Stepped {
                readback: observed.filter(|_| settled),
                class,
                ..Stepped::new(
                    Outcome {
                        status,
                        message: message.into(),
                    },
                    None,
                )
            });
        }
        // Without a native plan (Automatic fans under Custom) a no-op can leave a
        // carried destination unapplied: claim it only when confirmed.
        let matched = performance.filter(|p| {
            observed.is_some_and(|o| openblade_domain::thermal_mutation::confirms(o, *p))
        });
        // The Reader returns a readback only once it confirms the fan intent,
        // written or already reported: OpenBlade's own fans (managed
        // `ConfirmIntentional`), and its carried destination when the
        // readback confirms that too. A write without a readback is settled
        // by the next reading (`record_fan`).
        #[cfg(feature = "service-profile-triggers-v1")]
        if let Some(readback) = observed {
            let mut drift = self.drift.lock().map_err(|_| io::ErrorKind::Other)?;
            drift.own_fans_read(readback);
            if let Some(destination) = matched {
                drift.own_performance(destination);
            }
        }
        let mut message = match (status, permit.prepared.load(Ordering::Acquire), performance) {
            (1, false, Some(preset)) if matched.is_some() => format!(
                "Fans and {} performance already matched the requested state; no fan setter was submitted and no ownership was established.",
                preset.name()
            ),
            (1, false, _) => "Automatic mode independently observed; no fan setter was submitted and no ownership was established.".into(),
            (1, true, Some(preset)) => format!(
                "Fans returned to Automatic with {} performance, confirmed by independent paired readback.",
                preset.name()
            ),
            _ => message.into(),
        };
        // A no-op that closed an owner recorded under another selector claims no
        // return to that selector: name the one firmware reports instead.
        let released = *permit.released.lock().map_err(|_| io::ErrorKind::Other)?;
        if status == 1
            && let (Some(owned), Some(observed)) = (released, observed)
            && let Some(firmware) = observed.projection().0.and_then(preset_words)
            && let Some(recorded) = selector_words(owned)
            && recorded != firmware
        {
            message.push_str(&format!(
                " OpenBlade's earlier fan change under {recorded} was released without a fan setter: firmware already reports Automatic fans under {firmware}."
            ));
        }
        if status == 1 && permit.performance_gpu.load(Ordering::Acquire) {
            // A reconciliation with the GPU lane composed applies the saved
            // preset and tuning in its own performance step, which reports it.
            if permit.reconcile.is_none() || !permit.gpu_lane_composed() {
                message.push_str(
                    " The saved performance intent was not applied: GPU clock handling is incomplete.",
                );
            }
        } else if status == 1 && matched.is_none() && permit.reconcile.is_none() {
            // Managed's trigger is request-level (`previousManual`), so a retry after
            // a refused return, or fans already Automatic, carries no preset. Say so
            // when the confirmed selector is not the saved native preset. A
            // reconciliation runs its own performance step, which reports it.
            let selected = permit
                .selected
                .lock()
                .map_err(|_| io::ErrorKind::Other)?
                .clone();
            if let (Some((power, settings)), Some(observed)) = (selected, observed)
                && settings["mode"].as_u64() == Some(0)
                && let Some(preset) = match performance {
                    Some(preset) => Some(preset),
                    // Name a saved destination this request did not carry too.
                    None => {
                        let layer = permit.storage.profile_layer(&permit.application)?;
                        permit.saved_preset(power, layer.at(power)?.as_ref())?
                    }
                }
                && !openblade_domain::thermal_mutation::confirms(observed, preset)
            {
                // The performance writer has its own admission and no fan
                // baseline gate, so a new performance request is the next step
                // whatever the fan recipe; it is not that request's precondition.
                message.push_str(&format!(
                    " The saved {} performance intent was not applied: submit a new performance request to apply it.",
                    preset.name()
                ));
            }
        }
        // A clear on unclassified power: managed replies Stored once no owned
        // change remains, and returns the failed handback otherwise.
        let rejected = permit
            .rejected
            .lock()
            .map_err(|_| io::ErrorKind::Other)?
            .clone()
            .filter(|_| !permit.accepted.load(Ordering::Acquire));
        let outcome = if let Some(rejected) = rejected {
            rejected_outcome(&rejected)
        } else if permit.unclassified_blocked.load(Ordering::Acquire)
            && !permit.accepted.load(Ordering::Acquire)
        {
            Outcome {
                status: 2,
                message: UNCLASSIFIED_BLOCKED.into(),
            }
        } else if permit.unclassified_clear.load(Ordering::Acquire) && !permit.storage.pending() {
            if permit.storage.outstanding_fan() {
                Outcome {
                    status: 2,
                    message: format!("Fan control could not be handed back to firmware. {message}"),
                }
            } else {
                Outcome {
                    status: 0,
                    message: UNCLASSIFIED_CLEARED.into(),
                }
            }
        } else {
            Outcome { status, message }
        };
        // Stored but left Blocked while the gate set, or set and cleared, with
        // nothing submitted: the deferral it would have taken had the gate set
        // first. A confirmed result, even one with no setter, and a Stored
        // reply (a clear on unclassified power) keep theirs.
        #[cfg(feature = "service-profile-triggers-v1")]
        if let Some(mark) = mark
            && outcome.status == 2
            && permit.accepted.load(Ordering::Acquire)
            && self.overtaken_by_gate(mark, &permit.storage, &permit.request)
        {
            self.owe_stored_intent((&sid, caller.session));
            let returning = match performance {
                _ if !permit.returning.load(Ordering::Acquire) => None,
                Some(preset) => Some(preset.name()),
                None => permit
                    .custom_unsupported
                    .load(Ordering::Acquire)
                    .then_some("Custom"),
            };
            return Ok(Stepped::new(
                deferred_fan(permit.value.is_none(), returning),
                None,
            ));
        }
        let project = || -> io::Result<Option<Snapshot>> {
            if !permit.accepted.load(Ordering::Acquire) {
                return Ok(None);
            }
            let (power, settings) = permit
                .selected
                .lock()
                .map_err(|_| io::ErrorKind::Other)?
                .clone()
                // A request that selected nothing reads saved intent at the class
                // this step classified, where `observe_power` has already retired
                // what that class retires.
                .unwrap_or((class.unwrap_or(UNKNOWN_POWER), Value::Null));
            let mut base = status_snapshot
                .clone()
                .without_private_policy()
                .without_thermal_observation();
            let observed = result
                .as_ref()
                .ok()
                .copied()
                .flatten()
                .filter(|_| permit.authorize() == Some(proof));
            if let Some(observed) = observed {
                let fresh = permit.fresh.clone();
                base = base.with_mailbox_read(
                    observed,
                    ReadConfirmation::new(taken, deadline, move || {
                        fresh.authorize() == Some(proof)
                    }),
                );
            }
            let perf_override = permit.storage.current_override(power)?;
            let layer = permit.storage.profile_layer(&permit.application)?;
            let perf = permit.storage.desired(power, layer.at(power)?.as_ref())?;
            // From this step's own readback; the fan publication keeps it
            // (`Snapshot::rebase_thermal_mutation`).
            #[cfg(feature = "service-profile-triggers-v1")]
            let convergence = self.thermal_convergence(
                &base,
                &permit.storage,
                &sid,
                caller.session,
                power,
                layer.at(power)?.as_ref(),
            )?;
            #[cfg(feature = "service-profile-triggers-v1")]
            {
                base = base.with_thermal_convergence(convergence);
            }
            #[cfg(feature = "service-cooling-pad-v1")]
            {
                base = base
                    .with_cooling_pad_profile(super::super::cooling_pad::profile(&layer, power)?);
            }
            base = base
                .thermal_profiles(permit.storage.profiles()?)?
                .thermal_intent(
                    perf_override.as_ref(),
                    perf.map(|v| v.0),
                    &outcome.message,
                    Some(power),
                )
                .thermal_provenance(perf.map(|v| v.1));
            // A reconciliation reports the override layer it applied over.
            let fan_override = match permit.reconcile {
                Some(_) => permit.storage.current_fan_override(power)?,
                None => permit.value.clone(),
            };
            let projected = base
                .fan_intent(
                    fan_override.as_ref(),
                    if settings.is_null() {
                        None
                    } else {
                        Some(settings)
                    },
                    power,
                    &outcome.message,
                )
                .bind_private_user(&sid);
            // The saved members every projection carries (Fan Stop settings,
            // lighting, the firmware override), which `rebase_thermal_mutation`
            // keeps for the publication.
            Ok(Some(self.project_saved_members(
                projected,
                &permit.storage,
                &layer,
                permit.fresh.as_ref(),
                &sid,
                caller.session,
                power,
            )?))
        };
        match project() {
            Ok(snapshot) => Ok(Stepped {
                transient,
                class,
                ..Stepped::new(outcome, snapshot)
            }),
            Err(error) if permit.reconcile.is_none() || is_fatal_admission(&error) => Err(error),
            // A reconciliation may already have written: its reply must reach
            // the trigger's caller (`after_write_unreadable`).
            Err(_) => Ok(Stepped::new(after_write_unreadable(&permit.storage)?, None)),
        }
    }
    /// Whether a fan write is not settled: a fan job not yet joined, or a fan
    /// journal row not yet resolved (managed
    /// `FanStopController.BlocksOrdinaryHardware`). The keyboard Driver-mode
    /// owner and a one-shot write send nothing then. Fans OpenBlade holds
    /// manual and settled do not block them.
    #[cfg(any(
        feature = "service-keyboard-driver-mode-v1",
        feature = "service-one-shot-laptop-controls-v1"
    ))]
    pub(super) fn fan_unsettled(&self) -> bool {
        self.fan_pending
            .borrow()
            .iter()
            .chain(self.fan_owner.borrow().iter())
            .any(|p| !p.joined.load(Ordering::Acquire) || p.storage.pending())
    }
    pub(in super::super) fn refuse_stop_fans(&self) -> io::Result<()> {
        if self
            .fan_pending
            .borrow()
            .as_ref()
            .or(self.fan_owner.borrow().as_ref())
            .is_some_and(|p| {
                p.owned.load(Ordering::Acquire)
                    || p.storage.pending()
                    || p.storage.outstanding_fan()
            })
        {
            Err(io::Error::other(
                "Unexpected origin loss cannot authorize owned fan cleanup.",
            ))
        } else {
            Ok(())
        }
    }
    /// Owned Stop's fan handback, paced to `deadline`: what is left of the
    /// source drain, whose timeout would otherwise cancel a handback that
    /// has written its 31 (`StatusSource::drain_by`). Each cleanup job also
    /// keeps its own 3 s observation bound (`MAX_OBSERVATION`).
    pub(in super::super) async fn stop_fans(
        &self,
        mailbox: &MailboxSource,
        deadline: Instant,
    ) -> io::Result<()> {
        let _serial = self.gate.lock().await;
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(());
        };
        // Always join original active work before checking positive ownership.
        reader.drain_active().await?;
        // A change interrupted between its setters is looked at once more:
        // only a reading that proves the fans' state closes its row.
        #[cfg(feature = "service-fan-mutation-v2")]
        self.settle_row_at_stop(reader, deadline).await?;
        let latest = self
            .fan_pending
            .borrow()
            .clone()
            .or(self.fan_owner.borrow().clone());
        if latest.as_ref().is_some_and(|p| p.storage.pending()) {
            return Err(io::Error::other(
                "Fan submission remains unresolved at Stop.",
            ));
        }
        if latest.as_ref().is_none_or(|p| !p.storage.outstanding_fan()) {
            return Ok(());
        }
        let Some(permit) = self.owned_fan_permit() else {
            return Err(io::Error::other(
                "Original fan cleanup ownership is unavailable.",
            ));
        };
        if permit.release.swap(true, Ordering::AcqRel) {
            return Err(io::Error::other(
                "Owned Stop cleanup was already attempted; reserved IDs will not be reused.",
            ));
        }
        let result = self.run_owned_stop(reader, &permit, deadline).await;
        // A handback cut between its setters may still have returned the
        // fans: a look that reads both Automatic confirms it.
        #[cfg(feature = "service-fan-mutation-v2")]
        if permit.storage.pending() && !result.as_ref().is_err_and(is_fatal_admission) {
            self.settle_row_at_stop(reader, deadline).await?;
            if !permit.storage.pending() && permit.storage.fans_ended() {
                return Ok(());
            }
        }
        if !matches!(permit.storage.progress(), Some(50 | 51)) || result?.is_none() {
            return Err(io::Error::other(
                "Automatic fan handback was not independently confirmed; evidence is retained.",
            ));
        }
        Ok(())
    }
}
impl Runtime {
    /// The fan permit owned Stop cleans up after: the pending one when it
    /// owns a fan change, otherwise the confirmed owner when it does.
    fn owned_fan_permit(&self) -> Option<Arc<FanPermit>> {
        let owned = |p: &Arc<FanPermit>| p.owned.load(Ordering::Acquire);
        let pending = self.fan_pending.borrow().clone().filter(owned);
        pending.or_else(|| self.fan_owner.borrow().clone().filter(owned))
    }
    /// The owner's one Stop cleanup under the first admission that still
    /// holds. The owner's own capture starts Stop's job only inside its
    /// lifecycle epoch and console session (`ReadSource::mutate_cleanup`
    /// compares its proof with the custody's). After a power or session
    /// event, or with nobody signed in, it cannot: the Service's own cleanup
    /// admission then runs the same handback recipe. Without it, only the
    /// settle-only permit may run: it reads, and appends 51 on Automatic.
    ///
    /// The owner's capture reads the fence its request built, which no
    /// power change has passed while that capture still starts a job; the
    /// Service's cleanup and the settle-only permit read one built here.
    ///
    /// A job the lane refused before registering sent nothing, so the next
    /// admission may run the attempt. A registered job may have sent the
    /// owner's reserved cleanup IDs, its baseline read's even before row 31,
    /// so its result is final: no later admission resends those IDs.
    async fn run_owned_stop(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        permit: &Arc<FanPermit>,
        deadline: Instant,
    ) -> io::Result<Option<ObservedPerformance>> {
        let ran = |result: &io::Result<_>| {
            permit.cleanup_registered.load(Ordering::Acquire)
                || result.as_ref().is_err_and(is_fatal_admission)
        };
        let mut result = Err(io::Error::other(
            "Fresh owned fan cleanup admission is unavailable.",
        ));
        if permit.authorize().is_some() {
            result = reader.mutate_cleanup(permit.clone(), deadline).await;
            if ran(&result) {
                return result;
            }
        }
        #[cfg(feature = "service-fan-mutation-v2")]
        if let Some(handback) = self
            .capture_cleanup(reader, CleanupScope::OwnedStop)?
            .and_then(|cleanup| FanHandbackPermit::capture(permit, cleanup, self.gpu_fence()))
        {
            result = reader.mutate_cleanup(handback, deadline).await;
            if ran(&result) {
                return result;
            }
        }
        if let Some(settle) = FanSettlePermit::capture(permit, self.gpu_fence()) {
            result = reader.mutate_cleanup(settle, deadline).await;
            if ran(&result) {
                return result;
            }
        }
        verify_retained_failure(&self.fatal)?;
        result
    }
}
#[cfg(all(test, feature = "service-fan-mutation-v2"))]
impl Runtime {
    /// The settle-only permit owned Stop would capture, after claiming the
    /// owner's one release attempt as Stop does.
    pub(in super::super) fn settle_permit_for_tests(&self) -> Option<Arc<dyn Permit>> {
        let owner = self.owned_fan_permit()?;
        owner.release.store(true, Ordering::Release);
        Some(FanSettlePermit::capture(&owner, self.gpu_fence())?)
    }
}
#[cfg(all(test, feature = "service-keyboard-driver-mode-v1"))]
impl Runtime {
    /// The handback owned Stop would capture under `scope`, after claiming
    /// the owner's one release attempt as Stop does.
    pub(in super::super) fn handback_permit_for_tests(
        &self,
        scope: CleanupScope,
    ) -> Option<Arc<dyn Permit>> {
        let owner = self.owned_fan_permit()?;
        owner.release.store(true, Ordering::Release);
        let cleanup = (self.cleanup.get()?)(owner.custody.clone(), scope).ok()?;
        Some(FanHandbackPermit::capture(
            &owner,
            cleanup,
            self.gpu_fence(),
        )?)
    }
}
/// Whether a fan job returned no reading.
fn observed_none(result: &io::Result<Option<ObservedPerformance>>) -> bool {
    result.as_ref().is_ok_and(Option::is_none)
}
/// The hardware result of a fan job that ended without a native plan for the
/// saved intent, as a reconciliation reports it.
#[cfg(feature = "service-profile-triggers-v1")]
const NO_RECIPE: &str = "This source or observed mode needs a native recipe that is not yet implemented, or admission/transaction capacity did not complete. No applied target is claimed.";
/// A reconciliation's fan step refused from saved intent alone, before any
/// firmware read or transaction pair (`Runtime::reconcile_locked`): at every
/// class its reading could find, the saved fan intent has no native plan
/// whatever the baseline: a mode `saved_intent` does not name, or a curve on
/// battery (`Plan::curve`); the step would end with `NO_RECIPE` after
/// reading. As for the performance step
/// (`thermal_mutation::refused_by_saved_intent`), `classes` must cover every
/// class fresh Windows power admits.
#[cfg(feature = "service-profile-triggers-v1")]
fn refused_by_saved_intent(
    storage: &Storage,
    application: &Foreground,
    classes: Classes,
    fresh: &dyn Fresh,
) -> io::Result<Option<Stepped>> {
    if classes != Classes::admitted(fresh) {
        return Ok(None);
    }
    let refused = (|| {
        storage.verify_overrides()?;
        let layer = storage.profile_layer(application)?;
        for class in classes.iter() {
            let profile = layer.at(class)?;
            let intent = storage
                .desired_fan(class, profile.as_ref())?
                .and_then(|s| saved_intent(&s));
            if intent.is_some_and(|intent| !intent.curve() || class != BATTERY) {
                return Ok(false);
            }
        }
        Ok(true)
    })();
    match refused {
        Ok(refused) => Ok(refused.then(|| Stepped::new(Outcome::blocked(NO_RECIPE), None))),
        Err(error) if is_fatal_admission(&error) => Err(error),
        Err(_) if storage.pending() => Ok(Some(Stepped::new(
            Outcome::blocked(storage.pending_reason()?),
            None,
        ))),
        Err(error) => Ok(Some(Stepped::transient(unavailable_reply(
            "Fan configuration admission failed",
            &error,
        )))),
    }
}
/// The preset words for the 0D/02 selector a fan record names
/// (`fan_recipe::Plan::selector`).
fn selector_words(selector: u8) -> Option<&'static str> {
    preset_words(match selector {
        0 => 1,
        2 => 2,
        3 => 3,
        5 => 0,
        6 => 4,
        _ => return None,
    })
}
/// Managed `PerformancePreset` display words for a confirmed performance wire value.
fn preset_words(wire: i32) -> Option<&'static str> {
    Some(match wire {
        0 => "Silent",
        1 => "Balanced",
        2 => "Performance",
        3 => "Battery Saver",
        4 => "Battery Balanced",
        5 => "Custom",
        _ => return None,
    })
}
