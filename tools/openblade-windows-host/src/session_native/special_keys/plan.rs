//! What a bound key does: managed `SpecialKeyActionExecutor.ExecuteAsync`'s
//! choice of effect, before any effect runs.
//!
//! This stage serves the actions that are Service requests the native
//! Service already answers: cycling the power mode (`cyclePerformanceShortcut`)
//! and toggling Gaming mode (`applyOneShotLaptopControl`). Every action that
//! needs the user's desktop (typed keys, mouse, media, launching, the
//! microphone) or a lighting composition the Agent does not build is an
//! `Unserved` gap: it fails, as a managed effect that throws does, with a
//! fixed notice and no effect.
use openblade_domain::special_keys::{ActionKind, Slot};

use super::bindings::Action;

/// The effect one press selects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Plan {
    /// Managed does nothing: Disabled, and a Default slot with no default.
    Nothing,
    CyclePowerMode,
    ToggleGamingMode,
    /// Managed's `RequireValue` throws: the action needs a value and has none.
    ValueRequired,
    /// Managed runs this effect; the native Agent does not yet.
    Unserved(ActionKind),
}

/// Managed `ExecuteAsync(slot)` for the slot's normalized action.
pub(super) fn plan(slot: Slot, action: &Action) -> Plan {
    match action.kind {
        ActionKind::Default => default_plan(slot),
        ActionKind::Disabled => Plan::Nothing,
        ActionKind::CyclePowerMode => Plan::CyclePowerMode,
        ActionKind::ToggleGamingMode => Plan::ToggleGamingMode,
        kind if kind.requires_value() && action.value.is_none() => Plan::ValueRequired,
        kind => Plan::Unserved(kind),
    }
}

/// Managed `ExecuteDefaultAsync`: M3 is Gaming mode, M4 the power mode and M5
/// the microphone.
pub(super) fn default_plan(slot: Slot) -> Plan {
    match slot {
        Slot::M3 => Plan::ToggleGamingMode,
        Slot::M4 => Plan::CyclePowerMode,
        Slot::M5 => Plan::Unserved(ActionKind::MicrophoneMute),
        Slot::M1 | Slot::M2 => Plan::Nothing,
    }
}

#[cfg(test)]
mod tests;
