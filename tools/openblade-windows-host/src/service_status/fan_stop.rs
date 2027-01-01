//! Managed `FanStopStatus` and `FanStopSettings` on the v95 wire, for a
//! composition that serves the Fan Stop requests while its guardian is
//! unavailable (`service-fan-stop-v1`).
//!
//! Managed's production composition wires `GuardianFanStopBackend` over
//! `WindowsFanStopGuardianClient`. When that client cannot verify the
//! guardian it reports `GuardianUnavailable` with no message of its own, so
//! `FanStopController.GetStatus` publishes Unavailable with the controller's
//! `UnavailableMessage` on a device with reviewed evidence, and the
//! no-evidence status on any other. Neither allows Stop or Auto.
use openblade_domain::fan_stop::eligibility::{AutomationState, Eligibility, PauseReason};
use openblade_domain::profile_set::preferences::FanStopSettings;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io;

use super::Snapshot;
use crate::service_frame::invalid;

/// The members of `fanStopStatus` that belong to the user's projection: managed
/// reports them only to the active client.
const USER_MEMBERS: [&str; 3] = ["settings", "automationState", "automationPauseReason"];

/// Managed `FanStopController.UnavailableMessage`.
pub(crate) const UNAVAILABLE: &str =
    "Fan stop is unavailable: the service backend and controller-loss recovery are not validated.";
/// Managed `FanStopController.GetStatus` for a device without reviewed evidence.
pub(crate) const NO_EVIDENCE: &str = "Fan stop has no reviewed evidence for this device.";

/// Managed `FanStopController`'s status message while startup ownership is
/// unresolved.
pub(crate) const RECOVERY: &str =
    "Fan-stop startup ownership is unresolved; commands remain fenced.";

/// Managed `FanStopUnavailableReason`.
const UNSUPPORTED_DEVICE: i32 = 1;
const GUARDIAN_UNAVAILABLE: i32 = 3;
/// Managed `FanStopState.RecoveryRequired`.
const RECOVERY_REQUIRED: i32 = 4;

/// The request member as the managed codec reads `FanStopSettings`: every
/// member is optional and takes managed's initialiser, and unmapped members
/// are refused.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct Body {
    end_mode: i32,
    cpu_limit_celsius: i32,
    gpu_limit_celsius: i32,
    cpu_immediate_cutoff_celsius: i32,
    gpu_immediate_cutoff_celsius: i32,
    seconds_above_limit: i32,
    automatic_enabled: bool,
    automatic_cpu_below_celsius: i32,
    automatic_gpu_below_celsius: i32,
    seconds_below_limits: i32,
}

impl Default for Body {
    fn default() -> Self {
        let d = FanStopSettings::default();
        Self {
            end_mode: d.end_mode,
            cpu_limit_celsius: d.cpu_limit_celsius,
            gpu_limit_celsius: d.gpu_limit_celsius,
            cpu_immediate_cutoff_celsius: d.cpu_immediate_cutoff_celsius,
            gpu_immediate_cutoff_celsius: d.gpu_immediate_cutoff_celsius,
            seconds_above_limit: d.seconds_above_limit,
            automatic_enabled: d.automatic_enabled,
            automatic_cpu_below_celsius: d.automatic_cpu_below_celsius,
            automatic_gpu_below_celsius: d.automatic_gpu_below_celsius,
            seconds_below_limits: d.seconds_below_limits,
        }
    }
}

/// A `setFanStopSettings` request's settings, refused unless managed
/// `FanStopSettings.IsWellFormed` admits them, as the codec refuses them.
pub(crate) fn decode_settings(value: &Value) -> io::Result<FanStopSettings> {
    let body: Body =
        serde_json::from_value(value.clone()).map_err(|_| invalid("invalid Fan Stop settings"))?;
    let settings = FanStopSettings {
        end_mode: body.end_mode,
        cpu_limit_celsius: body.cpu_limit_celsius,
        gpu_limit_celsius: body.gpu_limit_celsius,
        cpu_immediate_cutoff_celsius: body.cpu_immediate_cutoff_celsius,
        gpu_immediate_cutoff_celsius: body.gpu_immediate_cutoff_celsius,
        seconds_above_limit: body.seconds_above_limit,
        automatic_enabled: body.automatic_enabled,
        automatic_cpu_below_celsius: body.automatic_cpu_below_celsius,
        automatic_gpu_below_celsius: body.automatic_gpu_below_celsius,
        seconds_below_limits: body.seconds_below_limits,
    };
    if !settings.is_well_formed() {
        return Err(invalid("Fan Stop settings are not well formed"));
    }
    Ok(settings)
}

/// `settings` as the managed codec writes `FanStopSettings`.
fn settings_json(settings: &FanStopSettings) -> Value {
    json!({
        "endMode": settings.end_mode,
        "cpuLimitCelsius": settings.cpu_limit_celsius,
        "gpuLimitCelsius": settings.gpu_limit_celsius,
        "cpuImmediateCutoffCelsius": settings.cpu_immediate_cutoff_celsius,
        "gpuImmediateCutoffCelsius": settings.gpu_immediate_cutoff_celsius,
        "secondsAboveLimit": settings.seconds_above_limit,
        "automaticEnabled": settings.automatic_enabled,
        "automaticCpuBelowCelsius": settings.automatic_cpu_below_celsius,
        "automaticGpuBelowCelsius": settings.automatic_gpu_below_celsius,
        "secondsBelowLimits": settings.seconds_below_limits,
    })
}

/// Managed's public Fan Stop status before any user's projection: the
/// no-evidence status, with default settings and automation.
pub(crate) fn public_status() -> Value {
    json!({
        "requestedMode": 0,
        "state": 0,
        "unavailableReason": UNSUPPORTED_DEVICE,
        "canStop": false,
        "canReturnToAutomatic": false,
        "normalFanControl": null,
        "message": NO_EVIDENCE,
        "settings": settings_json(&FanStopSettings::default()),
        "automationState": AutomationState::Disabled.wire(),
        "automationPauseReason": PauseReason::None.wire(),
    })
}

impl Snapshot {
    /// Shows clients the Fan Stop status of the retained `observed` evidence
    /// where this status has none of its own. A held, returning or fenced
    /// status is published whatever the evidence, so it stays, as do the
    /// user's settings and automation.
    pub(super) fn show_fan_stop(&mut self, observed: &Self) {
        let current = self.fan_stop_mut();
        if current["unavailableReason"] != UNSUPPORTED_DEVICE {
            return;
        }
        let Some(mut shown) = observed.feature_fields.get("fanStopStatus").cloned() else {
            return;
        };
        for member in USER_MEMBERS {
            shown[member] = current[member].clone();
        }
        *current = shown;
    }

    fn fan_stop_mut(&mut self) -> &mut Value {
        self.feature_fields
            .entry("fanStopStatus")
            .or_insert_with(public_status)
    }

    /// Managed's status on a device with reviewed Fan Stop evidence while
    /// the guardian is unavailable.
    pub(super) fn fan_stop_evident(mut self) -> Self {
        let status = self.fan_stop_mut();
        status["unavailableReason"] = GUARDIAN_UNAVAILABLE.into();
        status["message"] = UNAVAILABLE.into();
        self
    }

    /// Managed `FanStopController.GetStatus` in `RecoveryRequired`, which it
    /// publishes on any device while the guardian reservation read at start
    /// is not Clear (`recovery`), with managed's `WritesBlocked`.
    pub(crate) fn with_fan_stop_recovery(mut self, recovery: bool) -> Self {
        if recovery {
            let status = self.fan_stop_mut();
            status["requestedMode"] = 0.into();
            status["state"] = RECOVERY_REQUIRED.into();
            status["unavailableReason"] = 0.into();
            status["canStop"] = false.into();
            status["canReturnToAutomatic"] = false.into();
            status["normalFanControl"] = Value::Null;
            status["message"] = RECOVERY.into();
        }
        self.with_fan_stop_writes_blocked(recovery)
    }

    /// Managed `ProjectFanStopStatus`'s `WritesBlocked`, which recovery
    /// sets whatever every other projection decided.
    pub(crate) fn with_fan_stop_writes_blocked(mut self, recovery: bool) -> Self {
        self.writes_blocked |= recovery;
        self
    }

    /// The published status message, which managed's guardian path replies
    /// with when it refuses a mode request.
    pub(crate) fn fan_stop_message(&self) -> Option<&str> {
        self.feature_fields
            .get("fanStopStatus")?
            .get("message")?
            .as_str()
    }

    /// Managed `ProjectAutomaticFanStop` over a status that holds no Stop:
    /// the saved settings, and the automation state and pause reason
    /// `eligibility` shows for them.
    pub(crate) fn with_fan_stop_automation(
        mut self,
        settings: &FanStopSettings,
        eligibility: &Eligibility,
    ) -> Self {
        // Managed counts a Stopped or Starting status as a held Stop; without
        // the guardian client no status reaches either.
        let status = self.fan_stop_mut();
        let stop_held = matches!(status["state"].as_i64(), Some(2 | 5));
        let (state, reason) = eligibility.project(settings, stop_held);
        status["settings"] = settings_json(settings);
        status["automationState"] = state.wire().into();
        status["automationPauseReason"] = reason.wire().into();
        self
    }

    /// The saved Fan Stop settings, automation state and pause reason of
    /// `from`, where it carries them: a publication rebased onto a newer
    /// status keeps what its own projection read from the store.
    pub(super) fn carry_fan_stop_automation(&mut self, from: &Self) {
        let (Some(mine), Some(theirs)) = (
            self.feature_fields.get_mut("fanStopStatus"),
            from.feature_fields.get("fanStopStatus"),
        ) else {
            return;
        };
        for member in USER_MEMBERS {
            mine[member] = theirs[member].clone();
        }
    }

    /// Drops the user's settings and automation, which managed reports only
    /// to the active client, and the `canStop` projected for the user's
    /// pair: managed decides it for the caller (`RefreshAsync`), and a pair
    /// no projection decided it for is refused the Stop it would offer.
    pub(super) fn without_fan_stop_automation(&mut self) {
        if let Some(status) = self.feature_fields.get_mut("fanStopStatus") {
            let public = public_status();
            for member in USER_MEMBERS {
                status[member] = public[member].clone();
            }
        }
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        self.set_fan_stop_can_stop(false);
    }
}

/// Managed `FanStopState`.
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
pub(crate) mod state {
    pub(crate) const UNAVAILABLE: i32 = 0;
    pub(crate) const INACTIVE: i32 = 1;
    pub(crate) const STOPPED: i32 = 2;
    pub(crate) const AUTOMATIC: i32 = 3;
    pub(crate) const RECOVERY_REQUIRED: i32 = super::RECOVERY_REQUIRED;
    pub(crate) const STARTING: i32 = 5;
    pub(crate) const RETURNING_TO_AUTOMATIC: i32 = 6;
}

/// Managed `FanStopMode`.
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
pub(crate) mod mode {
    pub(crate) const AUTOMATIC: i32 = 0;
    pub(crate) const STOP: i32 = 1;
}

/// What the guardian controller publishes: its `FanStopStatus` members and
/// the client's availability, from which `Snapshot::with_fan_stop_guardian`
/// derives managed `FanStopController.GetStatus`.
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Guardian {
    pub(crate) requested_mode: i32,
    pub(crate) state: i32,
    pub(crate) can_stop: bool,
    pub(crate) can_return_to_automatic: bool,
    pub(crate) normal_fan_control: Option<Value>,
    pub(crate) message: Option<String>,
    /// Managed `FanStopUnavailableReason` of the backend, `0` when available.
    pub(crate) unavailable_reason: i32,
    /// The backend's own unavailable message, where it has one.
    pub(crate) unavailable_message: Option<String>,
}

#[cfg(feature = "service-fan-stop-guardian-client-v1")]
impl Guardian {
    /// The states managed `GetStatus` publishes whatever the evidence and
    /// the backend's availability are.
    pub(crate) fn retained(&self) -> bool {
        matches!(
            self.state,
            state::RECOVERY_REQUIRED
                | state::STOPPED
                | state::STARTING
                | state::RETURNING_TO_AUTOMATIC
        )
    }
}

#[cfg(feature = "service-fan-stop-guardian-client-v1")]
impl Snapshot {
    /// Managed `FanStopController.GetStatus` and `ProjectFanStopStatus`'s
    /// `SupportsFanStop`, over what the guardian controller published
    /// (`ServiceControlRuntime.FanStop.cs:236-256`). A held, starting,
    /// returning or fenced status is published as it is; otherwise a device
    /// without reviewed evidence keeps the no-evidence status, an
    /// unavailable backend publishes its reason with its own message or the
    /// controller's, and an available one the controller's status. It
    /// overwrites every member it decides, so a status it already projected
    /// projects the same.
    pub(crate) fn with_fan_stop_guardian(mut self, guardian: &Guardian, evident: bool) -> Self {
        self.project_retained_fan_stop(|observed| observed.with_fan_stop_guardian(guardian, true));
        let available = guardian.unavailable_reason == 0;
        let public = public_status();
        let status = self.fan_stop_mut();
        let mut write = |requested_mode: i32,
                         state: i32,
                         reason: i32,
                         can_stop: bool,
                         can_return: bool,
                         normal: Value,
                         message: Value| {
            status["requestedMode"] = requested_mode.into();
            status["state"] = state.into();
            status["unavailableReason"] = reason.into();
            status["canStop"] = can_stop.into();
            status["canReturnToAutomatic"] = can_return.into();
            status["normalFanControl"] = normal;
            status["message"] = message;
        };
        if guardian.retained() || evident && available {
            write(
                guardian.requested_mode,
                guardian.state,
                0,
                guardian.can_stop,
                guardian.can_return_to_automatic,
                guardian.normal_fan_control.clone().unwrap_or(Value::Null),
                guardian.message.clone().map_or(Value::Null, Value::from),
            );
        } else if evident {
            write(
                mode::AUTOMATIC,
                state::UNAVAILABLE,
                guardian.unavailable_reason,
                false,
                false,
                Value::Null,
                guardian
                    .unavailable_message
                    .as_deref()
                    .unwrap_or(UNAVAILABLE)
                    .into(),
            );
        } else {
            write(
                mode::AUTOMATIC,
                state::UNAVAILABLE,
                UNSUPPORTED_DEVICE,
                false,
                false,
                Value::Null,
                public["message"].clone(),
            );
        }
        // Capability is the backend's potential; the current admission stays
        // in `canStop`.
        if let Some(capabilities) = self.capabilities.as_mut() {
            let evidence = ["hasFanStopTrialEvidence", "hasFanStopSourceEvidence"]
                .into_iter()
                .any(|member| capabilities.get(member).and_then(Value::as_bool) == Some(true));
            if let Some(supported) = capabilities.get_mut("supportsFanStop") {
                *supported = (evidence && available).into();
            }
        }
        self
    }

    /// Managed `FanStopStatus.State`, as published.
    pub(crate) fn fan_stop_state(&self) -> Option<i64> {
        self.feature_fields
            .get("fanStopStatus")?
            .get("state")?
            .as_i64()
    }

    /// Managed `CanStop` for the caller this status is projected for
    /// (`RefreshAsync`): it describes the next possible activation, so it
    /// applies only while nothing is held, Inactive or Automatic.
    pub(crate) fn with_fan_stop_can_stop(mut self, can_stop: bool) -> Self {
        self.set_fan_stop_can_stop(can_stop);
        // Only `with_retained_fan_stop_offer` offers one on retained evidence.
        self.project_retained_fan_stop(|observed| observed.with_fan_stop_can_stop(false));
        self
    }

    pub(super) fn set_fan_stop_can_stop(&mut self, can_stop: bool) {
        let idle = [state::INACTIVE, state::AUTOMATIC].map(i64::from);
        if self
            .fan_stop_state()
            .is_some_and(|state| idle.contains(&state))
        {
            self.fan_stop_mut()["canStop"] = can_stop.into();
        }
    }

    /// Managed `ResolveCurrentFanIntent` as this status publishes it: the
    /// desired fan control a Stop leaves saved.
    pub(crate) fn desired_fan_control(&self) -> Option<Value> {
        self.desired_state.feature_fields.get("fanControl").cloned()
    }

    /// The confirmed performance preset of a status that still carries its
    /// last thermal read: managed `ConfirmedState.Performance`. A status
    /// whose read expired carries none, and neither does one that carries a
    /// reviewed laptop's read (`reviewed_model`).
    pub(crate) fn confirmed_preset(&self) -> Option<i32> {
        let preset = self
            .confirmed_state
            .as_ref()
            .filter(|_| self.reviewed_model().is_none())?
            .get("performance")?
            .as_i64()?;
        i32::try_from(preset).ok()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_decode_with_managed_defaults_and_refuse_what_the_codec_refuses() {
        assert_eq!(
            decode_settings(&json!({})).unwrap(),
            FanStopSettings::default()
        );
        let custom = decode_settings(&json!({"endMode": 1, "secondsAboveLimit": 9})).unwrap();
        assert_eq!((custom.end_mode, custom.seconds_above_limit), (1, 9));
        assert_eq!(
            settings_json(&decode_settings(&public_status()["settings"]).unwrap()),
            public_status()["settings"]
        );
        for refused in [
            json!({"endMode": 2}),
            json!({"cpuLimitCelsius": 9}),
            json!({"cpuLimitCelsius": 70}),
            json!({"secondsAboveLimit": 0}),
            json!({"secondsBelowLimits": 3601}),
            json!({"automaticEnabled": true, "automaticCpuBelowCelsius": 55}),
            json!({"endMode": "auto"}),
            json!({"cpuLimitCelsius": "55"}),
            json!({"cpuLimitCelsius": 55.5}),
            json!({"automaticEnabled": 1}),
            json!({"unknown": 0}),
            json!({"EndMode": 0}),
        ] {
            assert!(decode_settings(&refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn automation_shows_only_what_the_settings_enable() {
        let base = || Snapshot::observed_read_only(0, 0, false, false, vec![], None, String::new());
        let enabled = FanStopSettings {
            automatic_enabled: true,
            ..FanStopSettings::default()
        };
        let mut armed = Eligibility::default();
        assert!(armed.arm(armed));
        let mut manual = Eligibility::default();
        manual.pause(PauseReason::ManualAuto);
        let mut session = Eligibility::default();
        session.pause(PauseReason::SessionChanged);
        for (settings, eligibility, state, shown) in [
            (FanStopSettings::default(), armed, 0, 0),
            (FanStopSettings::default(), manual, 0, 0),
            (enabled, armed, 1, 0),
            (enabled, session, 2, 3),
        ] {
            let status = base().with_fan_stop_automation(&settings, &eligibility);
            let fan_stop = &status.feature_fields["fanStopStatus"];
            assert_eq!(fan_stop["automationState"], state);
            assert_eq!(fan_stop["automationPauseReason"], shown);
            assert_eq!(
                fan_stop["settings"]["automaticEnabled"],
                settings.automatic_enabled
            );
            let mut public = status.clone();
            public.without_fan_stop_automation();
            assert_eq!(public.feature_fields["fanStopStatus"], public_status());
        }
        let evident = base().with_fan_stop_evidence(true);
        assert_eq!(evident.fan_stop_message(), Some(UNAVAILABLE));
        assert_eq!(
            evident.feature_fields["fanStopStatus"]["unavailableReason"],
            GUARDIAN_UNAVAILABLE
        );
        assert_eq!(base().fan_stop_message(), Some(NO_EVIDENCE));
    }
}
