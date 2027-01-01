//! The hook worker's status writer (managed `SnapTapStatusPublisher`): the
//! hook thread hands over the latest status and never touches the file.
//!
//! - One pending status; a newer one replaces it (managed's one-slot channel
//!   that drops the oldest).
//! - A state repeated without a failure is not handed over again; the
//!   Razer-driver owner also hands over a changed function-key knowledge.
//! - The Razer-driver owner's statuses carry its model (`set_driver`).
//! - The first failed write ends the writer and marks the publisher failed;
//!   the hook loop then fails with `StatusWriteFailed`.
//! - `finish` waits two seconds for the last write; a writer still busy then
//!   also marks it failed. It returns the last status written, which the
//!   coordinator republishes when it is a terminal failure (managed reads the
//!   file for it).
use std::{
    io,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::{Receiver, sync_channel},
    },
    thread,
    time::Duration,
};

use super::{
    status::{Driver, Failure, State, Status},
    time::Ticks,
};

/// Managed `Dispose`'s wait for the final write.
pub(in crate::session_native) const FINISH: Duration = Duration::from_secs(2);

pub(in crate::session_native) type Write = Box<dyn FnMut(&Status) -> io::Result<()> + Send>;

#[derive(Default)]
struct Slot {
    pending: Option<Status>,
    closed: bool,
    written: Option<Status>,
}

struct Shared {
    slot: Mutex<Slot>,
    ready: Condvar,
    failed: AtomicBool,
}

pub(in crate::session_native) struct Publisher {
    shared: Arc<Shared>,
    done: Receiver<()>,
    last_state: Option<State>,
    driver: Option<Driver>,
    function_key_known: Option<bool>,
    last_known: Option<bool>,
    process_id: u32,
    clock: fn() -> Ticks,
}

impl Publisher {
    pub(in crate::session_native) fn start(
        mut write: Write,
        process_id: u32,
        clock: fn() -> Ticks,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::default()),
            ready: Condvar::new(),
            failed: AtomicBool::new(false),
        });
        let (done_tx, done) = sync_channel(1);
        let writer = Arc::clone(&shared);
        thread::Builder::new()
            .name("OpenBlade SnapTap status".into())
            .spawn(move || {
                loop {
                    let next = {
                        let mut slot = lock(&writer.slot);
                        loop {
                            if let Some(next) = slot.pending.take() {
                                break Some(next);
                            }
                            if slot.closed {
                                break None;
                            }
                            slot = writer
                                .ready
                                .wait(slot)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                    };
                    let Some(status) = next else { break };
                    if write(&status).is_err() {
                        writer.failed.store(true, SeqCst);
                        break;
                    }
                    lock(&writer.slot).written = Some(status);
                }
                let _ = done_tx.send(());
            })?;
        Ok(Self {
            shared,
            done,
            last_state: None,
            driver: None,
            function_key_known: None,
            last_known: None,
            process_id,
            clock,
        })
    }

    pub(in crate::session_native) fn failed(&self) -> bool {
        self.shared.failed.load(SeqCst)
    }

    /// Managed `SetProfile`: later statuses name the driver's model.
    #[cfg_attr(not(feature = "agent-snap-tap-driver-v1"), allow(dead_code))]
    pub(in crate::session_native) fn set_driver(&mut self, driver: Driver) {
        self.driver = Some(driver);
    }

    /// Managed `KeyboardDriverStatusStore.FunctionKeyKnown` as the
    /// publisher compares it.
    #[cfg_attr(not(feature = "agent-snap-tap-driver-v1"), allow(dead_code))]
    pub(in crate::session_native) fn set_function_key_known(&mut self, known: bool) {
        self.function_key_known = Some(known);
    }

    /// Never blocks on the file.
    pub(in crate::session_native) fn publish(&mut self, state: State, failure: Option<Failure>) {
        if self.last_state == Some(state)
            && self.last_known == self.function_key_known
            && failure.is_none()
        {
            return;
        }
        self.last_state = Some(state);
        self.last_known = self.function_key_known;
        let status = Status {
            state,
            updated_at: (self.clock)(),
            process_id: self.process_id,
            failure,
            driver: self.driver,
        };
        lock(&self.shared.slot).pending = Some(status);
        self.shared.ready.notify_one();
    }

    /// Closes the writer after its last write and returns that write's
    /// status if it is a terminal failure.
    pub(in crate::session_native) fn finish(self, wait: Duration) -> Finished {
        lock(&self.shared.slot).closed = true;
        self.shared.ready.notify_one();
        if self.done.recv_timeout(wait).is_err() {
            self.shared.failed.store(true, SeqCst);
        }
        let written = lock(&self.shared.slot).written.take();
        Finished {
            failed: self.failed(),
            terminal: written.filter(|status| status.state.terminal() && status.failure.is_some()),
        }
    }
}

pub(in crate::session_native) struct Finished {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(in crate::session_native) failed: bool,
    pub(in crate::session_native) terminal: Option<Status>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
