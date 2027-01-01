//! The status members of the Windows Dynamic Lighting advisory: what the
//! Agent's observation role reads, and the advisory the Service publishes
//! (managed `ServiceStatusSnapshot.WindowsDynamicLightingAdvisory`).
use super::Snapshot;
use serde_json::Value;

const ADVISORY: &str = "windowsDynamicLightingAdvisory";

/// `Snapshot::dynamic_lighting`.
#[cfg(feature = "agent-dynamic-lighting-v1")]
pub(crate) struct DynamicLightingFields<'a> {
    pub(crate) control_access: i32,
    /// The verified laptop's model number; `None` while it is unverified.
    pub(crate) model_number: Option<&'a str>,
    pub(crate) advisory: Option<&'a Value>,
}

impl Snapshot {
    #[cfg(feature = "agent-dynamic-lighting-v1")]
    pub(crate) fn dynamic_lighting(&self) -> DynamicLightingFields<'_> {
        DynamicLightingFields {
            control_access: self.control_access,
            model_number: self.verified_model_number(),
            advisory: self.feature_fields.get(ADVISORY),
        }
    }

    /// The published advisory's wire value.
    #[cfg(feature = "service-dynamic-lighting-v1")]
    pub(crate) fn dynamic_lighting_advisory(&self) -> Option<&Value> {
        self.feature_fields.get(ADVISORY)
    }

    /// The advisory the current observation gives this status, Unknown
    /// without one. It is a public fact that every view carries, as managed's
    /// is.
    #[cfg(feature = "service-dynamic-lighting-v1")]
    pub(crate) fn with_dynamic_lighting_advisory(
        mut self,
        advisory: Option<openblade_domain::dynamic_lighting::Advisory>,
    ) -> Self {
        let wire = advisory.map_or(openblade_domain::dynamic_lighting::UNKNOWN, |advisory| {
            advisory.wire()
        });
        self.feature_fields
            .insert(ADVISORY.into(), Value::from(wire));
        self
    }
}
