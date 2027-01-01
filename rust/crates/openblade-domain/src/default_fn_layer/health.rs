//! Managed `LowLevelKeyboardHookHealthTracker`: correlates low-level hook
//! edges with the Raw Input packets of the same edges.
//!
//! Windows can silently remove a low-level hook that timed out, so a laptop
//! keyboard packet without its exact hook edge is the only non-synthetic sign
//! that the hook must be installed again. The hook records every physical edge
//! it sees; each keyboard packet consumes the matching record. The table keeps
//! the most recent [`MAXIMUM_RECENT_EVENTS`] records, oldest first, so nothing
//! allocates.

/// Managed `MaximumRecentEvents`.
pub const MAXIMUM_RECENT_EVENTS: usize = 64;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Observed {
    scan_code: u32,
    key_down: bool,
    time: u32,
}

/// The recent hook edges not yet matched by a Raw Input packet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HookHealth {
    recent: [Observed; MAXIMUM_RECENT_EVENTS],
    len: usize,
}

impl Default for HookHealth {
    fn default() -> Self {
        Self {
            recent: [Observed::default(); MAXIMUM_RECENT_EVENTS],
            len: 0,
        }
    }
}

impl HookHealth {
    /// Managed `Record`: one hook edge, with the hook packet's `time`.
    pub fn record(&mut self, scan_code: u32, key_down: bool, time: u32) {
        if self.len == MAXIMUM_RECENT_EVENTS {
            self.recent.copy_within(1.., 0);
            self.len -= 1;
        }
        self.recent[self.len] = Observed {
            scan_code,
            key_down,
            time,
        };
        self.len += 1;
    }

    /// Managed `Consume`: whether the hook saw this packet's edge, which is
    /// then forgotten. The packet's `GetMessageTime` equals the hook's `time`.
    pub fn consume(&mut self, scan_code: u32, key_down: bool, time: u32) -> bool {
        let wanted = Observed {
            scan_code,
            key_down,
            time,
        };
        let Some(index) = self.recent[..self.len]
            .iter()
            .position(|observed| *observed == wanted)
        else {
            return false;
        };
        self.recent.copy_within(index + 1..self.len, index);
        self.len -= 1;
        true
    }

    /// Managed `Clear`, after the hook was installed again.
    pub fn clear(&mut self) {
        self.len = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_consumes_only_its_exact_edge_once() {
        let mut health = HookHealth::default();
        health.record(0x3C, true, 10);
        health.record(0x3C, false, 12);
        assert!(!health.consume(0x3C, true, 11), "another time");
        assert!(!health.consume(0x3C, false, 10), "another edge");
        assert!(!health.consume(0x3D, true, 10), "another key");
        assert!(health.consume(0x3C, false, 12));
        assert!(health.consume(0x3C, true, 10));
        assert!(!health.consume(0x3C, true, 10), "consumed");
    }

    #[test]
    fn the_oldest_record_is_forgotten_when_the_table_is_full() {
        let mut health = HookHealth::default();
        for time in 0..=MAXIMUM_RECENT_EVENTS as u32 {
            health.record(0x14, true, time);
        }
        assert!(!health.consume(0x14, true, 0));
        assert!(health.consume(0x14, true, 1));
        assert!(health.consume(0x14, true, MAXIMUM_RECENT_EVENTS as u32));
        health.clear();
        assert!(!health.consume(0x14, true, 2));
    }
}
