//! The lighting power policy managed's loop reads from each connected status:
//! `Profiles.LightingPowerPolicyFor` the active power source, or for
//! `ExternalUnknown` when the source was only retained.
//!
//! A source with no saved policy, and `ExternalUnknown`, are managed's
//! `Disabled`. A policy the managed profile codec refuses makes the whole
//! status unreadable (`None`), as a refused status never reaches the loop.
use openblade_domain::profile_set::{decode, json};
use serde_json::Value;

use super::policy::Policy;
use crate::service_status::LightingIdleFields;

/// Managed `DeviceObservationReason.RetainedPowerSource`.
const RETAINED_POWER_SOURCE: i64 = 3;
/// Managed `PowerSource.ExternalUnknown`.
const EXTERNAL_UNKNOWN: usize = 3;

pub(super) fn decode(fields: LightingIdleFields<'_>) -> Option<Policy> {
    // An absent reason is managed's default; a present one must be defined.
    let reason = match fields.observation_reason {
        None => 0,
        Some(value) => value.as_i64().filter(|reason| (0..=3).contains(reason))?,
    };
    let source = if reason == RETAINED_POWER_SOURCE {
        EXTERNAL_UNKNOWN
    } else {
        usize::try_from(fields.active_power_source).ok()?
    };
    match fields.policies.get(source).copied().flatten() {
        None | Some(Value::Null) => Some(Policy::default()),
        Some(value) => policy(value),
    }
}

fn policy(value: &Value) -> Option<Policy> {
    let bytes = serde_json::to_vec(value).ok()?;
    let parsed = json::parse(&bytes).ok()?;
    let decoded = decode::lighting_power_policy(&parsed).ok()?;
    Some(Policy {
        turn_off_when_display_turns_off: decoded.turn_off_when_display_turns_off,
        idle_timeout_minutes: match decoded.idle_timeout_minutes {
            None => None,
            Some(minutes) => Some(u8::try_from(minutes).ok()?),
        },
    })
}
