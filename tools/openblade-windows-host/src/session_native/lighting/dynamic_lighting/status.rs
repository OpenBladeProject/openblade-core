//! What the role reads from a connected status: managed
//! `LampArraySessionEligibility.FromStatus` and the published advisory.
use openblade_domain::dynamic_lighting::{Advisory, LampArray, UNKNOWN, find};

use crate::service_status::DynamicLightingFields;

/// Managed `SessionControlAccess.Active`.
const ACTIVE: i32 = 0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Status {
    /// The listed model of the verified laptop, while this session controls
    /// it. The Service records reports from that session alone.
    pub(super) eligible: Option<&'static LampArray>,
    /// The advisory the Service publishes; `None` is Unknown, which an absent
    /// member decodes as.
    pub(super) published: Option<Advisory>,
}

/// `None` for an advisory managed does not define, whose status managed's
/// codec refuses whole.
pub(super) fn decode(fields: &DynamicLightingFields<'_>) -> Option<Status> {
    let published = match fields.advisory {
        None => None,
        Some(value) => match value.as_i64()? {
            unknown if unknown == i64::from(UNKNOWN) => None,
            defined => Some(Advisory::from_wire(defined)?),
        },
    };
    Some(Status {
        eligible: (fields.control_access == ACTIVE)
            .then(|| find(fields.model_number))
            .flatten(),
        published,
    })
}
