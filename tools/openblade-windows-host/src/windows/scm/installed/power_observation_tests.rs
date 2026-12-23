//! The observer's rounds alone (`Observer`), on paused time: when a sample is
//! owed, what a round concludes and what is backed off. The composed path is
//! `readiness_tests::power_class`.
use super::*;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

const GENERATION: u64 = 7;
const STEP: Duration = Duration::from_millis(500);

/// Windows power a test changes: AC at `GENERATION` until it is switched.
struct Switched {
    /// 0 AC, 1 battery, 2 unknown.
    kind: AtomicU8,
    generation: AtomicU64,
}
impl Power for Switched {
    fn on_battery(&self) -> Option<bool> {
        match self.kind.load(Ordering::Acquire) {
            2 => None,
            kind => Some(kind == 1),
        }
    }
    fn generation(&self) -> Option<u64> {
        Some(self.generation.load(Ordering::Acquire))
    }
}

struct Bench {
    observer: Observer,
    power: Arc<Switched>,
    now: Instant,
}
impl Bench {
    fn new() -> Self {
        let power = Arc::new(Switched {
            kind: AtomicU8::new(0),
            generation: AtomicU64::new(GENERATION),
        });
        Self {
            observer: Observer::with_power(power.clone()),
            power,
            now: Instant::now(),
        }
    }
    /// One tick's sample, which must be owed: a query that was sent and
    /// brought back `read`.
    fn sample(&mut self, read: SupplyRead) -> Option<Verdict> {
        self.job(true, Some(read))
    }
    fn job(&mut self, sent: bool, read: Option<SupplyRead>) -> Option<Verdict> {
        let generation = self.observer.due(self.now).expect("a due sample");
        self.observer.ask(generation);
        assert!(self.observer.take());
        let query = self.observer.query().unwrap();
        if sent {
            query.sends.sent_for_tests();
        }
        self.observer.settle(read, self.now);
        self.now += STEP;
        self.observer.finish(self.now).map(|(at, verdict)| {
            assert_eq!(at, generation);
            verdict
        })
    }
    /// A whole round that classifies PluggedIn.
    fn classify(&mut self) -> Option<Verdict> {
        assert_eq!(self.sample(Classified(0)), None);
        self.sample(Classified(0))
    }
    fn due(&self) -> bool {
        self.observer.due(self.now).is_some()
    }
}
use SupplyRead::{Classified, NotRequested, Unconfirmed, WindowsChanged};

/// Two agreeing samples classify, with unknown ones between them.
#[tokio::test(start_paused = true)]
async fn two_agreeing_samples_classify() {
    for class in [0, 2] {
        let mut bench = Bench::new();
        assert_eq!(bench.sample(Classified(class)), None);
        assert_eq!(bench.sample(Classified(3)), None);
        assert_eq!(
            bench.sample(Classified(class)),
            Some(Verdict::Classified(class))
        );
        assert!(!bench.due());
    }
}

/// Two known samples that differ conflict, also with an unknown sample
/// between them.
#[tokio::test(start_paused = true)]
async fn differing_known_samples_conflict() {
    for between in [false, true] {
        let mut bench = Bench::new();
        assert_eq!(bench.sample(Classified(2)), None);
        if between {
            assert_eq!(bench.sample(Classified(3)), None);
        }
        assert_eq!(bench.sample(Classified(0)), Some(Verdict::Conflicting));
    }
}

/// Five samples without an agreeing pair classify nothing: unknown replies,
/// a reply that names battery under Windows AC, and jobs that sent nothing.
#[tokio::test(start_paused = true)]
async fn five_samples_without_a_class_are_unclassified() {
    for (sent, read) in [
        (true, Classified(3)),
        (true, Classified(1)),
        (false, NotRequested),
    ] {
        let mut bench = Bench::new();
        for sample in 1..=5 {
            let verdict = bench.job(sent, Some(read));
            let expected = (sample == 5).then_some(Verdict::Unclassified);
            assert_eq!(verdict, expected, "{read:?} {sample}");
        }
        assert!(!bench.due());
    }
}

/// A round is owed at once, then every interval; a new Windows power
/// generation owes one at once.
#[tokio::test(start_paused = true)]
async fn a_round_is_owed_every_interval_and_for_a_new_generation() {
    let mut bench = Bench::new();
    bench.now += INTERVAL;
    assert!(bench.classify().is_some());
    let ended = bench.now - STEP;
    assert!(!bench.due());
    bench.now = ended + INTERVAL - Duration::from_millis(1);
    assert!(!bench.due());
    bench.now = ended + INTERVAL;
    assert!(bench.due());
    // What refused a round is asked again no sooner either.
    bench.observer.skip(GENERATION, bench.now);
    assert!(!bench.due());
    bench.power.generation.fetch_add(1, Ordering::AcqRel);
    assert!(bench.due());
}

/// Only Windows AC owes a sample.
#[tokio::test(start_paused = true)]
async fn battery_and_unknown_power_owe_no_sample() {
    let bench = Bench::new();
    assert!(bench.due());
    for kind in [1, 2] {
        bench.power.kind.store(kind, Ordering::Release);
        assert!(!bench.due(), "{kind}");
    }
    assert_eq!(Observer::default().due(bench.now), None);
}

/// A Windows change while a sample ran drops the round and its samples: the
/// next one starts over at the new generation.
#[tokio::test(start_paused = true)]
async fn a_windows_change_drops_the_round() {
    let mut bench = Bench::new();
    assert_eq!(bench.sample(Classified(0)), None);
    assert_eq!(bench.sample(WindowsChanged), None);
    assert_eq!(bench.sample(Classified(0)), None);
    // The class was read, but the generation moved before the job settled.
    let generation = bench.observer.due(bench.now).unwrap();
    bench.observer.ask(generation);
    bench.observer.take();
    bench.power.generation.fetch_add(1, Ordering::AcqRel);
    bench.observer.settle(Some(Classified(0)), bench.now);
    assert_eq!(bench.observer.finish(bench.now), None);
    assert_eq!(bench.sample(Classified(0)), None);
    assert!(bench.sample(Classified(0)).is_some());
}

/// A query sent without a reply ends its round and pauses the next for a
/// growing back-off; an answer ends the back-off.
#[tokio::test(start_paused = true)]
async fn an_unanswered_query_ends_the_round_and_backs_off() {
    let mut bench = Bench::new();
    for pause in [15, 30, 60, 120, 240, 300, 300] {
        let sent = bench.now;
        assert_eq!(bench.sample(Unconfirmed), Some(Verdict::Unclassified));
        bench.now = sent + Duration::from_secs(pause) - Duration::from_millis(1);
        assert!(!bench.due(), "{pause}");
        // A new generation does not shorten it.
        bench.power.generation.fetch_add(1, Ordering::AcqRel);
        assert!(!bench.due(), "{pause}");
        bench.now = sent + Duration::from_secs(pause);
        assert!(bench.due(), "{pause}");
    }
    assert!(bench.classify().is_some());
    let answered = bench.now;
    bench.now = answered + INTERVAL;
    let sent = bench.now;
    bench.sample(Unconfirmed);
    bench.now = sent + Duration::from_secs(15);
    assert!(bench.due());
}

/// A job dropped after its SET is accounted as unanswered when the tick
/// ends; one dropped before it changes nothing.
#[tokio::test(start_paused = true)]
async fn a_dropped_job_backs_off_only_when_its_query_was_sent() {
    for sent in [false, true] {
        let bench = Bench::new();
        let generation = bench.observer.due(bench.now).unwrap();
        bench.observer.ask(generation);
        if sent {
            bench.observer.query().unwrap().sends.sent_for_tests();
        }
        let verdict = bench.observer.finish(bench.now);
        assert!(!bench.observer.take());
        assert_eq!(verdict, sent.then_some((GENERATION, Verdict::Unclassified)));
        assert_eq!(bench.due(), !sent);
    }
}

/// A job whose thermal read failed ends the round, so the next failed read
/// is an interval away.
#[tokio::test(start_paused = true)]
async fn a_failed_read_ends_the_round_without_a_back_off() {
    let mut bench = Bench::new();
    let ended = bench.now;
    assert_eq!(bench.job(false, None), Some(Verdict::Unclassified));
    assert!(!bench.due());
    bench.now = ended + INTERVAL;
    assert!(bench.due());
}
