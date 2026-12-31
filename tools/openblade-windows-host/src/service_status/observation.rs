//! The status members managed publishes about its own observation:
//! `firmwareCompatibility`, `unconfirmedWrites`, `observationReason` and
//! `externalPowerPresent` (`PublishStatusUpdateWithPowerBlock`,
//! ServiceControlRuntime.cs 22640), and `controlsOffReason`, which managed gives
//! a reason only when it did not take over the laptop. Each is projected from
//! evidence native holds; a member no evidence projects stays absent, and an absent member
//! decodes as managed's default. `tests/data/status-observation-vectors.json`
//! records managed's values.
use super::Snapshot;
#[cfg(feature = "installed-service-candidate")]
use serde_json::Value;

/// Managed `DeviceObservationReason`.
#[cfg(feature = "service-mailbox-observation-v1")]
pub(crate) const REASON_NONE: u8 = 0;
/// A presence probe missed the verified device once or twice in a row.
#[cfg(feature = "service-mailbox-observation-v1")]
pub(crate) const REASON_CHECKING_CONNECTION: u8 = 1;
/// A read of the present, verified device failed once or twice in a row.
#[cfg(feature = "service-mailbox-observation-v1")]
pub(crate) const REASON_REFRESHING_CONTROLS: u8 = 2;
/// The published power source is the last classified one, which no current
/// classification confirms.
#[cfg(feature = "service-mailbox-observation-v1")]
pub(crate) const REASON_RETAINED_POWER_SOURCE: u8 = 3;

/// How the published power source stands under fresh Windows AC (managed
/// `ActivePowerSource`, `IsUnclassifiedExternalContext`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PowerClass {
    #[default]
    Confirmed,
    /// The latest classification found no known class: the last one stays,
    /// and writes stay open while Windows reports AC.
    #[cfg_attr(not(feature = "service-power-observation-v1"), allow(dead_code))]
    Retained,
    /// Known samples disagreed: the last class stays and writes are blocked.
    #[cfg_attr(not(feature = "service-power-observation-v1"), allow(dead_code))]
    Conflicting,
}

/// Managed `DeviceSubsystem` as a set of bits, for `unconfirmedWrites`.
#[cfg(feature = "service-thermal-mutation-v1")]
pub(crate) mod subsystem {
    pub(crate) const PERFORMANCE: u8 = 1 << 0;
    pub(crate) const FANS: u8 = 1 << 1;
    pub(crate) const BATTERY: u8 = 1 << 2;
    #[cfg_attr(not(feature = "service-lighting-v1"), allow(dead_code))]
    pub(crate) const LIGHTING: u8 = 1 << 3;
    /// What evidence that cannot be read holds (managed `SeedNativeHandback`
    /// with a failure): every subsystem the saved journal records.
    pub(crate) const JOURNALED: u8 = PERFORMANCE | FANS | BATTERY;
}

/// The contract's `ControlsOffReason`, for `controlsOffReason`: why every
/// laptop control stays off until this process ends. A managed Service that
/// runs the laptop publishes 0. One that may not take it over publishes 11
/// (`TakeoverRefused`) or 12 (`TakeoverRecordsUnavailable`), which no native
/// Service does: it does not start then. 13 (`RecordsSetAside`) belongs to a
/// managed Service that waits for the user.
#[cfg(feature = "service-mailbox-observation-v1")]
#[cfg_attr(not(feature = "service-thermal-mutation-v1"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum ControlsOff {
    SessionInterrupted = 1,
    SessionRecordUnreadable = 2,
    SessionRecordFull = 3,
    ChangeUnconfirmed = 4,
    FansNotReturned = 5,
    LaptopReadUnavailable = 6,
    SavedSettingsUnreadable = 7,
    InstallationUnverified = 8,
    ChangeNotRecorded = 9,
    ChangesNotSupported = 10,
}
#[cfg(feature = "service-mailbox-observation-v1")]
const CONTROLS_OFF_REASON: &str = "controlsOffReason";

/// The exact model `TESTED_BIOS` belongs to.
#[cfg(feature = "installed-service-candidate")]
const TESTED_MODEL: &str = "RZ09-0581";
/// Managed `TargetBladeDevice.ValidatedBiosVersions`.
#[cfg(feature = "installed-service-candidate")]
const TESTED_BIOS: [&str; 3] = ["3.01", "4.00", "4.01"];

/// Managed `FirmwareCompatibilityStatus` for an identified host: Tested (1)
/// for a BIOS version the exact model was validated with, compared as the
/// registry spells it, else ModelScoped (4). A host whose model native has no
/// such record of is Unknown (0), as is one that was not identified.
#[cfg(feature = "installed-service-candidate")]
pub(crate) fn firmware_compatibility(model: Option<&str>, bios: Option<&str>) -> u8 {
    if model != Some(TESTED_MODEL) {
        return 0;
    }
    match bios {
        Some(bios) if TESTED_BIOS.contains(&bios) => 1,
        _ => 4,
    }
}

#[cfg(feature = "service-thermal-mutation-v1")]
pub(super) const ACTIVE_APPLICATION: &str = "activeApplicationProfileId";
#[cfg(feature = "service-thermal-mutation-v1")]
pub(super) const EFFECTIVE_LAPTOP_BEHAVIOR: &str = "effectiveLaptopBehavior";
#[cfg(feature = "service-thermal-mutation-v1")]
const BATTERY_POLICY_OVERRIDE: &str = "batteryPolicyOverride";
#[cfg(feature = "service-thermal-mutation-v1")]
const BATTERY_PROTECTION_OVERRIDE: &str = "batteryProtectionOverride";
/// The members of the user's saved automation, which `without_private_policy`
/// drops.
#[cfg(feature = "service-thermal-mutation-v1")]
pub(super) const PRIVATE_AUTOMATION: [&str; 4] = [
    ACTIVE_APPLICATION,
    EFFECTIVE_LAPTOP_BEHAVIOR,
    BATTERY_POLICY_OVERRIDE,
    BATTERY_PROTECTION_OVERRIDE,
];

/// What a status shows about the observed host and nothing acts on: its
/// message and `firmwareCompatibility`. A refresh that brings no evidence may
/// keep it for a while (`status_source::HOST_RETENTION`), so it must reach no
/// admission. It has no accessor, conversion or `Debug`: all it does is show
/// itself on a status.
#[cfg(feature = "installed-service-candidate")]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct HostPresentation {
    message: String,
    firmware_compatibility: u8,
}

#[cfg(feature = "installed-service-candidate")]
impl HostPresentation {
    pub(crate) fn new(message: String, firmware_compatibility: u8) -> Self {
        Self {
            message,
            firmware_compatibility,
        }
    }
}

impl Snapshot {
    /// This status showing `host`. `firmwareCompatibility` is a public host
    /// fact every later projection keeps; the message is the active session's
    /// alone, and another session keeps its own.
    #[cfg(feature = "installed-service-candidate")]
    pub(crate) fn with_host_presentation(mut self, host: &HostPresentation) -> Self {
        if self.control_access == 0 {
            self.set_public_message(&host.message);
        }
        self.feature_fields.insert(
            "firmwareCompatibility".into(),
            Value::from(host.firmware_compatibility),
        );
        self
    }

    /// `unconfirmedWrites`: the subsystems (`subsystem`) with a write that may
    /// have been submitted and that no read confirmed, ascending as the
    /// contract requires. A public fact.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(crate) fn with_unconfirmed_writes(mut self, subsystems: u8) -> Self {
        let held: Vec<u8> = (0..4).filter(|bit| subsystems & (1 << bit) != 0).collect();
        self.feature_fields
            .insert("unconfirmedWrites".into(), Value::from(held));
        self
    }

    /// `controlsOffReason`, 0 while no lasting reason keeps the controls off.
    /// It says why and decides nothing: what blocks writes is derived apart.
    #[cfg(feature = "service-mailbox-observation-v1")]
    pub(crate) fn with_controls_off(mut self, reason: Option<ControlsOff>) -> Self {
        self.feature_fields.insert(
            CONTROLS_OFF_REASON.into(),
            Value::from(reason.map_or(0, |reason| reason as u8)),
        );
        self
    }

    /// Withholds the reason that speaks of a user's own saved settings
    /// from another caller (`redact_private`). Every other reason is a
    /// public fact of this process.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn withhold_saved_settings_reason(&mut self) {
        if let Some(reason) = self.feature_fields.get_mut(CONTROLS_OFF_REASON)
            && reason.as_u64() == Some(ControlsOff::SavedSettingsUnreadable as u64)
        {
            *reason = Value::from(0);
        }
    }

    /// `observationReason` and `externalPowerPresent`, after the device
    /// verification: `transient` is the read source's own reason
    /// (`REASON_CHECKING_CONNECTION` or `REASON_REFRESHING_CONTROLS`), which
    /// outranks a retained power source. AC presence is published only while
    /// Windows reports it, the device is verified, the caller holds the
    /// controls and no transient reason stands.
    #[cfg(feature = "service-mailbox-observation-v1")]
    pub(crate) fn with_observation(mut self, transient: Option<u8>) -> Self {
        let retained = self.retained_power_source() && self.device_verified;
        let reason = match transient.filter(|_| self.device_verified) {
            Some(reason) => reason,
            None if retained => REASON_RETAINED_POWER_SOURCE,
            None => REASON_NONE,
        };
        let present = self.external_power_present
            && self.device_verified
            && self.control_access == 0
            && !matches!(
                reason,
                REASON_CHECKING_CONNECTION | REASON_REFRESHING_CONTROLS
            );
        self.feature_fields
            .insert("observationReason".into(), Value::from(reason));
        self.feature_fields
            .insert("externalPowerPresent".into(), Value::from(present));
        self
    }

    /// Shows clients the Windows AC presence a missed refresh keeps
    /// (`client_view`), under the conditions `with_observation` set for a
    /// current one: the member is published, the device is verified, the
    /// caller holds the controls and no transient reason stands.
    #[cfg(feature = "installed-service-candidate")]
    pub(super) fn show_external_power(&mut self) {
        const CHECKING_CONNECTION: u64 = 1;
        const REFRESHING_CONTROLS: u64 = 2;
        let transient = matches!(
            self.feature_fields
                .get("observationReason")
                .and_then(Value::as_u64),
            Some(CHECKING_CONNECTION | REFRESHING_CONTROLS)
        );
        if self.device_verified
            && self.control_access == 0
            && !self.diagnostics.caller_denied
            && !transient
            && let Some(present) = self.feature_fields.get_mut("externalPowerPresent")
        {
            *present = Value::Bool(true);
        }
    }

    /// Whether the published power source is retained
    /// (`REASON_RETAINED_POWER_SOURCE`).
    #[cfg(feature = "service-mailbox-observation-v1")]
    fn retained_power_source(&self) -> bool {
        self.power_class != PowerClass::Confirmed && matches!(self.active_power_source, 0 | 2)
    }

    /// `activePowerSource` under fresh Windows AC: the `held` class, or the
    /// coarse external source without one, and how it stands. A status on
    /// battery keeps its source.
    #[cfg(feature = "service-power-observation-v1")]
    pub(crate) fn with_power_class(mut self, held: Option<i32>, class: PowerClass) -> Self {
        const BATTERY: i32 = 1;
        const EXTERNAL_UNKNOWN: i32 = 3;
        self.power_class = PowerClass::Confirmed;
        if self.active_power_source != BATTERY {
            self.active_power_source = held.unwrap_or(EXTERNAL_UNKNOWN);
            self.power_class = class;
        }
        self
    }

    /// `activeApplicationProfileId` and `effectiveLaptopBehavior`: the saved
    /// rule that applies now and the laptop behaviour its class resolves to
    /// (managed `ProfileAutomationState`), unconfigured where no class or
    /// profile is known. Private, so another caller's view drops both.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(crate) fn with_active_application(
        mut self,
        id: Option<&str>,
        behavior: openblade_domain::profile_set::LaptopBehavior,
    ) -> std::io::Result<Self> {
        use openblade_domain::profile_set::{encode, json};
        let behavior =
            serde_json::from_slice(&json::write(&encode::laptop_behavior(behavior), false))
                .map_err(std::io::Error::other)?;
        self.feature_fields
            .insert(ACTIVE_APPLICATION.into(), Value::from(id));
        self.feature_fields
            .insert(EFFECTIVE_LAPTOP_BEHAVIOR.into(), behavior);
        Ok(self)
    }

    /// `batteryPolicyOverride` and `batteryProtectionOverride`: the temporary
    /// charge limit and protection, each null where the saved profile decides
    /// it. Private.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(crate) fn with_battery_overrides(
        mut self,
        limit: Option<u8>,
        protection: Option<bool>,
    ) -> Self {
        self.feature_fields.insert(
            BATTERY_POLICY_OVERRIDE.into(),
            limit.map_or(
                Value::Null,
                |limit| serde_json::json!({ "chargeLimitPercent": limit }),
            ),
        );
        self.feature_fields
            .insert(BATTERY_PROTECTION_OVERRIDE.into(), Value::from(protection));
        self
    }

    /// Managed `CreateInactiveSessionStatus`: only the active client is told
    /// that external power is present.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn withhold_external_power(&mut self) {
        if let Some(present) = self.feature_fields.get_mut("externalPowerPresent") {
            *present = Value::Bool(false);
        }
    }
}
