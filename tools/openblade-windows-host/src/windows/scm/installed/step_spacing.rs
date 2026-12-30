//! The wait between two tries of a mutation job the Service repeats by itself
//! while the device answers none of its reads.
//!
//! Each unanswered request spends a transaction ID for the life of the process
//! (`transactions`), so a job tried every second would leave none within
//! minutes, and with them no fail-safe write and no Stop handback. Its users:
//!
//! - the ManualCurve loop's step and the exit after the cooling pad left. They
//!   guard a device that may answer again at any moment, so their waits
//!   ([`LOOP`]) stay far below `thermal_pause`'s;
//! - the keyboard Driver-mode owner's step, the lighting restore pass and the
//!   look at an interrupted change (`fan::settlement`), each every 15 s
//!   ([`PERIODIC`]).
//!
//! What ends a wait at once:
//!
//! - an answered thermal read, the Service's or a client's, if the last
//!   thermal read before the wait got no reply either;
//! - a session, power or suspend notice, which changes the read admission.
//!   If the try after it gets no reply either, the first wait follows and not
//!   the one the tries had grown to, as in `thermal_pause`.
//!
//! A try that applies starts the waits over, and so does a curve step that may
//! have sent its setter: the device answered what comes before one. A user's
//! request and Stop's handback do not pass through here.
use super::{ReadSource, thermal_pause::ThermalPause};
use crate::discovery::performance::ReadAdmission;
use std::{cell::Cell, time::Duration};
use tokio::time::Instant;

/// The wait of a loop that tries every second or two after one unanswered try
/// in a row, two and so on. The last one repeats.
#[cfg(any(
    test,
    feature = "service-fan-curve-v1",
    all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1")
))]
pub(in super::super) const LOOP: &[Duration] = &[
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
];

/// The wait of a step that runs every 15 s anyway: `thermal_pause`'s, each a
/// multiple of that step's period.
#[cfg(any(
    feature = "service-fan-mutation-v2",
    feature = "service-keyboard-driver-mode-v1",
    feature = "service-lighting-restore-v1"
))]
pub(in super::super) const PERIODIC: &[Duration] = &[
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(240),
    Duration::from_secs(300),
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
    /// Whether ordinary thermal reads pause now (`thermal_pause`), which the
    /// look at an interrupted change waits for.
    #[cfg(feature = "service-fan-mutation-v2")]
    pub(in super::super) fn thermal_reads_paused(&self) -> bool {
        self.thermal_pause.holds(Instant::now())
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
    /// job got no reply; one refused for another reason changes nothing. The
    /// next wait is the one `waits` has for the unanswered tries in a row.
    pub(in super::super) fn failed(
        &self,
        waits: &[Duration],
        before: Answers,
        after: Answers,
        now: Instant,
    ) {
        if before.unanswered_jobs == after.unanswered_jobs {
            return;
        }
        let (tries, wait) = match self.0.get() {
            Some(last) if last.admission != after.admission => (last.tries, 0),
            last => {
                let tries = last.map_or(0, |waiting| waiting.tries);
                (tries.saturating_add(1), tries.min(waits.len() - 1))
            }
        };
        self.0.set(Some(Waiting {
            tries,
            until: now + waits[wait],
            admission: after.admission,
            thermal: after.thermal_unanswered,
        }));
    }

    /// The device answered a whole try.
    pub(in super::super) fn answered(&self) {
        self.0.set(None);
    }

    /// Ends the wait `by` earlier, as if that much time had passed.
    #[cfg(test)]
    #[cfg(any(
        feature = "service-fan-mutation-v2",
        feature = "service-keyboard-driver-mode-v1"
    ))]
    pub(in super::super) fn age_for_tests(&self, by: Duration) {
        self.0.set(self.0.get().map(|waiting| Waiting {
            until: waiting.until - by,
            ..waiting
        }));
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
        pause.ended(!thermal, admission(lifecycle), now);
        pause.count_unanswered_job_for_tests();
        spacing.failed(LOOP, before, answers(pause, lifecycle), now);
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
            pause.ended(true, admission(1), now);
            assert_eq!(spacing.waits(answers(&pause, 1), now), !thermal);
            tried(&spacing, &pause, 1, thermal, now);
            let second = now + Duration::from_secs(1);
            assert_eq!(spacing.waits(answers(&pause, 1), second), !thermal);
        }
    }

    /// A new read admission lets one try through, whose failure takes the
    /// first wait again. The next one goes on where the waits were.
    #[test]
    fn a_new_admission_tries_once_at_once() {
        let (spacing, pause) = (Spacing::default(), ThermalPause::default());
        let now = Instant::now();
        for _ in 0..5 {
            tried(&spacing, &pause, 1, true, now);
        }
        assert!(!spacing.waits(answers(&pause, 2), now));
        for seconds in [1, 15] {
            tried(&spacing, &pause, 2, true, now);
            let end = now + Duration::from_secs(seconds);
            assert!(spacing.waits(answers(&pause, 2), end - MILLISECOND));
            assert!(!spacing.waits(answers(&pause, 2), end), "{seconds}");
        }
    }

    /// A try refused without an unanswered request waits for nothing.
    #[test]
    fn a_refused_try_starts_no_wait() {
        let (spacing, pause) = (Spacing::default(), ThermalPause::default());
        let seen = answers(&pause, 1);
        spacing.failed(LOOP, seen, answers(&pause, 1), Instant::now());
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
                pause.ended(false, admission(1), now);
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
    /// The life of the 254 IDs on a device that answers nothing, with the
    /// Driver-mode owner's early refresh and first two tries, then one read
    /// each time its wait ends at a 15 s step: beside nothing, a client that
    /// polls every 2 s, and that client and an active curve.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    #[test]
    fn a_silent_driver_mode_owner_leaves_ids_for_hours() {
        let life = |curve: bool, polls: bool| {
            let (steps, keyboard) = (Spacing::default(), Spacing::default());
            let pause = ThermalPause::default();
            let owner = |now| {
                let before = answers(&pause, 1);
                pause.count_unanswered_job_for_tests();
                keyboard.failed(PERIODIC, before, answers(&pause, 1), now);
            };
            let start = Instant::now();
            owner(start);
            let (mut now, mut spent) = (start, 3);
            while spent < 254 {
                let second = (now - start).as_secs();
                if polls && second.is_multiple_of(2) && !pause.holds(now) {
                    pause.ended(false, admission(1), now);
                    spent += 1;
                }
                if curve && !steps.waits(answers(&pause, 1), now) {
                    tried(&steps, &pause, 1, true, now);
                    spent += 1;
                }
                if second.is_multiple_of(15) && !keyboard.waits(answers(&pause, 1), now) {
                    owner(now);
                    spent += 1;
                }
                now += Duration::from_secs(1);
            }
            (now - start).as_secs() / 60
        };
        assert_eq!(life(false, false), 20 * 60 + 37);
        assert_eq!(life(false, true), 10 * 60 + 7);
        assert_eq!(life(true, true), 57);
    }
}
