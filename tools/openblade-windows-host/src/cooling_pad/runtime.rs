//! C# `CoolingPadControlRuntime`: the one serial owner of pad control. Saved
//! settings are inert until an explicit Apply. From then on every start (the
//! service starting, a sign-in, a wake, or the pad connecting) applies the
//! active profile's or the saved settings again; an explicit Release ends
//! this. A possibly submitted operation stops all writes until an explicit
//! successful read.
//!
//! `worker` runs every method on one thread, which is managed's serial gate.
//! Other threads only revoke control and read the status, through `Shared`.
//! Managed schedules with the wall clock and measures with a monotonic one;
//! here both are the one monotonic clock, so a clock change moves no retry.
use super::{
    Cancel, Fault,
    device::Device,
    documents::{DeviceSnapshot, Ownership},
    session::Session,
    store::Store,
};
use openblade_domain::{
    cooling_pad::{FanMode, LightingMode, MAXIMUM_RPM, Settings, control::History, is_valid_rpm},
    fan_curve::Temperatures,
    profile_set::PowerSource,
};
use openblade_protocol::cooling_pad::{
    CUSTOM_EFFECT, Color, FanPreset, LED_COUNT, LightingConfiguration,
};
use std::{
    collections::{HashMap, VecDeque},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    },
};

/// 100 ns ticks of one monotonic clock.
pub(crate) type Clock = Rc<dyn Fn() -> i64>;
pub(crate) const SECOND: i64 = 10_000_000;

/// A fresh check at one submission.
pub(crate) type Admission<'a> = &'a dyn Fn() -> bool;
/// The session and power conditions control needs to keep running.
pub(crate) type Authority = Arc<dyn Fn() -> bool + Send + Sync>;

/// A closed admission (asleep, locked, another user) is checked again each
/// second. An attempt that reached the pad and was refused retries at the
/// longer interval, doubled up to the limit.
const RESUME_ADMISSION: i64 = SECOND;
const RESUME_RETRY: i64 = 5 * SECOND;
const RESUME_LIMIT: i64 = 300 * SECOND;
/// Each check is one full configuration read.
const OUTSIDE_CHECK: i64 = 5 * SECOND;
/// Consecutive comparison reads that may fail before the session is handled
/// as a lost connection.
const OUTSIDE_READ_FAILURES: u32 = 3;
/// Restoring a change made elsewhere is bounded, so OpenBlade never fights
/// another controller.
const OUTSIDE_RESTORATIONS: usize = 3;
const OUTSIDE_WINDOW: i64 = 600 * SECOND;
const DISCOVERY: i64 = 2 * SECOND;
const FRESH_TEMPERATURE: i64 = 5 * SECOND;
const MAXIMUM_LEASES: usize = 8;

const DIFFERENT_PAD: &str = "The cooling pad is on a different USB port, or another pad is connected. Connect the pad you used before to its previous port.";
const WAITING_FOR_TEMPERATURE: &str =
    "Cooling pad curve is waiting for a reading from its selected temperature source.";
const STOPPED: &str = "Cooling pad control is stopped.";
const PANICKED: &str = "Cooling pad control stopped after an internal error. Read the pad's configuration before continuing.";
pub(crate) const SOURCE: &str = "Razer RC21-0230 source-backed experimental";

/// `CoolingPadConnectionState`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum Connection {
    #[default]
    Unavailable = 0,
    Absent = 1,
    PresentExact = 2,
    Ambiguous = 3,
    ObservationFailed = 4,
}

/// `CoolingPadStatusSnapshot`. It holds no measured speed: the backend has no
/// tachometer reading.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Status {
    pub(crate) connected: bool,
    pub(crate) connection: Connection,
    pub(crate) identity: Option<String>,
    pub(crate) requested: Settings,
    pub(crate) active: bool,
    pub(crate) writes_paused: bool,
    pub(crate) recovery_required: bool,
    pub(crate) confirmed_fan_mode: Option<FanMode>,
    pub(crate) confirmed_target_rpm: Option<i32>,
    pub(crate) confirmed_brightness_percent: Option<i32>,
    pub(crate) confirmed_lighting_mode: Option<LightingMode>,
    /// Lighting changed on the pad is left in place and only the fan is
    /// controlled. Automatic writes and comparisons then leave lighting alone
    /// until the user applies settings or releases control.
    pub(crate) lighting_kept: bool,
    pub(crate) message: String,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            connected: false,
            connection: Connection::Unavailable,
            identity: None,
            requested: Settings::default(),
            active: false,
            writes_paused: false,
            recovery_required: false,
            confirmed_fan_mode: None,
            confirmed_target_rpm: None,
            confirmed_brightness_percent: None,
            confirmed_lighting_mode: None,
            lighting_kept: false,
            message: STOPPED.to_owned(),
        }
    }
}

/// `ControlOperationStatus`, for the statuses the pad uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Stored,
    Applied,
    Blocked,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Reply {
    pub(crate) outcome: Outcome,
    pub(crate) message: String,
}

/// `CoolingPadProfileIntent`: the active power source and the settings its
/// power or application profile holds. Without settings the profile uses the
/// ones saved on the cooling pad page. A changed value is a profile change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProfileIntent {
    pub(crate) source: PowerSource,
    pub(crate) settings: Option<Settings>,
}

/// One keyboard lighting frame, already mapped to the strip.
pub(crate) struct MirrorFrame {
    pub(crate) sequence: u64,
    pub(crate) colors: [Color; LED_COUNT],
}

/// What a demand lease's client asks for.
pub(crate) struct Demand {
    pub(crate) id: [u8; 16],
    pub(crate) client: String,
    pub(crate) rpm: i32,
    pub(crate) seconds: i32,
    pub(crate) alive: Authority,
}

/// The exact pad on this host. `open` is None while the pad cannot be opened
/// for now, for example with no pad connected.
pub(crate) trait Provider {
    type Session: Session;
    fn open(&mut self, cancel: &Cancel) -> Result<Option<Device<Self::Session>>, Fault>;
    fn observe(&mut self) -> Connection;
}

/// One raw reading of the sources named (CPU, GPU).
pub(crate) type Temperature = Box<dyn FnMut(bool, bool, &Cancel) -> Temperatures>;
pub(crate) type Mirror = Box<dyn FnMut() -> Option<MirrorFrame>>;

/// The state other threads reach while an operation runs: revoking control,
/// asking for a start, and reading the status.
#[derive(Default)]
pub(crate) struct Shared {
    generation: AtomicU64,
    /// Counted, so a start requested while an operation runs is not cleared
    /// when that one ends.
    starts_requested: AtomicU64,
    starts_served: AtomicU64,
    start_due: AtomicBool,
    /// True from the moment the ownership record is saved, which is before
    /// the first write of an apply.
    retains_ownership: AtomicBool,
    status: Mutex<Status>,
}

impl Shared {
    pub(crate) fn status(&self) -> Status {
        self.lock().clone()
    }

    pub(crate) fn retains_ownership(&self) -> bool {
        self.retains_ownership.load(SeqCst)
    }

    /// Called at lifecycle ingress, before outstanding native work ends.
    pub(crate) fn revoke(&self) {
        self.generation.fetch_add(1, SeqCst);
        self.update(|status| {
            status.recovery_required |= status.active;
            status.active = false;
        });
    }

    /// Revokes control for sleep, shutdown or a user change; the next start
    /// applies the settings again.
    pub(crate) fn revoke_until_next_start(&self) {
        self.revoke();
        self.request_start();
    }

    fn request_start(&self) {
        self.starts_requested.fetch_add(1, SeqCst);
        self.start_due.store(true, SeqCst);
    }

    /// How often control has ended.
    #[cfg(test)]
    pub(crate) fn ended(&self) -> u64 {
        self.generation()
    }

    fn start_pending(&self) -> bool {
        self.starts_requested.load(SeqCst) > self.starts_served.load(SeqCst)
    }

    fn generation(&self) -> u64 {
        self.generation.load(SeqCst)
    }

    fn update(&self, change: impl FnOnce(&mut Status)) {
        change(&mut self.lock());
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Status> {
        // A panic never leaves a torn status: each change is a few stores.
        self.status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

struct Lease {
    client: String,
    rpm: i32,
    expires: i64,
    alive: Authority,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    User,
    Restore,
    Start,
    Switch,
}

/// The choices of "If settings change outside OpenBlade".
#[derive(Clone, Copy)]
pub(crate) struct OutsidePolicy {
    /// Restore the settings instead of releasing control.
    pub(crate) restore: bool,
    /// The lighting ownership opt-in: only it may rewrite lighting that was
    /// changed elsewhere.
    pub(crate) restore_lighting: bool,
}

/// What an apply had done when it ended.
#[derive(Default)]
struct Progress {
    submitted: bool,
    /// A write completed, so the pad no longer matches the settings that ran
    /// before.
    wrote: bool,
}

pub(crate) struct Runtime<P: Provider> {
    provider: P,
    store: Store,
    temperatures: Temperature,
    mirror: Mirror,
    clock: Clock,
    shared: Arc<Shared>,
    history: History,
    leases: HashMap<[u8; 16], Lease>,
    ownership: Option<Ownership>,
    device: Option<Device<P::Session>>,
    owner: Option<String>,
    authority: Authority,
    ownership_loaded: bool,
    configuration_failure: bool,
    next_curve_read: i64,
    mirrored_sequence: Option<u64>,
    next_discovery: i64,
    temperature_at: Option<i64>,
    resume_intent: bool,
    /// The settings page's saved settings. A profile's settings run without
    /// replacing them.
    saved_settings: Settings,
    /// The starts requested before the current operation began.
    starts_seen: u64,
    start_failures: u32,
    /// An automatic apply found nothing to manage. The next profile with
    /// settings still applies.
    idle: bool,
    /// A profile switch that ended after its first write, with nothing
    /// uncertain. It is finished as a switch, also while the power source is
    /// unknown.
    unfinished_switch: Option<ProfileIntent>,
    session_away: bool,
    /// The profile the running settings were chosen for, and the one last
    /// attempted.
    followed_profile: Option<ProfileIntent>,
    attempted_profile: Option<ProfileIntent>,
    /// Mirrors the durable marker: every submission under the retained
    /// ownership was confirmed.
    settled: bool,
    next_resume_attempt: i64,
    /// The configuration read after this session's last confirmed write,
    /// while it controls the pad.
    controlled: Option<DeviceSnapshot>,
    next_outside_check: i64,
    outside_restorations: VecDeque<i64>,
    outside_read_failures: u32,
    /// The session used for the last confirmed write was replaced during
    /// control.
    connection_lost: bool,
    /// The message that explained the last time control stopped. A status
    /// read keeps it, so the page's checks never hide it.
    release_reason: Option<String>,
}

fn closed() -> Authority {
    Arc::new(|| false)
}

impl<P: Provider> Runtime<P> {
    pub(crate) fn new(
        provider: P,
        store: Store,
        temperatures: Temperature,
        mirror: Mirror,
        clock: Clock,
        shared: Arc<Shared>,
    ) -> Self {
        Self {
            provider,
            store,
            temperatures,
            mirror,
            clock,
            shared,
            history: History::default(),
            leases: HashMap::new(),
            ownership: None,
            device: None,
            owner: None,
            authority: closed(),
            ownership_loaded: false,
            configuration_failure: false,
            next_curve_read: i64::MIN,
            mirrored_sequence: None,
            next_discovery: i64::MIN,
            temperature_at: None,
            resume_intent: false,
            saved_settings: Settings::default(),
            starts_seen: 0,
            start_failures: 0,
            idle: false,
            unfinished_switch: None,
            session_away: false,
            followed_profile: None,
            attempted_profile: None,
            settled: false,
            next_resume_attempt: i64::MIN,
            controlled: None,
            next_outside_check: i64::MIN,
            outside_restorations: VecDeque::new(),
            outside_read_failures: 0,
            connection_lost: false,
            release_reason: None,
        }
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    fn status(&self) -> Status {
        self.shared.status()
    }

    fn update(&self, change: impl FnOnce(&mut Status)) {
        self.shared.update(change);
    }

    fn say(&self, message: &str) {
        self.update(|status| status.message = message.to_owned());
    }

    fn see_starts(&mut self) {
        self.starts_seen = self.shared.starts_requested.load(SeqCst);
    }

    fn serve_starts(&self) {
        self.shared.starts_served.store(self.starts_seen, SeqCst);
    }

    fn lighting_kept(&self) -> bool {
        self.shared.lock().lighting_kept
    }

    fn keep_lighting(&self, kept: bool) {
        self.update(|status| status.lighting_kept = kept);
    }

    fn retain(&mut self, ownership: Option<Ownership>) {
        self.shared
            .retains_ownership
            .store(ownership.is_some(), SeqCst);
        self.ownership = ownership;
    }

    /// `SetUserAsync`: loads `user`'s settings after a user change or a failed
    /// load. A storage failure never aborts the laptop's own user activation,
    /// and never substitutes another user's settings.
    pub(crate) fn set_user(&mut self, user: &str, cancel: &Cancel) -> Result<(), Fault> {
        if self.owner.as_deref() == Some(user) && !self.configuration_failure {
            return Ok(());
        }
        self.shared.revoke();
        cancel.check()?;
        self.keep_lighting(false);
        let loaded = self.load_ownership(cancel).and_then(|()| {
            let settings = self.store.load_settings(user, cancel)?;
            Ok((settings, self.store.load_resume_intent(user, cancel)?))
        });
        let failure = match loaded {
            Ok((settings, resume)) => {
                self.resume_intent = resume;
                self.saved_settings = settings;
                self.followed_profile = None;
                self.shared.starts_requested.fetch_add(1, SeqCst);
                self.start_failures = 0;
                self.idle = false;
                self.unfinished_switch = None;
                None
            }
            Err(Fault::Canceled) => return Err(Fault::Canceled),
            Err(fault) => {
                self.resume_intent = false;
                Some(fault)
            }
        };
        self.owner = Some(user.to_owned());
        self.configuration_failure = failure.is_some();
        self.leases.clear();
        self.authority = closed();
        let (retained, settled) = (self.ownership.is_some(), self.settled);
        self.update(|status| {
            status.active = false;
            match &failure {
                None => {
                    status.requested = self.saved_settings.clone();
                    status.recovery_required = retained;
                    status.writes_paused = retained && !settled;
                    status.message = if !retained || settled {
                        STOPPED
                    } else {
                        "Read the cooling pad before restoring retained settings."
                    }
                    .to_owned();
                }
                Some(fault) => {
                    status.requested = Settings::default();
                    status.recovery_required = true;
                    status.writes_paused = true;
                    status.message = bounded(&format!(
                        "Cooling pad settings could not be loaded: {}",
                        fault.message()
                    ));
                }
            }
        });
        Ok(())
    }

    /// `ReadAsync`.
    pub(crate) fn read(&mut self, cancel: &Cancel) -> Result<Reply, Fault> {
        cancel.check()?;
        let read = self.read_core(cancel);
        self.finish_operation();
        read
    }

    fn read_core(&mut self, cancel: &Cancel) -> Result<Reply, Fault> {
        match self.read_configuration(cancel) {
            Err(Fault::Canceled) => Err(Fault::Canceled),
            // A read submits nothing, and a timed-out exchange or the session
            // it retired is not a change or a disconnect. Keep control and the
            // last confirmed status; maintenance reopens the session.
            Err(fault) if self.lost_session(&fault) => Ok(Reply {
                outcome: Outcome::Failed,
                message: bounded(fault.message()),
            }),
            Err(fault) => Ok(self.fail(&fault, false)),
            done => done,
        }
    }

    fn read_configuration(&mut self, cancel: &Cancel) -> Result<Reply, Fault> {
        self.load_ownership(cancel)?;
        if self.configuration_failure {
            return Ok(
                self.block("Cooling pad settings require recovery before control can continue.")
            );
        }
        let status = self.status();
        if !status.active && (status.writes_paused || self.ownership.is_none()) {
            self.device = None;
        }
        let snapshot = self.read_device(cancel)?;
        if self.other_pad(&snapshot) {
            return Ok(self.block(DIFFERENT_PAD));
        }
        self.project(&snapshot);
        let status = self.status();
        let explained = status.active || Some(&status.message) == self.release_reason.as_ref();
        self.update(|status| {
            status.writes_paused = false;
            if !explained {
                status.message = "Cooling pad configuration was read.".to_owned();
            }
        });
        if self.ownership.is_none() {
            self.device = None;
        }
        Ok(self.reply(Outcome::Stored))
    }

    /// A read that timed out, or whose session retired itself, with nothing
    /// submitted.
    fn lost_session(&self, fault: &Fault) -> bool {
        match fault {
            Fault::Timeout => true,
            Fault::Operation { unknown: false, .. } => self.device_unusable(),
            _ => false,
        }
    }

    fn device_unusable(&self) -> bool {
        self.device.as_ref().is_some_and(|device| !device.usable())
    }

    fn other_pad(&self, snapshot: &DeviceSnapshot) -> bool {
        self.ownership
            .as_ref()
            .is_some_and(|owned| owned.baseline.identity != snapshot.identity)
    }

    /// `ApplyAsync`: the user's own Apply from the cooling pad page. It saves
    /// the settings, manages lighting again, and lasts until the power source
    /// or application profile next changes. `profile` is None while the power
    /// source is unknown.
    pub(crate) fn apply(
        &mut self,
        settings: Settings,
        admission: Admission,
        continued: Authority,
        profile: Option<ProfileIntent>,
        cancel: &Cancel,
    ) -> Result<Reply, Fault> {
        if !settings.is_well_formed() {
            return Ok(self.block("Cooling pad settings are invalid."));
        }
        cancel.check()?;
        self.see_starts();
        let profile = profile
            .or_else(|| self.unfinished_switch.clone())
            .or_else(|| self.followed_profile.clone());
        // The page shows a profile's own settings while they run, so an edit
        // then must not replace the page's saved ones, which every other
        // profile uses.
        let own = profile
            .as_ref()
            .is_some_and(|profile| profile.settings.is_some());
        let save = if own && self.saved_settings.manages_pad() {
            Settings {
                allow_demand_api: settings.allow_demand_api,
                ..self.saved_settings.clone()
            }
        } else {
            settings.clone()
        };
        let applied = self.apply_core(
            settings,
            admission,
            Some(continued),
            Kind::User,
            false,
            Some(save),
            cancel,
        );
        if let Ok(Reply {
            outcome: outcome @ (Outcome::Applied | Outcome::Stored),
            ..
        }) = &applied
        {
            // It replaces a start still waiting to be applied, unless control
            // ended meanwhile.
            if self.status().active || *outcome == Outcome::Stored {
                self.serve_starts();
            }
            // Accepted settings start a new allowance for restoring changes
            // made elsewhere.
            self.outside_restorations.clear();
            self.keep_lighting(false);
            self.followed_profile = profile;
            self.unfinished_switch = None;
        }
        self.finish_operation();
        applied
    }

    /// `FinishOperationAsync`: the marker is durable only while ownership is
    /// retained and nothing is uncertain. Failing to record it leaves the safe
    /// answer, "read first".
    fn finish_operation(&mut self) {
        let confirmed = self.ownership.is_some() && !self.status().writes_paused;
        if self.ownership_loaded
            && !self.configuration_failure
            && self.settled != confirmed
            && self
                .store
                .save_settled(confirmed, &Cancel::default())
                .is_ok()
        {
            self.settled = confirmed;
        }
    }

    /// Before a submission, so a service that stops during it reads the pad
    /// before writing again.
    fn clear_settled(&mut self, cancel: &Cancel) -> Result<(), Fault> {
        if self.settled {
            self.store.save_settled(false, cancel)?;
            self.settled = false;
        }
        Ok(())
    }

    /// `ApplyCoreAsync`. A refusal before submission saves nothing, so
    /// maintenance and later starts cannot apply settings that were reported
    /// as not accepted. `keep_lighting` writes only the fan. `save` records
    /// the user's own settings; automatic applies leave the saved ones alone.
    #[allow(clippy::too_many_arguments)] // Managed's own parameters.
    fn apply_core(
        &mut self,
        settings: Settings,
        admission: Admission,
        continued: Option<Authority>,
        kind: Kind,
        keep_lighting: bool,
        save: Option<Settings>,
        cancel: &Cancel,
    ) -> Result<Reply, Fault> {
        let previous_settings = self.status().requested;
        // Loaded here so a failed switch can put the same record back.
        let loaded = self.load_ownership(cancel);
        let previous_ownership = self.ownership.clone();
        let mut progress = Progress::default();
        let applied = loaded.and_then(|()| {
            self.apply_steps(
                settings,
                admission,
                continued,
                kind,
                keep_lighting,
                save,
                &mut progress,
                cancel,
            )
        });
        let fault = match applied {
            Ok(reply) => return Ok(reply),
            Err(fault) => fault,
        };
        let submitted = progress.submitted;
        if fault == Fault::Canceled {
            if submitted {
                self.pause(
                    "Cooling pad submission was interrupted. Read its configuration before continuing.",
                );
            }
            return Err(fault);
        }
        if kind == Kind::Switch && self.is_transient(&fault, submitted) {
            // Nothing is uncertain and the pad was not refused, so a switch is
            // tried again as a switch. A start would overwrite lighting the
            // user chose on the pad.
            if !progress.wrote {
                self.update(|status| status.requested = previous_settings);
                self.restore_ownership_record(previous_ownership);
                return Ok(self.reply(Outcome::Blocked));
            }
            let reply = self.fail(&fault, submitted);
            self.idle = true;
            return Ok(reply);
        }
        // A refused switch ends control, also when nothing was managed before.
        if kind == Kind::Switch {
            self.idle = false;
        }
        Ok(self.fail(&fault, submitted))
    }

    #[allow(clippy::too_many_arguments)] // The parameters of `apply_core`.
    fn apply_steps(
        &mut self,
        settings: Settings,
        admission: Admission,
        continued: Option<Authority>,
        kind: Kind,
        keep_lighting: bool,
        save: Option<Settings>,
        progress: &mut Progress,
        cancel: &Cancel,
    ) -> Result<Reply, Fault> {
        let automatic = matches!(kind, Kind::Start | Kind::Switch);
        let Some(owner) = self.owner.clone().filter(|_| admission()) else {
            return Ok(self.block("The active Windows session cannot control the cooling pad."));
        };
        if self.status().writes_paused {
            return Ok(self.block("Read the retained cooling pad state before applying settings."));
        }
        if self
            .ownership
            .as_ref()
            .is_some_and(|owned| owned.owner != owner)
        {
            return Ok(self.block("Cooling pad control belongs to another Windows user."));
        }
        let baseline = self.read_device(cancel)?;
        if self.other_pad(&baseline) {
            return Ok(self.block(DIFFERENT_PAD));
        }
        // A profile switch must not hide a change made elsewhere since the last
        // comparison. Maintenance handles that change first, under the user's
        // choice for it.
        let status = self.status();
        let controlled = self
            .controlled
            .clone()
            .filter(|_| kind == Kind::Switch && status.active);
        if let Some(expected) = &controlled
            && (self.connection_lost
                || outside_changes(expected, &baseline, &self.managed(&status.requested))
                    != (false, false))
        {
            self.next_outside_check = i64::MIN;
            return Ok(self.reply(Outcome::Blocked));
        }
        let confirmed = controlled.is_some();
        let fan = settings.fan_mode != FanMode::Keep;
        let mut lighting = settings.lighting_mode != LightingMode::Keep && !keep_lighting;
        let owns = |owned: &Option<Ownership>| {
            owned.as_ref().map_or((false, false), |owned| {
                (owned.fan_changed, owned.lighting_changed)
            })
        };
        let (owned_fan, owned_lighting) = owns(&self.ownership);
        // An effect the pad's own button selected but OpenBlade does not decode
        // (7 or 9), or another controller's custom frame (8), could not be put
        // back on Release, so its lighting is not changed while it shows.
        let custom_frame = !owned_lighting
            && [baseline.lighting, baseline.active_lighting]
                .into_iter()
                .flatten()
                .any(|light| light.effect() == CUSTOM_EFFECT);
        let unreadable = baseline.lighting.is_none() || baseline.active_lighting.is_none();
        // The user's fan settings do not wait for that lighting when they apply
        // automatically.
        let leave_lighting = kind != Kind::User
            && fan
            && lighting
            && (custom_frame || unreadable || baseline.brightness_raw.is_none());
        lighting &= !leave_lighting;
        if lighting && (custom_frame || unreadable && baseline.brightness_raw.is_some()) {
            return Ok(self.block("The cooling pad is showing a lighting effect OpenBlade can't read. Choose another effect with the pad's lighting button, or keep the pad's lighting, then try again."));
        }
        if fan && baseline.fan.is_none()
            || lighting && (baseline.lighting.is_none() || baseline.brightness_raw.is_none())
        {
            return Ok(
                self.block("The affected cooling pad settings could not be read for restoration.")
            );
        }

        // A part a profile switch leaves the same is already confirmed and is
        // not written again.
        let running = &status.requested;
        let write_fan = fan && !(confirmed && with_lighting_of(&settings, running) == *running);
        let write_lighting =
            lighting && !(confirmed && with_lighting_of(running, &settings) == *running);
        // A part the new settings keep goes back to the pad's own setting.
        // Otherwise it would stay at the last value of the profile that ended,
        // with nothing updating it.
        let return_fan = automatic && !fan && owned_fan;
        let return_lighting =
            automatic && settings.lighting_mode == LightingMode::Keep && owned_lighting;

        // New settings start a new filter history from the first raw sample.
        if write_fan || !fan {
            self.history = History::default();
        }
        let driven = settings.fan_mode.is_temperature_driven();
        let target = if write_fan && driven {
            match self.curve_target(&settings, cancel)? {
                Some(target) => Some(target),
                // Computed before any submission, so a missing reading is a
                // refusal.
                None => return Ok(self.block(WAITING_FOR_TEMPERATURE)),
            }
        } else {
            (settings.fan_mode == FanMode::Fixed).then_some(settings.fixed_rpm)
        };
        let shared = self.shared.clone();
        let epoch = shared.generation();
        let allowed = || epoch == shared.generation() && !cancel.requested() && admission();
        // Refuse before saving anything: saving first would let maintenance or
        // resumption apply a request this call reports as not accepted.
        if !allowed() {
            return Ok(self.block("Cooling pad authority changed before submission."));
        }
        if let Some(save) = save {
            self.store.save_settings(&owner, &save, cancel)?;
            self.saved_settings = save;
            let resume = fan || lighting;
            if self.resume_intent != resume {
                self.store.save_resume_intent(&owner, resume, cancel)?;
                self.resume_intent = resume;
            }
        }
        self.update(|status| status.requested = settings.clone());
        if !settings.allow_demand_api {
            self.leases.clear();
        }
        // Managed falls back to the admission itself. Every production caller
        // names what continues; without one control ends after this apply.
        self.authority = continued.unwrap_or_else(closed);
        if write_fan || write_lighting || return_fan || return_lighting {
            self.clear_settled(cancel)?;
        }
        if (return_fan || return_lighting)
            && let Some(owned) = &self.ownership
        {
            progress.submitted = true;
            opened(&mut self.device)?.restore(
                &owned.baseline,
                return_fan,
                return_lighting,
                &allowed,
                cancel,
            )?;
            progress.wrote = true;
        }
        let owns_fan = fan || owned_fan && !return_fan;
        let owns_lighting = lighting || owned_lighting && !return_lighting && !leave_lighting;
        if !owns_fan && !owns_lighting {
            if self.ownership.is_some() {
                self.store.clear_ownership(cancel)?;
                self.retain(None);
            }
        } else if self.ownership.is_none()
            || (owned_fan, owned_lighting) != (owns_fan, owns_lighting)
        {
            let mut saved = self
                .ownership
                .as_ref()
                .map_or_else(|| baseline.clone(), |owned| owned.baseline.clone());
            if fan && !owned_fan {
                saved.fan = baseline.fan;
                saved.fan_mode = baseline.fan_mode;
                saved.target_rpm = baseline.target_rpm;
            }
            if lighting && !owned_lighting {
                saved.lighting = baseline.lighting;
                saved.active_lighting = baseline.active_lighting;
                saved.lighting_settings = baseline.lighting_settings.clone();
                saved.brightness_raw = baseline.brightness_raw;
                saved.brightness_percent = baseline.brightness_percent;
                saved.lighting_mode = baseline.lighting_mode;
                saved.device_mode = baseline.device_mode;
            }
            // Kept in memory only once it is durable, so a rejected record
            // blocks nothing later.
            let retained = Ownership {
                owner,
                baseline: saved,
                fan_changed: owns_fan,
                lighting_changed: owns_lighting,
            };
            self.store.save_ownership(&retained, cancel)?;
            self.retain(Some(retained));
        }
        if write_fan {
            progress.submitted = true;
            let fresh = self.freshness();
            opened(&mut self.device)?.set_fan(
                settings.fan_mode,
                target,
                smart_preset(&settings),
                &|| allowed() && (!driven || fresh()),
                cancel,
            )?;
            progress.wrote = true;
        }
        if write_lighting {
            let device = opened(&mut self.device)?;
            if settings.lighting_mode == LightingMode::KeyboardMirror
                && let Some(owned) = self
                    .ownership
                    .as_ref()
                    .filter(|owned| owned.lighting_changed)
            {
                device.bind_lighting_baseline(&owned.baseline)?;
            }
            progress.submitted = true;
            device.set_lighting(&settings, &allowed, cancel)?;
            progress.wrote = true;
        }
        let applied = opened(&mut self.device)?.read_snapshot(cancel)?;
        self.project(&applied);
        let manages = fan || lighting;
        let continues = manages && !cancel.requested() && (self.authority)();
        let retained = self.ownership.is_some();
        self.update(|status| {
            // `revoke` advances the generation before it takes this lock, so
            // one that ran meanwhile is seen here and is never overwritten.
            let continues = continues && epoch == shared.generation();
            status.active = continues;
            status.recovery_required = !continues && retained;
            status.writes_paused = false;
            status.message = if leave_lighting {
                "The cooling pad shows lighting OpenBlade can't read, so it is left as it is and only the fan is controlled. Choose another effect with the pad's lighting button, then apply lighting again."
            } else if manages {
                "Cooling pad settings applied."
            } else if automatic {
                STOPPED
            } else {
                "Cooling pad settings saved."
            }
            .to_owned();
        });
        // A start applies lighting again, so only lighting it could not change
        // stays kept.
        if kind == Kind::Start || leave_lighting {
            self.keep_lighting(leave_lighting);
        }
        self.idle = automatic && !manages;
        // The confirmed configuration a later read compares to find a change
        // made elsewhere.
        let active = self.status().active;
        self.controlled = active.then_some(applied);
        // Control ended during the final read, so the settings apply again when
        // it can return.
        if manages && !active {
            self.shared.request_start();
        }
        self.next_outside_check = self.now() + OUTSIDE_CHECK;
        self.outside_read_failures = 0;
        self.connection_lost = false;
        self.next_curve_read = self.now() + SECOND;
        self.mirrored_sequence = None;
        if self.idle && self.ownership.is_none() {
            self.device = None;
        }
        Ok(self.reply(if manages {
            Outcome::Applied
        } else {
            Outcome::Stored
        }))
    }

    /// `RestoreOwnershipRecordAsync`: the record is saved before the first
    /// write. When that write never happened, it must not keep claiming a part
    /// OpenBlade did not change, or a later handback would overwrite it.
    fn restore_ownership_record(&mut self, previous: Option<Ownership>) {
        if self.ownership == previous {
            return;
        }
        let cancel = Cancel::default();
        let restored = match &previous {
            None => self.store.clear_ownership(&cancel),
            Some(previous) => self.store.save_ownership(previous, &cancel),
        };
        if restored.is_ok() {
            self.retain(previous);
        }
    }

    /// `IsTransient`: a failure that submitted nothing and is not a refusal,
    /// such as from a competing controller.
    fn is_transient(&self, fault: &Fault, submitted: bool) -> bool {
        match fault {
            Fault::Operation {
                unknown, deferred, ..
            } => !unknown && (*deferred || self.device_unusable()),
            Fault::Timeout | Fault::Io(_) => !submitted,
            Fault::Canceled | Fault::Other(_) => false,
        }
    }

    /// `ReleaseAsync` as every production caller uses it: the restoration
    /// belongs to the service, whichever user is active. `user_requested` is
    /// the page's own Release, which also ends resumption.
    pub(crate) fn release(
        &mut self,
        admission: Admission,
        user_requested: bool,
        cancel: &Cancel,
    ) -> Result<Reply, Fault> {
        self.shared.revoke();
        cancel.check()?;
        let mut submitted = false;
        let released = self.release_steps(admission, user_requested, &mut submitted, cancel);
        let released = match released {
            Err(Fault::Canceled) => {
                if submitted {
                    self.pause("Cooling pad restoration was interrupted. Read its configuration before continuing.");
                }
                Err(Fault::Canceled)
            }
            Err(fault) => Ok(self.fail(&fault, submitted)),
            done => done,
        };
        self.finish_operation();
        released
    }

    fn release_steps(
        &mut self,
        admission: Admission,
        user_requested: bool,
        submitted: &mut bool,
        cancel: &Cancel,
    ) -> Result<Reply, Fault> {
        self.leases.clear();
        // A service handback keeps lighting left as changed elsewhere for
        // resumption.
        if user_requested {
            self.keep_lighting(false);
            // Nothing from the ended control may decide what the user's next
            // Apply saves or runs.
            self.idle = false;
            self.unfinished_switch = None;
            self.followed_profile = None;
        }
        self.load_ownership(cancel)?;
        if user_requested
            && self.resume_intent
            && let Some(owner) = &self.owner
        {
            // The user stopped control. Later handbacks must not start it again.
            self.store.save_resume_intent(owner, false, cancel)?;
            self.resume_intent = false;
        }
        let Some(owned) = self.ownership.clone() else {
            self.update(|status| {
                status.active = false;
                status.message = STOPPED.to_owned();
            });
            return Ok(self.reply(Outcome::Stored));
        };
        if self.status().writes_paused {
            return Ok(self.block("Read the cooling pad before restoring retained settings."));
        }
        let current = self.read_device(cancel)?;
        if self.other_pad(&current) {
            return Ok(self.block(DIFFERENT_PAD));
        }
        let shared = self.shared.clone();
        let epoch = shared.generation();
        let allowed = || epoch == shared.generation() && !cancel.requested() && admission();
        if !allowed() {
            return Ok(self.block("Cooling pad restoration is not currently admitted."));
        }
        self.clear_settled(cancel)?;
        *submitted = true;
        let device = opened(&mut self.device)?;
        device.restore(
            &owned.baseline,
            owned.fan_changed,
            owned.lighting_changed,
            &allowed,
            cancel,
        )?;
        let restored = device.read_snapshot(cancel)?;
        self.project(&restored);
        self.store.clear_ownership(cancel)?;
        self.retain(None);
        self.controlled = None;
        self.update(|status| {
            status.active = false;
            status.recovery_required = false;
            status.writes_paused = false;
            status.message = "Saved cooling pad settings restored.".to_owned();
        });
        self.device = None;
        Ok(self.reply(Outcome::Applied))
    }

    /// `MaintainAsync`: one tick of the loop. The connection every two
    /// seconds, the fan target every second, a comparison with the confirmed
    /// configuration every five, and the latest keyboard frame.
    pub(crate) fn maintain(
        &mut self,
        admission: Admission,
        policy: OutsidePolicy,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        cancel.check()?;
        self.see_starts();
        let mut submitted = false;
        let epoch = self.shared.generation();
        let maintained = self.maintain_steps(admission, policy, epoch, &mut submitted, cancel);
        let ended = match maintained {
            Ok(()) => Ok(()),
            Err(Fault::Canceled) => {
                if submitted {
                    self.pause("Cooling pad submission was interrupted. Read its configuration before continuing.");
                }
                Err(Fault::Canceled)
            }
            Err(fault) => {
                let status = self.status();
                // A local deferral submitted no write and changed no firmware
                // state. The next tick gets a fresh admission.
                let deferred = matches!(
                    fault,
                    Fault::Operation {
                        deferred: true,
                        unknown: false,
                        ..
                    }
                ) && !cancel.requested()
                    && epoch == self.shared.generation()
                    && status.active
                    && !status.writes_paused
                    && (self.authority)();
                if !deferred {
                    self.fail(&fault, submitted);
                }
                Ok(())
            }
        };
        self.finish_operation();
        ended
    }

    fn maintain_steps(
        &mut self,
        admission: Admission,
        policy: OutsidePolicy,
        epoch: u64,
        submitted: &mut bool,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        self.observe_connection();
        let status = self.status();
        if !status.active || status.writes_paused {
            return Ok(());
        }
        if !(self.authority)() {
            // The session's return is a start and applies the settings again.
            self.shared.revoke_until_next_start();
            self.say(
                "Cooling pad control paused because its Windows session, power or controller changed.",
            );
            self.leases.clear();
            return Ok(());
        }
        // A fresh submission window can close during harmless classification
        // work. Defer that tick while the user's and session's ownership holds.
        if !admission() {
            return Ok(());
        }
        let shared = self.shared.clone();
        let authority = self.authority.clone();
        // Control ends on another thread only through `revoke`, which the
        // generation shows.
        let allowed =
            || epoch == shared.generation() && !cancel.requested() && authority() && admission();
        let settings = status.requested;
        let driven = settings.fan_mode.is_temperature_driven();
        let mut fan_target = None;
        if self.now() >= self.next_curve_read && (settings.fan_mode == FanMode::Fixed || driven) {
            self.next_curve_read = self.now() + SECOND;
            self.expire_leases();
            let mut target = settings.fixed_rpm;
            if driven {
                let Some(curve) = self.curve_target(&settings, cancel)? else {
                    // A missing reading pauses curve updates only. The last
                    // confirmed target keeps running, and no write can use a
                    // stale reading because its freshness was cleared.
                    self.say(WAITING_FOR_TEMPERATURE);
                    return Ok(());
                };
                target = curve;
            }
            self.update(|status| {
                if status.message == WAITING_FOR_TEMPERATURE {
                    status.message =
                        "Cooling pad curve is following its temperature source again.".to_owned();
                }
            });
            if settings.allow_demand_api {
                target = self
                    .leases
                    .values()
                    .map(|lease| lease.rpm)
                    .fold(target, i32::max);
            }
            fan_target = (self.status().confirmed_target_rpm != Some(target)).then_some(target);
        }
        // A fan write reselects the mode's preset, which would hide a change
        // made elsewhere, so one runs only after a fresh comparison. Otherwise
        // compare at a bounded interval.
        if let Some(expected) = self.controlled.clone()
            && (fan_target.is_some() || self.now() >= self.next_outside_check)
        {
            self.next_outside_check = self.now() + OUTSIDE_CHECK;
            if self.connection_lost || self.device_unusable() {
                return self.recover_lost_connection(&expected, policy, admission, cancel);
            }
            let current = match self.read_device(cancel) {
                Ok(current) => current,
                Err(fault) if self.lost_session(&fault) || matches!(fault, Fault::Io(_)) => {
                    // A transient read failure is not a change and submitted
                    // nothing. Keep control and defer this tick's write.
                    self.outside_read_failures += 1;
                    if self.outside_read_failures < OUTSIDE_READ_FAILURES {
                        return Ok(());
                    }
                    // The reopen gets its own failure allowance.
                    self.outside_read_failures = 0;
                    self.device = None;
                    return self.recover_lost_connection(&expected, policy, admission, cancel);
                }
                Err(fault) => return Err(fault),
            };
            if self.connection_lost {
                // The read reopened the session, so it cannot be compared with
                // the old one's.
                return self.recover_lost_connection(&expected, policy, admission, cancel);
            }
            self.outside_read_failures = 0;
            let changed = outside_changes(&expected, &current, &self.managed(&settings));
            if changed != (false, false) {
                return self.handle_outside_change(current, changed, policy, admission, cancel);
            }
        }
        if let Some(demand) = fan_target {
            *submitted = true;
            let fresh = self.freshness();
            opened(&mut self.device)?.set_fan(
                settings.fan_mode,
                Some(demand),
                smart_preset(&settings),
                &|| allowed() && (!driven || fresh()),
                cancel,
            )?;
            // `set_fan` ends only after its independent readback.
            self.update(|status| status.confirmed_target_rpm = Some(demand));
            if settings.fan_mode == FanMode::Fixed
                && let Some(record) = self
                    .controlled
                    .as_mut()
                    .and_then(|controlled| controlled.fan.as_mut())
            {
                // A fixed target is stored in the fan record; compare later
                // reads with the new value.
                record.configured_rpm = demand;
            }
        }
        // A lost session waits for the next check to reconnect and reapply.
        if self.managed(&settings).lighting_mode == LightingMode::KeyboardMirror
            && !self.connection_lost
            && self.device.as_ref().is_some_and(Device::usable)
            && let Some(frame) = (self.mirror)()
            && Some(frame.sequence) != self.mirrored_sequence
        {
            *submitted = true;
            opened(&mut self.device)?.push_mirror_frame(&frame.colors, &allowed, cancel)?;
            self.mirrored_sequence = Some(frame.sequence);
        }
        Ok(())
    }

    /// The restorations left in the current window.
    fn may_restore_outside(&mut self) -> bool {
        let now = self.now();
        while self
            .outside_restorations
            .front()
            .is_some_and(|at| now - at >= OUTSIDE_WINDOW)
        {
            self.outside_restorations.pop_front();
        }
        self.outside_restorations.len() < OUTSIDE_RESTORATIONS
    }

    /// `HandleOutsideChangeAsync`: a read found a controlled part changed by
    /// another controller, the pad itself or its buttons.
    fn handle_outside_change(
        &mut self,
        current: DeviceSnapshot,
        changed: (bool, bool),
        policy: OutsidePolicy,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        let (fan, lighting) = changed;
        let allowance = self.may_restore_outside();
        let mut restore = policy.restore;
        if restore && lighting && !policy.restore_lighting {
            // Only the lighting opt-in may rewrite lighting changed elsewhere.
            // A controlled fan stays controlled: the pad's fan button can also
            // reset its lighting.
            if !self.keep_outside_lighting(cancel)? {
                restore = false;
            } else if !fan {
                self.controlled = Some(current);
                self.say("The cooling pad lighting was changed outside OpenBlade and is left as it is. Apply lighting again to manage it.");
                return Ok(());
            }
        }
        if restore && allowance {
            // The same admitted, read-back apply as a user's change. A refused
            // or failed apply reports and stops as it would for the user; it is
            // not retried here.
            let now = self.now();
            self.outside_restorations.push_back(now);
            let result = self.reapply(admission, cancel)?;
            let kept = self.lighting_kept();
            // Lighting that turned out to be unreadable has its own message.
            if result.outcome == Outcome::Applied && (fan || !kept) {
                self.say(if lighting && kept {
                    "The cooling pad fan was changed outside OpenBlade and restored. Its lighting changed too and is left as it is."
                } else {
                    "Cooling pad settings changed outside OpenBlade and were restored."
                });
            }
            // A refused restoration would otherwise repeat at every check.
            if result.outcome == Outcome::Blocked && self.status().active {
                return self.release_after_outside_change(
                    current,
                    changed,
                    "Cooling pad settings changed outside OpenBlade and could not be restored. OpenBlade stopped controlling it.",
                    admission,
                    cancel,
                );
            }
            return Ok(());
        }
        // Notify me, or another controller keeps changing the pad: stop
        // instead of fighting it.
        self.release_after_outside_change(
            current,
            changed,
            if restore {
                "Another app keeps changing the cooling pad. OpenBlade stopped controlling it."
            } else {
                "Cooling pad settings changed outside OpenBlade. OpenBlade stopped controlling it."
            },
            admission,
            cancel,
        )
    }

    /// The running settings once more, with the authority they run under.
    fn reapply(&mut self, admission: Admission, cancel: &Cancel) -> Result<Reply, Fault> {
        let requested = self.status().requested;
        let authority = self.authority.clone();
        let kept = self.lighting_kept();
        self.apply_core(
            requested,
            admission,
            Some(authority),
            Kind::Restore,
            kept,
            None,
            cancel,
        )
    }

    /// `RecoverLostConnectionAsync`: the session of the last confirmed write
    /// retired itself. A new session cannot tell which fan owner or effect
    /// record the old one confirmed, so those cannot be compared. "Restore
    /// them" applies the settings again within the allowance; "Notify me"
    /// stops control.
    fn recover_lost_connection(
        &mut self,
        expected: &DeviceSnapshot,
        policy: OutsidePolicy,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        self.connection_lost = true;
        if self.device_unusable() {
            self.device = None;
        }
        if !policy.restore || !self.may_restore_outside() {
            self.device = None;
            self.stop_lost(if policy.restore {
                "The connection to the cooling pad keeps failing. OpenBlade stopped controlling it."
            } else {
                "The connection to the cooling pad was lost. OpenBlade stopped controlling it; apply settings again to continue."
            });
            return Ok(());
        }
        if self.device.is_none() {
            self.device = self.provider.open(cancel)?;
        }
        if self.device.is_none() {
            // Native retirement of the old session can hold the pad briefly.
            self.outside_read_failures += 1;
            if self.outside_read_failures >= OUTSIDE_READ_FAILURES {
                self.stop_lost("The cooling pad connection could not be reopened. OpenBlade stopped controlling it.");
            }
            return Ok(());
        }
        let requested = self.status().requested;
        if self.managed(&requested).lighting_mode != LightingMode::Keep && !policy.restore_lighting
        {
            // The stored effect, brightness and device mode read the same
            // through any session. Without the lighting opt-in, a change there
            // is left as it is; a controlled fan is still applied again,
            // otherwise control is released.
            let current = self.read_device(cancel)?;
            let changed = !same_effect(expected.lighting, current.lighting)
                || expected.brightness_raw != current.brightness_raw
                || expected.device_mode != current.device_mode;
            if changed && !self.keep_outside_lighting(cancel)? {
                let notify = OutsidePolicy {
                    restore: false,
                    restore_lighting: false,
                };
                return self.handle_outside_change(
                    current,
                    (false, true),
                    notify,
                    admission,
                    cancel,
                );
            }
        }
        let now = self.now();
        let result = self.reapply(admission, cancel)?;
        let status = self.status();
        if result.outcome == Outcome::Applied {
            self.outside_restorations.push_back(now);
            self.say(
                "The cooling pad connection was reopened and its settings were applied again.",
            );
        } else if status.active && status.message != WAITING_FOR_TEMPERATURE {
            // A refused reapply would otherwise repeat at every check. A curve
            // waiting for a reading submitted nothing and is tried again.
            self.shared.revoke();
            self.say("The cooling pad connection was reopened, but its settings could not be applied again. OpenBlade stopped controlling it.");
            self.release_reason = Some(self.status().message);
        }
        Ok(())
    }

    fn stop_lost(&mut self, message: &str) {
        self.fail(&Fault::Io(message.to_owned()), false);
        self.release_reason = Some(self.status().message);
    }

    /// `ReleaseAfterOutsideChangeAsync`: releases control without overwriting
    /// the change. It restores the original settings only for the parts this
    /// service changed and nothing else has changed since.
    fn release_after_outside_change(
        &mut self,
        current: DeviceSnapshot,
        changed: (bool, bool),
        message: &str,
        admission: Admission,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        self.shared.revoke();
        self.leases.clear();
        self.keep_lighting(false);
        self.authority = closed();
        self.controlled = None;
        // The change stays until the next start applies the settings again.
        self.serve_starts();
        let mut submitted = false;
        let released =
            self.release_changed_parts(current, changed, admission, &mut submitted, cancel);
        match released {
            Ok(current) => {
                self.project(&current);
                self.update(|status| {
                    status.active = false;
                    status.recovery_required = false;
                    status.writes_paused = false;
                    status.message = message.to_owned();
                });
                self.release_reason = Some(message.to_owned());
                self.device = None;
                Ok(())
            }
            Err(Fault::Canceled) => {
                if submitted {
                    self.pause("Cooling pad restoration was interrupted. Read its configuration before continuing.");
                }
                Err(Fault::Canceled)
            }
            Err(fault) => {
                self.fail(&fault, submitted);
                Ok(())
            }
        }
    }

    fn release_changed_parts(
        &mut self,
        mut current: DeviceSnapshot,
        (fan_outside, lighting_outside): (bool, bool),
        admission: Admission,
        submitted: &mut bool,
        cancel: &Cancel,
    ) -> Result<DeviceSnapshot, Fault> {
        let Some(owned) = self.ownership.clone() else {
            return Ok(current);
        };
        let fan = owned.fan_changed && !fan_outside;
        let lighting = owned.lighting_changed && !lighting_outside;
        if fan || lighting {
            let shared = self.shared.clone();
            let epoch = shared.generation();
            let allowed = || epoch == shared.generation() && !cancel.requested() && admission();
            self.clear_settled(cancel)?;
            *submitted = true;
            let device = opened(&mut self.device)?;
            device.restore(&owned.baseline, fan, lighting, &allowed, cancel)?;
            current = device.read_snapshot(cancel)?;
        }
        self.store.clear_ownership(cancel)?;
        self.retain(None);
        Ok(current)
    }

    /// The parts of `settings` OpenBlade currently writes and compares.
    fn managed(&self, settings: &Settings) -> Settings {
        let mut managed = settings.clone();
        if self.lighting_kept() {
            managed.lighting_mode = LightingMode::Keep;
        }
        managed
    }

    /// `KeepOutsideLightingAsync`: leaves lighting changed elsewhere in place
    /// while a controlled fan stays controlled. A release then restores only
    /// the fan. False when the fan is not controlled.
    fn keep_outside_lighting(&mut self, cancel: &Cancel) -> Result<bool, Fault> {
        let fan = self.status().requested.fan_mode != FanMode::Keep;
        let Some(owned) = self
            .ownership
            .clone()
            .filter(|owned| fan && owned.fan_changed)
        else {
            return Ok(false);
        };
        self.keep_lighting(true);
        if owned.lighting_changed {
            let owned = Ownership {
                lighting_changed: false,
                ..owned
            };
            // Managed changes its own copy first, too: lighting is no longer
            // this service's change even when the record cannot be saved.
            self.retain(Some(owned.clone()));
            self.store.save_ownership(&owned, cancel)?;
        }
        Ok(true)
    }

    fn observe_connection(&mut self) {
        let now = self.now();
        if now < self.next_discovery {
            return;
        }
        self.next_discovery = now + DISCOVERY;
        let connection = self.provider.observe();
        match connection {
            Connection::PresentExact => self.update(|status| {
                status.connected = true;
                status.connection = connection;
            }),
            Connection::Absent => {
                if self.status().connection != Connection::Absent {
                    self.shared.request_start();
                }
                self.shared.revoke();
                self.leases.clear();
                self.authority = closed();
                let recovery = self.ownership.is_some() || self.configuration_failure;
                self.update(|status| {
                    status.active = false;
                    status.connected = false;
                    status.connection = connection;
                    status.recovery_required = recovery;
                    status.message =
                        "Cooling pad disconnected. Saved settings are retained.".to_owned();
                });
                // A confirmed unplug ends control without a cleanup write.
                self.device = None;
            }
            // Unknown discovery is not absence; keep the last confirmed state.
            _ => self.update(|status| status.connection = connection),
        }
    }

    /// `FollowSavedControlAsync`: applies settings the user already chose: at
    /// every start, whatever the pad shows, and while control runs, when the
    /// power source or application changes to a profile with other settings.
    /// The profile's settings come first, then the saved ones. An uncertain
    /// write waits for a read, and an explicit Release ends this. `profile` is
    /// None while the power source is unknown.
    pub(crate) fn follow(
        &mut self,
        user: &str,
        mut profile: Option<ProfileIntent>,
        admission: Admission,
        continued: &Authority,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        // The session's return is a start even when control had already ended
        // before it left.
        if !continued() {
            self.session_away = true;
        } else if self.session_away {
            self.session_away = false;
            if !self.status().active {
                self.shared.request_start();
            }
        }
        let confirmed_profile = profile.clone();
        if profile.is_none() {
            profile = self.switch_to_finish();
        }
        if self.shared.start_due.swap(false, SeqCst) || profile != self.attempted_profile {
            self.attempted_profile.clone_from(&profile);
            self.start_failures = 0;
            self.next_resume_attempt = i64::MIN;
        }
        if self.now() < self.next_resume_attempt || !self.follow_needed(user, profile.as_ref()) {
            return Ok(());
        }
        if !admission() {
            self.next_resume_attempt = self.now() + RESUME_ADMISSION;
            return Ok(());
        }
        self.next_resume_attempt = self.now() + RESUME_RETRY;
        self.set_user(user, cancel)?;
        self.see_starts();
        let followed = self.follow_steps(user, confirmed_profile, admission, continued, cancel);
        self.finish_operation();
        followed
    }

    /// The unfinished switch, once nothing else decides what runs.
    fn switch_to_finish(&self) -> Option<ProfileIntent> {
        if self.status().active || self.shared.start_pending() {
            return None;
        }
        self.unfinished_switch.clone()
    }

    fn follow_steps(
        &mut self,
        user: &str,
        confirmed_profile: Option<ProfileIntent>,
        admission: Admission,
        continued: &Authority,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        // Loading the user may have asked for a start meanwhile.
        let profile = confirmed_profile.or_else(|| self.switch_to_finish());
        if !self.follow_needed(user, profile.as_ref()) {
            return Ok(());
        }
        let status = self.status();
        let start = !status.active && self.shared.start_pending();
        // App cooling requests are the user's permission, not part of a
        // profile.
        let target = match profile
            .as_ref()
            .and_then(|profile| profile.settings.as_ref())
        {
            Some(settings) => Settings {
                allow_demand_api: self.saved_settings.allow_demand_api,
                ..settings.clone()
            },
            None => self.saved_settings.clone(),
        };
        // A switch that ended after its first write retains the record and must
        // be finished.
        if !start && target == status.requested && (status.active || self.ownership.is_none()) {
            self.followed_profile = profile;
            return Ok(());
        }
        let keep = !start && self.lighting_kept();
        let result = self.apply_core(
            target,
            admission,
            Some(continued.clone()),
            if start { Kind::Start } else { Kind::Switch },
            keep,
            None,
            cancel,
        )?;
        let status = self.status();
        match result.outcome {
            Outcome::Stored => self.followed(start, profile),
            // Control that ended during the final read leaves the start waiting
            // for the next one.
            Outcome::Applied if status.active => self.followed(start, profile),
            Outcome::Failed if status.writes_paused => {}
            Outcome::Failed if start => {
                // Nothing is uncertain, so this can be tried again, less often
                // each time.
                if !self.shared.start_pending() {
                    self.shared.starts_requested.fetch_add(1, SeqCst);
                }
                self.delay_next_attempt();
            }
            Outcome::Failed if self.idle => {
                self.unfinished_switch = profile;
                self.delay_next_attempt();
            }
            Outcome::Failed => {
                // The switch was refused, so another controller may own the pad.
                // Control stays off until the next start, as when maintenance is
                // refused.
                self.release_reason = Some(status.message);
                self.unfinished_switch = None;
            }
            Outcome::Applied | Outcome::Blocked => {}
        }
        Ok(())
    }

    fn followed(&mut self, start: bool, profile: Option<ProfileIntent>) {
        self.serve_starts();
        self.start_failures = 0;
        self.followed_profile = profile;
        self.unfinished_switch = None;
        if start {
            self.outside_restorations.clear();
        }
    }

    fn delay_next_attempt(&mut self) {
        let delay = (RESUME_RETRY << self.start_failures.min(6)).min(RESUME_LIMIT);
        self.start_failures = self.start_failures.saturating_add(1);
        self.next_resume_attempt = self.now() + delay;
    }

    fn follow_needed(&self, user: &str, profile: Option<&ProfileIntent>) -> bool {
        let status = self.status();
        if status.connection != Connection::PresentExact {
            return false;
        }
        if self.owner.as_deref() != Some(user) {
            return true;
        }
        if self.configuration_failure || status.writes_paused || !self.resume_intent {
            return false;
        }
        let pending = self.shared.start_pending();
        if status.active || self.idle && !pending {
            profile.is_some()
                && (profile != self.followed_profile.as_ref()
                    || !status.active && self.unfinished_switch.is_some())
        } else {
            pending
                && self
                    .ownership
                    .as_ref()
                    .is_none_or(|owned| Some(&owned.owner) == self.owner.as_ref())
        }
    }

    /// `SetLeaseAsync`.
    pub(crate) fn set_lease(&mut self, demand: Demand, cancel: &Cancel) -> Result<Reply, Fault> {
        cancel.check()?;
        self.expire_leases();
        let status = self.status();
        if !status.requested.allow_demand_api {
            return Ok(
                self.block("Enable app cooling requests before using the cooling pad demand API.")
            );
        }
        if !status.active || matches!(status.requested.fan_mode, FanMode::Keep | FanMode::Off) {
            return Ok(self.block("Start cooling pad fixed, curve or automatic control before requesting additional cooling."));
        }
        if demand.id == [0; 16]
            || !is_valid_rpm(demand.rpm)
            || !(1..=30).contains(&demand.seconds)
            || !(demand.alive)()
        {
            return Ok(self.block("The cooling pad demand lease is invalid."));
        }
        let existing = self.leases.get(&demand.id);
        if existing.is_some_and(|lease| lease.client != demand.client) {
            return Ok(self.block(OTHER_CLIENT));
        }
        if existing.is_none() && self.leases.len() >= MAXIMUM_LEASES {
            return Ok(self.block("The cooling pad demand lease limit was reached."));
        }
        let lease = Lease {
            client: demand.client,
            rpm: demand.rpm,
            expires: self.now() + i64::from(demand.seconds) * SECOND,
            alive: demand.alive,
        };
        self.leases.insert(demand.id, lease);
        self.next_curve_read = i64::MIN;
        self.say("Cooling pad demand lease stored.");
        Ok(self.reply(Outcome::Stored))
    }

    /// `RemoveLeaseAsync`.
    pub(crate) fn remove_lease(
        &mut self,
        id: [u8; 16],
        client: &str,
        cancel: &Cancel,
    ) -> Result<Reply, Fault> {
        cancel.check()?;
        if self
            .leases
            .get(&id)
            .is_some_and(|lease| lease.client != client)
        {
            return Ok(self.block(OTHER_CLIENT));
        }
        self.leases.remove(&id);
        self.next_curve_read = i64::MIN;
        Ok(Reply {
            outcome: Outcome::Stored,
            message: "Cooling pad demand lease removed.".to_owned(),
        })
    }

    /// `DrainAsync`: ends control and closes the pad without a write.
    pub(crate) fn drain(&mut self) {
        self.shared.revoke();
        self.device = None;
    }

    /// An operation panicked, so what it sent to the pad is unknown. As after
    /// any uncertain write, control ends and a read comes first. Nothing is
    /// sent from here.
    pub(crate) fn recover_from_panic(&mut self) -> Fault {
        self.pause(PANICKED);
        self.device = None;
        self.finish_operation();
        Fault::uncertain(PANICKED)
    }

    fn expire_leases(&mut self) {
        let now = self.now();
        self.leases
            .retain(|_, lease| lease.expires > now && (lease.alive)());
    }

    fn load_ownership(&mut self, cancel: &Cancel) -> Result<(), Fault> {
        if self.ownership_loaded {
            return Ok(());
        }
        let ownership = self.store.load_ownership(cancel)?;
        self.settled = self.store.load_settled(cancel)?;
        if ownership.is_some() {
            let settled = self.settled;
            self.update(|status| {
                status.recovery_required = true;
                status.writes_paused = !settled;
            });
        }
        self.retain(ownership);
        self.ownership_loaded = true;
        Ok(())
    }

    /// `ReadDeviceAsync`: reads the pad through the open session, or a new one
    /// when the last retired itself.
    fn read_device(&mut self, cancel: &Cancel) -> Result<DeviceSnapshot, Fault> {
        if self.device_unusable() {
            self.connection_lost |= self.controlled.is_some() && self.status().active;
            self.device = None;
        }
        if self.device.is_none() {
            self.device = self.provider.open(cancel)?;
        }
        let Some(device) = &mut self.device else {
            match self.provider.observe() {
                Connection::Absent => {
                    if self.status().connection != Connection::Absent {
                        self.shared.request_start();
                    }
                    self.shared.revoke();
                    self.update(|status| {
                        status.active = false;
                        status.connected = false;
                        status.connection = Connection::Absent;
                    });
                }
                Connection::PresentExact => self.update(|status| {
                    status.connected = true;
                    status.connection = Connection::PresentExact;
                }),
                _ => {}
            }
            return Err(Fault::Io(
                "Cooling pad control is temporarily unavailable.".to_owned(),
            ));
        };
        device.read_snapshot(cancel)
    }

    fn project(&self, snapshot: &DeviceSnapshot) {
        self.update(|status| {
            status.connected = true;
            status.connection = Connection::PresentExact;
            status.identity = Some(snapshot.identity.clone());
            status.confirmed_fan_mode = snapshot.fan_mode;
            status.confirmed_target_rpm = snapshot.target_rpm;
            status.confirmed_brightness_percent = snapshot.brightness_percent;
            status.confirmed_lighting_mode = snapshot.lighting_mode;
        });
    }

    /// `CurveTargetAsync`: the target of one fresh reading, or None without a
    /// usable one.
    fn curve_target(&mut self, settings: &Settings, cancel: &Cancel) -> Result<Option<i32>, Fault> {
        use openblade_domain::cooling_pad::TemperatureSource;
        self.temperature_at = None;
        let source = settings.temperature_source;
        let raw = (self.temperatures)(
            source != TemperatureSource::Gpu,
            source != TemperatureSource::Cpu,
            cancel,
        );
        cancel.check()?;
        let acquired = self.now();
        let target = self.history.target(settings, raw, acquired);
        if target.is_some() {
            self.temperature_at = Some(acquired);
        }
        Ok(target.map(|target| target.min(MAXIMUM_RPM)))
    }

    /// `TemperatureIsFresh`, for the reading the current target used.
    fn freshness(&self) -> impl Fn() -> bool + use<P> {
        let (clock, acquired) = (self.clock.clone(), self.temperature_at);
        move || acquired.is_some_and(|acquired| clock() - acquired <= FRESH_TEMPERATURE)
    }

    /// `Fail`: a possibly submitted write pauses; anything else ends control.
    fn fail(&mut self, fault: &Fault, submitted: bool) -> Reply {
        let uncertain = match fault {
            Fault::Operation { unknown, .. } => *unknown,
            _ => submitted,
        };
        if uncertain {
            self.pause(
                "Cooling pad submission is uncertain. Read its configuration before continuing.",
            );
        } else {
            self.shared.revoke();
            let recovery = self.ownership.is_some() || self.configuration_failure;
            self.update(|status| {
                status.recovery_required = recovery;
                status.message = bounded(fault.message());
            });
        }
        self.reply(Outcome::Failed)
    }

    /// `Pause`: an uncertain write waits for the user. A start requested since
    /// then still applies once a read confirms the pad's state.
    fn pause(&mut self, message: &str) {
        self.shared.revoke();
        self.serve_starts();
        self.idle = false;
        self.unfinished_switch = None;
        let recovery = self.ownership.is_some() || self.configuration_failure;
        self.update(|status| {
            status.writes_paused = true;
            status.recovery_required = recovery;
            status.message = message.to_owned();
        });
        self.leases.clear();
    }

    fn block(&self, message: &str) -> Reply {
        self.say(message);
        self.reply(Outcome::Blocked)
    }

    fn reply(&self, outcome: Outcome) -> Reply {
        Reply {
            outcome,
            message: self.status().message,
        }
    }
}

const OTHER_CLIENT: &str = "This cooling pad demand lease belongs to another client.";

/// The device a read opened earlier in the same operation.
fn opened<S>(device: &mut Option<Device<S>>) -> Result<&mut Device<S>, Fault> {
    device
        .as_mut()
        .ok_or_else(|| Fault::Io("Cooling pad control is temporarily unavailable.".to_owned()))
}

fn smart_preset(settings: &Settings) -> Option<FanPreset> {
    use openblade_domain::cooling_pad::AutoProfile;
    (settings.fan_mode == FanMode::Auto).then_some(match settings.auto_profile {
        AutoProfile::Quiet => FanPreset::Quiet,
        AutoProfile::Balanced => FanPreset::Balanced,
        AutoProfile::Performance => FanPreset::Performance,
    })
}

/// `WithLightingOf`: `settings` with the lighting, and the app permission, of
/// `lighting`.
fn with_lighting_of(settings: &Settings, lighting: &Settings) -> Settings {
    Settings {
        lighting_mode: lighting.lighting_mode,
        brightness_percent: lighting.brightness_percent,
        color: lighting.color,
        secondary_color: lighting.secondary_color,
        wave_direction: lighting.wave_direction,
        allow_demand_api: lighting.allow_demand_api,
        ..settings.clone()
    }
}

/// `OutsideChanges`: which controlled parts (fan, lighting) a read shows
/// changed since this session confirmed them. The fan demand and ramping speed
/// vary on their own; the selected fan record does not.
fn outside_changes(
    expected: &DeviceSnapshot,
    current: &DeviceSnapshot,
    settings: &Settings,
) -> (bool, bool) {
    let fan = settings.fan_mode != FanMode::Keep && current.fan != expected.fan;
    let lighting = settings.lighting_mode != LightingMode::Keep
        && (!same_effect(expected.lighting, current.lighting)
            || !same_effect(expected.active_lighting, current.active_lighting)
            || expected.brightness_raw != current.brightness_raw
            || expected.device_mode != current.device_mode);
    (fan, lighting)
}

fn same_effect(
    expected: Option<LightingConfiguration>,
    current: Option<LightingConfiguration>,
) -> bool {
    expected == current
}

/// The longest message a status carries, in managed's UTF-16 units.
pub(crate) const MAXIMUM_MESSAGE: usize = 2048;

/// `BoundMessage`.
fn bounded(message: &str) -> String {
    let mut units = 0;
    message
        .chars()
        .take_while(|character| {
            units += character.len_utf16();
            units <= MAXIMUM_MESSAGE
        })
        .collect()
}

#[cfg(test)]
mod tests;
