//! Installed `setGpuClockTuning` on exact RZ09-0581, after managed
//! `ServiceControlRuntime.SetGpuClockTuningAsync` (`ServiceControlRuntime.cs`
//! 2402-2606) and `ControlCoordinator.ApplyGpuClockTuningOutcomeAsync`
//! (`ControlCoordinator.cs` 700-727).
//!
//! The request is the GPU half of a performance step and nothing else
//! (`thermal_gpu`): it writes no firmware row and no setter. It runs under the
//! thermal gate as every native thermal request does (`Runtime::apply_locked`:
//! the same caller, custody, fresh exact-device and controller admission, fan
//! release, write pause, per-request power reading and independent reading of
//! the pair), and it takes the GPU lane's own admission, fence, abandonment
//! check, readback and stop-on-ambiguity. NVML stays in `thermal_gpu` and
//! `gpu_clock_offsets`; this module holds the request's admission and commit.
//!
//! | Managed | Native |
//! |---|---|
//! | 2422-2427 power external and unchanged | the job's fresh class is PluggedIn or UsbC (`POWER`), and the adapter, read again once the GPU half is prepared, still has it (`ADMISSION_LOST`) |
//! | pending write confirmation | the unsettled-row pause before the job, and the GPU fence (`PENDING_PERFORMANCE`) |
//! | `GpuWriteBlockReason`: HyperBoost state | a fresh reading of the pair, or `Current admission or independent readback did not complete` |
//! | active HyperBoost needs ownership | native ownership (`Storage::owns_hyperboost`, no later exit reading), else `UNOWNED` |
//! | restoration pending | managed's HyperBoost journal not Relinquished (`RECONCILE`); a native transition still unsettled is the row pause |
//! | competing or unverified controller | the capture's typed refusal (`CONTROLLER`) |
//! | `ApplyGpuClockTuningOutcomeAsync` | `Lane::prepare` with the firmware unchanged: `Matches` is `GPU clock tuning is already confirmed.`, a pending submission the pending-confirmation reply, a GPU whose driver refused clock offsets (managed's `ObservedOnly` tuning) the unsupported reply, a refusal as the lane reports |
//! | 2498-2537 fresh checks before the submission | the same checks inside the job right before it returns (`recheck_gpu_tuning`), then the capture's admission again before `Lane::complete` |
//! | commit | the override managed stores, once the readback confirmed (`commit_gpu_tuning`) |
//!
//! Deviations, each with its reason:
//!
//! 1. Native writes no HyperBoost ownership journal. Managed's replacement of
//!    `RestoreIntent.GpuClockTuning` has no native counterpart: native
//!    ownership is its own thermal history, and the override this request
//!    stores is the restore intent an owned exit reads (`hyperboost::Step`).
//! 2. Managed's `Automation.PowerSource` (the class automation last applied) is
//!    not kept natively. The class is the one the request's own reading found,
//!    and a reading that moved before the submission refuses it.
//! 3. The caller's cancellation is the job's (`Limit::cancelled`: the request's
//!    drop or Stop). A client that disconnects loses only the reply, and a
//!    submitted write still reads back and commits, as managed's does.
//! 4. No policy selects a performance destination natively where managed's
//!    resolution always names a preset: the request is refused before any
//!    write (`Cause::NoEligiblePolicy`), because the override it must store
//!    carries that destination.
//! 5. An abandoned GPU call ends the reply as indeterminate and begins no NVML
//!    submission it had not begun (`withdrawal_lane`), as for every GPU half.
use super::thermal_gpu::{Prepared, Subject, Tuning};
use super::*;
use serde_json::{Value, json};

/// Managed `SetGpuClockTuningAsync`'s refusals, literally.
pub(super) const POWER: &str =
    "GPU clock tuning requires a confirmed, unchanged external power connection.";
pub(super) const CONTROLLER: &str =
    "GPU clock tuning is blocked by a competing or unverified controller.";
/// Managed's write-authority loss before the submission (`freshBlock ?? ...`).
pub(super) const ADMISSION_LOST: &str =
    "Power or exact-device admission changed before GPU tuning.";
const CANCELED: &str = "GPU clock tuning was canceled before NVIDIA submission.";
const DID_NOT_RUN: &str = "GPU clock tuning did not run.";
const UNOWNED: &str =
    "GPU clock tuning requires confirmed OpenBlade ownership of active HyperBoost.";
#[cfg(feature = "service-hyperboost-v1")]
const RECONCILE: &str =
    "HyperBoost restoration requires read-only reconciliation before GPU tuning.";
#[cfg(feature = "service-hyperboost-v1")]
const OWNERSHIP_CHANGED: &str = "HyperBoost ownership changed before GPU tuning.";

/// Managed `ControlOperationStatus`.
const APPLIED: u8 = 1;
const BLOCKED: u8 = 2;
const FAILED: u8 = 3;

/// What the request's admission settled, for its recheck and its commit.
#[derive(Clone, Copy)]
struct Admitted {
    /// The classified class the request was admitted on.
    power: i32,
    /// The saved destination at that class, which the override carries.
    desired: Destination,
    /// Whether native owned HyperBoost then, which the recheck compares.
    #[cfg_attr(not(feature = "service-hyperboost-v1"), allow(dead_code))]
    owned: bool,
}

/// One `setGpuClockTuning` request, carried by its permit.
pub(super) struct Step {
    pub(super) tuning: Tuning,
    /// The request's `GpuClockTuningSettings`, as the saved override stores it.
    value: Value,
    /// Managed `OverrideLifetime`: 0 until the power source changes, 1 persistent.
    lifetime: u8,
    #[cfg(feature = "service-hyperboost-v1")]
    probes: Option<hyperboost::Probes>,
    admitted: Mutex<Option<Admitted>>,
}

impl Step {
    pub(super) fn new(
        tuning: Tuning,
        value: Value,
        lifetime: u8,
        #[cfg(feature = "service-hyperboost-v1")] probes: Option<hyperboost::Probes>,
    ) -> Self {
        Self {
            tuning,
            value,
            lifetime,
            #[cfg(feature = "service-hyperboost-v1")]
            probes,
            admitted: Mutex::new(None),
        }
    }

    fn admitted(&self) -> Option<Admitted> {
        self.admitted.lock().ok().and_then(|admitted| *admitted)
    }

    /// The saved destination the request admitted: what the status projects
    /// as desired.
    pub(super) fn desired(&self) -> Option<Destination> {
        self.admitted().map(|admitted| admitted.desired)
    }

    /// Whether managed's HyperBoost journal admits a native write now
    /// (`GpuWriteBlockReason`'s restoration clause). Without a composed probe
    /// there is no journal to read.
    #[cfg(feature = "service-hyperboost-v1")]
    fn journal_safe(&self) -> bool {
        self.probes
            .as_ref()
            .is_none_or(hyperboost::Probes::journal_safe)
    }
}

/// The reply text of a confirmed request whose GPU half ran, or the reply of
/// one that did not apply. A missing result is the match only when the
/// prepared half was `Matches`: any other half that returned nothing never ran,
/// and is reported not applied, never as an unchanged result to commit.
fn half_reply(
    half: Option<thermal_gpu::Half>,
    gpu: Option<&thermal_gpu::Completed>,
) -> Result<String, Outcome> {
    match (gpu, half) {
        (Some(completed), _) if completed.applied => Ok(completed.message.clone()),
        (Some(completed), _) => Err(Outcome {
            status: if completed.failed { FAILED } else { BLOCKED },
            message: completed.message.clone(),
        }),
        (None, Some(thermal_gpu::Half::Matches(_))) => Ok(Subject::GpuClockTuning.unchanged()),
        (None, _) => Err(Outcome {
            status: FAILED,
            message: Subject::GpuClockTuning.not_applied(DID_NOT_RUN),
        }),
    }
}

/// The refusal that precedes a submission: the job was cancelled (managed's
/// token), or the adapter read again left the class the request was admitted
/// on (`power_unchanged`). Cancellation wins, as managed checks its token first.
fn refusal_before_submission(
    cancelled: &AtomicBool,
    power_unchanged: bool,
) -> Option<&'static str> {
    if cancelled.load(Ordering::Acquire) {
        Some(CANCELED)
    } else if !power_unchanged {
        Some(ADMISSION_LOST)
    } else {
        None
    }
}

impl RequestPermit {
    fn gpu_step(&self) -> io::Result<&Step> {
        self.gpu_clock
            .as_ref()
            .ok_or_else(|| io::ErrorKind::PermissionDenied.into())
    }

    /// Whether native owns the HyperBoost a request may leave active: the
    /// history says so and no reading since the entry contradicted it.
    fn owns_active_hyperboost(&self) -> bool {
        #[cfg(feature = "service-hyperboost-v1")]
        return self.storage.hyperboost_entry().is_some_and(|entry| {
            !self
                .drift
                .lock()
                .map_or(true, |drift| drift.left_entry(&entry))
        });
        #[cfg(not(feature = "service-hyperboost-v1"))]
        false
    }

    /// Refuses the request with managed's `message` and `status`: nothing is
    /// stored or submitted.
    fn refuse_gpu_clock(&self, message: &str, status: u8) -> bool {
        self.set_cause(Cause::GpuClock {
            message: message.into(),
            status,
        });
        false
    }

    /// Managed's pending-confirmation block (`pendingWriteConfirmations`) for a
    /// GPU submission that is outstanding or uncertain: the fence resolves it
    /// read-only within what remains of the request. An unsettled row of the
    /// store is the shared write pause's, before the job.
    fn gpu_fenced(&self) -> bool {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        let fenced = self.thermal_fenced(remaining);
        if fenced {
            self.set_cause(Cause::ThermalPending(PENDING_PERFORMANCE));
        }
        fenced
    }

    /// The destination the saved policy selects at class `power` with its
    /// provenance. Without a saved aggregate managed resolves its safe
    /// defaults (`ProfileDefaults.CreateSafeDefaults`), whose presets are
    /// those of `Storage::profile_thermal`.
    fn desired_at(
        &self,
        power: i32,
        profile: Option<&Resolution<'_>>,
    ) -> io::Result<Option<(Destination, i32)>> {
        if let Some(desired) = self.storage.desired(power, profile)? {
            return Ok(Some(desired));
        }
        if profile.is_some() {
            return Ok(None);
        }
        Ok(self
            .storage
            .profile_thermal(power)?
            .and_then(|(performance, _)| Preset::from_wire(performance))
            .map(|preset| (Destination::Preset(preset), 1)))
    }

    /// The admission of a `setGpuClockTuning` request at the job's fresh class
    /// `power` and reading `baseline` (`Permit::resolve_gpu_clock`), in
    /// managed's order. A refusal sets its cause and stores and submits
    /// nothing. On success the GPU half is prepared with the firmware
    /// unchanged and the request is accepted: its status is published.
    pub(super) fn resolve_gpu_tuning(
        &self,
        power: i32,
        baseline: ObservedPerformance,
        cancelled: &AtomicBool,
    ) -> io::Result<bool> {
        let step = self.gpu_step()?;
        if self.accepted.load(Ordering::Acquire) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if let Some(refusal) = refusal_before_submission(cancelled, true) {
            return Ok(self.refuse_gpu_clock(refusal, BLOCKED));
        }
        // 2422-2427: only a classified external source (PluggedIn or UsbC).
        if !matches!(power, 0 | 2) {
            return Ok(self.refuse_gpu_clock(POWER, BLOCKED));
        }
        self.observe_power(power)?;
        if self.gpu_fenced() {
            return Ok(false);
        }
        // The pair was read for this request, so the HyperBoost state is
        // confirmed. Active HyperBoost is admitted only when native owns it.
        let owned = self.owns_active_hyperboost();
        if baseline == ObservedPerformance::HyperBoostObserved && !owned {
            return Ok(self.refuse_gpu_clock(UNOWNED, BLOCKED));
        }
        #[cfg(feature = "service-hyperboost-v1")]
        if !step.journal_safe() {
            return Ok(self.refuse_gpu_clock(RECONCILE, BLOCKED));
        }
        // The override document the request commits over is checked now, so a
        // submission is never followed by a store that cannot take it.
        self.storage
            .verify_overrides()
            .inspect_err(|error| self.set_cause(Cause::Storage(error.to_string())))?;
        let layer = self.storage.profile_layer(&self.application)?;
        let profile = layer.at(power)?;
        let Some((desired, source)) = self.desired_at(power, profile.as_ref())? else {
            self.set_cause(Cause::NoEligiblePolicy);
            return Ok(false);
        };
        let lane = self
            .gpu
            .as_ref()
            .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
        let boundary = {
            let mut boundary = self.gpu_boundary.lock().map_err(|_| io::ErrorKind::Other)?;
            boundary.source = Some(power);
            *boundary
        };
        match lane.prepare(
            boundary,
            Some(step.tuning),
            true,
            None,
            Subject::GpuClockTuning,
            self.gpu_budget(),
        ) {
            Prepared::Proceed(half) => {
                *self.gpu_half.lock().map_err(|_| io::ErrorKind::Other)? = Some(half);
            }
            Prepared::Pending => {
                self.set_cause(Cause::ThermalPending(PENDING_PERFORMANCE));
                return Ok(false);
            }
            Prepared::Refused { message, failed } => {
                self.set_cause(Cause::GpuRefused { message, failed });
                return Ok(false);
            }
        }
        *step.admitted.lock().map_err(|_| io::ErrorKind::Other)? = Some(Admitted {
            power,
            desired,
            owned,
        });
        *self.power.lock().map_err(|_| io::ErrorKind::Other)? = Some(power);
        *self
            .selected_source
            .lock()
            .map_err(|_| io::ErrorKind::Other)? = Some(source);
        self.accepted.store(true, Ordering::Release);
        Ok(true)
    }

    /// The checks managed re-runs immediately before its NVIDIA submission
    /// (2498-2537), made inside the job so the adapter can be read again:
    /// the caller's cancellation, the power class (`power_unchanged`: the
    /// reading after the GPU half was prepared kept the admitted class), the
    /// same write-block reasons and HyperBoost gates, and unchanged ownership.
    /// The capture's admission is taken once more by `complete_gpu`, just
    /// before the call, which covers the exact device and the controllers.
    pub(super) fn recheck_gpu_tuning(&self, power_unchanged: bool, cancelled: &AtomicBool) -> bool {
        let checked = (|| -> io::Result<bool> {
            let step = self.gpu_step()?;
            if step.admitted().is_none() {
                return Ok(false);
            }
            if let Some(refusal) = refusal_before_submission(cancelled, power_unchanged) {
                return Ok(self.refuse_gpu_clock(refusal, BLOCKED));
            }
            if self.gpu_fenced() {
                return Ok(false);
            }
            #[cfg(feature = "service-hyperboost-v1")]
            if !step.journal_safe() {
                return Ok(self.refuse_gpu_clock(RECONCILE, BLOCKED));
            }
            #[cfg(feature = "service-hyperboost-v1")]
            if step
                .admitted()
                .is_some_and(|admitted| admitted.owned != self.owns_active_hyperboost())
            {
                return Ok(self.refuse_gpu_clock(OWNERSHIP_CHANGED, BLOCKED));
            }
            Ok(true)
        })();
        checked
            .inspect_err(|error| self.remember_failure(error))
            .unwrap_or(false)
    }

    /// The reply of a `setGpuClockTuning` request once its GPU half ran, and
    /// the commit of its override when the readback confirmed it. `confirmed`
    /// is whether the job returned its reading (it admitted and rechecked the
    /// request), `gpu` the half's result (None when the offsets already
    /// matched). None for any other request.
    pub(super) fn gpu_clock_outcome(
        &self,
        confirmed: bool,
        gpu: Option<&thermal_gpu::Completed>,
        proof: ReadAdmission,
    ) -> io::Result<Option<Outcome>> {
        let Some(step) = &self.gpu_clock else {
            return Ok(None);
        };
        let reply = |status: u8, message: String| Ok(Some(Outcome { status, message }));
        if !confirmed {
            // Refused with managed's own reply, or not admitted at all.
            let cause = self.cause.lock().map_err(|_| io::ErrorKind::Other)?;
            return Ok(Some(match &*cause {
                Cause::GpuClock { message, status } => Outcome {
                    status: *status,
                    message: message.clone(),
                },
                Cause::GpuRefused { message, failed } => Outcome {
                    status: if *failed { FAILED } else { BLOCKED },
                    message: message.clone(),
                },
                Cause::UnclassifiedBlocked => Outcome::blocked(UNCLASSIFIED_BLOCKED),
                cause => Outcome::blocked(cause.message()),
            }));
        }
        let half = *self.gpu_half.lock().map_err(|_| io::ErrorKind::Other)?;
        // Never retried; an uncertain submission fences every writer.
        let message = match half_reply(half, gpu) {
            Ok(message) => message,
            Err(outcome) => return Ok(Some(outcome)),
        };
        match self.commit_gpu_tuning(step, proof) {
            Ok(()) => reply(APPLIED, message),
            // Managed's reply when the confirmed intent cannot be saved: the
            // hardware is as requested, and the intent is not saved.
            Err(reason) => reply(
                FAILED,
                format!("Confirmed hardware intent could not be committed: {reason}"),
            ),
        }
    }

    /// Managed's `commitIntent`: the override it stores,
    /// `PerformanceOverride(desired performance at this class, lifetime)` with
    /// the desired Custom settings and the requested tuning. It is the saved
    /// intent the status projects and an owned HyperBoost exit restores. Only
    /// under the request's own write admission: a hardware result is never
    /// stored on a lost one.
    fn commit_gpu_tuning(&self, step: &Step, proof: ReadAdmission) -> Result<(), String> {
        let admitted = step
            .admitted()
            .ok_or_else(|| "the request was not admitted".to_owned())?;
        self.fresh.verify_health().map_err(|e| e.to_string())?;
        if self.fresh.authorize() != Some(proof) {
            return Err("write admission was lost before the intent was saved.".into());
        }
        let custom = admitted.desired.custom_levels().map(|levels| {
            json!({
                "cpu": levels.cpu as u8,
                "gpu": levels.gpu as u8,
                "maximumFans": false,
                "gpuClockOffsets": null,
            })
        });
        let value = Override {
            value: admitted.desired.wire(),
            lifetime: step.lifetime,
            custom_performance: custom,
            gpu_clock_tuning: Some(step.value.clone()),
        };
        // Managed `ValidateThermalOverrideCombination`, which its override
        // core runs before it persists.
        if let Some(message) = combination_rejected(
            &self.storage,
            self.fresh.as_ref(),
            Some(&value),
            admitted.power,
        )
        .map_err(|error| error.to_string())?
        {
            return Err(message);
        }
        let source = if step.lifetime == 1 { 4 } else { 3 };
        self.storage
            .save(Some(value), admitted.power)
            .map_err(|error| error.to_string())?;
        // The override now selects the destination.
        *self
            .selected_source
            .lock()
            .map_err(|_| "thermal state is poisoned".to_owned())? = Some(source);
        Ok(())
    }
}

impl Runtime {
    /// Managed `SetGpuClockTuningAsync`: one request under the thermal gate,
    /// the GPU half alone (see the module). The reply is the request's own;
    /// the snapshot is its status publication, which carries the stored
    /// override and the confirmed offsets the half left.
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) async fn set_gpu_clock_tuning(
        &self,
        mailbox: MailboxSource,
        caller: Caller,
        sid: String,
        request: String,
        value: Value,
        lifetime: i32,
        deadline: Instant,
        status: Snapshot,
    ) -> io::Result<(Outcome, Option<Snapshot>)> {
        #[cfg(test)]
        self.entered.set(self.entered.get() + 1);
        // Managed `RecordRejectedIntent`: the codec admitted the request, so
        // this is the same refusal a caller of the typed API would get.
        let (Some(tuning), Ok(lifetime)) = (Tuning::parse(&value), u8::try_from(lifetime)) else {
            return Ok((
                Outcome {
                    status: FAILED,
                    message: Cause::Rejected("GPU clock tuning is invalid.".into()).message(),
                },
                None,
            ));
        };
        // No lane composed or started: managed's `capabilities.GpuOverclock`
        // is absent, and the tuning is unsupported.
        if self.gpu.get().is_none() {
            return Ok((
                Outcome::blocked(Subject::GpuClockTuning.unsupported()),
                None,
            ));
        }
        let _serial = self.gate.lock().await;
        let step = Step::new(
            tuning,
            value,
            lifetime,
            #[cfg(feature = "service-hyperboost-v1")]
            self.hyperboost.get().cloned(),
        );
        let stepped = self
            .apply_locked(
                mailbox,
                ThermalStep {
                    caller,
                    sid,
                    request,
                    value: None,
                    reconcile: None,
                    #[cfg(feature = "service-profile-triggers-v1")]
                    transition: None,
                    #[cfg(feature = "service-performance-shortcut-v1")]
                    shortcut: None,
                    #[cfg(feature = "service-hyperboost-v1")]
                    hyperboost: None,
                    gpu_clock: Some(step),
                    deadline,
                    status,
                },
            )
            .await?;
        Ok(stepped.reply())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use thermal_gpu::{Completed, Half};

    #[test]
    fn cancellation_and_a_moved_class_refuse_the_submission_in_managed_order() {
        let (set, clear) = (AtomicBool::new(true), AtomicBool::new(false));
        assert_eq!(refusal_before_submission(&set, true), Some(CANCELED));
        assert_eq!(refusal_before_submission(&set, false), Some(CANCELED));
        assert_eq!(
            refusal_before_submission(&clear, false),
            Some(ADMISSION_LOST)
        );
        assert_eq!(refusal_before_submission(&clear, true), None);
    }

    #[test]
    fn a_missing_result_is_a_match_only_for_the_matches_half() {
        let unchanged = Subject::GpuClockTuning.unchanged();
        assert_eq!(
            half_reply(
                Some(Half::Matches(Tuning {
                    enabled: false,
                    offsets: Default::default()
                })),
                None
            ),
            Ok(unchanged)
        );
        for half in [
            None,
            Some(Half::Relinquished),
            Some(Half::Unsupported),
            Some(Half::PairedReuse),
        ] {
            let Err(outcome) = half_reply(half, None) else {
                panic!("{half:?} returned nothing and was not applied");
            };
            assert_eq!(outcome.status, FAILED);
            assert_eq!(
                outcome.message,
                "GPU clock tuning write was not applied: GPU clock tuning did not run."
            );
        }
        let applied = Completed::blocked("x");
        assert!(
            half_reply(
                Some(Half::Matches(Tuning {
                    enabled: false,
                    offsets: Default::default()
                })),
                Some(&applied)
            )
            .is_err()
        );
    }
}
