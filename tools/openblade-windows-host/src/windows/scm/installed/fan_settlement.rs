//! Settling a fan request that stopped between its setters: a suspend, a
//! lock, a power change, a stopped request or a timeout left its row open, so
//! the fans may be manual with no owner and every later write is refused.
//!
//! The Service looks at the fans (`Reader::settle_fans`: getters only, on
//! every power source) and closes the row where the look proves the state
//! (`FanRecord::reconciles`), with a Reconciled row (`RECONCILED`) that says
//! what it read. It never sends or repeats a setter to find out:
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
//! The look runs under one fresh admission, checked before every exchange
//! and again before the row. A lifecycle notice in between ends it with
//! nothing written and nothing said; the next look starts over.
//!
//! Only the process that wrote the open row settles it: the permit of that
//! request holds its record, its pins and the acknowledgements of its
//! setters. A later process stays with the pending row (`owner_continuity`),
//! so it needs no record of a controller this one met: it never makes an owner
//! of the open row.
use super::*;
use openblade_domain::fan_history::{RECONCILED, Reconciled};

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

/// The last look of the origin tick at an open row: its lifecycle epoch, and
/// when.
#[derive(Clone, Copy)]
pub(in super::super) struct Look {
    epoch: Option<u64>,
    at: Instant,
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

/// One look at the fans for the open row of `target`. It can append only
/// that row's Reconciled one: it prepares, resolves and stores nothing, and
/// has no setter stage.
struct FanReconcilePermit {
    target: Arc<FanPermit>,
    admission: Admission,
    proof: ReadAdmission,
    /// The progress of the open row.
    of: u8,
    /// The reader handed over a reading, whatever it proved.
    looked: AtomicBool,
}
impl FanReconcilePermit {
    fn capture(target: &Arc<FanPermit>, admission: Admission) -> Option<Arc<Self>> {
        verify_retained_failure(&target.fatal).ok()?;
        // The interrupted job has retired: none of its setters is in flight.
        if !target.joined.load(Ordering::Acquire) {
            return None;
        }
        let of = target.open_progress()?;
        admission
            .verify_health()
            .inspect_err(|e| remember_failure(&target.fatal, e))
            .ok()?;
        let proof = admission.authorize()?;
        // The same custody generation the row was written under.
        if proof.generation != target.proof.generation {
            target.storage.fan_row_kept();
            return None;
        }
        Some(Arc::new(Self {
            target: target.clone(),
            admission,
            proof,
            of,
            looked: AtomicBool::new(false),
        }))
    }
    /// Closes or explains the row for a reading that the reader hands over
    /// right after its last admission check (`Reader::settle_fans`).
    fn settle(&self, observed: [[u8; 2]; 2]) -> io::Result<()> {
        let target = &self.target;
        if target.open_progress() != Some(self.of) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let reading = Reconciled {
            of: self.of,
            observed,
        };
        let record = self.fan_record().ok_or(io::ErrorKind::PermissionDenied)?;
        self.looked.store(true, Ordering::Release);
        let stage = record.reconciles(&reading);
        let contested = stage == Some(30) && target.contested.load(Ordering::Acquire);
        let Some(stage) = stage.filter(|_| !contested) else {
            target.storage.fan_row_open(if contested {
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
impl FanPermit {
    /// The progress of this request's row while it is the journal's last one
    /// and open.
    fn open_progress(&self) -> Option<u8> {
        self.storage
            .open_fan_row()
            .filter(|(request, _)| *request == self.request)
            .map(|(_, progress)| progress)
    }
}
impl Permit for FanReconcilePermit {
    fn authorize(&self) -> Option<ReadAdmission> {
        verify_retained_failure(&self.target.fatal).ok()?;
        self.admission
            .verify_health()
            .inspect_err(|e| remember_failure(&self.target.fatal, e))
            .ok()?;
        if self.admission.authorize() != Some(self.proof) {
            return None;
        }
        // Integrity of the store, not equality of the saved setting: a look
        // applies none.
        self.target.storage.verify_fan_configuration().ok()?;
        Some(self.proof)
    }
    fn is_fan(&self) -> bool {
        true
    }
    fn settles_fans(&self) -> bool {
        true
    }
    fn fans_read(&self, observed: [[u8; 2]; 2]) -> io::Result<()> {
        self.settle(observed)
            .inspect_err(|e| remember_failure(&self.target.fatal, e))
    }
    fn cleanup(&self) -> bool {
        self.admission.scope().is_some()
    }
    fn fan_record(&self) -> Option<FanRecord> {
        self.target.record.lock().ok()?.clone()
    }
    fn settled_pins(&self) -> Vec<u8> {
        self.target.settled.take()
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
        remember_failure(&self.target.fatal, e)
    }
    fn retired(&self) -> io::Result<Settlement> {
        verify_retained_failure(&self.target.fatal)?;
        self.admission.verify_health()?;
        Ok(Settlement::Complete)
    }
}
impl Runtime {
    /// The request of this process whose fan row is open, if one is.
    fn open_fan_request(&self) -> Option<Arc<FanPermit>> {
        let open = |p: &Arc<FanPermit>| p.open_progress().is_some();
        let pending = self.fan_pending.borrow().clone().filter(open);
        pending.or_else(|| self.fan_owner.borrow().clone().filter(open))
    }

    /// The origin tick's look at an interrupted fan change: at once, then
    /// when the lifecycle's write epoch has moved, as a resume, a power
    /// change or an unlock moves it, or after `PACE`. In low power, with the
    /// operation gate held, or without an open row it reads nothing. True
    /// when it closed the row or found another state, which is published.
    /// Only fatal admission evidence is an error.
    pub(in super::super::super) async fn settle_fans(
        &self,
        mailbox: &MailboxSource,
    ) -> io::Result<bool> {
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(false);
        };
        // Without an open row, a look on record was dropped before it answered,
        // and its job closed the row since (`settled_fans`).
        let open = self.open_fan_request().is_some();
        if !open && self.fan_look.get().is_none() {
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
        if open
            && self.fan_look.get().is_some_and(|look| {
                look.epoch == epoch && now.saturating_duration_since(look.at) < PACE
            })
        {
            return Ok(false);
        }
        let Ok(_serial) = self.gate.try_lock() else {
            return Ok(false);
        };
        let deadline = now + crate::service_frame::FRAME_TIMEOUT;
        self.fan_look.set(Some(Look { epoch, at: now }));
        // A look dropped at its bound leaves its job in flight; the next
        // drain retires it, and its row, if it wrote one, stands.
        let Ok(looked) = tokio::time::timeout_at(deadline, self.look(reader, deadline)).await
        else {
            return Ok(false);
        };
        let at = Instant::now();
        let open = self.open_fan_request().is_some();
        self.fan_look.set(open.then_some(Look { epoch, at }));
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
        let Some(target) = self.open_fan_request() else {
            self.settled_fans();
            return Ok(true);
        };
        let custody = reader.custody();
        custody.verify_integrity()?;
        let Some((storage, fresh)) = self.capture_look(&target, &custody)? else {
            return Ok(false);
        };
        // The user, the store and the device custody the row was written
        // under, as a later write over an owned fan change needs them
        // (`holds_fan_continuity`).
        if !Arc::ptr_eq(&storage, &target.storage)
            || !Arc::ptr_eq(&custody, &target.custody)
            || fresh.authentication() != target.authentication
        {
            return Ok(target.storage.fan_row_kept());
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
        if target.storage.pending() {
            self.capture_look(&target, &custody)?;
        }
        Ok(looked)
    }

    /// The fresh admission a look at the open row of `target` runs under.
    /// A refusal that names a competing controller marks the row.
    fn capture_look(
        &self,
        target: &FanPermit,
        custody: &Arc<dyn ReadCustody>,
    ) -> io::Result<Option<LookCapture>> {
        match self.capture(&target.sid, target.session, custody.clone()) {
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
    pub(super) async fn settle_fans_at_stop(
        &self,
        reader: &super::super::super::mailbox_read::ReadSource,
        deadline: Instant,
    ) -> io::Result<()> {
        let Some(target) = self.open_fan_request() else {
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
        target: &Arc<FanPermit>,
        admission: Admission,
        deadline: Instant,
    ) -> io::Result<bool> {
        let said = || -> io::Result<_> {
            let storage = &target.storage;
            Ok((storage.pending_reason()?, storage.row_left_open()))
        };
        let before = said()?;
        let Some(permit) = FanReconcilePermit::capture(target, admission) else {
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
        if target.storage.pending() {
            // The fans did not answer, or answered twice differently. A
            // changed admission says nothing about them.
            if !permit.looked.load(Ordering::Acquire) && permit.authorize().is_some() {
                target.storage.fan_row_open(UNREAD);
            }
            return Ok(said()? != before);
        }
        self.settled_fans();
        Ok(true)
    }

    /// What a row that a look closed changes for the Service: the owner it
    /// proved, or none, and the lifecycle cause that the open row refused,
    /// which can run now though no epoch moves with it.
    fn settled_fans(&self) {
        let owner = self.owned_fan_permit();
        *self.fan_owner.borrow_mut() = owner;
        #[cfg(feature = "service-profile-triggers-v1")]
        self.retry_lifecycle();
    }

    /// Moves the origin tick's last look `by` into the past.
    #[cfg(test)]
    pub(in super::super::super) fn age_fan_look(&self, by: std::time::Duration) {
        if let Some(look) = self.fan_look.get() {
            self.fan_look.set(Some(Look {
                at: look.at.checked_sub(by).expect("an aged look"),
                ..look
            }));
        }
    }
}
#[cfg(test)]
pub(in super::super::super) const LOOK_PACE: std::time::Duration = PACE;
