//! Managed `ThxAudioAutomationCoordinator`: one in-flight application and one
//! replaceable destination. Foreground changes never queue a history of
//! writes, and an uncertain submission is never retried.
//!
//! Managed starts a pump task whenever a reconcile finds a new destination and
//! none is running; here one long-lived runner (`run`) performs that pump
//! when woken. `running` and the count of finished pumps stand for managed's
//! `running` flag and `pump` task.
use super::super::{Cancel, wire::Status};
use super::{Target, same_key};
use openblade_domain::profile_set::{model::ThxAudioProfile, text};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{Notify, watch};

use super::super::wire::Endpoint;

#[derive(Default)]
struct State {
    settings: Option<Arc<ThxAudioProfile>>,
    executable: Option<String>,
    endpoint: Option<Endpoint>,
    manual_epoch: u64,
    desired: Option<Arc<Target>>,
    attempted: Option<Arc<Target>>,
    /// The running application's cancellation.
    active: Option<watch::Sender<bool>>,
    running: bool,
    /// Pumps that ended: managed's `pump` task identity.
    pumps: u64,
    paused: bool,
    integration_enabled: bool,
    disposed: bool,
}

impl State {
    fn cancel_active(&self) {
        if let Some(active) = &self.active {
            active.send_replace(true);
        }
    }
}

#[derive(Default)]
pub(in crate::session_native::thx_audio) struct Coordinator {
    state: Mutex<State>,
    /// Wakes the runner for a pump.
    wake: Notify,
    /// Signals the end of a pump.
    idle: Notify,
}

impl Coordinator {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Every transition leaves the state whole; a panic cannot tear it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(in crate::session_native::thx_audio) fn is_paused(&self) -> bool {
        self.lock().paused
    }

    pub(in crate::session_native::thx_audio) fn set_integration_enabled(&self, enabled: bool) {
        let mut state = self.lock();
        if state.disposed {
            return;
        }
        state.integration_enabled = enabled;
        self.reconcile(state);
    }

    /// Managed `Observe` with the settings `Projection` selected.
    pub(in crate::session_native::thx_audio) fn observe(
        &self,
        settings: Option<Arc<ThxAudioProfile>>,
    ) {
        let mut state = self.lock();
        if state.disposed {
            return;
        }
        state.settings = settings;
        self.reconcile(state);
    }

    /// Managed `ObserveForeground`: an executable file name that does not
    /// normalize is unknown.
    pub(in crate::session_native::thx_audio) fn observe_foreground(
        &self,
        executable: Option<&str>,
        endpoint: Option<Endpoint>,
    ) {
        let mut state = self.lock();
        if state.disposed {
            return;
        }
        state.endpoint = endpoint;
        state.executable = executable.and_then(text::normalize_thx_executable_name);
        self.reconcile(state);
    }

    pub(in crate::session_native::thx_audio) fn mark_unavailable(&self) {
        let mut state = self.lock();
        state.settings = None;
        self.reconcile(state);
    }

    pub(in crate::session_native::thx_audio) fn pause_for_manual_operation(&self) {
        let mut state = self.lock();
        state.manual_epoch += 1;
        state.paused = true;
        state.cancel_active();
    }

    /// Managed `ResetAfterExplicitReadAsync`: wait for the pump running at the
    /// call, so its late Indeterminate result cannot resurrect a pause after
    /// the explicit read reconciled it; then resume, unless another manual
    /// operation began meanwhile. Reading is reconciliation, not consent to
    /// replay a destination.
    pub(in crate::session_native::thx_audio) async fn reset_after_explicit_read(&self) {
        let (epoch, pump) = {
            let state = self.lock();
            (state.manual_epoch, state.running.then_some(state.pumps))
        };
        if let Some(pump) = pump {
            loop {
                let ended = self.idle.notified();
                tokio::pin!(ended);
                ended.as_mut().enable();
                if self.lock().pumps != pump {
                    break;
                }
                ended.await;
            }
        }
        let mut state = self.lock();
        if state.disposed || epoch != state.manual_epoch {
            return;
        }
        state.paused = false;
        state.attempted = state.desired.clone();
    }

    /// Managed `ReconcileCore`.
    fn reconcile(&self, mut state: MutexGuard<'_, State>) {
        let target = match (&state.settings, &state.executable, state.endpoint) {
            (Some(settings), Some(executable), Some(endpoint))
                if !state.disposed
                    && state.integration_enabled
                    && settings.application_routing_enabled =>
            {
                Target::new(settings.clone(), endpoint, executable.clone())
            }
            _ => {
                state.desired = None;
                state.attempted = None;
                state.cancel_active();
                return;
            }
        };
        if !same_key(Some(&target), state.desired.as_deref()) {
            state.desired = Some(Arc::new(target));
        }
        if !state.paused
            && !state.running
            && !same_key(state.desired.as_deref(), state.attempted.as_deref())
        {
            state.running = true;
            drop(state);
            self.wake.notify_one();
        }
    }

    /// The runner: each wake performs managed `RunAsync` while a pump is
    /// due, until `retire`.
    pub(in crate::session_native::thx_audio) async fn run(
        &self,
        mut apply: impl AsyncFnMut(Arc<Target>, Cancel) -> Status,
    ) {
        loop {
            self.pump(&mut apply).await;
            if self.lock().disposed {
                return;
            }
            self.wake.notified().await;
        }
    }

    /// Managed `RunAsync`: apply the destination until it was attempted, the
    /// coordinator pauses, or it is retired. An application that may have
    /// submitted a write without confirming it pauses.
    async fn pump(&self, apply: &mut impl AsyncFnMut(Arc<Target>, Cancel) -> Status) {
        loop {
            let (target, cancel) = {
                let mut state = self.lock();
                if !state.running {
                    return;
                }
                let due = !state.disposed
                    && !state.paused
                    && !same_key(state.desired.as_deref(), state.attempted.as_deref());
                let Some(target) = state.desired.clone().filter(|_| due) else {
                    state.running = false;
                    state.pumps += 1;
                    drop(state);
                    self.idle.notify_waiters();
                    return;
                };
                state.attempted = Some(target.clone());
                let (sender, cancel) = Cancel::new();
                state.active = Some(sender);
                (target, cancel)
            };
            let result = apply(target, cancel).await;
            let mut state = self.lock();
            state.active = None;
            if result == Status::Indeterminate {
                state.paused = true;
            }
        }
    }

    /// Managed `DisposeAsync` before its wait: nothing is applied after it,
    /// and the running application is canceled. The caller then waits for
    /// `run` to return.
    pub(in crate::session_native::thx_audio) fn retire(&self) {
        let mut state = self.lock();
        if state.disposed {
            return;
        }
        state.disposed = true;
        state.desired = None;
        state.cancel_active();
        drop(state);
        self.wake.notify_one();
    }

    #[cfg(test)]
    pub(in crate::session_native::thx_audio) fn snapshot(&self) -> (bool, bool) {
        let state = self.lock();
        (state.paused, state.running)
    }

    /// Runs a due pump to its end on the caller's task, as managed tests wait
    /// with `WhenIdleAsync`.
    #[cfg(test)]
    pub(in crate::session_native::thx_audio) async fn settle(
        &self,
        mut apply: impl AsyncFnMut(Arc<Target>, Cancel) -> Status,
    ) {
        self.pump(&mut apply).await;
    }
}
