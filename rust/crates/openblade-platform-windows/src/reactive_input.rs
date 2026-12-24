//! The current-user keyboard input sink of the native Session Agent: managed
//! `WindowsReactiveKeyboardSource` without its hooks, serving every Agent role
//! that needs Raw Input.
//!
//! A worker thread owns a message-only window registered for keyboard Raw
//! Input with `RIDEV_INPUTSINK`, so it sees every key whatever window has the
//! focus, and with `RIDEV_DEVNOTIFY`, so it hears every keyboard arrive and
//! leave. Raw Input only observes: no key is delayed, changed or consumed, and
//! the sink shares nothing with a low-level keyboard hook. The window, the
//! registration and their release all belong to the worker thread.
//!
//! # One sink, several subscribers
//!
//! Windows keeps one Raw Input registration per process and usage, and
//! `RIDEV_REMOVE` removes it for the whole process, so the process has one sink
//! and every role subscribes to it. The first subscriber starts the sink, a
//! later one joins it, and the registration is removed only after the last
//! subscriber has left. A subscriber that needs Raw HID reports
//! ([`Interest::KEYS_AND_HID`]) adds managed's two page-only registrations,
//! Generic Desktop and Consumer, to the same window, and they are removed again
//! when the last such subscriber leaves, while the keyboard registration stays
//! for whoever remains. Both changes are made by the worker thread, on a posted
//! message, so no subscriber calls Raw Input registration and no lock is held
//! across it. HID packets are not even read while nobody wants them.
//!
//! Each subscriber names its own devices. A packet comes from a device handle,
//! which the worker resolves to its device name once for all subscribers and
//! hands to each subscriber's `classify`; a packet of a device a subscriber does
//! not name never reaches it, and a packet that carries no device (`SendInput`)
//! is never resolved at all. The name is kept per handle and forgotten when
//! Windows reports that device arriving or leaving, because a handle can be
//! replaced across sleep, a reconnect or a driver restart. A failed name query
//! is not kept: it is no evidence that the device is foreign, so the next packet
//! asks again. Keys carry a `QueryPerformanceCounter` timestamp taken as the
//! packet is handled.
//!
//! A subscriber may also ask to hear when the sink caught up
//! ([`watch_keyboards_caught_up`]): after each message the loop dispatched
//! with no Raw Input left queued for the window, as managed
//! `WindowsReactiveKeyboardSource` calls `ObserveKeyboardInputCaughtUp`, so
//! every packet Windows delivered before has been handed to it.
//!
//! Callbacks run on the worker thread, one subscriber after another, and must
//! not block or drop their own [`Watch`]. A panic in one ends that subscriber
//! alone, with [`Event::Ended`]; the others go on.
//!
//! Dropping the last [`Watch`] asks the worker to close its window, which ends
//! the loop, and waits up to [`STOP_WAIT`] for it. A worker that is stuck, in
//! the loop or in the Win32 setup, is left to finish alone: it releases the
//! registration and the window itself, on its own thread, the moment it
//! returns, and a worker that was asked to stop before its setup finished never
//! starts the loop. Nothing the worker owns is released from another thread. A
//! panic in the worker is caught; it ends every subscriber, which each report
//! [`Event::Ended`].
use std::{
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[cfg(test)]
mod tests;
mod win32;

#[cfg(feature = "default-fn-layer")]
pub use win32::device_named;
#[cfg(feature = "default-fn-layer")]
pub(crate) use win32::device_path;

/// A failed Win32 call: its `GetLastError`.
pub type Code = u32;

/// `ERROR_BUSY`: another sink of this process still holds the keyboard Raw
/// Input registration. The caller retries.
const BUSY: Code = 170;

/// Who owns the process-wide keyboard (usage 1/6) Raw Input registration.
/// Windows keeps one registration per process and usage, and `RIDEV_REMOVE`
/// removes it for the whole process, so two sinks, or this one and any other
/// user of that usage, cannot both hold it. A sink takes the owner before it
/// registers and gives it back only after its own removal. A worker that a
/// stop detached while it was stuck still holds it until it returns, and a
/// successor that wants it fails with [`BUSY`] and is retried, instead of
/// registering under a worker that will then remove the successor's entry.
/// Any other component of the Agent that registers keyboard 1/6 must go
/// through this owner, which in practice means subscribing to the sink.
type Owner = &'static AtomicBool;

static KEYBOARD_INPUT: AtomicBool = AtomicBool::new(false);

/// The one sink of the process.
static HUB: Hub = Hub::new();

/// Managed `ShutdownTimeout`.
pub const STOP_WAIT: Duration = Duration::from_secs(5);

/// `E_OUTOFMEMORY`, for a worker that cannot be created.
const OUT_OF_MEMORY: u32 = 0x8007_000E;

/// `ERROR_OPERATION_ABORTED`, for a request the ending worker could not serve.
const ABORTED: Code = 995;

/// A Raw Input device handle. Zero is no device: a packet from `SendInput`.
type Device = usize;

/// The most bytes of one Raw HID report an event carries: the first ones of a
/// longer report, as managed `ProcessHid` copies the whole Razer-key
/// snapshot (`SynapseRazerKeyReport.MaximumLength`) because the Fn-layer
/// decoders scan every slot of it. It is the decoders' own bound, so no
/// report reaches them longer than they accept.
pub const REPORT_BYTES: usize = openblade_domain::special_keys::RAZER_KEY_REPORT_MAX;
const _: () = assert!(REPORT_BYTES <= u8::MAX as usize);

/// The first bytes of one Raw HID report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Report {
    bytes: [u8; REPORT_BYTES],
    len: u8,
}

impl Report {
    /// The first [`REPORT_BYTES`] bytes of `report`.
    pub fn new(report: &[u8]) -> Self {
        let len = report.len().min(REPORT_BYTES);
        let mut bytes = [0; REPORT_BYTES];
        bytes[..len].copy_from_slice(&report[..len]);
        Self {
            bytes,
            len: len as u8,
        }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

/// What a subscriber wants to hear.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Interest {
    /// Raw HID reports, with the resets that make the caller's knowledge of
    /// them doubtful: a failed packet and a device that arrived or left.
    pub hid: bool,
}

impl Interest {
    /// Keyboard packets only.
    pub const KEYS: Self = Self { hid: false };
    /// Keyboard packets, Raw HID reports and resets.
    pub const KEYS_AND_HID: Self = Self { hid: true };
}

/// One key packet of a device the caller named.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Key<D> {
    /// What the caller's `classify` made of the device name.
    pub device: D,
    /// `RAWKEYBOARD.MakeCode`.
    pub make_code: u16,
    /// `RAWKEYBOARD.Flags`.
    pub flags: u16,
    /// `RAWKEYBOARD.VKey`.
    pub virtual_key: u16,
    /// `GetMessageTime` of the packet, which a low-level hook's `time` for the
    /// same edge equals.
    pub message_time: u32,
    /// `QueryPerformanceCounter` as the packet was handled.
    pub observed: i64,
}

/// One Raw HID report of a device the caller named.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hid<D> {
    pub device: D,
    /// The Raw Input device the report came from, by its handle: the same
    /// collection until [`Reset::DeviceChanged`]. Never zero.
    pub handle: u64,
    pub report: Report,
}

/// Why what a caller learned from the reports may no longer hold.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reset {
    /// A packet could not be read or was malformed, so a transition may have
    /// been missed.
    PacketFailed,
    /// A device arrived or left, so device handles and held keys may no longer
    /// mean what they did.
    DeviceChanged,
    /// The session was locked, unlocked, connected or disconnected, or the
    /// system resumed, so no key state from before can be trusted.
    Session,
}

/// What the watch reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event<D> {
    Key(Key<D>),
    /// Only for [`Interest::KEYS_AND_HID`].
    Hid(Hid<D>),
    /// Only for [`Interest::KEYS_AND_HID`].
    Reset(Reset),
    /// The worker ended without being asked to stop, or failed, or this
    /// subscriber's callback panicked.
    Ended,
}

/// What a message loop delivers to the dispatcher.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Input {
    /// A keyboard packet: `WM_INPUT` of type `RIM_TYPEKEYBOARD`.
    Key {
        device: Device,
        make_code: u16,
        flags: u16,
        virtual_key: u16,
        time: u32,
    },
    /// One report of a `RIM_TYPEHID` packet.
    Hid { device: Device, report: Report },
    /// A packet that could not be read or was malformed. Device zero is a
    /// packet whose header could not be read at all.
    Lost { device: Device },
    /// `WM_INPUT_DEVICE_CHANGE`: this device arrived or left.
    DeviceChange(Device),
    /// The session or the power state changed: `WM_WTSSESSION_CHANGE` or a
    /// resume.
    Session,
    /// A subscriber asked the worker to change the HID registrations.
    Registrations,
    /// The loop dispatched a message and no Raw Input remains queued.
    CaughtUp,
}

/// How the message loop of one sink is reached from another thread.
type Waker = Box<dyn Fn() + Send + Sync>;

/// What a message to the window asks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Post {
    /// End the loop.
    Close,
    /// Look at the HID registrations.
    Registrations,
}

/// Posts a message to a window, from any thread.
type Poster = Arc<dyn Fn(isize, Post) + Send + Sync>;

/// Adds (`true`) or removes (`false`) the page-only HID registrations for a
/// window. Called on the worker thread only.
type Registrar = Arc<dyn Fn(isize, bool) -> Result<(), Code> + Send + Sync>;

/// The Win32 calls of one sink, one step each, so the lifecycle runs against a
/// script. Every method except `poster` runs on the worker
/// thread that owns the window, in the order `Window` calls them.
trait Win32 {
    /// Register the window class.
    fn register_class(&mut self) -> Result<(), Code>;
    /// Create the message-only window and return its handle.
    fn create_window(&mut self) -> Result<isize, Code>;
    /// Register the window for keyboard Raw Input.
    fn register_input(&mut self, window: isize) -> Result<(), Code>;
    /// Run the message loop until it is asked to end, handing every input to
    /// `on`. An error is a loop that failed, or one whose callback panicked.
    fn pump(&mut self, on: &mut dyn FnMut(Input)) -> Result<(), Code>;
    /// Remove the Raw Input registration, the page-only HID entries too when
    /// `hid` says they were added.
    fn remove_input(&mut self, hid: bool);
    /// Destroy the window.
    fn destroy_window(&mut self, window: isize);
    /// Remove the window class.
    fn unregister_class(&mut self);
    /// How another thread asks a window's loop to end.
    fn poster(&self) -> Poster;
    /// How the worker adds or removes the page-only HID registrations of a
    /// window. Adding replaces nothing and removing leaves the keyboard alone.
    fn hid_registrar(&self) -> Registrar;
}

/// One sink window. It remembers what it holds, so that `close` releases
/// exactly that, whichever step of `open` failed.
struct Window<A: Win32> {
    api: A,
    /// The window, for the waker: empty before the window exists and from the
    /// moment it is about to be destroyed, so a stop can never post to a
    /// window that is gone.
    handle: Arc<Mutex<Option<isize>>>,
    class: bool,
    /// This window holds the process-wide registration owner.
    owned: bool,
    registered: bool,
    /// The page-only HID entries were added, by this worker or by a subscriber
    /// that joined later. Read only once the sink no longer takes subscribers.
    hid: Arc<AtomicBool>,
    owner: Owner,
}

impl<A: Win32> Window<A> {
    fn new(api: A, owner: Owner) -> Self {
        Self {
            api,
            handle: Arc::new(Mutex::new(None)),
            class: false,
            owned: false,
            registered: false,
            hid: Arc::new(AtomicBool::new(false)),
            owner,
        }
    }

    fn handle(&self) -> MutexGuard<'_, Option<isize>> {
        self.handle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Create the sink window and register it for keyboard Raw Input, on the
    /// calling thread. A failed step releases the steps before it. Returns
    /// how to end the loop from another thread.
    fn open(&mut self) -> Result<Waker, Code> {
        let opened = self.create();
        if opened.is_err() {
            self.close();
        }
        opened?;
        let (handle, poster) = (Arc::clone(&self.handle), self.api.poster());
        Ok(Box::new(move || {
            let held = handle.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(window) = *held {
                poster(window, Post::Close);
            }
        }))
    }

    fn create(&mut self) -> Result<(), Code> {
        self.api.register_class()?;
        self.class = true;
        let window = self.api.create_window()?;
        *self.handle() = Some(window);
        // Only one sink of the process may hold the registration.
        if self
            .owner
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(BUSY);
        }
        self.owned = true;
        self.api.register_input(window)?;
        self.registered = true;
        Ok(())
    }

    fn pump(&mut self, on: &mut dyn FnMut(Input)) -> Result<(), Code> {
        self.api.pump(on)
    }

    /// Unregister the Raw Input, destroy the window and remove its class, on
    /// the thread that created them, each only if it was made. Safe to call
    /// again.
    fn close(&mut self) {
        // No later stop may post to the window that is about to go.
        let window = self.handle().take();
        if std::mem::take(&mut self.registered) {
            self.api
                .remove_input(self.hid.swap(false, Ordering::AcqRel));
        }
        // Given back only after this window's own removal.
        if std::mem::take(&mut self.owned) {
            self.owner.store(false, Ordering::Release);
        }
        if let Some(window) = window {
            self.api.destroy_window(window);
        }
        if std::mem::take(&mut self.class) {
            self.api.unregister_class();
        }
    }
}

/// Releases the window on the thread that owns it, on every way out of the
/// worker, a panic included. The sink stops taking subscribers first, so none
/// can add a registration that the removal would then miss.
struct Closing<A: Win32>(Window<A>, Arc<Shared>);

impl<A: Win32> Drop for Closing<A> {
    fn drop(&mut self) {
        self.1.close_to_subscribers();
        self.0.close();
    }
}

/// The device names the worker has resolved, shared by every subscriber.
struct Names<'a> {
    resolve: &'a mut dyn FnMut(Device) -> Result<Option<String>, Code>,
    known: &'a mut HashMap<Device, Option<Arc<str>>>,
}

/// What a device handle is called.
enum Name {
    /// The query failed: no evidence about the device, ask again next time.
    Unreadable,
    /// No name, or one too long: no keyboard of ours.
    Foreign,
    Path(Arc<str>),
}

impl Names<'_> {
    fn name(&mut self, device: Device) -> Name {
        if let Some(known) = self.known.get(&device) {
            return known
                .as_ref()
                .map_or(Name::Foreign, |path| Name::Path(Arc::clone(path)));
        }
        let Ok(resolved) = (self.resolve)(device) else {
            return Name::Unreadable;
        };
        let path = resolved.map(Arc::<str>::from);
        self.known.insert(device, path.clone());
        path.map_or(Name::Foreign, Name::Path)
    }
}

/// One subscriber, as the worker drives it.
trait Listener: Send {
    fn input(&mut self, input: Input, names: &mut Names<'_>, clock: fn() -> i64);
    fn ended(&mut self);
}

/// A subscriber's naming of a device, from its name.
type Classify<D> = Box<dyn Fn(&str) -> Option<D> + Send>;

/// A subscriber's callback.
type Publish<D> = Box<dyn Fn(Event<D>) + Send>;

/// A subscriber's caught-up callback.
type CaughtUp = Box<dyn Fn() + Send>;

/// Turns inputs into events of the devices one subscriber named.
struct Typed<D> {
    interest: Interest,
    classify: Classify<D>,
    publish: Publish<D>,
    caught_up: Option<CaughtUp>,
    /// The decision per device handle: `None` is a device not named.
    known: HashMap<Device, Option<D>>,
}

impl<D: Copy> Typed<D> {
    fn decide(&mut self, device: Device, names: &mut Names<'_>) -> Option<D> {
        // `SendInput` packets carry no device: nothing real pressed them.
        if device == 0 {
            return None;
        }
        if let Some(known) = self.known.get(&device) {
            return *known;
        }
        // A failed query is retried with the next packet.
        let decision = match names.name(device) {
            Name::Unreadable => return None,
            Name::Foreign => None,
            Name::Path(path) => (self.classify)(&path),
        };
        self.known.insert(device, decision);
        decision
    }
}

impl<D: Copy + Send> Listener for Typed<D> {
    fn input(&mut self, input: Input, names: &mut Names<'_>, clock: fn() -> i64) {
        match input {
            Input::DeviceChange(device) => {
                // Only a device this subscriber names is its concern: a mouse or
                // a headset arriving says nothing about its keyboard. One that
                // left was known; one that arrived is named now.
                let was = self.known.remove(&device).flatten().is_some();
                let is = self.interest.hid && self.decide(device, names).is_some();
                if self.interest.hid && (was || is) {
                    (self.publish)(Event::Reset(Reset::DeviceChanged));
                }
            }
            Input::Session if self.interest.hid => (self.publish)(Event::Reset(Reset::Session)),
            Input::CaughtUp => {
                if let Some(caught_up) = &self.caught_up {
                    caught_up();
                }
            }
            Input::Session | Input::Registrations => {}
            Input::Key {
                device,
                make_code,
                flags,
                virtual_key,
                time,
            } => {
                if let Some(device) = self.decide(device, names) {
                    (self.publish)(Event::Key(Key {
                        device,
                        make_code,
                        flags,
                        virtual_key,
                        message_time: time,
                        observed: clock(),
                    }));
                }
            }
            Input::Hid { device, report } if self.interest.hid => {
                let handle = device as u64;
                if let Some(device) = self.decide(device, names) {
                    (self.publish)(Event::Hid(Hid {
                        device,
                        handle,
                        report,
                    }));
                }
            }
            Input::Lost { device } if self.interest.hid => {
                if device == 0 || self.decide(device, names).is_some() {
                    (self.publish)(Event::Reset(Reset::PacketFailed));
                }
            }
            Input::Hid { .. } | Input::Lost { .. } => {}
        }
    }

    fn ended(&mut self) {
        (self.publish)(Event::Ended);
    }
}

/// One subscriber of the sink.
struct Entry {
    id: u64,
    interest: Interest,
    listener: Mutex<Box<dyn Listener>>,
}

impl Entry {
    fn listener(&self) -> MutexGuard<'_, Box<dyn Listener>> {
        self.listener.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How a subscriber learns the sink's setup.
type Opened = Box<dyn FnOnce(Result<(), Code>) + Send>;

/// A subscriber that joined before the setup finished. It is answered even if
/// it left meanwhile, as a watch that is stopped during its setup is.
struct Pending {
    id: u64,
    hid: bool,
    opened: Opened,
}

/// What the answer to a joining subscriber is, and when.
type Answer = Option<(Opened, Result<(), Code>)>;

/// Where the sink's setup stands.
enum Setup {
    Pending,
    /// The window exists and the keyboard registration is in place.
    Open {
        window: isize,
        registrar: Registrar,
        poster: Poster,
    },
}

/// A subscriber that joined an open sink and needs the HID registrations, which
/// the worker makes.
struct HidRequest {
    id: u64,
    opened: Opened,
}

struct State {
    entries: Arc<Vec<Arc<Entry>>>,
    pending: Vec<Pending>,
    hid_requests: Vec<HidRequest>,
    setup: Setup,
    /// The sink takes no more subscribers: the last one left, the setup
    /// failed, or the worker is ending.
    closing: bool,
    next_id: u64,
}

/// What the worker and its subscribers share.
struct Shared {
    state: Mutex<State>,
    control: Control,
    /// Whether the page-only HID entries are registered.
    hid_registered: Arc<AtomicBool>,
    /// Some subscriber wants Raw HID reports, so the loop reads them.
    hid_wanted: Arc<AtomicBool>,
    /// The worker, for the last subscriber's stop.
    worker: Mutex<Option<Worker>>,
}

struct Worker {
    finished: Receiver<()>,
    thread: JoinHandle<()>,
}

impl Shared {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                entries: Arc::new(Vec::new()),
                pending: Vec::new(),
                hid_requests: Vec::new(),
                setup: Setup::Pending,
                closing: false,
                next_id: 0,
            }),
            control: Control {
                stop: AtomicBool::new(false),
                waker: Mutex::new(None),
            },
            hid_registered: Arc::new(AtomicBool::new(false)),
            hid_wanted: Arc::new(AtomicBool::new(false)),
            worker: Mutex::new(None),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn entries(&self) -> Arc<Vec<Arc<Entry>>> {
        Arc::clone(&self.state().entries)
    }

    /// Whether this sink can still take a subscriber.
    fn joinable(&self) -> bool {
        !self.state().closing
    }

    fn set_entries(&self, state: &mut State, entries: Vec<Arc<Entry>>) {
        self.hid_wanted.store(
            entries.iter().any(|entry| entry.interest.hid),
            Ordering::Release,
        );
        state.entries = Arc::new(entries);
    }

    fn remove(&self, state: &mut State, id: u64) {
        let kept = state
            .entries
            .iter()
            .filter(|entry| entry.id != id)
            .cloned()
            .collect();
        self.set_entries(state, kept);
    }

    /// Add a subscriber. A sink that no longer takes subscribers hands the
    /// listener back. Otherwise the answer is how the subscriber's `opened`
    /// is to be called once the caller has released every lock: at once, for
    /// a sink that is open, or by the worker, when the setup finishes.
    fn join(
        &self,
        interest: Interest,
        listener: Box<dyn Listener>,
        opened: Opened,
    ) -> Result<(u64, Answer), (Box<dyn Listener>, Opened)> {
        let mut state = self.state();
        if state.closing {
            return Err((listener, opened));
        }
        let id = state.next_id;
        state.next_id += 1;
        let mut nudge = None;
        let open = match &state.setup {
            Setup::Open { window, poster, .. } => Some((*window, Arc::clone(poster))),
            Setup::Pending => None,
        };
        let answer = match open {
            None => {
                state.pending.push(Pending {
                    id,
                    hid: interest.hid,
                    opened,
                });
                None
            }
            Some((window, poster)) => {
                if !interest.hid || self.hid_registered.load(Ordering::Acquire) {
                    Some((opened, Ok(())))
                } else {
                    // The worker adds the registrations and answers.
                    state.hid_requests.push(HidRequest { id, opened });
                    nudge = Some((window, poster));
                    None
                }
            }
        };
        let mut entries = state.entries.as_ref().clone();
        entries.push(Arc::new(Entry {
            id,
            interest,
            listener: Mutex::new(listener),
        }));
        self.set_entries(&mut state, entries);
        drop(state);
        if let Some((window, poster)) = nudge {
            poster(window, Post::Registrations);
        }
        Ok((id, answer))
    }

    /// The sink takes no more subscribers. Called by the worker before it
    /// removes anything, so no registration can be added behind the removal.
    fn close_to_subscribers(&self) {
        let mut state = self.state();
        state.closing = true;
        state.setup = Setup::Pending;
    }

    /// Whether this removal left the sink with nobody, which closes it.
    fn close_if_empty(state: &mut State) -> bool {
        let last = state.entries.is_empty() && !state.closing;
        if last {
            state.closing = true;
        }
        last
    }

    /// A subscriber ends, by its own drop. The last one stops the sink and
    /// waits for it.
    fn leave(&self, id: u64, stop_wait: Duration) {
        let (last, release) = {
            let mut state = self.state();
            self.remove(&mut state, id);
            let release = self.hid_unwanted(&state);
            (Self::close_if_empty(&mut state), release)
        };
        if !last {
            if release {
                self.nudge();
            }
            return;
        }
        self.control.request_stop();
        let Some(worker) = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        // Wait for the worker as long as managed does; one still inside Win32
        // finishes on its own and releases its own window.
        if worker.finished.recv_timeout(stop_wait).is_ok() {
            let _ = worker.thread.join();
        }
    }

    /// A subscriber whose callback panicked ends alone. If it was the last,
    /// so does the sink.
    fn fail(&self, entry: &Entry) {
        let (last, release) = {
            let mut state = self.state();
            self.remove(&mut state, entry.id);
            let release = self.hid_unwanted(&state);
            (Self::close_if_empty(&mut state), release)
        };
        let _ = catch_unwind(AssertUnwindSafe(|| entry.listener().ended()));
        if last {
            self.control.request_stop();
        } else if release {
            self.nudge();
        }
    }

    /// The page-only entries are registered and nobody wants them any more.
    fn hid_unwanted(&self, state: &State) -> bool {
        self.hid_registered.load(Ordering::Acquire)
            && !state.entries.iter().any(|entry| entry.interest.hid)
    }

    /// [`Self::nudge`] for a caller that holds the state lock.
    fn nudge_locked(&self, state: &State) {
        if let Setup::Open { window, poster, .. } = &state.setup {
            poster(*window, Post::Registrations);
        }
    }

    /// Ask the worker to look at the HID registrations.
    fn nudge(&self) {
        let target = match &self.state().setup {
            Setup::Open { window, poster, .. } => Some((*window, Arc::clone(poster))),
            Setup::Pending => None,
        };
        if let Some((window, poster)) = target {
            poster(window, Post::Registrations);
        }
    }

    /// Make the HID registrations match what the subscribers want, on the worker
    /// thread and with no lock held across the call, and answer the
    /// subscribers that waited for it.
    fn service_registrations(&self) {
        let (action, requests, window, registrar) = {
            let mut state = self.state();
            let Setup::Open {
                window, registrar, ..
            } = &state.setup
            else {
                return;
            };
            let (window, registrar) = (*window, Arc::clone(registrar));
            let requests = std::mem::take(&mut state.hid_requests);
            let wanted = state.entries.iter().any(|entry| entry.interest.hid);
            let registered = self.hid_registered.load(Ordering::Acquire);
            let action = if wanted && !registered {
                Some(true)
            } else if !wanted && registered {
                // A subscriber that joins from here on asks again.
                self.hid_registered.store(false, Ordering::Release);
                Some(false)
            } else {
                None
            };
            (action, requests, window, registrar)
        };
        let result = action.map_or(Ok(()), |on| registrar(window, on));
        if action == Some(true) {
            if result.is_ok() {
                // The last HID subscriber may have left while the entries were
                // being added: nobody would remove them later.
                let state = self.state();
                if state.entries.iter().any(|entry| entry.interest.hid) {
                    self.hid_registered.store(true, Ordering::Release);
                } else {
                    drop(state);
                    let _ = registrar(window, false);
                }
            } else {
                let mut state = self.state();
                for request in &requests {
                    self.remove(&mut state, request.id);
                }
            }
        }
        // A failed removal leaves nothing to answer: nobody waits for it.
        let answer = if action == Some(false) {
            Ok(())
        } else {
            result
        };
        for request in requests {
            (request.opened)(answer);
        }
    }

    /// The worker ended: whoever still waits for the registrations is told so.
    fn abort_requests(&self) {
        let requests = {
            let mut state = self.state();
            let requests = std::mem::take(&mut state.hid_requests);
            // Told once, through `opened`: not also ended.
            for request in &requests {
                self.remove(&mut state, request.id);
            }
            requests
        };
        for request in requests {
            (request.opened)(Err(ABORTED));
        }
    }
}

/// How the watch's owner reaches the worker, whenever it is asked to stop.
struct Control {
    stop: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl Control {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn waker(&self) -> MutexGuard<'_, Option<Waker>> {
        self.waker.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ask the loop to end, now or once it has a waker.
    fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(waker) = &*self.waker() {
            waker();
        }
    }

    /// The loop can now be woken. A stop that came first wakes it at once, so
    /// the request is never lost to the order of the two.
    fn attach(&self, waker: Waker) {
        *self.waker() = Some(waker);
        if self.stopped()
            && let Some(waker) = &*self.waker()
        {
            waker();
        }
    }
}

/// Hands each input to every subscriber.
struct Dispatcher<'a> {
    shared: &'a Shared,
    resolve: &'a mut dyn FnMut(Device) -> Result<Option<String>, Code>,
    clock: fn() -> i64,
    names: HashMap<Device, Option<Arc<str>>>,
}

impl Dispatcher<'_> {
    fn on(&mut self, input: Input) {
        if input == Input::Registrations {
            self.shared.service_registrations();
            return;
        }
        if let Input::DeviceChange(device) = input {
            self.names.remove(&device);
        }
        for entry in self.shared.entries().iter() {
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                entry.listener().input(
                    input,
                    &mut Names {
                        resolve: &mut *self.resolve,
                        known: &mut self.names,
                    },
                    self.clock,
                );
            }));
            if outcome.is_err() {
                self.shared.fail(entry);
            }
        }
    }
}

/// A subscription to the sink. Dropping it leaves the sink; dropping the last
/// one stops it.
#[must_use]
pub struct Watch {
    shared: Arc<Shared>,
    id: u64,
    stop_wait: Duration,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.shared.leave(self.id, self.stop_wait);
    }
}

/// Subscribe to keyboard packets. `classify` names a keyboard from its device
/// name, or returns `None` for every device that is not wanted; it and
/// `publish` run on the sink's worker and must not block. `opened` is called
/// once when the window and the registration are in place, or with the Win32
/// error of the step that failed (the watch then ends without an
/// [`Event::Ended`]); it is not called when the setup panics. It runs on the
/// worker, or on the caller's thread when the sink is already open. Returning
/// before the setup finishes lets the caller wait for it without blocking, so
/// a Win32 that never answers cannot hold up its stop. Fails with the Win32
/// error of the thread's creation.
pub fn watch_keyboards<D: Copy + Send + 'static>(
    classify: impl Fn(&str) -> Option<D> + Send + 'static,
    publish: impl Fn(Event<D>) + Send + 'static,
    opened: impl FnOnce(Result<(), Code>) + Send + 'static,
) -> Result<Watch, Code> {
    watch_input(Interest::KEYS, classify, publish, opened)
}

/// [`watch_keyboards`] for a subscriber that also hears `caught_up` each
/// time the loop has handed out every packet Windows queued for the sink
/// (managed `ObserveKeyboardInputCaughtUp`). It runs on the worker, after
/// the packets, and must not block either.
pub fn watch_keyboards_caught_up<D: Copy + Send + 'static>(
    classify: impl Fn(&str) -> Option<D> + Send + 'static,
    publish: impl Fn(Event<D>) + Send + 'static,
    caught_up: impl Fn() + Send + 'static,
    opened: impl FnOnce(Result<(), Code>) + Send + 'static,
) -> Result<Watch, Code> {
    HUB.subscribe(
        Environment::native(),
        win32::Native::new,
        win32::device_path,
        Subscriber {
            interest: Interest::KEYS,
            classify: Box::new(classify),
            publish: Box::new(publish),
            caught_up: Some(Box::new(caught_up)),
        },
        opened,
    )
}

/// [`watch_keyboards`] for a subscriber with an [`Interest`].
pub fn watch_input<D: Copy + Send + 'static>(
    interest: Interest,
    classify: impl Fn(&str) -> Option<D> + Send + 'static,
    publish: impl Fn(Event<D>) + Send + 'static,
    opened: impl FnOnce(Result<(), Code>) + Send + 'static,
) -> Result<Watch, Code> {
    HUB.subscribe(
        Environment::native(),
        win32::Native::new,
        win32::device_path,
        Subscriber {
            interest,
            classify: Box::new(classify),
            publish: Box::new(publish),
            caught_up: None,
        },
        opened,
    )
}

/// One subscriber's callbacks.
struct Subscriber<D> {
    interest: Interest,
    classify: Classify<D>,
    publish: Publish<D>,
    caught_up: Option<CaughtUp>,
}

/// What a watch takes from its surroundings, so a test can supply its own.
struct Environment {
    /// The process-wide registration owner.
    owner: Owner,
    /// The timestamp of a key.
    clock: fn() -> i64,
    /// How long a stop waits for the worker.
    stop_wait: Duration,
}

impl Environment {
    /// The process's own surroundings.
    fn native() -> Self {
        Self {
            owner: &KEYBOARD_INPUT,
            clock: win32::observed_now,
            stop_wait: STOP_WAIT,
        }
    }
}

/// The sink of one process: the worker that currently serves subscribers.
struct Hub {
    current: Mutex<Option<Arc<Shared>>>,
}

impl Hub {
    const fn new() -> Self {
        Self {
            current: Mutex::new(None),
        }
    }

    /// Join the sink, starting it first when there is none. `make` builds the
    /// Win32 surface on the worker thread, as it must live on the thread that
    /// uses it, and `resolve` is how the worker names a device; a subscriber
    /// that joins a running sink uses neither.
    fn subscribe<A: Win32, D: Copy + Send + 'static>(
        &self,
        environment: Environment,
        make: impl FnOnce(Arc<AtomicBool>) -> A + Send + 'static,
        resolve: impl FnMut(Device) -> Result<Option<String>, Code> + Send + 'static,
        subscriber: Subscriber<D>,
        opened: impl FnOnce(Result<(), Code>) + Send + 'static,
    ) -> Result<Watch, Code> {
        let stop_wait = environment.stop_wait;
        let interest = subscriber.interest;
        let mut listener: Box<dyn Listener> = Box::new(Typed {
            interest,
            classify: subscriber.classify,
            publish: subscriber.publish,
            caught_up: subscriber.caught_up,
            known: HashMap::new(),
        });
        let mut opened: Opened = Box::new(opened);
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(shared) = current.as_ref().filter(|shared| shared.joinable()) {
            match shared.join(interest, listener, opened) {
                Ok((id, answer)) => {
                    let watch = Watch {
                        shared: Arc::clone(shared),
                        id,
                        stop_wait,
                    };
                    drop(current);
                    if let Some((opened, result)) = answer {
                        opened(result);
                    }
                    return Ok(watch);
                }
                Err((given_back, returned)) => (listener, opened) = (given_back, returned),
            }
        }
        let shared = Shared::new();
        // The first subscriber is in before the worker starts, so the sink is
        // never empty while it sets up.
        let Ok((id, _)) = shared.join(interest, listener, opened) else {
            unreachable!("a new sink takes its first subscriber");
        };
        start_worker(&shared, environment, make, resolve)?;
        *current = Some(Arc::clone(&shared));
        Ok(Watch {
            shared,
            id,
            stop_wait,
        })
    }
}

/// Start the worker of a sink. A thread that cannot be created leaves the sink
/// closed, with nobody waiting on it.
fn start_worker<A: Win32>(
    shared: &Arc<Shared>,
    environment: Environment,
    make: impl FnOnce(Arc<AtomicBool>) -> A + Send + 'static,
    resolve: impl FnMut(Device) -> Result<Option<String>, Code> + Send + 'static,
) -> Result<(), Code> {
    let (done, finished) = sync_channel(1);
    let worker_shared = Arc::clone(shared);
    let spawned = thread::Builder::new()
        .name("OpenBlade reactive input".into())
        .spawn(move || run(&worker_shared, &environment, make, resolve, &done));
    match spawned {
        Ok(thread) => {
            *shared.worker.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(Worker { finished, thread });
            Ok(())
        }
        Err(error) => {
            shared.state().closing = true;
            Err(error
                .raw_os_error()
                .map_or(OUT_OF_MEMORY, |code| code as u32))
        }
    }
}

/// The worker: set up, serve, release.
fn run<A: Win32>(
    shared: &Arc<Shared>,
    environment: &Environment,
    make: impl FnOnce(Arc<AtomicBool>) -> A,
    mut resolve: impl FnMut(Device) -> Result<Option<String>, Code>,
    done: &SyncSender<()>,
) {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let mut window = Window::new(make(Arc::clone(&shared.hid_wanted)), environment.owner);
        window.hid = Arc::clone(&shared.hid_registered);
        let mut window = Closing(window, Arc::clone(shared));
        match window.0.open() {
            Ok(waker) => {
                shared.control.attach(waker);
                resolve_setup(shared, &window.0, Ok(()));
                // A stop that came during the setup ends the watch before it listens.
                if !shared.control.stopped() {
                    let mut dispatcher = Dispatcher {
                        shared,
                        resolve: &mut resolve,
                        clock: environment.clock,
                        names: HashMap::new(),
                    };
                    let _ = window.0.pump(&mut |input| dispatcher.on(input));
                }
                true
            }
            Err(code) => {
                shared.close_to_subscribers();
                resolve_setup(shared, &window.0, Err(code));
                false
            }
        }
    }));
    // A worker that panicked or ended on its own is reported to everyone left,
    // after its registration is released.
    shared.close_to_subscribers();
    shared.abort_requests();
    if !matches!(outcome, Ok(false)) && !shared.control.stopped() {
        for entry in shared.entries().iter() {
            let _ = catch_unwind(AssertUnwindSafe(|| entry.listener().ended()));
        }
    }
    let _ = done.send(());
}

/// Tell every subscriber that joined during the setup how it went, and add
/// the HID entries for those that need them and are still there. Runs on the
/// worker; the answers are given outside every lock.
fn resolve_setup<A: Win32>(shared: &Shared, window: &Window<A>, result: Result<(), Code>) {
    let handle = *window.handle();
    let answers = {
        let mut state = shared.state();
        let pending = std::mem::take(&mut state.pending);
        let Some(handle) = handle.filter(|_| result.is_ok()) else {
            let answers: Vec<_> = pending
                .into_iter()
                .map(|pending| (pending.opened, result))
                .collect();
            drop(state);
            for (opened, answer) in answers {
                opened(answer);
            }
            return;
        };
        let registrar = window.api.hid_registrar();
        state.setup = Setup::Open {
            window: handle,
            registrar: Arc::clone(&registrar),
            poster: window.api.poster(),
        };
        let wanted = pending
            .iter()
            .any(|pending| pending.hid && state.entries.iter().any(|entry| entry.id == pending.id));
        drop(state);
        // The registration is made with no lock held. A subscriber that joins
        // meanwhile asks the worker, which serves it after this.
        let registered = if wanted {
            registrar(handle, true)
        } else {
            Ok(())
        };
        let mut state = shared.state();
        if wanted && registered.is_ok() {
            shared.hid_registered.store(true, Ordering::Release);
            // Everyone who wanted them may have left during the add: the worker
            // looks again, and removes the entries if so.
            if !state.entries.iter().any(|entry| entry.interest.hid) {
                shared.nudge_locked(&state);
            }
        }
        let mut answers = Vec::with_capacity(pending.len());
        for Pending { id, hid, opened } in pending {
            let present = state.entries.iter().any(|entry| entry.id == id);
            let answer = if hid && present { registered } else { Ok(()) };
            if answer.is_err() {
                shared.remove(&mut state, id);
            }
            answers.push((opened, answer));
        }
        if Shared::close_if_empty(&mut state) {
            shared.control.request_stop();
        }
        answers
    };
    for (opened, answer) in answers {
        opened(answer);
    }
}
