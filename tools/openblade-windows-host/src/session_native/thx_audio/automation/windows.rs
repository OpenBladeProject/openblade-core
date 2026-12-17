//! The production session checks and sources: managed
//! `WindowsThxForegroundSource`, `WindowsThxActiveOutput.Read` and the
//! preference reads. Tests never construct them.
//!
//! One thread owns the foreground hooks and the Core Audio endpoint
//! registration, which must be released on the thread that made them. It
//! samples the foreground after each foreground, desktop-switch or output
//! notice (and once at start, and once after the output registration, as
//! managed does), and polls the preference file each second.
use super::super::{admission, wire::Endpoint};
use super::{Coordinator, Environment, output, preference};
use openblade_platform_windows::{
    application::watcher::{WindowsForegroundExecutables, active_input_session},
    default_render_output,
};
use std::{
    future::pending,
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

/// Managed `Subscription.Started.WaitAsync`'s bound.
const START: Duration = Duration::from_secs(5);
/// Managed `SpecialKeyBindingSource.FallbackRefreshInterval`.
const PREFERENCE_POLL: Duration = Duration::from_secs(1);

/// Managed `WindowsThxActiveOutput.Read`: only an exact V4 host profile has
/// an admitted automatic output contract. `Err` when the host profile could
/// not be read, which managed's callers see as an exception.
fn active_output() -> Result<Option<Endpoint>, ()> {
    let profile = admission::windows::exact_host_profile().map_err(drop)?;
    if profile.map(|profile| profile.backend) != Some(admission::Backend::V4) {
        return Ok(None);
    }
    Ok(default_render_output::read()
        .and_then(|output| output::classify(output.name.as_deref(), output.container)))
}

/// The controller's session checks.
pub(in crate::session_native::thx_audio) struct Session {
    preferences: Arc<PathBuf>,
}

impl Session {
    pub(in crate::session_native::thx_audio) fn new(preferences: PathBuf) -> Self {
        Self {
            preferences: Arc::new(preferences),
        }
    }
}

impl Environment for Session {
    fn active_session(&self) -> bool {
        active_input_session()
    }

    async fn integration_enabled(&self) -> bool {
        let path = self.preferences.clone();
        tokio::task::spawn_blocking(move || preference::read(&path))
            .await
            .unwrap_or(false)
    }

    async fn active_output(&self) -> Result<Option<Endpoint>, ()> {
        tokio::task::spawn_blocking(active_output)
            .await
            .map_err(drop)?
    }
}

/// The foreground, output and preference sources on their thread.
pub(in crate::session_native::thx_audio) struct Sources {
    stop: Arc<AtomicBool>,
    wake: SyncSender<()>,
    thread: Option<JoinHandle<()>>,
    failed: Option<oneshot::Receiver<io::Error>>,
}

impl Sources {
    pub(in crate::session_native::thx_audio) fn start(
        coordinator: Arc<Coordinator>,
        preferences: PathBuf,
    ) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (wake, woken) = sync_channel(1);
        let (report, failed) = oneshot::channel();
        let thread = {
            let stop = stop.clone();
            let wake = wake.clone();
            thread::Builder::new()
                .name("OpenBlade THX foreground".into())
                .spawn(move || {
                    if let Err(error) = observe(&coordinator, &preferences, &stop, wake, &woken) {
                        let _ = report.send(error);
                    }
                })?
        };
        Ok(Self {
            stop,
            wake,
            thread: Some(thread),
            failed: Some(failed),
        })
    }

    /// Resolves with the sources' failure, including a thread that ended
    /// without reporting one before `stop`; resolves only once.
    pub(in crate::session_native::thx_audio) async fn failed(&mut self) -> io::Error {
        match self.failed.take() {
            Some(report) => super::sources_failure(report).await,
            None => pending().await,
        }
    }

    /// Stop the sources and join their thread, which releases the hooks and
    /// the output registration.
    pub(in crate::session_native::thx_audio) async fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
        if let Some(thread) = self.thread.take() {
            let _ = tokio::task::spawn_blocking(move || thread.join()).await;
        }
    }
}

impl Drop for Sources {
    fn drop(&mut self) {
        // `stop` is the joining path.
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
    }
}

fn observe(
    coordinator: &Coordinator,
    preferences: &std::path::Path,
    stop: &Arc<AtomicBool>,
    wake: SyncSender<()>,
    woken: &Receiver<()>,
) -> io::Result<()> {
    let mut sampler = WindowsForegroundExecutables::start(stop.clone())?;
    let result = (|| {
        sampler.wait_ready(START)?;
        sampler.set_notice(Arc::new(move || {
            let _ = wake.try_send(());
        }));
        let resample = sampler.resample();
        let _changes = default_render_output::watch(move || resample.request())
            .map_err(|code| io::Error::from_raw_os_error(code as i32))?;
        // Managed's output subscription reports once after it registers.
        sampler.resample().request();
        let mut watch = preference::Watch::default();
        let mut next_preference = Instant::now();
        while !stop.load(Ordering::Acquire) {
            if Instant::now() >= next_preference {
                if let Some(enabled) = watch.poll(preferences) {
                    coordinator.set_integration_enabled(enabled);
                }
                next_preference = Instant::now() + PREFERENCE_POLL;
            }
            if let Some(path) = sampler.poll()? {
                let observed = path
                    .as_deref()
                    .and_then(output::executable_name)
                    .and_then(|name| {
                        active_output()
                            .ok()
                            .map(|endpoint| (name.to_owned(), endpoint))
                    });
                // A newer notice supersedes this lookup, as managed peeks.
                if !sampler.superseded() {
                    match observed {
                        Some((name, endpoint)) => {
                            coordinator.observe_foreground(Some(&name), endpoint)
                        }
                        None => coordinator.observe_foreground(None, None),
                    }
                }
            }
            if sampler.superseded() {
                continue;
            }
            let _ = woken.recv_timeout(next_preference.saturating_duration_since(Instant::now()));
        }
        Ok(())
    })();
    let shutdown = sampler.shutdown();
    result.and(shutdown)
}
