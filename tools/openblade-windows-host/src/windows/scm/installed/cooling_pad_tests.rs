//! The installed composition over the model pad (`cooling_pad::pad_model`) on
//! its real thread, with Windows scripted. No console, power, process or HID
//! supplier is reached, except that `client` reads this test's own process.
use super::super::status_source::StatusOrigin;
use super::*;
use crate::{
    cooling_pad::{
        documents::status_value,
        pad_model::{Disk, Handle, OTHER, USER},
        runtime::{Outcome, Status},
    },
    origin_lifetime::Lifetime,
    service_status::{
        Snapshot,
        thermal_convergence::{DISCLOSURE_NOT_REQUIRED, MAINTAIN, ThermalConvergence},
    },
};
use openblade_domain::cooling_pad::Settings;
use serde_json::{Value, json};
use std::sync::Mutex as StdMutex;

const SESSION: u32 = 7;
const PID: u32 = 42;

pub(in super::super) struct Script {
    /// The origin's own latch, so a Stop ends ordinary writes here too.
    pub(in super::super) origin: Arc<Lifetime>,
    pub(in super::super) low_power: Option<Transition>,
    pub(in super::super) user: Option<User>,
    pub(in super::super) power: Option<u64>,
    pub(in super::super) battery: Option<bool>,
    pub(in super::super) client: Option<(u64, Arc<AtomicBool>)>,
    /// How often the console user was read.
    console_reads: usize,
}

/// A scripted Windows and origin.
#[derive(Clone)]
pub(in super::super) struct World(Arc<StdMutex<Script>>);

fn transition(generation: u64) -> Option<Transition> {
    Some(Transition {
        generation,
        timestamp: 0,
    })
}

impl World {
    pub(in super::super) fn new(sid: &str, session: u32) -> Self {
        Self(Arc::new(StdMutex::new(Script {
            origin: Arc::default(),
            low_power: transition(0),
            user: Some((sid.to_owned(), session)),
            power: Some(1),
            battery: Some(false),
            client: Some((9, Arc::new(AtomicBool::new(true)))),
            console_reads: 0,
        })))
    }

    pub(in super::super) fn script(&self) -> std::sync::MutexGuard<'_, Script> {
        self.0.lock().unwrap()
    }
}

impl Host for World {
    fn trusted(&self, stopping: bool) -> bool {
        let origin = self.script().origin.clone();
        if stopping {
            origin.verify_owned_stop().is_ok()
        } else {
            origin.verify().is_ok()
        }
    }
    fn low_power(&self) -> Option<Transition> {
        self.script().low_power
    }
    fn console_user(&self) -> Option<User> {
        let mut script = self.script();
        script.console_reads += 1;
        script.user.clone()
    }
    fn power_generation(&self) -> Option<u64> {
        self.script().power
    }
    fn on_battery(&self) -> Option<bool> {
        self.script().battery
    }
    fn client(&self, pid: u32) -> Option<Client> {
        let (started, live) = self.script().client.clone().filter(|_| pid == PID)?;
        Some(Client {
            started,
            alive: Arc::new(move || live.load(SeqCst)),
        })
    }
}

/// A pad composed over the model pad, with its state files in memory.
pub(in super::super) fn composed(world: &World, pad: &Handle, disk: &Disk, mirror: Tap) -> Pad {
    let (pad, disk) = (pad.clone(), disk.clone());
    Pad::new(
        Arc::new(world.clone()),
        move || pad,
        move || Store::new(Box::new(disk)),
        mirror,
    )
    .unwrap()
}

struct NoOrigin;

impl StatusOrigin for NoOrigin {
    fn verify(&self) -> io::Result<()> {
        Ok(())
    }
    fn revoke(&self) {}
    fn end_records_by(&self, _: std::time::Instant) {}
    fn confirm_metadata_drain(&self) -> io::Result<()> {
        Ok(())
    }
    fn confirm_transport_drain(&self) -> io::Result<()> {
        Ok(())
    }
}

/// The active status of `sid`: Maintain with its disclosure seen, on plugged
/// in power whose profile names `settings`.
fn status(sid: &str, settings: Option<Settings>) -> Snapshot {
    let convergence = ThermalConvergence {
        policy: MAINTAIN,
        disclosure: DISCLOSURE_NOT_REQUIRED,
        state: 0,
        affected_components: Vec::new(),
        reason: 0,
        explicit_reapply_required: false,
    };
    Snapshot::observed_read_only(1, 0, false, false, vec![], None, String::new())
        .bind_private_user(sid)
        .with_thermal_convergence(Some(convergence))
        .thermal_intent(None, None, "", Some(0))
        .with_cooling_pad_settings(Some([settings, None, None]))
}

struct Bench {
    world: World,
    pad: Handle,
    disk: Disk,
    port: Port,
}

impl Bench {
    fn new() -> Self {
        Self::over(Handle::default(), Disk::default())
    }

    fn over(pad: Handle, disk: Disk) -> Self {
        let world = World::new(USER, SESSION);
        let (publisher, _) = watch::channel(publication(status(USER, None)));
        let mailbox =
            MailboxSource::compose(Arc::new(NoOrigin), || Err(io::ErrorKind::Other.into()))
                .unwrap();
        let composed = composed(&world, &pad, &disk, Tap::default());
        mailbox.publish_cooling_pad(composed.shared());
        Self {
            port: Port {
                pad: Rc::new(composed),
                publisher,
                mailbox,
            },
            world,
            pad,
            disk,
        }
    }

    fn show(&self, status: Snapshot) {
        self.port.publisher.send_replace(publication(status));
    }

    async fn ask(&self, request: Value) -> Reply {
        self.ask_as(request, USER, PID).await
    }

    async fn ask_as(&self, mut request: Value, sid: &str, pid: u32) -> Reply {
        request["version"] = json!(crate::service_status::PROTOCOL_VERSION);
        request["requestId"] = json!("11111111-2222-3333-4444-555555555555");
        let request = serde_json::from_value(request).unwrap();
        let user = (sid.to_owned(), SESSION);
        let served = self.port.answer(&request, &user, Some(pid)).await;
        served.unwrap_or_else(|fault| unserved(&fault))
    }

    /// Holds the pad's thread in its next command until the sender is dropped.
    async fn hold(&self) -> std::sync::mpsc::Sender<()> {
        let release = held(&self.pad);
        let read = Operation::Read {
            user: USER.to_owned(),
        };
        drop(self.port.pad.submit(read, Cancel::default()));
        release.entered().await
    }

    /// Leaves no room in the queue of a held thread.
    fn fill(&self) {
        self.fill_but(0);
    }

    fn fill_but(&self, room: usize) {
        while self.port.pad.worker.borrow().room() > room {
            let read = Operation::Read {
                user: USER.to_owned(),
            };
            drop(self.port.pad.submit(read, Cancel::default()));
        }
    }

    /// Until the pad's thread has ended: it takes its state files with it.
    fn closed(&self) {
        let began = std::time::Instant::now();
        while self.disk.shared() {
            assert!(began.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    async fn apply(&self, rpm: i32) {
        let reply = self.ask(settings_request(rpm)).await;
        assert_eq!(reply.outcome, Outcome::Applied, "{}", reply.message);
    }

    fn pad_status(&self) -> Status {
        self.port.pad.shared.status()
    }

    /// Runs the loop until `done`.
    async fn run_until(&self, done: impl Fn(&Self) -> bool) {
        self.run(async {
            while !done(self) {
                sleep(Duration::from_millis(2)).await;
            }
        })
        .await;
    }

    async fn run_for(&self, time: Duration) {
        self.run(sleep(time)).await;
    }

    async fn run(&self, until: impl Future<Output = ()>) {
        // The loop takes its readings once; a stopped run hands them on.
        let port = self.port.clone();
        tokio::select! {
            result = port.ticks() => panic!("the loop ended: {result:?}"),
            waited = tokio::time::timeout(Duration::from_secs(10), until) => waited.unwrap(),
        }
    }
}

/// What a timer of the paused clock may add to its time.
const TIMER: Duration = Duration::from_millis(1);

/// A window that ends well before the handback's own budget.
const SHORT: Duration = Duration::from_millis(100);

/// The next command of `pad` waits.
pub(in super::super) struct Held {
    release: std::sync::mpsc::Sender<()>,
    entries: std::sync::mpsc::Receiver<()>,
}

pub(in super::super) fn held(pad: &Handle) -> Held {
    held_in(pad, |_| true)
}

/// The next set of `pad` waits; the reads before it pass.
fn held_in_a_set(pad: &Handle) -> Held {
    held_in(pad, |id| id & 0x80 == 0)
}

/// The next command of `pad` whose ID is `chosen` waits.
fn held_in(pad: &Handle, chosen: fn(u8) -> bool) -> Held {
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let (entered, entries) = std::sync::mpsc::channel();
    pad.pad().hook = Some(Box::new(move |(_, id)| {
        if chosen(id) {
            let _ = entered.send(());
            let _ = wait.recv();
        }
    }));
    Held { release, entries }
}

impl Held {
    /// Once a command arrived; it ends when the result is dropped.
    pub(in super::super) async fn entered(self) -> std::sync::mpsc::Sender<()> {
        while self.entries.try_recv().is_err() {
            tokio::task::yield_now().await;
        }
        self.release
    }
}

/// Until the console user is read again (`CONSOLE_USER`).
fn read_again() {
    std::thread::sleep(CONSOLE_USER);
}

fn publication(active: Snapshot) -> Arc<Publication> {
    Arc::new(Publication {
        inactive: active.inactive_mutation(),
        active,
    })
}

fn fixed(rpm: i32) -> Settings {
    Settings {
        fan_mode: openblade_domain::cooling_pad::FanMode::Fixed,
        fixed_rpm: rpm,
        ..Settings::default()
    }
}

fn settings_request(rpm: i32) -> Value {
    json!({
        "operation": "setCoolingPadSettings",
        "settings": crate::service_status::cooling_pad::SettingsDocument::from(&fixed(rpm)),
    })
}

fn release_request() -> Value {
    json!({"operation": "releaseCoolingPadControl"})
}

fn lease_request(rpm: i32) -> Value {
    json!({
        "operation": "setCoolingPadDemandLease",
        "leaseId": "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE",
        "rpm": rpm,
        "durationSeconds": 10,
    })
}

/// The speed of the last fan write, in RPM.
fn speed(pad: &Handle) -> i32 {
    i32::from(pad.pad().fans[1][1]) * 50
}

/// What a handback restores: the pad's own preset and demand, the mode, the
/// brightness and both effects.
fn shown(pad: &Handle) -> impl PartialEq + std::fmt::Debug + use<> {
    let pad = pad.pad();
    let (fans, mode, brightness, effects) = pad.configuration();
    (fans[0], pad.speed, mode, brightness, effects)
}

type Change = fn(&mut Script);

#[test]
fn every_admission_condition_closes_the_write_alone() {
    let user = (USER.to_owned(), SESSION);
    let gate = |world: &World| Gate::new(Arc::new(world.clone()));
    // What changed, and whether control itself continues.
    let changes: [(Change, bool); 11] = [
        (|script| script.origin.stop(), false),
        (|script| script.origin.lose_trust(), false),
        (|script| script.low_power = None, false),
        (|script| script.low_power = transition(1), false),
        (|script| script.user = None, false),
        (|script| script.user = Some((OTHER.into(), SESSION)), false),
        (|script| script.user = Some((USER.into(), 8)), false),
        (|script| script.power = Some(2), true),
        (|script| script.power = None, true),
        (|script| script.battery = Some(true), true),
        (|script| script.battery = None, true),
    ];
    for (index, (change, continued)) in changes.into_iter().enumerate() {
        let world = World::new(USER, SESSION);
        let gate = gate(&world);
        let (writes, continues) = (gate.writes(&user), gate.continues(&user));
        assert!(writes() && continues());
        change(&mut world.script());
        read_again();
        assert!(!writes(), "{index}");
        assert_eq!(continues(), continued, "{index}");
    }
    // A write asked while the power generation cannot be read is refused.
    let world = World::new(USER, SESSION);
    world.script().power = None;
    assert!(!gate(&world).writes(&user)());
    // The published source decides which kind is expected.
    let world = World::new(USER, SESSION);
    world.script().battery = Some(true);
    let gate = gate(&world);
    gate.battery.store(true, SeqCst);
    assert!(gate.writes(&user)());
}

#[test]
fn a_handback_belongs_to_its_exact_suspend_or_to_stop() {
    let user = (USER.to_owned(), SESSION);
    let world = World::new(USER, SESSION);
    let gate = Gate::new(Arc::new(world.clone()));
    let suspend = gate.hands_back(&user, Some(3));
    let stop = gate.hands_back(&user, None);
    for (generation, admitted) in [(1, false), (2, false), (3, true), (4, false), (5, false)] {
        world.script().low_power = transition(generation);
        assert_eq!(suspend(), admitted, "{generation}");
    }
    world.script().low_power = None;
    assert!(!suspend());
    // Stop's cleanup is admitted also in low power, and only while owned.
    assert!(!stop());
    world.script().origin.stop();
    assert!(stop());
    world.script().low_power = transition(3);
    assert!(!suspend() && stop());
    world.script().origin.lose_trust();
    assert!(!suspend() && !stop());
    let changes: [Change; 3] = [
        |script| script.user = Some((OTHER.into(), SESSION)),
        |script| script.power = Some(2),
        |script| script.battery = Some(true),
    ];
    for change in changes {
        let world = World::new(USER, SESSION);
        world.script().origin.stop();
        let gate = Gate::new(Arc::new(world.clone()));
        let stop = gate.hands_back(&user, None);
        assert!(stop());
        change(&mut world.script());
        read_again();
        assert!(!stop());
    }
}

#[tokio::test]
async fn the_five_operations_reach_the_pad_and_the_status() {
    let bench = Bench::new();
    let read = bench
        .ask(json!({"operation": "readCoolingPadStatus"}))
        .await;
    assert_ne!(read.outcome, Outcome::Failed, "{}", read.message);
    assert!(bench.pad.pad().writes.is_empty());
    bench.apply(900).await;
    assert_eq!(speed(&bench.pad), 900);
    bench.port.publish().unwrap();
    let published = serde_json::to_value(&bench.port.publisher.borrow().active).unwrap();
    assert_eq!(published["coolingPad"], status_value(&bench.pad_status()));
    assert_eq!(published["coolingPad"]["active"], true);
    assert_eq!(published["revision"], 2);
    let reply = bench.ask(release_request()).await;
    assert_eq!(reply.outcome, Outcome::Applied, "{}", reply.message);
    assert!(bench.disk.ownership().is_none());
    // App cooling requests need the user's permission first.
    let lease = bench.ask(lease_request(1500)).await;
    assert_eq!(lease.outcome, Outcome::Blocked, "{}", lease.message);
    let mut allowed = settings_request(900);
    allowed["settings"]["allowDemandApi"] = json!(true);
    let reply = bench.ask(allowed).await;
    assert_eq!(reply.outcome, Outcome::Applied, "{}", reply.message);
    let lease = bench.ask(lease_request(1500)).await;
    assert_ne!(lease.outcome, Outcome::Blocked, "{}", lease.message);
    bench
        .run_until(|bench| bench.pad_status().confirmed_target_rpm == Some(1500))
        .await;
    let remove = json!({
        "operation": "removeCoolingPadDemandLease",
        "leaseId": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
    });
    let other = bench.ask_as(remove.clone(), USER, 43).await;
    assert_eq!(other.message, NO_CLIENT);
    let removed = bench.ask(remove).await;
    assert_ne!(removed.outcome, Outcome::Blocked, "{}", removed.message);
    bench
        .run_until(|bench| bench.pad_status().confirmed_target_rpm == Some(900))
        .await;
}

/// Another publication can carry a pad state that began and ended between two
/// ticks. The loop compares what is published, so it replaces that one though
/// the pad is as the loop left it, and publishes nothing while they agree.
#[tokio::test]
async fn a_passing_state_another_publication_carried_is_replaced() {
    let bench = Bench::new();
    bench.apply(900).await;
    let shows = |bench: &Bench| {
        let latest = bench.port.publisher.borrow();
        let now = status_value(&bench.pad_status());
        latest.active.shows_cooling_pad(&now)
    };
    bench.run_until(shows).await;
    let mut passing = bench.pad_status();
    passing.recovery_required = !passing.recovery_required;
    let passing = status_value(&passing);
    bench.show(status(USER, None).with_cooling_pad(passing));
    assert!(!shows(&bench));
    bench.run_until(shows).await;
    let revision = || bench.port.publisher.borrow().active.revision();
    let replaced = revision();
    bench.port.publish().unwrap();
    assert_eq!(revision(), replaced);
}

#[tokio::test]
async fn a_lease_ends_with_its_client() {
    let bench = Bench::new();
    let live = bench.world.script().client.clone().unwrap().1;
    let mut allowed = settings_request(900);
    allowed["settings"]["allowDemandApi"] = json!(true);
    bench.ask(allowed).await;
    bench.ask(lease_request(1500)).await;
    bench
        .run_until(|bench| bench.pad_status().confirmed_target_rpm == Some(1500))
        .await;
    live.store(false, SeqCst);
    bench
        .run_until(|bench| bench.pad_status().confirmed_target_rpm == Some(900))
        .await;
    // A client whose process cannot be read gets no lease.
    bench.world.script().client = None;
    let reply = bench.ask(lease_request(1500)).await;
    assert_eq!(
        (reply.outcome, &*reply.message),
        (Outcome::Blocked, NO_CLIENT)
    );
}

#[tokio::test]
async fn the_loop_follows_the_profile_of_the_user_it_serves() {
    let bench = Bench::new();
    bench.apply(900).await;
    // Another user's status, or one without the user's choices, decides
    // nothing for this one.
    bench.show(status(OTHER, Some(fixed(1200))));
    bench.run_for(Duration::from_millis(200)).await;
    assert_eq!(speed(&bench.pad), 900);
    bench.show(status(USER, Some(fixed(1200))));
    bench.run_until(|bench| speed(&bench.pad) == 1200).await;
    // The profile without settings uses the page's own again.
    bench.show(status(USER, None));
    bench.run_until(|bench| speed(&bench.pad) == 900).await;
}

#[tokio::test]
async fn a_start_applies_the_saved_settings() {
    let first = Bench::new();
    first.apply(900).await;
    first.world.script().origin.stop();
    let deadline = Instant::now() + Duration::from_secs(2);
    let port = first.port.clone();
    port.pad.begin_stop(deadline).finish().await;
    assert!(first.disk.ownership().is_none());
    first.pad.pad().fans[1] = [1, 30];
    let second = Bench::over(first.pad.clone(), first.disk.clone());
    second.run_until(|bench| speed(&bench.pad) == 900).await;
    assert!(second.pad_status().active);
}

#[tokio::test]
async fn another_console_user_gets_the_pad_restored_first() {
    let bench = Bench::new();
    bench.apply(900).await;
    bench.run_for(Duration::from_millis(60)).await;
    let before = bench.pad.pad().configuration();
    // Nobody at the console changes nothing.
    bench.world.script().user = None;
    bench.run_for(Duration::from_millis(600)).await;
    assert_eq!(bench.pad.pad().configuration(), before);
    assert!(bench.disk.ownership().is_some());
    bench.world.script().user = Some((OTHER.into(), SESSION));
    bench
        .run_until(|bench| bench.disk.ownership().is_none())
        .await;
    bench
        .run_until(|bench| bench.pad_status().requested == Settings::default())
        .await;
    assert!(!bench.pad_status().active);
    let writes = bench.pad.pad().writes.len();
    bench.run_for(Duration::from_millis(150)).await;
    assert_eq!(bench.pad.pad().writes.len(), writes);
}

/// The choices of the user before do not decide for the next one.
#[tokio::test]
async fn another_users_choices_are_forgotten() {
    let bench = Bench::new();
    bench.show(status(USER, None));
    bench
        .run_until(|bench| bench.port.pad.policy.borrow().is_some())
        .await;
    let other = (OTHER.into(), SESSION);
    bench.port.pad.activate(&other).await.unwrap();
    assert!(bench.port.pad.policy.borrow().is_none());
}

/// Neither the handback nor the new user's load holds up a request or the
/// loop behind an operation in progress; both still run in their order.
#[tokio::test]
async fn another_user_waits_for_the_pad_no_longer_than_its_handback() {
    let bench = Bench::new();
    bench.apply(900).await;
    let held = held(&bench.pad);
    let read = |user: &str| Operation::Read {
        user: user.to_owned(),
    };
    let first = bench.port.pad.submit(read(USER), Cancel::default());
    let release = held.entered().await;
    tokio::time::pause();
    let other = (OTHER.to_owned(), SESSION);
    tokio::time::timeout(HANDBACK * 2, bench.port.pad.activate(&other))
        .await
        .expect("the activation waits for the pad")
        .unwrap();
    assert_eq!(*bench.port.pad.active.borrow(), Some(other));
    assert!(!bench.pad_status().active);
    let last = bench.port.pad.submit(read(OTHER), Cancel::default());
    drop(release);
    assert!(first.reply().await.is_ok());
    assert!(last.reply().await.is_ok());
}

/// A queue that was full when the user changed loses neither the pad's
/// handback nor the new user's settings, and control ends once for the change.
#[tokio::test]
async fn another_user_gets_the_pad_restored_once_the_queue_has_room() {
    let bench = Bench::new();
    let before = shown(&bench.pad);
    bench.apply(900).await;
    let release = bench.hold().await;
    bench.fill();
    let other = (OTHER.to_owned(), SESSION);
    bench.world.script().user = Some(other.clone());
    read_again();
    let pad = &bench.port.pad;
    assert_eq!(pad.activate(&other).await, Err(busy()));
    assert!(!bench.pad_status().active);
    let ended = pad.shared.ended();
    // Neither the next tick nor a request of theirs ends control again, and
    // no request of theirs runs before the handback.
    assert_eq!(pad.activate(&other).await, Err(busy()));
    let reply = bench.ask_as(settings_request(1200), OTHER, PID).await;
    assert_eq!(reply.message, busy().message());
    assert_eq!(pad.shared.ended(), ended);
    // The user before is still the one served, and a third is a new change.
    assert_eq!(pad.active.borrow().as_ref().unwrap().0, USER);
    let third = ("S-1-5-21-1-2-3-1003".to_owned(), SESSION);
    assert_eq!(pad.activate(&third).await, Err(busy()));
    assert_eq!(pad.shared.ended(), ended + 1);
    drop(release);
    bench
        .run_until(|bench| bench.pad_status().requested == Settings::default())
        .await;
    assert_eq!(pad.active.borrow().as_ref(), Some(&other));
    assert!(bench.disk.ownership().is_none());
    assert_eq!(shown(&bench.pad), before);
}

/// A request whose user's activation was refused ends there: it is answered
/// with that refusal, and none of its own steps runs.
#[tokio::test]
async fn a_request_ends_with_its_refused_activation() {
    let bench = Bench::new();
    bench.apply(900).await;
    let release = bench.hold().await;
    bench.fill();
    bench.world.script().user = Some((OTHER.to_owned(), SESSION));
    read_again();
    // A user who is served would be told that this client is not running.
    let reply = bench.ask_as(lease_request(1500), OTHER, PID + 1).await;
    assert_eq!(reply.message, busy().message());
    drop(release);
}

/// The new user's settings load later when only the handback found room.
#[tokio::test]
async fn another_users_settings_load_once_the_queue_has_room() {
    let bench = Bench::new();
    bench.apply(900).await;
    let release = bench.hold().await;
    bench.fill_but(1);
    let other = (OTHER.to_owned(), SESSION);
    bench.world.script().user = Some(other.clone());
    read_again();
    tokio::time::pause();
    assert_eq!(bench.port.pad.activate(&other).await, Err(busy()));
    tokio::time::resume();
    drop(release);
    bench
        .run_until(|bench| bench.pad_status().requested == Settings::default())
        .await;
    assert!(bench.disk.ownership().is_none());
}

/// A handback that outlasts the wait for it still runs, and before anything
/// the new user asked for: it cannot end control they started.
#[tokio::test]
async fn a_late_handback_to_another_user_leaves_their_own_control() {
    let bench = Bench::new();
    let before = shown(&bench.pad);
    bench.apply(900).await;
    let release = bench.hold().await;
    let other = (OTHER.to_owned(), SESSION);
    bench.world.script().user = Some(other.clone());
    read_again();
    // Past the wait on both clocks.
    let began = std::time::Instant::now();
    bench.port.pad.activate(&other).await.unwrap();
    std::thread::sleep(HANDBACK.saturating_sub(began.elapsed()) + TICK);
    let asked = bench.ask_as(settings_request(1200), OTHER, PID);
    let (reply, ()) = tokio::join!(asked, async { drop(release) });
    assert_eq!(reply.outcome, Outcome::Applied, "{}", reply.message);
    assert!(bench.pad_status().active);
    assert_eq!(speed(&bench.pad), 1200);
    assert_eq!(bench.disk.ownership().unwrap().owner, OTHER);
    let reply = bench.ask_as(release_request(), OTHER, PID).await;
    assert_eq!(reply.outcome, Outcome::Applied, "{}", reply.message);
    assert_eq!(shown(&bench.pad), before);
}

/// A Stop or suspend during a refused change of user hands the pad back for
/// the user at the console.
#[tokio::test]
async fn a_stop_during_a_change_of_user_hands_the_pad_back() {
    let bench = Bench::new();
    let before = shown(&bench.pad);
    bench.apply(900).await;
    let release = bench.hold().await;
    bench.fill();
    let other = (OTHER.to_owned(), SESSION);
    bench.world.script().user = Some(other.clone());
    read_again();
    assert_eq!(bench.port.pad.activate(&other).await, Err(busy()));
    bench.world.script().origin.stop();
    let deadline = Instant::now() + Duration::from_secs(5);
    let stopping = bench.port.pad.begin_stop(deadline);
    drop(release);
    stopping.finish().await;
    assert!(bench.disk.ownership().is_none());
    assert_eq!(shown(&bench.pad), before);
}

/// An apply still in its first set has saved its record and shows no control
/// yet. The Stop that finds it there owes the handback all the same.
#[tokio::test]
async fn stop_hands_back_a_pad_whose_first_set_is_in_progress() {
    let bench = Bench::new();
    let before = shown(&bench.pad);
    let held = held_in_a_set(&bench.pad);
    let release = tokio::select! {
        reply = bench.ask(settings_request(900)) => panic!("{}", reply.message),
        release = held.entered() => release,
    };
    let status = bench.pad_status();
    assert!(!status.active && !status.recovery_required);
    bench.world.script().origin.stop();
    let deadline = Instant::now() + Duration::from_secs(5);
    let stopping = bench.port.pad.begin_stop(deadline);
    drop(release);
    stopping.finish().await;
    assert!(bench.disk.ownership().is_none());
    assert!(!bench.pad.pad().writes.is_empty());
    assert_eq!(shown(&bench.pad), before);
}

/// Stop closes the next write of an operation it finds in progress.
#[tokio::test]
async fn stop_ends_control_before_the_operation_in_progress_does() {
    let bench = Bench::new();
    bench.apply(900).await;
    bench.world.script().origin.stop();
    let release = bench.hold().await;
    assert!(bench.pad_status().active);
    let deadline = Instant::now() + Duration::from_secs(5);
    let stopping = bench.port.pad.begin_stop(deadline);
    assert!(!bench.pad_status().active);
    drop(release);
    stopping.finish().await;
    assert!(bench.disk.ownership().is_none());
}

/// Once the origin is revoked, a handback in progress sends nothing after the
/// command it is in.
#[tokio::test]
async fn a_handback_writes_nothing_after_the_origin_is_revoked() {
    let bench = Bench::new();
    bench.apply(900).await;
    bench.world.script().origin.stop();
    let held = held_in_a_set(&bench.pad);
    let writes = bench.pad.pad().writes.len();
    let deadline = Instant::now() + Duration::from_secs(5);
    let stopping = bench.port.pad.begin_stop(deadline);
    let release = held.entered().await;
    // What `Origin::revoke` does.
    bench.world.script().origin.lose_trust();
    drop(release);
    stopping.finish().await;
    assert_eq!(bench.pad.pad().writes.len(), writes + 1);
    assert!(bench.disk.ownership().is_some());
}

#[tokio::test]
async fn a_suspend_hands_the_pad_back_and_a_resume_starts_it_again() {
    let bench = Bench::new();
    bench.apply(900).await;
    let end = || Instant::now() + Duration::from_secs(1);
    bench.world.script().low_power = transition(1);
    // A preparation of another generation writes nothing.
    let writes = bench.pad.pad().writes.len();
    bench.port.pad.prepare_suspend(3, end()).await;
    assert_eq!(bench.pad.pad().writes.len(), writes);
    assert!(bench.disk.ownership().is_some());
    bench.port.pad.prepare_suspend(1, end()).await;
    assert!(bench.disk.ownership().is_none());
    assert!(!bench.pad_status().active);
    // The loop writes nothing before Windows is awake.
    let writes = bench.pad.pad().writes.len();
    bench.run_for(Duration::from_millis(200)).await;
    assert_eq!(bench.pad.pad().writes.len(), writes);
    bench.world.script().low_power = transition(2);
    bench.run_until(|bench| bench.pad_status().active).await;
    assert_eq!(speed(&bench.pad), 900);
}

/// A pad that does not answer holds the preparation no longer than the
/// handback's own budget.
#[tokio::test]
async fn a_suspend_waits_for_a_held_pad_no_longer_than_its_handback() {
    let bench = Bench::new();
    bench.apply(900).await;
    let release = bench.hold().await;
    bench.world.script().low_power = transition(1);
    tokio::time::pause();
    let began = Instant::now();
    let prepared = bench.port.pad.prepare_suspend(1, began + HANDBACK * 3);
    let ended = tokio::time::timeout(HANDBACK * 2, prepared).await;
    ended.expect("the suspend waits for the pad");
    let waited = began.elapsed();
    assert!(
        (HANDBACK..=HANDBACK + TIMER).contains(&waited),
        "{waited:?}"
    );
    drop(release);
}

/// The preparation ends with the suspend's window, and a handback that did not
/// begin by then writes nothing, although the suspend still admits it.
#[tokio::test]
async fn a_handback_past_its_suspends_window_writes_nothing() {
    let bench = Bench::new();
    bench.apply(900).await;
    let writes = bench.pad.pad().writes.len();
    let release = bench.hold().await;
    bench.world.script().low_power = transition(1);
    let window = Instant::now() + SHORT;
    let prepared = bench.port.pad.prepare_suspend(1, window);
    let ended = tokio::time::timeout(HANDBACK / 2, prepared).await;
    ended.expect("the suspend outlasts its window");
    assert!(Instant::now() >= window);
    // Behind the handback, which so has ended once this is answered.
    let read = Operation::Read {
        user: USER.to_owned(),
    };
    let read = bench.port.pad.submit(read, Cancel::default());
    drop(release);
    let _ = read.reply().await;
    assert_eq!(bench.pad.pad().writes.len(), writes);
    assert!(bench.disk.ownership().is_some());
}

/// A Stop cut before it revokes its origin still admits the handback, whose
/// own budget then refuses the late one.
#[tokio::test]
async fn a_handback_past_its_stops_budget_writes_nothing() {
    let bench = Bench::new();
    bench.apply(900).await;
    let writes = bench.pad.pad().writes.len();
    let release = bench.hold().await;
    bench.world.script().origin.stop();
    let deadline = Instant::now() + SHORT;
    bench.port.pad.begin_stop(deadline).finish().await;
    assert!(Instant::now() >= deadline);
    drop(release);
    bench.closed();
    assert_eq!(bench.pad.pad().writes.len(), writes);
    assert!(bench.disk.ownership().is_some());
}

#[tokio::test]
async fn a_suspend_the_loop_never_saw_still_restarts_control() {
    let bench = Bench::new();
    bench.apply(900).await;
    bench.run_for(Duration::from_millis(60)).await;
    let before = bench.pad.pad().writes.len();
    // Suspended and resumed between two ticks.
    bench.world.script().low_power = transition(2);
    bench
        .run_until(|bench| bench.pad.pad().writes.len() > before && bench.pad_status().active)
        .await;
    // One restart for that suspend.
    let after = bench.pad.pad().writes.len();
    bench.run_for(Duration::from_millis(200)).await;
    assert_eq!(bench.pad.pad().writes.len(), after);
}

/// Stop leaves a thread that does not end to its call: no longer than the
/// handback's own budget, and with nothing written afterwards.
#[tokio::test]
async fn stop_waits_for_a_held_pad_thread_no_longer_than_its_handback() {
    let bench = Bench::new();
    bench.apply(900).await;
    let release = bench.hold().await;
    bench.world.script().origin.stop();
    let writes = bench.pad.pad().writes.len();
    tokio::time::pause();
    let began = Instant::now();
    let stopping = bench.port.pad.begin_stop(began + HANDBACK * 3);
    let ended = tokio::time::timeout(HANDBACK * 2, stopping.finish()).await;
    ended.expect("the Stop waits for the pad");
    let waited = began.elapsed();
    assert!(
        (HANDBACK..=HANDBACK + TIMER).contains(&waited),
        "{waited:?}"
    );
    bench.world.script().origin.lose_trust();
    drop(release);
    bench.closed();
    assert_eq!(bench.pad.pad().writes.len(), writes);
    assert!(bench.disk.ownership().is_some());
}

/// A pad that does not answer keeps no request past its time, and keeps few
/// enough of them that the laptop's still get a connection.
#[tokio::test]
async fn a_held_pad_answers_each_request_in_time() {
    let bench = Bench::new();
    bench.apply(900).await;
    let writes = bench.pad.pad().writes.len();
    let release = bench.hold().await;
    tokio::time::pause();
    let began = Instant::now();
    let answered = std::cell::RefCell::new(Vec::new());
    let mut requests: Vec<_> = (0..=REQUESTS)
        .map(|_| {
            Box::pin(async {
                let reply = bench.ask(settings_request(1200)).await;
                answered.borrow_mut().push((reply, began.elapsed()));
            })
        })
        .collect();
    std::future::poll_fn(|context| {
        requests.retain_mut(|request| request.as_mut().poll(context).is_pending());
        if requests.is_empty() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
    for (index, (reply, at)) in answered.borrow().iter().enumerate() {
        // The one too many at once, the others at their bound.
        let expected = [Duration::ZERO, RECIPE_BUDGET][usize::from(index > 0)];
        assert!(
            (expected..=expected + TIMER).contains(at),
            "{index}: {at:?}"
        );
        assert_eq!(reply.outcome, Outcome::Blocked);
        assert_eq!(reply.message, busy().message());
    }
    // None of them runs later either.
    tokio::time::resume();
    drop(release);
    let read = bench
        .ask(json!({"operation": "readCoolingPadStatus"}))
        .await;
    assert_ne!(read.outcome, Outcome::Failed, "{}", read.message);
    assert_eq!(bench.pad.pad().writes.len(), writes);
}

/// A maintenance the pad does not end holds up neither the loop's status nor
/// what it sees next.
#[tokio::test]
async fn a_held_pad_does_not_stop_the_loop() {
    let bench = Bench::new();
    bench.apply(900).await;
    let release = bench.hold().await;
    tokio::time::pause();
    bench
        .run(async {
            sleep(MAINTENANCE / 2).await;
            bench.world.script().low_power = transition(1);
            sleep(MAINTENANCE).await;
        })
        .await;
    assert!(
        !bench.pad_status().active,
        "the loop did not see the suspend"
    );
    drop(release);
}

#[tokio::test]
async fn a_curve_without_a_temperature_worker_keeps_its_speed() {
    let bench = Bench::new();
    let gate = bench.port.pad.gate.clone();
    let (requests, readings) = mpsc::channel(1);
    let world = bench.world.clone();
    // Low power ends the wait at once: the handback needs the thread.
    let asked = std::thread::spawn(move || {
        let mut source = temperature_source(gate, requests);
        let started = std::time::Instant::now();
        let first = source(true, true, &Cancel::default());
        (first, started.elapsed())
    });
    world.script().low_power = transition(1);
    let (reading, waited) = asked.join().unwrap();
    assert_eq!(reading, Temperatures::default());
    assert!(waited < SAMPLE_BUDGET);
    drop(readings);
}

#[tokio::test]
async fn the_loop_answers_the_pads_thread() {
    let bench = Bench::new();
    let (requests, readings) = mpsc::channel(1);
    let (reply, answer) = sync_channel(1);
    requests
        .try_send(Reading {
            cpu: true,
            gpu: false,
            until: Instant::now() + Duration::from_millis(50),
            reply,
        })
        .unwrap();
    drop(requests);
    // Without a laptop reader there is no sample, which is no reading.
    bench.port.read_temperatures(readings).await;
    assert_eq!(answer.try_recv(), Ok(Temperatures::default()));
}

/// One reading of the console user answers for a whole tick, and low power
/// needs none.
#[tokio::test]
async fn the_loop_reads_the_console_user_once_a_tick() {
    let bench = Bench::new();
    bench.apply(900).await;
    let reads = |bench: &Bench| bench.world.script().console_reads;
    let (before, began) = (reads(&bench), std::time::Instant::now());
    bench.run_for(TICK * 10).await;
    let ticks = began.elapsed().as_nanos().div_ceil(TICK.as_nanos()) as usize + 1;
    let read = reads(&bench) - before;
    assert!((2..=ticks).contains(&read), "{read} in {ticks} ticks");
    bench.world.script().low_power = transition(1);
    bench.run_for(TICK * 2).await;
    let before = reads(&bench);
    bench.run_for(TICK * 4).await;
    assert_eq!(reads(&bench), before);
}

/// A lease needs its holder at the console as well as its running client.
#[tokio::test]
async fn a_lease_needs_its_holder_at_the_console() {
    let bench = Bench::new();
    let mut allowed = settings_request(900);
    allowed["settings"]["allowDemandApi"] = json!(true);
    bench.ask(allowed).await;
    bench.world.script().user = None;
    read_again();
    let refused = bench.ask(lease_request(1500)).await;
    assert_eq!(refused.outcome, Outcome::Blocked, "{}", refused.message);
    bench.world.script().user = Some((USER.into(), SESSION));
    read_again();
    let held = bench.ask(lease_request(1500)).await;
    assert_ne!(held.outcome, Outcome::Blocked, "{}", held.message);
}

#[test]
fn a_client_is_its_running_process() {
    let own = host::client(std::process::id()).unwrap();
    assert!(own.started > 0);
    assert!((own.alive)());
    assert!(host::client(0).is_none());
}

#[test]
fn a_lease_id_is_the_same_in_either_case() {
    let id = lease("AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEE0F").unwrap();
    assert_eq!(lease("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeee0f"), Some(id));
    assert_eq!(id[15], 0x0F);
}
