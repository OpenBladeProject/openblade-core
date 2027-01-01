//! The per-user SnapTap selection (managed `SpecialKeyBindingSource`'s
//! `SnapTapEnabled` and `SnapTapBackend`, reading
//! `LoadInputPreferencesAsync`), through the shared preference read
//! (`ui_preferences`, `Read::Input`).
//!
//! - A missing file, or a file without the members, is the
//!   `UiInputPreferences` default: disabled, RazerDriver.
//! - `snapTapBackend` binds through `KeyboardInputBackendJsonConverter`;
//!   Unknown selects no backend.
//! - A failed read keeps the last selection; before the first successful read
//!   the defaults stand, as managed starts with them.
//!
//! The Windows hook runs only while SnapTap is enabled with the WindowsHook
//! backend (managed `WindowsSnapTapPreferenceSource`).
use std::path::PathBuf;

use crate::session_native::ui_preferences::{
    Json, KeyboardBackend, PolledPreference, Read, Unreadable, bind, keyboard_backend,
};

const ENABLED: &str = "snapTapEnabled";
const BACKEND: &str = "snapTapBackend";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Selection {
    pub(super) enabled: bool,
    pub(super) backend: Option<KeyboardBackend>,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            enabled: false,
            backend: Some(KeyboardBackend::RazerDriver),
        }
    }
}

impl Selection {
    /// Managed `WindowsSnapTapPreferenceSource.SnapTapEnabled`.
    pub(super) fn windows_hook(self) -> bool {
        self.enabled && self.windows_backend()
    }

    /// The selected backend is the Windows hook, enabled or not: only then
    /// may this role publish its idle status (managed `canPublishIdleStatus`).
    pub(super) fn windows_backend(self) -> bool {
        self.backend == Some(KeyboardBackend::WindowsHook)
    }
}

/// The selection a preference file holds.
pub(super) fn parse(content: Option<&[u8]>) -> Result<Selection, Unreadable> {
    let preferences = bind(content, Read::Input)?;
    Ok(Selection {
        // The bind admits only a boolean here.
        enabled: matches!(preferences.member(ENABLED), Some(Json::Bool(true))),
        backend: keyboard_backend(&preferences, BACKEND, KeyboardBackend::RazerDriver)?,
    })
}

/// The polled preference file.
pub(super) fn polled(path: PathBuf) -> PolledPreference<Selection> {
    PolledPreference::new(path, Selection::default(), parse, Box::new(|| {}))
}
