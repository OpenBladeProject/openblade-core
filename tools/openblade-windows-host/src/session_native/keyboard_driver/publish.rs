//! The Razer-driver helper's and worker's status writer (managed
//! `SnapTapStatusPublisher` for the RazerDriver backend with
//! `KeyboardDriverStatusStore`): the shared one-slot writer thread
//! (`snap_tap::publisher`) over the joint, SnapTap and function-row files.
//!
//! - `configure` is managed `ConfigureScope`: which files a write reaches.
//! - Statuses carry the admitted model once `set_profile` names it, and the
//!   function-row file is projected with the function key's knowledge as it
//!   stands at the write (managed reads `FunctionKeyKnown` there).
//! - A model without the function row gets the row's own `UnsupportedModel`
//!   at once, as managed `AdmitFeatures` writes it; a failed write there
//!   marks the publisher failed (managed's exception fails the run).
use std::{
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering::SeqCst},
    },
    time::Duration,
};

use openblade_platform_windows::snap_tap::profile::Profile;

use super::worker::Publish;
use crate::session_native::{
    driver_journal::Features,
    snap_tap::{
        publisher::{FINISH, Publisher},
        status::{Driver, DriverStatusFiles, Failure, State, Status},
    },
    time::{self, Ticks},
};

pub(crate) struct DriverPublish {
    publisher: Publisher,
    files: Arc<DriverStatusFiles>,
    scope: Arc<AtomicI32>,
    known: Arc<AtomicBool>,
    clock: fn() -> Ticks,
    row_failed: bool,
}

fn driver(profile: &'static Profile) -> Driver {
    Driver {
        model: Some(profile.product_name),
        experimental: !profile.physically_validated,
    }
}

impl DriverPublish {
    /// A writer for session `session`'s files in `directory`.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn start(directory: &Path, session: u32) -> io::Result<Self> {
        Self::with_clock(directory, session, time::now)
    }

    pub(crate) fn with_clock(
        directory: &Path,
        session: u32,
        clock: fn() -> Ticks,
    ) -> io::Result<Self> {
        let files = Arc::new(DriverStatusFiles::new(directory, session));
        // Managed's scope starts at SnapTap.
        let scope = Arc::new(AtomicI32::new(Features::SNAP_TAP.0));
        let known = Arc::new(AtomicBool::new(false));
        let (writer, scoped, knows) = (Arc::clone(&files), Arc::clone(&scope), Arc::clone(&known));
        let publisher = Publisher::start(
            Box::new(move |status: &Status| {
                writer.write(status, Features(scoped.load(SeqCst)), knows.load(SeqCst))
            }),
            std::process::id(),
            clock,
        )?;
        Ok(Self {
            publisher,
            files,
            scope,
            known,
            clock,
            row_failed: false,
        })
    }

    /// Managed `Dispose`: the last write within two seconds. True when every
    /// write succeeded.
    pub(crate) fn finish(self) -> bool {
        self.finish_within(FINISH)
    }

    pub(crate) fn finish_within(self, wait: Duration) -> bool {
        let row_failed = self.row_failed;
        !self.publisher.finish(wait).failed && !row_failed
    }
}

impl Publish for DriverPublish {
    fn configure(&mut self, features: Features) {
        self.scope.store(features.0, SeqCst);
    }

    fn set_profile(&mut self, profile: &'static Profile) {
        self.publisher.set_driver(driver(profile));
    }

    fn function_row_unsupported(&mut self, profile: &'static Profile) {
        let status = Status {
            state: State::UnsupportedModel,
            updated_at: (self.clock)(),
            process_id: std::process::id(),
            failure: Some(Failure::new(
                "FunctionRowDriver",
                "Admission",
                "Model",
                "UnsupportedModel",
                false,
            )),
            driver: Some(Driver {
                experimental: true,
                ..driver(profile)
            }),
        };
        self.row_failed |= self.files.write_function_row(&status).is_err();
    }

    fn set_function_key_known(&mut self, known: bool) {
        self.known.store(known, SeqCst);
        self.publisher.set_function_key_known(known);
    }

    fn publish(&mut self, state: State, failure: Option<Failure>) {
        self.publisher.publish(state, failure);
    }

    fn failed(&self) -> bool {
        self.publisher.failed() || self.row_failed
    }
}

#[cfg(test)]
mod tests;
