//! The Service's owned Fan Stop over its guardian client: managed
//! `ServiceControlRuntime.FanStop.cs` for a manual Stop or Auto and for every
//! path that returns the fans to Auto.
//!
//! - A mode request (`SetFanStopModeAsync`, 200-234) runs the controller
//!   under the operation gate with this caller's capture as its admission.
//! - The maintenance pass (`MaintainFanStopAsync` but its automatic entry,
//!   258-315, and `PublishGuardianSnapshotsAsync`, 115-144) runs on the
//!   client's change count and every [`MAINTENANCE_INTERVAL`]: it refreshes
//!   what the heartbeat pump reads, reconciles the owner, raises automatic
//!   Stop's power, recovery and completion boundaries, and reports whether
//!   the published status changed.
//! - Automatic entry (`MaintainAutomaticFanStopAsync`, 308) is the monitor
//!   the readiness loop runs beside the pass, with
//!   `service-fan-stop-automatic-v1` (`automatic`).
//! - A Performance or Fans write releases an owned Stop first
//!   (`ReleaseFanStopCoreAsync`, 319-329; `ServiceControlRuntime.cs:6915,
//!   15166, 16863`).
//! - Service stop and a low-power boundary release it for the lifecycle
//!   (`ReleaseFanStopForLifecycleAsync`, 395-425).
//! - A power-source boundary keeps a Stop on a known decrease or an
//!   unclassified source and releases it on a known increase
//!   (`HandleGuardianPowerBoundaryAsync`, 65-103).
//!
//! # What the pump reads
//!
//! Managed's pump calls `ReadFanStopContinuationAdmission` (146-169), which
//! reads one immutable status and volatile flags. The native runtime's state
//! lives on its own thread, so each maintenance pass publishes the admission
//! to [`Continuity`] with the time, and the pump's read refuses one older
//! than [`CONTINUATION_STALE`]: a runtime that stopped publishing ends the
//! Stop instead of being answered for. The Service's stop and the low-power
//! gate are read directly on the pump's thread, as managed's flags are.
//!
//! # Deviations
//!
//! - The owned admission (`ReadFanStopServiceAdmissionAsync`'s delegated
//!   branch, 176-198) takes the profile, the power scope and the transaction
//!   as they were admitted at entry: the native status drops its confirmed
//!   state when observation stops, and no write can change them while every
//!   writer is refused.
//! - The session part of both admissions is the request capture every native
//!   writer takes, for the pair that started the Stop: the console session,
//!   its user, the competing controllers and the lifecycle epoch.
//! - Managed's fan authority epoch (`AdvanceFanAuthorityEpoch`) has no
//!   native counterpart; the confirmed Stop is recorded in history only.
use super::super::*;
use super::backend::{Backend, Lease};
use super::controller::{
    AUTOMATIC_CLEANUP_BUDGET, AcquireError, Context, Delegate, Guardian, Reply, Verdict, View,
};
use super::entry::EntryReading;
use crate::discovery::performance::ObservedPerformance;
use crate::installed::readiness::fan_stop_startup::{Startup, Undelegated};
use crate::installed::readiness::mailbox_read::{
    ReadSource,
    fan_stop_supply::{REFRESH_LEAD, Schedule, Supply},
};
use crate::service_status::fan_stop::state;
use openblade_domain::fan_stop::eligibility::{self, power};
use openblade_windows_host::fan_stop_client::{
    Admission, Continuation, GuardianClient, OperationId,
};
use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::Pin,
    sync::Mutex,
    time::Duration,
};

/// The maintenance pass's cadence: managed's pump interval, so the admission
/// the pump reads is as fresh as its beat.
pub(in super::super::super) const MAINTENANCE_INTERVAL: Duration = Duration::from_millis(500);
// The `canStop` supply read is owed one pass to fall in and one to
// complete before the retained thermal read expires (`REFRESH_LEAD`).
const _: () = assert!(REFRESH_LEAD.as_millis() >= 2 * MAINTENANCE_INTERVAL.as_millis());
/// How old a published admission may be when the pump reads it: six missed
/// passes, and inside the owner's 5 s heartbeat lease.
const CONTINUATION_STALE: Duration = Duration::from_secs(3);
/// How long one capture answers the controller's admission callbacks, which
/// its 25 ms waits repeat.
const CAPTURE_REUSE: Duration = Duration::from_millis(500);

/// What a write that waited for the handback keeps of its deadline, so its
/// refusal is replied before the request's own bound ends it.
const REPLY_MARGIN: Duration = Duration::from_millis(500);

/// What a handback a request waits for may take: its own budget, or what
/// the request's `deadline` leaves for its reply, whichever is shorter.
fn write_budget(deadline: Instant) -> Duration {
    deadline
        .saturating_duration_since(Instant::now())
        .saturating_sub(REPLY_MARGIN)
        .min(AUTOMATIC_CLEANUP_BUDGET)
}

/// Managed `PerformancePreset.Balanced`.
const BALANCED: i32 = 1;

/// Managed's profile scope for a Stop on a preset projection: Balanced
/// (`current.ConfirmedState?.Performance == PerformancePreset.Balanced`,
/// `ServiceControlRuntime.FanStop.cs` 180 and 185).
fn balanced(preset: Option<i32>) -> bool {
    preset == Some(BALANCED)
}

/// The same scope on a pair the entry reading read under the gate. The
/// entry job queries the adapter only for a pair this admits.
pub(super) fn profile_in_scope(performance: ObservedPerformance) -> bool {
    balanced(performance.projection().0)
}

/// Managed's entry `FanStopAdmission` (`ServiceControlRuntime.FanStop.cs`
/// 190-197) from what a Stop request found: the device, the profile and the
/// supply come from the reading under the gate alone, so nothing the status
/// observed before it can admit a Stop. No reading leaves the device
/// unverified.
fn entry_admission(
    reading: Option<EntryReading>,
    captured: bool,
    system_active: bool,
    transaction_resolved: bool,
) -> Admission {
    let supply = reading.and_then(|reading| reading.supply);
    Admission {
        exact_device_verified: reading.is_some(),
        controllers_absent: captured,
        power_known: supply.is_some_and(|supply| supply != power::EXTERNAL_UNKNOWN),
        session_admitted: captured,
        system_active,
        profile_in_scope: reading.is_some_and(|reading| profile_in_scope(reading.performance)),
        power_in_scope: supply == Some(power::USB_C),
        temperature_safe: true,
        ownership_confirmed: false,
        transaction_resolved,
        observed_power: supply,
    }
}

/// Managed's history text (`PublishFanStopOutcome`, 359-377).
const CONFIRMED_BEFORE_CLEANUP: &str =
    "Stop was independently confirmed before subsequent cleanup or cancellation.";
/// Managed's status message while a Stop is kept across a boundary to a
/// known lower supply (`HandleGuardianPowerBoundaryAsync`, 90-95).
pub(in super::super::super) const DEFERRED: &str = "The guardian retains Stop while verifying its owned state on the lower-power source; destination profile application is deferred.";

/// What the heartbeat pump reads (`fan_stop_client::Continuation`): the
/// admission the runtime last published and when, and the conditions that
/// end a Stop at once.
pub(in super::super::super) struct Continuity {
    published: Mutex<Option<(Admission, std::time::Instant)>>,
    ended: Box<dyn Fn() -> bool + Send + Sync>,
    stale: Duration,
}

impl Continuity {
    /// `ended` is read on the pump's thread: whether the Service is
    /// stopping or the low-power gate is set (managed `fanStopShutdownStarted`,
    /// `thermalConvergenceShutdown` and `lowPowerGate.IsActive`).
    pub(in super::super::super) fn new(ended: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self::with_stale(ended, CONTINUATION_STALE)
    }

    fn with_stale(ended: impl Fn() -> bool + Send + Sync + 'static, stale: Duration) -> Self {
        Self {
            published: Mutex::new(None),
            ended: Box::new(ended),
            stale,
        }
    }

    fn publish(&self, admission: Option<Admission>) {
        if let Ok(mut published) = self.published.lock() {
            *published = admission.map(|admission| (admission, std::time::Instant::now()));
        }
    }

    fn ended(&self) -> bool {
        (self.ended)()
    }
}

impl Continuation for Continuity {
    fn admission(&self) -> Option<Admission> {
        if self.ended() {
            return None;
        }
        let (admission, at) = (*self.published.lock().ok()?)?;
        (at.elapsed() < self.stale).then_some(admission)
    }
}

/// The mailbox reader as the guardian's hardware delegate.
struct ReaderDelegate(ReadSource);

/// The delegation with the Stop wait hint it extends (`scm_host`).
struct Delegated(#[allow(dead_code)] crate::installed::readiness::fan_stop_startup::Delegation);

impl Drop for Delegated {
    fn drop(&mut self) {
        crate::scm_host::fan_stop_delegated(false);
    }
}

impl Delegate for ReaderDelegate {
    fn acquire(&self) -> Pin<Box<dyn Future<Output = Result<Lease, AcquireError>> + '_>> {
        Box::pin(async move {
            match self.0.delegate_fan_stop().await {
                Ok(delegation) => {
                    crate::scm_host::fan_stop_delegated(true);
                    Ok(Lease::new(Delegated(delegation)))
                }
                Err(Undelegated::Clean) => Err(AcquireError::Refused),
                Err(Undelegated::InDoubt(error)) => Err(AcquireError::Ambiguous(error)),
            }
        })
    }
}

/// A composition without an authenticated reader has no hardware to
/// delegate: every Stop is refused before dispatch.
struct NoDelegate;

impl Delegate for NoDelegate {
    fn acquire(&self) -> Pin<Box<dyn Future<Output = Result<Lease, AcquireError>> + '_>> {
        Box::pin(async { Err(AcquireError::Refused) })
    }
}

/// A fresh operation identity (managed `Guid.NewGuid`). `CoCreateGuid` draws
/// from the system RNG; should it fail, the empty identity is returned, and
/// the backend then starts nothing.
#[allow(unsafe_code)]
#[cfg_attr(test, allow(dead_code))] // Only the native composition draws one.
pub(in super::super::super) fn new_operation() -> OperationId {
    use windows_sys::{Win32::System::Com::CoCreateGuid, core::GUID};
    let mut id = GUID::from_u128(0);
    // SAFETY: CoCreateGuid writes into an owned GUID-sized allocation.
    if unsafe { CoCreateGuid(&mut id) } < 0 {
        return OperationId::EMPTY;
    }
    let [a, b, c, d, e, f, g, h] = id.data4;
    OperationId::parse(&format!(
        "{:08x}-{:04x}-{:04x}-{a:02x}{b:02x}-{c:02x}{d:02x}{e:02x}{f:02x}{g:02x}{h:02x}",
        id.data1, id.data2, id.data3
    ))
    .unwrap_or(OperationId::EMPTY)
}

/// What a lifecycle boundary does with an owned Stop.
#[cfg_attr(not(feature = "service-profile-triggers-v1"), allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super) enum Boundary {
    /// Nothing is owned, or recovery already blocks the destination.
    None,
    /// The owner keeps Stop and verifies it; the destination profile waits.
    Deferred,
    /// The owner must return to Auto before the destination profile.
    Release,
}

/// Managed `HandleGuardianPowerBoundaryAsync`'s decision for a boundary to
/// `source` from `current`, both managed `PowerSource` wire values: an
/// unclassified external supply is left to the owner, which alone may query
/// the adapter while it holds the hardware; a known supply that is not
/// stronger keeps the Stop; a stronger one, or any boundary while recovery
/// is required, takes the release path.
#[cfg_attr(not(feature = "service-profile-triggers-v1"), allow(dead_code))]
pub(in super::super) fn power_boundary(
    blocks_thermal_writes: bool,
    requires_recovery: bool,
    source: i32,
    current: i32,
) -> Boundary {
    if !blocks_thermal_writes {
        return Boundary::None;
    }
    if requires_recovery {
        return Boundary::Release;
    }
    if source == power::EXTERNAL_UNKNOWN {
        return Boundary::Deferred;
    }
    let (to, from) = (power::strength(source), power::strength(current));
    if to != 0 && from != 0 && to <= from {
        Boundary::Deferred
    } else {
        Boundary::Release
    }
}

/// What a maintenance pass leaves to publish.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in super::super::super) struct Maintained {
    /// The controller's published status, or the automatic Stop state
    /// its projection carries, changed.
    pub(in super::super::super) changed: bool,
    /// A status message the pass owes (managed `PublishIfChanged` with a
    /// `Message`).
    pub(in super::super::super) message: Option<&'static str>,
    /// The pass owes one read of the device for the `canStop` supply
    /// (`Runtime::refreshes_fan_stop_supply`), on the read lane inside
    /// `fan_stop_supply::scope_fan_stop_supply`.
    pub(in super::super::super) observe: bool,
}

/// The guardian controller as the Service runtime holds it.
pub(in super::super::super) struct Service {
    guardian: Guardian,
    hold: Startup,
    continuity: std::sync::Arc<Continuity>,
    /// The pair whose request started the current operation: its capture is
    /// the owned admission's session.
    owner: RefCell<Option<(String, u32)>>,
    /// Managed `synchronizedFanStopGeneration`.
    synchronized_generation: Cell<u64>,
    /// Managed `recordedFanStopState` and `recordedFanStopMessage`.
    recorded: RefCell<(i32, Option<String>)>,
    /// Managed `guardianDeferredPowerTransition`.
    deferred_power: Cell<bool>,
    /// A deferral whose status message the next maintenance pass publishes.
    deferral_owed: Cell<bool>,
    /// The adapter class `canStop` projects, which the reader's observation
    /// job reads while a Stop could be admitted (`stop_possible`); `None`
    /// without a reader.
    supply: Option<Rc<Supply>>,
    /// The automatic Stop monitor's own state (`automatic::Monitor`).
    #[cfg(feature = "service-fan-stop-automatic-v1")]
    monitor: automatic::Monitor,
}

impl Service {
    /// Composes the controller over `client` with `reader` as its hardware
    /// delegate. The client's startup disposition becomes the shared
    /// handle's, so the fence every writer reads is the one the client read
    /// from its store. `None`, before anything is published or scheduled,
    /// when another controller already drives `reader`: its startup handle
    /// and supply query belong to that one. `observe_supply` takes each
    /// adapter class the reader's supply query keeps.
    pub(in super::super::super) fn new(
        client: std::sync::Arc<dyn GuardianClient>,
        reader: Option<&ReadSource>,
        hold: Startup,
        continuity: std::sync::Arc<Continuity>,
        new_operation: impl Fn() -> OperationId + 'static,
        observe_supply: impl Fn(i32) + 'static,
    ) -> Option<Rc<Self>> {
        use openblade_windows_host::fan_stop_client::StartupDisposition;
        let supply = reader.map(ReadSource::fan_stop_supply);
        if supply.as_deref().is_some_and(Supply::scheduled) {
            return None;
        }
        if client.startup_disposition() != StartupDisposition::Clear {
            hold.set(client.startup_disposition());
        }
        let delegate: Rc<dyn Delegate> = match reader {
            Some(reader) => Rc::new(ReaderDelegate(reader.clone())),
            None => Rc::new(NoDelegate),
        };
        let changes = Backend::new(client, new_operation);
        let service = Rc::new(Self {
            guardian: Guardian::new(changes, delegate, hold.clone()),
            hold,
            continuity,
            owner: RefCell::default(),
            synchronized_generation: Cell::new(0),
            recorded: RefCell::new((state::INACTIVE, None)),
            deferred_power: Cell::new(false),
            deferral_owed: Cell::new(false),
            supply,
            #[cfg(feature = "service-fan-stop-automatic-v1")]
            monitor: automatic::Monitor::default(),
        });
        // The reader asks for the adapter only while this controller could
        // run a Stop, and only for a pair in its scope.
        let scheduled = service.supply.as_ref().is_none_or(|supply| {
            let weak = Rc::downgrade(&service);
            supply.schedule(Schedule {
                admits: Box::new(move || weak.upgrade().is_some_and(|s| s.stop_possible())),
                in_scope: profile_in_scope,
                observe: Box::new(observe_supply),
            })
        });
        scheduled.then_some(service)
    }

    /// Whether this controller could run a Stop now, whatever the pair and
    /// its supply: Fan Stop evidence, an available backend, nothing owned
    /// or blocking ordinary writes, and the Service not ending.
    fn stop_possible(&self) -> bool {
        self.hold.evident() && self.stop_unowned()
    }

    /// `stop_possible` apart from the evidence.
    fn stop_unowned(&self) -> bool {
        let view = self.guardian.view();
        view.backend_available && !view.blocks_ordinary_thermal_writes() && !self.continuity.ended()
    }

    /// The supply `canStop` projects a Stop on: battery when Windows says
    /// so, and otherwise the class the reader's observation job last read
    /// from the adapter, while it is fresh and Windows power is still at
    /// that reading's generation (`fan_stop_supply`). A projection queries
    /// no device; the Stop request itself reads the device afresh
    /// (`Request::admission`).
    fn fresh_supply(&self, fresh: &dyn Fresh) -> Option<i32> {
        if fresh.on_battery()? {
            return Some(power::BATTERY);
        }
        self.kept_class(fresh)
    }

    /// The adapter class the reader kept, while it is fresh and Windows
    /// power is still at that reading's generation: evidence that an
    /// observation of the exact device read a pair in the Stop's scope
    /// (`fan_stop_supply`).
    fn kept_class(&self, fresh: &dyn Fresh) -> Option<i32> {
        self.supply
            .as_ref()?
            .class(fresh.power_generation()?, tokio::time::Instant::now())
    }

    pub(super) fn view(&self) -> View {
        self.guardian.view()
    }

    /// The controller's status over `value`, as every publication carries
    /// it (`Startup::project`).
    pub(super) fn project(&self, value: Snapshot) -> Snapshot {
        self.hold.project(value)
    }

    /// The client's change count, which wakes the maintenance pass.
    pub(in super::super::super) fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.guardian.changes()
    }

    /// Publishes what the pump reads for the owned operation, or nothing
    /// while the hardware is not delegated: managed's continuation is active
    /// only then. `captured` is the owner pair's capture verdict, taken only
    /// when an admission is published.
    fn publish_continuity(&self, captured: impl FnOnce() -> bool) {
        let admission = self
            .hold
            .delegated()
            .then(|| owned_admission(self, captured()));
        self.continuity.publish(admission);
    }

    /// Managed `PublishFanStopOutcome`: the history of a confirmed Stop and
    /// of each transition, and the status for the projection. True when the
    /// published status changed.
    fn publish_outcome(&self, record: &dyn Fn(&str, &str)) -> bool {
        let view = self.guardian.view();
        if self.synchronized_generation.get() != view.confirmed_stop_generation {
            self.synchronized_generation
                .set(view.confirmed_stop_generation);
            if !view.owns_stop {
                *self.recorded.borrow_mut() =
                    (state::STOPPED, Some(CONFIRMED_BEFORE_CLEANUP.into()));
                record(
                    "Applied",
                    &format!("Fan Stop/Auto Stopped: {CONFIRMED_BEFORE_CLEANUP}"),
                );
            }
        }
        // Managed `RecordFanStopTransition` over `GetStatus(true)`.
        let current = &view.published;
        let recorded = (current.state, current.message.clone());
        if matches!(
            current.state,
            state::STOPPED
                | state::AUTOMATIC
                | state::RECOVERY_REQUIRED
                | state::STARTING
                | state::RETURNING_TO_AUTOMATIC
        ) && *self.recorded.borrow() != recorded
        {
            record(
                if current.state == state::RECOVERY_REQUIRED {
                    "Blocked"
                } else {
                    "Applied"
                },
                &format!(
                    "Fan Stop/Auto {}: {}",
                    state_name(current.state),
                    current.message.as_deref().unwrap_or_default()
                ),
            );
            *self.recorded.borrow_mut() = recorded;
        }
        self.guardian.publish()
    }
}

/// Managed `FanStopState`'s member names, as its history interpolates them.
fn state_name(value: i32) -> &'static str {
    match value {
        state::INACTIVE => "Inactive",
        state::STOPPED => "Stopped",
        state::AUTOMATIC => "Automatic",
        state::RECOVERY_REQUIRED => "RecoveryRequired",
        state::STARTING => "Starting",
        state::RETURNING_TO_AUTOMATIC => "ReturningToAutomatic",
        _ => "Unavailable",
    }
}

fn outcome(reply: Reply) -> Outcome {
    Outcome {
        status: match reply.verdict {
            Verdict::Stored => 0,
            Verdict::Applied => 1,
            Verdict::Blocked => 2,
        },
        message: reply.message,
    }
}

/// A pair's write capture: its store, and the fresh admission it was
/// taken under.
type PairCapture = (Arc<Storage>, Arc<dyn Fresh>);

/// One pair's request capture, reused for [`CAPTURE_REUSE`].
struct Captured<'a> {
    runtime: &'a Runtime,
    reader: &'a ReadSource,
    pair: Option<(&'a str, u32)>,
    /// An Automatic request reads no saved setting, so a refused saved
    /// configuration never keeps it from handing an owned Stop back.
    automatic: bool,
    last: Cell<Option<(Instant, bool)>>,
}

impl<'a> Captured<'a> {
    fn new(runtime: &'a Runtime, reader: &'a ReadSource, pair: Option<(&'a str, u32)>) -> Self {
        Self {
            runtime,
            reader,
            pair,
            automatic: false,
            last: Cell::new(None),
        }
    }

    /// Whether the pair's write capture and its fresh admission hold now:
    /// the console session and its user, no competing controller, a known
    /// AC state and a lifecycle epoch outside low power.
    fn admitted(&self) -> bool {
        if let Some((at, admitted)) = self.last.get()
            && Instant::now().duration_since(at) < CAPTURE_REUSE
        {
            return admitted;
        }
        self.capture().is_ok_and(|captured| captured.is_some())
    }

    /// The pair's write capture, taken afresh, when its fresh admission
    /// authorizes now; the verdict answers `admitted` for
    /// [`CAPTURE_REUSE`]. Only fatal admission evidence is an error.
    fn capture(&self) -> io::Result<Option<PairCapture>> {
        let now = Instant::now();
        let take = if self.automatic {
            Runtime::capture_status
        } else {
            Runtime::capture
        };
        let captured = match self.pair {
            Some((sid, session)) => match take(self.runtime, sid, session, self.reader.custody()) {
                Ok((storage, fresh)) => fresh.authorize().is_some().then_some((storage, fresh)),
                Err(error) if is_fatal_admission(&error) => {
                    self.last.set(Some((now, false)));
                    return Err(error);
                }
                Err(_) => None,
            },
            None => None,
        };
        self.last.set(Some((now, captured.is_some())));
        Ok(captured)
    }
}

/// A mode request's context: this caller's capture over the status the
/// request just observed.
struct Request<'a> {
    service: &'a Service,
    captured: Captured<'a>,
    /// The capture the request took as it entered: its store, and the
    /// fresh admission its entry reading runs under.
    entry: Option<PairCapture>,
    status: &'a Snapshot,
    /// The request's deadline, which bounds the entry reading.
    deadline: Instant,
}

impl Request<'_> {
    fn ended(&self) -> bool {
        self.service.continuity.ended()
    }
}

impl Context for Request<'_> {
    fn has_evidence(&self) -> bool {
        self.service.hold.evident()
    }

    /// Managed `ReadFanStopServiceAdmissionAsync` before delegation, under
    /// this caller's capture (`Runtime::fan_stop_entry_admission`).
    fn admission(&self) -> Pin<Box<dyn Future<Output = io::Result<Admission>> + '_>> {
        Box::pin(async move {
            let captured = self.captured.admitted();
            self.captured
                .runtime
                .fan_stop_entry_admission(
                    self.service,
                    self.captured.reader,
                    captured,
                    self.entry.as_ref(),
                    self.status,
                    self.deadline,
                )
                .await
        })
    }

    fn command_admitted(&self) -> bool {
        self.captured.admitted()
    }

    fn request_admitted(&self) -> bool {
        self.captured.admitted()
    }

    fn stop_entry_admitted(&self) -> bool {
        self.captured.admitted() && !self.ended()
    }

    fn continuation_admitted(&self) -> bool {
        self.captured.admitted() && !self.ended()
    }

    fn normal_fan_control(&self) -> Option<serde_json::Value> {
        self.status.desired_fan_control()
    }

    fn leased(&self) {
        self.service.publish_continuity(|| self.captured.admitted());
    }
}

/// The owned operation's context between requests: the capture of the pair
/// that started it.
struct Owned<'a> {
    service: &'a Service,
    captured: Captured<'a>,
}

/// Managed `ReadFanStopContinuationAdmission` and the delegated branch of
/// `ReadFanStopServiceAdmissionAsync`, where `captured` is whether the
/// owner pair's write capture still holds.
fn owned_admission(service: &Service, captured: bool) -> Admission {
    let delegated = service.hold.delegated();
    let recovery = service.hold.fenced();
    Admission {
        exact_device_verified: service.hold.evident(),
        controllers_absent: captured,
        power_known: true,
        session_admitted: captured,
        system_active: captured && delegated && !recovery && !service.continuity.ended(),
        profile_in_scope: true,
        power_in_scope: true,
        temperature_safe: true,
        ownership_confirmed: delegated && !recovery,
        transaction_resolved: !recovery,
        observed_power: None,
    }
}

impl Owned<'_> {
    fn owned_admission(&self) -> Admission {
        owned_admission(self.service, self.captured.admitted())
    }
}

impl Context for Owned<'_> {
    fn has_evidence(&self) -> bool {
        self.service.hold.evident()
    }

    fn admission(&self) -> Pin<Box<dyn Future<Output = io::Result<Admission>> + '_>> {
        Box::pin(std::future::ready(Ok(self.owned_admission())))
    }

    fn command_admitted(&self) -> bool {
        self.captured.admitted()
    }

    fn request_admitted(&self) -> bool {
        true
    }

    fn stop_entry_admitted(&self) -> bool {
        false
    }

    fn continuation_admitted(&self) -> bool {
        self.owned_admission().system_active
    }

    fn normal_fan_control(&self) -> Option<serde_json::Value> {
        None
    }
}

impl Runtime {
    /// Whether no lighting write is left unconfirmed; true in a composition
    /// without lighting.
    fn lighting_resolved(&self) -> bool {
        #[cfg(feature = "service-lighting-v1")]
        if self.lighting_doubt_latched() {
            return false;
        }
        true
    }

    /// Managed `!pendingWriteConfirmations.HasPending` and its recovery
    /// check (`ServiceControlRuntime.FanStop.cs` 194-196): nothing fenced,
    /// no lighting write left unconfirmed (`ServiceControlRuntime.cs`
    /// 15389-15400, the latched lighting doubt here), the reader settled
    /// with no one-shot control pause, and no write of the pair's `storage`
    /// pending.
    fn fan_stop_transaction_resolved(
        &self,
        service: &Service,
        reader: &ReadSource,
        storage: Option<&Storage>,
    ) -> bool {
        !service.hold.fenced()
            && self.lighting_resolved()
            && reader.settled()
            && reader.one_shot_control_pause().is_none()
            && !storage.is_some_and(Storage::pending)
    }

    /// Managed `ReadFanStopServiceAdmissionAsync` before delegation, for a
    /// Stop request and for the automatic monitor at Due alike: the pair and
    /// the supply read under the gate (`Runtime::fan_stop_entry`), so a
    /// preset another connection's write changed while the caller waited is
    /// judged as the device now reports it (`entry_admission`). `captured`
    /// is whether the pair's capture `entry` authorizes now.
    ///
    /// The device is read only on Windows AC, once the status verified it
    /// and every condition that needs no reading holds, so an entry those
    /// refuse sends nothing; managed reads first, and refuses with the same
    /// reply. A status with no preset, and no kept supply class beside it,
    /// refuses unread, where managed reads a verified device whatever its
    /// preset (a deviation the guide records). The transaction is judged
    /// before the read, so a read that fails refuses the entry without
    /// fencing it, with managed's reply to a read that throws.
    ///
    /// The supply the reading classified reaches automatic Stop's power
    /// boundary before this returns, as managed's classification raises it
    /// where it is read (`ChangePowerSourceCore`), so a stronger adapter
    /// found at entry pauses an armed eligibility.
    async fn fan_stop_entry_admission(
        &self,
        service: &Service,
        reader: &ReadSource,
        captured: bool,
        entry: Option<&PairCapture>,
        status: &Snapshot,
        deadline: Instant,
    ) -> io::Result<Admission> {
        // Only a read of the exact verified device leaves a confirmed
        // preset, and the status drops it when that read expires; a kept
        // supply class is the same evidence, which outlives it as the
        // `canStop` it projects does (`fan_stop_can_stop`).
        let kept = || entry.is_some_and(|(_, fresh)| service.kept_class(fresh.as_ref()).is_some());
        let verified = (status.confirmed_preset().is_some() || kept()) && service.hold.evident();
        let system_active = captured && !service.continuity.ended();
        let transaction_resolved = self.fan_stop_transaction_resolved(
            service,
            reader,
            entry.map(|(storage, _)| &**storage),
        );
        let reading = match entry {
            // Windows battery or unknown power refuses the Stop whatever the
            // device reads.
            Some((_, fresh))
                if verified
                    && system_active
                    && transaction_resolved
                    && fresh.on_battery() == Some(false) =>
            {
                self.fan_stop_entry(reader, fresh.clone(), deadline).await?
            }
            _ => None,
        };
        if let Some(supply) = reading.and_then(|reading| reading.supply) {
            self.fan_stop.borrow_mut().observe_supply(supply);
        }
        Ok(entry_admission(
            reading,
            captured,
            system_active,
            transaction_resolved,
        ))
    }

    /// Managed's reply while its guardian blocks ordinary hardware
    /// (`Startup::pause`), for a writer that holds no reader.
    #[cfg_attr(not(feature = "service-brightness-hid-usage-v1"), allow(dead_code))]
    pub(in super::super) fn fan_stop_pause(&self) -> Option<String> {
        self.fan_stop_service()?.hold.pause()
    }

    /// Managed `BlocksOrdinaryHardware`, for a writer that holds no reader.
    #[cfg_attr(not(feature = "service-lighting-v1"), allow(dead_code))]
    pub(in super::super) fn fan_stop_blocks_hardware(&self) -> bool {
        self.fan_stop_service()
            .is_some_and(|service| service.hold.blocks())
    }

    /// Managed `MaintainFanCurveAsync`'s Fan Stop precondition: no curve
    /// step runs while Fan Stop owns the fans, holds them Automatic, blocks
    /// ordinary thermal writes or needs recovery. A step's own fan write
    /// would release an owned Stop first (`release_fan_stop_for_write`).
    #[cfg(feature = "service-fan-curve-v1")]
    pub(in super::super) fn fan_stop_holds_fans(&self) -> bool {
        self.fan_stop_service().is_some_and(|service| {
            let view = service.guardian.observe();
            view.requires_recovery || view.holds_automatic || view.blocks_ordinary_thermal_writes()
        })
    }

    /// The guardian controller, when this composition has one.
    pub(in super::super::super) fn fan_stop_service(&self) -> Option<&Rc<Service>> {
        self.fan_stop_guardian.get()
    }

    /// Composes the guardian controller over `client`; false, composing
    /// nothing, when one is already composed here or drives the reader.
    pub(in super::super::super) fn compose_fan_stop(
        &self,
        client: std::sync::Arc<dyn GuardianClient>,
        mailbox: &MailboxSource,
        continuity: std::sync::Arc<Continuity>,
        new_operation: impl Fn() -> OperationId + 'static,
    ) -> bool {
        // A second composition builds nothing. Over a reader `Service::new`
        // refuses as well, since the reader's supply is already scheduled.
        if self.fan_stop_guardian.get().is_some() {
            return false;
        }
        let reader = match mailbox {
            MailboxSource::Reader(reader) => Some(reader),
            _ => None,
        };
        // Each class the reader keeps reaches the power boundary with the
        // write steps' own readings (`Automation::readings`).
        let readings = self.fan_stop.borrow().readings.clone();
        Service::new(
            client,
            reader,
            mailbox.fan_stop_startup(),
            continuity,
            new_operation,
            move |class| readings.push(class),
        )
        .is_some_and(|service| self.fan_stop_guardian.set(service).is_ok())
    }

    /// Managed's automatic Stop power boundary for what this pass sees:
    /// every 07/8C class a write step or the reader's supply query read
    /// since the last pass, in order, then Windows battery. Windows AC with
    /// no new class feeds nothing, so the last known class stays the
    /// baseline. True when the published automation state changed.
    fn observe_fan_stop_power(&self, service: &Service) -> bool {
        let mut automation = self.fan_stop.borrow_mut();
        let mut changed = automation.observe_readings();
        let windows_battery = service
            .supply
            .as_ref()
            .and_then(|supply| supply.on_battery());
        if windows_battery == Some(true) {
            changed |= automation.observe_power(power::BATTERY);
        }
        changed
    }

    /// Managed `ObserveAutomaticFanStopCompletion` for the operation the
    /// guardian last reported, which the caller holds the operation gate
    /// for: a pass after it reconciled the owner, or a Fan Stop request
    /// before it arms. True when the published automation state changed.
    pub(super) fn observe_fan_stop_completion(&self, service: &Service) -> bool {
        service.guardian.view().has_operation
            && self
                .fan_stop
                .borrow_mut()
                .observe_completion(&service.guardian.snapshot())
    }

    /// `MaintainAutomaticFanStopAsync`'s recovery pause. True when the
    /// published automation state changed.
    fn pause_fan_stop_for_recovery(&self, service: &Service) -> bool {
        service.guardian.view().requires_recovery
            && self.fan_stop_boundary(eligibility::Boundary::Safety)
    }

    fn record_fan_stop(&self, status: &str, summary: &str) {
        #[cfg(feature = "service-diagnostics-export-v1")]
        self.diagnostic_history.record_summary(status, summary);
        #[cfg(not(feature = "service-diagnostics-export-v1"))]
        let _ = (status, summary);
    }

    /// Managed `PublishFanStopOutcome`; true when the published status
    /// changed and the caller owes a publication.
    fn publish_fan_stop(&self, service: &Service) -> bool {
        service.publish_outcome(&|status, summary| self.record_fan_stop(status, summary))
    }

    /// Managed `SetFanStopModeAsync` under the operation gate, after the
    /// session check. A dropped request leaves the outcome to the next
    /// maintenance pass. `deadline` is the request's, which bounds the
    /// entry reading; the owner's confirmation has its own budget.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn fan_stop_mode(
        &self,
        service: &Rc<Service>,
        mailbox: &MailboxSource,
        caller: &Caller,
        sid: &str,
        stop: bool,
        status: &Snapshot,
        deadline: Instant,
    ) -> io::Result<Outcome> {
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(Outcome::blocked(
                "Authenticated thermal custody is unavailable.",
            ));
        };
        reader.custody().verify_integrity()?;
        let entry = match self.capture_request(sid, caller.session, reader.custody()) {
            Ok(captured) => Some(captured),
            Err(error) if is_fatal_admission(&error) => return Err(error),
            // An Automatic request still hands an owned Stop back.
            Err(error) if stop && is_configuration_refused(&error) => {
                self.publish_refusal(reader, (sid, caller.session), &error);
                return Ok(Outcome::blocked(QUARANTINE_BLOCKED));
            }
            Err(error) => {
                #[cfg(feature = "service-profile-triggers-v1")]
                if is_competing_controller(&error) {
                    self.drop_for_controller(sid, caller.session, &error);
                }
                let _ = error;
                None
            }
        };
        // This pair's projection is retained, so the status the reply
        // publishes carries its settings and its next Stop, as a stored Fan
        // Stop request's does (`fan_stop_storage`).
        if entry.is_some() {
            reader.retain_policy(self.thermal_policy(
                sid.to_owned(),
                caller.session,
                reader.custody(),
            ));
        }
        // Stop is transient control intent: the saved fan profile is not
        // changed, and the thermal policy is the caller's saved settings.
        if stop
            && !service.view().blocks_ordinary_thermal_writes()
            && let Some((storage, _)) = &entry
        {
            // The store admits only well-formed settings, and nothing runs
            // under another policy here; managed throws for either.
            if !service
                .guardian
                .configure_settings(storage.fan_stop_settings()?)
            {
                return Ok(Outcome::blocked("Invalid Fan Stop settings."));
            }
            *service.owner.borrow_mut() = Some((sid.to_owned(), caller.session));
        }
        let context = Request {
            service,
            captured: Captured {
                automatic: !stop,
                ..Captured::new(self, reader, Some((sid, caller.session)))
            },
            entry,
            status,
            deadline,
        };
        let reply = service.guardian.set_mode(stop, &context).await;
        service.publish_continuity(|| context.captured.admitted());
        self.publish_fan_stop(service);
        // Fatal evidence the entry reading found ends the request,
        // as every writer's does.
        verify_retained_failure(&self.fatal)?;
        Ok(outcome(reply))
    }

    /// Managed `ReleaseFanStopCoreAsync`: a mode boundary for automatic
    /// Stop, then the owned handback, forced. The caller holds the
    /// operation gate. `None` without an operation.
    async fn release_fan_stop_core(
        &self,
        service: &Service,
        reader: &ReadSource,
        budget: Duration,
    ) -> Option<Reply> {
        self.fan_stop_boundary(eligibility::Boundary::Mode);
        self.hand_back_fan_stop(service, reader, budget).await
    }

    /// The owned handback, forced (managed `ReconcileAsync(true)` and
    /// `SetModeAsync(Automatic)` alike). The caller holds the operation
    /// gate. `None` without an operation.
    async fn hand_back_fan_stop(
        &self,
        service: &Service,
        reader: &ReadSource,
        budget: Duration,
    ) -> Option<Reply> {
        let owner = service.owner.borrow().clone();
        let owned = Owned {
            service,
            captured: Captured::new(
                self,
                reader,
                owner
                    .as_ref()
                    .map(|(sid, session)| (sid.as_str(), *session)),
            ),
        };
        let reply = service.guardian.reconcile(true, &owned, budget).await;
        service.publish_continuity(|| owned.captured.admitted());
        self.publish_fan_stop(service);
        reply
    }

    /// Managed's release before a Performance or Fans write
    /// (`ServiceControlRuntime.cs:6909-6920, 15159-15175, 16861-16869`):
    /// recovery refuses the write with its status message, and an owned Stop
    /// returns to Auto first. `Some` is the reply that ends the write. The
    /// wait is the handback's own budget or what the write's deadline
    /// leaves for its reply, whichever is shorter.
    pub(in super::super) async fn release_fan_stop_for_write(
        &self,
        reader: &ReadSource,
        deadline: Instant,
    ) -> Option<Outcome> {
        let service = self.fan_stop_service()?;
        let view = service.guardian.observe();
        if view.requires_recovery {
            return Some(Outcome::blocked(view.published.message.unwrap_or_default()));
        }
        if view.blocks_ordinary_thermal_writes() {
            let release = self
                .release_fan_stop_core(service, reader, write_budget(deadline))
                .await;
            if let Some(release) = release
                && !release.is_applied()
            {
                return Some(outcome(release));
            }
        }
        service.guardian.retire_automatic_observation();
        self.publish_fan_stop(service);
        None
    }

    /// Managed `SetFanStopSettingsAsync`'s handback before a different
    /// thermal policy is saved (`ServiceControlRuntime.FanStopAutomation.cs`
    /// 96-109): an owned Stop returns to Auto first, within what the
    /// request's deadline leaves for its reply, as a write's does; a
    /// handback that does not apply is the reply, and so is a session the
    /// caller no longer holds once it has. `None` lets the save proceed.
    /// Managed hands back through the controller's own Auto here, not its
    /// release, so no mode boundary is raised.
    pub(super) async fn release_fan_stop_for_settings(
        &self,
        mailbox: &MailboxSource,
        sid: &str,
        session: u32,
        deadline: Instant,
    ) -> io::Result<Option<Outcome>> {
        let (Some(service), MailboxSource::Reader(reader)) = (self.fan_stop_service(), mailbox)
        else {
            return Ok(None);
        };
        if !service.guardian.observe().blocks_ordinary_thermal_writes() {
            return Ok(None);
        }
        if let Some(release) = self
            .hand_back_fan_stop(service, reader, write_budget(deadline))
            .await
            && !release.is_applied()
        {
            return Ok(Some(outcome(release)));
        }
        // The handback waited for the owner, so the session is asked again
        // with the capture every native writer takes.
        match self.capture_intent(sid, session, reader.custody()) {
            Ok(_) => Ok(None),
            Err(error) if is_fatal_admission(&error) => Err(error),
            Err(_) => Ok(Some(Outcome::blocked(super::SETTINGS_SESSION))),
        }
    }

    /// Managed `ReleaseFanStopForLifecycleAsync`: the owned handback at
    /// Service stop or a low-power boundary, within `budget`, which starts
    /// here and inherits nothing from the keyboard's. `None` when nothing
    /// blocks the thermal writers.
    pub(in super::super::super) async fn release_fan_stop_for_lifecycle(
        &self,
        mailbox: &MailboxSource,
        budget: Duration,
    ) -> Option<Outcome> {
        // Managed pauses an armed automatic Stop at the boundary whether or
        // not anything is owned (`ReleaseFanStopForLifecycleAsync`, 397).
        self.fan_stop_boundary(eligibility::Boundary::Session);
        let service = self.fan_stop_service()?;
        let MailboxSource::Reader(reader) = mailbox else {
            return None;
        };
        if !service.guardian.observe().blocks_ordinary_thermal_writes() {
            return None;
        }
        let expiry = Instant::now() + budget;
        let expired = || Outcome::blocked(super::controller::CLEANUP_EXPIRED);
        let Ok(_serial) = tokio::time::timeout_at(expiry, self.gate.lock()).await else {
            // The gate's holder could not be waited out: the Auto is still
            // latched, and the owner hands back by itself.
            service.guardian.abandon();
            self.publish_fan_stop(service);
            return Some(expired());
        };
        let remaining = expiry.saturating_duration_since(Instant::now());
        Some(
            self.release_fan_stop_core(service, reader, remaining)
                .await
                .map_or_else(
                    || Outcome {
                        status: 0,
                        message: "No fan-stop ownership requires handback.".into(),
                    },
                    outcome,
                ),
        )
    }

    /// Service stop (managed `PrepareOwnedFanStopShutdownAsync`'s fan phase,
    /// then `Dispose`): an owned Stop returns to Auto within
    /// [`AUTOMATIC_CLEANUP_BUDGET`], and the client is closed and its run
    /// waited for within the same budget, so a completed handback is
    /// archived before the process ends.
    pub(in super::super::super) async fn stop_fan_stop(&self, mailbox: &MailboxSource) {
        let Some(service) = self.fan_stop_service() else {
            return;
        };
        let _ = self
            .release_fan_stop_for_lifecycle(mailbox, AUTOMATIC_CLEANUP_BUDGET)
            .await;
        let budget = if service.guardian.view().has_operation {
            AUTOMATIC_CLEANUP_BUDGET
        } else {
            Duration::ZERO
        };
        self.close_fan_stop(budget).await;
    }

    /// Managed `Dispose`'s guardian half: the client latches Auto and
    /// refuses later starts, and its run is waited for off this thread so
    /// its archive can finish. A timeout releases nothing.
    pub(in super::super::super) async fn close_fan_stop(&self, budget: Duration) {
        let Some(service) = self.fan_stop_service() else {
            return;
        };
        let client = service.guardian.close();
        let _ = tokio::task::spawn_blocking(move || client.wait_closed(budget)).await;
        service.guardian.observe();
        self.publish_fan_stop(service);
    }

    /// Managed `HandleGuardianPowerBoundaryAsync` for a boundary to
    /// `source`: true when the destination profile must wait. The caller
    /// holds the operation gate.
    #[cfg_attr(not(feature = "service-profile-triggers-v1"), allow(dead_code))]
    pub(in super::super::super) async fn fan_stop_power_boundary(
        &self,
        reader: &ReadSource,
        source: i32,
        deadline: Instant,
    ) -> bool {
        let Some(service) = self.fan_stop_service() else {
            return false;
        };
        let view = service.guardian.observe();
        // The owner's own adapter reading is the supply the Stop holds on;
        // before its first one that is the entry's USB-C.
        let current = service
            .guardian
            .snapshot()
            .observed_power
            .filter(|power| *power != power::EXTERNAL_UNKNOWN)
            .unwrap_or(power::USB_C);
        match power_boundary(
            view.blocks_ordinary_thermal_writes(),
            view.requires_recovery,
            source,
            current,
        ) {
            Boundary::None => false,
            Boundary::Deferred => {
                // Managed publishes the deferral as the status message for a
                // known supply; an unclassified one is left to the owner
                // without a message.
                if !service.deferred_power.replace(true) && source != power::EXTERNAL_UNKNOWN {
                    service.deferral_owed.set(true);
                }
                self.publish_fan_stop(service);
                true
            }
            Boundary::Release => !self
                .release_fan_stop_core(service, reader, write_budget(deadline))
                .await
                .is_some_and(|release| release.is_applied()),
        }
    }

    /// Managed `MaintainFanStopAsync(allowAutomaticEntry: false)`: refreshes
    /// the pump's admission, reconciles the owner, raises automatic Stop's
    /// boundaries (`observe_fan_stop_power`, then under the gate
    /// `observe_fan_stop_completion` and the recovery pause), and reports
    /// whether the published status changed. No pass waits for the gate,
    /// where managed's waits while an operation is owned: one that finds it
    /// held publishes the controller's status and leaves the owner and the
    /// completion to the next interval, and a Fan Stop request holding it
    /// observes a release itself before it arms anything
    /// (`Runtime::fan_stop`). A pass that holds the gate also says
    /// whether it owes the `canStop` supply read (`refreshes_fan_stop_supply`).
    pub(in super::super::super) async fn maintain_fan_stop(
        &self,
        mailbox: &MailboxSource,
    ) -> io::Result<Maintained> {
        let idle = Maintained::default();
        let Some(service) = self.fan_stop_service() else {
            return Ok(idle);
        };
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(idle);
        };
        verify_retained_failure(&self.fatal)?;
        // The power boundary needs no gate: managed raises it wherever a
        // supply is classified.
        let automation = self.observe_fan_stop_power(service);
        let idle = Maintained {
            changed: automation,
            ..idle
        };
        // One capture serves the pass: what the pump reads and the owned
        // reconciliation ask the same question within its reuse window. An
        // idle pass takes none.
        let owner = service.owner.borrow().clone();
        let owned = Owned {
            service,
            captured: Captured::new(
                self,
                reader,
                owner
                    .as_ref()
                    .map(|(sid, session)| (sid.as_str(), *session)),
            ),
        };
        // The pump's input is refreshed without the gate: a request holding
        // it for the owner's confirmation must not starve the heartbeat.
        service.publish_continuity(|| owned.captured.admitted());
        // A holder of the gate is a request, a monitor run or a pass; this
        // pass runs again at the next interval. A Stop or Auto it holds the
        // gate through publishes only when it ends, so what the controller
        // shows meanwhile (Starting, Returning) is published here, as
        // managed's status reads its controller live. Nothing is observed
        // without the gate.
        let Ok(_serial) = self.gate.try_lock() else {
            return Ok(Maintained {
                changed: self.publish_fan_stop(service) | automation,
                ..idle
            });
        };
        if service.guardian.observe().blocks_ordinary_thermal_writes() {
            let force = !owned.continuation_admitted();
            service
                .guardian
                .reconcile(force, &owned, AUTOMATIC_CLEANUP_BUDGET)
                .await;
        }
        // Managed observes the completion, then pauses for recovery
        // (`MaintainFanStopAsync`, then `MaintainAutomaticFanStopAsync`).
        let completion = self.observe_fan_stop_completion(service);
        let automation = completion | self.pause_fan_stop_for_recovery(service) | automation;
        if !service.guardian.view().blocks_ordinary_thermal_writes() {
            // The deferred destination profile is the lifecycle debt the
            // paused trigger kept; it runs at its next attempt.
            service.deferred_power.set(false);
            service.deferral_owed.set(false);
        }
        service.publish_continuity(|| owned.captured.admitted());
        Ok(Maintained {
            changed: self.publish_fan_stop(service) | automation,
            message: service.deferral_owed.take().then_some(DEFERRED),
            observe: self.refreshes_fan_stop_supply(service, reader),
        })
    }

    /// Whether this pass reads the device for the `canStop` supply class.
    /// Managed refreshes `CanStop` every second whenever its backend and
    /// evidence exist (`ServiceControlRuntime.FanStop.cs` 258-310); here only
    /// for the console owner's armed automatic Stop
    /// (`automatic_fan_stop_waits`), where a Stop could be admitted, never
    /// while the reader is delegated or fenced, where it observes nothing,
    /// and only once the read is owed: the status's retained thermal read
    /// expires within `REFRESH_LEAD` and the reader would send the query that
    /// early (`Supply::refresh_due`). So it lands before the retained status
    /// expires, about once per interval, and a client's own read, which
    /// renews that retention, defers it. A read owed that the owner's
    /// capture refuses cannot start, and bounds the next one as if it had
    /// (`Supply::bound_refresh`), so that capture is taken once per bound
    /// rather than at every pass.
    fn refreshes_fan_stop_supply(&self, service: &Service, reader: &ReadSource) -> bool {
        let Some(supply) = service.supply.as_deref() else {
            return false;
        };
        let Some((sid, session)) = self.fan_stop.borrow().armed_owner() else {
            return false;
        };
        let now = tokio::time::Instant::now();
        let owed = !reader.fan_stop_blocks()
            && service.stop_possible()
            && reader
                .retained_until()
                .is_none_or(|until| now + REFRESH_LEAD >= until)
            && supply.refresh_due(now);
        if !owed {
            return false;
        }
        let waits = self.automatic_fan_stop_waits(reader, &sid, session);
        if !waits {
            supply.bound_refresh(now);
        }
        waits
    }

    /// Whether automatic Stop waits to enter for the pair `sid` and
    /// `session` that owns its armed eligibility: the pair's write capture
    /// authorizes it now (the console session and its user, no competing
    /// controller, known AC, outside low power), and its saved settings
    /// enable it.
    fn automatic_fan_stop_waits(&self, reader: &ReadSource, sid: &str, session: u32) -> bool {
        self.capture(sid, session, reader.custody())
            .is_ok_and(|(storage, fresh)| {
                fresh.authorize().is_some()
                    && storage
                        .fan_stop_settings()
                        .is_ok_and(|settings| settings.automatic_enabled)
            })
    }

    /// Managed `CanStop` for the caller a status is projected for
    /// (`RefreshAsync`, 116-130): whether this pair's next Stop request
    /// would pass the entry admission, from the projected read, the pair's
    /// store and the reader's fresh adapter class (`Service::fresh_supply`).
    /// The projection runs only for a pair whose capture authorizes a write
    /// now.
    ///
    /// The class is the scope evidence: the reader keeps it only from a
    /// Balanced pair of the exact device, within `MAXIMUM_AGE`, at the same
    /// Windows power generation, and drops it at a pair out of scope, a
    /// write that may change the pair, or a delegation. So a status whose
    /// thermal read expired (`RETENTION_WINDOW`) still projects a Stop; one
    /// that still carries a preset must agree.
    pub(super) fn fan_stop_can_stop(
        &self,
        projected: &Snapshot,
        store: &Storage,
        fresh: &dyn Fresh,
    ) -> bool {
        self.fan_stop_service()
            .is_some_and(|service| service.stop_possible())
            && self.fan_stop_would_stop(projected, store, fresh)
    }

    /// `fan_stop_can_stop` apart from the Fan Stop evidence, which a status
    /// may show clients from its last completed observation
    /// (`Snapshot::with_retained_fan_stop_offer`). It admits nothing.
    pub(super) fn fan_stop_would_stop(
        &self,
        projected: &Snapshot,
        store: &Storage,
        fresh: &dyn Fresh,
    ) -> bool {
        let Some(service) = self.fan_stop_service() else {
            return false;
        };
        service.stop_unowned()
            && !store.refused()
            && !store.pending()
            && projected
                .confirmed_preset()
                .is_none_or(|preset| preset == BALANCED)
            && service.fresh_supply(fresh) == Some(power::USB_C)
    }
}

#[cfg(feature = "service-fan-stop-automatic-v1")]
#[path = "fan_stop_automatic.rs"]
mod automatic;
#[cfg(feature = "service-fan-stop-automatic-v1")]
pub(in super::super::super) use automatic::MONITOR_INTERVAL;
#[cfg(all(test, feature = "service-fan-stop-automatic-v1"))]
pub(in super::super::super) use automatic::{Sample, Temperatures};

#[cfg(test)]
#[path = "fan_stop_service_tests.rs"]
mod tests;
