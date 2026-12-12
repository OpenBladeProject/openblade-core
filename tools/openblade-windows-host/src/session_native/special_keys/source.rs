//! The binding file's reader and the bindings it keeps current: managed
//! `SpecialKeyBindingSource`.
//!
//! A reader thread polls the file by its length and write time once a second,
//! reads it only when that changed, and replaces the shared bindings with what
//! it reads. A failed read keeps the last bindings and reports once, then
//! retries at a doubling interval up to 30 s, as managed does. The Service
//! transport never waits on the file: it asks for a snapshot, and the hook's
//! question is one atomic read.
use std::{
    fs,
    io::Read as _,
    path::PathBuf,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU8, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime},
};

use openblade_domain::special_keys::Slot;
use tokio::sync::watch;

use super::bindings::{Bindings, MAXIMUM_BYTES, Unreadable, parse};

/// Managed `SpecialKeyBindingSource.FallbackRefreshInterval`.
pub(super) const POLL: Duration = Duration::from_secs(1);
/// Managed `MaximumReadRetryInterval`.
pub(super) const MAXIMUM_RETRY: Duration = Duration::from_secs(30);

/// The bindings the file holds now, shared by the reader and the executor.
pub(crate) struct Bound {
    bindings: Mutex<Bindings>,
    /// `Bindings::driver_mode_slots`, readable without the lock.
    driver_slots: AtomicU8,
    /// The same set, for the input stage to learn that it changed.
    changes: watch::Sender<u8>,
}

impl Default for Bound {
    fn default() -> Self {
        Self {
            bindings: Mutex::default(),
            driver_slots: AtomicU8::new(0),
            changes: watch::channel(0).0,
        }
    }
}

impl Bound {
    fn bindings(&self) -> MutexGuard<'_, Bindings> {
        self.bindings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn current(&self) -> Bindings {
        self.bindings().clone()
    }

    /// Managed `ShouldHandleInDriverMode(slot)`, without the lock.
    pub(crate) fn overrides(&self, slot: Slot) -> bool {
        self.driver_slots.load(Relaxed) & slot.flag() != 0
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<u8> {
        self.changes.subscribe()
    }

    pub(super) fn replace(&self, bindings: Bindings) {
        let slots = bindings.driver_mode_slots();
        self.driver_slots.store(slots, Relaxed);
        self.changes
            .send_if_modified(|current| std::mem::replace(current, slots) != slots);
        *self.bindings() = bindings;
    }
}

/// How the reader sees the file.
pub(super) trait File {
    /// The file's signature and, when asked, its bytes. `Ok(None)` is no file.
    fn read(&mut self, known: Option<Signature>) -> Result<Option<Read>, Unreadable>;
}

/// The length and write time that tell the file changed.
pub(super) type Signature = (u64, SystemTime);

/// One read: the signature, and the bytes unless the signature was the known one.
pub(super) struct Read {
    pub(super) signature: Signature,
    pub(super) content: Option<Vec<u8>>,
}

pub(super) struct DiskFile(pub(super) PathBuf);

impl File for DiskFile {
    fn read(&mut self, known: Option<Signature>) -> Result<Option<Read>, Unreadable> {
        let file = match fs::File::open(&self.0) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Unreadable),
        };
        let metadata = file.metadata().map_err(|_| Unreadable)?;
        let signature = (metadata.len(), metadata.modified().map_err(|_| Unreadable)?);
        if known == Some(signature) {
            return Ok(Some(Read {
                signature,
                content: None,
            }));
        }
        if metadata.len() > MAXIMUM_BYTES {
            return Err(Unreadable);
        }
        let mut content = Vec::new();
        file.take(MAXIMUM_BYTES + 1)
            .read_to_end(&mut content)
            .map_err(|_| Unreadable)?;
        Ok(Some(Read {
            signature,
            content: Some(content),
        }))
    }
}

/// What a poll tells the reader's owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Outcome {
    /// Nothing to say: no change, or a failure already reported.
    Quiet,
    /// The first failed read of a run of them.
    Failed,
}

pub(super) struct Poller<F: File> {
    file: F,
    bound: std::sync::Arc<Bound>,
    signature: Option<Signature>,
    /// The file did not exist when last read, which is itself a state to keep.
    absent: bool,
    next: Option<Instant>,
    failures: u32,
}

impl<F: File> Poller<F> {
    pub(super) fn new(file: F, bound: std::sync::Arc<Bound>) -> Self {
        Self {
            file,
            bound,
            signature: None,
            absent: false,
            next: None,
            failures: 0,
        }
    }

    /// The delay before the next poll is due, from `now`.
    pub(super) fn wait(&self, now: Instant) -> Duration {
        self.next
            .map_or(Duration::ZERO, |next| next.saturating_duration_since(now))
    }

    pub(super) fn poll(&mut self, now: Instant) -> Outcome {
        if self.next.is_some_and(|next| now < next) {
            return Outcome::Quiet;
        }
        match self.read() {
            Ok(()) => {
                self.failures = 0;
                self.next = Some(now + POLL);
                Outcome::Quiet
            }
            Err(Unreadable) => {
                // Managed: 1 s, then doubling, never past 30 s.
                let retry = POLL * 2_u32.saturating_pow(self.failures.min(8));
                self.next = Some(now + retry.min(MAXIMUM_RETRY));
                self.failures = self.failures.saturating_add(1);
                if self.failures == 1 {
                    Outcome::Failed
                } else {
                    Outcome::Quiet
                }
            }
        }
    }

    fn read(&mut self) -> Result<(), Unreadable> {
        // A read that failed always reads again, whatever the signature says.
        let known = if self.failures == 0 {
            self.signature
        } else {
            None
        };
        match self.file.read(known)? {
            None => {
                if !self.absent || self.signature.is_some() {
                    self.bound.replace(parse(None)?);
                }
                self.absent = true;
                self.signature = None;
            }
            Some(Read {
                signature,
                content: None,
            }) => self.signature = Some(signature),
            Some(Read {
                signature,
                content: Some(content),
            }) => {
                self.bound.replace(parse(Some(&content))?);
                self.absent = false;
                self.signature = Some(signature);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
