//! What the special keys read from a connected status: managed
//! `ServiceReactiveLightingLoop` classifies the verified model and admits a
//! slot only while the device is verified, `specialKeyBindingsAccess` is
//! ReadWrite and `writableSpecialKeySlots` holds the slot.
//!
//! A native Service built with `service-special-key-bindings-v1` publishes
//! both while its Driver mode is confirmed, and `null` and `0` otherwise. An
//! unconfirmed status admits no slot and every key passes through, which is
//! the managed rule's own answer for that status.
use openblade_domain::{function_row::Device, special_keys::Slot};
use serde_json::Value;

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

/// The admission a status gives, or `None`.
pub(super) fn decode(fields: &SpecialKeyFields<'_>) -> Option<Admission> {
    let device = match fields.model_number? {
        "RZ09-0581" => Device::Rz09_0581,
        "RZ09-0528" => Device::Rz09_0528,
        _ => return None,
    };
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
