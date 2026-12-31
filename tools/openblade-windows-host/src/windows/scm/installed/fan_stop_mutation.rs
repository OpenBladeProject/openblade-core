//! Installed `setFanStopMode`, `setFanStopSettings`,
//! `resumeAutomaticFanStop` and `setBatterySaverFanStop`, as managed
//! `SetFanStopModeAsync`, `SetFanStopSettingsAsync`,
//! `ResumeAutomaticFanStopAsync` and `SetBatterySaverFanStopAsync` serve them
//! in the production composition while its Fan Stop guardian is unavailable
//! (`WindowsFanStopGuardianClient` that cannot verify the guardian).
//!
//! Without a guardian no request touches hardware. Managed's guardian
//! backend refuses both modes while it is unavailable, and never resumes
//! automatic Stop; this composition has no guardian, so it replies the same
//! (`service` serves both with one). While the guardian
//! reservation read at start is not Clear (`fan_stop_startup`), a mode
//! request replies with the published recovery message and a settings
//! change is refused. Fan Stop settings and
//! the Battery Saver preference are stored in the user's configuration
//! aggregate through the profile store's transaction. Battery Saver fan stop
//! is not admitted on RZ09-0581, so only turning it off is stored.
//!
//! A change takes the request capture as a profile save does, so a competing
//! controller, a locked session or an unknown AC status refuses it, and a
//! store failure replies `Failed` with the store's reason, where managed's
//! exception ends the request without a result (as the thermal policy
//! requests do; see `policy`).
//!
//! # Automatic Stop eligibility
//!
//! [`Automation`] is managed's eligibility and every pause site applies to
//! it through [`Runtime::fan_stop_boundary`], with or without a guardian:
//! without one nothing can enter automatic Stop, so a pause changes only
//! the published automation state and pause reason, as managed's does. A
//! request's session check, activation, Automatic pause and the eligibility
//! an enable or resume arms against are taken before the operation gate,
//! as managed's ingress takes them, so a boundary raised while the request
//! waits makes that arm fail. With a guardian, the ingress first feeds the
//! supply classes write steps queued to the power boundary, and once the
//! request holds the gate it observes a release that ended while it waited,
//! before anything arms.
use super::*;
use crate::installed::readiness::thermal_storage::{PreferencesSave, QUARANTINE_BLOCKED};
use crate::service_status::fan_stop::UNAVAILABLE;
use openblade_domain::fan_stop::eligibility::{Boundary, Eligibility};
use openblade_domain::profile_set::preferences::FanStopSettings;

#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[path = "fan_stop_backend.rs"]
mod backend;
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[path = "fan_stop_controller.rs"]
mod controller;
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[path = "fan_stop_entry.rs"]
mod entry;
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[path = "fan_stop_firmware.rs"]
pub(super) mod firmware;
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[path = "fan_stop_service.rs"]
pub(super) mod service;

/// Managed reply texts.
const MODE_SESSION: &str = "The active Windows session changed before fan-stop dispatch.";
const SETTINGS_UNAVAILABLE: &str =
    "Fan Stop settings require the active Windows session and an available configuration.";
const SETTINGS_RECOVERY: &str =
    "Fan Stop recovery must be resolved before its settings can change.";
const SETTINGS_ALREADY: &str = "Fan Stop settings are already saved.";
const SETTINGS_SAVED: &str = "Fan Stop settings saved.";
const SETTINGS_PAUSED: &str =
    "Fan Stop settings saved; Automatic Stop remains paused after a concurrent control boundary.";
/// Managed's refusal when the session changed while a settings save waited
/// for an owned Stop's handback.
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
const SETTINGS_SESSION: &str =
    "The active Windows session changed before Fan Stop settings could be saved.";
const RESUME_BLOCKED: &str =
    "Automatic Stop cannot resume in the current session or recovery state.";
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
const RESUME_WAITING: &str = "Automatic Stop is waiting for a new cool interval.";
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
const RESUME_RACED: &str = "A control boundary changed while Automatic Stop was resuming; resume again from the active session.";
const BATTERY_SESSION: &str =
    "The active Windows session changed before the fan preference could be saved.";
const BATTERY_UNSUPPORTED: &str = "Battery Saver fan stop is unavailable on this device.";
const BATTERY_SAVED: &str = "Battery Saver fan-stop preference saved.";

/// Managed `FanStopMode.Automatic`.
const AUTOMATIC: i32 = 0;

/// Managed `ControlOperationStatus.Stored` and `Failed`.
const STORED: u8 = 0;
const FAILED: u8 = 3;

/// One Fan Stop request, as the decoder admitted it.
#[derive(Clone, Copy, Debug)]
pub(in super::super) enum FanStopRequest {
    /// Managed `FanStopMode` wire value.
    Mode(i32),
    /// Well-formed settings (`fan_stop::decode_settings`).
    Settings(FanStopSettings),
    Resume,
    /// Managed `SetBatterySaverFanStopRequest.Enabled`.
    BatterySaver(bool),
}

/// Managed's automatic Fan Stop state for the process: the eligibility
/// (`AutomaticFanStopEligibility`, the domain `Eligibility`), the pair it
/// belongs to, the supply its power boundary compares against and the
/// guardian operation whose release it last observed. Every pause site
/// changes it through [`Runtime::fan_stop_boundary`] or one of the methods
/// here, so this is its one owner.
///
/// Managed keeps one eligibility and pauses it with `SessionChanged` at
/// every user activation, so the pair that last acted owns it and any other
/// pair sees that pause. Native keys the owner on the user and the session
/// (managed keys it on the user alone): a second session of the same user
/// sees the pause too, which fails safe.
#[derive(Debug, Default)]
pub(super) struct Automation {
    owner: Option<(String, u32)>,
    eligibility: Eligibility,
    /// The last known supply class, managed's `ActivePowerSource` as
    /// `PauseAutomaticFanStopForPowerIncrease` reads it. An unclassified
    /// supply leaves it, where managed's passes through `ExternalUnknown`.
    /// Only a guardian's maintenance pass observes the supply.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    power: Option<i32>,
    /// Managed `completedAutomaticFanStopOperation`.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    completed: Option<openblade_windows_host::fan_stop_client::OperationId>,
    /// The 07/8C classes read since the last maintenance pass, by a write
    /// step (`Storage::observe_power`) or the reader's supply query, on
    /// whatever thread read them; the pass feeds them to the power boundary
    /// in order (`observe_power`).
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    readings: Arc<Readings>,
    /// The low-power gate generation a lifecycle tick last read, `None`
    /// before the first: a move is managed's resume-validation boundary
    /// (`at_gate`).
    #[cfg(feature = "service-profile-triggers-v1")]
    gate: Option<Option<u64>>,
    /// Managed's cool timer (`sampledAutomaticFanStopEpoch`,
    /// `automaticFanStopCoolSince` and `automaticFanStopLastSample`), which
    /// the monitor advances (`service::automatic`). Its epoch resets it at
    /// every boundary that advances the generation; every other managed
    /// reset site calls [`Automation::reset_timer`].
    #[cfg(feature = "service-fan-stop-automatic-v1")]
    timer: openblade_domain::fan_stop::automatic::CoolTimer,
    /// How many times [`Automation::reset_timer`] has run: a monitor run
    /// voids a sample taken across one.
    #[cfg(feature = "service-fan-stop-automatic-v1")]
    timer_resets: u64,
}

impl Automation {
    fn owns(&self, sid: &str, session: u32) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|(owner, owned)| owner == sid && *owned == session)
    }
    /// The eligibility `sid` in `session` sees: its own, or the activation
    /// pause it would take.
    fn view(&self, sid: &str, session: u32) -> Eligibility {
        let mut eligibility = self.eligibility;
        if !self.owns(sid, session) {
            eligibility.at(Boundary::Activation);
        }
        eligibility
    }
    /// Managed's activation pause, when `sid` in `session` did not act last;
    /// true when the published mode or reason changed.
    fn activate(&mut self, sid: &str, session: u32) -> bool {
        if self.owns(sid, session) {
            return false;
        }
        self.owner = Some((sid.to_owned(), session));
        self.at(Boundary::Activation)
    }
    /// Managed `BeginSessionAdmission` for an admitted request: a pair other
    /// than the owner pauses an armed eligibility.
    fn admit(&mut self, sid: &str, session: u32) -> bool {
        !self.owns(sid, session) && self.at(Boundary::Session)
    }
    /// Applies one pause site; true when the published mode or reason
    /// changed.
    fn at(&mut self, boundary: Boundary) -> bool {
        let before = (self.eligibility.mode(), self.eligibility.reason());
        self.eligibility.at(boundary);
        before != (self.eligibility.mode(), self.eligibility.reason())
    }
    /// Managed `PauseAutomaticFanStopForPowerIncrease` for a classified
    /// `source`, which becomes the baseline. An unclassified one feeds
    /// nothing and keeps the last known baseline.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fn observe_power(&mut self, source: i32) -> bool {
        if openblade_domain::fan_stop::eligibility::power::strength(source) == 0 {
            return false;
        }
        match self.power.replace(source) {
            Some(from) if from != source => self.at(Boundary::Power { from, to: source }),
            _ => false,
        }
    }
    /// The pair whose armed eligibility automatic Stop waits on, if any.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fn armed_owner(&self) -> Option<(String, u32)> {
        self.eligibility
            .armed()
            .then(|| self.owner.clone())
            .flatten()
    }
    /// The eligibility as it is now, whoever owns it: the monitor compares
    /// it whole, so any boundary since it was read refuses the entry
    /// (managed's `ReferenceEquals` on the eligibility).
    #[cfg(feature = "service-fan-stop-automatic-v1")]
    fn eligibility(&self) -> Eligibility {
        self.eligibility
    }
    /// Managed `ResetAutomaticFanStopTimer` at a site that does not advance
    /// the generation; nothing to reset without the monitor.
    fn reset_timer(&mut self) {
        #[cfg(feature = "service-fan-stop-automatic-v1")]
        {
            self.timer.reset(self.eligibility.generation());
            self.timer_resets = self.timer_resets.wrapping_add(1);
        }
    }
    /// How many times the timer has been reset by a site that keeps the
    /// generation (`reset_timer`).
    #[cfg(feature = "service-fan-stop-automatic-v1")]
    fn timer_resets(&self) -> u64 {
        self.timer_resets
    }
    /// One automatic Stop sample taken while the eligibility stayed as it
    /// is now (`CoolTimer::observe`).
    #[cfg(feature = "service-fan-stop-automatic-v1")]
    fn observe_sample(
        &mut self,
        settings: &FanStopSettings,
        acquisition: &openblade_domain::fan_stop::automatic::Acquisition,
    ) -> openblade_domain::fan_stop::automatic::Tick {
        self.timer
            .observe(settings, acquisition, self.eligibility.generation())
    }
    /// Feeds every class queued since the last drain to the power boundary,
    /// in order (`observe_power`). Managed raises that boundary where the
    /// step classifies its supply, so the queue is drained before anything
    /// compares or captures the eligibility.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fn observe_readings(&mut self) -> bool {
        let mut changed = false;
        for class in self.readings.take() {
            changed |= self.observe_power(class);
        }
        changed
    }
    /// A supply class read where its reader holds this state, after every
    /// class queued before it (`observe_readings`).
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fn observe_supply(&mut self, class: i32) -> bool {
        self.readings.push(class);
        self.observe_readings()
    }
    /// Managed `BeginResumeValidationAsync`'s pause at a power event's
    /// ingress: the first tick to read a moved low-power gate `generation`
    /// pauses an armed eligibility once, whether or not that tick then takes
    /// the operation gate. The first reading is the baseline.
    #[cfg(feature = "service-profile-triggers-v1")]
    fn at_gate(&mut self, generation: Option<u64>) -> bool {
        match self.gate.replace(generation) {
            Some(seen) if seen != generation => self.at(Boundary::Session),
            _ => false,
        }
    }
    /// Managed `ObserveAutomaticFanStopCompletion` for the guardian's
    /// accepted `snapshot` while it has an operation.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fn observe_completion(
        &mut self,
        snapshot: &openblade_windows_host::fan_stop_client::Snapshot,
    ) -> bool {
        use openblade_windows_host::fan_stop_client::Phase;
        let mut changed = false;
        if snapshot.unresolved || snapshot.failure.is_some() {
            changed |= self.at(Boundary::Safety);
        }
        if !snapshot.released() || self.completed == Some(snapshot.operation) {
            return changed;
        }
        self.completed = Some(snapshot.operation);
        // Even a thermal exit, which keeps the generation, waits for a new
        // full interval.
        self.reset_timer();
        changed
            | self.at(Boundary::Released {
                completed: snapshot.phase == Phase::Completed,
                end_reason: snapshot.end_reason,
            })
    }
}

/// The 07/8C classes read off the runtime thread since the last pass, at
/// most [`Readings::CAPACITY`]; a fuller queue drops its oldest.
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[derive(Debug, Default)]
pub(super) struct Readings(std::sync::Mutex<std::collections::VecDeque<i32>>);

#[cfg(feature = "service-fan-stop-guardian-client-v1")]
impl Readings {
    /// Far more than the readings one maintenance interval can take.
    const CAPACITY: usize = 16;

    pub(super) fn push(&self, class: i32) {
        if let Ok(mut queue) = self.0.lock() {
            if queue.back() == Some(&class) {
                return;
            }
            if queue.len() == Self::CAPACITY {
                queue.pop_front();
            }
            queue.push_back(class);
        }
    }

    fn take(&self) -> std::collections::VecDeque<i32> {
        self.0
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue))
            .unwrap_or_default()
    }
}

/// What a request settled at managed's ingress, before the operation gate:
/// whether its activation or pause changed the published state, and the
/// eligibility an enable or resume arms against.
struct Ingress {
    changed: bool,
    expected: Eligibility,
}

/// Managed `ProjectFanStopStatus` cannot read a caller's session; a caller
/// outside the control session is refused before any state changes.
fn controls_session(caller: &Caller) -> bool {
    caller.logon == Logon::Interactive && caller.control_session == Some(caller.session)
}

impl Runtime {
    /// Applies one managed pause site to the automatic Fan Stop eligibility;
    /// true when the published automation state or pause reason changed.
    pub(super) fn fan_stop_boundary(&self, boundary: Boundary) -> bool {
        self.fan_stop.borrow_mut().at(boundary)
    }

    /// Managed `ActivateUserAsync`'s pause for a pair that becomes the
    /// active one without a Fan Stop request: the console user at a
    /// lifecycle activation.
    #[cfg_attr(not(feature = "service-profile-triggers-v1"), allow(dead_code))]
    pub(super) fn activate_fan_stop(&self, sid: &str, session: u32) -> bool {
        self.fan_stop.borrow_mut().activate(sid, session)
    }

    /// Has `storage` report each power class its steps read
    /// (`Storage::observe_power`) to the power boundary, as managed's
    /// `ChangePowerSourceCore` raises it for every typed request that
    /// classifies a supply (its test
    /// `AutomaticFanStopPowerIncreaseDiscoveredByBatteryRequestAlsoPauses`).
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    pub(super) fn report_fan_stop_power(&self, storage: &Storage) {
        storage.report_power(|| {
            let readings = self.fan_stop.borrow().readings.clone();
            Box::new(move |class| readings.push(class))
        });
    }

    /// Managed `BeginUserAdmission` (`ServiceControlRuntime.cs` 1370-1397,
    /// `ControlRequestHandler.cs` 160-168) for an admitted request of any
    /// kind, a status read or an observation as much as a mutation: a caller
    /// holding the control session as a pair other than the one that last
    /// acted pauses an armed eligibility. The caller's own reply or the next
    /// publication shows it.
    pub(in super::super) fn admit_fan_stop_pair(&self, caller: &Caller, sid: &str) {
        if controls_session(caller) {
            self.fan_stop.borrow_mut().admit(sid, caller.session);
        }
    }

    /// The lifecycle tick's resume-validation boundary for the low-power
    /// gate `generation` it read (`Automation::at_gate`).
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn fan_stop_gate(&self, generation: Option<u64>) -> bool {
        self.fan_stop.borrow_mut().at_gate(generation)
    }

    /// The reply, and whether the published Fan Stop projection changed.
    /// `status` is the status the request observed before it took the gate:
    /// whether the entry admission may read the device, and the published
    /// Fan Stop status message managed's guardian path replies with when it
    /// refuses a mode.
    pub(in super::super) async fn fan_stop(
        &self,
        mailbox: MailboxSource,
        caller: Caller,
        sid: String,
        request: FanStopRequest,
        status: Snapshot,
        // The request's deadline, which bounds the guardian entry reading
        // and a settings handback. Unused without a guardian.
        #[cfg_attr(
            not(feature = "service-fan-stop-guardian-client-v1"),
            allow(unused_variables)
        )]
        deadline: Instant,
    ) -> io::Result<(Outcome, bool)> {
        #[cfg(test)]
        self.entered.set(self.entered.get() + 1);
        // Managed's ingress runs before the operation gate, so a boundary
        // raised while this request waits for the gate pauses after it, and
        // an arm captured here then fails.
        let ingress = self.fan_stop_ingress(&caller, &sid, request);
        // One mutation at a time, as managed's operation gate allows.
        let _serial = self.gate.lock().await;
        verify_retained_failure(&self.fatal)?;
        #[cfg_attr(
            not(feature = "service-fan-stop-guardian-client-v1"),
            allow(unused_mut)
        )]
        let mut ingress = match ingress {
            Ok(ingress) => ingress,
            Err(refusal) => return Ok((Outcome::blocked(refusal), false)),
        };
        // A release that ended while this request waited, such as the owned
        // Stop an Automatic request ahead of it handed back, is observed
        // before anything here arms, as managed's maintenance pass queued
        // behind that request observes it before the next one.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if let Some(service) = self.fan_stop_service() {
            ingress.changed |= self.observe_fan_stop_completion(service);
        }
        let changed = ingress.changed;
        match request {
            FanStopRequest::Mode(mode) => {
                #[cfg(not(feature = "service-fan-stop-guardian-client-v1"))]
                let _ = mode;
                // Managed resets the cool interval for every mode request
                // that passed its session check (`SetFanStopModeAsync`), a
                // Stop as much as an Auto.
                self.fan_stop.borrow_mut().reset_timer();
                // The pause shows in this caller's projection, as managed
                // publishes it. A refused capture leaves managed's reply;
                // the projection then shows from the next stored request.
                if changed {
                    let _ = self.fan_stop_storage(&mailbox, &sid, caller.session)?;
                }
                // With a guardian controller the request is its Stop or its
                // Auto (`service`); its status is published either way.
                #[cfg(feature = "service-fan-stop-guardian-client-v1")]
                if let Some(service) = self.fan_stop_service().cloned() {
                    let outcome = self
                        .fan_stop_mode(
                            &service,
                            &mailbox,
                            &caller,
                            &sid,
                            mode != AUTOMATIC,
                            &status,
                            deadline,
                        )
                        .await?;
                    return Ok((outcome, true));
                }
                Ok((
                    Outcome::blocked(status.fan_stop_message().unwrap_or(UNAVAILABLE)),
                    changed,
                ))
            }
            FanStopRequest::Resume => {
                #[cfg(feature = "service-fan-stop-guardian-client-v1")]
                if let Some(service) = self.fan_stop_service().cloned() {
                    return self.resume_fan_stop(&service, &mailbox, &sid, caller.session, ingress);
                }
                // Managed requires an available backend before anything else.
                Ok((Outcome::blocked(RESUME_BLOCKED), changed))
            }
            FanStopRequest::Settings(settings) => {
                self.save_fan_stop_settings(
                    &mailbox,
                    &sid,
                    caller.session,
                    settings,
                    ingress,
                    deadline,
                )
                .await
            }
            FanStopRequest::BatterySaver(enabled) => {
                let storage = match self.fan_stop_saves(&mailbox, &sid, caller.session)? {
                    Ok(storage) => storage,
                    Err(refusal) => return Ok((refusal, false)),
                };
                // Managed refuses an inadmissible configuration before it
                // refuses the capability; RZ09-0581 has no Battery Saver
                // fan stop (`SupportsBatterySaverFanStop` false).
                if enabled {
                    let refusal = if storage.configuration_admitted()? {
                        BATTERY_UNSUPPORTED
                    } else {
                        QUARANTINE_BLOCKED
                    };
                    return Ok((Outcome::blocked(refusal), false));
                }
                let saved = match storage.save_battery_saver_fan_stop(enabled) {
                    Ok(saved) => saved,
                    Err(error) if is_fatal_admission(&error) => return Err(error),
                    Err(error) => PreferencesSave::Rejected(unreadable(&error)),
                };
                Ok(match saved {
                    PreferencesSave::Unchanged(_) => (stored(BATTERY_SAVED), false),
                    PreferencesSave::Stored(_) => (stored(BATTERY_SAVED), true),
                    PreferencesSave::Rejected(message) => (failed(message), false),
                    PreferencesSave::Quarantined => (Outcome::blocked(QUARANTINE_BLOCKED), false),
                })
            }
        }
    }

    /// Managed's ingress for a Fan Stop request: the session check, the
    /// activation that admits this caller, an Automatic request's pause
    /// (`SetFanStopModeAsync`), and the eligibility a settings save or a
    /// resume captures before the gate. A refusal is the request's reply
    /// and changes nothing.
    fn fan_stop_ingress(
        &self,
        caller: &Caller,
        sid: &str,
        request: FanStopRequest,
    ) -> Result<Ingress, &'static str> {
        if !controls_session(caller) {
            return Err(match request {
                FanStopRequest::Mode(_) => MODE_SESSION,
                FanStopRequest::Settings(_) => SETTINGS_UNAVAILABLE,
                FanStopRequest::Resume => RESUME_BLOCKED,
                FanStopRequest::BatterySaver(_) => BATTERY_SESSION,
            });
        }
        let mut automation = self.fan_stop.borrow_mut();
        let shown = |automation: &Automation| {
            let eligibility = automation.view(sid, caller.session);
            (eligibility.mode(), eligibility.reason())
        };
        let before = shown(&automation);
        // The supply a write step classified since the last pass has already
        // paused managed's eligibility, so an arm captured here is not
        // overwritten by it later.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        automation.observe_readings();
        match request {
            // Managed pauses automatic Stop before an Automatic request is
            // dispatched, whatever the backend then replies.
            FanStopRequest::Mode(AUTOMATIC) => {
                automation.activate(sid, caller.session);
                automation.at(Boundary::ManualAuto);
            }
            FanStopRequest::Settings(_) | FanStopRequest::Resume => {
                automation.activate(sid, caller.session);
            }
            FanStopRequest::Mode(_) | FanStopRequest::BatterySaver(_) => {}
        }
        Ok(Ingress {
            changed: shown(&automation) != before,
            expected: automation.eligibility,
        })
    }

    /// Managed `SetFanStopSettingsAsync` under the operation gate, after
    /// its ingress.
    async fn save_fan_stop_settings(
        &self,
        mailbox: &MailboxSource,
        sid: &str,
        session: u32,
        settings: FanStopSettings,
        ingress: Ingress,
        #[cfg_attr(
            not(feature = "service-fan-stop-guardian-client-v1"),
            allow(unused_variables)
        )]
        deadline: Instant,
    ) -> io::Result<(Outcome, bool)> {
        let Ingress { changed, expected } = ingress;
        let storage = match self.fan_stop_saves(mailbox, sid, session)? {
            Ok(storage) => storage,
            Err(refusal) => return Ok((refusal, changed)),
        };
        // Managed refuses an inadmissible configuration, then recovery
        // (`RequiresRecovery`), before it compares.
        if mailbox.fan_stop_startup().fenced() {
            let refusal = if storage.configuration_admitted()? {
                SETTINGS_RECOVERY
            } else {
                SETTINGS_UNAVAILABLE
            };
            return Ok((Outcome::blocked(refusal), changed));
        }
        let previous = storage.fan_stop_settings()?;
        // An owned Stop runs under the thermal policy it started with:
        // managed hands it back before it saves a different one.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if thermal_policy_changed(&previous, &settings)
            && let Some(refused) = self
                .release_fan_stop_for_settings(mailbox, sid, session, deadline)
                .await?
        {
            return Ok((refused, true));
        }
        let saved = match storage.save_fan_stop_settings(settings) {
            Ok(saved) => saved,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => PreferencesSave::Rejected(unreadable(&error)),
        };
        Ok(match saved {
            // Managed returns before its reset when nothing changed
            // (`SetFanStopSettingsAsync`), so the interval keeps counting.
            PreferencesSave::Unchanged(_) => (stored(SETTINGS_ALREADY), changed),
            PreferencesSave::Stored(_) => {
                let mut automation = self.fan_stop.borrow_mut();
                // Managed resets the cool interval after every save, so new
                // limits or a new interval are never judged on samples
                // taken under the old ones, even when nothing re-arms.
                automation.reset_timer();
                // The save is synchronous under the gate, so the session
                // managed checks again after it is the one checked before.
                let message = if !settings.automatic_enabled {
                    automation.eligibility.disable();
                    SETTINGS_SAVED
                } else if !previous.automatic_enabled && !automation.eligibility.arm(expected) {
                    // A boundary since the ingress, while this request
                    // waited for the gate or for a handback.
                    SETTINGS_PAUSED
                } else {
                    SETTINGS_SAVED
                };
                (stored(message), true)
            }
            PreferencesSave::Rejected(message) => (failed(message), changed),
            PreferencesSave::Quarantined => {
                let paused = self.fan_stop_boundary(Boundary::Quarantine);
                (Outcome::blocked(SETTINGS_UNAVAILABLE), changed || paused)
            }
        })
    }

    /// Managed `ResumeAutomaticFanStopAsync` with a guardian controller,
    /// under the operation gate after its ingress. Resume needs the
    /// backend, not the device's Fan Stop evidence, as managed's does;
    /// without that evidence the eligibility arms but no automatic Stop can
    /// enter, since every Stop admission requires it.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fn resume_fan_stop(
        &self,
        service: &service::Service,
        mailbox: &MailboxSource,
        sid: &str,
        session: u32,
        ingress: Ingress,
    ) -> io::Result<(Outcome, bool)> {
        let Ingress { changed, expected } = ingress;
        let storage = match self.fan_stop_storage(mailbox, sid, session)? {
            Ok(storage) => storage,
            Err(refusal) => return Ok((refusal, changed)),
        };
        let view = service.view();
        if !storage.configuration_admitted()?
            || !storage.fan_stop_settings()?.automatic_enabled
            || view.requires_recovery
            || !view.backend_available
        {
            return Ok((Outcome::blocked(RESUME_BLOCKED), changed));
        }
        Ok(if self.fan_stop.borrow_mut().eligibility.arm(expected) {
            (stored(RESUME_WAITING), true)
        } else {
            (Outcome::blocked(RESUME_RACED), changed)
        })
    }

    /// The caller's store for a request that acts on the automation, under
    /// the request capture: a competing controller refuses it.
    fn fan_stop_storage(
        &self,
        mailbox: &MailboxSource,
        sid: &str,
        session: u32,
    ) -> io::Result<Result<Arc<Storage>, Outcome>> {
        self.fan_stop_store(mailbox, sid, session, Self::capture_intent)
    }

    /// The caller's store for a request that only saves, which a competing
    /// controller does not refuse (`capture_save`), as managed stores the
    /// settings whatever runs beside it.
    fn fan_stop_saves(
        &self,
        mailbox: &MailboxSource,
        sid: &str,
        session: u32,
    ) -> io::Result<Result<Arc<Storage>, Outcome>> {
        self.fan_stop_store(mailbox, sid, session, |runtime, sid, session, custody| {
            runtime
                .capture_save(sid, session, custody)
                .map(|saveable| (saveable.storage, saveable.fresh))
        })
    }

    /// The store `capture` admits, with its projection retained so the saved
    /// settings show in status. A refused capture, or no authenticated
    /// Reader, is its reply.
    fn fan_stop_store(
        &self,
        mailbox: &MailboxSource,
        sid: &str,
        session: u32,
        capture: impl FnOnce(
            &Self,
            &str,
            u32,
            Arc<dyn ReadCustody>,
        ) -> io::Result<(Arc<Storage>, Arc<dyn Fresh>)>,
    ) -> io::Result<Result<Arc<Storage>, Outcome>> {
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(Err(Outcome::blocked(
                "Authenticated thermal custody is unavailable.",
            )));
        };
        reader.custody().verify_integrity()?;
        let (storage, _fresh) = match capture(self, sid, session, reader.custody()) {
            Ok(captured) => captured,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => {
                #[cfg(feature = "service-profile-triggers-v1")]
                if is_competing_controller(&error) {
                    self.drop_for_controller(sid, session, &error);
                }
                return Ok(Err(self.refused_capture(
                    reader,
                    (sid, session),
                    "Saved configuration or the current session is unavailable",
                    &error,
                )));
            }
        };
        reader.retain_policy(self.thermal_policy(sid.to_owned(), session, reader.custody()));
        Ok(Ok(storage))
    }

    /// The private Fan Stop projection of `sid` in `session`: the saved
    /// settings and managed's automation state for them, and the Stop its
    /// pair could enter next.
    pub(super) fn project_fan_stop(
        &self,
        projected: Snapshot,
        #[cfg_attr(
            not(feature = "service-fan-stop-guardian-client-v1"),
            allow(unused_variables)
        )]
        store: &Storage,
        settings: &FanStopSettings,
        #[cfg_attr(
            not(feature = "service-fan-stop-guardian-client-v1"),
            allow(unused_variables)
        )]
        fresh: &dyn Fresh,
        sid: &str,
        session: u32,
    ) -> io::Result<Snapshot> {
        // This pair's next Stop, where a guardian controller could run one.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        let projected = match self.fan_stop_service() {
            Some(service) => {
                let projected = service.project(projected);
                let can_stop = self.fan_stop_can_stop(&projected, store, fresh);
                // Managed's status keeps offering the Stop while its
                // observation is late; the request needs current evidence.
                projected
                    .with_fan_stop_can_stop(can_stop)
                    .with_retained_fan_stop_offer(|status| {
                        self.fan_stop_would_stop(status, store, fresh)
                    })
            }
            None => projected,
        };
        Ok(self.project_saved_fan_stop(projected, settings, sid, session))
    }

    /// The same projection for a status read whose write capture admits
    /// nothing, in low power. Managed's status shows the active user's saved
    /// settings and automation state there (`ProjectAutomaticFanStop`), so
    /// this shows them too. It only reads: no `canStop` is projected, so a
    /// Stop is never offered, and every write gate is unchanged.
    pub(super) fn project_fan_stop_read_only(
        &self,
        projected: Snapshot,
        store: &Storage,
        sid: &str,
        session: u32,
    ) -> io::Result<Snapshot> {
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        let projected = match self.fan_stop_service() {
            Some(service) => service.project(projected).with_fan_stop_can_stop(false),
            None => projected,
        };
        let settings = store.fan_stop_settings()?;
        Ok(self.project_saved_fan_stop(projected, &settings, sid, session))
    }

    /// Managed `ProjectAutomaticFanStop` over `projected`: `sid`'s saved
    /// settings and the automation state `session`'s eligibility shows.
    fn project_saved_fan_stop(
        &self,
        projected: Snapshot,
        settings: &FanStopSettings,
        sid: &str,
        session: u32,
    ) -> Snapshot {
        let eligibility = self.fan_stop.borrow().view(sid, session);
        projected.with_fan_stop_automation(settings, &eligibility)
    }
}

fn stored(message: &str) -> Outcome {
    Outcome {
        status: STORED,
        message: message.into(),
    }
}

fn failed(message: String) -> Outcome {
    Outcome {
        status: FAILED,
        message,
    }
}

/// Managed's `thermalChanged`: whether `next` changes the policy an owned
/// Stop runs under (`SetFanStopSettingsAsync`).
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
fn thermal_policy_changed(previous: &FanStopSettings, next: &FanStopSettings) -> bool {
    previous.end_mode != next.end_mode
        || previous.cpu_limit_celsius != next.cpu_limit_celsius
        || previous.gpu_limit_celsius != next.gpu_limit_celsius
        || previous.seconds_above_limit != next.seconds_above_limit
        || previous.cpu_immediate_cutoff_celsius != next.cpu_immediate_cutoff_celsius
        || previous.gpu_immediate_cutoff_celsius != next.gpu_immediate_cutoff_celsius
}

/// Every error a store save returns comes from a read before its
/// transaction, so nothing was written.
fn unreadable(error: &io::Error) -> String {
    format!(
        "The requested intent was rejected: The saved configuration could not be read: {error}. The saved configuration is unchanged."
    )
}

#[cfg(test)]
impl Runtime {
    /// The automatic Stop eligibility `sid` in `session` sees, read without
    /// the operation gate a waiting request queues on.
    pub(in super::super) fn fan_stop_view_for_tests(&self, sid: &str, session: u32) -> Eligibility {
        self.fan_stop.borrow().view(sid, session)
    }

    /// The supply class automatic Stop's power boundary compares the next
    /// one with.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    pub(in super::super) fn fan_stop_power_for_tests(&self) -> Option<i32> {
        self.fan_stop.borrow().power
    }

    /// Automatic Stop's cool timer.
    #[cfg(feature = "service-fan-stop-automatic-v1")]
    pub(in super::super) fn fan_stop_timer_for_tests(
        &self,
    ) -> openblade_domain::fan_stop::automatic::CoolTimer {
        self.fan_stop.borrow().timer.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openblade_domain::fan_stop::eligibility::{Mode, PauseReason};

    fn shown(automation: &Automation, sid: &str, session: u32) -> (Mode, PauseReason) {
        let eligibility = automation.view(sid, session);
        (eligibility.mode(), eligibility.reason())
    }

    #[test]
    fn automation_follows_managed_eligibility() {
        let session_changed = (Mode::Paused, PauseReason::SessionChanged);
        let armed = (Mode::Armed, PauseReason::None);
        let mut automation = Automation::default();
        // Nothing has acted: every pair sees the activation pause.
        assert_eq!(shown(&automation, "S-1", 1), session_changed);
        automation.activate("S-1", 1);
        assert_eq!(shown(&automation, "S-1", 1), session_changed);
        let expected = automation.eligibility;
        assert!(automation.eligibility.arm(expected));
        assert_eq!(shown(&automation, "S-1", 1), armed);
        // Another session, or another user, sees its own activation pause,
        // and acting pauses the owner's arming.
        assert_eq!(shown(&automation, "S-1", 2), session_changed);
        assert_eq!(shown(&automation, "S-2", 1), session_changed);
        automation.activate("S-1", 1);
        assert_eq!(shown(&automation, "S-1", 1), armed);
        automation.activate("S-2", 1);
        automation.activate("S-1", 1);
        assert_eq!(shown(&automation, "S-1", 1), session_changed);
        // Every change advances the generation, so an arm captured before
        // it fails, as managed's compare-and-exchange does.
        assert!(!automation.eligibility.arm(expected));
        assert!(automation.at(Boundary::ManualAuto));
        assert!(!automation.at(Boundary::ManualAuto));
        assert_eq!(
            shown(&automation, "S-1", 1),
            (Mode::Paused, PauseReason::ManualAuto)
        );
        automation.eligibility.disable();
        assert_eq!(
            shown(&automation, "S-1", 1),
            (Mode::Disabled, PauseReason::None)
        );
    }

    /// Managed `BeginSessionAdmission`: another pair pauses an armed
    /// eligibility and keeps it owned; the owner's own requests do not.
    #[test]
    fn another_pair_s_admission_pauses_an_armed_eligibility() {
        let mut automation = Automation::default();
        automation.activate("S-1", 1);
        let expected = automation.eligibility;
        assert!(automation.eligibility.arm(expected));
        assert!(!automation.admit("S-1", 1));
        assert_eq!(
            shown(&automation, "S-1", 1),
            (Mode::Armed, PauseReason::None)
        );
        assert!(automation.admit("S-2", 1));
        assert_eq!(
            shown(&automation, "S-1", 1),
            (Mode::Paused, PauseReason::SessionChanged)
        );
        // Paused stays paused, but the generation still advances.
        let paused = automation.eligibility;
        assert!(!automation.admit("S-1", 2));
        assert_ne!(automation.eligibility, paused);
    }

    /// The power boundary pauses an armed eligibility on a known increase
    /// only, and an unclassified supply keeps the last known baseline.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    #[test]
    fn the_power_baseline_pauses_on_a_known_increase_only() {
        use openblade_domain::fan_stop::eligibility::power;
        let armed = |automation: &mut Automation| {
            let expected = automation.eligibility;
            assert!(automation.eligibility.arm(expected));
        };
        let mut automation = Automation::default();
        automation.activate("S-1", 1);
        armed(&mut automation);
        // The first known class sets the baseline and pauses nothing.
        assert!(!automation.observe_power(power::USB_C));
        // A decrease does not pause.
        assert!(!automation.observe_power(power::BATTERY));
        assert_eq!(
            shown(&automation, "S-1", 1),
            (Mode::Armed, PauseReason::None)
        );
        // Unknown feeds nothing: Battery stays the baseline, so the next
        // known class is compared against it and its increase pauses.
        assert!(!automation.observe_power(power::EXTERNAL_UNKNOWN));
        assert_eq!(automation.power, Some(power::BATTERY));
        assert!(automation.observe_power(power::USB_C));
        assert_eq!(
            shown(&automation, "S-1", 1),
            (Mode::Paused, PauseReason::PowerChanged)
        );
        // An equal class is no boundary.
        armed(&mut automation);
        let before = automation.eligibility;
        assert!(!automation.observe_power(power::USB_C));
        assert_eq!(automation.eligibility, before);
    }

    /// Managed `ObserveAutomaticFanStopCompletion`: an unresolved or
    /// failed guardian status pauses for safety, and each released
    /// operation is observed once; only a completed thermal exit keeps the
    /// eligibility.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    #[test]
    fn each_released_operation_is_observed_once_by_how_it_ended() {
        use openblade_domain::fan_stop::{
            EndReason,
            guardian::{Snapshot, status},
            reservation::OperationId,
        };
        let operation = |n: u8| {
            OperationId::parse(&format!("0f8fad5b-d9cb-469f-a165-7086772895{n:02x}")).unwrap()
        };
        let armed = |automation: &mut Automation| {
            let expected = automation.eligibility;
            assert!(automation.eligibility.arm(expected));
        };
        let safety = (Mode::Paused, PauseReason::SafetyCondition);
        let mut automation = Automation::default();
        automation.activate("S-1", 1);
        armed(&mut automation);
        let failed = status::recovery(
            operation(1),
            1,
            true,
            EndReason::None,
            None,
            "failed".into(),
        );
        assert!(automation.observe_completion(&failed));
        assert_eq!(shown(&automation, "S-1", 1), safety);

        armed(&mut automation);
        let thermal = Snapshot {
            owner_exited: true,
            ..status::completed(operation(2), 2, true, EndReason::ThermalThreshold, None)
        };
        assert!(thermal.released());
        assert!(!automation.observe_completion(&thermal));
        assert_eq!(
            shown(&automation, "S-1", 1),
            (Mode::Armed, PauseReason::None)
        );

        // A refusal is no completion, whatever its end reason.
        let refused = Snapshot {
            owner_exited: true,
            ..status::refused(
                operation(3),
                3,
                EndReason::ThermalThreshold,
                "refused".into(),
            )
        };
        assert!(refused.released());
        assert!(automation.observe_completion(&refused));
        assert_eq!(shown(&automation, "S-1", 1), safety);
        // Observed once: arming again is not paused by the same operation.
        armed(&mut automation);
        assert!(!automation.observe_completion(&refused));
        assert_eq!(
            shown(&automation, "S-1", 1),
            (Mode::Armed, PauseReason::None)
        );
    }

    /// Managed `thermalChanged` (`SetFanStopSettingsAsync`): each of the six
    /// fields an owned Stop runs under is a different thermal policy, and
    /// the automatic Stop fields are not.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    #[test]
    fn a_thermal_policy_change_is_any_of_the_six_owned_fields() {
        let previous = FanStopSettings::default();
        let changes: [fn(&mut FanStopSettings); 6] = [
            |s| s.end_mode += 1,
            |s| s.cpu_limit_celsius += 1,
            |s| s.gpu_limit_celsius += 1,
            |s| s.seconds_above_limit += 1,
            |s| s.cpu_immediate_cutoff_celsius += 1,
            |s| s.gpu_immediate_cutoff_celsius += 1,
        ];
        for (n, change) in changes.into_iter().enumerate() {
            let mut next = previous;
            change(&mut next);
            assert!(thermal_policy_changed(&previous, &next), "{n}");
        }
        let automatic = FanStopSettings {
            automatic_enabled: !previous.automatic_enabled,
            automatic_cpu_below_celsius: previous.automatic_cpu_below_celsius + 1,
            automatic_gpu_below_celsius: previous.automatic_gpu_below_celsius + 1,
            seconds_below_limits: previous.seconds_below_limits + 1,
            ..previous
        };
        assert!(!thermal_policy_changed(&previous, &automatic));
    }

    /// Managed `BeginResumeValidationAsync`: the first gate generation is
    /// the baseline, and each move pauses an armed eligibility once.
    #[cfg(feature = "service-profile-triggers-v1")]
    #[test]
    fn a_moved_low_power_gate_pauses_once() {
        let mut automation = Automation::default();
        automation.activate("S-1", 1);
        let expected = automation.eligibility;
        assert!(automation.eligibility.arm(expected));
        assert!(!automation.at_gate(Some(0)));
        assert!(!automation.at_gate(Some(0)));
        assert_eq!(
            shown(&automation, "S-1", 1),
            (Mode::Armed, PauseReason::None)
        );
        assert!(automation.at_gate(Some(1)));
        assert_eq!(
            shown(&automation, "S-1", 1),
            (Mode::Paused, PauseReason::SessionChanged)
        );
        // The same generation again raises nothing, so a later arm holds.
        let expected = automation.eligibility;
        assert!(automation.eligibility.arm(expected));
        assert!(!automation.at_gate(Some(1)));
        assert_eq!(
            shown(&automation, "S-1", 1),
            (Mode::Armed, PauseReason::None)
        );
        // An unreadable gate is a move too, as the tick's own causes take it.
        assert!(automation.at_gate(None));
    }
}
