//! A current-user low-level keyboard hook that shows every physical key edge to
//! one decision function and swallows the edges that function names: managed
//! `WindowsReactiveKeyboardSource`'s `WH_KEYBOARD_LL` callback, without the
//! decisions, which belong to the Agent role that owns them.
//!
//! The hook has a thread of its own, which does nothing but pump messages, and
//! an owner token of its own (`OWNER`), so neither the function-row hook nor
//! the SnapTap hook can hold it up, and a stall in one can never make Windows
//! drop another: Windows removes a low-level hook whose callback exceeds
//! `LowLevelHooksTimeout`, silently, and counts each hook's callback alone.
//! The decision function therefore runs inside that budget: it must
//! never block, wait for another thread or do I/O. It may take a short,
//! uncontended lock or make a small bounded allocation, as the Agent role's does
//! when it hands a swallowed press to its feed.
//!
//! An edge Windows marks as injected is never shown to the decision function.
//! A decision function that panics ends the hook, and the edge it was deciding
//! passes through. Windows can still remove the hook without telling anyone, so
//! the owner can ask the thread to replace it ([`Hook::reinstall`]), which it
//! does between two pump steps, never inside a callback.
//!
//! Dropping the [`Hook`] asks the thread to remove the hook and waits up to
//! [`STOP_WAIT`]. A thread that is stuck finishes alone: it removes its hook and
//! gives back the owner token the moment it returns, and a thread asked to stop
//! before its setup finished never installs one.
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

mod native;
#[cfg(test)]
mod tests;

/// A failed Win32 call: its `GetLastError`.
pub type Code = u32;

/// `ERROR_BUSY`: another special-key hook of this process is still running.
const BUSY: Code = 170;

/// `E_OUTOFMEMORY`, for a thread that cannot be created.
const OUT_OF_MEMORY: u32 = 0x8007_000E;

/// `ERROR_INVALID_HOOK_HANDLE`: Windows already removed the hook.
const INVALID_HOOK_HANDLE: Code = 1404;

/// Who owns this hook. One hook of this kind per process, so a hook that a stop
/// detached while it was stuck still holds it, and a successor is refused with
/// [`BUSY`] and retried instead of running beside it.
type Owner = &'static AtomicBool;

static OWNER: AtomicBool = AtomicBool::new(false);

/// Managed `ShutdownTimeout`.
pub const STOP_WAIT: Duration = Duration::from_secs(5);

/// One physical key edge, as the hook sees it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Edge {
    /// `KBDLLHOOKSTRUCT.vkCode`.
    pub virtual_key: u32,
    /// `KBDLLHOOKSTRUCT.scanCode`.
    pub scan_code: u32,
    /// A key-down or system key-down, not a key-up.
    pub key_down: bool,
    /// `KBDLLHOOKSTRUCT.time`: what `GetMessageTime` returns for the same
    /// edge's Raw Input packet.
    pub time: u32,
}

/// Decides one edge: `true` swallows it. It runs inside the hook callback.
pub type Decide = Box<dyn FnMut(Edge) -> bool + Send>;

/// How the thread of one hook is reached from another thread.
type Waker = Arc<dyn Fn() + Send + Sync>;

/// The Win32 calls of one hook, so the lifecycle runs against a script. Every
/// method except `waker` runs on the thread that owns the hook.
trait Surface {
    type Handle;
    /// Install the hook.
    fn install(&mut self) -> Result<Self::Handle, Code>;
    /// One step of the message loop, in which the hook's callbacks run: wait
    /// for work, show every edge to `decide`, dispatch what arrived. `Ok(false)`
    /// is a loop that was told to quit. An error is a loop that failed, or one
    /// whose decision panicked.
    fn pump(&mut self, decide: &mut dyn FnMut(Edge) -> bool) -> Result<bool, Code>;
    /// Remove the hook.
    fn uninstall(&mut self, handle: Self::Handle) -> Result<(), Code>;
    /// How another thread wakes the loop.
    fn waker(&self) -> Waker;
}

/// How the owner of a hook reaches its thread.
#[derive(Default)]
struct Control {
    stop: AtomicBool,
    reinstall: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl Control {
    fn waker(&self) -> MutexGuard<'_, Option<Waker>> {
        self.waker.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self) {
        if let Some(waker) = &*self.waker() {
            waker();
        }
    }

    /// The loop can now be woken. A request that came first wakes it at once,
    /// so none is lost to the order of the two.
    fn attach(&self, waker: Waker) {
        *self.waker() = Some(waker);
        if self.stop.load(Ordering::SeqCst) || self.reinstall.load(Ordering::SeqCst) {
            self.wake();
        }
    }
}

/// Gives the owner token back on every way out of the thread.
struct Held(Owner);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// A running hook. Dropping it stops the hook.
#[must_use]
pub struct Hook {
    control: Arc<Control>,
    finished: Receiver<()>,
    thread: Option<JoinHandle<()>>,
    stop_wait: Duration,
}

impl Hook {
    /// Replace the hook with a fresh one, on its own thread and between two
    /// callbacks. For a hook Windows may have dropped without a word.
    pub fn reinstall(&self) {
        self.reinstaller().request();
    }

    /// A handle that asks for the same from any thread. It does nothing once
    /// the hook has been stopped.
    pub fn reinstaller(&self) -> Reinstaller {
        Reinstaller(Arc::clone(&self.control))
    }
}

/// Asks one hook to replace itself; see [`Hook::reinstall`].
#[derive(Clone)]
pub struct Reinstaller(Arc<Control>);

impl Reinstaller {
    pub fn request(&self) {
        if !self.0.stop.load(Ordering::SeqCst) {
            self.0.reinstall.store(true, Ordering::SeqCst);
            self.0.wake();
        }
    }
}

/// Start the hook on a thread of its own. `opened` is called once on that
/// thread when the hook is installed, or with the Win32 error of the step that
/// failed; it is not called when the thread panics. `ended` is called once when
/// the thread ends without being asked to stop, or fails, with the Win32 error
/// of the step that failed when there is one. Returning before the
/// setup finishes lets the caller wait for it without blocking. Fails with the
/// Win32 error of the thread's creation.
pub fn start(
    decide: Decide,
    opened: impl FnOnce(Result<(), Code>) + Send + 'static,
    ended: impl FnOnce(Option<Code>) + Send + 'static,
) -> Result<Hook, Code> {
    spawn(
        &OWNER,
        STOP_WAIT,
        native::Native::new,
        decide,
        opened,
        ended,
    )
}

/// The hook over any Win32 surface. `make` builds it on the thread that uses it.
fn spawn<S: Surface>(
    owner: Owner,
    stop_wait: Duration,
    make: impl FnOnce() -> S + Send + 'static,
    mut decide: Decide,
    opened: impl FnOnce(Result<(), Code>) + Send + 'static,
    ended: impl FnOnce(Option<Code>) + Send + 'static,
) -> Result<Hook, Code> {
    let control = Arc::new(Control::default());
    let (done, finished) = sync_channel(1);
    let worker = Arc::clone(&control);
    let thread = thread::Builder::new()
        .name("OpenBlade special-key hook".into())
        .spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                run(make(), owner, &worker, &mut decide, opened)
            }));
            // A thread that panicked or ended on its own is reported.
            if !matches!(outcome, Ok(Stop::Asked | Stop::NotStarted))
                && !worker.stop.load(Ordering::SeqCst)
            {
                let code = match outcome {
                    Ok(Stop::Failed(code)) => code,
                    _ => None,
                };
                let _ = catch_unwind(AssertUnwindSafe(|| ended(code)));
            }
            let _ = done.send(());
        })
        .map_err(|error: io::Error| {
            error
                .raw_os_error()
                .map_or(OUT_OF_MEMORY, |code| code as u32)
        })?;
    Ok(Hook {
        control,
        finished,
        thread: Some(thread),
        stop_wait,
    })
}

/// Why the thread ended.
enum Stop {
    /// The owner asked.
    Asked,
    /// The setup failed, and was reported to `opened`.
    NotStarted,
    /// The loop failed or quit by itself, with the Win32 error when there is
    /// one.
    Failed(Option<Code>),
}

fn run<S: Surface>(
    mut surface: S,
    owner: Owner,
    control: &Control,
    decide: &mut Decide,
    opened: impl FnOnce(Result<(), Code>),
) -> Stop {
    if owner
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        opened(Err(BUSY));
        return Stop::NotStarted;
    }
    let _held = Held(owner);
    control.attach(surface.waker());
    let mut handle = match surface.install() {
        Ok(handle) => handle,
        Err(code) => {
            opened(Err(code));
            return Stop::NotStarted;
        }
    };
    opened(Ok(()));
    let stop = loop {
        if control.stop.load(Ordering::SeqCst) {
            break Stop::Asked;
        }
        if control.reinstall.swap(false, Ordering::SeqCst) {
            // The new hook is made first, so a failed install leaves the old one
            // in place for the caller to retire and the error reaches the
            // report. Both run on this thread, one edge after the other, until
            // the old one is removed a moment later.
            let new = match surface.install() {
                Ok(new) => new,
                Err(code) => {
                    let _ = surface.uninstall(handle);
                    return Stop::Failed(Some(code));
                }
            };
            // Windows may have removed the old hook already, which is the end
            // state wanted.
            match surface.uninstall(handle) {
                Ok(()) => {}
                Err(INVALID_HOOK_HANDLE) => {}
                Err(code) => {
                    // Not confirmed removed, so the old hook may still run: end,
                    // and take the new one down with the thread.
                    let _ = surface.uninstall(new);
                    return Stop::Failed(Some(code));
                }
            }
            handle = new;
        }
        match surface.pump(&mut |edge| decide(edge)) {
            Ok(true) => (),
            Ok(false) => break Stop::Failed(None),
            Err(code) => break Stop::Failed(Some(code)),
        }
    };
    // A failed removal leaves nothing to retry: the hook dies with its thread.
    let _ = surface.uninstall(handle);
    stop
}

impl Drop for Hook {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::SeqCst);
        self.control.wake();
        let Some(thread) = self.thread.take() else {
            return;
        };
        // Wait for the thread as long as managed does; one still inside Win32
        // finishes on its own and removes its own hook.
        if self.finished.recv_timeout(self.stop_wait).is_ok() {
            let _ = thread.join();
        }
    }
}
