//! The managed ServiceMessages v95 shape shared by the installed Service and Agent candidates.
//! Preserve rich feature records verbatim; readiness consumes the core snapshot
//! and never interprets feature data as independent device or write evidence.

use std::io;
#[path = "fan_request.rs"]
mod fan_request;
pub(crate) use fan_request::FanOverride;
#[cfg(all(
    feature = "installed-service-candidate",
    feature = "service-profiles-v1"
))]
#[path = "service_status/profile_frame.rs"]
pub(crate) mod profile_frame;
#[path = "service_status/profiles.rs"]
mod profiles;
pub(crate) use profiles::ProfilesBody;
#[path = "service_status/lighting.rs"]
mod lighting;
pub(crate) use lighting::LightingBody;
#[path = "service_status/lighting_ops.rs"]
mod lighting_ops;
#[path = "service_status/one_shot.rs"]
mod one_shot;
pub(crate) use lighting_ops::{AmbientFrame, IndependentOverride, ReactiveKeyPulse, UniformFrame};
#[cfg(feature = "service-lighting-policy-v1")]
#[path = "service_status/lighting_policy.rs"]
mod lighting_policy;
#[cfg(feature = "service-lighting-v1")]
pub(crate) use lighting::{LightingOverride, PERSISTENT as LIGHTING_PERSISTENT};
#[cfg(feature = "service-lighting-policy-v1")]
pub(crate) use lighting_policy::{LightingPreferences, LightingView};
#[cfg(feature = "agent-microphone-mute-v1")]
pub(crate) use one_shot::MICROPHONE_MUTE_INDICATOR;
pub(crate) use one_shot::OneShotLaptopControl;
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
pub(crate) use one_shot::OneShotStatus;
#[path = "service_status/client_view.rs"]
mod client_view;
#[cfg(feature = "service-cooling-pad-v1")]
#[path = "service_status/cooling_pad.rs"]
pub(crate) mod cooling_pad;
#[cfg(feature = "service-fan-stop-v1")]
#[path = "service_status/fan_stop.rs"]
pub(crate) mod fan_stop;
#[path = "service_status/observation.rs"]
pub(crate) mod observation;
#[cfg(feature = "installed-service-candidate")]
#[cfg_attr(
    not(feature = "service-mailbox-observation-v1"),
    allow(dead_code, unused_imports) // Only the mailbox reader publishes one.
)]
#[path = "service_status/reviewed.rs"]
mod reviewed;
pub(crate) use client_view::ClientStatus;
#[path = "service_status/thermal_convergence.rs"]
pub(crate) mod thermal_convergence;
use thermal_convergence::ThermalConvergence;
#[cfg(feature = "agent-power-mode-automation-v1")]
#[path = "service_status/power_mode.rs"]
mod power_mode;
#[cfg(feature = "agent-power-mode-automation-v1")]
pub(crate) use power_mode::PowerModeFields;
#[cfg(feature = "agent-lighting-policy-v1")]
#[path = "service_status/lighting_idle.rs"]
mod lighting_idle;
#[cfg(feature = "agent-lighting-policy-v1")]
pub(crate) use lighting_idle::LightingIdleFields;
#[cfg(feature = "agent-lighting-input-v1")]
#[path = "service_status/lighting_input.rs"]
mod lighting_input;
#[cfg(feature = "agent-lighting-input-v1")]
pub(crate) use lighting_input::LightingInputFields;
#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-performance-shortcut-v1"
))]
#[path = "service_status/fn_input_reset.rs"]
mod fn_input_reset;
#[cfg(all(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-driver-v1"
))]
#[path = "service_status/host_function_key.rs"]
mod host_function_key;
#[cfg(feature = "agent-lighting-reactive-v1")]
#[path = "service_status/lighting_reactive.rs"]
mod lighting_reactive;
#[cfg(any(
    openblade_display_write,
    feature = "agent-lighting-policy-v1",
    feature = "agent-power-mode-automation-v1",
    feature = "agent-thx-audio-v1",
    all(
        feature = "agent-function-row-v1",
        feature = "agent-snap-tap-driver-v1"
    )
))]
#[path = "service_status/profile_power.rs"]
mod profile_power;
#[cfg(all(
    test,
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-driver-v1"
))]
pub(crate) use fn_input_reset::driver_row_vectors;
#[cfg(all(
    test,
    any(
        feature = "agent-function-row-v1",
        feature = "agent-performance-shortcut-v1"
    )
))]
pub(crate) use fn_input_reset::{Step as FnInputResetStep, fn_input_reset_vectors};
#[cfg(all(test, feature = "agent-function-row-v1"))]
pub(crate) use fn_input_reset::{patched as patched_status, recorded_base as recorded_status};
#[cfg(any(
    feature = "agent-dynamic-lighting-v1",
    feature = "service-dynamic-lighting-v1"
))]
#[path = "service_status/dynamic_lighting.rs"]
mod dynamic_lighting;
#[cfg(feature = "agent-microphone-mute-v1")]
#[path = "service_status/microphone_mute.rs"]
mod microphone_mute;
#[cfg(feature = "agent-performance-shortcut-v1")]
#[path = "service_status/performance_shortcut.rs"]
mod performance_shortcut;
#[cfg(feature = "agent-special-keys-v1")]
#[path = "service_status/special_keys.rs"]
mod special_keys;
#[cfg(feature = "agent-thx-audio-v1")]
#[path = "service_status/thx_audio.rs"]
mod thx_audio;
#[cfg(feature = "agent-dynamic-lighting-v1")]
pub(crate) use dynamic_lighting::DynamicLightingFields;
#[cfg(feature = "agent-lighting-input-v1")]
pub(crate) use lighting_ops::AMBIENT_HOLES;
#[cfg(feature = "agent-lighting-reactive-v1")]
pub(crate) use lighting_reactive::LightingReactiveFields;
#[cfg(feature = "agent-microphone-mute-v1")]
pub(crate) use microphone_mute::MicrophoneMuteFields;
#[cfg(feature = "agent-performance-shortcut-v1")]
pub(crate) use performance_shortcut::PerformanceShortcutFields;
#[cfg(feature = "agent-special-keys-v1")]
pub(crate) use special_keys::SpecialKeyFields;
#[cfg(feature = "agent-thx-audio-v1")]
pub(crate) use thx_audio::ThxAudioAutomationFields;

use openblade_windows_host::json_object::{self, nullable_object, object};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};

use crate::service_frame::{FRAME_TIMEOUT, invalid, is_guid, read_payload, write_frame};

pub(crate) const PIPE_NAME: &str = "OpenBlade.Service.v2";
pub(crate) const PROTOCOL_VERSION: i32 = crate::service_frame::PROTOCOL_VERSION;

pub(crate) fn production_path() -> String {
    format!(r"\\.\pipe\{PIPE_NAME}")
}

// LiveReadingSensors is a four-bit mask. The managed legacy default is All.
const ALL_LIVE_READINGS: u8 = 15;

/// The LiveReadingSensors bits this Service reads.
#[cfg(all(windows, feature = "service-live-readings-v1"))]
pub(crate) mod live_sensors {
    pub(crate) const BATTERY_POWER: u8 = 1;
    pub(crate) const FAN_SPEEDS: u8 = 2;
    pub(crate) const CPU_TEMPERATURE: u8 = 4;
    pub(crate) const GPU_TEMPERATURE: u8 = 8;
}

/// Managed `DisplayBrightnessHidUsage`: the one input a
/// `setDisplayBrightnessHidUsage` request may hold, from its validation to
/// the IOCTL that submits it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub(crate) enum DisplayBrightnessHidUsage {
    Released = 0x0000,
    Increment = 0x006F,
    Decrement = 0x0070,
}

impl DisplayBrightnessHidUsage {
    /// Managed `Enum.IsDefined(usage)`: the defined usage of a wire value.
    pub(crate) const fn from_wire(value: u16) -> Option<Self> {
        match value {
            0x0000 => Some(Self::Released),
            0x006F => Some(Self::Increment),
            0x0070 => Some(Self::Decrement),
            _ => None,
        }
    }

    /// The Consumer Control usage the IOCTL carries.
    #[cfg_attr(not(feature = "service-brightness-hid-usage-v1"), allow(dead_code))]
    pub(crate) const fn wire(self) -> u16 {
        self as u16
    }
}

// Decoded through `json_object`: managed reads the request and every nested
// struct member only from a JSON object, never a positional array.
#[derive(Clone, Deserialize, Serialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum StatusRequest {
    SetBatteryPolicy {
        version: i32,
        request_id: String,
        #[serde(deserialize_with = "object")]
        value: openblade_domain::battery_history::Policy,
    },
    SetBatteryProtection {
        version: i32,
        request_id: String,
        enabled: bool,
    },
    SetFullChargeOverride {
        version: i32,
        request_id: String,
        enabled: bool,
    },
    SetFanOverride {
        version: i32,
        request_id: String,
        #[serde(deserialize_with = "nullable_object")]
        value: Option<FanOverride>,
        #[serde(default)]
        settings: Option<Value>,
    },
    SetPerformanceOverride {
        version: i32,
        request_id: String,
        #[serde(deserialize_with = "nullable_object")]
        value: Option<PerformanceOverride>,
    },
    ReportApplicationContext {
        version: i32,
        request_id: String,
        instance_id: String,
        sequence: i64,
        #[serde(deserialize_with = "Deserialize::deserialize")]
        executable_path: Option<String>,
    },
    UpdateProfiles {
        version: i32,
        request_id: String,
        // Bound from the frame bytes by `decode`, not by serde.
        profiles: ProfilesBody,
    },
    /// Managed `SetThermalControlPolicyRequest`; `policy` is the managed
    /// `ThermalControlPolicy` value, which the codec requires to be defined.
    SetThermalControlPolicy {
        version: i32,
        request_id: String,
        policy: i32,
    },
    AcknowledgeThermalPolicyUpgradeDisclosure {
        version: i32,
        request_id: String,
    },
    /// Managed `ReapplyChangedSettingsRequest`.
    ReapplyChangedSettings {
        version: i32,
        request_id: String,
    },
    /// Managed `SetFanStopModeRequest`; `mode` is the managed `FanStopMode`
    /// value, which the codec requires to be defined.
    SetFanStopMode {
        version: i32,
        request_id: String,
        mode: i32,
    },
    /// Managed `SetFanStopSettingsRequest`. The codec requires well-formed
    /// settings (`fan_stop::decode_settings`).
    SetFanStopSettings {
        version: i32,
        request_id: String,
        #[serde(deserialize_with = "object")]
        settings: Value,
    },
    /// Managed `ResumeAutomaticFanStopRequest`.
    ResumeAutomaticFanStop {
        version: i32,
        request_id: String,
    },
    /// Managed `SetBatterySaverFanStopRequest`.
    SetBatterySaverFanStop {
        version: i32,
        request_id: String,
        enabled: bool,
    },
    GetStatus {
        version: i32,
        request_id: String,
    },
    SubscribeStatus {
        version: i32,
        request_id: String,
    },
    /// Managed `ExportDiagnosticsRequest`. `liveReadingsEnabled` is a
    /// required constructor member.
    ExportDiagnostics {
        version: i32,
        request_id: String,
        live_readings_enabled: bool,
    },
    /// Managed `CyclePerformanceShortcutRequest`; `source` is the managed
    /// `PerformanceShortcutSource`, which the codec requires to be defined.
    CyclePerformanceShortcut {
        version: i32,
        request_id: String,
        source: i32,
    },
    /// Managed `SetPerformanceShortcutPreviewRequest`. Every member is a
    /// required constructor member, `preset` included, which may be null.
    SetPerformanceShortcutPreview {
        version: i32,
        request_id: String,
        session_id: String,
        generation: i64,
        #[serde(deserialize_with = "Deserialize::deserialize")]
        preset: Option<i32>,
    },
    /// Managed `SetHyperBoostRequest`.
    SetHyperBoost {
        version: i32,
        request_id: String,
        enabled: bool,
    },
    /// Managed `RecoverHyperBoostRestoreRequest`.
    RecoverHyperBoostRestore {
        version: i32,
        request_id: String,
    },
    /// Managed `SetLightingOverrideRequest`.
    SetLightingOverride {
        version: i32,
        request_id: String,
        // Bound from the frame bytes by `decode`, not by serde.
        value: LightingBody,
    },
    /// Managed `SetDisplayBrightnessHidUsageRequest`: a
    /// `DisplayBrightnessHidUsage` wire value, defined once validated
    /// (`DisplayBrightnessHidUsage::from_wire`).
    SetDisplayBrightnessHidUsage {
        version: i32,
        request_id: String,
        usage: u16,
    },
    /// Managed `ShutdownOpenBladeRequest`: the Tray's complete shutdown.
    ShutdownOpenBlade {
        version: i32,
        request_id: String,
    },
    /// Managed `ReportSessionPowerTransitionRequest`: the Session Agent's
    /// relay of a suspend or resume, its QPC stamps on the machine clock.
    /// The codec requires a non-nil instance, a positive start and
    /// sequence, and a stamp no earlier than the start.
    ReportSessionPowerTransition {
        version: i32,
        request_id: String,
        instance_id: String,
        instance_started_qpc: i64,
        sequence: i64,
        timestamp_qpc: i64,
        suspending: bool,
    },
    /// Managed `StepKeyboardBrightnessRequest`: `KeyboardBrightnessDirection`
    /// and `OverrideLifetime` wire values, defined once validated.
    StepKeyboardBrightness {
        version: i32,
        request_id: String,
        direction: i32,
        lifetime: i32,
    },
    /// Managed `SetLightingRefreshRateRequest`: a `LightingRefreshRate` wire
    /// value, defined once validated.
    SetLightingRefreshRate {
        version: i32,
        request_id: String,
        refresh_rate: i32,
    },
    /// Managed `ApplyOneShotLaptopControlRequest`: its value `IsWellFormed`,
    /// validated at decode as the managed codec validates it.
    ApplyOneShotLaptopControl {
        version: i32,
        request_id: String,
        #[serde(deserialize_with = "object")]
        value: OneShotLaptopControl,
    },
    /// Managed `SetFirmwareCompatibilityOverrideRequest`.
    SetFirmwareCompatibilityOverride {
        version: i32,
        request_id: String,
        enabled: bool,
    },
    /// Managed `SetGpuClockTuningRequest`: `value` is the managed
    /// `GpuClockTuningSettings` and `lifetime` an `OverrideLifetime`; both are
    /// validated at decode as the managed codec validates them.
    SetGpuClockTuning {
        version: i32,
        request_id: String,
        #[serde(deserialize_with = "object")]
        value: Value,
        lifetime: i32,
    },
    /// Managed `SetExternalLightingOverridePolicyRequest`.
    SetExternalLightingOverridePolicy {
        version: i32,
        request_id: String,
        enabled: bool,
    },
    /// Managed `SetIndependentLightingOverrideRequest`: null, or a
    /// well-formed `ManualOverride<IndependentLightingSettings>`.
    SetIndependentLightingOverride {
        version: i32,
        request_id: String,
        #[serde(deserialize_with = "nullable_object")]
        value: Option<IndependentOverride>,
    },
    /// Managed `SetKeyboardLightingControlModeRequest`: a
    /// `KeyboardLightingControlMode` wire value, defined once validated.
    SetKeyboardLightingControlMode {
        version: i32,
        request_id: String,
        mode: i32,
    },
    /// Managed `SetLightingSuppressionRequest`: a defined
    /// `LightingSuppressionReason` once validated.
    SetLightingSuppression {
        version: i32,
        request_id: String,
        reason: i32,
        suppressed: bool,
    },
    /// Managed `PulseReactiveKeyRequest`.
    PulseReactiveKey {
        version: i32,
        request_id: String,
        #[serde(deserialize_with = "object")]
        pulse: ReactiveKeyPulse,
    },
    /// Managed `PushAmbientLightingFrameRequest`.
    PushAmbientLightingFrame {
        version: i32,
        request_id: String,
        rgb_bytes: AmbientFrame,
    },
    /// Managed `PushUniformLightingFrameRequest`: a non-null frame.
    PushUniformLightingFrame {
        version: i32,
        request_id: String,
        #[serde(deserialize_with = "object")]
        frame: UniformFrame,
    },
    /// Managed `SetPlaybackMuteIndicatorRequest`.
    SetPlaybackMuteIndicator {
        version: i32,
        request_id: String,
        muted: bool,
    },
    /// Managed `ReportWindowsDynamicLightingAdvisoryRequest`: a reportable
    /// advisory for a listed LampArray model once validated.
    ReportWindowsDynamicLightingAdvisory {
        version: i32,
        request_id: String,
        model_number: String,
        advisory: i32,
    },
    /// Managed `SetCoolingPadSettingsRequest`. The codec requires well-formed
    /// settings (`cooling_pad::decode_settings`).
    SetCoolingPadSettings {
        version: i32,
        request_id: String,
        #[serde(deserialize_with = "object")]
        settings: Value,
    },
    /// Managed `SetCoolingPadDemandLeaseRequest`.
    SetCoolingPadDemandLease {
        version: i32,
        request_id: String,
        lease_id: String,
        rpm: i32,
        duration_seconds: i32,
    },
    /// Managed `RemoveCoolingPadDemandLeaseRequest`.
    RemoveCoolingPadDemandLease {
        version: i32,
        request_id: String,
        lease_id: String,
    },
    /// Managed `ReadCoolingPadStatusRequest`.
    ReadCoolingPadStatus {
        version: i32,
        request_id: String,
    },
    /// Managed `ReleaseCoolingPadControlRequest`.
    ReleaseCoolingPadControl {
        version: i32,
        request_id: String,
    },
    ObserveState {
        include_live_readings: bool,
        #[serde(default = "all_live_readings")]
        requested_live_readings: u8,
        // Computed by the managed codec. Dispatch derives it from the
        // request fields so an advisory value cannot change admission.
        effective_live_readings: Option<u8>,
        version: i32,
        request_id: String,
    },
}

fn all_live_readings() -> u8 {
    ALL_LIVE_READINGS
}

/// What the read source needs of the ObserveState it serves.
#[cfg(feature = "service-mailbox-observation-v1")]
struct ObserveState {
    /// Its effective live-reading mask.
    #[cfg(feature = "service-live-readings-v1")]
    mask: u8,
    /// Whether it asks for any, whatever this build can read.
    poll: bool,
}

#[cfg(feature = "service-mailbox-observation-v1")]
tokio::task_local! {
    /// Set while the observation for an ObserveState is created
    /// (`StatusRequest::scope_observe_state`).
    static OBSERVE_STATE: ObserveState;
}

/// The effective live-reading mask of the ObserveState being served
/// (`StatusRequest::scope_observe_state`); none for any other read.
#[cfg(feature = "service-live-readings-v1")]
pub(crate) fn requested_live_readings() -> u8 {
    OBSERVE_STATE.try_with(|state| state.mask).unwrap_or(0)
}

/// Whether the observation being created serves an ObserveState
/// (`StatusRequest::scope_observe_state`), whatever live readings it asked
/// for. The Service's own reads do not.
#[cfg(feature = "service-mailbox-observation-v1")]
pub(crate) fn serving_observe_state() -> bool {
    OBSERVE_STATE.try_with(|_| ()).is_ok()
}

/// Whether that ObserveState asks for no live reading: a check someone asked
/// for (the tray's `CheckCurrentStateAsync`, the Session Agent's
/// `RefreshConfirmedPerformanceAfterFailureAsync`). A tray poll always asks
/// for one (`MainViewModel.ObserveStateAsync` sends nothing otherwise).
#[cfg(feature = "service-mailbox-observation-v1")]
pub(crate) fn serving_explicit_check() -> bool {
    OBSERVE_STATE.try_with(|state| !state.poll).unwrap_or(false)
}

#[cfg(feature = "installed-service-candidate")]
#[path = "service_status/capability_record.rs"]
pub(crate) mod capability_record;

/// The one model with reviewed Fan Stop evidence: managed admits trial
/// evidence on exact RZ09-0581 (`IsExactModelScopedRz090581Identity`) and
/// source evidence from its `FanStopModelContract` entry.
#[cfg(feature = "installed-service-candidate")]
pub(crate) const FAN_STOP_EVIDENCE_MODEL: &str = "RZ09-0581";

/// The exact model, as (model, vendor ID, product ID), whose confirmed state
/// the capability record (`capability_record`) describes.
#[cfg(all(windows, feature = "service-mailbox-observation-v1"))]
pub(crate) const OBSERVED_CAPABILITIES_MODEL: (&str, u16, u16) = ("RZ09-0581", 0x1532, 0x02e0);

/// Managed's three HyperBoost status members, as the metadata observer
/// establishes them. The default is what an absent member decodes to:
/// nothing observed.
#[cfg(feature = "service-hyperboost-v1")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HyperBoostStatus {
    /// Managed `PadlessHyperBoostEligibilityState`: 0 Unknown,
    /// 1 CoolingPadAbsent, 2 CoolingPadPresent.
    pub(crate) pad: u8,
    /// Managed `HyperBoostRestorePending`: managed's ownership journal names
    /// a restore it has not finished. `None` when no journal read has
    /// established an answer: it could not be read, or nothing was observed
    /// (`resolved`). Published as no pending restore.
    pub(crate) restore_pending: Option<bool>,
    /// Managed `HyperBoostBlockingControllers`. `None` is managed's null:
    /// no source-aware classification, so consumers apply the name policy
    /// (`RazerThermalControllerPolicy.GetBlockingControllers`).
    pub(crate) blockers: Option<Vec<String>>,
    /// Managed `hyperBoostJournalSafetyBlock` as native can establish it
    /// from the one journal it reads (`journal_safe`): the journal is not
    /// absent or Relinquished, so a restore is pending or managed left a
    /// document native cannot clear. `None` when the journal could not be
    /// read. It decides `writesBlocked` only and is never published.
    pub(crate) journal_blocked: Option<bool>,
}
#[cfg(feature = "service-hyperboost-v1")]
impl HyperBoostStatus {
    pub(crate) const PAD_ABSENT: u8 = 1;
    pub(crate) const PAD_PRESENT: u8 = 2;
    /// Nothing established: no pad observation, no journal read and no
    /// controller classification.
    pub(crate) const UNOBSERVED: Self = Self {
        pad: 0,
        restore_pending: None,
        blockers: None,
        journal_blocked: None,
    };

    /// The status to publish after `prior`, the answers the last published
    /// status reported (the pending restore and the journal block). A
    /// journal that could not be read keeps that answer, as managed preserves its presentation when its durable
    /// state cannot be read (`ServiceControlRuntime.cs` 10133-10152), so one
    /// failed read neither hides a pending restore nor invents one. With no
    /// earlier answer it reports the restore pending, as managed's recovery
    /// does for a journal it cannot inspect (4057-4069) and as every native
    /// HyperBoost request treats that journal (`JOURNAL_UNREADABLE`).
    pub(crate) fn resolved(mut self, prior: &Self) -> Self {
        self.restore_pending = self
            .restore_pending
            .or(prior.restore_pending)
            .or(Some(true));
        // The same rule for the block the journal decides: an unreadable
        // journal is not a safe one.
        self.journal_blocked = self
            .journal_blocked
            .or(prior.journal_blocked)
            .or(Some(true));
        self
    }

    /// Managed `HyperBoostBlockingControllers` from one controller
    /// observation (`ServiceControlRuntime.cs` 16216-16247): the blockers
    /// the status also lists as potential controllers, in that list's
    /// spelling and order (ordinal), once each ignoring case. ASCII case is
    /// enough: every name already matched an ASCII controller name, and
    /// `OrdinalIgnoreCase` folds no other letter to an ASCII one. The managed
    /// codec refuses a status whose blockers are not such a subset
    /// (`IpcMessageCodec.cs` 523-538).
    pub(crate) fn blocking(potential: &[String], blockers: &[String]) -> Vec<String> {
        let mut blocking: Vec<String> = Vec::new();
        for name in potential {
            if blockers.iter().any(|b| b.eq_ignore_ascii_case(name))
                && !blocking.iter().any(|b| b.eq_ignore_ascii_case(name))
            {
                blocking.push(name.clone());
            }
        }
        blocking
    }
}

#[cfg(feature = "installed-service-candidate")]
mod unserved;
#[cfg(any(
    feature = "service-lifecycle-shutdown-v1",
    feature = "service-lighting-policy-v1"
))]
pub(crate) use unserved::UNSUPPORTED;
#[cfg(feature = "installed-service-candidate")]
pub(crate) use unserved::UnservedRequest;

impl StatusRequest {
    /// The discriminator of every variant. `operation` maps each variant to
    /// its entry, so a new variant cannot be added without listing it here.
    #[cfg(feature = "installed-service-candidate")]
    pub(crate) const OPERATIONS: [&'static str; 45] = [
        "setBatteryPolicy",
        "setBatteryProtection",
        "setFullChargeOverride",
        "setFanOverride",
        "setPerformanceOverride",
        "reportApplicationContext",
        "getStatus",
        "subscribeStatus",
        "observeState",
        "updateProfiles",
        "setThermalControlPolicy",
        "acknowledgeThermalPolicyUpgradeDisclosure",
        "exportDiagnostics",
        "reapplyChangedSettings",
        "setFanStopMode",
        "setFanStopSettings",
        "resumeAutomaticFanStop",
        "setBatterySaverFanStop",
        "cyclePerformanceShortcut",
        "setPerformanceShortcutPreview",
        "setHyperBoost",
        "recoverHyperBoostRestore",
        "setLightingOverride",
        "setDisplayBrightnessHidUsage",
        "shutdownOpenBlade",
        "reportSessionPowerTransition",
        "stepKeyboardBrightness",
        "setLightingRefreshRate",
        "applyOneShotLaptopControl",
        "setFirmwareCompatibilityOverride",
        "setExternalLightingOverridePolicy",
        "setIndependentLightingOverride",
        "setKeyboardLightingControlMode",
        "setLightingSuppression",
        "pulseReactiveKey",
        "pushAmbientLightingFrame",
        "pushUniformLightingFrame",
        "setPlaybackMuteIndicator",
        "reportWindowsDynamicLightingAdvisory",
        "setGpuClockTuning",
        "setCoolingPadSettings",
        "setCoolingPadDemandLease",
        "removeCoolingPadDemandLease",
        "readCoolingPadStatus",
        "releaseCoolingPadControl",
    ];

    #[cfg(all(test, feature = "installed-service-candidate"))]
    pub(crate) fn operation(&self) -> &'static str {
        Self::OPERATIONS[match self {
            Self::SetBatteryPolicy { .. } => 0,
            Self::SetBatteryProtection { .. } => 1,
            Self::SetFullChargeOverride { .. } => 2,
            Self::SetFanOverride { .. } => 3,
            Self::SetPerformanceOverride { .. } => 4,
            Self::ReportApplicationContext { .. } => 5,
            Self::GetStatus { .. } => 6,
            Self::SubscribeStatus { .. } => 7,
            Self::ObserveState { .. } => 8,
            Self::UpdateProfiles { .. } => 9,
            Self::SetThermalControlPolicy { .. } => 10,
            Self::AcknowledgeThermalPolicyUpgradeDisclosure { .. } => 11,
            Self::ExportDiagnostics { .. } => 12,
            Self::ReapplyChangedSettings { .. } => 13,
            Self::SetFanStopMode { .. } => 14,
            Self::SetFanStopSettings { .. } => 15,
            Self::ResumeAutomaticFanStop { .. } => 16,
            Self::SetBatterySaverFanStop { .. } => 17,
            Self::CyclePerformanceShortcut { .. } => 18,
            Self::SetPerformanceShortcutPreview { .. } => 19,
            Self::SetHyperBoost { .. } => 20,
            Self::RecoverHyperBoostRestore { .. } => 21,
            Self::SetLightingOverride { .. } => 22,
            Self::SetDisplayBrightnessHidUsage { .. } => 23,
            Self::ShutdownOpenBlade { .. } => 24,
            Self::ReportSessionPowerTransition { .. } => 25,
            Self::StepKeyboardBrightness { .. } => 26,
            Self::SetLightingRefreshRate { .. } => 27,
            Self::ApplyOneShotLaptopControl { .. } => 28,
            Self::SetFirmwareCompatibilityOverride { .. } => 29,
            Self::SetExternalLightingOverridePolicy { .. } => 30,
            Self::SetIndependentLightingOverride { .. } => 31,
            Self::SetKeyboardLightingControlMode { .. } => 32,
            Self::SetLightingSuppression { .. } => 33,
            Self::PulseReactiveKey { .. } => 34,
            Self::PushAmbientLightingFrame { .. } => 35,
            Self::PushUniformLightingFrame { .. } => 36,
            Self::SetPlaybackMuteIndicator { .. } => 37,
            Self::ReportWindowsDynamicLightingAdvisory { .. } => 38,
            Self::SetGpuClockTuning { .. } => 39,
            Self::SetCoolingPadSettings { .. } => 40,
            Self::SetCoolingPadDemandLease { .. } => 41,
            Self::RemoveCoolingPadDemandLease { .. } => 42,
            Self::ReadCoolingPadStatus { .. } => 43,
            Self::ReleaseCoolingPadControl { .. } => 44,
        }]
    }

    /// Whether this composition dispatches `operation` through its typed
    /// decoder, matching the feature checks in `validate`. A served request
    /// that fails that decoder closes the connection; every other managed
    /// operation gets the typed unsupported reply.
    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn serves(operation: &str) -> bool {
        const THERMAL: bool = cfg!(feature = "service-thermal-mutation-v1");
        const FAN: bool = cfg!(feature = "service-fan-mutation-v2");
        const BATTERY: bool = cfg!(feature = "service-battery-policy-v1");
        const PROFILES: bool = cfg!(feature = "service-profiles-v1");
        const EXPORT: bool = cfg!(feature = "service-diagnostics-export-v1");
        const POLICY: bool = cfg!(feature = "service-profile-triggers-v1");
        const CONVERGENCE: bool = cfg!(feature = "service-thermal-convergence-v1");
        const FAN_STOP: bool = cfg!(feature = "service-fan-stop-v1");
        const SHORTCUT: bool = cfg!(feature = "service-performance-shortcut-v1");
        const HYPERBOOST: bool = cfg!(feature = "service-hyperboost-v1");
        const LIGHTING: bool = cfg!(feature = "service-lighting-v1");
        const BRIGHTNESS: bool = cfg!(feature = "service-brightness-hid-usage-v1");
        const SHUTDOWN: bool = cfg!(feature = "service-lifecycle-shutdown-v1");
        const RELAY: bool = cfg!(feature = "service-session-power-relay-v1");
        const ONE_SHOT: bool = cfg!(feature = "service-one-shot-laptop-controls-v1");
        const FIRMWARE_OVERRIDE: bool = cfg!(feature = "service-firmware-override-v1");
        const GPU_CLOCK_TUNING: bool = cfg!(feature = "service-gpu-clock-tuning-v1");
        const LIGHTING_POLICY: bool = cfg!(feature = "service-lighting-policy-v1");
        // The host lighting input (slice L4d): key pulses, session frames and the
        // playback mute indicator.
        const LIGHTING_INPUT: bool = cfg!(feature = "service-lighting-input-v1");
        const COOLING_PAD: bool = cfg!(feature = "service-cooling-pad-v1");
        const COMPILED: [bool; 45] = [
            BATTERY,
            BATTERY,
            BATTERY,
            FAN,
            THERMAL,
            THERMAL,
            true,
            true,
            true,
            PROFILES,
            POLICY,
            POLICY,
            EXPORT,
            CONVERGENCE,
            FAN_STOP,
            FAN_STOP,
            FAN_STOP,
            FAN_STOP,
            SHORTCUT,
            SHORTCUT,
            HYPERBOOST,
            HYPERBOOST,
            LIGHTING,
            BRIGHTNESS,
            SHUTDOWN,
            RELAY,
            LIGHTING && PROFILES,
            LIGHTING && PROFILES,
            ONE_SHOT,
            FIRMWARE_OVERRIDE,
            LIGHTING_POLICY,
            LIGHTING_POLICY,
            LIGHTING_POLICY,
            LIGHTING_POLICY,
            LIGHTING_INPUT,
            LIGHTING_INPUT,
            LIGHTING_POLICY,
            LIGHTING_INPUT,
            LIGHTING_POLICY,
            GPU_CLOCK_TUNING,
            COOLING_PAD,
            COOLING_PAD,
            COOLING_PAD,
            COOLING_PAD,
            COOLING_PAD,
        ];
        Self::OPERATIONS
            .iter()
            .zip(COMPILED)
            .any(|(name, compiled)| compiled && *name == operation)
    }

    pub(crate) fn get(request_id: String) -> io::Result<Self> {
        let request = Self::GetStatus {
            version: PROTOCOL_VERSION,
            request_id,
        };
        request.validate()?;
        Ok(request)
    }

    #[cfg(feature = "native-agent-entry-compile-check")]
    pub(crate) fn observe_performance(request_id: String) -> io::Result<Self> {
        let request = Self::ObserveState {
            version: PROTOCOL_VERSION,
            request_id,
            include_live_readings: false,
            requested_live_readings: 0,
            effective_live_readings: Some(0),
        };
        request.validate()?;
        Ok(request)
    }

    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn decode_get(payload: &[u8]) -> io::Result<Self> {
        let request = Self::decode(payload)?;
        if !matches!(request, Self::GetStatus { .. }) {
            return Err(invalid("invalid GetStatus operation"));
        }
        Ok(request)
    }

    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn decode(payload: &[u8]) -> io::Result<Self> {
        openblade_domain::thermal_history::validate_json_members(payload)
            .map_err(|_| invalid("duplicate Service request member"))?;
        #[cfg_attr(
            not(any(feature = "service-profiles-v1", feature = "service-lighting-v1")),
            allow(unused_mut)
        )]
        let mut request: Self = json_object::from_slice(payload)
            .map_err(|_| invalid("invalid Service status request"))?;
        request.validate()?;
        #[cfg(feature = "service-profiles-v1")]
        if let Self::UpdateProfiles { profiles, .. } = &mut request {
            *profiles = ProfilesBody::bind(payload)?;
        }
        #[cfg(feature = "service-lighting-v1")]
        if let Self::SetLightingOverride { value, .. } = &mut request {
            *value = LightingBody::bind(payload)?;
        }
        Ok(request)
    }

    pub(crate) fn is_subscription(&self) -> bool {
        matches!(self, Self::SubscribeStatus { .. })
    }

    pub(crate) fn is_observation(&self) -> bool {
        matches!(self, Self::ObserveState { .. })
    }

    pub(crate) fn is_export(&self) -> bool {
        matches!(self, Self::ExportDiagnostics { .. })
    }

    /// Managed `EffectiveLiveReadings`: the requested sensors when
    /// `includeLiveReadings` is set, otherwise none. Derived from the request
    /// fields, never the advisory wire value, as dispatch admission is.
    #[cfg(feature = "service-live-readings-v1")]
    pub(crate) fn live_reading_mask(&self) -> u8 {
        match self {
            Self::ObserveState {
                include_live_readings: true,
                requested_live_readings,
                ..
            } => *requested_live_readings & ALL_LIVE_READINGS,
            _ => 0,
        }
    }

    /// Runs `observe` as the observation this ObserveState serves
    /// (`requested_live_readings`, `serving_observe_state`,
    /// `serving_explicit_check`). A read source reads these while its observation is created, so the scope need not
    /// cover the returned future. Any other request, and a build without
    /// the mailbox reader, only runs `observe`.
    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn scope_observe_state<R>(&self, observe: impl FnOnce() -> R) -> R {
        #[cfg(feature = "service-mailbox-observation-v1")]
        if self.is_observation() {
            let state = ObserveState {
                #[cfg(feature = "service-live-readings-v1")]
                mask: self.live_reading_mask(),
                poll: self.requests_live_readings(),
            };
            return OBSERVE_STATE.sync_scope(state, observe);
        }
        observe()
    }

    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn requests_live_readings(&self) -> bool {
        matches!(
            self,
            Self::ObserveState {
                include_live_readings: true,
                requested_live_readings: 1..,
                ..
            }
        )
    }

    pub(crate) fn header(&self) -> (i32, &str) {
        match self {
            Self::SetBatteryPolicy {
                version,
                request_id,
                ..
            }
            | Self::SetBatteryProtection {
                version,
                request_id,
                ..
            }
            | Self::SetFullChargeOverride {
                version,
                request_id,
                ..
            } => (*version, request_id),
            Self::SetFanOverride {
                version,
                request_id,
                ..
            } => (*version, request_id),
            Self::SetPerformanceOverride {
                version,
                request_id,
                ..
            }
            | Self::ReportApplicationContext {
                version,
                request_id,
                ..
            }
            | Self::UpdateProfiles {
                version,
                request_id,
                ..
            }
            | Self::SetThermalControlPolicy {
                version,
                request_id,
                ..
            }
            | Self::SetFanStopMode {
                version,
                request_id,
                ..
            }
            | Self::SetFanStopSettings {
                version,
                request_id,
                ..
            }
            | Self::SetBatterySaverFanStop {
                version,
                request_id,
                ..
            }
            | Self::CyclePerformanceShortcut {
                version,
                request_id,
                ..
            }
            | Self::SetPerformanceShortcutPreview {
                version,
                request_id,
                ..
            }
            | Self::SetHyperBoost {
                version,
                request_id,
                ..
            }
            | Self::SetLightingOverride {
                version,
                request_id,
                ..
            }
            | Self::SetDisplayBrightnessHidUsage {
                version,
                request_id,
                ..
            }
            | Self::StepKeyboardBrightness {
                version,
                request_id,
                ..
            }
            | Self::SetLightingRefreshRate {
                version,
                request_id,
                ..
            }
            | Self::SetFirmwareCompatibilityOverride {
                version,
                request_id,
                ..
            }
            | Self::SetGpuClockTuning {
                version,
                request_id,
                ..
            }
            | Self::ApplyOneShotLaptopControl {
                version,
                request_id,
                ..
            }
            | Self::SetExternalLightingOverridePolicy {
                version,
                request_id,
                ..
            }
            | Self::SetIndependentLightingOverride {
                version,
                request_id,
                ..
            }
            | Self::SetKeyboardLightingControlMode {
                version,
                request_id,
                ..
            }
            | Self::SetLightingSuppression {
                version,
                request_id,
                ..
            }
            | Self::PulseReactiveKey {
                version,
                request_id,
                ..
            }
            | Self::PushAmbientLightingFrame {
                version,
                request_id,
                ..
            }
            | Self::PushUniformLightingFrame {
                version,
                request_id,
                ..
            }
            | Self::SetPlaybackMuteIndicator {
                version,
                request_id,
                ..
            }
            | Self::ReportWindowsDynamicLightingAdvisory {
                version,
                request_id,
                ..
            }
            | Self::SetCoolingPadSettings {
                version,
                request_id,
                ..
            }
            | Self::SetCoolingPadDemandLease {
                version,
                request_id,
                ..
            }
            | Self::RemoveCoolingPadDemandLease {
                version,
                request_id,
                ..
            } => (*version, request_id),
            Self::ExportDiagnostics {
                version,
                request_id,
                ..
            }
            | Self::AcknowledgeThermalPolicyUpgradeDisclosure {
                version,
                request_id,
            }
            | Self::ReapplyChangedSettings {
                version,
                request_id,
            }
            | Self::ResumeAutomaticFanStop {
                version,
                request_id,
            }
            | Self::RecoverHyperBoostRestore {
                version,
                request_id,
            }
            | Self::GetStatus {
                version,
                request_id,
            }
            | Self::SubscribeStatus {
                version,
                request_id,
            }
            | Self::ShutdownOpenBlade {
                version,
                request_id,
            }
            | Self::ReadCoolingPadStatus {
                version,
                request_id,
            }
            | Self::ReleaseCoolingPadControl {
                version,
                request_id,
            }
            | Self::ReportSessionPowerTransition {
                version,
                request_id,
                ..
            }
            | Self::ObserveState {
                version,
                request_id,
                ..
            } => (*version, request_id),
        }
    }

    pub(crate) fn battery_request(&self) -> Option<openblade_domain::battery_history::Request> {
        use openblade_domain::battery_history::Request;
        match self {
            Self::SetBatteryPolicy { value, .. } => Some(Request::SetBatteryPolicy {
                value: value.clone(),
            }),
            Self::SetBatteryProtection { enabled, .. } => {
                Some(Request::SetBatteryProtection { enabled: *enabled })
            }
            Self::SetFullChargeOverride { enabled, .. } => {
                Some(Request::SetFullChargeOverride { enabled: *enabled })
            }
            _ => None,
        }
    }

    /// The usage of a `setDisplayBrightnessHidUsage` request. Validation
    /// refuses an undefined one, so every decoded request has one.
    #[cfg_attr(not(feature = "service-brightness-hid-usage-v1"), allow(dead_code))]
    pub(crate) fn display_brightness_hid_usage(&self) -> Option<DisplayBrightnessHidUsage> {
        match self {
            Self::SetDisplayBrightnessHidUsage { usage, .. } => {
                DisplayBrightnessHidUsage::from_wire(*usage)
            }
            _ => None,
        }
    }

    fn validate(&self) -> io::Result<()> {
        if let Some(request) = self.battery_request() {
            if !cfg!(feature = "service-battery-policy-v1") {
                return Err(invalid("signed battery composition is unavailable"));
            }
            request.validate()?;
        }
        if matches!(
            self,
            Self::SetFanOverride { .. }
                | Self::SetPerformanceOverride { .. }
                | Self::ReportApplicationContext { .. }
        ) && !cfg!(feature = "service-thermal-mutation-v1")
        {
            return Err(invalid("this signed composition is read-only"));
        }
        if matches!(self, Self::UpdateProfiles { .. }) && !cfg!(feature = "service-profiles-v1") {
            return Err(invalid("signed profile composition is unavailable"));
        }
        if matches!(self, Self::ExportDiagnostics { .. })
            && !cfg!(feature = "service-diagnostics-export-v1")
        {
            return Err(invalid(
                "signed diagnostic export composition is unavailable",
            ));
        }
        if matches!(
            self,
            Self::SetThermalControlPolicy { .. }
                | Self::AcknowledgeThermalPolicyUpgradeDisclosure { .. }
        ) && !cfg!(feature = "service-profile-triggers-v1")
        {
            return Err(invalid("signed thermal policy composition is unavailable"));
        }
        if matches!(self, Self::ReapplyChangedSettings { .. })
            && !cfg!(feature = "service-thermal-convergence-v1")
        {
            return Err(invalid(
                "signed thermal convergence composition is unavailable",
            ));
        }
        if matches!(
            self,
            Self::SetFanStopMode { .. }
                | Self::SetFanStopSettings { .. }
                | Self::ResumeAutomaticFanStop { .. }
                | Self::SetBatterySaverFanStop { .. }
        ) && !cfg!(feature = "service-fan-stop-v1")
        {
            return Err(invalid("signed Fan Stop composition is unavailable"));
        }
        // Managed `IpcMessageCodec`: `Enum.IsDefined(set.Mode)`, and
        // `FanStopSettings.IsWellFormed(set.Settings)`.
        if let Self::SetFanStopMode { mode, .. } = self
            && !matches!(*mode, 0 | 1)
        {
            return Err(invalid("Fan Stop mode is undefined"));
        }
        #[cfg(feature = "service-fan-stop-v1")]
        if let Self::SetFanStopSettings { settings, .. } = self {
            fan_stop::decode_settings(settings)?;
        }
        if matches!(
            self,
            Self::CyclePerformanceShortcut { .. } | Self::SetPerformanceShortcutPreview { .. }
        ) && !cfg!(feature = "service-performance-shortcut-v1")
        {
            return Err(invalid(
                "signed performance shortcut composition is unavailable",
            ));
        }
        if matches!(
            self,
            Self::SetHyperBoost { .. } | Self::RecoverHyperBoostRestore { .. }
        ) && !cfg!(feature = "service-hyperboost-v1")
        {
            return Err(invalid("signed HyperBoost composition is unavailable"));
        }
        if matches!(self, Self::SetLightingOverride { .. })
            && !cfg!(feature = "service-lighting-v1")
        {
            return Err(invalid("signed lighting composition is unavailable"));
        }
        // Both need the saved preferences and profiles (`lighting_controls`).
        if matches!(
            self,
            Self::StepKeyboardBrightness { .. } | Self::SetLightingRefreshRate { .. }
        ) && !cfg!(all(
            feature = "service-lighting-v1",
            feature = "service-profiles-v1"
        )) {
            return Err(invalid("signed lighting composition is unavailable"));
        }
        // Managed `IpcMessageCodec`: `Enum.IsDefined` for each enum member.
        if let Self::StepKeyboardBrightness {
            direction,
            lifetime,
            ..
        } = self
            && (!matches!(direction, 0 | 1) || !matches!(lifetime, 0 | 1))
        {
            return Err(invalid("keyboard brightness step is undefined"));
        }
        if let Self::SetLightingRefreshRate { refresh_rate, .. } = self
            && !matches!(refresh_rate, 0 | 1)
        {
            return Err(invalid("lighting refresh rate is undefined"));
        }
        self.validate_lighting_policy()?;
        if matches!(self, Self::SetFirmwareCompatibilityOverride { .. })
            && !cfg!(feature = "service-firmware-override-v1")
        {
            return Err(invalid(
                "signed firmware compatibility override composition is unavailable",
            ));
        }
        // Managed `IpcMessageCodec`: `GpuClockTuningSettings.IsWellFormed` and
        // `Enum.IsDefined(set.Lifetime)`.
        if let Self::SetGpuClockTuning {
            value, lifetime, ..
        } = self
        {
            if !cfg!(feature = "service-gpu-clock-tuning-v1") {
                return Err(invalid(
                    "signed GPU clock tuning composition is unavailable",
                ));
            }
            if openblade_domain::thermal_history::validate_gpu_tuning(value).is_err()
                || !matches!(lifetime, 0 | 1)
            {
                return Err(invalid("the GPU clock tuning request is invalid"));
            }
        }
        // Managed `IpcMessageCodec`: a value that `IsWellFormed`.
        if let Self::ApplyOneShotLaptopControl { value, .. } = self {
            if !cfg!(feature = "service-one-shot-laptop-controls-v1") {
                return Err(invalid(
                    "signed one-shot laptop-control composition is unavailable",
                ));
            }
            if value.setting().is_none() {
                return Err(invalid("the laptop control request is invalid"));
            }
        }
        // Managed `IpcMessageCodec`: `Enum.IsDefined(set.Usage)`.
        if let Self::SetDisplayBrightnessHidUsage { usage, .. } = self {
            if !cfg!(feature = "service-brightness-hid-usage-v1") {
                return Err(invalid(
                    "signed display-brightness input composition is unavailable",
                ));
            }
            if DisplayBrightnessHidUsage::from_wire(*usage).is_none() {
                return Err(invalid("display-brightness HID usage is undefined"));
            }
        }
        #[cfg(feature = "service-cooling-pad-v1")]
        self.validate_cooling_pad()?;
        #[cfg(not(feature = "service-cooling-pad-v1"))]
        if matches!(
            self,
            Self::SetCoolingPadSettings { .. }
                | Self::SetCoolingPadDemandLease { .. }
                | Self::RemoveCoolingPadDemandLease { .. }
                | Self::ReadCoolingPadStatus { .. }
                | Self::ReleaseCoolingPadControl { .. }
        ) {
            return Err(invalid("signed cooling pad composition is unavailable"));
        }
        if matches!(self, Self::ShutdownOpenBlade { .. })
            && !cfg!(feature = "service-lifecycle-shutdown-v1")
        {
            return Err(invalid("signed shutdown composition is unavailable"));
        }
        if let Self::ReportSessionPowerTransition {
            instance_id,
            instance_started_qpc,
            sequence,
            timestamp_qpc,
            ..
        } = self
        {
            if !cfg!(feature = "service-session-power-relay-v1") {
                return Err(invalid(
                    "signed session power relay composition is unavailable",
                ));
            }
            // Managed `IpcMessageCodec`: a non-nil instance, a positive start
            // and sequence, and a stamp no earlier than the start.
            if !is_guid(instance_id)
                || *instance_started_qpc <= 0
                || *sequence <= 0
                || timestamp_qpc < instance_started_qpc
            {
                return Err(invalid("invalid session power transition report"));
            }
        }
        // Managed `IpcMessageCodec`: `Enum.IsDefined(cycle.Source)`, and for a
        // preview a non-empty session, a positive generation and a defined or
        // null preset.
        if let Self::CyclePerformanceShortcut { source, .. } = self
            && !matches!(*source, 0 | 1)
        {
            return Err(invalid("performance shortcut source is undefined"));
        }
        if let Self::SetPerformanceShortcutPreview {
            session_id,
            generation,
            preset,
            ..
        } = self
            && (!is_guid(session_id)
                || *generation <= 0
                || preset.is_some_and(|preset| !(0..=9).contains(&preset)))
        {
            return Err(invalid("invalid performance shortcut preview"));
        }
        // Managed `IpcMessageCodec`: `Enum.IsDefined(set.Policy)`.
        if let Self::SetThermalControlPolicy { policy, .. } = self
            && !matches!(
                *policy,
                thermal_convergence::MAINTAIN | thermal_convergence::STRICT
            )
        {
            return Err(invalid("thermal control policy is undefined"));
        }
        if let Self::SetPerformanceOverride {
            value: Some(value), ..
        } = self
        {
            value.validate()?;
        }
        if let Self::SetFanOverride {
            value, settings, ..
        } = self
        {
            if !cfg!(feature = "service-fan-mutation-v2") {
                return Err(invalid("signed fan composition is unavailable"));
            }
            openblade_domain::fan_history::validate_wire_requested(
                &serde_json::json!({"value":value,"settings":settings}),
            )?;
        }
        let (version, request_id) = self.header();
        if version != PROTOCOL_VERSION || !is_guid(request_id) {
            return Err(invalid("invalid Service status version or request ID"));
        }
        if let Self::ObserveState {
            include_live_readings,
            requested_live_readings,
            effective_live_readings,
            ..
        } = self
            && (*requested_live_readings & !ALL_LIVE_READINGS != 0
                || effective_live_readings.is_some_and(|effective| {
                    effective
                        != if *include_live_readings {
                            *requested_live_readings
                        } else {
                            0
                        }
                }))
        {
            return Err(invalid("invalid ObserveState live readings selector"));
        }
        Ok(())
    }

    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.header().1.eq_ignore_ascii_case(other.header().1)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Frame {
    Response,
}

// Check confirmation fields before Snapshot's feature maps can collapse
// duplicate members. GetStatus and SubscribeStatus keep their existing codec.
#[derive(Deserialize)]
struct ObserveReplyMembers {
    #[serde(rename = "status", deserialize_with = "object")]
    _status: ObserveStatusMembers,
}

#[derive(Deserialize)]
struct ObserveStatusMembers {
    #[serde(rename = "observationReason")]
    _observation_reason: Option<serde::de::IgnoredAny>,
    #[serde(rename = "unconfirmedWrites")]
    _unconfirmed_writes: Option<serde::de::IgnoredAny>,
    #[serde(
        rename = "confirmedState",
        default,
        deserialize_with = "nullable_object"
    )]
    _confirmed_state: Option<ObservedPerformanceMember>,
    #[serde(
        rename = "fanStopStatus",
        default,
        deserialize_with = "nullable_object"
    )]
    _fan_stop_status: Option<ObservedFanStopMember>,
}

#[derive(Deserialize)]
struct ObservedPerformanceMember {
    #[serde(rename = "performance")]
    _performance: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct ObservedFanStopMember {
    #[serde(rename = "state")]
    _state: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StatusResponse<S = ClientStatus> {
    frame: Frame,
    version: i32,
    request_id: String,
    success: bool,
    error: Option<String>,
    status: Option<S>,
    result: Option<Value>,
    archive: Option<Value>,
    error_code: Option<i32>,
}

/// What the Service writes, which carries only the client's form of a status.
impl StatusResponse {
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(crate) fn mutation(request: &StatusRequest, outcome: Value) -> Self {
        Self {
            frame: Frame::Response,
            version: PROTOCOL_VERSION,
            request_id: request.header().1.to_ascii_lowercase(),
            success: true,
            error: None,
            // v95 success frames carry exactly one body. Status is published
            // separately through GetStatus, ObserveState and subscriptions.
            status: None,
            result: Some(outcome),
            archive: None,
            error_code: None,
        }
    }

    pub(crate) fn success(request: &StatusRequest, status: Snapshot) -> Self {
        Self {
            frame: Frame::Response,
            version: PROTOCOL_VERSION,
            request_id: request.header().1.to_ascii_lowercase(),
            success: true,
            error: None,
            status: Some(ClientStatus::of(status)),
            result: None,
            archive: None,
            error_code: None,
        }
    }

    /// Managed `Success(requestId, archive)`: the archive is the one body.
    #[cfg(feature = "service-diagnostics-export-v1")]
    pub(crate) fn archive(request: &StatusRequest, file_name: String, zip_bytes: String) -> Self {
        Self {
            frame: Frame::Response,
            version: PROTOCOL_VERSION,
            request_id: request.header().1.to_ascii_lowercase(),
            success: true,
            error: None,
            status: None,
            result: None,
            archive: Some(serde_json::json!({
                "suggestedFileName": file_name,
                "zipBytes": zip_bytes,
            })),
            error_code: None,
        }
    }

    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn failure(request: &StatusRequest, error: &str, error_code: Option<i32>) -> Self {
        Self {
            frame: Frame::Response,
            version: PROTOCOL_VERSION,
            request_id: request.header().1.to_ascii_lowercase(),
            success: false,
            error: Some(error.to_owned()),
            status: None,
            result: None,
            archive: None,
            error_code,
        }
    }
}

/// What a client reads.
impl StatusResponse<Snapshot> {
    #[cfg(all(test, feature = "installed-service-candidate"))]
    pub(crate) fn verify(payload: &[u8], request: &StatusRequest) -> io::Result<()> {
        Self::decode(payload, request, Some(0)).map(drop)
    }

    fn decode(
        payload: &[u8],
        request: &StatusRequest,
        expected_access: Option<i32>,
    ) -> io::Result<Snapshot> {
        let reply: Self = json_object::from_slice(payload)
            .map_err(|_| invalid("invalid Service status response"))?;
        if reply.version != PROTOCOL_VERSION
            || !reply.request_id.eq_ignore_ascii_case(request.header().1)
        {
            return Err(invalid("uncorrelated Service status response"));
        }
        if request.is_subscription()
            && !reply.success
            && reply.error_code == Some(0) // ServiceResponseErrorCode.CapacityUnavailable
            && reply.error.as_ref().is_some_and(|error| !error.trim().is_empty())
            && reply.status.is_none()
            && reply.result.is_none()
            && reply.archive.is_none()
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Service subscription capacity is unavailable",
            ));
        }
        if request.is_observation()
            && !reply.success
            && reply
                .error
                .as_ref()
                .is_some_and(|error| !error.trim().is_empty())
            && reply.status.is_none()
            && reply.result.is_none()
            && reply.archive.is_none()
            && reply.error_code.is_none()
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Service refused fresh state observation",
            ));
        }
        if !reply.success
            || reply.error.is_some()
            || reply.result.is_some()
            || reply.archive.is_some()
            || reply.error_code.is_some()
        {
            return Err(invalid("unsuccessful Service status response"));
        }
        let status = reply
            .status
            .ok_or_else(|| invalid("Service status response has no snapshot"))?;
        if request.is_observation() {
            json_object::from_slice::<ObserveReplyMembers>(payload)
                .map_err(|_| invalid("invalid ObserveState confirmation members"))?;
        }
        status.verify(expected_access.unwrap_or(status.control_access))?;
        Ok(status)
    }
}

#[cfg(feature = "installed-service-candidate")]
#[derive(Serialize)]
#[serde(tag = "frame", rename_all = "camelCase")]
enum Event {
    StatusEvent { version: i32, status: ClientStatus },
}

#[cfg(feature = "installed-service-candidate")]
impl Event {
    fn of(status: &Snapshot) -> Self {
        Self::StatusEvent {
            version: PROTOCOL_VERSION,
            status: ClientStatus::of(status.clone()),
        }
    }
}

/// The subscription event that carries `status`.
#[cfg(feature = "installed-service-candidate")]
pub(crate) fn status_event(status: &Snapshot) -> impl Serialize + use<> {
    Event::of(status)
}

#[cfg(all(test, feature = "installed-service-candidate"))]
pub(crate) fn encode_status_event(status: &Snapshot) -> io::Result<Vec<u8>> {
    crate::service_frame::encode(&status_event(status))
}

/// `encode_status_event` for a recorded frame: a fixed version in place of the
/// build's own, so that a version bump leaves the recordings valid.
#[cfg(all(test, windows, feature = "service-mailbox-observation-v1"))]
#[allow(dead_code)] // Not every feature set has a recorder.
pub(crate) fn recorded_status_event(status: &Snapshot) -> String {
    let status = Snapshot {
        service_version: "0.0.0".into(),
        ..status.clone()
    };
    String::from_utf8(encode_status_event(&status).unwrap()).unwrap()
}

#[cfg(feature = "native-agent-entry-compile-check")]
pub(crate) async fn subscribe<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    id: String,
    verify_peer: impl FnMut(&S) -> io::Result<()>,
) -> io::Result<Snapshot> {
    let request = StatusRequest::SubscribeStatus {
        version: PROTOCOL_VERSION,
        request_id: id,
    };
    request.validate()?;
    exchange(stream, &request, None, verify_peer).await
}

#[cfg(feature = "native-agent-entry-compile-check")]
pub(crate) async fn read_status_event(
    stream: &mut (impl AsyncRead + Unpin),
) -> io::Result<Snapshot> {
    // A plain struct, not a tagged enum: serde buffers tagged content, which
    // would let a map member read a non-integer number as a one-entry map.
    // serde_json reads an integer `-0` as a float, so typed members refuse it,
    // as `StatusResponse::decode` always has. Managed reads it as 0 but never
    // writes it; only `version` keeps reporting the mismatch it is.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Event {
        frame: String,
        #[serde(deserialize_with = "event_version")]
        version: i32,
        status: Snapshot,
    }

    // With `arbitrary_precision` a `Number` keeps the exact text, so this reads
    // an Int32 as managed `TryGetInt32` does: `-0` is 0, while `-0.0`, a
    // float such as `95.0` and out-of-range integers are refused. A visitor
    // would see `-0` and `-0.0` as the same float. The scan refuses a private-token object first.
    fn event_version<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<i32, D::Error> {
        serde_json::Number::deserialize(deserializer)?
            .as_i64()
            .and_then(|version| i32::try_from(version).ok())
            .ok_or_else(|| serde::de::Error::custom("an Int32 version"))
    }

    // The producer can go quiet when status is unchanged. Only the handshake
    // has a receive deadline. The owning watcher cancels or drops this stream.
    let payload = read_payload(stream).await?;
    let Event {
        frame,
        version,
        status,
    } = json_object::from_slice(&payload).map_err(|_| invalid("invalid Service status event"))?;
    if frame != "statusEvent" {
        return Err(invalid("invalid Service status event"));
    }
    if version != PROTOCOL_VERSION {
        return Err(invalid("Service status event version mismatch"));
    }
    status.verify(status.control_access)?;
    Ok(status)
}

#[path = "service_status/record.rs"]
mod record;
pub(crate) use record::FeatureRecord;

// Internal diagnostic provenance never crosses the v95 wire. Battery updates
// replace one family; private policy text is dropped at the redaction boundary.
#[cfg(feature = "service-thermal-mutation-v1")]
#[derive(Clone, Copy)]
pub(crate) enum PrivatePolicyFamily {
    Thermal,
    Battery,
}

#[derive(Clone)]
struct OwnedDiagnostic {
    sid: String,
    message: String,
}

#[derive(Clone, Default)]
struct BatteryDiagnostic {
    public: String,
    request: Option<OwnedDiagnostic>,
}

#[derive(Clone, Default)]
struct Diagnostics {
    public: String,
    /// Why this process never writes, while it is recovery-only
    /// (`Snapshot::with_recovery_only`).
    recovery_only: Option<&'static str>,
    private: Option<String>,
    battery: Option<BatteryDiagnostic>,
    caller_denied: bool,
    private_unavailable: [bool; 2],
    /// The user's saved settings are shown although no write is admitted
    /// (`Snapshot::showing_saved_settings`).
    saved_shown: bool,
    /// The user's saved configuration is one managed quarantines
    /// (`Snapshot::with_configuration_refused`).
    #[cfg(feature = "service-thermal-mutation-v1")]
    configuration_refused: bool,
}

#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
fn replayed() -> bool {
    true
}

/// Managed `ConfigurationQuarantineBlockedMessage`: the status advisory, and
/// the reply to every request a refused saved configuration blocks.
#[cfg(feature = "service-thermal-mutation-v1")]
pub(crate) const CONFIGURATION_REFUSED: &str = "OpenBlade preserved an unsupported or invalid configuration. Thermal settings are read-only until the service restarts with a valid configuration.";
/// Follows it in the status message.
#[cfg(feature = "service-thermal-mutation-v1")]
const DEFAULTS_SHOWN: &str =
    "The saved profiles can't be read, so the profiles shown are OpenBlade's defaults.";

#[derive(Deserialize, Serialize)]
#[cfg_attr(feature = "installed-service-candidate", derive(Clone))]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    #[serde(skip)]
    read_confirmation: Option<ReadConfirmation>,
    // A mutation's result that ends every earlier reading (`end_earlier_readings`).
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    #[serde(skip)]
    ends_earlier_readings: bool,
    // Private projection authority is local evidence, never supplied by wire JSON.
    #[serde(skip)]
    private_user_sid: Option<String>,
    /// A managed frame a test decoded to replay it unchanged. The Service
    /// publishes no decoded status.
    #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
    #[serde(skip, default = "replayed")]
    replayed: bool,
    #[serde(skip)]
    diagnostics: Diagnostics,
    // Local evidence that decides `writes_blocked` (`with_derived_writes_blocked`),
    // never wire JSON: Windows reports AC online, and managed's HyperBoost
    // journal is not safe to write beside.
    #[serde(skip)]
    #[cfg_attr(not(feature = "service-thermal-mutation-v1"), allow(dead_code))]
    external_power_present: bool,
    // The confirmed Custom selector holds a pair this model does not offer
    // (managed `UnofferedCustomPerformance`). The status reports its levels as
    // unknown; the thermal convergence rule tells it from levels not read.
    #[serde(skip)]
    #[cfg_attr(not(feature = "service-profile-triggers-v1"), allow(dead_code))]
    unoffered_custom: bool,
    // The source-reviewed laptop whose own read the confirmed state is
    // (`reviewed`). Without it that state is the exact RZ09-0581's.
    #[cfg(feature = "installed-service-candidate")]
    #[serde(skip)]
    reviewed: Option<&'static openblade_domain::model::ModelContract>,
    #[serde(skip)]
    #[cfg_attr(not(feature = "service-mailbox-observation-v1"), allow(dead_code))]
    power_class: observation::PowerClass,
    #[serde(skip)]
    #[cfg_attr(not(feature = "service-thermal-mutation-v1"), allow(dead_code))]
    hyperboost_journal_blocked: bool,
    // A saved-store row of a thermal or battery write is unsettled (`Storage::pending`),
    // and native owns HyperBoost (`Storage::owns_hyperboost`): managed
    // `HasWriteUncertaintyOwner` and its owned-HyperBoost power term.
    #[serde(skip)]
    #[cfg_attr(not(feature = "service-thermal-mutation-v1"), allow(dead_code))]
    write_pending: bool,
    #[serde(skip)]
    #[cfg_attr(not(feature = "service-thermal-mutation-v1"), allow(dead_code))]
    hyperboost_owned: bool,
    // What clients are shown of the last completed observation while the
    // current refresh is late (`client_view`). No decision reads it.
    #[cfg(feature = "installed-service-candidate")]
    #[serde(skip)]
    retained: Option<Box<client_view::Retained>>,
    // The cooling pad profile of the user this status is bound to.
    #[cfg(feature = "service-cooling-pad-v1")]
    #[serde(skip)]
    cooling_pad_profile: Option<cooling_pad::PadProfile>,
    revision: i64,
    device_verified: bool,
    writes_blocked: bool,
    potential_controllers: Vec<String>,
    controller_detection_warning: Option<String>,
    external_changes: Vec<i32>,
    message: String,
    capabilities: Option<FeatureRecord>,
    #[cfg_attr(
        feature = "installed-service-candidate",
        serde(serialize_with = "capability_record::serialize_confirmed_state")
    )]
    confirmed_state: Option<FeatureRecord>,
    profiles: Profiles,
    desired_state: DesiredState,
    active_power_source: i32,
    #[serde(default, deserialize_with = "nullable_object")]
    live_readings: Option<LiveReadings>,
    performance_override: Option<FeatureRecord>,
    fan_override: Option<FeatureRecord>,
    lighting_override: Option<FeatureRecord>,
    full_charge_override: bool,
    control_access: i32,
    service_version: String,
    #[serde(flatten)]
    feature_fields: FeatureRecord,
}

/// `Snapshot::display_automation`: borrowed raw status members.
#[cfg(feature = "agent-display-automation-v1")]
pub(crate) struct DisplayAutomationFields<'a> {
    /// The `display` member of the PluggedIn, Battery and UsbC profiles.
    pub(crate) power: [Option<&'a Value>; 3],
    pub(crate) applications: Option<&'a Value>,
    pub(crate) active: Option<&'a Value>,
}

// In-process evidence only. Never deserialized from a caller or retained status.
#[derive(Clone)]
pub(crate) struct ReadConfirmation {
    // When its job held the device: the order of the readings.
    taken: tokio::time::Instant,
    deadline: tokio::time::Instant,
    guard: std::sync::Arc<dyn Fn() -> bool + Send + Sync>,
}
impl ReadConfirmation {
    /// The witness of a reading whose job held the device at `taken`, valid
    /// until `deadline` while `guard` holds.
    pub(crate) fn new(
        taken: tokio::time::Instant,
        deadline: tokio::time::Instant,
        guard: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            taken,
            deadline,
            guard: std::sync::Arc::new(guard),
        }
    }
    fn valid(&self) -> bool {
        tokio::time::Instant::now() < self.deadline && (self.guard)()
    }
}

// Wire values in the managed PerformancePreset and PowerSource enums.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ConfirmedPerformance {
    pub(crate) preset: i32,
    pub(crate) active_power_source: i32,
}

/// `Snapshot::confirmed_thermal`: managed `ConfirmedDeviceState`'s thermal
/// members as wire values, `None` when unknown. Custom levels are the CPU
/// and GPU wire values; `unoffered_custom` is a confirmed pair the model does
/// not offer, whose levels are not published.
#[cfg(feature = "service-profile-triggers-v1")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ConfirmedThermal {
    pub(crate) performance: Option<i32>,
    pub(crate) fans: Option<i32>,
    pub(crate) custom: Option<(u8, u8)>,
    pub(crate) unoffered_custom: bool,
    pub(crate) hyper_boost: Option<bool>,
}

impl Snapshot {
    /// Windows AC-online evidence (managed `HasFreshExternalPowerPresence`),
    /// which lets an unclassified external source stay unblocked
    /// (`with_derived_writes_blocked`).
    pub(crate) fn with_external_power_presence(mut self, present: bool) -> Self {
        self.external_power_present = present;
        self
    }

    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn revision(&self) -> i64 {
        self.revision
    }

    // The managed status contract requires profiles and resolved intent even
    // before configuration or device admission. These are safe defaults,
    // never a firmware read or the active user's saved preferences.
    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn observed_read_only(
        revision: i64,
        control_access: i32,
        on_battery: bool,
        unsupported_laptop: bool,
        potential_controllers: Vec<String>,
        controller_detection_warning: Option<&str>,
        message: String,
    ) -> Self {
        use serde_json::json;

        const BALANCED: i32 = 1;
        const BATTERY_SAVER: i32 = 3;
        const AUTOMATIC: i32 = 0;
        const POWER_PROFILE: i32 = 1;
        const EXTERNAL_UNKNOWN: i32 = 3;
        const BATTERY: i32 = 1;
        const DEFAULT_CHARGE_LIMIT: i32 = 80;

        let lighting = FeatureRecord::from_iter([
            ("effect".into(), json!(0)),
            ("color".into(), json!({"red": 0, "green": 0, "blue": 0})),
            ("brightness".into(), json!(0)),
            ("parameters".into(), json!({"kind": "off"})),
        ]);
        let profile = |performance, custom_performance| {
            let mut feature_fields = FeatureRecord::from_iter([
                (
                    "display".into(),
                    json!({
                        "refreshRateKey": null, "hdrEnabled": null, "colorProfileKey": null
                    }),
                ),
                (
                    "lightingPowerPolicy".into(),
                    json!({
                        "turnOffWhenDisplayTurnsOff": false, "idleTimeoutMinutes": null
                    }),
                ),
                ("batteryProtectionEnabled".into(), json!(true)),
            ]);
            if custom_performance {
                feature_fields.insert("customPerformance".into(), json!({"cpu": 1, "gpu": 2}));
            }
            PowerProfile {
                performance,
                fans: AUTOMATIC,
                lighting: lighting.clone(),
                feature_fields,
            }
        };
        let profiles = Profiles {
            plugged_in: profile(BALANCED, true),
            battery: profile(BATTERY_SAVER, false),
            usb_c: profile(BALANCED, false),
            battery_policy: BatteryPolicy {
                charge_limit_percent: DEFAULT_CHARGE_LIMIT,
            },
            feature_fields: FeatureRecord::from_iter([(
                "windowsPowerModes".into(),
                json!({
                    "silent": null, "balanced": null, "performance": null,
                    "batterySaver": null, "batteryBalanced": null, "custom": null,
                    "turbo": null, "maximumPower": null, "gaming": null, "creator": null
                }),
            )]),
        };
        let desired_state = DesiredState {
            performance: Resolved {
                value: if on_battery { BATTERY_SAVER } else { BALANCED },
                source: POWER_PROFILE,
            },
            fans: Resolved {
                value: AUTOMATIC,
                source: POWER_PROFILE,
            },
            lighting: Resolved {
                value: lighting,
                source: POWER_PROFILE,
            },
            battery: DesiredBattery {
                configured_policy: BatteryPolicy {
                    charge_limit_percent: DEFAULT_CHARGE_LIMIT,
                },
                protection_enabled: true,
                temporary_full_charge: false,
            },
            feature_fields: FeatureRecord::default(),
        };

        Self {
            read_confirmation: None,
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-profile-triggers-v1"
            ))]
            ends_earlier_readings: false,
            private_user_sid: None,
            #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
            replayed: false,
            diagnostics: Diagnostics {
                public: message.clone(),
                ..Diagnostics::default()
            },
            external_power_present: false,
            unoffered_custom: false,
            reviewed: None,
            power_class: observation::PowerClass::Confirmed,
            hyperboost_journal_blocked: false,
            write_pending: false,
            hyperboost_owned: false,
            retained: None,
            #[cfg(feature = "service-cooling-pad-v1")]
            cooling_pad_profile: None,
            revision,
            device_verified: false,
            writes_blocked: true,
            potential_controllers,
            controller_detection_warning: controller_detection_warning.map(str::to_owned),
            external_changes: Vec::new(),
            message,
            // Managed publishes its unavailable record until it reads the device.
            capabilities: Some(capability_record::compiled(false)),
            confirmed_state: None,
            profiles,
            desired_state,
            // v95 has no fully unknown power source. Use its conservative
            // unresolved encoding for both unknown and unclassified external.
            active_power_source: if on_battery {
                BATTERY
            } else {
                EXTERNAL_UNKNOWN
            },
            live_readings: None,
            performance_override: None,
            fan_override: None,
            lighting_override: None,
            full_charge_override: false,
            control_access,
            service_version: env!("OPENBLADE_PRODUCT_VERSION").into(),
            feature_fields: FeatureRecord::from_iter([(
                "unsupportedLaptop".into(),
                json!(unsupported_laptop),
            )]),
        }
        .with_unknown_keyboard_driver_mode()
        .with_public_fan_stop()
        .with_public_lighting_policy()
    }
    /// Managed `PadlessHyperBoostEligibility`, `HyperBoostRestorePending` and
    /// `HyperBoostBlockingControllers`, which the managed contract already
    /// carries at this protocol version. They are public machine facts, so
    /// every later projection of this status keeps them.
    #[cfg(feature = "service-hyperboost-v1")]
    pub(crate) fn with_hyperboost(mut self, status: &HyperBoostStatus) -> Self {
        for (member, value) in [
            (
                "padlessHyperBoostEligibility",
                serde_json::json!(status.pad),
            ),
            (
                "hyperBoostRestorePending",
                serde_json::json!(status.restore_pending == Some(true)),
            ),
            (
                "hyperBoostBlockingControllers",
                serde_json::json!(status.blockers),
            ),
        ] {
            self.feature_fields.insert(member.into(), value);
        }
        // A pending restore is a block too (managed `WritesBlocked =
        // hyperBoostJournalSafetyBlock || restorePending`).
        self.hyperboost_journal_blocked =
            status.journal_blocked == Some(true) || status.restore_pending == Some(true);
        self
    }
    /// Managed `displayBrightnessHidAvailability`: its
    /// `DisplayBrightnessHidAvailability` wire value (Unknown 0, Available 1,
    /// Unavailable 2). Without the request the member is absent and decodes
    /// as Unknown.
    #[cfg(feature = "service-brightness-hid-usage-v1")]
    pub(crate) fn with_display_brightness_hid(mut self, availability: u8) -> Self {
        self.feature_fields.insert(
            "displayBrightnessHidAvailability".into(),
            Value::from(availability),
        );
        self
    }
    /// Managed's Fan Stop status once the host is identified as the model
    /// with reviewed evidence (`FAN_STOP_EVIDENCE_MODEL`). Without the Fan
    /// Stop requests no status is published, so nothing changes.
    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn with_fan_stop_evidence(self, evident: bool) -> Self {
        #[cfg(feature = "service-fan-stop-v1")]
        if evident {
            return self.fan_stop_evident();
        }
        #[cfg(not(feature = "service-fan-stop-v1"))]
        let _ = evident;
        self
    }
    /// Managed always publishes a Fan Stop status. Without the Fan Stop
    /// requests the member stays absent and decodes as managed's default.
    #[cfg(feature = "installed-service-candidate")]
    fn with_public_fan_stop(
        #[cfg_attr(not(feature = "service-fan-stop-v1"), allow(unused_mut))] mut self,
    ) -> Self {
        #[cfg(feature = "service-fan-stop-v1")]
        self.feature_fields
            .insert("fanStopStatus".into(), fan_stop::public_status());
        self
    }
    /// Managed publishes no Driver mode for an unverified device, but its status
    /// always carries the member. Without the read feature it stays absent.
    #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
    fn with_unknown_keyboard_driver_mode(mut self) -> Self {
        self.feature_fields
            .insert("keyboardDriverModeActive".into(), Value::Null);
        self
    }
    #[cfg(all(
        feature = "installed-service-candidate",
        not(feature = "service-keyboard-driver-mode-read-v1")
    ))]
    fn with_unknown_keyboard_driver_mode(self) -> Self {
        self
    }
    /// Managed publishes the lighting policy members in every status
    /// (`lighting_policy`). Without that composition they stay absent and
    /// decode as managed's defaults.
    #[cfg(all(
        feature = "installed-service-candidate",
        not(feature = "service-lighting-policy-v1")
    ))]
    fn with_public_lighting_policy(self) -> Self {
        self
    }
    #[cfg(all(windows, feature = "installed-service-candidate"))]
    #[allow(dead_code)] // Shared with the Agent, which only decodes the reply.
    pub(crate) fn with_standard_performance(mut self, preset: i32) -> Option<Self> {
        use serde_json::json;

        // The full-adapter admission must agree with the independently
        // supplied status. Only the two decoded selectors are confirmed here.
        if self.active_power_source != 0 || !matches!(preset, 1 | 2) {
            return None;
        }
        self.confirm(Some(FeatureRecord::from_iter([
            ("performance".into(), json!(preset)),
            ("fans".into(), json!(0)),
            ("battery".into(), Value::Null),
            ("lighting".into(), Value::Null),
            ("hyperBoostActive".into(), Value::Null),
        ])));
        self.confirmed_performance()?;
        Some(self)
    }

    /// Publishes `state` as the confirmed state with this composition's
    /// capability record (`capability_record::record`): managed's identified
    /// record beside a confirmed exact state, and its unavailable record
    /// without one. Every publication of one confirmed state, from a read, a
    /// retained read, an unavailable read, a battery reading or a mutation,
    /// carries one record. A reviewed laptop's state (`reviewed`, set first)
    /// carries that laptop's.
    #[cfg(feature = "installed-service-candidate")]
    fn confirm(&mut self, state: Option<FeatureRecord>) {
        self.reviewed = self.reviewed.filter(|_| state.is_some());
        self.capabilities = Some(match self.reviewed {
            Some(contract) => reviewed::record(contract),
            None => capability_record::compiled(state.is_some()),
        });
        self.confirmed_state = state;
    }
    /// `confirm` of the state `other` confirmed.
    #[cfg(feature = "installed-service-candidate")]
    fn confirm_as(&mut self, other: &Self) {
        self.reviewed = other.reviewed;
        self.confirm(other.confirmed_state.clone());
        self.unoffered_custom = other.unoffered_custom;
    }
    /// Publishes the special-key pair while the Service's own confirmed
    /// keyboard Driver mode is active (`driver_mode_confirmed`) and this status
    /// verifies the exact device, which only the exact RZ09-0581 Reader's
    /// confirmed read does (`with_device_verification`, applied first);
    /// otherwise the unconfirmed pair (`capability_record::set_special_keys`).
    /// It does not follow the confirmed state's shorter retention. The mode
    /// comes from the read source, not from this status's own members,
    /// because a subscription refresh or a rebased reply is built from a base
    /// that never read the device. `ReadSource::project_device` applies it
    /// to every publication.
    #[cfg(feature = "service-special-key-bindings-v1")]
    pub(crate) fn with_special_keys(mut self, driver_mode_confirmed: bool) -> Self {
        let published = driver_mode_confirmed && self.device_verified;
        if let Some(record) = self.capabilities.as_mut() {
            capability_record::set_special_keys(record, published);
        }
        self
    }
    #[cfg(all(windows, feature = "service-mailbox-observation-v1"))]
    pub(crate) fn with_mailbox_read(
        mut self,
        observation: openblade_domain::thermal_observation::ObservedPerformance,
        confirmation: ReadConfirmation,
    ) -> Self {
        // The shared Agent status module does not own Service discovery types.
        let (performance, fans, hyper_boost) = observation.projection();
        self.reviewed = None;
        self.confirm(Some(FeatureRecord::from_iter([
            ("performance".into(), serde_json::json!(performance)),
            ("fans".into(), serde_json::json!(fans)),
            ("battery".into(), Value::Null),
            ("lighting".into(), Value::Null),
            ("hyperBoostActive".into(), serde_json::json!(hyper_boost)),
            ("customPerformance".into(), observation.custom_levels().map_or(Value::Null, |levels| {
                serde_json::json!({ "cpu": levels.cpu as u8, "gpu": levels.gpu as u8, "maximumFans": false })
            })),
        ])));
        self.unoffered_custom = observation.holds_unoffered_custom();
        self.device_verified = true; // Real opened exact host/HID validation preceded this result.
        // Only a mode this read job confirmed may follow (`with_keyboard_driver_mode`).
        #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
        self.feature_fields
            .insert("keyboardDriverModeActive".into(), Value::Null);
        // A composition with a writer derives the flag once, when the status is
        // projected (`with_derived_writes_blocked`): the read itself blocks
        // nothing. One without a writer has nothing to authorise, so its read
        // stays blocked.
        self.writes_blocked = !cfg!(feature = "service-thermal-mutation-v1");
        self.set_public_message("Thermal settings read.");
        self.read_confirmation = Some(confirmation);
        self
    }
    /// Whether this reply read any live sensor.
    pub(crate) fn has_live_reading(&self) -> bool {
        self.live_readings.as_ref().is_some_and(|readings| {
            readings.battery_power_flow_milliwatts.is_some()
                || readings.fan1_rpm.is_some()
                || readings.cpu_temperature_celsius.is_some()
                || readings.gpu_temperature_celsius.is_some()
        })
    }
    /// Managed `LiveReadings` for an observation that asked for `mask`: null
    /// when it asked for none, otherwise each asked sensor. Battery power is
    /// this observation's read. `fans` is this job's confirmed pair or the
    /// pair `live_readings::Host` still retains from an earlier job under the
    /// same admission. `cpu_temperature` and `gpu_temperature` are this
    /// observation's CPU and GPU samples.
    #[cfg(all(windows, feature = "service-live-readings-v1"))]
    pub(crate) fn with_live_readings(
        mut self,
        mask: u8,
        battery_power_flow: Option<i32>,
        fans: Option<[u16; 2]>,
        cpu_temperature: Option<i32>,
        gpu_temperature: Option<i32>,
    ) -> Self {
        use live_sensors::{BATTERY_POWER, CPU_TEMPERATURE, FAN_SPEEDS, GPU_TEMPERATURE};
        let fans = fans.filter(|_| mask & FAN_SPEEDS != 0);
        self.live_readings = (mask != 0).then(|| LiveReadings {
            battery_power_flow_milliwatts: battery_power_flow.filter(|_| mask & BATTERY_POWER != 0),
            fan1_rpm: fans.map(|[first, _]| i32::from(first)),
            fan2_rpm: fans.map(|[_, second]| i32::from(second)),
            cpu_temperature_celsius: cpu_temperature.filter(|_| mask & CPU_TEMPERATURE != 0),
            gpu_temperature_celsius: gpu_temperature.filter(|_| mask & GPU_TEMPERATURE != 0),
        });
        self
    }
    /// Managed `BatteryHealth`: the summed (design, full charge) capacities in
    /// mWh, or null while Windows has reported none.
    #[cfg(all(windows, feature = "service-live-readings-v1"))]
    pub(crate) fn with_battery_health(mut self, health: Option<(i32, i32)>) -> Self {
        self.feature_fields.insert(
            "batteryHealth".into(),
            health.map_or(Value::Null, |(design, full)| {
                serde_json::json!({
                    "designCapacityMilliwattHours": design,
                    "fullChargeCapacityMilliwattHours": full,
                })
            }),
        );
        self
    }
    /// Managed `Firmware`: the versions the Service captured once. With none
    /// captured the member stays absent, and a published record is never
    /// removed, as managed never replaces its captured record.
    #[cfg(all(windows, feature = "service-live-readings-v1"))]
    pub(crate) fn with_firmware_versions(mut self, firmware: Option<FirmwareVersions>) -> Self {
        if let Some(firmware) = firmware {
            self.feature_fields.insert(
                "firmware".into(),
                serde_json::to_value(firmware).unwrap_or(Value::Null),
            );
        }
        self
    }
    /// The firmware versions this status carries, if it has them.
    #[cfg(all(windows, feature = "service-live-readings-v1"))]
    pub(crate) fn firmware_versions(&self) -> Option<FirmwareVersions> {
        serde_json::from_value(self.feature_fields.get("firmware")?.clone()).ok()
    }
    /// The v95 power source this status was built with.
    #[cfg(all(windows, feature = "service-live-readings-v1"))]
    pub(crate) fn active_power_source(&self) -> i32 {
        self.active_power_source
    }
    /// Managed `KeyboardDriverModeActive`: the confirmed firmware mode, true for
    /// Driver and false for Normal, whoever set it. Unknown is null, and so is
    /// any mode on an unverified status. `ReadSource::project_device` applies
    /// the mode it holds to every publication. It is published only: no
    /// decision inside the Service reads the member.
    #[cfg(all(windows, feature = "service-keyboard-driver-mode-read-v1"))]
    pub(crate) fn with_keyboard_driver_mode(mut self, active: Option<bool>) -> Self {
        let active = active.filter(|_| self.device_verified);
        self.feature_fields.insert(
            "keyboardDriverModeActive".into(),
            active.map_or(Value::Null, Value::Bool),
        );
        self
    }
    /// Managed `DeviceVerified` for one publication, which the read source
    /// decides as its final step (`ReadSource::project_device`): verified only
    /// while either this status's own read is fresh and verified or
    /// `retained_verified`, the read source's verification, holds. That
    /// outlasts the read's published confirmed state, as managed's
    /// verification outlasts its observation. Any other status,
    /// whatever base it was built from, is unverified.
    ///
    /// Verifying never touches `writesBlocked`, which its own derivation
    /// decides (`with_derived_writes_blocked`), so a verification that comes
    /// after it cannot clear a block. Withdrawing blocks writes and the
    /// Driver mode, as managed's unverified status does
    /// (`PublishObservationUnavailable`).
    #[cfg(feature = "service-mailbox-observation-v1")]
    pub(crate) fn with_device_verification(mut self, retained_verified: bool) -> Self {
        let own_read = self.device_verified && self.has_fresh_mailbox_read();
        self.device_verified = own_read || retained_verified;
        if !self.device_verified {
            self.writes_blocked = true;
            #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
            self.feature_fields
                .insert("keyboardDriverModeActive".into(), Value::Null);
        }
        self
    }

    fn render_message(&mut self) {
        let d = &self.diagnostics;
        let mut parts = Vec::new();
        // Managed `ApplyConfigurationQuarantineAdvisory` puts it first.
        #[cfg(feature = "service-thermal-mutation-v1")]
        if d.configuration_refused {
            parts.extend([CONFIGURATION_REFUSED, DEFAULTS_SHOWN]);
        }
        parts.push(d.public.as_str());
        if let Some(reason) = d.recovery_only {
            parts.push(reason);
        }
        if d.caller_denied {
            parts.push(
                "Public hardware observation; private configuration is unavailable to this caller.",
            );
        }
        if let Some(private) = &d.private {
            parts.push(private);
        }
        let [thermal, battery] = d.private_unavailable;
        if battery || (thermal && !d.saved_shown) {
            parts.push("Saved private policy is unavailable; writes are blocked pending configuration reconciliation.");
        }
        if let Some(battery) = &d.battery {
            if !battery.public.is_empty() {
                parts.push(&battery.public);
            }
            if let Some(request) = &battery.request
                && !d.caller_denied
                && self.private_user_sid.as_deref() == Some(request.sid.as_str())
            {
                // Ownership is checked first. Only the two already-classified
                // battery contributions share this exact duplicate suppression.
                if request.message != battery.public {
                    parts.push(&request.message);
                }
            }
        }
        self.message = parts
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
    }
    fn set_public_message(&mut self, message: &str) {
        self.diagnostics.public = message.into();
        self.render_message();
    }
    fn append_public_message(&mut self, message: &str) {
        self.diagnostics.public.push_str(message);
        self.render_message();
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn set_private_message(&mut self, message: &str) {
        self.diagnostics.private = Some(message.into());
        self.render_message();
    }
    /// Names saved battery settings that no reconciliation applies: on
    /// battery, Automatic fans under Silent, Performance or Custom enter no
    /// manual fans (`fan_recipe::Plan::refusal`), and the battery preset waits
    /// for the return to Automatic. The desired state shows the saved values,
    /// so without this line nothing says that the laptop does not run them.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(crate) fn name_unapplied_battery_settings(&mut self) {
        use openblade_domain::{automation::BATTERY, fan_recipe::ORDINARY_ENTRY_ON_BATTERY};
        let confirmed = self.confirmed_thermal();
        if self.active_power_source == BATTERY
            && matches!(self.desired_state.fans.value, 1 | 3)
            && matches!(confirmed.performance, Some(0 | 2 | 5))
            && confirmed.fans == Some(0)
            && let Some(private) = &mut self.diagnostics.private
        {
            private.push_str(&format!(
                " The saved battery settings are not applied. {ORDINARY_ENTRY_ON_BATTERY} Select Automatic fans or a battery preset."
            ));
            self.render_message();
        }
    }
    /// This status with `note` after its private thermal message, which only a
    /// caller of its user sees.
    #[cfg(feature = "service-fan-curve-v1")]
    pub(crate) fn with_private_note(mut self, note: &str) -> Self {
        if let Some(private) = &mut self.diagnostics.private {
            private.push(' ');
            private.push_str(note);
            self.render_message();
        }
        self
    }
    /// Managed `ExternalChanges`: the confirmed subsystems that changed
    /// outside OpenBlade, as `DeviceSubsystem` values in their order.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(crate) fn with_external_changes(mut self, changes: Vec<i32>) -> Self {
        self.external_changes = changes;
        self
    }
    /// Managed's GPU clock tuning members. Without a composed GPU clock lane
    /// the record's `gpuOverclock` is null, as managed publishes it without
    /// its backend, and no offsets are confirmed. With one, the record keeps
    /// the model's envelope, `ObservedOnly` unless the installed GPU is
    /// `writable` (managed `WithInstalledGpuClockOffsetSupport`: a GPU whose
    /// driver refused clock offsets), and a confirmed state's
    /// `gpuClockOffsets` is `confirmed`, the managed offsets the lane last
    /// confirmed, or null when none are.
    #[cfg(feature = "service-gpu-clock-tuning-v1")]
    pub(crate) fn with_gpu_clock_lane(
        mut self,
        composed: bool,
        writable: bool,
        confirmed: Option<Value>,
    ) -> Self {
        if let Some(record) = self.capabilities.as_mut() {
            if !composed {
                record.insert("gpuOverclock".into(), Value::Null);
            } else if !writable
                && let Some(Value::Object(gpu)) = record.get_mut("gpuOverclock")
                && gpu.get("access").and_then(Value::as_i64) == Some(2)
            {
                // Managed downgrades only a ReadWrite policy to
                // `DeviceFeatureAccess.ObservedOnly`.
                gpu.insert("access".into(), Value::from(0));
            }
        }
        if let Some(state) = self.confirmed_state.as_mut() {
            let confirmed = confirmed.filter(|_| composed).unwrap_or(Value::Null);
            state.insert("gpuClockOffsets".into(), confirmed);
        }
        self
    }
    /// Whether this is the active client's view, the only one that carries
    /// `thermalConvergence` (`ControlRequestHandler`).
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(crate) fn carries_thermal_convergence(&self) -> bool {
        self.control_access == 0
    }
    /// Managed `ThermalConvergence`, which only the active client sees
    /// (`ControlRequestHandler`): set for an active status, removed otherwise.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(crate) fn with_thermal_convergence(mut self, value: Option<ThermalConvergence>) -> Self {
        match value.filter(|_| self.carries_thermal_convergence()) {
            Some(value) => {
                self.feature_fields.insert(
                    "thermalConvergence".into(),
                    serde_json::to_value(value).expect("a plain record serializes"),
                );
            }
            None => {
                self.feature_fields.remove("thermalConvergence");
            }
        }
        self
    }
    /// The published `thermalConvergence`, when it is a well-formed record.
    #[cfg(all(test, feature = "service-profile-triggers-v1"))]
    pub(crate) fn thermal_convergence(&self) -> Option<ThermalConvergence> {
        ThermalConvergence::decode(self.feature_fields.get("thermalConvergence"))
            .ok()
            .flatten()
    }
    /// Possible competing controllers this status names, which managed
    /// `FanControllerAdmissionUnsafe` treats as present.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(crate) fn names_potential_controllers(&self) -> bool {
        !self.potential_controllers.is_empty()
    }
    /// This status naming `controllers` as potential competing controllers.
    #[cfg(all(
        test,
        any(
            feature = "service-fan-curve-v1",
            feature = "service-profile-triggers-v1"
        )
    ))]
    pub(crate) fn with_potential_controllers_for_tests(mut self, controllers: &[&str]) -> Self {
        self.potential_controllers = controllers.iter().map(|&name| name.into()).collect();
        self
    }
    /// The confirmed thermal members managed `ThermalConvergenceClassifier`
    /// reads: performance, fans, Custom levels and HyperBoost. A missing,
    /// null or mistyped member is unknown, and so is a reviewed laptop's state
    /// (`reviewed_model`).
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(crate) fn confirmed_thermal(&self) -> ConfirmedThermal {
        if self.reviewed_model().is_some() {
            return ConfirmedThermal::default();
        }
        let state = self.confirmed_state.as_ref();
        let int = |member: &str| {
            state
                .and_then(|state| state.get(member))
                .and_then(Value::as_i64)
                .and_then(|value| i32::try_from(value).ok())
        };
        let level = |custom: &Value, member: &str| {
            custom
                .get(member)
                .and_then(Value::as_u64)
                .and_then(|value| u8::try_from(value).ok())
        };
        let performance = int("performance");
        ConfirmedThermal {
            performance,
            fans: int("fans"),
            custom: state
                .and_then(|state| state.get("customPerformance"))
                .and_then(|custom| Some((level(custom, "cpu")?, level(custom, "gpu")?))),
            unoffered_custom: self.unoffered_custom
                && performance == Some(openblade_domain::thermal_mutation::CUSTOM),
            hyper_boost: state
                .and_then(|state| state.get("hyperBoostActive"))
                .and_then(Value::as_bool),
        }
    }
    /// The members of managed `DesiredDeviceState` that the shared thermal
    /// convergence ledger keeps as its effective intent, as this status
    /// carries them (`thermal_convergence_loop`).
    #[cfg(feature = "service-thermal-convergence-v1")]
    pub(crate) fn effective_intent_members(&self) -> serde_json::Map<String, Value> {
        const MEMBERS: [&str; 7] = [
            "performance",
            "fans",
            "lighting",
            "battery",
            "customPerformance",
            "gpuClockTuning",
            "fanControl",
        ];
        match serde_json::to_value(&self.desired_state) {
            Ok(Value::Object(state)) => state
                .into_iter()
                .filter(|(name, _)| MEMBERS.contains(&name.as_str()))
                .collect(),
            _ => serde_json::Map::new(),
        }
    }
    pub(crate) fn has_fresh_mailbox_read(&self) -> bool {
        self.read_confirmation
            .as_ref()
            .is_some_and(ReadConfirmation::valid)
    }
    /// When the job whose reading this status carries held the device, however
    /// long ago; `None` without a reading.
    #[cfg(all(windows, feature = "service-mailbox-observation-v1"))]
    pub(crate) fn mailbox_read_taken(&self) -> Option<tokio::time::Instant> {
        self.read_confirmation.as_ref().map(|read| read.taken)
    }
    /// The confirmed fans managed `DeviceSubsystemOrder.ForTransition` reads:
    /// the last confirmed fan mode, which managed retains between
    /// observations as this status does. Only a confirmed manual wire value
    /// is manual; an unavailable or unknown mode is not, so the default order
    /// applies. It chooses an order only: each step reads firmware again.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(crate) fn confirmed_manual_fans(&self) -> bool {
        self.confirmed_state
            .as_ref()
            .filter(|_| self.reviewed_model().is_none())
            .and_then(|state| state.get("fans"))
            .and_then(Value::as_i64)
            .is_some_and(|fans| fans != 0)
    }
    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn retained_mailbox(&self, thermal: &Self, revision: i64) -> Self {
        let mut retained = self.clone();
        retained.read_confirmation = None;
        retained.confirm_as(thermal);
        retained.writes_blocked = true;
        retained.revision = revision;
        retained.append_public_message(
            " Last confirmed thermal settings retained; no fresh read is confirmed.",
        );
        retained
    }
    /// A status with no confirmed state. Its capability record is the
    /// identified one when `identified`: the read source still verifies the
    /// exact device (`ReadSource::retained_verified`), whose record is
    /// identity-derived, as managed's verified status keeps its record
    /// between observations.
    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn unavailable_mailbox(
        &self,
        revision: i64,
        reason: &str,
        identified: bool,
    ) -> Self {
        let mut unavailable = self.clone();
        unavailable.read_confirmation = None;
        unavailable.confirm(None);
        if identified {
            unavailable.capabilities = Some(capability_record::compiled(true));
        }
        unavailable.writes_blocked = true;
        unavailable.revision = revision;
        unavailable.append_public_message(reason);
        unavailable
    }

    #[cfg(all(test, feature = "service-mailbox-observation-v1"))]
    pub(crate) fn metadata_only(&self) -> bool {
        self.confirmed_state.is_none()
    }

    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn read_revoked(mut self) -> Self {
        self.append_public_message(
            " Thermal read permission is revoked; diagnostic status remains available.",
        );
        self
    }

    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn set_observation_revision(&mut self, revision: i64) {
        self.revision = revision;
    }

    /// Managed PowerSource wire value for display admission, already bounded
    /// to 0..=3 by `verify`: the managed display coordinator follows the
    /// source whose preferences apply.
    #[cfg(openblade_display_write)]
    pub(crate) fn display_power_source(&self) -> i32 {
        self.profile_power_source()
    }
    /// Managed `DisplayAutomationCoordinator.Observe` manual-external evidence:
    /// a display source no preference follows, on a verified device
    /// with Active control whose Service status reports external power. It
    /// admits only manual display setters, never automation or profile apply.
    #[cfg(openblade_display_write)]
    pub(crate) fn display_manual_external_power(&self) -> bool {
        self.display_power_source() == 3
            && self.feature_fields.get("externalPowerPresent") == Some(&Value::Bool(true))
            && self.device_verified
            && self.control_access == 0
    }
    /// The `applicationProfiles` array of the status `profiles` member, as the
    /// Service published it. The Agent reads only the reporter's selection fields.
    #[cfg(feature = "agent-application-reporter-v1")]
    pub(crate) fn application_profiles(&self) -> Option<&Value> {
        self.profiles.feature_fields.get("applicationProfiles")
    }
    /// The status members managed `DisplayAutomationCoordinator.ResolveTarget`
    /// reads, as the Service published them: each power profile's `display`
    /// (PluggedIn, Battery, UsbC), the `applicationProfiles` list and
    /// `activeApplicationProfileId`. The Agent decodes nothing else from them.
    #[cfg(feature = "agent-display-automation-v1")]
    pub(crate) fn display_automation(&self) -> DisplayAutomationFields<'_> {
        fn display(profile: &PowerProfile) -> Option<&Value> {
            profile.feature_fields.get("display")
        }
        DisplayAutomationFields {
            power: [
                display(&self.profiles.plugged_in),
                display(&self.profiles.battery),
                display(&self.profiles.usb_c),
            ],
            applications: self.profiles.feature_fields.get("applicationProfiles"),
            active: self.feature_fields.get("activeApplicationProfileId"),
        }
    }
    /// Managed `KeyboardDriverModeActive`: the Service's confirmed firmware
    /// Driver mode. Only a JSON boolean is knowledge. An absent member, `null`
    /// or any other value is unknown, never a guessed confirmation, as managed
    /// `SetDriverModeUnknown` treats a missing readback. An unverified status
    /// is unknown too, as managed `ServiceReactiveLightingLoop` resets it.
    #[cfg(any(
        feature = "agent-function-row-v1",
        feature = "agent-performance-shortcut-v1"
    ))]
    pub(crate) fn keyboard_driver_mode_active(&self) -> Option<bool> {
        if !self.device_verified {
            return None;
        }
        self.feature_fields
            .get("keyboardDriverModeActive")
            .and_then(Value::as_bool)
    }
    /// Managed `FunctionKeyPrimary` as its numeric `FunctionKeyPrimaryMode`
    /// wire value (0 FunctionKeys, 1 MultimediaKeys). Any other value, and any
    /// value in an unverified status, is unknown.
    #[cfg(feature = "agent-function-row-v1")]
    pub(crate) fn function_key_primary(
        &self,
    ) -> Option<openblade_domain::function_row::PrimaryMode> {
        use openblade_domain::function_row::PrimaryMode;
        if !self.device_verified {
            return None;
        }
        match self.feature_fields.get("functionKeyPrimary")?.as_i64()? {
            0 => Some(PrimaryMode::FunctionKeys),
            1 => Some(PrimaryMode::MultimediaKeys),
            _ => None,
        }
    }
    /// Managed `Capabilities.SupportsKeyboardBrightness` of a verified
    /// status: the Service steps keyboard brightness
    /// (`stepKeyboardBrightness`). A native Service publishes it only where it
    /// serves the request. Any other value, and an unverified status, is no.
    #[cfg(feature = "agent-function-row-v1")]
    pub(crate) fn supports_keyboard_brightness(&self) -> bool {
        self.device_verified
            && self
                .capabilities
                .as_ref()
                .and_then(|capabilities| capabilities.get("supportsKeyboardBrightness"))
                == Some(&Value::Bool(true))
    }
    /// Managed `displayBrightnessHidAvailability` is Available (1) in a
    /// verified status: the Service holds the display-brightness HID usage
    /// (`setDisplayBrightnessHidUsage`). Unknown (0), Unavailable (2), an
    /// absent member (a Service without the request) and an unverified status
    /// are not.
    #[cfg(feature = "agent-function-row-v1")]
    pub(crate) fn display_brightness_hid_available(&self) -> bool {
        self.device_verified
            && self
                .feature_fields
                .get("displayBrightnessHidAvailability")
                .and_then(Value::as_i64)
                == Some(1)
    }
    /// The verified laptop's `firmware.modelNumber`. Managed
    /// `ServiceReactiveLightingLoop` classifies the input device from this
    /// field, and only while `deviceVerified`; an unverified status has none.
    #[cfg(any(
        feature = "agent-dynamic-lighting-v1",
        feature = "agent-function-row-v1",
        feature = "agent-lighting-reactive-v1",
        feature = "agent-performance-shortcut-v1",
        feature = "agent-special-keys-v1",
        feature = "service-dynamic-lighting-v1",
        feature = "service-thermal-convergence-v1"
    ))]
    pub(crate) fn verified_model_number(&self) -> Option<&str> {
        if !self.device_verified {
            return None;
        }
        self.feature_fields
            .get("firmware")?
            .get("modelNumber")?
            .as_str()
    }
    // Use only for a direct, admitted ObserveState reply. v95 can retain
    // fields during failed observations. Require the managed completion
    // guards and explicit absence of observation or write uncertainty.
    pub(crate) fn confirmed_performance(&self) -> Option<ConfirmedPerformance> {
        let observing = self.feature_fields.get("observationReason")?.as_i64()? != 0;
        let unconfirmed = self.feature_fields.get("unconfirmedWrites")?.as_array()?;
        let fan_stop = self
            .feature_fields
            .get("fanStopStatus")?
            .get("state")?
            .as_i64()?;
        if !self.device_verified
            || self.writes_blocked
            || self.control_access != 0
            || self.active_power_source == 3 // ExternalUnknown
            || observing
            // Managed ObserveAsync can skip the read while the guardian owns
            // hardware. Only Unavailable, Inactive or Automatic can confirm.
            || !matches!(fan_stop, 0 | 1 | 3)
            || unconfirmed
                .iter()
                .any(|subsystem| !matches!(subsystem.as_i64(), Some(1..=3)))
            || unconfirmed
                .windows(2)
                .any(|pair| pair[0].as_i64() >= pair[1].as_i64())
        {
            return None;
        }
        let preset = self
            .confirmed_state
            .as_ref()?
            .get("performance")?
            .as_i64()?;
        (0..=9).contains(&preset).then_some(ConfirmedPerformance {
            preset: preset as i32,
            active_power_source: self.active_power_source,
        })
    }

    pub(crate) fn verify(&self, access: i32) -> io::Result<()> {
        if self.revision < 0
            || self.service_version.trim().is_empty()
            || self.service_version.trim() != self.service_version
            || self.service_version.encode_utf16().count() > 64
            || !(0..=3).contains(&self.active_power_source)
            || !(0..=2).contains(&self.control_access)
            || self.control_access != access
            || self
                .external_changes
                .iter()
                .any(|value| !(0..=3).contains(value))
        {
            return Err(invalid("invalid v95 status snapshot"));
        }
        // Capabilities stay opaque, but a laptop control set that is present
        // and not an array is malformed, as managed `IsWellFormed` refuses a
        // null one (05ec5381); an absent set is managed's empty default.
        if let Some(capabilities) = &self.capabilities
            && ["oneShotLaptopControls", "hostManagedLaptopControls"]
                .into_iter()
                .any(|set| capabilities.get(set).is_some_and(|value| !value.is_array()))
        {
            return Err(invalid("invalid v95 status snapshot"));
        }
        ThermalConvergence::decode(self.feature_fields.get("thermalConvergence"))?;
        Ok(())
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Profiles {
    plugged_in: PowerProfile,
    battery: PowerProfile,
    usb_c: PowerProfile,
    #[serde(deserialize_with = "object")]
    battery_policy: BatteryPolicy,
    #[serde(flatten)]
    feature_fields: FeatureRecord,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PowerProfile {
    performance: i32,
    fans: i32,
    lighting: FeatureRecord,
    #[serde(flatten)]
    feature_fields: FeatureRecord,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct BatteryPolicy {
    charge_limit_percent: i32,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct DesiredState {
    #[serde(deserialize_with = "object")]
    performance: Resolved<i32>,
    #[serde(deserialize_with = "object")]
    fans: Resolved<i32>,
    #[serde(deserialize_with = "object")]
    lighting: Resolved<FeatureRecord>,
    #[serde(deserialize_with = "object")]
    battery: DesiredBattery,
    #[serde(flatten)]
    feature_fields: FeatureRecord,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Resolved<T> {
    value: T,
    source: i32,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct DesiredBattery {
    #[serde(deserialize_with = "object")]
    configured_policy: BatteryPolicy,
    protection_enabled: bool,
    temporary_full_charge: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveReadings {
    battery_power_flow_milliwatts: Option<i32>,
    fan1_rpm: Option<i32>,
    fan2_rpm: Option<i32>,
    cpu_temperature_celsius: Option<i32>,
    gpu_temperature_celsius: Option<i32>,
}

/// Managed `FirmwareVersions`. The record has no null text: a part that could
/// not be read is the managed text `Unavailable`. The two accesses are null
/// except on the exact RZ09-0581, where managed publishes `ReadOnly` (1).
#[cfg(all(windows, feature = "service-live-readings-v1"))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FirmwareVersions {
    pub(crate) bios_version: String,
    pub(crate) ec_version: String,
    pub(crate) mcu_version: String,
    pub(crate) vbios_version: String,
    pub(crate) model_number: String,
    pub(crate) vbios_gpu_name: String,
    pub(crate) thunderbolt_firmware_version: String,
    pub(crate) touchpad_firmware_version: String,
    pub(crate) thunderbolt_firmware_access: Option<u8>,
    pub(crate) touchpad_firmware_access: Option<u8>,
}

// Verify the same connection before submitting a request and before releasing
// the snapshot. A valid response does not authenticate its sender.
pub(crate) async fn exchange<S: AsyncRead + AsyncWrite + Unpin + ?Sized>(
    stream: &mut S,
    request: &StatusRequest,
    expected_access: Option<i32>,
    mut verify_peer: impl FnMut(&S) -> io::Result<()>,
) -> io::Result<Snapshot> {
    verify_peer(stream)?;
    write_frame(stream, request).await?;
    let reply = timeout(FRAME_TIMEOUT, read_payload(stream)).await??;
    let status = StatusResponse::decode(&reply, request, expected_access);
    if status.is_ok() || request.is_subscription() || request.is_observation() {
        verify_peer(stream)?;
    }
    status
}

pub(crate) fn request_id() -> io::Result<String> {
    let [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p] = random_guid()?;
    Ok(format!(
        "{a:02x}{b:02x}{c:02x}{d:02x}-{e:02x}{f:02x}-{g:02x}{h:02x}-{i:02x}{j:02x}-{k:02x}{l:02x}{m:02x}{n:02x}{o:02x}{p:02x}"
    ))
}

/// A fresh random GUID in the byte order of its hyphenated text form.
#[allow(unsafe_code)]
pub(crate) fn random_guid() -> io::Result<[u8; 16]> {
    use windows_sys::{Win32::System::Com::CoCreateGuid, core::GUID};

    let mut id = GUID::from_u128(0);
    // SAFETY: CoCreateGuid writes into an owned GUID-sized allocation.
    if unsafe { CoCreateGuid(&mut id) } < 0 {
        return Err(invalid("GetStatus request ID generation failed"));
    }
    let mut bytes = [0; 16];
    bytes[..4].copy_from_slice(&id.data1.to_be_bytes());
    bytes[4..6].copy_from_slice(&id.data2.to_be_bytes());
    bytes[6..8].copy_from_slice(&id.data3.to_be_bytes());
    bytes[8..].copy_from_slice(&id.data4);
    Ok(bytes)
}

pub(crate) use openblade_domain::thermal_history::PerformanceOverride;
#[cfg(feature = "service-thermal-mutation-v1")]
pub(crate) use openblade_domain::thermal_history::validate_gpu_tuning;

/// Managed `ConfirmedBatteryState` of a raw 07/92 policy.
#[cfg(feature = "service-thermal-mutation-v1")]
fn battery_member(raw: u8, temporary: Option<bool>) -> Value {
    let limit = (raw != 0x50).then_some(raw & 0x7f);
    serde_json::json!({
        "protectionEnabled": limit.is_some(),
        "chargeLimitPercent": limit,
        "temporaryFullCharge": temporary,
    })
}

#[cfg(feature = "service-thermal-mutation-v1")]
impl Snapshot {
    /// The saved battery settings alone, in a status that confirms no device
    /// reading. Managed cannot carry a charge to full beside protection off,
    /// so a charge still held over a profile saved without protection is left
    /// out, and every other saved member stays.
    pub(crate) fn saved_battery_settings(
        mut self,
        saved: openblade_domain::battery_history::Desired,
    ) -> Self {
        self.desire_battery(openblade_domain::battery_history::Desired {
            temporary: saved.temporary && saved.protection,
            ..saved
        });
        self
    }
    fn desire_battery(&mut self, desired: openblade_domain::battery_history::Desired) {
        let battery = &mut self.desired_state.battery;
        battery.configured_policy.charge_limit_percent = desired.limit as i32;
        battery.protection_enabled = desired.protection;
        battery.temporary_full_charge = desired.temporary;
        self.full_charge_override = desired.temporary;
    }
    pub(crate) fn battery_projection(
        mut self,
        desired: Option<openblade_domain::battery_history::Desired>,
        observation: Option<(u8, Option<bool>)>,
        message: &str,
    ) -> Self {
        // The managed DesiredBatteryState cannot represent Off + TFC.
        // Keep that private intent internally and publish the established
        // unavailable projection; never turn it into firmware-confirmed false.
        let incompatible = desired.is_some_and(|d| d.temporary && !d.protection);
        if let Some(d) = desired.filter(|_| !incompatible) {
            self.desire_battery(d);
        }
        if let Some((raw, temporary)) = observation {
            // Managed ConfirmedDeviceState admits nullable thermal members.
            // Preserve unrelated observations and unknowns without manufacturing
            // a thermal result to carry a confirmed battery reading.
            if !(raw == 0x50 && temporary == Some(true)) {
                // The exact RZ09-0581 battery reading confirms the state, so
                // it publishes through `confirm` with that state's record.
                let mut state = self.confirmed_state.take().unwrap_or_else(|| {
                    FeatureRecord::from_iter([
                        ("performance".into(), Value::Null),
                        ("fans".into(), Value::Null),
                        ("lighting".into(), Value::Null),
                        ("hyperBoostActive".into(), Value::Null),
                    ])
                });
                state.insert("battery".into(), battery_member(raw, temporary));
                self.confirm(Some(state));
            }
        }
        if !message.is_empty() {
            // Public observation replaces this family, including any previous
            // request outcome. Desired-only projection keeps current provenance.
            self.diagnostics.battery = Some(BatteryDiagnostic {
                public: message.into(),
                request: None,
            });
            self.render_message();
        }
        if incompatible {
            self.private_policy_unavailable(PrivatePolicyFamily::Battery)
        } else {
            self
        }
    }
    /// `battery_projection` of the settings `sid` owns: neither another
    /// user's members nor a setting it cannot show leaves it without them as
    /// its owner.
    pub(crate) fn battery_projection_of(
        self,
        sid: &str,
        desired: Option<openblade_domain::battery_history::Desired>,
        observation: Option<(u8, Option<bool>)>,
        message: &str,
    ) -> Self {
        self.bind_private_user(sid)
            .battery_projection(desired, observation, message)
            .bind_private_user(sid)
    }
    pub(crate) fn without_battery_observation(mut self) -> Self {
        if let Some(state) = &mut self.confirmed_state {
            state.insert("battery".into(), Value::Null);
        }
        self
    }
    /// The confirmed state's battery as `observation`, the raw policy and the
    /// temporary charge, or null without one. A status without a confirmed
    /// state gets none, and neither does a source-reviewed laptop's state
    /// (`reviewed_model`): the reading is the exact RZ09-0581's.
    #[cfg(feature = "service-battery-policy-v1")]
    pub(crate) fn with_battery_reading(mut self, observation: Option<(u8, Option<bool>)>) -> Self {
        let exact = self.reviewed_model().is_none();
        if let Some(state) = self.confirmed_state.as_mut().filter(|_| exact) {
            let battery = observation.map_or(Value::Null, |(raw, on)| battery_member(raw, on));
            state.insert("battery".into(), battery);
        }
        self
    }
    /// Whether this status confirms device state.
    #[cfg(feature = "service-battery-policy-v1")]
    pub(crate) fn confirms_state(&self) -> bool {
        self.confirmed_state.is_some()
    }
    pub(crate) fn battery_public_projection(
        self,
        observation: Option<(u8, Option<bool>)>,
        message: &str,
    ) -> Self {
        // Bookkeeping changes only the public contribution. Preserve the exact
        // current private diagnostic and its SID rather than re-owning it.
        let request = self
            .diagnostics
            .battery
            .as_ref()
            .and_then(|d| d.request.clone());
        let mut projected = self.battery_projection(None, observation, message);
        if let Some(diagnostic) = &mut projected.diagnostics.battery {
            diagnostic.request = request;
        }
        projected.render_message();
        projected
    }
    pub(crate) fn battery_request_outcome(mut self, sid: &str, message: &str) -> Self {
        if !message.is_empty() {
            self.diagnostics
                .battery
                .get_or_insert_with(BatteryDiagnostic::default)
                .request = Some(OwnedDiagnostic {
                sid: sid.into(),
                message: message.into(),
            });
        }
        self.render_message();
        self
    }
    /// Makes `sid` the owner of the saved members this status carries, and the
    /// only user they are shown to (`project_private`). Members another user
    /// owns are dropped first, so a projection that may start from such a
    /// status binds before it adds its own.
    pub(crate) fn bind_private_user(mut self, sid: &str) -> Self {
        if self
            .private_user_sid
            .as_deref()
            .is_some_and(|owner| owner != sid)
        {
            self = self.without_private_policy();
        }
        // An independently owned request diagnostic must never become the next
        // private-data owner's text, or revive after a later binding back.
        if let Some(battery) = &mut self.diagnostics.battery
            && battery
                .request
                .as_ref()
                .is_some_and(|request| request.sid != sid)
        {
            battery.request = None;
        }
        self.private_user_sid = Some(sid.to_owned());
        self.diagnostics.caller_denied = false;
        self.render_message();
        self
    }
    /// This status as the caller `sid` may see it. Every status leaves the
    /// Service through here. Saved members are shown to their owner alone:
    /// without an owner they are nobody's, so no projection that forgets to
    /// bind them can publish them.
    pub(crate) fn project_private(&self, sid: Option<&str>) -> Self {
        match self.private_user_sid.as_deref() {
            Some(owner) if sid == Some(owner) => self.clone(),
            Some(_) => self.redact_private(),
            #[cfg(test)]
            None if self.replayed => self.clone(),
            None => self.without_private_policy(),
        }
    }
    pub(crate) fn redact_private(&self) -> Self {
        let mut result = self.without_private_policy();
        result.diagnostics.caller_denied = true;
        result.withhold_external_power();
        #[cfg(feature = "service-thermal-mutation-v1")]
        result.withhold_saved_settings_reason();
        result.writes_blocked = true;
        result.render_message();
        result
    }
    // Internal reconstruction is not evidence of a foreign caller. Keep an
    // actual existing caller-denial reason until an authoritative owner binds.
    pub(crate) fn without_private_policy(&self) -> Self {
        let mut result = self.clone();
        let public = Self::observed_read_only(
            self.revision,
            self.control_access,
            self.active_power_source == 1,
            false,
            vec![],
            None,
            String::new(),
        );
        result.private_user_sid = None;
        result.profiles = public.profiles;
        result.desired_state = public.desired_state;
        result.performance_override = None;
        result.fan_override = None;
        result.feature_fields.remove("fanControlOverride");
        // The saved policy is the user's, as managed reports it only to the
        // active client.
        result.feature_fields.remove("thermalConvergence");
        #[cfg(feature = "service-cooling-pad-v1")]
        {
            result.cooling_pad_profile = None;
        }
        for member in observation::PRIVATE_AUTOMATION {
            result.feature_fields.remove(member);
        }
        #[cfg(feature = "service-firmware-override-v1")]
        result.set_allow_untested_firmware(false);
        #[cfg(feature = "service-fan-stop-v1")]
        result.without_fan_stop_automation();
        result.lighting_override = None;
        // Managed reports the committed lighting preferences only to the
        // active client (`ControlRequestHandler.ProjectStatus`).
        #[cfg(feature = "service-lighting-policy-v1")]
        result.mask_lighting_preferences();
        result.full_charge_override = false;
        result.drop_retained_private();
        result.diagnostics.private = None;
        result.diagnostics.saved_shown = false;
        #[cfg(feature = "service-thermal-mutation-v1")]
        {
            result.diagnostics.configuration_refused = false;
        }
        if let Some(battery) = &mut result.diagnostics.battery {
            battery.request = None;
        }
        result.render_message();
        result
    }
    pub(crate) fn fan_intent(
        mut self,
        value: Option<&FanOverride>,
        settings: Option<Value>,
        power: i32,
        message: &str,
    ) -> Self {
        self.set_private_message(message);
        self.active_power_source = power;
        self.fan_override = value
            .and_then(|v| serde_json::to_value(v).ok())
            .and_then(|v| v.as_object().cloned().map(FeatureRecord::from));
        if let Some(settings) = settings {
            // A saved curve waits on battery, where the profile's fans are
            // desired instead (`thermal_storage::curve_waits`).
            let selected = value.filter(|v| settings["mode"].as_u64() == Some(v.value.into()));
            self.desired_state.fans = Resolved {
                value: settings["mode"].as_i64().unwrap_or(0) as i32,
                source: selected.map_or(1, |v| if v.lifetime == 1 { 4 } else { 3 }),
            };
            self.feature_fields.insert(
                "fanControlOverride".into(),
                if selected.is_some() {
                    settings.clone()
                } else {
                    Value::Null
                },
            );
            self.desired_state
                .feature_fields
                .insert("fanControl".into(), settings);
        }
        self
    }
    /// The settings of a saved fan override the current source leaves
    /// waiting (`thermal_storage::Storage::waiting_curve`): managed reports
    /// `AutomationStatus.FanControlOverride` as saved, whatever is desired.
    pub(crate) fn waiting_fan_override(mut self, settings: Option<Value>) -> Self {
        if let Some(settings) = settings {
            self.feature_fields
                .insert("fanControlOverride".into(), settings);
        }
        self
    }
    /// Managed `AutomationStatus.LightingOverride` and the desired lighting
    /// it selects: the override record, and its settings with the override
    /// source (4 persistent, 3 until the power source changes). Without an
    /// override both keep the public view.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) fn lighting_intent(mut self, value: Option<&LightingOverride>) -> Self {
        use openblade_domain::profile_set::{encode, json};
        let record = |json: &openblade_domain::profile_set::Json| {
            serde_json::from_slice::<Value>(&json::write(json, false))
                .ok()
                .and_then(|value| value.as_object().cloned().map(FeatureRecord::from))
        };
        self.lighting_override = value.and_then(|value| record(&value.encode()));
        if let Some(value) = value
            && let Some(settings) = record(&encode::lighting(&value.settings))
        {
            self.desired_state.lighting = Resolved {
                value: settings,
                source: if value.lifetime == LIGHTING_PERSISTENT {
                    4
                } else {
                    3
                },
            };
        }
        self
    }
    /// The lighting members of managed `ConfirmedDeviceState` from a fresh
    /// read: `lighting` is Off only for a zero brightness (managed
    /// `ReadStateCoreAsync` cannot read a lit effect on this model), and
    /// `logoLighting` is the managed `LogoLightingMode` wire value. Each
    /// member is `None` to keep its current value, `Some(None)` to clear it
    /// (managed's `Lighting = null` once a write leaves it unconfirmed), or
    /// `Some(Some(value))` for a read that confirmed it. The members join a
    /// state a fresh thermal read confirmed; without one nothing is
    /// confirmed, as managed publishes no confirmed state before it observes
    /// the device.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) fn with_lighting_reading(
        mut self,
        brightness: Option<Option<u8>>,
        logo: Option<Option<i32>>,
    ) -> Self {
        use openblade_domain::profile_set::{LightingSettings, encode, json};
        let Some(state) = self.confirmed_state.as_mut() else {
            return self;
        };
        if let Some(raw) = brightness {
            let off = serde_json::from_slice::<Value>(&json::write(
                &encode::lighting(&LightingSettings::off()),
                false,
            ))
            .unwrap_or(Value::Null);
            let lighting = if raw == Some(0) { off } else { Value::Null };
            state.insert("lighting".into(), lighting);
        }
        if let Some(logo) = logo {
            state.insert("logoLighting".into(), serde_json::json!(logo));
        }
        self
    }
    pub(crate) fn thermal_intent(
        mut self,
        value: Option<&PerformanceOverride>,
        destination: Option<openblade_domain::thermal_mutation::Destination>,
        message: &str,
        power: Option<i32>,
    ) -> Self {
        self.set_private_message(message);
        self.performance_override = value
            .and_then(|value| serde_json::to_value(value).ok())
            .and_then(|v| v.as_object().cloned().map(FeatureRecord::from));
        if let Some(power) = power {
            self.active_power_source = power;
        }
        if let Some(destination) = destination {
            self.desired_state.performance = Resolved {
                value: destination.wire(),
                source: value.map_or(1, |v| if v.lifetime == 1 { 4 } else { 3 }),
            };
            // The requested Custom levels, in the confirmed-state shape; the
            // firmware levels are reported only by an independent read.
            match destination.custom_levels() {
                Some(levels) => self.desired_state.feature_fields.insert(
                    "customPerformance".into(),
                    serde_json::json!({
                        "cpu": levels.cpu as u8, "gpu": levels.gpu as u8, "maximumFans": false
                    }),
                ),
                None => self
                    .desired_state
                    .feature_fields
                    .remove("customPerformance"),
            };
        }
        self
    }
    pub(crate) fn thermal_profiles(mut self, profiles: Option<Value>) -> io::Result<Self> {
        if let Some(profiles) = profiles {
            self.profiles = serde_json::from_value(profiles).map_err(io::Error::other)?;
        }
        Ok(self)
    }
    pub(crate) fn thermal_provenance(mut self, source: Option<i32>) -> Self {
        if let Some(source) = source {
            self.desired_state.performance.source = source;
        }
        self
    }
    /// Managed folds every `WritesBlocked` owner in one publish step
    /// (`PublishStatusUpdateWithPowerBlock`, ServiceControlRuntime.cs
    /// 22597-22610, and the periodic observe, 18513). The native fold is this
    /// method: it assigns the flag from the status's own evidence, so no
    /// earlier stage's value survives it, and `ReadSource::project_beside_thermal`
    /// and the battery publications apply it last among the folds. The flag is
    /// a presentation fact for the Tray and the Agents: no native write
    /// admission reads it, and each write keeps its own fresh exact-device,
    /// read, lease, power and journal checks.
    ///
    /// Blocked when any of these holds:
    /// - the device is not verified;
    /// - the read is retained or unavailable (no fresh read witness);
    /// - a mutation record is Fenced or unsettled (`unsettled`; managed
    ///   `pendingWriteConfirmations`, `HasWriteUncertaintyOwner`), or a saved
    ///   row of a thermal or battery write is unsettled (`Storage::pending`);
    /// - managed's HyperBoost journal is unsafe or a restore is pending
    ///   (`hyperBoostJournalSafetyBlock`, `hyperBoostRestorePending`);
    /// - the power source is unconfirmed (`activePowerSource` 3) and Windows
    ///   reports no AC (18513, `PublishCompletedUnresolvedPowerClassification`),
    ///   or native owns HyperBoost on that power (18513-18515,
    ///   UnclassifiedExternalPower.cs 180-183);
    /// - the status is redacted for another caller, the saved configuration is
    ///   refused or a private family is unavailable;
    /// - the process is recovery-only (`with_recovery_only`).
    ///
    /// A pending one-shot and Fan Stop recovery add their own blocks after it.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(crate) fn with_derived_writes_blocked(mut self, unsettled: bool) -> Self {
        const EXTERNAL_UNKNOWN: i32 = 3;
        // A retained class admits what an unknown one does.
        let external = self.active_power_source == EXTERNAL_UNKNOWN
            || self.power_class != observation::PowerClass::Confirmed;
        self.writes_blocked = !self.device_verified
            || self.power_class == observation::PowerClass::Conflicting
            || !self.has_fresh_mailbox_read()
            || unsettled
            || self.write_pending
            || self.diagnostics.recovery_only.is_some()
            || self.hyperboost_journal_blocked
            || (external && (self.hyperboost_owned || !self.external_power_present))
            || self.diagnostics.caller_denied
            || self.diagnostics.configuration_refused
            || self
                .diagnostics
                .private_unavailable
                .iter()
                .any(|down| *down);
        self
    }
    /// Why this process is recovery-only, `None` when it is not: it found an
    /// unclean end before it and never writes (`ReadCustody::unclean_end`).
    /// The text joins the message.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(crate) fn with_recovery_only(mut self, reason: Option<&'static str>) -> Self {
        if self.diagnostics.recovery_only != reason {
            self.diagnostics.recovery_only = reason;
            self.render_message();
        }
        self
    }
    /// The write fence the saved store holds for this status: an unsettled
    /// row, and native-owned HyperBoost (`ReadSource::write_fence`).
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(crate) fn with_write_fence(mut self, pending: bool, owned: bool) -> Self {
        self.write_pending = pending;
        self.hyperboost_owned = owned;
        self
    }
    pub(crate) fn private_policy_reconciling(mut self, family: PrivatePolicyFamily) -> Self {
        // Clear only this attempt\'s previous degradation before invoking it.
        // A nested recoverable error can then install its current contribution.
        self.diagnostics.private_unavailable[family as usize] = false;
        // The thermal family is projected first, so each pass decides the
        // refusal again.
        if matches!(family, PrivatePolicyFamily::Thermal) {
            self.diagnostics.configuration_refused = false;
        }
        self.render_message();
        self
    }
    /// `sid`'s status while that user's saved configuration is one managed
    /// quarantines: managed's advisory, that the profiles are defaults, and
    /// (`with_derived_writes_blocked`) writes blocked, since every native write
    /// needs the saved configuration. Another user's view is redacted as every private status is.
    pub(crate) fn with_configuration_refused(mut self, sid: &str) -> Self {
        // The binding drops what another owner left, the refusal included.
        self = self.bind_private_user(sid);
        self.diagnostics.configuration_refused = true;
        self.render_message();
        self
    }
    pub(crate) fn configuration_refused(&self) -> bool {
        self.diagnostics.configuration_refused
    }
    pub(crate) fn private_policy_unavailable(&self, family: PrivatePolicyFamily) -> Self {
        let mut value = self.without_private_policy();
        value.diagnostics.private_unavailable[family as usize] = true;
        value.writes_blocked = true;
        value.render_message();
        value
    }
    /// This status carries its user's saved settings while no write is
    /// admitted: the message no longer says they are unavailable. The write
    /// block stays.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(crate) fn showing_saved_settings(mut self) -> Self {
        self.diagnostics.saved_shown = true;
        self.render_message();
        self
    }
    pub(crate) fn thermal_power_source(&self) -> i32 {
        self.active_power_source
    }
    /// This status with `message` as its message (managed `current with
    /// { Message = ... }`): a Fan Stop pass's message, or a ManualCurve
    /// step's fail-safe message.
    #[cfg(any(
        feature = "service-fan-stop-guardian-client-v1",
        feature = "service-fan-curve-v1"
    ))]
    pub(crate) fn with_status_message(mut self, message: &str) -> Self {
        self.message = message.into();
        self
    }
    /// Only this operation's independent result may attach a new witness.
    pub(crate) fn without_thermal_observation(mut self) -> Self {
        self.read_confirmation = None;
        self.writes_blocked = true;
        self
    }
    /// The result of a request whose HyperBoost exit was confirmed: a reading
    /// taken before it shows HyperBoost on, so none stays published when this
    /// result has no current reading of its own (`ReadSource::rebase_mutation`).
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(crate) fn end_earlier_readings(mut self) -> Self {
        self.ends_earlier_readings = true;
        self
    }
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(crate) fn ends_earlier_readings(&self) -> bool {
        self.ends_earlier_readings
    }
    /// Commit a mutation delta against the latest public facts, synchronously.
    /// A Stored request never copies or renews another operation's read witness.
    pub(crate) fn rebase_thermal_mutation(&self, latest: &Self) -> Self {
        let mut result = latest.without_private_policy();
        result.profiles = self.profiles.clone();
        result.performance_override = self.performance_override.clone();
        result.fan_override = self.fan_override.clone();
        result.desired_state.fans = self.desired_state.fans.clone();
        for member in [
            "fanControlOverride",
            "thermalConvergence",
            observation::ACTIVE_APPLICATION,
            observation::EFFECTIVE_LAPTOP_BEHAVIOR,
        ] {
            if let Some(v) = self.feature_fields.get(member) {
                result.feature_fields.insert(member.into(), v.clone());
            }
        }
        // The saved members the fan step projected beside them.
        #[cfg(feature = "service-firmware-override-v1")]
        if let Some(v) = self.feature_fields.get("allowUntestedFirmware") {
            result
                .feature_fields
                .insert("allowUntestedFirmware".into(), v.clone());
        }
        #[cfg(feature = "service-fan-stop-v1")]
        result.carry_fan_stop_automation(self);
        #[cfg(feature = "service-cooling-pad-v1")]
        {
            result.cooling_pad_profile = self.cooling_pad_profile.clone();
        }
        // The custom destination travels with the performance member.
        for member in ["fanControl", "customPerformance"] {
            if let Some(v) = self.desired_state.feature_fields.get(member) {
                result
                    .desired_state
                    .feature_fields
                    .insert(member.into(), v.clone());
            }
        }
        result.desired_state.performance = self.desired_state.performance.clone();
        #[cfg(feature = "service-lighting-v1")]
        {
            result.lighting_override = self.lighting_override.clone();
            result.desired_state.lighting = self.desired_state.lighting.clone();
        }
        // The saved preferences are this delta's; the renderer ownership is
        // a public fact the publisher projects again
        // (`ReadSource::project_public`), independent of the `deviceVerified`
        // a fresh read below may copy.
        #[cfg(feature = "service-lighting-policy-v1")]
        self.copy_lighting_preferences(&mut result);
        result.carry_retained_private(self);
        result.diagnostics.private = self.diagnostics.private.clone();
        // Both accepted fan/performance deltas reaching this shared rebase
        // reconstructed and decoded private profiles before returning a status.
        // That resolves Thermal degradation only; Battery remains independent.
        result.diagnostics.private_unavailable[PrivatePolicyFamily::Thermal as usize] = false;
        result.render_message();
        result.read_confirmation = None;
        if self.has_fresh_mailbox_read() {
            result.diagnostics.public = self.diagnostics.public.clone();
            result.render_message();
            result.confirm_as(self);
            result.read_confirmation = self.read_confirmation.clone();
            result.device_verified = self.device_verified;
            // Managed copies the mode only with a verified device.
            #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
            result.feature_fields.insert(
                "keyboardDriverModeActive".into(),
                self.feature_fields
                    .get("keyboardDriverModeActive")
                    .cloned()
                    .unwrap_or(Value::Null),
            );
        }
        if let Some(sid) = self.private_user_sid.as_deref() {
            result = result.bind_private_user(sid);
        }
        result
    }
    pub(crate) fn inactive_mutation(&self) -> Self {
        let mut value = self.redact_private();
        value.control_access = 1;
        value.withhold_external_power();
        value.read_confirmation = None;
        value.writes_blocked = true;
        #[cfg(feature = "service-performance-shortcut-v1")]
        let value = value.with_shortcut_preview(None);
        value
    }
}

#[cfg(feature = "service-firmware-override-v1")]
impl Snapshot {
    /// Managed `AllowUntestedFirmware`, which is the saved preference of the
    /// active user (`ProjectStatus`) and false for every other view: set
    /// from the user's store for an active status, false otherwise.
    pub(crate) fn with_allow_untested_firmware(
        mut self,
        saved: impl FnOnce() -> io::Result<bool>,
    ) -> io::Result<Self> {
        // Only the active view carries the value, so no other view reads it.
        let enabled = self.control_access == 0 && saved()?;
        self.set_allow_untested_firmware(enabled);
        Ok(self)
    }

    fn set_allow_untested_firmware(&mut self, enabled: bool) {
        self.feature_fields
            .insert("allowUntestedFirmware".into(), Value::Bool(enabled));
    }
}

/// Managed `PerformanceShortcutPreview`: the preset a session's shortcut
/// key shows before it is released. `session_id` is the lowercase GUID.
#[cfg(feature = "service-performance-shortcut-v1")]
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShortcutPreview {
    pub(crate) session_id: String,
    pub(crate) generation: i64,
    pub(crate) preset: i32,
}
#[cfg(feature = "service-performance-shortcut-v1")]
impl Snapshot {
    /// Managed `PerformanceShortcutPreview`, which only the active client
    /// sees (`CreateInactiveSessionStatus` nulls it): set for an active
    /// status, removed otherwise. Managed defaults the member to null, so
    /// an absent one reads the same.
    pub(crate) fn with_shortcut_preview(mut self, value: Option<&ShortcutPreview>) -> Self {
        match value.filter(|_| self.control_access == 0) {
            Some(value) => {
                self.feature_fields.insert(
                    "performanceShortcutPreview".into(),
                    serde_json::to_value(value).expect("a plain record serializes"),
                );
            }
            None => {
                self.feature_fields.remove("performanceShortcutPreview");
            }
        }
        self
    }
}

#[cfg(all(test, feature = "installed-service-candidate"))]
#[path = "service_status/capability_tests.rs"]
mod capability_tests;
#[cfg(test)]
#[path = "service_status/client_view_guard_tests.rs"]
mod client_view_guard_tests;
#[cfg(all(test, feature = "installed-service-candidate"))]
#[path = "service_status/client_view_tests.rs"]
mod client_view_tests;
#[cfg(test)]
mod object_tests;
#[cfg(all(test, feature = "installed-service-candidate"))]
#[path = "service_status/observation_tests.rs"]
mod observation_tests;
#[cfg(test)]
#[path = "service_status/writes_blocked_guard_tests.rs"]
mod writes_blocked_guard_tests;
#[cfg(all(
    test,
    windows,
    feature = "service-mailbox-observation-v1",
    feature = "service-thermal-mutation-v1"
))]
#[path = "service_status/writes_blocked_tests.rs"]
mod writes_blocked_tests;
