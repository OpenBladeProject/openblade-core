//! The Razer-driver owner's selection (managed
//! `RazerKeyboardDriverPreferenceSource` over `SpecialKeyBindingSource`):
//! the union of SnapTap and the function row whose backend is the Razer
//! driver, read through the shared preference read (`ui_preferences`,
//! `Read::Input`).
//!
//! - SnapTap joins the union while it is enabled with the RazerDriver
//!   backend, the function row while its backend is RazerDriver.
//! - A missing file, or one without the members, is the `UiInputPreferences`
//!   default: SnapTap disabled on RazerDriver, the function row on
//!   WindowsHook. Unknown selects neither backend.
//! - A failed read keeps the last selection; before the first successful
//!   read the defaults stand, as managed starts with them.
use std::path::PathBuf;

use crate::session_native::{
    driver_journal::Features,
    ui_preferences::{
        Json, KeyboardBackend, PolledPreference, Read, Unreadable, bind, keyboard_backend,
    },
};

const SNAP_TAP_ENABLED: &str = "snapTapEnabled";
const SNAP_TAP_BACKEND: &str = "snapTapBackend";
const FUNCTION_ROW_BACKEND: &str = "functionRowBackend";

/// The three preferences the union is selected from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Selection {
    pub(crate) snap_tap_enabled: bool,
    pub(crate) snap_tap_backend: Option<KeyboardBackend>,
    pub(crate) function_row_backend: Option<KeyboardBackend>,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            snap_tap_enabled: false,
            snap_tap_backend: Some(KeyboardBackend::RazerDriver),
            function_row_backend: Some(KeyboardBackend::WindowsHook),
        }
    }
}

impl Selection {
    /// Managed `RequestedFeatures`.
    pub(crate) fn features(self) -> Features {
        select(
            self.snap_tap_enabled,
            self.snap_tap_backend,
            self.function_row_backend,
        )
    }

    /// The features the owner publishes its idle Off for (Program's
    /// `canPublishIdleStatus`): the backends alone, as if SnapTap were
    /// enabled, so Off belongs to the selected backend.
    pub(crate) fn idle_features(self) -> Features {
        select(true, self.snap_tap_backend, self.function_row_backend)
    }
}

/// Managed `RazerKeyboardDriverPreferenceSource.SelectFeatures`.
pub(crate) fn select(
    snap_tap_enabled: bool,
    snap_tap_backend: Option<KeyboardBackend>,
    function_row_backend: Option<KeyboardBackend>,
) -> Features {
    let snap_tap = snap_tap_enabled && snap_tap_backend == Some(KeyboardBackend::RazerDriver);
    let function_row = function_row_backend == Some(KeyboardBackend::RazerDriver);
    Features(
        if snap_tap { Features::SNAP_TAP.0 } else { 0 }
            | if function_row {
                Features::FUNCTION_ROW.0
            } else {
                0
            },
    )
}

/// The selection a preference file holds.
pub(crate) fn parse(content: Option<&[u8]>) -> Result<Selection, Unreadable> {
    let preferences = bind(content, Read::Input)?;
    Ok(Selection {
        // The bind admits only a boolean here.
        snap_tap_enabled: matches!(preferences.member(SNAP_TAP_ENABLED), Some(Json::Bool(true))),
        snap_tap_backend: keyboard_backend(
            &preferences,
            SNAP_TAP_BACKEND,
            KeyboardBackend::RazerDriver,
        )?,
        function_row_backend: keyboard_backend(
            &preferences,
            FUNCTION_ROW_BACKEND,
            KeyboardBackend::WindowsHook,
        )?,
    })
}

/// The polled preference file.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn polled(path: PathBuf) -> PolledPreference<Selection> {
    PolledPreference::new(path, Selection::default(), parse, Box::new(|| {}))
}
