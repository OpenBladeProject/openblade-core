//! Lifecycle lighting on exact RZ09-0581 (slice L4f, G13): the restore
//! candidates a startup, a suspend and a request stored in low power owe,
//! and the keyboard's Off before a suspend, as managed serves them
//! (ServiceControlRuntime.cs 13464-13480, 13571-13678, 14335-14355 and
//! 20221-20231).
//!
//! | Managed | Native |
//! |---|---|
//! | the startup `pendingLightingRestore` | `arm_startup_lighting`: the console user's desired lighting, due at the first origin tick |
//! | the suspend invalidation's `preserveForLifecycleRestore` and the Off's own | `keep_for_lifecycle`, at every boundary retire (`Runtime::retire_at_boundary`) |
//! | `DeferLightingIntentForLowPower` | `defer_for_standby`, after a request's low-power store |
//! | the resume, arrival and DisplayOn restore | the restore pass, due at once when the low-power generation moves (`Ownership::tick`) |
//! | `TurnOffLightingForLowPowerAsync` | `turn_off_lighting_for_standby`, first in `prepare_for_low_power` |
//!
//! Every candidate restores the user's own saved lighting (Q5): the pass
//! resolves the desired lighting at the power class it classifies, and its
//! automatic capture keeps every rule of the 15 s pass, so with the
//! override policy off nothing is written beside a competing controller,
//! and any suppression skips it.
//!
//! The Off writes only the admitted 03/03 brightness setter, after one 03/83
//! query and with one 03/83 readback (`LightingJob::standby`), under the
//! Service's low-power cleanup admission for the suspend generation, which
//! needs no session but fresh exact-device, power and competing-controller
//! admission, and ends at a resume. This module builds no job: the job and
//! its permit are in `lighting_mutation.rs` (`Runtime::run_standby`).
//!
//! Native has no device-arrival trigger: its custody is bound to the exact
//! device, so an arrival is a new Service instance, which arms the startup
//! candidate. A suspend and resume, and a DisplayOn that clears the
//! low-power gate, move the generation, which makes the pass due.
use super::restore::Pending;
use super::*;
use openblade_domain::lighting_policy as domain;
#[cfg(feature = "service-keyboard-driver-mode-v1")]
use openblade_domain::lighting_policy::{Reply, standby};

/// The keyboard lighting Off's largest share of the suspend window (managed
/// `LowPowerLightingBudget`). The window leaves it less: the keyboard's
/// Normal release keeps its own share (`low_power_cleanup`).
#[cfg(feature = "service-keyboard-driver-mode-v1")]
pub(in super::super) const STANDBY_BUDGET: Duration = Duration::from_secs(2);

/// What the lane needs after the Off's job to retire it inside the share.
#[cfg(feature = "service-keyboard-driver-mode-v1")]
const STANDBY_SLACK: Duration = Duration::from_millis(50);

impl Runtime {
    /// Arms the startup candidate (managed's startup `pendingLightingRestore`):
    /// whoever holds the console when it runs, their desired lighting, due
    /// at the first origin tick. It is not a lifecycle candidate. Managed
    /// restores `LastKnownLighting` after an unexpected exit instead; native
    /// keeps no exit marker, so it restores the desired lighting either way.
    pub(in super::super::super) fn arm_startup_lighting(&self) {
        *self.lighting.pending.borrow_mut() = Some(Pending {
            pair: None,
            settings: None,
            lifecycle: false,
            change: false,
        });
        self.lighting.ownership.due_now();
    }

    /// A change another controller kept from its reconciliation: with the
    /// override policy on, its lighting is the one part OpenBlade applies
    /// beside that controller (managed excludes the lighting only with the
    /// policy off, ServiceControlRuntime.cs 17332-17336). The next origin tick
    /// writes it as any restore. With the policy off nothing is owed. Only
    /// fatal admission evidence is an error.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(in super::super::super) fn owe_lighting_beside_controller(
        &self,
        reader: &crate::installed::readiness::mailbox_read::ReadSource,
        sid: &str,
        session: u32,
    ) -> io::Result<()> {
        let storage = match self.preferences_storage(sid, session, reader.custody()) {
            Ok(storage) => storage,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => return Ok(()),
        };
        if !super::restore::saved_override(&storage)?.unwrap_or(false) {
            return Ok(());
        }
        let mut pending = self.lighting.pending.borrow_mut();
        let lifecycle = pending.as_ref().is_some_and(|pending| pending.lifecycle);
        *pending = Some(Pending {
            pair: Some((sid.into(), session)),
            settings: None,
            lifecycle,
            change: true,
        });
        self.lighting.ownership.due_now();
        Ok(())
    }

    /// Keeps the renderer a boundary ends as the lifecycle candidate (managed
    /// 13619-13625 and 14341-14353): the owner's desired lighting, unless a
    /// lifecycle candidate is already owed. Every owned renderer is lit, as
    /// managed's `IsExplicitLightingOwnership` tests the renderer kind and
    /// not the explicit flag, so one the restore pass drew is kept as the
    /// user's own is: nothing else redraws it after the resume.
    ///
    /// A request stored in low power before the boundary's tick ends the
    /// renderer owes its own candidate (`defer_for_standby`), which stays, as
    /// managed keeps it (`!pendingLightingRestoreFromLifecycle`).
    pub(super) fn keep_for_lifecycle(&self) {
        let lighting = &self.lighting;
        let Some(pair) = lighting
            .owner
            .borrow()
            .as_ref()
            .map(|owner| (owner.sid.clone(), owner.session))
        else {
            return;
        };
        let mut pending = lighting.pending.borrow_mut();
        if pending.as_ref().is_some_and(|pending| pending.lifecycle) {
            return;
        }
        *pending = Some(Pending {
            pair: Some(pair),
            settings: None,
            lifecycle: true,
            change: false,
        });
    }

    /// A lighting request stored while the low-power gate is set (managed
    /// `DeferLightingIntentForLowPower`): its desired lighting is owed after
    /// standby, and the reply says so. A refused store keeps its refusal.
    pub(super) fn defer_for_standby(&self, stored: Lit, (sid, session): (&str, u32)) -> Lit {
        if stored.outcome.status != STORED {
            return stored;
        }
        // The user set the lighting, which is not what was in doubt.
        self.lighting.doubted.set(None);
        *self.lighting.pending.borrow_mut() = Some(Pending {
            pair: Some((sid.into(), session)),
            settings: None,
            lifecycle: true,
            change: false,
        });
        Lit {
            outcome: Outcome {
                status: STORED,
                message: domain::STANDBY_DEFERRED.message.into(),
            },
            ..stored
        }
    }

    /// Managed `TurnOffLightingForLowPowerAsync`, for suspend `generation`
    /// within `share`, in managed's order:
    ///
    /// 1. the operation gate, waited for within the share (`EXHAUSTED`);
    /// 2. a generation no longer current and suspending (`STALE`);
    /// 3. the renderer ends without a write, kept as the lifecycle
    ///    candidate;
    /// 4. a delegated keyboard or an earlier write in doubt (`UNAUTHORIZED`,
    ///    managed 13667);
    /// 5. the cleanup admission for the generation, which refuses a
    ///    competing controller or a detection warning (`BLOCKED`);
    /// 6. the Off job, within what is left of the share (`EXHAUSTED` when
    ///    the share ends before the lane registers it, so nothing was
    ///    submitted): confirmed (`CONFIRMED`), or not, Failed when it may
    ///    have submitted the setter, which latches the doubt, and Blocked
    ///    when it sent nothing. Nothing is replayed.
    ///
    /// The reply is published as the lighting message at the next origin
    /// tick. Only fatal admission evidence is an error.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    pub(in super::super::super) async fn turn_off_lighting_for_standby(
        &self,
        mailbox: &MailboxSource,
        generation: u64,
        share: Duration,
    ) -> io::Result<Reply> {
        let end = Instant::now() + share;
        let reply = match tokio::time::timeout_at(end, self.gate.lock()).await {
            Err(_) => standby::EXHAUSTED,
            Ok(_serial) => {
                let job_end = end.checked_sub(STANDBY_SLACK).unwrap_or(end);
                match tokio::time::timeout_at(
                    end,
                    self.standby_under_gate(mailbox, generation, job_end),
                )
                .await
                {
                    Ok(reply) => reply?,
                    // The job's claim, dropped after the lane registered the
                    // job, latched the doubt: it may have sent the setter.
                    Err(_) if self.lighting.latched() => standby::unconfirmed(true),
                    // Dropped before that: nothing was submitted.
                    Err(_) => standby::EXHAUSTED,
                }
            }
        };
        self.lighting.ownership.notify(reply.message);
        self.lighting.republish.set(true);
        Ok(reply)
    }

    /// Steps 2 to 6 of `turn_off_lighting_for_standby`, under the gate.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    async fn standby_under_gate(
        &self,
        mailbox: &MailboxSource,
        generation: u64,
        deadline: Instant,
    ) -> io::Result<Reply> {
        verify_retained_failure(&self.fatal)?;
        let current = self.low_power.get().and_then(|read| read());
        if !current.is_some_and(|now| now.generation == generation && now.suspending()) {
            return Ok(standby::STALE);
        }
        self.retire_at_boundary();
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(standby::NO_PORT);
        };
        reader.custody().verify_integrity()?;
        if self.lighting.latched() || self.lighting_held(None) || self.standby_delegated(reader)? {
            return Ok(standby::UNAUTHORIZED);
        }
        let scope = CleanupScope::LowPower { generation };
        let Some(cleanup) = self.capture_cleanup(reader, scope)? else {
            return Ok(standby::BLOCKED);
        };
        // The admissions are synchronous, so the share is checked after them.
        if Instant::now() >= deadline {
            return Ok(standby::EXHAUSTED);
        }
        let outcome = self.run_standby(reader, cleanup, scope, deadline).await?;
        Ok(match outcome {
            LightingOutcome::Written | LightingOutcome::Observed => {
                // OpenBlade's own confirmed Off: managed's confirmed state,
                // so reading it back later is no external change, and an
                // earlier one is acknowledged.
                self.lighting.ownership.confirmed_own_off();
                self.lighting.confirmed();
                self.clear_lighting_drift();
                standby::CONFIRMED
            }
            // It never ran: its share ended first, or the lane refused it.
            LightingOutcome::Pending if Instant::now() >= deadline => standby::EXHAUSTED,
            LightingOutcome::Pending => standby::BLOCKED,
            outcome => standby::unconfirmed(outcome.in_doubt()),
        })
    }

    /// Managed `IsKeyboardLightingDelegated`, from the console user's saved
    /// preferences. Nobody at the console delegates nothing, as managed's
    /// defaults do not; preferences that cannot be read count as delegated,
    /// so the Off is skipped rather than guessed. Only fatal admission
    /// evidence is an error.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn standby_delegated(
        &self,
        reader: &super::super::super::mailbox_read::ReadSource,
    ) -> io::Result<bool> {
        let Some((sid, session)) = self.console.get().and_then(|read| read()) else {
            return Ok(false);
        };
        let delegated = self
            .preferences_storage(&sid, session, reader.custody())
            .and_then(|storage| storage.lighting_delegated());
        match delegated {
            Ok(delegated) => Ok(delegated),
            Err(error) if is_fatal_admission(&error) => Err(error),
            Err(_) => Ok(true),
        }
    }
}
