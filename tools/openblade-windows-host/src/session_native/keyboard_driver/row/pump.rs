//! The driver context's pump (managed `FunctionRowInputPump` over
//! `FunctionRowDriverActionGuard`): one thread runs the queued edges and
//! resets through the guard, so the worker's input loop never waits for the
//! relay or `SendInput`.
//!
//! Its stop closes the queue, whose final reset releases a held native
//! usage, and waits `STOP_STEP_BOUND` for the thread. A thread that has not
//! finished by then keeps its relay handle for that release, and the
//! context does not stop the action client under it.
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, sync_channel},
    },
    thread::{self, JoinHandle},
};

use openblade_domain::function_row::{Actions as ActionSet, Event};
use openblade_platform_windows::{function_row_hook::executor::Leftover, key_input::Inject};

use super::{
    actions::{Actions, Relay},
    observer::Lease,
    queue::{CAPACITY, Queue, Work},
};
use crate::session_native::{
    function_row::{DISPLAY_KEYS, Served, performable, served},
    keyboard_driver::context::{ActionGuard, Cause, Outcome, Pump, STOP_STEP_BOUND},
};

/// A work item that panicked, named as a type.
const PANICKED: Cause = Cause::new("InvalidOperationException", Some("Panic"));

#[derive(Default)]
struct Recovery(Mutex<Leftover>);

struct Shared {
    queue: Mutex<Queue>,
    signal: Condvar,
    guard: ActionGuard,
    recovery: Recovery,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        // The queue is whole after a panic: every change is one call.
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The running thread, with the signal it sends as it ends.
struct Running<R, I> {
    thread: JoinHandle<Actions<R, I>>,
    finished: Receiver<()>,
}

/// The pump of one context, with the relay handle its actions use.
pub(crate) struct ThreadPump<R, I> {
    shared: Arc<Shared>,
    lease: Lease,
    running: Option<Running<R, I>>,
    /// The actions of a thread that finished, until the action client stops.
    finished: Option<Actions<R, I>>,
}

impl<R: Relay + 'static, I: Inject + 'static> ThreadPump<R, I> {
    /// Starts the thread. Fails only when Windows cannot create it.
    pub(crate) fn start(actions: Actions<R, I>, lease: Lease) -> std::io::Result<Self> {
        Self::with_capacity(actions, lease, CAPACITY)
    }

    pub(crate) fn with_capacity(
        actions: Actions<R, I>,
        lease: Lease,
        capacity: usize,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::new(capacity)),
            signal: Condvar::new(),
            guard: ActionGuard::default(),
            recovery: Recovery::default(),
        });
        let (done, finished) = sync_channel(1);
        let thread_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("OpenBlade function-row pump".into())
            .spawn(move || {
                let actions = run(&thread_shared, actions);
                let _ = done.send(());
                actions
            })?;
        Ok(Self {
            shared,
            lease,
            running: Some(Running { thread, finished }),
            finished: None,
        })
    }
}

/// The thread: each work item through the guard, until the closed queue
/// ran its final reset.
fn run<R: Relay, I: Inject>(shared: &Shared, mut actions: Actions<R, I>) -> Actions<R, I> {
    loop {
        let work = {
            let mut queue = shared.queue();
            loop {
                if let Some(work) = queue.next() {
                    break work;
                }
                if queue.done() {
                    // The final reset ran: what is still held is left.
                    *shared
                        .recovery
                        .0
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = actions.leftover();
                    return actions;
                }
                queue = shared
                    .signal
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let guard = &shared.guard;
        // A panic fails its work item, so the guard latches and the queue
        // still runs its final reset.
        let _ = match work {
            Work::Execute(event) => guard.execute(event.phase, || {
                catch_unwind(AssertUnwindSafe(|| actions.execute(event))).unwrap_or(Err(PANICKED))
            }),
            Work::Reset => guard.reset(|| {
                catch_unwind(AssertUnwindSafe(|| actions.reset())).unwrap_or(Err(PANICKED))
            }),
        };
    }
}

impl<R, I> ThreadPump<R, I> {
    fn change(&self, change: impl FnOnce(&mut Queue) -> bool) -> bool {
        let taken = change(&mut self.shared.queue());
        self.shared.signal.notify_one();
        taken
    }
}

impl<R: Relay, I: Inject> Pump for ThreadPump<R, I> {
    fn try_enqueue(&mut self, event: Event) -> bool {
        self.change(|queue| queue.try_enqueue(event))
    }

    fn reset(&mut self) {
        self.change(|queue| {
            queue.reset();
            true
        });
    }

    /// The injected keys always, what the leased status says the Service
    /// takes for this device, and the display keys while the Agent steps the
    /// panel (the hook's `performable` with its route published). Without a
    /// status for this device nothing else is performable, so those keys
    /// pass through.
    fn performable(&self) -> ActionSet {
        let offered = self.lease.current().map_or(ActionSet::NONE, |status| {
            let served = served(Served {
                keyboard_brightness: status.keyboard_brightness,
                display_usage: status.display_usage,
            });
            let stepped = if status.panel_step {
                DISPLAY_KEYS
            } else {
                ActionSet::NONE
            };
            ActionSet::from_bits(served.bits() | stepped.bits())
        });
        ActionSet::from_bits(performable(false).bits() | offered.bits())
    }

    fn guard(&self) -> &ActionGuard {
        &self.shared.guard
    }

    fn leftover(&self) -> Leftover {
        *self
            .shared
            .recovery
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn stop(&mut self) -> Outcome {
        self.change(|queue| {
            queue.close();
            true
        });
        let Some(running) = self.running.take() else {
            return Outcome::Completed;
        };
        match running.finished.recv_timeout(STOP_STEP_BOUND) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => match running.thread.join() {
                Ok(actions) => {
                    self.finished = Some(actions);
                    Outcome::Completed
                }
                Err(_) => Outcome::Faulted(PANICKED),
            },
            Err(RecvTimeoutError::Timeout) => {
                // Still running: it keeps its relay handle for the release.
                self.running = Some(running);
                Outcome::TimedOut
            }
        }
    }

    fn stop_action_client(&mut self) -> Outcome {
        drop(self.finished.take());
        Outcome::Completed
    }
}

impl<R, I> Drop for ThreadPump<R, I> {
    /// A pump dropped without its stop still runs its final reset, alone.
    fn drop(&mut self) {
        self.change(|queue| {
            queue.close();
            true
        });
    }
}
