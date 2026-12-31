//! Settling a fan, performance, HyperBoost or battery limit request that
//! stopped between its setters: a suspend, a lock, a power change, a stopped
//! request or a timeout left its row open, so every later write is refused,
//! and the fans may be manual with no owner.
//!
//! The Service reads what that request wrote (`Reader::settle`: getters only,
//! on every power source) and closes the row where the look proves the state
//! (`Entry::stage`), with a Reconciled row (`RECONCILED`) that says what it
//! read. It never sends or repeats a setter to find out.
//!
//! A performance or battery row closes on the new or the old value, as managed
//! releases an unconfirmed write (`PendingWriteConfirmationTracker`). Managed
//! releases it on any other value too, as an external change; here that value
//! may be the change half made, so the row stays open. The one other value that
//! closes a row is the Balanced an exit from HyperBoost writes before a battery
//! mode (`written`). A mode read as OpenBlade's own is handled as after
//! a confirmed change (`Tracker::own_performance_read`).
//!
//! HyperBoost read after an entry makes this process its owner only where every
//! setter was acknowledged, no controller ran, and no reading since the entry's
//! first setter showed the laptop out of HyperBoost (`Tracker::left_since_submission`):
//! what appears after such a reading, or beside a controller, somebody else may
//! have turned on. The laptop's state is known then and only its owner is not, so
//! the row closes with the settlement that ends the ownership it would name, in
//! one append (`Storage::reconcile_unowned`): OpenBlade leaves that HyperBoost
//! alone, and the user can still end it. The readings before the entry do not
//! count, and two fans that differ say nothing.
//!
//! After a setter without an acknowledgement it is the same, and the row itself
//! says so (`thermal_mutation::reconciles`): one row, and no owner. Any of the
//! entry's steps may be the last one written. Both of its setters write
//! HyperBoost, so none that still takes effect changes what was read, and the
//! look waits until the driver holds none, so none comes after a later exit.
//!
//! A charge limit can read as the earlier one for a while after its setter, so
//! a look closes its row as unchanged only when the time the change's own
//! confirmation allows has passed (`BatteryPermit::stale_until`). The modes
//! and the fans have no such time: their confirmation believes its first
//! reading, and a look's two readings are as far apart as a fan state's setter
//! and readback.
//!
//! A temporary full charge is not looked at: an enable read as On would need an
//! owner for its automatic cancel.
//!
//! A fan row:
//!
//! - both fans Automatic: the request and any earlier ownership end, as
//!   managed `ExactFanControlOwnership.ObserveTopology` ends ownership on any
//!   confirmed Automatic;
//! - both fans manual under the request's selector, and every setter it sent
//!   was acknowledged: this process owns the fans, as after a confirmed
//!   request, so the ordinary hand-back applies. A request cut before its
//!   last setter is a partial owner (`FanPermit::partial`): its speeds are
//!   not known to run, so the curve loop does not step it and no
//!   reconciliation takes it for the saved setting;
//! - anything else: the row stays open, and the refusals say what was read.
//!
//! A competing controller that a look meets while the row is open may have set
//! the fans itself, so from then on manual fans prove no owner
//! (`FanPermit::contested`) and only Automatic closes the row. Detection that
//! names no controller only delays the look. A controller that comes and goes
//! between two looks is not seen.
//!
//! While the laptop answers no thermal reads, a look waits with them
//! (`thermal_pause`). Its own reads never start or prolong that pause; after
//! one that got no reply the next look waits longer (`step_spacing`).
//!
//! The look runs under one fresh admission, checked before every exchange
//! and again before the row. A lifecycle notice in between ends it with
//! nothing written and nothing said; the next look starts over.
//!
//! Only the process that wrote the open row settles it: that request's permit
//! (`FanPermit`) or what is kept of it (`RowRequest`) holds the user, the store
//! and the custody it ran under, and the state it started from. A later process
//! stays with the pending row (`owner_continuity`), so it needs no record of a
//! controller this one met: it never makes an owner of the open row.
use super::super::super::mailbox_read::step_spacing;
use super::*;
use crate::discovery::performance::mutation::Settles;
use openblade_domain::{
    fan_history::{RECONCILED, Reconciled},
    thermal_history::Entry,
};

/// The least time between two looks at the same open row at one lifecycle
/// epoch: managed's periodic observation interval
/// (ServicePeriodicObservationLoop.cs 7).
const PACE: std::time::Duration = std::time::Duration::from_secs(15);

/// What a look's deadline keeps for its reader to retire within the tick's
/// own bound (`one_shot::RETIRE_SLACK`).
const RETIRE_SLACK: std::time::Duration = std::time::Duration::from_millis(100);

macro_rules! open {
    ($found:literal) => {
        concat!(
            "OpenBlade's last fan change was interrupted. ",
            $found,
            " Until both fans read Automatic, OpenBlade sends no performance, fan or battery commands."
        )
    };
}
const UNREAD: &str = "OpenBlade's last fan change was interrupted, and the fans could not be read reliably. Until they can, OpenBlade sends no performance, fan or battery commands.";
const DIFFERENT: &str = open!("The two fans report different states.");
const CHANGED: &str =
    open!("The fans are manual under a performance mode that the change did not use.");
const UNRETURNED: &str = open!("The fans did not finish returning to Automatic.");
const CONTESTED: &str = open!(
    "The fans are manual, but another Razer controller ran before they could be read, so it may have set them."
);
const UNCONFIRMED: &str =
    open!("The fans are manual, but the laptop did not confirm the last fan command.");

macro_rules! unsettled {
    ($what:literal, $found:literal) => {
        concat!(
            "OpenBlade's last ",
            $what,
            " change was interrupted. ",
            $found,
            " OpenBlade sends no performance, fan or battery commands until it reports one of them."
        )
    };
}
const MODE_UNREAD: &str = "OpenBlade's last performance change was interrupted, and the performance mode could not be read reliably. Until it can, OpenBlade sends no performance, fan or battery commands.";
const MODE_DIFFERENT: &str = unsettled!(
    "performance",
    "The laptop reports neither the new mode nor the earlier one with automatic fans."
);
const HYPERBOOST_UNOWNED: &str = "OpenBlade's last performance change was interrupted. HyperBoost is on, but OpenBlade cannot tell that its own change turned it on. OpenBlade sends no performance, fan or battery commands until HyperBoost is off.";
/// The stage of an entry's row that names OpenBlade as the owner.
const OWNED: u8 = Progress::Confirmed as u8;
/// Whether this build can close a row on HyperBoost that is not OpenBlade's.
const SETTLES_UNOWNED: bool = cfg!(all(
    feature = "service-hyperboost-v1",
    feature = "service-profile-triggers-v1"
));
const LIMIT_UNREAD: &str = "OpenBlade's last charge limit change was interrupted, and the limit could not be read reliably. Until it can, OpenBlade sends no performance, fan or battery commands.";
const LIMIT_DIFFERENT: &str = unsettled!(
    "charge limit",
    "The laptop reports neither the new limit nor the earlier one."
);

/// Whether `observed` is the state `from` that a change to `destination`
/// started at. Its levels matter only where the change writes them.
fn unchanged(
    observed: ObservedPerformance,
    from: ObservedPerformance,
    destination: Destination,
) -> bool {
    match (observed, from) {
        (
            ObservedPerformance::Custom { manual: one, .. },
            ObservedPerformance::Custom { manual: other, .. },
        ) if !matches!(destination, Destination::Custom(_)) => one == other,
        _ => observed == from,
    }
}

/// Why a look left the row of `record` open.
fn left_open(record: &FanRecord, reading: &Reconciled) -> &'static str {
    match reading.observed {
        [one, other] if one != other => DIFFERENT,
        [[_, flag], _] if flag != 1 => UNREAD,
        _ if !record.intent.manual() || reading.of >= 31 => UNRETURNED,
        [[selector, _], _] if selector != record.selector => CHANGED,
        _ => UNCONFIRMED,
    }
}

/// A look's fresh capture: the store and the admission.
type LookCapture = (Arc<Storage>, Arc<dyn Fresh>);

/// What a performance or battery limit request of this process leaves for a
/// look at its row (`Runtime::register_row`). A fan request keeps the same
/// itself (`FanPermit`).
pub(in super::super) struct RowRequest {
    pub(in super::super) request: String,
    pub(in super::super) sid: String,
    pub(in super::super) session: u32,
    pub(in super::super) storage: Arc<Storage>,
    pub(in super::super) custody: Arc<dyn ReadCustody>,
    /// The logon a look must run under, or `None` for the Service's own exit of
    /// HyperBoost, which no user asked for.
    pub(in super::super) authentication: Option<Option<(u32, i32)>>,
    pub(in super::super) generation: [u8; 32],
    pub(in super::super) change: Change,
    /// `FanPermit::contested`.
    pub(in super::super) contested: AtomicBool,
}
/// What a `RowRequest` changes, beside its row.
pub(in super::super) enum Change {
    /// The state its own reading found, and the destination it resolved.
    Performance {
        from: Arc<Mutex<Option<ObservedPerformance>>>,
        destination: Arc<Mutex<Option<Destination>>>,
    },
    Battery(Arc<super::battery::BatteryPermit>),
}
/// The destination that `seen` shows a performance change wrote: its own, or
/// the Balanced with Automatic fans that leaves HyperBoost before a battery
/// mode, once both of its setters may have been submitted. `of` is the row's
/// progress.
fn written(
    seen: ObservedPerformance,
    from: Option<ObservedPerformance>,
    destination: Destination,
    of: u8,
) -> Option<Destination> {
    let base = Destination::Preset(Preset::Balanced);
    if confirms(seen, destination) {
        return Some(destination);
    }
    // 80 and 81 are the first of the two (`Progress::RestoreFirstIntent`).
    (from == Some(ObservedPerformance::HyperBoostObserved)
        && destination.is_battery()
        && !matches!(of, 80 | 81)
        && confirms(seen, base))
    .then_some(base)
}

/// The request whose open row a look may close.
#[derive(Clone)]
enum Target {
    Fan(Arc<FanPermit>),
    Row(Arc<RowRequest>),
}
/// What every `Target` ran under.
struct Bound<'a> {
    request: &'a str,
    sid: &'a str,
    session: u32,
    storage: &'a Arc<Storage>,
    custody: &'a Arc<dyn ReadCustody>,
    authentication: Option<Option<(u32, i32)>>,
    generation: [u8; 32],
    contested: &'a AtomicBool,
}
impl Target {
    fn bound(&self) -> Bound<'_> {
        match self {
            Self::Fan(p) => Bound {
                request: &p.request,
                sid: &p.sid,
                session: p.session,
                storage: &p.storage,
                custody: &p.custody,
                authentication: Some(p.authentication),
                generation: p.proof.generation,
                contested: &p.contested,
            },
            Self::Row(p) => Bound {
                request: &p.request,
                sid: &p.sid,
                session: p.session,
                storage: &p.storage,
                custody: &p.custody,
                authentication: p.authentication,
                generation: p.generation,
                contested: &p.contested,
            },
        }
    }
    /// This request's row while it is the journal's last one and open.
    fn open_row(&self) -> Option<Entry> {
        let bound = self.bound();
        let row = bound.storage.open_row()?;
        (row.request == bound.request).then_some(row)
    }
    fn settles(&self) -> Settles {
        match self {
            Self::Row(row) if matches!(row.change, Change::Battery(_)) => Settles::Battery,
            _ => Settles::Fans,
        }
    }
    /// When a reading of the earlier value counts (`BatteryPermit::stale_until`).
    fn stale_until(&self) -> Option<Instant> {
        match self {
            Self::Row(row) => match &row.change {
                Change::Battery(limit) => limit.stale_until(),
                Change::Performance { .. } => None,
            },
            Self::Fan(_) => None,
        }
    }
    /// What the refusals say when a look got no answer.
    fn unread(&self) -> &'static str {
        match self {
            Self::Fan(_) => UNREAD,
            Self::Row(row) => match row.change {
                Change::Performance { .. } => MODE_UNREAD,
                Change::Battery(_) => LIMIT_UNREAD,
            },
        }
    }
}

/// The last look of the origin tick at an open row: its lifecycle epoch, and
/// when the next one at that epoch is due.
#[derive(Clone, Copy)]
pub(in super::super) struct Look {
    epoch: Option<u64>,
    next: Instant,
}

/// The fresh admission one look runs under.
enum Admission {
    /// The interrupted request's own user, captured again.
    User(Arc<dyn Fresh>),
    /// The Service's owned Stop, which needs no signed-in user.
    Stop(Arc<dyn Cleanup>),
}
impl Admission {
    fn verify_health(&self) -> io::Result<()> {
        match self {
            Self::User(fresh) => fresh.verify_health(),
            Self::Stop(cleanup) => cleanup.verify_health(),
        }
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        match self {
            Self::User(fresh) => fresh.authorize(),
            Self::Stop(cleanup) => cleanup.authorize(),
        }
    }
    fn scope(&self) -> Option<CleanupScope> {
        match self {
            Self::User(_) => None,
            Self::Stop(cleanup) => Some(cleanup.scope()),
        }
    }
}

/// One look for the open row of `target`. It can append only that row's
/// Reconciled one: it prepares and resolves nothing, and has no setter stage.
struct LookPermit {
    target: Target,
    fatal: Arc<Mutex<Option<&'static str>>>,
    pins: Arc<SettledPins>,
    #[cfg(feature = "service-profile-triggers-v1")]
    drift: Arc<Mutex<thermal_drift::Tracker>>,
    admission: Admission,
    proof: ReadAdmission,
    /// The progress of the open row.
    of: u8,
    /// A charge limit it reads may be the earlier one, not yet replaced.
    stale: bool,
    /// The reader handed over a reading, whatever it proved.
    looked: AtomicBool,
}
impl LookPermit {
    /// The caller has joined the interrupted job (`ReadSource::drain_active`),
    /// so none of its setters is in flight.
    fn capture(runtime: &Runtime, target: &Target, admission: Admission) -> Option<Arc<Self>> {
        verify_retained_failure(&runtime.fatal).ok()?;
        if let Target::Fan(fan) = target
            && !fan.joined.load(Ordering::Acquire)
        {
            return None;
        }
        let of = target.open_row()?.progress;
        admission
            .verify_health()
            .inspect_err(|e| remember_failure(&runtime.fatal, e))
            .ok()?;
        let proof = admission.authorize()?;
        // The same custody generation the row was written under.
        let bound = target.bound();
        if proof.generation != bound.generation {
            bound.storage.row_kept();
            return None;
        }
        Some(Arc::new(Self {
            target: target.clone(),
            fatal: runtime.fatal.clone(),
            pins: runtime.settled_pins.clone(),
            #[cfg(feature = "service-profile-triggers-v1")]
            drift: runtime.drift.clone(),
            admission,
            proof,
            of,
            stale: target
                .stale_until()
                .is_some_and(|until| Instant::now() < until),
            looked: AtomicBool::new(false),
        }))
    }
    /// Closes or explains the row for a reading that the reader hands over
    /// right after its last admission check (`Reader::settle`).
    fn settle(
        &self,
        observed: [[u8; 2]; 2],
        performance: Option<ObservedPerformance>,
    ) -> io::Result<()> {
        // One that moved on since the look began is refused with the row that
        // names its old progress (`Storage::reconcile_row`).
        let row = self
            .target
            .open_row()
            .ok_or(io::ErrorKind::PermissionDenied)?;
        self.looked.store(true, Ordering::Release);
        #[cfg(feature = "service-profile-triggers-v1")]
        if let Some(seen) = performance {
            self.drift()?.observe(seen);
        }
        let reading = Reconciled {
            of: self.of,
            observed,
        };
        match &self.target {
            Target::Fan(target) => self.settle_fans(target, reading),
            Target::Row(target) => self.settle_row(target, row, reading, performance),
        }
    }
    /// A performance or battery limit row.
    fn settle_row(
        &self,
        target: &RowRequest,
        row: Entry,
        reading: Reconciled,
        performance: Option<ObservedPerformance>,
    ) -> io::Result<()> {
        let policy = reading.observed[0][0];
        let closed = Entry {
            progress: RECONCILED,
            reconciled: Some(reading),
            ..row
        };
        let stage = closed.stage();
        let mut own = None;
        let mut unowned = false;
        let open = match &target.change {
            Change::Performance { from, destination } => {
                let from = *from.lock().map_err(|_| io::ErrorKind::Other)?;
                let destination = destination
                    .lock()
                    .map_err(|_| io::ErrorKind::Other)?
                    .ok_or(io::ErrorKind::PermissionDenied)?;
                let entered = confirms(ObservedPerformance::HyperBoostObserved, destination)
                    && performance == Some(ObservedPerformance::HyperBoostObserved);
                own = performance
                    .and_then(|seen| Some((seen, written(seen, from, destination, self.of)?)));
                unowned = entered
                    && stage == Some(OWNED)
                    && (target.contested.load(Ordering::Acquire)
                        || self.left_since_submission(&closed.request));
                let known = own.is_some()
                    || performance
                        .zip(from)
                        .is_some_and(|(seen, from)| unchanged(seen, from, destination));
                if unowned && !SETTLES_UNOWNED {
                    Some(HYPERBOOST_UNOWNED)
                } else {
                    (!known || stage.is_none()).then_some(MODE_DIFFERENT)
                }
            }
            Change::Battery(limit) => {
                limit.observe_battery_policy(policy);
                if stage == Some(6) && self.stale {
                    return Ok(());
                }
                stage.is_none().then_some(LIMIT_DIFFERENT)
            }
        };
        if let Some(reason) = open {
            target.storage.row_says(reason);
            return Ok(());
        }
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        if unowned {
            let closed = target.storage.reconcile_unowned(
                closed,
                &hyperboost::settlement_request(),
                self.admission.scope(),
            );
            return match closed {
                // The entry reserved more than these rows need.
                Err(error) if crate::thermal_history::known_capacity_refusal(&error) => {
                    target.storage.row_says(HYPERBOOST_UNOWNED);
                    Ok(())
                }
                closed => closed,
            };
        }
        #[cfg(not(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        )))]
        let _ = unowned;
        #[cfg(feature = "service-hyperboost-v1")]
        if matches!(own, Some((_, Destination::HyperBoost))) && stage != Some(OWNED) {
            return target.storage.reconcile_row(closed, self.admission.scope());
        }
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        if matches!(own, Some((_, Destination::HyperBoost))) {
            self.drift()?.confirm_entry(&closed.request);
        }
        target
            .storage
            .reconcile_row(closed, self.admission.scope())?;
        #[cfg(feature = "service-profile-triggers-v1")]
        if let Some((seen, destination)) = own {
            self.drift()?.own_performance_read(seen, destination);
        }
        #[cfg(not(feature = "service-profile-triggers-v1"))]
        let _ = own;
        match (&target.change, stage) {
            (Change::Battery(limit), Some(62)) => limit.landed(),
            _ => Ok(()),
        }
    }
    #[cfg(feature = "service-profile-triggers-v1")]
    fn drift(&self) -> io::Result<std::sync::MutexGuard<'_, thermal_drift::Tracker>> {
        self.drift.lock().map_err(|_| io::ErrorKind::Other.into())
    }
    /// `Tracker::left_since_submission`.
    fn left_since_submission(&self, request: &str) -> bool {
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        return self
            .drift()
            .map_or(true, |drift| drift.left_since_submission(request));
        #[cfg(not(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        )))]
        {
            let _ = request;
            false
        }
    }
    fn settle_fans(&self, target: &Arc<FanPermit>, reading: Reconciled) -> io::Result<()> {
        let record = self.fan_record().ok_or(io::ErrorKind::PermissionDenied)?;
        let stage = record.reconciles(&reading);
        let contested = stage == Some(30) && target.contested.load(Ordering::Acquire);
        let Some(stage) = stage.filter(|_| !contested) else {
            target.storage.row_says(if contested {
                CONTESTED
            } else {
                left_open(&record, &reading)
            });
            return Ok(());
        };
        let partial = record.partial(&reading);
        target.write_row(RECONCILED, Some(reading), self.admission.scope())?;
        target.supersede_prior()?;
        target.partial.store(partial, Ordering::Release);
        target.owned.store(stage == 30, Ordering::Release);
        if stage != 30 {
            target.settle_pins();
        }
        Ok(())
    }
}
impl Permit for LookPermit {
    fn authorize(&self) -> Option<ReadAdmission> {
        verify_retained_failure(&self.fatal).ok()?;
        self.admission
            .verify_health()
            .inspect_err(|e| remember_failure(&self.fatal, e))
            .ok()?;
        if self.admission.authorize() != Some(self.proof) {
            return None;
        }
        // Integrity of the store, not equality of the saved setting: a look
        // applies none.
        self.target
            .bound()
            .storage
            .verify_fan_configuration()
            .ok()?;
        Some(self.proof)
    }
    fn is_fan(&self) -> bool {
        matches!(self.target, Target::Fan(_))
    }
    fn settles(&self) -> Option<Settles> {
        Some(self.target.settles())
    }
    fn looked(
        &self,
        observed: [[u8; 2]; 2],
        performance: Option<ObservedPerformance>,
    ) -> io::Result<()> {
        self.settle(observed, performance)
            .inspect_err(|e| remember_failure(&self.fatal, e))
    }
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    fn unconfirmed(&self, observed: ObservedPerformance) {
        if let Ok(mut drift) = self.drift() {
            drift.contradict_hyperboost(observed);
        }
    }
    fn cleanup(&self) -> bool {
        self.admission.scope().is_some()
    }
    fn fan_record(&self) -> Option<FanRecord> {
        let Target::Fan(fan) = &self.target else {
            return None;
        };
        fan.record.lock().ok()?.clone()
    }
    fn settled_pins(&self) -> Vec<u8> {
        self.pins.take()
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
        remember_failure(&self.fatal, e)
    }
    fn retired(&self) -> io::Result<Settlement> {
        verify_retained_failure(&self.fatal)?;
        self.admission.verify_health()?;
        Ok(Settlement::Complete)
    }
}
impl Runtime {
    /// Keeps `request` for a look at the row it may leave open, before its job
    /// starts.
    pub(in super::super) fn register_row(&self, request: RowRequest) {
        *self.row_request.borrow_mut() = Some(Arc::new(request));
    }
    /// The request of this process whose row is open, if one is.
    fn open_request(&self) -> Option<Target> {
        let pending = self.fan_pending.borrow().clone().map(Target::Fan);
        let owner = self.fan_owner.borrow().clone().map(Target::Fan);
        let row = self.row_request.borrow().clone().map(Target::Row);
        [pending, owner, row]
            .into_iter()
            .flatten()
            .find(|target| target.open_row().is_some())
    }

    /// The origin tick's look at an interrupted change: at once, then
    /// when the lifecycle's write epoch has moved, as a resume, a power
    /// change or an unlock moves it, or after `PACE`, or as soon as an earlier
    /// charge limit counts (`Target::stale_until`). In low power, with the
    /// operation gate held, or without an open row it reads nothing. True
    /// when it closed the row or found another state, which is published.
    /// Only fatal admission evidence is an error.
    pub(in super::super::super) async fn settle_open_row(
        &self,
        mailbox: &MailboxSource,
    ) -> io::Result<bool> {
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(false);
        };
        // Without an open row, a look on record was dropped before it answered,
        // and its job closed the row since (`settled_row`).
        let open = self.open_request().is_some();
        if !open && self.row_look.get().is_none() {
            return Ok(false);
        }
        #[cfg(any(
            feature = "service-profile-triggers-v1",
            feature = "service-one-shot-laptop-controls-v1"
        ))]
        let epoch = match self.admission_epoch.get() {
            Some(read) => match read() {
                None => return Ok(false),
                epoch => epoch,
            },
            None => None,
        };
        #[cfg(not(any(
            feature = "service-profile-triggers-v1",
            feature = "service-one-shot-laptop-controls-v1"
        )))]
        let epoch = None;
        let now = Instant::now();
        let before = reader.answers();
        if open
            && (reader.thermal_reads_paused()
                || self.row_spacing.waits(before, now)
                || self
                    .row_look
                    .get()
                    .is_some_and(|look| look.epoch == epoch && now < look.next))
        {
            return Ok(false);
        }
        let Ok(_serial) = self.gate.try_lock() else {
            return Ok(false);
        };
        let deadline = now + crate::service_frame::FRAME_TIMEOUT;
        let next = now + PACE;
        self.row_look.set(Some(Look { epoch, next }));
        // A look dropped at its bound leaves its job in flight; the next
        // drain retires it, and its row, if it wrote one, stands.
        let Ok(looked) = tokio::time::timeout_at(deadline, self.look(reader, deadline)).await
        else {
            return Ok(false);
        };
        let at = Instant::now();
        self.row_look.set(self.open_request().map(|open| {
            Look {
                epoch,
                next: open
                    .stale_until()
                    .filter(|until| at < *until)
                    .unwrap_or(at + PACE),
            }
        }));
        self.row_spacing
            .failed(step_spacing::PERIODIC, before, reader.answers(), at);
        looked
    }

    async fn look(
        &self,
        reader: &super::super::super::mailbox_read::ReadSource,
        deadline: Instant,
    ) -> io::Result<bool> {
        verify_retained_failure(&self.fatal)?;
        match reader.drain_active().await {
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => return Ok(false),
            Ok(()) => {}
        }
        // Read again: the drained job may have closed its own row.
        let Some(target) = self.open_request() else {
            self.settled_row();
            return Ok(true);
        };
        let bound = target.bound();
        let custody = reader.custody();
        custody.verify_integrity()?;
        let Some((storage, fresh)) = self.capture_look(&bound, &custody)? else {
            return Ok(false);
        };
        // The user, the store and the device custody the row was written
        // under, as a later write over an owned fan change needs them
        // (`holds_fan_continuity`).
        if !Arc::ptr_eq(&storage, bound.storage)
            || !Arc::ptr_eq(&custody, bound.custody)
            || bound
                .authentication
                .is_some_and(|logon| logon != fresh.authentication())
        {
            return Ok(bound.storage.row_kept());
        }
        let looked = self
            .settle_with(
                reader,
                &target,
                Admission::User(fresh),
                deadline - RETIRE_SLACK,
            )
            .await?;
        // A controller that appeared during the look is remembered as one that
        // was there before it.
        if bound.storage.pending() {
            self.capture_look(&bound, &custody)?;
        }
        Ok(looked)
    }

    /// The fresh admission a look at the open row of `target` runs under.
    /// A refusal that names a competing controller marks the row.
    fn capture_look(
        &self,
        target: &Bound<'_>,
        custody: &Arc<dyn ReadCustody>,
    ) -> io::Result<Option<LookCapture>> {
        match self.capture(target.sid, target.session, custody.clone()) {
            Ok(captured) => Ok(Some(captured)),
            Err(error) if is_fatal_admission(&error) => Err(error),
            Err(error) => {
                if controller_named(&error) {
                    target.contested.store(true, Ordering::Release);
                }
                Ok(None)
            }
        }
    }

    /// Owned Stop's look, under the Service's cleanup admission.
    pub(super) async fn settle_row_at_stop(
        &self,
        reader: &super::super::super::mailbox_read::ReadSource,
        deadline: Instant,
    ) -> io::Result<()> {
        let Some(target) = self.open_request() else {
            return Ok(());
        };
        let Some(cleanup) = self.capture_cleanup(reader, CleanupScope::OwnedStop)? else {
            return Ok(());
        };
        self.settle_with(reader, &target, Admission::Stop(cleanup), deadline)
            .await
            .map(drop)
    }

    /// One look at the open row of `target`, and what it changes for the
    /// Service. True when the row closed or another state was found.
    async fn settle_with(
        &self,
        reader: &super::super::super::mailbox_read::ReadSource,
        target: &Target,
        admission: Admission,
        deadline: Instant,
    ) -> io::Result<bool> {
        let storage = target.bound().storage;
        let said = || -> io::Result<_> { Ok((storage.pending_reason()?, storage.row_left_open())) };
        let before = said()?;
        let Some(permit) = LookPermit::capture(self, target, admission) else {
            verify_retained_failure(&self.fatal)?;
            return Ok(said()? != before);
        };
        let result = if permit.cleanup() {
            reader.mutate_cleanup(permit.clone(), deadline).await
        } else {
            reader.mutate(permit.clone(), deadline).await
        };
        verify_retained_failure(&self.fatal)?;
        if let Err(error) = result
            && is_fatal_admission(&error)
        {
            return Err(error);
        }
        let answered = permit.looked.load(Ordering::Acquire);
        if answered {
            self.row_spacing.answered();
        }
        if storage.pending() {
            if !answered && permit.authorize().is_some() {
                // The laptop did not answer, or answered twice differently. A
                // changed admission says nothing about it.
                storage.row_says(target.unread());
            }
            return Ok(said()? != before);
        }
        self.settled_row();
        Ok(true)
    }

    /// What a row that a look closed changes for the Service: the fan owner it
    /// proved, or none, and the lifecycle cause that the open row refused,
    /// which can run now though no epoch moves with it.
    fn settled_row(&self) {
        let owner = self.owned_fan_permit();
        *self.fan_owner.borrow_mut() = owner;
        // The Service's own exit that turned out done leaves its session the
        // saved settings to apply, as a confirmed one does
        // (`Runtime::exit_recorded_hyperboost`).
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        if let Some(row) = self.row_request.borrow().as_ref()
            && row.authentication.is_none()
            && row.storage.last_request().as_deref() == Some(&*row.request)
            && !row.storage.owns_hyperboost()
        {
            self.owe_stored_intent((&row.sid, row.session));
        }
        #[cfg(feature = "service-profile-triggers-v1")]
        self.retry_lifecycle();
    }

    /// Moves the origin tick's last look, and a charge limit's setter, `by`
    /// into the past.
    #[cfg(test)]
    pub(in super::super::super) fn age_row_look(&self, by: std::time::Duration) {
        self.row_spacing.age_for_tests(by);
        if let Some(look) = self.row_look.get() {
            self.row_look.set(Some(Look {
                next: look.next.checked_sub(by).expect("an aged look"),
                ..look
            }));
        }
        if let Some(row) = self.row_request.borrow().as_ref()
            && let Change::Battery(limit) = &row.change
        {
            limit.age_setter(by);
        }
    }
}
#[cfg(test)]
pub(in super::super::super) const LOOK_PACE: std::time::Duration = PACE;
