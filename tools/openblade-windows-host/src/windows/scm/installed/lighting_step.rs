//! The lighting step of an automatic reconciliation: managed's transition
//! applies the effective lighting after the battery policy
//! (`DeviceSubsystemOrder.ForTransition`, `ApplyFullTransitionAsync`): the
//! lighting override in effect, otherwise the active application rule's or
//! the power profile's, and Off while a suppression holds. A power change, a
//! foreground change, a profile save, an expired lease and a user's
//! activation all reach it through `triggers::reconcile_locked`.
//!
//! It writes only through `apply_target`, the one apply of the desired
//! lighting: the job reads the keyboard first and sends nothing when it
//! already shows the lighting and OpenBlade still renders it. It is
//! an automatic writer, so it takes the restore pass's capture
//! (`capture_under`): beside another controller or after lighting changed
//! outside OpenBlade, only the user's saved override policy admits it.
//!
//! Nothing here is replayed. A write that may have been submitted leaves the
//! lighting in doubt (`Doubt`): the next step only reads, and `apply_target`
//! then sends nothing while the doubt holds.
use super::restore::{Automatic, saved_override};
use super::*;
use crate::installed::readiness::{
    mailbox_read::ReadSource,
    thermal_drift::{Exclusion, Mode},
    thermal_mutation::{Classes, Stepped, controller_named, profiles::Reading},
};
use openblade_domain::automation::UNCLASSIFIED_EXTERNAL;

const UNREAD: &str =
    "The keyboard lighting could not be read, so the saved lighting was not applied.";

/// One automatic lighting step under the held operation gate.
pub(in super::super::super) struct LightingStep {
    pub(in super::super::super) sid: String,
    pub(in super::super::super) session: u32,
    pub(in super::super::super) classes: Classes,
    /// The trigger's own, as the battery step's: the step applies over
    /// lighting changed outside OpenBlade until one has applied this user's
    /// lighting (`Started`).
    pub(in super::super::super) mode: Mode,
    pub(in super::super::super) deadline: Instant,
}

/// What a lighting step leaves for its reconciliation, whether or not the
/// step ends before the bound.
#[derive(Default)]
pub(in super::super::super) struct Drawn {
    /// A setter or a matrix report may have been submitted.
    pub(in super::super::super) sent: Cell<bool>,
    /// The lighting members its job read, for the status the reconciliation
    /// publishes: the thermal steps projected theirs before this step ran.
    pub(in super::super::super) reading: Cell<Reading>,
}

impl Runtime {
    /// The lighting half of a reconciliation, after its thermal and battery
    /// steps (`triggers::reconcile_locked`). Only fatal admission evidence is
    /// an error.
    pub(in super::super::super) async fn follow_lighting(
        &self,
        mailbox: &MailboxSource,
        step: LightingStep,
        drawn: &Drawn,
    ) -> io::Result<Stepped> {
        let LightingStep {
            sid,
            session,
            classes,
            mode,
            deadline,
        } = step;
        verify_retained_failure(&self.fatal)?;
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(Stepped::new(Outcome::blocked(CUSTODY), None));
        };
        reader.custody().verify_integrity()?;
        let unread = |error: io::Error| {
            if is_fatal_admission(&error) {
                return Err(error);
            }
            Ok(Stepped::transient(Outcome::blocked(format!(
                "The saved lighting was not applied because OpenBlade could not check the settings or the current session: {error}"
            ))))
        };
        let storage = match self.preferences_storage(&sid, session, reader.custody()) {
            Ok(storage) => storage,
            Err(error) => return unread(error),
        };
        match storage.lighting_delegated() {
            Ok(false) => {}
            // The user gave the keyboard to Windows Dynamic Lighting: there is
            // nothing for OpenBlade to apply.
            Ok(true) => return Ok(Stepped::unchanged()),
            Err(error) => return unread(error),
        }
        if let Some(pause) = self.write_pause(reader) {
            return Ok(Stepped::new(Outcome::blocked(pause), None));
        }
        let over_drift = self.lighting.started.borrow().mode(&sid, mode) == Mode::Overwrite;
        let (storage, fresh) =
            match self.capture_following(&sid, session, reader.custody(), over_drift)? {
                Automatic::Write(storage, fresh) => (storage, fresh),
                Automatic::Yield(decision) => {
                    self.yield_lighting(decision);
                    return Ok(kept(Exclusion::External.message("Lighting")));
                }
                Automatic::Refused(error) => return unread(error),
            };
        // The class the steps before this one read may end an earlier doubt.
        self.lighting_held_here(&storage);
        // An earlier write in doubt: this step only reads. Whether the retry
        // may write is `apply_target`'s decision.
        if self.lighting.latched() {
            let read = self
                .resolve_lighting_doubt(reader, storage, fresh, deadline)
                .await?;
            self.show_lighting(reader, drawn, &read);
            return Ok(Stepped::transient(read.outcome));
        }
        let (power, ended) = self.classify(reader, &storage, &fresh, deadline).await?;
        let power = match power {
            // As the thermal and battery steps, which name no class there.
            Ok(UNCLASSIFIED_EXTERNAL) => {
                return Ok(Stepped::transient(Outcome::blocked(UNCLASSIFIED_BLOCKED)));
            }
            Ok(power) => power,
            // As the battery step: a job that ended ran out of time or
            // admission, or read no class, which may clear by itself. One
            // that never ran is a lasting refusal, unless the write epoch
            // moved (`following_step`).
            Err(outcome) => {
                return Ok(Stepped {
                    transient: ended,
                    ..Stepped::new(outcome, None)
                });
            }
        };
        if !classes.contains(power) {
            return Ok(Stepped::unchanged());
        }
        if !over_drift
            && self.lighting.ownership.yielded()
            && let Some(kept) = self
                .keep_external_off(
                    reader,
                    (&storage, &fresh),
                    (&sid, session, power),
                    drawn,
                    deadline,
                )
                .await?
        {
            return Ok(kept);
        }
        // Managed adopts a waiting display-off report as the source changes
        // (`AdoptDisplayOffSuppressionForPowerSource`).
        if let Err(error) = self.adopt_at(&storage, Some(power)) {
            return unread(error);
        }
        let overridden = match storage.verified_lighting_override(power) {
            Ok(value) => value.is_some(),
            Err(error) => return unread(error),
        };
        let (lit, permit) = self
            .apply_target(
                reader,
                (storage, fresh),
                (&sid, session),
                power,
                false,
                deadline,
                None,
            )
            .await?;
        self.show_lighting(reader, drawn, &lit);
        // Nothing saved at this class, an earlier write still in doubt, or a
        // store that could not be read.
        let Some(permit) = permit else {
            return Ok(match lit.outcome.message.as_str() {
                UNRESOLVED_APPLY => Stepped::unchanged(),
                HELD => Stepped::new(lit.outcome, None),
                _ => Stepped::transient(lit.outcome),
            });
        };
        let outcome = permit.job.outcome();
        let submitted = permit.job.submitted() || outcome.in_doubt();
        drawn.sent.set(submitted);
        if lit.outcome.status == APPLIED {
            let lighting = &self.lighting;
            lighting.started.borrow_mut().mark(&sid);
            lighting.pending.borrow_mut().take();
            // The user's request owns the renderer only while its override is
            // what the keyboard shows.
            if !overridden {
                lighting.ownership.set_explicit(false);
            }
            // The renderer's keepalive, which the latch paused, goes on.
            self.clear_lighting_drift();
            if !submitted {
                return Ok(Stepped::unchanged());
            }
        }
        let refused = !submitted && lit.outcome.status != APPLIED;
        Ok(Stepped {
            class: Some(power),
            transient: may_clear(outcome),
            ..Stepped::new(
                Outcome {
                    // Known not submitted: Blocked, as every other step says it.
                    status: if refused { 2 } else { lit.outcome.status },
                    message: lit.outcome.message,
                },
                None,
            )
        })
    }

    /// Ends the lighting startup of `sid` with nothing applied, when a
    /// competing controller drops the reconciliation it was owed
    /// (`Runtime::drop_for_controller`). A failed look for one drops it too,
    /// but nothing then had the keyboard.
    pub(in super::super::super) fn lose_lighting_to_controller(
        &self,
        sid: &str,
        error: &io::Error,
    ) {
        if controller_named(error) {
            self.lighting.ownership.set_yielded(true);
        }
        self.lighting.started.borrow_mut().mark(sid);
    }
    /// Forgets whose lighting was applied, as a Service restart does.
    #[cfg(test)]
    pub(in super::super::super) fn restart_lighting(&self) {
        self.lighting.started.borrow_mut().clear();
    }
    /// Another controller had the keyboard since OpenBlade last lit it, and
    /// has left. A keyboard that now reads Off where the saved lighting is lit
    /// was turned Off outside OpenBlade: it is kept and latched, as managed
    /// latches it while the controller runs
    /// (`IsLightingReadbackEvidenceOfExternalChange`). `None` lets the step go
    /// on.
    async fn keep_external_off(
        &self,
        reader: &ReadSource,
        (storage, fresh): (&Arc<Storage>, &Arc<dyn Fresh>),
        (sid, session, power): (&str, u32, i32),
        drawn: &Drawn,
        deadline: Instant,
    ) -> io::Result<Option<Stepped>> {
        // The user lets OpenBlade light the keyboard over what others set.
        if saved_override(storage)?.unwrap_or(false) {
            return Ok(None);
        }
        let lit = match self.lit_at(storage, sid, session, power) {
            Ok(lit) => lit,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => return Ok(None),
        };
        if !lit {
            return Ok(None);
        }
        let read = self
            .resolve_lighting_doubt(reader, storage.clone(), fresh.clone(), deadline)
            .await?;
        self.show_lighting(reader, drawn, &read);
        match read.confirmation.brightness {
            Some(Some(0)) if !self.lighting.ownership.own_off() => {
                self.latch_lighting_drift();
                Ok(Some(kept(Exclusion::External.message("Lighting"))))
            }
            Some(Some(_)) => Ok(None),
            _ => Ok(Some(Stepped::transient(Outcome::blocked(UNREAD)))),
        }
    }
    /// Whether the lighting to show now at `power` is lit.
    fn lit_at(&self, storage: &Storage, sid: &str, session: u32, power: i32) -> io::Result<bool> {
        if self.lighting.suppressions.get().any() {
            return Ok(false);
        }
        let desired = controls::desired_lighting(storage, &self.foreground(sid, session), power)?;
        Ok(desired.is_some_and(|desired| desired.effect != LightingEffect::OFF))
    }

    /// Whether an earlier lighting write is in doubt and not read since.
    pub(in super::super::super) fn lighting_in_doubt(&self) -> bool {
        self.lighting.latched()
    }

    /// Whether the status names a lighting write as unconfirmed
    /// (`Session::unconfirmed`), which is as long as it holds automatic
    /// lighting back.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(in super::super::super) fn lighting_unconfirmed(&self) -> bool {
        self.lighting.unconfirmed(self.lighting_generation())
    }

    /// Leaves what a job confirmed for the statuses, and the renderer's
    /// ownership for the next origin step to publish.
    fn show_lighting(&self, reader: &ReadSource, drawn: &Drawn, lit: &Lit) {
        let (brightness, logo) = lit.reading();
        drawn.reading.set((brightness, logo));
        reader.record_lighting(brightness, logo);
        self.lighting.republish.set(true);
    }
}

/// Lighting another owner keeps: nothing is owed for later.
fn kept(message: String) -> Stepped {
    Stepped {
        excluded: true,
        ..Stepped::new(Outcome::blocked(message), None)
    }
}

/// Whether an outcome that sent nothing had a cause that may clear by itself:
/// the measured pace, an admission lost during the job, or a reading that
/// failed. An effect the capability table lacks, a matrix that does not open
/// and a malformed logo reply stay as they are.
fn may_clear(outcome: LightingOutcome) -> bool {
    matches!(
        outcome,
        LightingOutcome::Refused
            | LightingOutcome::Pending
            | LightingOutcome::Unclassified
            | LightingOutcome::NotAdmitted
            | LightingOutcome::Unread(_)
            | LightingOutcome::Unpaced
    )
}
