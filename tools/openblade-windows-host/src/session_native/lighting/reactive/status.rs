//! What the key-triggered role reads from a connected status: managed
//! `ServiceReactiveLightingLoop` enables input only while the verified device
//! publishes Reactive or Ripple ownership, and classifies the input device
//! from the verified model number.
//!
//! The model decides the key map, and the role names no model: the domain's
//! `KeyboardModel::served` is the one list of the models the native Service
//! serves, so a laptop the Service has not admitted selects nothing and its
//! keys are never observed.
use openblade_domain::{lighting_policy::Ownership, reactive_key_map::KeyboardModel};
use serde_json::Value;

use crate::service_status::LightingReactiveFields;

/// The keyboard whose key presses to light, or `None` while input is off.
pub(super) fn decode(fields: &LightingReactiveFields<'_>) -> Option<KeyboardModel> {
    let ownership = fields
        .ownership
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .and_then(Ownership::from_wire)?;
    if !ownership.key_triggered() {
        return None;
    }
    KeyboardModel::served(fields.model_number?)
}
