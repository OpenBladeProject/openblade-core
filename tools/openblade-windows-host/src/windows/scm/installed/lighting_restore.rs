//! Keyboard lighting ownership and restore on exact RZ09-0581 (slice L4e):
//! managed's yield to a competing controller (G11) and its periodic restore
//! pass (G12), as `ShouldYieldAutomaticLighting`, `RelinquishLightingOwnershipCoreAsync`,
//! `RestoreLightingRendererCoreAsync` and `RecoverFaultedLightingRendererCoreAsync`
//! serve them (ServiceControlRuntime.cs 14428-14727, 16235-16364,
//! 22656-22800).
//!
//! | Managed | Native |
//! |---|---|
//! | the yield predicates (16312-16331) | `policy::Yield`, read by every automatic lighting writer (`capture_automatic`) |
//! | `RefreshControllerPresenceAndRelinquishLightingAsync` on the periodic loop and before each request | the origin tick's keepalive and clean reading, the restore pass, the Faulted recovery and each lighting request's competitor refusal (`yield_lighting`) |
//! | the 15 s `RestoreLightingRendererAsync` | `restore_lighting`, every 30th 500 ms origin tick that finds the operation gate free |
//! | `pendingLightingRestore` and `faultedLightingRecoveryCandidate` | two members, as managed's: `Session::pending` (the startup, suspend and low-power request candidates of `lighting_lifecycle.rs`) and `Session::recovery` (the host input's one-time recovery, Q8) |
//! | `ExternalChanges` contains `Lighting` | the lighting latch beside thermal drift (`lighting_drift`) |
//!
//! Every automatic write captures `Capture::Lighting` (or, for a clean
//! reading, `Capture::Frame`/`Capture::BesideFrame`): the console session's
//! own writes are admitted while it is locked, as managed's are (L4b F2, Q7),
//! and only with the user's saved override policy on is a present competing
//! controller admitted (Q2). Every other check stays fresh on each write.
//! With the policy off nothing writes on a competitor's presence: a named
//! controller relinquishes the renderer, a detection warning pauses it.
//!
//! Managed reads no lighting in its restore pass (Q4): lighting is read
//! only by `ObserveAsync`, on status requests and when a thermal
//! observation is due. So the latch moves only when a lighting job reads,
//! and no periodic read is added.
//!
//! Deviations from managed, each named by a test or the guide
//! (docs/windows-native-lighting.md):
//!
//! - With the policy off, a named controller relinquishes an explicit
//!   renderer too, where managed pauses and keeps rendering it: native
//!   writes nothing beside a controller with the policy off, so a kept
//!   renderer could only freeze.
//! - The restore runs before the keyboard Driver-mode step on the origin
//!   tick; managed's periodic loop runs it after.
//! - An Off candidate is applied without `forceWrite`, so the job's own
//!   read decides the no-op that managed decides from its cached confirmed
//!   state.
//! - Yield, pause and restore messages publish as the lighting policy
//!   message and write no history text.
//! - A candidate waits while power is unclassified, a lifecycle one too;
//!   managed applies a lifecycle candidate then (14552-14558).
use super::*;
use crate::discovery::performance::LightingReading;
use crate::installed::readiness::mailbox_read::{
    ReadSource,
    step_spacing::{PERIODIC, Spacing},
};
use crate::installed::readiness::thermal_mutation::{
    Capture, controller_named, is_competing_controller,
};
use openblade_domain::lighting_policy::{self as policy, Yield};

/// Managed's 15 s periodic step on the 500 ms origin tick.
pub(super) const RESTORE_TICKS: u32 = 30;

/// The restore pass's bound: a capture, a classification and one apply.
const RESTORE_BUDGET: Duration = Duration::from_secs(2);

/// A pending restore (managed `pendingLightingRestore` and
/// `pendingLightingRestoreFromLifecycle`): the pair it restores for, what it
/// restores and whether a lifecycle boundary captured it.
#[derive(Clone, Debug)]
pub(super) struct Pending {
    /// The pair it restores for; `None` is whoever holds the console when
    /// the restore runs (the startup candidate).
    pub(super) pair: Option<(String, u32)>,
    /// What it restores; `None` is the pair's desired lighting at the power
    /// class the restore classifies, the user's own saved lighting (Q5).
    pub(super) settings: Option<LightingSettings>,
    /// A suspend or a request stored in low power armed it.
    pub(super) lifecycle: bool,
    /// A change that another controller kept from its reconciliation armed it
    /// under the override policy: it replaces an owned renderer's lighting,
    /// and ends with that policy.
    pub(super) change: bool,
}

impl Pending {
    /// Whether it restores for `sid`'s `session`.
    fn restores_for(&self, sid: &str, session: u32) -> bool {
        self.pair
            .as_ref()
            .is_none_or(|(owner, at)| owner == sid && *at == session)
    }
}

/// The ownership members managed keeps beside the renderer.
#[derive(Default)]
pub(super) struct Ownership {
    /// Managed `explicitLightingOwnershipActive`: the user's last applied
    /// lit override or step owns the renderer.
    explicit: Cell<bool>,
    /// Managed `lightingRecoveryPauseMessage`: published once per pause
    /// episode. An automatic capture that admits a write and the end of the
    /// renderer close the episode (18761, 22751).
    pause: Cell<Option<&'static str>>,
    /// Whether the keyboard's last confirmed state is an Off OpenBlade wrote
    /// (its suppression, or an Off request or restore) and nothing since lit
    /// it (`observe_own_off`). Managed compares a reading against its own
    /// confirmed baseline, so reading that Off back is no external change
    /// (`latches`).
    own_off: Cell<bool>,
    /// Another controller kept OpenBlade from the keyboard since OpenBlade's
    /// own lighting was last confirmed (`Runtime::keep_external_off`,
    /// `Session::confirmed`).
    yielded: Cell<bool>,
    /// A message for the next origin step to publish.
    notice: Cell<Option<&'static str>>,
    /// The wait after a restore pass the device did not answer.
    spacing: Spacing,
    /// The same for the read a write in doubt waits for. It is apart, so an
    /// unanswered pass does not put that read off, nor the read a pass.
    reads: Spacing,
    /// Origin ticks since the last restore pass.
    ticks: Cell<u32>,
    /// The low-power generation the last tick read (`Runtime::lighting_boundary`);
    /// unset before the first tick.
    boundary: Cell<Option<Option<u64>>>,
}

impl Ownership {
    /// Counts one origin tick at the low-power generation `boundary`:
    /// whether the restore pass is due. A due pass stays due until a tick
    /// runs it (`ran`), so one that finds the gate held runs at the next
    /// tick that finds it free. A generation the last tick did not read (a
    /// suspend, a resume, or a DisplayOn that cleared the gate) makes it due
    /// now, as managed's lifecycle restore runs at once rather than at its
    /// next 15 s pass.
    pub(super) fn tick(&self, boundary: Option<u64>) -> bool {
        let moved = self
            .boundary
            .replace(Some(boundary))
            .is_some_and(|seen| seen != boundary);
        if moved {
            self.due_now();
        }
        let ticks = self.ticks.get().saturating_add(1);
        self.ticks.set(ticks);
        ticks >= RESTORE_TICKS
    }

    /// Makes the restore pass due at the next tick.
    pub(super) fn due_now(&self) {
        self.ticks.set(RESTORE_TICKS);
    }

    pub(super) fn ran(&self) {
        self.ticks.set(0);
    }

    pub(super) fn explicit(&self) -> bool {
        self.explicit.get()
    }

    pub(super) fn set_explicit(&self, explicit: bool) {
        self.explicit.set(explicit);
    }

    /// The renderer ended or was released: no explicit ownership, and the
    /// pause episode is over.
    pub(super) fn released(&self) {
        self.explicit.set(false);
        self.pause.set(None);
    }

    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn yielded(&self) -> bool {
        self.yielded.get()
    }
    pub(super) fn set_yielded(&self, yielded: bool) {
        self.yielded.set(yielded);
    }
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn own_off(&self) -> bool {
        self.own_off.get()
    }

    /// Records whether one lighting job left the keyboard in an Off
    /// OpenBlade wrote (`own_off`), from its outcome, what its request
    /// wanted (`Some(true)` lit, `Some(false)` Off, `None` no request) and
    /// its baseline and final readings. A job that may have sent a setter
    /// decides it: an Off owns the state only when its final reading
    /// confirms Off, so a setter the firmware ignored claims nothing, and a
    /// lit job ends it. Any other job ends it when its baseline read the
    /// keyboard lit, and otherwise keeps it: an Off it only read is not
    /// OpenBlade's.
    fn observe_own_off(
        &self,
        outcome: &LightingOutcome,
        wanted_lit: Option<bool>,
        (baseline, readback): (Option<LightingReading>, Option<LightingReading>),
    ) {
        let reads = |reading: Option<LightingReading>, lit: bool| {
            reading.is_some_and(|read| read.brightness.is_some_and(|raw| (raw > 0) == lit))
        };
        let sent = !unsent(outcome) && !matches!(outcome, LightingOutcome::Observed);
        match wanted_lit {
            Some(lit) if sent => self.own_off.set(!lit && reads(readback, false)),
            _ if reads(baseline, true) => self.own_off.set(false),
            _ => {}
        }
    }

    /// The keyboard's standby Off was confirmed (`turn_off_lighting_for_standby`):
    /// it is an Off OpenBlade wrote, and managed's confirmed baseline. A
    /// baseline that already read Off is one too, as managed's
    /// `ConfirmedOff` counts it.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    pub(super) fn confirmed_own_off(&self) {
        self.own_off.set(true);
    }

    pub(super) fn notify(&self, message: &'static str) {
        self.notice.set(Some(message));
    }

    pub(super) fn take_notice(&self) -> Option<&'static str> {
        self.notice.take()
    }
}

/// What an automatic lighting writer may do now (`capture_automatic`).
pub(super) enum Automatic {
    /// Write under this capture.
    Write(Arc<Storage>, Arc<dyn Fresh>),
    /// Managed yields: relinquish or pause (`yield_lighting`).
    Yield(Yield),
    /// Refused before anything was read or written, with the refusal.
    Refused(io::Error),
}

/// Whether a lighting job that ended with `outcome` submitted nothing, so a
/// restore candidate it carried is still owed (managed `DeferLightingRestore`).
fn unsent(outcome: &LightingOutcome) -> bool {
    matches!(
        outcome,
        LightingOutcome::Refused
            | LightingOutcome::Pending
            | LightingOutcome::Unclassified
            | LightingOutcome::NotAdmitted
            | LightingOutcome::Unread(_)
            | LightingOutcome::Malformed
            | LightingOutcome::Unpaced
            | LightingOutcome::Unavailable
            | LightingOutcome::Stored
    )
}

/// The lighting latch's evidence (managed `IsLightingReadbackEvidenceOfExternalChange`
/// and the 0581's initial comparison, 19060-19180 and 20419-20446): the
/// keyboard read Off before a job that wanted it lit, beside a competing
/// controller or a detection warning, or the readback after a write shows
/// another logo than the requested one. An Off with no competitor is
/// unattributed: a lid, standby or a stopped renderer explain it, so it never
/// latches. Neither does an Off OpenBlade wrote itself (`own_off`): it is
/// managed's confirmed baseline, not a change.
pub(super) fn latches(
    baseline: Option<LightingReading>,
    readback: Option<LightingReading>,
    wanted_lit: bool,
    (competitor, own_off): (bool, bool),
    written_logo: Option<LogoMode>,
) -> bool {
    let off = baseline.is_some_and(|read| read.brightness == Some(0));
    let other_logo = written_logo.is_some_and(|logo| {
        readback.is_some_and(|read| read.logo.is_some_and(|read| read != logo))
    });
    (off && wanted_lit && competitor && !own_off) || other_logo
}

/// The user's saved override policy (managed
/// `AlwaysOverrideExternalLightingChanges`), the one reading every automatic
/// lighting writer and every yield decides from. Only fatal admission
/// evidence is an error; an unreadable store is the inner error.
pub(super) fn saved_override(storage: &Storage) -> io::Result<Result<bool, io::Error>> {
    match storage.lighting_preferences() {
        Ok(preferences) => Ok(Ok(
            preferences.is_some_and(|preferences| preferences.always_override)
        )),
        Err(error) if is_fatal_admission(&error) => Err(error),
        Err(error) => Ok(Err(error)),
    }
}

impl Runtime {
    /// Whether lighting changed outside OpenBlade (managed `ExternalChanges`
    /// contains `Lighting`). An unreadable tracker counts as changed, so
    /// automatic lighting yields.
    pub(super) fn lighting_drifted(&self) -> bool {
        self.drift
            .lock()
            .map_or(true, |tracker| tracker.lighting_external())
    }

    /// Sets or clears the lighting latch; whether the published
    /// `externalChanges` changed.
    pub(super) fn set_lighting_drift(&self, changed: bool) -> bool {
        self.drift
            .lock()
            .is_ok_and(|mut tracker| tracker.set_lighting_external(changed))
    }

    /// The latch after one lighting job (`run_lighting`): its outcome, the
    /// reading before it wrote and the one after, what the request wanted,
    /// and whether its capture admitted itself beside a competitor
    /// (`Fresh::beside_competitor`). Only a readback after a write judges the
    /// logo. The job then records whether the keyboard's confirmed state is
    /// an Off it wrote (`Ownership::observe_own_off`).
    pub(super) fn observe_lighting_drift(
        &self,
        outcome: &LightingOutcome,
        (baseline, readback): (Option<LightingReading>, Option<LightingReading>),
        request: Option<&Request>,
        fresh: &Arc<dyn Fresh>,
    ) {
        let written = matches!(
            outcome,
            LightingOutcome::Written | LightingOutcome::Mismatched { .. }
        );
        let (wanted_lit, logo) = match request {
            Some(Request::Lit { logo, .. }) => (true, *logo),
            Some(Request::Off(target)) => (false, target.logo),
            None => (false, None),
        };
        let ownership = &self.lighting.ownership;
        if latches(
            baseline,
            readback,
            wanted_lit,
            (fresh.beside_competitor(), ownership.own_off.get()),
            logo.filter(|_| written),
        ) && self.set_lighting_drift(true)
        {
            self.lighting.republish.set(true);
        }
        ownership.observe_own_off(outcome, request.map(|_| wanted_lit), (baseline, readback));
    }

    /// A lighting request the user made applied (managed's `afterApply` of
    /// `SetLightingOverrideAsync` and `StepKeyboardBrightnessAsync`): it owns
    /// the renderer explicitly while it is lit and drawn, and acknowledges any
    /// external change (`AcknowledgeIntentionalWithoutReadback`).
    pub(super) fn lighting_request_applied(&self, lit: bool) {
        let lighting = &self.lighting;
        // What it applied supersedes any pending restore (managed
        // `UpdateOwnedLightingSnapshot`), an Off as well as a lit one.
        lighting.pending.borrow_mut().take();
        lighting
            .ownership
            .set_explicit(lit && lighting.renderer().is_some());
        lighting.ownership.pause.set(None);
        lighting.confirmed();
        self.clear_lighting_drift();
    }

    /// Sets the latch, publishing the change.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn latch_lighting_drift(&self) {
        if self.set_lighting_drift(true) {
            self.lighting.republish.set(true);
        }
    }

    /// Clears the latch (an applied request or recovery, or the policy
    /// enabled), publishing the change.
    pub(super) fn clear_lighting_drift(&self) {
        if self.set_lighting_drift(false) {
            self.lighting.republish.set(true);
        }
    }

    /// The capture of an automatic lighting writer for `sid`'s `session`,
    /// and managed's yield decision. The saved override policy is read
    /// under the operation gate, which every policy change also holds, so it
    /// cannot change before the write: on, the capture admits a present
    /// competing controller (`Capture::Lighting { beside_controller }`, Q2);
    /// off, a competitor refuses it and the refusal names whether a
    /// controller or only a warning was seen. `frame` captures a stream's
    /// clean reading instead (`Capture::Frame`, `Capture::BesideFrame`).
    /// Only fatal admission evidence is an error.
    pub(super) fn capture_automatic(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn crate::installed::readiness::mailbox_read::ReadCustody>,
        frame: bool,
    ) -> io::Result<Automatic> {
        self.capture_as(sid, session, custody, frame, self.lighting_drifted())
    }

    /// `capture_automatic` for the lighting step of a reconciliation
    /// (`lighting_step.rs`). `over_drift` applies over lighting that changed
    /// outside OpenBlade; another controller still yields it.
    pub(super) fn capture_following(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn crate::installed::readiness::mailbox_read::ReadCustody>,
        over_drift: bool,
    ) -> io::Result<Automatic> {
        let latched = !over_drift && self.lighting_drifted();
        self.capture_as(sid, session, custody, false, latched)
    }

    fn capture_as(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn crate::installed::readiness::mailbox_read::ReadCustody>,
        frame: bool,
        latched: bool,
    ) -> io::Result<Automatic> {
        let storage = match self.preferences_storage(sid, session, custody.clone()) {
            Ok(storage) => storage,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => return Ok(Automatic::Refused(error)),
        };
        match saved_override(&storage)? {
            Ok(always_override) => {
                self.capture_under(sid, session, custody, frame, (always_override, latched))
            }
            Err(error) => Ok(Automatic::Refused(error)),
        }
    }

    /// `capture_automatic` under the override policy its caller already
    /// read under the same gate (`restore_lighting`). A capture that admits
    /// the write ends any pause episode, so the next pause publishes again.
    fn capture_under(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn crate::installed::readiness::mailbox_read::ReadCustody>,
        frame: bool,
        (always_override, latched): (bool, bool),
    ) -> io::Result<Automatic> {
        let capture = match (frame, always_override) {
            (false, beside_controller) => Capture::Lighting { beside_controller },
            (true, false) => Capture::Frame,
            (true, true) => Capture::BesideFrame,
        };
        let mut decision = Yield {
            always_override,
            latched,
            explicit: self.lighting.ownership.explicit(),
            ..Yield::default()
        };
        match self.capture_lighting(sid, session, custody, capture) {
            Ok(_) if decision.yields() => Ok(Automatic::Yield(decision)),
            Ok((storage, fresh)) => {
                fresh.verify_health()?;
                self.lighting.ownership.pause.set(None);
                Ok(Automatic::Write(storage, fresh))
            }
            Err(error) if is_fatal_admission(&error) => Err(error),
            // Only a policy-off capture refuses a competitor.
            Err(error) if is_competing_controller(&error) => {
                decision.controller = controller_named(&error);
                decision.warning = !decision.controller;
                Ok(Automatic::Yield(decision))
            }
            Err(error) => Ok(Automatic::Refused(error)),
        }
    }

    /// Managed `RelinquishLightingOwnershipCoreAsync`: ends the renderer
    /// without a write and forgets the restore candidates and the explicit
    /// ownership. `None` when there was nothing to forget, otherwise whether a
    /// renderer was owned.
    pub(super) fn forget_renderer(&self) -> Option<bool> {
        let lighting = &self.lighting;
        let owned = lighting.renderer().is_some();
        let remembered = owned
            || lighting.pending.borrow().is_some()
            || lighting.recovery.borrow().is_some()
            || lighting.faulted.get();
        if !remembered {
            return None;
        }
        // `retire` forgets the recovery with the fault.
        lighting.retire();
        lighting.pending.borrow_mut().take();
        lighting.ownership.released();
        lighting.republish.set(true);
        Some(owned)
    }

    /// Managed's relinquish or pause for `decision`. A relinquish ends the
    /// renderer without a write and forgets the restore candidate and the
    /// explicit ownership, and publishes managed's yield message when it
    /// released anything; a pause keeps them, withdraws an animated
    /// renderer's clean reading, so no frame is written until a tick admits
    /// one again, and publishes the pause message once per episode. With the
    /// policy off a named controller always relinquishes (the module's first
    /// deviation). Returns whether a renderer is still owned.
    pub(super) fn yield_lighting(&self, decision: Yield) -> bool {
        let lighting = &self.lighting;
        let ownership = &lighting.ownership;
        if decision.controller {
            ownership.set_yielded(true);
        }
        if decision.relinquishes() || (decision.yields() && decision.controller) {
            if let Some(owned) = self.forget_renderer() {
                ownership.notify(decision.yield_message(owned));
            }
            return false;
        }
        self.withdraw_stream_clean();
        let message = decision.pause_message();
        if ownership.pause.replace(Some(message)) != Some(message) {
            ownership.notify(message);
        }
        lighting.renderer().is_some()
    }

    /// One lighting request's competitor refusal (managed refreshes the
    /// controller presence and relinquishes before each request,
    /// 16235-16262): the request keeps native's refusal before the store, and
    /// what it remembers yields as the tick's would, decided from the saved
    /// override policy (`saved_override`). With the policy on nothing yields,
    /// as the automatic writers write beside the competitor; an unreadable
    /// policy counts as off. Managed yields nothing while a laptop-control
    /// record is pending or Fan Stop blocks hardware (16239-16242), the
    /// pauses `write_pause` reads. Only fatal admission evidence is an error.
    pub(super) fn yield_on_refusal(
        &self,
        reader: &ReadSource,
        (sid, session): (&str, u32),
        error: &io::Error,
    ) -> io::Result<()> {
        if !is_competing_controller(error) || self.write_pause(reader).is_some() {
            return Ok(());
        }
        let always_override = match self.preferences_storage(sid, session, reader.custody()) {
            Ok(storage) => saved_override(&storage)?.unwrap_or(false),
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => false,
        };
        let controller = controller_named(error);
        let decision = Yield {
            always_override,
            latched: self.lighting_drifted(),
            controller,
            warning: !controller,
            explicit: self.lighting.ownership.explicit(),
        };
        if decision.yields() {
            self.yield_lighting(decision);
        }
        Ok(())
    }

    /// Managed's periodic `RestoreLightingRendererAsync` (14428-14727), on
    /// the origin tick under the gate the tick holds, in managed's order:
    ///
    /// 1. a pause or the low-power gate returns; a delegated keyboard drops
    ///    the candidate;
    /// 2. the candidate: the pending one for the console pair (one a change
    ///    armed beside a controller ends with the policy), or, with the
    ///    policy on and the latch set, the correction
    ///    `LastKnownLighting ?? desired`;
    /// 3. any suppression returns without a write;
    /// 4. a yield relinquishes or pauses (`yield_lighting`). While a write in
    ///    doubt holds automatic lighting back (`lighting_held_here`) the
    ///    candidate is kept and nothing is published, as managed returns
    ///    (14526-14529), so the reply that says what to do stays. The pass
    ///    then only reads that write once (`Ownership::reads`), and asks for
    ///    no class;
    /// 5. an unclassified power class keeps the candidate, and so does a pass
    ///    that waits because the device did not answer the last ones
    ///    (`step_spacing`), which asks for no class;
    /// 6. an Off candidate writes only if the keyboard does not read Off;
    /// 7. an owned renderer is kept unless this is a correction or a change's
    ///    new lighting (managed
    ///    keeps any owned renderer, 14561-14571);
    /// 8. the candidate is applied, forced with the policy on.
    ///
    /// The candidate is consumed before the write. A write refused before
    /// submission owes it again (Deferred); one that failed or may have been
    /// submitted publishes `Faulted` and is not retried, and an uncertain one
    /// latched the doubt, which the next request resolves read-only. Only
    /// fatal admission evidence is an error.
    pub(super) async fn restore_lighting(
        &self,
        mailbox: &MailboxSource,
        now: Instant,
    ) -> io::Result<()> {
        verify_retained_failure(&self.fatal)?;
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(());
        };
        let lighting = &self.lighting;
        if self.write_pause(reader).is_some() || self.lighting_low_power() {
            return Ok(());
        }
        let Some((sid, session)) = self.console.get().and_then(|read| read()) else {
            return Ok(());
        };
        reader.custody().verify_integrity()?;
        let storage = match self.preferences_storage(&sid, session, reader.custody()) {
            Ok(storage) => storage,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => return Ok(()),
        };
        let pending = lighting
            .pending
            .borrow()
            .as_ref()
            .filter(|pending| pending.restores_for(&sid, session))
            .cloned();
        match storage.lighting_delegated() {
            Ok(false) => {}
            Ok(true) => {
                lighting.pending.borrow_mut().take();
                return Ok(());
            }
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => return Ok(()),
        }
        let Ok(always_override) = saved_override(&storage)? else {
            return Ok(());
        };
        let change = pending.as_ref().is_some_and(|pending| pending.change);
        if change && !always_override {
            lighting.pending.borrow_mut().take();
            return Ok(());
        }
        let correction = always_override && self.lighting_drifted();
        // `None` is the desired lighting `apply_target` resolves at the
        // classified power.
        let requested = match &pending {
            Some(pending) => pending.settings.clone(),
            None if correction => match storage.last_known_lighting() {
                Ok(remembered) => remembered,
                Err(error) if is_fatal_admission(&error) => return Err(error),
                Err(_) => return Ok(()),
            },
            None => return Ok(()),
        };
        if lighting.suppressions.get().any() {
            return Ok(());
        }
        let held = self.lighting_held_here(&storage);
        let policy = (always_override, self.lighting_drifted());
        let (storage, fresh) =
            match self.capture_under(&sid, session, reader.custody(), false, policy)? {
                Automatic::Write(storage, fresh) => (storage, fresh),
                Automatic::Yield(decision) => {
                    self.yield_lighting(decision);
                    return Ok(());
                }
                Automatic::Refused(_) => {
                    if !held {
                        lighting.ownership.notify(policy::RESTORE_DEFERRED);
                    }
                    return Ok(());
                }
            };
        let before = reader.answers();
        let deadline = Instant::now() + RESTORE_BUDGET;
        if lighting.latched() {
            let reads = &lighting.ownership.reads;
            if reads.waits(before, now) {
                return Ok(());
            }
            let read = self
                .resolve_lighting_doubt(reader, storage, fresh, deadline)
                .await?;
            let (brightness, logo) = read.reading();
            reader.record_lighting(brightness, logo);
            lighting.republish.set(true);
            if lighting.latched() {
                reads.failed(PERIODIC, before, reader.answers(), now);
            } else {
                reads.answered();
                lighting.ownership.due_now();
            }
            return Ok(());
        }
        if held {
            return Ok(());
        }
        let spacing = &lighting.ownership.spacing;
        if spacing.waits(before, now) {
            return Ok(());
        }
        let power = match self
            .classify_power(reader, &storage, &fresh, deadline)
            .await?
        {
            Ok(power) => power,
            Err(_) => {
                spacing.failed(PERIODIC, before, reader.answers(), now);
                return Ok(());
            }
        };
        // Consumed before the write; another pair's candidate stays.
        let carried = pending.and_then(|_| lighting.pending.borrow_mut().take());
        if !correction && !change && lighting.renderer().is_some() {
            spacing.answered();
            return Ok(());
        }
        let off = requested
            .as_ref()
            .is_some_and(|settings| settings.effect == LightingEffect::OFF);
        let (lit, permit) = self
            .apply_target(
                reader,
                (storage, fresh),
                (&sid, session),
                power,
                always_override && !off,
                deadline,
                requested,
            )
            .await?;
        let outcome = permit.map(|permit| permit.job.outcome());
        if lit.outcome.status == APPLIED {
            spacing.answered();
            lighting.ownership.notify(policy::RESTORE_APPLIED);
        } else if outcome.as_ref().is_none_or(unsent) {
            // Refused before submission: still owed.
            spacing.failed(PERIODIC, before, reader.answers(), now);
            if let Some(carried) = carried {
                *lighting.pending.borrow_mut() = Some(carried);
            }
            lighting.ownership.notify(policy::RESTORE_DEFERRED);
        } else {
            lighting.faulted.set(lighting.renderer().is_none());
            lighting.ownership.notify(policy::RESTORE_FAILED);
        }
        lighting.republish.set(true);
        Ok(())
    }
}

/// A pending restore as the tests read it: its pair, whether it carries its
/// own settings, and whether a lifecycle boundary armed it.
#[cfg(test)]
type PendingForTests = (Option<(String, u32)>, bool, bool);

#[cfg(test)]
impl Runtime {
    /// Arms a lifecycle restore of `settings` for the pair.
    pub(in super::super::super) fn arm_restore_for_tests(
        &self,
        sid: &str,
        session: u32,
        settings: LightingSettings,
    ) {
        *self.lighting.pending.borrow_mut() = Some(Pending {
            pair: Some((sid.into(), session)),
            settings: Some(settings),
            lifecycle: true,
            change: false,
        });
    }
    /// Whether a pending restore is owed.
    pub(in super::super::super) fn restore_pending_for_tests(&self) -> bool {
        self.lighting.pending.borrow().is_some()
    }
    /// The pending restore: its pair, whether it carries its own settings,
    /// and whether a lifecycle boundary armed it.
    pub(in super::super::super) fn pending_restore_for_tests(&self) -> Option<PendingForTests> {
        self.lighting.pending.borrow().as_ref().map(|pending| {
            (
                pending.pair.clone(),
                pending.settings.is_some(),
                pending.lifecycle,
            )
        })
    }
    /// Whether the user's request owns the renderer explicitly.
    pub(in super::super::super) fn explicit_lighting_for_tests(&self) -> bool {
        self.lighting.ownership.explicit()
    }
    /// The pause message of the current pause episode, if any.
    pub(in super::super::super) fn lighting_pause_for_tests(&self) -> Option<&'static str> {
        self.lighting.ownership.pause.get()
    }
    /// The message the next origin step publishes, without taking it.
    pub(in super::super::super) fn lighting_notice_for_tests(&self) -> Option<&'static str> {
        self.lighting.ownership.notice.get()
    }
    /// Whether the lighting latch is set.
    pub(in super::super::super) fn lighting_drifted_for_tests(&self) -> bool {
        self.lighting_drifted()
    }
    /// Sets the lighting latch, as a lighting job's evidence does.
    pub(in super::super::super) fn latch_lighting_drift_for_tests(&self) {
        self.set_lighting_drift(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(brightness: u8, logo: Option<LogoMode>) -> LightingReading {
        LightingReading {
            brightness: Some(brightness),
            logo,
        }
    }

    #[test]
    fn only_an_attributed_off_or_another_logo_latches() {
        let off = Some(reading(0, None));
        let lit = Some(reading(100, None));
        let (alone, beside, own_off) = ((false, false), (true, false), (true, true));
        // An Off with no competitor is unattributed, wanted lit or not.
        assert!(!latches(off, lit, true, alone, None));
        // Off beside a competitor before a job that wanted lit.
        assert!(latches(off, lit, true, beside, None));
        // The same Off, when OpenBlade wrote it, is its own baseline.
        assert!(!latches(off, lit, true, own_off, None));
        // Off beside a competitor when OpenBlade wanted Off.
        assert!(!latches(off, off, false, beside, None));
        // A lit baseline is no evidence; an Off readback alone is not either.
        assert!(!latches(lit, off, true, beside, None));
        // A readback after a write that shows another logo.
        let [first, second] = [LogoMode::Static, LogoMode::Off];
        let shown = |logo| Some(reading(100, Some(logo)));
        assert!(latches(lit, shown(second), true, alone, Some(first)));
        assert!(latches(lit, shown(second), true, own_off, Some(first)));
        assert!(!latches(lit, shown(first), true, alone, Some(first)));
        // An unread logo is no evidence.
        assert!(!latches(lit, lit, true, alone, Some(first)));
    }

    #[test]
    fn the_restore_runs_every_thirtieth_tick_and_stays_due_until_run() {
        let ownership = Ownership::default();
        for _ in 1..RESTORE_TICKS {
            assert!(!ownership.tick(None));
        }
        assert!(ownership.tick(None));
        // A tick that found the gate held leaves it due.
        assert!(ownership.tick(None));
        ownership.ran();
        assert!(!ownership.tick(None));
    }

    #[test]
    fn a_new_low_power_generation_makes_the_restore_due_at_once() {
        let ownership = Ownership::default();
        // The first tick reads its generation; it is not a change.
        assert!(!ownership.tick(Some(4)));
        assert!(!ownership.tick(Some(4)));
        // A suspend, then a resume: each is due at once.
        assert!(ownership.tick(Some(5)));
        ownership.ran();
        assert!(!ownership.tick(Some(5)));
        assert!(ownership.tick(Some(6)));
        ownership.ran();
        // An unreadable gate is a generation too.
        assert!(ownership.tick(None));
    }

    #[test]
    fn only_a_confirmed_off_openblade_wrote_is_its_own_until_something_lights_it() {
        use LightingOutcome::{Mismatched, Observed, Refused, Rendered, Written};
        let (off, lit) = (Some(reading(0, None)), Some(reading(100, None)));
        let mismatched = Mismatched {
            failure: "",
            restored: Some(true),
        };
        // From a set or a cleared flag, what one job leaves it.
        let after = |owned: bool, outcome: &LightingOutcome, wanted_lit, readings| {
            let ownership = Ownership::default();
            ownership.own_off.set(owned);
            ownership.observe_own_off(outcome, wanted_lit, readings);
            ownership.own_off.get()
        };
        for owned in [false, true] {
            // An Off whose final reading confirms Off is OpenBlade's.
            assert!(after(owned, &Written, Some(false), (lit, off)));
            // An Off the firmware ignored, or one no reading confirmed,
            // claims nothing.
            assert!(!after(owned, &mismatched, Some(false), (lit, None)));
            assert!(!after(owned, &Written, Some(false), (lit, lit)));
            // A lit job that may have lit the keyboard ends it, read or not.
            for outcome in [&Rendered, &Written, &mismatched] {
                assert!(!after(owned, outcome, Some(true), (off, None)));
            }
            // A job that sent nothing and read the keyboard lit ends it.
            assert!(!after(owned, &Refused, Some(false), (lit, None)));
            assert!(!after(owned, &Observed, None, (lit, lit)));
            // An Off only read, or nothing read, keeps it.
            assert_eq!(after(owned, &Observed, Some(false), (off, off)), owned);
            assert_eq!(after(owned, &Refused, Some(true), (off, None)), owned);
            assert_eq!(after(owned, &Refused, Some(true), (None, None)), owned);
        }
    }

    #[test]
    fn a_job_that_submitted_nothing_keeps_the_candidate() {
        assert!(unsent(&LightingOutcome::Refused));
        assert!(unsent(&LightingOutcome::Unclassified));
        assert!(!unsent(&LightingOutcome::Interrupted));
        assert!(!unsent(&LightingOutcome::Written));
        assert!(!unsent(&LightingOutcome::Rendered));
    }
}
