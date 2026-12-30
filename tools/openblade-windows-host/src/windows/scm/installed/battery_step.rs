//! The battery step of an automatic reconciliation: managed's transition
//! applies the effective charge limit and battery protection after the thermal
//! subsystems (`DeviceSubsystemOrder.ForTransition`,
//! `BatteryOperationPlanner.CreateBatteryPlan`). A power change, a foreground
//! change, a profile save, an expired lease and a user's activation all reach
//! it through `triggers::reconcile_locked`.
//!
//! It is the explicit battery request's own operation (`Reader::apply_battery`
//! under a `BatteryPermit`): one fresh capture, the adapter, policy and
//! full-charge readings, one journaled setter and its independent readback.
//! What differs is who chooses the value: the step compares its own reading
//! with the saved intent (`decide`) and names at most one change. A decision
//! that writes nothing leaves no journal row.
//!
//! Differences from managed:
//!
//! - A temporary full charge nothing here owns is left on and stops the step.
//!   Managed cancels it. The charge this Service enabled is cancelled on
//!   Battery by its own event (`Runtime::battery_source_event`), which runs
//!   before the reconciliation on the same tick.
//! - A present competing controller refuses the step, as it refuses every
//!   native write. Managed writes the battery policy beside one.
use super::*;
use crate::installed::readiness::thermal_drift::{Exclusion, Mode};
use openblade_domain::battery_history::{Desired, Policy};

/// Managed's `ControlCoordinator` confirms the subsystem without a message of
/// its own; native says what it applied.
const APPLIED: &str = "The saved charge limit and battery protection were applied and confirmed by independent readback.";
const CHARGE: &str = "Temporary full charge is active or its state is unknown, so the saved charge limit and battery protection were not applied.";
const LIMIT: &str = "The saved charge limit is not one this laptop offers, so it was not applied.";
const LOST: &str =
    "Battery result lost caller or owner admission; submission evidence is retained.";

/// One automatic battery step under the held mutation gate.
pub(in super::super) struct BatteryStep {
    pub(in super::super) caller: Caller,
    pub(in super::super) sid: String,
    pub(in super::super) request: String,
    pub(in super::super) classes: Classes,
    pub(in super::super) mode: Mode,
    pub(in super::super) deadline: Instant,
}

/// The terms a step decides under, and what it decided. `mode` is the
/// trigger's own. The step applies over drift, whatever the trigger, until
/// OpenBlade has matched or confirmed this user's policy once
/// (`BatteryObservation::started`). It keeps that apart from the thermal
/// steps' startup (`triggers::Startup`): theirs lasts while saved intent reads
/// no firmware or a HyperBoost is observed, when the battery policy may long
/// be confirmed, and it ends while a refused battery step has applied nothing.
pub(super) struct Follow {
    classes: Classes,
    mode: Mode,
    decision: Mutex<Option<Decision>>,
}

/// What one reading decides.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Decision {
    /// The adapter shows a class the trigger did not change.
    OtherClass,
    /// The laptop already has the saved intent.
    Same,
    /// The policy is neither the saved intent nor what OpenBlade last
    /// confirmed (managed `ExternalChangePreserved`).
    External,
    /// A temporary full charge is on or could not be read.
    Charge,
    /// The saved limit has no command on this laptop.
    Limit,
    /// The one change that reaches the saved intent.
    Write(Request),
}

/// Managed's skip rules in its order: the drift exclusion, which never counts
/// a temporary full charge as drift, then the plan. `own` is the policy
/// OpenBlade last confirmed (`Tracker::own_battery_policy`);
/// `Mode::Overwrite` applies over any drift.
fn decide(
    classes: Classes,
    mode: Mode,
    own: Option<u8>,
    (source, raw, temporary): (u8, u8, Option<bool>),
    desired: Desired,
) -> Decision {
    if !classes.contains(source.into()) {
        return Decision::OtherClass;
    }
    let Some(target) = desired.raw() else {
        return Decision::Limit;
    };
    if temporary == Some(true) {
        return if desired.temporary && raw == target {
            Decision::Same
        } else {
            Decision::Charge
        };
    }
    if mode == Mode::WithPrior && raw != target && own != Some(raw) {
        return Decision::External;
    }
    if temporary.is_none() || desired.temporary {
        return Decision::Charge;
    }
    if raw == target {
        return Decision::Same;
    }
    // One change always reaches the intent: protection turning off or on
    // carries the whole policy, and only a limit is left when it stays on.
    Decision::Write(if desired.protection != (raw != 0x50) {
        Request::SetBatteryProtection {
            enabled: desired.protection,
        }
    } else {
        Request::SetBatteryPolicy {
            value: Policy {
                charge_limit_percent: desired.limit,
            },
        }
    })
}

impl BatteryObservation {
    /// The mode a step of the user `sid` decides under: its trigger's own,
    /// or over drift while that user's battery startup lasts (`Follow`).
    fn mode(&self, sid: &str, caused: Mode) -> Mode {
        if self.started.contains(sid) {
            caused
        } else {
            Mode::Overwrite
        }
    }
}
impl BatteryPermit {
    /// The change this step's reading calls for, or `None` when it writes
    /// nothing. A reading that shows the saved intent makes it OpenBlade's own,
    /// and a policy it keeps is reported as changed outside OpenBlade once the
    /// temporary charge is known too: managed's `ObserveBattery` compares no
    /// battery without it.
    pub(super) fn follow(
        &self,
        follow: &Follow,
        source: u8,
        raw: u8,
        temporary: Option<bool>,
        desired: Desired,
    ) -> io::Result<Option<Request>> {
        let mut observation = self.observation.lock().map_err(|_| io::ErrorKind::Other)?;
        let mut drift = self.drift.lock().map_err(|_| io::ErrorKind::Other)?;
        let decision = decide(
            follow.classes,
            observation.mode(&self.sid, follow.mode),
            drift.own_battery_policy(),
            (source, raw, temporary),
            desired,
        );
        match decision {
            Decision::Same => {
                drift.own_battery(Some(raw), temporary);
                observation.started.insert(self.sid.clone());
            }
            Decision::External if temporary.is_some() => drift.keep_battery(raw),
            _ => {}
        }
        drop((drift, observation));
        let change = match &decision {
            Decision::Write(change) => Some(change.clone()),
            _ => None,
        };
        *follow.decision.lock().map_err(|_| io::ErrorKind::Other)? = Some(decision);
        Ok(change)
    }
}

impl Runtime {
    /// The battery half of a reconciliation, after its thermal steps
    /// (`triggers::reconcile_locked`), with a request's own admission.
    pub(in super::super) async fn follow_battery(
        &self,
        mailbox: &MailboxSource,
        step: BatteryStep,
    ) -> io::Result<Stepped> {
        let BatteryStep {
            caller,
            sid,
            request,
            classes,
            mode,
            deadline,
        } = step;
        let refused = |message: &str| Ok(Stepped::new(Outcome::blocked(message), None));
        verify_retained_failure(&self.fatal)?;
        let (Logon::Interactive, Some(session), Some(caller_pid)) =
            (caller.logon, caller.control_session, caller.pid)
        else {
            return refused("The active interactive Windows user is required.");
        };
        if session != caller.session {
            return refused("The active interactive Windows user is required.");
        }
        let MailboxSource::Reader(reader) = mailbox else {
            return refused("Authenticated battery custody is unavailable.");
        };
        reader.drain_active().await?;
        if let Err(error) = self.reconcile_temporary_owner() {
            if super::super::super::thermal_storage::is_release_deferred(&error) {
                return Ok(Stepped::transient(Outcome::blocked(error.to_string())));
            }
            return Err(error);
        }
        reader.custody().verify_integrity()?;
        let (storage, fresh) = match self.capture(&sid, session, reader.custody()) {
            Ok(captured) => captured,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => {
                // In a thermal step's words, so one cause of both is said once.
                return Ok(Stepped::transient(Outcome::blocked(format!(
                    "Saved thermal configuration or fresh admission is unavailable: {error}"
                ))));
            }
        };
        // As the thermal steps: an owned Fan Stop hands the hardware back
        // before the write.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if let Some(refused) = self.release_fan_stop_for_write(reader, deadline).await {
            return Ok(Stepped::new(refused, None));
        }
        if let Some(pause) = write_pause(reader, &storage)? {
            return refused(&pause);
        }
        fresh.verify_health()?;
        let Some(proof) = fresh.authorize() else {
            return refused(CURRENT_ADMISSION_UNAVAILABLE);
        };
        let permit = self.battery_permit(
            reader,
            Admitted {
                storage,
                fresh,
                proof,
            },
            Requester {
                sid,
                request,
                caller_pid,
                session,
            },
            // Never sent or journaled: the record names what `follow` decides.
            Request::SetBatteryProtection { enabled: true },
            deadline,
            Some(Follow {
                classes,
                mode,
                decision: Mutex::new(None),
            }),
        );
        self.retain_battery_view(reader, permit.clone());
        #[cfg(feature = "service-fan-mutation-v2")]
        self.register_battery_row(&permit);
        let awaiting = BatteryAwaitGuard(permit.clone());
        let result = reader.mutate(permit.clone(), deadline).await;
        drop(awaiting);
        verify_retained_failure(&self.fatal)?;
        permit.fresh.verify_health()?;
        if let Err(error) = &result {
            if is_fatal_admission(error) {
                return Err(io::Error::other(error.to_string()));
            }
            permit.reason(&format!("Battery transport or settlement failed: {error}"));
        }
        // A job that ended without an error and without its setter ran out of
        // time or admission, or found the adapter unclassified: any of these
        // may clear by itself.
        self.battery_stepped(&permit, matches!(result, Ok(None)))
    }
    /// The step's reply from its decision and its journal. Whether it may have
    /// submitted is the journal's to say (`triggers::submission_possible`).
    fn battery_stepped(&self, permit: &BatteryPermit, ended: bool) -> io::Result<Stepped> {
        let follow = permit.follow.as_ref().ok_or(io::ErrorKind::Other)?;
        let decision = follow
            .decision
            .lock()
            .map_err(|_| io::ErrorKind::Other)?
            .clone();
        let class = Some(i32::from(permit.source.load(Ordering::Acquire)));
        let blocked = |message: &str| Stepped {
            class,
            ..Stepped::new(Outcome::blocked(message), None)
        };
        Ok(match decision {
            // Nothing was decided: the adapter is not classified yet, or a
            // reading failed. No row exists.
            None => Stepped {
                transient: ended,
                ..Stepped::new(permit.cause()?, None)
            },
            Some(Decision::OtherClass | Decision::Same) => Stepped::unchanged(),
            Some(Decision::External) => Stepped {
                excluded: true,
                ..blocked(&Exclusion::External.message("Battery"))
            },
            // The charge this Service enabled ends at its own cancel, which
            // may still be due (`battery_source_event`).
            Some(Decision::Charge) => Stepped {
                transient: self.temporary_owner.borrow().is_some()
                    || self.temporary_pending.borrow().is_some(),
                ..blocked(CHARGE)
            },
            Some(Decision::Limit) => blocked(LIMIT),
            Some(Decision::Write(_)) if permit.storage.pending() => {
                blocked(permit.storage.pending_reason()?)
            }
            Some(Decision::Write(_)) if permit.confirmed.load(Ordering::Acquire) => {
                *self
                    .battery_warning
                    .lock()
                    .map_err(|_| io::ErrorKind::Other)? = None;
                if permit.authorize() == Some(permit.proof) {
                    Stepped {
                        class,
                        ..Stepped::new(
                            Outcome {
                                status: 1,
                                message: APPLIED.into(),
                            },
                            None,
                        )
                    }
                } else {
                    blocked(LOST)
                }
            }
            // One that may have submitted is never retried: the journal says
            // so (`triggers::submission_possible`).
            Some(Decision::Write(_)) => Stepped {
                transient: ended,
                class,
                ..Stepped::new(permit.cause()?, None)
            },
        })
    }
    /// Ends the battery startup of `sid` with nothing confirmed, when a
    /// competing controller drops the reconciliation it was owed
    /// (`Runtime::drop_for_controller`).
    pub(in super::super) fn end_battery_startup(&self, sid: &str) {
        if let Ok(mut observation) = self.battery_observation.lock() {
            observation.started.insert(sid.to_owned());
        }
    }
    /// Forgets whose battery startup ended, as a Service restart does.
    #[cfg(test)]
    pub(in super::super) fn restart_battery(&self) {
        self.battery_observation.lock().unwrap().started.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AC: Classes = Classes(0b101);
    fn desired(limit: u8, protection: bool) -> Desired {
        Desired {
            limit,
            protection,
            temporary: false,
        }
    }
    fn at(
        mode: Mode,
        own: Option<u8>,
        raw: u8,
        temporary: Option<bool>,
        desired: Desired,
    ) -> Decision {
        decide(AC, mode, own, (0, raw, temporary), desired)
    }
    fn limit(percent: u8) -> Decision {
        Decision::Write(Request::SetBatteryPolicy {
            value: Policy {
                charge_limit_percent: percent,
            },
        })
    }
    fn protection(enabled: bool) -> Decision {
        Decision::Write(Request::SetBatteryProtection { enabled })
    }

    #[test]
    fn a_difference_from_the_saved_intent_names_one_change() {
        for (raw, saved, expected) in [
            (0xd0, desired(80, true), Decision::Same),
            (0xd0, desired(70, true), limit(70)),
            (0xd0, desired(80, false), protection(false)),
            // Turning protection on carries the saved limit, whichever it is.
            (0x50, desired(70, true), protection(true)),
            // With protection off the limit is no hardware state.
            (0x50, desired(70, false), Decision::Same),
            (0x50, desired(99, false), Decision::Same),
            (0xd0, desired(99, true), Decision::Limit),
            (0xd0, desired(72, true), Decision::Limit),
        ] {
            assert_eq!(
                at(Mode::Overwrite, None, raw, Some(false), saved),
                expected,
                "{raw:#x} {saved:?}"
            );
            let Decision::Write(change) = &expected else {
                continue;
            };
            // The journal's own rule: the named change leaves the intent.
            assert_eq!(saved.requested(change), saved);
        }
    }
    #[test]
    fn only_openblades_own_or_the_saved_policy_is_followed_unless_it_overwrites() {
        let saved = desired(70, true);
        for own in [None, Some(0xd0)] {
            assert_eq!(
                at(Mode::WithPrior, own, 0xbc, Some(false), saved),
                Decision::External
            );
            // The saved intent is never drift.
            assert_eq!(
                at(Mode::WithPrior, own, 0xc6, Some(false), saved),
                Decision::Same
            );
            assert_eq!(
                at(Mode::Overwrite, own, 0xbc, Some(false), saved),
                limit(70)
            );
        }
        assert_eq!(
            at(Mode::WithPrior, Some(0xbc), 0xbc, Some(false), saved),
            limit(70)
        );
        // An unread charge does not hide a change made elsewhere.
        assert_eq!(
            at(Mode::WithPrior, None, 0xbc, None, saved),
            Decision::External
        );
    }
    #[test]
    fn each_user_ends_their_own_battery_startup() {
        let mut observation = BatteryObservation::default();
        observation.started.insert("one".to_owned());
        for caused in [Mode::WithPrior, Mode::Overwrite] {
            assert_eq!(observation.mode("one", caused), caused);
            assert_eq!(observation.mode("two", caused), Mode::Overwrite);
        }
    }
    #[test]
    fn a_temporary_charge_that_is_on_or_unknown_is_never_written_over() {
        for mode in [Mode::WithPrior, Mode::Overwrite] {
            for raw in [0xd0, 0xc6] {
                for temporary in [None, Some(true)] {
                    assert_eq!(
                        at(mode, Some(raw), raw, temporary, desired(70, true)),
                        Decision::Charge,
                        "{mode:?} {raw:#x} {temporary:?}"
                    );
                }
            }
        }
        // The user's own charge over the saved policy is what they asked for.
        let charging = Desired {
            temporary: true,
            ..desired(70, true)
        };
        assert_eq!(
            at(Mode::Overwrite, None, 0xc6, Some(true), charging),
            Decision::Same
        );
        assert_eq!(
            at(Mode::Overwrite, None, 0xd0, Some(true), charging),
            Decision::Charge
        );
        assert_eq!(
            at(Mode::Overwrite, None, 0xd0, Some(false), charging),
            Decision::Charge
        );
    }
    #[test]
    fn a_class_the_trigger_did_not_change_decides_nothing() {
        for (source, expected) in [(0, limit(70)), (1, Decision::OtherClass), (2, limit(70))] {
            assert_eq!(
                decide(
                    AC,
                    Mode::Overwrite,
                    None,
                    (source, 0xd0, Some(false)),
                    desired(70, true)
                ),
                expected
            );
        }
    }
}
