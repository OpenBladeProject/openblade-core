//! Confirmation that keys sent back through the driver reach Windows input
//! (managed `SnapTapDeliveryTracker`, `SnapTapKeyboardFeed` and
//! `SnapTapDeliveryMonitor`).
//!
//! The driver consumes hooked keys and the worker sends them back through
//! the driver's own output path, which can accept a key without delivering
//! it. So each sent key must appear in the worker's Raw Input before a
//! deadline. Only keyboard events from a real device count; injected events
//! carry no device. A matching key from another keyboard can satisfy an
//! expectation, which hides a loss but never reports a false one.
//!
//! The Raw Input itself is the caller's: a `Source` of this worker's own
//! keyboard sink, or the shared `Feed` of the process's Fn observer, since
//! Raw Input routes each device class to one window per process.
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel},
};

use super::protocol::Stroke;

const TICKS_PER_MS: u64 = 10_000;
/// Both bounds must pass before a key counts as lost: the deadline covers
/// driver and Raw Input latency, including an input thread a slow
/// low-level hook stalls, and the pump count keeps a starved worker from
/// blaming the driver. A false loss turns the feature off until the user
/// retries, so the deadline is generous.
pub const DEADLINE: u64 = 2_000 * TICKS_PER_MS;
pub const MINIMUM_PUMPS: u64 = 5;
pub const CAPACITY: usize = 256;
/// A worker pass this far from the previous one means the process, or the
/// system, was frozen: keys sent before it get a fresh deadline.
pub const FREEZE_GAP: u64 = 500 * TICKS_PER_MS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Pending {
    scan: u16,
    down: bool,
    sent_at: u64,
    pump: u64,
}

/// Keys the driver accepted that Windows has not been seen to receive.
/// Counts only: the diagnostics never say which keys were pressed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lost {
    pub sent: u64,
    pub delivered: u64,
    pub pending: usize,
    pub oldest_age_ms: i64,
    pub pumps: u64,
    pub overflow: bool,
}

/// Managed `SnapTapDeliveryTracker`.
#[derive(Default)]
pub struct Tracker {
    pending: Vec<Pending>,
    pumps: u64,
    sent: u64,
    delivered: u64,
}

impl Tracker {
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Starts a key's deadline once the driver accepted it.
    pub fn expect(&mut self, stroke: Stroke, now: u64) {
        self.sent += 1;
        self.pending.push(Pending {
            scan: stroke.scan,
            down: stroke.down,
            sent_at: now,
            pump: self.pumps,
        });
    }

    /// Matches the oldest pending key with this scan code and direction.
    pub fn observe(&mut self, make_code: u16, up: bool) {
        if let Some(index) = self
            .pending
            .iter()
            .position(|entry| entry.scan == make_code && entry.down != up)
        {
            self.pending.remove(index);
            self.delivered += 1;
        }
    }

    pub fn pumped(&mut self) {
        self.pumps += 1;
    }

    /// Restarts the deadline and pump count of every pending key.
    pub fn rebase(&mut self, now: u64) {
        for entry in &mut self.pending {
            entry.sent_at = now;
            entry.pump = self.pumps;
        }
    }

    /// Drops keys whose delivery cannot be observed, such as input to an
    /// elevated window.
    pub fn clear(&mut self) {
        self.pending.clear();
    }

    /// The driver may still deliver lost keys later, so a loss leaves the
    /// output uncertain.
    pub fn check(&self, now: u64) -> Option<Lost> {
        let overflow = self.pending.len() > CAPACITY;
        let oldest = self.pending.first()?;
        if !overflow
            && (now.saturating_sub(oldest.sent_at) < DEADLINE
                || self.pumps - oldest.pump < MINIMUM_PUMPS)
        {
            return None;
        }
        Some(Lost {
            sent: self.sent,
            delivered: self.delivered,
            pending: self.pending.len(),
            // Managed truncates the elapsed milliseconds toward zero.
            oldest_age_ms: (now as i64 - oldest.sent_at as i64) / TICKS_PER_MS as i64,
            pumps: self.pumps - oldest.pump,
            overflow,
        })
    }
}

/// Managed `SnapTapKeyboardFeed.Capacity`.
pub const FEED_CAPACITY: usize = 4096;
const KEY_BREAK: u16 = 0x0001;

#[derive(Default)]
struct Shared {
    overflowed: AtomicBool,
    caught_up: AtomicU64,
}

/// The observer's half of a feed: posts never block.
#[derive(Clone)]
pub struct FeedSender {
    packets: SyncSender<(u16, bool)>,
    shared: Arc<Shared>,
}

impl FeedSender {
    /// Called on the observer's thread once no Raw Input remains queued for
    /// it, so every packet Windows delivered before has been posted.
    pub fn mark_caught_up(&self) {
        self.shared.caught_up.fetch_add(1, SeqCst);
    }

    /// One keyboard packet; a full feed drops it and records the overflow.
    pub fn post(&self, make_code: u16, flags: u16) {
        match self.packets.try_send((make_code, flags & KEY_BREAK != 0)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => self.shared.overflowed.store(true, SeqCst),
            // The worker is gone; nothing reads the feed.
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

/// The worker's half of a feed (managed `SnapTapKeyboardFeed`).
pub struct Feed {
    packets: Receiver<(u16, bool)>,
    shared: Arc<Shared>,
    last_caught_up: u64,
}

/// A bounded hand-off of real keyboard packets from another thread's Raw
/// Input sink.
pub fn feed() -> (FeedSender, Feed) {
    let (sender, receiver) = sync_channel(FEED_CAPACITY);
    let shared = Arc::new(Shared::default());
    (
        FeedSender {
            packets: sender,
            shared: shared.clone(),
        },
        Feed {
            packets: receiver,
            shared,
            last_caught_up: 0,
        },
    )
}

impl Feed {
    /// Moves queued packets into `tracker`. After an overflow the pending
    /// keys are not judged: a dropped packet could look like a lost key. A
    /// drain counts as a pump only when the observer caught up since the
    /// previous one and this drain emptied the queue, so an observer that
    /// fell behind cannot make a delivered key look lost.
    pub fn drain(&mut self, tracker: &mut Tracker) {
        // Read before dequeuing: packets posted before this mark are queued.
        let observed = self.shared.caught_up.load(SeqCst);
        let mut emptied = false;
        for _ in 0..FEED_CAPACITY {
            match self.packets.try_recv() {
                Ok((make_code, up)) => tracker.observe(make_code, up),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                    emptied = true;
                    break;
                }
            }
        }
        if self.shared.overflowed.swap(false, SeqCst) {
            tracker.clear();
        }
        if emptied && observed != self.last_caught_up {
            self.last_caught_up = observed;
            tracker.pumped();
        }
    }
}

/// One message from the worker's own Raw Input sink.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    /// A keyboard report addressed to the sink; `device` is false for
    /// injected input, including OpenBlade's own media keys.
    Keyboard {
        make_code: u16,
        flags: u16,
        device: bool,
    },
    /// Anything else, dispatched as it is.
    Other,
}

/// The worker's own keyboard Raw Input sink.
pub trait Sink {
    /// The next queued message, or none once the queue is empty.
    fn next(&mut self) -> Option<Message>;
}

/// The integrity level of the process that owns a window.
pub trait Integrity {
    fn of_window(&mut self, window: usize) -> Option<u32>;
}

/// Managed `MessagesPerPump`.
pub const MESSAGES_PER_PUMP: usize = 1024;

enum Input<S> {
    Own(S),
    Shared(Feed),
}

/// Managed `SnapTapDeliveryMonitor`, over the Windows side's sink and
/// integrity reads. Create, pump and drop it on the worker's input thread.
pub struct Monitor<I, S> {
    integrity: I,
    own_integrity: u32,
    input: Input<S>,
    cached_window: usize,
    cached_observable: bool,
}

impl<I: Integrity, S: Sink> Monitor<I, S> {
    /// Reads the worker's own sink.
    pub fn own(integrity: I, own_integrity: u32, sink: S) -> Self {
        Self::with(integrity, own_integrity, Input::Own(sink))
    }

    /// Reads the Fn observer's shared feed.
    pub fn shared(integrity: I, own_integrity: u32, feed: Feed) -> Self {
        Self::with(integrity, own_integrity, Input::Shared(feed))
    }

    fn with(integrity: I, own_integrity: u32, input: Input<S>) -> Self {
        Self {
            integrity,
            own_integrity,
            input,
            cached_window: 0,
            cached_observable: false,
        }
    }

    /// Whether input sent to this window can be confirmed: not to a window
    /// of higher integrity, or one whose integrity cannot be read.
    pub fn can_observe(&mut self, target: usize) -> bool {
        if target != self.cached_window {
            self.cached_window = target;
            self.cached_observable = target != 0
                && self
                    .integrity
                    .of_window(target)
                    .is_some_and(|level| level <= self.own_integrity);
        }
        self.cached_observable
    }

    /// Drains queued Raw Input into `tracker`, bounded per call.
    pub fn pump(&mut self, tracker: &mut Tracker) {
        let sink = match &mut self.input {
            Input::Shared(feed) => return feed.drain(tracker),
            Input::Own(sink) => sink,
        };
        for _ in 0..MESSAGES_PER_PUMP {
            match sink.next() {
                // Only an emptied queue proves every delivered key was seen.
                None => return tracker.pumped(),
                Some(Message::Keyboard {
                    make_code,
                    flags,
                    device: true,
                }) => tracker.observe(make_code, flags & KEY_BREAK != 0),
                Some(_) => {}
            }
        }
    }
}
