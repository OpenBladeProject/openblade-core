//! The shared Synapse default Fn layer of managed `WindowsReactiveKeyboardSource`:
//! the pure decisions, without the hook, Raw Input or Configuration Manager
//! calls that feed them. See docs/synapse-default-fn-layer.md and
//! docs/blade18-fn-decoder.md for the pinned vendor sources.
//!
//! - [`catalog`]: managed `SynapseDefaultFnLayerCatalog`, the exact-model
//!   profiles and their USB identity.
//! - [`fn_source`]: managed `SynapseFnLayerInputState`, the Fn snapshot bound
//!   to the first report-4 collection of the verified model's keyboard.
//! - [`keyboard`]: managed `Blade18DefaultFnInputState` with the hook and Raw
//!   Input helpers of `WindowsReactiveKeyboardSource` that gate it.
//! - [`topology`]: managed `HasExclusiveBlade18Keyboard` and
//!   `PlatformKeyboardDevice`'s path and ancestry rules.

pub mod catalog;
pub mod fn_source;
pub mod health;
pub mod keyboard;
pub mod topology;

use crate::function_row;

/// Managed `Blade18DefaultFnAction`, in managed order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    VolumeMute,
    VolumeDown,
    VolumeUp,
    Project,
    PreviousTrack,
    PlayPause,
    NextTrack,
    DisplayBrightnessDown,
    DisplayBrightnessUp,
    KeyboardBrightnessDown,
    KeyboardBrightnessUp,
    PrintScreen,
    PageUp,
    Home,
    PageDown,
    End,
    Insert,
    Performance,
    RefreshRate,
    Touchpad,
}

/// The number of [`Action`]s, one per mapped key.
pub const ACTION_COUNT: usize = 20;

/// Managed `Blade18FnShortcut`: the actions that run once, on release.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shortcut {
    Performance,
    RefreshRate,
    Touchpad,
}

/// One physical key: its scan code and `LLKHF_EXTENDED` (`RI_KEY_E0`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Key {
    pub scan_code: u16,
    pub extended: bool,
}

impl Key {
    #[must_use]
    pub const fn new(scan_code: u16, extended: bool) -> Self {
        Self {
            scan_code,
            extended,
        }
    }

    /// Managed `Blade18DefaultFnInputState.TryMap`: P, R, T, F1-F12 and the
    /// extended arrows and Delete.
    #[must_use]
    pub const fn action(self) -> Option<Action> {
        Some(match (self.scan_code, self.extended) {
            (0x19, false) => Action::Performance,
            (0x13, false) => Action::RefreshRate,
            (0x14, false) => Action::Touchpad,
            (0x3B, false) => Action::VolumeMute,
            (0x3C, false) => Action::VolumeDown,
            (0x3D, false) => Action::VolumeUp,
            (0x3E, false) => Action::Project,
            (0x3F, false) => Action::PreviousTrack,
            (0x40, false) => Action::PlayPause,
            (0x41, false) => Action::NextTrack,
            (0x42, false) => Action::DisplayBrightnessDown,
            (0x43, false) => Action::DisplayBrightnessUp,
            (0x44, false) => Action::KeyboardBrightnessDown,
            (0x57, false) => Action::KeyboardBrightnessUp,
            (0x58, false) => Action::PrintScreen,
            (0x48, true) => Action::PageUp,
            (0x4B, true) => Action::Home,
            (0x50, true) => Action::PageDown,
            (0x4D, true) => Action::End,
            (0x53, true) => Action::Insert,
            _ => return None,
        })
    }
}

/// Managed's F-row test (`AllowsBlade18DefaultFunctionRow`,
/// `HasActiveFunctionRowKeys`): F1-F10, F11 and F12 by scan code alone.
#[must_use]
pub const fn is_function_row_scan(scan_code: u16) -> bool {
    matches!(scan_code, 0x3B..=0x44 | 0x57 | 0x58)
}

impl Action {
    /// Managed `IsRepeatable`: volume, brightness and navigation repeat while
    /// held. Every other action runs once.
    #[must_use]
    pub const fn repeats(self) -> bool {
        matches!(
            self,
            Self::VolumeDown
                | Self::VolumeUp
                | Self::DisplayBrightnessDown
                | Self::DisplayBrightnessUp
                | Self::KeyboardBrightnessDown
                | Self::KeyboardBrightnessUp
                | Self::PageUp
                | Self::Home
                | Self::PageDown
                | Self::End
                | Self::Insert
        )
    }

    /// Managed `TryGetBlade18FnShortcut`.
    #[must_use]
    pub const fn shortcut(self) -> Option<Shortcut> {
        match self {
            Self::Performance => Some(Shortcut::Performance),
            Self::RefreshRate => Some(Shortcut::RefreshRate),
            Self::Touchpad => Some(Shortcut::Touchpad),
            _ => None,
        }
    }

    /// The assignment group a product must define for this action
    /// (`ProfileAssigns`).
    #[must_use]
    pub const fn group(self) -> catalog::Shortcuts {
        use catalog::Shortcuts;
        match self {
            Self::Performance => Shortcuts::PERFORMANCE,
            Self::RefreshRate => Shortcuts::REFRESH_RATE,
            Self::Touchpad => Shortcuts::TOUCHPAD,
            Self::PageUp | Self::Home | Self::PageDown | Self::End => Shortcuts::NAVIGATION,
            Self::Insert => Shortcuts::INSERT,
            _ => Shortcuts::FUNCTION_ROW,
        }
    }

    /// The function-row executor's action for an F-row key (managed
    /// `PublishBlade18Input` maps them one to one).
    #[must_use]
    pub const fn function_row(self) -> Option<function_row::Action> {
        use function_row::Action as Row;
        Some(match self {
            Self::VolumeMute => Row::VolumeMute,
            Self::VolumeDown => Row::VolumeDown,
            Self::VolumeUp => Row::VolumeUp,
            Self::Project => Row::Project,
            Self::PreviousTrack => Row::PreviousTrack,
            Self::PlayPause => Row::PlayPause,
            Self::NextTrack => Row::NextTrack,
            Self::DisplayBrightnessDown => Row::DisplayBrightnessDown,
            Self::DisplayBrightnessUp => Row::DisplayBrightnessUp,
            Self::KeyboardBrightnessDown => Row::KeyboardBrightnessDown,
            Self::KeyboardBrightnessUp => Row::KeyboardBrightnessUp,
            Self::PrintScreen => Row::PrintScreen,
            _ => return None,
        })
    }

    /// The slot of this action in a fixed per-key table.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

impl Shortcut {
    /// Managed `Blade18FnActionExecutor.ToLayerShortcut`.
    #[must_use]
    pub const fn group(self) -> catalog::Shortcuts {
        match self {
            Self::Performance => catalog::Shortcuts::PERFORMANCE,
            Self::RefreshRate => catalog::Shortcuts::REFRESH_RATE,
            Self::Touchpad => catalog::Shortcuts::TOUCHPAD,
        }
    }
}

/// Managed `Blade18DefaultFnInputState.ProfileAssigns`: true when the exact
/// model's Synapse defaults assign this key, or when the key has no default
/// layer action at all. Without a profile nothing is assigned.
#[must_use]
pub fn profile_assigns(profile: Option<&catalog::Profile>, key: Key) -> bool {
    let Some(profile) = profile else {
        return false;
    };
    key.action()
        .is_none_or(|action| profile.allows(action.group()))
}

/// Managed `AllowsBlade18DefaultFunctionRow`: the layer takes F-row keys only
/// while the user selected the Windows-hook backend; other keys always.
#[must_use]
pub const fn allows_function_row(scan_code: u16, windows_hook_backend: bool) -> bool {
    !is_function_row_scan(scan_code) || windows_hook_backend
}

/// Managed `TryCreatePassThroughFnShortcut`: Fn+P, Fn+R and Fn+T act from a
/// Raw Input packet of the verified keyboard when the hook let the key
/// through, if the profile assigns them, the layer is admitted and Fn is held.
#[must_use]
pub fn pass_through_shortcut(
    action: Action,
    profile: Option<&catalog::Profile>,
    admitted: bool,
    function_held: bool,
) -> Option<Shortcut> {
    let shortcut = action.shortcut()?;
    (admitted && function_held && profile.is_some_and(|profile| profile.allows(shortcut.group())))
        .then_some(shortcut)
}

#[cfg(test)]
mod tests;
