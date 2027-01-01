//! Managed `FunctionRowInputPump`'s queue: the edges waiting for the pump's
//! thread, bounded so that queue pressure or a reset never strands a held
//! native key. A repeat is the only edge that may be dropped; a release and
//! a reset are always taken.
use std::collections::VecDeque;

use openblade_domain::function_row::{Event, Phase};

/// Managed `DefaultCapacity`.
pub(crate) const CAPACITY: usize = 16;

/// What the pump's thread runs next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Work {
    Execute(Event),
    Reset,
}

pub(crate) struct Queue {
    pending: VecDeque<Event>,
    capacity: usize,
    accepting: bool,
    stopping: bool,
    reset_pending: bool,
}

impl Queue {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            pending: VecDeque::with_capacity(capacity),
            capacity,
            accepting: true,
            stopping: false,
            reset_pending: false,
        }
    }

    /// Managed `TryEnqueue`: false only for a closed queue and for a press
    /// the full queue cannot take.
    pub(crate) fn try_enqueue(&mut self, event: Event) -> bool {
        if !self.accepting {
            return false;
        }
        if self.pending.len() >= self.capacity {
            match event.phase {
                // Auto-repeat may outrun the Service: dropping a repeat is
                // better than delaying the matching release.
                Phase::Repeat => return true,
                Phase::Down => return false,
                Phase::Up => {
                    if !self.remove_first(|pending| {
                        pending.phase == Phase::Repeat && pending.scan_code == event.scan_code
                    }) && !self.remove_first(|pending| pending.phase == Phase::Repeat)
                    {
                        // A press that never ran needs no release.
                        if self.remove_scan_code(event.scan_code) {
                            return true;
                        }
                        // The press is already in flight: collapse the
                        // saturated queue into one reset rather than exceed
                        // the bound or lose the release.
                        self.pending.clear();
                        self.reset_pending = true;
                        return true;
                    }
                }
            }
        }
        self.pending.push_back(event);
        true
    }

    /// Managed `Reset`: the queued edges give way to one reset.
    pub(crate) fn reset(&mut self) {
        if self.accepting {
            self.pending.clear();
            self.reset_pending = true;
        }
    }

    /// Managed `DisposeAsync`: nothing more is taken, and the final reset
    /// replaces whatever was queued.
    pub(crate) fn close(&mut self) {
        self.accepting = false;
        self.stopping = true;
        self.pending.clear();
        self.reset_pending = true;
    }

    /// The next work: a pending reset before any edge.
    pub(crate) fn next(&mut self) -> Option<Work> {
        if std::mem::take(&mut self.reset_pending) {
            Some(Work::Reset)
        } else {
            self.pending.pop_front().map(Work::Execute)
        }
    }

    /// Nothing more is taken: the final reset is next, or was.
    pub(crate) fn closed(&self) -> bool {
        self.stopping
    }

    /// The queue closed and its final reset was taken.
    pub(crate) fn done(&self) -> bool {
        self.stopping && !self.reset_pending && self.pending.is_empty()
    }

    fn remove_first(&mut self, predicate: impl Fn(&Event) -> bool) -> bool {
        let Some(index) = self.pending.iter().position(predicate) else {
            return false;
        };
        self.pending.remove(index);
        true
    }

    /// Removes every edge of `scan_code`; true when one was a press.
    fn remove_scan_code(&mut self, scan_code: u16) -> bool {
        let mut removed_press = false;
        self.pending.retain(|pending| {
            let keep = pending.scan_code != scan_code;
            removed_press |= !keep && pending.phase == Phase::Down;
            keep
        });
        removed_press
    }
}
