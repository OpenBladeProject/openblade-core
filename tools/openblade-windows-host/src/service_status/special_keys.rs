//! The status members the Agent's special-key role reads (managed
//! `ServiceReactiveLightingLoop` and `SpecialKeyActionExecutor`), borrowed as
//! the Service published them. The role decodes them; nothing else reads them
//! through this view.
use super::{Snapshot, record::FeatureRecord};
use serde_json::Value;

/// `Snapshot::special_keys`: borrowed raw status members.
pub(crate) struct SpecialKeyFields<'a> {
    /// The verified laptop's `firmware.modelNumber`, absent while the device
    /// is not verified.
    pub(crate) model_number: Option<&'a str>,
    /// `capabilities.specialKeyBindingsAccess`: a `DeviceFeatureAccess`.
    pub(crate) access: Option<&'a Value>,
    /// `capabilities.writableSpecialKeySlots`: a `SpecialKeySlotSet`.
    pub(crate) writable_slots: Option<&'a Value>,
    /// `gamingModeEnabled`.
    pub(crate) gaming_mode_enabled: Option<&'a Value>,
    /// `capabilities.lightingEffects`: a set of `LightingEffect`.
    pub(crate) lighting_effects: Option<&'a Value>,
    /// `desiredState.lighting.value`: managed `LightingSettings`.
    pub(crate) lighting: &'a FeatureRecord,
}

impl Snapshot {
    pub(crate) fn special_keys(&self) -> SpecialKeyFields<'_> {
        let capability = |name: &str| {
            self.capabilities
                .as_ref()
                .and_then(|capabilities| capabilities.get(name))
        };
        SpecialKeyFields {
            model_number: self.verified_model_number(),
            access: capability("specialKeyBindingsAccess"),
            writable_slots: capability("writableSpecialKeySlots"),
            gaming_mode_enabled: self.feature_fields.get("gamingModeEnabled"),
            lighting_effects: capability("lightingEffects"),
            lighting: &self.desired_state.lighting.value,
        }
    }
}
