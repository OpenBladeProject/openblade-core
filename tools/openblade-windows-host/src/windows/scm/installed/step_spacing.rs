//! The wait between two tries of a loop that would otherwise repeat a write
//! every second or two while the device answers none of its prereads: the
//! ManualCurve loop's step and the exit after the cooling pad left.
//!
//! Each unanswered request spends a transaction ID for the life of the process
//! (`transactions`), so a loop that tries every second would leave none within
//! minutes, and with them no fail-safe write and no Stop handback. These loops
//! guard a device that may answer again at any moment, so their waits stay
//! far below `thermal_pause`'s: 1, 2, 4, 8 and then 15 s.
//!
//! What ends a wait at once:
//!
//! - an answered thermal read, the Service's or a client's, if it was the
//!   thermal read that got no reply;
//! - a session, power or suspend notice, which changes the read admission.
//!
//! A try that applies starts the waits over. A user's request and Stop's
//! handback do not pass through here.
use super::{ReadSource, thermal_pause::ThermalPause};
use crate::discovery::performance::ReadAdmission;
use std::{cell::Cell, time::Duration};
use tokio::time::Instant;

/// The wait after one unanswered try in a row, two and so on. The last one
/// repeats.
const WAITS: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Spacing(Cell<Option<Waiting>>);

/// The unanswered tries in a row, and the wait after the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Waiting {
    tries: usize,
    until: Instant,
    /// The read admission the last one ended under.
    admission: Option<ReadAdmission>,
    /// Whether its thermal read was the one that got no reply.
    thermal: bool,
}

/// What a reader knows of the device's answers.
#[derive(Clone, Copy)]
pub(in super::super) struct Answers {
    admission: Option<ReadAdmission>,
    /// The mutation jobs so far that ended with a request unanswered.
    unanswered_jobs: u64,
    /// Whether the last thermal read that counted was unanswered.
    thermal_unanswered: bool,
}

impl Answers {
    fn of(admission: Option<ReadAdmission>, pause: &ThermalPause) -> Self {
        Self {
            admission,
            unanswered_jobs: pause.unanswered_jobs(),
            thermal_unanswered: pause.unanswered(),
        }
    }
}

impl ReadSource {
    pub(in super::super) fn answers(&self) -> Answers {
        Answers::of(self.lease.authorize(), &self.thermal_pause)
    }
}

impl Spacing {
    /// Whether the next try waits at `now`.
    pub(in super::super) fn waits(&self, seen: Answers, now: Instant) -> bool {
        let Some(waiting) = self.0.get() else {
            return false;
        };
        if waiting.thermal && !seen.thermal_unanswered {
            self.answered();
            return false;
        }
        waiting.admission == seen.admission && now < waiting.until
    }

    /// A try ended at `now` and applied nothing. It counts if a request of its
    /// job got no reply; one refused for another reason changes nothing.
    pub(in super::super) fn failed(&self, before: Answers, after: Answers, now: Instant) {
        if before.unanswered_jobs == after.unanswered_jobs {
            return;
        }
        let tries = self.0.get().map_or(0, |waiting| waiting.tries);
        self.0.set(Some(Waiting {
            tries: tries.saturating_add(1),
            until: now + WAITS[tries.min(WAITS.len() - 1)],
            admission: after.admission,
            thermal: after.thermal_unanswered,
        }));
    }

    /// The device answered a whole try.
    pub(in super::super) fn answered(&self) {
        self.0.set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MILLISECOND: Duration = Duration::from_millis(1);

    fn admission(lifecycle: u64) -> Option<ReadAdmission> {
        Some(ReadAdmission {
            lifecycle,
            generation: [7; 32],
        })
    }
    fn answers(pause: &ThermalPause, lifecycle: u64) -> Answers {
        Answers::of(admission(lifecycle), pause)
    }
    /// One try at `now` whose thermal read, or whose adapter query after an
    /// answered thermal read, got no reply.
    fn tried(spacing: &Spacing, pause: &ThermalPause, lifecycle: u64, thermal: bool, now: Instant) {
        let before = answers(pause, lifecycle);
        pause.ended(!thermal, now);
        pause.count_unanswered_job_for_tests();
        spacing.failed(before, answers(pause, lifecycle), now);
    }

    /// 1, 2, 4, 8 and then every 15 s, whichever preread got no reply.
    #[test]
    fn unanswered_tries_wait_up_to_fifteen_seconds() {
        for thermal in [true, false] {
            let (spacing, pause) = (Spacing::default(), ThermalPause::default());
            let mut now = Instant::now();
            assert!(!spacing.waits(answers(&pause, 1), now));
            for seconds in [1, 2, 4, 8, 15, 15, 15] {
                tried(&spacing, &pause, 1, thermal, now);
                now += Duration::from_secs(seconds);
                assert!(spacing.waits(answers(&pause, 1), now - MILLISECOND));
                assert!(!spacing.waits(answers(&pause, 1), now), "{seconds}");
            }
            // An answered try starts over.
            spacing.answered();
            tried(&spacing, &pause, 1, thermal, now);
            assert!(!spacing.waits(answers(&pause, 1), now + Duration::from_secs(1)));
        }
    }

    /// An answered thermal read ends a wait for the thermal read, and starts
    /// over. It says nothing about the adapter query.
    #[test]
    fn an_answered_thermal_read_ends_only_its_own_wait() {
        for thermal in [true, false] {
            let (spacing, pause) = (Spacing::default(), ThermalPause::default());
            let now = Instant::now();
            for _ in 0..5 {
                tried(&spacing, &pause, 1, thermal, now);
            }
            assert!(spacing.waits(answers(&pause, 1), now));
            pause.ended(true, now);
            assert_eq!(spacing.waits(answers(&pause, 1), now), !thermal);
            tried(&spacing, &pause, 1, thermal, now);
            let second = now + Duration::from_secs(1);
            assert_eq!(spacing.waits(answers(&pause, 1), second), !thermal);
        }
    }

    /// A new read admission lets one try through, whose failure waits as long
    /// as the last one did.
    #[test]
    fn a_new_admission_tries_once_at_once() {
        let (spacing, pause) = (Spacing::default(), ThermalPause::default());
        let now = Instant::now();
        for _ in 0..5 {
            tried(&spacing, &pause, 1, true, now);
        }
        assert!(!spacing.waits(answers(&pause, 2), now));
        tried(&spacing, &pause, 2, true, now);
        let end = now + Duration::from_secs(15);
        assert!(spacing.waits(answers(&pause, 2), end - MILLISECOND));
        assert!(!spacing.waits(answers(&pause, 2), end));
    }

    /// A try refused without an unanswered request waits for nothing.
    #[test]
    fn a_refused_try_starts_no_wait() {
        let (spacing, pause) = (Spacing::default(), ThermalPause::default());
        let seen = answers(&pause, 1);
        spacing.failed(seen, answers(&pause, 1), Instant::now());
        assert!(!spacing.waits(seen, Instant::now()));
    }

    /// With an active curve on a device that answers nothing, beside a client
    /// that polls every 2 s, the 254 IDs last over an hour.
    #[test]
    fn an_active_curve_leaves_ids_for_over_an_hour() {
        let (spacing, pause) = (Spacing::default(), ThermalPause::default());
        let start = Instant::now();
        let (mut now, mut spent) = (start, 0);
        while spent < 254 {
            if (now - start).as_secs().is_multiple_of(2) && !pause.holds(now) {
                pause.ended(false, now);
                spent += 1;
            }
            if !spacing.waits(answers(&pause, 1), now) {
                tried(&spacing, &pause, 1, true, now);
                spent += 1;
            }
            now += Duration::from_secs(1);
        }
        // The curve's own tries keep the poll's pause running, so the client
        // spends the first ID only.
        assert_eq!((now - start).as_secs(), 15 + 248 * 15 + 1);
    }
}
