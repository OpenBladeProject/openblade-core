//! The laptop-control step of an automatic reconciliation: managed's
//! `ApplyProfileLaptopBehaviorAsync` (ServiceControlRuntime.cs 17656-17723).
//! The function-key mode, Gaming Mode and startup animation that the active
//! application rule or the power profile saves are applied after performance,
//! fans, the battery policy and the lighting. A power change, a foreground
//! change, a profile save, an expired lease and a user's activation all reach
//! it through `triggers::reconcile_locked`.
//!
//! It writes only through the explicit request's own operation
//! (`Runtime::execute`): the durable intent, the setter and its independent
//! readback under a fresh capture. What differs is who chooses the value: the
//! step reads the saved controls first and writes only one that differs.
//!
//! Managed has no outside-change rule for these controls: neither its drift
//! tracker nor its transition keeps a value that something else set, so each
//! full transition writes the saved one again. Native does the same, and so
//! keeps no per-user startup (`Started`) here.
//!
//! Nothing is replayed. An open entry pauses every control write, this step's
//! included (`Runtime::admit`), until it is read back. A setting the pending
//! record keeps as unconfirmed is left to the user's explicit control
//! (`NOT_REAPPLIED`). A write whose result is uncertain ends the step.
//!
//! Differences from managed:
//!
//! - The step reads the saved controls itself, since the value the last
//!   observation published (`mailbox_read::control_readings`) can be minutes
//!   old, and never writes a control it could not read. Managed compares its
//!   status value and writes one that is unknown.
//! - A control that is known not to have been changed does not hold back the
//!   others: one refused before its setter was sent, and one whose setter the
//!   firmware rejected. Managed stops at either.
//! - A getter that does not answer is not asked at every trigger
//!   (`mailbox_read::control_readings`), since each such request spends a
//!   transaction ID for the life of the process.
//!
//! As managed's, the step knows a source only as external or battery at each
//! write (`Runtime::admit_controls`): the controls of one external source can
//! still be written just after another replaced it, and the notice of that
//! change applies the other's.
use super::super::{Stepped, triggers::BATTERY};
use super::*;
use crate::installed::readiness::mailbox_read::ReadSource;
use crate::service_status::OneShotLaptopControl;
use openblade_domain::profile_set::LaptopBehavior;
use std::{cell::Cell, time::Duration};

/// Managed's transition adds no message for controls it applied; native says
/// what it did.
fn synchronized(applied: &[Setting]) -> String {
    let names: Vec<&str> = applied
        .iter()
        .map(|setting| match setting {
            Setting::FunctionKeyPrimary(_) => "function key",
            Setting::GamingMode(_) => "Gaming Mode",
            Setting::StartupAnimation(_) => "startup animation",
            Setting::MicrophoneMuteIndicator(_) => "microphone mute indicator",
        })
        .collect();
    let (names, were) = match names.as_slice() {
        [name] => ((*name).to_owned(), "setting was"),
        [names @ .., last] => (format!("{} and {last}", names.join(", ")), "settings were"),
        [] => unreachable!("only applied controls are named"),
    };
    format!("The saved {names} {were} applied and confirmed by independent readback.")
}
const UNSYNCHRONIZED: &str = "Laptop behavior could not be synchronized:";
const UNSAFE: &str =
    "Laptop behavior was not applied because the preceding transition did not complete safely.";
const TOO_LATE: &str =
    "The remaining request time cannot cover the laptop control; no setter was submitted.";

/// The least time a control's intent, setter and readback get. A job cut by
/// the deadline after its setter leaves an entry that pauses every control
/// write until it is read back, so a late control waits for the retry.
const WRITE_RESERVE: Duration = Duration::from_secs(1);

/// The controls `behavior` sets, in managed's order. The Gaming Mode key
/// policy is the Session Agent's, not firmware's.
fn saved(behavior: &LaptopBehavior) -> Vec<Setting> {
    let control = |control, enabled, function_key_mode| OneShotLaptopControl {
        control,
        enabled,
        function_key_mode,
    };
    [
        behavior
            .function_key_primary
            .map(|mode| control(1, None, Some(mode.0))),
        behavior
            .gaming_mode_enabled
            .map(|enabled| control(2, Some(enabled), None)),
        behavior
            .startup_animation_enabled
            .map(|enabled| control(0, Some(enabled), None)),
    ]
    .iter()
    .flatten()
    .filter_map(OneShotLaptopControl::setting)
    .collect()
}

/// The controls of `behavior` that this laptop's firmware holds: managed
/// leaves one the host manages, by `status`'s record, to the Session Agent.
pub(in super::super) fn wanted(behavior: &LaptopBehavior, status: &Snapshot) -> Vec<Setting> {
    let mut wanted = saved(behavior);
    wanted.retain(|setting| !status.host_manages(*setting));
    wanted
}

/// One automatic laptop-control step under the held operation gate.
pub(in super::super) struct ControlsStep {
    pub(in super::super) sid: String,
    pub(in super::super) session: u32,
    /// The power class the steps before it read, whose controls `wanted` is.
    pub(in super::super) class: i32,
    pub(in super::super) wanted: Vec<Setting>,
    /// The status whose capability record admits each control, as it does for
    /// the explicit request.
    pub(in super::super) status: Snapshot,
    /// The user's own save, which reads a getter that waits.
    pub(in super::super) explicit: bool,
    pub(in super::super) deadline: Instant,
}

/// What a step sent, whether or not it ends before the bound.
#[derive(Default)]
pub(in super::super) struct Written {
    /// A setter may have been submitted without a confirmed value.
    pub(in super::super) uncertain: Cell<bool>,
    /// A setter was confirmed by its readback.
    pub(in super::super) confirmed: Cell<bool>,
}

/// The refusal of a step whose reconciliation did not end safely before it
/// (managed's `ApplyFullTransitionAsync`, 17184-17192).
pub(in super::super) fn unsafe_predecessor(class: Option<i32>) -> Stepped {
    Stepped {
        class,
        ..Stepped::new(Outcome::blocked(UNSAFE), None)
    }
}

impl Runtime {
    /// The laptop-control half of a reconciliation, after its other steps
    /// (`triggers::reconcile_locked`). Only fatal admission evidence is an
    /// error.
    pub(in super::super) async fn follow_controls(
        &self,
        reader: &ReadSource,
        step: ControlsStep,
        written: &Written,
    ) -> io::Result<Stepped> {
        let ControlsStep {
            sid,
            session,
            class,
            wanted,
            status,
            explicit,
            deadline,
        } = step;
        verify_retained_failure(&self.fatal)?;
        reader.custody().verify_integrity()?;
        // An explicit request dropped while its job ran is read before
        // another claim replaces it, as the explicit path does.
        self.settle_orphan(reader).await?;
        let Some(fresh) = self.admit_controls(reader, &sid, session, class)? else {
            return Ok(Stepped {
                class: Some(class),
                ..Stepped::transient(Outcome::blocked(format!("{UNSYNCHRONIZED} {UNAVAILABLE}")))
            });
        };
        let asked: Vec<_> = wanted
            .iter()
            .filter(|setting| status.one_shot_admitted(**setting))
            .filter_map(|setting| setting.readable())
            .filter(|readable| explicit || !reader.control_waits(*readable))
            .collect();
        let found = if asked.is_empty() {
            Vec::new()
        } else {
            let unanswered = reader.unanswered_jobs();
            let found = self
                .read_controls(reader, fresh, asked.clone(), deadline)
                .await?;
            // The job ends at the first getter that did not answer.
            if reader.unanswered_jobs() != unanswered
                && let Some(silent) = asked.get(found.len())
            {
                reader.control_unanswered(*silent);
            }
            found
        };
        self.publish_one_shot(reader, &found)?;
        let mut applied: Vec<Setting> = Vec::new();
        let mut failures: Vec<String> = Vec::new();
        let (mut failed, mut transient, mut stopped) = (false, false, false);
        for setting in wanted {
            if found.contains(&setting) {
                continue;
            }
            let read = found.iter().any(|v| v.readable() == setting.readable());
            let executed = if !read {
                Executed::unsent(UNAVAILABLE)
            } else if deadline.saturating_duration_since(Instant::now()) < WRITE_RESERVE {
                Executed::unsent(TOO_LATE)
            } else if let Some(fresh) = self.admit_controls(reader, &sid, session, class)? {
                // A step dropped while the job runs may have sent its setter.
                let earlier = written.uncertain.replace(true);
                let executed = self
                    .execute(reader, fresh, setting, false, deadline)
                    .await?;
                written
                    .uncertain
                    .set(earlier || executed.outcome.status == FAILED);
                let readings: Vec<Setting> = executed.readback.into_iter().collect();
                self.publish_one_shot(reader, &readings)?;
                stopped = reader.laptop_control_pause().is_some();
                executed
            } else {
                Executed::unsent(UNAVAILABLE)
            };
            transient |= executed.transient;
            let outcome = executed.outcome;
            if outcome.status == APPLIED {
                written.confirmed.set(true);
                applied.push(setting);
            } else {
                failed |= outcome.status == FAILED;
                if !failures.contains(&outcome.message) {
                    failures.push(outcome.message);
                }
            }
            if stopped {
                break;
            }
        }
        let message = failures.join(" ");
        Ok(if !failures.is_empty() {
            Stepped {
                transient,
                class: Some(class),
                ..Stepped::new(
                    Outcome {
                        status: if failed { FAILED } else { BLOCKED },
                        // Managed's two forms.
                        message: if stopped {
                            message
                        } else {
                            format!("{UNSYNCHRONIZED} {message}")
                        },
                    },
                    None,
                )
            }
        } else if !applied.is_empty() {
            Stepped {
                class: Some(class),
                ..Stepped::new(
                    Outcome {
                        status: APPLIED,
                        message: synchronized(&applied),
                    },
                    None,
                )
            }
        } else {
            Stepped::unchanged()
        })
    }

    /// The step on external power alone, by `deadline`: its status, whether
    /// it may be retried, and its message.
    #[cfg(test)]
    pub(in super::super::super) async fn follow_controls_for_tests(
        &self,
        reader: &ReadSource,
        (sid, session): (&str, u32),
        behavior: &LaptopBehavior,
        status: &Snapshot,
        deadline: Instant,
    ) -> (u8, bool, String) {
        let step = ControlsStep {
            sid: sid.to_owned(),
            session,
            class: 0,
            wanted: wanted(behavior, status),
            status: status.clone(),
            explicit: false,
            deadline,
        };
        let stepped = self
            .follow_controls(reader, step, &Written::default())
            .await
            .unwrap();
        let outcome = stepped.outcome;
        (outcome.status, stepped.transient, outcome.message)
    }

    /// The explicit request's fresh capture and admission (`admit`), at the
    /// power kind the step's class was read under. A power change after that
    /// reading reconciles by itself.
    fn admit_controls(
        &self,
        reader: &ReadSource,
        sid: &str,
        session: u32,
        class: i32,
    ) -> io::Result<Option<Arc<dyn Fresh>>> {
        let fresh = self.admit(reader, sid, session, false)?;
        Ok(fresh.filter(|fresh| fresh.on_battery() == Some(class == BATTERY)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reply names the controls that were applied and no other.
    #[test]
    fn the_reply_names_the_applied_controls() {
        let all = [
            Setting::FunctionKeyPrimary(FunctionKeyMode::MultimediaKeys),
            Setting::GamingMode(true),
            Setting::StartupAnimation(false),
        ];
        for (applied, expected) in [
            (&all[1..2], "The saved Gaming Mode setting was"),
            (
                &all[..2],
                "The saved function key and Gaming Mode settings were",
            ),
            (
                &all[..],
                "The saved function key, Gaming Mode and startup animation settings were",
            ),
        ] {
            assert_eq!(
                synchronized(applied),
                format!("{expected} applied and confirmed by independent readback.")
            );
        }
    }

    #[test]
    fn the_saved_controls_are_named_in_managed_order() {
        let mut behavior = LaptopBehavior::default();
        assert_eq!(saved(&behavior), []);
        behavior.gaming_mode_enabled = Some(true);
        assert_eq!(saved(&behavior), [Setting::GamingMode(true)]);
        behavior.startup_animation_enabled = Some(false);
        for (mode, expected) in [
            (0, FunctionKeyMode::FunctionKeys),
            (1, FunctionKeyMode::MultimediaKeys),
        ] {
            behavior.function_key_primary =
                Some(openblade_domain::profile_set::FunctionKeyPrimaryMode(mode));
            assert_eq!(
                saved(&behavior),
                [
                    Setting::FunctionKeyPrimary(expected),
                    Setting::GamingMode(true),
                    Setting::StartupAnimation(false),
                ]
            );
        }
    }
}
