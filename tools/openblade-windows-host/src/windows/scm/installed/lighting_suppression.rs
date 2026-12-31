//! Managed's lighting suppression and external-override policy on exact
//! RZ09-0581 (slice L4b): `setLightingSuppression`,
//! `setExternalLightingOverridePolicy`, the console display's own
//! suppression and the rules that keep the suppression set honest. The table
//! and the ladders are `openblade_domain::lighting_policy`; this module owns
//! the locks, the stores and the order of the exchanges. It names no report,
//! setter or job: every write is `Runtime::apply_at`, the one apply the
//! lighting job owner exposes.
//!
//! | Managed | Native |
//! |---|---|
//! | `SetLightingSuppressionAsync` 5180-5317 | `suppression_locked`, the same ladder |
//! | `SetExternalLightingOverridePolicyAsync` 4678-4747 | `set_external_override_policy` |
//! | `ReportConsoleDisplayState` and the DisplayOff and DisplayOn triggers (`ServiceLifecycleRefreshLoop` 121-162) | `observe_console_display`, on the origin tick |
//! | `RecordLightingSuppressionBlockedByPowerClassification` (20562) | `refuse_unsent`, for the Service's own display report |
//! | `ApplyLightingSuppressionDeferredByPowerClassificationAsync` (20588) | `apply_owed_display`, before the restore pass |
//! | `lightingSuppressions.Clear()` at an activation (1710) | `lighting_activated`, on the lifecycle tick |
//! | `AdoptDisplayOffSuppressionForPowerSource` (20449) | `adopt_display_off`, in the lighting step of a power change (`lighting_step`) and when `setLightingOverride` resolves its lighting |
//! | `RemoveDisabledLightingSuppressions` (20485) | `after_profile_save`, which removes them and restores |
//!
//! Differences from managed, each in `docs/windows-native-lighting.md`:
//!
//! - A competing controller is refused by the write capture, so a request
//!   that managed would apply beside one (the override policy on) is
//!   recorded as managed records it for a yielding policy: Stored,
//!   "without changing externally controlled lighting".
//! - Without the restore slice a power change runs no lighting step, and the
//!   display-off adoption runs at the next lighting evaluation.
//! - The independent-lighting reply (5278-5289) is unreachable: the exact
//!   model has no independent lighting contract.
//! - The Service's own display transitions publish with the next status
//!   read, which carries every public member.
use super::*;
use crate::installed::readiness::thermal_mutation::profiles::Updated;
// The restore slice's automatic capture tells these apart itself.
#[cfg(not(feature = "service-lighting-restore-v1"))]
use crate::installed::readiness::thermal_mutation::{is_competing_controller, is_locked_session};
use crate::installed::readiness::thermal_storage::{
    Foreground, PreferencesSave, QUARANTINE_BLOCKED,
};
use openblade_domain::automation::UNCLASSIFIED_EXTERNAL;
use openblade_domain::lighting_policy::{
    self as policy, Edge, Next, PowerPolicy, Reply, SuppressionReason,
};

fn reply(reply: Reply) -> Outcome {
    Outcome {
        status: reply.status as u8,
        message: reply.message.into(),
    }
}

/// Managed `PublishScopedUnavailable` for an adapter that fresh evidence
/// does not classify (5233-5241).
const UNCLASSIFIED: &str = "Hardware application was not confirmed. The external power adapter could not be classified; lighting power policy writes are blocked.";
/// The saved policy of a request in standby: nothing is applied there.
const POLICY_DEFERRED: &str =
    "The preference was saved. The last lighting effect is not reapplied during standby.";

/// Who asked for a suppression change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    /// The Session Agent, which asks again after a refusal.
    Agent,
    /// The Service's own console display transition, which the origin tick
    /// consumed as it read it: no one asks again.
    #[cfg(feature = "service-profile-triggers-v1")]
    Display,
}

/// Lets a request that can only be refused softly keep its fatal errors: an
/// error that is not fatal admission evidence becomes the refusal.
macro_rules! soft {
    ($result:expr) => {
        match $result {
            Ok(value) => value,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => return Ok(Lit::refused(unavailable(&error))),
        }
    };
}

impl Runtime {
    /// Whether the suppressions make the hardware desired lighting Off, after
    /// adopting a display-off report the profile at the last classified power
    /// enables.
    pub(super) fn suppressed(&self, storage: &Storage) -> io::Result<bool> {
        self.adopt_at(storage, None)?;
        Ok(self.lighting.suppressions.get().any())
    }

    /// Managed `AdoptDisplayOffSuppressionForPowerSource`. The profile is read
    /// only while a display-off report is waiting to be adopted.
    pub(super) fn adopt_at(&self, storage: &Storage, power: Option<i32>) -> io::Result<()> {
        let mut state = self.lighting.suppressions.get();
        if !state.display_reported_off() || state.contains(SuppressionReason::DisplayOff) {
            return Ok(());
        }
        if state.adopt_display_off(self.power_policy(storage, power)?) {
            self.lighting.suppressions.set(state);
        }
        Ok(())
    }

    /// Managed `Profiles.LightingPowerPolicyFor(Automation.PowerSource)`: the
    /// base profile's policy at `power`, or at the last classified class.
    /// Without a class or a saved policy it is disabled, as managed's
    /// `ExternalUnknown` is.
    fn power_policy(&self, storage: &Storage, power: Option<i32>) -> io::Result<PowerPolicy> {
        let power = match power {
            Some(power) => Some(power),
            None => storage.last_power()?,
        };
        let Some(power) = power else {
            return Ok(PowerPolicy::default());
        };
        let layer = storage.profile_layer(&Foreground::default())?;
        Ok(layer
            .at(power)?
            .and_then(|resolution| resolution.profile.lighting_power_policy)
            .map(|saved| PowerPolicy {
                display_off: saved.turn_off_when_display_turns_off,
                idle_timeout: saved.idle_timeout_minutes.is_some(),
            })
            .unwrap_or_default())
    }

    /// Managed `UpdateProfilesAsync` after a profile save (2145, 2182-2210):
    /// `RemoveDisabledLightingSuppressions`, and when that left no reason
    /// held, the lighting restore under the full admission and the writers'
    /// gate. `saved` is the save's reply, a reconciliation's included.
    ///
    /// A restore that is not Applied replies Stored (a Failed reply stays
    /// Failed, as managed's combined result keeps it) with " Lighting restore
    /// result: ..." added: after the plain storage-only reply it reads
    /// "Profiles were stored. Lighting restore result: ...", and a reply that
    /// carries its own message (a reconciliation's) keeps that message. The
    /// confirmed lighting members the restore read are returned for the
    /// status the save publishes.
    ///
    /// Native differs from managed here. Managed restores unless the save
    /// changed the active application's intent (`activeApplicationIntentChanged`),
    /// because its transition then restores lighting itself. Native removes
    /// the reasons after its reconciliation, whose lighting step still found
    /// them held and kept the keyboard Off, so the restore always runs,
    /// except where it must not be attempted: a reconciliation that left a
    /// write in doubt (`Storage::pending`, as `thermal_mutation::write_pause`),
    /// a save whose deadline has passed (the restore would wait on a dropped
    /// step's worker under the gate) and the low-power gate. Each leaves the
    /// removal owed (`Suppressions::owe_removed`), so the Agent's next release
    /// applies it under its own admission, as managed continues a deferred
    /// lighting step; the reply is the save's own. A save beside another
    /// controller (`Saveable::beside_controller`) removes the reason and owes
    /// nothing, in low power too: managed yields to it before it applies or
    /// defers the restore (`ShouldYieldAutomaticLighting`), so nothing is
    /// written once it leaves. A profile the store cannot
    /// read leaves the set as it is, a restore that cannot be admitted
    /// (another controller, a locked session) leaves the keyboard as it is,
    /// and so does an adapter that fresh evidence does not classify, because
    /// managed restores only at PluggedIn, Battery or UsbC.
    pub(in super::super::super) async fn after_profile_save(
        &self,
        mailbox: &MailboxSource,
        who: (&str, u32),
        storage: &Storage,
        deadline: Instant,
        beside_controller: bool,
        saved: Updated,
    ) -> io::Result<Updated> {
        let mut state = self.lighting.suppressions.get();
        if !state.any() {
            return Ok(saved);
        }
        match self.power_policy(storage, None) {
            Ok(policy) if state.remove_disabled(policy) => self.lighting.suppressions.set(state),
            Err(error) if is_fatal_admission(&error) => return Err(error),
            _ => return Ok(saved),
        }
        if state.any() {
            return Ok(saved);
        }
        if beside_controller {
            return Ok(saved);
        }
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(saved);
        };
        if storage.pending() || Instant::now() >= deadline || self.lighting_low_power() {
            state.owe_removed();
            self.lighting.suppressions.set(state);
            return Ok(saved);
        }
        let (sid, session) = who;
        let (storage, fresh) = match self.capture_intent(sid, session, reader.custody()) {
            Ok(captured) => captured,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => return Ok(saved),
        };
        fresh.verify_health()?;
        let restored = match self
            .lighting_write_gate(reader, &storage, &fresh, deadline)
            .await?
        {
            Some(refused) => refused,
            None => match self
                .classify_power(reader, &storage, &fresh, deadline)
                .await?
            {
                Ok(UNCLASSIFIED_EXTERNAL) => return Ok(saved),
                Ok(power) => {
                    self.apply_at(reader, storage, fresh, who, power, true, deadline)
                        .await?
                }
                Err(outcome) => Lit::refused(outcome),
            },
        };
        let reading = restored.reading();
        if restored.outcome.status == APPLIED {
            return Ok(Updated { reading, ..saved });
        }
        let result = restored.outcome.message;
        let (status, message) = if saved.plain {
            (
                STORED,
                format!("Profiles were stored. Lighting restore result: {result}"),
            )
        } else {
            let status = if saved.outcome.status == FAILED {
                FAILED
            } else {
                STORED
            };
            (
                status,
                format!(
                    "{} Lighting restore result: {result}",
                    saved.outcome.message
                ),
            )
        };
        Ok(Updated {
            outcome: Outcome { status, message },
            reading,
            ..saved
        })
    }

    /// Managed `lightingSuppressions.Clear()` at a user activation (1710).
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(in super::super::super) fn lighting_activated(&self) {
        let mut state = self.lighting.suppressions.get();
        state.clear();
        self.lighting.suppressions.set(state);
    }

    /// Managed `history.RecordSummary(Stored, message)`.
    fn record_stored(&self, message: &str) {
        #[cfg(feature = "service-diagnostics-export-v1")]
        self.diagnostic_history.record_summary("Stored", message);
        #[cfg(not(feature = "service-diagnostics-export-v1"))]
        let _ = message;
    }

    /// Records `reason` as `suppressed` without a write, and replies
    /// `deferred` (5217-5230, 5246-5262).
    fn defer_suppression(
        &self,
        reason: SuppressionReason,
        suppressed: bool,
        deferred: Reply,
    ) -> Lit {
        let before = self.lighting.suppressions.get();
        let mut state = before;
        if state.contains(reason) != suppressed {
            state.defer(reason, suppressed);
        }
        self.lighting.suppressions.set(state);
        self.record_stored(deferred.message);
        Lit {
            outcome: reply(deferred),
            publish: state != before,
            confirmation: LightingConfirmation::default(),
        }
    }

    /// Managed `SetLightingSuppressionAsync`.
    pub(in super::super::super) async fn set_lighting_suppression(
        &self,
        mailbox: &MailboxSource,
        caller: Caller,
        sid: &str,
        request: (SuppressionReason, bool),
        deadline: Instant,
    ) -> io::Result<Lit> {
        let _serial = self.gate.lock().await;
        verify_retained_failure(&self.fatal)?;
        if caller.logon != Logon::Interactive || caller.control_session != Some(caller.session) {
            return Ok(Lit::refused(Outcome::blocked(ACTIVE_USER)));
        }
        self.suppression_locked(
            mailbox,
            (sid, caller.session),
            Asked::Agent,
            request,
            deadline,
        )
        .await
    }

    /// Answers a request refused before anything was submitted: its write
    /// capture was refused, or its adapter could not be classified. The
    /// Agent's leaves the table as it was, since the Agent asks again. The
    /// Service's own display report has no one to repeat it, so its change is
    /// recorded, as managed's `RecordLightingSuppressionBlockedByPowerClassification`
    /// records it, and an aggregate edge owes the write. With the restore
    /// slice the Service then makes that write itself (`apply_owed_display`);
    /// without it the next policy request does. Dropped instead, a display-on
    /// would leave the display-off reason held, at which every restore stops.
    fn refuse_unsent(
        &self,
        asked: Asked,
        (reason, suppressed): (SuppressionReason, bool),
        outcome: Outcome,
    ) -> Lit {
        if asked == Asked::Agent {
            return Lit::refused(outcome);
        }
        let before = self.lighting.suppressions.get();
        let mut state = before;
        if state.contains(reason) != suppressed {
            state.defer(reason, suppressed);
        }
        self.lighting.suppressions.set(state);
        #[cfg(feature = "service-lighting-restore-v1")]
        self.lighting.display_owed.set(state.write_pending());
        Lit {
            publish: state != before,
            ..Lit::refused(outcome)
        }
    }

    /// The suppression ladder under the operation gate, for the pair `who`.
    /// The order is managed's: delegation, an already current state, a policy
    /// the profile does not enable, the low-power gate, power classification,
    /// a yield to another controller, then the change and the apply.
    async fn suppression_locked(
        &self,
        mailbox: &MailboxSource,
        who: (&str, u32),
        asked: Asked,
        request: (SuppressionReason, bool),
        deadline: Instant,
    ) -> io::Result<Lit> {
        let (sid, session) = who;
        let (reason, suppressed) = request;
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(Lit::refused(Outcome::blocked(CUSTODY)));
        };
        reader.custody().verify_integrity()?;
        let storage = soft!(self.preferences_storage(sid, session, reader.custody()));
        reader.retain_policy(self.thermal_policy(sid.into(), session, reader.custody()));
        if soft!(storage.lighting_delegated()) {
            return Ok(Lit::refused(Outcome::blocked(DELEGATED)));
        }
        let configured =
            policy::suppression_configured(soft!(self.power_policy(&storage, None)), reason);
        if let Some(refusal) = policy::suppression_refusal(
            self.lighting.suppressions.get(),
            reason,
            suppressed,
            configured,
        ) {
            return Ok(Lit::refused(reply(refusal)));
        }
        if self.lighting_low_power() {
            return Ok(self.defer_suppression(
                reason,
                suppressed,
                policy::SUPPRESSION_DEFERRED_LOW_POWER,
            ));
        }
        // The automatic lighting capture: the console session's own change is
        // written while it is locked, as managed writes it, and the user's
        // override policy admits a present controller (Q2). Without it,
        // another controller's presence is managed's yield, which records the
        // change and applies nothing.
        #[cfg(feature = "service-lighting-restore-v1")]
        let (storage, fresh) =
            match self.capture_automatic(sid, session, reader.custody(), false)? {
                super::restore::Automatic::Write(storage, fresh) => (storage, fresh),
                super::restore::Automatic::Yield(_) => {
                    return Ok(self.defer_suppression(
                        reason,
                        suppressed,
                        policy::SUPPRESSION_DEFERRED_EXTERNAL,
                    ));
                }
                super::restore::Automatic::Refused(error) => {
                    return Ok(self.refuse_unsent(asked, request, unavailable(&error)));
                }
            };
        // The write capture. Another controller's presence is managed's
        // yield, which records the change and applies nothing.
        #[cfg(not(feature = "service-lighting-restore-v1"))]
        let (storage, fresh) = match self.capture_intent(sid, session, reader.custody()) {
            Ok(captured) => captured,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) if is_competing_controller(&error) => {
                return Ok(self.defer_suppression(
                    reason,
                    suppressed,
                    policy::SUPPRESSION_DEFERRED_EXTERNAL,
                ));
            }
            // Managed admits the write whatever the session's lock; native's
            // write capture refuses a locked console, so the change is
            // recorded and owed, as a yield records it, and the next request
            // after the unlock applies it (documented deviation). Any other
            // refusal is its own reply (`refuse_unsent`).
            Err(error) if is_locked_session(&error) => {
                return Ok(self.defer_suppression(
                    reason,
                    suppressed,
                    policy::SUPPRESSION_DEFERRED_ADMISSION,
                ));
            }
            Err(error) => return Ok(self.refuse_unsent(asked, request, unavailable(&error))),
        };
        fresh.verify_health()?;
        // The writers' gate, before anything is classified or written: a
        // latched doubt is only resolved by a read, and replies managed's
        // pending refusal. The table keeps its change and owes no write, as
        // managed's does after a blocked apply.
        if let Some(refused) = self
            .lighting_write_gate(reader, &storage, &fresh, deadline)
            .await?
        {
            let before = self.lighting.suppressions.get();
            let mut state = before;
            if state.contains(reason) != suppressed {
                state.change(reason, suppressed);
            }
            self.lighting.suppressions.set(state);
            return Ok(Lit {
                publish: true,
                ..refused
            });
        }
        let power = match self
            .classify_power(reader, &storage, &fresh, deadline)
            .await?
        {
            Ok(power) => power,
            Err(outcome) => {
                let unclassified = outcome.message == UNCLASSIFIED_BLOCKED;
                let refused = if unclassified {
                    Outcome::blocked(UNCLASSIFIED)
                } else {
                    outcome
                };
                return Ok(self.refuse_unsent(asked, request, refused));
            }
        };
        let before = self.lighting.suppressions.get();
        let mut state = before;
        let edge = if state.contains(reason) == suppressed {
            Edge {
                was: state.any(),
                is: state.any(),
            }
        } else {
            state.change(reason, suppressed)
        };
        // Managed `UsesIndependentLighting`: the exact model has no
        // independent lighting contract, so no intent is unmanaged.
        let next = policy::suppression_next(state, edge, false);
        match next {
            Next::Unmanaged => state.settled(),
            Next::Updated | Next::Apply => {}
        }
        self.lighting.suppressions.set(state);
        let stored = |message: Reply| Lit {
            outcome: reply(message),
            publish: state != before,
            confirmation: LightingConfirmation::default(),
        };
        match next {
            Next::Unmanaged => {
                self.record_stored(policy::SUPPRESSION_UNMANAGED.message);
                Ok(stored(policy::SUPPRESSION_UNMANAGED))
            }
            Next::Updated => Ok(stored(policy::SUPPRESSION_UPDATED)),
            Next::Apply => {
                // This is the attempt an earlier refusal owed.
                #[cfg(feature = "service-lighting-restore-v1")]
                self.lighting.display_owed.set(false);
                let mut lit = self
                    .apply_at(reader, storage, fresh, who, power, true, deadline)
                    .await?;
                if lit.outcome.status == APPLIED {
                    let mut state = self.lighting.suppressions.get();
                    state.applied();
                    self.lighting.suppressions.set(state);
                    lit.outcome = reply(policy::suppression_applied(state.any()));
                }
                lit.publish = true;
                Ok(lit)
            }
        }
    }

    /// Managed `SetExternalLightingOverridePolicyAsync`: the saved
    /// preference, then the reapply of the desired lighting for an enable or
    /// the release of the renderer for a disable. The message is the status
    /// message of the saved preference, when it changed.
    pub(in super::super::super) async fn set_external_override_policy(
        &self,
        mailbox: &MailboxSource,
        caller: Caller,
        sid: &str,
        enabled: bool,
        deadline: Instant,
    ) -> io::Result<(Lit, Option<&'static str>)> {
        let _serial = self.gate.lock().await;
        verify_retained_failure(&self.fatal)?;
        let refused = |outcome: Outcome| Ok((Lit::refused(outcome), None));
        if caller.logon != Logon::Interactive || caller.control_session != Some(caller.session) {
            return refused(Outcome::blocked(ACTIVE_USER));
        }
        let MailboxSource::Reader(reader) = mailbox else {
            return refused(Outcome::blocked(CUSTODY));
        };
        reader.custody().verify_integrity()?;
        let session = caller.session;
        let storage = match self.preferences_storage(sid, session, reader.custody()) {
            Ok(storage) => storage,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => return refused(unavailable(&error)),
        };
        reader.retain_policy(self.thermal_policy(sid.into(), session, reader.custody()));
        let delegated = match storage.lighting_delegated() {
            Ok(delegated) => delegated,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => return refused(unavailable(&error)),
        };
        if let Some(refusal) = policy::override_policy_refusal(enabled, delegated) {
            return refused(reply(refusal));
        }
        let saved = match storage.save_lighting_preferences(|preferences| {
            let changed = preferences.always_override_external_lighting_changes != enabled;
            preferences.always_override_external_lighting_changes = enabled;
            changed
        }) {
            Ok(saved) => saved,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => {
                PreferencesSave::Rejected(format!("The requested intent was rejected: {error}"))
            }
        };
        let stored = match saved {
            PreferencesSave::Stored(_) => true,
            PreferencesSave::Unchanged(_) => false,
            PreferencesSave::Quarantined => return refused(Outcome::blocked(QUARANTINE_BLOCKED)),
            PreferencesSave::Rejected(message) => {
                return refused(Outcome {
                    status: FAILED,
                    message,
                });
            }
        };
        let message = stored.then(|| policy::override_policy_message(enabled));
        // Managed `AcknowledgeIntentionalWithoutReadback(Lighting)` when the
        // policy is enabled: the lighting latch clears.
        #[cfg(feature = "service-lighting-restore-v1")]
        let stored = stored | (enabled && self.set_lighting_drift(false));
        let done = |outcome: Outcome, publish: bool| {
            Ok((
                Lit {
                    outcome,
                    publish: publish || stored,
                    confirmation: LightingConfirmation::default(),
                },
                message,
            ))
        };
        if self.lighting_low_power() {
            // Managed refreshes the controller presence and relinquishes
            // lighting on a disable, which reads nothing in standby.
            return done(
                if enabled {
                    Outcome {
                        status: STORED,
                        message: POLICY_DEFERRED.into(),
                    }
                } else {
                    reply(policy::OVERRIDE_POLICY_DISABLED)
                },
                false,
            );
        }
        #[cfg(not(feature = "service-lighting-restore-v1"))]
        let captured = self.capture_intent(sid, session, reader.custody());
        // With the restore slice both go through the automatic lighting
        // capture, after the save: enabling reapplies beside a present
        // controller (Q2) and for the locked console session, and disabling
        // yields as managed's predicates say (`yield_lighting`).
        #[cfg(feature = "service-lighting-restore-v1")]
        let captured = {
            let owned = self.lighting.renderer().is_some();
            use super::restore::Automatic;
            match (
                enabled,
                self.capture_automatic(sid, session, reader.custody(), false)?,
            ) {
                (true, Automatic::Write(storage, fresh)) => Ok((storage, fresh)),
                (true, Automatic::Refused(error)) => Err(error),
                // The policy just saved on yields to nothing; an unreadable
                // save refuses the reapply.
                (true, Automatic::Yield(_)) => Err(io::ErrorKind::PermissionDenied.into()),
                (false, Automatic::Yield(decision)) => {
                    self.yield_lighting(decision);
                    let released = owned && self.lighting.renderer().is_none();
                    return done(reply(policy::OVERRIDE_POLICY_DISABLED), released);
                }
                (false, _) => return done(reply(policy::OVERRIDE_POLICY_DISABLED), false),
            }
        };
        #[cfg(not(feature = "service-lighting-restore-v1"))]
        if !enabled {
            // Managed `RefreshControllerPresenceAndRelinquishLightingAsync`:
            // with the policy off, another controller owns the keyboard, so
            // the renderer is released. The write capture refuses exactly
            // when one is present.
            match captured {
                Err(error) if is_fatal_admission(&error) => return Err(error),
                Err(error) if is_competing_controller(&error) => {
                    // The released renderer changes the published ownership.
                    self.lighting.retire();
                    return done(reply(policy::OVERRIDE_POLICY_DISABLED), true);
                }
                _ => {}
            }
            return done(reply(policy::OVERRIDE_POLICY_DISABLED), false);
        }
        let (storage, fresh) = match captured {
            Ok(captured) => captured,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => return done(unavailable(&error), false),
        };
        fresh.verify_health()?;
        // The writers' gate (`lighting_write_gate`): a latched doubt is
        // resolved read-only and never written over.
        if let Some(refused) = self
            .lighting_write_gate(reader, &storage, &fresh, deadline)
            .await?
        {
            return Ok((
                Lit {
                    publish: true,
                    ..refused
                },
                message,
            ));
        }
        let power = match self
            .classify_power(reader, &storage, &fresh, deadline)
            .await?
        {
            Ok(power) => power,
            Err(outcome) => return done(outcome, false),
        };
        let mut lit = self
            .apply_at(
                reader,
                storage,
                fresh,
                (sid, session),
                power,
                true,
                deadline,
            )
            .await?;
        if lit.outcome.status == FAILED {
            lit.outcome.message = format!("{}{}", policy::REAPPLY_FAILED, lit.outcome.message);
        }
        lit.publish |= stored;
        Ok((lit, message))
    }
}

#[cfg(feature = "service-profile-triggers-v1")]
impl Runtime {
    /// Managed's DisplayOff and DisplayOn triggers (`ServiceLifecycleRefreshLoop`
    /// 121-162), from the console display state the SCM callback reads. The
    /// state is recorded at each transition whatever the policy, and while
    /// the low-power gate is clear the console user's display-off suppression
    /// follows it. Under the operation gate: the tick takes it first, so a
    /// transition seen while a request holds the gate is seen at a later
    /// tick.
    pub(super) async fn observe_console_display(&self, mailbox: &MailboxSource) -> io::Result<()> {
        use openblade_domain::power_setting::{
            DisplayTransition, classify_console_display_transition,
        };
        verify_retained_failure(&self.fatal)?;
        let Some(current) = self.console_display.get().and_then(|read| read()) else {
            return Ok(());
        };
        let prior = self.lighting.display.replace(Some(current));
        let Some(transition) = classify_console_display_transition(prior, current) else {
            return Ok(());
        };
        let on = transition == DisplayTransition::On;
        let mut state = self.lighting.suppressions.get();
        state.report_display(on);
        self.lighting.suppressions.set(state);
        if self.lighting_low_power() {
            return Ok(());
        }
        // Managed exits owned HyperBoost before it suppresses the lighting
        // and suppresses whatever that exit returned
        // (`ServiceLifecycleRefreshLoop` 139-141). It needs no console user.
        #[cfg(feature = "service-hyperboost-v1")]
        if !on {
            self.exit_hyperboost_at_display_off(mailbox).await?;
        }
        let Some((sid, session)) = self.console.get().and_then(|read| read()) else {
            return Ok(());
        };
        self.follow_display(mailbox, (&sid, session), !on).await
    }

    /// The Service's own display-off request for the console user.
    async fn follow_display(
        &self,
        mailbox: &MailboxSource,
        who: (&str, u32),
        suppressed: bool,
    ) -> io::Result<()> {
        let lit = self
            .suppression_locked(
                mailbox,
                who,
                Asked::Display,
                (SuppressionReason::DisplayOff, suppressed),
                // Classification and a full apply, each a lighting job.
                Instant::now() + crate::service_frame::RECONCILE_BUDGET,
            )
            .await?;
        // The read cadence publishes what the apply confirmed.
        if let MailboxSource::Reader(reader) = mailbox {
            let (brightness, logo) = lit.reading();
            if brightness.is_some() || logo.is_some() {
                reader.record_lighting(brightness, logo);
            }
        }
        Ok(())
    }

    /// Managed `ApplyLightingSuppressionDeferredByPowerClassificationAsync`:
    /// the one deferred attempt a refused display report owes
    /// (`refuse_unsent`), before the restore pass on its own cadence and
    /// under the gate the tick holds. It goes through the same ladder as the
    /// report, at the state the table holds now, with a fresh capture and
    /// classification, so an adapter still unclassified refuses it before any
    /// submission and owes it again. A write another request made since, an
    /// activation or a save that removed the reason owes nothing. A pause,
    /// the low-power gate and a latched doubt keep it owed and read nothing.
    /// It is consumed before the attempt, as any request's own write of the
    /// table consumes it: a write that may have been submitted is not
    /// repeated, and the latched doubt it leaves is resolved by a read, as for
    /// any request.
    #[cfg(feature = "service-lighting-restore-v1")]
    pub(super) async fn apply_owed_display(&self, mailbox: &MailboxSource) -> io::Result<()> {
        let owed = &self.lighting.display_owed;
        let state = self.lighting.suppressions.get();
        if !owed.get() || !state.write_pending() {
            owed.set(false);
            return Ok(());
        }
        verify_retained_failure(&self.fatal)?;
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(());
        };
        if self.write_pause(reader).is_some()
            || self.lighting_low_power()
            || self.lighting.latched()
        {
            return Ok(());
        }
        let Some((sid, session)) = self.console.get().and_then(|read| read()) else {
            return Ok(());
        };
        owed.set(false);
        let suppressed = state.contains(SuppressionReason::DisplayOff);
        self.follow_display(mailbox, (&sid, session), suppressed)
            .await
    }
}

#[cfg(test)]
impl Runtime {
    /// `suppressed`, for a test that names the class a power change adopts at.
    pub(in super::super::super) fn suppressed_for_tests(
        &self,
        storage: &Storage,
        power: Option<i32>,
    ) -> bool {
        self.adopt_at(storage, power).unwrap();
        self.lighting.suppressions.get().any()
    }

    /// A console display report, as the origin tick records one.
    pub(in super::super::super) fn report_display_for_tests(&self, on: bool) {
        let mut state = self.lighting.suppressions.get();
        state.report_display(on);
        self.lighting.suppressions.set(state);
    }

    /// Whether a refused display report still owes its one attempt.
    #[cfg(feature = "service-lighting-restore-v1")]
    pub(in super::super::super) fn display_owed_for_tests(&self) -> bool {
        self.lighting.display_owed.get()
    }

    /// The suppression table as the runtime holds it.
    pub(in super::super::super) fn suppressions_for_tests(
        &self,
    ) -> openblade_domain::lighting_policy::Suppressions {
        self.lighting.suppressions.get()
    }
}
