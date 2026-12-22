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
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::{RecvTimeoutError, SyncSender, sync_channel},
    },
    time::Duration,
};

use openblade_domain::{
    fan_curve::Temperatures, low_power_gate::Transition, profile_set::CoolingPad,
};
use tokio::{
    sync::{Mutex, mpsc, watch},
    time::{Instant, MissedTickBehavior, interval, sleep, timeout_at},
};

use super::{
    ExchangeError, Logon, Publication, StatusSource,
    mailbox_read::MailboxSource,
    project_private_status, refresh_caller,
    thermal_storage::ProfileLayer,
    windows::{Caller, Stream},
};
use crate::{
    cooling_pad::{
        Cancel, Fault,
        mirror::Tap,
        runtime::{
            Authority, Demand, OutsidePolicy, ProfileIntent, Provider, Reply, Runtime, Shared,
            Status, Temperature,
        },
        store::Store,
        worker::{Follow, Operation, Pending, Worker},
    },
    service_frame::{encode, write_payload},
    service_status::{
        StatusRequest, StatusResponse,
        cooling_pad::{PadProfile, UserPolicy, decode_settings},
    },
};

#[path = "cooling_pad_host.rs"]
mod host;

/// Managed `ServiceCoolingPadLoop`'s period.
const TICK: Duration = Duration::from_millis(50);
/// How often the loop looks for another console user. Every write reads the
/// console user again itself.
const USER_CHECK: Duration = Duration::from_millis(500);
/// Managed's budget for each handback.
const HANDBACK: Duration = Duration::from_secs(2);
/// How long one temperature reading may take, as for the laptop's own curve.
const SAMPLE_BUDGET: Duration = Duration::from_secs(2);
/// The pause before a busy temperature worker is asked again.
const SAMPLE_RETRY: Duration = Duration::from_millis(20);

/// Managed `InteractiveSessionAuthority`'s refusal.
const INACTIVE: &str = "Cooling pad control requires the active local interactive Windows session.";
const UNAVAILABLE: &str = "Cooling pad control is unavailable in this Service.";
const NO_CLIENT: &str = "The cooling pad client process identity is unavailable.";
const THREAD_RUNNING: &str = "The cooling pad did not stop before the drain deadline.";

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
}

impl Gate {
    fn awake(&self) -> bool {
        self.host.trusted(false)
            && self
                .host
                .low_power()
                .is_some_and(|transition| !transition.suspending())
    }

    fn controls(&self, user: &User) -> bool {
        self.host.console_user().as_ref() == Some(user)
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
            match answer.recv_timeout(SAMPLE_RETRY) {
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

/// Managed `ActiveCoolingPadProfile` for the class `power` resolves: the
/// active application's settings, else that class's, and None while the source
/// is not classified.
pub(super) fn profile(layer: &ProfileLayer, power: i32) -> io::Result<Option<PadProfile>> {
    let Some(source) = super::thermal_storage::power_source(power) else {
        return Ok(None);
    };
    let settings = match layer.at(power)? {
        Some(resolved) => match &resolved.profile.cooling_pad {
            Some(CoolingPad::Typed(settings)) => Some((**settings).clone()),
            // Saved profiles were validated; managed accepts no such document.
            Some(CoolingPad::NotWellFormed) => {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
            None => None,
        },
        None => None,
    };
    Ok(Some((source, settings)))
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
        let gate = Arc::new(Gate {
            host,
            battery: AtomicBool::new(false),
        });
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
        })
    }

    pub(super) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    fn submit(&self, operation: Operation, cancel: Cancel) -> Pending {
        self.worker.borrow().submit(operation, cancel)
    }

    /// Managed's pad steps of a user's activation: control ends, the pad gets
    /// its own configuration back, and the new user's settings load. The old
    /// user may already be signed out, so only the new one is checked. The
    /// thread runs both steps before any later operation, so a slow one ends
    /// only the wait for it.
    async fn activate(&self, user: &User) {
        let _serial = self.activation.lock().await;
        let previous = self.active.borrow().clone();
        if previous.as_ref() == Some(user) {
            return;
        }
        let until = Instant::now() + HANDBACK;
        if previous.is_some_and(|(sid, _)| sid != user.0) {
            self.shared.revoke_until_next_start();
            let handback = Operation::Release {
                user: None,
                admission: self.gate.writes(user),
            };
            let handback = self.submit(handback, Cancel::until(until.into_std()));
            let _ = timeout_at(until, handback.reply()).await;
        }
        self.active.replace(Some(user.clone()));
        self.policy.replace(None);
        let load = Operation::SetUser(user.0.clone());
        let load = self.submit(load, Cancel::default());
        let _ = timeout_at(until, load.reply()).await;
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
    fn hand_back(&self, suspend: Option<u64>, budget: Cancel) -> Option<Pending> {
        // An apply still running has saved its record and not reported it.
        if !self.shared.status().recovery_required && !self.shared.retains_ownership() {
            return None;
        }
        let user = self.active.borrow().clone()?;
        let admission = self.gate.hands_back(&user, suspend);
        let release = Operation::Release {
            user: None,
            admission,
        };
        Some(self.submit(release, budget))
    }

    /// The pad's part of preparing suspend `generation`, within what is left
    /// of managed's budget and of the window that ends at `end`.
    pub(super) async fn prepare_suspend(&self, generation: u64, end: Instant) {
        self.see_suspend();
        let until = end.min(Instant::now() + HANDBACK);
        if let Some(handback) = self.hand_back(Some(generation), Cancel::until(until.into_std())) {
            let _ = timeout_at(until, handback.reply()).await;
        }
    }

    /// Stop's first step: control ends and the handback starts beside the
    /// laptop's own cleanup, which never waits for the pad.
    pub(super) fn begin_stop(self: Rc<Self>, deadline: Instant) -> Stopping {
        self.shared.revoke_until_next_start();
        let until = deadline.min(Instant::now() + HANDBACK);
        let handback = self.hand_back(None, Cancel::until(until.into_std()));
        Stopping {
            pad: self,
            handback,
            until,
            deadline,
        }
    }
}

/// The pad's Stop in progress.
#[must_use]
pub(super) struct Stopping {
    pad: Rc<Pad>,
    handback: Option<Pending>,
    until: Instant,
    deadline: Instant,
}

impl Stopping {
    /// Ends the pad's thread, which closes its handle. The handback's outcome
    /// changes nothing here: the saved restoration state is retained for the
    /// next start. A thread held in one native call is reported.
    pub(super) async fn finish(self) -> io::Result<()> {
        if let Some(handback) = self.handback {
            let _ = timeout_at(self.until, handback.reply()).await;
        }
        self.pad.worker.borrow_mut().stop();
        while !self.pad.worker.borrow().ended() {
            if Instant::now() >= self.deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, THREAD_RUNNING));
            }
            sleep(Duration::from_millis(5)).await;
        }
        Ok(())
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
        let mut user_check = Instant::now();
        let mut seen = None;
        let mut published = None;
        loop {
            ticks.tick().await;
            self.pad.see_suspend();
            if self.pad.gate.awake() {
                if Instant::now() >= user_check {
                    user_check = Instant::now() + USER_CHECK;
                    let user = self.pad.gate.host.console_user();
                    if let Some(user) = user {
                        self.pad.activate(&user).await;
                    }
                }
                self.maintain(&mut seen).await;
            }
            self.publish(&mut published)?;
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
        let _ = pad.submit(maintain, Cancel::default()).reply().await;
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

    /// Managed `PublishCoolingPadStatus`: the latest status with the pad's.
    fn publish(&self, published: &mut Option<Status>) -> io::Result<()> {
        let status = self.pad.shared.status();
        if published.as_ref() == Some(&status) {
            return Ok(());
        }
        let latest = self.publisher.borrow().active.clone();
        super::status_source::publish_next(
            &self.publisher,
            self.mailbox.project_cooling_pad(latest),
        )?;
        *published = Some(status);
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

    /// One request of `user`, whose client is process `pid`.
    async fn answer(&self, request: &StatusRequest, user: &User, pid: Option<u32>) -> Reply {
        let pad = &self.pad;
        pad.activate(user).await;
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
                    Err(error) => return blocked(error.to_string()),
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
                    return blocked(NO_CLIENT);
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
                    return blocked(NO_CLIENT);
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
        match pad.submit(operation, Cancel::default()).reply().await {
            Ok(Some(reply)) => reply,
            Ok(None) => blocked(UNAVAILABLE),
            Err(fault) => failed(&fault),
        }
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

fn failed(fault: &Fault) -> Reply {
    Reply {
        outcome: crate::cooling_pad::runtime::Outcome::Failed,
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
                port.publish(&mut None).map_err(Runtime)?;
                source.lock().await.verify_origin().map_err(Runtime)?;
                if matches!(request, StatusRequest::ReadCoolingPadStatus { .. }) {
                    let latest = port.publisher.borrow().active.clone();
                    let status = project_private_status(stream, caller, &latest)?;
                    StatusResponse::success(request, status)
                } else {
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
