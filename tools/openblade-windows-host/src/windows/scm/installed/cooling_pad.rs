//! The installed Service's cooling pad (`service-cooling-pad-v1`): managed
//! `ServiceControlRuntime.CoolingPad.cs` and `ServiceCoolingPadLoop` over
//! `crate::cooling_pad`, whose thread alone touches the pad.
//!
//! - `Gate` decides what a write needs outside the pad: the Service is
//!   trusted and running, Windows is awake, the user's console session still
//!   controls the pad, and Windows power is of the published kind. The pad's
//!   own thread asks it again before every write.
//! - `Pad` holds the thread, the user it serves and the handbacks at a user
//!   change, a suspend and Stop.
//! - `Port` joins the pad to the published status: the 50 ms loop, the five
//!   requests, and the `coolingPad` member.
//!
//! See docs/windows-native-cooling-pad.md.

use std::{
    cell::{Cell, RefCell},
    future::pending,
    io,
    rc::Rc,
    sync::{
        Arc, Mutex as StdMutex, PoisonError,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::{RecvTimeoutError, SyncSender, sync_channel},
    },
    time::Duration,
};

use openblade_domain::{
    fan_curve::Temperatures, low_power_gate::Transition, profile_set::CoolingPad,
};
use tokio::{
    sync::{Mutex, Semaphore, mpsc, watch},
    time::{Instant, MissedTickBehavior, interval, sleep, timeout_at},
};

use super::{
    ExchangeError, Logon, Publication, RECIPE_BUDGET, StatusSource,
    mailbox_read::MailboxSource,
    project_private_status, refresh_caller,
    thermal_mutation::Runtime as Laptop,
    thermal_storage::ProfileLayer,
    windows::{Caller, MAX_CONNECTIONS, Stream},
};
use crate::{
    cooling_pad::{
        Cancel, Fault,
        documents::status_value,
        mirror::Tap,
        runtime::{
            Authority, Demand, OutsidePolicy, ProfileIntent, Provider, Reply, Runtime, Shared,
            Temperature,
        },
        store::Store,
        worker::{Ended, Follow, Operation, Pending, Worker, busy},
    },
    service_frame::{encode, write_payload},
    service_status::{
        StatusRequest, StatusResponse,
        cooling_pad::{PadProfile, SavedPadSettings, UserPolicy, decode_settings},
    },
};

#[path = "cooling_pad_host.rs"]
mod host;

/// Managed `ServiceCoolingPadLoop`'s period.
const TICK: Duration = Duration::from_millis(50);
/// How long one reading of the console user answers for. The checks of one tick
/// and the write they admit share it; a later write reads it again.
const CONSOLE_USER: Duration = Duration::from_millis(25);
/// Managed's budget for each handback, and the most a Stop waits for the pad's
/// thread (`drain_plan::PAD_HANDBACK`).
pub(super) const HANDBACK: Duration = Duration::from_secs(2);
/// How long the loop waits for one maintenance, so a pad that does not answer
/// holds up neither the published status nor the next suspend.
const MAINTENANCE: Duration = Duration::from_secs(2);
/// How many pad requests may wait at once. The other connections stay free for
/// the laptop's requests while the pad does not answer.
const REQUESTS: usize = MAX_CONNECTIONS / 2;
/// How long one temperature reading may take, as for the laptop's own curve.
const SAMPLE_BUDGET: Duration = Duration::from_secs(2);
/// The pause before a busy temperature worker is asked again. The laptop's own
/// curve asks once a second, and the pad must not take its place there.
const SAMPLE_RETRY: Duration = Duration::from_secs(1);
/// How often the pad's thread looks whether its reading is still wanted.
const SAMPLE_POLL: Duration = Duration::from_millis(20);

/// Managed `InteractiveSessionAuthority`'s refusal.
const INACTIVE: &str = "Cooling pad control requires the active local interactive Windows session.";
const UNAVAILABLE: &str = "Cooling pad control is unavailable in this Service.";
const NO_CLIENT: &str = "The cooling pad client process identity is unavailable.";
/// Recorded once for a saved profile whose pad settings are not valid.
#[cfg(feature = "service-diagnostics-export-v1")]
pub(super) const PROFILE_REFUSED: &str = "The cooling pad settings of a saved profile are invalid. The pad uses the settings of its own page.";

/// A user's SID and Windows session.
pub(super) type User = (String, u32);

/// A lease client's process: its creation time, and whether that same process
/// still runs.
pub(super) struct Client {
    started: u64,
    alive: Authority,
}

/// What the pad asks of Windows and of the Service's origin, from any thread.
pub(super) trait Host: Send + Sync {
    /// Whether the Service holds its origin, or with `stopping` still owns the
    /// cleanup of its Stop.
    fn trusted(&self, stopping: bool) -> bool;
    /// The latest low-power transition; None while it cannot be read, which
    /// is treated as low power.
    fn low_power(&self) -> Option<Transition>;
    fn console_user(&self) -> Option<User>;
    /// Advances when Windows changes between battery and external power.
    fn power_generation(&self) -> Option<u64>;
    fn on_battery(&self) -> Option<bool>;
    fn client(&self, pid: u32) -> Option<Client>;
}

/// Managed `CoolingPadSessionContinues`, `CoolingPadPowerAdmission` and
/// `CoolingPadWriteAdmission`.
struct Gate {
    host: Arc<dyn Host>,
    /// Whether the published status reports battery power.
    battery: AtomicBool,
    /// The latest reading of the console user (`CONSOLE_USER`).
    console: StdMutex<Option<(std::time::Instant, Option<User>)>>,
}

impl Gate {
    fn new(host: Arc<dyn Host>) -> Arc<Self> {
        Arc::new(Self {
            host,
            battery: AtomicBool::new(false),
            console: StdMutex::default(),
        })
    }

    fn console_user(&self) -> Option<User> {
        let mut latest = self.console.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, user)) = &*latest
            && at.elapsed() < CONSOLE_USER
        {
            return user.clone();
        }
        let at = std::time::Instant::now();
        let user = self.host.console_user();
        *latest = Some((at, user.clone()));
        user
    }

    fn awake(&self) -> bool {
        self.host.trusted(false)
            && self
                .host
                .low_power()
                .is_some_and(|transition| !transition.suspending())
    }

    fn controls(&self, user: &User) -> bool {
        self.console_user().as_ref() == Some(user)
    }

    fn power(&self, generation: Option<u64>) -> bool {
        generation.is_some()
            && self.host.power_generation() == generation
            && self.host.on_battery() == Some(self.battery.load(SeqCst))
    }

    /// Whether `user` keeps control of the pad.
    fn continues(self: &Arc<Self>, user: &User) -> Authority {
        let (gate, user) = (self.clone(), user.clone());
        Arc::new(move || gate.awake() && gate.controls(&user))
    }

    /// Whether `user` may write now, on the power this was asked under.
    fn writes(self: &Arc<Self>, user: &User) -> Authority {
        let (gate, user) = (self.clone(), user.clone());
        let generation = self.host.power_generation();
        Arc::new(move || gate.awake() && gate.controls(&user) && gate.power(generation))
    }

    /// The handback of suspend `generation`, or of Stop without one. It is
    /// the only write low power admits.
    fn hands_back(self: &Arc<Self>, user: &User, suspend: Option<u64>) -> Authority {
        let (gate, user) = (self.clone(), user.clone());
        let power = self.host.power_generation();
        Arc::new(move || {
            gate.host.trusted(suspend.is_none())
                && suspend.is_none_or(|generation| {
                    gate.host.low_power().is_some_and(|current| {
                        current.suspending() && current.generation == generation
                    })
                })
                && gate.controls(&user)
                && gate.power(power)
        })
    }
}

/// One temperature reading the pad's thread waits for.
struct Reading {
    cpu: bool,
    gpu: bool,
    until: Instant,
    reply: SyncSender<Temperatures>,
}

/// The pad's thread asks the Service's thread, which owns the temperature
/// workers. No answer is no reading: the curve then keeps its last confirmed
/// speed.
fn temperature_source(gate: Arc<Gate>, requests: mpsc::Sender<Reading>) -> Temperature {
    Box::new(move |cpu, gpu, cancel: &Cancel| {
        let until = Instant::now() + SAMPLE_BUDGET;
        let (reply, answer) = sync_channel(1);
        let asked = requests.try_send(Reading {
            cpu,
            gpu,
            until,
            reply,
        });
        if asked.is_err() {
            return Temperatures::default();
        }
        loop {
            match answer.recv_timeout(SAMPLE_POLL) {
                Ok(temperatures) => return temperatures,
                Err(RecvTimeoutError::Disconnected) => return Temperatures::default(),
                // A suspend's handback waits for this thread.
                Err(RecvTimeoutError::Timeout) => {
                    if cancel.requested() || Instant::now() >= until || !gate.awake() {
                        return Temperatures::default();
                    }
                }
            }
        }
    })
}

/// The pad settings of managed `ResolveCoolingPadProfile` for every
/// classified source: the active application's, else that source's. The status
/// picks the source (`Snapshot::cooling_pad_policy`). An entry that managed
/// would refuse is none, so an accessory's saved entry never fails a laptop
/// request; `laptop` records the first.
pub(super) fn saved_settings(
    layer: &ProfileLayer,
    laptop: &Laptop,
) -> io::Result<SavedPadSettings> {
    let mut saved = SavedPadSettings::default();
    for (source, settings) in (0..).zip(&mut saved) {
        let entries = layer.cooling_pad_entries(source)?;
        *settings = entries.into_iter().flatten().find_map(|entry| match entry {
            CoolingPad::Typed(settings) if settings.is_profile_entry() => {
                Some((**settings).clone())
            }
            _ => {
                laptop.refuse_pad_profile();
                None
            }
        });
    }
    Ok(saved)
}

pub(super) struct Pad {
    gate: Arc<Gate>,
    shared: Arc<Shared>,
    worker: RefCell<Worker>,
    /// The loop takes it.
    readings: RefCell<Option<mpsc::Receiver<Reading>>>,
    /// The console user the pad serves (managed `activeUserSid`), kept while
    /// no user is at the console.
    active: RefCell<Option<User>>,
    /// Serializes a change of that user.
    activation: Mutex<()>,
    /// That user's last known choices about outside changes.
    policy: RefCell<Option<UserPolicy>>,
    /// The last suspend whose revocation ran.
    suspended: Cell<u64>,
    /// The user whose activation has begun and not ended.
    incoming: RefCell<Option<User>>,
    /// A place for each request that may wait (`REQUESTS`).
    requests: Semaphore,
    /// Whether an invalid profile entry was recorded.
    profile_refused: Cell<bool>,
}

impl Pad {
    /// The installed Service's pad. Nothing is opened before the first
    /// operation needs the pad.
    #[cfg_attr(test, allow(dead_code))] // Tests compose the model pad.
    pub(super) fn native(
        origin: Arc<crate::loaded_origin::Origin>,
        mirror: Tap,
    ) -> io::Result<Self> {
        use crate::cooling_pad::windows::{StateFiles, WindowsProvider};
        Self::new(
            Arc::new(host::Native(origin)),
            WindowsProvider::default,
            || Store::new(Box::new(StateFiles::machine())),
            mirror,
        )
    }

    fn new<P: Provider + 'static>(
        host: Arc<dyn Host>,
        provider: impl FnOnce() -> P + Send + 'static,
        store: impl FnOnce() -> Store + Send + 'static,
        mirror: Tap,
    ) -> io::Result<Self> {
        let gate = Gate::new(host);
        let (requests, readings) = mpsc::channel(1);
        let shared = Arc::<Shared>::default();
        let temperatures = {
            let gate = gate.clone();
            move || temperature_source(gate, requests)
        };
        let worker = Worker::start(shared.clone(), move |shared| {
            let started = std::time::Instant::now();
            Runtime::new(
                provider(),
                store(),
                temperatures(),
                Box::new(move || mirror.latest()),
                // 100 ns ticks, which run on through sleep.
                Rc::new(move || (started.elapsed().as_nanos() / 100) as i64),
                shared,
            )
        })?;
        Ok(Self {
            gate,
            shared,
            worker: RefCell::new(worker),
            readings: RefCell::new(Some(readings)),
            active: RefCell::default(),
            activation: Mutex::default(),
            policy: RefCell::default(),
            suspended: Cell::new(0),
            incoming: RefCell::default(),
            requests: Semaphore::new(REQUESTS),
            profile_refused: Cell::new(false),
        })
    }

    /// Whether this is the first refusal of a saved profile's pad settings.
    pub(super) fn refuse_profile(&self) -> bool {
        !self.profile_refused.replace(true)
    }

    pub(super) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    fn submit(&self, operation: Operation, cancel: Cancel) -> Pending {
        self.worker.borrow().submit(operation, cancel)
    }

    /// Managed's pad steps of a user's activation: control ends, the pad gets
    /// its own configuration back, and the new user's settings load. The old
    /// user may already be signed out, so only the new one is checked.
    ///
    /// The thread runs both steps before any operation of the new user, so a
    /// slow one ends only the wait for it, and the handback never ends control
    /// that user started. A step the queue refuses is the error: the user is
    /// not served yet, and the next tick begins again there.
    async fn activate(&self, user: &User) -> Result<(), Fault> {
        let _serial = self.activation.lock().await;
        let previous = self.active.borrow().clone();
        let begun = self.incoming.borrow().clone();
        if previous.as_ref() == Some(user) && begun.is_none() {
            return Ok(());
        }
        self.incoming.replace(Some(user.clone()));
        let until = Instant::now() + HANDBACK;
        if previous.is_some_and(|(sid, _)| sid != user.0) {
            if begun.as_ref() != Some(user) {
                self.shared.revoke_until_next_start();
            }
            let handback = Operation::Release {
                user: None,
                admission: self.gate.writes(user),
            };
            self.begin(handback, until).await?;
        }
        self.active.replace(Some(user.clone()));
        self.policy.replace(None);
        self.begin(Operation::SetUser(user.0.clone()), until)
            .await?;
        self.incoming.replace(None);
        Ok(())
    }

    /// Queues `operation` and waits for it until `until` at most. It runs
    /// whenever the thread gets to it. The error is a queue that refused it.
    async fn begin(&self, operation: Operation, until: Instant) -> Result<(), Fault> {
        let pending = self.submit(operation, Cancel::default());
        if let Some(refused) = pending.refused() {
            return Err(refused.clone());
        }
        // A failure is in the pad's own message.
        let _ = timeout_at(until, pending.reply()).await;
        Ok(())
    }

    /// Ends control once for each suspend, also one that a resume followed
    /// before this ran. The next start applies the settings again.
    fn see_suspend(&self) {
        let Some(transition) = self.gate.host.low_power() else {
            return;
        };
        let suspend = if transition.suspending() {
            transition.generation
        } else {
            transition.generation.saturating_sub(1)
        };
        if self.suspended.replace(suspend) != suspend {
            self.shared.revoke_until_next_start();
        }
    }

    /// Managed `ReleaseCoolingPadForLifecycleAsync`, after control ended.
    fn handback(&self, suspend: Option<u64>) -> Option<Operation> {
        // An apply still running has saved its record and not reported it.
        if !self.shared.status().recovery_required && !self.shared.retains_ownership() {
            return None;
        }
        // Whoever is at the console: the pad gets its own configuration.
        let incoming = self.incoming.borrow().clone();
        let user = incoming.or_else(|| self.active.borrow().clone())?;
        Some(Operation::Release {
            user: None,
            admission: self.gate.hands_back(&user, suspend),
        })
    }

    /// The pad's part of preparing suspend `generation`, within what is left
    /// of managed's budget and of the window that ends at `end`.
    pub(super) async fn prepare_suspend(&self, generation: u64, end: Instant) {
        self.see_suspend();
        let until = end.min(Instant::now() + HANDBACK);
        if let Some(handback) = self.handback(Some(generation)) {
            let handback = self.submit(handback, Cancel::until(until.into_std()));
            let _ = timeout_at(until, handback.reply()).await;
        }
    }

    /// Stop's first step: control ends and the handback starts beside the
    /// laptop's own cleanup, which never waits for the pad.
    ///
    /// The origin has stopped before this (`StatusOrigin::normal_stop` in
    /// `drain_by`), which refuses every ordinary write from then on. Ending
    /// control alone would not: an operation still reading would write after
    /// it (`Worker::stop`), and the handback could miss that write.
    pub(super) fn begin_stop(&self, deadline: Instant) -> Stopping {
        self.shared.revoke_until_next_start();
        let until = deadline.min(Instant::now() + HANDBACK);
        let budget = Cancel::until(until.into_std());
        let handback = self.handback(None).map(|handback| (handback, budget));
        Stopping {
            ended: self.worker.borrow_mut().stop(handback),
            until,
        }
    }
}

/// The pad's Stop in progress.
#[must_use]
pub(super) struct Stopping {
    ended: Ended,
    until: Instant,
}

impl Stopping {
    /// Waits until the pad's thread has handed the pad back and closed its
    /// handle, or the handback's budget ends. The outcome fails nothing, as in
    /// managed: the saved record owes what was not restored to the next start.
    ///
    /// A thread held in one native call is left to it. It can write nothing
    /// after that call: control has ended, and each write of the handback asks
    /// `Gate::hands_back` first, which refuses once the origin is revoked. The
    /// process takes the thread and its handle with it.
    pub(super) async fn finish(self) {
        let _ = timeout_at(self.until, self.ended.wait()).await;
    }
}

/// The pad beside the status it is published in.
#[derive(Clone)]
pub(super) struct Port {
    pub(super) pad: Rc<Pad>,
    pub(super) publisher: watch::Sender<Arc<Publication>>,
    pub(super) mailbox: MailboxSource,
}

impl Port {
    /// Managed `ServiceCoolingPadLoop`, and beside it the temperature
    /// readings its thread asks for. It ends only with a publication error.
    pub(super) async fn run(self) -> io::Result<()> {
        let Some(readings) = self.pad.readings.take() else {
            return pending().await;
        };
        tokio::select! {
            result = self.ticks() => result,
            () = self.read_temperatures(readings) => pending().await,
        }
    }

    async fn ticks(&self) -> io::Result<()> {
        let mut ticks = interval(TICK);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut seen = None;
        loop {
            ticks.tick().await;
            self.pad.see_suspend();
            if self.pad.gate.awake() {
                if let Some(user) = self.pad.gate.console_user() {
                    // Refused: the next tick asks again.
                    let _ = self.pad.activate(&user).await;
                }
                self.maintain(&mut seen).await;
            }
            self.publish()?;
        }
    }

    /// Managed `MaintainCoolingPadAsync` for the pad's user. `seen` keeps the
    /// policy of the publication it was read from.
    async fn maintain(&self, seen: &mut Option<(Arc<Publication>, Option<UserPolicy>)>) {
        let pad = &self.pad;
        let Some(user) = pad.active.borrow().clone() else {
            return;
        };
        let latest = self.latest();
        let known = matches!(seen, Some((status, _)) if Arc::ptr_eq(status, &latest));
        if !known || pad.policy.borrow().is_none() {
            let policy = latest.active.cooling_pad_policy(&user.0);
            if policy.is_some() {
                pad.policy.replace(policy.clone());
            }
            *seen = Some((latest, policy));
        }
        // A status that carries no choice for the user yet, as at a sign-in,
        // follows nothing; control the user started keeps the last choice.
        let current = seen.as_ref().and_then(|(_, policy)| policy.as_ref());
        let policy = pad.policy.borrow().as_ref().map_or(
            OutsidePolicy {
                restore: false,
                restore_lighting: false,
            },
            |kept| OutsidePolicy {
                restore: kept.restore,
                restore_lighting: kept.restore_lighting,
            },
        );
        let admission = pad.gate.writes(&user);
        let follow = current.map(|policy| Follow {
            user: user.0.clone(),
            profile: intent(policy.profile.clone()),
            admission: admission.clone(),
            continued: pad.gate.continues(&user),
        });
        let maintain = Operation::Maintain {
            admission,
            policy,
            follow,
        };
        // A failure is in the pad's own message.
        let _ = pad
            .submit(maintain, Cancel::default())
            .reply_by(Instant::now() + MAINTENANCE)
            .await;
    }

    /// The latest publication, whose power source every later write is
    /// checked against.
    fn latest(&self) -> Arc<Publication> {
        let latest = self.publisher.borrow().clone();
        self.pad
            .gate
            .battery
            .store(latest.active.on_battery(), SeqCst);
        latest
    }

    /// Managed `PublishCoolingPadStatus`: the latest status with the pad's,
    /// unless it shows that already. The published status is compared, not the
    /// last one sent from here: every other publication carries the pad too, so
    /// one of those can show a state that began and ended between two ticks.
    fn publish(&self) -> io::Result<()> {
        let latest = self.publisher.borrow().active.clone();
        if latest.shows_cooling_pad(&status_value(&self.pad.shared.status())) {
            return Ok(());
        }
        super::status_source::publish_next(
            &self.publisher,
            self.mailbox.project_cooling_pad(latest),
        )?;
        Ok(())
    }

    /// Answers the pad's thread, one reading at a time. A busy worker is
    /// asked again within the reading's budget.
    async fn read_temperatures(&self, mut readings: mpsc::Receiver<Reading>) {
        while let Some(reading) = readings.recv().await {
            let sample = async {
                loop {
                    let asked =
                        self.mailbox
                            .curve_temperatures(reading.cpu, reading.gpu, reading.until);
                    if let Some(asked) = asked {
                        return asked.await;
                    }
                    sleep(SAMPLE_RETRY).await;
                }
            };
            let sample = timeout_at(reading.until, sample).await.ok().flatten();
            let _ = reading.reply.try_send(sample.unwrap_or_default());
        }
    }

    /// One request of `user`, whose client is process `pid`. It has the time
    /// of a laptop control request; an error is a request without an outcome.
    async fn answer(
        &self,
        request: &StatusRequest,
        user: &User,
        pid: Option<u32>,
    ) -> Result<Reply, Fault> {
        let until = Instant::now() + RECIPE_BUDGET;
        let pad = &self.pad;
        let _place = pad.requests.try_acquire().map_err(|_| busy())?;
        pad.activate(user).await?;
        let latest = self.latest();
        let client = || pid.and_then(|pid| Some((pid, pad.gate.host.client(pid)?)));
        let named =
            |pid: u32, client: &Client| format!("{}:{}:{pid}:{}", user.0, user.1, client.started);
        let operation = match request {
            StatusRequest::SetCoolingPadSettings { settings, .. } => {
                match decode_settings(settings) {
                    Ok(settings) => Operation::Apply {
                        user: user.0.clone(),
                        settings,
                        admission: pad.gate.writes(user),
                        continued: pad.gate.continues(user),
                        profile: latest
                            .active
                            .cooling_pad_policy(&user.0)
                            .and_then(|policy| intent(policy.profile)),
                    },
                    Err(error) => return Ok(blocked(error.to_string())),
                }
            }
            StatusRequest::ReleaseCoolingPadControl { .. } => Operation::Release {
                user: Some(user.0.clone()),
                admission: pad.gate.writes(user),
            },
            StatusRequest::SetCoolingPadDemandLease {
                lease_id,
                rpm,
                duration_seconds,
                ..
            } => {
                let (Some((pid, client)), Some(id)) = (client(), lease(lease_id)) else {
                    return Ok(blocked(NO_CLIENT));
                };
                let (gate, holder, alive) = (pad.gate.clone(), user.clone(), client.alive.clone());
                Operation::SetLease(Demand {
                    id,
                    client: named(pid, &client),
                    rpm: *rpm,
                    seconds: *duration_seconds,
                    alive: Arc::new(move || alive() && gate.controls(&holder)),
                })
            }
            StatusRequest::RemoveCoolingPadDemandLease { lease_id, .. } => {
                let (Some((pid, client)), Some(id)) = (client(), lease(lease_id)) else {
                    return Ok(blocked(NO_CLIENT));
                };
                Operation::RemoveLease {
                    id,
                    client: named(pid, &client),
                }
            }
            _ => Operation::Read {
                user: user.0.clone(),
            },
        };
        let served = pad
            .submit(operation, Cancel::default())
            .reply_by(until)
            .await?;
        Ok(served.unwrap_or_else(|| blocked(UNAVAILABLE)))
    }
}

fn intent(profile: Option<PadProfile>) -> Option<ProfileIntent> {
    profile.map(|(source, settings)| ProfileIntent { source, settings })
}

/// A lease ID's 128 bits, whatever its letter case.
fn lease(id: &str) -> Option<[u8; 16]> {
    let digits: String = id.chars().filter(|character| *character != '-').collect();
    u128::from_str_radix(&digits, 16)
        .ok()
        .map(u128::to_be_bytes)
}

fn blocked(message: impl Into<String>) -> Reply {
    Reply {
        outcome: crate::cooling_pad::runtime::Outcome::Blocked,
        message: message.into(),
    }
}

/// The outcome of a request that has none of its own. One that was refused
/// before it began changed nothing.
fn unserved(fault: &Fault) -> Reply {
    use crate::cooling_pad::runtime::Outcome;
    let refused = matches!(fault, Fault::Operation { unknown: false, .. });
    Reply {
        outcome: if refused {
            Outcome::Blocked
        } else {
            Outcome::Failed
        },
        message: fault.message().to_owned(),
    }
}

/// The five cooling pad operations. Only the active local interactive session
/// controls or reads the accessory.
pub(super) async fn serve(
    stream: &mut dyn Stream,
    request: &StatusRequest,
    original: Caller,
    source: &Mutex<Box<dyn StatusSource>>,
) -> Result<(), ExchangeError> {
    use ExchangeError::{Client, Runtime};
    let caller = refresh_caller(stream, original)?;
    let access = caller.access().map_err(Client)?;
    let response = if caller.logon != Logon::Interactive || access != 0 {
        StatusResponse::failure(request, INACTIVE, None)
    } else {
        let port = source.lock().await.cooling_pad();
        match port {
            None => StatusResponse::failure(request, UNAVAILABLE, None),
            Some(port) => {
                let sid = stream.user_sid_after_read().map_err(Client)?;
                let reply = port
                    .answer(request, &(sid, caller.session), caller.pid)
                    .await;
                port.publish().map_err(Runtime)?;
                source.lock().await.verify_origin().map_err(Runtime)?;
                if matches!(request, StatusRequest::ReadCoolingPadStatus { .. }) {
                    if let Err(fault) = &reply {
                        // The published status is not what was asked for.
                        StatusResponse::failure(request, fault.message(), None)
                    } else {
                        let latest = port.publisher.borrow().active.clone();
                        let status = project_private_status(stream, caller, &latest)?;
                        StatusResponse::success(request, status)
                    }
                } else {
                    let reply = reply.unwrap_or_else(|fault| unserved(&fault));
                    let outcome = super::thermal_mutation::Outcome {
                        status: reply.outcome as u8,
                        message: reply.message,
                    };
                    let outcome = serde_json::to_value(outcome).map_err(|e| Runtime(e.into()))?;
                    StatusResponse::mutation(request, outcome)
                }
            }
        }
    };
    let payload = encode(&response).map_err(Runtime)?;
    write_payload(stream, &payload).await.map_err(Client)
}

#[cfg(test)]
#[path = "cooling_pad_tests.rs"]
pub(super) mod tests;
