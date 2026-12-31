//! The Service's own exit of owned HyperBoost at the coordinated Stop or
//! shutdown, at a confirmed suspend, at a console display-off
//! (`display_off`) and after the cooling pad it was entered with left
//! (`super::pad`; managed `RestoreOwnedHyperBoostForLifecycleCoreAsync`,
//! called from `PrepareForShutdownAsync`, `PrepareForLowPowerCoreAsync` and
//! `PrepareOwnedHyperBoostForDisplayOffAsync`, and `ObserveAsync` for the
//! pad), under the Service's cleanup admission (`Cleanup`).
//!
//! None of them can count on an ordinary write. SCM STOP and SHUTDOWN revoke
//! the loaded origin before the drain (`scm_host::installed_notice`), the
//! low-power gate fences the ordinary epoch, and a display-off or a pad that
//! left often finds the console session locked, so no console capture
//! authorizes there. The exit therefore holds the admission the keyboard release and the fan
//! handback hold, and like them it fixes what it may write (`ExitPermit`):
//!
//! - Only managed's unowned exit, the `hyperboost-restore-balanced` pair
//!   (`RESTORE_BASE`), from a fresh reading of HyperBoost that the durable
//!   journal says native owns. No cleanup resolves or applies saved intent
//!   (the fan handback applies no saved destination either), and AGENTS.md
//!   has a shutdown or low-power cleanup reach the firmware handoff directly
//!   and leave saved settings for the next active reconciliation. Managed
//!   restores the saved intent there (`restoreUserIntent: true`); native
//!   leaves Balanced as OpenBlade's own and the session that entered owes
//!   its reconciliation, which the tick after the resume runs, or outside
//!   low power the next one that finds the session unlocked. After a Stop
//!   the next start's activation applies the saved intent.
//! - Every other admission of an explicit exit stays: the cleanup admission
//!   fresh before every row and exchange (origin and package trust, the
//!   scope's lifecycle fence, known Windows power, competing-controller
//!   absence, the exact original custody), managed's ownership journal before
//!   the request and before each setter, no outstanding owned fan change, no
//!   unsettled journal row, the GPU thermal fence, a classified power class
//!   that agrees with Windows on each setter's own reading, the durable row
//!   before each setter, the exact acknowledgement and the independent
//!   readback. Only the exit of a pad that left observes the pad, as its last
//!   check before the first row (`ExitPermit::resolve`).
//! - The recipe is paced before its first row to the cleanup's deadline
//!   (`Pace::covers_before_rows`), so one that cannot fit writes nothing.
//!   An exit at a suspend or a Stop must fit with `EXIT_MARGIN` to spare.
//! - Nothing is replayed. A setter that may have been submitted leaves its
//!   row unsettled, which fences every later write, this exit included.
//! - A suspend or Stop that arrives once the first setter's intent is being
//!   journaled does not end the exit (`CleanupScope::InFlight`): managed's
//!   running exit keeps its admission across the low-power gate
//!   (`ownedLifecycleRestore`, ServiceControlRuntime.cs 6458 and 6967-6971),
//!   and the boundary waits for it. The same job goes on, since only it knows
//!   which setters it has not sent: each is sent once, right after its own
//!   intent row, and a second job would have to adopt an unsettled row.
//!   Every other check above still runs at each step, on live or owned-Stop
//!   origin trust. It ends by its own deadline, the suspend window
//!   (`Lifecycle::in_flight_fence`) or its share of the Stop drain
//!   (`Runtime::join_hyperboost_exit`), whichever is first.
//!
//! A refused saved configuration refuses none of this
//! (`Storage::refused`): the exit reads the journal and no saved setting, so
//! it restores the same Balanced with Automatic fans. Managed exits then too
//! (`!ConfigurationIsAdmitted && !ownedLifecycleRestore`, 6983) and restores
//! the entry's own journaled intent, or `BalancedAutomatic` where it holds
//! none (7147-7149); native's journal holds no such intent. When the journal
//! itself cannot be read, or the row that names the entry was not stored for
//! certain, nothing is exited and a Stop reports it (`CleanupExit::Unknown`).
//!
//! The rows are journaled for the session that entered, which the owning
//! entry row names (`Storage::hyperboost_owner`): the Service has no caller
//! of its own, and the history admits no row without a user session. The
//! store is the latest capture's (`Runtime::captured`). A process that
//! captured none reads no ownership and exits nothing. An entry another user
//! than that store's made is refused, and a Stop reports it.
#[cfg(feature = "service-fan-mutation-v2")]
use super::super::fan::settlement::{Change, RowRequest};
use super::*;
use crate::installed::readiness::thermal_storage::Row;

#[cfg(feature = "service-lighting-policy-v1")]
#[path = "hyperboost_display_off.rs"]
mod display_off;

/// Whether a cleanup under `scope` may exit the HyperBoost entry the journal
/// shows as owned. `entered` and `current` name Service processes (the digest
/// of the origin proof's generation, not the low-power gate generation the
/// scope carries): the one that journaled the entry and this one.
///
/// Stop, shutdown and suspend admit any entry the journal owns. A display-off
/// and a pad that left admit only this process's own. An earlier process's
/// ownership reaches this one only when that process's Stop failed
/// (`continuity::hyperboost_disowned`), so HyperBoost still on under it was left
/// on by that Stop, which managed never adopts at an ordinary start, or was
/// entered outside OpenBlade since that process last read it. Nothing durable
/// tells those apart, so the exit could undo the user's own choice.
fn admits_entry(scope: CleanupScope, entered: &str, current: &str) -> bool {
    !scope.exits_own_entry_only() || entered == current
}

/// The journal step name of a cleanup exit (`triggers::step_id`).
const CLEANUP_STEP: &str = "hyperboost-cleanup";
/// What an exit at a suspend or a Stop must have to spare of its time. It is
/// a chosen allowance, not a bound of anything the executor enforces: 80 ms
/// for one slower exchange (50 ms of transfer and its 30 ms settle) and 25 ms
/// for one slower journal row. A mutation's transfer is limited by the job's
/// deadline alone, and the pace already charges what an exchange and a row
/// measured, so an exit that slows by more than this still ends unsettled.
///
/// The pace check before the first setter's intent charges the rest of the
/// recipe at what it measured, so a journal or device that slows after it
/// ends the exit at its deadline between its rows. That is worse than a
/// refusal at both boundaries. The unsettled row fences every later thermal
/// write and leaves every later process of the generation recovery-only
/// (`owner_continuity`). A refused exit leaves HyperBoost owned over a settled
/// journal: its off works after the resume, or in the next process, which
/// still writes. A Stop fails and reports either one.
const EXIT_MARGIN: std::time::Duration = std::time::Duration::from_millis(105);

/// How one cleanup exit of owned HyperBoost ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super::super) enum CleanupExit {
    /// Nothing to exit: no HyperBoost probes, no store captured in this
    /// process, its journal does not leave HyperBoost owned, or a reading
    /// since the entry showed firmware out of HyperBoost and the journal
    /// could not record that here. Nothing was submitted.
    NotOwned,
    /// HyperBoost is off by the exit's own readback of Balanced with
    /// Automatic fans.
    Exited,
    /// Firmware had already left HyperBoost, by this exit's reading or an
    /// earlier one: nothing was written to it and ownership settled in the
    /// journal (`Storage::settle_hyperboost`).
    Settled,
    /// The time ran out before ownership could be read. Nothing was sent.
    Exhausted,
    /// Native owns HyperBoost and no setter was submitted: the guardian
    /// startup fence, an unconfirmed one-shot laptop control, the cleanup
    /// admission, managed's journal, an owned fan change, the GPU fence, the
    /// power class, the journal's capacity or the recipe's pace refused it,
    /// or the entry is another user's. Ownership stays in the journal.
    Refused,
    /// A thermal submission is unsettled: this exit's setter may have been
    /// submitted unconfirmed, or an earlier row already fenced the store.
    /// Nothing more is written and nothing is replayed.
    Unresolved,
    /// The journal could not be read, beside a refused configuration or at a
    /// Stop before any capture, or the row that names an entry was not stored
    /// for certain (`Storage::ownership_unknown`), and no reading showed firmware
    /// out of HyperBoost: whether native owns one is not known. Nothing was read
    /// from firmware or sent.
    Unknown,
}

/// The exit's permit. It holds the cleanup admission and can journal one row
/// chain only: the Balanced restore of the request it was captured for, after
/// `resolve` accepted a fresh HyperBoost reading the journal says native
/// owns. It stores nothing and resolves no saved intent.
struct ExitPermit {
    cleanup: Arc<dyn Cleanup>,
    proof: ReadAdmission,
    storage: Arc<Storage>,
    probes: Probes,
    request: String,
    owner: String,
    intent: String,
    caller_pid: u32,
    session: u32,
    // Built at the cleanup, as the fan handback's is (`Runtime::gpu_fence`).
    gpu_fence: GpuFence,
    drift: Arc<Mutex<thermal_drift::Tracker>>,
    fatal: Arc<Mutex<Option<&'static str>>>,
    accepted: AtomicBool,
    /// A fresh reading found firmware already out of HyperBoost.
    exited: AtomicBool,
    /// The first setter's intent is being journaled or already is
    /// (`Permit::in_flight`), and what ends the exit from then on.
    in_flight: AtomicBool,
    ended: AtomicBool,
}
impl ExitPermit {
    /// The scope the exit is admitted under now: from its first setter's
    /// intent on, the in-flight form of the one it was captured for.
    fn scope(&self) -> CleanupScope {
        let scope = self.cleanup.scope();
        if self.in_flight.load(Ordering::Acquire) {
            scope.in_flight()
        } else {
            scope
        }
    }
    fn row(&self) -> Row<'_> {
        Row {
            request: &self.request,
            owner: &self.owner,
            destination: RESTORE_BASE,
            intent: &self.intent,
            requested: &None,
            caller_pid: self.caller_pid,
            session: self.session,
        }
    }
    fn append(&self, progress: Progress) -> io::Result<()> {
        self.storage
            .record_cleanup(self.scope(), self.row(), progress)
            .inspect_err(|error| remember_failure(&self.fatal, error))
    }
}
impl Permit for ExitPermit {
    fn authorize(&self) -> Option<ReadAdmission> {
        verify_retained_failure(&self.fatal).ok()?;
        self.cleanup
            .verify_health()
            .inspect_err(|error| remember_failure(&self.fatal, error))
            .ok()?;
        let admission = if self.in_flight.load(Ordering::Acquire) {
            self.cleanup.authorize_in_flight()
        } else {
            self.cleanup.authorize()
        };
        (admission == Some(self.proof)).then_some(self.proof)
    }
    fn cleanup(&self) -> bool {
        true
    }
    fn append_pace(&self) -> Option<std::time::Duration> {
        self.storage.append_pace()
    }
    // The two boundaries whose time is short. The Stop's exit runs last in its
    // drain, so the margin takes nothing from the keyboard or the fans. The
    // exits at a display-off and of a pad that left have seconds.
    fn reserve(&self) -> std::time::Duration {
        match self.cleanup.scope() {
            CleanupScope::OwnedStop => EXIT_MARGIN,
            #[cfg(feature = "service-keyboard-driver-mode-v1")]
            CleanupScope::LowPower { .. } => EXIT_MARGIN,
            _ => std::time::Duration::ZERO,
        }
    }
    fn in_flight(&self) -> Option<&AtomicBool> {
        self.in_flight
            .load(Ordering::Acquire)
            .then_some(&self.ended)
    }
    fn windows_on_battery(&self) -> Option<bool> {
        self.cleanup.on_battery()
    }
    fn thermal_fenced(&self, budget: std::time::Duration) -> bool {
        self.gpu_fence.as_ref().is_some_and(|fenced| fenced(budget))
    }
    // Managed's unowned exit: each setter is admitted on a classified class
    // that agrees with Windows, battery included, and a class change keeps
    // it, since nothing was resolved from saved intent.
    fn restores_only(&self) -> bool {
        true
    }
    fn destination_holds(&self, _power: i32) -> bool {
        true
    }
    // Managed's journal again before each setter, as for an explicit exit
    // (`RequestPermit::hyperboost_admits_setter`).
    fn admits_setter(&self, _: &AtomicBool) -> bool {
        self.probes.journal_safe()
    }
    fn resolve(
        &self,
        power: i32,
        baseline: ObservedPerformance,
        // Ends the pad scan, the only call here that could wait.
        #[cfg_attr(not(feature = "service-cooling-pad-v1"), allow(unused_variables))]
        cancelled: &AtomicBool,
    ) -> io::Result<Option<Destination>> {
        verify_retained_failure(&self.fatal)?;
        if self.accepted.load(Ordering::Acquire) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // Managed owns the recovery of its own journal.
        if !self.probes.journal_safe() {
            return Ok(None);
        }
        // Ownership is read again under the job: only HyperBoost the journal
        // still says native owns is exited, and no row follows an unsettled
        // one.
        let owned = self.storage.hyperboost_entry().is_some_and(|entry| {
            !self
                .drift
                .lock()
                .map_or(true, |drift| drift.left_entry(&entry))
        });
        if !owned || self.storage.pending() {
            return Ok(None);
        }
        // Firmware already out of HyperBoost ends the ownership on this
        // reading alone, before any power check: the settlement sends no
        // setter, so the power class has no part in it, and managed clears
        // its ownership at any observation with HyperBoost inactive
        // (18394-18405), whatever the source. Refusing here on an adapter
        // 07/8C cannot classify would leave the journal naming an entry
        // firmware has left, and a HyperBoost entered outside OpenBlade
        // before the next start would read as owned.
        if baseline != ObservedPerformance::HyperBoostObserved {
            self.exited.store(true, Ordering::Release);
            return Ok(None);
        }
        // The exit itself needs a classified source that Windows agrees
        // with, as managed's does (`RequestPermit::resolve`,
        // `battery_reading_contradicts_windows`); each setter is admitted
        // again on its own reading.
        if power == UNCLASSIFIED_EXTERNAL || (power == 1 && self.cleanup.on_battery() != Some(true))
        {
            return Ok(None);
        }
        // The history admits no performance row while an owned fan change is
        // outstanding (`RequestPermit::resolve_hyperboost`).
        if self.storage.outstanding_fan() {
            return Ok(None);
        }
        // Managed exits for a pad that left only on a fresh observation that
        // finds it absent (`ObserveAsync`): a pad that is back needs no exit,
        // and a scan that failed is no disconnect. It is the permit's last
        // check and is not made again: once the exit is in flight it finishes
        // whatever the pad does.
        #[cfg(feature = "service-cooling-pad-v1")]
        if matches!(self.cleanup.scope(), CleanupScope::PadLeft { .. })
            && self.probes.pad(cancelled) != Pad::Absent
        {
            return Ok(None);
        }
        self.accepted.store(true, Ordering::Release);
        Ok(Some(RESTORE_BASE))
    }
    fn record(&self, progress: Progress) -> io::Result<()> {
        verify_retained_failure(&self.fatal)?;
        if !self.accepted.load(Ordering::Acquire) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.authorize().ok_or(io::ErrorKind::PermissionDenied)?;
        // Admitted under the boundary's own scope for the last time: a
        // suspend or Stop from here on would leave the row unsettled, with
        // the zones possibly apart, so it waits for this job instead
        // (`CleanupScope::InFlight`). Before it, either ends the exit with
        // nothing submitted, and the boundary makes its own, except a Stop
        // while the low-power gate is set: `CleanupScope::OwnedStop` is
        // refused there, so HyperBoost stays on and the Stop reports it.
        // Owned Stop's exit has no boundary behind it and keeps its scope.
        let scope = self.cleanup.scope();
        if progress.is_intent() && scope.in_flight() != scope {
            self.in_flight.store(true, Ordering::Release);
        }
        self.append(progress)?;
        // A journaled intent precedes its setter: until a reading confirms
        // it, the Balanced it may leave is OpenBlade's own write
        // (`RequestPermit::record`).
        if progress.is_intent() {
            self.cleanup.enter_flight();
            self.drift
                .lock()
                .map_err(|_| io::ErrorKind::Other)?
                .submitted_from(RESTORE_BASE, Some(ObservedPerformance::HyperBoostObserved));
        }
        Ok(())
    }
    fn unconfirmed(&self, observed: ObservedPerformance) {
        if let Ok(mut drift) = self.drift.lock() {
            drift.contradict_hyperboost(observed);
        }
    }
    fn failed(&self, error: &io::Error) {
        remember_failure(&self.fatal, error);
    }
    fn retired(&self) -> io::Result<Settlement> {
        verify_retained_failure(&self.fatal)?;
        // A Prepared row no setter followed settles as known not submitted,
        // which custody admits without a live admission (`Storage::record`).
        self.cleanup.verify_health()?;
        let prepared_only = self.accepted.load(Ordering::Acquire)
            && self.storage.last_request().as_deref() == Some(&self.request)
            && self.storage.progress() == Some(Progress::Prepared as u8);
        let result = if prepared_only {
            self.append(Progress::KnownNotSubmitted)
        } else {
            Ok(())
        };
        self.cleanup.verify_health()?;
        match result {
            Ok(()) => Ok(Settlement::Complete),
            Err(error) if is_fatal_admission(&error) => Err(error),
            Err(error) => {
                self.storage.quarantine_settlement()?;
                Ok(Settlement::Unresolved(error))
            }
        }
    }
}

impl Runtime {
    /// One exit of owned HyperBoost under the Service's cleanup admission of
    /// `scope`, whose job ends by `deadline`: the end of the Stop drain, or
    /// of the suspend preparation. Only fatal admission evidence is an error.
    pub(in super::super::super) async fn exit_owned_hyperboost_for(
        &self,
        mailbox: &MailboxSource,
        scope: CleanupScope,
        deadline: Instant,
    ) -> io::Result<CleanupExit> {
        if self.hyperboost.get().is_none() {
            return Ok(CleanupExit::NotOwned);
        }
        let Ok(_serial) = tokio::time::timeout_at(deadline, self.gate.lock()).await else {
            return Ok(CleanupExit::Exhausted);
        };
        self.exit_owned_hyperboost_held(mailbox, scope, deadline)
            .await
    }

    /// `exit_owned_hyperboost_for` under a mutation gate the caller holds, as
    /// the origin tick does at a display-off and for a pad that left.
    pub(super) async fn exit_owned_hyperboost_held(
        &self,
        mailbox: &MailboxSource,
        scope: CleanupScope,
        deadline: Instant,
    ) -> io::Result<CleanupExit> {
        let Some(probes) = self.hyperboost.get().cloned() else {
            return Ok(CleanupExit::NotOwned);
        };
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(CleanupExit::NotOwned);
        };
        // Join active work before reading ownership, as the fan handback
        // does: a job an earlier caller dropped may still journal rows.
        match tokio::time::timeout_at(deadline, reader.drain_active()).await {
            Err(_) => return Ok(CleanupExit::Exhausted),
            Ok(Err(error)) if is_fatal_admission(&error) => return Err(error),
            Ok(Err(_)) => return Ok(CleanupExit::Unresolved),
            Ok(Ok(())) => {}
        }
        // Nothing is verified before there is an exit to make: a Stop with
        // nothing owned reports no failure of its own, as the fan handback
        // returns before its checks when no fan is owned.
        // Without a capture no admission has held to exit anything, and a Stop
        // reports what the durable journal says an earlier process left on.
        let Some(storage) = self.captured.borrow().clone() else {
            if scope != CleanupScope::OwnedStop || self.left_hyperboost() {
                return Ok(CleanupExit::NotOwned);
            }
            return Ok(match reader.journal_owns_hyperboost() {
                None => CleanupExit::Unknown,
                Some(true) => CleanupExit::Refused,
                Some(false) => CleanupExit::NotOwned,
            });
        };
        if self.hyperboost_unknown(&storage) {
            return Ok(CleanupExit::Unknown);
        }
        let Some(entry) = storage.hyperboost_entry() else {
            return Ok(CleanupExit::NotOwned);
        };
        // A reading since the entry showed firmware out of HyperBoost
        // (`Tracker::left_hyperboost`), so nothing is owned whatever
        // firmware shows now: nothing is read or exited, and only the journal
        // is settled. As managed does (ServiceControlRuntime.cs 13257-13290),
        // this is decided before the refusals below, which stop only an exit.
        if self.left_entry(&entry) {
            return self.settle_exited_cleanup(mailbox, deadline);
        }
        // Managed exits through `SetHyperBoostCoreAsync(enabled: false)`,
        // which returns Blocked while the guardian startup requires recovery
        // (6909), before it reads or writes: at Stop (13294) and at a
        // low-power boundary alike. Nothing is read or sent, and the journal
        // keeps the ownership for the next start.
        if reader.fan_stop_fenced() {
            return Ok(CleanupExit::Refused);
        }
        // After the guardian it returns Blocked while a one-shot
        // laptop-control write is unconfirmed (6932,
        // `laptopControlExecutor.RequiresReconciliation`), at every boundary:
        // no other write follows one that may have been submitted until a
        // read settles it.
        if reader.laptop_control_pause().is_some() {
            return Ok(CleanupExit::Refused);
        }
        self.exit_recorded_hyperboost(mailbox, scope, deadline, (storage, probes))
            .await
    }

    /// `exit_owned_hyperboost_held` once the history shows an owned entry no
    /// reading contradicted.
    async fn exit_recorded_hyperboost(
        &self,
        mailbox: &MailboxSource,
        scope: CleanupScope,
        deadline: Instant,
        (storage, probes): (Arc<Storage>, Probes),
    ) -> io::Result<CleanupExit> {
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(CleanupExit::NotOwned);
        };
        if storage.pending() {
            return Ok(CleanupExit::Unresolved);
        }
        let Some(entered) = storage.hyperboost_owner() else {
            return Ok(CleanupExit::Refused);
        };
        let Some(cleanup) = self.capture_cleanup(reader, scope)? else {
            return Ok(CleanupExit::Refused);
        };
        cleanup.verify_health()?;
        let Some(proof) = cleanup.authorize() else {
            return Ok(CleanupExit::Refused);
        };
        let permit = Arc::new(ExitPermit {
            cleanup,
            proof,
            storage: storage.clone(),
            probes,
            request: triggers::step_id(&triggers::lifecycle::lifecycle_request(), CLEANUP_STEP),
            owner: format!("{:x}", Sha256::digest(proof.generation)),
            intent: Requested::new(None)?.intent,
            caller_pid: entered.caller_pid,
            session: entered.session,
            gpu_fence: self.gpu_fence(),
            drift: self.drift.clone(),
            fatal: self.fatal.clone(),
            accepted: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            in_flight: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        });
        if !admits_entry(scope, &entered.owner, &permit.owner) {
            return Ok(CleanupExit::NotOwned);
        }
        // Read after the drain above: a session that needed the pad may have
        // ended since, and another entry may own HyperBoost, also one whose
        // caller went away before its reply.
        #[cfg(feature = "service-cooling-pad-v1")]
        if matches!(scope, CleanupScope::PadLeft { .. }) && !self.needs_pad(&entered.request) {
            return Ok(CleanupExit::NotOwned);
        }
        #[cfg(feature = "service-fan-mutation-v2")]
        self.register_row(RowRequest {
            request: permit.request.clone(),
            sid: entered.sid.clone(),
            session: entered.session,
            storage: storage.clone(),
            custody: reader.custody(),
            authentication: None,
            generation: proof.generation,
            change: Change::Performance {
                from: Arc::new(Mutex::new(Some(ObservedPerformance::HyperBoostObserved))),
                destination: Arc::new(Mutex::new(Some(RESTORE_BASE))),
            },
            contested: AtomicBool::new(false),
        });
        let result = reader
            .mutate_cleanup_in(permit.clone(), scope, deadline)
            .await;
        verify_retained_failure(&self.fatal)?;
        let readback = match result {
            Err(error) if is_fatal_admission(&error) => return Err(error),
            result => result.ok().flatten(),
        };
        // The exit's own readback of Balanced with Automatic fans, which its
        // Confirmed row recorded: OpenBlade's own (`Runtime::apply_locked`).
        if let Some(readback) = readback.filter(|readback| confirms(*readback, RESTORE_BASE))
            && storage.last_request().as_deref() == Some(&permit.request)
            && storage.progress() == Some(Progress::Confirmed as u8)
        {
            self.drift
                .lock()
                .map_err(|_| io::ErrorKind::Other)?
                .own_performance_read(readback, RESTORE_BASE);
            // The saved intent was not applied, so the session that entered
            // owes its reconciliation, as after intent stored in low power
            // (`owe_stored_intent`): the tick after the boundary that clears
            // the gate runs it, and nothing runs before. After a Stop the
            // next start's own activation owes it instead.
            self.owe_stored_intent((&entered.sid, entered.session));
            return Ok(CleanupExit::Exited);
        }
        if permit.exited.load(Ordering::Acquire) {
            // The reading ends the ownership for this process whether or
            // not the journal can record it now.
            self.drift
                .lock()
                .map_err(|_| io::ErrorKind::Other)?
                .leave_hyperboost();
            return self.settle_exited_cleanup(mailbox, deadline);
        }
        Ok(
            if triggers::submission_possible(&storage, &permit.request) {
                CleanupExit::Unresolved
            } else {
                CleanupExit::Refused
            },
        )
    }

    /// Whether native may own a HyperBoost its journal cannot confirm.
    /// A reading that showed firmware out of HyperBoost leaves nothing in
    /// doubt.
    fn hyperboost_unknown(&self, storage: &Storage) -> bool {
        storage.ownership_unknown() && !self.left_hyperboost()
    }

    /// The diagnostics line of an exit no request asked for.
    #[cfg(any(
        feature = "service-lighting-policy-v1",
        feature = "service-cooling-pad-v1"
    ))]
    pub(super) fn record_exit(&self, status: &'static str, message: &'static str) {
        #[cfg(feature = "service-diagnostics-export-v1")]
        self.diagnostic_history.record_summary(status, message);
        #[cfg(not(feature = "service-diagnostics-export-v1"))]
        let _ = (status, message);
    }

    /// The read-only settlement of a cleanup exit whose fresh reading, or an
    /// earlier one, found firmware out of HyperBoost
    /// (`Runtime::settle_ownership`), before the deadline. Nothing is owned
    /// whether or not the journal records it, since the reading ended the
    /// ownership for this process, so an unrecorded end is `NotOwned` and never
    /// a HyperBoost the Stop left on. A Stop that ends so leaves its drain
    /// record beside the entry, and the next start does not take it over
    /// (`continuity::hyperboost_disowned`).
    ///
    /// Unlike the battery boundary's settlement (`Runtime::settle_exited`),
    /// the reading does not become OpenBlade's own. No transition follows it
    /// here, and managed only retires its ownership journal at a lifecycle
    /// boundary that finds HyperBoost inactive
    /// (`RetireInactiveHyperBoostJournalIfPresentAsync`), so what firmware
    /// left stays an external change for the next reconciliation to compare.
    fn settle_exited_cleanup(
        &self,
        mailbox: &MailboxSource,
        deadline: Instant,
    ) -> io::Result<CleanupExit> {
        let recorded = Instant::now() < deadline && self.settle_ownership(mailbox)?;
        Ok(if recorded {
            CleanupExit::Settled
        } else {
            CleanupExit::NotOwned
        })
    }

    /// Stop's wait for an exit a display-off, a suspend or a pad that left
    /// started and Stop overtook, before the keyboard's release and within
    /// `drain_plan::EXIT_IN_FLIGHT`. SCM STOP dropped its caller, so its
    /// journal row is its only result.
    pub(in super::super::super) async fn join_hyperboost_exit(
        &self,
        mailbox: &MailboxSource,
    ) -> io::Result<()> {
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(());
        };
        reader
            .join_owned_exit(super::super::super::drain_plan::EXIT_IN_FLIGHT)
            .await
    }

    /// Owned Stop's exit of owned HyperBoost, paced to `deadline`, what is
    /// left of the source drain. An exit that did not leave HyperBoost fails
    /// the Stop as an unconfirmed fan handback does, so it is reported; the
    /// ownership stays in the journal for the next start, if this process had
    /// the write lease.
    pub(in super::super::super) async fn stop_hyperboost(
        &self,
        mailbox: &MailboxSource,
        deadline: Instant,
    ) -> io::Result<()> {
        match self
            .exit_owned_hyperboost_for(mailbox, CleanupScope::OwnedStop, deadline)
            .await?
        {
            CleanupExit::NotOwned | CleanupExit::Exited | CleanupExit::Settled => Ok(()),
            CleanupExit::Unresolved => Err(io::Error::other(
                "Owned HyperBoost was not exited at Stop: a thermal submission remains unresolved; evidence is retained.",
            )),
            CleanupExit::Exhausted | CleanupExit::Refused => {
                // Without the lease the next start leaves the entry alone
                // (`continuity::hyperboost_disowned`).
                let leased =
                    matches!(mailbox, MailboxSource::Reader(reader) if reader.mutation_activated());
                Err(io::Error::other(if leased {
                    "Owned HyperBoost was not exited at Stop; its ownership is retained."
                } else {
                    "Owned HyperBoost was not exited at Stop. This session had no write access, so the next start leaves it on: turn it off yourself."
                }))
            }
            CleanupExit::Unknown => Err(io::Error::other(
                "HyperBoost was not exited at Stop: the journal can't say whether OpenBlade turned it on; evidence is retained.",
            )),
        }
    }

    /// Owned Stop after origin loss, which cannot authorize the exit.
    pub(in super::super::super) fn refuse_stop_hyperboost(
        &self,
        mailbox: &MailboxSource,
    ) -> io::Result<()> {
        let owed = match (&*self.captured.borrow(), mailbox) {
            (Some(storage), _) => self.owns_hyperboost(storage) || self.hyperboost_unknown(storage),
            (None, MailboxSource::Reader(reader)) => {
                !self.left_hyperboost() && reader.journal_owns_hyperboost() != Some(false)
            }
            _ => false,
        };
        if self.hyperboost.get().is_some() && owed {
            Err(io::Error::other(
                "Unexpected origin loss cannot authorize the owned HyperBoost exit.",
            ))
        } else {
            Ok(())
        }
    }
}
