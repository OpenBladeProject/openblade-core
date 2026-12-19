//! Managed `PerformanceShortcutTriggerPump`: presses are coalesced, latest
//! wins, and the pending press is sent only after a quiet period in which no
//! newer press arrived. A pure state machine over a caller's millisecond
//! clock; the host waits, sends and reports.
//!
//! Managed's worker waits for a signal, which a press releases only when it
//! finds nothing pending. It then sleeps a quiet period; if a newer press
//! arrived meanwhile it sleeps another full period from when it woke, and
//! otherwise takes the pending press. One send runs at a time, and a press
//! that arrives during it waits for the send to end.

/// Managed `DefaultQuietPeriod`.
pub const QUIET_PERIOD_MS: u64 = 1250;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    /// Waiting for a signal.
    Waiting,
    /// Sleeping until `until`, having seen `observed`.
    Quiet { observed: u64, until: u64 },
    /// A taken press is being sent.
    Sending,
}

/// What the host does next.
#[derive(Debug, Eq, PartialEq)]
pub enum Step<T> {
    /// Send this press, then call [`Pump::sent`].
    Send(T),
    /// Nothing to do before this time.
    WaitUntil(u64),
    /// Nothing to do until a press arrives.
    Idle,
    /// A send is in progress.
    Busy,
}

#[derive(Debug)]
pub struct Pump<T> {
    quiet: u64,
    pending: Option<T>,
    revision: u64,
    signals: u32,
    phase: Phase,
    accepting: bool,
}

impl<T> Pump<T> {
    #[must_use]
    pub const fn new(quiet_ms: u64) -> Self {
        Self {
            quiet: quiet_ms,
            pending: None,
            revision: 0,
            signals: 0,
            phase: Phase::Waiting,
            accepting: true,
        }
    }

    /// Managed `TryEnqueue`: the press replaces any pending one. A closed
    /// pump refuses it and hands it back.
    pub fn enqueue(&mut self, press: T) -> Result<(), T> {
        if !self.accepting {
            return Err(press);
        }
        if self.pending.is_none() {
            self.signals = self.signals.saturating_add(1);
        }
        self.pending = Some(press);
        self.revision += 1;
        Ok(())
    }

    /// Managed `ClearPending`: the discarded press, if any.
    pub fn clear(&mut self) -> Option<T> {
        self.revision += 1;
        self.pending.take()
    }

    /// Managed `ClearPending(source)`: the pending press, only when `matches`
    /// takes it; another stays pending.
    pub fn clear_if(&mut self, matches: impl FnOnce(&T) -> bool) -> Option<T> {
        if self.pending.as_ref().is_some_and(matches) {
            self.clear()
        } else {
            None
        }
    }

    /// Managed `DisposeAsync`'s first step: no press is accepted again and
    /// the pending one is dropped.
    pub fn close(&mut self) {
        self.accepting = false;
        self.pending = None;
        self.revision += 1;
    }

    /// Advance to `now`.
    pub fn poll(&mut self, now: u64) -> Step<T> {
        loop {
            match self.phase {
                Phase::Sending => return Step::Busy,
                Phase::Waiting => {
                    if self.signals == 0 {
                        return Step::Idle;
                    }
                    self.signals -= 1;
                    if self.pending.is_some() {
                        self.phase = Phase::Quiet {
                            observed: self.revision,
                            until: now.saturating_add(self.quiet),
                        };
                    }
                }
                Phase::Quiet { observed, until } => {
                    if now < until {
                        return Step::WaitUntil(until);
                    }
                    if self.pending.is_none() {
                        self.phase = Phase::Waiting;
                    } else if observed != self.revision {
                        self.phase = Phase::Quiet {
                            observed: self.revision,
                            until: now.saturating_add(self.quiet),
                        };
                    } else if let Some(press) = self.pending.take() {
                        self.phase = Phase::Sending;
                        return Step::Send(press);
                    }
                }
            }
        }
    }

    /// The send that [`Step::Send`] started has ended, however it ended.
    pub fn sent(&mut self) {
        if self.phase == Phase::Sending {
            self.phase = Phase::Waiting;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_sends_only_its_last_press_a_full_period_after_the_last_wake() {
        let mut pump = Pump::new(100);
        assert_eq!(pump.poll(0), Step::Idle);
        pump.enqueue(1).unwrap();
        assert_eq!(pump.poll(0), Step::WaitUntil(100));
        pump.enqueue(2).unwrap();
        assert_eq!(pump.poll(50), Step::WaitUntil(100));
        // The worker woke at 100 to a newer press: another full period.
        assert_eq!(pump.poll(100), Step::WaitUntil(200));
        assert_eq!(pump.poll(200), Step::Send(2));
        assert_eq!(pump.poll(300), Step::Busy);
        pump.sent();
        assert_eq!(pump.poll(300), Step::Idle);
    }

    #[test]
    fn a_press_during_a_send_waits_for_it_and_then_a_quiet_period() {
        let mut pump = Pump::new(100);
        pump.enqueue(1).unwrap();
        assert_eq!(pump.poll(0), Step::WaitUntil(100));
        assert_eq!(pump.poll(100), Step::Send(1));
        pump.enqueue(2).unwrap();
        pump.enqueue(3).unwrap();
        assert_eq!(pump.poll(500), Step::Busy);
        pump.sent();
        assert_eq!(pump.poll(600), Step::WaitUntil(700));
        assert_eq!(pump.poll(700), Step::Send(3));
    }

    #[test]
    fn a_filtered_clear_takes_only_a_matching_press() {
        let mut pump = Pump::new(100);
        assert_eq!(pump.clear_if(|_| true), None);
        pump.enqueue(1).unwrap();
        assert_eq!(pump.clear_if(|press| *press == 2), None);
        assert_eq!(pump.poll(0), Step::WaitUntil(100));
        assert_eq!(pump.clear_if(|press| *press == 1), Some(1));
        assert_eq!(pump.poll(100), Step::Idle);
    }

    #[test]
    fn a_cleared_press_is_not_sent_and_a_closed_pump_refuses() {
        let mut pump = Pump::new(100);
        pump.enqueue(1).unwrap();
        assert_eq!(pump.poll(0), Step::WaitUntil(100));
        assert_eq!(pump.clear(), Some(1));
        assert_eq!(pump.poll(100), Step::Idle);
        pump.enqueue(2).unwrap();
        pump.close();
        assert_eq!(pump.enqueue(3), Err(3));
        assert_eq!(pump.poll(200), Step::Idle);
    }
}
