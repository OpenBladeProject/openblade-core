//! The foreground executable alone, without the application reporter's policy:
//! managed `WindowsThxForegroundSource`, which THX audio automation follows.
//!
//! The same hook thread records foreground and desktop-switch notices, and a
//! caller can ask for the current foreground to be sampled again (managed
//! samples it after every default-output change). Each newest notice is
//! resolved once, by the same checks the reporter uses; a lookup that a newer
//! notice overtook publishes nothing, as managed drops an obsolete lookup.
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use super::super::{Desktop, native::Windows, resolve};
use super::{Callbacks, Notice, Registration, Result, Wake, Worker, native};

/// The production sampler.
pub type WindowsForegroundExecutables = ForegroundExecutables<Windows>;

/// Whether this process's session is the active local console session on
/// its default input desktop: the check every foreground sample starts with,
/// managed `WindowsThxForegroundSource.IsActiveInputSession`.
pub fn active_input_session() -> bool {
    Windows.active_local_session().is_some()
}

#[allow(private_bounds)]
pub struct ForegroundExecutables<A: Desktop> {
    api: A,
    pub(super) worker: Option<Worker>,
    cancellation: Arc<AtomicBool>,
    ready: bool,
    consumed: u64,
}

/// Asks the sampler to resolve the current foreground again. Cheap to clone;
/// callable from any thread without blocking.
#[derive(Clone)]
pub struct Resample(Callbacks);

impl Resample {
    pub fn request(&self) {
        self.0.record(Notice::SampleCurrent);
    }
}

impl WindowsForegroundExecutables {
    pub fn start(cancellation: Arc<AtomicBool>) -> Result<Self> {
        Self::spawn(Windows, cancellation, native::Hooks::register)
    }
}

#[allow(private_bounds)]
impl<A: Desktop> ForegroundExecutables<A> {
    pub(super) fn spawn<R: Registration>(
        api: A,
        cancellation: Arc<AtomicBool>,
        register: impl FnOnce(Callbacks, &AtomicBool) -> Result<R> + Send + 'static,
    ) -> Result<Self> {
        let worker = Worker::spawn(&cancellation, register)?;
        Ok(Self {
            api,
            worker: Some(worker),
            cancellation,
            ready: false,
            consumed: 0,
        })
    }

    fn running(&self) -> bool {
        !self.cancellation.load(Ordering::Acquire)
    }

    fn worker(&self) -> &Worker {
        self.worker.as_ref().expect("owned worker")
    }

    /// Wait for the hook thread. A failure requests cancellation and never
    /// joins a thread still inside a native registration call.
    pub fn wait_ready(&mut self, timeout: Duration) -> Result<()> {
        if self.ready && self.running() {
            return Ok(());
        }
        let cancellation = Arc::clone(&self.cancellation);
        match self
            .worker()
            .wait_started(timeout, || !cancellation.load(Ordering::Acquire))
        {
            Ok(()) => {
                self.ready = true;
                Ok(())
            }
            Err(error) => {
                self.stop();
                Err(error)
            }
        }
    }

    /// Call `wake` after every notice, resample request and when the hook
    /// thread ends. It runs on the hook callback: it must not block or use
    /// the OS.
    pub fn set_notice(&mut self, wake: Wake) {
        *self
            .worker()
            .callbacks
            .1
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(wake);
    }

    pub fn resample(&self) -> Resample {
        Resample(self.worker().callbacks.clone())
    }

    /// The newest notice's foreground executable path: `Some(Some(path))`,
    /// `Some(None)` when it is unknown, and `None` when nothing new arrived or
    /// a newer notice overtook the lookup. Fails once the hook thread ended
    /// without a cancellation.
    pub fn poll(&mut self) -> Result<Option<Option<String>>> {
        if !self.ready || !self.running() {
            return Ok(None);
        }
        let callbacks = self.worker().callbacks.clone();
        let read = || {
            *callbacks
                .0
                .lock()
                .unwrap_or_else(|error| error.into_inner())
        };
        let snapshot = read();
        if snapshot.closed {
            return self.ended();
        }
        if snapshot.revision == self.consumed {
            return Ok(None);
        }
        let window = match snapshot.notice {
            Notice::Window(window) => window,
            Notice::SampleCurrent => self.api.foreground(),
        };
        let sample = resolve(&mut self.api, window, &self.cancellation);
        let current = read();
        if current.closed {
            return self.ended();
        }
        self.consumed = snapshot.revision;
        if current.revision != snapshot.revision || !self.running() {
            // Superseded: the next poll resolves the newer notice.
            return Ok(None);
        }
        // Only the path is published; the sampled process handle closes here.
        Ok(Some(sample.map(|sample| sample.path)))
    }

    /// Whether a notice arrived after the one the last published sample
    /// resolved: a caller that reads more state after `poll` drops that
    /// sample, as managed drops an obsolete lookup.
    pub fn superseded(&self) -> bool {
        self.worker()
            .callbacks
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .revision
            != self.consumed
    }

    fn ended(&mut self) -> Result<Option<Option<String>>> {
        let requested = !self.running();
        self.stop();
        if requested {
            Ok(None)
        } else {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "foreground worker stopped unexpectedly",
            ))
        }
    }

    fn stop(&mut self) {
        self.cancellation.store(true, Ordering::Release);
    }

    /// Join the hook thread.
    pub fn shutdown(mut self) -> Result<()> {
        self.stop();
        self.worker.take().expect("owned worker").join()
    }
}

impl<A: Desktop> Drop for ForegroundExecutables<A> {
    fn drop(&mut self) {
        // Explicit shutdown is the joining path.
        self.cancellation.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests;
