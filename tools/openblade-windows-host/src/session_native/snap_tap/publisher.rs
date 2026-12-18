//! The hook worker's status writer (managed `SnapTapStatusPublisher`): the
//! hook thread hands over the latest status and never touches the file.
//!
//! - One pending status; a newer one replaces it (managed's one-slot channel
//!   that drops the oldest).
//! - A state repeated without a failure is not handed over again.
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
    status::{Failure, State, Status},
    time::Ticks,
};

/// Managed `Dispose`'s wait for the final write.
pub(super) const FINISH: Duration = Duration::from_secs(2);

pub(super) type Write = Box<dyn FnMut(&Status) -> io::Result<()> + Send>;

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

pub(super) struct Publisher {
    shared: Arc<Shared>,
    done: Receiver<()>,
    last_state: Option<State>,
    process_id: u32,
    clock: fn() -> Ticks,
}

impl Publisher {
    pub(super) fn start(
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
            process_id,
            clock,
        })
    }

    pub(super) fn failed(&self) -> bool {
        self.shared.failed.load(SeqCst)
    }

    /// Never blocks on the file.
    pub(super) fn publish(&mut self, state: State, failure: Option<Failure>) {
        if self.last_state == Some(state) && failure.is_none() {
            return;
        }
        self.last_state = Some(state);
        let status = Status {
            state,
            updated_at: (self.clock)(),
            process_id: self.process_id,
            failure,
            driver: None,
        };
        lock(&self.shared.slot).pending = Some(status);
        self.shared.ready.notify_one();
    }

    /// Closes the writer after its last write and returns that write's
    /// status if it is a terminal failure.
    pub(super) fn finish(self, wait: Duration) -> Finished {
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

pub(super) struct Finished {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) failed: bool,
    pub(super) terminal: Option<Status>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
