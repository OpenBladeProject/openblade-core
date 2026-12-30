//! Managed `ServiceReactiveLightingLoop`'s performance-shortcut composition:
//! `QueuePerformanceShortcut`, `SendPerformanceShortcutAsync`, the preview
//! publication and the status side (`ApplyAuthoritativeStatus` and the
//! reconnect paths, as far as they touch the shortcuts). The pure rules are
//! the domain's (`chain`, `pump`); this module keeps their state under one
//! lock with the latest status, and sends every request through a port.
//!
//! - A press begins a chain step against the latest status, publishes its
//!   preview and shows its selection, then waits in the pump: the latest
//!   press is sent once no newer one arrived for the quiet period.
//! - A send stages the selected preset as an override against the status
//!   latest at that moment, or asks the Service to cycle when nothing was
//!   selected. Anything but Applied is followed by a read-only refresh whose
//!   readback alone may confirm the target; the preview is then cleared, the
//!   chain completes, and the outcome notifies. A failed or uncertain send is
//!   reported and never sent again.
//! - Previews are their own queue, sent in order by their own loop, as
//!   managed serializes them; the send waits for its own clear.
use std::{
    io,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use openblade_domain::{
    fn_input_reset::Resets,
    performance_shortcut::{
        chain::{
            BLOCKED, Chain, FAILED, Intent, Notice as Shown, Reply, Settings, outcome,
            readback_matches, settings,
        },
        input::Source,
        pump::{Pump, Step},
    },
};
use openblade_platform_windows::agent_diagnostics::{
    PerformanceShortcutNotice as Notice, ShortcutFailure,
};
use tokio::{
    sync::{Notify, mpsc, oneshot},
    time::{Instant, sleep_until, timeout},
};

use super::{
    notify::Notifier,
    status::{Status, ordinary_custom},
    wire::Override,
};
use crate::session_native::{function_key::FunctionKey, service_client};

/// Managed `RefreshConfirmedPerformanceAfterFailureAsync`'s bound.
pub(super) const REFRESH: Duration = service_client::OBSERVE_BUDGET;
/// How many previews may wait for their request. A press adds one and a send
/// one more, and each is answered at once, so only a Service that stopped
/// answering fills it.
pub(super) const PREVIEWS: usize = 32;

/// The Service's answer to one request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Answer {
    /// A `ControlOperationResult`: its status and message.
    Result(u8, String),
    /// The Service refused the request with this error.
    Refused(String),
}

/// The Service requests of the shortcuts, behind a port. Production sends
/// them over the role's report channels; tests script them.
pub(crate) trait Service {
    /// `setPerformanceOverride`.
    async fn set_override(&mut self, value: &Override) -> io::Result<Answer>;
    /// `cyclePerformanceShortcut`.
    async fn cycle(&mut self, source: Source) -> io::Result<Answer>;
    /// Managed `ObserveStateAsync` without live readings: a fresh readback.
    async fn refresh(&mut self) -> io::Result<Status>;
    /// `setPerformanceShortcutPreview` for the role's session.
    async fn preview(&mut self, generation: i64, preset: Option<i32>) -> io::Result<Answer>;
}

/// One queued preview: `None` clears `generation`'s. `done` hears when it
/// was answered.
pub(crate) struct Preview {
    pub(super) generation: i64,
    pub(super) preset: Option<i32>,
    done: Option<oneshot::Sender<()>>,
}

struct State {
    latest: Option<Status>,
    chain: Chain,
    pump: Pump<Intent>,
    /// What decides managed `ResetFunctionPInput`.
    resets: Resets,
    /// The press a send is carrying, whose preview a stop clears.
    sending: Option<Intent>,
}

impl State {
    /// Cancel a pending Fn+P; a pending press of the dedicated button stays.
    fn cancel_function_p(&mut self) -> Option<Intent> {
        let discarded = self
            .pump
            .clear_if(|intent| intent.source == Source::FunctionP)?;
        self.chain.complete(discarded.generation, false);
        Some(discarded)
    }
}

pub(crate) struct Shortcuts {
    state: Mutex<State>,
    wake: Notify,
    previews: mpsc::Sender<Preview>,
    notifier: Notifier,
    function_key: Arc<FunctionKey>,
    record: Box<dyn Fn(Notice) + Send + Sync>,
    epoch: Instant,
}

impl Shortcuts {
    /// The composition and the queue its preview loop drains.
    pub(crate) fn new(
        quiet_ms: u64,
        notifier: Notifier,
        function_key: Arc<FunctionKey>,
        record: Box<dyn Fn(Notice) + Send + Sync>,
    ) -> (Arc<Self>, mpsc::Receiver<Preview>) {
        let (previews, queued) = mpsc::channel(PREVIEWS);
        let shortcuts = Arc::new(Self {
            state: Mutex::new(State {
                latest: None,
                chain: Chain::default(),
                pump: Pump::new(quiet_ms),
                resets: Resets::default(),
                sending: None,
            }),
            wake: Notify::new(),
            previews,
            notifier,
            function_key,
            record,
            epoch: Instant::now(),
        });
        (shortcuts, queued)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every holder assigns whole values; a panic leaves nothing half-done.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(Instant::now().duration_since(self.epoch).as_millis()).unwrap_or(u64::MAX)
    }

    /// Queue a preview from a thread that must not wait. A full queue skips it.
    fn post_preview(&self, generation: i64, preset: Option<i32>) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.previews.try_send(Preview {
            generation,
            preset,
            done: None,
        }) {
            (self.record)(Notice::PreviewOverflowed);
        }
    }

    /// Managed `QueuePerformanceShortcut`, on the input thread. It takes the
    /// lock twice on purpose: the press's preview is queued between choosing
    /// the preset and enqueuing the press, as in managed, so `stop()` or the
    /// sends loop cannot queue the press's clear before that preview.
    pub(crate) fn queue(&self, source: Source) {
        let intent = {
            let mut state = self.state();
            let state = &mut *state;
            let view = state.latest.as_ref().map(Status::view);
            state.chain.begin(source, view.as_ref())
        };
        if let Some(selected) = intent.target {
            self.post_preview(intent.generation, Some(selected));
            self.notifier.selected(selected);
        }
        let queued = {
            let mut state = self.state();
            let queued = state.pump.enqueue(intent).is_ok();
            if !queued {
                state.chain.complete(intent.generation, false);
            }
            queued
        };
        if queued {
            self.wake.notify_one();
        } else {
            if intent.target.is_some() {
                self.post_preview(intent.generation, None);
            }
            (self.record)(Notice::QueueRejected);
        }
    }

    /// A verified status (`Some`) or none (a reconnect or a failed read).
    /// Managed keeps the latest status across a reconnect and forgets the
    /// optimistic preset when a status replaces it outside a chain. Where
    /// managed runs `ResetFunctionPInput` (`fn_input_reset`), the shared Fn
    /// observation is released and a pending Fn+P is canceled (managed
    /// `CancelPendingPerformanceShortcut(FunctionP)`); a pending press of the
    /// dedicated button stays queued. Managed cancels only for a model with a
    /// default Fn layer profile, and only that layer queues Fn+P.
    pub(crate) fn observe(&self, status: Option<Status>) {
        let (reset, discarded) = {
            let mut state = self.state();
            let reset = match status {
                Some(status) => {
                    let reset = state.resets.status(&status.fn_input_reset);
                    state.latest = Some(status);
                    state.chain.status_replaced();
                    reset
                }
                None => {
                    state.resets.interrupt();
                    true
                }
            };
            let discarded = reset.then(|| state.cancel_function_p()).flatten();
            (reset, discarded)
        };
        self.discard_preview(discarded);
        if reset {
            // Outside the lock: the observer calls its listener.
            self.function_key.assume_released();
        }
    }

    /// Managed `CancelPendingPerformanceShortcut(FunctionP)` for a suspend or
    /// resume, whose `ResetFunctionPInput` no status brings. It takes only
    /// short locks: Windows waits for the caller.
    #[cfg(any(
        test,
        all(
            feature = "agent-function-row-v1",
            feature = "agent-session-power-relay-v1"
        )
    ))]
    pub(crate) fn cancel_function_p(&self) {
        let discarded = self.state().cancel_function_p();
        self.discard_preview(discarded);
    }

    /// Clear the preview of a press that was canceled before its send.
    fn discard_preview(&self, discarded: Option<Intent>) {
        if let Some(discarded) = discarded.filter(|intent| intent.target.is_some()) {
            self.post_preview(discarded.generation, None);
        }
    }

    /// Managed `CancelPendingPerformanceShortcut` and the pump's disposal at
    /// a stop: no press is taken again, the pending one is canceled, and the
    /// previews of it and of a send the stop interrupts are cleared.
    pub(super) fn stop(&self) {
        let (discarded, sending) = {
            let mut state = self.state();
            let discarded = state.pump.clear();
            state.pump.close();
            if let Some(discarded) = discarded {
                state.chain.complete(discarded.generation, false);
            }
            (discarded, state.sending.take())
        };
        self.discard_preview(discarded);
        self.discard_preview(sending);
    }

    /// Managed `PerformanceShortcutTriggerPump`'s worker: send each press the
    /// pump takes, one at a time. `verify` runs before each send; its failure
    /// ends the role.
    pub(super) async fn sends(
        &self,
        service: &mut impl Service,
        verify: &impl Fn() -> io::Result<()>,
    ) -> io::Result<()> {
        loop {
            let step = {
                let mut state = self.state();
                let step = state.pump.poll(self.now_ms());
                if let Step::Send(intent) = &step {
                    state.sending = Some(*intent);
                }
                step
            };
            match step {
                Step::Send(intent) => {
                    // A failure leaves the press `sending`, for the stop to clear.
                    verify()?;
                    self.send(intent, service).await;
                    let mut state = self.state();
                    state.sending = None;
                    state.pump.sent();
                }
                Step::WaitUntil(until) => {
                    sleep_until(self.epoch + Duration::from_millis(until)).await;
                }
                Step::Idle | Step::Busy => self.wake.notified().await,
            }
        }
    }

    /// The override a press stages, against the latest status: managed
    /// `CreatePerformanceShortcutOverride`.
    fn stage(&self, intent: &Intent, selected: i32) -> Result<Override, &'static str> {
        let state = self.state();
        let latest = state.latest.as_ref();
        let custom = match settings(latest.map(Status::view).as_ref(), intent, selected)? {
            Settings::None => None,
            Settings::Ordinary(custom) => Some(ordinary_custom(custom)),
            // `settings` refuses a missing status before it selects Profile.
            Settings::Profile => latest.map(Status::profile_custom),
        };
        Ok(Override::new(selected, custom))
    }

    /// Managed `SendPerformanceShortcutAsync`.
    async fn send(&self, intent: Intent, service: &mut impl Service) {
        let staged = match intent.target {
            Some(selected) => self.stage(&intent, selected).map(Some),
            None => Ok(None),
        };
        let (answer, failure) = match staged {
            Err(message) => (Err(message.to_owned()), Some(ShortcutFailure::NotStaged)),
            Ok(staged) => {
                let result = match &staged {
                    Some(value) => service.set_override(value).await,
                    None => service.cycle(intent.source).await,
                };
                match result {
                    Ok(Answer::Result(status, message)) => (Ok((status, message)), None),
                    Ok(Answer::Refused(error)) => (Err(error), Some(ShortcutFailure::Refused)),
                    Err(error) => (
                        Err(error.to_string()),
                        Some(ShortcutFailure::RequestFailed(error.kind())),
                    ),
                }
            }
        };
        let reply = match &answer {
            Ok((status, message)) => Reply::Result(*status, message),
            Err(message) => Reply::Failed(message),
        };
        let refreshed = if reply.needs_refresh() {
            match timeout(REFRESH, service.refresh()).await {
                Ok(Ok(status)) => Some(status),
                Ok(Err(error)) => {
                    (self.record)(Notice::RefreshFailed(error.kind()));
                    None
                }
                // Managed drops a refresh that ran out of time without a word.
                Err(_elapsed) => None,
            }
        } else {
            None
        };
        self.clear_preview(intent.generation).await;
        let confirmed = readback_matches(&intent, refreshed.as_ref().map(Status::view).as_ref());
        let latest = self
            .state()
            .chain
            .complete(intent.generation, reply.applied(confirmed));
        let ended = outcome(&intent, reply, confirmed, latest);
        match ended.notice {
            Some(Shown::Applied(message)) => self.notifier.applied(message),
            Some(Shown::Failed(message)) => self.notifier.failed(message),
            None => (),
        }
        if ended.failed {
            let failure = failure.unwrap_or(ShortcutFailure::NotApplied);
            (self.record)(Notice::Failed(failure));
        }
    }

    /// The send's own clear, which it waits for, as managed awaits it.
    async fn clear_preview(&self, generation: i64) {
        let (done, answered) = oneshot::channel();
        let preview = Preview {
            generation,
            preset: None,
            done: Some(done),
        };
        if self.previews.send(preview).await.is_ok() {
            let _ = answered.await;
        }
    }

    /// Send each queued preview in order, until the queue closes or, with
    /// `until_empty`, until it is empty. A failure is reported and the next
    /// one is sent: a preview is only a presentation.
    pub(super) async fn previews(
        &self,
        queued: &mut mpsc::Receiver<Preview>,
        service: &mut impl Service,
        until_empty: bool,
    ) {
        loop {
            let preview = if until_empty {
                match queued.try_recv() {
                    Ok(preview) => preview,
                    Err(_) => return,
                }
            } else {
                match queued.recv().await {
                    Some(preview) => preview,
                    None => return,
                }
            };
            match service.preview(preview.generation, preview.preset).await {
                Ok(Answer::Result(status, _)) if status == BLOCKED || status == FAILED => {
                    (self.record)(Notice::PreviewRefused(status));
                }
                Ok(Answer::Result(..)) => (),
                Ok(Answer::Refused(_)) => {
                    (self.record)(Notice::PreviewFailed(io::ErrorKind::InvalidData));
                }
                Err(error) => (self.record)(Notice::PreviewFailed(error.kind())),
            }
            if let Some(done) = preview.done {
                let _ = done.send(());
            }
        }
    }
}
