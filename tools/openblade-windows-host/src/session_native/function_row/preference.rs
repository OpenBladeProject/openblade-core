//! The per-user function-row backend (managed `SpecialKeyBindingSource`
//! reading `UiPreferenceStore.LoadInputPreferencesAsync`), read through the
//! shared preference read (`ui_preferences`, `Read::Input`).
//!
//! Matching managed:
//! - A missing file is the `UiInputPreferences` default, WindowsHook, and so is
//!   a file without the member.
//! - Every input member must bind, or the read fails; members match ignoring
//!   ordinal case, and of repeated members the last one stands.
//! - `KeyboardInputBackendJsonConverter` (`ui_preferences::keyboard_backend`).
//!   The managed parity vectors' `preference` rows pin it.
//! - A failed read keeps the last value read.
//!
//! Deliberate differences:
//! - Before the first successful read the backend is unknown, so no hook is
//!   installed. Managed starts at WindowsHook and keeps it through a failure.
//! - The file is polled every second by its length and write time. Managed
//!   uses a directory watcher with the same one-second fallback.
use std::{path::PathBuf, time::Instant};

use openblade_domain::function_row::Backend;
use openblade_platform_windows::agent_diagnostics::{Event, FunctionRowNotice};

use crate::session_native::ui_preferences::{
    KeyboardBackend, PolledPreference, Read, bind, keyboard_backend,
};

const MEMBER: &str = "functionRowBackend";

pub(in crate::session_native) use crate::session_native::ui_preferences::Unreadable;

/// The backend a preference file selects. `None` is managed's Unknown.
pub(crate) fn parse(content: Option<&[u8]>) -> Result<Option<Backend>, Unreadable> {
    let preferences = bind(content, Read::Input)?;
    let backend = keyboard_backend(&preferences, MEMBER, KeyboardBackend::WindowsHook)?;
    Ok(backend.map(|backend| match backend {
        KeyboardBackend::WindowsHook => Backend::WindowsHook,
        KeyboardBackend::RazerDriver => Backend::RazerDriver,
    }))
}

/// The supervisor's view of the preference.
pub(crate) trait Preference {
    fn poll(&mut self, now: Instant) -> Option<Backend>;
}

pub(crate) struct FilePreference(PolledPreference<Option<Backend>>);

impl FilePreference {
    pub(crate) fn new(path: PathBuf, record: fn(Event)) -> Self {
        Self(PolledPreference::new(
            path,
            None,
            parse,
            Box::new(move || record(Event::FunctionRow(FunctionRowNotice::PreferencesUnreadable))),
        ))
    }
}

impl Preference for FilePreference {
    fn poll(&mut self, now: Instant) -> Option<Backend> {
        self.0.poll(now)
    }
}
