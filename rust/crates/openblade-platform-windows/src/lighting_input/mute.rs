//! The default endpoints' mute state, with its change notification: managed
//! `WindowsCoreAudioMuteStateSource` for the render flow and the console role
//! (`WindowsPlaybackMuteStateSource`) and for the capture flow and every role
//! (`WindowsMicrophoneMuteStateSource`).
//!
//! A worker thread owns every COM object. It registers an endpoint
//! notification client, binds the volume interface of each distinct default
//! endpoint of the watched roles, publishes the mute state its endpoints
//! combine into (see [`playback_state`] and [`microphone_state`]) and each
//! change a volume notification reports, and binds again when the default
//! device of a watched role changes. Core Audio's callbacks only record what
//! they saw in the [`Mailbox`] and wake the worker; they never block and never
//! touch an interface. A state the worker cannot establish is published as
//! unknown, which the role never sends.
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
    collections::HashSet,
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
    Apartment, CAPTURE, COMMUNICATIONS, CONSOLE, Code, Device, DeviceNotifier, EndpointVolume,
    Enumerator, MULTIMEDIA, RENDER, VolumeCallback,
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
    /// The state the watched endpoints combine into, or `None` when it cannot
    /// be established: no default endpoint of a playback watch, a failed bind,
    /// or a notification without data.
    State(Option<bool>),
    /// Binding the default endpoints failed with this `HRESULT`. The worker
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
    /// The newest volume notification of each endpoint of the binding: its
    /// binding generation in the high bits and its state in the low two, or
    /// [`NO_VOLUME`].
    volume: [AtomicU64; MAX_ENDPOINTS],
    wake: SyncSender<()>,
}

/// The most endpoints a binding holds: the default endpoint of each of the
/// three roles, when no two are the same device.
const MAX_ENDPOINTS: usize = 3;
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
                volume: [const { AtomicU64::new(NO_VOLUME) }; MAX_ENDPOINTS],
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

    /// Endpoint `index` of the binding of `generation` reported this state.
    pub(super) fn volume(&self, generation: u64, index: usize, muted: Option<bool>) {
        let Some(slot) = self.volume.get(index) else {
            return;
        };
        let state = match muted {
            Some(true) => MUTED,
            Some(false) => UNMUTED,
            None => UNKNOWN,
        };
        // Latest wins, but never over a newer binding: a late notification of a
        // replaced endpoint must not overwrite the current endpoint's state.
        let _ = slot.try_update(Ordering::AcqRel, Ordering::Acquire, |held| {
            (held == NO_VOLUME || held >> 2 <= generation).then_some(generation << 2 | state)
        });
        self.wake();
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake();
    }

    /// Each endpoint's newest notification, by endpoint index.
    fn take_volumes(&self) -> [Option<(u64, Option<bool>)>; MAX_ENDPOINTS] {
        self.volume.each_ref().map(|slot| {
            let packed = slot.swap(NO_VOLUME, Ordering::AcqRel);
            (packed != NO_VOLUME).then(|| {
                let muted = match packed & 3 {
                    MUTED => Some(true),
                    UNMUTED => Some(false),
                    _ => None,
                };
                (packed >> 2, muted)
            })
        })
    }
}

/// A binding and the initial mute state of each endpoint it holds, in order.
pub(super) type Bound<B> = (B, Vec<bool>);

/// The endpoints the worker binds. The real ones read Core Audio; tests script them.
pub(super) trait Endpoints {
    /// What the bound endpoints hold; dropping it unregisters and releases
    /// every one.
    type Binding;

    /// Bind the distinct default endpoints of the watched roles, registering
    /// each one's volume notifications under `generation` and its index in the
    /// returned states. `None` when there is no endpoint. Each endpoint's
    /// initial mute state comes with the binding.
    fn bind(&mut self, generation: u64) -> Result<Option<Bound<Self::Binding>>, Code>;

    /// The state the bound endpoints' mute states combine into, `None` when
    /// they establish none. Called with no states when there is no endpoint.
    fn combine(&self, states: &[bool]) -> Option<bool>;
}

/// Managed `WindowsPlaybackMuteStateSource`: the one default endpoint's state,
/// and none when there is no endpoint.
pub fn playback_state(states: &[bool]) -> Option<bool> {
    match states {
        [muted] => Some(*muted),
        _ => None,
    }
}

/// Managed `WindowsMicrophoneMuteStateSource.AggregateIndicatorState`: the
/// indicator is on only when at least one endpoint exists and every one is
/// muted. No endpoint is a known state, off.
pub fn microphone_state(states: &[bool]) -> Option<bool> {
    Some(!states.is_empty() && states.iter().all(|muted| *muted))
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
    // The mute state of each bound endpoint, by index.
    let mut states = Vec::new();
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
            states.clear();
            match endpoints.bind(generation) {
                Ok(Some((binding, initial))) => {
                    bound = Some(binding);
                    states = initial;
                    publish(Event::State(endpoints.combine(&states)));
                }
                Ok(None) => publish(Event::State(endpoints.combine(&[]))),
                Err(code) => {
                    publish(Event::BindFailed(code));
                    publish(Event::State(None));
                    due = Some(Instant::now() + retry);
                }
            }
        }
        for (index, notification) in mailbox.take_volumes().into_iter().enumerate() {
            let Some((raised, muted)) = notification else {
                continue;
            };
            if raised != generation || bound.is_none() || index >= states.len() {
                continue;
            }
            // A notification without data is unknown whatever the endpoints
            // held; the next with data combines them again, as managed.
            publish(Event::State(muted.and_then(|muted| {
                states[index] = muted;
                endpoints.combine(&states)
            })));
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
    watched: Watched,
    _apartment: Apartment,
}

/// What a watch follows: the data flow and roles whose default endpoints it
/// binds, and how their states combine.
#[derive(Clone, Copy)]
struct Watched {
    /// The worker thread's name.
    name: &'static str,
    flow: i32,
    roles: &'static [i32],
    combine: fn(&[bool]) -> Option<bool>,
}

impl Watched {
    /// Whether a change of the default endpoint of `role` on `flow` rebinds
    /// this watch.
    fn follows(&self, flow: i32, role: i32) -> bool {
        flow == self.flow && self.roles.contains(&role)
    }
}

/// Managed's playback source: the console role of the render flow.
const PLAYBACK: Watched = Watched {
    name: "OpenBlade playback mute",
    flow: RENDER,
    roles: &[CONSOLE],
    combine: playback_state,
};

/// Managed's microphone source: every role of the capture flow.
const MICROPHONE: Watched = Watched {
    name: "OpenBlade microphone mute",
    flow: CAPTURE,
    roles: &[CONSOLE, MULTIMEDIA, COMMUNICATIONS],
    combine: microphone_state,
};

/// One bound endpoint: unregisters its volume callback, then releases the
/// callback and the interface.
struct Endpoint {
    volume: EndpointVolume,
    callback: VolumeCallback,
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.volume.unregister(&self.callback);
    }
}

/// The bound endpoints. Dropping it releases each in order.
struct Binding(#[allow(dead_code, reason = "held for its release")] Vec<Endpoint>);

impl CoreAudio {
    fn open(watched: Watched, mailbox: &Arc<Mailbox>) -> Result<Self, Code> {
        let apartment = Apartment::enter()?;
        let enumerator = Enumerator::create()?;
        let sink = Arc::clone(mailbox);
        // Managed registers for the watched roles of the watched flow.
        let notifier = DeviceNotifier::new(move |flow, role| {
            if watched.follows(flow, role) {
                sink.rebind();
            }
        });
        enumerator.register(&notifier)?;
        Ok(Self {
            notifier,
            enumerator,
            mailbox: Arc::clone(mailbox),
            watched,
            _apartment: apartment,
        })
    }
}

/// Managed `BindDefaultEndpoints`: bind the default endpoint of each role in
/// turn, skipping a role without one and a device an earlier role bound
/// (compared as `OrdinalIgnoreCase`). `attach` binds one endpoint under its
/// index and reads its state. A failure releases the endpoints bound so far.
/// `None` when no role has an endpoint.
fn bind_distinct<D, E>(
    roles: &[i32],
    mut default: impl FnMut(i32) -> Result<Option<D>, Code>,
    id: impl Fn(&D) -> Result<String, Code>,
    mut attach: impl FnMut(D, usize) -> Result<(E, bool), Code>,
) -> Result<Option<Bound<Vec<E>>>, Code> {
    let mut ids = HashSet::new();
    let (mut endpoints, mut states) = (Vec::new(), Vec::new());
    for &role in roles {
        let Some(device) = default(role)? else {
            continue;
        };
        if !ids.insert(id(&device)?.to_uppercase()) {
            continue;
        }
        let (endpoint, muted) = attach(device, endpoints.len())?;
        endpoints.push(endpoint);
        states.push(muted);
    }
    Ok((!endpoints.is_empty()).then_some((endpoints, states)))
}

/// What endpoint `index` of the binding of `generation` does with a volume
/// notification: it lands in that endpoint's own slot.
fn volume_notifier(
    mailbox: Arc<Mailbox>,
    generation: u64,
    index: usize,
) -> impl Fn(Option<bool>) + Send + Sync + 'static {
    move |muted| mailbox.volume(generation, index, muted)
}

impl Drop for CoreAudio {
    fn drop(&mut self) {
        self.enumerator.unregister(&self.notifier);
    }
}

impl Endpoints for CoreAudio {
    type Binding = Binding;

    fn bind(&mut self, generation: u64) -> Result<Option<(Binding, Vec<bool>)>, Code> {
        let Watched { flow, roles, .. } = self.watched;
        let bound = bind_distinct(
            roles,
            |role| self.enumerator.default_endpoint(flow, role),
            Device::id,
            |device, index| {
                let volume = device.volume()?;
                let callback = VolumeCallback::new(volume_notifier(
                    Arc::clone(&self.mailbox),
                    generation,
                    index,
                ));
                volume.register(&callback)?;
                let endpoint = Endpoint { volume, callback };
                // The notification registered first, as managed: a change
                // between the registration and this read is the newer state
                // and is published after.
                let muted = endpoint.volume.muted()?;
                Ok((endpoint, muted))
            },
        )?;
        Ok(bound.map(|(endpoints, states)| (Binding(endpoints), states)))
    }

    fn combine(&self, states: &[bool]) -> Option<bool> {
        (self.watched.combine)(states)
    }
}

/// A running watch of the default endpoints' mute state. Dropping it stops the
/// worker.
#[must_use]
pub struct Watch {
    mailbox: Arc<Mailbox>,
    finished: Receiver<()>,
    thread: Option<JoinHandle<()>>,
    stop_wait: Duration,
}

/// Which default endpoints a watch follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The console role of the render flow: the playback mute indicator.
    Playback,
    /// Every role of the capture flow: the microphone mute indicator, on when
    /// every distinct default capture endpoint is muted.
    Microphone,
}

impl Source {
    fn watched(self) -> Watched {
        match self {
            Self::Playback => PLAYBACK,
            Self::Microphone => MICROPHONE,
        }
    }
}

/// Start watching `source`. `publish` is called on the worker thread and on no
/// other; it must not block. `opened` is called once on the worker thread when
/// the Core Audio setup has finished, with the `HRESULT` of the step that
/// failed (the watch then ends without an [`Event::Ended`]); it is not called
/// when the setup panics. Returning before the setup finishes lets the caller
/// wait for it without blocking, so a Core Audio that never answers cannot
/// hold up its stop. Fails with the Win32 error of the thread's creation.
pub fn watch_default(
    source: Source,
    publish: impl Fn(Event) + Send + 'static,
    opened: impl FnOnce(Result<(), u32>) + Send + 'static,
) -> Result<Watch, u32> {
    begin(source, CoreAudio::open, publish, opened)
}

/// The watch of `source`: its thread name and the endpoints `open` builds for
/// it. Tests pass their own `open` to see which configuration a source starts.
fn begin<E: Endpoints>(
    source: Source,
    open: impl FnOnce(Watched, &Arc<Mailbox>) -> Result<E, Code> + Send + 'static,
    publish: impl Fn(Event) + Send + 'static,
    opened: impl FnOnce(Result<(), u32>) + Send + 'static,
) -> Result<Watch, u32> {
    let watched = source.watched();
    spawn(
        watched.name,
        move |mailbox| open(watched, mailbox),
        publish,
        opened,
        REBIND_RETRY,
        STOP_WAIT,
    )
}

/// The watch over any endpoints. `open` builds them on the worker thread, as
/// they must live on the thread that uses them.
fn spawn<E: Endpoints>(
    name: &'static str,
    open: impl FnOnce(&Arc<Mailbox>) -> Result<E, Code> + Send + 'static,
    publish: impl Fn(Event) + Send + 'static,
    opened: impl FnOnce(Result<(), u32>) + Send + 'static,
    retry: Duration,
    stop_wait: Duration,
) -> Result<Watch, u32> {
    let (mailbox, woken) = Mailbox::new();
    let (done, finished) = sync_channel(1);
    let worker_mailbox = Arc::clone(&mailbox);
    let thread = thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match open(&worker_mailbox) {
                    Ok(endpoints) => {
                        opened(Ok(()));
                        serve(endpoints, &worker_mailbox, &woken, retry, &publish);
                        true
                    }
                    Err(code) => {
                        opened(Err(code));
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
    Ok(Watch {
        mailbox,
        finished,
        thread: Some(thread),
        stop_wait,
    })
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.mailbox.stop();
        let Some(thread) = self.thread.take() else {
            return;
        };
        // Wait for the worker as long as managed does; one still inside Core
        // Audio finishes on its own and releases its own objects.
        if self.finished.recv_timeout(self.stop_wait).is_ok() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
pub(super) fn stop_for_test(mailbox: &Mailbox) {
    mailbox.stop();
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::AtomicUsize,
        mpsc::{RecvTimeoutError, Sender, channel},
    };

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    // The slot keeps the newest binding's state, whatever order the callbacks run in.
    #[test]
    fn a_late_older_notification_keeps_the_newer_state() {
        let (mailbox, _woken) = Mailbox::new();
        mailbox.volume(2, 0, Some(true));
        mailbox.volume(1, 0, Some(false));
        assert_eq!(mailbox.take_volumes(), [Some((2, Some(true))), None, None]);
    }

    // Each endpoint of the binding has its own slot.
    #[test]
    fn each_endpoints_slot_keeps_its_own_newest_notification() {
        let (mailbox, _woken) = Mailbox::new();
        mailbox.volume(2, 0, Some(true));
        mailbox.volume(1, 1, Some(false));
        mailbox.volume(1, 0, Some(false));
        assert_eq!(
            mailbox.take_volumes(),
            [Some((2, Some(true))), Some((1, Some(false))), None]
        );
        assert_eq!(mailbox.take_volumes(), [None, None, None]);
    }

    // The production configurations.
    #[test]
    fn playback_follows_only_the_console_render_default() {
        for flow in [RENDER, CAPTURE] {
            for role in [CONSOLE, MULTIMEDIA, COMMUNICATIONS] {
                assert_eq!(
                    PLAYBACK.follows(flow, role),
                    flow == RENDER && role == CONSOLE,
                    "{flow} {role}"
                );
            }
        }
    }

    #[test]
    fn the_microphone_follows_every_role_of_the_capture_flow_and_nothing_of_render() {
        for role in [CONSOLE, MULTIMEDIA, COMMUNICATIONS] {
            assert!(MICROPHONE.follows(CAPTURE, role), "{role}");
            assert!(!MICROPHONE.follows(RENDER, role), "{role}");
        }
    }

    #[test]
    fn the_configurations_name_their_flow_roles_and_combination() {
        assert_eq!(PLAYBACK.name, "OpenBlade playback mute");
        assert_eq!((PLAYBACK.flow, PLAYBACK.roles), (RENDER, &[CONSOLE][..]));
        assert_eq!(MICROPHONE.name, "OpenBlade microphone mute");
        assert_eq!(
            (MICROPHONE.flow, MICROPHONE.roles),
            (CAPTURE, &[CONSOLE, MULTIMEDIA, COMMUNICATIONS][..])
        );
        let rows: [&[bool]; 4] = [&[], &[true], &[true, false], &[true, true]];
        let microphone = rows.map(|states| (MICROPHONE.combine)(states));
        assert_eq!(
            microphone,
            [Some(false), Some(true), Some(false), Some(true)]
        );
        let playback = rows.map(|states| (PLAYBACK.combine)(states));
        assert_eq!(playback, [None, Some(true), None, None]);
    }

    type Seen = Arc<std::sync::Mutex<Vec<&'static str>>>;

    /// An `open` that records the configuration it is asked for and fails.
    fn spy() -> (
        Seen,
        impl FnOnce(Watched, &Arc<Mailbox>) -> Result<Fake, Code> + Send + 'static,
    ) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        (seen, move |watched: Watched, _: &Arc<Mailbox>| {
            record.lock().unwrap().push(watched.name);
            Err(0x8889_0004)
        })
    }

    #[test]
    fn each_source_starts_its_own_configuration() {
        for (source, name) in [
            (Source::Playback, "OpenBlade playback mute"),
            (Source::Microphone, "OpenBlade microphone mute"),
        ] {
            let (seen, open) = spy();
            let (done, opened) = channel();
            let watch = begin(
                source,
                open,
                |_| (),
                move |result| done.send(result).unwrap(),
            )
            .unwrap();
            assert_eq!(opened.recv_timeout(WAIT).unwrap(), Err(0x8889_0004));
            drop(watch);
            assert_eq!(*seen.lock().unwrap(), [name]);
        }
    }

    // A volume notification lands in its endpoint's own slot.
    #[test]
    fn the_volume_notifier_of_each_endpoint_fills_that_endpoints_slot() {
        let (mailbox, _woken) = Mailbox::new();
        for (index, muted) in [(2, true), (0, false), (1, true)] {
            volume_notifier(Arc::clone(&mailbox), 4, index)(Some(muted));
        }
        assert_eq!(
            mailbox.take_volumes(),
            [
                Some((4, Some(false))),
                Some((4, Some(true))),
                Some((4, Some(true)))
            ]
        );
        volume_notifier(Arc::clone(&mailbox), 5, 1)(None);
        assert_eq!(mailbox.take_volumes(), [None, Some((5, None)), None]);
    }

    /// Counts the bindings that are alive.
    struct Counted(Arc<AtomicUsize>);

    impl Counted {
        fn new(live: &Arc<AtomicUsize>) -> Self {
            live.fetch_add(1, Ordering::SeqCst);
            Self(Arc::clone(live))
        }
    }

    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    struct Fake {
        live: Arc<AtomicUsize>,
        panics: bool,
        /// The bind says it began, then waits for the release before it
        /// returns, as a Core Audio that is slow.
        hold: Option<(Sender<()>, Receiver<()>)>,
    }

    impl Endpoints for Fake {
        type Binding = Counted;

        fn bind(&mut self, _generation: u64) -> Result<Option<(Counted, Vec<bool>)>, Code> {
            assert!(!self.panics, "the bind panics");
            if let Some((began, release)) = self.hold.take() {
                let _ = began.send(());
                let _ = release.recv();
            }
            Ok(Some((Counted::new(&self.live), vec![true])))
        }

        fn combine(&self, states: &[bool]) -> Option<bool> {
            playback_state(states)
        }
    }

    struct Started {
        watch: Watch,
        events: Receiver<Event>,
        opened: Receiver<Result<(), u32>>,
        live: Arc<AtomicUsize>,
    }

    fn start(
        panics: bool,
        hold: Option<(Sender<()>, Receiver<()>)>,
        stop_wait: Duration,
    ) -> Started {
        let live = Arc::default();
        let (events_tx, events) = channel();
        let (opened_tx, opened) = channel();
        let fake = Fake {
            live: Arc::clone(&live),
            panics,
            hold,
        };
        let watch = spawn(
            "test",
            move |_| Ok(fake),
            move |event| {
                let _ = events_tx.send(event);
            },
            move |result| {
                let _ = opened_tx.send(result);
            },
            Duration::from_millis(30),
            stop_wait,
        )
        .expect("the worker starts");
        Started {
            watch,
            events,
            opened,
            live,
        }
    }

    /// Everything the worker published until it ended, which closes the channel.
    fn until_ended(events: &Receiver<Event>) -> Vec<Event> {
        let mut seen = Vec::new();
        loop {
            match events.recv_timeout(WAIT) {
                Ok(event) => seen.push(event),
                Err(RecvTimeoutError::Disconnected) => return seen,
                Err(RecvTimeoutError::Timeout) => panic!("the worker did not end: {seen:?}"),
            }
        }
    }

    #[test]
    fn a_worker_that_panics_is_reported_as_ended() {
        let started = start(true, None, STOP_WAIT);
        assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
        assert_eq!(until_ended(&started.events), [Event::Ended]);
    }

    #[test]
    fn a_stopped_watch_ends_without_ended_and_releases_its_endpoint() {
        let started = start(false, None, STOP_WAIT);
        assert_eq!(
            started.events.recv_timeout(WAIT),
            Ok(Event::State(Some(true)))
        );
        assert_eq!(started.live.load(Ordering::SeqCst), 1);
        drop(started.watch);
        // The drop waited for the worker: it is over and published nothing more.
        assert_eq!(until_ended(&started.events), []);
        assert_eq!(started.live.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_worker_stuck_in_core_audio_is_left_after_the_stop_wait_and_finishes_alone() {
        let (release, held) = channel();
        let (began_tx, began) = channel();
        let started = start(false, Some((began_tx, held)), Duration::from_millis(50));
        assert_eq!(started.opened.recv_timeout(WAIT), Ok(Ok(())));
        // Stop only once the worker is inside the bind; a worker that has not
        // reached it yet would see the stop first and never bind.
        assert_eq!(began.recv_timeout(WAIT), Ok(()));
        let begun = Instant::now();
        drop(started.watch);
        assert!(begun.elapsed() < Duration::from_secs(2), "the drop gave up");
        // Core Audio answers late: the worker binds, sees the stop and releases
        // what it bound by itself, without reporting an end.
        release.send(()).unwrap();
        assert_eq!(until_ended(&started.events), [Event::State(Some(true))]);
        assert_eq!(started.live.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_failed_open_reports_its_code_and_ends_without_ended() {
        let live: Arc<AtomicUsize> = Arc::default();
        let (events_tx, events) = channel();
        let (opened_tx, opened) = channel();
        let made = Arc::clone(&live);
        let watch = spawn(
            "test",
            move |_| -> Result<Fake, Code> {
                // Whatever the setup made before it failed is released with it.
                let _partial = Counted::new(&made);
                Err(0x8889_0004)
            },
            move |event| {
                let _ = events_tx.send(event);
            },
            move |result| {
                let _ = opened_tx.send(result);
            },
            REBIND_RETRY,
            STOP_WAIT,
        )
        .expect("the worker starts");
        assert_eq!(opened.recv_timeout(WAIT), Ok(Err(0x8889_0004)));
        assert_eq!(until_ended(&events), []);
        assert_eq!(live.load(Ordering::SeqCst), 0);
        drop(watch);
    }

    /// A default endpoint per role by device id, `None` for a role without one.
    type Defaults = [Option<&'static str>; 3];
    type Attached = (Counted, String);

    /// Binds `defaults` through `bind_distinct`, naming each attached endpoint
    /// `id@index`, with `live` counting the endpoints not yet released.
    fn attach_all(
        defaults: Defaults,
        live: &Arc<AtomicUsize>,
        fail_at: Option<usize>,
    ) -> Result<Option<Bound<Vec<Attached>>>, Code> {
        bind_distinct(
            &[0, 1, 2],
            |role| Ok(defaults[role as usize]),
            |device: &&str| Ok((*device).to_owned()),
            |device, index| {
                if fail_at == Some(index) {
                    return Err(0x8889_0004);
                }
                Ok((
                    (Counted::new(live), format!("{device}@{index}")),
                    index == 0,
                ))
            },
        )
    }

    fn names(bound: &[(Counted, String)]) -> Vec<&str> {
        bound.iter().map(|(_, name)| name.as_str()).collect()
    }

    #[test]
    fn roles_that_share_a_default_device_bind_it_once_in_role_order() {
        let live = Arc::default();
        // Ids compare as OrdinalIgnoreCase: the second role is the first's device.
        let (bound, states) = attach_all([Some("{A}"), Some("{a}"), Some("{B}")], &live, None)
            .unwrap()
            .unwrap();
        assert_eq!(names(&bound), ["{A}@0", "{B}@1"]);
        assert_eq!(states, [true, false]);
        assert_eq!(live.load(Ordering::SeqCst), 2);
        let (bound, _) = attach_all([Some("{A}"), Some("{A}"), Some("{A}")], &live, None)
            .unwrap()
            .unwrap();
        assert_eq!(names(&bound), ["{A}@0"]);
    }

    #[test]
    fn a_role_without_a_default_endpoint_is_skipped_and_none_binds_nothing() {
        let live = Arc::default();
        let (bound, _) = attach_all([None, Some("{A}"), None], &live, None)
            .unwrap()
            .unwrap();
        assert_eq!(names(&bound), ["{A}@0"]);
        assert!(
            attach_all([None, None, None], &live, None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_failed_endpoint_releases_the_endpoints_bound_before_it() {
        let live: Arc<AtomicUsize> = Arc::default();
        let failed = attach_all([Some("{A}"), Some("{B}"), Some("{C}")], &live, Some(2));
        assert_eq!(failed.err(), Some(0x8889_0004));
        assert_eq!(live.load(Ordering::SeqCst), 0);
        // A failure of the device's own lookups is a failed bind too.
        let id_failed = bind_distinct(
            &[0, 1],
            |_| Ok(Some(())),
            |(): &()| Err::<String, _>(7),
            |(), _| Ok((Counted::new(&live), true)),
        );
        assert_eq!(id_failed.err(), Some(7));
        let lookup_failed = bind_distinct(
            &[0, 1],
            |role| if role == 0 { Ok(Some(())) } else { Err(9) },
            |(): &()| Ok("{A}".to_owned()),
            |(), _| Ok((Counted::new(&live), true)),
        );
        assert_eq!(lookup_failed.err(), Some(9));
        assert_eq!(live.load(Ordering::SeqCst), 0);
    }
}
