//! The default playback endpoint's mute state, with its change notification:
//! managed `WindowsCoreAudioMuteStateSource` for the render flow and the
//! console role (`WindowsPlaybackMuteStateSource`).
//!
//! A worker thread owns every COM object. It registers an endpoint
//! notification client, binds the default render endpoint's volume interface,
//! publishes the mute state it reads and each change the volume notification
//! reports, and binds again when the default device changes. Core Audio's
//! callbacks only record what they saw in the [`Mailbox`] and wake the worker;
//! they never block and never touch an interface. A state the worker cannot
//! establish is published as unknown, which the role never sends.
//!
//! Unlike managed, a bind that fails releases the previous endpoint before it
//! publishes unknown, so the notifications of a device that is no longer the
//! default can never publish its state again; every notification carries the
//! generation of the binding that raised it, and the worker drops the ones
//! that are not the current binding's.
//!
//! Stopping asks the worker to finish and waits up to [`STOP_WAIT`] for it, as
//! managed `CoreAudioSubscriptionShutdown` does. A worker still inside Core
//! Audio after that finishes on its own and releases everything then; nothing
//! the worker owns is released from another thread.
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::com::{
    Apartment, CONSOLE, Code, DeviceNotifier, EndpointVolume, Enumerator, RENDER, VolumeCallback,
};

/// `E_OUTOFMEMORY`, for a worker that cannot be created or ends before it reports.
const OUT_OF_MEMORY: u32 = 0x8007_000E;

/// Managed `RebindFailureRetryInterval`.
pub const REBIND_RETRY: Duration = Duration::from_secs(2);
/// Managed `ShutdownTimeout`.
pub const STOP_WAIT: Duration = Duration::from_secs(5);

/// What the watch reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    /// The default endpoint's mute state, or `None` when it cannot be
    /// established: no default endpoint, a failed bind, or a notification
    /// without data.
    State(Option<bool>),
    /// Binding the default endpoint failed with this `HRESULT`. The worker
    /// publishes `State(None)` and tries again after [`REBIND_RETRY`].
    BindFailed(u32),
    /// The worker ended without being asked to stop.
    Ended,
}

/// What Core Audio's callbacks tell the worker. Each member is a latest-wins
/// slot, so a burst of notifications is one wake.
pub(super) struct Mailbox {
    rebind: AtomicBool,
    stop: AtomicBool,
    /// The newest volume notification: its binding generation in the high bits
    /// and its state in the low two, or [`NO_VOLUME`].
    volume: AtomicU64,
    wake: SyncSender<()>,
}

const NO_VOLUME: u64 = u64::MAX;
const MUTED: u64 = 0;
const UNMUTED: u64 = 1;
const UNKNOWN: u64 = 2;

impl Mailbox {
    pub(super) fn new() -> (Arc<Self>, Receiver<()>) {
        let (wake, woken) = sync_channel(1);
        (
            Arc::new(Self {
                rebind: AtomicBool::new(false),
                stop: AtomicBool::new(false),
                volume: AtomicU64::new(NO_VOLUME),
                wake,
            }),
            woken,
        )
    }

    fn wake(&self) {
        // A full channel is a wake the worker has not taken yet.
        let _ = self.wake.try_send(());
    }

    /// The default endpoint changed.
    pub(super) fn rebind(&self) {
        self.rebind.store(true, Ordering::Release);
        self.wake();
    }

    /// The binding of `generation` reported this state.
    pub(super) fn volume(&self, generation: u64, muted: Option<bool>) {
        let state = match muted {
            Some(true) => MUTED,
            Some(false) => UNMUTED,
            None => UNKNOWN,
        };
        // Latest wins, but never over a newer binding: a late notification of a
        // replaced endpoint must not overwrite the current endpoint's state.
        let _ = self
            .volume
            .try_update(Ordering::AcqRel, Ordering::Acquire, |held| {
                (held == NO_VOLUME || held >> 2 <= generation).then_some(generation << 2 | state)
            });
        self.wake();
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake();
    }

    fn take_volume(&self) -> Option<(u64, Option<bool>)> {
        let packed = self.volume.swap(NO_VOLUME, Ordering::AcqRel);
        (packed != NO_VOLUME).then(|| {
            let muted = match packed & 3 {
                MUTED => Some(true),
                UNMUTED => Some(false),
                _ => None,
            };
            (packed >> 2, muted)
        })
    }
}

/// The endpoint the worker binds. The real one reads Core Audio; tests script it.
pub(super) trait Endpoints {
    /// What a bound endpoint holds; dropping it unregisters and releases.
    type Binding;

    /// Bind the default render console endpoint, registering for its volume
    /// notifications under `generation`. `None` when there is no endpoint. The
    /// binding's initial mute state comes with it.
    fn bind(&mut self, generation: u64) -> Result<Option<(Self::Binding, bool)>, Code>;
}

/// The worker loop. `retry` is how long a failed bind waits before the next.
pub(super) fn serve<E: Endpoints>(
    mut endpoints: E,
    mailbox: &Mailbox,
    woken: &Receiver<()>,
    retry: Duration,
    publish: impl Fn(Event),
) {
    let mut generation = 0_u64;
    let mut bound = None;
    // The first bind is due at once.
    let mut due = Some(Instant::now());
    loop {
        if mailbox.stop.load(Ordering::Acquire) {
            return;
        }
        let rebind = mailbox.rebind.swap(false, Ordering::AcqRel);
        if rebind || due.is_some_and(|at| at <= Instant::now()) {
            due = None;
            generation += 1;
            // Release the previous endpoint before binding the next, so its
            // notifications are over before the new state is published.
            drop(bound.take());
            match endpoints.bind(generation) {
                Ok(Some((binding, muted))) => {
                    bound = Some(binding);
                    publish(Event::State(Some(muted)));
                }
                Ok(None) => publish(Event::State(None)),
                Err(code) => {
                    publish(Event::BindFailed(code));
                    publish(Event::State(None));
                    due = Some(Instant::now() + retry);
                }
            }
        }
        if let Some((raised, muted)) = mailbox.take_volume()
            && raised == generation
            && bound.is_some()
        {
            publish(Event::State(muted));
        }
        // Wait for the next wake, or until the retry is due. The wakes are
        // drained before the mailbox is read again: anything posted after the
        // drain leaves a fresh wake, so no notification is lost.
        match due {
            Some(at) => match woken.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => (),
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => {
                if woken.recv().is_err() {
                    return;
                }
            }
        }
        while woken.try_recv().is_ok() {}
    }
}

/// Core Audio, bound on the worker thread.
struct CoreAudio {
    // Declared in release order: the notification client is unregistered in
    // `Drop`, the enumerator goes before the apartment it lives in.
    notifier: DeviceNotifier,
    enumerator: Enumerator,
    mailbox: Arc<Mailbox>,
    _apartment: Apartment,
}

/// One bound endpoint: unregisters its volume callback, then releases the
/// callback and the interface.
struct Binding {
    volume: EndpointVolume,
    callback: VolumeCallback,
}

impl Drop for Binding {
    fn drop(&mut self) {
        self.volume.unregister(&self.callback);
    }
}

impl CoreAudio {
    fn open(mailbox: &Arc<Mailbox>) -> Result<Self, Code> {
        let apartment = Apartment::enter()?;
        let enumerator = Enumerator::create()?;
        let sink = Arc::clone(mailbox);
        // Managed's registered roles are the console role of the render flow.
        let notifier = DeviceNotifier::new(move |flow, role| {
            if flow == RENDER && role == CONSOLE {
                sink.rebind();
            }
        });
        enumerator.register(&notifier)?;
        Ok(Self {
            notifier,
            enumerator,
            mailbox: Arc::clone(mailbox),
            _apartment: apartment,
        })
    }
}

impl Drop for CoreAudio {
    fn drop(&mut self) {
        self.enumerator.unregister(&self.notifier);
    }
}

impl Endpoints for CoreAudio {
    type Binding = Binding;

    fn bind(&mut self, generation: u64) -> Result<Option<(Binding, bool)>, Code> {
        let Some(device) = self.enumerator.default_endpoint(RENDER, CONSOLE)? else {
            return Ok(None);
        };
        let volume = device.volume()?;
        let sink = Arc::clone(&self.mailbox);
        let callback = VolumeCallback::new(move |muted| sink.volume(generation, muted));
        volume.register(&callback)?;
        let binding = Binding { volume, callback };
        // The notification registered first, as managed: a change between the
        // registration and this read is the newer state and is published after.
        let muted = binding.volume.muted()?;
        Ok(Some((binding, muted)))
    }
}

/// A running watch of the default playback endpoint's mute state. Dropping it
/// stops the worker.
#[must_use]
pub struct Watch {
    mailbox: Arc<Mailbox>,
    finished: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

/// Start watching. `publish` is called on the worker thread and on no other;
/// it must not block. Fails with the `HRESULT` of the Core Audio setup that
/// failed, or with the Win32 error of the thread's creation.
pub fn watch_default_render(publish: impl Fn(Event) + Send + 'static) -> Result<Watch, u32> {
    let (mailbox, woken) = Mailbox::new();
    let (opened, opening) = sync_channel::<Result<(), Code>>(1);
    let (done, finished) = sync_channel(1);
    let worker_mailbox = Arc::clone(&mailbox);
    let thread = thread::Builder::new()
        .name("OpenBlade playback mute".into())
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match CoreAudio::open(&worker_mailbox) {
                    Ok(core_audio) => {
                        let _ = opened.send(Ok(()));
                        serve(core_audio, &worker_mailbox, &woken, REBIND_RETRY, &publish);
                        true
                    }
                    Err(code) => {
                        let _ = opened.send(Err(code));
                        false
                    }
                }
            }));
            // A worker that panicked or ended on its own is reported.
            if !matches!(outcome, Ok(false)) && !worker_mailbox.stop.load(Ordering::Acquire) {
                publish(Event::Ended);
            }
            let _ = done.send(());
        })
        .map_err(|error: io::Error| {
            error
                .raw_os_error()
                .map_or(OUT_OF_MEMORY, |code| code as u32)
        })?;
    match opening.recv() {
        Ok(Ok(())) => Ok(Watch {
            mailbox,
            finished,
            thread: Some(thread),
        }),
        Ok(Err(code)) => {
            let _ = thread.join();
            Err(code)
        }
        Err(_) => {
            let _ = thread.join();
            Err(OUT_OF_MEMORY)
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.mailbox.stop();
        let Some(thread) = self.thread.take() else {
            return;
        };
        // Wait for the worker as long as managed does; one still inside Core
        // Audio finishes on its own and releases its own objects.
        if self.finished.recv_timeout(STOP_WAIT).is_ok() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
pub(super) fn stop_for_test(mailbox: &Mailbox) {
    mailbox.stop();
}
