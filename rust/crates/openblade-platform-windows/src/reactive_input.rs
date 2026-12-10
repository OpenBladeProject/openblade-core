//! The current-user keyboard input sink of the native Session Agent's
//! key-triggered lighting role: managed `WindowsReactiveKeyboardSource`
//! without its function-row hook.
//!
//! A worker thread owns a message-only window registered for keyboard Raw
//! Input with `RIDEV_INPUTSINK`, so it sees every key whatever window has the
//! focus, and with `RIDEV_DEVNOTIFY`, so it hears every keyboard arrive and
//! leave. Raw Input only observes: no key is delayed, changed or consumed, and
//! the sink shares nothing with a low-level keyboard hook. The window, the
//! registration and their release all belong to the worker thread.
//!
//! The sink names no key. Each packet comes from a device handle, which the
//! worker resolves to its device name once and hands to the caller's `classify`;
//! a packet of a device the caller does not name never leaves the worker, and a
//! packet that carries no device (`SendInput`) is never resolved at all. The
//! decision is kept per handle and forgotten when Windows reports that device
//! arriving or leaving, because a handle can be replaced across sleep, a
//! reconnect or a driver restart. A failed name query is not kept: it is no
//! evidence that the device is foreign, so the next packet asks again. Keys
//! carry a `QueryPerformanceCounter` timestamp taken as the packet is handled.
//!
//! `publish` runs on the worker thread and must not block.
//!
//! Stopping asks the worker to close its window, which ends the loop, and
//! waits up to [`STOP_WAIT`] for it. A worker that is stuck, in the loop or in
//! the Win32 setup, is left to finish alone: it releases the registration and
//! the window itself, on its own thread, the moment it returns, and a worker
//! that was asked to stop before its setup finished never starts the loop.
//! Nothing the worker owns is released from another thread. A panic in the
//! worker or in a callback is caught; it ends the watch, which reports
//! [`Event::Ended`].
use std::{
    collections::HashMap,
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[cfg(test)]
mod tests;
mod win32;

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
/// through this owner.
type Owner = &'static AtomicBool;

static KEYBOARD_INPUT: AtomicBool = AtomicBool::new(false);

/// Managed `ShutdownTimeout`.
pub const STOP_WAIT: Duration = Duration::from_secs(5);

/// `E_OUTOFMEMORY`, for a worker that cannot be created.
const OUT_OF_MEMORY: u32 = 0x8007_000E;

/// A Raw Input device handle. Zero is no device: a packet from `SendInput`.
type Device = usize;

/// One key packet of a device the caller named.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Key<D> {
    /// What the caller's `classify` made of the device name.
    pub device: D,
    /// `RAWKEYBOARD.MakeCode`.
    pub make_code: u16,
    /// `RAWKEYBOARD.Flags`.
    pub flags: u16,
    /// `QueryPerformanceCounter` as the packet was handled.
    pub observed: i64,
}

/// What the watch reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event<D> {
    Key(Key<D>),
    /// The worker ended without being asked to stop, or failed.
    Ended,
}

/// What a message loop delivers to the router.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Input {
    /// A keyboard packet: `WM_INPUT` of type `RIM_TYPEKEYBOARD`.
    Key {
        device: Device,
        make_code: u16,
        flags: u16,
    },
    /// `WM_INPUT_DEVICE_CHANGE`: this device arrived or left.
    DeviceChange(Device),
}

/// How the message loop of one sink is reached from another thread.
type Waker = Box<dyn Fn() + Send + Sync>;

/// Posts the close request to a window, from any thread.
type Poster = Arc<dyn Fn(isize) + Send + Sync>;

/// The Win32 calls of one sink, one step each, so the lifecycle runs against a
/// script. Every method except `poster` runs on the worker thread that owns
/// the window, in the order `Window` calls them.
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
    /// Remove the Raw Input registration.
    fn remove_input(&mut self);
    /// Destroy the window.
    fn destroy_window(&mut self, window: isize);
    /// Remove the window class.
    fn unregister_class(&mut self);
    /// How another thread asks a window's loop to end.
    fn poster(&self) -> Poster;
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
            owner,
        }
    }

    fn handle(&self) -> std::sync::MutexGuard<'_, Option<isize>> {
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
                poster(window);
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
            self.api.remove_input();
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
/// worker, a panic included.
struct Closing<A: Win32>(Window<A>);

impl<A: Win32> Drop for Closing<A> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Turns inputs into keys of the devices the caller named.
struct Router<'a, D> {
    classify: &'a dyn Fn(&str) -> Option<D>,
    resolve: &'a mut dyn FnMut(Device) -> Result<Option<String>, Code>,
    publish: &'a dyn Fn(Event<D>),
    clock: fn() -> i64,
    /// The decision per device handle: `None` is a device the caller did not name.
    known: HashMap<Device, Option<D>>,
}

impl<D: Copy> Router<'_, D> {
    fn on(&mut self, input: Input) {
        match input {
            Input::DeviceChange(device) => {
                self.known.remove(&device);
            }
            Input::Key {
                device,
                make_code,
                flags,
            } => {
                if let Some(device) = self.decide(device) {
                    (self.publish)(Event::Key(Key {
                        device,
                        make_code,
                        flags,
                        observed: (self.clock)(),
                    }));
                }
            }
        }
    }

    fn decide(&mut self, device: Device) -> Option<D> {
        // `SendInput` packets carry no device: nothing real pressed them.
        if device == 0 {
            return None;
        }
        if let Some(known) = self.known.get(&device) {
            return *known;
        }
        // A failed query is retried with the next packet.
        let decision = match (self.resolve)(device).ok()? {
            Some(path) => (self.classify)(&path),
            None => None,
        };
        self.known.insert(device, decision);
        decision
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

    fn waker(&self) -> std::sync::MutexGuard<'_, Option<Waker>> {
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

/// A running keyboard sink. Dropping it stops the worker.
#[must_use]
pub struct Watch {
    control: Arc<Control>,
    finished: Receiver<()>,
    thread: Option<JoinHandle<()>>,
    stop_wait: Duration,
}

/// Start the sink on a worker thread. `classify` names a keyboard from its
/// device name, or returns `None` for every device that is not wanted; it and
/// `publish` run on the worker and must not block. `opened` is called once on
/// the worker when the window and the registration are in place, or with the
/// Win32 error of the step that failed (the watch then ends without an
/// [`Event::Ended`]); it is not called when the setup panics. Returning before
/// the setup finishes lets the caller wait for it without blocking, so a
/// Win32 that never answers cannot hold up its stop. Fails with the Win32
/// error of the thread's creation.
pub fn watch_keyboards<D: Copy + Send + 'static>(
    classify: impl Fn(&str) -> Option<D> + Send + 'static,
    publish: impl Fn(Event<D>) + Send + 'static,
    opened: impl FnOnce(Result<(), Code>) + Send + 'static,
) -> Result<Watch, Code> {
    spawn(
        Environment {
            owner: &KEYBOARD_INPUT,
            clock: win32::observed_now,
            stop_wait: STOP_WAIT,
        },
        win32::Native::new,
        win32::device_path,
        classify,
        publish,
        opened,
    )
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

/// The watch over any Win32 surface. `make` builds it on the worker thread, as
/// it must live on the thread that uses it.
fn spawn<A: Win32, D: Copy + Send + 'static>(
    environment: Environment,
    make: impl FnOnce() -> A + Send + 'static,
    mut resolve: impl FnMut(Device) -> Result<Option<String>, Code> + Send + 'static,
    classify: impl Fn(&str) -> Option<D> + Send + 'static,
    publish: impl Fn(Event<D>) + Send + 'static,
    opened: impl FnOnce(Result<(), Code>) + Send + 'static,
) -> Result<Watch, Code> {
    let Environment {
        owner,
        clock,
        stop_wait,
    } = environment;
    let control = Arc::new(Control {
        stop: AtomicBool::new(false),
        waker: Mutex::new(None),
    });
    let (done, finished) = sync_channel(1);
    let worker_control = Arc::clone(&control);
    let thread = thread::Builder::new()
        .name("OpenBlade reactive input".into())
        .spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                let mut window = Closing(Window::new(make(), owner));
                match window.0.open() {
                    Ok(waker) => {
                        worker_control.attach(waker);
                        opened(Ok(()));
                        // A stop that came during the setup ends the watch before it listens.
                        if !worker_control.stopped() {
                            let mut router = Router {
                                classify: &classify,
                                resolve: &mut resolve,
                                publish: &publish,
                                clock,
                                known: HashMap::new(),
                            };
                            let _ = window.0.pump(&mut |input| router.on(input));
                        }
                        true
                    }
                    Err(code) => {
                        opened(Err(code));
                        false
                    }
                }
            }));
            // A worker that panicked or ended on its own is reported.
            if !matches!(outcome, Ok(false)) && !worker_control.stopped() {
                let _ = catch_unwind(AssertUnwindSafe(|| publish(Event::Ended)));
            }
            let _ = done.send(());
        })
        .map_err(|error: io::Error| {
            error
                .raw_os_error()
                .map_or(OUT_OF_MEMORY, |code| code as u32)
        })?;
    Ok(Watch {
        control,
        finished,
        thread: Some(thread),
        stop_wait,
    })
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.control.request_stop();
        let Some(thread) = self.thread.take() else {
            return;
        };
        // Wait for the worker as long as managed does; one still inside Win32
        // finishes on its own and releases its own window.
        if self.finished.recv_timeout(self.stop_wait).is_ok() {
            let _ = thread.join();
        }
    }
}
