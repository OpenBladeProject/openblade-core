//! What the special keys read from a connected status: managed
//! `ServiceReactiveLightingLoop` classifies the verified model and admits a
//! slot only while the device is verified, `specialKeyBindingsAccess` is
//! ReadWrite and `writableSpecialKeySlots` holds the slot.
//!
//! A native Service built with `service-special-key-bindings-v1` publishes
//! both while its Driver mode is confirmed, and `null` and `0` otherwise. An
//! unconfirmed status admits no slot and every key passes through, which is
//! the managed rule's own answer for that status.
use std::io;

use openblade_domain::{
    function_row::Device,
    profile_set::{LightingEffect, decode as profile, json},
    special_keys::Slot,
};
use serde_json::Value;

use super::lighting::Lighting;
use crate::service_status::SpecialKeyFields;

/// Managed `DeviceFeatureAccess.ReadWrite`.
const READ_WRITE: i64 = 2;
/// `SpecialKeySlotSet.All`.
const ALL_SLOTS: i64 = 0b1_1111;

/// The exact model whose keys are read and the slots the Service lets the
/// Agent bind. `None` is no admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Admission {
    pub(crate) device: Device,
    /// A `SpecialKeySlotSet`.
    pub(crate) slots: u8,
}

impl Admission {
    pub(crate) fn admits(self, slot: Slot) -> bool {
        self.slots & slot.flag() != 0
    }
}

/// The exact verified model, when its keys are read at all.
fn device(fields: &SpecialKeyFields<'_>) -> Option<Device> {
    match fields.model_number? {
        "RZ09-0581" => Some(Device::Rz09_0581),
        "RZ09-0528" => Some(Device::Rz09_0528),
        _ => None,
    }
}

/// Whether the keyboard's own Game mode and microphone keys, the ones pressed
/// without Fn, run their defaults. Managed decodes them on the RZ09-0581 alone
/// (`Rz09_0581DefaultLaptopKeyRawHidInput`) and asks neither the special-key
/// access nor the bindings.
pub(super) fn laptop_keys(fields: &SpecialKeyFields<'_>) -> bool {
    device(fields) == Some(Device::Rz09_0581)
}

/// The admission a status gives, or `None`.
pub(super) fn decode(fields: &SpecialKeyFields<'_>) -> Option<Admission> {
    let device = device(fields)?;
    if fields.access.and_then(Value::as_i64) != Some(READ_WRITE) {
        return None;
    }
    let slots = fields.writable_slots.and_then(Value::as_i64)? & ALL_SLOTS;
    (slots != 0).then_some(Admission {
        device,
        slots: slots as u8,
    })
}

/// Managed `status.GamingModeEnabled`: `None` while the laptop does not report it.
pub(super) fn gaming_mode(fields: &SpecialKeyFields<'_>) -> Option<bool> {
    fields.gaming_mode_enabled.and_then(Value::as_bool)
}

/// What cycling the lighting effect needs. A status whose lighting cannot be
/// read is an error, as managed's client refuses it whole.
pub(super) fn lighting(fields: &SpecialKeyFields<'_>) -> io::Result<Lighting> {
    let unreadable = || io::Error::new(io::ErrorKind::InvalidData, "unreadable status lighting");
    let effects = match fields.lighting_effects {
        None | Some(Value::Null) => Vec::new(),
        Some(effects) => effects
            .as_array()
            .ok_or_else(unreadable)?
            .iter()
            .map(|effect| {
                effect
                    .as_i64()
                    .and_then(|effect| i32::try_from(effect).ok())
                    .map(LightingEffect)
                    .ok_or_else(unreadable)
            })
            .collect::<io::Result<_>>()?,
    };
    // The record writes its parameters' `kind` first, where the reader needs it.
    let current = json::parse(&serde_json::to_vec(fields.lighting)?)
        .map_err(|_| unreadable())
        .and_then(|current| profile::lighting(&current).map_err(|_| unreadable()))?;
    Ok(Lighting { effects, current })
}
