//! Managed's lighting policy status members, which the Session Agent's
//! lighting loops read: `lightingRendererOwnership`, `lightingSuppressions`
//! and the committed preferences (`ProjectCommittedLightingPreferences`,
//! ServiceControlRuntime.cs 4921-4927): `keyboardLightingControlMode`,
//! `alwaysOverrideExternalLightingChanges` and the effective
//! `lightingRefreshRate`.
//!
//! Ownership and suppressions are public machine facts that every view
//! carries. The preferences are the user's: only the active client's view
//! carries them, and every other view has managed's inactive-session values
//! (`ControlRequestHandler.ProjectStatus`, 535-558), which
//! `without_private_policy` restores.
use openblade_domain::lighting_policy::{
    ControlMode, Ownership, THIRTY_HZ, UniformAdmission, effective_refresh_rate,
};
use serde_json::Value;

use super::Snapshot;

const OWNERSHIP: &str = "lightingRendererOwnership";
const SUPPRESSIONS: &str = "lightingSuppressions";
const CONTROL_MODE: &str = "keyboardLightingControlMode";
const ALWAYS_OVERRIDE: &str = "alwaysOverrideExternalLightingChanges";
const REFRESH_RATE: &str = "lightingRefreshRate";

/// Managed `AutomationPreferences`' committed lighting members as saved,
/// before the capabilities select the effective refresh rate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct LightingPreferences {
    pub(crate) control_mode: ControlMode,
    pub(crate) always_override: bool,
    pub(crate) refresh_rate: i32,
}

/// What managed's lighting ladders read from its cached status.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct LightingView {
    pub(crate) device_verified: bool,
    pub(crate) writes_blocked: bool,
    /// Managed `PowerSource.ExternalUnknown` (3). Native's metadata
    /// publishes it for every external power, classified or not (`Snapshot`'s
    /// construction); only a thermal mutation's own publication carries the
    /// source it classified.
    pub(crate) unknown_power: bool,
    pub(crate) supports_independent: bool,
    pub(crate) supports_uniform: bool,
    pub(crate) lamp_array: bool,
    pub(crate) delegated: bool,
    pub(crate) ownership: i32,
    pub(crate) verified_model: Option<String>,
}

impl LightingView {
    /// The uniform frame ladder's inputs with the live low-power gate, for
    /// L4a's refusal-only ladder on a model without uniform frames. Native
    /// has no fresh adapter admission here, so external power, which the
    /// metadata publishes as unknown, reads as unavailable controls: managed
    /// refuses on unclassified power too unless fresh evidence admits
    /// lighting, and then refuses on the capability, which the exact model
    /// lacks. A ladder that can admit a frame must not reuse this view
    /// (docs/windows-native-lighting.md, Follow-ups).
    pub(crate) fn uniform(&self, low_power: bool) -> UniformAdmission {
        UniformAdmission {
            low_power,
            delegated: self.delegated,
            controls_unavailable: !self.device_verified
                || self.writes_blocked
                || self.unknown_power,
            supported: self.supports_uniform,
            ownership: match self.ownership {
                11 => Ownership::AmbientAwareness,
                12 => Ownership::AudioMeter,
                // Only the host-rendered owners matter to the ladder.
                _ => Ownership::None,
            },
        }
    }
}

impl Snapshot {
    /// Managed's members before any device or preference is read: no
    /// renderer, no suppression, and the inactive-session preferences.
    pub(super) fn with_public_lighting_policy(mut self) -> Self {
        self.feature_fields
            .insert(OWNERSHIP.into(), Value::from(Ownership::None.wire()));
        self.feature_fields
            .insert(SUPPRESSIONS.into(), Value::Array(Vec::new()));
        self.mask_lighting_preferences();
        self
    }

    /// Managed's inactive-session preference values.
    pub(super) fn mask_lighting_preferences(&mut self) {
        for (member, value) in [
            (CONTROL_MODE, Value::from(ControlMode::OpenBlade.wire())),
            (ALWAYS_OVERRIDE, Value::Bool(false)),
            (REFRESH_RATE, Value::from(THIRTY_HZ)),
        ] {
            self.feature_fields.insert(member.into(), value);
        }
    }

    /// Copies the preference members onto a rebased status.
    pub(super) fn copy_lighting_preferences(&self, into: &mut Self) {
        for member in [CONTROL_MODE, ALWAYS_OVERRIDE, REFRESH_RATE] {
            if let Some(value) = self.feature_fields.get(member) {
                into.feature_fields.insert(member.into(), value.clone());
            }
        }
    }

    /// The saved preferences in the active client's view, the effective
    /// refresh rate among the published capabilities' rates. Every other
    /// view, and preferences that are not admitted (`None`), keep the masked
    /// values.
    pub(crate) fn with_lighting_preferences(
        mut self,
        preferences: Option<LightingPreferences>,
    ) -> Self {
        self.mask_lighting_preferences();
        let Some(preferences) = preferences.filter(|_| self.control_access == 0) else {
            return self;
        };
        let supported = self
            .capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.get("supportedLightingRefreshRates"))
            .and_then(Value::as_array)
            .map(|rates| rates.iter().filter_map(Value::as_i64).collect::<Vec<_>>())
            .unwrap_or_default();
        let rate = effective_refresh_rate(
            preferences.refresh_rate,
            supported
                .into_iter()
                .filter_map(|rate| i32::try_from(rate).ok()),
        );
        for (member, value) in [
            (CONTROL_MODE, Value::from(preferences.control_mode.wire())),
            (ALWAYS_OVERRIDE, Value::Bool(preferences.always_override)),
            (REFRESH_RATE, Value::from(rate)),
        ] {
            self.feature_fields.insert(member.into(), value);
        }
        self
    }

    /// Whether this view carries the saved preferences, so a projection
    /// reads them only for the active client.
    pub(crate) fn carries_lighting_preferences(&self) -> bool {
        self.control_access == 0
    }

    /// Managed `PublishIfChanged(... with { Message = message })` after a
    /// saved control mode (ServiceControlRuntime.cs 3835-3845).
    pub(crate) fn with_lighting_policy_message(mut self, message: &str) -> Self {
        self.set_public_message(message);
        self
    }

    /// Managed `LightingSuppressions`, a public machine fact like the
    /// ownership: the runtime's reasons, sorted and unique, in every view.
    pub(crate) fn with_lighting_suppressions(
        mut self,
        reasons: impl Iterator<Item = openblade_domain::lighting_policy::SuppressionReason>,
    ) -> Self {
        let reasons = reasons.map(|reason| Value::from(reason.wire())).collect();
        self.feature_fields
            .insert(SUPPRESSIONS.into(), Value::Array(reasons));
        self
    }

    /// Managed `LightingRendererOwnership`, a public machine fact every view
    /// carries. The runtime decides it (`Runtime::lighting_ownership`),
    /// including when a lost device masks it; this status's own
    /// `deviceVerified`, which holds only on a device-reading mutation's
    /// publication, is not that condition.
    pub(crate) fn with_lighting_ownership(mut self, ownership: Ownership) -> Self {
        self.feature_fields
            .insert(OWNERSHIP.into(), Value::from(ownership.wire()));
        self
    }

    /// The members managed's lighting ladders read from its cached status.
    pub(crate) fn lighting_view(&self) -> LightingView {
        const EXTERNAL_UNKNOWN: i32 = 3;
        let capability = |member: &str| {
            self.capabilities
                .as_ref()
                .and_then(|capabilities| capabilities.get(member))
        };
        let flag = |member: &str| capability(member).and_then(Value::as_bool) == Some(true);
        let int = |member: &str| self.feature_fields.get(member).and_then(Value::as_i64);
        LightingView {
            device_verified: self.device_verified,
            writes_blocked: self.writes_blocked,
            unknown_power: self.active_power_source == EXTERNAL_UNKNOWN,
            supports_independent: flag("supportsIndependentLightingControls"),
            supports_uniform: flag("supportsUniformLightingFrames"),
            lamp_array: capability("lampArrayLightingAccess").is_some_and(|value| !value.is_null()),
            delegated: int(CONTROL_MODE)
                == Some(i64::from(ControlMode::WindowsDynamicLighting.wire())),
            ownership: int(OWNERSHIP)
                .and_then(|value| i32::try_from(value).ok())
                .unwrap_or(0),
            verified_model: self
                .device_verified
                .then(|| {
                    self.feature_fields
                        .get("firmware")?
                        .get("modelNumber")?
                        .as_str()
                })
                .flatten()
                .map(str::to_owned),
        }
    }
}
