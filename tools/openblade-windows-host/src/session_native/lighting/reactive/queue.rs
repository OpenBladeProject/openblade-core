//! The bounded hand-off between the input sink's thread and the sender.
//!
//! Managed's `ReactiveKeyPulsePump` keeps 1024 pulses and trims to the newest
//! 256 when it overflows. This queue keeps 256 and drops the oldest one pulse
//! at a time, so a burst keeps the newest keys and never the whole backlog:
//! the keyboard shows what was just pressed, not what was pressed seconds ago.
use std::collections::VecDeque;

/// The most pulses held while the sender is behind.
pub(super) const CAPACITY: usize = 256;

/// One observed key press: the matrix slot to light and the
/// `QueryPerformanceCounter` tick it was observed at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Pulse {
    pub(super) slot: u8,
    pub(super) observed: i64,
}

#[derive(Default)]
pub(super) struct Queue {
    pulses: VecDeque<Pulse>,
    /// Pulses dropped since the last `take_dropped`.
    dropped: bool,
}

impl Queue {
    /// Add a pulse, dropping the oldest when the queue is full.
    pub(super) fn push(&mut self, pulse: Pulse) {
        if self.pulses.len() >= CAPACITY {
            self.pulses.pop_front();
            self.dropped = true;
        }
        self.pulses.push_back(pulse);
    }

    pub(super) fn pop(&mut self) -> Option<Pulse> {
        self.pulses.pop_front()
    }

    pub(super) fn clear(&mut self) {
        self.pulses.clear();
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.pulses.is_empty()
    }

    /// Whether a pulse was dropped since this was last asked.
    pub(super) fn take_dropped(&mut self) -> bool {
        std::mem::take(&mut self.dropped)
    }
}
