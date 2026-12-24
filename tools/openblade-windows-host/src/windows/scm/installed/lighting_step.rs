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
//! Nothing here is replayed. A write that may have been submitted latches the
//! lighting doubt, and the next step first resolves that with a read.
use super::restore::Automatic;
use super::*;
use crate::installed::readiness::{
    mailbox_read::ReadSource,
    thermal_drift::Exclusion,
    thermal_mutation::{Classes, Stepped, profiles::Reading},
};
use openblade_domain::automation::UNCLASSIFIED_EXTERNAL;

/// One automatic lighting step under the held operation gate.
pub(in super::super::super) struct LightingStep {
    pub(in super::super::super) sid: String,
    pub(in super::super::super) session: u32,
    pub(in super::super::super) classes: Classes,
    /// The trigger applies over lighting changed outside OpenBlade, as a
    /// user's activation does (managed `preserveObservedExternalChanges:
    /// false`). A step does so too until one has applied this user's lighting
    /// (`Session::started`), however the startup of performance and fans
    /// stands (`triggers::Startup`), as the battery step does.
    pub(in super::super::super) over_drift: bool,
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
            over_drift,
            deadline,
        } = step;
        verify_retained_failure(&self.fatal)?;
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(Stepped::new(Outcome::blocked(CUSTODY), None));
        };
        reader.custody().verify_integrity()?;
        // In a thermal step's words, so one cause of both is said once.
        let unread = |error: io::Error| {
            if is_fatal_admission(&error) {
                return Err(error);
            }
            Ok(Stepped::transient(Outcome::blocked(format!(
                "Saved thermal configuration or fresh admission is unavailable: {error}"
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
        let over_drift = over_drift || !self.lighting.started.borrow().contains(&sid);
        let (storage, fresh) =
            match self.capture_following(&sid, session, reader.custody(), over_drift)? {
                Automatic::Write(storage, fresh) => (storage, fresh),
                Automatic::Yield(decision) => {
                    self.yield_lighting(decision);
                    return Ok(kept(Exclusion::External.message("Lighting")));
                }
                Automatic::Refused(error) => return unread(error),
            };
        // An earlier write in doubt: this step only reads, and the retry that
        // finds the doubt resolved may write.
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
        // Nothing saved at this class, or a store that could not be read.
        let Some(permit) = permit else {
            return Ok(if lit.outcome.message == UNRESOLVED_APPLY {
                Stepped::unchanged()
            } else {
                Stepped::transient(lit.outcome)
            });
        };
        let outcome = permit.job.outcome();
        let submitted = permit.job.submitted() || outcome.in_doubt();
        drawn.sent.set(submitted);
        if lit.outcome.status == APPLIED {
            let lighting = &self.lighting;
            lighting.started.borrow_mut().insert(sid);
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
    /// (`Runtime::drop_for_controller`).
    pub(in super::super::super) fn end_lighting_startup(&self, sid: &str) {
        self.lighting.started.borrow_mut().insert(sid.to_owned());
    }
    /// Forgets whose lighting was applied, as a Service restart does.
    #[cfg(test)]
    pub(in super::super::super) fn restart_lighting(&self) {
        self.lighting.started.borrow_mut().clear();
    }
    /// Whether an earlier lighting write is still in doubt.
    pub(in super::super::super) fn lighting_in_doubt(&self) -> bool {
        self.lighting.latched()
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
