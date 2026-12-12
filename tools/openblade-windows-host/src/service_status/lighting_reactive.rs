//! The status members the Agent's key-triggered lighting role reads (managed
//! `ServiceReactiveLightingLoop`), borrowed as the Service published them.
//! The role decodes them; nothing else reads them through this view.
use super::{Snapshot, lighting_ops::OWNERSHIP_MEMBER};
use serde_json::Value;

/// `Snapshot::lighting_reactive`: borrowed raw status members.
pub(crate) struct LightingReactiveFields<'a> {
    /// The verified laptop's `firmware.modelNumber`, absent while the device
    /// is not verified.
    pub(crate) model_number: Option<&'a str>,
    /// Managed `LightingRendererOwnership`, as published.
    pub(crate) ownership: Option<&'a Value>,
}

impl Snapshot {
    pub(crate) fn lighting_reactive(&self) -> LightingReactiveFields<'_> {
        LightingReactiveFields {
            model_number: self.verified_model_number(),
            ownership: self.feature_fields.get(OWNERSHIP_MEMBER),
        }
    }
}
