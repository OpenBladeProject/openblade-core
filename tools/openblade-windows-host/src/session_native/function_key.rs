//! The internal keyboard's Fn key: one observer that the function row, the
//! special keys and the performance shortcuts share.
//!
//! The keyboard reports Fn in its own function report (0x04) on the Fn-layer
//! collection, never as a key. Managed reads it in `WindowsReactiveKeyboardSource`
//! through `FunctionKeyObservation`, which this module ports:
//! - a subscription starts with Fn released, because the keyboard reports Fn
//!   only when it changes and a new observer cannot see a hold that began
//!   earlier;
//! - a readable function report of RZ09-0581 or RZ09-0528 sets it, held when
//!   any slot holds 0x0A or 0x0B (`special_keys::fn_report`, the one decoder
//!   of that bit);
//! - a function report too short to read and a packet that failed may hide a
//!   transition, so they make Fn unknown until the next readable report;
//! - a device that arrived or left and a session change are a source reset,
//!   which managed treats as a fresh start: released;
//! - without a running subscription Fn is unknown.
//!
//! The subscription is one more subscriber of the platform crate's shared Raw
//! Input sink, which keeps one registration for the process. It runs while any
//! reader wants Fn: the special keys while their own sink is wanted, the
//! function row while its hook is selected, the performance shortcuts while
//! they run. Every reader reads this one state, so a build with several roles
//! decodes each report once.
//!
//! Reads are one atomic load. A change is stored and handed to the listener
//! (the function row's admission) under one short lock, so the listener sees
//! the changes in the order they were stored. A subscription that was replaced
//! changes nothing: each change names the subscription it came from.
use std::{
    io,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{
            AtomicU8,
            Ordering::{AcqRel, Acquire},
        },
    },
    time::Duration,
};

use openblade_domain::{
    function_row::Device,
    reactive_key_map::KeyboardModel,
    special_keys::{FnReport, fn_report},
};
use openblade_platform_windows::{
    agent_diagnostics::FunctionKeyNotice as Notice,
    reactive_input::{Event, Interest, Reset, Watch, watch_input},
};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, sleep_until},
};

use super::feature_lifetime::stopped;

/// Managed `FailureRetryDelay`: how long a subscription that failed or ended
/// waits before it is started again.
pub(in crate::session_native) const RETRY: Duration = Duration::from_secs(1);

const RELEASED: u8 = 0;
const PRESSED: u8 = 1;
const UNKNOWN: u8 = 2;

const fn decode(state: u8) -> Option<bool> {
    match state {
        RELEASED => Some(false),
        PRESSED => Some(true),
        _ => None,
    }
}

const fn encode(state: Option<bool>) -> u8 {
    match state {
        Some(false) => RELEASED,
        Some(true) => PRESSED,
        None => UNKNOWN,
    }
}

/// A role that wants Fn observed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_native) enum Reader {
    #[cfg_attr(not(feature = "agent-function-row-v1"), allow(dead_code))]
    FunctionRow = 1,
    #[cfg_attr(not(feature = "agent-special-keys-v1"), allow(dead_code))]
    SpecialKeys = 2,
    #[cfg_attr(not(feature = "agent-performance-shortcut-v1"), allow(dead_code))]
    PerformanceShortcut = 4,
}

type Listener = Box<dyn Fn(Option<bool>) + Send + Sync>;

struct Inner {
    /// The subscription whose reports count. Every start and every end moves
    /// it on, so a replaced subscription's late report changes nothing.
    generation: u64,
    /// A subscription is running; without one Fn stays unknown.
    running: bool,
    listener: Option<Listener>,
}

/// The Fn key of the internal keyboard: released, held or unknown.
pub(in crate::session_native) struct FunctionKey {
    state: AtomicU8,
    inner: Mutex<Inner>,
    /// One bit per [`Reader`] that wants a subscription.
    readers: watch::Sender<u8>,
}

impl Default for FunctionKey {
    fn default() -> Self {
        Self {
            state: AtomicU8::new(UNKNOWN),
            inner: Mutex::new(Inner {
                generation: 0,
                running: false,
                listener: None,
            }),
            readers: watch::Sender::new(0),
        }
    }
}

impl FunctionKey {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        // The guard holds a counter and a listener, both whole after a panic.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fn: held, released, or unknown while nothing reports it.
    pub(in crate::session_native) fn read(&self) -> Option<bool> {
        decode(self.state.load(Acquire))
    }

    /// Fn is known to be held: what the special keys and the performance
    /// shortcuts read.
    #[cfg_attr(
        not(any(
            feature = "agent-special-keys-v1",
            feature = "agent-performance-shortcut-v1"
        )),
        allow(dead_code)
    )]
    pub(in crate::session_native) fn pressed(&self) -> bool {
        self.read() == Some(true)
    }

    /// Whether `reader` wants Fn observed. The subscription runs while any
    /// reader does.
    pub(in crate::session_native) fn want(&self, reader: Reader, wanted: bool) {
        let bit = reader as u8;
        self.readers.send_if_modified(|readers| {
            let old = *readers;
            *readers = if wanted { old | bit } else { old & !bit };
            *readers != old
        });
    }

    #[cfg(test)]
    pub(in crate::session_native) fn wanted_by(&self, reader: Reader) -> bool {
        *self.readers.borrow() & reader as u8 != 0
    }

    /// Hand every later change to `listener`, after the current state.
    #[cfg_attr(not(feature = "agent-function-row-v1"), allow(dead_code))]
    pub(in crate::session_native) fn listen(&self, listener: Listener) {
        let mut inner = self.inner();
        // One reader takes changes: the function row's admission.
        debug_assert!(inner.listener.is_none(), "a second Fn listener");
        listener(self.read());
        inner.listener = Some(listener);
    }

    /// Store `state` under the lock and tell the listener of a change.
    fn store(&self, inner: &Inner, state: u8) {
        if self.state.swap(state, AcqRel) != state
            && let Some(listener) = &inner.listener
        {
            listener(decode(state));
        }
    }

    /// A subscription starts: Fn is released until it reports. Returns the
    /// subscription's generation.
    pub(in crate::session_native) fn started(&self) -> u64 {
        let mut inner = self.inner();
        inner.generation += 1;
        inner.running = true;
        self.store(&inner, RELEASED);
        inner.generation
    }

    /// Managed `FunctionKeyObservation.AssumeReleased` from outside the
    /// subscription: the function row's Driver-mode resets and the
    /// performance shortcuts' `ResetFunctionPInput`. Fn stays unknown while no
    /// subscription runs.
    #[cfg_attr(
        not(any(
            feature = "agent-function-row-v1",
            feature = "agent-performance-shortcut-v1"
        )),
        allow(dead_code)
    )]
    pub(in crate::session_native) fn assume_released(&self) {
        let inner = self.inner();
        if inner.running {
            self.store(&inner, RELEASED);
        }
    }

    /// No subscription reports Fn: it is unknown.
    pub(in crate::session_native) fn gone(&self) {
        let mut inner = self.inner();
        inner.generation += 1;
        inner.running = false;
        self.store(&inner, UNKNOWN);
    }

    /// What one event of the subscription `generation` says about Fn.
    pub(in crate::session_native) fn observe(&self, generation: u64, event: &Event<Device>) {
        let state = match event {
            Event::Hid(hid) => match fn_report(Some(hid.device), hid.report.bytes()) {
                FnReport::Fn(held) => Some(held),
                FnReport::Unreadable => None,
                FnReport::Ignored => return,
            },
            Event::Reset(Reset::PacketFailed) => None,
            Event::Reset(Reset::DeviceChanged | Reset::Session) => Some(false),
            Event::Key(_) | Event::Ended => return,
        };
        let inner = self.inner();
        if inner.generation == generation {
            self.store(&inner, encode(state));
        }
    }

    fn generation(&self) -> u64 {
        self.inner().generation
    }
}

/// The name of an internal keyboard, as both roles classify it.
pub(in crate::session_native) fn classify(path: &str) -> Option<Device> {
    KeyboardModel::from_device_path(path).map(|model| match model {
        KeyboardModel::Rz09_0581 => Device::Rz09_0581,
        KeyboardModel::Rz09_0528 => Device::Rz09_0528,
    })
}

/// What starts the subscription, so tests can script it.
pub(in crate::session_native) trait Source {
    type Watch;

    fn start(
        &mut self,
        publish: Box<dyn Fn(Event<Device>) + Send>,
        opened: Box<dyn FnOnce(Result<(), u32>) + Send>,
    ) -> Result<Self::Watch, u32>;
}

/// The shared Raw Input sink, with the Raw HID reports.
pub(in crate::session_native) struct Windows;

impl Source for Windows {
    type Watch = Watch;

    fn start(
        &mut self,
        publish: Box<dyn Fn(Event<Device>) + Send>,
        opened: Box<dyn FnOnce(Result<(), u32>) + Send>,
    ) -> Result<Watch, u32> {
        watch_input(Interest::KEYS_AND_HID, classify, publish, opened)
    }
}

enum Signal {
    Opened(Result<(), u32>),
    Ended,
}

/// The installed observer: the Agent's one Fn subscription.
pub(in crate::session_native) async fn run(
    stop: watch::Receiver<bool>,
    key: Arc<FunctionKey>,
) -> io::Result<()> {
    let mut stop = stop;
    supervise(&key, Windows, &mut stop, |notice| {
        openblade_platform_windows::agent_diagnostics::record(
            openblade_platform_windows::agent_diagnostics::Event::FunctionKey(notice),
        );
    })
    .await
}

/// Keep one subscription running exactly while a reader wants Fn. A
/// subscription that cannot start, or ends before it is stopped, leaves Fn
/// unknown, is reported once while it repeats and is started again after
/// [`RETRY`]. `stop` ends the observer, and Fn is unknown after it.
pub(in crate::session_native) async fn supervise<S: Source>(
    key: &Arc<FunctionKey>,
    mut source: S,
    stop: &mut watch::Receiver<bool>,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    let mut readers = key.readers.subscribe();
    let (signals, mut received) = mpsc::unbounded_channel::<(u64, Signal)>();
    let mut handle: Option<S::Watch> = None;
    let mut retry: Option<Instant> = None;
    let mut last: Option<Notice> = None;
    let mut note = |last: &mut Option<Notice>, notice: Notice| {
        if last.replace(notice) != Some(notice) {
            report(notice);
        }
    };
    loop {
        let wanted = *readers.borrow_and_update() != 0;
        let now = Instant::now();
        if !wanted {
            if handle.take().is_some() {
                key.gone();
            }
            retry = None;
            last = None;
        } else if handle.is_none() && retry.is_none_or(|retry| retry <= now) {
            let generation = key.started();
            let publish = {
                let (key, signals) = (Arc::clone(key), signals.clone());
                Box::new(move |event: Event<Device>| match event {
                    Event::Ended => {
                        let _ = signals.send((generation, Signal::Ended));
                    }
                    other => key.observe(generation, &other),
                })
            };
            let opened = {
                let signals = signals.clone();
                Box::new(move |result| {
                    let _ = signals.send((generation, Signal::Opened(result)));
                })
            };
            match source.start(publish, opened) {
                Ok(watch) => handle = Some(watch),
                Err(code) => {
                    key.gone();
                    retry = Some(now + RETRY);
                    note(&mut last, Notice::InputFailed(code));
                }
            }
        }
        let deadline = (wanted && handle.is_none()).then_some(retry).flatten();
        tokio::select! {
            biased;
            () = stopped(stop) => {
                drop(handle);
                key.gone();
                return Ok(());
            }
            signal = received.recv() => {
                // The sender lives as long as this loop.
                let Some((generation, signal)) = signal else { return Ok(()) };
                // A subscription that was replaced or stopped has nothing more to say.
                if handle.is_some() && generation == key.generation() {
                    let lost = match signal {
                        Signal::Opened(Ok(())) => {
                            last = None;
                            None
                        }
                        Signal::Opened(Err(code)) => Some(Notice::InputFailed(code)),
                        Signal::Ended => Some(Notice::InputEnded),
                    };
                    if let Some(notice) = lost {
                        handle = None;
                        key.gone();
                        retry = Some(Instant::now() + RETRY);
                        note(&mut last, notice);
                    }
                }
            }
            changed = readers.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
            }
            () = async {
                match deadline {
                    Some(deadline) => sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            } => (),
        }
    }
}

#[cfg(test)]
mod tests;
