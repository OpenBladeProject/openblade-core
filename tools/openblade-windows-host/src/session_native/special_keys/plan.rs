//! What a bound key does: managed `SpecialKeyActionExecutor.ExecuteAsync`'s
//! choice of effect, before any effect runs. `effects` runs the ones that need
//! the user's desktop, and the role sends the ones that are Service requests.
use openblade_domain::special_keys::{ActionKind, Slot};
use openblade_platform_windows::key_input::MouseAction;

use super::bindings::Action;

/// The effect one press selects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Plan<'a> {
    /// Managed does nothing: Disabled, and a Default slot with no default.
    Nothing,
    CyclePowerMode,
    ToggleGamingMode,
    CycleLightingEffect,
    ToggleMicrophone,
    /// `SendKeyboardShortcut` of this text.
    Shortcut(&'a str),
    Text(&'a str),
    Mouse(MouseAction),
    /// `SendMediaAction`: a tap of this virtual key.
    Media(u16),
    /// `Launch(target, requireWebAddress: false)`.
    Application(&'a str),
    /// `Launch(target, requireWebAddress: true)`.
    Website(&'a str),
    /// Managed's `RequireValue` throws: the action needs a value and has none.
    ValueRequired,
}

/// Managed `ExecuteAsync(slot)` for the slot's normalized action.
pub(super) fn plan<'a>(slot: Slot, action: &'a Action) -> Plan<'a> {
    use MouseAction as Mouse;
    let with_value = |plan: fn(&'a str) -> Plan<'a>| match action.value.as_deref() {
        Some(value) => plan(value),
        None => Plan::ValueRequired,
    };
    match action.kind {
        ActionKind::Default => default_plan(slot),
        ActionKind::Disabled => Plan::Nothing,
        ActionKind::KeyboardShortcut => with_value(Plan::Shortcut),
        ActionKind::MouseLeftClick => Plan::Mouse(Mouse::LeftClick),
        ActionKind::MouseRightClick => Plan::Mouse(Mouse::RightClick),
        ActionKind::MouseMiddleClick => Plan::Mouse(Mouse::MiddleClick),
        ActionKind::MouseBack => Plan::Mouse(Mouse::Back),
        ActionKind::MouseForward => Plan::Mouse(Mouse::Forward),
        ActionKind::MouseDoubleClick => Plan::Mouse(Mouse::DoubleClick),
        ActionKind::MouseScrollUp => Plan::Mouse(Mouse::ScrollUp),
        ActionKind::MouseScrollDown => Plan::Mouse(Mouse::ScrollDown),
        ActionKind::MediaPreviousTrack => Plan::Media(0xB1),
        ActionKind::MediaPlayPause => Plan::Media(0xB3),
        ActionKind::MediaNextTrack => Plan::Media(0xB0),
        ActionKind::VolumeMute => Plan::Media(0xAD),
        ActionKind::VolumeDown => Plan::Media(0xAE),
        ActionKind::VolumeUp => Plan::Media(0xAF),
        ActionKind::MicrophoneMute => Plan::ToggleMicrophone,
        ActionKind::LaunchApplication => with_value(Plan::Application),
        ActionKind::OpenWebsite => with_value(Plan::Website),
        ActionKind::TypeText => with_value(Plan::Text),
        ActionKind::CyclePowerMode => Plan::CyclePowerMode,
        ActionKind::ToggleGamingMode => Plan::ToggleGamingMode,
        ActionKind::CycleLightingEffect => Plan::CycleLightingEffect,
    }
}

/// Managed `ExecuteDefaultAsync`: M3 is Gaming mode, M4 the power mode and M5
/// the microphone.
pub(super) fn default_plan(slot: Slot) -> Plan<'static> {
    match slot {
        Slot::M3 => Plan::ToggleGamingMode,
        Slot::M4 => Plan::CyclePowerMode,
        Slot::M5 => Plan::ToggleMicrophone,
        Slot::M1 | Slot::M2 => Plan::Nothing,
    }
}

#[cfg(test)]
mod tests;
